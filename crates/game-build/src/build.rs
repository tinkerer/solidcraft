//! A game folder built into a `.scgame` bundle, and for a target, a folder that plays it.
//!
//! ```text
//! <out>/                      --target web                 --target native
//!   player.json               PlayerManifest               PlayerManifest
//!   game.scgame               the bundle                   the bundle
//!   index.html                the player's shell, or ours  -
//!   <the web player's files>  solidcraft_player.js, …_bg.wasm
//!   solidcraft-player[.exe]   -                            the player executable
//! ```
//!
//! The game folder is hostile: `game.json` and every design and asset are read with size
//! limits, a design path must stay inside the folder (no `..`, no absolute path, no link out),
//! and links inside the asset folders are skipped.
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use solidcraft_game_core::{BakedModel, CadModel, Component, Game, GameObject};

use crate::bake::{BakeOptions, HullMode, bake_design_bytes, digest};
use crate::bundle::{
    ASSET_FOLDERS, BUNDLE_FILE, BakedEntry, Bundle, BundleManifest, MAX_ENTRIES, MAX_ENTRY_BYTES, MAX_TOTAL_BYTES, PLAYER_MANIFEST_FILE,
    PlayerManifest, check_entry_name, to_json,
};
use crate::{BuildError, DEFAULT_TOLERANCE_MM};

/// The largest `game.json` read.
pub const MAX_GAME_JSON_BYTES: u64 = 64 << 20;
/// The largest design file read.
pub const MAX_DESIGN_BYTES: u64 = 1 << 30;
/// The deepest folder nesting walked under an asset folder.
const MAX_ASSET_DEPTH: usize = 16;
/// The web player's files, as the player workstream's web build names them.
pub const WEB_PLAYER_FILES: &[&str] = &["solidcraft_player.js", "solidcraft_player_bg.wasm"];
/// The native player's executable name.
pub const NATIVE_PLAYER: &str = if cfg!(windows) { "solidcraft-player.exe" } else { "solidcraft-player" };

/// What to build.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    /// The bundle and `player.json` only.
    #[default]
    Bundle,
    /// A static web folder: the bundle, the web player and `index.html`.
    Web,
    /// The bundle next to the native player executable.
    Native,
}

/// How to build.
#[derive(Debug, Clone, PartialEq)]
pub struct BuildOptions {
    pub target: Target,
    /// The folder to write; made when missing.
    pub out: PathBuf,
    /// The prebuilt player: the web player's folder, or the native player's executable. `None`:
    /// `SOLIDCRAFT_PLAYER_WEB` / `SOLIDCRAFT_PLAYER_NATIVE`, else `player-web/` or
    /// `solidcraft-player` next to the running program.
    pub player: Option<PathBuf>,
    /// The chord tolerance of CAD models that ask for none, in millimetres.
    pub default_tolerance_mm: f64,
    pub hulls: HullMode,
    /// Where baked models are kept between builds, by design digest and settings. `None`:
    /// `<game>/.scbuild/cache`.
    pub cache: Option<PathBuf>,
    /// Bake every design again, whatever the cache holds.
    pub rebake: bool,
}

impl BuildOptions {
    pub fn new(target: Target, out: impl Into<PathBuf>) -> BuildOptions {
        BuildOptions {
            target,
            out: out.into(),
            player: None,
            default_tolerance_mm: DEFAULT_TOLERANCE_MM,
            hulls: HullMode::Pieces,
            cache: None,
            rebake: false,
        }
    }
}

/// One baked model of a build.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct BuiltModel {
    pub design: String,
    pub part: String,
    /// The bundle entry.
    pub file: String,
    /// Taken from the cache rather than baked.
    pub cached: bool,
    pub parts: usize,
    pub joints: usize,
    pub triangles: usize,
    /// Kilograms, summed over the parts that have a mass.
    pub mass_kg: f64,
}

/// What a build made.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct BuildReport {
    pub name: String,
    pub target: Target,
    /// The bundle written.
    pub bundle: String,
    pub bundle_bytes: u64,
    pub models: Vec<BuiltModel>,
    /// Asset entries packed.
    pub assets: usize,
    /// Every file written into the output folder, relative to it.
    pub written: Vec<String>,
    /// What the build or a bake had to say (a missing player, a part without mass, …).
    pub warnings: Vec<String>,
}

