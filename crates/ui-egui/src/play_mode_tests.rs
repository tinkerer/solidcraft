use super::*;
use cad_geom::det::DetMath;

/// Play from the window is prepared over several frames, a little each, and then starts: the
/// frames in between (which redraw, and may hand the session a new document to hold) must not
/// start the preparation over.
#[test]
fn play_from_the_window_is_prepared_over_frames_then_starts() {
    let mut h = crate::scenario::Harness::new();
    let script: Value = serde_json::from_str(include_str!("../../../examples/play-falling-shapes.json")).unwrap();
    h.app.session.run_script(&script).unwrap();
    h.frames(2);
    h.app.start("play.start");
    // The least a frame does, so that this small design takes several.
    if let Some(preparing) = h.app.viewport.play.preparing.as_mut() {
        preparing.work = *WORK.start();
    }
    assert!(h.app.viewport.play.preparing.is_some() && !playing(&h.app), "Play from the window prepares first");
    let mut frames = 0;
    let mut last = 0;
    while h.app.viewport.play.preparing.is_some() {
        h.frame();
        frames += 1;
        if let Some(preparing) = &h.app.viewport.play.preparing {
            assert!(preparing.done >= last, "preparing went back from {last} to {}", preparing.done);
            last = preparing.done;
        }
        assert!(frames < 200, "never ready: {last}");
    }
    assert!(frames > 1, "prepared in {frames} frames");
    assert!(playing(&h.app), "started once prepared");
    assert!(h.app.viewport.play.prepared, "the start took what the frames prepared, not doing it again in one frame");
    let _ = std::sync::Arc::make_mut(&mut h.app.session.doc);
    h.app.session.execute("play.view", &json!({"game":true,"lod_px":4.0,"contact_map":true})).unwrap();
    h.frames(3);
    assert!(h.app.session.play_view().game);
    assert!(h.app.session.execute("play.state", &json!({"contacts":true})).unwrap()["contacts"].is_array());
    // Clicking the preparation panel’s Cancel button returns to editing.
    h.app.session.execute("play.stop", &json!({})).unwrap();
    h.frames(1);
    h.app.start("play.start");
    if let Some(p) = h.app.viewport.play.preparing.as_mut() {
        p.work = *WORK.start();
    }
    h.frames(2);
    let at = crate::scenario::handle_at("play_cancel").unwrap();
    h.app.synthetic.push(egui::Event::PointerMoved(at));
    h.frame();
    h.call("ui.click", json!({"x": at.x, "y": at.y}));
    h.frames(3);
    assert!(!playing(&h.app) && h.app.viewport.play.preparing.is_none());
}

#[test]
fn editor_play_uses_gpu_placements_from_the_first_upload() {
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    h.app.run("component.create", json!({"name":"Block","grounded":false})).unwrap();
    h.app.run("solid.box", json!({"length":10,"width":10,"height":10})).unwrap();
    h.app.run("play.start", json!({"floor":false})).unwrap();
    let rest = h.app.session.play_preview.as_ref().unwrap().world.clone();
    h.app.viewport.gpu = Some(crate::gpu::GpuTarget {
        format: egui_wgpu::wgpu::TextureFormat::Rgba8Unorm,
        depth: None,
        samples: 1,
        tess: false,
        oit: false,
        edges: false,
    });
    h.app.session.execute("play.step", &json!({"steps":5})).unwrap();
    // The first frame has no uploaded geometry yet. Its camera must still read
    // the rest world, then the renderer can move the uploaded body on the GPU.
    h.frames(3);
    assert!(std::sync::Arc::ptr_eq(&rest, &crate::open_meshing::shown_world(&h.app)));
    assert!(!crate::viewport::joint_motions::motions(&h.app).is_empty());
    assert!(h.app.session.cached_world_state().is_none());
}

