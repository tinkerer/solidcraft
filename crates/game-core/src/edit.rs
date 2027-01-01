//! Edits as data. Every change the editors make to a game is an [`EditOp`] (on one scene) or a
//! [`GameOp`] (on the whole game: prefabs, scenes, input). Applying one returns its inverse, so
//! undo is "apply the inverse" and redo is "apply the inverse's inverse". They serialise to JSON
//! (tagged by `op`), which is what the editor session sends between windows.
//!
//! An op either applies whole or not at all: a refused op (or a [`EditOp::Batch`] with one
//! refused step) leaves the scene as it was.
use serde::{Deserialize, Serialize};

use crate::{
    Component, Game, GameError, GameObject, InputMap, MAX_COMPONENTS, MAX_DEPTH, MAX_OBJECTS, ObjectId, Prefab, Scene, SceneSettings, Transform,
};

/// The most steps [`EditHistory`] keeps by default.
pub const DEFAULT_HISTORY_LIMIT: usize = 500;

/// One undoable change to a scene.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum EditOp {
    /// Adds an object (its parent must exist) at `index` in the object list (default: the end).
    AddObject {
        object: GameObject,
        #[serde(default)]
        index: Option<usize>,
    },
    /// Removes an object and everything under it.
    RemoveObject {
        id: ObjectId,
    },
    /// Puts removed objects back at their list positions (the inverse of `remove_object`).
    RestoreObjects {
        objects: Vec<(usize, GameObject)>,
    },
    /// Replaces an object wholesale (same id).
    SetObject {
        object: GameObject,
    },
    SetTransform {
        id: ObjectId,
        transform: Transform,
    },
    /// Sets, adds or (with no `component`) removes the `nth` component of `kind` on an object.
    /// Setting one past the last of that kind adds it at the end.
    SetComponent {
        id: ObjectId,
        kind: String,
        #[serde(default)]
        nth: usize,
        #[serde(default)]
        component: Option<Component>,
    },
    /// Inserts a component at a position in the object's list.
    InsertComponent {
        id: ObjectId,
        index: usize,
        component: Component,
    },
    /// Removes the component at a position in the object's list.
    RemoveComponent {
        id: ObjectId,
        index: usize,
    },
    /// Moves an object under another (`None`: to the root), keeping its local transform.
    Reparent {
        id: ObjectId,
        parent: Option<ObjectId>,
    },
    Rename {
        id: ObjectId,
        name: String,
    },
    SetActive {
        id: ObjectId,
        active: bool,
    },
    SetTags {
        id: ObjectId,
        tags: Vec<String>,
    },
    /// Moves an object to `index` in the object list (sibling order in the hierarchy).
    MoveObject {
        id: ObjectId,
        index: usize,
    },
    SetSettings {
        settings: SceneSettings,
    },
    /// Several ops applied in order, as one step.
    Batch {
        ops: Vec<EditOp>,
    },
}

fn position(scene: &Scene, id: ObjectId) -> Result<usize, GameError> {
    scene.objects.iter().position(|o| o.id == id).ok_or(GameError::NoObject(id))
}

fn object_mut(scene: &mut Scene, id: ObjectId) -> Result<&mut GameObject, GameError> {
    scene.get_mut(id).ok_or(GameError::NoObject(id))
}

/// `parent` may take `child` without a loop and within the depth limit.
fn check_parent(scene: &Scene, child: ObjectId, parent: Option<ObjectId>) -> Result<(), GameError> {
    let Some(p) = parent else { return Ok(()) };
    let mut at = Some(p);
    let mut depth = 0;
    while let Some(a) = at {
        if a == child {
            return Err(GameError::ParentLoop { child, parent: p });
        }
        depth += 1;
        if depth > MAX_DEPTH {
            return Err(GameError::TooDeep(child, MAX_DEPTH));
        }
        at = scene.get(a).ok_or(GameError::NoObject(a))?.parent;
    }
    Ok(())
}

fn check_object(object: &GameObject) -> Result<(), GameError> {
    if object.components.len() > MAX_COMPONENTS {
        return Err(GameError::TooManyComponents(object.id, MAX_COMPONENTS));
    }
    if !object.transform.is_finite() {
        return Err(GameError::NotFinite { field: "transform" });
    }
    Ok(())
}

