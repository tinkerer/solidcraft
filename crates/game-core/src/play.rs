//! How the standalone player presents a game: its play modes, each scene's named camera views
//! (bookmarks), whether the player's free camera is allowed, and a scene's timeline (length,
//! looping, how to seek, markers and captions).
//!
//! All of it is optional and defaults to "nothing declared": a game with none of it plays every
//! scene as a mode, allows the free camera and shows no scrub bar.
//!
//! ```json
//! "modes": [{"scene": "showroom", "title": "Showroom"}, {"scene": "range", "title": "Firing range"}],
//! "scenes": [{"name": "showroom", "settings": {"view": {
//!     "bookmarks": [{"name": "front", "title": "Front", "eye": [8, 0, 2], "target": [0, 0, 1]}],
//!     "timeline": {"duration": 12, "looping": true, "seek": "pure",
//!                  "markers": [{"time": 4, "label": "Turret", "caption": "The turret turns"}]}
//! }}}]
//! ```
use serde::{Deserialize, Serialize};

use crate::{GameError, Vec3};

/// The most modes a game may list.
pub const MAX_MODES: usize = 64;
/// The most camera bookmarks a scene may declare.
pub const MAX_BOOKMARKS: usize = 64;
/// The most timeline markers a scene may declare.
pub const MAX_MARKERS: usize = 1024;
/// The longest timeline, in seconds.
pub const MAX_TIMELINE: f64 = 1_000_000.0;
/// The longest title, label or caption, in characters.
pub const MAX_LABEL: usize = 400;

/// One way to play the game: a scene and how the player names it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct PlayMode {
    /// The scene it plays.
    pub scene: String,
    /// What the mode menu shows (empty: the scene's name).
    pub title: String,
    pub description: String,
}

impl PlayMode {
    /// The title to show.
    pub fn display_title(&self) -> &str {
        if self.title.is_empty() { &self.scene } else { &self.title }
    }
}

/// How the player may show a scene.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SceneView {
    /// Whether the player offers its free camera (orbit, pan, zoom, fly, presets, focus). False
    /// locks the view to the scene's cameras and bookmarks.
    pub free_camera: bool,
    /// Named views the player shows as buttons.
    pub bookmarks: Vec<CameraBookmark>,
    /// A bookmark the view starts at (empty: the scene's highest-priority camera).
    pub start_view: String,
    /// The scene's timeline, when it is time-driven.
    pub timeline: Option<TimelineSpec>,
}

impl Default for SceneView {
    fn default() -> Self {
        SceneView { free_camera: true, bookmarks: Vec::new(), start_view: String::new(), timeline: None }
    }
}

/// A named view: where the camera is and what it looks at.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CameraBookmark {
    /// Stable name (`front`), for `?view=` and scripts.
    pub name: String,
    /// What the button shows (empty: the name).
    pub title: String,
    /// The camera's position in the scene, metres.
    pub eye: Vec3,
    /// The point it looks at.
    pub target: Vec3,
    /// Vertical field of view in degrees (0: the player's default).
    pub fov_deg: f64,
}

impl CameraBookmark {
    pub fn display_title(&self) -> &str {
        if self.title.is_empty() { &self.name } else { &self.title }
    }
}

/// How the player seeks a scene's timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SeekMode {
    /// The scene is started again and stepped to the time (always right, slower for long jumps).
    #[default]
    Replay,
    /// Every behaviour computes its pose from the game time alone, so one step at the time is the
    /// whole answer.
    Pure,
}

/// A scene that plays along a timeline: a length, markers and captions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct TimelineSpec {
    /// Seconds.
    pub duration: f64,
    /// Start again at the end (otherwise the player pauses there).
    pub looping: bool,
    pub seek: SeekMode,
    /// In time order (the player sorts them).
    pub markers: Vec<TimelineMarker>,
}