/// Every CAD model the game's scenes and prefabs use, each once.
pub fn cad_models(game: &Game) -> Vec<CadModel> {
    let objects = game.scenes.iter().flat_map(|s| s.objects.iter()).chain(game.prefabs.iter().flat_map(|p| p.objects.iter()));
    let mut seen: Vec<CadModel> = Vec::new();
    for c in objects.flat_map(|o: &GameObject| o.components.iter()) {
        if let Component::CadModel(m) = c
            && !seen.contains(m)
        {
            seen.push(m.clone());
        }
    }
    seen
}

/// Reads at most `limit` bytes of a file, refusing a larger one.
fn read_limited(path: &Path, limit: u64) -> Result<Vec<u8>, BuildError> {
    let file = std::fs::File::open(path).map_err(|e| BuildError::io(path, e))?;
    let mut data = Vec::new();
    file.take(limit + 1).read_to_end(&mut data).map_err(|e| BuildError::io(path, e))?;
    if data.len() as u64 > limit {
        return Err(BuildError::TooLarge { what: path.display().to_string(), limit });
    }
    Ok(data)
}

/// `relative` inside the game folder `root` (already canonical): refused when it is absolute,
/// climbs out with `..`, or is a link that leads outside.
fn inside(root: &Path, relative: &str) -> Result<PathBuf, BuildError> {
    let refuse = |why: &str| Err(BuildError::Refused(format!("design path {relative:?} {why}")));
    if relative.is_empty() || relative.len() > 1024 {
        return refuse("is empty or too long");
    }
    if relative.contains('\\') || relative.contains(':') || relative.starts_with('/') {
        return refuse("must be relative to the game folder, with `/` between folders");
    }
    if relative.split('/').any(|p| p == ".." || p.is_empty()) {
        return refuse("must stay inside the game folder");
    }
    let path = root.join(relative);
    let real = path.canonicalize().map_err(|e| BuildError::io(&path, e))?;
    if !real.starts_with(root) {
        return refuse("leads outside the game folder");
    }
    if !real.is_file() {
        return refuse("is not a file");
    }
    Ok(real)
}

/// A bundle entry name for a baked model: the design's file stem in safe characters and the
/// start of its cache key.
fn baked_entry_name(design: &str, key: &str) -> String {
    let stem = design.rsplit('/').next().unwrap_or(design);
    let stem = stem.strip_suffix(".sc").unwrap_or(stem);
    let safe: String =
        stem.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c.to_ascii_lowercase() } else { '-' }).take(48).collect();
    let short = key.get(..12).unwrap_or(key);
    format!("baked/{}-{short}.json", if safe.is_empty() { "design" } else { &safe })
}

/// The folder under the cache where the files bakes make (materials, their images) are kept.
const CACHE_ASSETS: &str = "assets";

/// The cached bake under `key`, when it is there, whole and of the same design file, with the
/// files its parts' looks need (a bake whose files are gone is baked again).
fn from_cache(dir: &Path, key: &str, digest: &str) -> Option<(BakedModel, BTreeMap<String, Vec<u8>>)> {
    let data = read_limited(&dir.join(format!("{key}.json")), MAX_ENTRY_BYTES).ok()?;
    let model: BakedModel = serde_json::from_slice(&data).ok()?;
    if model.source_digest != digest || model.validate().is_err() {
        return None;
    }
    let mut files = BTreeMap::new();
    let read = |name: &str| -> Option<Vec<u8>> {
        check_entry_name(name).ok()?;
        read_limited(&dir.join(CACHE_ASSETS).join(name), MAX_ENTRY_BYTES).ok()
    };
    for a in model.parts.iter().filter_map(|p| p.appearance.as_ref()) {
        let json = format!("materials/{}.json", a.material);
        let text = read(&json)?;
        let material = solidcraft_game_material::GameMaterial::from_json(std::str::from_utf8(&text).ok()?).ok()?;
        for path in material.textures.values().filter_map(|t| match &t.source {
            solidcraft_game_material::TextureSource::File { path } => Some(path.clone()),
            solidcraft_game_material::TextureSource::Procedural { .. } => None,
        }) {
            files.insert(path.clone(), read(&path)?);
        }
        for m in &a.maps {
            files.insert(m.path.clone(), read(&m.path)?);
        }
        files.insert(json, text);
    }
    Some((model, files))
}

