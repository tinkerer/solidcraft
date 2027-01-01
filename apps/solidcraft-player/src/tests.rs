#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::Write;

use game_core::{
    Behaviour, BehaviourSource, CadModel, Camera, Component, Game, GameObject, InputState, ObjectId, Projection, Scene, ScriptLanguage, Transform,
};
use serde_json::json;

use crate::PlayerError;
use crate::bundle::{Bundle, WebManifest, stem};
use crate::demo::{CUBE_DESIGN, cube_mesh, cube_model, demo_bundle, demo_game};
use crate::frame::{FrameScene, look_rotation, mat4_apply, parse_hex, world_transforms};
use crate::headless::{Hold, Options, run};
use crate::input::{HeldKeys, PadSnapshot, PadTracker, key_binding, mouse_binding};
use crate::player::{Player, default_providers};
use crate::renderer::{frame_bytes, instance_bytes, pick_format};
use crate::systems::{BEHAVIOUR_ERROR, RustBehaviourRegistry, SystemProvider, unhandled_behaviours};

fn object<'a>(p: &'a Player, name: &str) -> &'a GameObject {
    match p.world.scene.find(name) {
        Some(o) => o,
        None => panic!("no object {name}"),
    }
}

fn angle_about_z(q: [f64; 4]) -> f64 {
    // The rotation's yaw, for spins about +Z composed onto a fixed tilt.
    let fwd = Transform { rotation: q, ..Transform::IDENTITY }.apply([1.0, 0.0, 0.0]);
    cad_geom::det::atan2(fwd[1], fwd[0])
}

#[test]
fn demo_plays_headless() {
    let report = run(demo_bundle().unwrap(), None, 120, &[]).unwrap();
    assert_eq!(report.frames, 120);
    assert_eq!(report.steps, 120);
    assert!((report.time - 2.0).abs() < 1e-9, "{}", report.time);
    assert_eq!(report.draws, 3, "floor, cube and moon");
    assert!(report.missing_models.is_empty());
    assert!(report.unhandled_behaviours.is_empty(), "{:?}", report.unhandled_behaviours);
    assert_eq!(report.systems, vec!["rust-behaviours".to_owned()]);
    let cube = report.final_objects.iter().find(|o| o.name == "Cube").unwrap();
    let start = demo_game().scenes[0].find("Cube").unwrap().transform.rotation;
    assert_ne!(cube.rotation, start, "the cube spins");
    assert!(report.events.is_empty(), "{:?}", report.events);
}

#[test]
fn demo_spins_at_its_speed() {
    let mut p = Player::new(demo_bundle().unwrap(), None, &default_providers()).unwrap();
    let before = p.world.scene.find("Cube").unwrap().transform;
    for _ in 0..30 {
        p.step_once().unwrap();
    }
    let after = object(&p, "Cube").transform;
    // spin composes about the object's own +Z: local rotation after = before * Rz(1.2 * 0.5).
    let expected = before.mul(&Transform::from_axis_angle([0.0, 0.0, 1.0], 1.2 * 0.5));
    for k in 0..4 {
        assert!((after.rotation[k] - expected.rotation[k]).abs() < 1e-9, "{after:?} vs {expected:?}");
    }
}

#[test]
fn holding_boost_spins_faster_and_throws_one_spark() {
    let plain = run(demo_bundle().unwrap(), None, 10, &[]).unwrap();
    let held = run(demo_bundle().unwrap(), None, 10, &[Hold::parse("key:Space").unwrap()]).unwrap();
    let yaw = |r: &crate::headless::Report| angle_about_z(r.final_objects.iter().find(|o| o.name == "Cube").unwrap().rotation);
    let start = angle_about_z(demo_game().scenes[0].find("Cube").unwrap().transform.rotation);
    let d_plain = (yaw(&plain) - start).abs();
    let d_held = (yaw(&held) - start).abs();
    assert!(d_held > 3.0 * d_plain, "plain {d_plain}, held {d_held}");
    // Pressed once (edges last one step), so one spark, which is gone after half a second.
    assert_eq!(held.events.get("spawned"), Some(&1));
    assert_eq!(held.objects, 6);
    let later = run(demo_bundle().unwrap(), None, 40, &[Hold::parse("key:Space@0..40").unwrap()]).unwrap();
    assert_eq!(later.events.get("spawned"), Some(&1));
    assert_eq!(later.events.get("despawned"), Some(&1));
    assert_eq!(later.objects, 5);
    // Pressing twice throws two.
    let twice = run(demo_bundle().unwrap(), None, 20, &[Hold::parse("mouse:left@0..2").unwrap(), Hold::parse("mouse:left@5..6").unwrap()]).unwrap();
    assert_eq!(twice.events.get("spawned"), Some(&2));
}

#[test]
fn move_follows_the_input_map_and_stays_in_its_limit() {
    let r = run(demo_bundle().unwrap(), None, 60, &[Hold::parse("key:D").unwrap()]).unwrap();
    let x = r.final_objects.iter().find(|o| o.name == "Cube").unwrap().translation[0];
    assert!((x - 1.5).abs() < 1e-9, "1.5 m/s for a second: {x}");
    let r = run(demo_bundle().unwrap(), None, 240, &[Hold::parse("key:Left").unwrap(), Hold::parse("key:W@0..30").unwrap()]).unwrap();
    let t = r.final_objects.iter().find(|o| o.name == "Cube").unwrap().translation;
    assert!((t[0] + 2.0).abs() < 1e-9, "clamped to the 2 m limit: {t:?}");
    assert!((t[1] - 0.75).abs() < 1e-9, "half a second up: {t:?}");
}

#[test]
fn advance_takes_fixed_steps_and_pauses() {
    let mut p = Player::new(demo_bundle().unwrap(), None, &default_providers()).unwrap();
    assert_eq!(p.advance(0.0).unwrap(), 0);
    assert_eq!(p.advance(1.0 / 120.0).unwrap(), 0);
    assert_eq!(p.advance(1.0 / 120.0 + 1e-9).unwrap(), 1);
    // A stalled tab: at most 8 steps, and the rest is dropped.
    assert_eq!(p.advance(10.0).unwrap(), 8);
    assert_eq!(p.advance(0.0).unwrap(), 0);
    assert_eq!(p.advance(f64::NAN).unwrap(), 0);
    p.paused = true;
    assert_eq!(p.advance(1.0).unwrap(), 0);
    p.step_once().unwrap();
    assert_eq!(p.world.frame, 10);
    p.paused = false;
    p.set_time_scale(0.5);
    assert_eq!(p.advance(1.0 / 60.0).unwrap(), 0);
    assert_eq!(p.advance(1.0 / 60.0).unwrap(), 1);
    p.set_time_scale(f64::INFINITY);
    assert!((p.time_scale() - 0.5).abs() < 1e-12);
    assert!(p.alpha() >= 0.0 && p.alpha() <= 1.0);
}

#[test]
fn a_press_between_frames_is_seen_by_one_step() {
    let mut p = Player::new(demo_bundle().unwrap(), None, &default_providers()).unwrap();
    p.world.input.press("key:Space");
    // No step this frame: the press waits for the next one.
    assert_eq!(p.advance(0.001).unwrap(), 0);
    assert_eq!(p.advance(1.0 / 20.0).unwrap(), 3);
    assert_eq!(p.event_counts.get("spawned"), Some(&1));
}

