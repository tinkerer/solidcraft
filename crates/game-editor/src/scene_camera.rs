//! The Scene Editor's camera settings: perspective or orthographic, orbit or fly navigation and
//! their speeds, the grid and snapping, and view presets. The Scene Editor's view moves through
//! the app's one navigation path; these settings tune it. The snapping helpers are what the
//! move, rotate and scale gizmos use.
use egui::{Ui, vec2};
use serde::{Deserialize, Serialize};
use solidcraft_game_core::Vec3;

use crate::intent::EditorIntent;
use crate::style::tokens;
use crate::text::{choice_label, t};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CameraProjection {
    #[default]
    Perspective,
    Orthographic,
}

/// How dragging and keys move the Scene Editor's view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum NavigationMode {
    /// Turn about a pivot (the selection or the view's centre).
    #[default]
    Orbit,
    /// Look around from where the camera is and move with keys.
    Fly,
}

/// Where a view preset looks from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewPreset {
    Top,
    Bottom,
    Front,
    Back,
    Left,
    Right,
    /// A three-quarter view from above.
    Iso,
}

impl ViewPreset {
    pub const ALL: [ViewPreset; 7] =
        [ViewPreset::Top, ViewPreset::Bottom, ViewPreset::Front, ViewPreset::Back, ViewPreset::Left, ViewPreset::Right, ViewPreset::Iso];

    pub fn name(self) -> &'static str {
        match self {
            ViewPreset::Top => "top",
            ViewPreset::Bottom => "bottom",
            ViewPreset::Front => "front",
            ViewPreset::Back => "back",
            ViewPreset::Left => "left",
            ViewPreset::Right => "right",
            ViewPreset::Iso => "iso",
        }
    }

    /// The direction the camera looks along (scene axes, +Z up, front is −Y looking at +Y).
    pub fn look_direction(self) -> Vec3 {
        match self {
            ViewPreset::Top => [0.0, 0.0, -1.0],
            ViewPreset::Bottom => [0.0, 0.0, 1.0],
            ViewPreset::Front => [0.0, 1.0, 0.0],
            ViewPreset::Back => [0.0, -1.0, 0.0],
            ViewPreset::Left => [1.0, 0.0, 0.0],
            ViewPreset::Right => [-1.0, 0.0, 0.0],
            ViewPreset::Iso => [-0.5773502691896258, 0.5773502691896258, -0.5773502691896258],
        }
    }
}

/// Grid snapping for the gizmos.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SnapSettings {
    pub enabled: bool,
    /// Metres.
    pub translate: f64,
    /// Degrees.
    pub rotate_deg: f64,
    /// A scale factor step.
    pub scale: f64,
}

impl Default for SnapSettings {
    fn default() -> Self {
        SnapSettings { enabled: false, translate: 0.25, rotate_deg: 15.0, scale: 0.1 }
    }
}

fn snap(v: f64, step: f64) -> f64 {
    if !v.is_finite() {
        return 0.0;
    }
    if !(step.is_finite() && step > 0.0) {
        return v;
    }
    (v / step).round() * step
}

impl SnapSettings {
    /// A position on the translation grid (unchanged when snapping is off).
    pub fn snap_translation(&self, v: Vec3) -> Vec3 {
        if self.enabled { v.map(|c| snap(c, self.translate)) } else { v }
    }

    /// An angle in degrees on the rotation step.
    pub fn snap_angle_deg(&self, a: f64) -> f64 {
        if self.enabled { snap(a, self.rotate_deg) } else { a }
    }

    /// A scale on the scale step, never zero.
    pub fn snap_scale(&self, v: Vec3) -> Vec3 {
        if !self.enabled {
            return v;
        }
        v.map(|c| {
            let s = snap(c, self.scale);
            if s == 0.0 { if self.scale > 0.0 { self.scale.copysign(c) } else { c } } else { s }
        })
    }
}

