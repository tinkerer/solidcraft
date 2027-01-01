//! What behaviours ask of physics: [`GameEvent::Message`]s whose names start `physics.`, read by
//! the bridge in the step they are sent (or the next, when the sender runs after physics).
//!
//! Every request names its object by `target` (TypeScript and Rust behaviours) or `object`
//! (Logic Graphs), or `id`; without one it acts on the sender (`from`). Vectors are `[x, y, z]`
//! in scene axes and SI units. A request that does not parse is dropped with a
//! [`WARNING_MESSAGE`](crate::WARNING_MESSAGE); it never stops the game.
use serde_json::Value;
use solidcraft_game_core::{GameEvent, ObjectId, Vec3};

use crate::convert::json_vec3;

/// `{target, impulse: [N·s], point?: [m]}`: a push, once, at a point in scene space (default: the
/// centre of mass).
pub const IMPULSE: &str = "physics.impulse";
/// `{target, torque: [N·m·s]}`: a twist, once.
pub const TORQUE_IMPULSE: &str = "physics.torque_impulse";
/// `{target, force: [N], point?: [m]}`: a force for this step only (send it every step to keep
/// pushing).
pub const FORCE: &str = "physics.force";
/// `{target, velocity?: [m/s], angular?: [rad/s]}`: sets the body's speed.
pub const SET_VELOCITY: &str = "physics.set_velocity";
/// `{target, joint: name, drive: "velocity" | "position" | "free", value, max_force?}`: drives a
/// joint the object's design kept (rad/s or m/s for `velocity`, rad or m for `position`;
/// `max_force` in N or N·m). The drive stays until changed.
pub const JOINT: &str = "physics.joint";
/// `{target, drive: -1..1, steer: -1..1}`: a vehicle's inputs (see [`crate::Vehicle`]). They stay
/// until changed.
pub const VEHICLE: &str = "physics.vehicle";
/// `{origin: [m], direction: [..], max_distance?: m, exclude?: id, reply?: name, tag?: any}`: casts
/// a ray after this step. The answer is a message named `reply` (default [`RAYCAST_HIT`]) with
/// `{for: sender, tag, hit: {object, body, point, normal, distance} | null}`.
pub const RAYCAST: &str = "physics.raycast";
/// The default name of a raycast's answer. It does not start `physics.`, so behaviours get it.
pub const RAYCAST_HIT: &str = "raycast_hit";

/// The most requests one step reads (the rest are dropped with a warning).
pub const MAX_REQUESTS_PER_STEP: usize = 4096;

/// How a joint is driven.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum JointDrive {
    /// No motor: the joint moves as forces take it (its limits still hold).
    Free,
    /// Kept at a rate: rad/s for a turning joint, m/s for a sliding one.
    Velocity { rate: f64, max_force: Option<f64> },
    /// Taken to a value and held: rad or m.
    Position { target: f64, max_force: Option<f64> },
}

/// One parsed request.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Request {
    Impulse { target: ObjectId, impulse: Vec3, point: Option<Vec3> },
    TorqueImpulse { target: ObjectId, torque: Vec3 },
    Force { target: ObjectId, force: Vec3, point: Option<Vec3> },
    SetVelocity { target: ObjectId, linear: Option<Vec3>, angular: Option<Vec3> },
    Joint { target: ObjectId, joint: String, drive: JointDrive },
    Vehicle { target: ObjectId, drive: f64, steer: f64 },
    Raycast(RaycastRequest),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RaycastRequest {
    pub from: Option<ObjectId>,
    pub origin: Vec3,
    pub direction: Vec3,
    pub max_distance: f64,
    pub exclude: Option<ObjectId>,
    pub reply: String,
    pub tag: Value,
}

fn target(data: &Value, from: Option<ObjectId>) -> Option<ObjectId> {
    ["target", "object", "id"].iter().find_map(|k| data.get(*k).and_then(Value::as_u64)).map(ObjectId).or(from)
}

fn number(data: &Value, key: &str) -> Option<f64> {
    data.get(key).and_then(Value::as_f64).filter(|v| v.is_finite() && v.abs() <= crate::convert::MAX_MAGNITUDE)
}

/// The most characters a reply name may have.
const MAX_NAME: usize = 128;

