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
use crate::build::{BuildOptions, BuildReport, Target};

const BAKE: &str = "game.bake";
const BUILD: &str = "game.build";
const BAKE_CONTRACT: TypedContract<GameBakeParams> = TypedContract::new();
const BUILD_CONTRACT: TypedContract<GameBuildParams> = TypedContract::new();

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
             -> design, parts: [{path, vertices, triangles, faces, mass_kg?, center_of_mass_m?, convex_pieces, material?, appearance?, game_material?, texture_maps?}], joints: \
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
    /// The part's own look in the design (its appearance's name), when it has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub appearance: Option<String>,
    /// The game material the look becomes in a built game (`materials/<id>.json`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub game_material: Option<String>,
    /// The roles of the look's image maps (`base_color`, `normal_open_gl`, `roughness`, `metallic`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub texture_maps: Vec<String>,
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
                appearance: part.appearance.as_ref().map(|a| a.name.clone()),
                game_material: part.appearance.as_ref().map(|a| a.material.clone()),
                texture_maps: part.appearance.iter().flat_map(|a| a.maps.iter().map(|m| m.role.clone())).collect(),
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