impl EditOp {
    /// Applies the op to `scene` and returns the op that undoes it. On error the scene is unchanged.
    pub fn apply(&self, scene: &mut Scene) -> Result<EditOp, GameError> {
        match self {
            EditOp::AddObject { object, index } => {
                if scene.objects.len() >= MAX_OBJECTS {
                    return Err(GameError::TooManyObjects { max: MAX_OBJECTS });
                }
                if scene.get(object.id).is_some() {
                    return Err(GameError::DuplicateId(object.id));
                }
                check_object(object)?;
                check_parent(scene, object.id, object.parent)?;
                let at = index.unwrap_or(scene.objects.len()).min(scene.objects.len());
                scene.objects.insert(at, object.clone());
                Ok(EditOp::RemoveObject { id: object.id })
            }
            EditOp::RemoveObject { id } => {
                let gone = scene.descendants(*id);
                if gone.is_empty() {
                    return Err(GameError::NoObject(*id));
                }
                let gone: std::collections::BTreeSet<ObjectId> = gone.into_iter().collect();
                let mut removed = Vec::new();
                let mut kept = Vec::with_capacity(scene.objects.len());
                for (i, o) in std::mem::take(&mut scene.objects).into_iter().enumerate() {
                    if gone.contains(&o.id) { removed.push((i, o)) } else { kept.push(o) }
                }
                scene.objects = kept;
                Ok(EditOp::RestoreObjects { objects: removed })
            }
            EditOp::RestoreObjects { objects } => {
                if scene.objects.len().saturating_add(objects.len()) > MAX_OBJECTS {
                    return Err(GameError::TooManyObjects { max: MAX_OBJECTS });
                }
                let mut ids = std::collections::BTreeSet::new();
                for (_, o) in objects {
                    check_object(o)?;
                    if scene.get(o.id).is_some() || !ids.insert(o.id) {
                        return Err(GameError::DuplicateId(o.id));
                    }
                }
                let mut next = scene.clone();
                let mut sorted: Vec<&(usize, GameObject)> = objects.iter().collect();
                sorted.sort_by_key(|(i, _)| *i);
                for (i, o) in sorted {
                    let at = (*i).min(next.objects.len());
                    next.objects.insert(at, o.clone());
                }
                next.validate()?;
                // The restored set is one subtree when it came from `remove_object`; undo removes
                // each restored root (and so everything restored under it).
                let mut roots: Vec<ObjectId> =
                    objects.iter().filter(|(_, o)| o.parent.is_none_or(|p| !ids.contains(&p))).map(|(_, o)| o.id).collect();
                *scene = next;
                if let [only] = roots.as_slice() {
                    return Ok(EditOp::RemoveObject { id: *only });
                }
                roots.reverse();
                Ok(EditOp::Batch { ops: roots.into_iter().map(|id| EditOp::RemoveObject { id }).collect() })
            }
            EditOp::SetObject { object } => {
                check_object(object)?;
                let at = position(scene, object.id)?;
                check_parent(scene, object.id, object.parent)?;
                let old = std::mem::replace(&mut scene.objects[at], object.clone());
                Ok(EditOp::SetObject { object: old })
            }
            EditOp::SetTransform { id, transform } => {
                if !transform.is_finite() {
                    return Err(GameError::NotFinite { field: "transform" });
                }
                let o = object_mut(scene, *id)?;
                let old = std::mem::replace(&mut o.transform, *transform);
                Ok(EditOp::SetTransform { id: *id, transform: old })
            }
            EditOp::SetComponent { id, kind, nth, component } => {
                if let Some(c) = component
                    && c.kind() != kind
                {
                    return Err(GameError::Invalid(format!("a {:?} component given for kind {kind:?}", c.kind())));
                }
                let o = object_mut(scene, *id)?;
                let of_kind: Vec<usize> = o.components.iter().enumerate().filter(|(_, c)| c.kind() == kind).map(|(i, _)| i).collect();
                match (of_kind.get(*nth).copied(), component) {
                    (Some(i), Some(c)) => {
                        let old = std::mem::replace(&mut o.components[i], c.clone());
                        Ok(EditOp::SetComponent { id: *id, kind: kind.clone(), nth: *nth, component: Some(old) })
                    }
                    (Some(i), None) => {
                        let old = o.components.remove(i);
                        Ok(EditOp::InsertComponent { id: *id, index: i, component: old })
                    }
                    (None, Some(c)) if *nth == of_kind.len() => {
                        if o.components.len() >= MAX_COMPONENTS {
                            return Err(GameError::TooManyComponents(*id, MAX_COMPONENTS));
                        }
                        o.components.push(c.clone());
                        Ok(EditOp::RemoveComponent { id: *id, index: o.components.len() - 1 })
                    }
                    _ => Err(GameError::Invalid(format!("object {id:?} has no {kind:?} component number {nth}"))),
                }
            }
            EditOp::InsertComponent { id, index, component } => {
                let o = object_mut(scene, *id)?;
                if o.components.len() >= MAX_COMPONENTS {
                    return Err(GameError::TooManyComponents(*id, MAX_COMPONENTS));
                }
                let at = (*index).min(o.components.len());
                o.components.insert(at, component.clone());
                Ok(EditOp::RemoveComponent { id: *id, index: at })
            }
            EditOp::RemoveComponent { id, index } => {
                let o = object_mut(scene, *id)?;
                if *index >= o.components.len() {
                    return Err(GameError::Invalid(format!("object {id:?} has no component at {index}")));
                }
                let old = o.components.remove(*index);
                Ok(EditOp::InsertComponent { id: *id, index: *index, component: old })
            }
            EditOp::Reparent { id, parent } => {
                let old = scene.get(*id).ok_or(GameError::NoObject(*id))?.parent;
                scene.set_parent(*id, *parent)?;
                Ok(EditOp::Reparent { id: *id, parent: old })
            }
            EditOp::Rename { id, name } => {
                let o = object_mut(scene, *id)?;
                let old = std::mem::replace(&mut o.name, name.clone());
                Ok(EditOp::Rename { id: *id, name: old })
            }
            EditOp::SetActive { id, active } => {
                let o = object_mut(scene, *id)?;
                let old = std::mem::replace(&mut o.active, *active);
                Ok(EditOp::SetActive { id: *id, active: old })
            }
            EditOp::SetTags { id, tags } => {
                let o = object_mut(scene, *id)?;
                let old = std::mem::replace(&mut o.tags, tags.clone());
                Ok(EditOp::SetTags { id: *id, tags: old })
            }
            EditOp::MoveObject { id, index } => {
                let from = position(scene, *id)?;
                let o = scene.objects.remove(from);
                let to = (*index).min(scene.objects.len());
                scene.objects.insert(to, o);
                Ok(EditOp::MoveObject { id: *id, index: from })
            }
            EditOp::SetSettings { settings } => {
                let finite = settings.gravity.iter().all(|v| v.is_finite()) && settings.fixed_dt.is_finite() && settings.fixed_dt > 0.0;
                if !finite {
                    return Err(GameError::NotFinite { field: "scene settings" });
                }
                let old = std::mem::replace(&mut scene.settings, settings.clone());
                Ok(EditOp::SetSettings { settings: old })
            }
            EditOp::Batch { ops } => {
                let mut inverses = Vec::with_capacity(ops.len());
                for op in ops {
                    match op.apply(scene) {
                        Ok(inv) => inverses.push(inv),
                        Err(e) => {
                            // Roll back what applied, newest first.
                            for inv in inverses.iter().rev() {
                                let _ = inv.apply(scene);
                            }
                            return Err(e);
                        }
                    }
                }
                inverses.reverse();
                Ok(EditOp::Batch { ops: inverses })
            }
        }
    }

