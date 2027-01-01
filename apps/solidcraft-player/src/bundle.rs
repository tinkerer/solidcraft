//! A built game, loaded and checked: `game.json` and the baked CAD it draws and collides with.
//!
//! Layout (the build step, `crates/game-build`, writes it):
//!
//! ```text
//! my-game/                 (a folder, or the same tree zipped as my-game.scgame)
//!   game.json              game_core::Game
//!   baked/<name>.json      game_core::BakedModel, one per design
//! ```
//!
//! A [`game_core::CadModel`] finds its baked model by the model's `design` field (the design's
//! path, `models/tank.sc`) and, failing that, by the design's file stem (`tank`), which is also
//! the baked file's stem. Other folders (`materials/`, `scripts/`, `graphs/`, `textures/`) are
//! kept as raw [`Bundle::files`] for the systems that read them.
//!
//! Every file is hostile: sizes and counts are bounded and a zip's declared sizes are not
//! trusted (reads stop at the limit).
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;

use game_core::{BakedModel, BakedPart, CadModel, Game};
use serde::{Deserialize, Serialize};

use crate::PlayerError;

/// The largest `game.json`.
pub const MAX_GAME_JSON: u64 = 64 * 1024 * 1024;
/// The largest single file in a bundle.
pub const MAX_FILE: u64 = 512 * 1024 * 1024;
/// The most bytes a whole bundle may unpack to.
pub const MAX_TOTAL: u64 = 2 * 1024 * 1024 * 1024;
/// The most files a bundle may hold.
pub const MAX_FILES: usize = 20_000;
/// The most baked models a bundle may hold.
pub const MAX_MODELS: usize = 4_096;

/// Folders whose files are kept as raw bytes for other systems (scripts, graphs, materials…).
const KEPT_FOLDERS: &[&str] = &["graphs/", "materials/", "scripts/", "sounds/", "textures/"];

/// A game ready to play.
#[derive(Debug, Clone, Default)]
pub struct Bundle {
    pub game: Game,
    /// Baked models by their key (see [`Bundle::model_for`]).
    models: BTreeMap<String, BakedModel>,
    /// Other files of the game, by their path in the bundle (`scripts/tank.ts`).
    pub files: BTreeMap<String, Vec<u8>>,
    /// Where it came from, for messages.
    pub source: String,
}

impl Bundle {
    /// A bundle from a parsed game and its baked models (the demo, tests, the editor's Play).
    pub fn new(game: Game, models: Vec<BakedModel>, source: impl Into<String>) -> Result<Bundle, PlayerError> {
        let mut b = Bundle { game, models: BTreeMap::new(), files: BTreeMap::new(), source: source.into() };
        for m in models {
            b.insert_model(None, m)?;
        }
        Ok(b)
    }

    /// `game.json`'s text and the `baked/*.json` files as `(file name, text)`.
    pub fn from_texts(game_json: &str, baked: &[(String, String)], source: impl Into<String>) -> Result<Bundle, PlayerError> {
        let game = Game::from_json(game_json)?;
        let mut b = Bundle { game, models: BTreeMap::new(), files: BTreeMap::new(), source: source.into() };
        for (name, text) in baked {
            let model: BakedModel = serde_json::from_str(text).map_err(|e| PlayerError::Bundle(format!("{name}: not a baked model: {e}")))?;
            b.insert_model(Some(name), model)?;
        }
        Ok(b)
    }

