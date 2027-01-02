//! The Game workspace in the window: its three views over one game, picks and edits in one view
//! seen in another (and in another window on the same session), the move gizmo, the Logic Graph
//! canvas's edits on the graph file, and the Game View running the game's behaviours.

use super::*;
use crate::scenario::Harness;

fn starter(h: &mut Harness) {
    h.app.home.open = false;
    h.app.run("game.new", json!({"template": "starter", "session": "ws-test"})).unwrap();
    h.frames(3);
}

fn object_id(app: &SolveApp, name: &str) -> ObjectId {
    let s = app.session.game().unwrap().session();
    s.game.scene(&s.active_scene).unwrap().objects.iter().find(|o| o.name == name).unwrap().id
}

fn object(app: &SolveApp, name: &str) -> GameObject {
    let s = app.session.game().unwrap().session();
    s.game.scene(&s.active_scene).unwrap().objects.iter().find(|o| o.name == name).unwrap().clone()
}

fn click(h: &mut Harness, handle: &str) {
    let at = crate::scenario::handle_at(handle).unwrap_or_else(|| panic!("no handle {handle}"));
    h.call("ui.click", json!({"x": at.x, "y": at.y}));
    h.frames(2);
}

#[test]
fn a_new_game_shows_the_workspace_and_its_hierarchy() {
    let mut h = Harness::new();
    starter(&mut h);
    assert!(active(&h.app), "game.new shows the Game workspace");
    assert!(crate::scenario::rect_of("game.scene.viewport").is_some_and(|r| r.width() > 100.0), "the Scene Editor's view is drawn");
    let block = object_id(&h.app, "Block");
    click(&mut h, &format!("game_editor.hierarchy.row.{}", block.0));
    let s = h.app.session.game().unwrap().session();
    assert_eq!(s.selection.active().map(|o| o.id), Some(block), "a click on the hierarchy row selects through game.select");
    // The workspace gives way to the design and comes back.
    h.app.run("game.workspace", json!({"shown": false})).unwrap();
    h.frames(2);
    assert!(!active(&h.app));
    h.app.run("game.workspace", json!({"shown": true})).unwrap();
    h.frames(2);
    assert!(active(&h.app));
}

#[test]
fn each_view_draws_and_a_selection_in_one_shows_in_another() {
    let mut h = Harness::new();
    starter(&mut h);
    let ball = object_id(&h.app, "Ball");
    h.app.run("game.select", json!({"ids": [ball.0]})).unwrap();
    // The GameObject Editor's inspector shows what the Scene Editor selected.
    click(&mut h, "game.view.object");
    assert_eq!(h.app.game_ws.main, View::Object);
    assert!(
        crate::scenario::handles("game_editor.inspector").iter().any(|(n, _)| n.contains("name")),
        "the inspector shows the selected object: selection {:?}, page {:?}, handles {:?}, message {:?}",
        h.app.session.game().unwrap().session().selection,
        h.app.game_ws.object_page,
        crate::scenario::handles("game"),
        h.app.game_ws.message
    );
    // Its Logic Graph page shows the ball's graph; its TypeScript page the block's module.
    click(&mut h, "game.object.page.graph");
    assert_eq!(h.app.game_ws.graph_file, "graphs/roll.json");
    click(&mut h, "game.object.page.script");
    assert_eq!(h.app.game_ws.script.path, "scripts/spin.ts");
    assert!(h.app.game_ws.script.buffer.contains("onStep"));
    click(&mut h, "game.view.game");
    assert!(crate::scenario::rect_of("game.game_view").is_some());
}

#[test]
fn a_window_of_its_own_shows_the_same_session() {
    let mut h = Harness::new();
    starter(&mut h);
    click(&mut h, "game.window.open");
    assert_eq!(h.app.game_ws.popped, [View::Scene]);
    h.app.run("game.window.open", json!({"window": "game"})).unwrap();
    h.frames(2);
    assert_eq!(h.app.game_ws.popped, [View::Scene, View::Game]);
    // An edit by command is what both windows read: there is one engine session.
    let block = object_id(&h.app, "Block");
    h.app.run("game.object.move", json!({"id": block.0, "position": [0, 2, 0.5]})).unwrap();
    h.frames(2);
    assert_eq!(object(&h.app, "Block").transform.translation, [0.0, 2.0, 0.5]);
}