    /// True for an empty batch (applying it changes nothing).
    pub fn is_empty(&self) -> bool {
        matches!(self, EditOp::Batch { ops } if ops.iter().all(EditOp::is_empty))
    }
}

/// One undoable change to a whole game.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum GameOp {
    /// An edit to the scene named `scene`.
    Scene {
        scene: String,
        edit: EditOp,
    },
    /// Replaces the prefab of the same name, or adds it at the end.
    SetPrefab {
        prefab: Prefab,
    },
    InsertPrefab {
        index: usize,
        prefab: Prefab,
    },
    RemovePrefab {
        name: String,
    },
    /// Adds a scene at `index` (default: the end).
    AddScene {
        scene: Scene,
        #[serde(default)]
        index: Option<usize>,
    },
    RemoveScene {
        name: String,
    },
    /// Replaces the scene of the same name wholesale.
    SetScene {
        scene: Scene,
    },
    SetStartScene {
        name: String,
    },
    SetInput {
        input: InputMap,
    },
    Batch {
        ops: Vec<GameOp>,
    },
}

impl GameOp {
    /// Applies the op to `game` and returns the op that undoes it. On error the game is unchanged.
    pub fn apply(&self, game: &mut Game) -> Result<GameOp, GameError> {
        match self {
            GameOp::Scene { scene, edit } => {
                let s = game.scenes.iter_mut().find(|s| &s.name == scene).ok_or_else(|| GameError::NoScene(scene.clone()))?;
                let inv = edit.apply(s)?;
                Ok(GameOp::Scene { scene: scene.clone(), edit: inv })
            }
            GameOp::SetPrefab { prefab } => {
                prefab.validate()?;
                match game.prefabs.iter().position(|p| p.name == prefab.name) {
                    Some(i) => {
                        let old = std::mem::replace(&mut game.prefabs[i], prefab.clone());
                        Ok(GameOp::SetPrefab { prefab: old })
                    }
                    None => {
                        game.prefabs.push(prefab.clone());
                        Ok(GameOp::RemovePrefab { name: prefab.name.clone() })
                    }
                }
            }
            GameOp::InsertPrefab { index, prefab } => {
                prefab.validate()?;
                if game.prefab(&prefab.name).is_some() {
                    return Err(GameError::Invalid(format!("a prefab named {:?} exists", prefab.name)));
                }
                let at = (*index).min(game.prefabs.len());
                game.prefabs.insert(at, prefab.clone());
                Ok(GameOp::RemovePrefab { name: prefab.name.clone() })
            }
            GameOp::RemovePrefab { name } => {
                let i = game.prefabs.iter().position(|p| &p.name == name).ok_or_else(|| GameError::NoPrefab(name.clone()))?;
                let old = game.prefabs.remove(i);
                Ok(GameOp::InsertPrefab { index: i, prefab: old })
            }
            GameOp::AddScene { scene, index } => {
                scene.validate()?;
                if game.scene(&scene.name).is_some() {
                    return Err(GameError::Invalid(format!("a scene named {:?} exists", scene.name)));
                }
                let at = index.unwrap_or(game.scenes.len()).min(game.scenes.len());
                game.scenes.insert(at, scene.clone());
                Ok(GameOp::RemoveScene { name: scene.name.clone() })
            }
            GameOp::RemoveScene { name } => {
                let i = game.scenes.iter().position(|s| &s.name == name).ok_or_else(|| GameError::NoScene(name.clone()))?;
                if game.start_scene == *name {
                    return Err(GameError::Invalid(format!("scene {name:?} is the start scene")));
                }
                let old = game.scenes.remove(i);
                Ok(GameOp::AddScene { scene: old, index: Some(i) })
            }
            GameOp::SetScene { scene } => {
                scene.validate()?;
                let s = game.scenes.iter_mut().find(|s| s.name == scene.name).ok_or_else(|| GameError::NoScene(scene.name.clone()))?;
                let old = std::mem::replace(s, scene.clone());
                Ok(GameOp::SetScene { scene: old })
            }
            GameOp::SetStartScene { name } => {
                if !name.is_empty() && game.scene(name).is_none() {
                    return Err(GameError::NoScene(name.clone()));
                }
                let old = std::mem::replace(&mut game.start_scene, name.clone());
                Ok(GameOp::SetStartScene { name: old })
            }
            GameOp::SetInput { input } => {
                let old = std::mem::replace(&mut game.input, input.clone());
                Ok(GameOp::SetInput { input: old })
            }
            GameOp::Batch { ops } => {
                let mut inverses = Vec::with_capacity(ops.len());
                for op in ops {
                    match op.apply(game) {
                        Ok(inv) => inverses.push(inv),
                        Err(e) => {
                            for inv in inverses.iter().rev() {
                                let _ = inv.apply(game);
                            }
                            return Err(e);
                        }
                    }
                }
                inverses.reverse();
                Ok(GameOp::Batch { ops: inverses })
            }
        }
    }