    fn insert_model(&mut self, file: Option<&str>, model: BakedModel) -> Result<(), PlayerError> {
        if self.models.len() >= MAX_MODELS {
            return Err(PlayerError::Bundle(format!("more than {MAX_MODELS} baked models")));
        }
        model.validate().map_err(|e| PlayerError::Bundle(format!("{}: {e}", file.unwrap_or(&model.design))))?;
        let key = if model.design.is_empty() { file.map(stem).unwrap_or_default().to_owned() } else { model.design.clone() };
        if key.is_empty() {
            return Err(PlayerError::Bundle("a baked model names no design".into()));
        }
        // A design baked more than once (one bake per `part` a game draws on its own, such as a
        // tank's turret and each road wheel) comes in as several models with one design path.
        // They merge into one model: the parts and joints the first bake lacks are added to it,
        // and a part two bakes share (a rigid group, such as a hull and the tracks bolted to it,
        // baked once per component) gains the faces it lacks.
        match self.models.get_mut(&key) {
            Some(existing) => {
                for part in model.parts {
                    match existing.parts.iter_mut().find(|p| p.path == part.path) {
                        Some(same) => merge_part(same, &part),
                        None => existing.parts.push(part),
                    }
                }
                for joint in model.joints {
                    if !existing.joints.iter().any(|j| j.name == joint.name) {
                        existing.joints.push(joint);
                    }
                }
            }
            None => {
                self.models.insert(key, model);
            }
        }
        Ok(())
    }

    /// Every baked model, by key.
    pub fn models(&self) -> impl Iterator<Item = (&str, &BakedModel)> {
        self.models.iter().map(|(k, m)| (k.as_str(), m))
    }

    /// The baked model a CAD model component names: by design path, else by the design's stem.
    pub fn model_for(&self, design: &str) -> Option<&BakedModel> {
        if let Some(m) = self.models.get(design) {
            return Some(m);
        }
        let want = stem(design);
        self.models.iter().find(|(k, _)| stem(k) == want).map(|(_, m)| m)
    }

    /// The key [`Bundle::model_for`] resolves `design` to (renderers cache uploads by it).
    pub fn model_key(&self, design: &str) -> Option<&str> {
        if let Some((k, _)) = self.models.get_key_value(design) {
            return Some(k);
        }
        let want = stem(design);
        self.models.keys().find(|k| stem(k) == want).map(String::as_str)
    }