#[test]
fn unhandled_behaviours_are_reported_not_fatal() {
    let mut game = demo_game();
    let beh = |source| Component::Behaviour(Behaviour { source, properties: Default::default(), enabled: true });
    let o = GameObject::new(ObjectId(50), "Brain")
        .with(beh(BehaviourSource::Graph { graph: "graphs/brain.json".into() }))
        .with(beh(BehaviourSource::Script { language: ScriptLanguage::TypeScript, entry: "scripts/brain.ts".into() }))
        .with(beh(BehaviourSource::Script { language: ScriptLanguage::Rust, entry: "no_such".into() }));
    game.scenes[0].add(o).unwrap();
    let bundle = Bundle::new(game, vec![cube_model()], "test").unwrap();
    // Graphs and TypeScript have providers now; only the unknown Rust entry is nobody's.
    let un = unhandled_behaviours(&bundle, &default_providers());
    assert_eq!(un, vec!["Brain: Rust behaviour no_such".to_owned()]);
    let r = run(bundle, None, 5, &[]).unwrap();
    assert_eq!(r.unhandled_behaviours.len(), 1);
    // The unknown Rust entry is switched off once, with a message.
    assert_eq!(r.events.get(&format!("message:{BEHAVIOUR_ERROR}")), Some(&1));
    // The graph and the module the bundle lacks are errors the game survives, shown in the log.
    assert!(r.errors.iter().any(|e| e.contains("brain")), "{:?}", r.errors);
    assert_eq!(r.steps, 5);
}

#[test]
fn typescript_behaviours_run_from_the_bundle() {
    let mut game = demo_game();
    let mover = Component::Behaviour(Behaviour {
        source: BehaviourSource::Script { language: ScriptLanguage::TypeScript, entry: "scripts/mover.ts".into() },
        properties: Default::default(),
        enabled: true,
    });
    game.scenes[0].add(GameObject::new(ObjectId(60), "Mover").with(mover)).unwrap();
    let script = b"export function onStep(self: Self, dt: number) {\n  const p = self.position;\n  self.position = [p[0] + dt, p[1], p[2] + input.action(\"aim_x\")];\n}\n";
    let mut files = demo_files("");
    files[0].1 = game.to_json().unwrap().into_bytes();
    files.push(("scripts/mover.ts".into(), script.to_vec()));
    let bundle = Bundle::from_files(files, "test").unwrap();
    let mut player = Player::new(bundle, None, &default_providers()).unwrap();
    assert!(player.unhandled.is_empty(), "{:?}", player.unhandled);
    player.world.input.set_axis("pointer:x", 0.0);
    for _ in 0..30 {
        player.step_once().unwrap();
    }
    let x = object(&player, "Mover").transform.translation[0];
    assert!((x - 0.5).abs() < 1e-6, "moved {x} m in 30 steps of 1/60 s");
    // The built-in Rust behaviours still run, and the script system does not call them missing.
    assert!(!player.event_counts.keys().any(|k| k.contains("script.error")), "{:?}", player.event_counts);
}

#[test]
fn the_pointer_is_an_axis_too() {
    let mut input = InputState::default();
    crate::input::set_pointer(&mut input, 0.25, 7.0);
    assert_eq!(input.pointer, [0.25, 1.0]);
    let map = game_core::InputMap {
        actions: vec![game_core::InputAction { name: "aim_x".into(), positive: vec![game_core::InputBinding("pointer:x".into())], negative: vec![] }],
    };
    assert!((input.action(&map, "aim_x") - 0.25).abs() < 1e-12);
    crate::input::set_pointer(&mut input, f64::NAN, 0.0);
    assert_eq!(input.pointer, [0.5, 0.0]);
}

#[test]
fn hostile_behaviour_properties_switch_the_behaviour_off() {
    let mut game = demo_game();
    let bad = |entry: &str, props: serde_json::Value| {
        Component::Behaviour(Behaviour {
            source: BehaviourSource::Script { language: ScriptLanguage::Rust, entry: entry.into() },
            properties: props.as_object().cloned().unwrap_or_default(),
            enabled: true,
        })
    };
    let o = GameObject::new(ObjectId(60), "Bad")
        .with(bad("spin", json!({ "speed": "fast" })))
        .with(bad("spin", json!({ "axis": [1, 2] })))
        .with(bad("move", json!({ "x_action": 7 })))
        .with(bad("emit", json!({})))
        .with(bad("lifetime", json!({ "seconds": null })))
        .with(bad("spin", json!({ "axis": [0, 0, 0], "speed": 1e308 })));
    game.scenes[0].add(o).unwrap();
    let r = run(Bundle::new(game, vec![cube_model()], "test").unwrap(), None, 90, &[]).unwrap();
    assert_eq!(r.events.get(&format!("message:{BEHAVIOUR_ERROR}")), Some(&4), "{:?}", r.events);
    // The lifetime (default 1 s) took its object away; the game went on.
    assert_eq!(r.events.get("despawned"), Some(&1));
    assert!(r.final_objects.iter().all(|o| o.name != "Bad"));
    for o in &r.final_objects {
        assert!(o.translation.iter().chain(o.rotation.iter()).all(|v| v.is_finite()), "{o:?}");
    }
}

#[test]
fn registry_names_its_builtins_and_can_be_empty() {
    let r = RustBehaviourRegistry::default();
    assert_eq!(r.names().collect::<Vec<_>>(), vec!["emit", "foundry_camera", "foundry_front", "lifetime", "move", "spin"]);
    let empty = RustBehaviourRegistry::empty();
    assert!(!empty.handles(&BehaviourSource::Script { language: ScriptLanguage::Rust, entry: "spin".into() }));
    let providers: Vec<Box<dyn SystemProvider>> = vec![Box::new(empty)];
    let p = Player::new(demo_bundle().unwrap(), None, &providers).unwrap();
    assert_eq!(p.unhandled.len(), 5, "one line per object and behaviour: {:?}", p.unhandled);
}

#[test]
fn key_and_button_names() {
    assert_eq!(key_binding("KeyW").as_deref(), Some("key:W"));
    assert_eq!(key_binding("Digit7").as_deref(), Some("key:7"));
    assert_eq!(key_binding("ArrowUp").as_deref(), Some("key:Up"));
    assert_eq!(key_binding("Space").as_deref(), Some("key:Space"));
    assert_eq!(key_binding("ShiftLeft").as_deref(), Some("key:LeftShift"));
    assert_eq!(key_binding("ControlRight").as_deref(), Some("key:RightControl"));
    assert_eq!(key_binding("SuperLeft").as_deref(), Some("key:LeftMeta"));
    assert_eq!(key_binding("F1").as_deref(), Some("key:F1"));
    assert_eq!(key_binding("Numpad5").as_deref(), Some("key:Numpad5"));
    assert_eq!(key_binding(""), None);
    assert_eq!(key_binding(&"K".repeat(100)), None);
    assert_eq!(key_binding("Kéy"), None);
    assert_eq!(mouse_binding(0), Some("mouse:left"));
    assert_eq!(mouse_binding(2), Some("mouse:right"));
    assert_eq!(mouse_binding(9), None);
}

#[test]
fn gamepad_edges_deadzone_and_y_up() {
    let mut input = InputState::default();
    let mut pads = PadTracker::default();
    let mut pad = PadSnapshot { buttons: vec![0.0; 17], axes: vec![0.1, -0.8, f64::NAN, 2.0] };
    pad.buttons[0] = 1.0;
    pads.apply(Some(&pad), &mut input);
    assert!(input.is_held("pad:south"));
    let map = demo_game().input;
    assert!(input.action_pressed(&map, "boost"));
    assert_eq!(input.action(&map, "move_x"), 0.0, "inside the deadzone");
    assert!((input.action(&map, "move_y") - 0.8).abs() < 1e-12, "stick up is +Y");
    input.begin_frame();
    pads.apply(Some(&pad), &mut input);
    assert!(!input.action_pressed(&map, "boost"), "held, not pressed again");
    pads.apply(None, &mut input);
    assert!(!input.is_held("pad:south"), "a pad unplugged releases its buttons");
}

#[test]
fn focus_loss_releases_held_keys() {
    let mut input = InputState::default();
    let mut held = HeldKeys::default();
    held.press(&mut input, "key:W");
    held.press(&mut input, "mouse:left");
    held.release_all(&mut input);
    assert!(!input.is_held("key:W") && !input.is_held("mouse:left"));
}

fn demo_files(prefix: &str) -> Vec<(String, Vec<u8>)> {
    let game = demo_game().to_json().unwrap();
    let model = serde_json::to_vec(&cube_model()).unwrap();
    vec![
        (format!("{prefix}game.json"), game.into_bytes()),
        (format!("{prefix}baked/cube.json"), model),
        (format!("{prefix}scripts/readme.ts"), b"export {}".to_vec()),
        (format!("{prefix}models/cube.sc"), b"not read".to_vec()),
    ]
}

