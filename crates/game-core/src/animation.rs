//! Animation clips: keyframed tracks for object transforms, joint values, material parameters
//! and HUD messages, with events at keys, once/loop/ping-pong wrapping and cross-fades.
//!
//! An object's clips live in its [`ANIMATION_KIND`] custom component ([`Animation`]), next to
//! what plays now (a [`Playhead`]) and the clip fading out. Everything a clip shows is a pure
//! function of time: [`AnimationClip::sample`] gives the [`Pose`] at a clip time, and a playhead
//! maps game time to clip time, so seeking and scrubbing are exact and a replay agrees with the
//! original. [`AnimationSystem`] applies every object's pose each fixed step, fires the events the
//! playhead crossed and steps joint drives.
//!
//! ```json
//! {"type": "animation", "autoplay": "open", "clips": [{
//!   "name": "open", "wrap": "ping_pong",
//!   "tracks": [
//!     {"property": "joint", "name": "lid", "keys": [{"t": 0, "v": 0}, {"t": 2, "v": 1.2, "event": "lid_open"}]},
//!     {"property": "position", "object": "Handle", "interpolation": "smooth",
//!      "keys": [{"t": 0, "v": [0, 0, 0]}, {"t": 2, "v": [0, 0, 0.1]}]},
//!     {"property": "material", "name": "emission", "keys": [{"t": 0, "v": [0, 0, 0]}, {"t": 2, "v": [1, 0.5, 0]}]},
//!     {"property": "hud", "keys": [{"t": 0, "text": "Opening"}, {"t": 2, "text": "Open"}]}
//!   ]}]}
//! ```
use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value as Json, json};

use crate::joint::{Joints, step_joints};
use crate::math::quat_normalize;
use crate::{Component, GameError, GameEvent, GameObject, MAX_COMPONENTS, ObjectId, System, Transform, World};

/// The custom component kind that holds an object's clips and playhead.
pub const ANIMATION_KIND: &str = "animation";
/// The custom component kind material tracks write (`{"base_color": [r, g, b, a], ...}`); the
/// renderer reads it over the object's material.
pub const MATERIAL_PARAMS_KIND: &str = "material_params";
/// The message a HUD track sends when its text changes: `{"slot", "text", "clip", "object"}`
/// (the player's HUD shows `text` in `slot`).
pub const HUD_MESSAGE: &str = "hud";
/// The HUD slot a track without a `name` writes to.
pub const HUD_SLOT: &str = "animation";
/// The message sent when a `once` clip reaches its end: `{"clip", "object"}`.
pub const FINISHED_MESSAGE: &str = "animation_finished";

/// The most clips one object may hold.
pub const MAX_CLIPS: usize = 256;
/// The most tracks one clip may hold.
pub const MAX_TRACKS: usize = 4096;
/// The most keys one track may hold.
pub const MAX_KEYS: usize = 100_000;
/// The most events one clip may hold.
pub const MAX_CLIP_EVENTS: usize = 10_000;
/// The longest clip, in seconds.
pub const MAX_DURATION: f64 = 1.0e6;
/// The most numbers one key may hold.
const MAX_KEY_VALUES: usize = 16;
/// The most events one step may fire for one object (a long jump through a fast loop).
const MAX_FIRED: usize = 256;

/// What happens past a clip's end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Wrap {
    /// Holds the last pose and sends [`FINISHED_MESSAGE`].
    #[default]
    Once,
    Loop,
    /// Forward, then backward, then forward again.
    PingPong,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Interpolation {
    /// Holds each key's value until the next key.
    Step,
    #[default]
    Linear,
    /// Catmull-Rom through the keys (eases in and out at the ends).
    Smooth,
}

/// What a track animates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackProperty {
    /// Translation relative to the parent, `[x, y, z]` metres.
    Position,
    /// Rotation relative to the parent, a quaternion `[x, y, z, w]`.
    Rotation,
    /// Rotation relative to the parent as angles in radians about X, Y and Z (`qz · qy · qx`).
    Euler,
    Scale,
    /// A joint's value (radians or metres); `name` is the joint.
    Joint,
    /// A material parameter; `name` is the parameter (`base_color`, `emission`, `roughness`, ...).
    Material,
    /// A HUD message; keys carry `text`, `name` is the HUD slot (default `animation`).
    Hud,
}

/// A key's numbers: one number or an array of them in the file.
fn numbers<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<f64>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum N {
        One(f64),
        Many(Vec<f64>),
    }
    Ok(match Option::<N>::deserialize(d)? {
        None => Vec::new(),
        Some(N::One(v)) => vec![v],
        Some(N::Many(v)) => v,
    })
}

