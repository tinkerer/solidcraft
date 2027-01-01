//! The physics [`System`]: keeps a Rapier world in step with the scene's rigid bodies and colliders.
use std::collections::{BTreeMap, BTreeSet};

use rapier3d::prelude as rp;
use rapier3d::prelude::{
    ActiveCollisionTypes, ActiveHooks, ColliderBuilder, ColliderHandle, GenericJointBuilder, ImpulseJointHandle, JointAxesMask, JointAxis,
    PairFilterContext, PhysicsHooks, PhysicsWorld, Pose, QueryFilter, Ray, RigidBodyBuilder, RigidBodyHandle, Rotation, SolverFlags,
};
use serde_json::{Value, json};
use solidcraft_game_core::{
    BakedJoint, BakedModel, BodyKind, CadModel, ColliderShape, Component, GameError, GameEvent, GameObject, ObjectId, SCENE_LOADED, Scene, System,
    Transform, TransformCache, Vec3, World,
};

use crate::convert::{finite, inverse, pose, same_place, transform, vec3, vector};
use crate::requests::{self, JointDrive, RaycastRequest, Request};
use crate::scene_joint::{SceneJointSpec, x_onto};
use crate::shapes::{self, Piece};
use crate::vehicle::{Motor, Vehicle};

/// The message physics reports a problem with (a collider without baked data, a request that
/// does not parse, a body that blew up): `{message}`. Each distinct problem is reported once.
pub const WARNING_MESSAGE: &str = "physics.warning";
/// Sent when two colliders stop touching: `{a, b}` (the start is a [`GameEvent::Collision`]).
pub const COLLISION_END: &str = "collision_end";
/// Sent when a collider leaves a trigger: `{trigger, other}` (the entry is a
/// [`GameEvent::Trigger`]).
pub const TRIGGER_EXIT: &str = "trigger_exit";

/// The most bodies one world holds; objects past it get none (with a warning).
pub const MAX_BODIES: usize = 20_000;
/// The most colliders one world holds.
pub const MAX_COLLIDERS: usize = 50_000;
/// The most joints one object's design may bring.
pub const MAX_JOINTS_PER_OBJECT: usize = 256;
/// The most raycasts answered in one step.
pub const MAX_RAYCASTS_PER_STEP: usize = 1024;

/// How fast a position drive closes on its target: rate = this × the distance left (1/s).
const POSITION_GAIN: f64 = 10.0;
/// The fastest a position drive moves its joint (rad/s, or m/s for a slider).
const POSITION_MAX_RATE: f64 = 6.0;
/// How firmly a joint motor keeps its rate (as Play mode: a share of the rate error per step).
const MOTOR_FIRMNESS: f64 = 5000.0;
/// The most warnings kept for [`PhysicsSystem::notes`].
const MAX_NOTES: usize = 100;

/// A rotation that turns x onto z: a baked joint turns about (or slides along) its frame's z, and
/// Rapier's free joint axes here are x.
const X_TO_Z: [f32; 4] = [-0.5, -0.5, -0.5, 0.5];

/// What a world is stepped with.
#[derive(Debug, Clone, PartialEq)]
pub struct PhysicsSettings {
    /// Friction of a collider that sets none (0 to 10).
    pub friction: f64,
    /// Restitution of a collider that sets none (0 to 1).
    pub restitution: f64,
    /// kg/m³ of a body whose mass neither the object nor its CAD gives.
    pub density: f64,
    /// The longest solver step, s: a longer game step is cut into equal substeps (at most 16).
    pub max_substep: f64,
    /// Solver iterations per substep (1 to 16).
    pub solver_iterations: usize,
    /// Continuous collision detection for dynamic bodies (fast balls and shells do not tunnel).
    pub ccd: bool,
}

impl Default for PhysicsSettings {
    fn default() -> Self {
        PhysicsSettings { friction: 0.6, restitution: 0.05, density: 1000.0, max_substep: 1.0 / 60.0, solver_iterations: 4, ccd: true }
    }
}

/// What a ray met.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct RayHit {
    /// The object whose collider was hit.
    pub object: ObjectId,
    /// The object that owns the body the collider is on (the same, or an ancestor with the
    /// rigid body).
    pub body: ObjectId,
    pub point: Vec3,
    pub normal: Vec3,
    pub distance: f64,
}

/// A joint the bridge keeps, as [`PhysicsSystem::joints`] lists it.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct JointInfo {
    pub name: String,
    pub kind: String,
    /// rad or m, from the pose it was baked in.
    pub value: f64,
    pub limits: Option<[f64; 2]>,
}

/// A part of an articulated object that has a body of its own.
struct PartBody {
    path: String,
    handle: RigidBodyHandle,
}

struct Joint {
    name: String,
    kind: String,
    handle: ImpulseJointHandle,
    a: RigidBodyHandle,
    b: RigidBodyHandle,
    frame_a: Pose,
    frame_b: Pose,
    /// The axis a drive acts on and the value reads from; `None` for a rigid joint.
    axis: Option<JointAxis>,
    value: f64,
    drive: JointDrive,
    limits: Option<[f64; 2]>,
}

/// One object's body (and, for a design that kept its joints, its parts' bodies).
struct Built {
    signature: String,
    kind: BodyKind,
    handle: RigidBodyHandle,
    parts: Vec<PartBody>,
    joints: Vec<Joint>,
    /// Where the object was when physics last placed or read it (scene space).
    last: Transform,
    /// The object's world scale (kept as is when its transform is written back).
    scale: Vec3,
    colliders: usize,
}

/// A joint placed in the scene (see [`crate::scene_joint`]), on its child object's body.
struct SceneJoint {
    joint: Joint,
    /// The top of the chain the joint hangs from (the tank, the crane): behaviours and vehicles
    /// name the joint on it too.
    root: ObjectId,
    signature: String,
    child_handle: RigidBodyHandle,
    parent_handle: Option<RigidBodyHandle>,
    /// The fixed body a joint to the world hangs from.
    anchor: Option<RigidBodyHandle>,
}

/// Where a scene joint was first built, so it keeps its zero and limits when it is built again.
#[derive(Clone)]
struct Rest {
    signature: String,
    frame_a: Pose,
    frame_b: Pose,
    anchor_at: Pose,
}

/// Pairs of bodies that never touch: the parts of one articulated object (their designs were
/// built to fit), and the bodies of one chain of scene joints.
struct Filter<'a> {
    groups: &'a BTreeMap<(u32, u32), ObjectId>,
}

impl PhysicsHooks for Filter<'_> {
    fn filter_contact_pair(&self, context: &PairFilterContext) -> Option<SolverFlags> {
        if let (Some(ha), Some(hb)) = (context.rigid_body1, context.rigid_body2)
            && ha != hb
        {
            if let (Some(a), Some(b)) = (context.bodies.get(ha), context.bodies.get(hb))
                && a.user_data == b.user_data
            {
                return None;
            }
            if let (Some(a), Some(b)) = (self.groups.get(&ha.into_raw_parts()), self.groups.get(&hb.into_raw_parts()))
                && a == b
            {
                return None;
            }
        }
        Some(SolverFlags::COMPUTE_RIGID_IMPULSES)
    }
}

/// How long the rigid running gear takes to close on the speed and turn rate asked of it, s.
const GEAR_RESPONSE: f64 = 0.15;

