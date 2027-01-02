//! A running scene: fixed steps, spawning and despawning, events, and the [`System`] trait every
//! behaviour crate implements.
use serde::{Deserialize, Serialize};

use crate::{Game, GameError, GameObject, InputState, MAX_OBJECTS, ObjectId, PrefabInstance, Rng, Scene, TimerId, Timers, Transform, TransformCache};

/// Something that happened during a step, for behaviours, the UI and tests.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum GameEvent {
    Spawned {
        id: ObjectId,
        prefab: String,
    },
    Despawned {
        id: ObjectId,
    },
    /// Two colliders started touching (physics reports it).
    Collision {
        a: ObjectId,
        b: ObjectId,
        impulse: f64,
    },
    /// A collider entered a trigger.
    Trigger {
        trigger: ObjectId,
        other: ObjectId,
    },
    /// A behaviour's own message (`score`, `game_over`, …).
    Message {
        name: String,
        from: Option<ObjectId>,
        data: serde_json::Value,
    },
}

/// Behaviour that runs every step: physics, scripts, Logic Graphs, AI, ERP.
pub trait System {
    /// A short name for the profiler and error messages.
    fn name(&self) -> &str;
    /// Runs once when the world starts (or when the system is added to a running world).
    fn start(&mut self, _world: &mut World) -> Result<(), GameError> {
        Ok(())
    }
    /// Runs once per fixed step of `dt` seconds.
    fn step(&mut self, world: &mut World, dt: f64) -> Result<(), GameError>;
}

/// A scene loaded next to the main one ([`World::load_scene_additive`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoadedScene {
    pub name: String,
    /// The objects it brought (their ids in the world, which differ from the scene file's).
    pub objects: Vec<ObjectId>,
}

/// A scene change asked for during a step, done when the step ends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "load", rename_all = "snake_case")]
pub enum SceneRequest {
    /// Replace the world's scene.
    Single { scene: String },
    /// Add the scene's objects next to the current ones.
    Additive { scene: String },
    /// Remove the objects an additive scene brought.
    Unload { scene: String },
}

/// The message name sent when a scene finishes loading (its `data` is `{"scene": name}`).
pub const SCENE_LOADED: &str = "scene_loaded";
/// The message name sent when an additive scene is unloaded.
pub const SCENE_UNLOADED: &str = "scene_unloaded";

/// A scene while it plays.
pub struct World {
    pub game: Game,
    pub scene: Scene,
    pub input: InputState,
    /// Seconds of game time.
    pub time: f64,
    pub frame: u64,
    /// The world's random numbers: seeded, the same on every platform.
    pub rng: Rng,
    /// Pending timers; due ones fire at the start of a step.
    pub timers: Timers,
    events: Vec<GameEvent>,
    pending_despawn: Vec<ObjectId>,
    pending_scenes: Vec<SceneRequest>,
    additive: Vec<LoadedScene>,
    transforms: TransformCache,
    accumulator: f64,
}

/// The most fixed steps one `advance` may take (a stalled tab must not spiral).
pub const MAX_STEPS_PER_ADVANCE: u32 = 8;
/// The most events held between drains.
pub const MAX_EVENTS: usize = 100_000;

impl World {
    /// Starts the game's start scene (or `scene`, if given), with random seed 0.
    pub fn new(game: Game, scene: Option<&str>) -> Result<World, GameError> {
        World::with_seed(game, scene, 0)
    }

    /// Starts a scene with a chosen random seed (a replay uses the recorded one).
    pub fn with_seed(game: Game, scene: Option<&str>, seed: u64) -> Result<World, GameError> {
        let name = scene.unwrap_or(&game.start_scene).to_owned();
        let scene = game.scene(&name).cloned().ok_or(GameError::NoScene(name))?;
        scene.validate()?;
        let transforms = scene.world_transforms();
        Ok(World {
            game,
            scene,
            input: InputState::default(),
            time: 0.0,
            frame: 0,
            rng: Rng::new(seed),
            timers: Timers::default(),
            events: Vec::new(),
            pending_despawn: Vec::new(),
            pending_scenes: Vec::new(),
            additive: Vec::new(),
            transforms,
            accumulator: 0.0,
        })
    }

    /// Events since the last call.
    pub fn drain_events(&mut self) -> Vec<GameEvent> {
        std::mem::take(&mut self.events)
    }

    pub fn events(&self) -> &[GameEvent] {
        &self.events
    }

    pub fn emit(&mut self, event: GameEvent) {
        if self.events.len() < MAX_EVENTS {
            self.events.push(event);
        }
    }

    /// Sends a behaviour message (`score`, `game_over`, …).
    pub fn message(&mut self, name: impl Into<String>, from: Option<ObjectId>, data: serde_json::Value) {
        self.emit(GameEvent::Message { name: name.into(), from, data });
    }