#[test]
fn bundle_from_files_finds_its_root() {
    for prefix in ["", "my-game/"] {
        let b = Bundle::from_files(demo_files(prefix), "test").unwrap();
        assert_eq!(b.game.name, "Spinning cube");
        assert!(b.model_for(CUBE_DESIGN).is_some());
        assert!(b.model_for("models/elsewhere/cube.sc").is_some(), "found by stem");
        assert!(b.model_for("models/tank.sc").is_none());
        assert_eq!(b.files.keys().collect::<Vec<_>>(), vec!["scripts/readme.ts"]);
    }
    let Err(PlayerError::Bundle(m)) = Bundle::from_files(vec![("baked/x.json".into(), b"{}".to_vec())], "t") else { panic!() };
    assert!(m.contains("no game.json"), "{m}");
}

#[test]
fn bundle_refuses_bad_files() {
    let mut files = demo_files("");
    files[0].1 = b"{\"format\": \"something-else\"}".to_vec();
    assert!(Bundle::from_files(files, "t").is_err());
    let mut files = demo_files("");
    files[1].1 = b"[1,2,3]".to_vec();
    assert!(Bundle::from_files(files, "t").is_err());
    let mut bad = cube_model();
    bad.parts[0].mesh.indices.push(999);
    let mut files = demo_files("");
    files[1].1 = serde_json::to_vec(&bad).unwrap();
    let Err(PlayerError::Bundle(m)) = Bundle::from_files(files, "t") else { panic!() };
    assert!(m.contains("out of range"), "{m}");
    let mut files = demo_files("");
    files[0].1 = vec![0xff, 0xfe, 0x00];
    assert!(Bundle::from_files(files, "t").is_err());
    assert!(Bundle::from_zip(b"PK\x03\x04 not really", "t").is_err());
    assert!(Bundle::from_zip(&[], "t").is_err());
}

fn zip_of(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut out);
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in files {
            z.start_file(name.as_str(), opts).unwrap();
            z.write_all(data).unwrap();
        }
        z.finish().unwrap();
    }
    out.into_inner()
}

#[test]
fn scgame_zip_plays() {
    let bytes = zip_of(&demo_files("spinning-cube/"));
    let b = Bundle::from_zip(&bytes, "spinning-cube.scgame").unwrap();
    let r = run(b, None, 10, &[]).unwrap();
    assert_eq!(r.draws, 3);
    assert_eq!(r.source, "spinning-cube.scgame");
}

#[test]
fn bundle_folder_on_disk_plays() {
    let dir = tempfile::tempdir().unwrap();
    for (name, data) in demo_files("") {
        let path = dir.path().join(&name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, data).unwrap();
    }
    let b = Bundle::load_path(dir.path()).unwrap();
    assert!(b.files.contains_key("scripts/readme.ts"));
    assert_eq!(run(b, None, 1, &[]).unwrap().draws, 3);
    let b = Bundle::load_path(&dir.path().join("game.json")).unwrap();
    assert_eq!(b.game.name, "Spinning cube");
    let zip = dir.path().join("g.scgame");
    std::fs::write(&zip, zip_of(&demo_files(""))).unwrap();
    assert_eq!(Bundle::load_path(&zip).unwrap().game.name, "Spinning cube");
    assert!(matches!(Bundle::load_path(&dir.path().join("missing")), Err(PlayerError::Read { .. })));
}

#[test]
fn parts_for_picks_a_part_and_its_children() {
    let mut model = cube_model();
    model.design = "models/tank.sc".into();
    let part = |path: &str| game_core::BakedPart { path: path.into(), mesh: cube_mesh(0.5), ..Default::default() };
    model.parts = vec![part("Hull"), part("Turret"), part("Turret/Barrel"), part("TurretBase")];
    let b = Bundle::new(Game::default(), vec![model], "t").unwrap();
    let names = |p: &str| {
        let cad = CadModel { design: "models/tank.sc".into(), part: p.into(), ..Default::default() };
        b.parts_for(&cad).map(|(i, p)| (i, p.path.clone())).collect::<Vec<_>>()
    };
    assert_eq!(names("").len(), 4);
    assert_eq!(names("Turret"), vec![(1, "Turret".to_owned()), (2, "Turret/Barrel".to_owned())]);
    assert_eq!(names("/Turret/Barrel/"), vec![(2, "Turret/Barrel".to_owned())]);
    assert!(names("Nope").is_empty());
}

#[test]
fn bakes_of_one_design_per_part_merge() {
    // The build bakes a design once per `part` the game draws on its own (a tank's hull, turret,
    // wheels): every one of those parts must be found, not only the last bake's.
    let part = |path: &str| game_core::BakedPart { path: path.into(), mesh: cube_mesh(0.5), ..Default::default() };
    let bake = |paths: &[&str]| {
        let mut m = cube_model();
        m.design = "models/tank.sc".into();
        m.parts = paths.iter().map(|p| part(p)).collect();
        m
    };
    let b = Bundle::new(Game::default(), vec![bake(&["Hull:1"]), bake(&["Turret:1"]), bake(&["Turret:1", "Gun:1"])], "t").unwrap();
    let count = |p: &str| b.parts_for(&CadModel { design: "models/tank.sc".into(), part: p.into(), ..Default::default() }).count();
    assert_eq!((count("Hull:1"), count("Turret:1"), count("Gun:1"), count("")), (1, 1, 1, 3));

    // One rigid group baked per component (a hull, then a track bolted to it): both come back
    // under the group's path, so the faces the first lacks are added, and shared ones are not doubled.
    let named = |faces: &[&str]| {
        let mut mesh = cube_mesh(0.5);
        let tris = mesh.indices.len() / 3;
        mesh.face_names = faces.iter().map(|f| (*f).to_owned()).collect();
        mesh.triangle_faces = (0..tris).map(|t| (t % faces.len()) as u32).collect();
        let mut m = cube_model();
        m.design = "models/tank.sc".into();
        m.parts = vec![game_core::BakedPart { path: "Hull:1".into(), mesh, mass: Some(1.0), center_of_mass: Some([0.0; 3]), ..Default::default() }];
        m
    };
    let b = Bundle::new(Game::default(), vec![named(&["F2", "F3"]), named(&["F8"]), named(&["F2", "F3"])], "t").unwrap();
    let cad = CadModel { design: "models/tank.sc".into(), part: "Hull:1".into(), ..Default::default() };
    let (_, hull) = b.parts_for(&cad).next().unwrap();
    let one = cube_mesh(0.5).indices.len() / 3;
    assert_eq!(hull.mesh.indices.len() / 3, 2 * one, "hull and track, the repeated hull left out");
    assert_eq!(hull.mesh.face_names, vec!["F2", "F3", "F8"]);
    assert_eq!(hull.mass, Some(2.0));
    hull.mesh.validate().unwrap();
}

#[test]
fn stems() {
    assert_eq!(stem("models/tank.sc"), "tank");
    assert_eq!(stem("tank.json"), "tank");
    assert_eq!(stem("a\\b\\c.v2.sc"), "c");
    assert_eq!(stem("plain"), "plain");
}

