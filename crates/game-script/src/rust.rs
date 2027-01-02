//! Rust behaviours: a [`Behaviour`] trait with the same hooks as a TypeScript module, and a
//! [`BehaviourRegistry`] that makes one by name, so `BehaviourSource::Script { language: Rust,
//! entry: "spinner" }` in a game file runs the behaviour registered as `spinner`. Rust behaviours
//! are compiled into the editor and the player; a game names them, it doesn't carry their code.
use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{Map, Value as Json};
use solidcraft_game_core::{GameError, ObjectId};

use crate::api::BehaviourCtx;

/// A behaviour written in Rust. Each object's behaviour component gets its own instance, which
/// keeps its state in its own fields. Every hook is optional.
pub trait Behaviour: Send {
    /// Once, on the first step the behaviour runs.
    fn on_start(&mut self, _ctx: &mut BehaviourCtx<'_>) -> Result<(), GameError> {
        Ok(())
    }
    /// Every fixed step, after the step's events.
    fn on_step(&mut self, _ctx: &mut BehaviourCtx<'_>, _dt: f64) -> Result<(), GameError> {
        Ok(())
    }
    /// This object's collider started touching `other`.
    fn on_collision(&mut self, _ctx: &mut BehaviourCtx<'_>, _other: ObjectId, _impulse: f64) -> Result<(), GameError> {
        Ok(())
    }
    /// A trigger overlap that involves this object.
    fn on_trigger(&mut self, _ctx: &mut BehaviourCtx<'_>, _other: ObjectId) -> Result<(), GameError> {
        Ok(())
    }
    /// A message to everyone or to this object.
    fn on_message(&mut self, _ctx: &mut BehaviourCtx<'_>, _name: &str, _data: &Json, _from: Option<ObjectId>) -> Result<(), GameError> {
        Ok(())
    }
    /// One of this object's controls was used in the player: its id and new value.
    fn on_use(&mut self, _ctx: &mut BehaviourCtx<'_>, _control: &str, _value: f64) -> Result<(), GameError> {
        Ok(())
    }
}

/// Makes a behaviour from its component's properties.
pub type BehaviourFactory = Arc<dyn Fn(&Map<String, Json>) -> Box<dyn Behaviour> + Send + Sync>;

/// Rust behaviours by name.
#[derive(Clone, Default)]
pub struct BehaviourRegistry {
    factories: BTreeMap<String, BehaviourFactory>,
}

impl BehaviourRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers (or replaces) the behaviour `name`.
    pub fn register(&mut self, name: &str, make: impl Fn(&Map<String, Json>) -> Box<dyn Behaviour> + Send + Sync + 'static) -> &mut Self {
        self.factories.insert(name.to_owned(), Arc::new(make));
        self
    }

    /// Registers a behaviour made with `Default`.
    pub fn register_default<B: Behaviour + Default + 'static>(&mut self, name: &str) -> &mut Self {
        self.register(name, |_| Box::new(B::default()))
    }

    pub fn contains(&self, name: &str) -> bool {
        self.factories.contains_key(name)
    }

    /// The registered names, sorted (for the inspector's picker).
    pub fn names(&self) -> Vec<&str> {
        self.factories.keys().map(String::as_str).collect()
    }

    /// A new instance of `name`, or `None` if nothing is registered under it.
    pub fn make(&self, name: &str, properties: &Map<String, Json>) -> Option<Box<dyn Behaviour>> {
        self.factories.get(name).map(|f| f(properties))
    }
}

impl std::fmt::Debug for BehaviourRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BehaviourRegistry").field("names", &self.names()).finish()
    }
}
