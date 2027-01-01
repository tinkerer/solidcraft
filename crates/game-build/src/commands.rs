//! The engine commands of the build pipeline: `game.bake` bakes the open design the way a game
//! build would, `game.build` builds a game folder. Both run headless, open no dialog and take and
//! return JSON with schemas, so the CLI, scripts, MCP and the editor reach the same code.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use solidcraft_engine::cmd::CommandSpec;
use solidcraft_engine::params::bad;
use solidcraft_engine::schema::{TypedContract, output_schema_for};
use solidcraft_engine::{Result, Session};

use crate::DEFAULT_TOLERANCE_MM;
use crate::bake::{BakeOptions, HullMode, bake_session};
#[cfg(not(target_arch = "wasm32"))]
use crate::build::build_game;
#[cfg(not(target_arch = "wasm32"))]
use crate::build::export_game;
use crate::build::{BuildOptions, BuildReport, ExportOptions, ExportReport, Target};
use crate::package::Os;

const BAKE: &str = "game.bake";
const BUILD: &str = "game.build";
const EXPORT: &str = "game.export";
const BAKE_CONTRACT: TypedContract<GameBakeParams> = TypedContract::new();
const BUILD_CONTRACT: TypedContract<GameBuildParams> = TypedContract::new();
const EXPORT_CONTRACT: TypedContract<GameExportParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new(BAKE, "Bake for Game", solidcraft_engine::checked!("game.bake", bake))
        .icon("mesh_body")
        .noundo()
        .read_only()
        .contract(&BAKE_CONTRACT)
        .output(output_schema_for::<GameBakeResult>)
        .params(
            "tolerance_mm? (chord tolerance, 0.001..1000, default 0.25), part? (a component path such as Turret/Barrel, or a body name; \
             default the whole design), keep_joints? (default false: one part; true: a part per rigid group and the joints between \
             them), hulls? (none|single|pieces, default pieces), include_model? (default false: the whole baked model, meshes included) \
             -> design, parts: [{path, vertices, triangles, faces, mass_kg?, center_of_mass_m?, convex_pieces, material?}], joints: \
             [{name, kind, parent, child, limits?}], warnings, model?. Bakes the design as it is now (activate a configuration first); \
             lengths in metres; reads only",
        ),
    CommandSpec::new(BUILD, "Build Game", solidcraft_engine::checked!("game.build", build))
        .icon("export")
        .noundo()
        .read_only()
        .contract(&BUILD_CONTRACT)
        .output(output_schema_for::<BuildReport>)
        .params(
            "folder (the game folder holding game.json), out (the folder to write), target? (bundle|web|native, default bundle), \
             player? (the prebuilt web player folder or native player executable), default_tolerance_mm? (default 0.25), hulls? \
             (none|single|pieces), rebake? (default false: designs whose digest and settings are cached are not baked again) -> \
             name, target, bundle, bundle_bytes, models: [{design, part, file, cached, parts, joints, triangles, mass_kg}], assets, \
             written, warnings. Desktop and CLI only; the open design is not changed",
        ),
    CommandSpec::new(EXPORT, "Export Game", solidcraft_engine::checked!("game.export", export))
        .icon("export")
        .noundo()
        .read_only()
        .contract(&EXPORT_CONTRACT)
        .output(output_schema_for::<ExportReport>)
        .params(
            "source (a game folder holding game.json, or a built .scgame), out (the folder to write into), target? (native|web, \
             default native), os? (linux|windows|macos, default this system), arch? (x86_64, aarch64, …; default this machine's), \
             player? (the prebuilt native player for that system, or the web player folder), build_player? (default false: build the \
             player from the SolidCraft checkout around the current folder when none is given or found), zip? (default true), \
             embed? (default false: also write one executable with the game appended), icon? (a PNG; default the game folder's \
             icon.png, else one drawn from the name), default_tolerance_mm?, hulls?, rebake? -> target, name, version, os, arch, \
             folder, files, launcher, zip?, zip_bytes?, single_file?, single_file_bytes?, player, player_built, bundle_bytes, models, \
             warnings. <out> becomes the package folder (it runs as it is) and holds <name>-<version>-<os>-<arch>.zip (or \
             <name>-<version>-web.zip) of it; desktop and CLI only",
        ),
];

#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct GameBakeParams {
    /// Chord tolerance in millimetres (0.001 to 1000). Default 0.25.
    #[serde(default)]
    pub tolerance_mm: Option<f64>,
    /// A component path (`Turret/Barrel`) or a body name. Default: the whole design.
    #[serde(default)]
    pub part: Option<String>,
    /// A part per rigid group and the joints between them. Default false: one part.
    #[serde(default)]
    pub keep_joints: Option<bool>,
    /// How collider pieces are made. Default `pieces`.
    #[serde(default)]
    pub hulls: Option<HullMode>,
    /// Return the whole baked model (meshes, hulls). Default false.
    #[serde(default)]
    pub include_model: Option<bool>,
}

