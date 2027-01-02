//! Prefab instances: objects in a scene (or in another prefab) that stay linked to the prefab they
//! were made from.
//!
//! An instance's root object carries a [`PrefabInstance`], stored as a
//! [`Component::Custom`] of kind [`PREFAB_INSTANCE_KIND`] (so files and code that predate
//! instances load and save it untouched). It records which scene object each prefab object became
//! and the instance's **overrides**: the fields it changed from the prefab. So:
//!
//! - **sync** rebuilds the instance from the prefab as it is now, keeping the overrides (after the
//!   prefab was edited);
//! - **revert** rebuilds it with no overrides;
//! - **record** reads the instance's current state and stores what differs as its overrides;
//! - **apply** writes the instance's state back into the prefab and syncs every instance.
//!
//! **Nested prefabs**: an object inside a prefab that carries a `prefab_instance` component is a
//! placeholder for another prefab, placed where the placeholder is, with the placeholder's name and
//! the placeholder's overrides. Nesting is limited to [`MAX_PREFAB_NESTING`] levels and may not
//! loop.
//!
//! Objects are identified inside an expanded prefab by a **key**: the prefab-local id as a decimal
//! (`"3"`), and for objects of a nested prefab, the placeholder's key, a slash and the key inside
//! the nested prefab (`"3/2"`). A nested prefab's root takes its placeholder's key. Keys stay the
//! same when the prefab gains or loses other objects, so overrides stay attached.
//!
//! Every function here computes an [`EditOp`] or [`GameOp`] (so the editor can undo it and send
//! it to other windows); the `Scene` conveniences apply it at once.
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::edit::{EditOp, GameOp};
use crate::{Component, Game, GameError, GameObject, MAX_COMPONENTS, MAX_OBJECTS, ObjectId, Prefab, Scene, Transform};

/// The custom component kind that marks an instance root.
pub const PREFAB_INSTANCE_KIND: &str = "prefab_instance";
/// The deepest chain of prefabs inside prefabs.
pub const MAX_PREFAB_NESTING: usize = 16;
/// The most objects one prefab may expand to, nested prefabs included.
pub const MAX_PREFAB_OBJECTS: usize = 50_000;

/// What an instance changed about one prefab object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "field", rename_all = "snake_case")]
pub enum PrefabChange {
    Name {
        name: String,
    },
    /// The local transform (the instance root's transform is the instance's placement, never an
    /// override).
    Transform {
        transform: Transform,
    },
    Active {
        active: bool,
    },
    Tags {
        tags: Vec<String>,
    },
    /// The `nth` component of `kind` was set, added (one past the prefab's last of that kind) or,
    /// with no `component`, removed.
    Component {
        kind: String,
        #[serde(default)]
        nth: usize,
        #[serde(default)]
        component: Option<Component>,
    },
    /// The instance deleted this object (and so everything under it).
    Removed,
}

/// One override: a change to the prefab object with this key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PrefabOverride {
    pub object: String,
    pub change: PrefabChange,
}

/// The link from an instance root to its prefab.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PrefabInstance {
    pub prefab: String,
    /// Which scene object each prefab object (by key) became. Empty for a placeholder inside a
    /// prefab.
    pub objects: BTreeMap<String, ObjectId>,
    pub overrides: Vec<PrefabOverride>,
}

impl PrefabInstance {
    pub fn new(prefab: impl Into<String>) -> PrefabInstance {
        PrefabInstance { prefab: prefab.into(), ..PrefabInstance::default() }
    }

    /// The instance link an object carries, if it is an instance root (or a nested-prefab
    /// placeholder). A marker whose data does not parse is an error.
    pub fn read(object: &GameObject) -> Result<Option<PrefabInstance>, GameError> {
        let Some(Component::Custom { data, .. }) = object.component(PREFAB_INSTANCE_KIND) else { return Ok(None) };
        let inst: PrefabInstance =
            serde_json::from_value(data.clone()).map_err(|e| GameError::Invalid(format!("object {:?} has a broken prefab link: {e}", object.id)))?;
        Ok(Some(inst))
    }