/// A point on the timeline: a tick with a label, and optionally a caption the HUD shows from
/// this time until the next captioned marker (or `until`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct TimelineMarker {
    /// Seconds.
    pub time: f64,
    /// Stable name, sent as the data of the `timeline.marker` message when play passes it.
    pub name: String,
    /// What the tick's tooltip and the marker list show.
    pub label: String,
    /// Text for the HUD's caption line.
    pub caption: String,
    /// When the caption ends (0: at the next captioned marker).
    pub until: f64,
}

fn too_long(what: &str, s: &str) -> Result<(), GameError> {
    if s.chars().count() > MAX_LABEL {
        return Err(GameError::Invalid(format!("{what} is longer than {MAX_LABEL} characters")));
    }
    Ok(())
}

fn finite3(v: &Vec3, field: &'static str) -> Result<(), GameError> {
    if v.iter().all(|x| x.is_finite()) { Ok(()) } else { Err(GameError::NotFinite { field }) }
}

impl SceneView {
    pub fn is_default(&self) -> bool {
        *self == SceneView::default()
    }

    /// Sizes within bounds, finite numbers, text within length.
    pub fn validate(&self) -> Result<(), GameError> {
        if self.bookmarks.len() > MAX_BOOKMARKS {
            return Err(GameError::Invalid(format!("more than {MAX_BOOKMARKS} camera bookmarks")));
        }
        for b in &self.bookmarks {
            too_long("a bookmark name", &b.name)?;
            too_long("a bookmark title", &b.title)?;
            finite3(&b.eye, "bookmark eye")?;
            finite3(&b.target, "bookmark target")?;
            if !b.fov_deg.is_finite() {
                return Err(GameError::NotFinite { field: "bookmark fov_deg" });
            }
        }
        too_long("start_view", &self.start_view)?;
        if let Some(t) = &self.timeline {
            t.validate()?;
        }
        Ok(())
    }

    pub fn bookmark(&self, name: &str) -> Option<&CameraBookmark> {
        self.bookmarks.iter().find(|b| b.name == name)
    }
}

impl TimelineSpec {
    pub fn validate(&self) -> Result<(), GameError> {
        if !self.duration.is_finite() || self.duration < 0.0 || self.duration > MAX_TIMELINE {
            return Err(GameError::Invalid(format!("a timeline lasts 0 to {MAX_TIMELINE} seconds")));
        }
        if self.markers.len() > MAX_MARKERS {
            return Err(GameError::Invalid(format!("more than {MAX_MARKERS} timeline markers")));
        }
        for m in &self.markers {
            if !m.time.is_finite() || !m.until.is_finite() {
                return Err(GameError::NotFinite { field: "marker time" });
            }
            too_long("a marker name", &m.name)?;
            too_long("a marker label", &m.label)?;
            too_long("a marker caption", &m.caption)?;
        }
        Ok(())
    }

    /// The markers in time order.
    pub fn sorted_markers(&self) -> Vec<TimelineMarker> {
        let mut m = self.markers.clone();
        m.sort_by(|a, b| a.time.total_cmp(&b.time));
        m
    }

    /// The caption showing at time `t`: the last captioned marker at or before `t`, until its
    /// `until` (when set) or the next captioned marker.
    pub fn caption_at(&self, t: f64) -> Option<&str> {
        let mut best: Option<&TimelineMarker> = None;
        for m in self.markers.iter().filter(|m| !m.caption.is_empty() && m.time <= t + 1e-9) {
            if best.is_none_or(|b| m.time >= b.time) {
                best = Some(m);
            }
        }
        let m = best?;
        if m.until > m.time && t > m.until { None } else { Some(m.caption.as_str()) }
    }
}

/// Checks a game's modes: within bounds and naming scenes that exist.
pub(crate) fn validate_modes(modes: &[PlayMode], has_scene: impl Fn(&str) -> bool) -> Result<(), GameError> {
    if modes.len() > MAX_MODES {
        return Err(GameError::Invalid(format!("more than {MAX_MODES} modes")));
    }
    for m in modes {
        too_long("a mode title", &m.title)?;
        too_long("a mode description", &m.description)?;
        if !has_scene(&m.scene) {
            return Err(GameError::NoScene(m.scene.clone()));
        }
    }
    Ok(())
}
