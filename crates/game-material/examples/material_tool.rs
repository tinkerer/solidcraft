//! Checks material files and dumps what they make.
//!
//! ```text
//! cargo run -p solidcraft-game-material --example material_tool -- check materials/*.json
//! cargo run -p solidcraft-game-material --example material_tool -- wgsl materials/camo.json
//! cargo run -p solidcraft-game-material --example material_tool -- textures materials/brick.json out/
//! cargo run -p solidcraft-game-material --example material_tool -- starters out/
//! ```
//!
//! `textures` writes each procedural texture as a binary PPM (`<material>-<texture>.ppm`).
use std::path::Path;

use solidcraft_game_material::{GameMaterial, RgbaImage, TextureSource, starter_materials};

fn ppm(img: &RgbaImage) -> Vec<u8> {
    let mut out = format!("P6\n{} {}\n255\n", img.width, img.height).into_bytes();
    for px in img.pixels.chunks(4) {
        out.extend_from_slice(px.get(..3).unwrap_or(&[0, 0, 0]));
    }
    out
}

fn load(path: &str) -> Result<GameMaterial, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    GameMaterial::from_json(&text).map_err(|e| format!("{path}: {e}"))
}

fn dump_textures(m: &GameMaterial, dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    for (name, t) in &m.textures {
        if let TextureSource::Procedural { pattern, size } = &t.source {
            let img = pattern.generate(*size).map_err(|e| e.to_string())?;
            let file = dir.join(format!("{}-{name}.ppm", m.id));
            std::fs::write(&file, ppm(&img)).map_err(|e| e.to_string())?;
            println!("wrote {}", file.display());
        }
    }
    Ok(())
}

fn run(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("check") => {
            let mut bad = 0;
            for path in args.iter().skip(1) {
                match load(path).and_then(|m| m.compile().map_err(|e| format!("{path}: {e}"))) {
                    Ok(c) => println!("ok   {path}: {} textures, {} WGSL lines", c.textures.len(), c.wgsl.lines().count()),
                    Err(e) => {
                        bad += 1;
                        println!("FAIL {e}");
                    }
                }
            }
            if bad > 0 { Err(format!("{bad} material(s) failed")) } else { Ok(()) }
        }
        Some("wgsl") => {
            let m = load(args.get(1).ok_or("wgsl <file>")?)?;
            let c = m.compile().map_err(|e| e.to_string())?;
            println!("{}", c.full_source());
            Ok(())
        }
        Some("textures") => {
            let m = load(args.get(1).ok_or("textures <file> <dir>")?)?;
            dump_textures(&m, Path::new(args.get(2).ok_or("textures <file> <dir>")?))
        }
        Some("starters") => {
            let dir = Path::new(args.get(1).ok_or("starters <dir>")?);
            for m in starter_materials() {
                let m = m.map_err(|e| e.to_string())?;
                m.compile().map_err(|e| format!("{}: {e}", m.id))?;
                println!("ok   {} ({}), density {} kg/m³", m.id, m.name, m.physical().density);
                dump_textures(&m, dir)?;
            }
            Ok(())
        }
        _ => Err("usage: material_tool check <files…> | wgsl <file> | textures <file> <dir> | starters <dir>".into()),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = run(&args) {
        println!("error: {e}");
        std::process::exit(1);
    }
}