#[test]
fn web_manifest() {
    let m = WebManifest::from_json(r#"{"bundle": "game.scgame"}"#).unwrap();
    assert_eq!(m.bundle.as_deref(), Some("game.scgame"));
    let m = WebManifest::from_json(r#"{"game": "g/game.json", "baked": ["g/baked/a.json"], "scene": "level1"}"#).unwrap();
    assert_eq!(m.baked.len(), 1);
    assert!(WebManifest::from_json("{}").is_err());
    assert!(WebManifest::from_json("nope").is_err());
}

#[test]
fn world_transforms_follow_parents_and_active() {
    let mut s = Scene::new("t");
    s.add(GameObject::new(ObjectId(1), "a").at(Transform::from_translation([1.0, 0.0, 0.0]))).unwrap();
    let mut b = GameObject::new(ObjectId(2), "b").at(Transform::from_translation([0.0, 2.0, 0.0]));
    b.parent = Some(ObjectId(1));
    s.add(b).unwrap();
    let mut c = GameObject::new(ObjectId(3), "c").at(Transform::from_translation([0.0, 0.0, 3.0]));
    c.parent = Some(ObjectId(2));
    s.add(c).unwrap();
    let w = world_transforms(&s);
    assert_eq!(w[&ObjectId(3)].0.translation, [1.0, 2.0, 3.0]);
    assert!(w[&ObjectId(3)].1);
    s.get_mut(ObjectId(2)).unwrap().active = false;
    let w = world_transforms(&s);
    assert!(w[&ObjectId(1)].1 && !w[&ObjectId(2)].1 && !w[&ObjectId(3)].1);
    // Children listed before parents still resolve.
    s.objects.reverse();
    let w = world_transforms(&s);
    assert_eq!(w[&ObjectId(3)].0.translation, [1.0, 2.0, 3.0]);
}

#[test]
fn frame_uses_the_highest_priority_camera() {
    let mut game = demo_game();
    let eye = [10.0, 0.0, 0.0];
    let cam = GameObject::new(ObjectId(70), "Top")
        .at(Transform { translation: eye, rotation: look_rotation(eye, [0.0; 3]), scale: [1.0; 3] })
        .with(Component::Camera(Camera { priority: 5, projection: Projection::Orthographic { half_height: 3.0 }, ..Camera::default() }));
    game.scenes[0].add(cam).unwrap();
    let b = Bundle::new(game.clone(), vec![cube_model()], "t").unwrap();
    let f = FrameScene::extract(&b.game.scenes[0], &b);
    assert_eq!(f.camera.object, Some(ObjectId(70)));
    // The origin is in front of the camera, centred, with depth in 0..1.
    let clip = mat4_apply(&f.camera.view_projection(16.0 / 9.0), [0.0, 0.0, 0.0]);
    let ndc = [clip[0] / clip[3], clip[1] / clip[3], clip[2] / clip[3]];
    assert!(ndc[0].abs() < 1e-5 && ndc[1].abs() < 1e-5 && ndc[2] > 0.0 && ndc[2] < 1.0, "{ndc:?}");
    // Remove every camera: the player frames the scene itself.
    for s in &mut game.scenes {
        for o in &mut s.objects {
            o.components.retain(|c| c.kind() != "camera");
        }
    }
    let b = Bundle::new(game, vec![cube_model()], "t").unwrap();
    let f = FrameScene::extract(&b.game.scenes[0], &b);
    assert_eq!(f.camera.object, None);
    let clip = mat4_apply(&f.camera.view_projection(1.0), [0.0, 0.0, 0.0]);
    assert!(clip[3] > 0.0 && (clip[2] / clip[3]) > 0.0 && (clip[2] / clip[3]) < 1.0, "{clip:?}");
}

#[test]
fn demo_camera_sees_the_cube_and_the_light_points_down() {
    let b = demo_bundle().unwrap();
    let f = FrameScene::extract(&b.game.scenes[0], &b);
    assert_eq!(f.camera.object, Some(ObjectId(1)));
    let clip = mat4_apply(&f.camera.view_projection(16.0 / 9.0), [0.0, 0.0, 0.0]);
    let ndc = [clip[0] / clip[3], clip[1] / clip[3], clip[2] / clip[3]];
    assert!(ndc.iter().all(|v| v.abs() < 1.0) && ndc[2] > 0.0, "{ndc:?}");
    assert!(f.light.direction[2] < -0.5, "{:?}", f.light);
    assert!(f.light.color.iter().all(|c| (*c - 1.0).abs() < 1e-6));
}

#[test]
fn missing_models_are_listed_not_drawn() {
    let mut game = demo_game();
    let o = GameObject::new(ObjectId(80), "Tank").with(Component::CadModel(CadModel { design: "models/tank.sc".into(), ..Default::default() }));
    game.scenes[0].add(o).unwrap();
    let r = run(Bundle::new(game, vec![cube_model()], "t").unwrap(), None, 1, &[]).unwrap();
    assert_eq!(r.missing_models, vec!["models/tank.sc".to_owned()]);
    assert_eq!(r.draws, 3);
}

#[test]
fn colours() {
    assert_eq!(parse_hex("#ff0000"), Some([1.0, 0.0, 0.0, 1.0]));
    assert_eq!(parse_hex("#ff00"), None);
    assert_eq!(parse_hex("steel"), None);
    assert_eq!(parse_hex("#ééé"), None);
    let o = GameObject::new(ObjectId(1), "x").with(Component::Material(game_core::MaterialRef { id: "steel".into(), face_overrides: vec![] }));
    let a = crate::frame::object_color(&o);
    assert_eq!(a, crate::frame::object_color(&o), "stable");
    assert_eq!(a[3], 1.0);
}

#[test]
fn gpu_bytes_have_the_shader_layout() {
    let b = demo_bundle().unwrap();
    let f = FrameScene::extract(&b.game.scenes[0], &b);
    assert_eq!(instance_bytes(&f).len(), f.draws.len() * 128);
    assert_eq!(frame_bytes(&f, 1.5, true).len(), 112);
    assert_eq!(pick_format(&[wgpu::TextureFormat::Bgra8Unorm, wgpu::TextureFormat::Bgra8UnormSrgb]), Some(wgpu::TextureFormat::Bgra8UnormSrgb));
    assert_eq!(pick_format(&[wgpu::TextureFormat::Rgba8Unorm]), Some(wgpu::TextureFormat::Rgba8Unorm));
    assert_eq!(pick_format(&[]), None);
}

#[test]
fn cube_mesh_is_valid_and_faces_outward() {
    let m = cube_mesh(2.0);
    m.validate().unwrap();
    assert_eq!(m.positions.len(), 24);
    assert_eq!(m.indices.len(), 36);
    for tri in m.indices.chunks(3) {
        let p = |i: u32| m.positions[i as usize];
        let (a, b, c) = (p(tri[0]), p(tri[1]), p(tri[2]));
        let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let n = [e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0]];
        let centre = [(a[0] + b[0] + c[0]) / 3.0, (a[1] + b[1] + c[1]) / 3.0, (a[2] + b[2] + c[2]) / 3.0];
        let outward = n[0] * centre[0] + n[1] * centre[1] + n[2] * centre[2];
        assert!(outward > 0.0, "counter-clockwise from outside");
    }
}

#[test]
fn look_rotation_points_minus_z_at_the_target() {
    for (eye, target) in [([0.0, -5.0, 2.0], [0.0, 0.0, 0.0]), ([3.0, 3.0, 3.0], [0.0, 0.0, 1.0]), ([0.0, 0.0, 9.0], [0.0, 0.0, 0.0])] {
        let q = look_rotation(eye, target);
        let fwd = Transform { rotation: q, ..Transform::IDENTITY }.apply([0.0, 0.0, -1.0]);
        let d = [target[0] - eye[0], target[1] - eye[1], target[2] - eye[2]];
        let n = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        for k in 0..3 {
            assert!((fwd[k] - d[k] / n).abs() < 1e-9, "{fwd:?} vs {d:?}");
        }
    }
}

#[test]
fn command_line() {
    let a = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    let o = Options::parse(&a(&["g.scgame", "--headless", "--frames", "10", "--hold", "key:W@2..4", "--scene", "lvl"])).unwrap();
    assert_eq!(o.game.as_deref(), Some("g.scgame"));
    assert_eq!(o.frames, 10);
    assert_eq!(o.holds, vec![Hold { binding: "key:W".into(), from: 2, until: 4 }]);
    assert_eq!(o.scene.as_deref(), Some("lvl"));
    assert_eq!(Options::parse(&[]).unwrap().frames, 60);
    assert!(Options::parse(&a(&["--frames", "10"])).is_err(), "frames without headless");
    assert!(Options::parse(&a(&["--headless", "--frames", "-1"])).is_err());
    assert!(Options::parse(&a(&["--headless", "--frames"])).is_err());
    assert!(Options::parse(&a(&["--bogus"])).is_err());
    assert!(Options::parse(&a(&["a", "b"])).is_err());
    assert!(Hold::parse("").is_err());
    assert!(Hold::parse("key:W@3").is_err());
    assert!(Hold::parse("key:W@x..4").is_err());
    assert!(run(demo_bundle().unwrap(), None, u64::MAX, &[]).is_err());
    assert!(run(demo_bundle().unwrap(), Some("no-such-scene"), 1, &[]).is_err());
}

#[test]
fn log_levels() {
    use log::Level;
    assert_eq!(crate::logger::level_from(None), Level::Warn);
    assert_eq!(crate::logger::level_from(Some(" INFO ")), Level::Info);
    assert_eq!(crate::logger::level_from(Some("wgpu=trace")), Level::Warn);
    assert_eq!(crate::logger::level_from(Some("debug")), Level::Debug);
}

// ---- the runtime: TypeScript, Logic Graphs, HUD, materials, host keys ----

const MOVER_TS: &str = r#"
export function onStart(self: Self) {
  world.send("hud", { slot: "title", text: "Mover" });
}
export function onStep(self: Self, dt: number) {
  const p = self.position;
  self.position = [p[0] + input.action("move_x") * 2 * dt, p[1], p[2]];
  if (input.pressed("boost")) {
    world.send("hud", "boost!");
  }
}
"#;

/// A graph that turns its object about +Z at `speed` rad/s.
const TURN_GRAPH: &str = r#"{
  "format": "solidcraft-logic/1", "name": "turn",
  "nodes": [
    {"id": 1, "kind": "event.step"},
    {"id": 2, "kind": "variable.get", "values": {"name": {"text": "speed"}}},
    {"id": 3, "kind": "maths.multiply"},
    {"id": 4, "kind": "object.rotate"}
  ],
  "links": [
    {"from": {"node": 1, "pin": "then"}, "to": {"node": 4, "pin": "in"}},
    {"from": {"node": 1, "pin": "dt"}, "to": {"node": 3, "pin": "a"}},
    {"from": {"node": 2, "pin": "value"}, "to": {"node": 3, "pin": "b"}},
    {"from": {"node": 3, "pin": "result"}, "to": {"node": 4, "pin": "angle"}}
  ],
  "variables": [{"name": "speed", "type": "number", "default": {"number": 1.5}}]
}"#;

