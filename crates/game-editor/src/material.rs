//! The Material panel: a physical and PBR surface's fields, its texture slots with their UV
//! mapping, and a preview swatch. The host can draw the swatch with the game renderer
//! ([`MaterialPreview`]); without one, the panel shades a sphere on the CPU.
//!
//! [`MaterialFields`] is the editor's view of a material; the material crate (`game-material`)
//! converts its own definition to and from it. Every edit returns the whole material after the
//! edit ([`EditorIntent::SetMaterial`]); a texture's Browse asks the host to pick a file
//! ([`EditorIntent::PickTexture`]), since a panel never opens a dialog.
use cad_geom::det;
use egui::{Color32, CornerRadius, Mesh, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use serde::{Deserialize, Serialize};

use crate::fields::{committed_text, finite};
use crate::intent::EditorIntent;
use crate::json_edit::{swatch, to_u8};
use crate::style::tokens;
use crate::text::{choice_label, t};

/// How the surface treats its alpha.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AlphaMode {
    #[default]
    Opaque,
    /// Pixels below the cutoff are not drawn.
    Mask,
    Blend,
}

/// Which texture a slot holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextureSlotKind {
    BaseColor,
    MetallicRoughness,
    Normal,
    Occlusion,
    Emissive,
}

impl TextureSlotKind {
    pub const ALL: [TextureSlotKind; 5] = [
        TextureSlotKind::BaseColor,
        TextureSlotKind::MetallicRoughness,
        TextureSlotKind::Normal,
        TextureSlotKind::Occlusion,
        TextureSlotKind::Emissive,
    ];

    pub fn name(self) -> &'static str {
        match self {
            TextureSlotKind::BaseColor => "base_color",
            TextureSlotKind::MetallicRoughness => "metallic_roughness",
            TextureSlotKind::Normal => "normal",
            TextureSlotKind::Occlusion => "occlusion",
            TextureSlotKind::Emissive => "emissive",
        }
    }
}

/// How texture coordinates are made for a slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum UvProjection {
    /// From the B-rep faces' own parameters.
    #[default]
    FaceParameters,
    Planar,
    Box,
    Cylindrical,
    Spherical,
}

impl UvProjection {
    pub const ALL: [UvProjection; 5] =
        [UvProjection::FaceParameters, UvProjection::Planar, UvProjection::Box, UvProjection::Cylindrical, UvProjection::Spherical];

    pub fn name(self) -> &'static str {
        match self {
            UvProjection::FaceParameters => "face_parameters",
            UvProjection::Planar => "planar",
            UvProjection::Box => "box_projection",
            UvProjection::Cylindrical => "cylindrical",
            UvProjection::Spherical => "spherical",
        }
    }
}

/// One texture slot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextureSlot {
    pub kind: TextureSlotKind,
    /// A file in the game's `textures/` folder; empty: none.
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub projection: UvProjection,
    /// Repeats across the surface.
    #[serde(default = "one2")]
    pub scale: [f32; 2],
    #[serde(default)]
    pub offset: [f32; 2],
}

fn one2() -> [f32; 2] {
    [1.0, 1.0]
}

/// How the material behaves in physics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PhysicalFields {
    /// kg/m³.
    pub density: f64,
    pub static_friction: f64,
    pub dynamic_friction: f64,
    /// 0: no bounce, 1: a perfect bounce.
    pub restitution: f64,
    /// Vickers hardness (HV), for damage and cracking rules.
    pub hardness: f64,
}

impl Default for PhysicalFields {
    fn default() -> Self {
        PhysicalFields { density: 7850.0, static_friction: 0.6, dynamic_friction: 0.45, restitution: 0.2, hardness: 200.0 }
    }
}

/// A material as the panel edits it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MaterialFields {
    /// The material's id in the game's library.
    pub id: String,
    pub name: String,
    /// Linear RGBA in 0..1.
    pub base_color: [f32; 4],
    pub metallic: f32,
    pub roughness: f32,
    pub emissive: [f32; 3],
    pub emissive_strength: f32,
    pub normal_scale: f32,
    pub occlusion_strength: f32,
    pub clearcoat: f32,
    pub clearcoat_roughness: f32,
    pub alpha_mode: AlphaMode,
    pub alpha_cutoff: f32,
    pub double_sided: bool,
    pub physical: PhysicalFields,
    pub textures: Vec<TextureSlot>,
}