    /// The baked parts a component draws: all of the design, or the part it names and the parts
    /// under it (`Turret` takes `Turret` and `Turret/Barrel`).
    /// Each comes with its index in the baked model.
    pub fn parts_for<'a>(&'a self, cad: &'a CadModel) -> impl Iterator<Item = (usize, &'a BakedPart)> + 'a {
        let model = self.model_for(&cad.design);
        let part = cad.part.trim_matches('/');
        model
            .into_iter()
            .flat_map(|m| m.parts.iter().enumerate())
            .filter(move |(_, p)| part.is_empty() || p.path == part || p.path.strip_prefix(part).is_some_and(|rest| rest.starts_with('/')))
    }

    /// A game folder, a `.scgame` zip, or a `game.json` inside a folder.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn load_path(path: &std::path::Path) -> Result<Bundle, PlayerError> {
        let read_err = |e: std::io::Error| PlayerError::Read { path: path.display().to_string(), message: e.to_string() };
        let meta = std::fs::metadata(path).map_err(read_err)?;
        if meta.is_dir() {
            return Bundle::load_dir(path);
        }
        if path.file_name().is_some_and(|n| n == "game.json") {
            let dir = path.parent().unwrap_or(std::path::Path::new("."));
            return Bundle::load_dir(dir);
        }
        if meta.len() > MAX_TOTAL {
            return Err(PlayerError::Bundle(format!("{} is larger than {MAX_TOTAL} bytes", path.display())));
        }
        let bytes = std::fs::read(path).map_err(read_err)?;
        Bundle::from_zip(&bytes, path.display().to_string())
    }

    /// A game folder: `game.json`, `baked/*.json` and the kept folders.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn load_dir(dir: &std::path::Path) -> Result<Bundle, PlayerError> {
        let mut files: Vec<(String, Vec<u8>)> = Vec::new();
        let mut total = 0u64;
        collect_dir(dir, dir, 0, &mut files, &mut total)?;
        Bundle::from_files(files, dir.display().to_string())
    }

    /// A `.scgame` zip (the game folder zipped, optionally inside one top folder).
    pub fn from_zip(bytes: &[u8], source: impl Into<String>) -> Result<Bundle, PlayerError> {
        let source = source.into();
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| PlayerError::Bundle(format!("{source}: not a zip: {e}")))?;
        if zip.len() > MAX_FILES {
            return Err(PlayerError::Bundle(format!("{source}: more than {MAX_FILES} files")));
        }
        let mut files = Vec::new();
        let mut total = 0u64;
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i).map_err(|e| PlayerError::Bundle(format!("{source}: entry {i}: {e}")))?;
            if entry.is_dir() {
                continue;
            }
            let name = entry.name().map_err(|e| PlayerError::Bundle(format!("{source}: entry {i}: {e}")))?.replace('\\', "/");
            let mut data = Vec::new();
            // The declared size is not trusted: read one byte past the limit to tell.
            (&mut entry).take(MAX_FILE + 1).read_to_end(&mut data).map_err(|e| PlayerError::Bundle(format!("{source}: {name}: {e}")))?;
            if data.len() as u64 > MAX_FILE {
                return Err(PlayerError::Bundle(format!("{source}: {name} is larger than {MAX_FILE} bytes")));
            }
            total += data.len() as u64;
            if total > MAX_TOTAL {
                return Err(PlayerError::Bundle(format!("{source}: unpacks to more than {MAX_TOTAL} bytes")));
            }
            files.push((name, data));
        }
        Bundle::from_files(files, source)
    }

    /// Files by path (from a folder or a zip): finds `game.json` (the shallowest), takes paths
    /// relative to its folder, and sorts the rest.
    pub fn from_files(files: Vec<(String, Vec<u8>)>, source: impl Into<String>) -> Result<Bundle, PlayerError> {
        let source = source.into();
        let root = files
            .iter()
            .map(|(n, _)| n.as_str())
            .filter(|n| *n == "game.json" || n.ends_with("/game.json"))
            .min_by_key(|n| (n.matches('/').count(), n.len()))
            .map(|n| n.trim_end_matches("game.json").to_owned())
            .ok_or_else(|| PlayerError::Bundle(format!("{source}: no game.json")))?;
        let mut game_json: Option<String> = None;
        let mut baked: Vec<(String, String)> = Vec::new();
        let mut kept = BTreeMap::new();
        for (name, data) in files {
            let Some(rel) = name.strip_prefix(&root) else { continue };
            if rel == "game.json" {
                if data.len() as u64 > MAX_GAME_JSON {
                    return Err(PlayerError::Bundle(format!("{source}: game.json is larger than {MAX_GAME_JSON} bytes")));
                }
                game_json = Some(utf8(&source, rel, data)?);
            } else if let Some(file) = rel.strip_prefix("baked/") {
                if file.ends_with(".json") && !file.contains('/') {
                    baked.push((file.to_owned(), utf8(&source, rel, data)?));
                }
            } else if KEPT_FOLDERS.iter().any(|f| rel.starts_with(f)) {
                kept.insert(rel.to_owned(), data);
            }
        }
        let game_json = game_json.ok_or_else(|| PlayerError::Bundle(format!("{source}: no game.json")))?;
        baked.sort();
        let mut b = Bundle::from_texts(&game_json, &baked, source)?;
        b.files = kept;
        Ok(b)
    }
}

/// The web player's `player.json`: where the game is, next to the page.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WebManifest {
    /// A `.scgame` zip, relative to `player.json`.
    pub bundle: Option<String>,
    /// Or the unpacked game: its `game.json` …
    pub game: Option<String>,
    /// … and its baked models (a web server cannot list a folder).
    pub baked: Vec<String>,
    /// The scene to start in, if not the game's start scene.
    pub scene: Option<String>,
    /// With an unpacked game: its other files the systems read (`scripts/mover.ts`,
    /// `graphs/spin.json`, `materials/steel.json`), relative to `player.json`.
    pub files: Vec<String>,
}