/// The Scene Editor's camera and grid settings.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SceneCameraSettings {
    pub projection: CameraProjection,
    /// Vertical field of view in degrees (perspective).
    pub fov_deg: f64,
    /// Half the view's height in metres (orthographic).
    pub ortho_half_height: f64,
    pub navigation: NavigationMode,
    /// Metres per second when flying.
    pub fly_speed: f64,
    /// Degrees per 100 pixels of drag when orbiting.
    pub orbit_speed: f64,
    pub near: f64,
    pub far: f64,
    pub show_grid: bool,
    /// Grid line spacing in metres.
    pub grid_size: f64,
    pub snap: SnapSettings,
}

impl Default for SceneCameraSettings {
    fn default() -> Self {
        SceneCameraSettings {
            projection: CameraProjection::Perspective,
            fov_deg: 60.0,
            ortho_half_height: 5.0,
            navigation: NavigationMode::Orbit,
            fly_speed: 5.0,
            orbit_speed: 30.0,
            near: 0.05,
            far: 5000.0,
            show_grid: true,
            grid_size: 1.0,
            snap: SnapSettings::default(),
        }
    }
}

impl SceneCameraSettings {
    /// Every number within its range (a hostile file, or a drag past the end).
    pub fn sanitized(mut self) -> Self {
        let clamp = |v: f64, lo: f64, hi: f64, d: f64| if v.is_finite() { v.clamp(lo, hi) } else { d };
        self.fov_deg = clamp(self.fov_deg, 5.0, 170.0, 60.0);
        self.ortho_half_height = clamp(self.ortho_half_height, 0.01, 1e6, 5.0);
        self.fly_speed = clamp(self.fly_speed, 0.01, 1e5, 5.0);
        self.orbit_speed = clamp(self.orbit_speed, 1.0, 720.0, 30.0);
        self.near = clamp(self.near, 1e-4, 1e3, 0.05);
        self.far = clamp(self.far, self.near * 2.0, 1e7, 5000.0);
        self.grid_size = clamp(self.grid_size, 0.001, 1e4, 1.0);
        self.snap.translate = clamp(self.snap.translate, 0.0, 1e4, 0.25);
        self.snap.rotate_deg = clamp(self.snap.rotate_deg, 0.0, 180.0, 15.0);
        self.snap.scale = clamp(self.snap.scale, 0.0, 100.0, 0.1);
        self
    }
}

/// The camera settings panel.
pub struct SceneCameraPanel<'a> {
    settings: &'a SceneCameraSettings,
}

impl<'a> SceneCameraPanel<'a> {
    pub fn new(settings: &'a SceneCameraSettings) -> Self {
        SceneCameraPanel { settings }
    }

