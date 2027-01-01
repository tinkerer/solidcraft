//! Game cameras in motion: camera rigs are behaviours that move the object carrying a
//! [`Camera`](crate::Camera) component, and [`CameraRigs`] is the [`System`] that runs them.
//!
//! A rig is a `behaviour` component naming a Rust behaviour whose entry starts with `camera.`
//! ([`RIG_PREFIX`]), with its settings in the behaviour's `properties`:
//!
//! - `camera.follow`: trails a target object at an offset (in the target's heading), smoothed,
//!   looking at it.
//! - `camera.orbit`: circles a target at a distance; inputs turn and zoom it, or it turns by itself.
//! - `camera.first_person`: sits at a body's eyes; inputs (or the pointer) look around and move.
//! - `camera.top_down`: a strategy-game camera over a focus point: pans with inputs and at the
//!   view's edges, zooms by height, stays inside bounds.
//! - `camera.rail`: rides a spline through timed keyframes (Catmull–Rom), looking at a target,
//!   at each key's `look_at`, or along the rail.
//!
//! An input setting names an action of the game's input map (`"turn"`) or a binding (`"key:Left"`,
//! `"axis:pad_right_x"`); an empty string leaves that input off. Scenes are Z-up and in metres; a
//! camera looks along its local −Z with +Y up. The maths is the deterministic kind
//! (`cad_geom::det`), so a replay moves the camera the same way on every platform.
//!
//! Rigs run after the other behaviours, so they see where their targets moved to this step. A
//! rig whose settings do not read is reported once as a `camera_rig_error` message and left still.
use std::collections::{BTreeMap, BTreeSet};

use cad_geom::det;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::math::{quat_rotate, Quat, Transform, Vec3};
use crate::{Behaviour, BehaviourSource, Camera, Component, GameError, ObjectId, Scene, ScriptLanguage, System, World};

/// Rust behaviour entries starting with this are camera rigs.
pub const RIG_PREFIX: &str = "camera.";
/// The message a rig with unreadable settings sends (once), `data: {"entry", "error"}`.
pub const RIG_ERROR: &str = "camera_rig_error";
/// The message a rail that does not loop sends when it reaches its last key.
pub const RAIL_DONE: &str = "camera_rail_done";
/// The most keyframes a rail may have.
pub const MAX_RAIL_KEYS: usize = 4096;

/// The steepest a rig looks up or down (radians).
const MAX_PITCH: f64 = 1.55;
/// Nothing a rig computes goes farther than this from the origin (metres).
const FAR: f64 = 1.0e7;

/// The kinds of rig.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RigKind {
    Follow,
    Orbit,
    FirstPerson,
    TopDown,
    Rail,
}

impl RigKind {
    pub const ALL: [RigKind; 5] = [RigKind::Follow, RigKind::Orbit, RigKind::FirstPerson, RigKind::TopDown, RigKind::Rail];

    /// The behaviour entry (`camera.follow`).
    pub fn entry(self) -> &'static str {
        match self {
            RigKind::Follow => "camera.follow",
            RigKind::Orbit => "camera.orbit",
            RigKind::FirstPerson => "camera.first_person",
            RigKind::TopDown => "camera.top_down",
            RigKind::Rail => "camera.rail",
        }
    }

    pub fn from_entry(entry: &str) -> Option<RigKind> {
        RigKind::ALL.into_iter().find(|k| k.entry() == entry)
    }

    /// The rig's settings with every default, as behaviour properties (what an editor adds).
    pub fn default_properties(self) -> Map<String, Value> {
        let v = match self {
            RigKind::Follow => serde_json::to_value(FollowRig::default()),
            RigKind::Orbit => serde_json::to_value(OrbitRig::default()),
            RigKind::FirstPerson => serde_json::to_value(FirstPersonRig::default()),
            RigKind::TopDown => serde_json::to_value(TopDownRig::default()),
            RigKind::Rail => serde_json::to_value(RailRig::default()),
        };
        match v {
            Ok(Value::Object(m)) => m,
            _ => Map::new(),
        }
    }

    /// A behaviour component running this rig with its default settings.
    pub fn behaviour(self) -> Behaviour {
        Behaviour {
            source: BehaviourSource::Script { language: ScriptLanguage::Rust, entry: self.entry().to_owned() },
            properties: self.default_properties(),
            enabled: true,
        }
    }
}

/// Whether a behaviour source is a camera rig (so script hosts leave it to [`CameraRigs`]).
pub fn is_rig(source: &BehaviourSource) -> bool {
    matches!(source, BehaviourSource::Script { language: ScriptLanguage::Rust, entry } if entry.starts_with(RIG_PREFIX))
}

/// An object named by a rig: its name in the scene, or its id as a number.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(untagged)]
pub enum TargetRef {
    #[default]
    None,
    Id(u64),
    Name(String),
}