/// One key: a time in the clip and a value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Key {
    /// Seconds from the clip's start.
    pub t: f64,
    #[serde(deserialize_with = "numbers", skip_serializing_if = "Vec::is_empty")]
    pub v: Vec<f64>,
    /// A HUD key's text.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// An event sent (as a message of this name) when the playhead passes this key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub property: TrackProperty,
    /// The object it moves: empty for the clip's own object, else a child by name or path under
    /// it (`Turret/Barrel`), else the first object in the scene with that name.
    #[serde(default)]
    pub object: String,
    /// The joint or material parameter.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub interpolation: Interpolation,
    pub keys: Vec<Key>,
}

/// An event at a time in the clip, sent as a message named `name` with
/// `{"clip", "time", "data"}` from the clip's object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ClipEvent {
    pub t: f64,
    pub name: String,
    pub data: Json,
}

fn one() -> f64 {
    1.0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AnimationClip {
    pub name: String,
    /// Seconds; 0: the last key's time.
    pub duration: f64,
    pub wrap: Wrap,
    pub tracks: Vec<Track>,
    pub events: Vec<ClipEvent>,
}

/// One animated value at a time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Sample {
    Numbers(Vec<f64>),
    Text(String),
}

/// What a value belongs to: property, object and name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Channel {
    pub property: TrackProperty,
    pub object: String,
    pub name: String,
}

/// Every value a clip shows at one time.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Pose(pub BTreeMap<Channel, Sample>);

fn finite_or(v: f64, d: f64) -> f64 {
    if v.is_finite() { v } else { d }
}

fn lerp_numbers(a: &[f64], b: &[f64], w: f64) -> Vec<f64> {
    a.iter().zip(b).map(|(x, y)| x + (y - x) * w).collect()
}

/// Normalised linear blend of two quaternions along the shorter arc.
fn nlerp(a: &[f64], b: &[f64], w: f64) -> Vec<f64> {
    if a.len() != 4 || b.len() != 4 {
        return lerp_numbers(a, b, w);
    }
    let dot: f64 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let s = if dot < 0.0 { -1.0 } else { 1.0 };
    let q = [a[0] + (s * b[0] - a[0]) * w, a[1] + (s * b[1] - a[1]) * w, a[2] + (s * b[2] - a[2]) * w, a[3] + (s * b[3] - a[3]) * w];
    quat_normalize(q).to_vec()
}

impl Pose {
    /// `a` toward `b` by `w` (0: `a`, 1: `b`). A value only one side has is taken from it;
    /// text switches at the halfway point.
    pub fn blend(a: &Pose, b: &Pose, w: f64) -> Pose {
        let w = finite_or(w, 1.0).clamp(0.0, 1.0);
        let mut out = a.0.clone();
        for (ch, vb) in &b.0 {
            let v = match (a.0.get(ch), vb) {
                (Some(Sample::Numbers(x)), Sample::Numbers(y)) if x.len() == y.len() => {
                    let quat = matches!(ch.property, TrackProperty::Rotation);
                    Sample::Numbers(if quat { nlerp(x, y, w) } else { lerp_numbers(x, y, w) })
                }
                (Some(va), vb) => {
                    if w < 0.5 {
                        va.clone()
                    } else {
                        vb.clone()
                    }
                }
                (None, vb) => vb.clone(),
            };
            out.insert(ch.clone(), v);
        }
        Pose(out)
    }

    pub fn get(&self, property: TrackProperty, object: &str, name: &str) -> Option<&Sample> {
        self.0.get(&Channel { property, object: object.to_owned(), name: name.to_owned() })
    }

    /// One number of a channel (joints, scalar material parameters).
    pub fn number(&self, property: TrackProperty, object: &str, name: &str) -> Option<f64> {
        match self.get(property, object, name) {
            Some(Sample::Numbers(v)) => v.first().copied(),
            _ => None,
        }
    }
}

impl Track {
    fn expected_len(&self) -> Option<usize> {
        match self.property {
            TrackProperty::Position | TrackProperty::Euler | TrackProperty::Scale => Some(3),
            TrackProperty::Rotation => Some(4),
            TrackProperty::Joint => Some(1),
            TrackProperty::Material => None,
            TrackProperty::Hud => Some(0),
        }
    }

    pub fn channel(&self) -> Channel {
        Channel { property: self.property, object: self.object.clone(), name: self.name.clone() }
    }