    /// The component that stores this link.
    pub fn to_component(&self) -> Result<Component, GameError> {
        let data = serde_json::to_value(self).map_err(|e| GameError::Format(e.to_string()))?;
        Ok(Component::Custom { kind: PREFAB_INSTANCE_KIND.to_owned(), data })
    }

    /// Stores this link on `object`, replacing the link it had.
    pub fn write(&self, object: &mut GameObject) -> Result<(), GameError> {
        let c = self.to_component()?;
        match object.component_mut(PREFAB_INSTANCE_KIND) {
            Some(slot) => *slot = c,
            None => {
                if object.components.len() >= MAX_COMPONENTS {
                    return Err(GameError::TooManyComponents(object.id, MAX_COMPONENTS));
                }
                object.components.push(c);
            }
        }
        Ok(())
    }

    /// A placeholder object that puts `prefab` inside another prefab.
    pub fn placeholder(id: ObjectId, name: impl Into<String>, prefab: impl Into<String>) -> Result<GameObject, GameError> {
        let mut o = GameObject::new(id, name);
        PrefabInstance::new(prefab).write(&mut o)?;
        Ok(o)
    }
}

/// One object of an expanded prefab.
#[derive(Debug, Clone, PartialEq)]
pub struct PrefabObject {
    pub key: String,
    /// The parent's key (`None` for the root and for extra roots).
    pub parent: Option<String>,
    /// The object as the prefab defines it (its `id` and `parent` are the prefab's own).
    pub object: GameObject,
}

/// Applies `op` to the scratch scene and keeps it.
fn step(op: EditOp, work: &mut Scene, ops: &mut Vec<EditOp>) -> Result<(), GameError> {
    op.apply(work)?;
    ops.push(op);
    Ok(())
}

/// The scene object an instance made for `key`, if it is still there and still from the prefab
/// (an id the instance lost may since have gone to another object).
fn linked<'s>(scene: &'s Scene, inst: &PrefabInstance, key: &str) -> Option<&'s GameObject> {
    let o = scene.get(*inst.objects.get(key)?)?;
    (o.prefab.as_deref() == Some(inst.prefab.as_str())).then_some(o)
}

fn is_marker(c: &Component) -> bool {
    c.kind() == PREFAB_INSTANCE_KIND
}

fn without_marker(components: &[Component]) -> Vec<Component> {
    components.iter().filter(|c| !is_marker(c)).cloned().collect()
}

/// Sets, adds or removes the `nth` component of `kind`; false if that does not fit.
fn set_nth_component(list: &mut Vec<Component>, kind: &str, nth: usize, component: Option<&Component>) -> bool {
    if component.is_some_and(|c| c.kind() != kind) {
        return false;
    }
    let of_kind: Vec<usize> = list.iter().enumerate().filter(|(_, c)| c.kind() == kind).map(|(i, _)| i).collect();
    match (of_kind.get(nth).copied(), component) {
        (Some(i), Some(c)) => list[i] = c.clone(),
        (Some(i), None) => {
            list.remove(i);
        }
        (None, Some(c)) if nth == of_kind.len() && list.len() < MAX_COMPONENTS => list.push(c.clone()),
        _ => return false,
    }
    true
}

