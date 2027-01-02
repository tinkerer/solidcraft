//! The game edited next to the design: starting, opening and saving one, editing it by commands,
//! undo across windows, play controls, a second window joining, and hostile parameters.

use serde_json::Value;
use solidcraft_derive::json;
use solidcraft_game_core::{Component, ObjectId, System, World};
use solidcraft_game_session::WindowRole;

use crate::Session;

fn run(s: &mut Session, cmd: &str, params: Value) -> Value {
    s.execute(cmd, &params).unwrap_or_else(|e| panic!("{cmd}: {e}"))
}

fn refused(s: &mut Session, cmd: &str, params: Value) -> String {
    match s.execute(cmd, &params) {
        Ok(reply) => panic!("{cmd} {params} should be refused, answered {reply}"),
        Err(e) => e.to_string(),
    }
}

fn names(s: &Session) -> Vec<String> {
    let g = s.game().unwrap();
    let session = g.session();
    session.game.scene(&session.active_scene).unwrap().objects.iter().map(|o| o.name.clone()).collect()
}

#[test]
fn a_new_game_is_hosted_and_shown() {
    let mut s = Session::default();
    let opened = run(&mut s, "game.new", json!({"name": "Demo", "session": "demo-1"}));
    assert_eq!(opened["session"], "demo-1");
    assert_eq!(opened["host"], true);
    assert_eq!(opened["scenes"], json!(["Main"]));
    assert_eq!(names(&s), ["Camera", "Sun"]);
    let state = run(&mut s, "game.state", json!({}));
    assert_eq!(state["open"], true);
    assert_eq!(state["shown"], true);
    assert_eq!(state["mode"], "editing");
    run(&mut s, "game.workspace", json!({"shown": false}));
    assert!(!s.game().unwrap().shown);
}

#[test]
fn objects_and_components_change_by_command_and_undo() {
    let mut s = Session::default();
    run(&mut s, "game.new", json!({}));
    let added = run(&mut s, "game.object.add", json!({"name": "Tank", "position": [1, 2, 0]}));
    let id = added["id"].as_u64().unwrap();
    assert_eq!(names(&s), ["Camera", "Sun", "Tank"]);
    assert_eq!(s.game().unwrap().session().selection.active().unwrap().id, ObjectId(id));
    run(&mut s, "game.component.set", json!({"id": id, "component": {"type": "rigid_body", "kind": "dynamic", "mass": 3.0}}));
    run(&mut s, "game.component.set", json!({"id": id, "index": 0, "component": {"type": "rigid_body", "kind": "kinematic"}}));
    run(&mut s, "game.object.move", json!({"id": id, "position": [4, 5, 6]}));
    let tank = |s: &Session| s.game().unwrap().session().game.scenes[0].objects.iter().find(|o| o.id == ObjectId(id)).cloned();
    let t = tank(&s).unwrap();
    assert_eq!(t.transform.translation, [4.0, 5.0, 6.0]);
    assert!(matches!(&t.components[..], [Component::RigidBody(b)] if b.kind == solidcraft_game_core::BodyKind::Kinematic));
    run(&mut s, "game.undo", json!({}));
    assert_eq!(tank(&s).unwrap().transform.translation, [1.0, 2.0, 0.0]);
    run(&mut s, "game.redo", json!({}));
    assert_eq!(tank(&s).unwrap().transform.translation, [4.0, 5.0, 6.0]);
    let copy = run(&mut s, "game.object.duplicate", json!({"id": id}));
    assert_eq!(copy["name"], "Tank copy");
    run(&mut s, "game.object.remove", json!({"id": id}));
    assert_eq!(names(&s), ["Camera", "Sun", "Tank copy"]);
    run(&mut s, "game.prefab.make", json!({"id": copy["id"]}));
    assert!(s.game().unwrap().session().game.prefab("Tank copy").is_some());
}

