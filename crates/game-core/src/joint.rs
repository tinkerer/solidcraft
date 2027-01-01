//! Joints on a running object: the assembly joints a `cad_model` kept (turret yaw, barrel pitch,
//! a slide, a wheel), with a position behaviours and animation clips read, set and drive.
//!
//! The joints of an object live in its [`JOINTS_KIND`] custom component ([`Joints`]), so they
//! load, save and travel through the session like any other component. A game may write one by
//! hand; the player attaches one from the baked model ([`Joints::from_baked`]) to every object
//! whose `cad_model` keeps joints. The joint's frame is in its parent part's frame and its own +Z
//! is the axis: a revolute joint turns the child about it (radians), a slider moves the child along
//! it (metres), a cylindrical joint turns about it. Ball, planar and rigid joints stay put.
//!
//! Drives are kinematic: [`Joints::step`] moves a joint toward its target at its speed, inside its
//! limits. The physics bridge may read the target and speed and drive a motor instead.
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::math::{quat_normalize, quat_rotate};
use crate::{BakedJoint, BakedModel, Component, GameError, GameObject, MAX_COMPONENTS, ObjectId, Transform, World};

/// The custom component kind that holds an object's joints.
pub const JOINTS_KIND: &str = "joints";
/// The most joints one object may hold.
pub const MAX_JOINTS: usize = 1024;

/// What a joint's single value moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JointMotion {
    /// Turns the child about the frame's +Z, in radians (revolute, cylindrical).
    Angle,
    /// Moves the child along the frame's +Z, in metres (slider).
    Distance,
    /// No single value (rigid, ball, planar): the value is kept but moves nothing.
    Fixed,
}

/// One joint while the game runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Joint {
    pub name: String,
    /// `revolute`, `slider`, `cylindrical`, `rigid`, `ball`, `planar`.
    pub kind: String,
    /// The baked part paths it joins (empty: the design's root).
    pub parent: String,
    pub child: String,
    /// The joint frame in the parent part's frame; +Z is the axis.
    pub frame: Transform,
    /// Lower and upper value (radians or metres).
    pub limits: Option<[f64; 2]>,
    /// Where the joint is now (radians or metres from the assembled pose).
    pub value: f64,
    /// Where a drive is taking it; `None`: not driven.
    pub target: Option<f64>,
    /// Drive speed in radians or metres per second; 0 reaches the target in one step.
    pub speed: f64,
    /// How fast it moved in the last step (read only).
    pub velocity: f64,
}

fn inverse(t: &Transform) -> Transform {
    let q = t.rotation;
    let conj = [-q[0], -q[1], -q[2], q[3]];
    let s = t.scale.map(|s| if s.abs() > 1e-12 { 1.0 / s } else { 1.0 });
    let back = quat_rotate(conj, t.translation.map(|v| -v));
    Transform { translation: [back[0] * s[0], back[1] * s[1], back[2] * s[2]], rotation: conj, scale: s }
}

impl Joint {
    pub fn from_baked(b: &BakedJoint) -> Joint {
        Joint {
            name: b.name.clone(),
            kind: b.kind.clone(),
            parent: b.parent.clone(),
            child: b.child.clone(),
            frame: b.frame,
            limits: b.limits.filter(|[lo, hi]| lo.is_finite() && hi.is_finite() && lo <= hi),
            ..Joint::default()
        }
    }

    /// The baked joint this runtime joint was made from (its fixed data).
    pub fn baked(&self) -> BakedJoint {
        BakedJoint {
            name: self.name.clone(),
            kind: self.kind.clone(),
            parent: self.parent.clone(),
            child: self.child.clone(),
            frame: self.frame,
            limits: self.limits,
        }
    }

    pub fn motion(&self) -> JointMotion {
        match self.kind.as_str() {
            "revolute" | "cylindrical" | "pin_slot" => JointMotion::Angle,
            "slider" => JointMotion::Distance,
            _ => JointMotion::Fixed,
        }
    }

    /// A value kept within the limits (a non-finite value gives the current one).
    pub fn clamp(&self, v: f64) -> f64 {
        if !v.is_finite() {
            return self.value;
        }
        match self.limits {
            Some([lo, hi]) if lo <= hi => v.clamp(lo, hi),
            _ => v,
        }
    }

    /// Sets the position now (clamped to the limits) and ends any drive. Returns the value set.
    pub fn set(&mut self, v: f64) -> f64 {
        self.value = self.clamp(v);
        self.target = None;
        self.velocity = 0.0;
        self.value
    }

    /// Drives toward `target` (clamped) at `speed` per second (0: in one step).
    pub fn drive(&mut self, target: f64, speed: f64) -> Result<(), GameError> {
        if !target.is_finite() || !speed.is_finite() {
            return Err(GameError::NotFinite { field: "joint drive" });
        }
        self.target = Some(self.clamp(target));
        self.speed = speed.abs();
        Ok(())
    }

