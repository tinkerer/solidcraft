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
            appearance: None,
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

#[cfg(feature = "bake")]
mod baking {
    use std::path::{Path, PathBuf};

    use serde_json::{Value, json};
    use solidcraft_engine::Session;
    use solidcraft_game_core::CadModel;

    use super::game_with;
    use crate::{BakeOptions, BuildError, BuildOptions, Bundle, HullMode, Target, bake_design_bytes, build_game};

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

    /// A PNG of `w` × `h` pixels of one colour (`channels` 1: grey, 3: RGB, 4: RGBA).
    fn png(w: u32, h: u32, pixel: &[u8]) -> Vec<u8> {
        use image::ImageEncoder;
        let color = match pixel.len() {
            1 => image::ExtendedColorType::L8,
            3 => image::ExtendedColorType::Rgb8,
            _ => image::ExtendedColorType::Rgba8,
        };
        let data: Vec<u8> = (0..w * h).flat_map(|_| pixel.iter().copied()).collect();
        let mut out = Vec::new();
        image::codecs::png::PngEncoder::new(&mut out).write_image(&data, w, h, color).unwrap();
        out
    }

    /// A 100 × 40 × 10 mm board with the `Steel - Satin PBR` appearance, and in render setup
    /// `Game` a colour, normal and roughness map laid 20 mm by 40 mm a repeat.
    fn textured_board(dir: &Path) -> Vec<u8> {
        let mut s = Session::new_design("Board");
        run(&mut s, "solid.box", json!({"length": 100, "width": 40, "height": 10, "body_name": "Board"}));
        run(&mut s, "material.assign", json!({"bodies": ["Board"], "material": "Steel"}));
        run(&mut s, "appearance.assign", json!({"bodies": ["Board"], "appearance": "Steel - Satin PBR"}));
        let maps = [
            ("base_color_srgb", png(4, 4, &[200, 100, 50, 255])),
            ("normal_opengl", png(4, 4, &[128, 128, 255])),
            ("roughness_linear", png(4, 4, &[64])),
        ];
        let mut input = json!({"name": "Game", "set": {"width": 64, "height": 64, "job": {"method": "gpu_path", "options": {}}},
            "body_index": 0, "body_name": "Board", "frame": {"origin": [0, 0, 0], "u": [20, 0, 0], "v": [0, 40, 0]}, "maps": {},
            "provenance": {"author": "Original test", "source": "synthetic", "license": "CC0-1.0"}});
        for (role, bytes) in maps {
            let path = dir.join(format!("{role}.png"));
            std::fs::write(&path, &bytes).unwrap();
            input["maps"][role] =
                json!({"path": path.to_str().unwrap(), "expected_sha256": solidcraft_engine::doc::render_resources::HdrId::of(&bytes)});
        }
        run(&mut s, "render.surface.import", input);
        save(&mut s, dir, "board.sc")
    }

