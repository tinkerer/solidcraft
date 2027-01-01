//! A generic editor for one component, driven by its JSON (`serde_json`), so every component,
//! custom kinds included, gets fields without an editor of its own. Numbers are drag fields,
//! booleans check boxes, text commits when editing ends, colours get a swatch, unset options a
//! Set button. [`FieldHint`]s turn a field into a choice (a light's kind, a collider's shape);
//! free-form objects (a custom component's `data`, a behaviour's `properties`) can gain and
//! lose fields. An edit is kept only if the result still reads as a [`Component`].
use egui::{Color32, CornerRadius, Id, Sense, Stroke, StrokeKind, Ui, vec2};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use solidcraft_game_core::Component;

use crate::fields::{committed_text, finite};
use crate::style::tokens;
use crate::text::{choice_label, field_label, t};

/// The deepest nesting drawn; deeper values show as a summary.
pub const MAX_DEPTH: usize = 12;
/// Array items drawn at most.
pub const MAX_ITEMS: usize = 256;
/// The largest magnitude a number field accepts.
pub const NUMBER_LIMIT: f64 = 1e12;

/// Turns a field of a component into a choice among `choices`.
///
/// - Strings (`"point"`, `"spot"`): the field takes one of them.
/// - Objects tagged by the field itself (`{"shape": "box", "half_extents": […]}` for the field
///   `shape`): choosing one switches the object holding the field to that variant, keeping the
///   fields the variants share.
/// - Objects with one key (`{"perspective": {"fov_y": 1.0}}`): the field becomes that object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldHint {
    /// The component kind (`Component::kind`: `collider`, or a custom kind).
    pub component: String,
    /// The field's key, at any depth.
    pub key: String,
    pub choices: Vec<Value>,
}

/// The hints for the built-in components.
pub fn builtin_hints() -> Vec<FieldHint> {
    let hint = |component: &str, key: &str, choices: Vec<Value>| FieldHint { component: component.into(), key: key.into(), choices };
    let strings = |names: &[&str]| names.iter().map(|n| Value::String((*n).into())).collect::<Vec<_>>();
    vec![
        hint("light", "kind", strings(&["directional", "point", "spot"])),
        hint("rigid_body", "kind", strings(&["dynamic", "kinematic", "static"])),
        hint("behaviour", "language", strings(&["type_script", "rust"])),
        hint(
            "collider",
            "shape",
            vec![
                serde_json::json!({"shape": "from_cad"}),
                serde_json::json!({"shape": "box", "half_extents": [0.5, 0.5, 0.5]}),
                serde_json::json!({"shape": "sphere", "radius": 0.5}),
                serde_json::json!({"shape": "capsule", "half_height": 0.5, "radius": 0.25}),
            ],
        ),
        hint(
            "behaviour",
            "source",
            vec![
                serde_json::json!({"source": "graph", "graph": ""}),
                serde_json::json!({"source": "script", "language": "type_script", "entry": ""}),
            ],
        ),
        hint(
            "camera",
            "projection",
            vec![serde_json::json!({"perspective": {"fov_y": 1.0471975511965976}}), serde_json::json!({"orthographic": {"half_height": 5.0}})],
        ),
    ]
}

/// One step of a path into a component's JSON.
#[derive(Debug, Clone, PartialEq)]
enum Seg {
    Key(String),
    Index(usize),
}

/// What the editor of one component needs while it walks the JSON.
struct Walk<'a> {
    kind: &'a str,
    hints: &'a [FieldHint],
    free_form: &'a [(String, String)],
    /// The component as it was at the start of the frame, for checking candidate values.
    original: &'a Value,
    id: Id,
    path: Vec<Seg>,
    /// Set when an edit was refused because the result would not read as a component.
    refused: bool,
}

