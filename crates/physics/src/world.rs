//! The running world: the scene's bodies, shapes and joints in Rapier, stepped at a fixed step.

pub(crate) mod archive;
use std::collections::BTreeSet;
use std::f64::consts::{PI, TAU};

use rapier3d::prelude::{
    ActiveHooks, ColliderBuilder, GenericJointBuilder, ImpulseJointHandle, JointAxesMask, JointAxis, MassProperties, Matrix, PairFilterContext,
    PhysicsHooks, PhysicsWorld, Pose, RigidBodyBuilder, RigidBodyHandle, RigidBodyVelocity, Rotation, SolverFlags, Vector,
};
use solidcraft_dynamics::{Body, Coord, JointKind, Marker, Mat3, Quat, marker_axes};
use solidcraft_math::Vec3;
use solidcraft_math::prelude::*;

use crate::shapes::{Shapes, point, size};
use crate::{Fit, MAX_STEPS_PER_ADVANCE, Motor, PhysicsError, Result, Scene};

/// The ground's mark on its body and in pairs: no index.
const GROUND: u128 = u128::MAX;
/// How fast a held value closes on its target: the rate asked is this times the distance left
/// (1/s), up to the motor's own limit.
const GAIN: f64 = 20.0;
/// How firmly a motor keeps its rate: the share of the rate error it takes out in a step.
/// How fast a held value's motor leans against a steady load that keeps it off its target (1/s²).
const LEAN: f64 = 200.0;
const MOTOR_FIRMNESS: f64 = 5000.0;
/// Pairs of parts that start this deep in each other (in world units, where a typical part is
/// about one) stay out of contact: they were modelled overlapping, and pushing them apart would
/// throw them.
const DEEP: f32 = 0.004;
/// The spring a part is dragged by: its natural frequency (rad/s), critically damped.
const GRAB_RATE: f32 = 25.0;
/// The ground settles at most this far (in a step, as a share of the unit) under gravity.
const SINK: f64 = 0.001;
/// The most one jointed part may outweigh the other before the lighter plays heavier.
const MASS_RATIO: f64 = 50.0;

/// Which pairs of bodies never touch.
#[derive(Default)]
struct Filter {
    ignored: BTreeSet<(u128, u128)>,
}

fn pair(a: u128, b: u128) -> (u128, u128) {
    (a.min(b), a.max(b))
}

impl PhysicsHooks for Filter {
    fn filter_contact_pair(&self, context: &PairFilterContext) -> Option<SolverFlags> {
        let of = |h: Option<RigidBodyHandle>| h.and_then(|h| context.bodies.get(h)).map_or(GROUND, |b| b.user_data);
        let both = pair(of(context.rigid_body1), of(context.rigid_body2));
        (!self.ignored.contains(&both)).then_some(SolverFlags::COMPUTE_RIGID_IMPULSES)
    }
}

/// One value of a joint: where it is, and what drives it.
#[derive(Clone, Copy, Debug)]
struct Value {
    axis: JointAxis,
    /// rad or mm; an angle carries its whole turns.
    value: f64,
    /// rad/s or mm/s over the last step.
    rate: f64,
    motor: Motor,
    /// Most force or torque the motor applies (mN, mN·mm); `None`: whatever it takes.
    effort: Option<f64>,
    stop: Option<(f64, f64)>,
    /// A motion link sets this value's motor.
    follows: Option<Follow>,
    /// The rate a held value's motor adds to stand against a steady load (rad/s or mm/s).
    lean: f64,
}

struct Held {
    handle: ImpulseJointHandle,
    a: RigidBodyHandle,
    b: RigidBodyHandle,
    frame_a: Pose,
    frame_b: Pose,
    values: Vec<Value>,
}

#[derive(Clone, Copy, Debug)]
struct Follow {
    driver: Coord,
    ratio: f64,
    offset: f64,
}

struct Grab {
    body: RigidBodyHandle,
    local: Vector,
    target: Vector,
    /// Most force the spring applies, in world units.
    strength: f32,
}

/// A scene being played.
pub struct World {
    world: PhysicsWorld,
    filter: Filter,
    loads: crate::contact_map::ContactMap,
    unit: f64,
    step: f64,
    time: f64,
    backlog: f64,
    diverged: bool,
    bodies: Vec<RigidBodyHandle>,
    /// In [`solidcraft_dynamics::Model::joints`] order; `None` for a joint between two fixed frames.
    joints: Vec<Option<Held>>,
    grab: Option<Grab>,
    ignored: Vec<(Option<usize>, Option<usize>)>,
    notes: Vec<String>,
}

fn angular(axis: JointAxis) -> bool {
    matches!(axis, JointAxis::AngX | JointAxis::AngY | JointAxis::AngZ)
}

