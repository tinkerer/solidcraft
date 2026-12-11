//! Contracts and result types for the commands in `cmd/play.rs`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::types::IdOrName;

/// How a moving part's shape is made for contact.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PlayShapes {
    /// Convex pieces that follow the part's hollows, so a peg drops into a cup.
    #[default]
    Pieces,
    /// The part's convex hull: faster to start, and fills every hollow.
    Hull,
}

/// Contact coefficients of a named physical material for one Play run.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlayContactMaterial {
    #[schemars(range(min = 0.0, max = 10.0))]
    pub friction: f64,
    #[schemars(range(min = 0.0, max = 1.0))]
    pub restitution: f64,
}

/// Start playing the assembly: its parts become rigid bodies that fall under gravity, collide,
/// rest and slide on each other with friction, held together by its joints. Nothing in the design
/// changes; `play.stop` shows it as it was.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct StartParams {
    /// Open directly in Game View when play starts.
    #[serde(default)]
    pub game: bool,
    /// Gravity, mm/s². Default: [0, 0, −9806.65], standard gravity along −Z.
    #[serde(default)]
    pub gravity: Option<[f64; 3]>,
    /// Friction coefficient of every surface, 0 to 10. Default: 0.6.
    #[serde(default)]
    pub friction: Option<f64>,
    /// How much of the closing speed a contact gives back, 0 (none) to 1 (all). Default: 0.05.
    #[serde(default)]
    pub restitution: Option<f64>,
    /// Coefficients by assigned material name. Other surfaces use the run's friction and restitution.
    #[serde(default)]
    pub contact_materials: std::collections::BTreeMap<String, PlayContactMaterial>,
    /// The fixed time step, s (0.0001 to 0.05). Default: from gravity and the size of the parts,
    /// between 1/960 and 1/120 s.
    #[serde(default)]
    pub step: Option<f64>,
    /// How moving parts' shapes are made for contact: "pieces" (default) or "hull". Parts that do
    /// not move collide with their own triangles.
    #[serde(default)]
    pub shapes: Option<PlayShapes>,
    /// The joints held by motors from the start, at the values they have: "studies" (default: the
    /// joints the design's motion studies key), "none", or a list of joint ids or names. Every
    /// other joint moves freely; `play.drive` powers or frees a joint later.
    #[serde(default)]
    pub powered: Option<PoweredParam>,
    /// A flat floor square to gravity under the lowest point of the design. Default: true when no
    /// grounded part has a solid body to land on, false otherwise.
    #[serde(default)]
    pub floor: Option<bool>,
}

/// "studies", "none", or the joints by id or name.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum PoweredParam {
    Named(PoweredSet),
    Joints(Vec<IdOrName>),
}

/// A set of joints by what they are.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PoweredSet {
    /// The joints the design's motion studies key.
    Studies,
    /// No joint.
    None,
}

/// Do a part of what makes `play.start` slow, and keep it for that start.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct PrepareParams {
    /// Open directly in Game View when play starts.
    #[serde(default)]
    pub game: bool,
    /// As `play.start`.
    #[serde(default)]
    pub gravity: Option<[f64; 3]>,
    /// As `play.start`.
    #[serde(default)]
    pub friction: Option<f64>,
    /// As `play.start`.
    #[serde(default)]
    pub restitution: Option<f64>,
    /// Coefficients by assigned material name. Other surfaces use the run's friction and restitution.
    #[serde(default)]
    pub contact_materials: std::collections::BTreeMap<String, PlayContactMaterial>,
    /// As `play.start`.
    #[serde(default)]
    pub step: Option<f64>,
    /// As `play.start`.
    #[serde(default)]
    pub shapes: Option<PlayShapes>,
    /// As `play.start`.
    #[serde(default)]
    pub powered: Option<PoweredParam>,
    /// As `play.start`.
    #[serde(default)]
    pub floor: Option<bool>,
    /// How much to do in this call, in triangles meshed or made into shapes (1 to 100000000; a
    /// body measured for its mass counts as 4000). Default: 60000.
    #[serde(default)]
    pub work: Option<usize>,
}