/// Applies overrides to expanded objects. `key_of` turns an override's key into an object key.
/// Overrides naming objects the prefab no longer has are skipped. The first object (the root of
/// this expansion) is never removed.
fn apply_changes(objects: &mut Vec<PrefabObject>, overrides: &[PrefabOverride], key_of: impl Fn(&str) -> String) {
    let at: BTreeMap<String, usize> = objects.iter().enumerate().map(|(i, o)| (o.key.clone(), i)).collect();
    let root = objects.first().map(|o| o.key.clone());
    let mut removed = BTreeSet::new();
    for ov in overrides {
        let key = key_of(&ov.object);
        let Some(o) = at.get(&key).and_then(|&i| objects.get_mut(i)) else { continue };
        match &ov.change {
            PrefabChange::Name { name } => o.object.name = name.clone(),
            PrefabChange::Transform { transform } => {
                if transform.is_finite() {
                    o.object.transform = *transform;
                }
            }
            PrefabChange::Active { active } => o.object.active = *active,
            PrefabChange::Tags { tags } => o.object.tags = tags.clone(),
            PrefabChange::Component { kind, nth, component } => {
                set_nth_component(&mut o.object.components, kind, *nth, component.as_ref());
            }
            PrefabChange::Removed => {
                if Some(&key) != root.as_ref() {
                    removed.insert(key);
                }
            }
        }
    }
    if removed.is_empty() {
        return;
    }
    let mut children: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for o in objects.iter() {
        if let Some(p) = &o.parent {
            children.entry(p.as_str()).or_default().push(o.key.as_str());
        }
    }
    let mut gone: BTreeSet<String> = BTreeSet::new();
    let mut stack: Vec<String> = removed.into_iter().collect();
    while let Some(k) = stack.pop() {
        if Some(&k) == root.as_ref() || !gone.insert(k.clone()) {
            continue;
        }
        if let Some(kids) = children.get(k.as_str()) {
            stack.extend(kids.iter().map(|s| (*s).to_owned()));
        }
    }
    objects.retain(|o| !gone.contains(&o.key));
}

/// Orders expanded objects parents first (roots in list order, then each subtree).
fn order_hierarchy(objects: Vec<PrefabObject>) -> Vec<PrefabObject> {
    let keys: BTreeSet<&str> = objects.iter().map(|o| o.key.as_str()).collect();
    let mut children: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    let mut roots = Vec::new();
    for (i, o) in objects.iter().enumerate() {
        match o.parent.as_deref() {
            Some(p) if keys.contains(p) => children.entry(p).or_default().push(i),
            _ => roots.push(i),
        }
    }
    let mut order = Vec::with_capacity(objects.len());
    let mut seen = vec![false; objects.len()];
    let mut stack: Vec<usize> = roots.into_iter().rev().collect();
    while let Some(i) = stack.pop() {
        if seen.get(i).copied().unwrap_or(true) {
            continue;
        }
        seen[i] = true;
        order.push(i);
        if let Some(kids) = objects.get(i).and_then(|o| children.get(o.key.as_str())) {
            stack.extend(kids.iter().rev());
        }
    }
    order.extend((0..objects.len()).filter(|&i| !seen[i]));
    let mut slots: Vec<Option<PrefabObject>> = objects.into_iter().map(Some).collect();
    order.into_iter().filter_map(|i| slots.get_mut(i).and_then(Option::take)).collect()
}

/// For each override, the key as seen from outside a nested placeholder `key` whose prefab's root
/// had the key `inner_root`.
fn nested_key(placeholder: &str, inner_root: &str, rel: &str) -> String {
    let abs = format!("{placeholder}/{rel}");
    if abs == inner_root { placeholder.to_owned() } else { abs }
}

impl Prefab {
    /// Checks a prefab read from a file: unique ids, parents inside the prefab, no loops, finite
    /// numbers, sizes within bounds.
    pub fn validate(&self) -> Result<(), GameError> {
        if self.objects.len() > MAX_PREFAB_OBJECTS {
            return Err(GameError::TooManyObjects { max: MAX_PREFAB_OBJECTS });
        }
        crate::scene::validate_objects(&self.objects)
    }

    /// The root object (the first one).
    pub fn root(&self) -> Option<&GameObject> {
        self.objects.first()
    }
}

impl Game {
    /// The prefab with every nested prefab placed and every placeholder's overrides applied, in
    /// hierarchy order (the root first).
    pub fn expand_prefab(&self, name: &str) -> Result<Vec<PrefabObject>, GameError> {
        let mut stack = Vec::new();
        let out = self.expand_into(name, "", &mut stack, true)?;
        Ok(order_hierarchy(out))
    }