fn to_cache(dir: &Path, key: &str, model: &BakedModel, files: &BTreeMap<String, Vec<u8>>) -> Result<(), BuildError> {
    std::fs::create_dir_all(dir).map_err(|e| BuildError::io(dir, e))?;
    for (name, data) in files {
        check_entry_name(name)?;
        let path = dir.join(CACHE_ASSETS).join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| BuildError::io(parent, e))?;
        }
        std::fs::write(&path, data).map_err(|e| BuildError::io(&path, e))?;
    }
    let path = dir.join(format!("{key}.json"));
    let tmp = dir.join(format!("{key}.json.part"));
    std::fs::write(&tmp, serde_json::to_vec(model).map_err(|e| BuildError::Design(e.to_string()))?).map_err(|e| BuildError::io(&tmp, e))?;
    std::fs::rename(&tmp, &path).map_err(|e| BuildError::io(&path, e))
}

/// Every file under the asset folders, by bundle entry name. Links and hidden files are skipped.
fn gather_assets(root: &Path, warnings: &mut Vec<String>) -> Result<BTreeMap<String, Vec<u8>>, BuildError> {
    let mut out = BTreeMap::new();
    let mut total = 0u64;
    for folder in ASSET_FOLDERS {
        let mut stack = vec![(root.join(folder), folder.to_string(), 0usize)];
        while let Some((dir, prefix, depth)) = stack.pop() {
            let Ok(meta) = std::fs::symlink_metadata(&dir) else { continue };
            if !meta.is_dir() {
                continue;
            }
            let mut entries: Vec<_> = std::fs::read_dir(&dir).map_err(|e| BuildError::io(&dir, e))?.filter_map(|e| e.ok()).collect();
            entries.sort_by_key(|e| e.file_name());
            for e in entries {
                let name = e.file_name().to_string_lossy().into_owned();
                if name.starts_with('.') {
                    continue;
                }
                let entry = format!("{prefix}/{name}");
                let meta = std::fs::symlink_metadata(e.path()).map_err(|err| BuildError::io(e.path(), err))?;
                if meta.file_type().is_symlink() {
                    warnings.push(format!("{entry} is a link; left out of the bundle"));
                } else if meta.is_dir() {
                    if depth + 1 > MAX_ASSET_DEPTH {
                        warnings.push(format!("{entry} is nested too deep; left out of the bundle"));
                    } else {
                        stack.push((e.path(), entry, depth + 1));
                    }
                } else if meta.is_file() {
                    if check_entry_name(&entry).is_err() {
                        warnings.push(format!("{entry:?} is not a name a bundle can hold; left out"));
                        continue;
                    }
                    let data = read_limited(&e.path(), MAX_ENTRY_BYTES)?;
                    total += data.len() as u64;
                    if total > MAX_TOTAL_BYTES {
                        return Err(BuildError::TooLarge { what: "the game's assets".into(), limit: MAX_TOTAL_BYTES });
                    }
                    if out.len() >= MAX_ENTRIES {
                        return Err(BuildError::TooLarge { what: "the game's asset files".into(), limit: MAX_ENTRIES as u64 });
                    }
                    out.insert(entry, data);
                }
            }
        }
    }
    Ok(out)
}

