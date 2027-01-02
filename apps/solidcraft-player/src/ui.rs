//! What the player's overlay shows ([`UiModel`]), what its buttons do ([`UiAction`]), and every
//! English string it uses ([`text`]). Hosts draw the model their own way: the web page as HTML
//! over the canvas, the native window in its title and on stdout.
//!
//! The player has no translation catalogue of its own (it does not link `ui-text`), so the
//! strings live in one table here, ready to move to `assets/locales/pending/` when it gets one.
use game_core::{ControlKind, ControlTone, ObjectId};
use serde::Serialize;

use crate::camera::Preset;

/// Every string the overlay shows, in one place.
pub mod text {
    pub const MODES: &str = "Modes";
    pub const MODE_KEYS: &str = "1–9 switch modes";
    pub const CAMERA: &str = "Camera";
    pub const FREE_CAMERA: &str = "Free camera";
    pub const FREE_CAMERA_LOCKED: &str = "This game fixes the camera";
    pub const NEXT_CAMERA: &str = "Next camera (C)";
    pub const FOCUS: &str = "Focus (F)";
    pub const FRAME_ALL: &str = "Frame all (H)";
    pub const FOLLOW: &str = "Follow (G)";
    pub const STOP_FOLLOWING: &str = "Stop following (G)";
    pub const VIEWS: &str = "Views";
    pub const PRESET_FRONT: &str = "Front";
    pub const PRESET_SIDE: &str = "Side";
    pub const PRESET_TOP: &str = "Top";
    pub const PRESET_ISO: &str = "Iso";
    pub const PLAY: &str = "Play (Space)";
    pub const PAUSE: &str = "Pause (Space)";
    pub const STEP: &str = "Step forward (.)";
    pub const STEP_BACK: &str = "Step back (,)";
    pub const SPEED: &str = "Speed ([ ])";
    pub const LOOP: &str = "Loop (L)";
    pub const TIMELINE: &str = "Timeline";
    pub const SEEKING: &str = "Seeking…";
    pub const INFO: &str = "Info";
    pub const CLOSE: &str = "Close (Esc)";
    pub const CONTROLS: &str = "Controls";
    pub const NOTHING_SELECTED: &str = "Click an object to see it and use it.";
    pub const TOOLBAR: &str = "Toolbar (U)";
    pub const SHOW_TOOLBAR: &str = "Show the toolbar (U)";
    pub const HIDE_TOOLBAR: &str = "Hide the toolbar (U)";
    pub const ON: &str = "On";
    pub const OFF: &str = "Off";
    pub const HELP: &str = "Drag to orbit · right-drag or Shift-drag to pan · wheel or pinch to zoom · WASD QE fly · double-click to focus";
    pub const LOADING: &str = "Loading…";
    pub const NO_CONTROLS: &str = "No controls.";

    /// A preset's button label.
    pub fn preset(p: crate::camera::Preset) -> &'static str {
        match p {
            crate::camera::Preset::Front => PRESET_FRONT,
            crate::camera::Preset::Side => PRESET_SIDE,
            crate::camera::Preset::Top => PRESET_TOP,
            crate::camera::Preset::Iso => PRESET_ISO,
        }
    }
}

/// Something the person asked for through the overlay, a hotspot or a shortcut.
#[derive(Debug, Clone, PartialEq)]
pub enum UiAction {
    Mode(usize),
    FreeCamera,
    GameCamera(ObjectId),
    CycleCamera,
    Preset(Preset),
    Bookmark(String),
    Focus,
    FrameAll,
    Follow,
    TogglePlay,
    Step,
    StepBack,
    SpeedUp,
    SpeedDown,
    Speed(f64),
    Loop,
    /// Seek to a time (seconds).
    Seek(f64),
    ScrubStart,
    ScrubEnd,
    PrevMarker,
    NextMarker,
    Select(Option<ObjectId>),
    /// Use a control with a value (a button's value is 1).
    Use {
        object: ObjectId,
        control: String,
        value: f64,
    },
    /// Start jogging a control one way (`dir` is −1 or 1) until [`UiAction::JogStop`].
    Jog {
        object: ObjectId,
        control: String,
        dir: f64,
    },
    JogStop,
    ToggleToolbar,
}

fn id(s: &str) -> Option<ObjectId> {
    s.parse::<u64>().ok().map(ObjectId)
}

fn number(s: Option<&str>) -> Option<f64> {
    s.and_then(|v| v.trim().parse::<f64>().ok()).filter(|v| v.is_finite())
}

