//! Tests of the build pipeline: hulls, the bundle format, baking real designs and building game
//! folders, hostile ones included.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;

use solidcraft_game_core::{BakedMesh, BakedModel, BakedPart, CadModel, Component, Game, GameObject, ObjectId, Scene, Transform};

use crate::BuildError;
use crate::bundle::{BakedEntry, Bundle, BundleManifest, PlayerManifest, check_entry_name};
use crate::hull::{convex_hull, convex_pieces};

/// A box's corners and its 12 outward triangles.
fn box_mesh(lo: [f64; 3], hi: [f64; 3], base: u32) -> (Vec<[f64; 3]>, Vec<[u32; 3]>) {
    let p = (0..8)
        .map(|i| [if i & 1 == 0 { lo[0] } else { hi[0] }, if i & 2 == 0 { lo[1] } else { hi[1] }, if i & 4 == 0 { lo[2] } else { hi[2] }])
        .collect();
    let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
    let t = quads.iter().flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]).map(|t: [u32; 3]| t.map(|i| i + base)).collect();
    (p, t)
}

#[test]
fn hull_of_a_cube_is_its_eight_corners() {
    let (mut pts, _) = box_mesh([0.0; 3], [1.0; 3], 0);
    // Points inside and repeats change nothing.
    pts.extend([[0.5, 0.5, 0.5], [0.2, 0.9, 0.1], [1.0, 1.0, 1.0]]);
    let h = convex_hull(&pts).unwrap();
    assert_eq!(h.points.len(), 8);
    assert_eq!(h.triangles.len(), 12);
    assert!((h.volume() - 1.0).abs() < 1e-9, "{}", h.volume());
}

#[test]
fn hull_of_a_dense_sphere_is_bounded_and_close() {
    let mut pts = Vec::new();
    for i in 0..60 {
        for j in 0..120 {
            let (t, f) = (std::f64::consts::PI * (i as f64 + 0.5) / 60.0, std::f64::consts::TAU * j as f64 / 120.0);
            use cad_geom::det::{cos, sin};
            pts.push([sin(t) * cos(f), sin(t) * sin(f), cos(t)]);
        }
    }
    let h = convex_hull(&pts).unwrap();
    assert!(h.points.len() <= crate::hull::MAX_HULL_POINTS, "{}", h.points.len());
    let sphere = 4.0 / 3.0 * std::f64::consts::PI;
    assert!(h.volume() > 0.9 * sphere && h.volume() <= sphere + 1e-9, "{}", h.volume());
}