/// What `play.prepare` returns.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PlayPrepared {
    /// Whether `play.start` with the same parameters now starts at once.
    pub ready: bool,
    /// Current operation and the number of items completed in that operation.
    pub phase: &'static str,
    pub completed: usize,
    pub count: usize,
    /// How far it is, as `done` of `total` (1000): each body measured for its mass, then
    /// meshed, then made into a collision shape. Only ever goes up; `total` when ready.
    pub done: usize,
    pub total: usize,
    /// Always true: the app does not echo it.
    pub continuous: bool,
}

/// A rigid group being played: the occurrences that move as one body.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PlayGroup {
    /// The group's number, as `assembly.mass_properties` lists it.
    pub group: usize,
    pub occurrences: Vec<u64>,
    pub mass_kg: f64,
}

/// A joint being played.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PlayJoint {
    pub joint: u64,
    pub name: String,
    /// revolute, slider, cylindrical, planar, ball or rigid.
    pub kind: String,
    /// Its values now: degrees for angles, mm for distances.
    pub values: Vec<f64>,
    /// What each value is: "deg" or "mm".
    pub units: Vec<String>,
    /// What drives each value: "free", "hold", "rate" or "link" (a motion link's follower).
    pub motors: Vec<String>,
    /// Each value's limits (degrees or mm), where it has both.
    pub limits: Vec<Option<[f64; 2]>>,
}

/// What `play.start` returns.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PlayStarted {
    pub playing: bool,
    /// The rigid groups that move. Grounded parts and parts fixed to them are the ground.
    pub groups: Vec<PlayGroup>,
    pub joints: Vec<PlayJoint>,
    /// Pairs of parts that start deep in each other and so never touch during play: each side is
    /// the name of the first occurrence of its group, or "ground".
    pub ignored_pairs: Vec<[String; 2]>,
    /// Whether a floor was added under the design.
    pub floor: bool,
    /// The fixed time step, s.
    pub step_s: f64,
    /// Whether `play.prepare` had done the slow part for this design and these parameters, so
    /// this call only put the world together.
    pub prepared: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// Move play on in time and show the parts where they are then.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct StepParams {
    /// Time to play, s (0 to 1; in whole steps, at most 32 in a call, the rest of the time waits
    /// for the next call). Default: one step.
    #[serde(default)]
    pub seconds: Option<f64>,
    /// Play exactly this many steps instead (1 to 10000).
    #[serde(default)]
    pub steps: Option<u32>,
}

/// What `play.step` returns.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PlayStepped {
    /// Play's own time, s.
    pub time: f64,
    /// The steps this call took.
    pub steps: usize,
    /// Whether any part is still moving (none: every part has come to rest).
    pub moving: bool,
    /// Always true: a frame of a run, which the app does not echo.
    pub continuous: bool,
}

/// Drive a joint value during play: hold it at a value, move it at a rate, or let it go.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct DriveParams {
    /// The joint, by id or name.
    pub joint: IdOrName,
    /// Which of the joint's values. Default: 0.
    #[serde(default)]
    pub index: Option<usize>,
    /// Take the value there and hold it: degrees for an angle, mm for a distance.
    #[serde(default)]
    pub value: Option<f64>,
    /// Keep it moving at this rate: degrees per second or mm per second. A joint's limits still stop it.
    #[serde(default)]
    pub rate: Option<f64>,
    /// true: hold it where it is now.
    #[serde(default)]
    pub hold: Option<bool>,
    /// true: no motor, it moves as the forces on its parts take it.
    #[serde(default)]
    pub free: Option<bool>,
    /// The fastest a held value moves to its target: degrees per second or mm per second.
    /// Default: 45 degrees per second, or a quarter of the design's size per second.
    #[serde(default)]
    pub max_rate: Option<f64>,
    /// The most the motor applies: N·m on an angle, N on a distance. Default: enough to carry
    /// twenty times the weight of everything that moves.
    #[serde(default)]
    pub effort: Option<f64>,
}

/// What `play.drive` returns.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PlayDriven {
    pub joint: u64,
    pub index: usize,
    /// "free", "hold" or "rate".
    pub motor: String,
    /// The value now: degrees or mm.
    pub value: f64,
    /// Always true: the app does not echo it.
    pub continuous: bool,
}

