//! Edit operations on a [`Game`] and their inverses.
//!
//! This module is the session's adapter to the data model: the rest of the crate only calls
//! [`apply`] and treats [`EditOp`] as an opaque, serialisable value. When `game-core` grows its
//! own edit operations, this module's body changes to wrap them and nothing else in the crate has
//! to (see docs/game-engine/wiki/session.md, "Needs from others").
//!
//! Every operation is checked before it changes anything, or rolled back if a later check fails,
//! so a refused operation leaves the game exactly as it was. [`apply`] returns the inverse: the
//! operation that undoes what was just done.
use std::collections::BTreeSet;
use std::mem;

use serde::{Deserialize, Serialize};
use solidcraft_game_core::{Component, Game, GameError, GameObject, InputMap, MAX_COMPONENTS, ObjectId, Prefab, Scene, SceneSettings, Transform};

use crate::SessionError;

/// The longest object, scene or prefab name, or tag, in characters.
pub const MAX_NAME_CHARS: usize = 256;
/// The most tags an object may carry.
pub const MAX_TAGS: usize = 64;
/// The most operations one batch may hold (nested batches count their own operations).
pub const MAX_BATCH_OPS: usize = 4096;
/// The deepest nesting of batches.
pub const MAX_BATCH_DEPTH: usize = 4;
/// The most scenes, and the most prefabs, one game may hold.
pub const MAX_SCENES: usize = 1024;

/// Where the objects an operation touches live: a scene (Scene Editor) or a prefab
/// (GameObject Editor).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "in", content = "name", rename_all = "snake_case")]
pub enum Target {
    Scene(String),
    Prefab(String),
}

/// One undoable change to the game.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum EditOp {
    /// Appends an object (its parent, if any, must exist).
    AddObject {
        target: Target,
        object: GameObject,
    },
    /// Puts objects back at their list positions, in ascending order (the inverse of a removal).
    InsertObjects {
        target: Target,
        objects: Vec<(usize, GameObject)>,
    },
    /// Removes an object and everything under it.
    RemoveObject {
        target: Target,
        id: ObjectId,
    },
    SetTransform {
        target: Target,
        id: ObjectId,
        transform: Transform,
    },
    SetName {
        target: Target,
        id: ObjectId,
        name: String,
    },
    /// Moves an object under another (`None`: to the root), keeping its local transform.
    SetParent {
        target: Target,
        id: ObjectId,
        parent: Option<ObjectId>,
    },
    SetActive {
        target: Target,
        id: ObjectId,
        active: bool,
    },
    SetTags {
        target: Target,
        id: ObjectId,
        tags: Vec<String>,
    },
    /// Inserts a component at `index` (`None`: at the end).
    AddComponent {
        target: Target,
        id: ObjectId,
        index: Option<usize>,
        component: Component,
    },
    RemoveComponent {
        target: Target,
        id: ObjectId,
        index: usize,
    },
    SetComponent {
        target: Target,
        id: ObjectId,
        index: usize,
        component: Component,
    },
    /// Adds a scene at `index` (`None`: at the end).
    AddScene {
        scene: Scene,
        index: Option<usize>,
    },
    RemoveScene {
        name: String,
    },
    SetSceneSettings {
        scene: String,
        settings: SceneSettings,
    },
    SetStartScene {
        name: String,
    },
    /// Adds a prefab at `index` (`None`: at the end).
    AddPrefab {
        prefab: Prefab,
        index: Option<usize>,
    },
    RemovePrefab {
        name: String,
    },
    SetInputMap {
        input: InputMap,
    },
    /// Several operations as one undo step; all of them happen or none does.
    Batch {
        label: String,
        ops: Vec<EditOp>,
    },
}