impl Default for MaterialFields {
    fn default() -> Self {
        MaterialFields {
            id: String::new(),
            name: String::new(),
            base_color: [0.8, 0.8, 0.8, 1.0],
            metallic: 0.0,
            roughness: 0.5,
            emissive: [0.0; 3],
            emissive_strength: 1.0,
            normal_scale: 1.0,
            occlusion_strength: 1.0,
            clearcoat: 0.0,
            clearcoat_roughness: 0.03,
            alpha_mode: AlphaMode::Opaque,
            alpha_cutoff: 0.5,
            double_sided: false,
            physical: PhysicalFields::default(),
            textures: Vec::new(),
        }
    }
}

impl MaterialFields {
    /// Every number finite and within its range (a hostile file, or a drag past the end).
    pub fn sanitized(mut self) -> MaterialFields {
        let unit = |v: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
        self.base_color = self.base_color.map(unit);
        self.metallic = unit(self.metallic);
        self.roughness = unit(self.roughness);
        self.emissive = self.emissive.map(unit);
        self.emissive_strength = if self.emissive_strength.is_finite() { self.emissive_strength.clamp(0.0, 1e6) } else { 0.0 };
        self.normal_scale = if self.normal_scale.is_finite() { self.normal_scale.clamp(-10.0, 10.0) } else { 1.0 };
        self.occlusion_strength = unit(self.occlusion_strength);
        self.clearcoat = unit(self.clearcoat);
        self.clearcoat_roughness = unit(self.clearcoat_roughness);
        self.alpha_cutoff = unit(self.alpha_cutoff);
        let p = &mut self.physical;
        p.density = finite(p.density, 1e6).max(0.0);
        p.static_friction = finite(p.static_friction, 100.0).max(0.0);
        p.dynamic_friction = finite(p.dynamic_friction, 100.0).max(0.0);
        p.restitution = finite(p.restitution, 1.0).max(0.0);
        p.hardness = finite(p.hardness, 1e5).max(0.0);
        self.textures.truncate(TextureSlotKind::ALL.len() * 2);
        for s in &mut self.textures {
            s.scale = s.scale.map(|v| if v.is_finite() { v.clamp(-1e4, 1e4) } else { 1.0 });
            s.offset = s.offset.map(|v| if v.is_finite() { v.clamp(-1e4, 1e4) } else { 0.0 });
        }
        self
    }

    pub fn slot(&self, kind: TextureSlotKind) -> Option<&TextureSlot> {
        self.textures.iter().find(|s| s.kind == kind)
    }
}

/// Draws the material's preview into a rectangle; the host implements it with the game renderer.
pub trait MaterialPreview {
    /// Draws `material` into `rect`; `false` leaves the panel's own CPU swatch.
    fn paint(&mut self, ui: &mut Ui, rect: Rect, material: &MaterialFields) -> bool;
}

/// What the panel keeps between frames.
#[derive(Debug, Clone, Default)]
pub struct MaterialPanelState {
    /// Which sections are folded.
    pub folded_textures: bool,
    pub folded_physical: bool,
}

/// The Material panel for one material.
pub struct MaterialPanel<'a> {
    material: &'a MaterialFields,
    preview: Option<&'a mut dyn MaterialPreview>,
}

impl<'a> MaterialPanel<'a> {
    pub fn new(material: &'a MaterialFields) -> Self {
        MaterialPanel { material, preview: None }
    }

    /// Lets the host draw the preview.
    pub fn preview(mut self, preview: &'a mut dyn MaterialPreview) -> Self {
        self.preview = Some(preview);
        self
    }