/// One baked part, summed up.
#[derive(Debug, Serialize, JsonSchema)]
pub struct BakedPartSummary {
    pub path: String,
    pub vertices: usize,
    pub triangles: usize,
    /// Distinct named CAD faces.
    pub faces: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mass_kg: Option<f64>,
    /// In the part's frame, metres.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub center_of_mass_m: Option<[f64; 3]>,
    pub convex_pieces: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub material: Option<String>,
}

/// One kept joint, summed up.
#[derive(Debug, Serialize, JsonSchema)]
pub struct BakedJointSummary {
    pub name: String,
    pub kind: String,
    pub parent: String,
    pub child: String,
    /// Radians or metres.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limits: Option<[f64; 2]>,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct GameBakeResult {
    pub design: String,
    pub parts: Vec<BakedPartSummary>,
    pub joints: Vec<BakedJointSummary>,
    pub warnings: Vec<String>,
    /// The whole `BakedModel`, when `include_model` was asked.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<Value>,
}

fn bake(s: &mut Session, p: &Value) -> Result<Value> {
    let p: GameBakeParams = serde_json::from_value(p.clone()).map_err(|e| bad(BAKE, e.to_string()))?;
    let options = BakeOptions {
        tolerance_mm: p.tolerance_mm.unwrap_or(DEFAULT_TOLERANCE_MM),
        part: p.part.unwrap_or_default(),
        configuration: None,
        keep_joints: p.keep_joints.unwrap_or(false),
        hulls: p.hulls.unwrap_or_default(),
    };
    options.check().map_err(|e| bad(BAKE, e.to_string()))?;
    let design = s.doc.name.clone();
    let baked = bake_session(s, &design, "", &options).map_err(|e| bad(BAKE, e.to_string()))?;
    let m = &baked.model;
    let result = GameBakeResult {
        design,
        parts: m
            .parts
            .iter()
            .map(|part| BakedPartSummary {
                path: part.path.clone(),
                vertices: part.mesh.positions.len(),
                triangles: part.mesh.indices.len() / 3,
                faces: part.mesh.face_names.len(),
                mass_kg: part.mass,
                center_of_mass_m: part.center_of_mass,
                convex_pieces: part.convex_hulls.len(),
                material: part.cad_material.clone(),
            })
            .collect(),
        joints: m
            .joints
            .iter()
            .map(|j| BakedJointSummary {
                name: j.name.clone(),
                kind: j.kind.clone(),
                parent: j.parent.clone(),
                child: j.child.clone(),
                limits: j.limits,
            })
            .collect(),
        warnings: baked.warnings.clone(),
        model: if p.include_model.unwrap_or(false) { Some(serde_json::to_value(m).map_err(|e| bad(BAKE, e.to_string()))?) } else { None },
    };
    serde_json::to_value(result).map_err(|e| bad(BAKE, e.to_string()))
}

#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct GameBuildParams {
    /// The game folder, holding `game.json`.
    pub folder: String,
    /// The folder to write; made when missing.
    pub out: String,
    /// Default `bundle`.
    #[serde(default)]
    pub target: Option<Target>,
    /// The prebuilt player: the web player's folder, or the native player's executable.
    #[serde(default)]
    pub player: Option<String>,
    /// Chord tolerance of CAD models that ask for none, in millimetres. Default 0.25.
    #[serde(default)]
    pub default_tolerance_mm: Option<f64>,
    #[serde(default)]
    pub hulls: Option<HullMode>,
    /// Bake every design again. Default false.
    #[serde(default)]
    pub rebake: Option<bool>,
}

/// The options `game.build`'s parameters ask for.
pub(crate) fn build_options(p: &GameBuildParams) -> std::result::Result<BuildOptions, String> {
    if p.folder.trim().is_empty() || p.out.trim().is_empty() {
        return Err("`folder` and `out` must name folders".into());
    }
    let mut o = BuildOptions::new(p.target.unwrap_or_default(), &p.out);
    o.player = p.player.as_ref().map(Into::into);
    if let Some(t) = p.default_tolerance_mm {
        if !(t.is_finite() && (crate::MIN_TOLERANCE_MM..=crate::MAX_TOLERANCE_MM).contains(&t)) {
            return Err(format!("`default_tolerance_mm` must be between {} and {} mm", crate::MIN_TOLERANCE_MM, crate::MAX_TOLERANCE_MM));
        }
        o.default_tolerance_mm = t;
    }
    o.hulls = p.hulls.unwrap_or_default();
    o.rebake = p.rebake.unwrap_or(false);
    Ok(o)
}