#[test]
fn play_controls_are_shared_state() {
    let mut s = Session::default();
    run(&mut s, "game.new", json!({}));
    let p = run(&mut s, "game.play", json!({}));
    assert_eq!(p["mode"], "playing");
    assert_eq!(p["generation"], 1);
    assert_eq!(run(&mut s, "game.pause", json!({}))["mode"], "paused");
    assert_eq!(run(&mut s, "game.step", json!({"steps": 3}))["steps_requested"], 3);
    assert_eq!(run(&mut s, "game.time_scale", json!({"scale": 0.5}))["time_scale"], 0.5);
    assert_eq!(run(&mut s, "game.stop", json!({}))["mode"], "editing");
    refused(&mut s, "game.step", json!({"steps": 0}));
    refused(&mut s, "game.time_scale", json!({"scale": f64::NAN}));
    refused(&mut s, "game.time_scale", json!({"scale": 100}));
}

#[test]
fn a_window_asked_for_is_queued_for_the_ui() {
    let mut s = Session::default();
    run(&mut s, "game.new", json!({"session": "abc"}));
    let w = run(&mut s, "game.window.open", json!({"window": "game"}));
    assert_eq!(w["query"], "?window=game&session=abc");
    run(&mut s, "game.window.open", json!({"window": "game"}));
    run(&mut s, "game.window.open", json!({"window": "object"}));
    assert_eq!(s.game_mut().unwrap().take_window_requests(), [WindowRole::Game, WindowRole::Object]);
    assert!(s.game_mut().unwrap().take_window_requests().is_empty());
}

/// Carries frames between two sessions' games until nothing more moves.
fn settle(a: &mut Session, b: &mut Session) {
    let mut to_a = Vec::new();
    let mut to_b = Vec::new();
    for _ in 0..20 {
        let (out_a, _) = a.game_pump(std::mem::take(&mut to_a));
        let (out_b, _) = b.game_pump(std::mem::take(&mut to_b));
        to_b = out_a;
        to_a = out_b;
    }
}

#[test]
fn a_joined_window_edits_the_hosts_game() {
    let mut host = Session::default();
    run(&mut host, "game.new", json!({"session": "shared", "template": "starter"}));
    let mut view = Session::default();
    let joined = run(&mut view, "game.join", json!({"session": "shared", "window": "object"}));
    assert_eq!(joined["host"], false);
    settle(&mut host, &mut view);
    assert!(view.game().unwrap().is_synced());
    assert_eq!(names(&view), names(&host));
    // An edit in the joined window reaches the host, and the host's undo takes it back in both.
    run(&mut view, "game.object.add", json!({"name": "From the other window"}));
    settle(&mut host, &mut view);
    assert!(names(&host).contains(&"From the other window".to_owned()));
    run(&mut host, "game.undo", json!({}));
    settle(&mut host, &mut view);
    assert!(!names(&view).contains(&"From the other window".to_owned()));
    assert_eq!(host.game().unwrap().session().game, view.game().unwrap().session().game);
    // Play pressed in one window is play in the other.
    run(&mut view, "game.play", json!({}));
    settle(&mut host, &mut view);
    assert_eq!(host.game().unwrap().session().play.generation, 1);
}

