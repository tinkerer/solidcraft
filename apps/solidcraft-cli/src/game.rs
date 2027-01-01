//! `solidcraft-cli game`: build a game folder into a playable bundle (the engine command
//! `game.build`) or a standalone native or web package (`game.export`), or bake one design the
//! way a build does (GameEngine.md,
//! docs/game-engine/wiki/build.md).
use serde_json::{Value, json};
use solidcraft_engine::Session;
use solidcraft_game_build::{BakeOptions, HullMode};

pub(crate) const USAGE: &str = "  solidcraft-cli game build <folder|game.scgame> --target native|web|bundle --out <dir> [--player PATH | --build-player] [--os linux|windows|macos] [--arch ARCH] [--embed] [--no-zip] [--icon PNG] [--tolerance MM] [--hulls none|single|pieces] [--rebake]\n      (native and web: a standalone package (the engine command game.export): <dir> gets the player, game.scgame, player.json,\n       icon.png and a launcher (play.sh, play.bat, or an .app on macOS) and <dir>/<name>-<version>-<os>-<arch>.zip of them; --embed\n       also writes <dir>/<name>-<version>-<os>-<arch>.run (.exe), one executable that carries the game; web: the web player,\n       index.html, env.js and the bundle, for any static host, and <name>-<version>-web.zip. bundle (the default): <dir>/game.scgame and player.json (game.build). Bakes are cached by design\n       digest in <folder>/.scbuild; --player takes the native player for --os, or the web player folder; scripts/package-game-cross.sh\n       builds Windows and macOS packages)\n  solidcraft-cli game export ...   the same as game build, with --target native by default\n  solidcraft-cli game bake <design.sc> [--part PATH] [--configuration NAME] [--keep-joints] [--tolerance MM] [--hulls none|single|pieces] [--out FILE.json]\n      (one design baked as a game model: meshes in metres, mass, centre of mass, convex pieces and, with --keep-joints, its joints;\n       --out writes the whole model, the summary goes to stdout)\n";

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
        Some("build") => build(&args[1..], "bundle"),
        Some("export") => build(&args[1..], "native"),
        Some("bake") => bake(&args[1..]),
        _ => Err(format!("usage:\n{USAGE}")),
    }
}

/// `game build` and `game export`: a bundle through `game.build`, a native or web package through
/// `game.export`.
fn build(args: &[String], default_target: &str) -> Result<(), String> {
    let mut params = serde_json::Map::new();
    let mut target = default_target.to_owned();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "--target" => target = value(args, &mut i, a)?.to_owned(),
            "--out" | "--player" | "--os" | "--arch" | "--icon" => {
                let key = a.trim_start_matches("--");
                params.insert(key.into(), json!(value(args, &mut i, a)?));
            }
            "--tolerance" => {
                params.insert("default_tolerance_mm".into(), json!(tolerance(value(args, &mut i, a)?)?));
            }
            "--hulls" => {
                params.insert("hulls".into(), json!(hulls(value(args, &mut i, a)?)?));
            }
            "--rebake" | "--embed" | "--build-player" => {
                params.insert(a.trim_start_matches("--").replace('-', "_"), json!(true));
            }
            "--no-zip" => {
                params.insert("zip".into(), json!(false));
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
    let command = match target.as_str() {
        "bundle" => {
            for only in ["os", "arch", "icon", "embed", "zip", "build_player"] {
                if params.contains_key(only) {
                    return Err(format!("game build: --{} is for --target native or web", only.replace('_', "-")));
                }
            }
            params.insert("target".into(), json!("bundle"));
            "game.build"
        }
        "native" | "web" => {
            if let Some(folder) = params.remove("folder") {
                params.insert("source".into(), folder);
            }
            params.insert("target".into(), json!(target));
            "game.export"
        }
        other => return Err(format!("game build: --target {other}: native, web or bundle")),
    };
    // The engine command, as MCP, scripts and the editor run it.
    let mut s = Session::new_design("Untitled");
    let report = s.execute(command, &Value::Object(params)).map_err(|e| e.to_string())?;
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