impl EditOp {
    /// A short name for undo menus and logs.
    pub fn label(&self) -> &str {
        match self {
            EditOp::AddObject { .. } => "add object",
            EditOp::InsertObjects { .. } => "restore objects",
            EditOp::RemoveObject { .. } => "remove object",
            EditOp::SetTransform { .. } => "move object",
            EditOp::SetName { .. } => "rename object",
            EditOp::SetParent { .. } => "reparent object",
            EditOp::SetActive { .. } => "set active",
            EditOp::SetTags { .. } => "set tags",
            EditOp::AddComponent { .. } => "add component",
            EditOp::RemoveComponent { .. } => "remove component",
            EditOp::SetComponent { .. } => "edit component",
            EditOp::AddScene { .. } => "add scene",
            EditOp::RemoveScene { .. } => "remove scene",
            EditOp::SetSceneSettings { .. } => "scene settings",
            EditOp::SetStartScene { .. } => "start scene",
            EditOp::AddPrefab { .. } => "add prefab",
            EditOp::RemovePrefab { .. } => "remove prefab",
            EditOp::SetInputMap { .. } => "input map",
            EditOp::Batch { label, .. } => label,
        }
    }

    /// The scene or prefab this operation's objects live in, if it touches objects.
    pub fn target(&self) -> Option<&Target> {
        match self {
            EditOp::AddObject { target, .. }
            | EditOp::InsertObjects { target, .. }
            | EditOp::RemoveObject { target, .. }
            | EditOp::SetTransform { target, .. }
            | EditOp::SetName { target, .. }
            | EditOp::SetParent { target, .. }
            | EditOp::SetActive { target, .. }
            | EditOp::SetTags { target, .. }
            | EditOp::AddComponent { target, .. }
            | EditOp::RemoveComponent { target, .. }
            | EditOp::SetComponent { target, .. } => Some(target),
            _ => None,
        }
    }

    /// Checks sizes that do not need the game: batch length and depth, name lengths.
    pub fn check_shape(&self) -> Result<(), SessionError> {
        let mut count = 0;
        self.check_shape_at(0, &mut count)
    }

    fn check_shape_at(&self, depth: usize, count: &mut usize) -> Result<(), SessionError> {
        *count += 1;
        if *count > MAX_BATCH_OPS {
            return Err(SessionError::TooLarge(format!("more than {MAX_BATCH_OPS} operations in one edit")));
        }
        match self {
            EditOp::Batch { label, ops } => {
                if depth >= MAX_BATCH_DEPTH {
                    return Err(SessionError::TooLarge(format!("batches nested deeper than {MAX_BATCH_DEPTH}")));
                }
                check_name(label)?;
                for op in ops {
                    op.check_shape_at(depth + 1, count)?;
                }
                Ok(())
            }
            EditOp::InsertObjects { objects, .. } if objects.len() > MAX_BATCH_OPS * 16 => {
                Err(SessionError::TooLarge("too many objects in one insertion".into()))
            }
            EditOp::SetName { name, .. } | EditOp::RemoveScene { name } | EditOp::RemovePrefab { name } | EditOp::SetStartScene { name } => {
                check_name(name)
            }
            EditOp::SetTags { tags, .. } => check_tags(tags),
            _ => Ok(()),
        }
    }
}

fn check_name(name: &str) -> Result<(), SessionError> {
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(SessionError::TooLarge(format!("a name longer than {MAX_NAME_CHARS} characters")));
    }
    Ok(())
}

fn check_tags(tags: &[String]) -> Result<(), SessionError> {
    if tags.len() > MAX_TAGS {
        return Err(SessionError::TooLarge(format!("more than {MAX_TAGS} tags")));
    }
    tags.iter().try_for_each(|t| check_name(t))
}

fn check_object(object: &GameObject) -> Result<(), SessionError> {
    check_name(&object.name)?;
    check_tags(&object.tags)?;
    if object.components.len() > MAX_COMPONENTS {
        return Err(GameError::TooManyComponents(object.id, MAX_COMPONENTS).into());
    }
    if !object.transform.is_finite() {
        return Err(GameError::NotFinite { field: "transform" }.into());
    }
    Ok(())
}

fn check_settings(settings: &SceneSettings) -> Result<(), SessionError> {
    if !settings.gravity.iter().all(|v| v.is_finite()) || !settings.ambient.iter().all(|v| v.is_finite()) {
        return Err(GameError::NotFinite { field: "scene settings" }.into());
    }
    if !(settings.fixed_dt > 0.0 && settings.fixed_dt <= 1.0) {
        return Err(GameError::Invalid("the fixed step must be more than 0 and at most 1 second".into()).into());
    }
    Ok(())
}