#[test]
fn the_starter_games_behaviours_run() {
    let mut s = Session::default();
    run(&mut s, "game.new", json!({"template": "starter"}));
    let g = s.game().unwrap();
    let game = g.session().game.clone();
    let mut world = World::new(game, None).unwrap();
    let mut scripts = solidcraft_game_script::ScriptSystem::new(solidcraft_game_script::BehaviourRegistry::new());
    let mut logic = solidcraft_game_logic::LogicSystem::new(0);
    for (path, text) in &g.files {
        if path.starts_with("scripts/") {
            scripts.add_script(path, text);
        } else if path.starts_with("graphs/") {
            logic.add_graph_json(path, text).unwrap();
        }
    }
    let rotation = |w: &World, name: &str| w.scene.objects.iter().find(|o| o.name == name).unwrap().transform.rotation;
    let before = (rotation(&world, "Block"), rotation(&world, "Ball"));
    for _ in 0..30 {
        let mut systems: [&mut dyn System; 2] = [&mut scripts, &mut logic];
        world.step(&mut systems, 1.0 / 60.0).unwrap();
    }
    assert!(scripts.errors().is_empty(), "{:?}", scripts.errors());
    assert!(logic.errors().is_empty(), "{:?}", logic.errors());
    assert_ne!(rotation(&world, "Block"), before.0, "the TypeScript behaviour turned the block");
    assert_ne!(rotation(&world, "Ball"), before.1, "the Logic Graph turned the ball");
}

#[test]
fn a_game_saves_and_opens_again() {
    let dir = std::env::temp_dir().join(format!("sc-game-test-{}", crate::cmd::game::fresh_id()));
    let mut s = Session::default();
    run(&mut s, "game.new", json!({"name": "Saved", "template": "starter"}));
    run(&mut s, "game.file.write", json!({"path": "scripts/extra.ts", "text": "export function onStep() {}\n"}));
    let saved = run(&mut s, "game.save", json!({"path": dir.display().to_string()}));
    assert_eq!(saved["files"], 3);
    let mut t = Session::default();
    let opened = run(&mut t, "game.open", json!({"path": dir.display().to_string()}));
    assert_eq!(opened["name"], "Saved");
    assert_eq!(opened["files"], 3);
    assert_eq!(t.game().unwrap().session().game, s.game().unwrap().session().game);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_game_from_the_design_shows_it() {
    let mut s = Session::default();
    let opened = run(&mut s, "game.from_design", json!({"name": "Tank"}));
    assert_eq!(opened["name"], "Tank");
    let g = s.game().unwrap();
    let first = &g.session().game.scenes[0].objects[0];
    assert!(matches!(&first.components[..], [Component::CadModel(m)] if m.design == "models/design.sc"));
    assert_eq!(g.session().selection.active().unwrap().id, first.id);
}

#[test]
fn hostile_parameters_are_refused_and_change_nothing() {
    let mut s = Session::default();
    refused(&mut s, "game.object.add", json!({}));
    refused(&mut s, "game.new", json!({"session": "no spaces allowed"}));
    refused(&mut s, "game.open", json!({}));
    refused(&mut s, "game.open", json!({"json": "{"}));
    refused(&mut s, "game.open", json!({"json": "{}", "files": {"../../etc/passwd": "x"}}));
    refused(&mut s, "game.join", json!({"session": "", "window": "game"}));
    run(&mut s, "game.new", json!({}));
    let before = s.game().unwrap().session().game.clone();
    refused(&mut s, "game.object.add", json!({"position": [f64::INFINITY, 0, 0]}));
    refused(&mut s, "game.object.add", json!({"components": [{"type": "no_such_thing"}]}));
    refused(&mut s, "game.object.remove", json!({"id": 999}));
    refused(&mut s, "game.component.set", json!({"id": 1, "index": 9, "component": {"type": "light"}}));
    refused(&mut s, "game.object.move", json!({"id": 1, "rotation": [0, 0, 0, 0]}));
    refused(&mut s, "game.edit", json!({"op": {"op": "remove_object", "target": {"in": "scene", "name": "Nowhere"}, "id": 1}}));
    refused(&mut s, "game.file.write", json!({"path": "/etc/passwd", "text": ""}));
    refused(&mut s, "game.file.write", json!({"path": "scripts/../x.ts", "text": ""}));
    refused(&mut s, "game.select", json!({"ids": [1], "target": {"scene": "Main", "prefab": "Crate"}}));
    assert_eq!(s.game().unwrap().session().game, before);
    run(&mut s, "game.close", json!({}));
    assert!(s.game().is_none());
}