/// Carries the game session's frames between two windows' engines, as a BroadcastChannel does.
fn relay(a: &mut Harness, b: &mut Harness) {
    let mut to_a = Vec::new();
    let mut to_b = Vec::new();
    for _ in 0..12 {
        let (out_a, _) = a.app.session.game_pump(std::mem::take(&mut to_a));
        let (out_b, _) = b.app.session.game_pump(std::mem::take(&mut to_b));
        to_b = out_a;
        to_a = out_b;
    }
}

#[test]
fn an_edit_in_a_joined_window_appears_in_the_host_window() {
    let mut host = Harness::new();
    starter(&mut host);
    let mut other = Harness::new();
    other.app.home.open = false;
    other.app.run("game.join", json!({"session": "ws-test", "window": "object"})).unwrap();
    other.app.game_ws.main = View::Object;
    relay(&mut host, &mut other);
    other.frames(2);
    assert!(other.app.session.game().unwrap().is_synced());
    // Rename the block from the other window's hierarchy (its rename intent, as F2 then Enter
    // gives it), and see the host's scene and its hierarchy follow.
    let block = object_id(&other.app, "Block");
    let target = Target::Scene("Main".into());
    apply_intents(&mut other.app, vec![EditorIntent::Rename { id: block, name: "Spinner".into() }], &target, &[], &Scene::default());
    relay(&mut host, &mut other);
    host.frames(2);
    assert_eq!(object(&host.app, "Spinner").id, block);
    assert!(crate::scenario::handle_at(&format!("game_editor.hierarchy.row.{}", block.0)).is_some());
    // The host's undo takes it back in both.
    host.app.run("game.undo", json!({})).unwrap();
    relay(&mut host, &mut other);
    assert_eq!(object(&other.app, "Block").id, block);
}

#[test]
fn the_move_gizmo_moves_the_selected_object_along_its_axis() {
    let mut h = Harness::new();
    starter(&mut h);
    let ball = object_id(&h.app, "Ball");
    h.app.run("game.select", json!({"ids": [ball.0]})).unwrap();
    h.frames(3);
    let before = object(&h.app, "Ball").transform.translation;
    let tip = crate::scenario::handle_at("game.scene.gizmo.x").expect("the gizmo's X handle");
    let origin = crate::scenario::handle_at("game.scene.gizmo.y").map(|_| ()).is_some();
    assert!(origin);
    h.call("ui.drag", json!({"x0": tip.x, "y0": tip.y, "x1": tip.x + 60.0, "y1": tip.y, "steps": 6}));
    h.frames(2);
    let after = object(&h.app, "Ball").transform.translation;
    assert!((after[1] - before[1]).abs() < 1e-9 && (after[2] - before[2]).abs() < 1e-9, "only X moves: {before:?} → {after:?}");
    assert!((after[0] - before[0]).abs() > 1e-3, "X moved: {before:?} → {after:?}");
    assert!(h.app.session.game().unwrap().session().can_undo(), "one undoable move");
}