/// The axes a joint's values run along, in the order of [`JointKind::values`]. A joint frame here
/// has its x along the model marker's z, its y along the marker's x and its z along the marker's y.
fn axes(kind: JointKind) -> &'static [JointAxis] {
    match kind {
        JointKind::Rigid => &[],
        JointKind::Revolute => &[JointAxis::AngX],
        JointKind::Slider => &[JointAxis::LinX],
        JointKind::Cylindrical => &[JointAxis::AngX, JointAxis::LinX],
        JointKind::Planar => &[JointAxis::LinY, JointAxis::LinZ, JointAxis::AngX],
        JointKind::Ball => &[JointAxis::AngY, JointAxis::AngZ, JointAxis::AngX],
    }
}

fn locked(kind: JointKind) -> JointAxesMask {
    axes(kind).iter().fold(JointAxesMask::LOCKED_FIXED_AXES, |mask, axis| mask.difference(JointAxesMask::from(*axis)))
}

fn unit_vector(v: Vec3) -> Vector {
    point(v, 1.0)
}

fn rotation(q: Quat) -> Rotation {
    Rotation::from_xyzw(q.x as f32, q.y as f32, q.z as f32, q.w as f32)
}

/// A model marker as a joint frame on its body.
fn frame(marker: &Marker, unit: f64) -> Option<Pose> {
    let axes = marker_axes(marker)?;
    let turn = Rotation::from_mat3(&Matrix::from_cols(unit_vector(axes.col(2)), unit_vector(axes.col(0)), unit_vector(axes.col(1))));
    Some(Pose::from_parts(point(marker.origin, unit), turn))
}

/// `wrapped` (an angle in a turn) as the angle nearest to `before`.
fn nearest_turn(before: f64, wrapped: f64) -> f64 {
    let ahead = wrapped - before;
    before + ahead - TAU * (ahead / TAU).round()
}

impl World {
    /// Builds the scene: its shapes are made here, which is the slow part of starting play.
    pub fn new(scene: &Scene) -> Result<World> {
        World::with(scene, Prepared::new(scene))
    }

    /// Builds the scene with the shapes `prepared` has made of it already ([`Prepared::make`]):
    /// only the ones still missing are made here.
    pub fn with(scene: &Scene, prepared: Prepared) -> Result<World> {
        Ok(WorldBuilder::new(scene, prepared)?.finish(scene))
    }
}

/// Installs colliders in their original order. A window can yield between placements of
/// repeated parts even after their shared collision shapes have already been fitted.
pub struct WorldBuilder {
    world: World,
    ground: RigidBodyHandle,
    shapes: Shapes,
    placements: Vec<(Option<usize>, usize)>,
    next: usize,
}

