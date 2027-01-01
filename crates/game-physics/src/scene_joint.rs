//! Joints placed in the scene: a `{"type": "custom", "kind": "joint", "data": {...}}` component
//! on an object with its own dynamic [`RigidBody`](solidcraft_game_core::RigidBody) links that
//! body to its parent's (the nearest ancestor with a body), to another object's body, or to the
//! world. This is how a game builds a mechanism out of scene objects: a tank's turret pivot on
//! its hull, the gun pivot on the turret, a crane's jib on its mast, a lever on its fulcrum.
//!
//! The joint sits at the object's own origin (or `anchor`, in the object's frame) and turns about
//! (or slides along) `axis`, also in the object's frame. Its value reads 0 in the pose the scene
//! has when the joint is first built. Drives, limits and vehicles work as for the joints a design
//! keeps (see [`crate::PhysicsSystem::set_joint_drive`]), and a behaviour names the joint on the
//! jointed object or on the top of its chain (the tank, the crane).
use serde::{Deserialize, Serialize};
use solidcraft_game_core::{Component, GameObject, Vec3};

use crate::convert::{MAX_MAGNITUDE, finite};
use crate::requests::JointDrive;

/// The kind of the [`Component::Custom`] that makes an object's body a jointed one.
pub const JOINT_KIND: &str = "joint";

/// A drive a joint starts with.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StartDrive {
    /// `velocity`, `position` or `free`.
    pub mode: String,
    pub value: f64,
    pub max_force: Option<f64>,
}

impl Default for StartDrive {
    fn default() -> Self {
        StartDrive { mode: "free".into(), value: 0.0, max_force: None }
    }
}

/// The data of a joint component. Every field is optional.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SceneJointSpec {
    /// What behaviours and vehicles call it; default: the object's name.
    pub name: Option<String>,
    /// `revolute` (default), `slider` / `prismatic`, `cylindrical`, `ball`, `planar` or `fixed`.
    pub kind: String,
    /// The axis it turns about or slides along, in the object's frame.
    pub axis: Vec3,
    /// Where it sits, in the object's frame (metres, before the object's scale).
    pub anchor: Vec3,
    /// rad (or m) either side of the pose it was built in, on the first free axis.
    pub limits: Option<[f64; 2]>,
    /// The object whose body it links to; default: the nearest ancestor with a body, else the world.
    pub connected: Option<u64>,
    /// Links to the world (a fixed point where the joint is) even when an ancestor has a body.
    pub world: bool,
    /// The drive it starts with.
    pub drive: Option<StartDrive>,
    /// Let the two linked bodies touch (off: they were built to fit).
    pub collide: bool,
    /// Off: no joint (a crane lets go of a load by switching its grab joint off).
    pub enabled: bool,
}

impl Default for SceneJointSpec {
    fn default() -> Self {
        SceneJointSpec {
            name: None,
            kind: "revolute".into(),
            axis: [0.0, 0.0, 1.0],
            anchor: [0.0; 3],
            limits: None,
            connected: None,
            world: false,
            drive: None,
            collide: false,
            enabled: true,
        }
    }
}

/// The longest joint name kept.
const MAX_NAME: usize = 256;

impl SceneJointSpec {
    /// The object's joint component, if it has one: `Err` when it does not read.
    pub fn of(object: &GameObject) -> Option<Result<SceneJointSpec, String>> {
        let data = object.components.iter().find_map(|c| match c {
            Component::Custom { kind, data } if kind == JOINT_KIND => Some(data),
            _ => None,
        })?;
        Some(
            serde_json::from_value::<SceneJointSpec>(data.clone())
                .map_err(|e| format!("object {} ({}): joint: {e}", object.id.0, object.name))
                .and_then(|s| s.checked().map_err(|e| format!("object {} ({}): joint: {e}", object.id.0, object.name))),
        )
    }

    fn checked(mut self) -> Result<SceneJointSpec, String> {
        if !finite(self.axis) || !finite(self.anchor) {
            return Err("axis and anchor must be finite".into());
        }
        let length = self.axis.iter().map(|c| c * c).sum::<f64>().sqrt();
        if !(length > 1e-9) {
            return Err("axis must not be zero".into());
        }
        self.axis = [self.axis[0] / length, self.axis[1] / length, self.axis[2] / length];
        if let Some(l) = self.limits {
            if !(l[0].is_finite() && l[1].is_finite() && l[0].abs() <= MAX_MAGNITUDE && l[1].abs() <= MAX_MAGNITUDE) {
                return Err("limits must be finite".into());
            }
            self.limits = Some([l[0].min(l[1]), l[0].max(l[1])]);
        }
        if let Some(d) = &self.drive {
            let ok = |v: f64| v.is_finite() && v.abs() <= MAX_MAGNITUDE;
            if !ok(d.value) || d.max_force.is_some_and(|f| !ok(f) || f < 0.0) {
                return Err("drive value and max_force must be finite".into());
            }
            if !matches!(d.mode.as_str(), "velocity" | "position" | "free") {
                return Err(format!("drive mode {:?} is not velocity, position or free", d.mode));
            }
        }
        if let Some(n) = &mut self.name
            && n.chars().count() > MAX_NAME
        {
            *n = n.chars().take(MAX_NAME).collect();
        }
        Ok(self)
    }

    /// The name, defaulting to the object's.
    pub fn name_or(&self, object: &GameObject) -> String {
        self.name.clone().unwrap_or_else(|| object.name.chars().take(MAX_NAME).collect())
    }

    pub(crate) fn start_drive(&self) -> JointDrive {
        match &self.drive {
            Some(d) if d.mode == "velocity" => JointDrive::Velocity { rate: d.value, max_force: d.max_force },
            Some(d) if d.mode == "position" => JointDrive::Position { target: d.value, max_force: d.max_force },
            _ => JointDrive::Free,
        }
    }
}

/// The rotation (x, y, z, w) that turns +X onto the unit vector `to`.
pub(crate) fn x_onto(to: Vec3) -> [f64; 4] {
    let d = to[0];
    if d < -1.0 + 1e-9 {
        // Opposite: half a turn about Z.
        return [0.0, 0.0, 1.0, 0.0];
    }
    // cross(+X, to) = (0, -to.z, to.y); w = 1 + dot.
    let q = [0.0, -to[2], to[1], 1.0 + d];
    let n = q.iter().map(|c| c * c).sum::<f64>().sqrt();
    [q[0] / n, q[1] / n, q[2] / n, q[3] / n]
}