#[test]
fn graph_canvas_intents_edit_the_graph_file() {
    use solidcraft_game_editor::{GraphLink, PinRef};
    let mut g = serde_json::from_str::<Value>(solidcraft_engine::STARTER_ROLL_GRAPH).unwrap();
    let name = "graphs/roll.json".to_string();
    apply_graph_intent(&mut g, &EditorIntent::AddNode { graph: name.clone(), kind: "debug.print".into(), position: [10.0, 20.0] });
    assert_eq!(g["nodes"].as_array().unwrap().len(), 4);
    assert_eq!(g["nodes"][3]["id"], 4);
    let from = PinRef::new(3, "then");
    let to = PinRef::new(4, "in");
    apply_graph_intent(&mut g, &EditorIntent::Connect { graph: name.clone(), from: from.clone(), to: to.clone(), replaces: vec![] });
    apply_graph_intent(&mut g, &EditorIntent::Connect { graph: name.clone(), from: from.clone(), to: to.clone(), replaces: vec![] });
    assert_eq!(g["links"].as_array().unwrap().len(), 4, "a link is added once");
    apply_graph_intent(&mut g, &EditorIntent::MoveNodes { graph: name.clone(), nodes: vec![4], delta: [5.0, -5.0] });
    assert_eq!(g["nodes"][3]["position"], json!([15.0, 15.0]));
    apply_graph_intent(&mut g, &EditorIntent::Disconnect { graph: name.clone(), link: GraphLink { from, to } });
    assert_eq!(g["links"].as_array().unwrap().len(), 3);
    apply_graph_intent(&mut g, &EditorIntent::DeleteNodes { graph: name.clone(), nodes: vec![2] });
    assert_eq!(g["nodes"].as_array().unwrap().len(), 3);
    assert_eq!(g["links"].as_array().unwrap().len(), 1, "links to a deleted node go with it");
    assert!(solidcraft_game_logic::Graph::from_json(&g.to_string()).is_ok(), "the edited file is still a graph");
    // Hostile files do not panic.
    for mut bad in [Value::Null, json!({"nodes": 3, "links": "x"}), json!([])] {
        apply_graph_intent(&mut bad, &EditorIntent::AddNode { graph: name.clone(), kind: "k".into(), position: [0.0, 0.0] });
        apply_graph_intent(&mut bad, &EditorIntent::DeleteNodes { graph: name.clone(), nodes: vec![1] });
    }
}

#[test]
fn the_game_view_runs_the_games_behaviours() {
    let mut h = Harness::new();
    starter(&mut h);
    h.app.game_ws.main = View::Game;
    let block = object(&h.app, "Block").transform.rotation;
    h.app.run("game.play", json!({})).unwrap();
    h.app.run("game.pause", json!({})).unwrap();
    h.app.run("game.step", json!({"steps": 30})).unwrap();
    h.frames(3);
    let run = h.app.game_ws.run.as_ref().expect("Play starts a run");
    assert!(run.errors.is_empty(), "{:?}", run.errors);
    assert_eq!(run.steps_done, 30);
    let turned = |name: &str| run.world.scene.objects.iter().find(|o| o.name == name).unwrap().transform.rotation;
    assert_ne!(turned("Block"), block, "the TypeScript behaviour turned the block");
    assert_ne!(turned("Ball"), object(&h.app, "Ball").transform.rotation, "the Logic Graph turned the ball");
    // The edited scene is untouched, and Stop ends the run.
    assert_eq!(object(&h.app, "Block").transform.rotation, block);
    h.app.run("game.stop", json!({})).unwrap();
    h.frames(2);
    assert!(h.app.game_ws.run.is_none());
}

#[test]
fn a_saved_script_reaches_the_next_run() {
    let mut h = Harness::new();
    starter(&mut h);
    h.app.game_ws.main = View::Object;
    h.app.game_ws.object_page = ObjectPage::Script;
    h.frames(2);
    let faster = solidcraft_engine::STARTER_SPIN_TS.replace("?? 1;", "?? 1;\n  self.state.edited = true;");
    h.app.game_ws.script.buffer = faster.clone();
    let at = crate::scenario::handle_at("game_editor.script.save");
    click(&mut h, "game_editor.script.save");
    assert_eq!(
        h.app.session.game().unwrap().files.get("scripts/spin.ts"),
        Some(&faster),
        "save at {at:?} (layer {:?}), path {:?}, dirty {}, saved is the edit {}, message {:?}",
        at.and_then(|p| h.ctx.layer_id_at(p)),
        h.app.game_ws.script.path,
        h.app.game_ws.script.dirty(),
        h.app.game_ws.script.saved == faster,
        h.app.game_ws.message
    );
    h.app.run("game.play", json!({})).unwrap();
    h.app.run("game.pause", json!({})).unwrap();
    h.app.run("game.step", json!({})).unwrap();
    h.frames(2);
    let run = h.app.game_ws.run.as_ref().unwrap();
    assert!(run.errors.is_empty(), "{:?}", run.errors);
    let block = object_id(&h.app, "Block");
    assert_eq!(run.scripts.ts_state(block, 0).and_then(|s| s.get("edited")), Some(&json!(true)));
}