impl WebManifest {
    pub fn from_json(text: &str) -> Result<WebManifest, PlayerError> {
        let m: WebManifest = serde_json::from_str(text).map_err(|e| PlayerError::Bundle(format!("player.json: {e}")))?;
        if m.bundle.is_none() && m.game.is_none() {
            return Err(PlayerError::Bundle("player.json names neither a bundle nor a game".into()));
        }
        if m.baked.len() > MAX_MODELS {
            return Err(PlayerError::Bundle(format!("player.json lists more than {MAX_MODELS} baked models")));
        }
        Ok(m)
    }
}

/// The most vertices a merged part may reach: game-core's limit for one baked mesh (its
/// `MAX_VERTICES`, which it does not re-export).
const MAX_MERGED_VERTICES: usize = 4_000_000;

/// Adds to `into` the triangles of `from` whose CAD faces (persistent names) it does not have
/// yet: the same rigid part from two bakes that each kept other components of it. Parts in
/// different frames, or without face names to tell what they share, are left as they are.
fn merge_part(into: &mut BakedPart, from: &BakedPart) {
    let (a, b) = (&mut into.mesh, &from.mesh);
    if into.transform != from.transform || b.triangle_faces.len() * 3 != b.indices.len() || a.triangle_faces.len() * 3 != a.indices.len() {
        return;
    }
    let mut face_index: HashMap<String, u32> = HashMap::new();
    for (i, n) in a.face_names.iter().enumerate() {
        face_index.entry(n.clone()).or_insert(i as u32);
    }
    let known: HashSet<String> = a.face_names.iter().cloned().collect();
    let mut new_faces: Vec<String> = Vec::new();
    let mut vertex: HashMap<u32, u32> = HashMap::new();
    let mut added = false;
    for (t, tri) in b.indices.as_chunks::<3>().0.iter().enumerate() {
        let Some(name) = b.triangle_faces.get(t).and_then(|&f| b.face_names.get(f as usize)) else { continue };
        if known.contains(name) || a.positions.len() + 3 > MAX_MERGED_VERTICES {
            continue;
        }
        let face = match face_index.get(name) {
            Some(&f) => f,
            None => {
                let f = (a.face_names.len() + new_faces.len()) as u32;
                new_faces.push(name.clone());
                face_index.insert(name.clone(), f);
                f
            }
        };
        let mut corners = [0u32; 3];
        for (c, &v) in corners.iter_mut().zip(tri) {
            let (Some(p), Some(n)) = (b.positions.get(v as usize), b.normals.get(v as usize)) else { return };
            *c = *vertex.entry(v).or_insert_with(|| {
                a.positions.push(*p);
                a.normals.push(*n);
                if !a.uvs.is_empty() {
                    a.uvs.push(b.uvs.get(v as usize).copied().unwrap_or([0.0, 0.0]));
                }
                (a.positions.len() - 1) as u32
            });
        }
        a.indices.extend_from_slice(&corners);
        a.triangle_faces.push(face);
        added = true;
    }
    a.face_names.extend(new_faces);
    if added {
        into.convex_hulls.extend(from.convex_hulls.iter().cloned());
        // The mass and its centre become the two pieces' together.
        (into.mass, into.center_of_mass) = match (into.mass, into.center_of_mass, from.mass, from.center_of_mass) {
            (Some(m1), Some(c1), Some(m2), Some(c2)) if m1 + m2 > 0.0 => {
                let w = |i: usize| (c1[i] * m1 + c2[i] * m2) / (m1 + m2);
                (Some(m1 + m2), Some([w(0), w(1), w(2)]))
            }
            _ => (None, None),
        };
    }
}

/// `models/tank.sc` → `tank`, `tank.json` → `tank`.
pub fn stem(path: &str) -> &str {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    name.split_once('.').map_or(name, |(s, _)| s)
}

fn utf8(source: &str, name: &str, data: Vec<u8>) -> Result<String, PlayerError> {
    String::from_utf8(data).map_err(|_| PlayerError::Bundle(format!("{source}: {name} is not UTF-8 text")))
}