/// A vehicle's push, turn and sideways grip for this step (scene space, N and N·m).
fn rigid_gear(v: &Vehicle, body: &rp::RigidBody, drive: f64, steer: f64, dt: f64) -> (rp::Vector, rp::Vector, rp::Vector) {
    let r = body.position().rotation;
    let forward = r * vector(v.forward).normalize_or_zero();
    let up = r * vector(v.up).normalize_or_zero();
    let mass = f64::from(body.mass());
    let linvel = body.linvel();
    let along = f64::from(linvel.dot(forward));
    let tau = GEAR_RESPONSE.max(2.0 * dt);
    let push = if v.max_speed > 0.0 {
        let top = if drive >= 0.0 {
            v.max_speed
        } else if v.reverse_speed > 0.0 {
            v.reverse_speed
        } else {
            v.max_speed
        };
        let want = drive * top;
        (mass * (want - along) / tau).clamp(-v.force.abs(), v.force.abs())
    } else {
        drive * v.force
    };
    // Steer +1 turns right: clockwise about up.
    let turn = if v.max_turn_rate > 0.0 {
        let spin = f64::from(body.angvel().dot(up));
        let want = -steer * v.max_turn_rate;
        let inertia = body.mass_properties().local_mprops.principal_inertia();
        let about_up = f64::from(inertia.x.max(inertia.y).max(inertia.z));
        (about_up * (want - spin) / tau).clamp(-v.torque.abs(), v.torque.abs())
    } else {
        -steer * v.torque
    };
    let sideways = linvel - forward * linvel.dot(forward) - up * linvel.dot(up);
    let grip_most = v.grip.clamp(0.0, 1.0) * v.force.abs();
    let side = if grip_most > 0.0 {
        let want = sideways * (-(mass / tau) as f32);
        let n = f64::from(want.length());
        if n > grip_most { want * (grip_most / n) as f32 } else { want }
    } else {
        rp::Vector::ZERO
    };
    let ok = |x: f64| if x.is_finite() { x as f32 } else { 0.0 };
    let side = if side.is_finite() { side } else { rp::Vector::ZERO };
    (forward * ok(push), up * ok(turn), side)
}

/// A joint's value now: how far its child has turned (or slid) from the pose it was built in.
fn joint_reading(bodies: &rp::RigidBodySet, j: &Joint) -> Option<f64> {
    let axis = j.axis?;
    let (a, b) = (bodies.get(j.a)?, bodies.get(j.b)?);
    let apart = (*a.position() * j.frame_a).inv_mul(&(*b.position() * j.frame_b));
    let turned = apart.rotation.to_scaled_axis();
    let now = match axis {
        JointAxis::LinX => f64::from(apart.translation.x),
        JointAxis::LinY => f64::from(apart.translation.y),
        JointAxis::LinZ => f64::from(apart.translation.z),
        JointAxis::AngX => f64::from(turned.x),
        JointAxis::AngY => f64::from(turned.y),
        JointAxis::AngZ => f64::from(turned.z),
    };
    now.is_finite().then_some(if angular(axis) { nearest_turn(j.value, now) } else { now })
}

/// Sets one joint's motor for the coming substep.
fn set_motor(joints: &mut rp::ImpulseJointSet, j: &Joint, firmness: f32) {
    let Some(axis) = j.axis else { return };
    let (rate, max_force) = match j.drive {
        JointDrive::Free => (None, None),
        JointDrive::Velocity { rate, max_force } => (Some(rate), max_force),
        JointDrive::Position { target, max_force } => {
            let target = j.limits.map_or(target, |l| target.clamp(l[0], l[1]));
            (Some((POSITION_GAIN * (target - j.value)).clamp(-POSITION_MAX_RATE, POSITION_MAX_RATE)), max_force)
        }
    };
    let Some(joint) = joints.get_mut(j.handle, rate.is_some()) else { return };
    match rate {
        Some(rate) => {
            joint.data.set_motor(axis, 0.0, rate as f32, 0.0, firmness).set_motor_max_force(axis, max_force.map_or(f32::MAX, |f| f as f32));
        }
        None => joint.data.motor_axes.remove(JointAxesMask::from(axis)),
    }
}

/// The physics bridge: add it to the systems a [`World`] steps (usually after behaviours, so
/// their requests act in the same step). See the crate documentation for the whole contract.
pub struct PhysicsSystem {
    settings: PhysicsSettings,
    world: PhysicsWorld,
    models: BTreeMap<String, BakedModel>,
    /// Friction and restitution by game material id, for colliders that set neither.
    materials: BTreeMap<String, (f64, f64)>,
    bodies: BTreeMap<ObjectId, Built>,
    scene_joints: BTreeMap<ObjectId, SceneJoint>,
    rest: BTreeMap<ObjectId, Rest>,
    /// The chain root of each jointed body, keyed by its handle's raw parts (handles are not `Ord`).
    groups: BTreeMap<(u32, u32), ObjectId>,
    vehicles: BTreeMap<ObjectId, (f64, f64)>,
    touching: BTreeMap<(ObjectId, ObjectId), f64>,
    inside: BTreeSet<(ObjectId, ObjectId)>,
    raycasts: Vec<RaycastRequest>,
    pending: Vec<Request>,
    forced: Vec<RigidBodyHandle>,
    cursor: usize,
    last_seen: Option<GameEvent>,
    warned: BTreeSet<String>,
    notes: Vec<String>,
}

impl Default for PhysicsSystem {
    fn default() -> Self {
        PhysicsSystem::new(PhysicsSettings::default())
    }
}

fn model_key(cad: &CadModel) -> String {
    format!("{}\u{0}{}\u{0}{}\u{0}{}", cad.design, cad.part, cad.configuration.as_deref().unwrap_or(""), cad.keep_joints)
}

fn rigid_body(o: &GameObject) -> Option<&solidcraft_game_core::RigidBody> {
    o.components.iter().find_map(|c| if let Component::RigidBody(b) = c { Some(b) } else { None })
}

fn colliders(o: &GameObject) -> impl Iterator<Item = &solidcraft_game_core::Collider> {
    o.components.iter().filter_map(|c| if let Component::Collider(c) = c { Some(c) } else { None })
}

fn cad_model(o: &GameObject) -> Option<&CadModel> {
    o.components.iter().find_map(|c| if let Component::CadModel(m) = c { Some(m) } else { None })
}

/// The axes a baked joint kind leaves free, the first being the one a drive acts on.
fn free_axes(kind: &str) -> Option<&'static [JointAxis]> {
    Some(match kind {
        "rigid" | "fixed" => &[],
        "revolute" => &[JointAxis::AngX],
        "slider" | "prismatic" => &[JointAxis::LinX],
        "cylindrical" => &[JointAxis::AngX, JointAxis::LinX],
        "ball" | "spherical" => &[JointAxis::AngX, JointAxis::AngY, JointAxis::AngZ],
        "planar" => &[JointAxis::LinY, JointAxis::LinZ, JointAxis::AngX],
        _ => return None,
    })
}

fn angular(axis: JointAxis) -> bool {
    matches!(axis, JointAxis::AngX | JointAxis::AngY | JointAxis::AngZ)
}

fn nearest_turn(before: f64, wrapped: f64) -> f64 {
    let tau = std::f64::consts::TAU;
    let ahead = wrapped - before;
    before + ahead - tau * (ahead / tau).round()
}

/// Which objects carry bodies and which colliders each body holds, in hierarchy order.
struct Layout {
    /// Body owners in hierarchy order: (object, kind, collider objects in hierarchy order).
    owners: Vec<(ObjectId, BodyKind, Vec<ObjectId>)>,
}

fn layout(scene: &Scene) -> Layout {
    let index = scene.index();
    let mut owner_of: BTreeMap<ObjectId, Option<ObjectId>> = BTreeMap::new();
    let mut owners: Vec<(ObjectId, BodyKind, Vec<ObjectId>)> = Vec::new();
    let mut slot: BTreeMap<ObjectId, usize> = BTreeMap::new();
    let mut inactive: BTreeSet<ObjectId> = BTreeSet::new();
    for &id in index.hierarchy_order() {
        let Some(o) = scene.get(id) else { continue };
        if !o.active || o.parent.is_some_and(|p| inactive.contains(&p)) {
            inactive.insert(id);
            continue;
        }
        let inherited = o.parent.and_then(|p| owner_of.get(&p).copied().flatten());
        let has_collider = colliders(o).next().is_some();
        let owner = if let Some(body) = rigid_body(o) {
            slot.insert(id, owners.len());
            owners.push((id, body.kind, Vec::new()));
            Some(id)
        } else if inherited.is_none() && has_collider {
            slot.insert(id, owners.len());
            owners.push((id, BodyKind::Static, Vec::new()));
            Some(id)
        } else {
            inherited
        };
        owner_of.insert(id, owner);
        if has_collider
            && let Some(at) = owner.and_then(|w| slot.get(&w).copied())
            && let Some(entry) = owners.get_mut(at)
        {
            entry.2.push(id);
        }
    }
    Layout { owners }
}