fn build(_s: &mut Session, p: &Value) -> Result<Value> {
    let p: GameBuildParams = serde_json::from_value(p.clone()).map_err(|e| bad(BUILD, e.to_string()))?;
    let options = build_options(&p).map_err(|e| bad(BUILD, e))?;
    #[cfg(target_arch = "wasm32")]
    {
        let _ = options;
        Err(bad(BUILD, "building a game reads and writes folders: use the desktop app or `solidcraft-cli game build`"))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let report = build_game(std::path::Path::new(&p.folder), &options).map_err(|e| bad(BUILD, e.to_string()))?;
        serde_json::to_value(report).map_err(|e| bad(BUILD, e.to_string()))
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct GameExportParams {
    /// A game folder (holding `game.json`) or a built `.scgame`.
    pub source: String,
    /// The folder the package goes in; made when missing.
    pub out: String,
    /// `native` (default) or `web`.
    #[serde(default)]
    pub target: Option<Target>,
    /// The system a native package is for. Default: this one.
    #[serde(default)]
    pub os: Option<Os>,
    /// The processor, in Rust's names (`x86_64`, `aarch64`). Default: this machine's.
    #[serde(default)]
    pub arch: Option<String>,
    /// The prebuilt player: the native executable for `os`, or the web player's folder.
    #[serde(default)]
    pub player: Option<String>,
    /// Build the player from the SolidCraft checkout when none is given or found. Default false.
    #[serde(default)]
    pub build_player: Option<bool>,
    /// Zip the package folder. Default true.
    #[serde(default)]
    pub zip: Option<bool>,
    /// Also write one executable that carries the game. Default false.
    #[serde(default)]
    pub embed: Option<bool>,
    /// A PNG icon. Default: the game folder's `icon.png`, else one drawn from the game's name.
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub default_tolerance_mm: Option<f64>,
    #[serde(default)]
    pub hulls: Option<HullMode>,
    #[serde(default)]
    pub rebake: Option<bool>,
}

/// The options `game.export`'s parameters ask for.
pub(crate) fn export_options(p: &GameExportParams) -> std::result::Result<ExportOptions, String> {
    if p.source.trim().is_empty() || p.out.trim().is_empty() {
        return Err("`source` and `out` must name a game and a folder".into());
    }
    let target = p.target.unwrap_or(Target::Native);
    if target == Target::Bundle {
        return Err("`target` is native or web (game.build writes a bare bundle)".into());
    }
    let build = build_options(&GameBuildParams {
        folder: p.source.clone(),
        out: p.out.clone(),
        target: None,
        player: None,
        default_tolerance_mm: p.default_tolerance_mm,
        hulls: p.hulls,
        rebake: p.rebake,
    })?;
    let mut o = ExportOptions::new(target, &p.out);
    o.player = p.player.as_ref().filter(|s| !s.trim().is_empty()).map(Into::into);
    o.build_player = p.build_player.unwrap_or(false);
    if let Some(os) = p.os {
        o.package.os = os;
    }
    if let Some(arch) = &p.arch {
        crate::package::check_arch(arch).map_err(|e| e.to_string())?;
        o.package.arch = arch.clone();
    }
    o.package.zip = p.zip.unwrap_or(true);
    o.package.embed = p.embed.unwrap_or(false);
    if let Some(icon) = &p.icon {
        let data = crate::package::read_capped(std::path::Path::new(icon), crate::package::MAX_ICON_BYTES).map_err(|e| e.to_string())?;
        o.package.icon_png = Some(data);
    }
    o.default_tolerance_mm = build.default_tolerance_mm;
    o.hulls = build.hulls;
    o.rebake = build.rebake;
    Ok(o)
}

fn export(_s: &mut Session, p: &Value) -> Result<Value> {
    let p: GameExportParams = serde_json::from_value(p.clone()).map_err(|e| bad(EXPORT, e.to_string()))?;
    let options = export_options(&p).map_err(|e| bad(EXPORT, e))?;
    #[cfg(target_arch = "wasm32")]
    {
        let _ = options;
        Err(bad(EXPORT, "exporting a game reads and writes folders: use the desktop app or `solidcraft-cli game build`"))
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let report = export_game(std::path::Path::new(&p.source), &options).map_err(|e| bad(EXPORT, e.to_string()))?;
        serde_json::to_value(report).map_err(|e| bad(EXPORT, e.to_string()))
    }
}