impl Walk<'_> {
    fn id(&self) -> Id {
        let mut id = self.id;
        for s in &self.path {
            id = match s {
                Seg::Key(k) => id.with(k.as_str()),
                Seg::Index(i) => id.with(*i),
            };
        }
        id
    }

    fn hint(&self, key: &str) -> Option<&FieldHint> {
        self.hints.iter().find(|h| h.component == self.kind && h.key == key)
    }

    /// Whether the component's top-level field `key` is a free-form object (`*`: any kind).
    fn is_free_form(&self, key: &str) -> bool {
        self.free_form.iter().any(|(c, k)| (c == self.kind || c == "*") && k == key)
    }

    /// Whether the original component with `value` put at the current path still reads.
    fn accepts(&self, value: &Value) -> bool {
        let mut root = self.original.clone();
        if !set_at(&mut root, &self.path, value.clone()) {
            return false;
        }
        serde_json::from_value::<Component>(root).is_ok()
    }
}

fn set_at(root: &mut Value, path: &[Seg], value: Value) -> bool {
    let mut at = root;
    for s in path {
        at = match (s, at) {
            (Seg::Key(k), Value::Object(m)) => m.entry(k.clone()).or_insert(Value::Null),
            (Seg::Index(i), Value::Array(a)) => match a.get_mut(*i) {
                Some(v) => v,
                None => return false,
            },
            _ => return false,
        };
    }
    *at = value;
    true
}

/// Draws the fields of `component` (of kind `kind`) and returns the component after this frame's
/// edit, if there was one that still reads as a component. `refused` is set when an edit was
/// thrown away.
pub(crate) fn edit_component(
    ui: &mut Ui,
    id: Id,
    component: &Component,
    hints: &[FieldHint],
    free_form: &[(String, String)],
    refused: &mut bool,
) -> Option<Component> {
    let Ok(original) = serde_json::to_value(component) else { return None };
    let mut value = original.clone();
    let mut walk = Walk { kind: component.kind(), hints, free_form, original: &original, id, path: Vec::new(), refused: false };
    let changed = match &mut value {
        Value::Object(map) => edit_object(ui, map, &mut walk, true),
        other => edit_value(ui, other, &mut walk, ""),
    };
    if walk.refused {
        *refused = true;
    }
    if !changed || value == original {
        return None;
    }
    match serde_json::from_value::<Component>(value) {
        Ok(c) => Some(c),
        Err(_) => {
            *refused = true;
            None
        }
    }
}

/// The keys an object variant (tagged by `tag`) owns besides the tag.
fn variant_keys(template: &Value, tag: &str) -> Vec<String> {
    template.as_object().map(|m| m.keys().filter(|k| *k != tag).cloned().collect()).unwrap_or_default()
}