#[cfg(not(target_arch = "wasm32"))]
fn collect_dir(
    root: &std::path::Path,
    dir: &std::path::Path,
    depth: usize,
    out: &mut Vec<(String, Vec<u8>)>,
    total: &mut u64,
) -> Result<(), PlayerError> {
    let read_err = |p: &std::path::Path, e: std::io::Error| PlayerError::Read { path: p.display().to_string(), message: e.to_string() };
    if depth > 8 {
        return Ok(());
    }
    let mut entries: Vec<_> = std::fs::read_dir(dir).map_err(|e| read_err(dir, e))?.filter_map(Result::ok).collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let path = e.path();
        let Ok(rel) = path.strip_prefix(root) else { continue };
        let rel = rel.to_string_lossy().replace('\\', "/");
        let Ok(kind) = e.file_type() else { continue };
        // Only the folders the player reads; a game folder may also hold the CAD sources.
        let wanted_dir = depth == 0 && (rel == "baked" || KEPT_FOLDERS.iter().any(|f| f.trim_end_matches('/') == rel));
        if kind.is_dir() {
            if wanted_dir || (depth > 0 && KEPT_FOLDERS.iter().any(|f| rel.starts_with(f))) {
                collect_dir(root, &path, depth + 1, out, total)?;
            }
            continue;
        }
        let wanted_file = rel == "game.json" || rel.starts_with("baked/") || KEPT_FOLDERS.iter().any(|f| rel.starts_with(f));
        if !kind.is_file() || !wanted_file {
            continue;
        }
        if out.len() >= MAX_FILES {
            return Err(PlayerError::Bundle(format!("{}: more than {MAX_FILES} files", root.display())));
        }
        let len = e.metadata().map(|m| m.len()).unwrap_or(0);
        if len > MAX_FILE {
            return Err(PlayerError::Bundle(format!("{rel} is larger than {MAX_FILE} bytes")));
        }
        *total += len;
        if *total > MAX_TOTAL {
            return Err(PlayerError::Bundle(format!("{}: more than {MAX_TOTAL} bytes", root.display())));
        }
        let data = std::fs::read(&path).map_err(|e| read_err(&path, e))?;
        out.push((rel, data));
    }
    Ok(())
}

/// The last 8 bytes of a player that carries its game (`solidcraft-cli game build --embed`):
/// `[player][game.scgame][its length, u64 little-endian][EMBED_MAGIC]`. It matches
/// `solidcraft_game_build::package::EMBED_MAGIC`.
pub const EMBED_MAGIC: &[u8; 8] = b"SCGAMEv1";

impl Bundle {
    /// The game appended to the executable at `exe`, when it carries one. Only the trailer and
    /// the bundle are read, not the whole program.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn embedded_in(exe: &std::path::Path) -> Result<Option<Bundle>, PlayerError> {
        use std::io::{Seek, SeekFrom};
        let read_err = |e: std::io::Error| PlayerError::Read { path: exe.display().to_string(), message: e.to_string() };
        let mut file = std::fs::File::open(exe).map_err(read_err)?;
        let len = file.metadata().map_err(read_err)?.len();
        if len < 16 {
            return Ok(None);
        }
        let mut trailer = [0u8; 16];
        file.seek(SeekFrom::Start(len - 16)).map_err(read_err)?;
        file.read_exact(&mut trailer).map_err(read_err)?;
        let (size, magic) = trailer.split_at(8);
        if magic != EMBED_MAGIC {
            return Ok(None);
        }
        let size = u64::from_le_bytes(size.try_into().map_err(|_| PlayerError::Bundle("embedded game: bad trailer".into()))?);
        if size > MAX_TOTAL || size > len - 16 {
            return Err(PlayerError::Bundle(format!("{}: the embedded game's length ({size} bytes) does not fit", exe.display())));
        }
        file.seek(SeekFrom::Start(len - 16 - size)).map_err(read_err)?;
        let mut data = Vec::new();
        (&mut file).take(size).read_to_end(&mut data).map_err(read_err)?;
        Bundle::from_zip(&data, format!("{} (embedded)", exe.display())).map(Some)
    }
}