    fn expand_into(&self, name: &str, prefix: &str, stack: &mut Vec<String>, with_overrides: bool) -> Result<Vec<PrefabObject>, GameError> {
        if stack.iter().any(|n| n == name) {
            return Err(GameError::Invalid(format!("prefab {name:?} contains itself")));
        }
        if stack.len() >= MAX_PREFAB_NESTING {
            return Err(GameError::Invalid(format!("prefabs nest deeper than {MAX_PREFAB_NESTING} at {name:?}")));
        }
        let p = self.prefab(name).ok_or_else(|| GameError::NoPrefab(name.to_owned()))?;
        p.validate()?;
        let Some(root) = p.objects.first() else { return Err(GameError::Invalid(format!("prefab {name:?} is empty"))) };
        let root_id = root.id;
        stack.push(name.to_owned());
        let mut out: Vec<PrefabObject> = Vec::new();
        for o in &p.objects {
            let key = format!("{prefix}{}", o.id.0);
            let parent = if o.id == root_id { None } else { o.parent.map(|pid| format!("{prefix}{}", pid.0)) };
            match PrefabInstance::read(o)? {
                Some(nested) => {
                    let sub = self.expand_placeholder(o, &nested, &key, parent, stack, with_overrides)?;
                    out.extend(sub);
                }
                None => {
                    let mut object = o.clone();
                    object.components.retain(|c| !is_marker(c));
                    out.push(PrefabObject { key, parent, object });
                }
            }
            if out.len() > MAX_PREFAB_OBJECTS {
                return Err(GameError::TooManyObjects { max: MAX_PREFAB_OBJECTS });
            }
        }
        stack.pop();
        Ok(out)
    }

    /// The objects a nested placeholder stands for: the nested prefab, its root renamed to the
    /// placeholder's key and placed where the placeholder is.
    fn expand_placeholder(
        &self,
        placeholder: &GameObject,
        link: &PrefabInstance,
        key: &str,
        parent: Option<String>,
        stack: &mut Vec<String>,
        with_overrides: bool,
    ) -> Result<Vec<PrefabObject>, GameError> {
        let sub_prefix = format!("{key}/");
        let mut sub = self.expand_into(&link.prefab, &sub_prefix, stack, true)?;
        let Some(inner_root) = sub.first().map(|s| s.key.clone()) else { return Ok(sub) };
        for s in &mut sub {
            if s.key == inner_root {
                s.key = key.to_owned();
                s.parent = parent.clone();
                s.object.transform = placeholder.transform;
                s.object.name = placeholder.name.clone();
                s.object.active = s.object.active && placeholder.active;
            } else if s.parent.as_deref() == Some(inner_root.as_str()) {
                s.parent = Some(key.to_owned());
            }
        }
        if with_overrides {
            apply_changes(&mut sub, &link.overrides, |rel| nested_key(key, &inner_root, rel));
        }
        Ok(sub)
    }

    /// The prefab's root key after expansion (the root object's id as a decimal).
    fn root_key(&self, name: &str) -> Result<String, GameError> {
        let p = self.prefab(name).ok_or_else(|| GameError::NoPrefab(name.to_owned()))?;
        p.objects.first().map(|o| o.id.0.to_string()).ok_or_else(|| GameError::Invalid(format!("prefab {name:?} is empty")))
    }

    /// The op that places a new instance of `prefab` in `scene`, its root at `at` under `parent`;
    /// returns the new root's id with it.
    pub fn instantiate_op(&self, scene: &Scene, prefab: &str, at: Transform, parent: Option<ObjectId>) -> Result<(ObjectId, EditOp), GameError> {
        if !at.is_finite() {
            return Err(GameError::NotFinite { field: "transform" });
        }
        if let Some(p) = parent
            && scene.get(p).is_none()
        {
            return Err(GameError::NoObject(p));
        }
        let flat = self.expand_prefab(prefab)?;
        if scene.objects.len().saturating_add(flat.len()) > MAX_OBJECTS {
            return Err(GameError::TooManyObjects { max: MAX_OBJECTS });
        }
        let mut next = scene.next_id().0;
        let mut ids = BTreeMap::new();
        for f in &flat {
            ids.insert(f.key.clone(), ObjectId(next));
            next = next.checked_add(1).ok_or_else(|| GameError::Invalid("object ids are used up".into()))?;
        }
        let Some(root_key) = flat.first().map(|f| f.key.clone()) else { return Err(GameError::Invalid(format!("prefab {prefab:?} is empty"))) };
        let root_id = ids.get(&root_key).copied().unwrap_or(ObjectId(0));
        let mut ops = Vec::with_capacity(flat.len());
        for f in flat {
            let mut o = f.object;
            o.id = ids.get(&f.key).copied().unwrap_or(ObjectId(0));
            o.prefab = Some(prefab.to_owned());
            if f.key == root_key {
                o.parent = parent;
                o.transform = at;
                PrefabInstance { prefab: prefab.to_owned(), objects: ids.clone(), overrides: Vec::new() }.write(&mut o)?;
            } else {
                o.parent = f.parent.and_then(|k| ids.get(&k).copied());
            }
            ops.push(EditOp::AddObject { object: o, index: None });
        }
        Ok((root_id, EditOp::Batch { ops }))
    }