fn edit_object(ui: &mut Ui, map: &mut Map<String, Value>, walk: &mut Walk<'_>, root: bool) -> bool {
    let tk = tokens();
    let mut changed = false;
    if walk.path.len() > MAX_DEPTH {
        ui.label(egui::RichText::new(t("game_editor.inspector.too_deep")).color(tk.text_dim));
        return false;
    }
    let keys: Vec<String> = map.keys().cloned().collect();
    // A tagged-variant field switches the object it sits in; handle it first.
    for key in &keys {
        let (Some(Value::String(current)), Some(hint)) = (map.get(key), walk.hint(key)) else { continue };
        if !hint.choices.iter().all(|c| c.get(key.as_str()).is_some_and(Value::is_string)) {
            continue;
        }
        let current = current.clone();
        let choices = hint.choices.clone();
        let mut picked = None;
        ui.horizontal_wrapped(|ui| {
            ui.add_sized(vec2(tk.form_label_width, tk.control_height), egui::Label::new(field_label(key)).truncate());
            for choice in &choices {
                let Some(name) = choice.get(key.as_str()).and_then(Value::as_str) else { continue };
                let r = ui.selectable_label(name == current, choice_label(name));
                solidcraft_ui_registry::publish_target(&format!("game_editor.inspector.choice.{key}.{name}"), r.rect);
                if r.clicked() && name != current {
                    picked = Some(choice.clone());
                }
            }
        });
        if let Some(template) = picked {
            for other in &choices {
                for k in variant_keys(other, key) {
                    if template.get(k.as_str()).is_none() {
                        map.remove(&k);
                    }
                }
            }
            if let Some(t) = template.as_object() {
                for (k, v) in t {
                    if k == key || !map.contains_key(k) {
                        map.insert(k.clone(), v.clone());
                    }
                }
            }
            return true;
        }
    }

    let mut remove = None;
    for key in &keys {
        // The component's own tag and a custom component's kind are what the header shows.
        if root && (key == "type" || (key == "kind" && map.get("type").and_then(Value::as_str) == Some("custom"))) {
            continue;
        }
        if walk.hint(key).is_some_and(|h| h.choices.iter().all(|c| c.get(key.as_str()).is_some_and(Value::is_string)))
            && map.get(key).is_some_and(Value::is_string)
        {
            continue;
        }
        let Some(value) = map.get_mut(key) else { continue };
        walk.path.push(Seg::Key(key.clone()));
        let free_parent = walk.path.len() == 2 && matches!(walk.path.first(), Some(Seg::Key(k)) if walk.is_free_form(k));
        let nested = matches!(value, Value::Object(_)) || matches!(value, Value::Array(a) if !is_small_numeric(a));
        let label = if free_parent { key.clone() } else { field_label(key) };
        if nested {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(label.clone()).color(tk.text_dim));
                if free_parent && ui.small_button("×").clicked() {
                    remove = Some(key.clone());
                }
            });
            let mut inner = false;
            ui.indent(walk.id(), |ui| {
                inner = edit_value(ui, value, walk, key);
            });
            changed |= inner;
        } else {
            ui.horizontal(|ui| {
                ui.add_sized(vec2(tk.form_label_width, tk.control_height), egui::Label::new(label.clone()).truncate());
                changed |= edit_value(ui, value, walk, key);
                if free_parent {
                    let r = ui.small_button("×");
                    solidcraft_ui_registry::publish_target(&format!("game_editor.inspector.remove_field.{key}"), r.rect);
                    if r.clicked() {
                        remove = Some(key.clone());
                    }
                } else if !value.is_null() && walk.accepts(&Value::Null) {
                    let r = ui.small_button(t("game_editor.inspector.clear"));
                    solidcraft_ui_registry::publish_target(&format!("game_editor.inspector.clear.{key}"), r.rect);
                    if r.clicked() {
                        *value = Value::Null;
                        changed = true;
                    }
                }
            });
        }
        walk.path.pop();
    }
    if let Some(k) = remove {
        map.remove(&k);
        changed = true;
    }
    changed
}

/// A fixed-size vector or colour: drawn on one line.
fn is_small_numeric(a: &[Value]) -> bool {
    !a.is_empty() && a.len() <= 4 && a.iter().all(Value::is_number)
}