#[test]
fn hull_refuses_flat_too_few_and_non_finite_points() {
    assert!(convex_hull(&[[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]).is_none());
    assert!(convex_hull(&[[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [1.0, 1.0, 0.0], [0.5, 0.2, 0.0]]).is_none());
    assert!(convex_hull(&[[f64::NAN; 3], [f64::INFINITY, 0.0, 0.0], [0.0; 3], [1.0, 0.0, 0.0]]).is_none());
    // Non-finite points are dropped, the rest still make a hull.
    let (mut pts, _) = box_mesh([0.0; 3], [2.0; 3], 0);
    pts.push([f64::NAN, 0.0, 0.0]);
    assert_eq!(convex_hull(&pts).unwrap().points.len(), 8);
}

#[test]
fn a_box_is_one_piece_and_an_l_is_two() {
    let (p, t) = box_mesh([0.0; 3], [1.0, 2.0, 3.0], 0);
    assert_eq!(convex_pieces(&p, &t).len(), 1);
    // An L: a long bar along x and a tall post at its end.
    let (mut p, mut t) = box_mesh([0.0; 3], [10.0, 1.0, 1.0], 0);
    let (p2, t2) = box_mesh([0.0, 0.0, 1.0], [1.0, 1.0, 10.0], 8);
    p.extend(p2);
    t.extend(t2);
    let pieces = convex_pieces(&p, &t);
    assert!(pieces.len() >= 2, "{}", pieces.len());
    let whole = convex_hull(&p).unwrap().volume();
    let sum: f64 = pieces.iter().map(|piece| convex_hull(piece).unwrap().volume()).sum();
    assert!(sum < 0.6 * whole, "pieces {sum} whole {whole}");
    // Every corner of the L is inside some piece's box.
    for c in &p {
        assert!(pieces.iter().any(|piece| (0..3).all(|k| {
            let lo = piece.iter().map(|q| q[k]).fold(f64::MAX, f64::min);
            let hi = piece.iter().map(|q| q[k]).fold(f64::MIN, f64::max);
            c[k] >= lo - 1e-9 && c[k] <= hi + 1e-9
        })));
    }
}

#[test]
fn convex_pieces_survive_hostile_meshes() {
    assert!(convex_pieces(&[], &[]).is_empty());
    // Indices out of range and non-finite positions are skipped, never a panic.
    let p = vec![[0.0; 3], [f64::NAN; 3], [1.0, 0.0, 0.0]];
    assert!(convex_pieces(&p, &[[0, 1, 2], [0, 7, 99]]).is_empty());
}

fn tiny_model(design: &str) -> BakedModel {
    BakedModel {
        design: design.into(),
        source_digest: "abc".into(),
        parts: vec![BakedPart {
            path: String::new(),
            transform: Transform::IDENTITY,
            mesh: BakedMesh {
                positions: vec![[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
                normals: vec![[0.0, 0.0, 1.0]; 3],
                uvs: vec![],
                indices: vec![0, 1, 2],
                triangle_faces: vec![0],
                face_names: vec!["F1:top".into()],
            },
            cad_material: Some("Steel".into()),
            mass: Some(1.5),
            center_of_mass: Some([0.3, 0.3, 0.0]),
            convex_hulls: vec![],
        }],
        joints: vec![],
    }
}

fn game_with(models: &[CadModel]) -> Game {
    let mut scene = Scene::new("Main");
    for (i, m) in models.iter().enumerate() {
        scene.add(GameObject::new(ObjectId(i as u64 + 1), format!("O{i}")).with(Component::CadModel(m.clone()))).unwrap();
    }
    Game { name: "Test".into(), start_scene: "Main".into(), scenes: vec![scene], ..Game::default() }
}

#[test]
fn bundle_round_trips_and_finds_each_models_bake() {
    let cad = CadModel { design: "models/box.sc".into(), ..CadModel::default() };
    let mut bundle = Bundle {
        manifest: BundleManifest {
            name: "Test".into(),
            models: vec![BakedEntry {
                design: "models/box.sc".into(),
                tolerance_mm: crate::DEFAULT_TOLERANCE_MM,
                file: "baked/box-1.json".into(),
                source_digest: "abc".into(),
                ..BakedEntry::default()
            }],
            ..BundleManifest::default()
        },
        game: game_with(std::slice::from_ref(&cad)),
        baked: BTreeMap::from([("baked/box-1.json".to_owned(), tiny_model("models/box.sc"))]),
        files: BTreeMap::from([("textures/a.png".to_owned(), vec![1, 2, 3]), ("scripts/ai/tank.ts".to_owned(), b"export {}".to_vec())]),
    };
    let bytes = bundle.to_bytes().unwrap();
    // The same bundle packs to the same bytes.
    assert_eq!(bytes, bundle.to_bytes().unwrap());
    let back = Bundle::from_bytes(&bytes).unwrap();
    bundle.manifest.files = bundle.files.keys().cloned().collect();
    assert_eq!(back, bundle);
    assert_eq!(back.baked_for(&cad).unwrap().parts[0].mass, Some(1.5));
    // Another tolerance, part or joint setting is another bake.
    assert!(back.baked_for(&CadModel { tolerance_mm: 2.0, ..cad.clone() }).is_none());
    assert!(back.baked_for(&CadModel { keep_joints: true, ..cad.clone() }).is_none());
    assert!(back.baked_for(&CadModel { tolerance_mm: crate::DEFAULT_TOLERANCE_MM, ..cad }).is_some());
}

/// A zip holding exactly `entries`.
fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    use std::io::Write;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, data) in entries {
        zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn hostile_bundles_are_refused() {
    let manifest = serde_json::to_vec(&BundleManifest::default()).unwrap();
    let game = game_with(&[]).to_json().unwrap();
    let ok = zip_of(&[("manifest.json", &manifest), ("game.json", game.as_bytes())]);
    assert!(Bundle::from_bytes(&ok).is_ok());
    for bad in [
        zip_of(&[("manifest.json", &manifest), ("game.json", game.as_bytes()), ("../evil.txt", b"x")]),
        zip_of(&[("manifest.json", &manifest), ("game.json", game.as_bytes()), ("textures/../../evil", b"x")]),
        zip_of(&[("manifest.json", &manifest), ("game.json", game.as_bytes()), ("readme.txt", b"x")]),
        zip_of(&[
            ("manifest.json", &manifest),
            ("game.json", game.as_bytes()),
            ("baked/x.json", b"{\"parts\": [{\"mesh\": {\"indices\": [0, 1, 2]}}]}"),
        ]),
        zip_of(&[("manifest.json", &manifest), ("game.json", b"{\"format\": \"other\"}")]),
        zip_of(&[("manifest.json", b"{\"format\": \"solidcraft-bundle/99\"}"), ("game.json", game.as_bytes())]),
        zip_of(&[("manifest.json", b"{\"default_tolerance_mm\": -1}"), ("game.json", game.as_bytes())]),
        zip_of(&[("game.json", game.as_bytes())]),
        zip_of(&[
            ("manifest.json", br#"{"models": [{"design": "a.sc", "file": "baked/missing.json", "tolerance_mm": 1}]}"#),
            ("game.json", game.as_bytes()),
        ]),
        b"not a zip".to_vec(),
        Vec::new(),
    ] {
        assert!(Bundle::from_bytes(&bad).is_err());
    }
    for name in ["", "/etc/passwd", "../x", "textures/./a", "textures//a", "textures\\a", "c:/x", "textures", "baked", "models/a.sc", "a\u{0}b"] {
        assert!(check_entry_name(name).is_err(), "{name:?}");
    }
    for name in ["game.json", "manifest.json", "baked/a.json", "textures/sub/a.png", "sounds/boom.ogg"] {
        check_entry_name(name).unwrap();
    }
    // Writing refuses what reading would.
    let b = Bundle { files: BTreeMap::from([("models/tank.sc".to_owned(), vec![])]), ..Bundle::default() };
    assert!(b.to_bytes().is_err());
    let b = Bundle {
        manifest: BundleManifest {
            models: vec![BakedEntry { file: "baked/none.json".into(), ..BakedEntry::default() }],
            ..BundleManifest::default()
        },
        ..Bundle::default()
    };
    assert!(b.to_bytes().is_err());
}

#[test]
fn player_manifest_names_a_bundle_beside_it() {
    let m = PlayerManifest::from_json(r#"{"format": "solidcraft-player/1", "bundle": "game.scgame", "target": "web"}"#).unwrap();
    assert_eq!(m.bundle, "game.scgame");
    for bad in [
        r#"{"format": "solidcraft-player/1", "bundle": "../game.scgame"}"#,
        r#"{"format": "solidcraft-player/1", "bundle": "/tmp/game.scgame"}"#,
        r#"{"format": "solidcraft-player/1", "bundle": "game.zip"}"#,
        r#"{"format": "solidcraft-player/1", "bundle": ""}"#,
        r#"{"format": "other", "bundle": "game.scgame"}"#,
        "[]",
    ] {
        assert!(matches!(PlayerManifest::from_json(bad), Err(BuildError::Bundle(_))), "{bad}");
    }
}

/// A small built bundle for packaging tests.
fn small_bundle(name: &str, version: &str) -> Vec<u8> {
    let mut game = game_with(&[]);
    game.name = name.into();
    game.version = version.into();
    Bundle { manifest: BundleManifest { name: name.into(), version: version.into(), ..BundleManifest::default() }, game, baked: BTreeMap::new(), files: BTreeMap::new() }
        .to_bytes()
        .unwrap()
}

fn zip_names(path: &std::path::Path) -> Vec<(String, Option<u32>)> {
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(std::fs::read(path).unwrap())).unwrap();
    (0..z.len()).map(|i| z.by_index(i).map(|f| (f.name().unwrap().into_owned(), f.unix_mode())).unwrap()).collect()
}

#[test]
fn embedded_bundles_round_trip_and_bad_trailers_are_ignored() {
    use crate::package::{EMBED_MAGIC, embed, embedded};
    let bundle = small_bundle("Embedded", "1");
    let exe = b"\x7fELF pretend player".to_vec();
    let one = embed(&exe, &bundle);
    assert_eq!(embedded(&one), Some(&bundle[..]));
    assert_eq!(Bundle::from_bytes(embedded(&one).unwrap()).unwrap().game.name, "Embedded");
    assert_eq!(embedded(&exe), None);
    assert_eq!(embedded(b""), None);
    assert_eq!(embedded(EMBED_MAGIC), None);
    // A length past the start of the file, or past the limit, is no bundle.
    for len in [u64::MAX, one.len() as u64, crate::bundle::MAX_TOTAL_BYTES + 1] {
        let mut bad = exe.clone();
        bad.extend_from_slice(&len.to_le_bytes());
        bad.extend_from_slice(EMBED_MAGIC);
        assert_eq!(embedded(&bad), None, "{len}");
    }
}

#[test]
fn package_names_are_plain_and_icons_are_real_pngs() {
    use crate::package::{Os, check_arch, icon, package_name, slug, web_package_name};
    assert_eq!(package_name("Iron Tread", "0.3.1", Os::Linux, "x86_64"), "iron-tread-0.3.1-linux-x86_64");
    assert_eq!(package_name("../../etc/passwd", "", Os::Windows, "aarch64"), "etc-passwd-0-windows-aarch64");
    assert_eq!(web_package_name("Brick Yard!", "1.0 beta"), "brick-yard-1.0-beta-web");
    assert_eq!(slug("", "game"), "game");
    assert_eq!(slug("...", "game"), "game");
    assert_eq!(slug(&"x".repeat(500), "game").len(), 48);
    assert_eq!(Os::parse("Darwin").unwrap(), Os::Macos);
    assert!(Os::parse("amiga").is_err());
    assert!(check_arch("x86_64").is_ok() && check_arch("../x").is_err() && check_arch("").is_err());
    assert_eq!(Os::Windows.player_name(), "solidcraft-player.exe");
    assert_eq!(Os::Macos.triple("aarch64"), "aarch64-apple-darwin");

    let png = icon::default_icon("Brickyard").unwrap();
    let decoder = png::Decoder::new(std::io::Cursor::new(&png));
    let mut reader = decoder.read_info().unwrap();
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut pixels).unwrap();
    assert_eq!((info.width, info.height), (256, 256));
    // Transparent corners, an opaque middle, and another name gives another colour.
    assert_eq!(pixels[3], 0);
    let mid = (128 * 256 + 128) * 4;
    assert_eq!(pixels[mid + 3], 255);
    assert_ne!(icon::default_icon("Iron Tread").unwrap(), png);
    let ico = icon::ico_from_png(&png).unwrap();
    assert_eq!(&ico[..6], &[0, 0, 1, 0, 1, 0]);
    assert_eq!(&ico[22..], &png[..]);
    let icns = icon::icns_from_png(&png);
    assert_eq!(&icns[..4], b"icns");
    assert_eq!(u32::from_be_bytes(icns[4..8].try_into().unwrap()) as usize, icns.len());
    assert!(icon::ico_from_png(b"nope").is_err());
}

#[test]
fn native_packages_have_the_player_bundle_icon_and_launcher_for_each_system() {
    use crate::package::{Os, PackageOptions, package_native};
    let dir = tempfile::tempdir().unwrap();
    let bundle = small_bundle("Iron Tread", "0.3.1");
    let player = b"pretend player".to_vec();
    for (os, launcher, expect) in [
        (Os::Linux, "play.sh", &["solidcraft-player", "game.scgame", "player.json", "icon.png", "play.sh", "iron-tread.desktop", "README.txt"][..]),
        (Os::Windows, "play.bat", &["solidcraft-player.exe", "game.scgame", "player.json", "icon.png", "icon.ico", "play.bat", "README.txt"][..]),
        (
            Os::Macos,
            "Iron Tread.app",
            &[
                "Iron Tread.app/Contents/MacOS/solidcraft-player",
                "Iron Tread.app/Contents/MacOS/game.scgame",
                "Iron Tread.app/Contents/MacOS/player.json",
                "Iron Tread.app/Contents/Info.plist",
                "Iron Tread.app/Contents/Resources/icon.icns",
                "icon.png",
                "README.txt",
            ][..],
        ),
    ] {
        let out = dir.path().join(os.name());
        let options = PackageOptions { os, arch: "x86_64".into(), zip: true, embed: true, icon_png: None };
        let r = package_native(&out, "Iron Tread", "0.3.1", &bundle, &player, &options).unwrap();
        assert_eq!(r.launcher, launcher);
        let mut want: Vec<String> = expect.iter().map(|s| s.to_string()).collect();
        want.sort();
        assert_eq!(r.files, want, "{os:?}");
        for f in &r.files {
            assert!(out.join(f).is_file(), "{f}");
        }
        let pkg = format!("iron-tread-0.3.1-{}-x86_64", os.name());
        // The zip holds the same files under one top folder, and the programs stay runnable.
        let names = zip_names(&out.join(format!("{pkg}.zip")));
        assert_eq!(names.len(), want.len());
        for (name, mode) in &names {
            let rel = name.strip_prefix(&format!("{pkg}/")).unwrap();
            assert!(want.iter().any(|w| w == rel), "{name}");
            let runs = rel.ends_with("solidcraft-player") || rel.ends_with(".exe") || rel == "play.sh" || rel.ends_with(".desktop");
            assert_eq!(mode.map(|m| m & 0o111 != 0), Some(runs), "{name}");
        }
        // The one-file form is the player with the bundle after it.
        let single = std::fs::read(r.single_file.as_ref().unwrap()).unwrap();
        assert!(single.starts_with(&player));
        assert_eq!(crate::package::embedded(&single), Some(&bundle[..]));
        let manifest = PlayerManifest::from_json(&std::fs::read_to_string(if os == Os::Macos {
            out.join("Iron Tread.app/Contents/MacOS/player.json")
        } else {
            out.join("player.json")
        })
        .unwrap())
        .unwrap();
        assert_eq!((manifest.target.as_str(), manifest.name.as_str(), manifest.version.as_str()), ("native", "Iron Tread", "0.3.1"));
    }
    let bat = std::fs::read_to_string(dir.path().join("windows/play.bat")).unwrap();
    assert!(bat.contains("solidcraft-player.exe\" \"%~dp0game.scgame\" %*"), "{bat}");
    let plist = std::fs::read_to_string(dir.path().join("macos/Iron Tread.app/Contents/Info.plist")).unwrap();
    assert!(plist.contains("<string>org.solidcraft.game.iron-tread</string>"), "{plist}");
    // A bad icon or architecture is refused, not packed.
    let options = PackageOptions { icon_png: Some(b"not a png".to_vec()), ..PackageOptions::default() };
    assert!(package_native(&dir.path().join("bad"), "X", "1", &bundle, &player, &options).is_err());
    let options = PackageOptions { arch: "x86/64".into(), ..PackageOptions::default() };
    assert!(package_native(&dir.path().join("bad"), "X", "1", &bundle, &player, &options).is_err());
}

#[test]
fn web_packages_run_from_a_static_folder() {
    use crate::package::package_web;
    let dir = tempfile::tempdir().unwrap();
    let bundle = small_bundle("Brickyard", "1.0");
    let player = dir.path().join("player-web");
    std::fs::create_dir_all(&player).unwrap();
    for f in ["solidcraft_player.js", "solidcraft_player_bg.wasm", "README.md"] {
        std::fs::write(player.join(f), f).unwrap();
    }
    let out = dir.path().join("web");
    let r = package_web(&out, "Brickyard", "1.0", &bundle, &player, true, None).unwrap();
    assert_eq!(
        r.files,
        ["README.txt", "env.js", "game.scgame", "icon.png", "index.html", "player.json", "solidcraft_player.js", "solidcraft_player_bg.wasm"]
    );
    let page = std::fs::read_to_string(out.join("index.html")).unwrap();
    assert!(page.contains("<canvas id=\"player\"") && page.contains("\"env\": \"./env.js\"") && page.contains("<title>Brickyard</title>"), "{page}");
    assert_eq!(zip_names(&out.join("brickyard-1.0-web.zip")).len(), 8);
    // The player's own page is kept, titled for the game.
    std::fs::write(player.join("index.html"), "<title>SolidCraft game</title><canvas id=\"player\">").unwrap();
    package_web(&out, "Brickyard", "1.0", &bundle, &player, false, None).unwrap();
    assert_eq!(std::fs::read_to_string(out.join("index.html")).unwrap(), "<title>Brickyard</title><canvas id=\"player\">");
    // A folder without the player's wasm is refused.
    std::fs::remove_file(player.join("solidcraft_player_bg.wasm")).unwrap();
    assert!(package_web(&dir.path().join("web2"), "Brickyard", "1.0", &bundle, &player, true, None).is_err());
}

#[cfg(feature = "bake")]
mod baking {
    use std::path::{Path, PathBuf};

    use serde_json::{Value, json};
    use solidcraft_engine::Session;
    use solidcraft_game_core::CadModel;

    use super::game_with;
    use crate::{BakeOptions, BuildError, BuildOptions, Bundle, ExportOptions, HullMode, Target, bake_design_bytes, build_game, export_game};

    fn run(s: &mut Session, id: &str, p: Value) -> Value {
        s.execute(id, &p).unwrap_or_else(|e| panic!("{id}: {e}"))
    }

    /// The design `examples/material-card.json` builds: a 10 × 20 × 5 mm box of a 0.8 g/cm³
    /// material, saved as a design file.
    fn material_card_design(dir: &Path) -> Vec<u8> {
        let script: Value = serde_json::from_str(include_str!("../../../examples/material-card.json")).unwrap();
        let mut s = Session::new_design("Specimen");
        for step in script["commands"].as_array().unwrap() {
            run(&mut s, step["command"].as_str().unwrap(), step["params"].clone());
        }
        save(&mut s, dir, "box.sc")
    }

    fn save(s: &mut Session, dir: &Path, name: &str) -> Vec<u8> {
        let path = dir.join(name);
        run(s, "file.save_as", json!({"path": path.to_str().unwrap()}));
        std::fs::read(&path).unwrap()
    }

    /// A grounded base plate and a knob on a revolute joint about the plate's top.
    fn hinged(dir: &Path) -> Vec<u8> {
        let mut s = Session::new_design("Knob");
        run(&mut s, "component.create", json!({"name": "Plate"}));
        run(&mut s, "solid.box", json!({"length": 30, "width": 20, "height": 6, "corner": [-15, -10, 0]}));
        run(&mut s, "component.activate", json!({"component": "root"}));
        run(&mut s, "component.create", json!({"name": "Knob", "grounded": false}));
        run(&mut s, "solid.cylinder", json!({"base": [0, 0, 6], "axis": [0, 0, 1], "radius": 10, "height": 10, "operation": "new"}));
        run(
            &mut s,
            "joint.create",
            json!({"type": "revolute", "a": {"occurrence": "Plate", "face": [0, 0, 6]}, "b": {"occurrence": "Knob", "circle": [0, 0, 6]}, "name": "Spin"}),
        );
        save(&mut s, dir, "knob.sc")
    }

    fn extent(points: &[[f32; 3]]) -> [f64; 3] {
        [0, 1, 2].map(|k| {
            let lo = points.iter().map(|p| p[k] as f64).fold(f64::MAX, f64::min);
            let hi = points.iter().map(|p| p[k] as f64).fold(f64::MIN, f64::max);
            hi - lo
        })
    }

    #[test]
    fn bakes_the_material_card_box_in_metres_with_its_exact_mass() {
        // Links engine-app, whose load-time install then has run; calling it again is a no-op.
        solidcraft_engine_app::install();
        let dir = tempfile::tempdir().unwrap();
        let bytes = material_card_design(dir.path());
        let baked = bake_design_bytes("models/box.sc", &bytes, None, &BakeOptions::default()).unwrap();
        let m = &baked.model;
        assert_eq!(m.design, "models/box.sc");
        assert_eq!(m.source_digest, crate::digest(&bytes));
        assert_eq!(m.parts.len(), 1);
        let part = &m.parts[0];
        assert_eq!(part.mesh.indices.len() / 3, 12, "a box is 12 triangles");
        assert_eq!(part.mesh.face_names.len(), 6, "{:?}", part.mesh.face_names);
        assert_eq!(part.mesh.triangle_faces.len(), 12);
        let mut e = extent(&part.mesh.positions);
        e.sort_by(f64::total_cmp);
        for (got, want) in e.iter().zip([0.005, 0.010, 0.020]) {
            assert!((got - want).abs() < 1e-6, "extent {e:?}");
        }
        // 1000 mm³ at 0.8 g/cm³ is 0.8 g.
        let mass = part.mass.unwrap();
        assert!((mass - 0.0008).abs() < 1e-9, "{mass}");
        assert_eq!(part.cad_material.as_deref(), Some("Synthetic candidate"));
        // The centre of a box is the middle of its corners.
        let c = part.center_of_mass.unwrap();
        for k in 0..3 {
            let lo = part.mesh.positions.iter().map(|p| p[k] as f64).fold(f64::MAX, f64::min);
            let hi = part.mesh.positions.iter().map(|p| p[k] as f64).fold(f64::MIN, f64::max);
            assert!((c[k] - (lo + hi) / 2.0).abs() < 1e-7, "{c:?}");
        }
        // One convex piece: the box's eight corners.
        assert_eq!(part.convex_hulls.len(), 1);
        assert_eq!(part.convex_hulls[0].len(), 8);
        // Normals are unit and point away from the centre.
        for (p, n) in part.mesh.positions.iter().zip(&part.mesh.normals) {
            let len = n.iter().map(|v| (*v as f64) * (*v as f64)).sum::<f64>().sqrt();
            assert!((len - 1.0).abs() < 1e-5);
            let out: f64 = (0..3).map(|k| (p[k] as f64 - c[k]) * n[k] as f64).sum();
            assert!(out > 0.0);
        }
        // The body by name bakes the same part; a name the design lacks is refused.
        let one = bake_design_bytes("b", &bytes, None, &BakeOptions { part: "Specimen".into(), ..BakeOptions::default() }).unwrap();
        assert_eq!(one.model.parts[0].mesh.indices.len(), part.mesh.indices.len());
        assert_eq!(one.model.parts[0].path, "Specimen");
        let missing = bake_design_bytes("b", &bytes, None, &BakeOptions { part: "Turret".into(), ..BakeOptions::default() });
        assert!(matches!(missing, Err(BuildError::Design(_))), "{missing:?}");
        // No hulls when none are asked.
        let bare = bake_design_bytes("b", &bytes, None, &BakeOptions { hulls: HullMode::None, ..BakeOptions::default() }).unwrap();
        assert!(bare.model.parts[0].convex_hulls.is_empty());
    }

    #[test]
    fn bake_refuses_bad_tolerances_and_bytes_that_are_no_design() {
        // Links engine-app, whose load-time install then has run; calling it again is a no-op.
        solidcraft_engine_app::install();
        for t in [0.0, -1.0, f64::NAN, f64::INFINITY, 1e9] {
            let r = bake_design_bytes("x", b"", None, &BakeOptions { tolerance_mm: t, ..BakeOptions::default() });
            assert!(matches!(r, Err(BuildError::Refused(_))), "{t}: {r:?}");
        }
        for junk in [&b""[..], b"PK\x03\x04 truncated", b"{\"features\": 7}", &[0xff; 64]] {
            assert!(bake_design_bytes("x", junk, None, &BakeOptions::default()).is_err());
        }
    }

    #[test]
    fn keeps_assembly_joints_between_rigid_parts() {
        // Links engine-app, whose load-time install then has run; calling it again is a no-op.
        solidcraft_engine_app::install();
        let dir = tempfile::tempdir().unwrap();
        let bytes = hinged(dir.path());
        let whole = bake_design_bytes("knob", &bytes, None, &BakeOptions::default()).unwrap().model;
        assert_eq!(whole.parts.len(), 1);
        assert!(whole.joints.is_empty());
        let baked = bake_design_bytes("knob", &bytes, None, &BakeOptions { keep_joints: true, ..BakeOptions::default() }).unwrap().model;
        let paths: Vec<&str> = baked.parts.iter().map(|p| p.path.as_str()).collect();
        // Parts are named by occurrence, which is unique where a component is placed twice.
        assert!(paths.contains(&"Plate:1") && paths.contains(&"Knob:1"), "{paths:?}");
        assert_eq!(baked.joints.len(), 1, "{:?}", baked.joints);
        let j = &baked.joints[0];
        assert_eq!((j.name.as_str(), j.kind.as_str(), j.parent.as_str(), j.child.as_str()), ("Spin", "revolute", "Plate:1", "Knob:1"));
        // The joint sits on the plate's top (6 mm up), on the knob's axis, in the plate's frame.
        let plate = baked.parts.iter().find(|p| p.path == "Plate:1").unwrap();
        let world = plate.transform.apply(j.frame.translation);
        assert!((world[0]).abs() < 1e-9 && (world[1]).abs() < 1e-9 && (world[2] - 0.006).abs() < 1e-9, "{world:?}");
        // Masses add up to the whole design's.
        let sum: f64 = baked.parts.iter().map(|p| p.mass.unwrap()).sum();
        assert!((sum - whole.parts[0].mass.unwrap()).abs() < 1e-12);
        // Only the knob, by component or occurrence name: one part, no joint.
        let by_occurrence = bake_design_bytes("knob", &bytes, None, &BakeOptions { part: "Knob:1".into(), ..BakeOptions::default() }).unwrap();
        assert_eq!(by_occurrence.model.parts.len(), 1);
        let knob =
            bake_design_bytes("knob", &bytes, None, &BakeOptions { part: "Knob".into(), keep_joints: true, ..BakeOptions::default() }).unwrap().model;
        assert_eq!(knob.parts.len(), 1);
        assert!(knob.joints.is_empty());
        // A cylinder of radius 10 and height 10 is 3142 mm³ of it.
        let (r, h) = (0.010f64, 0.010f64);
        let e = extent(&knob.parts[0].mesh.positions);
        assert!((e[2] - h).abs() < 1e-6 && (e[0] - 2.0 * r).abs() < 5e-4, "{e:?}");
    }

    fn write_game(dir: &Path, models: &[CadModel]) {
        std::fs::write(dir.join("game.json"), game_with(models).to_json().unwrap()).unwrap();
    }

    /// A game folder with the material card box, a texture, a script and a graph.
    fn game_folder(root: &Path) -> PathBuf {
        let game = root.join("game");
        std::fs::create_dir_all(game.join("models")).unwrap();
        let bytes = material_card_design(root);
        std::fs::write(game.join("models/box.sc"), bytes).unwrap();
        for (f, data) in [("textures/brick.png", &b"\x89PNG"[..]), ("scripts/paddle.ts", b"export function update() {}"), ("graphs/spin.json", b"{}")]
        {
            std::fs::create_dir_all(game.join(f).parent().unwrap()).unwrap();
            std::fs::write(game.join(f), data).unwrap();
        }
        write_game(
            &game,
            &[
                CadModel { design: "models/box.sc".into(), ..CadModel::default() },
                CadModel { design: "models/box.sc".into(), tolerance_mm: 1.0, ..CadModel::default() },
            ],
        );
        game
    }

    #[test]
    fn builds_a_web_folder_and_caches_bakes() {
        // Links engine-app, whose load-time install then has run; calling it again is a no-op.
        solidcraft_engine_app::install();
        let root = tempfile::tempdir().unwrap();
        let game = game_folder(root.path());
        let player = root.path().join("player-web");
        std::fs::create_dir_all(&player).unwrap();
        for f in ["solidcraft_player.js", "solidcraft_player_bg.wasm"] {
            std::fs::write(player.join(f), f).unwrap();
        }
        let out = root.path().join("out");
        let mut options = BuildOptions::new(Target::Web, &out);
        options.player = Some(player);
        let report = build_game(&game, &options).unwrap();
        assert_eq!(report.models.len(), 2);
        assert!(report.models.iter().all(|m| !m.cached));
        assert_eq!(report.assets, 3);
        for f in ["game.scgame", "player.json", "index.html", "solidcraft_player.js", "solidcraft_player_bg.wasm"] {
            assert!(out.join(f).is_file(), "{f}: {:?}", report.written);
        }
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        let manifest = crate::PlayerManifest::from_json(&std::fs::read_to_string(out.join("player.json")).unwrap()).unwrap();
        assert_eq!((manifest.bundle.as_str(), manifest.target.as_str()), ("game.scgame", "web"));
        let bundle = Bundle::from_bytes(&std::fs::read(out.join("game.scgame")).unwrap()).unwrap();
        assert_eq!(bundle.game.name, "Test");
        assert_eq!(bundle.baked.len(), 2);
        assert!(bundle.files.contains_key("textures/brick.png") && bundle.files.contains_key("scripts/paddle.ts"));
        for object in &bundle.game.scenes[0].objects {
            let Some(solidcraft_game_core::Component::CadModel(m)) = object.component("cad_model") else { panic!() };
            let baked = bundle.baked_for(m).unwrap();
            assert!((baked.parts[0].mass.unwrap() - 0.0008).abs() < 1e-9);
        }
        // Built again: every bake comes from the cache, and the bundle is the same.
        let again = build_game(&game, &options).unwrap();
        assert!(again.models.iter().all(|m| m.cached), "{:?}", again.models);
        assert_eq!(Bundle::from_bytes(&std::fs::read(out.join("game.scgame")).unwrap()).unwrap(), bundle);
        // A changed design is baked again.
        let mut s = crate::open_design(&std::fs::read(game.join("models/box.sc")).unwrap(), None).unwrap();
        run(&mut s, "solid.box", json!({"length": 1, "width": 1, "height": 1, "corner": [100, 0, 0], "body_name": "Extra"}));
        s.execute("file.save_as", &json!({"path": game.join("models/box.sc").to_str().unwrap()})).unwrap();
        let changed = build_game(&game, &options).unwrap();
        assert!(changed.models.iter().all(|m| !m.cached));
        // A rebake ignores the cache.
        options.rebake = true;
        assert!(build_game(&game, &options).unwrap().models.iter().all(|m| !m.cached));
    }

    #[test]
    fn builds_native_and_says_when_the_player_is_missing() {
        // Links engine-app, whose load-time install then has run; calling it again is a no-op.
        solidcraft_engine_app::install();
        let root = tempfile::tempdir().unwrap();
        let game = game_folder(root.path());
        let exe = root.path().join("my-player");
        std::fs::write(&exe, b"\x7fELF").unwrap();
        let out = root.path().join("native");
        let mut options = BuildOptions::new(Target::Native, &out);
        options.player = Some(exe);
        let report = build_game(&game, &options).unwrap();
        assert!(out.join(crate::NATIVE_PLAYER).is_file(), "{:?}", report.written);
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        // No player: the bundle is built all the same, and the report says what is missing.
        let mut options = BuildOptions::new(Target::Native, root.path().join("bare"));
        options.player = Some(root.path().join("no-such-player"));
        let report = build_game(&game, &options).unwrap();
        assert!(report.warnings.iter().any(|w| w.contains("no native player")), "{:?}", report.warnings);
        assert!(root.path().join("bare/game.scgame").is_file());
    }

    #[test]
    fn hostile_game_folders_are_refused() {
        // Links engine-app, whose load-time install then has run; calling it again is a no-op.
        solidcraft_engine_app::install();
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("g");
        std::fs::create_dir_all(dir.join("models")).unwrap();
        let out = root.path().join("out");
        let build = |dir: &Path| build_game(dir, &BuildOptions::new(Target::Bundle, &out));
        // No game.json, or one that is not a game.
        assert!(matches!(build(&dir), Err(BuildError::Io { .. })));
        for text in ["", "{", "[1, 2]", r#"{"format": "solidcraft-game/9"}"#, r#"{"format": "solidcraft-game/1", "start_scene": "Nowhere"}"#] {
            std::fs::write(dir.join("game.json"), text).unwrap();
            assert!(build(&dir).is_err(), "{text}");
        }
        std::fs::write(dir.join("game.json"), [0xff, 0xfe, 0x00]).unwrap();
        assert!(build(&dir).is_err());
        // Design paths that leave the folder or name nothing.
        std::fs::write(root.path().join("outside.sc"), b"x").unwrap();
        for design in ["../outside.sc", "/etc/passwd", "models/../../outside.sc", "models\\x.sc", "", "models/missing.sc", "models", "C:/x.sc"] {
            write_game(&dir, &[CadModel { design: design.into(), ..CadModel::default() }]);
            assert!(build(&dir).is_err(), "{design:?}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.path().join("outside.sc"), dir.join("models/link.sc")).unwrap();
            write_game(&dir, &[CadModel { design: "models/link.sc".into(), ..CadModel::default() }]);
            assert!(matches!(build(&dir), Err(BuildError::Refused(_))));
        }
        // A design that is not one, a part it lacks, a tolerance out of range.
        std::fs::write(dir.join("models/junk.sc"), b"PK\x03\x04junk").unwrap();
        write_game(&dir, &[CadModel { design: "models/junk.sc".into(), ..CadModel::default() }]);
        assert!(matches!(build(&dir), Err(BuildError::Design(_))));
        std::fs::write(dir.join("models/box.sc"), material_card_design(root.path())).unwrap();
        write_game(&dir, &[CadModel { design: "models/box.sc".into(), part: "Nope".into(), ..CadModel::default() }]);
        assert!(matches!(build(&dir), Err(BuildError::Design(_))));
        write_game(&dir, &[CadModel { design: "models/box.sc".into(), tolerance_mm: f64::MAX, ..CadModel::default() }]);
        assert!(build(&dir).is_err());
        // Asset links are left out, not followed.
        #[cfg(unix)]
        {
            std::fs::create_dir_all(dir.join("textures")).unwrap();
            std::os::unix::fs::symlink("/etc/hostname", dir.join("textures/host.png")).unwrap();
            write_game(&dir, &[CadModel { design: "models/box.sc".into(), ..CadModel::default() }]);
            let report = build(&dir).unwrap();
            assert_eq!(report.assets, 0);
            assert!(report.warnings.iter().any(|w| w.contains("link")), "{:?}", report.warnings);
        }
    }

    #[test]
    fn the_commands_bake_and_build_with_checked_parameters() {
        // Links engine-app, whose load-time install then has run; calling it again is a no-op.
        solidcraft_engine_app::install();
        let dir = tempfile::tempdir().unwrap();
        let bytes = material_card_design(dir.path());
        let mut s = crate::open_design(&bytes, None).unwrap();
        let r = run(&mut s, "game.bake", json!({"tolerance_mm": 0.5, "include_model": true}));
        assert_eq!(r["parts"][0]["triangles"], 12);
        assert!((r["parts"][0]["mass_kg"].as_f64().unwrap() - 0.0008).abs() < 1e-9);
        assert_eq!(r["model"]["parts"][0]["mesh"]["indices"].as_array().unwrap().len(), 36);
        assert!(run(&mut s, "game.bake", json!({}))["model"].is_null());
        for bad in [json!({"tolerance_mm": -1}), json!({"tolerance_mm": "fine"}), json!({"hulls": "lots"}), json!({"part": "Turret"})] {
            assert!(s.execute("game.bake", &bad).is_err(), "{bad}");
        }
        let game = game_folder(dir.path());
        let out = dir.path().join("cmd-out");
        let r = run(&mut s, "game.build", json!({"folder": game.to_str().unwrap(), "out": out.to_str().unwrap()}));
        assert_eq!(r["models"].as_array().unwrap().len(), 2);
        assert_eq!(r["target"], "bundle");
        assert!(out.join("game.scgame").is_file());
        for bad in
            [json!({"folder": "", "out": "x"}), json!({"folder": game.to_str().unwrap()}), json!({"folder": "a", "out": "b", "target": "console"})]
        {
            assert!(s.execute("game.build", &bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn exports_a_game_folder_as_native_and_web_packages() {
        // Links engine-app, whose load-time install then has run; calling it again is a no-op.
        solidcraft_engine_app::install();
        let root = tempfile::tempdir().unwrap();
        let game = game_folder(root.path());
        let exe = root.path().join("player-linux");
        std::fs::write(&exe, b"pretend player").unwrap();
        let out = root.path().join("native");
        let mut options = ExportOptions::new(Target::Native, &out);
        options.player = Some(exe.clone());
        options.package.os = crate::package::Os::Linux;
        options.package.arch = "x86_64".into();
        options.package.embed = true;
        let r = export_game(&game, &options).unwrap();
        assert_eq!(r.models.len(), 2);
        assert_eq!(r.package.zip.as_deref(), Some(out.join("test-0.1.0-linux-x86_64.zip").to_str().unwrap()));
        assert!(out.join("play.sh").is_file() && out.join("solidcraft-player").is_file() && out.join("test-0.1.0-linux-x86_64.run").is_file());
        let bundle = Bundle::from_bytes(&std::fs::read(out.join("game.scgame")).unwrap()).unwrap();
        assert_eq!(bundle.baked.len(), 2);
        // The game folder's own icon wins over the drawn one.
        let icon = crate::package::icon::default_icon("a different icon").unwrap();
        std::fs::write(game.join("icon.png"), &icon).unwrap();
        // A built .scgame exports too, without baking.
        let from_bundle = root.path().join("from-bundle");
        let mut again = options.clone();
        again.out = from_bundle.clone();
        let r = export_game(&out.join("game.scgame"), &again).unwrap();
        assert!(r.models.is_empty());
        assert_eq!(std::fs::read(from_bundle.join("game.scgame")).unwrap(), std::fs::read(out.join("game.scgame")).unwrap());
        let r = export_game(&game, &options).unwrap();
        assert!(r.models.iter().all(|m| m.cached));
        assert_eq!(std::fs::read(out.join("icon.png")).unwrap(), icon);
        // A player that already carries a game is refused, and so is no player at all.
        options.player = Some(out.join("test-0.1.0-linux-x86_64.run"));
        assert!(export_game(&game, &options).is_err());
        options.player = None;
        options.package.os = crate::package::Os::Windows;
        let e = export_game(&game, &options).unwrap_err().to_string();
        assert!(e.contains("no player for windows-x86_64"), "{e}");

        let web_player = root.path().join("player-web");
        std::fs::create_dir_all(&web_player).unwrap();
        for f in ["solidcraft_player.js", "solidcraft_player_bg.wasm", "env.js"] {
            std::fs::write(web_player.join(f), f).unwrap();
        }
        let web = root.path().join("web");
        let mut options = ExportOptions::new(Target::Web, &web);
        options.player = Some(web_player);
        let r = export_game(&game, &options).unwrap();
        assert_eq!(r.package.launcher, "index.html");
        assert!(web.join("test-0.1.0-web.zip").is_file() && web.join("env.js").is_file() && web.join("index.html").is_file());
    }

    #[test]
    fn the_export_command_checks_its_parameters() {
        solidcraft_engine_app::install();
        let dir = tempfile::tempdir().unwrap();
        let game = game_folder(dir.path());
        let exe = dir.path().join("player");
        std::fs::write(&exe, b"pretend player").unwrap();
        let mut s = Session::new_design("Untitled");
        let out = dir.path().join("cmd-export");
        let r = run(
            &mut s,
            "game.export",
            json!({"source": game.to_str().unwrap(), "out": out.to_str().unwrap(), "player": exe.to_str().unwrap(), "os": "linux", "arch": "x86_64"}),
        );
        assert_eq!(r["target"], "native");
        assert_eq!(r["os"], "linux");
        assert_eq!(r["launcher"], "play.sh");
        assert!(out.join("test-0.1.0-linux-x86_64.zip").is_file());
        let g = game.to_str().unwrap();
        for bad in [
            json!({"source": g, "out": "x", "target": "bundle"}),
            json!({"source": g, "out": "x", "os": "amiga"}),
            json!({"source": g, "out": "x", "arch": "../../x"}),
            json!({"source": g, "out": "x", "icon": "/no/such/icon.png"}),
            json!({"source": "", "out": "x"}),
            json!({"source": g, "out": "x", "zip": "yes"}),
            json!({"source": g, "out": "x", "surprise": 1}),
        ] {
            assert!(s.execute("game.export", &bad).is_err(), "{bad}");
        }
    }
}