impl UiAction {
    /// The overlay's action names (`data-act` in the web page) with the control's value, if it
    /// has one. Anything malformed is `None`: the page is untrusted input too.
    pub fn parse(act: &str, value: Option<&str>) -> Option<UiAction> {
        if act.len() > 512 {
            return None;
        }
        let mut parts = act.splitn(4, ':');
        let head = parts.next()?;
        let a = parts.next();
        let b = parts.next();
        let c = parts.next();
        Some(match (head, a, b, c) {
            ("mode", Some(i), None, None) => UiAction::Mode(i.parse().ok()?),
            ("cam", Some("free"), None, None) => UiAction::FreeCamera,
            ("cam", Some("cycle"), None, None) => UiAction::CycleCamera,
            ("cam", Some("game"), Some(o), None) => UiAction::GameCamera(id(o)?),
            ("preset", Some(p), None, None) => UiAction::Preset(Preset::parse(p)?),
            ("bm", Some(name), rest, None) => {
                // A bookmark name may itself hold a colon.
                let name = match rest {
                    Some(r) => format!("{name}:{r}"),
                    None => name.to_owned(),
                };
                UiAction::Bookmark(name)
            }
            ("focus", None, None, None) => UiAction::Focus,
            ("home", None, None, None) => UiAction::FrameAll,
            ("follow", None, None, None) => UiAction::Follow,
            ("play", None, None, None) => UiAction::TogglePlay,
            ("step", None, None, None) => UiAction::Step,
            ("back", None, None, None) => UiAction::StepBack,
            ("speed", Some("+"), None, None) => UiAction::SpeedUp,
            ("speed", Some("-"), None, None) => UiAction::SpeedDown,
            ("speed", Some(v), None, None) => UiAction::Speed(v.parse::<f64>().ok().filter(|v| v.is_finite())?),
            ("loop", None, None, None) => UiAction::Loop,
            ("seek", None, None, None) => UiAction::Seek(number(value)?),
            ("scrub-start", None, None, None) => UiAction::ScrubStart,
            ("scrub-end", None, None, None) => UiAction::ScrubEnd,
            ("marker", Some("prev"), None, None) => UiAction::PrevMarker,
            ("marker", Some("next"), None, None) => UiAction::NextMarker,
            ("select", Some("none"), None, None) => UiAction::Select(None),
            ("select", Some(o), None, None) => UiAction::Select(Some(id(o)?)),
            ("use", Some(o), Some(control), None) => {
                UiAction::Use { object: id(o)?, control: control.to_owned(), value: if value.is_some() { number(value)? } else { 1.0 } }
            }
            ("jog", Some(o), Some(control), Some(dir)) => {
                let dir = match dir {
                    "+" | "1" => 1.0,
                    "-" | "-1" => -1.0,
                    _ => return None,
                };
                UiAction::Jog { object: id(o)?, control: control.to_owned(), dir }
            }
            ("jogstop", None, None, None) => UiAction::JogStop,
            ("toolbar", None, None, None) => UiAction::ToggleToolbar,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ModeItem {
    pub scene: String,
    pub title: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CameraItem {
    pub object: u64,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BookmarkItem {
    pub name: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CameraUi {
    /// `free` or `game`.
    pub source: String,
    /// The game camera shown, if one is.
    pub game_camera: Option<u64>,
    pub free_allowed: bool,
    pub cameras: Vec<CameraItem>,
    pub bookmarks: Vec<BookmarkItem>,
    pub following: bool,
    pub fly_speed: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MarkerItem {
    pub time: f64,
    pub label: String,
    pub runtime: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TransportUi {
    pub paused: bool,
    pub speed: f64,
    pub time: f64,
    /// The timeline's length, when the scene has one (the scrub bar shows then).
    pub duration: Option<f64>,
    pub looping: bool,
    /// `pure` or `replay`.
    pub seek: String,
    pub markers: Vec<MarkerItem>,
    /// A replay seek's progress, 0..1.
    pub seeking: Option<f64>,
    pub caption: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ControlUi {
    pub id: String,
    pub label: String,
    pub kind: ControlKind,
    pub value: f64,
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub unit: String,
    pub options: Vec<String>,
    pub tone: ControlTone,
    /// The keys that use it, for the tooltip (`F`, `← →`).
    pub keys: String,
    /// Whether it moves an object directly (a jog on a joint).
    pub drives: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InfoUi {
    pub object: u64,
    pub name: String,
    pub title: String,
    pub description: String,
    pub labels: Vec<String>,
    pub fields: Vec<(String, String)>,
    pub controls: Vec<ControlUi>,
}

/// A control drawn on its object in the view.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HotspotUi {
    pub object: u64,
    pub control: String,
    pub label: String,
    pub kind: ControlKind,
    pub tone: ControlTone,
    pub value: f64,
    /// Where on the view, 0..1 from the top left.
    pub x: f64,
    pub y: f64,
}

/// Everything the overlay shows this frame.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UiModel {
    pub title: String,
    pub modes: Vec<ModeItem>,
    pub mode: usize,
    pub camera: CameraUi,
    pub transport: TransportUi,
    pub info: Option<InfoUi>,
    /// The name of what the pointer is over.
    pub hover: Option<String>,
    pub hotspots: Vec<HotspotUi>,
    /// The toolbar is folded away.
    pub collapsed: bool,
    /// Nobody has touched anything for a while and the game plays: the overlay may fade.
    pub idle: bool,
}

impl UiModel {
    /// A key that changes only when the overlay's layout must be rebuilt (not its values).
    pub fn structure_key(&self) -> String {
        let info = self.info.as_ref().map(|i| {
            let controls: Vec<String> = i.controls.iter().map(|c| format!("{}/{:?}/{}", c.id, c.kind, c.options.len())).collect();
            format!("{}|{}|{}|{}|{}", i.object, i.title, i.fields.len(), i.labels.len(), controls.join(","))
        });
        let cams: Vec<u64> = self.camera.cameras.iter().map(|c| c.object).collect();
        let bms: Vec<&str> = self.camera.bookmarks.iter().map(|b| b.name.as_str()).collect();
        format!(
            "{}#{}#{:?}#{:?}#{}#{:?}#{}#{}#{}",
            self.modes.len(),
            self.mode,
            cams,
            bms,
            self.camera.free_allowed,
            info,
            self.transport.duration.unwrap_or(-1.0),
            self.transport.markers.len(),
            self.collapsed
        )
    }
}
