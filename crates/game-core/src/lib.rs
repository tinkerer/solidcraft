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
pub mod camera_rig;
mod component;
pub mod edit;
mod error;
pub mod format;
mod input;
mod math;
pub mod play;
mod prefab;
mod query;
mod rng;
mod scene;
mod timer;
pub mod usable;
mod world;

pub use baked::{BakedJoint, BakedMesh, BakedModel, BakedPart};
pub use camera_rig::{CameraRigs, RigKind, active_camera, cameras_by_priority};
pub use component::{
    AudioSource, Behaviour, BehaviourSource, BodyKind, CadModel, Camera, Collider, ColliderShape, Component, Light, LightKind, MaterialRef,
    Projection, RigidBody, ScriptLanguage,
};
pub use edit::{EditHistory, EditOp, GameOp};
pub use error::GameError;
pub use input::{InputAction, InputBinding, InputMap, InputState};
pub use math::{Quat, Transform, Vec3};
pub use play::{CameraBookmark, PlayMode, SceneView, SeekMode, TimelineMarker, TimelineSpec};
pub use prefab::{MAX_PREFAB_NESTING, MAX_PREFAB_OBJECTS, PREFAB_INSTANCE_KIND, PrefabChange, PrefabInstance, PrefabObject, PrefabOverride};
pub use query::{SceneIndex, TransformCache};
pub use rng::Rng;
pub use scene::{Game, GameObject, ObjectId, Prefab, Scene, SceneSettings};
pub use timer::{FiredTimer, Timer, TimerId, Timers};
pub use usable::{Control, ControlKind, ControlTone, Drive, DriveMotion, InfoField, USABLE_KIND, USE_MESSAGE, Usable, UseEvent};
pub use world::{GameEvent, LoadedScene, MAX_EVENTS, SCENE_LOADED, SCENE_UNLOADED, SceneRequest, System, World};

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
