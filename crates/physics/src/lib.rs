//! Play mode's physics: the rigid bodies of a [`solidcraft_dynamics::Model`] given collision
//! shapes and stepped in real time, so parts fall under gravity, land on each other, slide with
//! friction and are held together by their joints, with motors on joint values and a spring that
//! drags a part by a point.
//!
//! [`solidcraft_dynamics::simulate`] integrates the joint equations exactly and has no contact;
//! this crate is its real-time counterpart for looking at and playing with a design: the solving
//! is Rapier's (impulses, a fixed step, contacts between convex shapes and triangle meshes), which
//! trades the last digits for parts that collide at interactive rates. The crate holds the
//! choices: what the model's bodies, joints, limits and motion links become there, the length
//! unit and step a scene is run at, which pairs of parts are left out of contact, and how a motor
//! follows its target. It knows nothing of documents or occurrences; the assembly layer maps
//! them to a [`Scene`] and reads [`World::pose`] back.
//!
//! Units are the design's, as in `solidcraft_dynamics`: mm, kg, s and radians, forces in mN and
//! torques in mN·mm. Inside, lengths are scaled so a typical part is about one unit long
//! ([`World::unit`]), which is what the solver's tolerances are tuned for.
//!
//! Every input is checked ([`Scene::validate`]) and every size capped: a bad scene is an error,
//! never a panic.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

mod contact_map;
pub mod shape_worker;
mod shapes;
mod world;

use solidcraft_dynamics::{Model, Quat};
use solidcraft_math::Vec3;

pub use contact_map::{ContactLoad, PATCH_AREA_MM2};
pub use world::archive::{WorldRecipe, WorldRestore};
pub use world::{Prepared, World, WorldBuilder};

/// Most triangles a scene's meshes may hold together.
pub const MAX_FACES: usize = 32_000_000;
/// Most collision shapes on the bodies and the ground together.
pub const MAX_COLLIDERS: usize = 4_000;
/// Most convex pieces one mesh is cut into ([`Options::pieces`]).
pub const MAX_PIECES: u32 = 64;
/// Most steps one [`World::advance`] takes, so a slow frame is not followed by a slower one.
pub const MAX_STEPS_PER_ADVANCE: usize = 32;

/// Why a scene could not be built or stopped.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum PhysicsError {
    #[error("invalid scene: {0}")]
    InvalidScene(String),
    #[error("too large: {0}")]
    TooLarge(String),
    #[error("the motion diverged at t = {time} s")]
    Diverged { time: f64 },
}

pub type Result<T> = std::result::Result<T, PhysicsError>;

/// A triangle mesh (mm), in coordinates of its own: a [`Collider`] places it.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Mesh {
    pub points: Vec<Vec3>,
    /// Corners of each triangle, as indices into `points`.
    pub faces: Vec<[u32; 3]>,
}

/// How a mesh becomes a collision shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub enum Fit {
    /// Its convex hull: fast and stable, and fills every hollow.
    Hull,
    /// Convex pieces that follow its hollows (at most [`Options::pieces`]); a mesh that is
    /// nearly convex already keeps its hull.
    Pieces,
    /// Its own triangles. For the ground only: on a moving body it is read as [`Fit::Pieces`].
    Exact,
}

/// A mesh placed on a body (or on the ground): `origin` and the axes are the mesh's frame in the
/// body's own coordinates (origin at its centre of mass), in world coordinates for the ground.
/// The axes must be unit and square to each other.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Collider {
    /// Surface coefficients, or the scene defaults.
    pub contact: Option<ContactMaterial>,
    /// Index into [`Scene::meshes`]. Placements of one mesh share its collision shape.
    pub mesh: usize,
    /// Caller identifier of this placed surface.
    pub source: usize,
    pub fit: Fit,
    pub origin: Vec3,
    pub x: Vec3,
    pub y: Vec3,
    pub z: Vec3,
}

impl Collider {
    /// A mesh given in the body's own coordinates already.
    pub fn in_place(mesh: usize, fit: Fit) -> Collider {
        Collider { contact: None, mesh, source: mesh, fit, origin: Vec3::ZERO, x: Vec3::X, y: Vec3::Y, z: Vec3::Z }
    }
}

/// Dimensionless coefficients for sliding friction and normal impact response.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ContactMaterial {
    pub friction: f64,
    pub restitution: f64,
}

impl ContactMaterial {
    pub fn validate(self) -> Result<()> {
        if !(0.0..=10.0).contains(&self.friction) || !(0.0..=1.0).contains(&self.restitution) {
            return Err(PhysicsError::InvalidScene("friction must be 0 to 10 and restitution 0 to 1".into()));
        }
        Ok(())
    }
}