impl WorldBuilder {
    pub fn new(scene: &Scene, prepared: Prepared) -> Result<Self> {
        scene.validate()?;
        let model = &scene.model;
        let unit = prepared.unit;
        let pull = model.gravity.len();
        // A single sprocket may drive dozens of mixed angular and linear constraints.
        // Smaller steps keep these large coupled rigs within their joint limits.
        let mut fanout = std::collections::BTreeMap::new();
        let dense_drive = model.links.iter().any(|link| {
            let count = fanout.entry((link.driver.joint, link.driver.dof)).or_insert(0);
            *count += 1;
            *count >= 32
        });
        let max_step = if dense_drive { 1.0 / 240.0 } else { 1.0 / 120.0 };
        let step = scene.options.step.unwrap_or_else(|| if pull > 0.0 { (SINK * unit / pull).sqrt().clamp(1.0 / 960.0, max_step) } else { max_step });

        let mut world = PhysicsWorld::new();
        world.gravity = point(model.gravity, unit);
        world.integration_parameters.dt = step as f32;
        world.integration_parameters.num_solver_iterations = 8;

        let mut notes = Vec::new();
        let ground = world.insert_body(RigidBodyBuilder::fixed().user_data(GROUND));
        // A part much lighter than one it is jointed to (a rig's carrier of a few grams under a
        // 10 kg link) plays heavier, its inertia in proportion: the solver, which iterates in
        // single precision, cannot hold such a pair together otherwise.
        let mut heavier = vec![1.0_f64; model.bodies.len()];
        for joint in &model.joints {
            let (Some(a), Some(b)) = (joint.a.body, joint.b.body) else { continue };
            let (Some(ma), Some(mb)) = (model.bodies.get(a).map(|x| x.mass), model.bodies.get(b).map(|x| x.mass)) else { continue };
            for (light, mass, other) in [(a, ma, mb), (b, mb, ma)] {
                if let Some(by) = heavier.get_mut(light)
                    && mass > 0.0
                {
                    *by = by.max(other / MASS_RATIO / mass);
                }
            }
        }
        let raised = heavier.iter().filter(|by| **by > 1.0).count();
        if raised > 0 {
            notes.push(format!("{raised} parts under a {MASS_RATIO:.0}th of the mass of a part they are jointed to play that heavy"));
        }
        let mut bodies = Vec::with_capacity(model.bodies.len());
        for (i, b) in model.bodies.iter().enumerate() {
            let by = heavier.get(i).copied().unwrap_or(1.0);
            let mut raised = b.inertia.0.map(|row| row.map(|v| v * by));
            if by > 1.0 {
                // And no easier to turn than a ball of that mass the size of a typical part.
                let ball = 0.4 * b.mass * by * unit * unit;
                for (i, row) in raised.iter_mut().enumerate() {
                    if let Some(v) = row.get_mut(i) {
                        *v = v.max(ball);
                    }
                }
            }
            let b = &Body { mass: b.mass * by, inertia: Mat3(raised), ..*b };
            let inertia = Matrix::from_cols_array_2d(&b.inertia.0.map(|row| row.map(|v| (v / (unit * unit)) as f32)));
            let body = RigidBodyBuilder::dynamic()
                .pose(Pose::from_parts(point(b.position, unit), rotation(b.orientation)))
                .linvel(point(b.velocity, unit))
                .angvel(unit_vector(b.angular_velocity))
                .additional_mass_properties(MassProperties::with_inertia_matrix(Vector::ZERO, b.mass as f32, inertia))
                .ccd_enabled(true)
                .user_data(i as u128);
            let handle = world.insert_body(body);
            bodies.push(handle);
        }
        let body_of = |index: Option<usize>| index.map_or(Some(ground), |i| bodies.get(i).copied());
        let mut joints = Vec::with_capacity(model.joints.len());
        for (index, j) in model.joints.iter().enumerate() {
            let (Some(a), Some(b), Some(frame_a), Some(frame_b)) = (body_of(j.a.body), body_of(j.b.body), frame(&j.a, unit), frame(&j.b, unit))
            else {
                return Err(PhysicsError::InvalidScene(format!("joint {index} has a frame without a direction, or names a body that is not there")));
            };
            if j.a.body.is_none() && j.b.body.is_none() {
                joints.push(None);
                continue;
            }
            let mut joint = GenericJointBuilder::new(locked(j.kind)).local_frame1(frame_a).local_frame2(frame_b).contacts_enabled(false);
            let mut values: Vec<Value> = axes(j.kind)
                .iter()
                .map(|axis| Value { axis: *axis, value: 0.0, rate: 0.0, motor: Motor::Free, effort: None, stop: None, follows: None, lean: 0.0 })
                .collect();
            for stop in model.stops.iter().filter(|s| s.at.joint == index) {
                let Some(v) = values.get_mut(stop.at.dof) else { continue };
                v.stop = Some((stop.lower, stop.upper));
                if !angular(v.axis) {
                    joint = joint.limits(v.axis, [(stop.lower / unit) as f32, (stop.upper / unit) as f32]);
                } else if stop.lower > -PI && stop.upper < PI {
                    joint = joint.limits(v.axis, [stop.lower as f32, stop.upper as f32]);
                } else {
                    notes.push(format!("joint {index}'s limits span more than a turn: motors keep to them, a push does not stop there"));
                }
            }
            let handle = world.insert_impulse_joint(a, b, joint);
            joints.push(Some(Held { handle, a, b, frame_a, frame_b, values }));
        }

        let mut made = World {
            world,
            filter: Filter::default(),
            loads: Default::default(),
            unit,
            step,
            time: 0.0,
            backlog: 0.0,
            diverged: false,
            bodies,
            joints,
            grab: None,
            ignored: Vec::new(),
            notes,
        };
        made.read(true);
        for link in &model.links {
            let (Some(driver), Some(follower)) = (made.value(link.driver), made.value(link.follower)) else { continue };
            let offset = link.offset.unwrap_or(follower.value - link.ratio * driver.value);
            if let Some(v) = made.value_mut(link.follower) {
                v.follows = Some(Follow { driver: link.driver, ratio: link.ratio, offset });
            }
        }
        let placements = (0..scene.ground.len())
            .map(|i| (None, i))
            .chain(scene.colliders.iter().enumerate().flat_map(|(body, list)| (0..list.len()).map(move |i| (Some(body), i))))
            .collect();
        Ok(Self { world: made, ground, shapes: prepared.shapes, placements, next: 0 })
    }

    pub fn progress(&self) -> (usize, usize) {
        (self.next, self.placements.len())
    }

    pub fn place_next(&mut self, scene: &Scene) -> bool {
        let Some(&(carrier, index)) = self.placements.get(self.next) else { return false };
        self.next += 1;
        let pair = match carrier {
            Some(k) => self.world.bodies.get(k).copied().zip(scene.colliders.get(k).and_then(|list| list.get(index))),
            None => scene.ground.get(index).map(|c| (self.ground, c)),
        };
        if let Some((body, c)) = pair {
            self.cover(scene, body, c, carrier.is_some());
        }
        true
    }

    fn cover(&mut self, scene: &Scene, body: RigidBodyHandle, c: &crate::Collider, moving: bool) {
        let unit = self.world.unit;
        let (friction, restitution) = (scene.options.friction as f32, scene.options.restitution as f32);
        let fit = fit_of(c, moving);
        let Some(mesh) = scene.meshes.get(c.mesh) else { return };
        let Some(shape) = self.shapes.of(c.mesh, mesh, fit, unit, &scene.options) else { return };
        let turn = Rotation::from_mat3(&Matrix::from_cols(unit_vector(c.x), unit_vector(c.y), unit_vector(c.z)));
        let (friction, restitution) = c.contact.map_or((friction, restitution), |c| (c.friction as f32, c.restitution as f32));
        let collider = ColliderBuilder::new(shape)
            .position(Pose::from_parts(point(c.origin, unit), turn))
            .user_data(c.source as u128 + 1)
            .density(0.0)
            .friction(friction)
            .restitution(restitution)
            .active_hooks(ActiveHooks::FILTER_CONTACT_PAIRS);
        self.world.world.insert_collider(collider, Some(body));
    }