    /// One step of the drive; true if the value changed.
    pub fn step(&mut self, dt: f64) -> bool {
        let Some(target) = self.target else {
            self.velocity = 0.0;
            return false;
        };
        let before = self.value;
        let gap = target - self.value;
        let reach = if self.speed > 0.0 && dt > 0.0 { self.speed * dt } else { f64::INFINITY };
        if gap.abs() <= reach {
            self.value = target;
            self.target = None;
        } else {
            self.value += reach.copysign(gap);
        }
        self.velocity = if dt > 0.0 { (self.value - before) / dt } else { 0.0 };
        self.value != before
    }

    /// How the joint's value moves the child, in the joint's own frame.
    pub fn motion_transform(&self) -> Transform {
        let v = if self.value.is_finite() { self.value } else { 0.0 };
        match self.motion() {
            JointMotion::Angle => Transform::from_axis_angle([0.0, 0.0, 1.0], v),
            JointMotion::Distance => Transform::from_translation([0.0, 0.0, v]),
            JointMotion::Fixed => Transform::IDENTITY,
        }
    }

    /// The child's move in its parent part's frame: `frame · motion · frame⁻¹`.
    pub fn offset(&self) -> Transform {
        self.frame.mul(&self.motion_transform()).mul(&inverse(&self.frame))
    }
}

/// Every joint of one object: the [`JOINTS_KIND`] component's data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Joints {
    pub joints: Vec<Joint>,
}

impl Joints {
    /// The kept joints of a baked design, at their assembled pose.
    pub fn from_baked(model: &BakedModel) -> Joints {
        Joints { joints: model.joints.iter().take(MAX_JOINTS).map(Joint::from_baked).collect() }
    }

    /// The object's joints, if it has the component (`Err` if its data is not joints).
    pub fn read(o: &GameObject) -> Result<Option<Joints>, GameError> {
        match o.component(JOINTS_KIND) {
            Some(Component::Custom { data, .. }) => {
                let j: Joints = serde_json::from_value(data.clone()).map_err(|e| GameError::Invalid(format!("{}: joints: {e}", o.name)))?;
                j.validate()?;
                Ok(Some(j))
            }
            _ => Ok(None),
        }
    }

    /// Writes these joints into the object's component (adding it if there is room).
    pub fn write(&self, o: &mut GameObject) -> Result<(), GameError> {
        let data = serde_json::to_value(self).map_err(|e| GameError::Invalid(e.to_string()))?;
        if let Some(Component::Custom { data: d, .. }) = o.component_mut(JOINTS_KIND) {
            *d = data;
            return Ok(());
        }
        if o.components.len() >= MAX_COMPONENTS {
            return Err(GameError::TooManyComponents(o.id, MAX_COMPONENTS));
        }
        o.components.push(Component::Custom { kind: JOINTS_KIND.to_owned(), data });
        Ok(())
    }

    /// Finite numbers, bounded count, unique names.
    pub fn validate(&self) -> Result<(), GameError> {
        if self.joints.len() > MAX_JOINTS {
            return Err(GameError::Invalid(format!("{} joints, more than {MAX_JOINTS}", self.joints.len())));
        }
        let mut names = std::collections::BTreeSet::new();
        for j in &self.joints {
            let finite = j.value.is_finite()
                && j.speed.is_finite()
                && j.velocity.is_finite()
                && j.target.is_none_or(f64::is_finite)
                && j.limits.is_none_or(|l| l.iter().all(|v| v.is_finite()))
                && j.frame.is_finite();
            if !finite {
                return Err(GameError::NotFinite { field: "joint" });
            }
            if !names.insert(j.name.as_str()) {
                return Err(GameError::Invalid(format!("two joints are named {:?}", j.name)));
            }
        }
        Ok(())
    }

    pub fn get(&self, name: &str) -> Option<&Joint> {
        self.joints.iter().find(|j| j.name == name)
    }

    pub fn get_mut(&mut self, name: &str) -> Option<&mut Joint> {
        self.joints.iter_mut().find(|j| j.name == name)
    }

    pub fn names(&self) -> Vec<String> {
        self.joints.iter().map(|j| j.name.clone()).collect()
    }

    /// One step of every drive; true if any joint moved.
    pub fn step(&mut self, dt: f64) -> bool {
        self.joints.iter_mut().fold(false, |moved, j| j.step(dt) | moved)
    }

