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
    assert_eq!(r.names().collect::<Vec<_>>(), vec!["emit", "lifetime", "move", "spin"]);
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

// ---- playing a game: modes, cameras, transport, picking, controls (host.rs) ----

mod experience {
    use game_core::{
        CameraBookmark, Control, ControlKind, Drive, DriveMotion, InfoField, PlayMode, SceneView, SeekMode, TimelineMarker, TimelineSpec, Usable,
    };

    use super::*;
    use crate::camera::{OrbitView, Preset, ViewSource};
    use crate::host::{Host, PointerKind, find_mode, modes_of};
    use crate::pick::{PickCache, project, ray_from_camera};
    use crate::ui::UiAction;

    /// Remembers every use it is told about, in its properties.
    const MACHINE_TS: &str = r#"
export function onUse(self: Self, control: string, value: number, data: Json) {
  self.setProperty("last", control + "=" + value);
  self.setProperty("uses", ((self.props.uses as number) ?? 0) + 1);
  self.setProperty("speed_seen", self.control("speed") ?? -1);
}
"#;

    /// A pose that is a pure function of time: x = now.
    const POSE_TS: &str = r#"
export function onStep(self: Self, dt: number) {
  const p = self.position;
  self.position = [time.now, p[1], p[2]];
}
"#;