    /// Finish a world once its colliders have been installed.
    pub fn finish(self, scene: &Scene) -> World {
        self.finish_with_overlaps(scene, None)
    }

    /// Restore initial body-pair exclusions from a cache matched to this exact scene.
    pub fn finish_with_overlaps(mut self, scene: &Scene, cached: Option<&[(Option<usize>, Option<usize>)]>) -> World {
        while self.place_next(scene) {}
        let ground = self.ground;
        let world = &mut self.world.world;
        let (friction, restitution) = (scene.options.friction as f32, scene.options.restitution as f32);
        if scene.floor
            && let Some(up) = (-world.gravity).try_normalize()
        {
            // The corner of the shapes' box furthest along gravity: a plane through it, square to
            // gravity, has every shape on or above it.
            let mut all = rapier3d::parry::bounding_volume::Aabb::new_invalid();
            for (_, collider) in world.all_colliders() {
                rapier3d::parry::bounding_volume::BoundingVolume::merge(&mut all, &collider.compute_aabb());
            }
            if all.mins.is_finite() && all.maxs.is_finite() {
                let lowest = Vector::select(up.cmpgt(Vector::ZERO), all.mins, all.maxs);
                let plane = ColliderBuilder::halfspace(rapier3d::na::Unit::new_unchecked(up))
                    .translation(lowest)
                    .friction(friction)
                    .restitution(restitution)
                    .active_hooks(ActiveHooks::FILTER_CONTACT_PAIRS);
                world.insert_collider(plane, Some(ground));
            }
        }

        self.world.notes.append(&mut self.shapes.notes);
        if let Some(pairs) =
            cached.filter(|pairs| pairs.iter().all(|(a, b)| a != b && a.iter().chain(b.iter()).all(|i| *i < self.world.bodies.len())))
        {
            for &(a, b) in pairs {
                let mark = |i: Option<usize>| i.map_or(GROUND, |v| v as u128);
                self.world.filter.ignored.insert(pair(mark(a), mark(b)));
            }
            self.world.ignored = pairs.to_vec();
        } else {
            self.world.leave_out_overlaps();
        }
        self.world
    }
}

impl World {
    /// Pairs of bodies that start deep in each other never touch during play.
    fn leave_out_overlaps(&mut self) {
        self.world.detect_collisions(&(), &());
        let body = |world: &PhysicsWorld, collider| {
            world.colliders.get(collider).and_then(|c| c.parent()).and_then(|h| world.bodies.get(h)).map_or(GROUND, |b| b.user_data)
        };
        for contact in self.world.contact_pairs() {
            if contact.find_deepest_contact().is_some_and(|(_, deepest)| deepest.dist < -DEEP) {
                self.filter.ignored.insert(pair(body(&self.world, contact.collider1), body(&self.world, contact.collider2)));
            }
        }
        let index = |mark: u128| usize::try_from(mark).ok();
        self.ignored = self.filter.ignored.iter().map(|(a, b)| (index(*a), index(*b))).collect();
        // Looking for contacts took the new bodies off the list the first step reads them from.
        for handle in &self.bodies {
            if let Some(body) = self.world.bodies.get_mut(*handle) {
                let at = *body.position();
                body.set_position(at, true);
            }
        }
    }

    fn value(&self, at: Coord) -> Option<&Value> {
        self.joints.get(at.joint)?.as_ref()?.values.get(at.dof)
    }

    fn value_mut(&mut self, at: Coord) -> Option<&mut Value> {
        self.joints.get_mut(at.joint)?.as_mut()?.values.get_mut(at.dof)
    }

    /// Reads every joint's values off the bodies' poses. `first`: the values start here, at rest.
    fn read(&mut self, first: bool) {
        for held in self.joints.iter_mut().flatten() {
            let (Some(a), Some(b)) = (self.world.bodies.get(held.a), self.world.bodies.get(held.b)) else { continue };
            let apart = (*a.position() * held.frame_a).inv_mul(&(*b.position() * held.frame_b));
            let turned = apart.rotation.to_scaled_axis();
            for v in &mut held.values {
                let now = match v.axis {
                    JointAxis::LinX => f64::from(apart.translation.x) * self.unit,
                    JointAxis::LinY => f64::from(apart.translation.y) * self.unit,
                    JointAxis::LinZ => f64::from(apart.translation.z) * self.unit,
                    JointAxis::AngX => f64::from(turned.x),
                    JointAxis::AngY => f64::from(turned.y),
                    JointAxis::AngZ => f64::from(turned.z),
                };
                if first {
                    (v.value, v.rate) = (now, 0.0);
                } else {
                    let now = if angular(v.axis) { nearest_turn(v.value, now) } else { now };
                    (v.rate, v.value) = ((now - v.value) / self.step, now);
                }
            }
        }
    }

