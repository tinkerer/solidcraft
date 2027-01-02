//! `solidcraft-cli game`: build a game folder into a playable bundle (the engine command
//! `game.build`), or bake one design the way a build does (GameEngine.md,
//! docs/game-engine/wiki/build.md).
use serde_json::{Value, json};
use solidcraft_engine::Session;
use solidcraft_game_build::{BakeOptions, HullMode};

pub(crate) const USAGE: &str = "  solidcraft-cli game build <folder> [--target bundle|web|native] --out <dir> [--player PATH] [--tolerance MM] [--hulls none|single|pieces] [--rebake]\n      (bakes every CAD model of the game in <folder> (its game.json) and writes <dir>/game.scgame and <dir>/player.json; web adds\n       index.html and the web player's files, native the player executable; bakes are cached by design digest in <folder>/.scbuild)\n  solidcraft-cli game bake <design.sc> [--part PATH] [--configuration NAME] [--keep-joints] [--tolerance MM] [--hulls none|single|pieces] [--out FILE.json]\n      (one design baked as a game model: meshes in metres, mass, centre of mass, convex pieces and, with --keep-joints, its joints;\n       --out writes the whole model, the summary goes to stdout)\n";

fn value<'a>(args: &'a [String], i: &mut usize, flag: &str) -> Result<&'a str, String> {
    *i += 1;
    args.get(*i).map(String::as_str).ok_or_else(|| format!("{flag} needs a value"))
}

fn tolerance(text: &str) -> Result<f64, String> {
    text.parse::<f64>()
        .ok()
        .filter(|t| t.is_finite() && *t > 0.0)
        .ok_or_else(|| format!("--tolerance must be a positive number of millimetres, not `{text}`"))
}

fn hulls(text: &str) -> Result<HullMode, String> {
    serde_json::from_value(json!(text)).map_err(|_| format!("--hulls must be none, single or pieces, not `{text}`"))
}

pub(crate) fn run(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("build") => build(&args[1..]),
        Some("bake") => bake(&args[1..]),
        _ => Err(format!("usage:\n{USAGE}")),
    }
}

fn build(args: &[String]) -> Result<(), String> {
    let mut params = serde_json::Map::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "--target" => {
                params.insert("target".into(), json!(value(args, &mut i, a)?));
            }
            "--out" => {
                params.insert("out".into(), json!(value(args, &mut i, a)?));
            }
            "--player" => {
                params.insert("player".into(), json!(value(args, &mut i, a)?));
            }
            "--tolerance" => {
                params.insert("default_tolerance_mm".into(), json!(tolerance(value(args, &mut i, a)?)?));
            }
            "--hulls" => {
                params.insert("hulls".into(), json!(hulls(value(args, &mut i, a)?)?));
            }
            "--rebake" => {
                params.insert("rebake".into(), json!(true));
            }
            flag if flag.starts_with("--") => return Err(format!("game build: unknown option {flag}\nusage:\n{USAGE}")),
            folder if !params.contains_key("folder") => {
                params.insert("folder".into(), json!(folder));
            }
            extra => return Err(format!("game build: one game folder, not also `{extra}`")),
        }
        i += 1;
    }
    if !params.contains_key("folder") || !params.contains_key("out") {
        return Err(format!("game build needs a game folder and --out\nusage:\n{USAGE}"));
    }
    // The engine command, as MCP, scripts and the editor run it.
    let mut s = Session::new_design("Untitled");
    let report = s.execute("game.build", &Value::Object(params)).map_err(|e| e.to_string())?;
    for w in report.get("warnings").and_then(Value::as_array).into_iter().flatten() {
        solidcraft_engine::note!("warning: {}", w.as_str().unwrap_or_default());
    }
    crate::print_line(&crate::pretty(&report))
}

fn bake(args: &[String]) -> Result<(), String> {
    let mut options = BakeOptions::default();
    let mut design = None;
    let mut out = None;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "--part" => options.part = value(args, &mut i, a)?.to_owned(),
            "--configuration" => options.configuration = Some(value(args, &mut i, a)?.to_owned()),
            "--keep-joints" => options.keep_joints = true,
            "--tolerance" => options.tolerance_mm = tolerance(value(args, &mut i, a)?)?,
            "--hulls" => options.hulls = hulls(value(args, &mut i, a)?)?,
            "--out" => out = Some(value(args, &mut i, a)?.to_owned()),
            flag if flag.starts_with("--") => return Err(format!("game bake: unknown option {flag}\nusage:\n{USAGE}")),
            path if design.is_none() => design = Some(path.to_owned()),
            extra => return Err(format!("game bake: one design, not also `{extra}`")),
        }
        i += 1;
    }
    let Some(design) = design else { return Err(format!("game bake needs a design\nusage:\n{USAGE}")) };
    let bytes = solidcraft_engine::io::vfs::read(&design, solidcraft_engine::io::limits::max_design_bytes())
        .map_err(|e| format!("{design}: {}", solidcraft_engine::io::limits::explain(solidcraft_engine::io::limits::Kind::Design, e)))?;
    let baked = solidcraft_game_build::bake_design_bytes(&design, &bytes, Some(&design), &options).map_err(|e| format!("{design}: {e}"))?;
    for w in &baked.warnings {
        solidcraft_engine::note!("warning: {w}");
    }
    let m = &baked.model;
    if let Some(out) = &out {
        let text = serde_json::to_string(m).map_err(|e| e.to_string())?;
        std::fs::write(out, text).map_err(|e| format!("{out}: {e}"))?;
    }
    let summary = json!({
        "design": m.design,
        "source_digest": m.source_digest,
        "tolerance_mm": options.tolerance_mm,
        "parts": m.parts.iter().map(|p| json!({
            "path": p.path,
            "vertices": p.mesh.positions.len(),
            "triangles": p.mesh.indices.len() / 3,
            "faces": p.mesh.face_names.len(),
            "mass_kg": p.mass,
            "center_of_mass_m": p.center_of_mass,
            "convex_pieces": p.convex_hulls.len(),
            "material": p.cad_material,
        })).collect::<Vec<_>>(),
        "joints": m.joints.iter().map(|j| json!({"name": j.name, "kind": j.kind, "parent": j.parent, "child": j.child, "limits": j.limits})).collect::<Vec<_>>(),
        "warnings": baked.warnings,
        "out": out,
    });
    crate::print_line(&crate::pretty(&summary))
}