    /// When any control on its object is used, stores the control's id in `graph_last`.
    const USE_GRAPH: &str = r#"{
  "format": "solidcraft-logic/1", "name": "on_use",
  "nodes": [
    {"id": 1, "kind": "event.use"},
    {"id": 2, "kind": "object.set_property", "values": {"name": {"text": "graph_last"}}},
    {"id": 3, "kind": "object.control", "values": {"name": {"text": "speed"}}},
    {"id": 4, "kind": "object.set_property", "values": {"name": {"text": "graph_speed"}}}
  ],
  "links": [
    {"from": {"node": 1, "pin": "then"}, "to": {"node": 2, "pin": "in"}},
    {"from": {"node": 1, "pin": "used"}, "to": {"node": 2, "pin": "value"}},
    {"from": {"node": 2, "pin": "then"}, "to": {"node": 4, "pin": "in"}},
    {"from": {"node": 3, "pin": "value"}, "to": {"node": 4, "pin": "value"}}
  ]
}"#;

    fn cube_at(id: u64, name: &str, at: [f64; 3]) -> GameObject {
        GameObject::new(ObjectId(id), name)
            .with(Component::CadModel(CadModel { design: CUBE_DESIGN.into(), ..CadModel::default() }))
            .at(Transform::from_translation(at))
    }

    fn script(entry: &str) -> Component {
        Component::Behaviour(Behaviour {
            source: BehaviourSource::Script { language: ScriptLanguage::TypeScript, entry: entry.into() },
            properties: Default::default(),
            enabled: true,
        })
    }

    fn machine_usable() -> Usable {
        let c = |id: &str, kind| Control { id: id.into(), kind, ..Control::default() };
        Usable {
            title: "Test machine".into(),
            description: "A cube with controls".into(),
            labels: vec!["demo".into()],
            fields: vec![InfoField { label: "Mass".into(), value: "2.7 kg".into() }],
            controls: vec![
                Control { key: "key:K".into(), ..c("start", ControlKind::Button) },
                c("lamp", ControlKind::Toggle),
                Control { min: 0.0, max: 2.0, step: 0.5, value: 1.0, ..c("speed", ControlKind::Slider) },
                Control {
                    min: -1.0,
                    max: 1.0,
                    speed: 0.5,
                    key: "key:Right".into(),
                    key_back: "key:Left".into(),
                    drive: Some(Drive { object: "Arm".into(), motion: DriveMotion::Rotate, axis: [0.0, 0.0, 1.0] }),
                    ..c("arm", ControlKind::Jog)
                },
                Control { options: vec!["forward".into(), "reverse".into()], ..c("direction", ControlKind::Choice) },
            ],
            ..Usable::default()
        }
    }

    /// Two modes: `lab` (a usable machine with an arm, a camera, bookmarks and a pure
    /// timeline) and `range` (cubes in a row, a replay timeline, the free camera locked).
    fn game() -> Bundle {
        let mut lab = Scene::new("lab");
        let mut machine = cube_at(1, "Machine", [0.0, 0.0, 0.0]).with(script("machine")).with(Component::Behaviour(Behaviour {
            source: BehaviourSource::Graph { graph: "on_use".into() },
            properties: Default::default(),
            enabled: true,
        }));
        machine_usable().write(&mut machine).unwrap();
        lab.add(machine).unwrap();
        let mut arm = cube_at(2, "Arm", [1.5, 0.0, 0.0]);
        arm.parent = Some(ObjectId(1));
        lab.add(arm).unwrap();
        lab.add(cube_at(3, "Timed", [0.0, 5.0, 0.0]).with(script("pose"))).unwrap();
        let cam = Camera { priority: 1, ..Camera::default() };
        let eye = [0.0, -12.0, 6.0];
        lab.add(GameObject::new(ObjectId(9), "Overview").with(Component::Camera(cam)).at(Transform {
            translation: eye,
            rotation: look_rotation(eye, [0.0, 0.0, 0.0]),
            scale: [1.0; 3],
        }))
        .unwrap();
        lab.settings.view = SceneView {
            bookmarks: vec![CameraBookmark {
                name: "front".into(),
                title: "Front".into(),
                eye: [0.0, -8.0, 1.0],
                target: [0.0, 0.0, 1.0],
                fov_deg: 40.0,
            }],
            timeline: Some(TimelineSpec {
                duration: 10.0,
                looping: false,
                seek: SeekMode::Pure,
                markers: vec![
                    TimelineMarker { time: 2.0, name: "two".into(), label: "Two".into(), caption: "Second two".into(), until: 0.0 },
                    TimelineMarker { time: 6.0, name: "six".into(), label: "Six".into(), caption: "Second six".into(), until: 7.0 },
                ],
            }),
            ..SceneView::default()
        };
        let mut range = Scene::new("range");
        for i in 0..3 {
            range.add(cube_at(10 + i, &format!("Target {i}"), [i as f64 * 3.0, 10.0, 0.0])).unwrap();
        }
        range
            .add(cube_at(20, "Spinner", [0.0, 0.0, 0.0]).with(Component::Behaviour(Behaviour {
                source: BehaviourSource::Script { language: ScriptLanguage::Rust, entry: "spin".into() },
                properties: Default::default(),
                enabled: true,
            })))
            .unwrap();
        range.settings.view = SceneView {
            free_camera: false,
            timeline: Some(TimelineSpec { duration: 5.0, looping: true, ..TimelineSpec::default() }),
            ..SceneView::default()
        };
        let game = Game {
            name: "Experience".into(),
            start_scene: "lab".into(),
            scenes: vec![lab, range],
            modes: vec![
                PlayMode { scene: "lab".into(), title: "Lab".into(), description: "The machine".into() },
                PlayMode { scene: "range".into(), title: "Range".into(), description: String::new() },
            ],
            ..Game::default()
        };
        game.validate().unwrap();
        let mut b = Bundle::new(game, vec![cube_model()], "test").unwrap();
        b.files.insert("scripts/machine.ts".into(), MACHINE_TS.as_bytes().to_vec());
        b.files.insert("scripts/pose.ts".into(), POSE_TS.as_bytes().to_vec());
        b.files.insert("graphs/on_use.json".into(), USE_GRAPH.as_bytes().to_vec());
        b
    }

    fn host(start: Option<&str>) -> Host {
        let mut h = Host::new(game(), start, None, default_providers()).unwrap();
        h.viewport = [800.0, 600.0];
        h
    }

    fn obj(h: &Host, name: &str) -> GameObject {
        h.player.world.scene.find(name).cloned().unwrap()
    }

    fn prop(h: &Host, name: &str, p: &str) -> Option<serde_json::Value> {
        obj(h, name).components.iter().find_map(|c| match c {
            Component::Behaviour(b) => b.properties.get(p).cloned(),
            _ => None,
        })
    }

    #[test]
    fn modes_come_from_the_game_or_its_scenes() {
        let b = game();
        let modes = modes_of(&b.game);
        assert_eq!(modes.iter().map(|m| m.display_title()).collect::<Vec<_>>(), ["Lab", "Range"]);
        let mut g = b.game.clone();
        g.modes.clear();
        assert_eq!(modes_of(&g).iter().map(|m| m.display_title()).collect::<Vec<_>>(), ["lab", "range"]);
        assert_eq!(find_mode(&modes, "range"), Some(1));
        assert_eq!(find_mode(&modes, "LAB"), Some(0));
        assert_eq!(find_mode(&modes, "2"), Some(1));
        // A mode naming a scene that does not exist is refused when the game loads.
        let mut bad = b.game.clone();
        bad.modes.push(PlayMode { scene: "nowhere".into(), ..PlayMode::default() });
        assert!(bad.validate().is_err());
    }

    #[test]
    fn hostile_url_params_are_ignored() {
        let modes = modes_of(&game().game);
        for bad in ["", " ", "0", "3", "-1", "999999999999999999999", "../lab", "lab\u{0}", "<script>", "NaN", &"x".repeat(100_000)] {
            assert_eq!(find_mode(&modes, bad), None, "{bad:?}");
        }
        // A bad `?mode=` starts the game's start scene.
        let h = host(Some("<script>alert(1)</script>"));
        assert_eq!(h.mode_scene(), "lab");
        let h = host(Some("range"));
        assert_eq!(h.mode_scene(), "range");
        // Overlay actions are untrusted too.
        for bad in [
            "",
            "mode",
            "mode:x",
            "mode:-1",
            "cam:game:abc",
            "preset:sideways",
            "speed:NaN",
            "speed:inf",
            "use:1",
            "use:x:start",
            "jog:1:arm:sideways",
            "seek",
            "select:1:2",
            "nonsense:1",
        ] {
            assert_eq!(UiAction::parse(bad, None), None, "{bad:?}");
        }
        assert_eq!(UiAction::parse("seek", Some("abc")), None);
        assert_eq!(UiAction::parse("seek", Some("inf")), None);
        assert_eq!(UiAction::parse(&"mode:1".repeat(200), None), None);
        assert_eq!(UiAction::parse("use:1:start", None), Some(UiAction::Use { object: ObjectId(1), control: "start".into(), value: 1.0 }));
        assert_eq!(UiAction::parse("bm:a:b", None), Some(UiAction::Bookmark("a:b".into())));
        // Whatever arrives, the host does not fail on it.
        let mut h = host(None);
        for a in [
            UiAction::Mode(99),
            UiAction::GameCamera(ObjectId(12345)),
            UiAction::Bookmark("nope".into()),
            UiAction::Seek(-5.0),
            UiAction::Seek(1e300),
            UiAction::Speed(1e9),
            UiAction::Select(Some(ObjectId(777))),
        ] {
            h.action(a).unwrap();
        }
        assert!(h.action(UiAction::Use { object: ObjectId(777), control: "x".into(), value: f64::NAN }).is_err());
        assert!(h.action(UiAction::Use { object: ObjectId(1), control: "nope".into(), value: 1.0 }).is_err());
        h.finish_seek().unwrap();
        h.tick(1.0 / 60.0).unwrap();
        assert!(h.player.time_scale() <= 8.0);
        assert_eq!(h.selected, None);
        // Pointers and wheels with silly numbers.
        h.pointer_down(1, PointerKind::Mouse, 0, [f64::NAN, 1.0], false, false);
        h.pointer_move(1, [f64::INFINITY, 0.0]);
        h.pointer_up(1, [f64::NAN, f64::NAN]);
        h.wheel(f64::NAN);
        h.wheel(1e12);
        h.tick(f64::NAN).unwrap();
        h.tick(-1.0).unwrap();
        let o = h.view.orbit;
        assert!(o.distance.is_finite() && o.yaw.is_finite() && o.pitch.is_finite());
    }

    #[test]
    fn mode_switch_keeps_assets_and_resets_the_world() {
        let mut h = host(None);
        assert_eq!(h.mode_scene(), "lab");
        let models = h.bundle().models().next().map(|(_, m)| m as *const game_core::BakedModel).unwrap();
        for _ in 0..30 {
            h.tick(1.0 / 60.0).unwrap();
        }
        h.use_control(ObjectId(1), "speed", 2.0).unwrap();
        h.select(Some(ObjectId(1)));
        assert!(h.player.world.time > 0.4);
        h.action(UiAction::Mode(1)).unwrap();
        assert!(h.take_mode_change());
        assert_eq!(h.mode_scene(), "range");
        assert_eq!(h.player.world.scene.name, "range");
        assert_eq!(h.player.world.time, 0.0);
        assert_eq!(h.selected, None);
        // The range fixes the camera: the free camera is not offered, so a drag does nothing.
        assert!(!h.ui().camera.free_allowed);
        h.key("key:2", true, false).unwrap();
        h.key("key:1", true, false).unwrap();
        assert_eq!(h.mode_scene(), "lab");
        // A fresh world: time 0, the control back at its starting value, no spawned leftovers.
        assert_eq!(h.player.world.time, 0.0);
        assert_eq!(game_core::usable::control_value(&h.player.world, ObjectId(1), "speed"), Some(1.0));
        assert_eq!(h.player.world.scene, h.bundle().game.scene("lab").cloned().unwrap());
        // The same bundle, so the same loaded models (the web page fetches nothing again).
        let again = h.bundle().models().next().map(|(_, m)| m as *const game_core::BakedModel).unwrap();
        assert_eq!(models, again);
    }

    #[test]
    fn each_mode_remembers_its_free_camera() {
        let mut h = host(None);
        h.tick(0.016).unwrap();
        // It starts at the scene's camera; a drag takes over from there with the free camera.
        assert_eq!(h.view.source, ViewSource::Game(ObjectId(9)));
        h.pointer_down(1, PointerKind::Mouse, 0, [400.0, 300.0], false, false);
        h.pointer_move(1, [500.0, 320.0]);
        h.pointer_up(1, [500.0, 320.0]);
        assert_eq!(h.view.source, ViewSource::Free);
        h.tick(0.016).unwrap();
        let mine = h.view.orbit;
        h.switch_mode(1).unwrap();
        h.tick(0.016).unwrap();
        h.switch_mode(0).unwrap();
        assert_eq!(h.view.source, ViewSource::Free);
        assert_eq!(h.view.orbit, mine);
    }

    #[test]
    fn camera_bookmark_round_trip() {
        let b = CameraBookmark { name: "corner".into(), title: String::new(), eye: [3.0, -4.0, 2.5], target: [0.5, 0.25, 1.0], fov_deg: 35.0 };
        let v = OrbitView::from_bookmark(&b, 0.8);
        let back = v.to_bookmark("corner");
        for k in 0..3 {
            assert!((back.eye[k] - b.eye[k]).abs() < 1e-9, "{:?} {:?}", back.eye, b.eye);
            assert!((back.target[k] - b.target[k]).abs() < 1e-12);
        }
        assert!((back.fov_deg - 35.0).abs() < 1e-9);
        // In the host: the button moves the camera there smoothly, then it sits exactly there.
        let mut h = host(None);
        h.tick(0.016).unwrap();
        h.action(UiAction::Bookmark("front".into())).unwrap();
        for _ in 0..240 {
            h.tick(1.0 / 60.0).unwrap();
        }
        let cam = h.player.view.clone().unwrap();
        let eye = cam.transform.translation;
        assert!((eye[0]).abs() < 1e-3 && (eye[1] + 8.0).abs() < 1e-3 && (eye[2] - 1.0).abs() < 1e-3, "{eye:?}");
        // Presets keep the target and distance, and look from where they say.
        h.preset(Preset::Top);
        for _ in 0..240 {
            h.tick(1.0 / 60.0).unwrap();
        }
        let o = h.view.orbit;
        assert!(o.back()[2] > 0.99, "{:?}", o.back());
    }

    #[test]
    fn cycling_cameras_goes_through_the_games_and_back_to_free() {
        let mut h = host(None);
        h.tick(0.016).unwrap();
        assert_eq!(h.ui().camera.source, "game");
        h.key("key:C", true, false).unwrap();
        assert_eq!(h.view.source, ViewSource::Free);
        h.key("key:C", true, false).unwrap();
        assert_eq!(h.view.source, ViewSource::Game(ObjectId(9)));
        // The blend ends on the game camera exactly.
        for _ in 0..60 {
            h.tick(1.0 / 60.0).unwrap();
        }
        let shown = h.player.view.clone().unwrap();
        assert_eq!(shown.object, Some(ObjectId(9)));
        assert_eq!(shown.transform.translation, [0.0, -12.0, 6.0]);
    }

    #[test]
    fn seek_on_a_pure_timeline_matches_playing() {
        let mut played = host(None);
        let mut n = 0;
        while played.player.world.time < 2.5 - 1e-9 {
            played.player.step_once().unwrap();
            n += 1;
        }
        assert_eq!(n, 150);
        let want = obj(&played, "Timed").transform.translation[0];
        let mut sought = host(None);
        sought.seek(2.5, true).unwrap();
        assert!(sought.transport.seeking.is_none(), "a pure seek is immediate");
        assert!((sought.player.world.time - 2.5).abs() < 1e-9);
        let got = obj(&sought, "Timed").transform.translation[0];
        assert!((got - want).abs() < 1e-9, "{got} vs {want}");
        assert!(sought.player.paused);
        // Back, then forward again: the same answer.
        sought.seek(0.5, true).unwrap();
        sought.seek(2.5, true).unwrap();
        assert!((obj(&sought, "Timed").transform.translation[0] - want).abs() < 1e-9);
        // The caption follows the time, not the play.
        assert_eq!(sought.ui().transport.caption.as_deref(), Some("Second two"));
        sought.seek(6.5, true).unwrap();
        assert_eq!(sought.ui().transport.caption.as_deref(), Some("Second six"));
        sought.seek(7.5, true).unwrap();
        assert_eq!(sought.ui().transport.caption, None, "until 7 s");
        assert_eq!(sought.ui().transport.markers.len(), 2);
    }

    #[test]
    fn seek_by_replay_matches_playing_and_shows_progress() {
        let mut played = host(Some("range"));
        for _ in 0..120 {
            played.player.step_once().unwrap();
        }
        let want = obj(&played, "Spinner").transform.rotation;
        let mut sought = host(Some("range"));
        for _ in 0..30 {
            sought.player.step_once().unwrap();
        }
        sought.seek(2.0, false).unwrap();
        sought.finish_seek().unwrap();
        assert!((sought.player.world.time - 2.0).abs() < 1e-9);
        assert_eq!(obj(&sought, "Spinner").transform.rotation, want);
        assert!(!sought.player.paused);
        // A long jump takes frames: progress shows between them (small steps make it long).
        let mut b = game();
        if let Some(s) = b.game.scenes.iter_mut().find(|s| s.name == "range") {
            s.settings.fixed_dt = 0.001;
        }
        let mut long = Host::new(b, Some("range"), None, default_providers()).unwrap();
        long.seek(4.9, true).unwrap();
        let p = long.ui().transport.seeking;
        assert!(p.is_some_and(|p| p > 0.0 && p < 1.0), "{p:?}");
        while long.transport.seeking.is_some() {
            long.tick(1.0 / 60.0).unwrap();
        }
        assert!((long.player.world.time - 4.9).abs() < 1e-9);
        assert!(long.player.paused);
    }

    #[test]
    fn transport_plays_steps_loops_and_changes_speed() {
        let mut h = host(Some("range"));
        h.key("key:Space", true, false).unwrap();
        assert!(h.player.paused);
        h.key("key:Period", true, false).unwrap();
        assert!((h.player.world.time - 1.0 / 60.0).abs() < 1e-9);
        h.key("key:Comma", true, false).unwrap();
        h.finish_seek().unwrap();
        assert_eq!(h.player.world.time, 0.0);
        h.key("key:BracketRight", true, false).unwrap();
        assert_eq!(h.player.time_scale(), 1.5);
        h.action(UiAction::Speed(0.01)).unwrap();
        assert_eq!(h.player.time_scale(), 0.1);
        h.action(UiAction::Speed(100.0)).unwrap();
        assert_eq!(h.player.time_scale(), 8.0);
        h.action(UiAction::Speed(1.0)).unwrap();
        // The range loops at 5 s.
        h.action(UiAction::TogglePlay).unwrap();
        for _ in 0..(5 * 60 + 30) {
            h.tick(1.0 / 60.0).unwrap();
            h.finish_seek().unwrap();
        }
        assert!(h.player.world.time < 1.0, "{}", h.player.world.time);
        assert!(!h.player.paused);
        // Without looping it stops at the end.
        h.key("key:L", true, false).unwrap();
        assert!(!h.transport.looping);
        for _ in 0..(5 * 60 + 30) {
            h.tick(1.0 / 60.0).unwrap();
        }
        assert!(h.player.paused);
        assert!(h.player.world.time >= 5.0 - 1e-9);
    }

    #[test]
    fn a_game_key_is_the_games_alone() {
        let mut h = host(None);
        // A key the game binds is not a player shortcut.
        assert!(!h.key("key:Space", true, true).unwrap());
        assert!(!h.player.paused);
        // A free key with no meaning to anyone.
        assert!(!h.key("key:F12", true, false).unwrap());
    }

    #[test]
    fn picking_hits_the_right_object() {
        let mut h = host(None);
        h.tick(0.016).unwrap();
        // Look straight down at the arm (at x 1.5) from above.
        h.view
            .jump(ViewSource::Free, OrbitView { target: [1.5, 0.0, 0.0], distance: 10.0, yaw: -std::f64::consts::FRAC_PI_2, pitch: 1.5, fov_y: 0.8 });
        h.tick(0.0).unwrap();
        assert_eq!(h.pick_at([400.0, 300.0]), Some(ObjectId(1)), "the arm's usable parent is selected");
        // The ray itself hits the arm's mesh first.
        let cam = h.player.view.clone().unwrap();
        let ray = ray_from_camera(&cam, 800.0 / 600.0, [0.5, 0.5]).unwrap();
        let frame = h.player.frame_scene();
        let hit = PickCache::default().pick(h.bundle(), &frame.draws, &ray, |_| true).unwrap();
        assert_eq!(hit.object, ObjectId(2));
        assert!((hit.distance - (10.0 - 0.5)).abs() < 0.05, "{}", hit.distance);
        // A point of the scene projects back where the ray came from.
        let p = project(&cam, 800.0 / 600.0, [1.5, 0.0, 0.0]).unwrap();
        assert!((p[0] - 0.5).abs() < 1e-6 && (p[1] - 0.5).abs() < 1e-6, "{p:?}");
        // Empty sky: nothing.
        assert_eq!(h.pick_at([2.0, 2.0]), None);
        // A click selects, the info panel shows the usable's fields and controls.
        h.pointer_down(1, PointerKind::Mouse, 0, [400.0, 300.0], false, false);
        h.pointer_up(1, [400.0, 300.0]);
        assert_eq!(h.selected, Some(ObjectId(1)));
        let info = h.ui().info.unwrap();
        assert_eq!(info.title, "Test machine");
        assert_eq!(info.fields, [("Mass".to_owned(), "2.7 kg".to_owned())]);
        assert_eq!(info.controls.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["start", "lamp", "speed", "arm", "direction"]);
        assert_eq!(info.controls[3].keys, "Left / Right");
        // Selected objects (and their children) are drawn tinted.
        h.tick(0.0).unwrap();
        assert!(h.player.highlights.contains_key(&ObjectId(1)) && h.player.highlights.contains_key(&ObjectId(2)));
        // A double click focuses: the camera heads for the machine.
        h.pointer_down(1, PointerKind::Mouse, 0, [400.0, 300.0], false, false);
        h.pointer_up(1, [400.0, 300.0]);
        assert!(h.view.goal.is_some());
    }

    #[test]
    fn a_control_event_reaches_typescript_and_logic_graphs() {
        let mut h = host(None);
        h.tick(1.0 / 60.0).unwrap();
        h.action(UiAction::Use { object: ObjectId(1), control: "speed".into(), value: 1.3 }).unwrap();
        // Fitted to the slider's steps, stored for behaviours to read.
        assert_eq!(game_core::usable::control_value(&h.player.world, ObjectId(1), "speed"), Some(1.5));
        h.player.step_once().unwrap();
        assert_eq!(prop(&h, "Machine", "last"), Some(json!("speed=1.5")));
        assert_eq!(prop(&h, "Machine", "speed_seen"), Some(json!(1.5)));
        assert_eq!(prop(&h, "Machine", "graph_last"), Some(json!("speed")));
        assert_eq!(prop(&h, "Machine", "graph_speed"), Some(json!(1.5)));
        // A control's key: K presses the start button; the button reads 1 for that step, then 0.
        assert!(h.key("key:K", true, false).unwrap());
        h.tick(1.0 / 60.0).unwrap();
        assert_eq!(prop(&h, "Machine", "last"), Some(json!("start=1")));
        assert_eq!(prop(&h, "Machine", "uses"), Some(json!(2)));
        assert_eq!(game_core::usable::control_value(&h.player.world, ObjectId(1), "start"), Some(0.0));
        // A choice and a toggle.
        h.action(UiAction::parse("use:1:direction", Some("1")).unwrap()).unwrap();
        h.action(UiAction::parse("use:1:lamp", Some("1")).unwrap()).unwrap();
        h.player.step_once().unwrap();
        assert_eq!(game_core::usable::control_value(&h.player.world, ObjectId(1), "direction"), Some(1.0));
        assert_eq!(game_core::usable::control_value(&h.player.world, ObjectId(1), "lamp"), Some(1.0));
    }

    #[test]
    fn a_jog_drives_its_object_within_limits() {
        let mut h = host(None);
        let start = obj(&h, "Arm").transform;
        // Hold → (the arm's key) for one second at 0.5 rad/s.
        assert!(h.key("key:Right", true, false).unwrap());
        for _ in 0..60 {
            h.tick(1.0 / 60.0).unwrap();
        }
        h.key("key:Right", false, false).unwrap();
        let v = game_core::usable::control_value(&h.player.world, ObjectId(1), "arm").unwrap();
        assert!((v - 0.5).abs() < 0.02, "{v}");
        let arm = obj(&h, "Arm").transform;
        assert_eq!(arm.translation, start.translation);
        assert!((angle_about_z(arm.rotation) - v).abs() < 1e-9);
        // It stops when the key goes up, and the overlay's jog stops at the limit.
        h.action(UiAction::Jog { object: ObjectId(1), control: "arm".into(), dir: 1.0 }).unwrap();
        for _ in 0..300 {
            h.tick(1.0 / 60.0).unwrap();
        }
        h.action(UiAction::JogStop).unwrap();
        let v = game_core::usable::control_value(&h.player.world, ObjectId(1), "arm");
        assert_eq!(v, Some(1.0), "at {} s", h.player.world.time);
        assert!((angle_about_z(obj(&h, "Arm").transform.rotation) - 1.0).abs() < 1e-9);
        assert!(prop(&h, "Machine", "uses").and_then(|v| v.as_f64()).unwrap() > 10.0, "each jog step is a use the game hears");
    }

    #[test]
    fn hotspots_and_the_overlay_html() {
        let mut h = host(None);
        let mut m = h.player.world.scene.get(ObjectId(1)).cloned().unwrap();
        let mut u = Usable::read(&m).unwrap().unwrap();
        u.controls[0].hotspot = true;
        u.title = "<b>&\"x\"</b>".into();
        u.write(&mut m).unwrap();
        *h.player.world.scene.get_mut(ObjectId(1)).unwrap() = m;
        h.tick(0.016).unwrap();
        let ui = h.ui();
        assert_eq!(ui.hotspots.len(), 1);
        let s = &ui.hotspots[0];
        assert!((0.0..=1.0).contains(&s.x) && (0.0..=1.0).contains(&s.y), "{s:?}");
        h.select(Some(ObjectId(1)));
        let html = crate::ui_html::overlay_html(&h.ui());
        assert!(html.contains(r#"data-act="mode:1""#) && html.contains(">Range<"));
        assert!(html.contains("&lt;b&gt;&amp;&quot;x&quot;&lt;/b&gt;") && !html.contains("<b>&"), "escaped");
        assert!(html.contains(r#"data-jog="jog:1:arm:+""#));
        assert!(html.contains(r#"id="sc-scrub""#), "the lab has a timeline");
        assert!(crate::ui_html::hotspots_html(&ui.hotspots).contains(r#"data-act="use:1:start""#));
        // Every action the overlay can send parses back.
        for cap in html.split("data-act=\"").skip(1).chain(html.split("data-jog=\"").skip(1)) {
            let act = cap.split('"').next().unwrap();
            let value = if act == "seek" || act.starts_with("use:") { Some("1") } else { None };
            assert!(UiAction::parse(act, value).is_some(), "{act}");
        }
    }

    #[test]
    fn usable_components_are_checked() {
        let mut o = GameObject::new(ObjectId(1), "x");
        let mut u = machine_usable();
        u.controls.push(Control { id: "start".into(), ..Control::default() });
        u.write(&mut o).unwrap();
        assert!(Usable::read(&o).is_err(), "two controls named start");
        let mut u = machine_usable();
        u.controls[2].max = f64::NAN;
        let data = serde_json::to_value(&u).unwrap_or_default();
        // NaN does not survive JSON; a hostile file says null, which does not parse.
        assert!(serde_json::from_value::<Usable>(data).is_err());
        let c = &machine_usable().controls[2];
        assert_eq!(c.clamp(f64::NAN), 1.0);
        assert_eq!(c.clamp(-3.0), 0.0);
        assert_eq!(c.clamp(1.74), 1.5);
        let t = Control { kind: ControlKind::Toggle, ..Control::default() };
        assert_eq!(t.clamp(0.7), 1.0);
        let big = Usable { title: "x".repeat(10_000), ..Usable::default() };
        assert!(big.validate().is_err());
        // A scene view with hostile numbers or too many markers is refused at load.
        let mut g = game().game;
        g.scenes[0].settings.view.bookmarks[0].eye[0] = f64::INFINITY;
        assert!(g.validate().is_err());
        let mut g = game().game;
        if let Some(t) = g.scenes[0].settings.view.timeline.as_mut() {
            t.markers = vec![TimelineMarker::default(); 5000];
        }
        assert!(g.validate().is_err());
        // Old games without any of it still load, and save without it.
        let plain = demo_game();
        let text = plain.to_json().unwrap();
        assert!(!text.contains("\"modes\"") && !text.contains("\"view\""));
        assert_eq!(Game::from_json(&text).unwrap(), plain);
    }
}