    /// Sets every motor's rate for the coming step: links follow their drivers, held values
    /// close on their targets.
    fn drive(&mut self) {
        let mut asked: Vec<(usize, usize, Option<f64>, f64)> = Vec::new();
        for (j, held) in self.joints.iter().enumerate() {
            let Some(held) = held else { continue };
            for (dof, v) in held.values.iter().enumerate() {
                let within = |target: f64| v.stop.map_or(target, |(low, high)| target.clamp(low.min(high), high.max(low)));
                // The rate that closes on a target: in proportion to what is left, plus the lean.
                let closing = |target: f64, with: f64, most: f64| {
                    let left = within(target) - v.value;
                    let lean = (v.lean + LEAN * left * self.step).clamp(-most, most);
                    ((with + GAIN * left + lean).clamp(-most, most), lean)
                };
                let (rate, lean) = if let Some(link) = v.follows {
                    if let Some(driver) = self.value(link.driver) {
                        let (rate, lean) = closing(link.ratio * driver.value + link.offset, link.ratio * driver.rate, f64::MAX);
                        (Some(rate), lean)
                    } else {
                        (None, 0.0)
                    }
                } else {
                    match v.motor {
                        Motor::Free => (None, 0.0),
                        Motor::Rate { rate } => (Some(rate), 0.0),
                        Motor::Hold { value, max_rate } => {
                            let (rate, lean) = closing(value, 0.0, max_rate.abs());
                            (Some(rate), lean)
                        }
                    }
                };
                asked.push((j, dof, rate, lean));
            }
        }
        let firmness = (MOTOR_FIRMNESS / self.step) as f32;
        for (j, dof, rate, lean) in asked {
            let Some(Some(held)) = self.joints.get_mut(j) else { continue };
            let Some(v) = held.values.get_mut(dof) else { continue };
            v.lean = lean;
            let (axis, turning) = (v.axis, angular(v.axis));
            let effort = v.effort.map_or(f32::MAX, |e| (if turning { e / (self.unit * self.unit) } else { e / self.unit }) as f32);
            let moving = rate.is_some_and(|r| r.abs() > 1e-9);
            let Some(joint) = self.world.impulse_joints.get_mut(held.handle, moving) else { continue };
            match rate {
                Some(rate) => {
                    let rate = if turning { rate } else { rate / self.unit };
                    joint.data.set_motor(axis, 0.0, rate as f32, 0.0, firmness).set_motor_max_force(axis, effort);
                }
                None => joint.data.motor_axes.remove(JointAxesMask::from(axis)),
            }
        }
    }

    fn pull(&mut self) {
        let Some(grab) = &self.grab else { return };
        let Some(body) = self.world.bodies.get_mut(grab.body) else { return };
        let at = *body.position() * grab.local;
        let dt = self.step as f32;
        // A held part can swing around a stationary grab even when the point itself has
        // no velocity. Dampen that swing during an off-centre grab only.
        if at != body.center_of_mass() {
            body.set_angvel(body.angvel() / (1.0 + GRAB_RATE * dt), true);
        }
        let props = body.mass_properties();
        // Each column is the change in point velocity caused by a unit impulse along one
        // axis. An impulse at a corner turns the body as well as translating it.
        let response = |axis: Vector| {
            let mut velocity = RigidBodyVelocity::zero();
            velocity.apply_impulse_at_point(props, axis, at);
            velocity.velocity_at_point(at, props.world_com)
        };
        let inverse_mass = Matrix::from_cols(response(Vector::X), response(Vector::Y), response(Vector::Z));
        if let Some(point_mass) = inverse_mass.try_inverse() {
            // Implicit Euler for a critically damped spring, evaluated at the grabbed point.
            let rate_step = GRAB_RATE * dt;
            let velocity = body.velocity_at_point(at);
            let damping = 1.0 + rate_step;
            let delta = ((grab.target - at) * GRAB_RATE - velocity * (2.0 + rate_step)) * (rate_step / (damping * damping));
            let impulse = point_mass * delta;
            body.apply_impulse_at_point(impulse.clamp_length_max(grab.strength * dt), at, true);
        }
    }

    fn one_step(&mut self) -> Result<()> {
        self.drive();
        self.pull();
        self.world.step_with_events(&self.filter, &());
        self.time += self.step;
        if !self.bodies.iter().all(|h| self.world.bodies.get(*h).is_some_and(|b| b.position().is_finite())) {
            self.diverged = true;
            return Err(PhysicsError::Diverged { time: self.time });
        }
        self.loads.record(&self.world, self.unit, self.step, self.time);
        self.read(false);
        Ok(())
    }