#[test]
fn hostile_sessions_draw_without_panicking() {
    let mut h = Harness::new();
    h.app.home.open = false;
    // A scene with a parent loop, a missing parent, a huge and a non-finite collider.
    let json = r#"{"format":"solidcraft-game/1","name":"Bad","start_scene":"S","scenes":[{"name":"S","objects":[
        {"id":1,"name":"A","parent":2,"components":[{"type":"collider","shape":"box","half_extents":[1e30,1,1]}]},
        {"id":2,"name":"B","parent":1},
        {"id":3,"name":"C","parent":99,"components":[{"type":"collider","shape":"sphere","radius":-5}]},
        {"id":4,"name":"D","components":[{"type":"camera","near":0,"far":0}]}]}]}"#;
    if h.app.run("game.open", json!({"json": json})).is_ok() {
        for view in View::ALL {
            h.app.game_ws.main = view;
            h.frames(2);
        }
        h.app.run("game.play", json!({})).unwrap();
        h.frames(3);
    }
    assert_eq!(selected_after(&[ObjectId(1)], &[ObjectId(1), ObjectId(2)], SelectMode::Toggle), [ObjectId(2)]);
}

// ---- scene cameras ----

#[test]
fn the_scene_camera_lends_itself_to_the_shared_camera_path_and_back() {
    use crate::game_scene_camera::{from_view, grid_step, to_view};
    let mut cam = SceneCamera { pivot: [1.0, 2.0, 3.0], yaw: 0.7, pitch: -0.3, distance: 9.0, ..SceneCamera::default() };
    let before = cam.clone();
    let v = to_view(&cam);
    let (e, e2) = (v.eye(), cam.eye());
    assert!((e.x - e2[0]).abs() < 1e-9 && (e.y - e2[1]).abs() < 1e-9 && (e.z - e2[2]).abs() < 1e-9, "the design camera's eye is the scene camera's");
    from_view(&mut cam, &v);
    assert_eq!(cam, before);
    let mut far = v;
    far.distance = 18.0;
    from_view(&mut cam, &far);
    assert!((cam.distance - 18.0).abs() < 1e-9);
    far.distance = f64::NAN;
    from_view(&mut cam, &far);
    assert!((cam.distance - 18.0).abs() < 1e-9, "a broken camera back from the path changes nothing");
    assert_eq!(grid_step(1.0, 12.0), 1.0);
    assert_eq!(grid_step(1.0, 150.0), 10.0);
    assert_eq!(grid_step(1.0, 0.5), 0.1);
    assert_eq!(grid_step(f64::NAN, f64::INFINITY), 1.0);
}

#[test]
fn the_scene_view_orbits_pans_and_zooms_through_the_navigation_path() {
    let mut h = Harness::new();
    starter(&mut h);
    let view = crate::scenario::rect_of("game.scene.viewport").expect("the scene view");
    let c = view.center();
    let before = h.app.game_ws.camera.clone();
    h.call("ui.scroll", json!({"x": c.x, "y": c.y, "delta": 3}));
    h.frames(3);
    assert!((h.app.game_ws.camera.distance - before.distance).abs() > 1e-6, "the wheel dollies: {} → {}", before.distance, h.app.game_ws.camera.distance);
    let before = h.app.game_ws.camera.clone();
    h.call("ui.drag", json!({"x0": c.x, "y0": c.y, "x1": c.x + 80.0, "y1": c.y + 10.0, "button": "middle", "steps": 8}));
    h.frames(2);
    let after = h.app.game_ws.camera.clone();
    assert!(after != before, "a middle drag moves the view as the navigation preset says");
    assert!(after.check().is_ok());
}