/// What a scene is run with.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Options {
    /// Friction coefficient of every surface (0 to 10).
    pub friction: f64,
    /// How much of the closing speed a contact gives back (0: none, 1: all).
    pub restitution: f64,
    /// The fixed step, s (1e-4 to 0.05). Default: from gravity and the size of the parts, between
    /// 1/960 and 1/120 s, so a part at rest sinks by a small fraction of its size in a step.
    pub step: Option<f64>,
    /// Most convex pieces a [`Fit::Pieces`] mesh is cut into (1 to [`MAX_PIECES`]).
    pub pieces: u32,
}

impl Default for Options {
    fn default() -> Options {
        Options { friction: 0.6, restitution: 0.05, step: None, pieces: 16 }
    }
}

/// What play mode runs: the model (its bodies, joints, joint limits as stops, motion links and
/// gravity; its forces and drives are not played), and the collision shapes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scene {
    pub model: Model,
    pub meshes: Vec<Mesh>,
    /// The shapes of each body, in [`Model::bodies`] order (a missing or empty list: the body
    /// touches nothing).
    pub colliders: Vec<Vec<Collider>>,
    /// The shapes that do not move.
    pub ground: Vec<Collider>,
    /// A flat floor under everything: a plane square to gravity through the lowest point of the
    /// scene's shapes (none without gravity).
    pub floor: bool,
    pub options: Options,
}

/// What a joint value is driven by.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Motor {
    /// Nothing: the value moves as the forces on its parts take it.
    Free,
    /// Kept at a rate (rad/s or mm/s).
    Rate { rate: f64 },
    /// Taken to a value (rad or mm) and held there, no faster than `max_rate` (rad/s or mm/s).
    Hold { value: f64, max_rate: f64 },
}

/// Where a body is: its centre of mass (world, mm) and its axes (body → world).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub position: Vec3,
    pub orientation: Quat,
}

fn finite(v: Vec3) -> bool {
    v.is_finite() && [v.x, v.y, v.z].iter().all(|c| c.abs() < solidcraft_dynamics::MAX_MAGNITUDE)
}

impl Options {
    /// Checks each number is in its range. Called by [`Scene::validate`].
    pub fn validate(&self) -> Result<()> {
        let bad = |what: String| PhysicsError::InvalidScene(what);
        ContactMaterial { friction: self.friction, restitution: self.restitution }.validate()?;
        if self.step.is_some_and(|h| !(1e-4..=0.05).contains(&h)) {
            return Err(bad("the step must be 1e-4 to 0.05 s".into()));
        }
        if !(1..=MAX_PIECES).contains(&self.pieces) {
            return Err(bad(format!("pieces must be 1 to {MAX_PIECES}")));
        }
        Ok(())
    }
}

impl Scene {
    /// Checks every number, reference and cap. Called by [`World::new`].
    pub fn validate(&self) -> Result<()> {
        let bad = |what: String| PhysicsError::InvalidScene(what);
        self.model.validate().map_err(|e| bad(e.to_string()))?;
        self.options.validate()?;
        if self.colliders.len() > self.model.bodies.len() {
            return Err(bad("more collider lists than bodies".into()));
        }
        let placed = self.colliders.iter().map(Vec::len).sum::<usize>() + self.ground.len();
        if placed > MAX_COLLIDERS {
            return Err(PhysicsError::TooLarge(format!("{placed} collision shapes (at most {MAX_COLLIDERS})")));
        }
        let faces: usize = self.meshes.iter().map(|m| m.faces.len()).sum();
        if faces > MAX_FACES {
            return Err(PhysicsError::TooLarge(format!("{faces} triangles (at most {MAX_FACES})")));
        }
        for (i, m) in self.meshes.iter().enumerate() {
            if !m.points.iter().all(|p| finite(*p)) {
                return Err(bad(format!("mesh {i} has a point that is not a finite number")));
            }
            if u32::try_from(m.points.len()).is_err() || m.faces.iter().flatten().any(|c| *c as usize >= m.points.len()) {
                return Err(bad(format!("mesh {i} has a triangle corner outside its points")));
            }
        }
        for c in self.colliders.iter().flatten().chain(&self.ground) {
            if let Some(contact) = c.contact {
                contact.validate()?;
            }
            if c.mesh >= self.meshes.len() {
                return Err(bad(format!("a collider names mesh {}, of {}", c.mesh, self.meshes.len())));
            }
            if ![c.origin, c.x, c.y, c.z].into_iter().all(finite) {
                return Err(bad("a collider's frame is not finite".into()));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