/// The demo plus a TypeScript mover and a graph turner, with their files in the bundle.
fn runtime_bundle() -> Bundle {
    let mut game = demo_game();
    let beh = |source| Component::Behaviour(Behaviour { source, properties: Default::default(), enabled: true });
    let cube = || Component::CadModel(CadModel { design: CUBE_DESIGN.into(), ..CadModel::default() });
    game.scenes[0]
        .add(
            GameObject::new(ObjectId(60), "Scripted")
                .with(cube())
                .with(beh(BehaviourSource::Script { language: ScriptLanguage::TypeScript, entry: "mover".into() })),
        )
        .unwrap();
    game.scenes[0].add(GameObject::new(ObjectId(61), "Graphed").with(cube()).with(beh(BehaviourSource::Graph { graph: "turn".into() }))).unwrap();
    let mut b = Bundle::new(game, vec![cube_model()], "test").unwrap();
    b.files.insert("scripts/mover.ts".into(), MOVER_TS.as_bytes().to_vec());
    b.files.insert("graphs/turn.json".into(), TURN_GRAPH.as_bytes().to_vec());
    b
}

#[test]
fn typescript_and_logic_graphs_run_in_the_player() {
    let bundle = runtime_bundle();
    assert!(unhandled_behaviours(&bundle, &default_providers()).is_empty());
    let mut p = Player::new(bundle, None, &default_providers()).unwrap();
    assert_eq!(p.system_names(), ["rust-behaviours", "scripts", "logic graphs"]);
    p.world.input.press("key:D");
    for _ in 0..60 {
        p.step_once().unwrap();
    }
    // TypeScript: 2 m/s for one second.
    let x = object(&p, "Scripted").transform.translation[0];
    assert!((x - 2.0).abs() < 0.05, "{x}");
    // Logic Graph: 1.5 rad/s for one second.
    let a = angle_about_z(object(&p, "Graphed").transform.rotation);
    assert!((a - 1.5).abs() < 1e-6, "{a}");
    assert_eq!(p.hud.slots.get("title").map(String::as_str), Some("Mover"));
    assert!(p.hud.log.iter().all(|(e, _)| !e), "{:?}", p.hud.log);
    // The player's own Rust behaviours still run beside them (the demo cube spins).
    assert!(angle_about_z(object(&p, "Cube").transform.rotation).abs() > 0.1);
}

#[test]
fn hud_reads_messages_sent_in_the_last_step_of_a_frame() {
    // A press in the last step of one advance: its hud message (sent by TypeScript) must still
    // be read by the player and by later steps, whatever the frame boundaries.
    let mut p = Player::new(runtime_bundle(), None, &default_providers()).unwrap();
    p.advance(1.0 / 60.0).unwrap();
    p.world.input.press("key:Space");
    p.advance(1.0 / 60.0).unwrap();
    assert_eq!(p.hud.slots.get("main").map(String::as_str), Some("boost!"));
    assert_eq!(p.event_counts.get("message:hud"), Some(&2));
}

#[test]
fn hud_slots_log_and_errors() {
    use crate::hud::{Hud, LOG_LINES};
    use game_core::GameEvent;
    let msg = |name: &str, data: serde_json::Value| GameEvent::Message { name: name.into(), from: None, data };
    let mut h = Hud::default();
    h.apply(&msg("hud", json!("Hello")));
    h.apply(&msg("hud", json!({"slot": "b", "text": "Score 3"})));
    h.apply(&msg("hud", json!({"slot": "a", "text": 42})));
    assert_eq!(h.text(), "42\nScore 3\nHello");
    h.apply(&msg("hud", json!({"slot": "b"})));
    assert_eq!(h.slots.len(), 2);
    for i in 0..10 {
        h.apply(&msg("logic.print", json!(i)));
    }
    assert_eq!(h.log.len(), LOG_LINES);
    h.apply(&msg("script.error", json!({"message": "boom", "entry": "x.ts"})));
    assert!(h.text().ends_with("⚠ boom"), "{}", h.text());
    let before = h.revision;
    h.apply(&msg("score", json!(1)));
    assert_eq!(h.revision, before, "other messages are not the HUD's");
    h.apply(&msg("hud.clear", json!(null)));
    assert!(h.slots.is_empty());
    // Hostile text: control characters dropped, length bounded.
    let hostile = format!("\u{1b}[31m{}", "x".repeat(10_000));
    h.apply(&msg("hud", json!(hostile)));
    let t = h.slots.get("main").unwrap();
    assert!(!t.contains('\u{1b}') && t.chars().count() <= crate::hud::MAX_TEXT);
}

#[test]
fn host_keys_pause_step_and_scale_time() {
    let mut p = Player::new(demo_bundle().unwrap(), None, &default_providers()).unwrap();
    assert!(p.host_key("key:P").unwrap());
    assert!(p.paused);
    assert_eq!(p.advance(1.0).unwrap(), 0);
    let frame = p.world.frame;
    assert!(p.host_key("key:Period").unwrap());
    assert_eq!(p.world.frame, frame + 1);
    assert!(p.clock_status().contains("paused"));
    p.host_key("key:P").unwrap();
    p.host_key("key:BracketLeft").unwrap();
    assert!((p.time_scale() - 0.5).abs() < 1e-12);
    p.host_key("key:BracketRight").unwrap();
    p.host_key("key:BracketRight").unwrap();
    assert!((p.time_scale() - 2.0).abs() < 1e-12);
    assert!(p.clock_status().contains("time × 2"));
    p.host_key("key:Backslash").unwrap();
    assert!(p.clock_status().is_empty());
    assert!(!p.host_key("key:Q").unwrap());
}