#[test]
fn holding_the_secondary_button_flies_and_the_keys_move() {
    let mut h = Harness::new();
    starter(&mut h);
    let view = crate::scenario::rect_of("game.scene.viewport").expect("the scene view");
    let c = view.center();
    let eye = h.app.game_ws.camera.eye();
    let yaw = h.app.game_ws.camera.yaw;
    // Look: the eye stays where it is while the view turns.
    h.call("ui.drag", json!({"x0": c.x, "y0": c.y, "x1": c.x + 60.0, "y1": c.y, "button": "right", "steps": 6}));
    h.frames(2);
    let cam = h.app.game_ws.camera.clone();
    assert!((cam.yaw - yaw).abs() > 1e-3, "the view turned");
    let e2 = cam.eye();
    assert!((0..3).all(|k| (eye[k] - e2[k]).abs() < 1e-6), "a look keeps the eye: {eye:?} → {e2:?}");
    assert!(!h.app.game_ws.nav.flying, "letting go ends the flight");
    // With Fly navigation, W moves forward without the button.
    h.app.game_ws.camera_settings.navigation = solidcraft_game_editor::NavigationMode::Fly;
    h.call("ui.move", json!({"x": c.x, "y": c.y}));
    let before = h.app.game_ws.camera.eye();
    h.call("ui.key", json!({"key": "W", "pressed": true}));
    h.frames(5);
    h.call("ui.key", json!({"key": "W", "pressed": false}));
    h.frames(1);
    let after = h.app.game_ws.camera.eye();
    let f = h.app.game_ws.camera.forward();
    let moved = [after[0] - before[0], after[1] - before[1], after[2] - before[2]];
    assert!(moved[0] * f[0] + moved[1] * f[1] + moved[2] * f[2] > 1e-4, "W flies forward: {before:?} → {after:?}");
}

#[test]
fn the_axis_gizmo_snaps_the_view_and_switches_projection() {
    let mut h = Harness::new();
    starter(&mut h);
    click(&mut h, "game.scene.axis.z");
    let f = h.app.game_ws.camera.forward();
    assert!(f[2] < -0.99, "the Z end looks down from the top: {f:?}");
    click(&mut h, "game.scene.axis.-y");
    let f = h.app.game_ws.camera.forward();
    assert!(f[1] > 0.99, "-Y looks from the front toward +Y: {f:?}");
    click(&mut h, "game.scene.axis.x");
    assert!(h.app.game_ws.camera.forward()[0] < -0.99);
    assert!(matches!(h.app.game_ws.camera.projection, solidcraft_game_core::Projection::Perspective { .. }));
    click(&mut h, "game.scene.axis.projection");
    assert!(matches!(h.app.game_ws.camera.projection, solidcraft_game_core::Projection::Orthographic { .. }));
    assert_eq!(h.app.game_ws.camera_settings.projection, solidcraft_game_editor::CameraProjection::Orthographic, "the panel follows");
    click(&mut h, "game.scene.projection_label");
    assert!(matches!(h.app.game_ws.camera.projection, solidcraft_game_core::Projection::Perspective { .. }));
}

#[test]
fn bookmarks_keep_and_recall_views_and_f_frames_the_selection() {
    let mut h = Harness::new();
    starter(&mut h);
    let view = crate::scenario::rect_of("game.scene.viewport").expect("the scene view");
    h.call("ui.move", json!({"x": view.center().x, "y": view.center().y}));
    h.call("ui.key", json!({"key": "3", "ctrl": true}));
    h.frames(2);
    let kept = h.app.game_ws.nav.bookmarks[2].clone().expect("Ctrl+3 keeps the view");
    click(&mut h, "game.scene.axis.z");
    assert_ne!(h.app.game_ws.camera, kept);
    h.call("ui.move", json!({"x": view.center().x, "y": view.center().y}));
    h.call("ui.key", json!({"key": "3"}));
    h.frames(2);
    assert_eq!(h.app.game_ws.camera, kept, "3 goes back to it");
    click(&mut h, "game.scene.bookmark.keep");
    assert!(h.app.game_ws.nav.bookmarks[0].is_some(), "the panel keeps the view in the first free slot");
    // F frames the selected object.
    let ball = object_id(&h.app, "Ball");
    h.app.run("game.select", json!({"ids": [ball.0]})).unwrap();
    h.frames(2);
    h.call("ui.move", json!({"x": view.center().x, "y": view.center().y}));
    h.call("ui.key", json!({"key": "F"}));
    h.frames(2);
    let at = object(&h.app, "Ball").transform.translation;
    let p = h.app.game_ws.camera.pivot;
    assert!((0..3).all(|k| (p[k] - at[k]).abs() < 1e-6), "F puts the pivot on the ball: {p:?} vs {at:?}");
}