    fn instance_at(scene: &Scene, root: ObjectId) -> Result<(&GameObject, PrefabInstance), GameError> {
        let o = scene.get(root).ok_or(GameError::NoObject(root))?;
        let inst = PrefabInstance::read(o)?.ok_or_else(|| GameError::Invalid(format!("object {root:?} is not a prefab instance")))?;
        Ok((o, inst))
    }

    /// The overrides that describe how the instance at `root` differs from its prefab now.
    pub fn instance_overrides(&self, scene: &Scene, root: ObjectId) -> Result<Vec<PrefabOverride>, GameError> {
        let (_, inst) = Game::instance_at(scene, root)?;
        let expected = self.expand_prefab(&inst.prefab)?;
        let root_key = self.root_key(&inst.prefab)?;
        Ok(diff(&expected, &root_key, |k| linked(scene, &inst, k)))
    }

    /// The op that stores the instance's current differences from its prefab as its overrides.
    pub fn record_overrides_op(&self, scene: &Scene, root: ObjectId) -> Result<EditOp, GameError> {
        let (o, mut inst) = Game::instance_at(scene, root)?;
        inst.overrides = self.instance_overrides(scene, root)?;
        let mut new_root = o.clone();
        inst.write(&mut new_root)?;
        Ok(EditOp::SetObject { object: new_root })
    }

    /// The op that rebuilds the instance at `root` from its prefab as it is now, keeping its
    /// overrides (after the prefab changed). Objects the instance added stay.
    pub fn sync_instance_op(&self, scene: &Scene, root: ObjectId) -> Result<EditOp, GameError> {
        self.rebuild_op(scene, root, false)
    }

    /// The op that rebuilds the instance at `root` from its prefab with no overrides. Objects the
    /// instance added stay; its placement (root transform and parent) stays.
    pub fn revert_instance_op(&self, scene: &Scene, root: ObjectId) -> Result<EditOp, GameError> {
        self.rebuild_op(scene, root, true)
    }

    fn rebuild_op(&self, scene: &Scene, root: ObjectId, revert: bool) -> Result<EditOp, GameError> {
        let (root_obj, inst) = Game::instance_at(scene, root)?;
        let mut target = self.expand_prefab(&inst.prefab)?;
        let overrides = if revert { Vec::new() } else { inst.overrides.clone() };
        apply_changes(&mut target, &overrides, str::to_owned);
        let Some(root_key) = target.first().map(|t| t.key.clone()) else { return Ok(EditOp::Batch { ops: Vec::new() }) };
        let (root_parent, root_transform) = (root_obj.parent, root_obj.transform);
        let mut work = scene.clone();
        let mut ops = Vec::new();
        let mut ids: BTreeMap<String, ObjectId> = BTreeMap::new();
        for t in &target {
            let existing = if t.key == root_key { Some(root) } else { linked(&work, &inst, &t.key).map(|o| o.id) };
            let mut o = t.object.clone();
            o.prefab = Some(inst.prefab.clone());
            if t.key == root_key {
                o.parent = root_parent;
                o.transform = root_transform;
            } else {
                o.parent = t.parent.as_ref().and_then(|k| ids.get(k).copied());
            }
            match existing {
                Some(id) => {
                    o.id = id;
                    ids.insert(t.key.clone(), id);
                    if t.key == root_key {
                        // The link is written last, once every id is known.
                        if let Some(marker) = work.get(id).and_then(|w| w.component(PREFAB_INSTANCE_KIND)).cloned() {
                            o.components.push(marker);
                        }
                    }
                    if work.get(id) != Some(&o) {
                        step(EditOp::SetObject { object: o }, &mut work, &mut ops)?;
                    }
                }
                None => {
                    let id = work.next_id();
                    o.id = id;
                    ids.insert(t.key.clone(), id);
                    step(EditOp::AddObject { object: o, index: None }, &mut work, &mut ops)?;
                }
            }
        }
        let keep: BTreeSet<ObjectId> = ids.values().copied().collect();
        for id in inst.objects.values() {
            if !keep.contains(id) && work.get(*id).is_some_and(|o| o.prefab.as_deref() == Some(inst.prefab.as_str())) {
                step(EditOp::RemoveObject { id: *id }, &mut work, &mut ops)?;
            }
        }
        let link = PrefabInstance { prefab: inst.prefab.clone(), objects: ids, overrides };
        let mut new_root = work.get(root).cloned().ok_or(GameError::NoObject(root))?;
        link.write(&mut new_root)?;
        if work.get(root) != Some(&new_root) {
            step(EditOp::SetObject { object: new_root }, &mut work, &mut ops)?;
        }
        Ok(EditOp::Batch { ops })
    }

