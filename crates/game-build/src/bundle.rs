//! The `.scgame` bundle: a zip of a built game that the standalone player reads. It holds no CAD:
//! every design is baked to a [`BakedModel`] under `baked/`.
//!
//! ```text
//! game.scgame
//!   manifest.json       BundleManifest: what is inside, and which baked file each CAD model uses
//!   game.json           game_core::Game
//!   baked/<name>.json   game_core::BakedModel, one per (design, part, configuration, joints, detail)
//!   materials/*  textures/*  graphs/*  scripts/*  sounds/*   copied from the game folder
//! ```
//!
//! A bundle is hostile input: entry names are checked (relative, no `..`, only the folders above),
//! and the entry count, each entry's size and the total size are bounded, so a crafted zip can
//! neither write outside a folder nor exhaust memory.
use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};

use serde::{Deserialize, Serialize};
use solidcraft_game_core::{BakedModel, CadModel, Game};

use crate::BuildError;

/// The format tag of `manifest.json`.
pub const BUNDLE_FORMAT: &str = "solidcraft-bundle/1";
/// The format tag of `player.json`.
pub const PLAYER_FORMAT: &str = "solidcraft-player/1";
/// The bundle's file name next to the player.
pub const BUNDLE_FILE: &str = "game.scgame";
/// The manifest the player reads first, next to the player executable or `index.html`.
pub const PLAYER_MANIFEST_FILE: &str = "player.json";
/// The most entries a bundle may hold.
pub const MAX_ENTRIES: usize = 20_000;
/// The most bytes one entry may hold once unpacked.
pub const MAX_ENTRY_BYTES: u64 = 512 << 20;
/// The most bytes a whole bundle may hold once unpacked.
pub const MAX_TOTAL_BYTES: u64 = 2 << 30;
/// The longest entry name.
pub const MAX_NAME_LEN: usize = 240;
/// The folders of a game that go into its bundle as they are.
pub const ASSET_FOLDERS: &[&str] = &["graphs", "materials", "scripts", "sounds", "textures"];
/// The folder baked models go in.
pub const BAKED_FOLDER: &str = "baked";

/// One baked model in a bundle, and the CAD model settings it was baked for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct BakedEntry {
    /// The design, as the game names it (`models/tank.sc`).
    pub design: String,
    /// The body or component path baked (empty: the whole design).
    pub part: String,
    pub configuration: Option<String>,
    pub keep_joints: bool,
    /// The chord tolerance it was meshed at, in millimetres (never 0: the build's default is filled in).
    pub tolerance_mm: f64,
    /// The entry in the bundle (`baked/tank-3f9a….json`).
    pub file: String,
    /// The digest of the design file it was baked from (sha-256, hex).
    pub source_digest: String,
}

impl BakedEntry {
    /// Whether this entry is the bake of `model`, whose zero tolerance means `default_tolerance_mm`.
    pub fn matches(&self, model: &CadModel, default_tolerance_mm: f64) -> bool {
        let tolerance = if model.tolerance_mm > 0.0 { model.tolerance_mm } else { default_tolerance_mm };
        self.design == model.design
            && self.part == model.part
            && self.configuration == model.configuration
            && self.keep_joints == model.keep_joints
            && (self.tolerance_mm - tolerance).abs() <= 1e-9 * tolerance.abs().max(1.0)
    }
}

/// `manifest.json`: what a bundle holds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BundleManifest {
    pub format: String,
    pub name: String,
    pub version: String,
    /// The tolerance a CAD model with `tolerance_mm: 0` was baked at, in millimetres.
    pub default_tolerance_mm: f64,
    pub models: Vec<BakedEntry>,
    /// Every other entry (assets), sorted.
    pub files: Vec<String>,
}

impl Default for BundleManifest {
    fn default() -> Self {
        BundleManifest {
            format: BUNDLE_FORMAT.to_owned(),
            name: String::new(),
            version: String::new(),
            default_tolerance_mm: crate::DEFAULT_TOLERANCE_MM,
            models: Vec::new(),
            files: Vec::new(),
        }
    }
}

/// `player.json`, next to the player: which bundle to run. The web player fetches it from the
/// folder of `index.html`; the native player reads it from the folder of its executable.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlayerManifest {
    pub format: String,
    /// The bundle, relative to `player.json` (`game.scgame`).
    pub bundle: String,
    pub name: String,
    pub version: String,
    /// `web` or `native`.
    pub target: String,
    /// The game's play modes, in menu order: each plays one scene (`?mode=<scene>` on the web).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub modes: Vec<ManifestMode>,
}

/// One play mode as `player.json` lists it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ManifestMode {
    pub scene: String,
    pub title: String,
}

impl ManifestMode {
    /// The game's modes: its `modes` list, else one per scene, titled with the scene's name.
    pub fn of(game: &Game) -> Vec<ManifestMode> {
        let listed: Vec<ManifestMode> = game
            .modes
            .iter()
            .filter(|m| game.scene(&m.scene).is_some())
            .map(|m| ManifestMode { scene: m.scene.clone(), title: m.display_title().to_owned() })
            .collect();
        if !listed.is_empty() {
            return listed;
        }
        game.scenes.iter().map(|s| ManifestMode { scene: s.name.clone(), title: s.name.clone() }).collect()
    }
}