    pub fn show(self, ui: &mut Ui, _state: &mut MaterialPanelState) -> Vec<EditorIntent> {
        let mut out = Vec::new();
        let tk = tokens();
        let mut m = self.material.clone();
        let mut changed = false;

        // Preview.
        let side = ui.available_width().clamp(64.0, 160.0);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), side), Sense::hover());
        let swatch_rect = Rect::from_center_size(rect.center(), vec2(side, side));
        solidcraft_ui_registry::publish_target("game_editor.material.preview", swatch_rect);
        let drawn = match self.preview {
            Some(p) => p.paint(ui, swatch_rect, self.material),
            None => false,
        };
        if !drawn {
            paint_sphere(ui, swatch_rect, self.material);
        }

        // Name.
        ui.horizontal(|ui| {
            ui.add_sized(vec2(tk.form_label_width, tk.control_height), egui::Label::new(t("game_editor.material.name")));
            let (r, name) = committed_text(ui, ui.scope_id().with(("material_name", &m.id)), &m.name, ui.available_width());
            solidcraft_ui_registry::publish_target("game_editor.material.name", r.rect);
            if let Some(n) = name {
                m.name = n;
                changed = true;
            }
        });

        // Surface.
        ui.label(egui::RichText::new(t("game_editor.material.surface")).strong());
        ui.horizontal(|ui| {
            ui.add_sized(vec2(tk.form_label_width, tk.control_height), egui::Label::new(t("game_editor.material.base_color")));
            swatch(ui, &m.base_color);
            for (i, c) in m.base_color.iter_mut().enumerate() {
                let r = ui.add(egui::DragValue::new(c).speed(0.005).range(0.0..=1.0).clamp_existing_to_range(false).max_decimals(3));
                solidcraft_ui_registry::publish_target(&format!("game_editor.material.base_color.{i}"), r.rect);
                changed |= r.changed();
            }
        });
        let mut unit = |ui: &mut Ui, label: &str, handle: &str, v: &mut f32| {
            ui.horizontal(|ui| {
                ui.add_sized(vec2(tk.form_label_width, tk.control_height), egui::Label::new(label));
                let r = ui.add(egui::DragValue::new(v).speed(0.005).range(0.0..=1.0).clamp_existing_to_range(false).max_decimals(3));
                solidcraft_ui_registry::publish_target(&format!("game_editor.material.{handle}"), r.rect);
                changed |= r.changed();
            });
        };
        unit(ui, t("game_editor.material.metallic"), "metallic", &mut m.metallic);
        unit(ui, t("game_editor.material.roughness"), "roughness", &mut m.roughness);
        unit(ui, t("game_editor.material.occlusion_strength"), "occlusion_strength", &mut m.occlusion_strength);
        unit(ui, t("game_editor.material.clearcoat"), "clearcoat", &mut m.clearcoat);
        unit(ui, t("game_editor.material.clearcoat_roughness"), "clearcoat_roughness", &mut m.clearcoat_roughness);
        ui.horizontal(|ui| {
            ui.add_sized(vec2(tk.form_label_width, tk.control_height), egui::Label::new(t("game_editor.material.emissive")));
            swatch(ui, &m.emissive);
            for (i, c) in m.emissive.iter_mut().enumerate() {
                let r = ui.add(egui::DragValue::new(c).speed(0.005).range(0.0..=1.0).clamp_existing_to_range(false).max_decimals(3));
                solidcraft_ui_registry::publish_target(&format!("game_editor.material.emissive.{i}"), r.rect);
                changed |= r.changed();
            }
            let r = ui.add(egui::DragValue::new(&mut m.emissive_strength).speed(0.05).range(0.0..=1e6).clamp_existing_to_range(false).prefix("× "));
            changed |= r.changed();
        });
        ui.horizontal(|ui| {
            ui.add_sized(vec2(tk.form_label_width, tk.control_height), egui::Label::new(t("game_editor.material.normal_scale")));
            changed |= ui.add(egui::DragValue::new(&mut m.normal_scale).speed(0.01).range(-10.0..=10.0).clamp_existing_to_range(false)).changed();
        });
        ui.horizontal_wrapped(|ui| {
            ui.add_sized(vec2(tk.form_label_width, tk.control_height), egui::Label::new(t("game_editor.material.alpha")));
            for mode in [AlphaMode::Opaque, AlphaMode::Mask, AlphaMode::Blend] {
                let name = match mode {
                    AlphaMode::Opaque => "opaque",
                    AlphaMode::Mask => "mask",
                    AlphaMode::Blend => "blend",
                };
                let r = ui.selectable_label(m.alpha_mode == mode, choice_label(name));
                solidcraft_ui_registry::publish_target(&format!("game_editor.material.alpha.{name}"), r.rect);
                if r.clicked() && m.alpha_mode != mode {
                    m.alpha_mode = mode;
                    changed = true;
                }
            }
            if m.alpha_mode == AlphaMode::Mask {
                changed |= ui.add(egui::DragValue::new(&mut m.alpha_cutoff).speed(0.005).range(0.0..=1.0).clamp_existing_to_range(false)).changed();
            }
        });
        let r = ui.checkbox(&mut m.double_sided, t("game_editor.material.double_sided"));
        solidcraft_ui_registry::publish_target("game_editor.material.double_sided", r.rect);
        changed |= r.changed();

        // Physical.
        ui.separator();
        ui.label(egui::RichText::new(t("game_editor.material.physical")).strong());
        let mut phys = |ui: &mut Ui, label: &str, handle: &str, v: &mut f64, speed: f64, max: f64, suffix: &str| {
            ui.horizontal(|ui| {
                ui.add_sized(vec2(tk.form_label_width, tk.control_height), egui::Label::new(label));
                let r = ui.add(egui::DragValue::new(v).speed(speed).range(0.0..=max).clamp_existing_to_range(false).suffix(suffix));
                solidcraft_ui_registry::publish_target(&format!("game_editor.material.{handle}"), r.rect);
                changed |= r.changed();
            });
        };
        phys(ui, t("game_editor.material.density"), "density", &mut m.physical.density, 10.0, 1e6, " kg/m³");
        phys(ui, t("game_editor.material.static_friction"), "static_friction", &mut m.physical.static_friction, 0.01, 100.0, "");
        phys(ui, t("game_editor.material.dynamic_friction"), "dynamic_friction", &mut m.physical.dynamic_friction, 0.01, 100.0, "");
        phys(ui, t("game_editor.material.restitution"), "restitution", &mut m.physical.restitution, 0.01, 1.0, "");
        phys(ui, t("game_editor.material.hardness"), "hardness", &mut m.physical.hardness, 1.0, 1e5, " HV");

        // Texture slots.
        ui.separator();
        ui.label(egui::RichText::new(t("game_editor.material.textures")).strong());
        for kind in TextureSlotKind::ALL {
            let slot_index = m.textures.iter().position(|s| s.kind == kind);
            let name = kind.name();
            ui.horizontal(|ui| {
                ui.add_sized(vec2(tk.form_label_width, tk.control_height), egui::Label::new(choice_label(name)));
                let current = slot_index.and_then(|i| m.textures.get(i)).map(|s| s.path.clone()).unwrap_or_default();
                let width = (ui.available_width() - 120.0).max(60.0);
                let (r, path) = committed_text(ui, ui.scope_id().with(("texture", name, &m.id)), &current, width);
                solidcraft_ui_registry::publish_target(&format!("game_editor.material.texture.{name}"), r.rect);
                if let Some(p) = path {
                    let p = p.trim().to_owned();
                    match slot_index.and_then(|i| m.textures.get_mut(i)) {
                        Some(s) => s.path = p,
                        None => m.textures.push(TextureSlot { kind, path: p, projection: UvProjection::default(), scale: one2(), offset: [0.0; 2] }),
                    }
                    changed = true;
                }
                let b = ui.small_button(t("game_editor.material.browse"));
                solidcraft_ui_registry::publish_target(&format!("game_editor.material.browse.{name}"), b.rect);
                if b.clicked() {
                    out.push(EditorIntent::PickTexture { material: m.id.clone(), slot: kind });
                }
                if let Some(i) = slot_index {
                    let c = ui.small_button(t("game_editor.inspector.clear"));
                    solidcraft_ui_registry::publish_target(&format!("game_editor.material.clear.{name}"), c.rect);
                    if c.clicked() {
                        m.textures.remove(i);
                        changed = true;
                    }
                }
            });
            // UV mapping for a slot that has a texture.
            let Some(slot) = m.textures.iter_mut().find(|s| s.kind == kind && !s.path.is_empty()) else { continue };
            ui.indent(("uv", name), |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new(t("game_editor.material.uv")).color(tk.text_dim));
                    for p in UvProjection::ALL {
                        let r = ui.selectable_label(slot.projection == p, choice_label(p.name()));
                        solidcraft_ui_registry::publish_target(&format!("game_editor.material.uv.{name}.{}", p.name()), r.rect);
                        if r.clicked() && slot.projection != p {
                            slot.projection = p;
                            changed = true;
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(t("game_editor.material.uv_scale")).color(tk.text_dim));
                    for v in &mut slot.scale {
                        changed |= ui.add(egui::DragValue::new(v).speed(0.01).range(-1e4..=1e4).clamp_existing_to_range(false)).changed();
                    }
                    ui.label(egui::RichText::new(t("game_editor.material.uv_offset")).color(tk.text_dim));
                    for v in &mut slot.offset {
                        changed |= ui.add(egui::DragValue::new(v).speed(0.01).range(-1e4..=1e4).clamp_existing_to_range(false)).changed();
                    }
                });
            });
        }

        if changed {
            let m = m.sanitized();
            if m != *self.material {
                out.push(EditorIntent::SetMaterial { material: m });
            }
        }
        out
    }
}

