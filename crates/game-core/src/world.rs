//! A running scene: fixed steps, spawning and despawning, events, and the [`System`] trait every
//! behaviour crate implements.
use serde::{Deserialize, Serialize};

use crate::{Game, GameError, GameObject, InputState, ObjectId, Scene, Transform};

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

/// A scene while it plays.
pub struct World {
    pub game: Game,
    pub scene: Scene,
    pub input: InputState,
    /// Seconds of game time.
    pub time: f64,
    pub frame: u64,
    events: Vec<GameEvent>,
    pending_despawn: Vec<ObjectId>,
    accumulator: f64,
}

/// The most fixed steps one `advance` may take (a stalled tab must not spiral).
pub const MAX_STEPS_PER_ADVANCE: u32 = 8;

impl World {
    /// Starts the game's start scene (or `scene`, if given).
    pub fn new(game: Game, scene: Option<&str>) -> Result<World, GameError> {
        let name = scene.unwrap_or(&game.start_scene).to_owned();
        let scene = game.scene(&name).cloned().ok_or(GameError::NoScene(name))?;
        scene.validate()?;
        Ok(World {
            game,
            scene,
            input: InputState::default(),
            time: 0.0,
            frame: 0,
            events: Vec::new(),
            pending_despawn: Vec::new(),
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
        if self.events.len() < 100_000 {
            self.events.push(event);
        }
    }

    /// Places a copy of a prefab at `at` (its root's transform is replaced); returns the new root.
    pub fn spawn(&mut self, prefab: &str, at: Transform, parent: Option<ObjectId>) -> Result<ObjectId, GameError> {
        let p = self.game.prefab(prefab).cloned().ok_or_else(|| GameError::NoPrefab(prefab.to_owned()))?;
        let Some(root) = p.objects.first() else { return Err(GameError::Invalid(format!("prefab {prefab:?} is empty"))) };
        let base = self.scene.next_id().0;
        let remap = |id: ObjectId| ObjectId(base.saturating_add(id.0));
        let root_id = remap(root.id);
        for (i, o) in p.objects.iter().enumerate() {
            let mut copy: GameObject = o.clone();
            copy.id = remap(o.id);
            copy.prefab = Some(prefab.to_owned());
            if i == 0 {
                copy.parent = parent;
                copy.transform = at;
            } else {
                copy.parent = o.parent.map(remap);
            }
            self.scene.add(copy)?;
        }
        self.emit(GameEvent::Spawned { id: root_id, prefab: prefab.to_owned() });
        Ok(root_id)
    }

    /// Removes an object and its children at the end of the current step.
    pub fn despawn(&mut self, id: ObjectId) {
        self.pending_despawn.push(id);
    }

    /// One fixed step: every system in order, then pending despawns.
    pub fn step(&mut self, systems: &mut [&mut dyn System], dt: f64) -> Result<(), GameError> {
        if !(dt.is_finite() && dt > 0.0) {
            return Err(GameError::NotFinite { field: "dt" });
        }
        for s in systems.iter_mut() {
            s.step(self, dt)?;
        }
        for id in std::mem::take(&mut self.pending_despawn) {
            if let Ok(gone) = self.scene.remove(id) {
                for g in gone {
                    self.emit(GameEvent::Despawned { id: g });
                }
            }
        }
        self.time += dt;
        self.frame += 1;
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
