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
use crate::package::{Os, PackageOptions, PackageReport};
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

/// The cached bake under `key`, when it is there, whole and of the same design file.
fn from_cache(dir: &Path, key: &str, digest: &str) -> Option<BakedModel> {
    let data = read_limited(&dir.join(format!("{key}.json")), MAX_ENTRY_BYTES).ok()?;
    let model: BakedModel = serde_json::from_slice(&data).ok()?;
    (model.source_digest == digest && model.validate().is_ok()).then_some(model)
}

fn to_cache(dir: &Path, key: &str, model: &BakedModel) -> Result<(), BuildError> {
    std::fs::create_dir_all(dir).map_err(|e| BuildError::io(dir, e))?;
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
        let model_baked = match cached {
            Some(m) => m,
            None => {
                let b = bake_design_bytes(&model.design, bytes, path.to_str(), &bake).map_err(|e| {
                    BuildError::Design(format!("{} ({}): {e}", model.design, if model.part.is_empty() { "whole design" } else { &model.part }))
                })?;
                warnings.extend(b.warnings.into_iter().map(|w| format!("{}: {w}", model.design)));
                if let Err(e) = to_cache(&cache, &key, &b.model) {
                    warnings.push(format!("the bake of {} was not cached: {e}", model.design));
                }
                b.model
            }
        };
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
    let files = gather_assets(&root, warnings)?;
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
                std::fs::write(out.join("index.html"), crate::package::WEB_SHELL).map_err(|e| BuildError::io(out.join("index.html"), e))?;
                written.push("index.html".to_owned());
            }
            // The player's wasm imports its clock from `env.js` (the page's import map).
            if !out.join("env.js").is_file() {
                std::fs::write(out.join("env.js"), crate::package::WEB_ENV_JS).map_err(|e| BuildError::io(out.join("env.js"), e))?;
                written.push("env.js".to_owned());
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

/// How to export a game as a standalone package (see [`crate::package`]).
#[derive(Debug, Clone, PartialEq)]
pub struct ExportOptions {
    /// `Native` or `Web`.
    pub target: Target,
    /// The package folder; its zip and the one-file form go in it too.
    pub out: PathBuf,
    /// The prebuilt player: the native executable for `package.os`, or the web player's folder.
    pub player: Option<PathBuf>,
    /// With no player given or found, build one from the SolidCraft workspace around the current
    /// folder (`cargo build --release -p solidcraft-player`, or `scripts/build-player-web.sh`).
    pub build_player: bool,
    /// The system, processor, zip and one-file choices, and the icon.
    pub package: PackageOptions,
    /// How the bundle is built when the source is a game folder.
    pub default_tolerance_mm: f64,
    pub hulls: HullMode,
    pub rebake: bool,
}

impl ExportOptions {
    pub fn new(target: Target, out: impl Into<PathBuf>) -> ExportOptions {
        ExportOptions {
            target,
            out: out.into(),
            player: None,
            build_player: false,
            package: PackageOptions::default(),
            default_tolerance_mm: DEFAULT_TOLERANCE_MM,
            hulls: HullMode::Pieces,
            rebake: false,
        }
    }
}

/// What an export made.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct ExportReport {
    #[serde(flatten)]
    pub package: PackageReport,
    /// The player packed: a path, and whether this export built it.
    pub player: String,
    pub player_built: bool,
    pub bundle_bytes: u64,
    /// The models baked or taken from the cache (empty when the source was a `.scgame`).
    pub models: Vec<BuiltModel>,
    pub warnings: Vec<String>,
}

