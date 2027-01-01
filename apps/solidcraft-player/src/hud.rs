//! A game's heads-up display. Until the renderer draws text, a behaviour publishes its HUD as a
//! `custom` component of kind `hud` on any object: `{"text": "...", "box": [x0, y0, x1, y1]}`,
//! where `box` (optional) is a rectangle to outline in view fractions from the top left (a
//! selection box). The web host draws it over the canvas; the headless report prints the text.
use game_core::{Component, World};

/// The component kind.
pub const KIND: &str = "hud";
/// The most text shown (a hostile game cannot flood the page).
pub const MAX_TEXT: usize = 8 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct Hud {
    pub text: String,
    /// `[x0, y0, x1, y1]`, 0..1 from the top left.
    pub rect: Option<[f64; 4]>,
}

/// The first active object's `hud` component, checked.
pub fn of_world(world: &World) -> Option<Hud> {
    let data = world.scene.objects.iter().filter(|o| o.active).find_map(|o| {
        o.components.iter().find_map(|c| match c {
            Component::Custom { kind, data } if kind == KIND => Some(data),
            _ => None,
        })
    })?;
    let mut text: String = data.get("text").and_then(|t| t.as_str()).unwrap_or("").to_owned();
    if text.len() > MAX_TEXT {
        let mut cut = MAX_TEXT;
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
    Some(Hud { text, rect })
}