impl PhysicsSystem {
    pub fn new(settings: PhysicsSettings) -> PhysicsSystem {
        let mut world = PhysicsWorld::new();
        world.integration_parameters.num_solver_iterations = settings.solver_iterations.clamp(1, 16);
        PhysicsSystem {
            settings,
            world,
            models: BTreeMap::new(),
            materials: BTreeMap::new(),
            bodies: BTreeMap::new(),
            scene_joints: BTreeMap::new(),
            rest: BTreeMap::new(),
            groups: BTreeMap::new(),
            vehicles: BTreeMap::new(),
            touching: BTreeMap::new(),
            inside: BTreeSet::new(),
            raycasts: Vec::new(),
            pending: Vec::new(),
            forced: Vec::new(),
            cursor: 0,
            last_seen: None,
            warned: BTreeSet::new(),
            notes: Vec::new(),
        }
    }

    /// Gives physics the baked data of a design (what `game-build` wrote under `baked/`), for
    /// every object whose `CadModel` names `model.design`.
    pub fn add_model(&mut self, model: BakedModel) -> Result<(), GameError> {
        model.validate()?;
        self.models.insert(model.design.clone(), model);
        Ok(())
    }

    /// Gives physics the baked data for one exact `CadModel` (design, part, configuration and
    /// joints), as a built bundle keys it. Looked up before [`PhysicsSystem::add_model`]'s.
    pub fn add_model_for(&mut self, cad: &CadModel, model: BakedModel) -> Result<(), GameError> {
        model.validate()?;
        self.models.insert(model_key(cad), model);
        Ok(())
    }

    /// How a game material touches things: its friction (0 to 10) and restitution (0 to 1), used
    /// for every collider on an object with that material (or whose body's object has it) that
    /// sets neither itself. A host reads them from the game's material files (which take them
    /// from the CAD material). Bad numbers are refused.
    pub fn add_contact_material(&mut self, id: &str, friction: f64, restitution: f64) -> Result<(), GameError> {
        if !(friction.is_finite() && restitution.is_finite()) {
            return Err(GameError::NotFinite { field: "contact material" });
        }
        if self.materials.len() >= 10_000 && !self.materials.contains_key(id) {
            return Err(GameError::Invalid("more than 10 000 contact materials".into()));
        }
        self.materials.insert(id.chars().take(256).collect(), (friction.clamp(0.0, 10.0), restitution.clamp(0.0, 1.0)));
        Ok(())
    }

    fn model(&self, cad: &CadModel) -> Option<&BakedModel> {
        self.models.get(&model_key(cad)).or_else(|| self.models.get(&cad.design))
    }

    /// Problems found so far (the same as the [`WARNING_MESSAGE`]s sent), oldest first.
    pub fn notes(&self) -> &[String] {
        &self.notes
    }

