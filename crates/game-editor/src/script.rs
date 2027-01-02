//! The TypeScript editor of the GameObject Editor: a behaviour module's source on the left, the
//! behaviour API it may call (`game.d.ts`) beside it, read-only and searchable.
//!
//! Like the other panels it changes nothing itself: it returns the text to keep when the author
//! asks for it (Save, or Ctrl/Cmd+S), and the host writes the file through its command.
use egui::{Id, TextEdit, Ui};

use crate::text::t;

/// The longest module the editor keeps (the game's own file limit is larger; a behaviour module
/// this long is not typed by hand).
pub const MAX_SCRIPT_LEN: usize = 1 << 20;

/// What the editor keeps between frames for the host: the text being typed and the file it is
/// from.
#[derive(Debug, Clone, Default)]
pub struct ScriptEditorState {
    /// The file the buffer holds (`scripts/spin.ts`).
    pub path: String,
    pub buffer: String,
    /// The file's text when the buffer was last loaded or saved.
    pub saved: String,
    /// Words to find in the API reference.
    pub search: String,
}

impl ScriptEditorState {
    /// Loads `text` as the file `path` unless the buffer already holds unsaved changes to it.
    pub fn load(&mut self, path: &str, text: &str) {
        if self.path == path && self.buffer != self.saved {
            return;
        }
        self.path = path.to_owned();
        self.buffer = text.chars().take(MAX_SCRIPT_LEN).collect();
        self.saved = self.buffer.clone();
    }

    /// Whether the buffer differs from the file.
    pub fn dirty(&self) -> bool {
        self.buffer != self.saved
    }
}

/// The editor for one module, with `api` (the game.d.ts text) beside it.
pub struct ScriptEditor<'a> {
    api: &'a str,
}

impl<'a> ScriptEditor<'a> {
    pub fn new(api: &'a str) -> Self {
        ScriptEditor { api }
    }

    /// Draws the editor; returns the text to save when the author saves.
    pub fn show(self, ui: &mut Ui, state: &mut ScriptEditorState) -> Option<String> {
        let tokens = crate::style::tokens();
        let mut save = false;
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(&state.path).monospace().color(tokens.text));
            if state.dirty() {
                ui.label(egui::RichText::new(t("game_editor.script.unsaved")).color(tokens.text_dim));
            }
            let r = ui.add_enabled(state.dirty(), egui::Button::new(t("game_editor.script.save")));
            solidcraft_ui_registry::publish_target("game_editor.script.save", r.rect);
            save |= r.clicked();
            let r = ui.add_enabled(state.dirty(), egui::Button::new(t("game_editor.script.revert")));
            solidcraft_ui_registry::publish_target("game_editor.script.revert", r.rect);
            if r.clicked() {
                state.buffer = state.saved.clone();
            }
        });
        let height = ui.available_height().max(120.0);
        let api_width = (ui.available_width() * 0.4).clamp(160.0, 520.0);
        let code_width = (ui.available_width() - api_width - 8.0).max(120.0);
        ui.horizontal_top(|ui| {
            ui.allocate_ui(egui::vec2(code_width, height), |ui| {
                egui::ScrollArea::both().id_salt("game_editor.script.code").show(ui, |ui| {
                    let edit = TextEdit::multiline(&mut state.buffer)
                        .id(Id::unique(("game_editor.script", &state.path)))
                        .code_editor()
                        .desired_width(code_width)
                        .desired_rows(24)
                        .lock_focus(true);
                    let r = ui.add(edit);
                    solidcraft_ui_registry::publish_target("game_editor.script.code", r.rect);
                    if r.has_focus() && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::S)) {
                        save = true;
                    }
                });
            });
            if state.buffer.len() > MAX_SCRIPT_LEN {
                let cut = crate::hierarchy::floor_char_boundary(&state.buffer, MAX_SCRIPT_LEN);
                state.buffer.truncate(cut);
            }
            ui.allocate_ui(egui::vec2(api_width, height), |ui| {
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new(t("game_editor.script.api")).strong().color(tokens.text));
                    let r = ui.add(TextEdit::singleline(&mut state.search).hint_text(t("game_editor.script.search")).desired_width(api_width));
                    solidcraft_ui_registry::publish_target("game_editor.script.search", r.rect);
                    egui::ScrollArea::vertical().id_salt("game_editor.script.api").show(ui, |ui| {
                        let needle = state.search.trim().to_lowercase();
                        for line in api_lines(self.api, &needle) {
                            ui.label(egui::RichText::new(line).monospace().size(tokens.font_small).color(tokens.text_dim));
                        }
                    });
                });
            });
        });
        (save && state.dirty()).then(|| {
            state.saved = state.buffer.clone();
            state.buffer.clone()
        })
    }
}

/// The API's lines, or with a search, the declarations that mention it with the comment above
/// each.
pub fn api_lines<'t>(api: &'t str, needle: &str) -> Vec<&'t str> {
    let lines: Vec<&str> = api.lines().collect();
    if needle.is_empty() {
        return lines;
    }
    let mut out = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if line.trim_start().starts_with("//") || line.trim_start().starts_with('*') || line.trim_start().starts_with("/**") {
            continue;
        }
        if line.to_lowercase().contains(needle) {
            // The doc comment just above the declaration, if any.
            let mut start = i;
            while start > 0 && lines.get(start - 1).is_some_and(|l| l.trim_start().starts_with("/**") || l.trim_start().starts_with('*')) {
                start -= 1;
            }
            out.extend_from_slice(&lines[start..=i]);
        }
    }
    out
}