#[test]
fn materials_come_from_files_the_starter_library_and_colours() {
    use crate::materials::{game_materials, referenced_ids};
    let mut game = demo_game();
    let mat = |id: &str| Component::Material(game_core::MaterialRef { id: id.into(), face_overrides: vec![("Top".into(), "steel".into())] });
    let cube = || Component::CadModel(CadModel { design: CUBE_DESIGN.into(), ..CadModel::default() });
    game.scenes[0].add(GameObject::new(ObjectId(70), "Tiled").with(cube()).with(mat("tiles"))).unwrap();
    game.scenes[0].add(GameObject::new(ObjectId(71), "Bad").with(cube()).with(mat("broken"))).unwrap();
    let mut b = Bundle::new(game, vec![cube_model()], "test").unwrap();
    let tiles = json!({
        "id": "tiles", "name": "Tiles",
        "surface": {"base_color": "#ffffff", "base_color_map": "check", "metallic": 0.25, "roughness": 0.4},
        "textures": {"check": {"source": {"kind": "file", "path": "textures/check.png"}}}
    });
    b.files.insert("materials/tiles.json".into(), tiles.to_string().into_bytes());
    b.files.insert("materials/broken.json".into(), b"{not json".to_vec());
    // A 2 × 2 RGB PNG.
    let mut png_bytes = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut png_bytes, 2, 2);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().unwrap();
        w.write_image_data(&[255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255]).unwrap();
    }
    b.files.insert("textures/check.png".into(), png_bytes);
    let ids = referenced_ids(&b);
    for id in ["#e0803a", "Aluminium", "broken", "steel", "tiles"] {
        assert!(ids.iter().any(|i| i == id), "{id} in {ids:?}");
    }
    let mut warnings = Vec::new();
    let m = game_materials(&b, &mut warnings);
    let tiles = &m["tiles"];
    assert!((tiles.metallic - 0.25).abs() < 1e-6 && (tiles.roughness - 0.4).abs() < 1e-6);
    let tex = tiles.base_color_texture.as_ref().expect("the PNG is decoded");
    assert_eq!((tex.width, tex.height), (2, 2));
    assert_eq!(&tex.rgba8[..8], &[255, 0, 0, 255, 0, 255, 0, 255]);
    // The starter library's steel, generated textures and all.
    assert!(m["steel"].metallic > 0.5, "{:?}", m["steel"].metallic);
    // #e0803a exactly, in linear.
    let orange = m["#e0803a"].base_color;
    assert!((orange[0] - game_material::srgb_to_linear(0xe0)).abs() < 1e-6, "{orange:?}");
    // A broken file: a warning, and the id still gets a (palette) colour.
    assert!(warnings.iter().any(|w| w.contains("materials/broken.json")), "{warnings:?}");
    assert!(m.contains_key("broken"));
}

#[test]
fn hostile_pngs_are_refused() {
    use crate::materials::decode_png;
    assert!(decode_png(b"").is_err());
    assert!(decode_png(b"\x89PNG\r\n\x1a\nnonsense").is_err());
    // A header claiming 100000 × 1 pixels is refused before any pixel is read.
    let mut big = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut big, 1, 1);
        enc.set_color(png::ColorType::Grayscale);
        let mut w = enc.write_header().unwrap();
        w.write_image_data(&[7]).unwrap();
    }
    // Patch the IHDR width (bytes 16..20) to 100000; the CRC no longer matches either way.
    big[16..20].copy_from_slice(&100_000u32.to_be_bytes());
    assert!(decode_png(&big).is_err());
}

#[test]
fn renderer_choice_and_headless_options() {
    use crate::renderer::RendererChoice;
    assert_eq!(RendererChoice::parse("flat"), Some(RendererChoice::Flat));
    assert_eq!(RendererChoice::parse("pbr"), Some(RendererChoice::Pbr));
    assert_eq!(RendererChoice::parse("fancy"), None);
    let o = Options::parse(&["--renderer".into(), "flat".into(), "g.scgame".into()]).unwrap();
    assert_eq!(o.renderer, RendererChoice::Flat);
    assert!(Options::parse(&["--renderer".into(), "nope".into()]).is_err());
}

// --- Iron Tread (games/iron-tread), played headless through its TypeScript behaviours ----------

/// A game folder of the repository (game.json, scripts, graphs, materials; no bakes), with
/// `edit` applied to its game.json, started on `scene` (or its start scene).
fn game_folder(game: &str, scene: Option<&str>, edit: impl FnOnce(&mut serde_json::Value)) -> Player {
    let root = format!("{}/../../games/{game}/", env!("CARGO_MANIFEST_DIR"));
    let mut json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(format!("{root}game.json")).unwrap()).unwrap();
    edit(&mut json);
    let mut files = vec![("game.json".to_owned(), serde_json::to_vec(&json).unwrap())];
    for folder in ["scripts", "graphs", "materials"] {
        let Ok(dir) = std::fs::read_dir(format!("{root}{folder}")) else { continue };
        for entry in dir {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            files.push((format!("{folder}/{name}"), std::fs::read(&path).unwrap()));
        }
    }
    let bundle = Bundle::from_files(files, game).unwrap();
    let mut player = Player::new(bundle, scene, &default_providers()).unwrap();
    assert!(player.unhandled.is_empty(), "{:?}", player.unhandled);
    player.start().unwrap();
    player
}

fn iron_tread(edit: impl FnOnce(&mut serde_json::Value)) -> Player {
    let player = game_folder("iron-tread", None, edit);
    assert!(player.system_names().iter().any(|n| n == "physics"), "{:?}", player.system_names());
    player
}

fn steps(p: &mut Player, n: usize, hold: &[&str]) {
    for b in hold {
        p.world.input.press(b);
    }
    for _ in 0..n {
        p.step_once().unwrap();
    }
    for b in hold {
        p.world.input.release(b);
    }
    assert_eq!(p.event_counts.get("message:script.error"), None, "script errors: {:?}", p.recent);
}

/// Steps in `seconds` of game time at the scene's fixed step.
fn secs(p: &Player, seconds: f64) -> usize {
    (seconds / p.world.scene.settings.fixed_dt).round() as usize
}

fn count(p: &Player, event: &str) -> u64 {
    p.event_counts.get(event).copied().unwrap_or(0)
}

fn moves(game: &mut serde_json::Value, name: &str, at: [f64; 3], yaw: f64) {
    let objects = game["scenes"][0]["objects"].as_array_mut().unwrap();
    let o = objects.iter_mut().find(|o| o["name"] == name).unwrap();
    o["transform"]["translation"] = json!(at);
    o["transform"]["rotation"] = json!([0.0, 0.0, (yaw / 2.0).sin(), (yaw / 2.0).cos()]);
}

#[test]
fn iron_tread_drives_turns_the_turret_and_fires() {
    let mut p = iron_tread(|_| {});
    let x0 = object(&p, "Player tank").transform.translation[0];
    let n = secs(&p, 2.0);
    steps(&mut p, n, &["key:W"]);
    let x1 = object(&p, "Player tank").transform.translation[0];
    assert!(x1 - x0 > 5.0, "W drives forward through the vehicle helper: {x0} -> {x1}");
    let z = object(&p, "Player tank").transform.translation[2];
    assert!(z.abs() < 0.1, "the hull rides on the ground: {z}");
    // The road wheels turn on their joint motors (about +Y), the turret about +Z (Q: to the left).
    let wheel = object(&p, "Road wheel L1 pivot").transform.rotation;
    assert!(wheel[1].abs() > 0.01 && wheel[0].abs() < 0.01 && wheel[2].abs() < 0.01, "{wheel:?}");
    let n = secs(&p, 1.0);
    steps(&mut p, n, &["key:Q"]);
    let turret = angle_about_z(object(&p, "Turret pivot").transform.rotation);
    assert!((turret - 0.7).abs() < 0.1, "turret at {turret} rad after 1 s at 0.7 rad/s");
    let n = secs(&p, 0.5);
    steps(&mut p, n, &["key:R"]);
    let gun = object(&p, "Gun pivot").transform.rotation;
    assert!(gun[1] < -0.01, "R raises the gun (about -Y): {gun:?}");
    // A and D steer; C switches to the gunner's sight.
    let n = secs(&p, 1.0);
    steps(&mut p, n, &["key:A"]);
    let yaw = angle_about_z(object(&p, "Player tank").transform.rotation);
    assert!(yaw > 0.1, "A turns the hull to the left: {yaw}");
    let chase = object(&p, "Camera").transform.translation;
    steps(&mut p, 1, &["key:C"]);
    let sight = object(&p, "Camera").transform.translation;
    assert!((sight[2] - chase[2]).abs() > 2.0, "gunner's sight is low on the turret: {chase:?} -> {sight:?}");
    steps(&mut p, 2, &["key:Space"]);
    assert_eq!(count(&p, "message:fired"), 1);
    assert!(p.world.scene.objects.iter().any(|o| o.name == "Shell"));
    let n = secs(&p, 2.0);
    steps(&mut p, n, &[]);
    assert_eq!(count(&p, "message:shell_hit"), 1, "the shell lands somewhere");
    assert!(!p.world.scene.objects.iter().any(|o| o.name == "Shell"));
}