    #[test]
    fn a_design_look_and_its_maps_bake_to_a_game_material() {
        // Links engine-app, whose load-time install then has run; calling it again is a no-op.
        solidcraft_engine_app::install();
        let dir = tempfile::tempdir().unwrap();
        let bytes = textured_board(dir.path());
        let baked = bake_design_bytes("models/board.sc", &bytes, None, &BakeOptions::default()).unwrap();
        let part = &baked.model.parts[0];
        assert_eq!(part.cad_material.as_deref(), Some("Steel"), "the physical side keeps the engineering material");
        let a = part.appearance.as_ref().expect("the board's look is baked");
        assert_eq!(a.name, "Steel - Satin PBR");
        assert_eq!(a.color, [158, 164, 172]);
        assert_eq!((a.metallic, a.roughness, a.dielectric_ior, a.opacity), (Some(1.0), Some(0.4), Some(1.5), 1.0));
        assert_eq!(a.source, "Game");
        let roles: Vec<&str> = a.maps.iter().map(|m| m.role.as_str()).collect();
        assert_eq!(roles, ["base_color", "normal_open_gl", "roughness"]);
        // 20 mm and 40 mm a repeat, in metres, in the part's frame.
        let m = a.mapping.unwrap();
        assert_eq!((m.u, m.v, m.flip_v), ([0.02, 0.0, 0.0], [0.0, 0.04, 0.0], false));
        for map in &a.maps {
            assert!(baked.files.contains_key(&map.path), "{} in {:?}", map.path, baked.files.keys());
            assert!(map.path.starts_with("materials/textures/"));
        }
        // The game material: each map replaces its constant, as the design's renderer does.
        let text = std::str::from_utf8(&baked.files[&format!("materials/{}.json", a.material)]).unwrap();
        let mat = solidcraft_game_material::GameMaterial::from_json(text).unwrap();
        assert_eq!(mat.id, a.material);
        assert_eq!(mat.cad_material.as_deref(), Some("Steel"));
        assert_eq!(mat.physical(), solidcraft_game_material::PhysicalMaterial::from_cad(Some("Steel"), None));
        let sf = &mat.surface;
        assert_eq!(sf.base_color.0, [1.0, 1.0, 1.0, 1.0]);
        assert_eq!((sf.metallic, sf.roughness), (1.0, 1.0), "metallic stays the look's 1, roughness comes from its map");
        assert_eq!(sf.base_color_map.as_deref(), Some("base_color"));
        assert_eq!(sf.normal_map.as_deref(), Some("normal"));
        assert_eq!(sf.metallic_roughness_map.as_deref(), Some("metallic_roughness"));
        assert_eq!(sf.alpha_mode, solidcraft_game_material::AlphaMode::Opaque);
        assert_eq!(mat.textures.len(), 3);
        assert_eq!(mat.textures["base_color"].color_space, solidcraft_game_material::ColorSpace::Srgb);
        assert_eq!(mat.textures["normal"].color_space, solidcraft_game_material::ColorSpace::Linear);
        match &mat.uv.as_ref().unwrap().projection {
            solidcraft_game_material::UvProjection::Planar { u_axis, v_axis, .. } => {
                assert_eq!((*u_axis, *v_axis), ([0.02, 0.0, 0.0], [0.0, 0.04, 0.0]))
            }
            other => panic!("{other:?}"),
        }
        // Roughness in green, metallic (no map: white, the constant stands) in blue.
        let solidcraft_game_material::TextureSource::File { path } = &mat.textures["metallic_roughness"].source else { panic!() };
        let mr = image::load_from_memory(&baked.files[path]).unwrap().to_rgba8();
        assert_eq!(mr.get_pixel(1, 1).0, [255, 64, 255, 255]);
        let base = image::load_from_memory(&baked.files[&a.maps[0].path]).unwrap().to_rgba8();
        assert_eq!(base.get_pixel(0, 0).0, [200, 100, 50, 255]);
        // The same look bakes to the same material: identical looks share one.
        let again = bake_design_bytes("models/other.sc", &bytes, None, &BakeOptions::default()).unwrap();
        assert_eq!(again.model.parts[0].appearance.as_ref().unwrap().material, a.material);

        // A plain colour with some transparency: blended, no maps.
        let mut s = Session::new_design("Pane");
        run(&mut s, "solid.box", json!({"length": 10, "width": 10, "height": 1, "body_name": "Pane"}));
        run(&mut s, "appearance.assign", json!({"bodies": ["Pane"], "color": "#336699", "opacity": 0.5}));
        let pane = bake_design_bytes("p", &save(&mut s, dir.path(), "pane.sc"), None, &BakeOptions::default()).unwrap();
        let a = pane.model.parts[0].appearance.as_ref().unwrap();
        assert_eq!((a.color, a.opacity, a.metallic, a.maps.len()), ([0x33, 0x66, 0x99], 0.5, None, 0));
        let mat =
            solidcraft_game_material::GameMaterial::from_json(std::str::from_utf8(&pane.files[&format!("materials/{}.json", a.material)]).unwrap())
                .unwrap();
        assert_eq!(mat.surface.alpha_mode, solidcraft_game_material::AlphaMode::Blend);
        assert!((mat.surface.base_color.0[3] - 0.5).abs() < 1e-6 && mat.uv.is_none() && mat.textures.is_empty());
    }

    #[test]
    fn a_design_without_a_look_of_its_own_bakes_as_before() {
        // Links engine-app, whose load-time install then has run; calling it again is a no-op.
        solidcraft_engine_app::install();
        let dir = tempfile::tempdir().unwrap();
        // The material card's box has only its material's look, if any: no appearance.
        let bytes = material_card_design(dir.path());
        let baked = bake_design_bytes("b", &bytes, None, &BakeOptions::default()).unwrap();
        assert!(baked.model.parts[0].appearance.is_none());
        assert!(baked.files.is_empty());
        let mut s = Session::new_design("Plain");
        run(&mut s, "solid.box", json!({"length": 10, "width": 10, "height": 10, "body_name": "Plain"}));
        run(&mut s, "material.assign", json!({"bodies": ["Plain"], "material": "Steel"}));
        let baked = bake_design_bytes("p", &save(&mut s, dir.path(), "plain.sc"), None, &BakeOptions::default()).unwrap();
        assert!(baked.model.parts[0].appearance.is_none(), "a material's look alone stays with the CAD material lookup");
        assert_eq!(baked.model.parts[0].cad_material.as_deref(), Some("Steel"));
    }