/// Take hold of a part during play, to drag it by a spring (`play.drag`).
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct GrabParams {
    /// The occurrence to hold, by id or name (a component's name: its first occurrence).
    pub occurrence: IdOrName,
    /// The point of it to hold, world mm, where the part is shown now.
    pub point: [f64; 3],
    /// The most the spring pulls with, N. Default: fifty times the part's weight.
    #[serde(default)]
    pub strength: Option<f64>,
}

/// Pull the held point towards a world point.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct DragParams {
    /// Where to pull it, world mm.
    pub to: [f64; 3],
}

/// What `play.grab`, `play.drag` and `play.release` return.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PlayHeld {
    /// Whether a part is held now.
    pub held: bool,
    /// Where the held point is now, world mm.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub point: Option<[f64; 3]>,
    /// Always true: the app does not echo it.
    pub continuous: bool,
}

/// Send a point of a part to a world point by its powered joints: the joints' targets are solved
/// together (as `joint.reach` solves them) and their motors take them there.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ReachParams {
    /// The occurrence that reaches, by id or name.
    pub occurrence: IdOrName,
    /// The point of it that goes to `to`, world mm, where the part is shown now. Left out: the
    /// point the last `play.reach` of this occurrence gave, wherever the part has taken it since.
    #[serde(default)]
    pub point: Option<[f64; 3]>,
    /// Where the point goes, world mm.
    pub to: [f64; 3],
}

/// A joint's target after `play.reach`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct ReachTarget {
    pub joint: u64,
    /// Degrees and mm.
    pub values: Vec<f64>,
}

/// What `play.reach` returns.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PlayReached {
    /// Whether the joints can take the point all the way there.
    pub reached: bool,
    /// The powered joints' new targets.
    pub targets: Vec<ReachTarget>,
    /// Always true: the app does not echo it.
    pub continuous: bool,
}

/// Where a rigid group is: its frame, world mm.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PlayPose {
    pub group: usize,
    pub origin: [f64; 3],
    pub x: [f64; 3],
    pub y: [f64; 3],
    pub z: [f64; 3],
}

/// Presentation settings for the current Play session.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct ViewParams {
    pub game: Option<bool>,
    pub contact_map: Option<bool>,
    /// Maximum screen-space triangle error in Game View, pixels (0.75 to 8).
    pub lod_px: Option<f32>,
}

#[derive(Clone, Copy, Debug, Serialize, JsonSchema)]
pub struct PlayView {
    pub game: bool,
    pub contact_map: bool,
    pub lod_px: f32,
}

impl Default for PlayView {
    fn default() -> Self {
        Self { game: false, contact_map: false, lod_px: 2.0 }
    }
}

/// Include the surface contact history with the usual state.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct StateParams {
    /// Omit body poses and touching pairs when polling joint controls.
    #[serde(default)]
    pub compact: bool,
    #[serde(default)]
    pub contacts: bool,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct SurfaceLoad {
    pub occurrence: u64,
    pub body: String,
    /// Location of the peak in the body's mesh coordinates and in its current world pose.
    pub local_mm: [f64; 3],
    pub world_mm: [f64; 3],
    pub current_n: f64,
    pub peak_n: f64,
    pub peak_time: f64,
    /// Nominal normal pressure over a 100 mm² sampling footprint.
    pub peak_mpa: f64,
}

/// What `play.state` returns.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PlayState {
    pub playing: bool,
    /// Play's own time, s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<f64>,
    /// Whether any part is still moving.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moving: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<PlayPose>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub joints: Vec<PlayJoint>,
    /// Pairs of parts pressing on each other now, named as `ignored_pairs` names them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub touching: Vec<[String; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contacts: Option<Vec<SurfaceLoad>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contacts_truncated: Option<bool>,
}

/// What `play.stop` returns.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PlayStopped {
    pub playing: bool,
    /// How long play ran, in its own time, s.
    pub time: f64,
}

#[cfg(test)]
#[path = "play_tests.rs"]
mod tests;