impl Default for PlayerManifest {
    fn default() -> Self {
        PlayerManifest {
            format: PLAYER_FORMAT.to_owned(),
            bundle: BUNDLE_FILE.to_owned(),
            name: String::new(),
            version: String::new(),
            target: String::new(),
            modes: Vec::new(),
        }
    }
}

impl PlayerManifest {
    /// Reads `player.json`, refusing another format or a bundle path that leaves the folder.
    pub fn from_json(text: &str) -> Result<PlayerManifest, BuildError> {
        let m: PlayerManifest = object_json(text, "player.json")?;
        if m.format != PLAYER_FORMAT {
            return Err(BuildError::Bundle(format!("player.json: format {:?}, expected {PLAYER_FORMAT:?}", m.format)));
        }
        let plain = !m.bundle.is_empty()
            && m.bundle.len() <= MAX_NAME_LEN
            && m.bundle.ends_with(".scgame")
            && !m.bundle.starts_with('.')
            && !m.bundle.chars().any(|c| matches!(c, '/' | '\\' | ':') || c.is_control());
        if !plain {
            return Err(BuildError::Bundle(format!("player.json: bundle {:?} must be a .scgame file next to it", m.bundle)));
        }
        if m.modes.len() > solidcraft_game_core::play::MAX_MODES {
            return Err(BuildError::Bundle(format!("player.json: more than {} modes", solidcraft_game_core::play::MAX_MODES)));
        }
        Ok(m)
    }
}

/// A built game in memory: what is packed into, or unpacked from, a `.scgame`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Bundle {
    pub manifest: BundleManifest,
    pub game: Game,
    /// Baked models by entry name (`baked/….json`).
    pub baked: BTreeMap<String, BakedModel>,
    /// Asset files by entry name (`textures/brick.png`).
    pub files: BTreeMap<String, Vec<u8>>,
}

impl Bundle {
    /// The baked model for a CAD model of the game, if the bundle has it.
    pub fn baked_for(&self, model: &CadModel) -> Option<&BakedModel> {
        let entry = self.manifest.models.iter().find(|e| e.matches(model, self.manifest.default_tolerance_mm))?;
        self.baked.get(&entry.file)
    }