    /// The value at clip time `t` (keys are in time order; before the first key its value, after
    /// the last key its value).
    pub fn sample(&self, t: f64) -> Option<Sample> {
        let first = self.keys.first()?;
        if self.property == TrackProperty::Hud {
            let k = self.keys.iter().take_while(|k| k.t <= t).last().unwrap_or(first);
            return Some(Sample::Text(k.text.clone()));
        }
        let after = self.keys.partition_point(|k| k.t <= t);
        if after == 0 {
            return Some(Sample::Numbers(first.v.clone()));
        }
        let i = after - 1;
        let a = self.keys.get(i)?;
        let Some(b) = self.keys.get(i + 1) else { return Some(Sample::Numbers(a.v.clone())) };
        let span = b.t - a.t;
        if self.interpolation == Interpolation::Step || span <= 0.0 || a.v.len() != b.v.len() {
            return Some(Sample::Numbers(a.v.clone()));
        }
        let u = ((t - a.t) / span).clamp(0.0, 1.0);
        if self.property == TrackProperty::Rotation {
            return Some(Sample::Numbers(nlerp(&a.v, &b.v, u)));
        }
        let v = match self.interpolation {
            Interpolation::Smooth => {
                // Catmull-Rom through the neighbours (tangent 0 at the first and last key, so the
                // ends ease), tangents scaled to this span.
                let before = i.checked_sub(1).and_then(|k| self.keys.get(k));
                let after = self.keys.get(i + 2);
                let (u2, u3) = (u * u, u * u * u);
                let h = [2.0 * u3 - 3.0 * u2 + 1.0, u3 - 2.0 * u2 + u, -2.0 * u3 + 3.0 * u2, u3 - u2];
                let slope = |k0: Option<&Key>, k1: Option<&Key>, c: usize| -> f64 {
                    match (k0, k1) {
                        (Some(k0), Some(k1)) if k1.t - k0.t > 0.0 => {
                            (k1.v.get(c).copied().unwrap_or(0.0) - k0.v.get(c).copied().unwrap_or(0.0)) / (k1.t - k0.t) * span
                        }
                        _ => 0.0,
                    }
                };
                (0..a.v.len())
                    .map(|c| {
                        let (y1, y2) = (a.v.get(c).copied().unwrap_or(0.0), b.v.get(c).copied().unwrap_or(0.0));
                        let m1 = if before.is_some() { slope(before, Some(b), c) } else { 0.0 };
                        let m2 = if after.is_some() { slope(Some(a), after, c) } else { 0.0 };
                        h[0] * y1 + h[1] * m1 + h[2] * y2 + h[3] * m2
                    })
                    .collect()
            }
            _ => lerp_numbers(&a.v, &b.v, u),
        };
        Some(Sample::Numbers(v))
    }
}

impl AnimationClip {
    /// Sizes bounded, numbers finite, keys in time order, values the right length.
    pub fn validate(&self) -> Result<(), GameError> {
        let bad = |m: String| Err(GameError::Invalid(format!("clip {:?}: {m}", self.name)));
        if !(self.duration.is_finite() && (0.0..=MAX_DURATION).contains(&self.duration)) {
            return bad(format!("duration must be 0..{MAX_DURATION} seconds"));
        }
        if self.tracks.len() > MAX_TRACKS || self.events.len() > MAX_CLIP_EVENTS {
            return bad(format!("more than {MAX_TRACKS} tracks or {MAX_CLIP_EVENTS} events"));
        }
        for tr in &self.tracks {
            if tr.keys.len() > MAX_KEYS {
                return bad(format!("a track has more than {MAX_KEYS} keys"));
            }
            let mut last = f64::NEG_INFINITY;
            for k in &tr.keys {
                if !(k.t.is_finite() && (0.0..=MAX_DURATION).contains(&k.t)) || k.v.iter().any(|v| !v.is_finite()) {
                    return bad("a key's time or value is not a finite number in range".into());
                }
                if k.t < last {
                    return bad(format!("keys of the {:?} track are not in time order", tr.property));
                }
                last = k.t;
                let ok = match tr.expected_len() {
                    Some(0) => k.v.is_empty(),
                    Some(n) => k.v.len() == n,
                    None => (1..=MAX_KEY_VALUES).contains(&k.v.len()),
                };
                if !ok || k.text.len() > 4096 || k.event.as_ref().is_some_and(|e| e.is_empty() || e.len() > 256) {
                    return bad(format!("a key of the {:?} track has the wrong number of values, or an overlong text or event", tr.property));
                }
            }
            if matches!(tr.property, TrackProperty::Joint | TrackProperty::Material) && tr.name.is_empty() {
                return bad(format!("a {:?} track names no joint or parameter", tr.property));
            }
        }
        if self.events.iter().any(|e| !(e.t.is_finite() && (0.0..=MAX_DURATION).contains(&e.t)) || e.name.is_empty() || e.name.len() > 256) {
            return bad("an event has no name or a time out of range".into());
        }
        Ok(())
    }

    /// The clip's length in seconds: its duration, else its last key or event.
    pub fn length(&self) -> f64 {
        if self.duration > 0.0 {
            return self.duration;
        }
        let keys = self.tracks.iter().filter_map(|t| t.keys.last().map(|k| k.t));
        let events = self.events.iter().map(|e| e.t);
        keys.chain(events).fold(0.0, f64::max)
    }

    /// Clip time for an unwrapped playhead time.
    pub fn wrap_time(&self, t: f64) -> f64 {
        let len = self.length();
        let t = finite_or(t, 0.0);
        if len <= 0.0 {
            return 0.0;
        }
        match self.wrap {
            Wrap::Once => t.clamp(0.0, len),
            Wrap::Loop => t.rem_euclid(len),
            Wrap::PingPong => {
                let p = t.rem_euclid(2.0 * len);
                if p <= len { p } else { 2.0 * len - p }
            }
        }
    }

