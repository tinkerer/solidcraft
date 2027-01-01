//! Input as the game sees it: named actions bound to keys, buttons and axes, so behaviours read
//! `fire` or `throttle`, never a key code, and players can rebind.
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// A physical input, by a stable name: `key:W`, `key:Space`, `mouse:left`, `pad:south`,
/// `axis:pad_left_x`, `pointer:x`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct InputBinding(pub String);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct InputAction {
    pub name: String,
    /// Inputs that press the action (value +1).
    pub positive: Vec<InputBinding>,
    /// Inputs that push it the other way (value −1), for axes built from two keys.
    pub negative: Vec<InputBinding>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct InputMap {
    pub actions: Vec<InputAction>,
}

/// What is held this frame, filled by the host (editor Game View, native player, web player).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct InputState {
    held: BTreeSet<String>,
    pressed: BTreeSet<String>,
    released: BTreeSet<String>,
    axes: BTreeMap<String, f64>,
    /// Pointer position in the Game View, 0..1 from the top left.
    pub pointer: [f64; 2],
}

impl InputState {
    /// Call at the start of a frame: presses and releases last one frame.
    pub fn begin_frame(&mut self) {
        self.pressed.clear();
        self.released.clear();
    }

    pub fn press(&mut self, binding: &str) {
        if self.held.insert(binding.to_owned()) {
            self.pressed.insert(binding.to_owned());
        }
    }

    pub fn release(&mut self, binding: &str) {
        if self.held.remove(binding) {
            self.released.insert(binding.to_owned());
        }
    }

    /// An analogue input (stick, trigger), clamped to −1..1; NaN counts as 0.
    pub fn set_axis(&mut self, binding: &str, value: f64) {
        let v = if value.is_finite() { value.clamp(-1.0, 1.0) } else { 0.0 };
        self.axes.insert(binding.to_owned(), v);
    }

    pub fn is_held(&self, binding: &str) -> bool {
        self.held.contains(binding)
    }

    /// One binding's value, −1..1: its axis value if it has one, else 1 while held.
    pub fn value(&self, binding: &str) -> f64 {
        match self.axes.get(binding) {
            Some(v) => *v,
            None => f64::from(u8::from(self.held.contains(binding))),
        }
    }

    /// The action's value this frame, −1..1.
    pub fn action(&self, map: &InputMap, name: &str) -> f64 {
        let Some(action) = map.actions.iter().find(|a| a.name == name) else { return 0.0 };
        let value = |b: &InputBinding| -> f64 {
            match self.axes.get(&b.0) {
                Some(v) => *v,
                None => f64::from(u8::from(self.held.contains(&b.0))),
            }
        };
        let pos = action.positive.iter().map(value).fold(0.0, f64::max);
        let neg = action.negative.iter().map(value).fold(0.0, f64::max);
        (pos - neg).clamp(-1.0, 1.0)
    }

    /// The action went down this frame.
    pub fn action_pressed(&self, map: &InputMap, name: &str) -> bool {
        map.actions.iter().find(|a| a.name == name).is_some_and(|a| a.positive.iter().any(|b| self.pressed.contains(&b.0)))
    }
}