    /// The op that syncs every prefab instance in `scene` (after prefabs changed). Instances whose
    /// prefab is missing or broken are left as they are.
    pub fn sync_all_op(&self, scene: &Scene) -> Result<EditOp, GameError> {
        let mut work = scene.clone();
        let mut ops = Vec::new();
        let roots: Vec<ObjectId> = scene.with_component(PREFAB_INSTANCE_KIND).map(|o| o.id).collect();
        for root in roots {
            if work.get(root).is_none() {
                continue;
            }
            let Ok(op) = self.sync_instance_op(&work, root) else { continue };
            if op.is_empty() {
                continue;
            }
            op.apply(&mut work)?;
            ops.push(op);
        }
        Ok(EditOp::Batch { ops })
    }

    /// The op that writes the instance at `root` in scene `scene_name` back into its prefab (its
    /// changes become the prefab's, objects it added join the prefab, objects it removed leave
    /// it) and then syncs every instance in every scene.
    ///
    /// Objects added under an object of a nested prefab join the outer prefab under that nested
    /// prefab's placeholder. Changes inside a nested prefab become the placeholder's overrides.
    pub fn apply_instance_op(&self, scene_name: &str, root: ObjectId) -> Result<GameOp, GameError> {
        let scene = self.scene(scene_name).ok_or_else(|| GameError::NoScene(scene_name.to_owned()))?;
        let (_, inst) = Game::instance_at(scene, root)?;
        let prefab = self.prefab(&inst.prefab).ok_or_else(|| GameError::NoPrefab(inst.prefab.clone()))?;
        let Some(prefab_root) = prefab.objects.first() else { return Err(GameError::Invalid(format!("prefab {:?} is empty", prefab.name))) };
        let actual = |k: &str| linked(scene, &inst, k);
        let key_of_id: BTreeMap<ObjectId, &str> = inst.objects.iter().map(|(k, id)| (*id, k.as_str())).collect();
        // The prefab-local id an object of the instance stands for: its own for a top-level key,
        // the placeholder's for an object inside a nested prefab.
        let local_of = |id: ObjectId| -> Option<ObjectId> {
            let k = key_of_id.get(&id)?;
            let top = k.split('/').next()?;
            top.parse::<u64>().ok().map(ObjectId)
        };

        let mut dropped: BTreeSet<ObjectId> = BTreeSet::new();
        let mut objects: Vec<GameObject> = Vec::with_capacity(prefab.objects.len());
        let mut stack = vec![prefab.name.clone()];
        for o in &prefab.objects {
            let key = o.id.0.to_string();
            let is_root = o.id == prefab_root.id;
            let Some(a) = actual(&key) else {
                dropped.insert(o.id);
                continue;
            };
            let mut new = o.clone();
            new.name = a.name.clone();
            new.active = a.active;
            if !is_root {
                new.transform = a.transform;
                if let Some(p) = a.parent.and_then(local_of)
                    && p != o.id
                {
                    new.parent = Some(p);
                }
            }
            match PrefabInstance::read(o)? {
                Some(mut link) => {
                    // A nested prefab: what differs from it becomes the placeholder's overrides.
                    let parent_key = o.parent.map(|p| p.0.to_string());
                    let expected = self.expand_placeholder(o, &link, &key, parent_key, &mut stack, false)?;
                    let inner_root = self.root_key(&link.prefab)?;
                    let mut ovs = diff(&expected, &key, actual);
                    for ov in &mut ovs {
                        ov.object = if ov.object == key {
                            inner_root.clone()
                        } else {
                            ov.object.strip_prefix(&format!("{key}/")).unwrap_or(&ov.object).to_owned()
                        };
                        // The placeholder's own name is the nested root's.
                        if ov.object == inner_root && matches!(ov.change, PrefabChange::Name { .. }) {
                            ov.object = String::new();
                        }
                    }
                    ovs.retain(|ov| !ov.object.is_empty());
                    link.overrides = ovs;
                    link.objects.clear();
                    link.write(&mut new)?;
                }
                None => {
                    new.tags = a.tags.clone();
                    new.components = without_marker(&a.components);
                }
            }
            objects.push(new);
        }
        // Objects under dropped ones go too.
        loop {
            let before = dropped.len();
            for o in &objects {
                if o.parent.is_some_and(|p| dropped.contains(&p)) {
                    dropped.insert(o.id);
                }
            }
            if dropped.len() == before {
                break;
            }
        }
        objects.retain(|o| !dropped.contains(&o.id));

        // Objects the instance added: anything under the root not linked to the prefab.
        let index = scene.index();
        let mut next_local = prefab.objects.iter().map(|o| o.id.0).max().unwrap_or(0);
        let mut added: BTreeMap<String, ObjectId> = BTreeMap::new();
        let mut new_local: BTreeMap<ObjectId, ObjectId> = BTreeMap::new();
        let mut walk: Vec<ObjectId> = index.children(root).iter().rev().copied().collect();
        while let Some(id) = walk.pop() {
            let Some(a) = scene.get(id) else { continue };
            if key_of_id.contains_key(&id) {
                walk.extend(index.children(id).iter().rev());
                continue;
            }
            next_local = next_local.checked_add(1).ok_or_else(|| GameError::Invalid("prefab ids are used up".into()))?;
            let local = ObjectId(next_local);
            new_local.insert(id, local);
            added.insert(local.0.to_string(), id);
            let mut new = a.clone();
            new.id = local;
            new.prefab = None;
            new.parent = a.parent.and_then(|p| new_local.get(&p).copied().or_else(|| local_of(p)));
            match PrefabInstance::read(a)? {
                Some(mut link) => {
                    // A prefab placed inside the instance becomes a nested placeholder.
                    link.objects.clear();
                    link.write(&mut new)?;
                }
                None => walk.extend(index.children(id).iter().rev()),
            }
            objects.push(new);
        }
        let new_prefab = Prefab { name: prefab.name.clone(), objects };
        new_prefab.validate()?;

        let mut work = self.clone();
        let mut ops = Vec::new();
        let first = GameOp::SetPrefab { prefab: new_prefab };
        first.apply(&mut work)?;
        ops.push(first);
        // The applied instance owns what it added and has no overrides left.
        if let Some(s) = work.scene(scene_name)
            && let Some(o) = s.get(root)
        {
            let mut new_root = o.clone();
            let mut link = inst.clone();
            let mut edits = Vec::new();
            for id in added.values() {
                if let Some(a) = s.get(*id)
                    && a.prefab.as_deref() != Some(inst.prefab.as_str())
                {
                    let mut joined = a.clone();
                    joined.prefab = Some(inst.prefab.clone());
                    edits.push(EditOp::SetObject { object: joined });
                }
            }
            link.objects.extend(added);
            link.overrides.clear();
            link.write(&mut new_root)?;
            edits.push(EditOp::SetObject { object: new_root });
            let op = GameOp::scene(scene_name, EditOp::Batch { ops: edits });
            op.apply(&mut work)?;
            ops.push(op);
        }
        let names: Vec<String> = work.scenes.iter().map(|s| s.name.clone()).collect();
        for name in names {
            let Some(s) = work.scene(&name) else { continue };
            let edit = work.sync_all_op(s)?;
            if edit.is_empty() {
                continue;
            }
            let op = GameOp::scene(name, edit);
            op.apply(&mut work)?;
            ops.push(op);
        }
        Ok(GameOp::Batch { ops })
    }
}