    /// The pose at an unwrapped playhead time: a pure function of `t`.
    pub fn sample(&self, t: f64) -> Pose {
        let ct = self.wrap_time(t);
        Pose(self.tracks.iter().filter_map(|tr| tr.sample(ct).map(|s| (tr.channel(), s))).collect())
    }

    /// Every event time in the clip (its events and keys with an event), in time order.
    fn marks(&self) -> Vec<(f64, &str, Json)> {
        let mut out: Vec<(f64, &str, Json)> = self.events.iter().map(|e| (e.t, e.name.as_str(), e.data.clone())).collect();
        for tr in &self.tracks {
            for k in &tr.keys {
                if let Some(name) = &k.event {
                    let value = if tr.property == TrackProperty::Hud { json!(k.text) } else { json!(k.v) };
                    out.push((k.t, name.as_str(), value));
                }
            }
        }
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out
    }

    /// The events the playhead passes going from unwrapped time `from` to `to` (excluding `from`,
    /// including `to`), in the order it meets them, each with the unwrapped time it is met.
    pub fn events_between(&self, from: f64, to: f64) -> Vec<(f64, String, Json)> {
        let mut out = Vec::new();
        if !(from.is_finite() && to.is_finite()) || from == to {
            return out;
        }
        let marks = self.marks();
        let len = self.length();
        if marks.is_empty() {
            return out;
        }
        let (lo, hi) = if from < to { (from, to) } else { (to, from) };
        let inside = |t: f64| if from < to { t > lo && t <= hi } else { t >= lo && t < hi };
        let push = |t: f64, name: &str, data: &Json, out: &mut Vec<(f64, String, Json)>| {
            if inside(t) && out.len() < MAX_FIRED {
                out.push((t, name.to_owned(), data.clone()));
            }
        };
        if len <= 0.0 || self.wrap == Wrap::Once {
            for (t, n, d) in &marks {
                push(*t, n, d, &mut out);
            }
        } else {
            let period = if self.wrap == Wrap::Loop { len } else { 2.0 * len };
            let last = (hi / period).floor();
            let mut cycle = (lo / period).floor();
            while cycle <= last && out.len() < MAX_FIRED {
                let base = cycle * period;
                for (t, n, d) in &marks {
                    push(base + t, n, d, &mut out);
                    if self.wrap == Wrap::PingPong && *t < len && *t > 0.0 {
                        push(base + 2.0 * len - t, n, d, &mut out);
                    }
                }
                cycle += 1.0;
            }
            out.sort_by(|a, b| a.0.total_cmp(&b.0));
        }
        if from > to {
            out.reverse();
        }
        out
    }
}

/// What plays: a clip and the mapping from game time to its (unwrapped) time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Playhead {
    pub clip: String,
    /// Game time the mapping is anchored at.
    pub anchor: f64,
    /// Clip time at `anchor`.
    pub local: f64,
    /// Clip seconds per game second (0: paused, negative: backward).
    #[serde(default = "one")]
    pub speed: f64,
    /// The clip time last shown (events fire between it and the next).
    pub last: f64,
    /// A `once` clip has reached its end and said so.
    pub finished: bool,
}

impl Playhead {
    pub fn new(clip: &str, now: f64, from: f64, speed: f64) -> Playhead {
        Playhead { clip: clip.to_owned(), anchor: now, local: from, speed, last: from, finished: false }
    }

    /// The unwrapped clip time at game time `now`.
    pub fn time_at(&self, now: f64) -> f64 {
        finite_or(self.local + (now - self.anchor) * self.speed, self.local)
    }
}

/// A clip fading out while another fades in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Fade {
    pub from: Playhead,
    /// Game time the fade began.
    pub start: f64,
    /// Seconds it lasts.
    pub duration: f64,
}

fn yes() -> bool {
    true
}

/// The [`ANIMATION_KIND`] component: an object's clips and what plays now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Animation {
    pub clips: Vec<AnimationClip>,
    /// A clip to play when the object starts (empty: none).
    pub autoplay: String,
    /// The player's timeline bar seeks this object.
    #[serde(default = "yes")]
    pub timeline: bool,
    pub playing: Option<Playhead>,
    pub fading: Option<Fade>,
    /// Autoplay has happened (so a stopped clip stays stopped).
    pub started: bool,
    /// The HUD text shown last.
    pub hud: String,
}

/// How to start a clip.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayOptions {
    /// Seconds to cross-fade from what plays now (0: cut).
    pub fade: f64,
    pub speed: f64,
    /// Clip time to start at.
    pub from: f64,
}

impl Default for PlayOptions {
    fn default() -> Self {
        PlayOptions { fade: 0.0, speed: 1.0, from: 0.0 }
    }
}