fn edit_value(ui: &mut Ui, value: &mut Value, walk: &mut Walk<'_>, key: &str) -> bool {
    let tk = tokens();
    // Externally tagged variants ({"perspective": {…}}) and string choices.
    if let Some(hint) = walk.hint(key).cloned() {
        let single_key = |v: &Value| v.as_object().filter(|m| m.len() == 1).and_then(|m| m.keys().next().cloned());
        if hint.choices.iter().all(|c| single_key(c).is_some()) && single_key(value).is_some() {
            let current = single_key(value).unwrap_or_default();
            let mut picked = None;
            ui.horizontal_wrapped(|ui| {
                for choice in &hint.choices {
                    let name = single_key(choice).unwrap_or_default();
                    let r = ui.selectable_label(name == current, choice_label(&name));
                    solidcraft_ui_registry::publish_target(&format!("game_editor.inspector.choice.{key}.{name}"), r.rect);
                    if r.clicked() && name != current {
                        picked = Some(choice.clone());
                    }
                }
            });
            if let Some(p) = picked {
                *value = p;
                return true;
            }
            let mut changed = false;
            if let Value::Object(m) = value {
                walk.path.push(Seg::Key(current.clone()));
                if let Some(Value::Object(inner)) = m.get_mut(&current) {
                    changed = edit_object(ui, inner, walk, false);
                }
                walk.path.pop();
            }
            return changed;
        }
        if hint.choices.iter().all(Value::is_string)
            && let Value::String(current) = value
        {
            let mut picked = None;
            for choice in hint.choices.iter().filter_map(Value::as_str) {
                let r = ui.selectable_label(choice == current, choice_label(choice));
                solidcraft_ui_registry::publish_target(&format!("game_editor.inspector.choice.{key}.{choice}"), r.rect);
                if r.clicked() && choice != current {
                    picked = Some(choice.to_owned());
                }
            }
            if let Some(p) = picked {
                *value = Value::String(p);
                return true;
            }
            return false;
        }
    }
    match value {
        Value::Null => {
            ui.label(egui::RichText::new(t("game_editor.inspector.not_set")).color(tk.text_dim));
            let r = ui.small_button(t("game_editor.inspector.set"));
            solidcraft_ui_registry::publish_target(&format!("game_editor.inspector.set.{key}"), r.rect);
            if r.clicked() {
                let candidates =
                    [serde_json::json!(0.0), serde_json::json!(""), serde_json::json!(false), serde_json::json!([]), serde_json::json!({})];
                if let Some(c) = candidates.into_iter().find(|c| walk.accepts(c)) {
                    *value = c;
                    return true;
                }
                walk.refused = true;
            }
            false
        }
        Value::Bool(b) => {
            let r = ui.checkbox(b, "");
            solidcraft_ui_registry::publish_target(&format!("game_editor.inspector.bool.{key}"), r.rect);
            r.changed()
        }
        Value::Number(n) => edit_number(ui, n, key),
        Value::String(s) => {
            let id = walk.id();
            let (r, committed) = committed_text(ui, id, s, (ui.available_width() - 48.0).max(60.0));
            solidcraft_ui_registry::publish_target(&format!("game_editor.inspector.text.{key}"), r.rect);
            if let Some(c) = committed {
                *s = c;
                return true;
            }
            false
        }
        Value::Array(items) if is_small_numeric(items) => {
            let mut changed = false;
            if key.contains("color") {
                let rgba: Vec<f32> = items.iter().map(|v| v.as_f64().unwrap_or(0.0).clamp(0.0, 1.0) as f32).collect();
                swatch(ui, &rgba);
            }
            for (i, item) in items.iter_mut().enumerate() {
                if let Value::Number(n) = item {
                    changed |= edit_number(ui, n, &format!("{key}.{i}"));
                }
            }
            changed
        }
        Value::Array(items) => {
            let mut changed = false;
            let mut remove = None;
            ui.vertical(|ui| {
                let shown = items.len().min(MAX_ITEMS);
                for i in 0..shown {
                    walk.path.push(Seg::Index(i));
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(format!("{}", i + 1)).color(tk.text_dim));
                        if let Some(item) = items.get_mut(i) {
                            changed |= edit_value(ui, item, walk, key);
                        }
                        if ui.small_button("×").clicked() {
                            remove = Some(i);
                        }
                    });
                    walk.path.pop();
                }
                if items.len() > shown {
                    ui.label(egui::RichText::new(format!("… {}", items.len() - shown)).color(tk.text_dim));
                }
                let add = ui.small_button(t("game_editor.inspector.add_item"));
                solidcraft_ui_registry::publish_target(&format!("game_editor.inspector.add_item.{key}"), add.rect);
                if add.clicked() && items.len() < MAX_ITEMS {
                    let mut candidates: Vec<Value> = items.last().cloned().into_iter().collect();
                    candidates.extend([
                        serde_json::json!(["", ""]),
                        serde_json::json!(""),
                        serde_json::json!(0.0),
                        serde_json::json!(false),
                        serde_json::json!({}),
                    ]);
                    let found = candidates.into_iter().find(|c| {
                        let mut grown = items.clone();
                        grown.push(c.clone());
                        walk.accepts(&Value::Array(grown))
                    });
                    match found {
                        Some(c) => {
                            items.push(c);
                            changed = true;
                        }
                        None => walk.refused = true,
                    }
                }
            });
            if let Some(i) = remove
                && i < items.len()
            {
                items.remove(i);
                changed = true;
            }
            changed
        }
        Value::Object(map) => {
            let free = walk.path.len() == 1 && walk.is_free_form(key);
            let mut changed = edit_object(ui, map, walk, false);
            if free {
                changed |= add_field_row(ui, map, walk.id(), key);
            }
            changed
        }
    }
}