/// Bakes every CAD model of the game in `folder` and packs the bundle, in memory. Designs whose
/// digest and settings are in the cache are not baked again.
pub fn bundle_game(folder: &Path, options: &BuildOptions, warnings: &mut Vec<String>) -> Result<(Bundle, Vec<BuiltModel>), BuildError> {
    let root = folder.canonicalize().map_err(|e| BuildError::io(folder, e))?;
    let text = read_limited(&root.join("game.json"), MAX_GAME_JSON_BYTES)?;
    let text = String::from_utf8(text).map_err(|_| BuildError::Refused("game.json is not UTF-8".into()))?;
    let game = Game::from_json(&text).map_err(BuildError::Game)?;
    if !(options.default_tolerance_mm.is_finite() && options.default_tolerance_mm > 0.0) {
        return Err(BuildError::Refused("the default tolerance must be a positive number of millimetres".into()));
    }
    let cache = options.cache.clone().unwrap_or_else(|| root.join(".scbuild").join("cache"));
    let mut designs: BTreeMap<String, (PathBuf, Vec<u8>, String)> = BTreeMap::new();
    let mut manifest = BundleManifest {
        name: game.name.clone(),
        version: game.version.clone(),
        default_tolerance_mm: options.default_tolerance_mm,
        ..BundleManifest::default()
    };
    let mut baked = BTreeMap::new();
    let mut built = Vec::new();
    // The materials and images the bakes made of the parts' looks.
    let mut generated: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for model in cad_models(&game) {
        if !designs.contains_key(&model.design) {
            let path = inside(&root, &model.design)?;
            let bytes = read_limited(&path, MAX_DESIGN_BYTES)?;
            let d = digest(&bytes);
            designs.insert(model.design.clone(), (path, bytes, d));
        }
        let Some((path, bytes, d)) = designs.get(&model.design) else { continue };
        let mut bake = BakeOptions::for_model(&model, options.default_tolerance_mm);
        bake.hulls = options.hulls;
        let key = bake.cache_key(d);
        let cached = if options.rebake { None } else { from_cache(&cache, &key, d) };
        let was_cached = cached.is_some();
        let (model_baked, files) = match cached {
            Some(m) => m,
            None => {
                let b = bake_design_bytes(&model.design, bytes, path.to_str(), &bake).map_err(|e| {
                    BuildError::Design(format!("{} ({}): {e}", model.design, if model.part.is_empty() { "whole design" } else { &model.part }))
                })?;
                warnings.extend(b.warnings.into_iter().map(|w| format!("{}: {w}", model.design)));
                if let Err(e) = to_cache(&cache, &key, &b.model, &b.files) {
                    warnings.push(format!("the bake of {} was not cached: {e}", model.design));
                }
                (b.model, b.files)
            }
        };
        for (name, data) in files {
            generated.entry(name).or_insert(data);
        }
        let file = baked_entry_name(&model.design, &key);
        built.push(BuiltModel {
            design: model.design.clone(),
            part: model.part.clone(),
            file: file.clone(),
            cached: was_cached,
            parts: model_baked.parts.len(),
            joints: model_baked.joints.len(),
            triangles: model_baked.parts.iter().map(|p| p.mesh.indices.len() / 3).sum(),
            mass_kg: model_baked.parts.iter().filter_map(|p| p.mass).sum(),
        });
        manifest.models.push(BakedEntry {
            design: model.design.clone(),
            part: model.part.clone(),
            configuration: model.configuration.clone(),
            keep_joints: model.keep_joints,
            tolerance_mm: bake.tolerance_mm,
            file: file.clone(),
            source_digest: d.clone(),
        });
        baked.insert(file, model_baked);
    }
    let mut files = gather_assets(&root, warnings)?;
    // The game's own files win over what a bake made: a game author's material is theirs.
    let mut total: u64 = files.values().map(|d| d.len() as u64).sum();
    for (name, data) in generated {
        if files.contains_key(&name) {
            warnings.push(format!("{name}: the game has a file of this name, so the design look baked as it is left out"));
            continue;
        }
        check_entry_name(&name)?;
        total += data.len() as u64;
        if total > MAX_TOTAL_BYTES || files.len() >= MAX_ENTRIES {
            return Err(BuildError::TooLarge { what: "the game's assets and baked looks".into(), limit: MAX_TOTAL_BYTES });
        }
        files.insert(name, data);
    }
    Ok((Bundle { manifest, game, baked, files }, built))
}

/// The prebuilt player for `target`, if one is found (see [`BuildOptions::player`]).
fn find_player(target: Target, asked: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = asked {
        return Some(p.to_path_buf());
    }
    let (var, beside) = match target {
        Target::Bundle => return None,
        Target::Web => ("SOLIDCRAFT_PLAYER_WEB", "player-web"),
        Target::Native => ("SOLIDCRAFT_PLAYER_NATIVE", NATIVE_PLAYER),
    };
    if let Some(p) = std::env::var_os(var).filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(p));
    }
    let exe = std::env::current_exe().ok()?;
    let candidate = exe.parent()?.join(beside);
    candidate.exists().then_some(candidate)
}

