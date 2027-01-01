//! The Game View's toolbar: play, pause, resume, single-step, stop, the time scale and the frame
//! statistics. The session runs the game; the toolbar shows its [`PlayStatus`] and returns
//! [`PlayAction`]s.
use egui::{Ui, vec2};
use serde::{Deserialize, Serialize};

use crate::intent::EditorIntent;
use crate::style::tokens;
use crate::text::{fill, t};

/// The slowest and fastest time scales.
pub const MIN_TIME_SCALE: f64 = 0.0;
pub const MAX_TIME_SCALE: f64 = 16.0;
/// The time scales offered as one-click choices.
pub const TIME_SCALE_PRESETS: [f64; 5] = [0.1, 0.25, 0.5, 1.0, 2.0];
/// The most steps one Step request may ask for.
pub const MAX_STEPS: u32 = 600;

/// Whether the game runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PlayState {
    /// Editing: the scene is as saved.
    #[default]
    Stopped,
    Playing,
    Paused,
}

/// One frame's numbers, as the session measures them.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct FrameStats {
    pub fps: f32,
    /// Milliseconds for the whole frame, the simulation steps and the drawing.
    pub frame_ms: f32,
    pub step_ms: f32,
    pub render_ms: f32,
    pub objects: u32,
    pub bodies: u32,
    pub draw_calls: u32,
    pub triangles: u64,
}

/// What the Game View shows about the running game.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlayStatus {
    pub state: PlayState,
    pub time_scale: f64,
    /// Seconds of game time since Play.
    pub game_time: f64,
    /// Fixed steps since Play.
    pub step: u64,
    pub stats: FrameStats,
}

impl Default for PlayStatus {
    fn default() -> Self {
        PlayStatus { state: PlayState::Stopped, time_scale: 1.0, game_time: 0.0, step: 0, stats: FrameStats::default() }
    }
}

/// A request to the running game.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum PlayAction {
    /// Start from the edited scene.
    Play,
    Pause,
    Resume,
    /// Stop and put the scene back as it was before Play.
    Stop,
    /// While paused: run this many fixed steps, then pause again.
    Step {
        steps: u32,
    },
    SetTimeScale {
        scale: f64,
    },
}

/// What the toolbar keeps between frames.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GameViewToolbarState {
    pub show_stats: bool,
    /// How many steps Step runs.
    pub step_count: u32,
}

impl Default for GameViewToolbarState {
    fn default() -> Self {
        GameViewToolbarState { show_stats: true, step_count: 1 }
    }
}

/// The toolbar for the Game View.
pub struct GameViewToolbar<'a> {
    status: &'a PlayStatus,
}

impl<'a> GameViewToolbar<'a> {
    pub fn new(status: &'a PlayStatus) -> Self {
        GameViewToolbar { status }
    }

    pub fn show(self, ui: &mut Ui, state: &mut GameViewToolbarState) -> Vec<EditorIntent> {
        let mut out = Vec::new();
        let tk = tokens();
        let s = self.status;
        let mut act = |a: PlayAction| out.push(EditorIntent::Play { action: a });
        ui.horizontal_wrapped(|ui| {
            let button = |ui: &mut Ui, label: &str, handle: &str, enabled: bool, on: bool| {
                let r = ui.add_enabled(enabled, egui::Button::selectable(on, label));
                solidcraft_ui_registry::publish_target(&format!("game_editor.game_view.{handle}"), r.rect);
                r.clicked()
            };
            match s.state {
                PlayState::Stopped => {
                    if button(ui, t("game_editor.game_view.play"), "play", true, false) {
                        act(PlayAction::Play);
                    }
                }
                PlayState::Playing => {
                    if button(ui, t("game_editor.game_view.pause"), "pause", true, true) {
                        act(PlayAction::Pause);
                    }
                }
                PlayState::Paused => {
                    if button(ui, t("game_editor.game_view.resume"), "resume", true, false) {
                        act(PlayAction::Resume);
                    }
                }
            }
            let paused = s.state == PlayState::Paused;
            if button(ui, t("game_editor.game_view.step"), "step", paused, false) {
                act(PlayAction::Step { steps: state.step_count.clamp(1, MAX_STEPS) });
            }
            let r = ui.add_enabled(
                paused,
                egui::DragValue::new(&mut state.step_count).range(1..=MAX_STEPS).clamp_existing_to_range(false).speed(0.2).prefix("× "),
            );
            solidcraft_ui_registry::publish_target("game_editor.game_view.step_count", r.rect);
            if button(ui, t("game_editor.game_view.stop"), "stop", s.state != PlayState::Stopped, false) {
                act(PlayAction::Stop);
            }
            ui.separator();
            ui.label(t("game_editor.game_view.time_scale"));
            let mut scale = if s.time_scale.is_finite() { s.time_scale } else { 1.0 };
            let r = ui.add_sized(
                vec2(tk.control_height * 2.4, tk.control_height),
                egui::DragValue::new(&mut scale)
                    .speed(0.01)
                    .range(MIN_TIME_SCALE..=MAX_TIME_SCALE)
                    .clamp_existing_to_range(false)
                    .max_decimals(3)
                    .suffix("×"),
            );
            solidcraft_ui_registry::publish_target("game_editor.game_view.time_scale", r.rect);
            if r.changed() {
                act(PlayAction::SetTimeScale { scale: scale.clamp(MIN_TIME_SCALE, MAX_TIME_SCALE) });
            }
            for preset in TIME_SCALE_PRESETS {
                let r = ui.selectable_label((s.time_scale - preset).abs() < 1e-9, format!("{preset}×"));
                solidcraft_ui_registry::publish_target(&format!("game_editor.game_view.preset.{preset}"), r.rect);
                if r.clicked() {
                    act(PlayAction::SetTimeScale { scale: preset });
                }
            }
            ui.separator();
            let r = ui.checkbox(&mut state.show_stats, t("game_editor.game_view.stats"));
            solidcraft_ui_registry::publish_target("game_editor.game_view.show_stats", r.rect);
        });
        if state.show_stats {
            let st = &s.stats;
            let line = fill(
                t("game_editor.game_view.stats_line"),
                &[
                    ("fps", &format!("{:.0}", finite32(st.fps))),
                    ("frame", &format!("{:.1}", finite32(st.frame_ms))),
                    ("step", &format!("{:.1}", finite32(st.step_ms))),
                    ("render", &format!("{:.1}", finite32(st.render_ms))),
                    ("objects", &st.objects.to_string()),
                    ("bodies", &st.bodies.to_string()),
                    ("draws", &st.draw_calls.to_string()),
                    ("triangles", &st.triangles.to_string()),
                ],
            );
            ui.label(egui::RichText::new(line).color(tk.text_dim).monospace());
            let time = fill(
                t("game_editor.game_view.time_line"),
                &[("time", &format!("{:.2}", if s.game_time.is_finite() { s.game_time } else { 0.0 })), ("step", &s.step.to_string())],
            );
            ui.label(egui::RichText::new(time).color(tk.text_dim).monospace());
        }
        out
    }
}

fn finite32(v: f32) -> f32 {
    if v.is_finite() { v } else { 0.0 }
}