#[test]
fn iron_tread_player_knocks_out_a_tank_and_scores() {
    // An enemy with no engine, parked in the player's sights 25 m ahead.
    let mut p = iron_tread(|g| {
        moves(g, "Player tank", [-55.0, 0.0, 0.0], 0.0);
        moves(g, "Light tank 1", [-30.0, 0.0, 0.0], std::f64::consts::PI);
        let objects = g["scenes"][0]["objects"].as_array_mut().unwrap();
        let enemy = objects.iter_mut().find(|o| o["name"] == "Light tank 1").unwrap();
        let props = enemy["components"].as_array_mut().unwrap().iter_mut().find(|c| c["type"] == "behaviour").unwrap();
        props["properties"]["max_speed"] = json!(0.0);
        props["properties"]["reverse_speed"] = json!(0.0);
        props["properties"]["turn_rate"] = json!(0.0);
        // Under physics the engine is the vehicle helper's: no push, no turn.
        let vehicle = enemy["components"].as_array_mut().unwrap().iter_mut().find(|c| c["kind"] == "vehicle").unwrap();
        vehicle["data"]["force"] = json!(0.0);
        vehicle["data"]["torque"] = json!(0.0);
    });
    let n = secs(&p, 1.2);
    steps(&mut p, n, &[]);
    for _ in 0..3 {
        steps(&mut p, 2, &["key:Space"]);
        let n = secs(&p, 2.5);
        steps(&mut p, n, &[]);
    }
    assert!(count(&p, "message:fired") >= 2);
    assert!(count(&p, "message:tank_destroyed") >= 1, "{:?}", p.event_counts);
    let score = p.recent.iter().rev().find_map(|e| match e {
        game_core::GameEvent::Message { name, data, .. } if name == "score" => Some(data.clone()),
        _ => None,
    });
    let score = score.unwrap();
    let log: Vec<String> = p
        .recent
        .iter()
        .filter_map(|e| match e {
            game_core::GameEvent::Message { name, data, .. } if name != "fired" => Some(format!("{name} {data}")),
            _ => None,
        })
        .collect();
    assert!(score["score"].as_f64().unwrap() >= 100.0, "{score} {log:#?}");
}

#[test]
fn iron_tread_enemies_hunt_and_fire_with_lead() {
    // The player sits still in the open; the enemies find it and shoot.
    let mut p = iron_tread(|g| moves(g, "Player tank", [40.0, 0.0, 0.0], 0.0));
    let n = secs(&p, 40.0);
    steps(&mut p, n, &[]);
    let fired = count(&p, "message:fired");
    let hits = count(&p, "message:shell_hit");
    assert!(fired >= 3, "enemies fire: {:?}", p.event_counts);
    assert!(hits >= 3);
    // Some of those shells found the player's armour.
    let player = object(&p, "Player tank");
    let armour = player.components.iter().find_map(|c| match c {
        Component::Behaviour(b) => b.properties.get("armour").and_then(|v| v.as_f64()),
        _ => None,
    });
    assert!(armour.is_some_and(|a| a < 300.0), "armour {armour:?}");
}

#[test]
fn a_games_hud_component_is_read_and_checked() {
    use game_core::{Component, GameObject, ObjectId, World};
    let mut game = demo_bundle().unwrap().game;
    let hud = |data: serde_json::Value| GameObject::new(ObjectId(900), "Hud").with(Component::Custom { kind: "hud".into(), data });
    let scene = game.scenes.first_mut().unwrap();
    scene.objects.push(hud(serde_json::json!({ "text": "Power 14/18 MW", "box": [0.1, 0.2, 0.5, 2.0] })));
    let world = World::new(game.clone(), None).unwrap();
    let h = crate::hud::of_world(&world).unwrap();
    assert_eq!(h.text, "Power 14/18 MW");
    assert_eq!(h.rect, Some([0.1, 0.2, 0.5, 1.0]), "clamped to the view");
    // Hostile data: a huge text is cut, a bad box is dropped, no component means no HUD.
    let scene = game.scenes.first_mut().unwrap();
    scene.objects.retain(|o| o.name != "Hud");
    scene.objects.push(hud(serde_json::json!({ "text": "é".repeat(10_000), "box": [0, "x", 1, 1] })));
    let world = World::new(game.clone(), None).unwrap();
    let h = crate::hud::of_world(&world).unwrap();
    assert!(h.text.len() <= crate::hud::MAX_PANEL_TEXT && h.rect.is_none());
    game.scenes.first_mut().unwrap().objects.retain(|o| o.name != "Hud");
    assert!(crate::hud::of_world(&World::new(game, None).unwrap()).is_none());
}

// --- Physics in the games: Iron Tread's tanks, shells and crates, Brickyard's physics ball, the
// physics sandbox (games/physics-sandbox) ------------------------------------------------------

fn world_position(p: &Player, name: &str) -> [f64; 3] {
    let o = object(p, name);
    p.world.scene.world_transform(o.id).unwrap().translation
}

#[test]
fn iron_tread_shells_collide_and_tanks_push_crates() {
    // The player tank faces a crate stack 14 m ahead; an enemy with no engine sits beyond it.
    let mut p = iron_tread(|g| {
        moves(g, "Player tank", [-56.0, 9.0, 0.0], 0.0);
        let objects = g["scenes"][0]["objects"].as_array_mut().unwrap();
        objects.retain(|o| o["prefab"] != "Light tank");
    });
    let crate_at = world_position(&p, "Crate 1");
    assert!((crate_at[0] + 42.0).abs() < 0.01, "{crate_at:?}");
    // A shell is a physics body: it flies, touches something, and the game hears of it.
    let n = secs(&p, 0.5);
    steps(&mut p, n, &[]);
    steps(&mut p, 2, &["key:Space"]);
    assert!(p.world.scene.objects.iter().any(|o| o.name == "Shell" && o.components.iter().any(|c| matches!(c, Component::RigidBody(_)))));
    let n = secs(&p, 1.5);
    steps(&mut p, n, &[]);
    assert!(count(&p, "collision") >= 1, "{:?}", p.event_counts);
    assert_eq!(count(&p, "message:shell_hit"), 1, "{:?}", p.event_counts);
    let hit = p.recent.iter().rev().find_map(|e| match e {
        game_core::GameEvent::Message { name, data, .. } if name == "shell_hit" => Some(data.clone()),
        _ => None,
    });
    let hit = hit.unwrap();
    let struck = p.world.scene.get(game_core::ObjectId(hit["object"].as_u64().unwrap())).map(|o| o.name.clone());
    assert!(struck.as_deref().is_some_and(|n| n.starts_with("Crate")), "the shell hit the crates in its way: {hit} {struck:?}");
    // Driving into the stack shoves the crates along.
    let n = secs(&p, 4.0);
    steps(&mut p, n, &["key:W"]);
    let moved = p.world.scene.objects.iter().filter(|o| o.tags.iter().any(|t| t == "crate")).filter(|o| {
        let start = [-42.0, 9.0];
        let t = o.transform.translation;
        (t[0] - start[0]).hypot(t[1] - start[1]) > 1.0 && t[1] > 5.0
    });
    assert!(moved.count() >= 2, "the tank pushed the stack's crates");
    let x = object(&p, "Player tank").transform.translation[0];
    assert!(x > -50.0, "and kept going: {x}");
}

