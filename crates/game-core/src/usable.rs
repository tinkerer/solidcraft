//! Objects people can pick and use in the player: what the info panel shows about them, and the
//! controls they offer (buttons, toggles, sliders, jog axes, choices) that send values to the
//! game's behaviours.
//!
//! An object's [`Usable`] lives in its [`USABLE_KIND`] custom component:
//!
//! ```json
//! {"type": "custom", "kind": "usable", "data": {
//!   "title": "Light tank", "labels": ["armour"], "fields": [{"label": "Mass", "value": "18 t"}],
//!   "controls": [
//!     {"id": "fire", "label": "Fire", "kind": "button", "key": "key:F", "tone": "danger", "hotspot": true},
//!     {"id": "turret", "label": "Turret", "kind": "jog", "min": -3.14, "max": 3.14, "speed": 0.8,
//!      "key": "key:L", "key_back": "key:J", "drive": {"object": "Turret pivot", "axis": [0, 0, 1]}}
//!   ]}}
//! ```
//!
//! Using a control ([`use_control`]) stores its value in the component's `values` (so behaviours
//! read it back with [`control_value`]) and sends the [`USE_MESSAGE`] message from the object,
//! with a [`UseEvent`] as its data. TypeScript behaviours get it in `onUse`, Rust behaviours in
//! `on_use`, Logic Graphs in the *When used* node.
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

use crate::{Component, GameError, GameEvent, GameObject, MAX_COMPONENTS, ObjectId, Vec3, World};

/// The custom component kind that makes an object usable.
pub const USABLE_KIND: &str = "usable";
/// The message a used control sends (from the object, data: a [`UseEvent`]).
pub const USE_MESSAGE: &str = "use";
/// The most controls one object may offer.
pub const MAX_CONTROLS: usize = 64;
/// The most info fields or labels one object may carry.
pub const MAX_FIELDS: usize = 64;
/// The longest text in a usable component, in characters.
pub const MAX_TEXT: usize = 400;

/// What a control looks like and how its value moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ControlKind {
    /// A push: value 1 each time.
    #[default]
    Button,
    /// On (1) or off (0).
    Toggle,
    /// A value from `min` to `max`, in `step`s when `step` > 0.
    Slider,
    /// Held one way or the other, the value moves at `speed` per second within `min`..`max`.
    Jog,
    /// One of `options`; the value is the option's index.
    Choice,
}

/// How a control is drawn: plain, the main action, or a stop / danger action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ControlTone {
    #[default]
    Normal,
    Primary,
    Danger,
}

/// How a driven object moves with its control's value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DriveMotion {
    /// Turns about `axis` by the value, in radians.
    #[default]
    Rotate,
    /// Moves along `axis` by the value, in metres.
    Slide,
}

/// A control that moves an object directly, the way a joint does: the object (a child by name or
/// path, else any object with that name) turns or slides from where it started by the value. The
/// game allows it by declaring it; behaviours still get the use event.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Drive {
    /// The object to move (empty: the usable object itself).
    pub object: String,
    pub motion: DriveMotion,
    /// In the driven object's own frame.
    pub axis: Vec3,
}

impl Default for Drive {
    fn default() -> Self {
        Drive { object: String::new(), motion: DriveMotion::Rotate, axis: [0.0, 0.0, 1.0] }
    }
}

/// One control on a usable object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Control {
    /// Stable name behaviours see (`fire`, `e_stop`, `jog_x`).
    pub id: String,
    /// What the panel shows (empty: the id).
    pub label: String,
    pub kind: ControlKind,
    pub min: f64,
    pub max: f64,
    /// Slider steps (0: continuous).
    pub step: f64,
    /// The starting value.
    pub value: f64,
    /// Jog: units per second.
    pub speed: f64,
    /// Shown after the value (`m/s`, `°`).
    pub unit: String,
    /// Choice: the options' labels.
    pub options: Vec<String>,
    /// A key that uses it (`key:F`): presses a button, flips a toggle, jogs forward, next choice.
    /// Only when the game does not bind the key itself.
    pub key: String,
    /// Jog backward / previous choice.
    pub key_back: String,
    pub tone: ControlTone,
    /// Also show it on the object in the view, not only in the info panel.
    pub hotspot: bool,
    pub drive: Option<Drive>,
}

impl Default for Control {
    fn default() -> Self {
        Control {
            id: String::new(),
            label: String::new(),
            kind: ControlKind::Button,
            min: 0.0,
            max: 1.0,
            step: 0.0,
            value: 0.0,
            speed: 1.0,
            unit: String::new(),
            options: Vec::new(),
            key: String::new(),
            key_back: String::new(),
            tone: ControlTone::Normal,
            hotspot: false,
            drive: None,
        }
    }
}