    /// Moves the world on by `seconds` of its own time, in whole steps (at most
    /// [`MAX_STEPS_PER_ADVANCE`]; what is left over waits for the next call). Answers the steps
    /// taken.
    pub fn advance(&mut self, seconds: f64) -> Result<usize> {
        if self.diverged {
            return Err(PhysicsError::Diverged { time: self.time });
        }
        if !(seconds.is_finite() && seconds > 0.0) {
            return Ok(0);
        }
        self.backlog += seconds;
        let due = (self.backlog / self.step).floor();
        let steps = if due >= MAX_STEPS_PER_ADVANCE as f64 { MAX_STEPS_PER_ADVANCE } else { due as usize };
        for _ in 0..steps {
            self.one_step()?;
        }
        self.backlog = if steps == MAX_STEPS_PER_ADVANCE { 0.0 } else { self.backlog - steps as f64 * self.step };
        Ok(steps)
    }

    /// Takes exactly `steps` steps.
    pub fn run(&mut self, steps: usize) -> Result<()> {
        if self.diverged {
            return Err(PhysicsError::Diverged { time: self.time });
        }
        (0..steps).try_for_each(|_| self.one_step())
    }

    /// Where a body is now. `None` for an index past the model's bodies.
    pub fn pose(&self, body: usize) -> Option<crate::Pose> {
        let at = self.world.bodies.get(*self.bodies.get(body)?)?.position();
        let (t, r) = (at.translation, at.rotation);
        let scaled = |c: f32| f64::from(c) * self.unit;
        Some(crate::Pose {
            position: Vec3::new(scaled(t.x), scaled(t.y), scaled(t.z)),
            orientation: Quat { w: f64::from(r.w), x: f64::from(r.x), y: f64::from(r.y), z: f64::from(r.z) },
        })
    }

    /// A joint's values now (rad and mm; an angle carries the turns made since the start, from a
    /// start within half a turn of zero). Empty for a joint that is not played.
    pub fn joint_values(&self, joint: usize) -> Vec<f64> {
        self.joints.get(joint).and_then(Option::as_ref).map_or_else(Vec::new, |h| h.values.iter().map(|v| v.value).collect())
    }

    /// A joint's rates over the last step (rad/s and mm/s).
    pub fn joint_rates(&self, joint: usize) -> Vec<f64> {
        self.joints.get(joint).and_then(Option::as_ref).map_or_else(Vec::new, |h| h.values.iter().map(|v| v.rate).collect())
    }

    /// What drives a joint value. `None`: there is no such value.
    pub fn motor(&self, at: Coord) -> Option<Motor> {
        self.value(at).map(|v| v.motor)
    }

    /// Sets what drives a joint value, and the most force or torque (mN, mN·mm) it may use
    /// (`None`: whatever it takes). A value a motion link sets keeps following its driver. A ball
    /// joint takes no motor.
    pub fn set_motor(&mut self, at: Coord, motor: Motor, effort: Option<f64>) -> Result<()> {
        let fine = match motor {
            Motor::Free => true,
            Motor::Rate { rate } => rate.is_finite(),
            Motor::Hold { value, max_rate } => value.is_finite() && max_rate.is_finite(),
        };
        if !fine || effort.is_some_and(|e| !(e.is_finite() && e >= 0.0)) {
            return Err(PhysicsError::InvalidScene("a motor's numbers must be finite, its effort not negative".into()));
        }
        let Some(v) = self.value_mut(at) else {
            return Err(PhysicsError::InvalidScene(format!("joint {} has no value {}", at.joint, at.dof)));
        };
        if matches!(v.axis, JointAxis::AngY | JointAxis::AngZ) && motor != Motor::Free {
            return Err(PhysicsError::InvalidScene("a ball joint takes no motor".into()));
        }
        (v.motor, v.effort, v.lean) = (motor, effort, 0.0);
        Ok(())
    }

    /// Takes hold of a body at a world point (mm): [`World::drag`] then pulls that point towards
    /// where it is dragged, by a damped spring of at most `strength` (mN; `None`: fifty times the
    /// body's weight). False for a body that is not there.
    pub fn grab(&mut self, body: usize, point_mm: Vec3, strength: Option<f64>) -> bool {
        self.release();
        let Some(handle) = self.bodies.get(body).copied() else { return false };
        let Some(held) = self.world.bodies.get(handle) else { return false };
        let at = point(point_mm, self.unit);
        let weight = held.mass() * self.world.gravity.length().max(1.0);
        let strength = strength.map_or(50.0 * weight, |s| (s / self.unit) as f32);
        self.grab = Some(Grab { body: handle, local: held.position().inverse_transform_point(at), target: at, strength });
        true
    }

    /// Where the grabbed point is pulled to (world, mm).
    pub fn drag(&mut self, to_mm: Vec3) {
        if let Some(grab) = &mut self.grab
            && to_mm.is_finite()
        {
            grab.target = point(to_mm, self.unit);
        }
    }

    /// Lets go of the grabbed body.
    pub fn release(&mut self) {
        self.grab = None;
    }

    /// The grabbed point now (world, mm).
    pub fn grabbed(&self) -> Option<Vec3> {
        let grab = self.grab.as_ref()?;
        let at = *self.world.bodies.get(grab.body)?.position() * grab.local;
        let scaled = |c: f32| f64::from(c) * self.unit;
        Some(Vec3::new(scaled(at.x), scaled(at.y), scaled(at.z)))
    }