/// Applies `op` to `game` and returns its inverse. On an error the game is unchanged.
pub fn apply(game: &mut Game, op: EditOp) -> Result<EditOp, SessionError> {
    op.check_shape()?;
    apply_checked(game, op)
}

fn apply_checked(game: &mut Game, op: EditOp) -> Result<EditOp, SessionError> {
    match op {
        EditOp::Batch { label, ops } => {
            let mut inverses = Vec::with_capacity(ops.len());
            for op in ops {
                match apply_checked(game, op) {
                    Ok(inv) => inverses.push(inv),
                    Err(e) => {
                        // Roll back what this batch already did, newest first.
                        for inv in inverses.into_iter().rev() {
                            // An inverse of an operation that just succeeded applies; if it
                            // somehow does not, there is nothing better to do than go on.
                            let _ = apply_checked(game, inv);
                        }
                        return Err(e);
                    }
                }
            }
            inverses.reverse();
            Ok(EditOp::Batch { label, ops: inverses })
        }
        EditOp::AddScene { scene, index } => {
            if game.scenes.len() >= MAX_SCENES {
                return Err(SessionError::TooLarge(format!("more than {MAX_SCENES} scenes")));
            }
            check_name(&scene.name)?;
            if game.scene(&scene.name).is_some() {
                return Err(GameError::Invalid(format!("a scene named {:?} already exists", scene.name)).into());
            }
            scene.validate()?;
            check_settings(&scene.settings)?;
            scene.objects.iter().try_for_each(check_object)?;
            let name = scene.name.clone();
            let at = index.unwrap_or(game.scenes.len()).min(game.scenes.len());
            game.scenes.insert(at, scene);
            Ok(EditOp::RemoveScene { name })
        }
        EditOp::RemoveScene { name } => {
            let at = game.scenes.iter().position(|s| s.name == name).ok_or_else(|| GameError::NoScene(name.clone()))?;
            if game.start_scene == name {
                return Err(GameError::Invalid(format!("{name:?} is the start scene; choose another start scene first")).into());
            }
            let scene = game.scenes.remove(at);
            Ok(EditOp::AddScene { scene, index: Some(at) })
        }
        EditOp::SetSceneSettings { scene, settings } => {
            check_settings(&settings)?;
            let s = game.scenes.iter_mut().find(|s| s.name == scene).ok_or_else(|| GameError::NoScene(scene.clone()))?;
            let old = mem::replace(&mut s.settings, settings);
            Ok(EditOp::SetSceneSettings { scene, settings: old })
        }
        EditOp::SetStartScene { name } => {
            if !name.is_empty() && game.scene(&name).is_none() {
                return Err(GameError::NoScene(name).into());
            }
            let old = mem::replace(&mut game.start_scene, name);
            Ok(EditOp::SetStartScene { name: old })
        }
        EditOp::AddPrefab { prefab, index } => {
            if game.prefabs.len() >= MAX_SCENES {
                return Err(SessionError::TooLarge(format!("more than {MAX_SCENES} prefabs")));
            }
            check_name(&prefab.name)?;
            if game.prefab(&prefab.name).is_some() {
                return Err(GameError::Invalid(format!("a prefab named {:?} already exists", prefab.name)).into());
            }
            Scene { objects: prefab.objects.clone(), ..Scene::default() }.validate()?;
            prefab.objects.iter().try_for_each(check_object)?;
            let name = prefab.name.clone();
            let at = index.unwrap_or(game.prefabs.len()).min(game.prefabs.len());
            game.prefabs.insert(at, prefab);
            Ok(EditOp::RemovePrefab { name })
        }
        EditOp::RemovePrefab { name } => {
            let at = game.prefabs.iter().position(|p| p.name == name).ok_or_else(|| GameError::NoPrefab(name.clone()))?;
            let prefab = game.prefabs.remove(at);
            Ok(EditOp::AddPrefab { prefab, index: Some(at) })
        }
        EditOp::SetInputMap { input } => {
            if input.actions.len() > MAX_BATCH_OPS {
                return Err(SessionError::TooLarge("too many input actions".into()));
            }
            let old = mem::replace(&mut game.input, input);
            Ok(EditOp::SetInputMap { input: old })
        }
        other => with_objects(game, other),
    }
}