/// What an object's animation is doing, for behaviours and the UI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct AnimationState {
    /// The clip playing (empty: none).
    pub clip: String,
    /// Its time, wrapped into 0..length.
    pub time: f64,
    pub length: f64,
    pub speed: f64,
    /// Playing and moving (not paused, not a finished `once` clip).
    pub playing: bool,
    pub finished: bool,
    /// The weight of the clip fading in (1: no fade).
    pub blend: f64,
}

impl Animation {
    pub fn clip(&self, name: &str) -> Option<&AnimationClip> {
        self.clips.iter().find(|c| c.name == name)
    }

    pub fn validate(&self) -> Result<(), GameError> {
        if self.clips.len() > MAX_CLIPS {
            return Err(GameError::Invalid(format!("more than {MAX_CLIPS} clips")));
        }
        for c in &self.clips {
            c.validate()?;
        }
        let heads = self.playing.iter().chain(self.fading.iter().map(|f| &f.from));
        for p in heads {
            if ![p.anchor, p.local, p.speed, p.last].iter().all(|v| v.is_finite()) {
                return Err(GameError::NotFinite { field: "playhead" });
            }
        }
        if let Some(f) = &self.fading
            && !(f.start.is_finite() && f.duration.is_finite())
        {
            return Err(GameError::NotFinite { field: "fade" });
        }
        Ok(())
    }

    /// The object's animation, if it has the component.
    pub fn read(o: &GameObject) -> Result<Option<Animation>, GameError> {
        match o.component(ANIMATION_KIND) {
            Some(Component::Custom { data, .. }) => {
                let a: Animation = serde_json::from_value(data.clone()).map_err(|e| GameError::Invalid(format!("{}: animation: {e}", o.name)))?;
                a.validate()?;
                Ok(Some(a))
            }
            _ => Ok(None),
        }
    }

    pub fn write(&self, o: &mut GameObject) -> Result<(), GameError> {
        write_custom(o, ANIMATION_KIND, serde_json::to_value(self).map_err(|e| GameError::Invalid(e.to_string()))?)
    }

    /// The weight of the playing clip against the fading one at game time `now`.
    fn blend_weight(&self, now: f64) -> f64 {
        match &self.fading {
            Some(f) if f.duration > 0.0 => ((now - f.start) / f.duration).clamp(0.0, 1.0),
            _ => 1.0,
        }
    }

    /// The pose at game time `now`: a pure function of the component and `now`.
    pub fn evaluate(&self, now: f64) -> Option<Pose> {
        let p = self.playing.as_ref()?;
        let clip = self.clip(&p.clip)?;
        let pose = clip.sample(p.time_at(now));
        match &self.fading {
            Some(f) => {
                let w = self.blend_weight(now);
                match self.clip(&f.from.clip) {
                    Some(old) if w < 1.0 => Some(Pose::blend(&old.sample(f.from.time_at(now)), &pose, w)),
                    _ => Some(pose),
                }
            }
            None => Some(pose),
        }
    }

    pub fn state(&self, now: f64) -> AnimationState {
        let Some(p) = &self.playing else { return AnimationState { blend: 1.0, ..AnimationState::default() } };
        let Some(clip) = self.clip(&p.clip) else { return AnimationState { clip: p.clip.clone(), blend: 1.0, ..AnimationState::default() } };
        let t = p.time_at(now);
        let length = clip.length();
        let finished = clip.wrap == Wrap::Once && ((t >= length && p.speed > 0.0) || (t <= 0.0 && p.speed < 0.0));
        AnimationState {
            clip: p.clip.clone(),
            time: clip.wrap_time(t),
            length,
            speed: p.speed,
            playing: p.speed != 0.0 && !finished,
            finished,
            blend: self.blend_weight(now),
        }
    }

    /// Starts a clip at game time `now`.
    pub fn play(&mut self, clip: &str, now: f64, options: PlayOptions) -> Result<(), GameError> {
        let c = self.clip(clip).ok_or_else(|| GameError::Invalid(format!("no clip named {clip:?}")))?;
        if ![options.fade, options.speed, options.from, now].iter().all(|v| v.is_finite()) {
            return Err(GameError::NotFinite { field: "play" });
        }
        let from = options.from.clamp(0.0, c.length().max(0.0));
        let old = self.playing.take();
        self.fading = match old {
            Some(old) if options.fade > 0.0 => Some(Fade { from: old, start: now, duration: options.fade }),
            _ => None,
        };
        self.playing = Some(Playhead::new(clip, now, from, options.speed));
        self.started = true;
        Ok(())
    }

    pub fn stop(&mut self) {
        self.playing = None;
        self.fading = None;
        self.started = true;
    }

    /// Changes the speed from game time `now` on (the clip time at `now` stays put).
    pub fn set_speed(&mut self, now: f64, speed: f64) -> Result<(), GameError> {
        if !speed.is_finite() {
            return Err(GameError::NotFinite { field: "speed" });
        }
        if let Some(p) = &mut self.playing {
            p.local = p.time_at(now);
            p.anchor = now;
            p.speed = speed;
        }
        Ok(())
    }