impl TargetRef {
    pub fn resolve(&self, scene: &Scene) -> Option<ObjectId> {
        match self {
            TargetRef::None => None,
            TargetRef::Id(id) => scene.get(ObjectId(*id)).map(|o| o.id),
            TargetRef::Name(n) if n.is_empty() => None,
            TargetRef::Name(n) => scene.find(n).map(|o| o.id),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FollowRig {
    pub target: TargetRef,
    /// Where the camera sits from the target (metres): behind is −Y, above is +Z.
    pub offset: Vec3,
    /// Turn the offset with the target's heading (a chase camera); off: a fixed world offset.
    pub local_offset: bool,
    /// Seconds to close most of the gap (0: rigid).
    pub smoothing: f64,
    /// The point looked at, from the target's origin (metres, world axes).
    pub look_offset: Vec3,
}

impl Default for FollowRig {
    fn default() -> Self {
        FollowRig { target: TargetRef::None, offset: [0.0, -6.0, 3.0], local_offset: true, smoothing: 0.15, look_offset: [0.0, 0.0, 1.0] }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OrbitRig {
    pub target: TargetRef,
    /// A fixed centre when there is no target.
    pub centre: Vec3,
    pub distance: f64,
    /// Radians about +Z (0: the camera looks along +Y).
    pub yaw: f64,
    /// Radians looking down from the horizon.
    pub pitch: f64,
    /// Radians per second it turns by itself.
    pub auto_rotate: f64,
    pub yaw_input: String,
    pub pitch_input: String,
    pub zoom_input: String,
    /// Radians per second at full input.
    pub turn_speed: f64,
    /// Metres per second at full zoom input.
    pub zoom_speed: f64,
    pub min_distance: f64,
    pub max_distance: f64,
    pub look_offset: Vec3,
}

impl Default for OrbitRig {
    fn default() -> Self {
        OrbitRig {
            target: TargetRef::None,
            centre: [0.0; 3],
            distance: 8.0,
            yaw: 0.0,
            pitch: 0.4,
            auto_rotate: 0.0,
            yaw_input: String::new(),
            pitch_input: String::new(),
            zoom_input: String::new(),
            turn_speed: 2.0,
            zoom_speed: 8.0,
            min_distance: 1.0,
            max_distance: 200.0,
            look_offset: [0.0; 3],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FirstPersonRig {
    /// The body whose eyes the camera is; none: the camera moves itself.
    pub target: TargetRef,
    /// The eyes from the body's origin (metres, in the body's heading).
    pub eye: Vec3,
    pub yaw: f64,
    pub pitch: f64,
    pub look_x: String,
    pub look_y: String,
    /// Radians per second at full look input.
    pub turn_speed: f64,
    /// Look with the pointer: a move across the whole view turns this many radians.
    pub mouse_look: bool,
    pub sensitivity: f64,
    pub move_forward: String,
    pub move_right: String,
    /// Metres per second.
    pub move_speed: f64,
    /// Turn the body with the view's heading.
    pub turn_body: bool,
}

impl Default for FirstPersonRig {
    fn default() -> Self {
        FirstPersonRig {
            target: TargetRef::None,
            eye: [0.0, 0.0, 1.7],
            yaw: 0.0,
            pitch: 0.0,
            look_x: String::new(),
            look_y: String::new(),
            turn_speed: 2.0,
            mouse_look: false,
            sensitivity: 3.0,
            move_forward: String::new(),
            move_right: String::new(),
            move_speed: 4.0,
            turn_body: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TopDownRig {
    /// The ground point the view centres on at the start.
    pub focus: Vec3,
    /// Metres above the focus.
    pub height: f64,
    /// Radians looking down (π/2: straight down).
    pub pitch: f64,
    /// The view's heading, radians about +Z.
    pub yaw: f64,
    pub pan_x: String,
    pub pan_y: String,
    pub zoom_input: String,
    /// Metres per second at full pan, at a height of 20 m (it scales with height).
    pub pan_speed: f64,
    /// Metres of height per second at full zoom input.
    pub zoom_speed: f64,
    /// Pan when the pointer is at the view's edge.
    pub edge_scroll: bool,
    /// The edge's width, a share of the view.
    pub edge_margin: f64,
    pub min_height: f64,
    pub max_height: f64,
    /// The focus stays inside `[min_x, min_y]`..`[max_x, max_y]` when both are given.
    pub bounds_min: Option<[f64; 2]>,
    pub bounds_max: Option<[f64; 2]>,
}

impl Default for TopDownRig {
    fn default() -> Self {
        TopDownRig {
            focus: [0.0; 3],
            height: 20.0,
            pitch: 1.0,
            yaw: 0.0,
            pan_x: String::new(),
            pan_y: String::new(),
            zoom_input: String::new(),
            pan_speed: 15.0,
            zoom_speed: 20.0,
            edge_scroll: true,
            edge_margin: 0.03,
            min_height: 4.0,
            max_height: 120.0,
            bounds_min: None,
            bounds_max: None,
        }
    }
}

/// One key of a rail: where the camera is at a time, and optionally what it looks at.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RailKey {
    /// Seconds from the start; keys must go forward in time.
    pub time: f64,
    pub position: Vec3,
    pub look_at: Option<Vec3>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RailRig {
    pub keys: Vec<RailKey>,
    /// Start again at the end.
    pub looping: bool,
    /// Rail seconds per game second.
    pub speed: f64,
    /// Looked at when set (before the keys' `look_at`; with neither, along the rail).
    pub target: TargetRef,
    /// Wait for a `camera_rail_play` message (to this object or everyone) before moving.
    pub wait_for_message: bool,
}

impl Default for RailRig {
    fn default() -> Self {
        RailRig {
            keys: vec![
                RailKey { time: 0.0, position: [-10.0, -10.0, 4.0], look_at: Some([0.0; 3]) },
                RailKey { time: 5.0, position: [10.0, -10.0, 6.0], look_at: Some([0.0; 3]) },
            ],
            looping: false,
            speed: 1.0,
            target: TargetRef::None,
            wait_for_message: false,
        }
    }
}

/// The message that starts a rail set to wait for one.
pub const RAIL_PLAY: &str = "camera_rail_play";

impl RailRig {
    /// Checks the keys: at least one, finite, in time order.
    pub fn check(&self) -> Result<(), String> {
        if self.keys.is_empty() {
            return Err("a rail needs at least one key".into());
        }
        if self.keys.len() > MAX_RAIL_KEYS {
            return Err(format!("a rail may have at most {MAX_RAIL_KEYS} keys"));
        }
        let mut last = f64::NEG_INFINITY;
        for (i, k) in self.keys.iter().enumerate() {
            if !(k.time.is_finite() && finite(&k.position) && k.look_at.as_ref().is_none_or(|l| finite(l))) {
                return Err(format!("rail key {i} has a number out of range"));
            }
            if k.time < last {
                return Err(format!("rail key {i} comes before the key ahead of it"));
            }
            last = k.time;
        }
        Ok(())
    }

    /// How long the rail lasts (seconds).
    pub fn duration(&self) -> f64 {
        match (self.keys.first(), self.keys.last()) {
            (Some(a), Some(b)) => (b.time - a.time).max(0.0),
            _ => 0.0,
        }
    }

    /// Where the rail is at `t` seconds from its first key (clamped to the rail), and what it
    /// looks at there if its keys say.
    pub fn sample(&self, t: f64) -> Option<(Vec3, Option<Vec3>)> {
        let first = self.keys.first()?;
        let t = first.time + if t.is_finite() { t.clamp(0.0, self.duration()) } else { 0.0 };
        let n = self.keys.len();
        let i = self.keys.iter().rposition(|k| k.time <= t).unwrap_or(0).min(n.saturating_sub(2));
        let k1 = self.keys.get(i)?;
        let Some(k2) = self.keys.get(i + 1) else { return Some((k1.position, k1.look_at)) };
        let span = k2.time - k1.time;
        let u = if span > 1e-9 { ((t - k1.time) / span).clamp(0.0, 1.0) } else { 1.0 };
        // Past either end the spline continues straight (the end key mirrored), so a rail of two
        // keys is a straight line at a steady speed.
        let p0 = match i.checked_sub(1).and_then(|j| self.keys.get(j)) {
            Some(k) => k.position,
            None => sub(k1.position.map(|v| v * 2.0), k2.position),
        };
        let p3 = match self.keys.get(i + 2) {
            Some(k) => k.position,
            None => sub(k2.position.map(|v| v * 2.0), k1.position),
        };
        let position = catmull_rom(p0, k1.position, k2.position, p3, u);
        let look = match (k1.look_at, k2.look_at) {
            (Some(a), Some(b)) => Some(lerp(a, b, smoothstep(u))),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        Some((position, look))
    }
}

/// A point on the Catmull–Rom spline through `p1` (u = 0) and `p2` (u = 1).
pub fn catmull_rom(p0: Vec3, p1: Vec3, p2: Vec3, p3: Vec3, u: f64) -> Vec3 {
    let u2 = u * u;
    let u3 = u2 * u;
    let mut out = [0.0; 3];
    for (k, o) in out.iter_mut().enumerate() {
        *o = 0.5
            * (2.0 * p1[k]
                + (-p0[k] + p2[k]) * u
                + (2.0 * p0[k] - 5.0 * p1[k] + 4.0 * p2[k] - p3[k]) * u2
                + (-p0[k] + 3.0 * p1[k] - 3.0 * p2[k] + p3[k]) * u3);
    }
    out
}

fn smoothstep(u: f64) -> f64 {
    u * u * (3.0 - 2.0 * u)
}

fn lerp(a: Vec3, b: Vec3, u: f64) -> Vec3 {
    [a[0] + (b[0] - a[0]) * u, a[1] + (b[1] - a[1]) * u, a[2] + (b[2] - a[2]) * u]
}

fn finite(v: &[f64]) -> bool {
    v.iter().all(|x| x.is_finite())
}

fn add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn normalized(v: Vec3) -> Option<Vec3> {
    let n = dot(v, v).sqrt();
    (n.is_finite() && n > 1e-12).then(|| [v[0] / n, v[1] / n, v[2] / n])
}

/// The unit direction a heading `yaw` (about +Z, 0 along +Y) and a `pitch` (radians looking
/// down) look along.
pub fn direction(yaw: f64, pitch: f64) -> Vec3 {
    let (sy, cy) = det::sin_cos(yaw);
    let (sp, cp) = det::sin_cos(pitch);
    [sy * cp, cy * cp, -sp]
}

/// The heading and pitch of a direction (the inverse of [`direction`]).
pub fn yaw_pitch(dir: Vec3) -> (f64, f64) {
    let Some(d) = normalized(dir) else { return (0.0, 0.0) };
    (det::atan2(d[0], d[1]), det::asin(-d[2].clamp(-1.0, 1.0)))
}

/// The rotation that turns a camera (looking along local −Z, +Y up) to look along `forward`,
/// keeping world +Z up on screen. Straight up or down falls back to world +Y as up.
pub fn look_rotation(forward: Vec3) -> Quat {
    let f = normalized(forward).unwrap_or([0.0, 1.0, 0.0]);
    let mut right = cross(f, [0.0, 0.0, 1.0]);
    if dot(right, right) < 1e-12 {
        right = cross(f, [0.0, 1.0, 0.0]);
    }
    let right = normalized(right).unwrap_or([1.0, 0.0, 0.0]);
    let up = cross(right, f);
    quat_from_basis(right, up, [-f[0], -f[1], -f[2]])
}

/// The direction a camera with this rotation looks along.
pub fn camera_forward(rotation: Quat) -> Vec3 {
    quat_rotate(rotation, [0.0, 0.0, -1.0])
}

/// The quaternion whose rotation matrix has these columns.
fn quat_from_basis(x: Vec3, y: Vec3, z: Vec3) -> Quat {
    let (m00, m11, m22) = (x[0], y[1], z[2]);
    let trace = m00 + m11 + m22;
    let q = if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        [(y[2] - z[1]) / s, (z[0] - x[2]) / s, (x[1] - y[0]) / s, 0.25 * s]
    } else if m00 > m11 && m00 > m22 {
        let s = (1.0 + m00 - m11 - m22).sqrt() * 2.0;
        [0.25 * s, (y[0] + x[1]) / s, (z[0] + x[2]) / s, (y[2] - z[1]) / s]
    } else if m11 > m22 {
        let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
        [(y[0] + x[1]) / s, 0.25 * s, (z[1] + y[2]) / s, (z[0] - x[2]) / s]
    } else {
        let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
        [(z[0] + x[2]) / s, (z[1] + y[2]) / s, 0.25 * s, (x[1] - y[0]) / s]
    };
    crate::math::quat_normalize(q)
}

/// `world` as a child of `parent` (the local transform that puts it there). Exact for parents
/// with uniform scale.
pub fn relative_to(parent: &Transform, world: &Transform) -> Transform {
    let q = parent.rotation;
    let conj = [-q[0], -q[1], -q[2], q[3]];
    let inv_scale = parent.scale.map(|s| if s.abs() > 1e-12 && s.is_finite() { 1.0 / s } else { 1.0 });
    let local = quat_rotate(conj, sub(world.translation, parent.translation));
    Transform {
        translation: [local[0] * inv_scale[0], local[1] * inv_scale[1], local[2] * inv_scale[2]],
        rotation: crate::math::quat_normalize(crate::math::quat_mul(conj, world.rotation)),
        scale: [world.scale[0] * inv_scale[0], world.scale[1] * inv_scale[1], world.scale[2] * inv_scale[2]],
    }
}

/// The camera that draws the whole view: the active camera of highest priority (among equals,
/// the first in the scene), with its object.
pub fn active_camera(scene: &Scene) -> Option<(ObjectId, &Camera)> {
    cameras_by_priority(scene).into_iter().last()
}

/// Every active camera (the object and its parents active), in drawing order: lowest priority
/// first, so the highest ends on top where viewports overlap; among equals the first in the
/// scene draws last.
pub fn cameras_by_priority(scene: &Scene) -> Vec<(ObjectId, &Camera)> {
    let mut out: Vec<(usize, ObjectId, &Camera)> = Vec::new();
    for (i, o) in scene.objects.iter().enumerate() {
        if !active_in_tree(scene, o.id) {
            continue;
        }
        for c in &o.components {
            if let Component::Camera(cam) = c {
                out.push((i, o.id, cam));
            }
        }
    }
    out.sort_by(|a, b| a.2.priority.cmp(&b.2.priority).then(b.0.cmp(&a.0)));
    out.into_iter().map(|(_, id, c)| (id, c)).collect()
}

fn active_in_tree(scene: &Scene, id: ObjectId) -> bool {
    let mut at = Some(id);
    let mut depth = 0;
    while let Some(a) = at {
        let Some(o) = scene.get(a) else { return false };
        if !o.active {
            return false;
        }
        depth += 1;
        if depth > crate::MAX_DEPTH {
            return false;
        }
        at = o.parent;
    }
    true
}

/// An input setting's value this step, −1..1: an action of the game's input map, or a binding
/// (`key:…`, `mouse:…`, `pad:…`, `axis:…`) read directly.
pub fn input_value(world: &World, spec: &str) -> f64 {
    if spec.is_empty() {
        return 0.0;
    }
    if world.game.input.actions.iter().any(|a| a.name == spec) {
        return world.input.action(&world.game.input, spec);
    }
    if spec.contains(':') {
        return world.input.value(spec);
    }
    0.0
}

/// What a rig keeps between steps.
#[derive(Debug, Clone, PartialEq)]
enum RigState {
    Follow { position: Option<Vec3> },
    Orbit { yaw: f64, pitch: f64, distance: f64 },
    FirstPerson { yaw: f64, pitch: f64, pointer: Option<[f64; 2]> },
    TopDown { focus: Vec3, height: f64, pointer_seen: Option<[f64; 2]>, pointer_moved: bool },
    Rail { time: f64, playing: bool, done: bool },
}

type Slot = (ObjectId, usize, RigKind, Map<String, Value>);

/// Runs every enabled camera rig in the world; add it after the other behaviour systems.
#[derive(Default)]
pub struct CameraRigs {
    states: BTreeMap<(ObjectId, usize), (RigKind, RigState)>,
    reported: BTreeSet<(ObjectId, usize)>,
    events_seen: usize,
}

impl CameraRigs {
    pub fn new() -> Self {
        CameraRigs::default()
    }

    /// How many rigs are running.
    pub fn live(&self) -> usize {
        self.states.len()
    }

    fn slots(world: &World) -> Vec<Slot> {
        let mut out = Vec::new();
        for o in world.scene.objects.iter().filter(|o| o.active) {
            for (i, c) in o.components.iter().enumerate() {
                if let Component::Behaviour(b) = c
                    && b.enabled
                    && let BehaviourSource::Script { language: ScriptLanguage::Rust, entry } = &b.source
                    && entry.starts_with(RIG_PREFIX)
                {
                    match RigKind::from_entry(entry) {
                        Some(kind) => out.push((o.id, i, kind, b.properties.clone())),
                        None => out.push((o.id, i, RigKind::Follow, Map::from_iter([("__unknown".to_owned(), Value::String(entry.clone()))]))),
                    }
                }
            }
        }
        out
    }

    fn report(&mut self, world: &mut World, id: ObjectId, index: usize, entry: &str, error: String) {
        if self.reported.insert((id, index)) {
            world.message(RIG_ERROR, Some(id), serde_json::json!({ "entry": entry, "error": error }));
        }
    }

    /// Messages since the last step that start rails.
    fn rail_plays(&mut self, world: &World) -> Vec<Option<ObjectId>> {
        let events = world.events();
        let start = if self.events_seen <= events.len() { self.events_seen } else { 0 };
        let mut out = Vec::new();
        for e in events.get(start..).unwrap_or_default() {
            if let crate::GameEvent::Message { name, data, .. } = e
                && name == RAIL_PLAY
            {
                out.push(data.get("target").and_then(Value::as_u64).map(ObjectId));
            }
        }
        self.events_seen = events.len();
        out
    }
}

fn parse<T: for<'de> Deserialize<'de>>(props: &Map<String, Value>) -> Result<T, String> {
    serde_json::from_value(Value::Object(props.clone())).map_err(|e| e.to_string())
}

fn clamp(v: f64, lo: f64, hi: f64, d: f64) -> f64 {
    if v.is_finite() { v.clamp(lo, hi) } else { d }
}

impl System for CameraRigs {
    fn name(&self) -> &str {
        "camera_rigs"
    }

    fn step(&mut self, world: &mut World, dt: f64) -> Result<(), GameError> {
        let slots = CameraRigs::slots(world);
        let live: BTreeSet<(ObjectId, usize)> = slots.iter().map(|s| (s.0, s.1)).collect();
        self.states.retain(|k, (kind, _)| live.contains(k) && slots.iter().any(|s| (s.0, s.1) == *k && s.2 == *kind));
        self.reported.retain(|k| live.contains(k));
        let plays = self.rail_plays(world);
        let dt = if dt.is_finite() { dt.clamp(0.0, 1.0) } else { 0.0 };
        for (id, index, kind, props) in slots {
            if let Some(Value::String(entry)) = props.get("__unknown") {
                let entry = entry.clone();
                self.report(world, id, index, &entry, format!("no camera rig is called {entry:?}"));
                continue;
            }
            let result = match kind {
                RigKind::Follow => parse::<FollowRig>(&props).map(|r| self.follow(world, id, index, &r, dt)),
                RigKind::Orbit => parse::<OrbitRig>(&props).map(|r| self.orbit(world, id, index, &r, dt)),
                RigKind::FirstPerson => parse::<FirstPersonRig>(&props).map(|r| self.first_person(world, id, index, &r, dt)),
                RigKind::TopDown => parse::<TopDownRig>(&props).map(|r| self.top_down(world, id, index, &r, dt)),
                RigKind::Rail => parse::<RailRig>(&props).and_then(|r| {
                    r.check()?;
                    self.rail(world, id, index, &r, dt, &plays);
                    Ok(())
                }),
            };
            if let Err(e) = result {
                self.report(world, id, index, kind.entry(), e);
            }
        }
        Ok(())
    }
}

/// Puts the camera object's world pose at `eye`, looking along `forward`.
fn place(world: &mut World, id: ObjectId, eye: Vec3, forward: Vec3) {
    if !finite(&eye) || eye.iter().any(|v| v.abs() > FAR) {
        return;
    }
    let pose = Transform { translation: eye, rotation: look_rotation(forward), scale: [1.0; 3] };
    let parent = world.scene.get(id).and_then(|o| o.parent);
    let parent_world = parent.and_then(|p| world.scene.world_transform(p).ok());
    let Some(o) = world.scene.get_mut(id) else { return };
    let scale = o.transform.scale;
    let mut local = match parent_world {
        Some(p) => relative_to(&p, &pose),
        None => pose,
    };
    local.scale = scale;
    if local.is_finite() {
        o.transform = local;
    }
}

fn world_pose(world: &World, id: ObjectId) -> Option<Transform> {
    world.scene.world_transform(id).ok().filter(Transform::is_finite)
}

fn heading(t: &Transform) -> f64 {
    // The body's heading: where its +Y points, flattened.
    let y = quat_rotate(t.rotation, [0.0, 1.0, 0.0]);
    if y[0].abs() + y[1].abs() < 1e-9 { 0.0 } else { det::atan2(y[0], y[1]) }
}

fn rotate_z(v: Vec3, yaw: f64) -> Vec3 {
    // A heading of `yaw` turns +Y toward +X (clockwise seen from above), as `direction` does.
    let (s, c) = det::sin_cos(yaw);
    [v[0] * c + v[1] * s, -v[0] * s + v[1] * c, v[2]]
}

impl CameraRigs {
    fn state(&mut self, id: ObjectId, index: usize, kind: RigKind, init: impl FnOnce() -> RigState) -> &mut RigState {
        &mut self.states.entry((id, index)).or_insert_with(|| (kind, init())).1
    }

    fn follow(&mut self, world: &mut World, id: ObjectId, index: usize, rig: &FollowRig, dt: f64) {
        let Some(target) = rig.target.resolve(&world.scene).and_then(|t| world_pose(world, t)) else { return };
        let offset = if rig.local_offset { rotate_z(rig.offset, heading(&target)) } else { rig.offset };
        let want = add(target.translation, offset);
        let look = add(target.translation, rig.look_offset);
        let smoothing = clamp(rig.smoothing, 0.0, 60.0, 0.15);
        let RigState::Follow { position } = self.state(id, index, RigKind::Follow, || RigState::Follow { position: None }) else { return };
        let now = match *position {
            Some(p) if smoothing > 1e-6 => lerp(p, want, 1.0 - det::exp(-dt / smoothing)),
            _ => want,
        };
        *position = Some(now);
        place(world, id, now, sub(look, now));
    }

    fn orbit(&mut self, world: &mut World, id: ObjectId, index: usize, rig: &OrbitRig, dt: f64) {
        let centre = match rig.target.resolve(&world.scene) {
            Some(t) => match world_pose(world, t) {
                Some(p) => p.translation,
                None => return,
            },
            None if finite(&rig.centre) => rig.centre,
            None => return,
        };
        let centre = add(centre, rig.look_offset);
        let (lo, hi) = (clamp(rig.min_distance, 0.01, FAR, 1.0), clamp(rig.max_distance, 0.01, FAR, 200.0));
        let (lo, hi) = (lo.min(hi), hi.max(lo));
        let turn = input_value(world, &rig.yaw_input);
        let tilt = input_value(world, &rig.pitch_input);
        let zoom = input_value(world, &rig.zoom_input);
        let speed = clamp(rig.turn_speed, 0.0, 100.0, 2.0);
        let auto = clamp(rig.auto_rotate, -100.0, 100.0, 0.0);
        let zoom_speed = clamp(rig.zoom_speed, 0.0, FAR, 8.0);
        let init = RigState::Orbit { yaw: clamp(rig.yaw, -1e6, 1e6, 0.0), pitch: clamp(rig.pitch, -MAX_PITCH, MAX_PITCH, 0.4), distance: clamp(rig.distance, lo, hi, lo) };
        let RigState::Orbit { yaw, pitch, distance } = self.state(id, index, RigKind::Orbit, || init) else { return };
        *yaw = (*yaw + (turn * speed + auto) * dt).rem_euclid(std::f64::consts::TAU);
        *pitch = (*pitch + tilt * speed * dt).clamp(-MAX_PITCH, MAX_PITCH);
        *distance = (*distance - zoom * zoom_speed * dt).clamp(lo, hi);
        let f = direction(*yaw, *pitch);
        let eye = sub(centre, f.map(|v| v * *distance));
        place(world, id, eye, f);
    }

    fn first_person(&mut self, world: &mut World, id: ObjectId, index: usize, rig: &FirstPersonRig, dt: f64) {
        let look_x = input_value(world, &rig.look_x);
        let look_y = input_value(world, &rig.look_y);
        let fwd = input_value(world, &rig.move_forward);
        let right = input_value(world, &rig.move_right);
        let pointer = world.input.pointer;
        let speed = clamp(rig.turn_speed, 0.0, 100.0, 2.0);
        let sens = clamp(rig.sensitivity, 0.0, 100.0, 3.0);
        let move_speed = clamp(rig.move_speed, 0.0, 1e4, 4.0);
        let body = rig.target.resolve(&world.scene);
        let init = RigState::FirstPerson { yaw: clamp(rig.yaw, -1e6, 1e6, 0.0), pitch: clamp(rig.pitch, -MAX_PITCH, MAX_PITCH, 0.0), pointer: None };
        let RigState::FirstPerson { yaw, pitch, pointer: last } = self.state(id, index, RigKind::FirstPerson, || init) else { return };
        let (mut dyaw, mut dpitch) = (look_x * speed * dt, -look_y * speed * dt);
        if rig.mouse_look && finite(&pointer) {
            if let Some(p) = *last {
                dyaw += (pointer[0] - p[0]) * sens;
                dpitch += (pointer[1] - p[1]) * sens;
            }
            *last = Some(pointer);
        }
        *yaw = (*yaw + dyaw).rem_euclid(std::f64::consts::TAU);
        *pitch = (*pitch + dpitch).clamp(-MAX_PITCH, MAX_PITCH);
        let (yaw, pitch) = (*yaw, *pitch);
        let ground = direction(yaw, 0.0);
        let side = [ground[1], -ground[0], 0.0];
        let step = [(ground[0] * fwd + side[0] * right) * move_speed * dt, (ground[1] * fwd + side[1] * right) * move_speed * dt, 0.0];
        let forward = direction(yaw, pitch);
        match body {
            Some(b) => {
                if let Some(o) = world.scene.get_mut(b) {
                    o.transform.translation = add(o.transform.translation, step);
                    if rig.turn_body {
                        // The body's +Y follows the view's heading.
                        o.transform.rotation = crate::math::quat_axis_angle([0.0, 0.0, 1.0], -yaw);
                    }
                }
                let Some(pose) = world_pose(world, b) else { return };
                let eye = add(pose.translation, rotate_z(rig.eye, if rig.turn_body { yaw } else { heading(&pose) }));
                place(world, id, eye, forward);
            }
            None => {
                let Some(pose) = world_pose(world, id) else { return };
                place(world, id, add(pose.translation, step), forward);
            }
        }
    }

    fn top_down(&mut self, world: &mut World, id: ObjectId, index: usize, rig: &TopDownRig, dt: f64) {
        let pan_x = input_value(world, &rig.pan_x);
        let pan_y = input_value(world, &rig.pan_y);
        let zoom = input_value(world, &rig.zoom_input);
        let pointer = world.input.pointer;
        let (lo, hi) = (clamp(rig.min_height, 0.1, FAR, 4.0), clamp(rig.max_height, 0.1, FAR, 120.0));
        let (lo, hi) = (lo.min(hi), hi.max(lo));
        let pitch = clamp(rig.pitch, 0.05, std::f64::consts::FRAC_PI_2, 1.0);
        let yaw = clamp(rig.yaw, -1e6, 1e6, 0.0);
        let margin = clamp(rig.edge_margin, 0.0, 0.5, 0.03);
        let pan_speed = clamp(rig.pan_speed, 0.0, FAR, 15.0);
        let zoom_speed = clamp(rig.zoom_speed, 0.0, FAR, 20.0);
        let focus0 = if finite(&rig.focus) { rig.focus } else { [0.0; 3] };
        let init = RigState::TopDown { focus: focus0, height: clamp(rig.height, lo, hi, lo), pointer_seen: None, pointer_moved: false };
        let RigState::TopDown { focus, height, pointer_seen, pointer_moved } = self.state(id, index, RigKind::TopDown, || init) else { return };
        // The pointer counts once it has moved: a host that never sets it leaves it in a corner.
        if finite(&pointer) {
            if pointer_seen.is_some_and(|p| p != pointer) {
                *pointer_moved = true;
            }
            *pointer_seen = Some(pointer);
        }
        let (mut px, mut py) = (pan_x, pan_y);
        if rig.edge_scroll && *pointer_moved && margin > 0.0 {
            if pointer[0] <= margin {
                px -= 1.0;
            } else if pointer[0] >= 1.0 - margin {
                px += 1.0;
            }
            if pointer[1] <= margin {
                py += 1.0;
            } else if pointer[1] >= 1.0 - margin {
                py -= 1.0;
            }
        }
        let (px, py) = (px.clamp(-1.0, 1.0), py.clamp(-1.0, 1.0));
        *height = (*height - zoom * zoom_speed * dt).clamp(lo, hi);
        let rate = pan_speed * (*height / 20.0) * dt;
        let ahead = direction(yaw, 0.0);
        let side = [ahead[1], -ahead[0], 0.0];
        focus[0] += (side[0] * px + ahead[0] * py) * rate;
        focus[1] += (side[1] * px + ahead[1] * py) * rate;
        if let (Some(a), Some(b)) = (rig.bounds_min, rig.bounds_max)
            && finite(&a)
            && finite(&b)
        {
            focus[0] = focus[0].clamp(a[0].min(b[0]), a[0].max(b[0]));
            focus[1] = focus[1].clamp(a[1].min(b[1]), a[1].max(b[1]));
        }
        let f = direction(yaw, pitch);
        let back = *height / det::sin(pitch).max(1e-3);
        let eye = sub(*focus, f.map(|v| v * back));
        let focus = *focus;
        place(world, id, eye, sub(focus, eye));
    }

    #[allow(clippy::too_many_arguments, reason = "one rig's inputs")]
    fn rail(&mut self, world: &mut World, id: ObjectId, index: usize, rig: &RailRig, dt: f64, plays: &[Option<ObjectId>]) {
        let speed = clamp(rig.speed, -100.0, 100.0, 1.0);
        let duration = rig.duration();
        let target = rig.target.resolve(&world.scene).and_then(|t| world_pose(world, t)).map(|p| p.translation);
        let started = !rig.wait_for_message;
        let RigState::Rail { time, playing, done } = self.state(id, index, RigKind::Rail, || RigState::Rail { time: 0.0, playing: started, done: false }) else {
            return;
        };
        if plays.iter().any(|p| p.is_none_or(|p| p == id)) {
            *playing = true;
            *done = false;
            *time = 0.0;
        }
        let mut finished = false;
        if *playing {
            *time += dt * speed;
            if rig.looping && duration > 1e-9 {
                *time = time.rem_euclid(duration);
            } else if *time >= duration {
                *time = duration;
                if !*done {
                    *done = true;
                    finished = true;
                }
            } else if *time < 0.0 {
                *time = 0.0;
            }
        }
        let t = *time;
        let Some((eye, key_look)) = rig.sample(t) else { return };
        let forward = match (target, key_look) {
            (Some(p), _) | (None, Some(p)) => sub(p, eye),
            (None, None) => {
                // Along the rail: a little ahead (or behind at the very end).
                let h = (duration * 1e-3).max(1e-3);
                let ahead = rig.sample(t + h).map(|s| s.0).unwrap_or(eye);
                let d = sub(ahead, eye);
                if dot(d, d) > 1e-18 { d } else { sub(eye, rig.sample(t - h).map(|s| s.0).unwrap_or(eye)) }
            }
        };
        place(world, id, eye, forward);
        if finished {
            world.message(RAIL_DONE, Some(id), serde_json::json!({ "time": t }));
        }
    }
}