/// Runs an object operation on its scene's or prefab's object list. A prefab's objects are
/// lent to a scene for the duration, so both get the same checks.
fn with_objects(game: &mut Game, op: EditOp) -> Result<EditOp, SessionError> {
    let Some(target) = op.target().cloned() else {
        return Err(GameError::Invalid(format!("{} is not an object operation", op.label())).into());
    };
    match &target {
        Target::Scene(name) => {
            let scene = game.scenes.iter_mut().find(|s| &s.name == name).ok_or_else(|| GameError::NoScene(name.clone()))?;
            object_op(scene, op)
        }
        Target::Prefab(name) => {
            let prefab = game.prefabs.iter_mut().find(|p| &p.name == name).ok_or_else(|| GameError::NoPrefab(name.clone()))?;
            let mut lent = Scene { objects: mem::take(&mut prefab.objects), ..Scene::default() };
            let result = object_op(&mut lent, op);
            prefab.objects = lent.objects;
            result
        }
    }
}

fn object_mut(scene: &mut Scene, id: ObjectId) -> Result<&mut GameObject, SessionError> {
    scene.get_mut(id).ok_or(SessionError::Game(GameError::NoObject(id)))
}

fn object_op(scene: &mut Scene, op: EditOp) -> Result<EditOp, SessionError> {
    match op {
        EditOp::AddObject { target, object } => {
            check_object(&object)?;
            let id = scene.add(object)?;
            Ok(EditOp::RemoveObject { target, id })
        }
        EditOp::InsertObjects { target, objects } => {
            let mut inserted = Vec::with_capacity(objects.len());
            let mut last = None;
            for (at, object) in &objects {
                if last.is_some_and(|l| *at <= l) {
                    return Err(GameError::Invalid("objects to insert are not in ascending order".into()).into());
                }
                last = Some(*at);
                check_object(object)?;
                if scene.get(object.id).is_some() || inserted.contains(&object.id) {
                    return Err(GameError::DuplicateId(object.id).into());
                }
                inserted.push(object.id);
            }
            if scene.objects.len().saturating_add(objects.len()) > solidcraft_game_core::MAX_OBJECTS {
                return Err(GameError::TooManyObjects { max: solidcraft_game_core::MAX_OBJECTS }.into());
            }
            for (at, object) in objects {
                let at = at.min(scene.objects.len());
                scene.objects.insert(at, object);
            }
            if let Err(e) = scene.validate() {
                scene.objects.retain(|o| !inserted.contains(&o.id));
                return Err(e.into());
            }
            // A removal's inverse restores one subtree, whose root undoes it all; other sets
            // are undone root by root.
            let roots: Vec<ObjectId> =
                inserted.iter().copied().filter(|id| scene.get(*id).and_then(|o| o.parent).is_none_or(|p| !inserted.contains(&p))).collect();
            if let [root] = roots.as_slice() {
                return Ok(EditOp::RemoveObject { target, id: *root });
            }
            let ops = roots.into_iter().map(|id| EditOp::RemoveObject { target: target.clone(), id }).collect();
            Ok(EditOp::Batch { label: "remove objects".into(), ops })
        }
        EditOp::RemoveObject { target, id } => {
            if scene.get(id).is_none() {
                return Err(GameError::NoObject(id).into());
            }
            let gone = subtree(scene, id);
            let objects: Vec<(usize, GameObject)> =
                scene.objects.iter().enumerate().filter(|(_, o)| gone.contains(&o.id)).map(|(i, o)| (i, o.clone())).collect();
            scene.objects.retain(|o| !gone.contains(&o.id));
            Ok(EditOp::InsertObjects { target, objects })
        }
        EditOp::SetTransform { target, id, transform } => {
            if !transform.is_finite() {
                return Err(GameError::NotFinite { field: "transform" }.into());
            }
            let o = object_mut(scene, id)?;
            let old = mem::replace(&mut o.transform, transform);
            Ok(EditOp::SetTransform { target, id, transform: old })
        }
        EditOp::SetName { target, id, name } => {
            let o = object_mut(scene, id)?;
            let old = mem::replace(&mut o.name, name);
            Ok(EditOp::SetName { target, id, name: old })
        }
        EditOp::SetParent { target, id, parent } => {
            let old = scene.get(id).ok_or(GameError::NoObject(id))?.parent;
            scene.set_parent(id, parent)?;
            Ok(EditOp::SetParent { target, id, parent: old })
        }
        EditOp::SetActive { target, id, active } => {
            let o = object_mut(scene, id)?;
            let old = mem::replace(&mut o.active, active);
            Ok(EditOp::SetActive { target, id, active: old })
        }
        EditOp::SetTags { target, id, tags } => {
            let o = object_mut(scene, id)?;
            let old = mem::replace(&mut o.tags, tags);
            Ok(EditOp::SetTags { target, id, tags: old })
        }
        EditOp::AddComponent { target, id, index, component } => {
            let o = object_mut(scene, id)?;
            if o.components.len() >= MAX_COMPONENTS {
                return Err(GameError::TooManyComponents(id, MAX_COMPONENTS).into());
            }
            let at = index.unwrap_or(o.components.len()).min(o.components.len());
            o.components.insert(at, component);
            Ok(EditOp::RemoveComponent { target, id, index: at })
        }
        EditOp::RemoveComponent { target, id, index } => {
            let o = object_mut(scene, id)?;
            if index >= o.components.len() {
                return Err(GameError::Invalid(format!("object {id:?} has no component {index}")).into());
            }
            let component = o.components.remove(index);
            Ok(EditOp::AddComponent { target, id, index: Some(index), component })
        }
        EditOp::SetComponent { target, id, index, component } => {
            let o = object_mut(scene, id)?;
            let slot = o.components.get_mut(index).ok_or_else(|| GameError::Invalid(format!("object {id:?} has no component {index}")))?;
            let old = mem::replace(slot, component);
            Ok(EditOp::SetComponent { target, id, index, component: old })
        }
        other => Err(GameError::Invalid(format!("{} is not an object operation", other.label())).into()),
    }
}

