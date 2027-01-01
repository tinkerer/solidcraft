//! Game physics: the bridge between a game-core [`World`](solidcraft_game_core::World) and the
//! Rapier solver that Play mode (`crates/physics`) also runs on.
//!
//! Add a [`PhysicsSystem`] to the systems a world steps. Each step it:
//!
//! 1. reads the physics requests behaviours sent since the last step (see [`requests`]);
//! 2. brings its bodies in line with the scene: an object with a
//!    [`RigidBody`](solidcraft_game_core::RigidBody) gets a body (dynamic, kinematic or static),
//!    its [`Collider`](solidcraft_game_core::Collider)s and those of its descendants become the
//!    body's shapes, and a collider with no body above it becomes static ground. A `from_cad`
//!    collider takes its shapes from the object's baked model
//!    ([`PhysicsSystem::add_model`]): convex pieces for a body that moves, the triangles for one
//!    that does not. Masses come from the rigid body, else from the CAD parts, else from a density;
//! 3. keeps a design's assembly joints (turret yaw, barrel pitch, wheels, sliders) as joints with
//!    limits and motors when its `CadModel` has `keep_joints`;
//! 4. steps the solver at the world's fixed step (cut into substeps of at most
//!    [`PhysicsSettings::max_substep`]);
//! 5. writes each dynamic body's place back into its object's transform, sends
//!    [`GameEvent::Collision`](solidcraft_game_core::GameEvent::Collision) and
//!    [`GameEvent::Trigger`](solidcraft_game_core::GameEvent::Trigger) when contacts and trigger
//!    overlaps begin ([`COLLISION_END`] and [`TRIGGER_EXIT`] when they end), and answers raycasts.
//!
//! A behaviour that moves a dynamic or static object's transform teleports its body; a kinematic
//! body follows its object every step.
//!
//! Determinism: bodies are built in hierarchy order, every map is ordered, events go out sorted
//! and the step is fixed, so the same game with the same inputs plays the same on one build. The
//! `deterministic` feature makes it bit-identical across platforms (native and the web) too.
//!
//! Everything in a game file is hostile: shapes, masses, joints and requests are checked and
//! capped; a bad one is left out with a [`WARNING_MESSAGE`], never a panic.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

mod convert;
pub mod requests;
mod scene_joint;
mod shapes;
mod system;
mod vehicle;

pub use convert::MAX_MAGNITUDE;
pub use requests::{JointDrive, RAYCAST_HIT};
pub use scene_joint::{JOINT_KIND, SceneJointSpec, StartDrive};
pub use shapes::{MAX_HULL_POINTS, MAX_HULLS_PER_PART, MAX_TRIMESH_TRIANGLES};
pub use system::{
    COLLISION_END, JointInfo, MAX_BODIES, MAX_COLLIDERS, MAX_JOINTS_PER_OBJECT, MAX_RAYCASTS_PER_STEP, PhysicsSettings, PhysicsSystem, RayHit,
    TRIGGER_EXIT, WARNING_MESSAGE,
};
pub use vehicle::{VEHICLE_KIND, Vehicle, VehicleKind};

#[cfg(test)]
mod tests;