/// Reads one event: `None` if it is not a physics request, `Some(Err(why))` if it is one that does
/// not parse.
pub(crate) fn parse(event: &GameEvent) -> Option<Result<Request, String>> {
    let GameEvent::Message { name, from, data } = event else { return None };
    let from = *from;
    let need_target = || target(data, from).ok_or_else(|| format!("{name}: no target object"));
    let vec = |key: &str| json_vec3(data.get(key));
    let bad = |key: &str| format!("{name}: {key} must be [x, y, z] of finite numbers");
    let result = match name.as_str() {
        IMPULSE => (|| {
            let impulse = vec("impulse").ok_or_else(|| bad("impulse"))?;
            let point = optional(data, "point").map(|_| vec("point").ok_or_else(|| bad("point"))).transpose()?;
            Ok(Request::Impulse { target: need_target()?, impulse, point })
        })(),
        TORQUE_IMPULSE => (|| Ok(Request::TorqueImpulse { target: need_target()?, torque: vec("torque").ok_or_else(|| bad("torque"))? }))(),
        FORCE => (|| {
            let force = vec("force").ok_or_else(|| bad("force"))?;
            let point = optional(data, "point").map(|_| vec("point").ok_or_else(|| bad("point"))).transpose()?;
            Ok(Request::Force { target: need_target()?, force, point })
        })(),
        SET_VELOCITY => (|| {
            let linear = optional(data, "velocity").map(|_| vec("velocity").ok_or_else(|| bad("velocity"))).transpose()?;
            let angular = optional(data, "angular").map(|_| vec("angular").ok_or_else(|| bad("angular"))).transpose()?;
            if linear.is_none() && angular.is_none() {
                return Err(format!("{name}: give velocity or angular"));
            }
            Ok(Request::SetVelocity { target: need_target()?, linear, angular })
        })(),
        JOINT => (|| {
            let joint = data.get("joint").and_then(Value::as_str).ok_or_else(|| format!("{name}: joint must name a joint"))?;
            let max_force = number(data, "max_force").filter(|f| *f >= 0.0);
            let value = || number(data, "value").ok_or_else(|| format!("{name}: value must be a finite number"));
            let drive = match data.get("drive").and_then(Value::as_str).unwrap_or("velocity") {
                "velocity" => JointDrive::Velocity { rate: value()?, max_force },
                "position" => JointDrive::Position { target: value()?, max_force },
                "free" => JointDrive::Free,
                other => return Err(format!("{name}: drive {other:?} is not velocity, position or free")),
            };
            Ok(Request::Joint { target: need_target()?, joint: joint.chars().take(256).collect(), drive })
        })(),
        VEHICLE => (|| {
            let axis = |k: &str| number(data, k).unwrap_or(0.0).clamp(-1.0, 1.0);
            Ok(Request::Vehicle { target: need_target()?, drive: axis("drive"), steer: axis("steer") })
        })(),
        RAYCAST => (|| {
            let origin = vec("origin").ok_or_else(|| bad("origin"))?;
            let direction = vec("direction").ok_or_else(|| bad("direction"))?;
            let length = direction.iter().map(|c| c * c).sum::<f64>().sqrt();
            if !(length.is_finite() && length > 1e-12) {
                return Err(format!("{name}: direction must not be zero"));
            }
            let max_distance = number(data, "max_distance").unwrap_or(1000.0).clamp(0.0, crate::convert::MAX_MAGNITUDE);
            let reply = data.get("reply").and_then(Value::as_str).unwrap_or(RAYCAST_HIT);
            if reply.is_empty() || reply.len() > MAX_NAME {
                return Err(format!("{name}: reply must be a name of 1 to {MAX_NAME} characters"));
            }
            let exclude = data.get("exclude").and_then(Value::as_u64).map(ObjectId);
            let tag = data.get("tag").cloned().unwrap_or(Value::Null);
            let direction = [direction[0] / length, direction[1] / length, direction[2] / length];
            Ok(Request::Raycast(RaycastRequest { from, origin, direction, max_distance, exclude, reply: reply.to_owned(), tag }))
        })(),
        _ => return None,
    };
    Some(result)
}

fn optional<'a>(data: &'a Value, key: &str) -> Option<&'a Value> {
    data.get(key).filter(|v| !v.is_null())
}