fn edit_number(ui: &mut Ui, n: &mut serde_json::Number, handle: &str) -> bool {
    let tk = tokens();
    let width = (tk.control_height * 2.6).max(48.0);
    let r;
    let mut changed = false;
    if let Some(mut i) = n.as_i64() {
        r = ui.add_sized(
            vec2(width, tk.control_height),
            egui::DragValue::new(&mut i)
                .speed(0.1)
                .range(-1_000_000_000..=1_000_000_000)
                .clamp_existing_to_range(false)
                .custom_formatter(|v, _| format!("{v:.0}")),
        );
        if r.changed() {
            *n = serde_json::Number::from(i);
            changed = true;
        }
    } else {
        let mut v = n.as_f64().unwrap_or(0.0);
        let speed = (v.abs() * 0.01).clamp(0.001, 1000.0);
        r = ui.add_sized(
            vec2(width, tk.control_height),
            egui::DragValue::new(&mut v).speed(speed).max_decimals(6).range(-NUMBER_LIMIT..=NUMBER_LIMIT).clamp_existing_to_range(false),
        );
        if r.changed()
            && let Some(new) = serde_json::Number::from_f64(finite(v, NUMBER_LIMIT))
        {
            *n = new;
            changed = true;
        }
    }
    solidcraft_ui_registry::publish_target(&format!("game_editor.inspector.number.{handle}"), r.rect);
    changed
}

/// A colour swatch (RGB or RGBA in 0..1), on a checker when it is see-through.
pub(crate) fn swatch(ui: &mut Ui, rgba: &[f32]) {
    let tk = tokens();
    let (rect, _) = ui.allocate_exact_size(vec2(tk.control_height, tk.control_height), Sense::hover());
    let c = |i: usize, d: f32| rgba.get(i).copied().unwrap_or(d);
    let color = Color32::from_rgba_unmultiplied(to_u8(c(0, 0.0)), to_u8(c(1, 0.0)), to_u8(c(2, 0.0)), to_u8(c(3, 1.0)));
    let painter = ui.painter();
    if c(3, 1.0) < 1.0 {
        // A checker under a see-through colour.
        let half = rect.width() / 2.0;
        for r in [egui::Rect::from_min_size(rect.min, vec2(half, half)), egui::Rect::from_min_size(rect.min + vec2(half, half), vec2(half, half))] {
            painter.rect_filled(r, CornerRadius::ZERO, tk.text_dim);
        }
    }
    painter.rect_filled(rect, CornerRadius::same(tk.radius_sm), color);
    painter.rect_stroke(rect, CornerRadius::same(tk.radius_sm), Stroke::new(1.0, tk.border), StrokeKind::Inside);
}

/// A 0..1 channel as a byte.
pub(crate) fn to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// The row that adds a field to a free-form object: a name and a type.
fn add_field_row(ui: &mut Ui, map: &mut Map<String, Value>, id: Id, field: &str) -> bool {
    let name_id = id.with("new_field");
    let mut name: String = ui.data(|d| d.get_temp::<String>(name_id)).unwrap_or_default();
    let mut added = false;
    ui.horizontal(|ui| {
        let r = ui.add(egui::TextEdit::singleline(&mut name).hint_text(t("game_editor.inspector.new_field")).desired_width(120.0));
        solidcraft_ui_registry::publish_target(&format!("game_editor.inspector.new_field.{field}"), r.rect);
        let key = name.trim().to_owned();
        let ok = !key.is_empty() && key.len() <= 128 && !map.contains_key(&key) && map.len() < MAX_ITEMS;
        for (kind, value) in [("number", serde_json::json!(0.0)), ("text", serde_json::json!("")), ("bool", serde_json::json!(false))] {
            let label = match kind {
                "number" => t("game_editor.inspector.add_number"),
                "text" => t("game_editor.inspector.add_text"),
                _ => t("game_editor.inspector.add_bool"),
            };
            let b = ui.add_enabled(ok, egui::Button::new(label).small());
            solidcraft_ui_registry::publish_target(&format!("game_editor.inspector.add_field.{field}.{kind}"), b.rect);
            if b.clicked() && ok {
                map.insert(key.clone(), value);
                added = true;
            }
        }
    });
    if added {
        name.clear();
    }
    if name.len() > 128 {
        name.truncate(crate::hierarchy::floor_char_boundary(&name, 128));
    }
    ui.data_mut(|d| d.insert_temp(name_id, name));
    added
}