    /// Where each baked part of `model` sits now, by part path, in the design's frame: the part's
    /// own transform moved by every joint between it and the design's root. Parts no joint moves
    /// keep their baked transform.
    pub fn part_transforms(&self, model: &BakedModel) -> BTreeMap<String, Transform> {
        let rest: BTreeMap<&str, Transform> = model.parts.iter().map(|p| (p.path.as_str(), p.transform)).collect();
        // A part's move, applied on the left of its rest transform (design frame).
        let mut moved: BTreeMap<String, Transform> = BTreeMap::new();
        let mut pending: Vec<&Joint> = self.joints.iter().filter(|j| j.child != j.parent).collect();
        // Joints form a tree from the root; resolve parents first (bounded: each pass places one).
        for _ in 0..=pending.len() {
            let before = pending.len();
            pending.retain(|j| {
                let parent_is_placed = !pending_child(&self.joints, &j.parent) || moved.contains_key(&j.parent);
                if !parent_is_placed {
                    return true;
                }
                let parent_rest = rest.get(j.parent.as_str()).copied().unwrap_or(Transform::IDENTITY);
                let parent_move = moved.get(&j.parent).copied().unwrap_or(Transform::IDENTITY);
                // In the design frame: parent_rest · offset · parent_rest⁻¹, after the parent's own move.
                let local = parent_rest.mul(&j.offset()).mul(&inverse(&parent_rest));
                moved.insert(j.child.clone(), parent_move.mul(&local));
                false
            });
            if pending.is_empty() || pending.len() == before {
                break;
            }
        }
        model
            .parts
            .iter()
            .map(|p| {
                let m = moved.get(&p.path).copied().unwrap_or(Transform::IDENTITY);
                let t = m.mul(&p.transform);
                (p.path.clone(), Transform { rotation: quat_normalize(t.rotation), ..t })
            })
            .collect()
    }
}

/// Whether some joint has `part` as its child (so it must be placed before joints under it).
fn pending_child(joints: &[Joint], part: &str) -> bool {
    joints.iter().any(|j| j.child == part && j.child != j.parent)
}

/// A joint of an object in the world, by name.
pub fn joint(world: &World, id: ObjectId, name: &str) -> Result<Joint, GameError> {
    let o = world.scene.get(id).ok_or(GameError::NoObject(id))?;
    let joints = Joints::read(o)?.ok_or_else(|| GameError::Invalid(format!("{} has no joints", o.name)))?;
    joints.get(name).cloned().ok_or_else(|| GameError::Invalid(format!("{} has no joint named {name:?}", o.name)))
}

/// The names of an object's joints (empty if it has none).
pub fn joint_names(world: &World, id: ObjectId) -> Result<Vec<String>, GameError> {
    let o = world.scene.get(id).ok_or(GameError::NoObject(id))?;
    Ok(Joints::read(o)?.map(|j| j.names()).unwrap_or_default())
}

/// Changes one joint of an object and writes it back.
pub fn edit_joint<T>(world: &mut World, id: ObjectId, name: &str, f: impl FnOnce(&mut Joint) -> Result<T, GameError>) -> Result<T, GameError> {
    let o = world.scene.get_mut(id).ok_or(GameError::NoObject(id))?;
    let mut joints = Joints::read(o)?.ok_or_else(|| GameError::Invalid(format!("{} has no joints", o.name)))?;
    let j = joints.get_mut(name).ok_or_else(|| GameError::Invalid(format!("{} has no joint named {name:?}", o.name)))?;
    let out = f(j)?;
    joints.write(o)?;
    Ok(out)
}

/// Sets a joint's position now (clamped); returns the value set.
pub fn set_joint(world: &mut World, id: ObjectId, name: &str, value: f64) -> Result<f64, GameError> {
    if !value.is_finite() {
        return Err(GameError::NotFinite { field: "joint value" });
    }
    edit_joint(world, id, name, |j| Ok(j.set(value)))
}

/// Drives a joint toward `target` at `speed` per second (0: next step).
pub fn drive_joint(world: &mut World, id: ObjectId, name: &str, target: f64, speed: f64) -> Result<(), GameError> {
    edit_joint(world, id, name, |j| j.drive(target, speed))
}

/// Ends a joint's drive where it is.
pub fn stop_joint(world: &mut World, id: ObjectId, name: &str) -> Result<(), GameError> {
    edit_joint(world, id, name, |j| {
        j.target = None;
        j.velocity = 0.0;
        Ok(())
    })
}

/// One step of every object's joint drives.
pub fn step_joints(world: &mut World, dt: f64) {
    for o in world.scene.objects.iter_mut().filter(|o| o.active) {
        let Ok(Some(mut joints)) = Joints::read(o) else { continue };
        let driven = joints.joints.iter().any(|j| j.target.is_some() || j.velocity != 0.0);
        if driven {
            joints.step(dt);
            // Writing cannot fail: the component is already there.
            let _ = joints.write(o);
        }
    }
}
