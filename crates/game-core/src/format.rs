//! The `game.json` format: its version tag and the path that upgrades older files.
//!
//! A file names its format in `format`, as `solidcraft-game/<N>`. This build writes
//! [`crate::FORMAT`] (`solidcraft-game/1`) and reads every version up to it: an older file is
//! upgraded in memory, step by step, by the functions in [`UPGRADES`] (entry `i` turns version
//! `i + 1` into version `i + 2`), then parsed. A newer file is refused with a message that says so,
//! never half-read. A file with no `format` is read as the current version (the v0 API wrote
//! none). Unknown fields are ignored, so a file from a newer minor build that only added fields
//! still loads.
//!
//! Changing the format: add fields with `#[serde(default)]` when old files stay meaningful (no
//! version bump). When a field changes meaning or moves, bump [`FORMAT_VERSION`], write the new
//! tag in [`crate::FORMAT`] and append an upgrade function here, with a test that loads a file of
//! the previous version.
use serde_json::Value;

use crate::GameError;

/// The version this build writes.
pub const FORMAT_VERSION: u32 = 1;
/// Every format tag starts with this.
pub const FORMAT_PREFIX: &str = "solidcraft-game/";
/// The largest `game.json` accepted, in bytes.
pub const MAX_GAME_JSON_BYTES: usize = 64 << 20;

/// One upgrade step: edits a file of one version into the next version, in place.
pub type Upgrade = fn(&mut Value) -> Result<(), GameError>;

/// Upgrade steps; entry `i` upgrades version `i + 1` to version `i + 2`. Empty while the format
/// is at version 1.
pub const UPGRADES: &[Upgrade] = &[];

/// The version number of a format tag (`solidcraft-game/1` is 1).
pub fn format_version(tag: &str) -> Option<u32> {
    tag.strip_prefix(FORMAT_PREFIX)?.parse().ok()
}

/// The format tag of a version.
pub fn format_tag(version: u32) -> String {
    format!("{FORMAT_PREFIX}{version}")
}

/// Upgrades a parsed `game.json` to the current version; returns the version it was.
pub fn upgrade_game_json(value: &mut Value) -> Result<u32, GameError> {
    let Value::Object(map) = value else { return Err(GameError::Format("the file is not a JSON object".into())) };
    let version = match map.get("format") {
        None | Some(Value::Null) => FORMAT_VERSION,
        Some(Value::String(tag)) => format_version(tag).ok_or_else(|| GameError::Format(format!("format {tag:?} is not a SolidCraft game")))?,
        Some(other) => return Err(GameError::Format(format!("format {other} is not a SolidCraft game"))),
    };
    if version > FORMAT_VERSION {
        return Err(GameError::Format(format!(
            "the game was saved by a newer SolidCraft ({}); this one reads up to {}",
            format_tag(version),
            crate::FORMAT
        )));
    }
    if version == 0 {
        return Err(GameError::Format(format!("format {} does not exist", format_tag(0))));
    }
    for step in version..FORMAT_VERSION {
        let upgrade = UPGRADES.get(step as usize - 1).ok_or_else(|| GameError::Format(format!("no upgrade from {}", format_tag(step))))?;
        upgrade(value)?;
    }
    if let Value::Object(map) = value {
        map.insert("format".into(), Value::String(crate::FORMAT.to_owned()));
    }
    Ok(version)
}
