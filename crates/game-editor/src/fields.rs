//! Small field helpers the panels share.
use egui::{Id, Response, Ui};

/// The longest text a field takes (hostile paste).
pub const MAX_TEXT_LEN: usize = 4096;

/// A one-line text field that reports its text only when editing ends (Enter or focus lost), so a
/// rename or a path is one edit rather than one per key.
pub(crate) fn committed_text(ui: &mut Ui, id: Id, current: &str, width: f32) -> (Response, Option<String>) {
    let mut buffer: String = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| current.to_owned());
    let response = ui.add(egui::TextEdit::singleline(&mut buffer).id(id).desired_width(width));
    if buffer.len() > MAX_TEXT_LEN {
        buffer.truncate(crate::hierarchy::floor_char_boundary(&buffer, MAX_TEXT_LEN));
    }
    let mut committed = None;
    if response.has_focus() {
        ui.data_mut(|d| d.insert_temp(id, buffer));
    } else {
        if response.lost_focus() && buffer != current {
            committed = Some(buffer);
        }
        ui.data_mut(|d| d.remove::<String>(id));
    }
    (response, committed)
}

/// A finite number clamped to `±limit` (a drag cannot make a value no file may hold).
pub(crate) fn finite(v: f64, limit: f64) -> f64 {
    if v.is_finite() { v.clamp(-limit, limit) } else { 0.0 }
}
