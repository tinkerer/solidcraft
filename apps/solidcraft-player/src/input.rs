//! Physical input, named the way a game's input map binds it.
//!
//! - Keys: `key:` and the key's name by position on a US layout, so WASD stays WASD on any
//!   keyboard: `key:W`, `key:7`, `key:Space`, `key:Up`, `key:LeftShift`, `key:F1`. Both hosts
//!   start from the W3C `code` names (`KeyW`, `Digit7`, `ArrowUp`, `ShiftLeft`), which the web
//!   gives as `KeyboardEvent.code` and winit's `KeyCode` variants are named after.
//! - Mouse buttons: `mouse:left`, `mouse:right`, `mouse:middle`, `mouse:back`, `mouse:forward`.
//! - Mouse wheel: each notch presses and releases `mouse:wheel_up` or `mouse:wheel_down` at once,
//!   so exactly one step sees it as pressed (`InputState::action_pressed`).
//! - Pointer: `InputState::pointer`, 0..1 from the top left of the view, also as the axes
//!   `pointer:x` and `pointer:y` so an input map can bind it (mouse aiming); `InputState::viewport`
//!   is the view's size in pixels, so a game can turn the pointer into a ray.
//! - Gamepads (standard layout): buttons `pad:south`, `pad:east`, `pad:west`, `pad:north`,
//!   `pad:left_shoulder`, …, `pad:dpad_up`; sticks `axis:pad_left_x`, `axis:pad_left_y`,
//!   `axis:pad_right_x`, `axis:pad_right_y` (+Y is up), triggers `axis:pad_left_trigger`,
//!   `axis:pad_right_trigger` (0..1).
use game_core::InputState;

/// Sets the pointer, 0..1 from the top left of the view, as `InputState::pointer` and as the
/// axes `pointer:x` and `pointer:y`.
pub fn set_pointer(input: &mut InputState, x: f64, y: f64) {
    let x = if x.is_finite() { x.clamp(0.0, 1.0) } else { 0.5 };
    let y = if y.is_finite() { y.clamp(0.0, 1.0) } else { 0.5 };
    input.pointer = [x, y];
    input.set_axis("pointer:x", x);
    input.set_axis("pointer:y", y);
}

/// The binding for a W3C key `code` (`KeyW` → `key:W`); `None` for an empty or overlong code.
pub fn key_binding(code: &str) -> Option<String> {
    if code.is_empty() || code.len() > 32 || !code.is_ascii() {
        return None;
    }
    let name = if let Some(l) = code.strip_prefix("Key").filter(|l| l.len() == 1) {
        l.to_owned()
    } else if let Some(d) = code.strip_prefix("Digit").filter(|d| d.len() == 1) {
        d.to_owned()
    } else if let Some(a) = code.strip_prefix("Arrow") {
        a.to_owned()
    } else if let Some(side) = ["Shift", "Control", "Alt", "Meta"].iter().find_map(|m| {
        code.strip_prefix(m).and_then(|s| match s {
            "Left" => Some(format!("Left{m}")),
            "Right" => Some(format!("Right{m}")),
            _ => None,
        })
    }) {
        side
    } else {
        match code {
            // winit's names for the OS keys
            "SuperLeft" => "LeftMeta".to_owned(),
            "SuperRight" => "RightMeta".to_owned(),
            other => other.to_owned(),
        }
    };
    Some(format!("key:{name}"))
}

/// The binding for a mouse button by the DOM's `MouseEvent.button` number.
pub fn mouse_binding(button: i16) -> Option<&'static str> {
    Some(match button {
        0 => "mouse:left",
        1 => "mouse:middle",
        2 => "mouse:right",
        3 => "mouse:back",
        4 => "mouse:forward",
        _ => return None,
    })
}

/// Standard-layout gamepad buttons by index (the Gamepad API's "standard" mapping).
pub const PAD_BUTTONS: &[&str] = &[
    "pad:south",
    "pad:east",
    "pad:west",
    "pad:north",
    "pad:left_shoulder",
    "pad:right_shoulder",
    "pad:left_trigger",
    "pad:right_trigger",
    "pad:select",
    "pad:start",
    "pad:left_stick",
    "pad:right_stick",
    "pad:dpad_up",
    "pad:dpad_down",
    "pad:dpad_left",
    "pad:dpad_right",
    "pad:mode",
];

/// Standard-layout stick axes by index.
pub const PAD_AXES: [&str; 4] = ["axis:pad_left_x", "axis:pad_left_y", "axis:pad_right_x", "axis:pad_right_y"];

/// Stick travel below this counts as centred.
pub const DEADZONE: f64 = 0.15;

/// A trigger counts as a pressed button past this.
const TRIGGER_PRESS: f64 = 0.5;

/// One gamepad's state this frame, in the standard layout.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PadSnapshot {
    /// Button values 0..1 by index.
    pub buttons: Vec<f64>,
    /// Axis values −1..1 by index, as the device reports them (+Y down).
    pub axes: Vec<f64>,
}

/// Gamepad buttons held last frame, so presses and releases are edges.
#[derive(Debug, Clone, Default)]
pub struct PadTracker {
    held: Vec<bool>,
}

impl PadTracker {
    /// Applies the first connected pad (or none) to the input state.
    pub fn apply(&mut self, pad: Option<&PadSnapshot>, input: &mut InputState) {
        let empty = PadSnapshot::default();
        let pad = pad.unwrap_or(&empty);
        self.held.resize(PAD_BUTTONS.len(), false);
        for (i, name) in PAD_BUTTONS.iter().enumerate() {
            let v = pad.buttons.get(i).copied().filter(|v| v.is_finite()).unwrap_or(0.0);
            let down = v > TRIGGER_PRESS;
            match (self.held.get(i).copied().unwrap_or(false), down) {
                (false, true) => input.press(name),
                (true, false) => input.release(name),
                _ => {}
            }
            if let Some(h) = self.held.get_mut(i) {
                *h = down;
            }
        }
        for (i, name) in PAD_AXES.iter().enumerate() {
            let raw = pad.axes.get(i).copied().filter(|v| v.is_finite()).unwrap_or(0.0);
            // Devices report +Y down; games read +Y up.
            let v = if i % 2 == 1 { -raw } else { raw };
            input.set_axis(name, if v.abs() < DEADZONE { 0.0 } else { v });
        }
        input.set_axis("axis:pad_left_trigger", pad.buttons.get(6).copied().unwrap_or(0.0).clamp(0.0, 1.0));
        input.set_axis("axis:pad_right_trigger", pad.buttons.get(7).copied().unwrap_or(0.0).clamp(0.0, 1.0));
    }
}

/// Bindings held now, so a host can release them all when the window loses focus (a key
/// released while another window has focus never arrives).
#[derive(Debug, Clone, Default)]
pub struct HeldKeys {
    held: Vec<String>,
}

impl HeldKeys {
    pub fn press(&mut self, input: &mut InputState, binding: &str) {
        if !self.held.iter().any(|h| h == binding) && self.held.len() < 256 {
            self.held.push(binding.to_owned());
        }
        input.press(binding);
    }

    pub fn release(&mut self, input: &mut InputState, binding: &str) {
        self.held.retain(|h| h != binding);
        input.release(binding);
    }

    pub fn release_all(&mut self, input: &mut InputState) {
        for h in self.held.drain(..) {
            input.release(&h);
        }
    }
}