/// The page that starts the web player when the player brings none: it loads the player's
/// module, which reads `player.json` and fetches the bundle.
const WEB_SHELL: &str = r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>SolidCraft game</title>
<style>html,body{margin:0;height:100%;background:#0d0f14;color:#c8ccd4;font:14px system-ui,sans-serif}canvas{display:block;width:100%;height:100%}#status{position:fixed;left:12px;bottom:10px}</style>
</head>
<body>
<canvas id="solidcraft-player"></canvas>
<div id="status">Loading…</div>
<script type="module">
const status = document.getElementById("status");
try {
  const player = await import("./solidcraft_player.js");
  await player.default();
  status.remove();
} catch (e) {
  status.textContent = "This game's player could not start: " + e;
}
</script>
</body>
</html>
"#;

fn copy_file(from: &Path, to: &Path, written: &mut Vec<String>, name: &str) -> Result<(), BuildError> {
    std::fs::copy(from, to).map_err(|e| BuildError::io(from, e))?;
    written.push(name.to_owned());
    Ok(())
}

/// Builds the game in `folder` for `options.target` into `options.out`.
pub fn build_game(folder: &Path, options: &BuildOptions) -> Result<BuildReport, BuildError> {
    let mut warnings = Vec::new();
    let (bundle, models) = bundle_game(folder, options, &mut warnings)?;
    let bytes = bundle.to_bytes()?;
    let out = &options.out;
    std::fs::create_dir_all(out).map_err(|e| BuildError::io(out, e))?;
    let mut written = Vec::new();
    let bundle_path = out.join(BUNDLE_FILE);
    std::fs::write(&bundle_path, &bytes).map_err(|e| BuildError::io(&bundle_path, e))?;
    written.push(BUNDLE_FILE.to_owned());
    let target_name = match options.target {
        Target::Bundle => "bundle",
        Target::Web => "web",
        Target::Native => "native",
    };
    let player_manifest = PlayerManifest {
        name: bundle.game.name.clone(),
        version: bundle.game.version.clone(),
        target: target_name.to_owned(),
        ..PlayerManifest::default()
    };
    std::fs::write(out.join(PLAYER_MANIFEST_FILE), to_json(&player_manifest)?).map_err(|e| BuildError::io(out.join(PLAYER_MANIFEST_FILE), e))?;
    written.push(PLAYER_MANIFEST_FILE.to_owned());

    let player = find_player(options.target, options.player.as_deref());
    match options.target {
        Target::Bundle => {}
        Target::Web => {
            let mut has_shell = false;
            match player.as_deref().filter(|p| p.is_dir()) {
                Some(dir) => {
                    let mut names: Vec<String> = std::fs::read_dir(dir)
                        .map_err(|e| BuildError::io(dir, e))?
                        .filter_map(|e| e.ok())
                        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                        .map(|e| e.file_name().to_string_lossy().into_owned())
                        .filter(|n| !n.starts_with('.') && n != BUNDLE_FILE && n != PLAYER_MANIFEST_FILE)
                        .collect();
                    names.sort();
                    for n in &names {
                        copy_file(&dir.join(n), &out.join(n), &mut written, n)?;
                    }
                    has_shell = names.iter().any(|n| n == "index.html");
                    for need in WEB_PLAYER_FILES {
                        if !names.iter().any(|n| n == need) {
                            warnings.push(format!("the web player folder {} has no {need}", dir.display()));
                        }
                    }
                }
                None => warnings.push(
                    "no web player found (give --player <folder>, or set SOLIDCRAFT_PLAYER_WEB): the folder has the bundle and the page, not the player".into(),
                ),
            }
            if !has_shell {
                std::fs::write(out.join("index.html"), WEB_SHELL).map_err(|e| BuildError::io(out.join("index.html"), e))?;
                written.push("index.html".to_owned());
            }
        }
        Target::Native => match player.as_deref().filter(|p| p.is_file()) {
            Some(exe) => {
                copy_file(exe, &out.join(NATIVE_PLAYER), &mut written, NATIVE_PLAYER)?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let path = out.join(NATIVE_PLAYER);
                    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).map_err(|e| BuildError::io(&path, e))?;
                }
            }
            None => warnings.push(format!(
                "no native player found (give --player <executable>, or set SOLIDCRAFT_PLAYER_NATIVE): copy {NATIVE_PLAYER} next to the bundle to play it"
            )),
        },
    }
    let assets = bundle.files.len();
    let unique: BTreeSet<String> = written.drain(..).collect();
    Ok(BuildReport {
        name: bundle.game.name.clone(),
        target: options.target,
        bundle: bundle_path.display().to_string(),
        bundle_bytes: bytes.len() as u64,
        models,
        assets,
        written: unique.into_iter().collect(),
        warnings,
    })
}
