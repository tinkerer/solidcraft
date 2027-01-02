//! The Inspector: the selected object's name, state, tags and transform, then each of its
//! components with a generic editor ([`crate::json_edit`]) so custom components get fields too,
//! and a way to add and remove components. Edits come back as [`EditorIntent`]s.
use cad_geom::det;
use egui::{Ui, vec2};
use serde::{Deserialize, Serialize};
use solidcraft_game_core::{
    AudioSource, Behaviour, BehaviourSource, CadModel, Camera, Collider, Component, GameObject, Light, MaterialRef, ObjectId, Quat, RigKind,
    RigidBody, Transform,
};

use crate::fields::{committed_text, finite};
use crate::intent::EditorIntent;
use crate::json_edit::{FieldHint, builtin_hints, edit_component};
use crate::style::tokens;
use crate::text::{component_label, fill, t};

/// The largest magnitude a transform field accepts (metres, or a scale factor).
pub const TRANSFORM_LIMIT: f64 = 1e7;
/// The most tags an object may be given here.
pub const MAX_TAGS: usize = 64;

/// A component the Add component list offers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ComponentTemplate {
    /// The handle the entry publishes (`game_editor.inspector.add.<name>`), also its label's key
    /// (`game_editor.component.<name>`) when it has no label.
    pub name: String,
    /// The label to show; `None`: the component kind's message.
    pub label: Option<String>,
    pub component: Component,
}

/// What the Inspector knows beyond the object: extra choices and component templates that other
/// crates register (custom components), and the free-form objects that can gain fields.
#[derive(Debug, Clone)]
pub struct InspectorConfig {
    pub hints: Vec<FieldHint>,
    pub templates: Vec<ComponentTemplate>,
    /// `(component kind, field)` pairs whose object takes any field; `*` matches every kind.
    pub free_form: Vec<(String, String)>,
}

impl Default for InspectorConfig {
    fn default() -> Self {
        InspectorConfig {
            hints: builtin_hints(),
            templates: builtin_templates(),
            free_form: vec![("behaviour".into(), "properties".into()), ("*".into(), "data".into())],
        }
    }
}

/// The built-in components, in the order the Add component list shows them.
pub fn builtin_templates() -> Vec<ComponentTemplate> {
    let c = |name: &str, component: Component| ComponentTemplate { name: name.into(), label: None, component };
    vec![
        c("cad_model", Component::CadModel(CadModel::default())),
        c("material", Component::Material(MaterialRef::default())),
        c("camera", Component::Camera(Camera::default())),
        c("light", Component::Light(Light::default())),
        c("rigid_body", Component::RigidBody(RigidBody::default())),
        c("collider", Component::Collider(Collider::default())),
        c(
            "behaviour",
            Component::Behaviour(Behaviour {
                source: BehaviourSource::Graph { graph: String::new() },
                properties: serde_json::Map::new(),
                enabled: true,
            }),
        ),
        c("camera_rig_follow", Component::Behaviour(RigKind::Follow.behaviour())),
        c("camera_rig_orbit", Component::Behaviour(RigKind::Orbit.behaviour())),
        c("camera_rig_first_person", Component::Behaviour(RigKind::FirstPerson.behaviour())),
        c("camera_rig_top_down", Component::Behaviour(RigKind::TopDown.behaviour())),
        c("camera_rig_rail", Component::Behaviour(RigKind::Rail.behaviour())),
        c("audio_source", Component::AudioSource(AudioSource { volume: 1.0, ..AudioSource::default() })),
        c("custom", Component::Custom { kind: "custom".into(), data: serde_json::Value::Object(serde_json::Map::new()) }),
    ]
}

/// What the Inspector keeps between frames.
#[derive(Debug, Clone, Default)]
pub struct InspectorState {
    /// The Euler angles last shown, with the rotation they were worked out from, so an edit of one
    /// angle does not make the others jump to an equivalent set.
    euler: Option<(ObjectId, Quat, [f64; 3])>,
    /// The Add component list is open.
    pub adding: bool,
    /// The last edit was refused (it would not read as a component).
    pub refused: bool,
}

/// The Inspector for the selected object (`None`: nothing, or several, selected).
pub struct Inspector<'a> {
    object: Option<&'a GameObject>,
    selected: usize,
    config: &'a InspectorConfig,
}

impl<'a> Inspector<'a> {
    pub fn new(object: Option<&'a GameObject>, config: &'a InspectorConfig) -> Self {
        Inspector { object, selected: usize::from(object.is_some()), config }
    }