    /// Changes gravity (mm/s²) and wakes every body.
    pub fn set_gravity(&mut self, gravity: Vec3) {
        if gravity.is_finite() {
            self.world.gravity = point(gravity, self.unit);
            self.world.wake_up_all(true);
        }
    }

    /// Pairs of bodies (`None`: the ground) pressing on each other now.
    pub fn touching(&self) -> Vec<(Option<usize>, Option<usize>)> {
        let body = |collider| {
            let mark =
                self.world.colliders.get(collider).and_then(|c| c.parent()).and_then(|h| self.world.bodies.get(h)).map_or(GROUND, |b| b.user_data);
            usize::try_from(mark).ok()
        };
        // The ground (`None`) second, bodies by index.
        let ordered = |a: Option<usize>, b: Option<usize>| if a.is_none() || b.is_some_and(|b| a.is_some_and(|a| b < a)) { (b, a) } else { (a, b) };
        let pairs: BTreeSet<_> =
            self.world.contact_pairs().filter(|p| p.has_any_active_contact()).map(|p| ordered(body(p.collider1), body(p.collider2))).collect();
        pairs.into_iter().collect()
    }

    /// The front collision surface on a world-space ray, where it is in the simulation.
    /// Fixed geometry occludes movable parts behind it.
    pub fn hit(&self, eye: Vec3, direction: Vec3) -> Option<(usize, Vec3)> {
        use rapier3d::prelude::{QueryFilter, Ray};
        let origin = point(eye, self.unit);
        let along = unit_vector(direction).try_normalize()?;
        if !origin.is_finite() || !along.is_finite() {
            return None;
        }
        let ray = Ray::new(origin, along);
        let (handle, t) = self.world.cast_ray(&ray, f32::MAX, true, QueryFilter::default())?;
        let collider = self.world.colliders.get(handle)?;
        let body = self.world.bodies.get(collider.parent()?)?;
        if !body.is_dynamic() {
            return None;
        }
        let source = usize::try_from(collider.user_data.checked_sub(1)?).ok()?;
        let [x, y, z] = (origin + along * t).to_array().map(|v| f64::from(v) * self.unit);
        Some((source, Vec3::new(x, y, z)))
    }

    pub fn contact_loads(&self) -> (Vec<crate::ContactLoad>, bool) {
        (self.loads.loads(&self.world, self.unit, self.time), self.loads.truncated)
    }

    /// Whether any body is still moving (not asleep).
    pub fn moving(&self) -> bool {
        self.bodies.iter().any(|h| self.world.bodies.get(*h).is_some_and(|b| !b.is_sleeping()))
    }

    /// Pairs of bodies (`None`: the ground) that started deep in each other and so never touch.
    pub fn ignored(&self) -> &[(Option<usize>, Option<usize>)] {
        &self.ignored
    }

    /// What was not played as asked (a shape left out, limits a push does not stop at).
    pub fn notes(&self) -> &[String] {
        &self.notes
    }

    /// The world's time, s.
    pub fn time(&self) -> f64 {
        self.time
    }

    /// The fixed step, s.
    pub fn step(&self) -> f64 {
        self.step
    }

    /// The length the world is scaled by: mm per unit, about the size of a typical part.
    pub fn unit(&self) -> f64 {
        self.unit
    }
}

/// The size of the scene's middle moving part (mm, 1 to 1000), which the world is scaled by.
/// How a collider's shape is made: a moving part never collides with its own triangles.
fn fit_of(c: &crate::Collider, moving: bool) -> Fit {
    if moving && c.fit == Fit::Exact { Fit::Pieces } else { c.fit }
}

/// The shapes of a scene, made ahead of its world a few at a time, so that a caller with one
/// thread (a browser tab) can draw between them. [`World::with`] takes them.
pub struct Prepared {
    /// The worker's answer awaited, behind a lock only so a session holding this stays `Sync`.
    #[cfg(target_arch = "wasm32")]
    waiting: Option<(std::sync::Arc<()>, std::sync::Mutex<std::sync::mpsc::Receiver<std::result::Result<Vec<u8>, String>>>)>,
    shapes: Shapes,
    unit: f64,
    /// The shapes the scene needs, each once: its mesh and fit.
    wanted: Vec<(usize, Fit)>,
    next: usize,
}

impl Prepared {
    /// Nothing made yet of `scene`'s shapes.
    pub fn new(scene: &Scene) -> Prepared {
        let ground = scene.ground.iter().map(|c| (c.mesh, fit_of(c, false)));
        let moving = scene.colliders.iter().flatten().map(|c| (c.mesh, fit_of(c, true)));
        let mut seen = std::collections::BTreeSet::new();
        let wanted = ground.chain(moving).filter(|key| seen.insert(*key)).collect();
        Prepared {
            #[cfg(target_arch = "wasm32")]
            waiting: None,
            shapes: Shapes::default(),
            unit: typical_size(scene),
            wanted,
            next: 0,
        }
    }