    /// Puts the playhead at clip time `t` at game time `now`; no events fire for the jump, and
    /// any fade ends. Starts the autoplay clip if nothing plays.
    pub fn seek(&mut self, now: f64, t: f64) -> Result<(), GameError> {
        if !(t.is_finite() && now.is_finite()) {
            return Err(GameError::NotFinite { field: "seek" });
        }
        if self.playing.is_none() && !self.autoplay.is_empty() {
            let clip = self.autoplay.clone();
            self.play(&clip, now, PlayOptions::default())?;
        }
        self.fading = None;
        if let Some(p) = &mut self.playing {
            let once_len = self.clips.iter().find(|c| c.name == p.clip && c.wrap == Wrap::Once).map(AnimationClip::length);
            p.local = t;
            p.anchor = now;
            p.last = t;
            p.finished = once_len.is_some_and(|len| p.speed >= 0.0 && t >= len && len > 0.0);
        }
        Ok(())
    }
}

fn write_custom(o: &mut GameObject, kind: &str, data: Json) -> Result<(), GameError> {
    if let Some(Component::Custom { data: d, .. }) = o.component_mut(kind) {
        *d = data;
        return Ok(());
    }
    if o.components.len() >= MAX_COMPONENTS {
        return Err(GameError::TooManyComponents(o.id, MAX_COMPONENTS));
    }
    o.components.push(Component::Custom { kind: kind.to_owned(), data });
    Ok(())
}

/// The object a track names, from the clip's object.
fn resolve(world: &World, owner: ObjectId, path: &str) -> Option<ObjectId> {
    if path.is_empty() {
        return Some(owner);
    }
    let mut at = owner;
    let mut found = true;
    for part in path.split('/') {
        match world.scene.children(at).find(|c| c.name == part) {
            Some(c) => at = c.id,
            None => {
                found = false;
                break;
            }
        }
    }
    if found { Some(at) } else { world.scene.find(path).map(|o| o.id) }
}

fn euler_to_quat(e: &[f64]) -> [f64; 4] {
    let a = |i: usize| e.get(i).copied().map_or(0.0, |v| finite_or(v, 0.0)) * 0.5;
    let (sx, cx) = cad_geom::det::sin_cos(a(0));
    let (sy, cy) = cad_geom::det::sin_cos(a(1));
    let (sz, cz) = cad_geom::det::sin_cos(a(2));
    quat_normalize([sx * cy * cz - cx * sy * sz, cx * sy * cz + sx * cy * sz, cx * cy * sz - sx * sy * cz, cx * cy * cz + sx * sy * sz])
}

/// Shows a pose on the world: transforms, joints, material parameters and HUD text. Returns the
/// HUD text if it changed (the caller records it).
fn apply_pose(world: &mut World, owner: ObjectId, clip: &str, pose: &Pose, hud_before: &str) -> Option<String> {
    let mut joints: BTreeMap<ObjectId, Vec<(&str, f64)>> = BTreeMap::new();
    let mut materials: BTreeMap<ObjectId, Vec<(&str, &[f64])>> = BTreeMap::new();
    let mut hud = None;
    for (ch, v) in &pose.0 {
        let Some(id) = resolve(world, owner, &ch.object) else { continue };
        match (ch.property, v) {
            (TrackProperty::Hud, Sample::Text(text)) => {
                if text != hud_before {
                    let slot = if ch.name.is_empty() { HUD_SLOT.to_owned() } else { ch.name.clone() };
                    hud = Some((slot, text.clone()));
                }
            }
            (TrackProperty::Joint, Sample::Numbers(n)) => {
                if let Some(&x) = n.first() {
                    joints.entry(id).or_default().push((ch.name.as_str(), x));
                }
            }
            (TrackProperty::Material, Sample::Numbers(n)) => materials.entry(id).or_default().push((ch.name.as_str(), n.as_slice())),
            (p, Sample::Numbers(n)) => {
                let Some(o) = world.scene.get_mut(id) else { continue };
                let mut t: Transform = o.transform;
                match (p, n.as_slice()) {
                    (TrackProperty::Position, &[x, y, z]) => t.translation = [x, y, z],
                    (TrackProperty::Scale, &[x, y, z]) => t.scale = [x, y, z],
                    (TrackProperty::Rotation, &[x, y, z, w]) => t.rotation = quat_normalize([x, y, z, w]),
                    (TrackProperty::Euler, e) => t.rotation = euler_to_quat(e),
                    _ => continue,
                }
                if t.is_finite() {
                    o.transform = t;
                }
            }
            _ => {}
        }
    }
    for (id, values) in joints {
        let Some(o) = world.scene.get_mut(id) else { continue };
        let Ok(Some(mut js)) = Joints::read(o) else { continue };
        for (name, v) in values {
            if let Some(j) = js.get_mut(name) {
                j.set(v);
            }
        }
        let _ = js.write(o);
    }
    for (id, values) in materials {
        let Some(o) = world.scene.get_mut(id) else { continue };
        let mut params = match o.component(MATERIAL_PARAMS_KIND) {
            Some(Component::Custom { data: Json::Object(m), .. }) => m.clone(),
            _ => serde_json::Map::new(),
        };
        for (name, v) in values {
            params.insert(name.to_owned(), if v.len() == 1 { json!(v[0]) } else { json!(v) });
        }
        let _ = write_custom(o, MATERIAL_PARAMS_KIND, Json::Object(params));
    }
    if let Some((slot, text)) = &hud {
        world.message(HUD_MESSAGE, Some(owner), json!({"slot": slot, "text": text, "clip": clip, "object": owner.0}));
    }
    hud.map(|(_, text)| text)
}