#[test]
fn brickyard_ball_is_kinematic_by_default_and_bounces_by_its_materials_in_physics_mode() {
    let kinematic = game_folder("brickyard", Some("level1"), |_| {});
    let ball = object(&kinematic, "Ball");
    assert!(ball.components.iter().any(|c| matches!(c, Component::RigidBody(b) if b.kind == game_core::BodyKind::Kinematic)));
    let mut p = kinematic;
    steps(&mut p, 2, &["key:Space"]);
    let n = 90;
    steps(&mut p, n, &[]);
    assert_eq!(count(&p, "collision"), 0, "the kinematic ball moves by its own maths: {:?}", p.event_counts);

    // B switches to physics on the paddle; the served ball bounces off walls and bricks.
    let mut p = game_folder("brickyard", Some("level1"), |_| {});
    steps(&mut p, 2, &["key:B"]);
    let ball = object(&p, "Ball");
    assert!(ball.components.iter().any(|c| matches!(c, Component::RigidBody(b) if b.kind == game_core::BodyKind::Dynamic)));
    assert!(p.hud.slots.get("mode").is_some_and(|t| t.starts_with("Ball: physics")), "{:?}", p.hud.slots);
    let y0 = object(&p, "Ball").transform.translation[1];
    steps(&mut p, 2, &["key:Space"]);
    let n = 60;
    steps(&mut p, n, &[]);
    let y1 = object(&p, "Ball").transform.translation[1];
    assert!(y1 - y0 > 0.2, "the served physics ball flies up the table: {y0} -> {y1}");
    let n = 240;
    steps(&mut p, n, &[]);
    assert!(count(&p, "collision") >= 1, "{:?}", p.event_counts);
    let struck: f64 = p
        .world
        .scene
        .objects
        .iter()
        .filter(|o| o.tags.iter().any(|t| t == "brick"))
        .filter_map(|o| o.components.iter().find_map(|c| if let Component::Behaviour(b) = c { b.properties.get("struck")?.as_f64() } else { None }))
        .sum();
    let broken = count(&p, "despawned");
    assert!(struck > 0.0 || broken > 0, "a brick was hit: {:?}", p.event_counts);
}

fn sandbox(edit: impl FnOnce(&mut serde_json::Value)) -> Player {
    let p = game_folder("physics-sandbox", None, edit);
    assert!(p.system_names().iter().any(|n| n == "physics"));
    p
}

fn joint_angle_about(p: &Player, name: &str, axis: usize) -> f64 {
    let q = object(p, name).transform.rotation;
    2.0 * q[axis].atan2(q[3])
}

#[test]
fn physics_sandbox_stacks_stand_and_the_crane_runs_on_joint_motors() {
    let mut p = sandbox(|_| {});
    let before: Vec<[f64; 3]> =
        p.world.scene.objects.iter().filter(|o| o.tags.iter().any(|t| t == "crate")).map(|o| o.transform.translation).collect();
    let n = 120;
    steps(&mut p, n, &[]);
    let after: Vec<[f64; 3]> =
        p.world.scene.objects.iter().filter(|o| o.tags.iter().any(|t| t == "crate")).map(|o| o.transform.translation).collect();
    for (a, b) in before.iter().zip(&after) {
        assert!((a[0] - b[0]).abs() < 0.03 && (a[1] - b[1]).abs() < 0.03 && (a[2] - b[2]).abs() < 0.05, "stacked crates stand: {a:?} -> {b:?}");
    }
    // J slews the crane at 0.35 rad/s; the jib holds its height.
    steps(&mut p, 60, &["key:J"]);
    let slew = joint_angle_about(&p, "Slew pivot", 2);
    assert!((slew - 0.35).abs() < 0.08, "slewed {slew} rad in 1 s");
    let hook = world_position(&p, "Hoist pivot");
    assert!(hook[2] > 5.0, "the hook hangs from the jib: {hook:?}");
    // I luffs the jib up (about -Y), U lowers the hook on its slider.
    steps(&mut p, 60, &["key:I"]);
    let luff = -joint_angle_about(&p, "Luff pivot", 1);
    assert!(luff > 0.08, "luffed up {luff} rad");
    let z0 = world_position(&p, "Hoist pivot")[2];
    steps(&mut p, 60, &["key:U"]);
    let z1 = world_position(&p, "Hoist pivot")[2];
    assert!(z0 - z1 > 0.5, "the hook came down: {z0} -> {z1}");
    assert!(p.event_counts.get("message:physics.warning").is_none(), "{:?}", p.recent);
}

#[test]
fn physics_sandbox_crane_lifts_a_crate() {
    // A lone crate right under the hook's lowest reach.
    let mut p = sandbox(|g| {
        let objects = g["scenes"][0]["objects"].as_array_mut().unwrap();
        let c = objects.iter_mut().find(|o| o["name"] == "Crate 1").unwrap();
        c["transform"]["translation"] = json!([7.5, 0.0, 0.26]);
        let objects = g["scenes"][0]["objects"].as_array_mut().unwrap();
        objects.retain(|o| !o["name"].as_str().is_some_and(|n| ["Crate 2", "Crate 3", "Crate 4"].contains(&n)));
    });
    // Lower the hook onto it (5.43 m down to just above 0.51 m).
    let n = secs(&p, 6.0);
    steps(&mut p, n, &["key:U"]);
    let hook = world_position(&p, "Hoist pivot");
    assert!(hook[2] < 2.0, "{hook:?}");
    steps(&mut p, 2, &["key:G"]);
    assert_eq!(count(&p, "message:crate_grabbed"), 1, "{:?}", p.hud.slots);
    let n = secs(&p, 2.0);
    steps(&mut p, n, &["key:O"]);
    let z = world_position(&p, "Crate 1")[2];
    assert!(z > 1.0, "the crate rides up on the hook: {z}");
    steps(&mut p, 2, &["key:G"]);
    let n = secs(&p, 2.0);
    steps(&mut p, n, &[]);
    let z = world_position(&p, "Crate 1")[2];
    assert!((z - 0.25).abs() < 0.1, "let go, it drops back to the ground: {z}");
}

#[test]
fn physics_sandbox_trebuchet_throws_the_stone_into_the_wall() {
    let mut p = sandbox(|_| {});
    // It cocks itself, then T lets the arm go.
    let n = secs(&p, 3.0);
    steps(&mut p, n, &[]);
    assert_eq!(count(&p, "message:trebuchet_ready"), 1, "{:?}", p.event_counts);
    let arm = -joint_angle_about(&p, "Arm pivot", 1);
    assert!((arm + 0.33).abs() < 0.05, "held cocked: {arm}");
    let stone0 = world_position(&p, "Stone");
    steps(&mut p, 2, &["key:T"]);
    let n = secs(&p, 1.0);
    steps(&mut p, n, &[]);
    let arm = -joint_angle_about(&p, "Arm pivot", 1);
    assert!(arm > 1.0, "the counterweight swung the arm up to its stop: {arm}");
    let n = secs(&p, 4.0);
    steps(&mut p, n, &[]);
    let stone = world_position(&p, "Stone");
    let flown = (stone[0] - stone0[0]).hypot(stone[1] - stone0[1]);
    assert!(flown > 5.0, "the stone was thrown: {stone0:?} -> {stone:?}");
    assert!(count(&p, "collision") >= 1 && count(&p, "message:stone_landed") + count(&p, "message:stone_hit") >= 1, "{:?}", p.event_counts);
    // R brings the arm back and the stone into the tray.
    steps(&mut p, 2, &["key:R"]);
    let n = secs(&p, 4.0);
    steps(&mut p, n, &[]);
    assert_eq!(count(&p, "message:trebuchet_ready"), 2, "{:?}", p.event_counts);
    let back = world_position(&p, "Stone");
    assert!((back[0] - stone0[0]).abs() < 1.0 && (back[2] - stone0[2]).abs() < 1.0, "back in the tray: {back:?} vs {stone0:?}");
}