    /// How many objects are selected, for the message shown when it is not one.
    pub fn selected_count(mut self, n: usize) -> Self {
        self.selected = n;
        self
    }

    pub fn show(self, ui: &mut Ui, state: &mut InspectorState) -> Vec<EditorIntent> {
        let mut out = Vec::new();
        let tk = tokens();
        let Some(object) = self.object.filter(|_| self.selected <= 1) else {
            let text = if self.selected > 1 {
                fill(t("game_editor.inspector.many_selected"), &[("count", &self.selected.to_string())])
            } else {
                t("game_editor.inspector.nothing_selected").to_owned()
            };
            ui.label(egui::RichText::new(text).color(tk.text_dim));
            return out;
        };
        let id = object.id;
        let base = ui.scope_id().with(("inspector", id.0));

        // Name and state.
        ui.horizontal(|ui| {
            let mut active = object.active;
            let r = ui.checkbox(&mut active, "");
            solidcraft_ui_registry::publish_target("game_editor.inspector.active", r.rect);
            if r.changed() {
                out.push(EditorIntent::SetActive { id, active });
            }
            let (r, name) = committed_text(ui, base.with("name"), &object.name, ui.available_width());
            solidcraft_ui_registry::publish_target("game_editor.inspector.name", r.rect);
            if let Some(name) = name {
                let name = name.trim();
                if !name.is_empty() {
                    out.push(EditorIntent::Rename { id, name: name.to_owned() });
                }
            }
        });
        ui.horizontal(|ui| {
            ui.add_sized(vec2(tk.form_label_width, tk.control_height), egui::Label::new(t("game_editor.inspector.tags")));
            let (r, tags) = committed_text(ui, base.with("tags"), &object.tags.join(", "), ui.available_width());
            solidcraft_ui_registry::publish_target("game_editor.inspector.tags", r.rect);
            if let Some(tags) = tags {
                let tags: Vec<String> = tags.split(',').map(str::trim).filter(|s| !s.is_empty()).take(MAX_TAGS).map(str::to_owned).collect();
                if tags != object.tags {
                    out.push(EditorIntent::SetTags { id, tags });
                }
            }
        });
        if let Some(prefab) = &object.prefab {
            ui.label(egui::RichText::new(fill(t("game_editor.inspector.from_prefab"), &[("name", prefab)])).color(tk.accent));
        }
        ui.separator();

        // Transform.
        if let Some(transform) = transform_fields(ui, object, state) {
            out.push(EditorIntent::SetTransform { id, transform });
        }
        ui.separator();

        // Components.
        let mut remove = None;
        for (index, component) in object.components.iter().enumerate() {
            let label = match component {
                Component::Custom { kind, .. } => component_label(kind),
                other => component_label(other.kind()),
            };
            let header = egui::CollapsingHeader::new(label).id_salt(base.with(("component", index))).default_open(true).show(ui, |ui| {
                let mut refused = false;
                let edited = edit_component(ui, base.with(("fields", index)), component, &self.config.hints, &self.config.free_form, &mut refused);
                if refused {
                    state.refused = true;
                }
                if let Some(c) = edited {
                    state.refused = false;
                    out.push(EditorIntent::SetComponent { id, index, component: c });
                }
                let r = ui.small_button(t("game_editor.inspector.remove_component"));
                solidcraft_ui_registry::publish_target(&format!("game_editor.inspector.remove_component.{index}"), r.rect);
                if r.clicked() {
                    remove = Some(index);
                }
            });
            solidcraft_ui_registry::publish_target(&format!("game_editor.inspector.component.{index}"), header.header_response.rect);
        }
        if let Some(index) = remove {
            out.push(EditorIntent::RemoveComponent { id, index });
        }
        if state.refused {
            ui.label(egui::RichText::new(t("game_editor.inspector.refused")).color(tk.error));
        }

        // Add component.
        let full = object.components.len() >= solidcraft_game_core::MAX_COMPONENTS;
        let add = ui.add_enabled(!full, egui::Button::new(t("game_editor.inspector.add_component")));
        solidcraft_ui_registry::publish_target("game_editor.inspector.add_component", add.rect);
        if add.clicked() {
            state.adding = !state.adding;
        }
        if state.adding && !full {
            ui.horizontal_wrapped(|ui| {
                for template in &self.config.templates {
                    let label = template.label.clone().unwrap_or_else(|| component_label(&template.name));
                    let b = ui.button(label);
                    solidcraft_ui_registry::publish_target(&format!("game_editor.inspector.add.{}", template.name), b.rect);
                    if b.clicked() {
                        out.push(EditorIntent::AddComponent { id, component: template.component.clone() });
                        state.adding = false;
                    }
                }
            });
        }
        out
    }
}