impl Control {
    pub fn display_label(&self) -> &str {
        if self.label.is_empty() { &self.id } else { &self.label }
    }

    /// `min..=max` in order.
    pub fn range(&self) -> (f64, f64) {
        match self.kind {
            ControlKind::Button | ControlKind::Toggle => (0.0, 1.0),
            ControlKind::Choice => (0.0, self.options.len().saturating_sub(1) as f64),
            ControlKind::Slider | ControlKind::Jog => {
                if self.min <= self.max {
                    (self.min, self.max)
                } else {
                    (self.max, self.min)
                }
            }
        }
    }

    /// A value this control can hold: finite, in range, on a step, 0/1 for toggles, an index for
    /// choices. A value that is not finite gives the control's starting value.
    pub fn clamp(&self, v: f64) -> f64 {
        let v = if v.is_finite() { v } else { self.value };
        let (lo, hi) = self.range();
        let v = v.clamp(lo, hi);
        match self.kind {
            ControlKind::Toggle => {
                if v >= 0.5 {
                    1.0
                } else {
                    0.0
                }
            }
            ControlKind::Choice => v.round(),
            ControlKind::Slider if self.step > 0.0 => (lo + ((v - lo) / self.step).round() * self.step).clamp(lo, hi),
            _ => v,
        }
    }

    fn validate(&self) -> Result<(), GameError> {
        for (what, s) in [("id", &self.id), ("label", &self.label), ("unit", &self.unit), ("key", &self.key), ("key_back", &self.key_back)] {
            check_text(what, s)?;
        }
        if self.options.len() > MAX_FIELDS {
            return Err(GameError::Invalid(format!("control {:?}: more than {MAX_FIELDS} options", self.id)));
        }
        for o in &self.options {
            check_text("option", o)?;
        }
        let finite = [self.min, self.max, self.step, self.value, self.speed].iter().all(|v| v.is_finite());
        if !finite {
            return Err(GameError::NotFinite { field: "control" });
        }
        if let Some(d) = &self.drive {
            check_text("drive object", &d.object)?;
            if !d.axis.iter().all(|v| v.is_finite()) {
                return Err(GameError::NotFinite { field: "drive axis" });
            }
        }
        Ok(())
    }
}

/// A line of the info panel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct InfoField {
    pub label: String,
    pub value: String,
}

/// The [`USABLE_KIND`] component: what the player shows about an object and the controls it
/// offers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Usable {
    /// The info panel's heading (empty: the object's name).
    pub title: String,
    pub description: String,
    /// Short tags shown as chips.
    pub labels: Vec<String>,
    pub fields: Vec<InfoField>,
    pub controls: Vec<Control>,
    /// The controls' current values, by id (missing: the control's starting value). The player
    /// and behaviours write it.
    pub values: BTreeMap<String, f64>,
    /// Where hotspots sit, in the object's frame.
    pub hotspot: Vec3,
    /// Whether clicking the object selects it (false: it is passed through).
    pub pickable: bool,
}

impl Default for Usable {
    fn default() -> Self {
        Usable {
            title: String::new(),
            description: String::new(),
            labels: Vec::new(),
            fields: Vec::new(),
            controls: Vec::new(),
            values: BTreeMap::new(),
            hotspot: [0.0; 3],
            pickable: true,
        }
    }
}

fn check_text(what: &str, s: &str) -> Result<(), GameError> {
    if s.chars().count() > MAX_TEXT {
        return Err(GameError::Invalid(format!("usable: {what} is longer than {MAX_TEXT} characters")));
    }
    Ok(())
}

impl Usable {
    /// The object's usable component, checked; `Ok(None)` when it has none.
    pub fn read(o: &GameObject) -> Result<Option<Usable>, GameError> {
        match o.component(USABLE_KIND) {
            Some(Component::Custom { data, .. }) => {
                let u: Usable = serde_json::from_value(data.clone()).map_err(|e| GameError::Invalid(format!("{}: usable: {e}", o.name)))?;
                u.validate()?;
                Ok(Some(u))
            }
            _ => Ok(None),
        }
    }

    /// Writes it into the object's usable component (adding one if needed).
    pub fn write(&self, o: &mut GameObject) -> Result<(), GameError> {
        let data = serde_json::to_value(self).map_err(|e| GameError::Invalid(e.to_string()))?;
        if let Some(Component::Custom { data: d, .. }) = o.component_mut(USABLE_KIND) {
            *d = data;
            return Ok(());
        }
        if o.components.len() >= MAX_COMPONENTS {
            return Err(GameError::TooManyComponents(o.id, MAX_COMPONENTS));
        }
        o.components.push(Component::Custom { kind: USABLE_KIND.to_owned(), data });
        Ok(())
    }