    /// Packs the bundle into `.scgame` bytes. Entries are written in a fixed order with fixed
    /// times, so the same game gives the same bytes.
    pub fn to_bytes(&self) -> Result<Vec<u8>, BuildError> {
        let mut manifest = self.manifest.clone();
        manifest.files = self.files.keys().cloned().collect();
        for entry in &manifest.models {
            check_entry_name(&entry.file)?;
            if !self.baked.contains_key(&entry.file) {
                return Err(BuildError::Bundle(format!("the manifest names {:?}, which is not in the bundle", entry.file)));
            }
        }
        let zip_err = |e: zip::result::ZipError| BuildError::Bundle(e.to_string());
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated)
            .last_modified_time(zip::DateTime::default())
            .large_file(false);
        let put = |zip: &mut zip::ZipWriter<Cursor<Vec<u8>>>, name: &str, bytes: &[u8]| -> Result<(), BuildError> {
            check_entry_name(name)?;
            if bytes.len() as u64 > MAX_ENTRY_BYTES {
                return Err(BuildError::TooLarge { what: name.to_owned(), limit: MAX_ENTRY_BYTES });
            }
            zip.start_file(name, options).map_err(zip_err)?;
            zip.write_all(bytes).map_err(|e| BuildError::Bundle(e.to_string()))
        };
        put(&mut zip, "manifest.json", &to_json(&manifest)?)?;
        put(&mut zip, "game.json", self.game.to_json().map_err(BuildError::Game)?.as_bytes())?;
        for (name, model) in &self.baked {
            if !name.starts_with("baked/") {
                return Err(BuildError::Bundle(format!("baked model {name:?} is not under baked/")));
            }
            put(&mut zip, name, &serde_json::to_vec(model).map_err(|e| BuildError::Bundle(e.to_string()))?)?;
        }
        for (name, bytes) in &self.files {
            if !ASSET_FOLDERS.iter().any(|f| name.strip_prefix(f).is_some_and(|rest| rest.starts_with('/'))) {
                return Err(BuildError::Bundle(format!("asset {name:?} is not in one of the asset folders")));
            }
            put(&mut zip, name, bytes)?;
        }
        Ok(zip.finish().map_err(zip_err)?.into_inner())
    }

    /// Unpacks `.scgame` bytes, checking every name, size and reference.
    pub fn from_bytes(bytes: &[u8]) -> Result<Bundle, BuildError> {
        let zip_err = |e: zip::result::ZipError| BuildError::Bundle(e.to_string());
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(zip_err)?;
        if archive.len() > MAX_ENTRIES {
            return Err(BuildError::TooLarge { what: "entries".into(), limit: MAX_ENTRIES as u64 });
        }
        let mut total = 0u64;
        let mut entries: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        for i in 0..archive.len() {
            let mut file = archive.by_index(i).map_err(zip_err)?;
            if file.is_dir() {
                continue;
            }
            let name = file.name().map_err(zip_err)?.into_owned();
            check_entry_name(&name)?;
            if file.is_symlink() {
                return Err(BuildError::Bundle(format!("{name:?} is a link")));
            }
            // The declared size can lie; read one byte past the limit to tell.
            let mut data = Vec::new();
            (&mut file).take(MAX_ENTRY_BYTES + 1).read_to_end(&mut data).map_err(|e| BuildError::Bundle(format!("{name}: {e}")))?;
            if data.len() as u64 > MAX_ENTRY_BYTES {
                return Err(BuildError::TooLarge { what: name, limit: MAX_ENTRY_BYTES });
            }
            total += data.len() as u64;
            if total > MAX_TOTAL_BYTES {
                return Err(BuildError::TooLarge { what: "the bundle".into(), limit: MAX_TOTAL_BYTES });
            }
            if entries.insert(name.clone(), data).is_some() {
                return Err(BuildError::Bundle(format!("{name:?} is in the bundle twice")));
            }
        }
        let text = |entries: &mut BTreeMap<String, Vec<u8>>, name: &str| -> Result<String, BuildError> {
            let data = entries.remove(name).ok_or_else(|| BuildError::Bundle(format!("no {name} in the bundle")))?;
            String::from_utf8(data).map_err(|_| BuildError::Bundle(format!("{name} is not UTF-8")))
        };
        let manifest: BundleManifest = object_json(&text(&mut entries, "manifest.json")?, "manifest.json")?;
        if manifest.format != BUNDLE_FORMAT {
            return Err(BuildError::Bundle(format!("manifest.json: format {:?}, expected {BUNDLE_FORMAT:?}", manifest.format)));
        }
        if !(manifest.default_tolerance_mm.is_finite() && manifest.default_tolerance_mm > 0.0) {
            return Err(BuildError::Bundle("manifest.json: default_tolerance_mm must be a positive number".into()));
        }
        let game = Game::from_json(&text(&mut entries, "game.json")?).map_err(BuildError::Game)?;
        let mut baked = BTreeMap::new();
        let mut files = BTreeMap::new();
        for (name, data) in entries {
            if name.starts_with("baked/") {
                let model: BakedModel = serde_json::from_slice(&data).map_err(|e| BuildError::Bundle(format!("{name}: {e}")))?;
                model.validate().map_err(BuildError::Game)?;
                baked.insert(name, model);
            } else {
                files.insert(name, data);
            }
        }
        for entry in &manifest.models {
            if !baked.contains_key(&entry.file) {
                return Err(BuildError::Bundle(format!("the manifest names {:?}, which is not in the bundle", entry.file)));
            }
        }
        Ok(Bundle { manifest, game, baked, files })
    }
}

/// A JSON object read as `T`: a file whose fields all have defaults must still be an object, not
/// an array or a number that serde would also take.
fn object_json<T: serde::de::DeserializeOwned>(text: &str, what: &str) -> Result<T, BuildError> {
    let value: serde_json::Value = serde_json::from_str(text).map_err(|e| BuildError::Bundle(format!("{what}: {e}")))?;
    if !value.is_object() {
        return Err(BuildError::Bundle(format!("{what} must hold a JSON object")));
    }
    serde_json::from_value(value).map_err(|e| BuildError::Bundle(format!("{what}: {e}")))
}

/// Pretty JSON bytes.
pub(crate) fn to_json<T: Serialize>(value: &T) -> Result<Vec<u8>, BuildError> {
    serde_json::to_vec_pretty(value).map_err(|e| BuildError::Bundle(e.to_string()))
}

/// Whether `name` may be a bundle entry: relative, `/`-separated, with no empty, `.` or `..`
/// part, no backslash, colon or control character, at a known place (`manifest.json`,
/// `game.json`, `baked/…`, or one of [`ASSET_FOLDERS`]), and not too long.
pub fn check_entry_name(name: &str) -> Result<(), BuildError> {
    let refuse = |why: &str| Err(BuildError::Bundle(format!("entry name {name:?}: {why}")));
    if name.is_empty() || name.len() > MAX_NAME_LEN {
        return refuse("empty or too long");
    }
    if name.chars().any(|c| c == '\\' || c == ':' || c.is_control()) {
        return refuse("holds a backslash, colon or control character");
    }
    if name.split('/').any(|part| part.is_empty() || part == "." || part == "..") {
        return refuse("has an empty, `.` or `..` part, or starts with `/`");
    }
    let top = name.split('/').next().unwrap_or_default();
    let known = matches!(name, "manifest.json" | "game.json") || ((top == BAKED_FOLDER || ASSET_FOLDERS.contains(&top)) && name.len() > top.len());
    if !known {
        return refuse("is not in a folder a game bundle holds");
    }
    Ok(())
}