#[test]
fn piloting_a_camera_moves_it_with_the_view_in_one_undo_step() {
    let mut h = Harness::new();
    starter(&mut h);
    let cam = object_id(&h.app, "Camera");
    h.app.run("game.select", json!({"ids": [cam.0]})).unwrap();
    h.frames(2);
    assert!(crate::scenario::rect_of("game.scene.camera_preview").is_some(), "the selected camera is previewed");
    click(&mut h, "game.scene.pilot");
    let pilot = h.app.game_ws.nav.pilot.expect("piloting");
    assert_eq!(pilot.id, cam);
    let start = object(&h.app, "Camera").transform;
    let eye = h.app.game_ws.camera.eye();
    assert!((0..3).all(|k| (eye[k] - start.translation[k]).abs() < 1e-6), "the view jumps to the camera's eye");
    let view = crate::scenario::rect_of("game.scene.viewport").expect("the scene view");
    let c = view.center();
    h.call("ui.drag", json!({"x0": c.x, "y0": c.y, "x1": c.x + 50.0, "y1": c.y + 20.0, "button": "right", "steps": 6}));
    h.frames(3);
    let moved = object(&h.app, "Camera").transform;
    assert_ne!(moved.rotation, start.rotation, "the camera turned with the view");
    let fwd = solidcraft_game_core::camera_rig::camera_forward(moved.rotation);
    let f = h.app.game_ws.camera.forward();
    assert!((0..3).all(|k| (fwd[k] - f[k]).abs() < 1e-6), "it looks where the view looks");
    h.app.run("game.undo", json!({})).unwrap();
    h.frames(1);
    assert_eq!(object(&h.app, "Camera").transform, start, "one undo takes the whole gesture back");
    click(&mut h, "game.scene.pilot");
    assert!(h.app.game_ws.nav.pilot.is_none());
}

#[test]
fn the_game_view_runs_camera_rigs() {
    let mut h = Harness::new();
    starter(&mut h);
    let cam = object_id(&h.app, "Camera");
    let mut rig = solidcraft_game_core::RigKind::Orbit.behaviour();
    rig.properties.insert("target".into(), json!("Block"));
    rig.properties.insert("auto_rotate".into(), json!(2.0));
    let component = serde_json::to_value(Component::Behaviour(rig)).unwrap();
    h.app.run("game.component.set", json!({"id": cam.0, "component": component})).unwrap();
    h.frames(1);
    h.app.game_ws.main = View::Game;
    h.app.run("game.play", json!({})).unwrap();
    h.app.run("game.pause", json!({})).unwrap();
    h.app.run("game.step", json!({"steps": 1})).unwrap();
    h.frames(3);
    let first = h.app.game_ws.run.as_ref().and_then(|r| r.world.scene.get(cam)).map(|o| o.transform.translation).unwrap();
    h.app.run("game.step", json!({"steps": 30})).unwrap();
    h.frames(3);
    let run = h.app.game_ws.run.as_ref().unwrap();
    let later = run.world.scene.get(cam).map(|o| o.transform.translation).unwrap();
    assert!(run.errors.is_empty(), "{:?}", run.errors);
    assert_ne!(first, later, "the orbit rig moves the game camera");
    assert_ne!(object(&h.app, "Camera").transform.translation, later, "the edited scene stays as it was");
}