#[cfg(not(target_arch = "wasm32"))]
/// The SolidCraft workspace around the current folder: the nearest folder up that holds the
/// player's crate.
fn workspace_root() -> Option<PathBuf> {
    let mut dir = std::env::current_dir().ok()?;
    loop {
        if dir.join("apps/solidcraft-player/Cargo.toml").is_file() && dir.join("Cargo.toml").is_file() {
            return Some(dir);
        }
        if !dir.pop() {
            return None;
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// The last lines of a failed tool's output, for the error message.
fn tail(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(12)..].join("\n")
}

/// Builds the player for `target` (and `os`/`arch` when native) from the workspace.
#[cfg(not(target_arch = "wasm32"))]
fn build_player(target: Target, os: Os, arch: &str) -> Result<PathBuf, BuildError> {
    let root = workspace_root().ok_or_else(|| {
        BuildError::Refused("building the player needs a SolidCraft source checkout around the current folder; give --player instead".into())
    })?;
    let target_dir = std::env::var_os("CARGO_TARGET_DIR").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| root.join("target"));
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    match target {
        Target::Web => {
            let out = target_dir.join("player-web");
            let script = root.join("scripts/build-player-web.sh");
            let run = std::process::Command::new("bash").arg(&script).arg(&out).current_dir(&root).output().map_err(|e| BuildError::io(&script, e))?;
            if !run.status.success() {
                return Err(BuildError::Refused(format!("building the web player failed:\n{}", tail(&run.stderr))));
            }
            Ok(out)
        }
        _ => {
            let host = os == Os::host() && arch == crate::package::host_arch();
            let triple = os.triple(arch);
            let mut cmd = std::process::Command::new(cargo);
            cmd.args(["build", "--release", "-p", "solidcraft-player", "--manifest-path"]).arg(root.join("Cargo.toml"));
            if !host {
                cmd.args(["--target", &triple]);
            }
            let run = cmd.current_dir(&root).output().map_err(|e| BuildError::io(&root, e))?;
            if !run.status.success() {
                return Err(BuildError::Refused(format!(
                    "building the player for {triple} failed (see scripts/package-game-cross.sh for what a cross build needs):\n{}",
                    tail(&run.stderr)
                )));
            }
            let dir = if host { target_dir.join("release") } else { target_dir.join(&triple).join("release") };
            Ok(dir.join(os.player_name()))
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn build_player(_: Target, _: Os, _: &str) -> Result<PathBuf, BuildError> {
    Err(BuildError::Refused("the browser cannot build a player".into()))
}

/// Exports `source` (a game folder, or a built `.scgame`) as a standalone package: the bundle,
/// the player, an icon and a launcher in `out`, zipped as `<out>/<name>-<version>-<os>-<arch>.zip`,
/// and with `package.embed` one executable that carries the game (see [`crate::package`]).
pub fn export_game(source: &Path, options: &ExportOptions) -> Result<ExportReport, BuildError> {
    let mut warnings = Vec::new();
    let os = options.package.os;
    crate::package::check_arch(&options.package.arch)?;
    if options.target == Target::Bundle {
        return Err(BuildError::Refused("an export is for `native` or `web`; `game.build` writes a bare bundle".into()));
    }
    let (bytes, name, version, models, icon) = if source.is_dir() {
        let mut build = BuildOptions::new(Target::Bundle, &options.out);
        build.default_tolerance_mm = options.default_tolerance_mm;
        build.hulls = options.hulls;
        build.rebake = options.rebake;
        let (bundle, models) = bundle_game(source, &build, &mut warnings)?;
        let icon = crate::package::game_icon(source)?;
        (bundle.to_bytes()?, bundle.game.name.clone(), bundle.game.version.clone(), models, icon)
    } else {
        let bytes = read_limited(source, MAX_TOTAL_BYTES)?;
        let bundle = Bundle::from_bytes(&bytes)?;
        let (name, version) = (bundle.game.name.clone(), bundle.game.version.clone());
        (bytes, name, version, Vec::new(), None)
    };
    let mut package = options.package.clone();
    if package.icon_png.is_none() {
        package.icon_png = icon;
    }
    // The player: as given, else found (only one for this very system), else built.
    let host = os == Os::host() && package.arch == crate::package::host_arch();
    let found = match &options.player {
        Some(p) => Some(p.clone()),
        None if options.target == Target::Web || host => find_player(options.target, None),
        None => None,
    };
    let (player, built) = match found {
        Some(p) => (p, false),
        None if options.build_player => (build_player(options.target, os, &package.arch)?, true),
        None => {
            return Err(BuildError::Refused(match options.target {
                Target::Web => "no web player: give --player <folder> (scripts/build-player-web.sh makes one), set SOLIDCRAFT_PLAYER_WEB, or pass --build-player in a SolidCraft checkout".to_owned(),
                _ => format!(
                    "no player for {}-{}: give --player <{}> (scripts/package-game-cross.sh builds one per system), set SOLIDCRAFT_PLAYER_NATIVE, or pass --build-player in a SolidCraft checkout",
                    os.name(),
                    package.arch,
                    os.player_name()
                ),
            }));
        }
    };
    std::fs::create_dir_all(&options.out).map_err(|e| BuildError::io(&options.out, e))?;
    let report = match options.target {
        Target::Web => {
            if !player.is_dir() {
                return Err(BuildError::Refused(format!("the web player {} is not a folder", player.display())));
            }
            crate::package::package_web(&options.out, &name, &version, &bytes, &player, package.zip, package.icon_png.clone())?
        }
        _ => {
            if !player.is_file() {
                return Err(BuildError::Refused(format!("the player {} is not a file", player.display())));
            }
            let exe = read_limited(&player, crate::package::MAX_PLAYER_BYTES)?;
            if crate::package::embedded(&exe).is_some() {
                return Err(BuildError::Refused(format!("{} already carries a game; give the bare player", player.display())));
            }
            crate::package::package_native(&options.out, &name, &version, &bytes, &exe, &package)?
        }
    };
    Ok(ExportReport {
        package: report,
        player: player.display().to_string(),
        player_built: built,
        bundle_bytes: bytes.len() as u64,
        models,
        warnings,
    })
}
