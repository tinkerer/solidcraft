//! Interface text. Every label is a message id looked up in the catalogs (the strings are in
//! `assets/locales/pending/game-editor-panels.json`); a test checks that every id this crate reads
//! is there in every language the catalogs require.

/// The message `id` in the current language (the id itself when no catalog is installed).
pub(crate) fn t(id: &'static str) -> &'static str {
    solidcraft_ui_text::tr_by_id(id)
}

/// The message `id` if the catalogs have it, else `fallback`: for ids built from data (a field
/// name, a component kind), where a custom kind has no message of its own.
pub(crate) fn t_or(id: &str, fallback: &str) -> String {
    let text = solidcraft_ui_text::tr_by_id(id);
    if text == id { fallback.to_owned() } else { text.to_owned() }
}

/// A data name shown to people when it has no message: `half_extents` as "Half extents".
pub(crate) fn humanize(key: &str) -> String {
    let mut out = String::with_capacity(key.len());
    for (i, word) in key.split(['_', '.', '-']).filter(|w| !w.is_empty()).enumerate() {
        if i > 0 {
            out.push(' ');
        }
        if i == 0 {
            let mut chars = word.chars();
            if let Some(first) = chars.next() {
                out.extend(first.to_uppercase());
                out.push_str(chars.as_str());
            }
        } else {
            out.push_str(word);
        }
    }
    if out.is_empty() { key.to_owned() } else { out }
}

/// The label of a field of a component (`game_editor.field.<key>`), else the key made readable.
pub(crate) fn field_label(key: &str) -> String {
    t_or(&format!("game_editor.field.{key}"), &humanize(key))
}

/// The label of a choice (`game_editor.choice.<name>`), else the name made readable.
pub(crate) fn choice_label(name: &str) -> String {
    t_or(&format!("game_editor.choice.{name}"), &humanize(name))
}

/// The label of a component kind (`game_editor.component.<kind>`), else the kind made readable.
pub(crate) fn component_label(kind: &str) -> String {
    t_or(&format!("game_editor.component.{kind}"), &humanize(kind))
}

/// `template` with each `{name}` replaced by its value.
pub(crate) fn fill(template: &str, args: &[(&str, &str)]) -> String {
    let mut out = template.to_owned();
    for (name, value) in args {
        out = out.replace(&format!("{{{name}}}"), value);
    }
    out
}