/// The colour of a sphere's point with normal `n` (view space, camera on +Z) under one key light:
/// a Lambert diffuse and a Blinn-Phong highlight whose sharpness follows the roughness, with the
/// metal tinting the highlight and removing the diffuse. Good enough for a swatch.
pub fn shade(m: &MaterialFields, n: [f64; 3]) -> [f32; 3] {
    let light = normalize([-0.45, 0.6, 0.66]);
    let view = [0.0, 0.0, 1.0];
    let half = normalize([light[0] + view[0], light[1] + view[1], light[2] + view[2]]);
    let ndl = dot(n, light).max(0.0);
    let ndh = dot(n, half).max(0.0);
    let r = f64::from(m.roughness.clamp(0.02, 1.0));
    let exponent = (2.0 / (r * r * r * r) - 2.0).clamp(1.0, 4096.0);
    let spec_strength = det::powf(ndh, exponent) * (exponent + 8.0) / (8.0 * std::f64::consts::PI);
    let metal = f64::from(m.metallic.clamp(0.0, 1.0));
    let mut out = [0.0f32; 3];
    for (i, o) in out.iter_mut().enumerate() {
        let base = f64::from(m.base_color.get(i).copied().unwrap_or(0.0).clamp(0.0, 1.0));
        let f0 = 0.04 * (1.0 - metal) + base * metal;
        let diffuse = base * (1.0 - metal) * (0.15 + 0.85 * ndl);
        let specular = f0 * spec_strength * ndl;
        let emissive = f64::from(m.emissive.get(i).copied().unwrap_or(0.0)) * f64::from(m.emissive_strength.clamp(0.0, 100.0));
        let linear = (diffuse + specular + emissive).clamp(0.0, 1.0);
        // Linear to display (sRGB's curve, near enough).
        *o = det::powf(linear, 1.0 / 2.2) as f32;
    }
    out
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn normalize(v: [f64; 3]) -> [f64; 3] {
    let n = dot(v, v).sqrt();
    if n > 1e-12 { [v[0] / n, v[1] / n, v[2] / n] } else { [0.0, 0.0, 1.0] }
}

/// The CPU swatch: a shaded sphere (a fan of vertex-coloured triangles) on a checker that shows
/// see-through materials.
fn paint_sphere(ui: &mut Ui, rect: Rect, m: &MaterialFields) {
    let tk = tokens();
    let painter = ui.painter_at(rect);
    let cells = 8;
    let cell = rect.width() / cells as f32;
    for y in 0..cells {
        for x in 0..cells {
            let c = if (x + y) % 2 == 0 { tk.panel } else { tk.panel_header };
            painter.rect_filled(Rect::from_min_size(rect.min + vec2(x as f32 * cell, y as f32 * cell), vec2(cell, cell)), CornerRadius::ZERO, c);
        }
    }
    let center = rect.center();
    let radius = rect.width().min(rect.height()) * 0.42;
    let alpha = if m.alpha_mode == AlphaMode::Opaque { 1.0 } else { m.base_color[3].clamp(0.0, 1.0) };
    let mut mesh = Mesh::default();
    let rings = 24usize;
    let segments = 48usize;
    let vertex = |mesh: &mut Mesh, p: Pos2, n: [f64; 3]| {
        let c = shade(m, n);
        mesh.colored_vertex(p, Color32::from_rgba_unmultiplied(to_u8(c[0]), to_u8(c[1]), to_u8(c[2]), to_u8(alpha)));
    };
    // Rings from the centre outwards, each a circle of points whose normal is on the unit sphere.
    for ring in 0..=rings {
        let rr = ring as f64 / rings as f64;
        for s in 0..segments {
            let a = s as f64 / segments as f64 * std::f64::consts::TAU;
            let (sa, ca) = det::sin_cos(a);
            let (x, y) = (rr * ca, rr * sa);
            let z = (1.0 - (x * x + y * y)).max(0.0).sqrt();
            let p = pos2(center.x + (x as f32) * radius, center.y - (y as f32) * radius);
            vertex(&mut mesh, p, [x, y, z]);
        }
    }
    let seg = segments as u32;
    for ring in 0..rings as u32 {
        for s in 0..seg {
            let a = ring * seg + s;
            let b = ring * seg + (s + 1) % seg;
            let c = (ring + 1) * seg + s;
            let d = (ring + 1) * seg + (s + 1) % seg;
            mesh.add_triangle(a, b, c);
            mesh.add_triangle(b, d, c);
        }
    }
    painter.add(mesh);
    painter.circle_stroke(center, radius, Stroke::new(1.0, tk.border));
    painter.rect_stroke(rect, CornerRadius::same(tk.radius_sm), Stroke::new(1.0, tk.border), StrokeKind::Inside);
}