    /// The objects that have bodies.
    pub fn bodies(&self) -> impl Iterator<Item = ObjectId> + '_ {
        self.bodies.keys().copied()
    }

    /// An object's linear (m/s) and angular (rad/s) velocity.
    pub fn velocity(&self, id: ObjectId) -> Option<(Vec3, Vec3)> {
        let b = self.world.bodies.get(self.bodies.get(&id)?.handle)?;
        Some((vec3(b.linvel()), vec3(b.angvel())))
    }

    /// Pushes a body now (the Rust form of [`requests::IMPULSE`]).
    pub fn apply_impulse(&mut self, id: ObjectId, impulse: Vec3, point: Option<Vec3>) -> Result<(), GameError> {
        if !finite(impulse) || point.is_some_and(|p| !finite(p)) {
            return Err(GameError::NotFinite { field: "impulse" });
        }
        let handle = self.bodies.get(&id).ok_or(GameError::NoObject(id))?.handle;
        let body = self.world.bodies.get_mut(handle).ok_or(GameError::NoObject(id))?;
        match point {
            Some(p) => body.apply_impulse_at_point(vector(impulse), vector(p), true),
            None => body.apply_impulse(vector(impulse), true),
        }
        Ok(())
    }

    /// Adds a force (N) for the next step only.
    pub fn add_force(&mut self, id: ObjectId, force: Vec3, point: Option<Vec3>) -> Result<(), GameError> {
        if !finite(force) || point.is_some_and(|p| !finite(p)) {
            return Err(GameError::NotFinite { field: "force" });
        }
        let handle = self.bodies.get(&id).ok_or(GameError::NoObject(id))?.handle;
        let body = self.world.bodies.get_mut(handle).ok_or(GameError::NoObject(id))?;
        match point {
            Some(p) => body.add_force_at_point(vector(force), vector(p), true),
            None => body.add_force(vector(force), true),
        }
        self.forced.push(handle);
        Ok(())
    }

    /// Sets a body's velocity (either part may be left as it is).
    pub fn set_velocity(&mut self, id: ObjectId, linear: Option<Vec3>, angular: Option<Vec3>) -> Result<(), GameError> {
        if linear.is_some_and(|v| !finite(v)) || angular.is_some_and(|v| !finite(v)) {
            return Err(GameError::NotFinite { field: "velocity" });
        }
        let handle = self.bodies.get(&id).ok_or(GameError::NoObject(id))?.handle;
        let body = self.world.bodies.get_mut(handle).ok_or(GameError::NoObject(id))?;
        if let Some(v) = linear {
            body.set_linvel(vector(v), true);
        }
        if let Some(w) = angular {
            body.set_angvel(vector(w), true);
        }
        Ok(())
    }

    /// Drives one of the joints an object's design kept, by name. The drive stays until changed.
    pub fn set_joint_drive(&mut self, id: ObjectId, joint: &str, drive: JointDrive) -> Result<(), GameError> {
        let ok = |v: f64| v.is_finite() && v.abs() <= crate::convert::MAX_MAGNITUDE;
        let valid = match drive {
            JointDrive::Free => true,
            JointDrive::Velocity { rate: v, max_force } | JointDrive::Position { target: v, max_force } => {
                ok(v) && max_force.is_none_or(|f| ok(f) && f >= 0.0)
            }
        };
        if !valid {
            return Err(GameError::NotFinite { field: "joint drive" });
        }
        if !self.bodies.contains_key(&id) {
            return Err(GameError::NoObject(id));
        }
        let j = self.joint_mut(id, joint).ok_or_else(|| GameError::Invalid(format!("object {} has no joint {joint:?}", id.0)))?;
        if j.axis.is_none() {
            return Err(GameError::Invalid(format!("joint {joint:?} is rigid and cannot be driven")));
        }
        j.drive = drive;
        Ok(())
    }

    /// The joints an object drives: those its design kept, the scene joint on its own body, and
    /// the scene joints of the chain it heads.
    fn joints_of(&self, id: ObjectId) -> impl Iterator<Item = &Joint> + '_ {
        let kept = self.bodies.get(&id).into_iter().flat_map(|b| b.joints.iter());
        let placed = self.scene_joints.iter().filter(move |(child, s)| **child == id || s.root == id).map(|(_, s)| &s.joint);
        kept.chain(placed)
    }

    fn joint_mut(&mut self, id: ObjectId, name: &str) -> Option<&mut Joint> {
        if let Some(b) = self.bodies.get_mut(&id)
            && let Some(at) = b.joints.iter().position(|j| j.name == name)
        {
            return b.joints.get_mut(at);
        }
        if let Some(s) = self.scene_joints.get(&id)
            && s.joint.name == name
        {
            return self.scene_joints.get_mut(&id).map(|s| &mut s.joint);
        }
        self.scene_joints.values_mut().find(|s| s.root == id && s.joint.name == name).map(|s| &mut s.joint)
    }

    /// An object's joints and their values: the ones its design kept, the scene joint on its
    /// body and those of the chain it heads.
    pub fn joints(&self, id: ObjectId) -> Vec<JointInfo> {
        self.joints_of(id).map(|j| JointInfo { name: j.name.clone(), kind: j.kind.clone(), value: j.value, limits: j.limits }).collect()
    }

    /// One joint's value (as [`PhysicsSystem::joints`] finds it): rad for a turning joint, m for
    /// a sliding one.
    pub fn joint_value(&self, id: ObjectId, joint: &str) -> Option<f64> {
        self.joints_of(id).find(|j| j.name == joint).map(|j| j.value)
    }

    /// Where each part of an articulated object is (scene space), by its path in the design:
    /// what a renderer draws the parts at. Parts without a body of their own ride on the object.
    pub fn part_transforms(&self, id: ObjectId) -> Vec<(String, Transform)> {
        let Some(b) = self.bodies.get(&id) else { return Vec::new() };
        b.parts.iter().filter_map(|p| Some((p.path.clone(), transform(self.world.bodies.get(p.handle)?.position(), [1.0; 3])))).collect()
    }

    /// The first solid collider along a ray from `origin` (scene space), within `max_distance`
    /// metres, leaving out the colliders of `exclude` (and its body). Triggers are not hit.
    pub fn raycast(&self, origin: Vec3, direction: Vec3, max_distance: f64, exclude: Option<ObjectId>) -> Option<RayHit> {
        let length = direction.iter().map(|c| c * c).sum::<f64>().sqrt();
        if !finite(origin) || !finite(direction) || !(length > 1e-12) || !max_distance.is_finite() || max_distance < 0.0 {
            return None;
        }
        let dir = [direction[0] / length, direction[1] / length, direction[2] / length];
        let skip = exclude.map_or(u128::MAX, |e| u128::from(e.0));
        let bodies = &self.world.bodies;
        let keep = move |_h: ColliderHandle, c: &rp::Collider| {
            let body = c.parent().and_then(|p| bodies.get(p)).map_or(u128::MAX - 1, |b| b.user_data);
            c.user_data != skip && body != skip
        };
        let filter = QueryFilter::default().exclude_sensors().predicate(&keep);
        let ray = Ray::new(vector(origin), vector(dir));
        let (handle, hit) = self.world.cast_ray_and_get_normal(&ray, max_distance.min(crate::convert::MAX_MAGNITUDE) as f32, true, filter)?;
        let collider = self.world.colliders.get(handle)?;
        let object = ObjectId(u64::try_from(collider.user_data).ok()?);
        let body = collider.parent().and_then(|p| self.world.bodies.get(p)).and_then(|b| u64::try_from(b.user_data).ok()).map_or(object, ObjectId);
        let distance = f64::from(hit.time_of_impact);
        let point = [origin[0] + dir[0] * distance, origin[1] + dir[1] * distance, origin[2] + dir[2] * distance];
        Some(RayHit { object, body, point, normal: vec3(hit.normal), distance })
    }

    fn warn(&mut self, world: &mut World, text: String) {
        if self.warned.len() > 10_000 {
            self.warned.clear();
        }
        if self.warned.insert(text.clone()) {
            world.message(WARNING_MESSAGE, None, json!({ "message": text }));
            if self.notes.len() >= MAX_NOTES {
                self.notes.remove(0);
            }
            self.notes.push(text);
        }
    }

    /// Removes every body (a new scene was loaded).
    fn clear(&mut self) {
        let settings = self.settings.clone();
        let models = std::mem::take(&mut self.models);
        let materials = std::mem::take(&mut self.materials);
        let (warned, notes) = (std::mem::take(&mut self.warned), std::mem::take(&mut self.notes));
        *self = PhysicsSystem::new(settings);
        self.models = models;
        self.materials = materials;
        self.warned = warned;
        self.notes = notes;
    }

    fn remove(&mut self, id: ObjectId) {
        if let Some(s) = self.scene_joints.remove(&id)
            && let Some(anchor) = s.anchor
        {
            self.world.remove_body(anchor);
        }
        if let Some(b) = self.bodies.remove(&id) {
            for p in &b.parts {
                self.world.remove_body(p.handle);
            }
            self.world.remove_body(b.handle);
            self.forced.retain(|h| *h != b.handle);
        }
        self.vehicles.remove(&id);
    }

    /// What a body is built from: if this changes, the body is built again.
    fn signature(scene: &Scene, owner: ObjectId, kind: BodyKind, attached: &[ObjectId], scale: Vec3) -> String {
        let mut parts: Vec<Value> = Vec::with_capacity(attached.len() + 1);
        let body = scene.get(owner).and_then(rigid_body);
        parts.push(json!([owner.0, format!("{kind:?}"), body.map(|b| (b.mass, b.linear_damping, b.angular_damping, b.gravity_scale)), scale]));
        for id in attached {
            let Some(o) = scene.get(*id) else { continue };
            let shape: Vec<&Component> =
                o.components.iter().filter(|c| matches!(c, Component::Collider(_) | Component::CadModel(_) | Component::Material(_))).collect();
            // A collider below the owner keeps its place on the body: its chain of local
            // transforms is part of what the body is.
            let mut chain = Vec::new();
            let mut at = Some(*id);
            while let Some(a) = at.filter(|a| *a != owner) {
                let Some(o) = scene.get(a) else { break };
                chain.push(o.transform);
                at = o.parent;
                if chain.len() > solidcraft_game_core::MAX_DEPTH {
                    break;
                }
            }
            parts.push(json!([id.0, shape, chain]));
        }
        Value::Array(parts).to_string()
    }

    /// Builds one object's body, its colliders and (for a design that kept its joints) its parts
    /// and joints.
    fn build(&mut self, world: &mut World, cache: &TransformCache, owner: ObjectId, kind: BodyKind, attached: &[ObjectId], signature: String) {
        let Some(o) = world.scene.get(owner) else { return };
        let body_spec = rigid_body(o).cloned().unwrap_or_default();
        let owner_world = cache.get(owner).unwrap_or(Transform::IDENTITY);
        let owner_pose = pose(&owner_world);
        let moving = kind != BodyKind::Static;
        let mut warnings: Vec<String> = Vec::new();

        let builder = match kind {
            BodyKind::Dynamic => RigidBodyBuilder::dynamic(),
            BodyKind::Kinematic => RigidBodyBuilder::kinematic_position_based(),
            BodyKind::Static => RigidBodyBuilder::fixed(),
        };
        let damping = |d: f64| if d.is_finite() { d.clamp(0.0, 1000.0) as f32 } else { 0.0 };
        let mut builder = builder
            .pose(owner_pose)
            .user_data(u128::from(owner.0))
            .linear_damping(damping(body_spec.linear_damping))
            .angular_damping(damping(body_spec.angular_damping))
            .ccd_enabled(self.settings.ccd && kind == BodyKind::Dynamic);
        if let Some(g) = body_spec.gravity_scale.filter(|g| g.is_finite() && g.abs() <= 1000.0) {
            builder = builder.gravity_scale(g as f32);
        }
        // A body built again keeps its speed; a new one starts at its initial velocity.
        let (linvel, angvel) = match self.bodies.get(&owner).and_then(|b| self.world.bodies.get(b.handle)) {
            Some(old) => (old.linvel(), old.angvel()),
            None => (if finite(body_spec.initial_velocity) { vector(body_spec.initial_velocity) } else { rp::Vector::ZERO }, rp::Vector::ZERO),
        };
        if kind == BodyKind::Dynamic {
            builder = builder.linvel(linvel).angvel(angvel);
        }
        self.remove(owner);
        if self.bodies.len() >= MAX_BODIES {
            self.warn(world, format!("more than {MAX_BODIES} bodies: object {} has none", owner.0));
            return;
        }
        let handle = self.world.insert_body(builder);

        // The articulated case: a moving object whose design kept its joints.
        let articulated = moving
            .then(|| cad_model(o).filter(|c| c.keep_joints).and_then(|c| self.model(c).map(|m| (c.clone(), m.clone()))))
            .flatten()
            .filter(|(_, m)| !m.joints.is_empty())
            .filter(|_| colliders(o).any(|c| matches!(c.shape, ColliderShape::FromCad)));

        // Pieces on the main body: (collider object, piece, collider spec).
        let mut pieces: Vec<(ObjectId, Piece, solidcraft_game_core::Collider)> = Vec::new();
        let mut part_owner: BTreeMap<usize, usize> = BTreeMap::new();
        let mut own_parts: Vec<usize> = Vec::new();
        if let Some((cad, model)) = &articulated {
            let children: BTreeSet<&str> = model.joints.iter().map(|j| j.child.as_str()).filter(|c| !c.is_empty()).collect();
            for (i, p) in shapes::chosen_parts(model, cad) {
                if children.contains(p.path.as_str()) {
                    part_owner.insert(i, own_parts.len() + 1);
                    own_parts.push(i);
                } else {
                    part_owner.insert(i, 0);
                }
            }
        }
        for id in attached {
            let Some(c_obj) = world.scene.get(*id) else { continue };
            let c_world = cache.get(*id).unwrap_or(owner_world);
            let rel = owner_pose.inv_mul(&pose(&c_world));
            let scale = c_world.scale;
            for spec in colliders(c_obj) {
                match &spec.shape {
                    ColliderShape::FromCad => {
                        let Some(cad) = cad_model(c_obj) else {
                            warnings.push(format!("object {}: a collider from CAD on an object without a CAD model", id.0));
                            continue;
                        };
                        let Some(model) = self.model(cad) else {
                            warnings.push(format!("object {}: no baked data for {:?}; its collider from CAD is left out", id.0, cad.design));
                            continue;
                        };
                        let only: Option<Vec<usize>> =
                            (*id == owner && articulated.is_some()).then(|| part_owner.iter().filter(|(_, b)| **b == 0).map(|(i, _)| *i).collect());
                        for mut piece in shapes::from_cad(model, cad, scale, moving, only.as_deref()) {
                            piece.at = rel * piece.at;
                            pieces.push((*id, piece, spec.clone()));
                        }
                    }
                    shape => match shapes::primitive(shape, scale) {
                        Ok(Some(mut piece)) => {
                            piece.at = rel * piece.at;
                            pieces.push((*id, piece, spec.clone()));
                        }
                        Ok(None) => {}
                        Err(e) => warnings.push(format!("object {}: {e}", id.0)),
                    },
                }
            }
        }

        // Bodies of the articulated object's jointed parts.
        let mut part_bodies: Vec<PartBody> = Vec::new();
        let mut part_pieces: Vec<Vec<(Piece, solidcraft_game_core::Collider)>> = Vec::new();
        if let Some((cad, model)) = &articulated {
            let spec = colliders(o).find(|c| matches!(c.shape, ColliderShape::FromCad)).cloned().unwrap_or_default();
            for &i in &own_parts {
                let Some(part) = model.parts.get(i) else { continue };
                if self.bodies.len() + part_bodies.len() + 1 >= MAX_BODIES {
                    warnings.push(format!("more than {MAX_BODIES} bodies: part {:?} of object {} has none", part.path, owner.0));
                    break;
                }
                let at = owner_pose * pose(&part.transform);
                let b = self.world.insert_body(
                    RigidBodyBuilder::dynamic()
                        .pose(at)
                        .user_data(u128::from(owner.0))
                        .linvel(linvel)
                        .ccd_enabled(self.settings.ccd)
                        .linear_damping(damping(body_spec.linear_damping))
                        .angular_damping(damping(body_spec.angular_damping)),
                );
                let place = |p: Vec3| p;
                let hulls = shapes::part_hulls(part, &place);
                part_pieces.push(hulls.into_iter().map(|shape| (Piece { shape, at: Pose::IDENTITY, part: Some(i) }, spec.clone())).collect());
                part_bodies.push(PartBody { path: part.path.clone(), handle: b });
            }
            let _ = cad;
        }

        // Masses: the object's own, shared by volume; else each CAD part's; else the density.
        let all_solid_volume: f64 = pieces
            .iter()
            .filter(|(_, _, s)| !s.trigger)
            .map(|(_, p, _)| shapes::volume(&p.shape))
            .chain(part_pieces.iter().flatten().filter(|(_, s)| !s.trigger).map(|(p, _)| shapes::volume(&p.shape)))
            .sum();
        let mass_total = body_spec.mass.filter(|m| m.is_finite() && *m > 0.0 && *m <= 1.0e9);
        let model_for_mass = articulated.as_ref().map(|(_, m)| m.clone()).or_else(|| cad_model(o).and_then(|c| self.model(c)).cloned());
        let part_volume = |i: usize| -> f64 {
            pieces
                .iter()
                .map(|(_, p, _)| p)
                .chain(part_pieces.iter().flatten().map(|(p, _)| p))
                .filter(|p| p.part == Some(i))
                .map(|p| shapes::volume(&p.shape))
                .sum()
        };
        let density_of = |piece: &Piece| -> f64 {
            if let Some(m) = mass_total {
                return if all_solid_volume > 0.0 { m / all_solid_volume } else { 0.0 };
            }
            if let (Some(i), Some(model)) = (piece.part, model_for_mass.as_ref())
                && let Some(m) = model.parts.get(i).and_then(|p| p.mass).filter(|m| m.is_finite() && *m > 0.0)
            {
                let v = part_volume(i);
                if v > 0.0 {
                    return m / v;
                }
            }
            self.settings.density
        };
        let settings = self.settings.clone();
        let material_of = |id: ObjectId| -> Option<(f64, f64)> {
            let own = |o: &GameObject| o.components.iter().find_map(|c| if let Component::Material(m) = c { Some(m.id.clone()) } else { None });
            let id = world.scene.get(id).and_then(own).or_else(|| world.scene.get(owner).and_then(own))?;
            self.materials.get(&id).copied()
        };
        let make = |object: ObjectId, piece: &Piece, spec: &solidcraft_game_core::Collider, hooks: bool| -> ColliderBuilder {
            let contact = material_of(object);
            let friction = spec.friction.filter(|f| f.is_finite()).or(contact.map(|c| c.0)).unwrap_or(settings.friction).clamp(0.0, 10.0);
            let restitution = spec.restitution.filter(|r| r.is_finite()).or(contact.map(|c| c.1)).unwrap_or(settings.restitution).clamp(0.0, 1.0);
            let density = if spec.trigger { 0.0 } else { density_of(piece).clamp(0.0, 1.0e6) };
            let mut b = ColliderBuilder::new(piece.shape.clone())
                .position(piece.at)
                .user_data(u128::from(object.0))
                .friction(friction as f32)
                .restitution(restitution as f32)
                // As game materials combine them: a bouncy ball bounces off anything.
                .restitution_combine_rule(rp::CoefficientCombineRule::Max)
                .density(density as f32)
                .sensor(spec.trigger);
            if spec.trigger {
                b = b.active_collision_types(ActiveCollisionTypes::all());
            }
            if hooks {
                b = b.active_hooks(ActiveHooks::FILTER_CONTACT_PAIRS);
            }
            b
        };
        let total_colliders: usize = self.bodies.values().map(|b| b.colliders).sum();
        let mut count = 0usize;
        // Every collider asks the filter: a body may join a chain of scene joints at any time.
        let hooks = true;
        let mut built_colliders = Vec::new();
        for (object, piece, spec) in &pieces {
            built_colliders.push((make(*object, piece, spec, hooks), handle));
        }
        for (pb, list) in part_bodies.iter().zip(&part_pieces) {
            for (piece, spec) in list {
                built_colliders.push((make(owner, piece, spec, true), pb.handle));
            }
        }
        for (c, parent) in built_colliders {
            if total_colliders + count >= MAX_COLLIDERS {
                warnings.push(format!("more than {MAX_COLLIDERS} colliders: object {} lost some", owner.0));
                break;
            }
            self.world.insert_collider(c, Some(parent));
            count += 1;
        }

        // A moving body with nothing solid on it (a joint's pivot, a wheel drawn but not touching)
        // still needs a mass: its own, or a kilogram.
        if kind == BodyKind::Dynamic
            && !pieces.iter().any(|(_, _, s)| !s.trigger)
            && part_pieces.iter().flatten().all(|(_, s)| s.trigger)
            && let Some(b) = self.world.bodies.get_mut(handle)
        {
            let m = mass_total.unwrap_or(1.0) as f32;
            // As a ball of 0.3 m: enough to turn on its joint without flying round it.
            let inertia = 0.4 * m * 0.09;
            b.set_additional_mass_properties(rp::MassProperties::new(rp::Vector::ZERO, m, rp::Vector::splat(inertia)), true);
        }

        // Joints between the parts.
        let mut joints = Vec::new();
        if let Some((cad, model)) = &articulated {
            let body_of = |path: &str| -> Option<(RigidBodyHandle, Transform)> {
                if path.is_empty() {
                    return Some((handle, Transform::IDENTITY));
                }
                let i = model.parts.iter().position(|p| p.path == path)?;
                match part_owner.get(&i) {
                    Some(0) => Some((handle, Transform::IDENTITY)),
                    Some(k) => part_bodies.get(k - 1).map(|pb| (pb.handle, model.parts.get(i).map_or(Transform::IDENTITY, |p| p.transform))),
                    None => None,
                }
            };
            let part_transform = |path: &str| model.parts.iter().find(|p| p.path == path).map_or(Transform::IDENTITY, |p| p.transform);
            for j in model.joints.iter().take(MAX_JOINTS_PER_OBJECT) {
                match self.joint(j, &body_of, &part_transform) {
                    Ok(Some(joint)) => joints.push(joint),
                    Ok(None) => {}
                    Err(e) => warnings.push(format!("object {} ({}): {e}", owner.0, cad.design)),
                }
            }
            if model.joints.len() > MAX_JOINTS_PER_OBJECT {
                warnings.push(format!("object {}: more than {MAX_JOINTS_PER_OBJECT} joints; the rest are left out", owner.0));
            }
        }

        self.bodies.insert(
            owner,
            Built { signature, kind, handle, parts: part_bodies, joints, last: owner_world, scale: owner_world.scale, colliders: count },
        );
        for w in warnings {
            self.warn(world, w);
        }
    }

    fn joint(
        &mut self,
        j: &BakedJoint,
        body_of: &dyn Fn(&str) -> Option<(RigidBodyHandle, Transform)>,
        part_transform: &dyn Fn(&str) -> Transform,
    ) -> Result<Option<Joint>, String> {
        let axes = free_axes(&j.kind).ok_or_else(|| format!("joint {:?} is of a kind physics does not know ({:?}); left out", j.name, j.kind))?;
        let (Some((a, design_a)), Some((b, design_b))) = (body_of(&j.parent), body_of(&j.child)) else {
            return Err(format!("joint {:?} joins a part that has no body; left out", j.name));
        };
        if a == b {
            return Ok(None);
        }
        if !j.frame.is_finite() {
            return Err(format!("joint {:?} has a frame that is not finite; left out", j.name));
        }
        // The joint frame in the design's frame, then in each body's.
        let frame = part_transform(&j.parent).mul(&j.frame);
        let turn = Pose::from_rotation(Rotation::from_xyzw(X_TO_Z[0], X_TO_Z[1], X_TO_Z[2], X_TO_Z[3]));
        let frame_a = pose(&inverse(&design_a).mul(&frame)) * turn;
        let frame_b = pose(&inverse(&design_b).mul(&frame)) * turn;
        let locked = axes.iter().fold(JointAxesMask::LOCKED_FIXED_AXES, |m, axis| m.difference(JointAxesMask::from(*axis)));
        let mut data = GenericJointBuilder::new(locked).local_frame1(frame_a).local_frame2(frame_b).contacts_enabled(false).build();
        let limits = j.limits.filter(|l| l[0].is_finite() && l[1].is_finite()).map(|l| [l[0].min(l[1]), l[0].max(l[1])]);
        let axis = axes.first().copied();
        if let (Some(axis), Some(l)) = (axis, limits) {
            data.set_limits(axis, [l[0] as f32, l[1] as f32]);
        }
        let handle = self.world.insert_impulse_joint(a, b, data);
        Ok(Some(Joint {
            name: j.name.clone(),
            kind: j.kind.clone(),
            handle,
            a,
            b,
            frame_a,
            frame_b,
            axis,
            value: 0.0,
            drive: JointDrive::Free,
            limits,
        }))
    }

    /// Brings the bodies in line with the scene: new ones built, gone ones removed, changed ones
    /// built again, and moved ones placed where the scene now has them.
    fn sync(&mut self, world: &mut World, cache: &TransformCache) {
        let layout = layout(&world.scene);
        let wanted: BTreeSet<ObjectId> = layout.owners.iter().map(|(id, _, _)| *id).collect();
        let gone: Vec<ObjectId> = self.bodies.keys().filter(|id| !wanted.contains(id)).copied().collect();
        for id in gone {
            self.remove(id);
        }
        for (owner, kind, attached) in &layout.owners {
            let scale = cache.get(*owner).map_or([1.0; 3], |t| t.scale);
            let signature = PhysicsSystem::signature(&world.scene, *owner, *kind, attached, scale);
            if self.bodies.get(owner).is_some_and(|b| b.signature == signature) {
                continue;
            }
            self.build(world, cache, *owner, *kind, attached, signature);
        }
        self.sync_scene_joints(world);
        // Follow the scene: kinematic bodies every step, the others when a behaviour moved them.
        for (id, b) in &mut self.bodies {
            let Some(now) = cache.get(*id) else { continue };
            if !now.is_finite() {
                continue;
            }
            match b.kind {
                BodyKind::Kinematic => {
                    if let Some(body) = self.world.bodies.get_mut(b.handle) {
                        body.set_next_kinematic_position(pose(&now));
                    }
                    b.last = now;
                }
                BodyKind::Static | BodyKind::Dynamic => {
                    if same_place(&now, &b.last, 1e-6) {
                        continue;
                    }
                    let (old, new) = (pose(&b.last), pose(&now));
                    let delta = new * old.inverse();
                    if let Some(body) = self.world.bodies.get_mut(b.handle) {
                        body.set_position(new, true);
                    }
                    for p in &b.parts {
                        if let Some(body) = self.world.bodies.get_mut(p.handle) {
                            let at = delta * *body.position();
                            body.set_position(at, true);
                        }
                    }
                    b.last = now;
                }
            }
        }
    }

    fn request(&mut self, world: &mut World, r: Request) {
        let result = match r {
            Request::Impulse { target, impulse, point } => self.apply_impulse(target, impulse, point),
            Request::TorqueImpulse { target, torque } => (|| {
                let handle = self.bodies.get(&target).ok_or(GameError::NoObject(target))?.handle;
                let body = self.world.bodies.get_mut(handle).ok_or(GameError::NoObject(target))?;
                body.apply_torque_impulse(vector(torque), true);
                Ok(())
            })(),
            Request::Force { target, force, point } => self.add_force(target, force, point),
            Request::SetVelocity { target, linear, angular } => self.set_velocity(target, linear, angular),
            Request::Joint { target, joint, drive } => self.set_joint_drive(target, &joint, drive),
            Request::Vehicle { target, drive, steer } => {
                if self.bodies.contains_key(&target) {
                    self.vehicles.insert(target, (drive, steer));
                    Ok(())
                } else {
                    Err(GameError::NoObject(target))
                }
            }
            Request::Raycast(r) => {
                if self.raycasts.len() < MAX_RAYCASTS_PER_STEP {
                    self.raycasts.push(r);
                    Ok(())
                } else {
                    Err(GameError::Invalid(format!("more than {MAX_RAYCASTS_PER_STEP} raycasts in one step")))
                }
            }
        };
        if let Err(e) = result {
            self.warn(world, format!("physics request refused: {e}"));
        }
    }

    /// Reads the events since the last step: physics requests, and scene loads.
    fn read_events(&mut self, world: &mut World) {
        let events = world.events();
        let still_there = self.cursor > 0 && self.cursor <= events.len() && events.get(self.cursor - 1) == self.last_seen.as_ref();
        let from = if still_there { self.cursor } else { 0 };
        let mut requests = Vec::new();
        let mut errors = Vec::new();
        let mut reload = false;
        for e in events.iter().skip(from) {
            if let GameEvent::Message { name, data, .. } = e
                && name == SCENE_LOADED
                && !data.get("additive").and_then(Value::as_bool).unwrap_or(false)
            {
                reload = true;
                requests.clear();
                continue;
            }
            match requests::parse(e) {
                Some(Ok(r)) if requests.len() < requests::MAX_REQUESTS_PER_STEP => requests.push(r),
                Some(Ok(_)) => errors.push(format!("more than {} physics requests in one step", requests::MAX_REQUESTS_PER_STEP)),
                Some(Err(why)) => errors.push(why),
                None => {}
            }
        }
        if reload {
            self.clear();
        }
        for e in errors {
            self.warn(world, e);
        }
        self.pending = requests;
    }

    /// Vehicle inputs become joint drives or pushes.
    fn drive_vehicles(&mut self, world: &World, dt: f64) {
        let ids: Vec<ObjectId> = self.bodies.keys().copied().collect();
        for id in ids {
            let Some(o) = world.scene.get(id) else { continue };
            let Some(Ok(v)) = Vehicle::of(o) else { continue };
            let (drive, steer) = self.vehicles.get(&id).copied().unwrap_or_else(|| {
                let action = |a: &Option<String>| a.as_deref().map_or(0.0, |name| world.input.action(&world.game.input, name));
                (action(&v.drive_action), action(&v.steer_action))
            });
            let max_force = (v.max_force > 0.0).then_some(v.max_force);
            for (joint, motor) in v.motors(drive, steer) {
                let drive = match motor {
                    Motor::Rate(rate) => JointDrive::Velocity { rate, max_force },
                    Motor::Angle(target) => JointDrive::Position { target, max_force },
                };
                let _ = self.set_joint_drive(id, joint, drive);
            }
            if v.force != 0.0 || v.torque != 0.0 {
                let Some(b) = self.bodies.get(&id) else { continue };
                let handle = b.handle;
                if let Some(body) = self.world.bodies.get_mut(handle) {
                    let (push, turn, side) = rigid_gear(&v, body, drive.clamp(-1.0, 1.0), steer.clamp(-1.0, 1.0), dt);
                    body.add_force(push + side, true);
                    body.add_torque(turn, true);
                    self.forced.push(handle);
                }
            }
        }
    }

    /// Sets each joint motor for the coming step.
    fn motors(&mut self, dt: f64) {
        let firmness = (MOTOR_FIRMNESS / dt) as f32;
        for j in self.bodies.values().flat_map(|b| b.joints.iter()).chain(self.scene_joints.values().map(|s| &s.joint)) {
            set_motor(&mut self.world.impulse_joints, j, firmness);
        }
    }

    /// Reads each joint's value off its bodies.
    fn read_joints(&mut self) {
        let bodies = &self.world.bodies;
        for j in self.bodies.values_mut().flat_map(|b| b.joints.iter_mut()).chain(self.scene_joints.values_mut().map(|s| &mut s.joint)) {
            if let Some(v) = joint_reading(bodies, j) {
                j.value = v;
            }
        }
    }

    /// Builds, keeps or drops the joints placed in the scene, after the bodies are in line.
    fn sync_scene_joints(&mut self, world: &mut World) {
        let mut warnings: Vec<String> = Vec::new();
        let mut seen: BTreeSet<ObjectId> = BTreeSet::new();
        let mut roots: BTreeMap<ObjectId, ObjectId> = BTreeMap::new();
        for id in world.scene.hierarchy_order() {
            let Some(o) = world.scene.get(id) else { continue };
            let spec = match SceneJointSpec::of(o) {
                None => continue,
                Some(Ok(s)) if !s.enabled => continue,
                Some(Ok(s)) => s,
                Some(Err(e)) => {
                    warnings.push(e);
                    continue;
                }
            };
            // An inactive object, or one without a body of its own, has no joint.
            let Some(built) = self.bodies.get(&id) else { continue };
            if built.kind != BodyKind::Dynamic {
                warnings.push(format!("object {} ({}): a joint needs a dynamic rigid body; left out", id.0, o.name));
                continue;
            }
            let (child_handle, scale) = (built.handle, built.scale);
            let parent = if spec.world {
                None
            } else if let Some(c) = spec.connected {
                let c = ObjectId(c);
                if c == id || !self.bodies.contains_key(&c) {
                    warnings.push(format!("object {} ({}): joint connected to object {}, which has no body; left out", id.0, o.name, c.0));
                    continue;
                }
                Some(c)
            } else {
                let mut at = o.parent;
                let mut depth = 0;
                while let Some(p) = at.filter(|p| !self.bodies.contains_key(p)) {
                    at = world.scene.get(p).and_then(|x| x.parent);
                    depth += 1;
                    if depth > solidcraft_game_core::MAX_DEPTH {
                        at = None;
                    }
                }
                at
            };
            let parent_handle = parent.and_then(|p| self.bodies.get(&p)).map(|b| b.handle);
            let root = parent.map_or(id, |p| roots.get(&p).copied().unwrap_or(p));
            roots.insert(id, root);
            let name = spec.name_or(o);
            let signature = serde_json::to_string(&(&spec, parent.map(|p| p.0), &name)).unwrap_or_default();
            seen.insert(id);
            if let Some(old) = self.scene_joints.get_mut(&id)
                && old.signature == signature
                && old.child_handle == child_handle
                && old.parent_handle == parent_handle
                && self.world.impulse_joints.get(old.joint.handle).is_some()
            {
                old.root = root;
                continue;
            }
            let old = self.scene_joints.remove(&id);
            if let Some(old) = &old {
                self.world.impulse_joints.remove(old.joint.handle, true);
                if let Some(a) = old.anchor {
                    self.world.remove_body(a);
                }
            }
            let Some(axes) = free_axes(&spec.kind) else {
                warnings.push(format!("object {} ({}): joint kind {:?} is not one physics knows; left out", id.0, o.name, spec.kind));
                continue;
            };
            let Some(child_pose) = self.world.bodies.get(child_handle).map(|b| *b.position()) else { continue };
            let rest = match self.rest.get(&id).filter(|r| r.signature == signature) {
                Some(r) => r.clone(),
                None => {
                    let anchor = [spec.anchor[0] * scale[0], spec.anchor[1] * scale[1], spec.anchor[2] * scale[2]];
                    let frame_b = Pose::from_parts(vector(anchor), crate::convert::rotation(x_onto(spec.axis)));
                    let at = child_pose * frame_b;
                    let frame_a = match parent_handle.and_then(|h| self.world.bodies.get(h)) {
                        Some(p) => p.position().inv_mul(&at),
                        None => Pose::IDENTITY,
                    };
                    let r = Rest { signature: signature.clone(), frame_a, frame_b, anchor_at: at };
                    self.rest.insert(id, r.clone());
                    r
                }
            };
            let (parent_body, anchor) = match parent_handle {
                Some(h) => (h, None),
                None => {
                    let a = self.world.insert_body(RigidBodyBuilder::fixed().pose(rest.anchor_at).user_data(u128::from(id.0)));
                    (a, Some(a))
                }
            };
            let locked = axes.iter().fold(JointAxesMask::LOCKED_FIXED_AXES, |m, axis| m.difference(JointAxesMask::from(*axis)));
            let mut data =
                GenericJointBuilder::new(locked).local_frame1(rest.frame_a).local_frame2(rest.frame_b).contacts_enabled(spec.collide).build();
            let axis = axes.first().copied();
            if let (Some(axis), Some(l)) = (axis, spec.limits) {
                data.set_limits(axis, [l[0] as f32, l[1] as f32]);
            }
            let handle = self.world.insert_impulse_joint(parent_body, child_handle, data);
            let drive = old.as_ref().map_or_else(|| spec.start_drive(), |o| o.joint.drive);
            let mut joint = Joint {
                name,
                kind: spec.kind.clone(),
                handle,
                a: parent_body,
                b: child_handle,
                frame_a: rest.frame_a,
                frame_b: rest.frame_b,
                axis,
                value: old.as_ref().map_or(0.0, |o| o.joint.value),
                drive,
                limits: spec.limits.filter(|_| axis.is_some()),
            };
            if let Some(v) = joint_reading(&self.world.bodies, &joint) {
                joint.value = v;
            }
            self.scene_joints.insert(id, SceneJoint { joint, root, signature, child_handle, parent_handle, anchor });
        }
        let gone: Vec<ObjectId> = self.scene_joints.keys().filter(|id| !seen.contains(id)).copied().collect();
        for id in gone {
            // A joint switched off or taken away starts afresh (from the pose then) if it comes back.
            self.rest.remove(&id);
            if let Some(s) = self.scene_joints.remove(&id) {
                self.world.impulse_joints.remove(s.joint.handle, true);
                if let Some(a) = s.anchor {
                    self.world.remove_body(a);
                }
            }
        }
        self.rest.retain(|id, _| world.scene.get(*id).is_some());
        // The chains' bodies, for the contact filter.
        self.groups.clear();
        for (id, s) in &self.scene_joints {
            let collide = world.scene.get(*id).and_then(SceneJointSpec::of).and_then(Result::ok).is_some_and(|spec| spec.collide);
            if collide {
                continue;
            }
            self.groups.insert(s.child_handle.into_raw_parts(), s.root);
            if let Some(p) = s.parent_handle {
                self.groups.insert(p.into_raw_parts(), s.root);
            }
        }
        for w in warnings {
            self.warn(world, w);
        }
    }

    /// Writes the moving bodies' places back to their objects, parents first.
    fn write_back(&mut self, world: &mut World) {
        let mut blown = Vec::new();
        let order = world.scene.hierarchy_order();
        for id in order {
            let Some(b) = self.bodies.get_mut(&id) else { continue };
            if b.kind != BodyKind::Dynamic {
                continue;
            }
            let Some(body) = self.world.bodies.get(b.handle) else { continue };
            let p = *body.position();
            if !(p.translation.is_finite() && p.rotation.is_finite()) || !finite(vec3(p.translation)) {
                blown.push(id);
                continue;
            }
            let now = transform(&p, b.scale);
            let parent_world = world.scene.get(id).and_then(|o| o.parent).and_then(|p| world.scene.world_transform(p).ok());
            let Some(o) = world.scene.get_mut(id) else { continue };
            let mut local = match parent_world {
                Some(pw) => inverse(&pw).mul(&now),
                None => now,
            };
            local.scale = o.transform.scale;
            if local.is_finite() {
                o.transform = local;
                b.last = now;
            }
        }
        for id in blown {
            self.remove(id);
            self.warn(world, format!("object {}'s body moved off to infinity and was taken out of physics", id.0));
        }
    }

    /// Contacts and trigger overlaps that began or ended this step.
    fn report(&mut self, world: &mut World, dt: f64) {
        let id_of = |c: &rp::Collider| u64::try_from(c.user_data).ok().map(ObjectId);
        let mut touching: BTreeMap<(ObjectId, ObjectId), f64> = BTreeMap::new();
        for pair in self.world.contact_pairs() {
            if !pair.has_any_active_contact() {
                continue;
            }
            let (Some(c1), Some(c2)) = (self.world.colliders.get(pair.collider1), self.world.colliders.get(pair.collider2)) else { continue };
            if c1.is_sensor() || c2.is_sensor() {
                continue;
            }
            let (Some(a), Some(b)) = (id_of(c1), id_of(c2)) else { continue };
            if a == b {
                continue;
            }
            let impulse = f64::from(pair.total_impulse_magnitude());
            *touching.entry((a.min(b), a.max(b))).or_insert(0.0) += if impulse.is_finite() { impulse } else { 0.0 };
        }
        let mut inside: BTreeSet<(ObjectId, ObjectId)> = BTreeSet::new();
        for (_, c1, _, c2, intersecting) in self.world.intersection_pairs() {
            if !intersecting || c1.is_sensor() == c2.is_sensor() {
                continue;
            }
            let (t, other) = if c1.is_sensor() { (c1, c2) } else { (c2, c1) };
            if let (Some(t), Some(o)) = (id_of(t), id_of(other))
                && t != o
            {
                inside.insert((t, o));
            }
        }
        let _ = dt;
        let exists = |scene: &Scene, (a, b): (ObjectId, ObjectId)| scene.get(a).is_some() && scene.get(b).is_some();
        for (&(a, b), &impulse) in &touching {
            if !self.touching.contains_key(&(a, b)) {
                world.emit(GameEvent::Collision { a, b, impulse });
            }
        }
        for &(a, b) in self.touching.keys() {
            if !touching.contains_key(&(a, b)) && exists(&world.scene, (a, b)) {
                world.message(COLLISION_END, None, json!({ "a": a.0, "b": b.0 }));
            }
        }
        for &(trigger, other) in &inside {
            if !self.inside.contains(&(trigger, other)) {
                world.emit(GameEvent::Trigger { trigger, other });
            }
        }
        for &(trigger, other) in &self.inside {
            if !inside.contains(&(trigger, other)) && exists(&world.scene, (trigger, other)) {
                world.message(TRIGGER_EXIT, None, json!({ "trigger": trigger.0, "other": other.0 }));
            }
        }
        self.touching = touching;
        self.inside = inside;
    }

    fn answer_raycasts(&mut self, world: &mut World) {
        for r in std::mem::take(&mut self.raycasts) {
            let hit = self.raycast(r.origin, r.direction, r.max_distance, r.exclude.or(r.from));
            let data = json!({ "for": r.from.map(|f| f.0), "tag": r.tag, "hit": hit });
            world.message(r.reply, None, data);
        }
    }
}