    pub fn validate(&self) -> Result<(), GameError> {
        check_text("title", &self.title)?;
        check_text("description", &self.description)?;
        if self.controls.len() > MAX_CONTROLS {
            return Err(GameError::Invalid(format!("usable: more than {MAX_CONTROLS} controls")));
        }
        if self.fields.len() > MAX_FIELDS || self.labels.len() > MAX_FIELDS || self.values.len() > MAX_CONTROLS * 4 {
            return Err(GameError::Invalid(format!("usable: more than {MAX_FIELDS} fields or labels")));
        }
        for l in &self.labels {
            check_text("label", l)?;
        }
        for f in &self.fields {
            check_text("field label", &f.label)?;
            check_text("field value", &f.value)?;
        }
        let mut ids = std::collections::BTreeSet::new();
        for c in &self.controls {
            c.validate()?;
            if !ids.insert(c.id.as_str()) {
                return Err(GameError::Invalid(format!("usable: two controls are named {:?}", c.id)));
            }
        }
        if !self.hotspot.iter().all(|v| v.is_finite()) || !self.values.values().all(|v| v.is_finite()) {
            return Err(GameError::NotFinite { field: "usable" });
        }
        Ok(())
    }

    pub fn control(&self, id: &str) -> Option<&Control> {
        self.controls.iter().find(|c| c.id == id)
    }

    /// A control's current value (its starting value until it is used).
    pub fn value(&self, id: &str) -> Option<f64> {
        let c = self.control(id)?;
        Some(c.clamp(self.values.get(id).copied().unwrap_or(c.value)))
    }
}

/// What a used control sends: the [`USE_MESSAGE`] message's data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UseEvent {
    /// The usable object's id.
    pub object: u64,
    pub control: String,
    pub value: f64,
    pub kind: ControlKind,
}

impl UseEvent {
    pub fn to_json(&self) -> Json {
        serde_json::to_value(self).unwrap_or(Json::Null)
    }

    /// The use event a game event carries, if it is one.
    pub fn from_event(e: &GameEvent) -> Option<UseEvent> {
        match e {
            GameEvent::Message { name, data, .. } if name == USE_MESSAGE => UseEvent::from_json(data),
            _ => None,
        }
    }

    pub fn from_json(data: &Json) -> Option<UseEvent> {
        let e: UseEvent = serde_json::from_value(data.clone()).ok()?;
        e.value.is_finite().then_some(e)
    }
}

/// Uses `control` on `object` with `value`: the value is fitted to the control, stored in the
/// object's usable component and sent as a [`USE_MESSAGE`] from the object. Returns the stored
/// value.
pub fn use_control(world: &mut World, object: ObjectId, control: &str, value: f64) -> Result<f64, GameError> {
    let o = world.scene.get_mut(object).ok_or(GameError::NoObject(object))?;
    let mut u = Usable::read(o)?.ok_or_else(|| GameError::Invalid(format!("{} has no controls", o.name)))?;
    let c = u.control(control).ok_or_else(|| GameError::Invalid(format!("{} has no control {control:?}", o.name)))?;
    let kind = c.kind;
    let v = c.clamp(value);
    u.values.insert(control.to_owned(), v);
    u.write(o)?;
    let event = UseEvent { object: object.0, control: control.to_owned(), value: v, kind };
    world.message(USE_MESSAGE, Some(object), event.to_json());
    Ok(v)
}

/// A control's current value on an object, if it has that control.
pub fn control_value(world: &World, object: ObjectId, control: &str) -> Option<f64> {
    let o = world.scene.get(object)?;
    Usable::read(o).ok().flatten()?.value(control)
}

/// Sets a control's value without sending a use event (a behaviour resetting a toggle, say).
pub fn set_control_value(world: &mut World, object: ObjectId, control: &str, value: f64) -> Result<f64, GameError> {
    let o = world.scene.get_mut(object).ok_or(GameError::NoObject(object))?;
    let mut u = Usable::read(o)?.ok_or_else(|| GameError::Invalid(format!("{} has no controls", o.name)))?;
    let v = u.control(control).ok_or_else(|| GameError::Invalid(format!("{} has no control {control:?}", o.name)))?.clamp(value);
    u.values.insert(control.to_owned(), v);
    u.write(o)?;
    Ok(v)
}