/// Shows an object's animation at game time `now`. With `events`, fires the events the playhead
/// passed since it was last shown and [`FINISHED_MESSAGE`]; without (a seek), it only shows.
pub fn animate_object(world: &mut World, id: ObjectId, now: f64, events: bool) -> Result<(), GameError> {
    let Some(o) = world.scene.get(id) else { return Err(GameError::NoObject(id)) };
    let Some(mut anim) = Animation::read(o)? else { return Ok(()) };
    if anim.playing.is_none() && !anim.started && !anim.autoplay.is_empty() {
        let clip = anim.autoplay.clone();
        // The clip starts when the object does: this step shows its first frame.
        anim.play(&clip, now, PlayOptions::default())?;
    }
    if anim.fading.as_ref().is_some_and(|f| now - f.start >= f.duration) {
        anim.fading = None;
    }
    // A finished `once` clip has shown its last pose; it stops writing so behaviours can take over
    // (a seek shows it again).
    if events && anim.fading.is_none() && anim.playing.as_ref().is_some_and(|p| p.finished && p.speed >= 0.0) {
        return write_back(world, id, &anim);
    }
    let Some(pose) = anim.evaluate(now) else { return write_back(world, id, &anim) };
    let clip_name = anim.playing.as_ref().map(|p| p.clip.clone()).unwrap_or_default();
    if let Some(text) = apply_pose(world, id, &clip_name, &pose, &anim.hud.clone()) {
        anim.hud = text;
    }
    if let Some(p) = anim.playing.as_mut() {
        let t = p.time_at(now);
        if events && let Some(clip) = anim.clips.iter().find(|c| c.name == p.clip) {
            for (at, name, data) in clip.events_between(p.last, t) {
                world.message(name, Some(id), json!({"clip": clip.name, "time": clip.wrap_time(at), "data": data}));
            }
            let len = clip.length();
            let done = clip.wrap == Wrap::Once && ((p.speed > 0.0 && t >= len) || (p.speed < 0.0 && t <= 0.0));
            if done && !p.finished {
                p.finished = true;
                world.message(FINISHED_MESSAGE, Some(id), json!({"clip": clip.name, "object": id.0}));
            }
        }
        p.last = t;
    }
    write_back(world, id, &anim)
}

fn write_back(world: &mut World, id: ObjectId, anim: &Animation) -> Result<(), GameError> {
    let o = world.scene.get_mut(id).ok_or(GameError::NoObject(id))?;
    anim.write(o)
}

/// Objects with an animation component, in scene order (active ones).
fn animated(world: &World) -> Vec<ObjectId> {
    world.scene.objects.iter().filter(|o| o.active && o.component(ANIMATION_KIND).is_some()).map(|o| o.id).collect()
}

/// Edits an object's animation and writes it back.
pub fn edit_animation<T>(world: &mut World, id: ObjectId, f: impl FnOnce(&mut Animation, f64) -> Result<T, GameError>) -> Result<T, GameError> {
    let now = world.time;
    let o = world.scene.get_mut(id).ok_or(GameError::NoObject(id))?;
    let mut anim = Animation::read(o)?.ok_or_else(|| GameError::Invalid(format!("{} has no animation", o.name)))?;
    let out = f(&mut anim, now)?;
    anim.write(o)?;
    Ok(out)
}

/// Starts a clip on an object now.
pub fn play(world: &mut World, id: ObjectId, clip: &str, options: PlayOptions) -> Result<(), GameError> {
    edit_animation(world, id, |a, now| a.play(clip, now, options))
}

pub fn stop(world: &mut World, id: ObjectId) -> Result<(), GameError> {
    edit_animation(world, id, |a, _| {
        a.stop();
        Ok(())
    })
}

pub fn set_speed(world: &mut World, id: ObjectId, speed: f64) -> Result<(), GameError> {
    edit_animation(world, id, |a, now| a.set_speed(now, speed))
}