impl System for PhysicsSystem {
    fn name(&self) -> &str {
        "physics"
    }

    fn start(&mut self, world: &mut World) -> Result<(), GameError> {
        let cache = world.scene.world_transforms();
        self.sync(world, &cache);
        self.cursor = world.events().len();
        self.last_seen = world.events().last().cloned();
        Ok(())
    }

    fn step(&mut self, world: &mut World, dt: f64) -> Result<(), GameError> {
        if !(dt.is_finite() && dt > 0.0) {
            return Err(GameError::NotFinite { field: "dt" });
        }
        self.read_events(world);
        let cache = world.scene.world_transforms();
        self.sync(world, &cache);
        for r in std::mem::take(&mut self.pending) {
            self.request(world, r);
        }
        self.drive_vehicles(world, dt);

        let g = world.scene.settings.gravity;
        self.world.gravity = if finite(g) { vector(g) } else { rp::Vector::ZERO };
        let max_sub = if self.settings.max_substep.is_finite() && self.settings.max_substep > 1e-4 { self.settings.max_substep } else { 1.0 / 60.0 };
        let substeps = (dt / max_sub).ceil().clamp(1.0, 16.0);
        let h = dt / substeps;
        self.world.integration_parameters.dt = h as f32;
        for _ in 0..substeps as usize {
            self.motors(h);
            self.world.step_with_events(&Filter { groups: &self.groups }, &());
            self.read_joints();
        }
        for handle in std::mem::take(&mut self.forced) {
            if let Some(b) = self.world.bodies.get_mut(handle) {
                b.reset_forces(false);
                b.reset_torques(false);
            }
        }
        self.write_back(world);
        self.report(world, dt);
        self.answer_raycasts(world);
        world.refresh_transforms();
        self.cursor = world.events().len();
        self.last_seen = world.events().last().cloned();
        Ok(())
    }
}