    /// Makes the next shapes of `scene` (the one this was made for), until they hold `faces`
    /// triangles between them or none is left. The shapes made so far and how many there are.
    pub fn make(&mut self, scene: &Scene, faces: usize) -> (usize, usize) {
        let mut made = 0;
        while made < faces.max(1) {
            let Some((index, fit)) = self.wanted.get(self.next).copied() else { break };
            self.next += 1;
            if let Some(mesh) = scene.meshes.get(index) {
                made += mesh.faces.len().max(1);
                self.shapes.of(index, mesh, fit, self.unit, &scene.options);
            }
        }
        self.progress()
    }

    /// Triangle budget for the next collider, including one unit for an empty mesh.
    pub fn next_work(&self, scene: &Scene) -> Option<usize> {
        self.wanted.get(self.next).map(|(index, _)| scene.meshes.get(*index).map_or(1, |m| m.faces.len().max(1)))
    }

    /// Submit one moving collider to the browser worker, or poll its outstanding result.
    #[cfg(target_arch = "wasm32")]
    pub fn make_in_browser(&mut self, scene: &Scene, mesh_keys: &[[u8; 32]]) -> Result<bool> {
        use crate::shape_worker::{browser::HOST, decode, encode};
        let Some((index, fit)) = self.wanted.get(self.next).copied() else { return Ok(true) };
        let Some(mesh) = scene.meshes.get(index) else { return Err(PhysicsError::InvalidScene("missing mesh".into())) };
        if self.waiting.is_none() {
            if fit == Fit::Exact
                && let Some(digest) = mesh_keys.get(index)
            {
                let mut input = [0u8; 40];
                input[..32].copy_from_slice(digest);
                input[32..].copy_from_slice(&self.unit.to_le_bytes());
                if let Some(shape) = crate::shape_worker::browser::cooked(13, &input) {
                    self.shapes.made.insert((index, fit), Some(shape));
                } else if let Some(shape) = self.shapes.of(index, mesh, fit, self.unit, &scene.options) {
                    crate::shape_worker::browser::save_ground(&input, &shape);
                }
                self.next += 1;
                return Ok(true);
            }
            if crate::shapes::quick_fit(mesh, fit, self.unit) {
                return Ok(false);
            }
            let Some(submit) = HOST.with(|h| h.borrow().clone()) else { return Ok(false) };
            // The saved index addresses the cooked fit without encoding the whole triangle mesh again.
            let recipe = mesh_keys.get(index).map(|digest| {
                let mut bytes = [0u8; 45];
                bytes[..32].copy_from_slice(digest);
                bytes[32..40].copy_from_slice(&self.unit.to_le_bytes());
                bytes[40..44].copy_from_slice(&scene.options.pieces.to_le_bytes());
                bytes[44] = u8::from(fit == Fit::Pieces);
                bytes
            });
            if let Some(shape) = recipe.as_ref().and_then(|id| crate::shape_worker::browser::cooked(14, id)) {
                self.shapes.made.insert((index, fit), Some(shape));
                self.next += 1;
                return Ok(true);
            }
            let request = encode(mesh, self.unit, scene.options.pieces, fit).map_err(PhysicsError::InvalidScene)?;
            if let Some(id) = recipe {
                crate::shape_worker::browser::index_fit(&id, &request);
            }
            if let Some(shape) = crate::shape_worker::browser::cooked(8, &request) {
                self.shapes.made.insert((index, fit), Some(shape));
                self.next += 1;
                return Ok(true);
            }
            let (tx, rx) = std::sync::mpsc::channel();
            let live = std::sync::Arc::new(());
            submit(request, std::sync::Arc::downgrade(&live), tx).map_err(PhysicsError::InvalidScene)?;
            self.waiting = Some((live, std::sync::Mutex::new(rx)));
        }
        if let Some((_, rx)) = &self.waiting {
            let received = rx.lock().map_err(|_| PhysicsError::InvalidScene("collider worker reply lost".into()))?.try_recv();
            match received {
                Ok(result) => {
                    let shape = result.and_then(|bytes| decode(&bytes)).map_err(PhysicsError::InvalidScene)?;
                    if shape.is_none() {
                        self.shapes.notes.push(format!("mesh {index} has no volume to collide with and is left out"));
                    }
                    self.shapes.made.insert((index, fit), shape);
                    self.waiting = None;
                    self.next += 1;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(_) => return Err(PhysicsError::InvalidScene("collider worker disconnected".into())),
            }
        }
        Ok(true)
    }

    /// The shapes made so far and how many the scene needs.
    pub fn progress(&self) -> (usize, usize) {
        (self.next.min(self.wanted.len()), self.wanted.len())
    }
}

fn typical_size(scene: &Scene) -> f64 {
    let sizes_by_mesh: Vec<_> = scene.meshes.iter().map(size).collect();
    let mut sizes: Vec<f64> =
        scene.colliders.iter().filter_map(|body| body.iter().filter_map(|c| sizes_by_mesh.get(c.mesh).copied().flatten()).reduce(f64::max)).collect();
    sizes.sort_by(f64::total_cmp);
    sizes.get(sizes.len() / 2).map_or(1000.0, |s| s.clamp(1.0, 1000.0))
}