/// Puts an object's playhead at clip time `t` and shows that pose now (no events fire).
pub fn seek(world: &mut World, id: ObjectId, t: f64) -> Result<(), GameError> {
    edit_animation(world, id, |a, now| a.seek(now, t))?;
    let now = world.time;
    animate_object(world, id, now, false)
}

pub fn state(world: &World, id: ObjectId) -> Result<AnimationState, GameError> {
    let o = world.scene.get(id).ok_or(GameError::NoObject(id))?;
    let anim = Animation::read(o)?.ok_or_else(|| GameError::Invalid(format!("{} has no animation", o.name)))?;
    Ok(anim.state(world.time))
}

pub fn clip_names(world: &World, id: ObjectId) -> Result<Vec<String>, GameError> {
    let o = world.scene.get(id).ok_or(GameError::NoObject(id))?;
    Ok(Animation::read(o)?.map(|a| a.clips.iter().map(|c| c.name.clone()).collect()).unwrap_or_default())
}

/// Where the scene's timeline is: the clip time and length of the first object on the timeline
/// that plays (or would autoplay), for a player's timeline bar. `None`: nothing to seek.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Timeline {
    pub time: f64,
    /// The longest clip on the timeline.
    pub length: f64,
    pub playing: bool,
}

pub fn timeline(world: &World) -> Option<Timeline> {
    let mut out: Option<Timeline> = None;
    for o in world.scene.objects.iter().filter(|o| o.active) {
        let Ok(Some(a)) = Animation::read(o) else { continue };
        if !a.timeline {
            continue;
        }
        let (time, length, playing) = match &a.playing {
            Some(_) => {
                let s = a.state(world.time);
                (s.time, s.length, s.playing)
            }
            None if !a.started && !a.autoplay.is_empty() => (0.0, a.clip(&a.autoplay).map_or(0.0, AnimationClip::length), false),
            None => continue,
        };
        out = Some(match out {
            Some(t) => Timeline { length: t.length.max(length), ..t },
            None => Timeline { time, length, playing },
        });
    }
    out
}

/// Seeks every object on the timeline to clip time `t` (the player's timeline bar and keys).
pub fn seek_timeline(world: &mut World, t: f64) -> Result<(), GameError> {
    for id in animated(world) {
        let on = world.scene.get(id).and_then(|o| Animation::read(o).ok().flatten()).is_some_and(|a| a.timeline);
        if on {
            seek(world, id, t)?;
        }
    }
    Ok(())
}

/// Runs animation clips and joint drives each fixed step. Optionally it gives objects whose
/// `cad_model` keeps joints a [`Joints`] component from their baked design ([`AnimationSystem::with_joints`]).
#[derive(Debug, Clone, Default)]
pub struct AnimationSystem {
    /// Joints to attach, by design path.
    templates: BTreeMap<String, Joints>,
    /// Errors met (an object's broken animation component), newest last, bounded.
    errors: Vec<String>,
}

impl AnimationSystem {
    pub fn new() -> Self {
        Self::default()
    }

    /// Joints for the objects whose `cad_model` names `design` and keeps joints.
    pub fn with_joints(mut self, design: impl Into<String>, joints: Joints) -> Self {
        self.templates.insert(design.into(), joints);
        self
    }

    pub fn errors(&self) -> &[String] {
        &self.errors
    }

    fn note(&mut self, world: &mut World, id: ObjectId, e: &GameError) {
        let text = format!("animation of object {}: {e}", id.0);
        if self.errors.last() != Some(&text) && self.errors.len() < 1000 {
            self.errors.push(text.clone());
            world.emit(GameEvent::Message { name: "animation_error".into(), from: Some(id), data: Json::String(text) });
        }
    }

    fn attach(&self, world: &mut World) {
        if self.templates.is_empty() {
            return;
        }
        for o in world.scene.objects.iter_mut() {
            let design = o.components.iter().find_map(|c| match c {
                Component::CadModel(m) if m.keep_joints => Some(m.design.clone()),
                _ => None,
            });
            let Some(design) = design else { continue };
            if o.component(crate::joint::JOINTS_KIND).is_some() {
                continue;
            }
            if let Some(j) = self.templates.get(&design) {
                let _ = j.write(o);
            }
        }
    }

    fn show(&mut self, world: &mut World, now: f64, events: bool) {
        for id in animated(world) {
            if let Err(e) = animate_object(world, id, now, events) {
                self.note(world, id, &e);
            }
        }
    }
}

impl System for AnimationSystem {
    fn name(&self) -> &str {
        "animation"
    }

    fn start(&mut self, world: &mut World) -> Result<(), GameError> {
        self.attach(world);
        let now = world.time;
        self.show(world, now, false);
        Ok(())
    }

    fn step(&mut self, world: &mut World, dt: f64) -> Result<(), GameError> {
        self.attach(world);
        step_joints(world, dt);
        // The pose at the end of this step: after step n the world shows the clip at n·dt.
        let now = world.time + dt;
        self.show(world, now, true);
        Ok(())
    }
}