    pub fn show(self, ui: &mut Ui) -> Vec<EditorIntent> {
        let mut out = Vec::new();
        let tk = tokens();
        let mut s = *self.settings;
        let mut changed = false;
        let label = |ui: &mut Ui, label: &str| {
            ui.add_sized(vec2(tk.form_label_width, tk.control_height), egui::Label::new(label));
        };
        ui.horizontal_wrapped(|ui| {
            label(ui, t("game_editor.camera.projection"));
            for (p, name) in [(CameraProjection::Perspective, "perspective"), (CameraProjection::Orthographic, "orthographic")] {
                let r = ui.selectable_label(s.projection == p, choice_label(name));
                solidcraft_ui_registry::publish_target(&format!("game_editor.camera.projection.{name}"), r.rect);
                if r.clicked() && s.projection != p {
                    s.projection = p;
                    changed = true;
                }
            }
        });
        ui.horizontal(|ui| match s.projection {
            CameraProjection::Perspective => {
                label(ui, t("game_editor.camera.fov"));
                let r = ui.add(egui::DragValue::new(&mut s.fov_deg).speed(0.5).range(5.0..=170.0).clamp_existing_to_range(false).suffix("°"));
                solidcraft_ui_registry::publish_target("game_editor.camera.fov", r.rect);
                changed |= r.changed();
            }
            CameraProjection::Orthographic => {
                label(ui, t("game_editor.camera.ortho_height"));
                let r =
                    ui.add(egui::DragValue::new(&mut s.ortho_half_height).speed(0.05).range(0.01..=1e6).clamp_existing_to_range(false).suffix(" m"));
                solidcraft_ui_registry::publish_target("game_editor.camera.ortho_height", r.rect);
                changed |= r.changed();
            }
        });
        ui.horizontal_wrapped(|ui| {
            label(ui, t("game_editor.camera.navigation"));
            for (m, name) in [(NavigationMode::Orbit, "orbit"), (NavigationMode::Fly, "fly")] {
                let r = ui.selectable_label(s.navigation == m, choice_label(name));
                solidcraft_ui_registry::publish_target(&format!("game_editor.camera.navigation.{name}"), r.rect);
                if r.clicked() && s.navigation != m {
                    s.navigation = m;
                    changed = true;
                }
            }
        });
        let mut number = |ui: &mut Ui, label: &str, handle: &str, v: &mut f64, speed: f64, lo: f64, hi: f64, suffix: &str| {
            ui.horizontal(|ui| {
                ui.add_sized(vec2(tk.form_label_width, tk.control_height), egui::Label::new(label));
                let r = ui.add(egui::DragValue::new(v).speed(speed).range(lo..=hi).clamp_existing_to_range(false).suffix(suffix));
                solidcraft_ui_registry::publish_target(&format!("game_editor.camera.{handle}"), r.rect);
                changed |= r.changed();
            });
        };
        number(ui, t("game_editor.camera.fly_speed"), "fly_speed", &mut s.fly_speed, 0.1, 0.01, 1e5, " m/s");
        number(ui, t("game_editor.camera.orbit_speed"), "orbit_speed", &mut s.orbit_speed, 0.5, 1.0, 720.0, "°");
        number(ui, t("game_editor.camera.near"), "near", &mut s.near, 0.001, 1e-4, 1e3, " m");
        number(ui, t("game_editor.camera.far"), "far", &mut s.far, 10.0, 0.01, 1e7, " m");
        number(ui, t("game_editor.camera.grid_size"), "grid_size", &mut s.grid_size, 0.01, 0.001, 1e4, " m");
        let r = ui.checkbox(&mut s.show_grid, t("game_editor.camera.show_grid"));
        solidcraft_ui_registry::publish_target("game_editor.camera.show_grid", r.rect);
        changed |= r.changed();

        ui.separator();
        let r = ui.checkbox(&mut s.snap.enabled, t("game_editor.camera.snap"));
        solidcraft_ui_registry::publish_target("game_editor.camera.snap", r.rect);
        changed |= r.changed();
        ui.add_enabled_ui(s.snap.enabled, |ui| {
            let mut number = |ui: &mut Ui, label: &str, handle: &str, v: &mut f64, speed: f64, hi: f64, suffix: &str| {
                ui.horizontal(|ui| {
                    ui.add_sized(vec2(tk.form_label_width, tk.control_height), egui::Label::new(label));
                    let r = ui.add(egui::DragValue::new(v).speed(speed).range(0.0..=hi).clamp_existing_to_range(false).suffix(suffix));
                    solidcraft_ui_registry::publish_target(&format!("game_editor.camera.{handle}"), r.rect);
                    changed |= r.changed();
                });
            };
            number(ui, t("game_editor.camera.snap_move"), "snap_move", &mut s.snap.translate, 0.01, 1e4, " m");
            number(ui, t("game_editor.camera.snap_rotate"), "snap_rotate", &mut s.snap.rotate_deg, 0.5, 180.0, "°");
            number(ui, t("game_editor.camera.snap_scale"), "snap_scale", &mut s.snap.scale, 0.01, 100.0, "");
        });

        ui.separator();
        ui.horizontal_wrapped(|ui| {
            for preset in ViewPreset::ALL {
                let r = ui.button(choice_label(preset.name()));
                solidcraft_ui_registry::publish_target(&format!("game_editor.camera.view.{}", preset.name()), r.rect);
                if r.clicked() {
                    out.push(EditorIntent::ViewPreset { preset });
                }
            }
            let r = ui.button(t("game_editor.camera.frame_selection"));
            solidcraft_ui_registry::publish_target("game_editor.camera.frame_selection", r.rect);
            if r.clicked() {
                out.push(EditorIntent::FrameSelection);
            }
        });

        if changed {
            let s = s.sanitized();
            if s != *self.settings {
                out.push(EditorIntent::SetSceneCamera { settings: s });
            }
        }
        out
    }
}