    #[test]
    fn hostile_and_oversized_maps_are_left_out_without_panics() {
        use crate::appearance::{BodyLook, MAX_MAP_BYTES, decode_map, make_material};
        use solidcraft_engine::io::{SurfaceMap, SurfacePlan};
        assert!(decode_map(&png(4, 4, &[1, 2, 3])).is_ok());
        assert!(decode_map(&png(1025, 1, &[7])).is_err(), "wider than a design may hold");
        assert!(decode_map(&png(1, 2048, &[7])).is_err());
        assert!(decode_map(b"").is_err());
        assert!(decode_map(b"\x89PNG\r\n\x1a\nnonsense").is_err());
        assert!(decode_map(b"GIF89a\x01\x00\x01\x00").is_err());
        assert!(decode_map(&vec![0u8; MAX_MAP_BYTES + 1]).is_err());
        // A PNG whose header claims 100000 × 1 pixels.
        let mut big = png(1, 1, &[7]);
        big[16..20].copy_from_slice(&100_000u32.to_be_bytes());
        assert!(decode_map(&big).is_err());
        let map = |bytes: Vec<u8>, sha: &str| Some(SurfaceMap { sha256: sha.into(), bytes: bytes.into() });
        let plan = SurfacePlan {
            setup: "Game".into(),
            definition: "B".into(),
            component: 0,
            path: vec![],
            world: "B".into(),
            origin: [0.0; 3],
            u: [1.0, 0.0, 0.0],
            v: [0.0, 1.0, 0.0],
            flip_v: true,
            normal_strength: f64::NAN,
            base_color: map(big, "../../etc/passwd"),
            normal: map(png(2048, 2, &[1, 2, 3]), "ab"),
            roughness: map(png(2, 2, &[9]), "/../cd"),
            metallic: map(b"junk".to_vec(), "ef"),
        };
        let mapping = solidcraft_game_core::BakedPlanarMapping { origin: [0.0; 3], u: [0.001, 0.0, 0.0], v: [0.0, 0.001, 0.0], flip_v: true };
        let look = BodyLook {
            look: solidcraft_engine::doc::appearance::Look::custom([1, 2, 3], f64::NAN),
            surface: Some((plan, mapping)),
            face_looks: false,
        };
        let (mut images, mut warnings) = (Vec::new(), Vec::new());
        let made = make_material(&look, Some("Steel"), &mut images, &mut warnings, "B").unwrap();
        assert_eq!(made.appearance.maps.len(), 1, "only the roughness map is readable: {warnings:?}");
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        // Names come from hex digits only: every file stays in the bundle's materials folder.
        for name in made.files.keys() {
            assert!(crate::bundle::check_entry_name(name).is_ok() && name.starts_with("materials/"), "{name}");
            assert!(!name.contains(".."), "{name}");
        }
        assert_eq!(made.appearance.normal_strength, 1.0);
        assert!(made.appearance.validate().is_ok());
        // No more than 32 distinct design images in one bake.
        let mut full: Vec<String> = (0..crate::appearance::MAX_MAPS_PER_BAKE).map(|i| format!("{i:016x}")).collect();
        let mut warnings = Vec::new();
        let capped = make_material(&look, None, &mut full, &mut warnings, "B").unwrap();
        assert!(capped.appearance.maps.is_empty() && capped.appearance.mapping.is_none(), "{warnings:?}");
    }

    #[test]
    fn a_built_game_carries_the_look_and_the_authors_files_win() {
        // Links engine-app, whose load-time install then has run; calling it again is a no-op.
        solidcraft_engine_app::install();
        let root = tempfile::tempdir().unwrap();
        let game = root.path().join("game");
        std::fs::create_dir_all(game.join("models")).unwrap();
        std::fs::write(game.join("models/board.sc"), textured_board(root.path())).unwrap();
        write_game(&game, &[CadModel { design: "models/board.sc".into(), ..CadModel::default() }]);
        let out = root.path().join("out");
        let options = BuildOptions::new(Target::Bundle, &out);
        let read = || Bundle::from_bytes(&std::fs::read(out.join("game.scgame")).unwrap()).unwrap();
        build_game(&game, &options).unwrap();
        let bundle = read();
        let a = bundle.baked.values().next().unwrap().parts[0].appearance.clone().unwrap();
        let json = format!("materials/{}.json", a.material);
        assert!(bundle.files.contains_key(&json), "{:?}", bundle.files.keys());
        assert!(a.maps.iter().all(|m| bundle.files.contains_key(&m.path)));
        assert_eq!(bundle.files.keys().filter(|k| k.starts_with("materials/textures/")).count(), 4, "three maps and the packed roughness");
        // From the cache, the same files.
        let again = build_game(&game, &options).unwrap();
        assert!(again.models.iter().all(|m| m.cached));
        assert_eq!(read(), bundle);
        // A game file of the same name is the author's, and wins.
        std::fs::create_dir_all(game.join("materials")).unwrap();
        let mine = r#"{"id": "mine", "name": "Mine"}"#;
        std::fs::write(game.join(&json), mine).unwrap();
        let report = build_game(&game, &options).unwrap();
        assert!(report.warnings.iter().any(|w| w.contains(&json)), "{:?}", report.warnings);
        assert_eq!(read().files[&json], mine.as_bytes());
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
}