    /// An edit to one scene.
    pub fn scene(scene: impl Into<String>, edit: EditOp) -> GameOp {
        GameOp::Scene { scene: scene.into(), edit }
    }
}

/// Undo and redo stacks of [`GameOp`]s.
#[derive(Debug, Clone, PartialEq)]
pub struct EditHistory {
    undo: Vec<GameOp>,
    redo: Vec<GameOp>,
    limit: usize,
}

impl Default for EditHistory {
    fn default() -> Self {
        EditHistory::new(DEFAULT_HISTORY_LIMIT)
    }
}

impl EditHistory {
    /// Keeps at most `limit` undo steps (at least one).
    pub fn new(limit: usize) -> EditHistory {
        EditHistory { undo: Vec::new(), redo: Vec::new(), limit: limit.max(1) }
    }

    /// Applies `op` as a new step; clears the redo stack.
    pub fn apply(&mut self, game: &mut Game, op: &GameOp) -> Result<(), GameError> {
        let inv = op.apply(game)?;
        self.undo.push(inv);
        if self.undo.len() > self.limit {
            let extra = self.undo.len() - self.limit;
            self.undo.drain(..extra);
        }
        self.redo.clear();
        Ok(())
    }

    /// Undoes the newest step; false if there is none.
    pub fn undo(&mut self, game: &mut Game) -> Result<bool, GameError> {
        let Some(op) = self.undo.pop() else { return Ok(false) };
        match op.apply(game) {
            Ok(inv) => {
                self.redo.push(inv);
                Ok(true)
            }
            Err(e) => {
                self.undo.push(op);
                Err(e)
            }
        }
    }

    /// Redoes the newest undone step; false if there is none.
    pub fn redo(&mut self, game: &mut Game) -> Result<bool, GameError> {
        let Some(op) = self.redo.pop() else { return Ok(false) };
        match op.apply(game) {
            Ok(inv) => {
                self.undo.push(inv);
                Ok(true)
            }
            Err(e) => {
                self.redo.push(op);
                Err(e)
            }
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
}