    /// Places a copy of a prefab (nested prefabs expanded) at `at` (its root's transform is
    /// replaced); returns the new root.
    pub fn spawn(&mut self, prefab: &str, at: Transform, parent: Option<ObjectId>) -> Result<ObjectId, GameError> {
        if !at.is_finite() {
            return Err(GameError::NotFinite { field: "transform" });
        }
        if let Some(p) = parent
            && self.scene.get(p).is_none()
        {
            return Err(GameError::NoObject(p));
        }
        let flat = self.game.expand_prefab(prefab)?;
        if self.scene.objects.len().saturating_add(flat.len()) > MAX_OBJECTS {
            return Err(GameError::TooManyObjects { max: MAX_OBJECTS });
        }
        let base = self.scene.next_id().0;
        let mut ids = std::collections::BTreeMap::new();
        for (i, f) in flat.iter().enumerate() {
            ids.insert(f.key.clone(), ObjectId(base.saturating_add(i as u64)));
        }
        let mut objects = Vec::with_capacity(flat.len());
        for (i, f) in flat.into_iter().enumerate() {
            let mut copy: GameObject = f.object;
            copy.id = ObjectId(base.saturating_add(i as u64));
            copy.prefab = Some(prefab.to_owned());
            if i == 0 {
                copy.parent = parent;
                copy.transform = at;
            } else {
                copy.parent = f.parent.and_then(|k| ids.get(&k).copied());
            }
            objects.push(copy);
        }
        let root_id = ObjectId(base);
        let before = self.scene.objects.len();
        for o in objects {
            if let Err(e) = self.scene.add(o) {
                self.scene.objects.truncate(before);
                return Err(e);
            }
        }
        self.emit(GameEvent::Spawned { id: root_id, prefab: prefab.to_owned() });
        Ok(root_id)
    }

    /// Removes an object and its children at the end of the current step.
    pub fn despawn(&mut self, id: ObjectId) {
        if self.pending_despawn.len() < MAX_OBJECTS {
            self.pending_despawn.push(id);
        }
    }

    /// Fires the message `name` once, `delay` seconds of game time from now (`target`: the object
    /// it belongs to; despawning the object cancels it).
    pub fn after(&mut self, delay: f64, name: impl Into<String>, target: Option<ObjectId>) -> Result<TimerId, GameError> {
        self.timers.after(self.time, delay, name, target)
    }

    /// Fires the message `name` every `period` seconds of game time.
    pub fn every(&mut self, period: f64, name: impl Into<String>, target: Option<ObjectId>) -> Result<TimerId, GameError> {
        self.timers.every(self.time, period, name, target)
    }

    /// Every object's scene-space transform as of the start of this step (or the last
    /// [`World::refresh_transforms`]).
    pub fn transforms(&self) -> &TransformCache {
        &self.transforms
    }

    /// One object's scene-space transform from the cache.
    pub fn world_transform(&self, id: ObjectId) -> Option<Transform> {
        self.transforms.get(id)
    }

    /// Recomputes the transform cache (after moving objects mid-step).
    pub fn refresh_transforms(&mut self) {
        self.transforms = self.scene.world_transforms();
    }

    /// Replaces the scene now: the objects, timers, pending despawns and additive scenes go; the
    /// clock, the random sequence and the events keep running. Sends [`SCENE_LOADED`].
    pub fn load_scene(&mut self, name: &str) -> Result<(), GameError> {
        let scene = self.game.scene(name).cloned().ok_or_else(|| GameError::NoScene(name.to_owned()))?;
        scene.validate()?;
        self.scene = scene;
        self.timers.clear();
        self.pending_despawn.clear();
        self.additive.clear();
        self.refresh_transforms();
        self.message(SCENE_LOADED, None, serde_json::json!({ "scene": name }));
        Ok(())
    }