#[test]
fn game_drags_move_a_body_and_leave_empty_space_unselected() {
    let mut h = crate::scenario::Harness::new();
    h.app.run("component.create", json!({"name":"Crate","grounded":false})).unwrap();
    h.app.run("solid.box", json!({"length":30,"width":30,"height":30,"corner":[-15,-15,0]})).unwrap();
    h.call("ui.view", json!({"view":"top"}));
    h.call("ui.view", json!({"view":"fit"}));
    h.app.run("play.start", json!({"gravity":[0,0,0],"floor":false})).unwrap();
    h.app.session.execute("play.view", &json!({"game":true})).unwrap();
    h.frames(3);
    let selection = h.app.session.selection.clone();
    let base_world = h.app.session.play_preview.as_ref().unwrap().world.clone();
    assert!(std::sync::Arc::ptr_eq(&base_world, &crate::open_meshing::still_world(&h.app)));
    let [x, y] = h.at(&json!({"world":[0,0,30]})).unwrap();
    let center = egui::pos2(x as f32, y as f32);
    let drag = |h: &mut crate::scenario::Harness, a, b, expect_grab| {
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        h.frame_with(vec![egui::Event::PointerMoved(a), button(a, true)]);
        h.frame_with(vec![egui::Event::PointerMoved(b)]);
        h.frame();
        assert_eq!(h.app.viewport.play.held.is_some(), expect_grab);
        assert!(h.app.viewport.boxsel.is_none());
        if expect_grab {
            h.app.session.execute("play.step", &json!({"steps":30})).unwrap();
            assert!(std::sync::Arc::ptr_eq(&base_world, &crate::open_meshing::still_world(&h.app)));
            let state = h.app.session.execute("play.state", &json!({})).unwrap();
            let origin = &state["groups"][0]["origin"];
            assert!(origin[0].as_f64().unwrap().det_hypot(origin[1].as_f64().unwrap()) > 0.1, "drag left the body at {origin}");
        }
        h.frame_with(vec![button(b, false)]);
        assert!(h.app.viewport.play.held.is_none());
        assert_eq!(h.app.session.selection, selection);
    };
    drag(&mut h, center, center + egui::vec2(30.0, 0.0), true);
    let rect = h.app.viewport.rect.unwrap();
    let proj = crate::viewport::projection(&h.app, rect);
    let (eye, along) = proj.ray(center);
    let (_, hit) = h.app.session.play_hit(eye, along).unwrap();
    h.app.preferences.navigation.zoom_to_cursor = true;
    let anchor = crate::navigation::zoom_anchor(&mut h.app, rect, Some(center), true).unwrap();
    assert!((anchor - hit).len() < 1e-6);
    assert!((crate::prefs::pivot_under(&h.app, &proj, center) - hit).len() < 1e-6);
    let empty = rect.left_bottom() + egui::vec2(35.0, -35.0);
    drag(&mut h, empty, center, false);
}

#[test]
fn loader_w_owns_the_key_even_with_an_editor_stop_shortcut() {
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    let session = &mut h.app.session;
    session.execute("component.create", &json!({"name":"Frame","grounded":true})).unwrap();
    session.execute("solid.box", &json!({"length":160,"width":30,"height":5})).unwrap();
    for (i, (name, ..)) in LOADER_AXES.iter().enumerate() {
        let part = format!("Moving{i}");
        let x = (i * 20) as f64;
        session.execute("component.activate", &json!({"component":"root"})).unwrap();
        session.execute("component.create", &json!({"name":part,"grounded":false})).unwrap();
        session.execute("solid.box", &json!({"length":8,"width":8,"height":8,"corner":[x,0,10]})).unwrap();
        session
            .execute(
                "joint.as_built",
                &json!({"type":"slider","a":"Frame","b":part,"name":name,
            "at":{"point":[x,0,10],"z":[1,0,0],"occurrence":part}}),
            )
            .unwrap();
    }
    session.execute("play.start", &json!({"game":true})).unwrap();
    crate::keymap::bind_at(&mut h.app, "play.stop", None, "W", true).unwrap();
    h.frames(2);
    h.call("ui.key", json!({"key":"W"}));
    h.frames(2);
    assert!(h.app.session.playing() && h.app.session.play_view().game);
}