/// What `actual` changed from `expected` (both keyed; the root's transform is not compared).
fn diff<'a>(expected: &[PrefabObject], root_key: &str, actual: impl Fn(&str) -> Option<&'a GameObject>) -> Vec<PrefabOverride> {
    let mut out = Vec::new();
    let mut removed: BTreeSet<&str> = BTreeSet::new();
    for e in expected {
        let push = |out: &mut Vec<PrefabOverride>, change| out.push(PrefabOverride { object: e.key.clone(), change });
        let Some(a) = actual(&e.key) else {
            if e.key != root_key && !e.parent.as_deref().is_some_and(|p| removed.contains(p)) {
                push(&mut out, PrefabChange::Removed);
            }
            removed.insert(e.key.as_str());
            continue;
        };
        let x = &e.object;
        if a.name != x.name {
            push(&mut out, PrefabChange::Name { name: a.name.clone() });
        }
        if e.key != root_key && a.transform != x.transform {
            push(&mut out, PrefabChange::Transform { transform: a.transform });
        }
        if a.active != x.active {
            push(&mut out, PrefabChange::Active { active: a.active });
        }
        if a.tags != x.tags {
            push(&mut out, PrefabChange::Tags { tags: a.tags.clone() });
        }
        let xc = without_marker(&x.components);
        let ac = without_marker(&a.components);
        let mut kinds: Vec<&str> = Vec::new();
        for c in xc.iter().chain(ac.iter()) {
            if !kinds.contains(&c.kind()) {
                kinds.push(c.kind());
            }
        }
        for kind in kinds {
            let xs: Vec<&Component> = xc.iter().filter(|c| c.kind() == kind).collect();
            let as_: Vec<&Component> = ac.iter().filter(|c| c.kind() == kind).collect();
            let common = xs.len().min(as_.len());
            for n in 0..common {
                if xs[n] != as_[n] {
                    push(&mut out, PrefabChange::Component { kind: kind.to_owned(), nth: n, component: Some(as_[n].clone()) });
                }
            }
            // Additions in order; removals from the last, so each `nth` still names its component.
            for (n, c) in as_.iter().enumerate().skip(common) {
                push(&mut out, PrefabChange::Component { kind: kind.to_owned(), nth: n, component: Some((*c).clone()) });
            }
            for n in (common..xs.len()).rev() {
                push(&mut out, PrefabChange::Component { kind: kind.to_owned(), nth: n, component: None });
            }
        }
    }
    out
}

