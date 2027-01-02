//! Text over the game: what the game asks to show, and what went wrong.
//!
//! A game shows text by sending a message (from TypeScript `game.send(...)`, a Logic Graph's
//! Send Message node or a Rust behaviour):
//!
//! | message | data | shows |
//! |---|---|---|
//! | `hud` | `"text"` | the text in the main slot |
//! | `hud` | `{"slot": "score", "text": "Score 120"}` | the text in that slot (slots are sorted by name) |
//! | `hud` | `{"slot": "score"}` or `{"slot": "score", "text": ""}` | clears that slot |
//! | `hud.clear` | anything | clears every slot |
//! | `logic.print` | a value | a line in the log (the last [`LOG_LINES`]) |
//!
//! Behaviour errors (`logic.error`, `script.error`, `behaviour_error`) go to the log too,
//! marked as errors. Hosts draw [`Hud::text`]: the web page in an overlay, the native window in
//! its title and on stdout.
//!
//! A game can also publish a text panel as a `custom` component of kind `hud` on any object:
//! `{"text": "...", "box": [x0, y0, x1, y1]}`, where `box` (optional) is a rectangle to outline in
//! view fractions from the top left (a selection box). [`of_world`] reads it; the web host draws
//! it below the message slots, and the headless report includes its text.
use std::collections::{BTreeMap, VecDeque};

use game_core::{Component, GameEvent, World};
use serde_json::Value;

/// The message that sets a slot.
pub const HUD_MESSAGE: &str = "hud";
/// The message that clears every slot.
pub const HUD_CLEAR: &str = "hud.clear";
/// The slot `hud` with plain text sets.
pub const MAIN_SLOT: &str = "main";
/// Log lines kept.
pub const LOG_LINES: usize = 6;
/// Slots kept (later ones are ignored).
pub const MAX_SLOTS: usize = 32;
/// The longest text kept, in characters.
pub const MAX_TEXT: usize = 400;

const ERROR_MESSAGES: &[&str] = &["logic.error", "script.error", crate::systems::BEHAVIOUR_ERROR];

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Hud {
    pub slots: BTreeMap<String, String>,
    /// Newest last; `(is_error, text)`.
    pub log: VecDeque<(bool, String)>,
    /// Bumped on every change, so hosts redraw only then.
    pub revision: u64,
}

fn clip(s: &str) -> String {
    s.chars().filter(|c| !c.is_control() || *c == '\n').take(MAX_TEXT).collect()
}

fn as_text(v: &Value) -> String {
    match v {
        Value::String(s) => clip(s),
        Value::Null => String::new(),
        other => clip(&other.to_string()),
    }
}

impl Hud {
    /// Takes in one event (others are ignored).
    pub fn apply(&mut self, event: &GameEvent) {
        let GameEvent::Message { name, data, .. } = event else { return };
        match name.as_str() {
            HUD_MESSAGE => {
                let (slot, text) = match data {
                    Value::Object(m) => {
                        let slot = m.get("slot").and_then(Value::as_str).map_or_else(|| MAIN_SLOT.to_owned(), |s| clip(s).chars().take(64).collect());
                        (slot, m.get("text").map(as_text).unwrap_or_default())
                    }
                    other => (MAIN_SLOT.to_owned(), as_text(other)),
                };
                if text.is_empty() {
                    self.slots.remove(&slot);
                } else if self.slots.len() < MAX_SLOTS || self.slots.contains_key(&slot) {
                    self.slots.insert(slot, text);
                }
            }
            HUD_CLEAR => self.slots.clear(),
            "logic.print" => self.push(false, as_text(data)),
            n if ERROR_MESSAGES.contains(&n) => {
                let text = match data {
                    Value::Object(m) => m.get("message").map_or_else(|| as_text(data), as_text),
                    other => as_text(other),
                };
                self.push(true, text);
            }
            _ => return,
        }
        self.revision += 1;
    }

    fn push(&mut self, error: bool, text: String) {
        if self.log.len() >= LOG_LINES {
            self.log.pop_front();
        }
        self.log.push_back((error, text));
    }

    /// The slots (in name order) then the log, one per line.
    pub fn text(&self) -> String {
        let mut lines: Vec<String> = self.slots.values().cloned().collect();
        lines.extend(self.log.iter().map(|(e, t)| if *e { format!("⚠ {t}") } else { t.clone() }));
        lines.join("\n")
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty() && self.log.is_empty()
    }
}

/// The component kind of a published panel.
pub const PANEL_KIND: &str = "hud";
/// The most panel text shown (a hostile game cannot flood the page).
pub const MAX_PANEL_TEXT: usize = 8 * 1024;

/// A text panel (and optional selection box) a game publishes in a `hud` component.
#[derive(Debug, Clone, PartialEq)]
pub struct Panel {
    pub text: String,
    /// `[x0, y0, x1, y1]`, 0..1 from the top left.
    pub rect: Option<[f64; 4]>,
}

/// The first active object's `hud` component, checked.
pub fn of_world(world: &World) -> Option<Panel> {
    let data = world.scene.objects.iter().filter(|o| o.active).find_map(|o| {
        o.components.iter().find_map(|c| match c {
            Component::Custom { kind, data } if kind == PANEL_KIND => Some(data),
            _ => None,
        })
    })?;
    let mut text: String = data.get("text").and_then(|t| t.as_str()).unwrap_or("").to_owned();
    if text.len() > MAX_PANEL_TEXT {
        let mut cut = MAX_PANEL_TEXT;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
    }
    let rect = data.get("box").and_then(|b| b.as_array()).filter(|a| a.len() == 4).and_then(|a| {
        let mut r = [0.0; 4];
        for (o, v) in r.iter_mut().zip(a) {
            *o = v.as_f64().filter(|x| x.is_finite())?.clamp(0.0, 1.0);
        }
        Some(r)
    });
    Some(Panel { text, rect })
}