/// The transform rows; the new transform if one was edited.
fn transform_fields(ui: &mut Ui, object: &GameObject, state: &mut InspectorState) -> Option<Transform> {
    let tk = tokens();
    let mut t_new = object.transform;
    let euler = match state.euler {
        Some((id, q, e)) if id == object.id && q == object.transform.rotation => e,
        _ => euler_from_quat(object.transform.rotation),
    };
    let mut angles = euler;
    let mut changed_pos = false;
    let mut changed_rot = false;
    let mut changed_scale = false;
    let row = |ui: &mut Ui, label: &str, handle: &str, values: &mut [f64; 3], speed: f64, suffix: &str| -> bool {
        let mut changed = false;
        ui.horizontal(|ui| {
            ui.add_sized(vec2(tk.form_label_width, tk.control_height), egui::Label::new(label));
            let w = ((ui.available_width() - 2.0 * tk.space_4) / 3.0).max(40.0);
            for (i, v) in values.iter_mut().enumerate() {
                let r = ui.add_sized(
                    vec2(w, tk.control_height),
                    egui::DragValue::new(v)
                        .speed(speed)
                        .max_decimals(4)
                        .suffix(suffix)
                        .range(-TRANSFORM_LIMIT..=TRANSFORM_LIMIT)
                        .clamp_existing_to_range(false),
                );
                solidcraft_ui_registry::publish_target(&format!("game_editor.inspector.{handle}.{i}"), r.rect);
                changed |= r.changed();
            }
        });
        changed
    };
    changed_pos |= row(ui, t("game_editor.inspector.position"), "position", &mut t_new.translation, 0.01, " m");
    changed_rot |= row(ui, t("game_editor.inspector.rotation"), "rotation", &mut angles, 0.5, "°");
    changed_scale |= row(ui, t("game_editor.inspector.scale"), "scale", &mut t_new.scale, 0.01, "");
    if changed_rot {
        let angles = angles.map(|a| finite(a, 1e6));
        t_new.rotation = quat_from_euler(angles);
        state.euler = Some((object.id, t_new.rotation, angles));
    } else {
        state.euler = Some((object.id, object.transform.rotation, euler));
    }
    t_new.translation = t_new.translation.map(|v| finite(v, TRANSFORM_LIMIT));
    t_new.scale = t_new.scale.map(|v| finite(v, TRANSFORM_LIMIT));
    (changed_pos || changed_rot || changed_scale).then_some(t_new).filter(|t| *t != object.transform && t.is_finite())
}

/// Angles in degrees about X, Y and Z, applied in that order about the parent's axes
/// (`q = qz·qy·qx`, the Logic Graphs' convention), from a unit quaternion `[x, y, z, w]`.
pub fn euler_from_quat(q: Quat) -> [f64; 3] {
    let n = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    let q = if n.is_finite() && n > 1e-12 { q.map(|v| v / n) } else { [0.0, 0.0, 0.0, 1.0] };
    let [x, y, z, w] = q;
    let roll = det::atan2(2.0 * (w * x + y * z), 1.0 - 2.0 * (x * x + y * y));
    let pitch = det::asin((2.0 * (w * y - z * x)).clamp(-1.0, 1.0));
    let yaw = det::atan2(2.0 * (w * z + x * y), 1.0 - 2.0 * (y * y + z * z));
    [roll.to_degrees(), pitch.to_degrees(), yaw.to_degrees()]
}

/// The unit quaternion of angles in degrees about X, Y and Z (see [`euler_from_quat`]).
pub fn quat_from_euler(degrees: [f64; 3]) -> Quat {
    let [rx, ry, rz] = degrees.map(|d| if d.is_finite() { d.to_radians() * 0.5 } else { 0.0 });
    let (sx, cx) = det::sin_cos(rx);
    let (sy, cy) = det::sin_cos(ry);
    let (sz, cz) = det::sin_cos(rz);
    [sx * cy * cz - cx * sy * sz, cx * sy * cz + sx * cy * sz, cx * cy * sz - sx * sy * cz, cx * cy * cz + sx * sy * sz]
}