/// The object and everything under it.
fn subtree(scene: &Scene, id: ObjectId) -> BTreeSet<ObjectId> {
    let mut gone = BTreeSet::from([id]);
    loop {
        let before = gone.len();
        for o in &scene.objects {
            if o.parent.is_some_and(|p| gone.contains(&p)) {
                gone.insert(o.id);
            }
        }
        if gone.len() == before {
            return gone;
        }
    }
}

/// Whether `target` names a scene or prefab that exists in `game`.
pub fn target_exists(game: &Game, target: &Target) -> bool {
    match target {
        Target::Scene(name) => game.scene(name).is_some(),
        Target::Prefab(name) => game.prefab(name).is_some(),
    }
}

/// Answers "does this object exist" for many objects at once, indexing each scene or prefab
/// once (a selection of thousands must not scan the scene thousands of times).
pub struct ObjectIndex<'a> {
    game: &'a Game,
    ids: std::collections::BTreeMap<Target, BTreeSet<ObjectId>>,
}

impl<'a> ObjectIndex<'a> {
    pub fn new(game: &'a Game) -> Self {
        ObjectIndex { game, ids: std::collections::BTreeMap::new() }
    }

    pub fn contains(&mut self, target: &Target, id: ObjectId) -> bool {
        if !self.ids.contains_key(target) {
            let objects = match target {
                Target::Scene(name) => self.game.scene(name).map(|s| &s.objects),
                Target::Prefab(name) => self.game.prefab(name).map(|p| &p.objects),
            };
            let set = objects.map(|o| o.iter().map(|o| o.id).collect()).unwrap_or_default();
            self.ids.insert(target.clone(), set);
        }
        self.ids.get(target).is_some_and(|s| s.contains(&id))
    }
}

/// Whether the object exists in that scene or prefab.
pub fn object_exists(game: &Game, target: &Target, id: ObjectId) -> bool {
    match target {
        Target::Scene(name) => game.scene(name).is_some_and(|s| s.get(id).is_some()),
        Target::Prefab(name) => game.prefab(name).is_some_and(|p| p.objects.iter().any(|o| o.id == id)),
    }
}
