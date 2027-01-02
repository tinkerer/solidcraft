//! How a host runs Foundry Front's Rust behaviours. The player registers [`ENTRIES`] with its
//! Rust behaviour registry and wraps [`Behaviour`]; a test or a headless tool that has no player
//! uses [`FoundrySystem`], a `game_core::System` that attaches the behaviours itself.
use std::collections::BTreeMap;

use serde_json::{Map, Value};
use solidcraft_game_core::{BehaviourSource, Component, GameError, ObjectId, ScriptLanguage, System, World};

use crate::camera::FoundryCamera;
use crate::sim::FoundryFront;

/// Entry names of the Rust behaviours this crate provides.
pub const FRONT: &str = "foundry_front";
pub const CAMERA: &str = "foundry_camera";
pub const ENTRIES: [&str; 2] = [CAMERA, FRONT];

/// One Foundry Front behaviour instance.
pub enum Behaviour {
    Front(Box<FoundryFront>),
    Camera(FoundryCamera),
}

impl Behaviour {
    /// The behaviour registered as `entry`, made from its component's properties.
    pub fn make(entry: &str, properties: &Map<String, Value>) -> Option<Behaviour> {
        match entry {
            FRONT => Some(Behaviour::Front(Box::new(FoundryFront::new(properties)))),
            CAMERA => Some(Behaviour::Camera(FoundryCamera::new(properties))),
            _ => None,
        }
    }

    pub fn step(&mut self, world: &mut World, me: ObjectId, dt: f64) -> Result<(), GameError> {
        match self {
            Behaviour::Front(f) => f.step(world, me, dt),
            Behaviour::Camera(c) => c.step(world, me, dt),
        }
    }

    pub fn front(&self) -> Option<&FoundryFront> {
        match self {
            Behaviour::Front(f) => Some(f),
            Behaviour::Camera(_) => None,
        }
    }
}

/// Runs every `foundry_*` Rust behaviour in the scene, in scene order.
#[derive(Default)]
pub struct FoundrySystem {
    live: BTreeMap<(ObjectId, usize), Behaviour>,
    order: Vec<(ObjectId, usize)>,
}

impl FoundrySystem {
    pub fn new() -> FoundrySystem {
        FoundrySystem::default()
    }

    fn sync(&mut self, world: &World) {
        let mut order = Vec::new();
        for o in world.scene.objects.iter().filter(|o| o.active) {
            for (k, c) in o.components.iter().enumerate() {
                let Component::Behaviour(b) = c else { continue };
                let BehaviourSource::Script { language: ScriptLanguage::Rust, entry } = &b.source else { continue };
                if !b.enabled || !ENTRIES.contains(&entry.as_str()) {
                    continue;
                }
                let key = (o.id, k);
                if !self.live.contains_key(&key)
                    && let Some(made) = Behaviour::make(entry, &b.properties)
                {
                    self.live.insert(key, made);
                }
                order.push(key);
            }
        }
        self.live.retain(|k, _| order.contains(k));
        self.order = order;
    }

    /// The match, for reports and tests.
    pub fn front(&self) -> Option<&FoundryFront> {
        self.live.values().find_map(Behaviour::front)
    }

    pub fn front_mut(&mut self) -> Option<&mut FoundryFront> {
        self.live.values_mut().find_map(|b| match b {
            Behaviour::Front(f) => Some(f.as_mut()),
            Behaviour::Camera(_) => None,
        })
    }
}

impl System for FoundrySystem {
    fn name(&self) -> &str {
        "foundry-front"
    }

    fn step(&mut self, world: &mut World, dt: f64) -> Result<(), GameError> {
        self.sync(world);
        for key in self.order.clone() {
            if let Some(b) = self.live.get_mut(&key) {
                b.step(world, key.0, dt)?;
            }
        }
        Ok(())
    }
}
