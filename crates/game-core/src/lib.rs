//! The core of SolidCraft's game engine (GameEngine.md at the repository root).
//!
//! A [`Game`] holds [`Scene`]s and [`Prefab`]s. A scene is a tree of [`GameObject`]s; each object
//! has a local [`Transform`] and a list of [`Component`]s. Geometry always comes from CAD: a
//! [`Component::CadModel`] names a SolidCraft design (and optionally one body or component in
//! it), which the build step bakes into meshes and colliders. A [`World`] runs a scene at a fixed
//! time step, with [`InputState`] in and [`GameEvent`]s out; behaviour crates (Logic Graphs,
//! TypeScript, Rust) implement [`System`] and act on the world between steps.
//!
//! Units: scenes are in metres, kilograms and seconds (a design's millimetres are divided by
//! [`MM_PER_M`] when it is placed). Rotations are unit quaternions `[x, y, z, w]`.
//!
//! Every input is hostile: loading and editing check sizes and references and return a
//! [`GameError`], never a panic.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

mod baked;
mod component;
mod error;
mod input;
mod math;
mod scene;
mod world;

pub use baked::{BakedJoint, BakedMesh, BakedModel, BakedPart};
pub use component::{
    AudioSource, Behaviour, BehaviourSource, BodyKind, CadModel, Camera, Collider, ColliderShape, Component, Light, LightKind, MaterialRef,
    Projection, RigidBody, ScriptLanguage,
};
pub use error::GameError;
pub use input::{InputAction, InputBinding, InputMap, InputState};
pub use math::{Quat, Transform, Vec3};
pub use scene::{Game, GameObject, ObjectId, Prefab, Scene, SceneSettings};
pub use world::{GameEvent, System, World};

/// Millimetres in a metre: a CAD design's lengths are divided by this when placed in a scene.
pub const MM_PER_M: f64 = 1000.0;
/// The most objects one scene may hold (a hostile file cannot exhaust memory).
pub const MAX_OBJECTS: usize = 200_000;
/// The most components one object may carry.
pub const MAX_COMPONENTS: usize = 64;
/// The deepest parent chain a scene may have.
pub const MAX_DEPTH: usize = 256;
/// The format tag written into `game.json`.
pub const FORMAT: &str = "solidcraft-game/1";

#[cfg(test)]
mod tests;
