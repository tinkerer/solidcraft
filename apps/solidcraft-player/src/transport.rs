//! Animation transport: play, pause, step, speed, loop, and seeking along a scene's timeline.
//!
//! A scene declares its timeline in `settings.view.timeline` ([`game_core::TimelineSpec`]). How
//! a seek is done depends on its `seek` mode:
//!
//! - `pure`: every behaviour computes its pose from the game time alone, so the player sets the
//!   clock one step before the time and takes that one step. Exact, and instant.
//! - `replay` (the default): the scene is started again and stepped to the time. Always right;
//!   a long jump takes several frames, shown as progress ([`Transport::seeking`]).
//!
//! Markers are ticks on the bar; captioned markers drive the HUD's caption line from the
//! timeline's time, so it follows scrubbing. When play passes a marker the player sends the
//! [`MARKER_MESSAGE`] message; a game adds a marker at the current time by sending
//! [`MARK_MESSAGE`] with a label.
use game_core::{GameEvent, SeekMode, TimelineMarker, TimelineSpec};
use serde::Serialize;
use serde_json::{Value, json};

/// Sent when play passes a declared marker: `{"name", "label", "time"}`.
pub const MARKER_MESSAGE: &str = "timeline.marker";
/// A game adds a marker at the current time with this message (data: the label, or `{"label"}`).
pub const MARK_MESSAGE: &str = "timeline.mark";
/// The slowest and fastest speeds the transport offers.
pub const MIN_SPEED: f64 = 0.1;
pub const MAX_SPEED: f64 = 8.0;
/// The speeds the speed button steps through.
pub const SPEEDS: [f64; 9] = [0.1, 0.25, 0.5, 1.0, 1.5, 2.0, 3.0, 4.0, 8.0];
/// The most markers a game may add while it plays.
pub const MAX_RUNTIME_MARKERS: usize = 256;
/// Replay steps taken per frame while seeking.
pub const SEEK_STEPS_PER_FRAME: u64 = 900;

/// A replay seek under way: the world was started again and is being stepped to `target`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct SeekJob {
    pub target: f64,
    pub done: u64,
    pub total: u64,
    /// Pause when it arrives (a scrub keeps the clock paused).
    pub pause_after: bool,
}

impl SeekJob {
    pub fn progress(&self) -> f64 {
        if self.total == 0 { 1.0 } else { (self.done as f64 / self.total as f64).clamp(0.0, 1.0) }
    }
}

/// A marker for the bar: a declared one or one the game added while playing.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BarMarker {
    pub time: f64,
    pub label: String,
    pub name: String,
    /// Added by the game while playing (not declared).
    pub runtime: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Transport {
    /// The scene's declared timeline.
    pub spec: Option<TimelineSpec>,
    declared: Vec<TimelineMarker>,
    pub runtime_markers: Vec<BarMarker>,
    /// Loop at the end (starts as the spec says; the person can flip it).
    pub looping: bool,
    pub seeking: Option<SeekJob>,
    /// Game time when markers were last checked.
    last_time: f64,
}

impl Transport {
    pub fn new(spec: Option<TimelineSpec>) -> Transport {
        let declared = spec.as_ref().map(TimelineSpec::sorted_markers).unwrap_or_default();
        let looping = spec.as_ref().is_some_and(|s| s.looping);
        Transport { spec, declared, runtime_markers: Vec::new(), looping, seeking: None, last_time: 0.0 }
    }

    /// The timeline's length, when the scene has one.
    pub fn duration(&self) -> Option<f64> {
        self.spec.as_ref().map(|s| s.duration).filter(|d| *d > 0.0)
    }

    pub fn seek_mode(&self) -> SeekMode {
        self.spec.as_ref().map_or(SeekMode::Replay, |s| s.seek)
    }

    /// `t` within the timeline.
    pub fn clamp(&self, t: f64) -> f64 {
        let t = if t.is_finite() { t.max(0.0) } else { 0.0 };
        match self.duration() {
            Some(d) => t.min(d),
            None => t.min(game_core::play::MAX_TIMELINE),
        }
    }

    /// Every marker on the bar, in time order.
    pub fn markers(&self) -> Vec<BarMarker> {
        let mut out: Vec<BarMarker> = self
            .declared
            .iter()
            .map(|m| BarMarker {
                time: m.time,
                label: if m.label.is_empty() { m.name.clone() } else { m.label.clone() },
                name: m.name.clone(),
                runtime: false,
            })
            .chain(self.runtime_markers.iter().cloned())
            .collect();
        out.sort_by(|a, b| a.time.total_cmp(&b.time));
        out
    }

    /// The caption the HUD shows at `t`.
    pub fn caption(&self, t: f64) -> Option<String> {
        self.spec.as_ref().and_then(|s| s.caption_at(t)).map(str::to_owned)
    }

    /// The marker at or before `t` (for "previous marker") and the first after it.
    pub fn neighbours(&self, t: f64) -> (Option<f64>, Option<f64>) {
        let m = self.markers();
        let prev = m.iter().rev().find(|m| m.time < t - 1e-6).map(|m| m.time);
        let next = m.iter().find(|m| m.time > t + 1e-6).map(|m| m.time);
        (prev, next)
    }

    /// Reads the step's events for [`MARK_MESSAGE`], and returns the declared markers play
    /// passed since the last call (from `now`), as messages to send.
    pub fn after_play(&mut self, events: &[GameEvent], now: f64) -> Vec<(String, Value)> {
        for e in events {
            if let GameEvent::Message { name, data, .. } = e
                && name == MARK_MESSAGE
                && self.runtime_markers.len() < MAX_RUNTIME_MARKERS
            {
                let label = match data {
                    Value::String(s) => s.clone(),
                    Value::Object(m) => m.get("label").and_then(Value::as_str).unwrap_or_default().to_owned(),
                    _ => String::new(),
                };
                let label: String = label.chars().filter(|c| !c.is_control()).take(game_core::play::MAX_LABEL).collect();
                self.runtime_markers.push(BarMarker { time: now, label, name: String::new(), runtime: true });
            }
        }
        let mut out = Vec::new();
        if now > self.last_time {
            for m in self.declared.iter().filter(|m| m.time > self.last_time && m.time <= now + 1e-9).take(64) {
                out.push((MARKER_MESSAGE.to_owned(), json!({"name": m.name, "label": m.label, "time": m.time})));
            }
        }
        self.last_time = now;
        out
    }

    /// After a seek or restart: markers are checked from `now` on.
    pub fn jumped(&mut self, now: f64) {
        self.last_time = now;
    }

    /// The next speed up or down the [`SPEEDS`] list from `speed`.
    pub fn step_speed(speed: f64, up: bool) -> f64 {
        if up {
            SPEEDS.iter().copied().find(|s| *s > speed + 1e-9).unwrap_or(MAX_SPEED)
        } else {
            SPEEDS.iter().rev().copied().find(|s| *s < speed - 1e-9).unwrap_or(MIN_SPEED)
        }
    }
}