    /// Adds another scene's objects next to the current ones, now, with fresh ids (prefab links
    /// are renumbered with them; ids inside custom component data are not). The scene's settings
    /// are not taken. Returns the new ids, in the scene's order. Sends [`SCENE_LOADED`].
    pub fn load_scene_additive(&mut self, name: &str) -> Result<Vec<ObjectId>, GameError> {
        let scene = self.game.scene(name).ok_or_else(|| GameError::NoScene(name.to_owned()))?;
        scene.validate()?;
        if self.scene.objects.len().saturating_add(scene.objects.len()) > MAX_OBJECTS {
            return Err(GameError::TooManyObjects { max: MAX_OBJECTS });
        }
        let base = self.scene.next_id().0;
        let mut remap = std::collections::BTreeMap::new();
        for (i, o) in scene.objects.iter().enumerate() {
            let id = base.checked_add(i as u64).ok_or_else(|| GameError::Invalid("object ids are used up".into()))?;
            remap.insert(o.id, ObjectId(id));
        }
        let mut objects = Vec::with_capacity(scene.objects.len());
        for o in &scene.objects {
            let mut copy = o.clone();
            copy.id = remap.get(&o.id).copied().unwrap_or(o.id);
            copy.parent = o.parent.and_then(|p| remap.get(&p).copied());
            if let Ok(Some(mut link)) = PrefabInstance::read(&copy) {
                for id in link.objects.values_mut() {
                    if let Some(n) = remap.get(id) {
                        *id = *n;
                    }
                }
                link.write(&mut copy)?;
            }
            objects.push(copy);
        }
        let ids: Vec<ObjectId> = objects.iter().map(|o| o.id).collect();
        self.scene.objects.extend(objects);
        self.additive.push(LoadedScene { name: name.to_owned(), objects: ids.clone() });
        self.refresh_transforms();
        self.message(SCENE_LOADED, None, serde_json::json!({ "scene": name, "additive": true }));
        Ok(ids)
    }

    /// Removes the objects the newest additive load of `name` brought (and anything since put
    /// under them), now. Returns the removed ids. Sends [`SCENE_UNLOADED`].
    pub fn unload_scene(&mut self, name: &str) -> Result<Vec<ObjectId>, GameError> {
        let at = self.additive.iter().rposition(|l| l.name == name).ok_or_else(|| GameError::NoScene(name.to_owned()))?;
        let loaded = self.additive.remove(at);
        let mut gone = Vec::new();
        for id in loaded.objects {
            if let Ok(removed) = self.scene.remove(id) {
                for g in removed {
                    self.timers.cancel_target(g);
                    gone.push(g);
                }
            }
        }
        self.refresh_transforms();
        self.message(SCENE_UNLOADED, None, serde_json::json!({ "scene": name }));
        Ok(gone)
    }

    /// The scenes loaded next to the main one, oldest first.
    pub fn additive_scenes(&self) -> &[LoadedScene] {
        &self.additive
    }

    /// Asks for a scene change at the end of the current step (what a behaviour calls, since it
    /// runs mid-step). Requests run in the order made.
    pub fn request_scene(&mut self, request: SceneRequest) {
        if self.pending_scenes.len() < 64 {
            self.pending_scenes.push(request);
        }
    }

    /// One fixed step: due timers fire, every system runs in order, then pending despawns and
    /// scene changes happen and the transform cache is refreshed.
    pub fn step(&mut self, systems: &mut [&mut dyn System], dt: f64) -> Result<(), GameError> {
        if !(dt.is_finite() && dt > 0.0) {
            return Err(GameError::NotFinite { field: "dt" });
        }
        for t in self.timers.take_due(self.time) {
            self.message(t.name, t.target, serde_json::json!({ "timer": t.id.0, "due": t.due }));
        }
        for s in systems.iter_mut() {
            s.step(self, dt)?;
        }
        for id in std::mem::take(&mut self.pending_despawn) {
            if let Ok(gone) = self.scene.remove(id) {
                for g in gone {
                    self.timers.cancel_target(g);
                    self.emit(GameEvent::Despawned { id: g });
                }
            }
        }
        for request in std::mem::take(&mut self.pending_scenes) {
            let result = match &request {
                SceneRequest::Single { scene } => self.load_scene(scene),
                SceneRequest::Additive { scene } => self.load_scene_additive(scene).map(|_| ()),
                SceneRequest::Unload { scene } => self.unload_scene(scene).map(|_| ()),
            };
            if let Err(e) = result {
                self.message("scene_error", None, serde_json::json!({ "request": request, "error": e.to_string() }));
            }
        }
        self.time += dt;
        self.frame += 1;
        self.refresh_transforms();
        Ok(())
    }

    /// Advances real time `elapsed` seconds in fixed steps of the scene's `fixed_dt` (at most
    /// [`MAX_STEPS_PER_ADVANCE`]); returns the steps taken.
    pub fn advance(&mut self, systems: &mut [&mut dyn System], elapsed: f64) -> Result<u32, GameError> {
        let dt = self.scene.settings.fixed_dt;
        if !(dt.is_finite() && dt > 0.0) {
            return Err(GameError::NotFinite { field: "fixed_dt" });
        }
        if elapsed.is_finite() && elapsed > 0.0 {
            self.accumulator = (self.accumulator + elapsed).min(dt * f64::from(MAX_STEPS_PER_ADVANCE));
        }
        let mut n = 0;
        while self.accumulator >= dt && n < MAX_STEPS_PER_ADVANCE {
            self.step(systems, dt)?;
            self.accumulator -= dt;
            n += 1;
        }
        Ok(n)
    }
}