impl Scene {
    /// Places a new instance of a prefab of `game`; returns its root.
    pub fn instantiate(&mut self, game: &Game, prefab: &str, at: Transform, parent: Option<ObjectId>) -> Result<ObjectId, GameError> {
        let (root, op) = game.instantiate_op(self, prefab, at, parent)?;
        op.apply(self)?;
        Ok(root)
    }

    /// Stores the instance's differences from its prefab as its overrides.
    pub fn record_overrides(&mut self, game: &Game, root: ObjectId) -> Result<(), GameError> {
        game.record_overrides_op(self, root)?.apply(self).map(|_| ())
    }

    /// Rebuilds the instance from its prefab, keeping its overrides.
    pub fn sync_instance(&mut self, game: &Game, root: ObjectId) -> Result<(), GameError> {
        game.sync_instance_op(self, root)?.apply(self).map(|_| ())
    }

    /// Rebuilds the instance from its prefab, dropping its overrides.
    pub fn revert_instance(&mut self, game: &Game, root: ObjectId) -> Result<(), GameError> {
        game.revert_instance_op(self, root)?.apply(self).map(|_| ())
    }

    /// The roots of prefab instances, in list order.
    pub fn instance_roots(&self) -> impl Iterator<Item = &GameObject> {
        self.with_component(PREFAB_INSTANCE_KIND)
    }
}
