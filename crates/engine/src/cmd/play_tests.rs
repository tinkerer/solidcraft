//! Play mode against answers known by hand: a block that falls onto a slab and rests, a floor
//! under a design with no ground, a hinge that swings, is held and driven, a part carried by its
//! grab, a point sent somewhere by a powered joint, and what ends play.

use cad_geom::det::DetMath;
use serde_json::Value;
use solidcraft_derive::json;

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

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap_or_else(|| panic!("not a number: {v}"))
}

/// A component with one box, grounded or not.
fn part(s: &mut Session, name: &str, grounded: bool, size: [f64; 3], corner: [f64; 3]) {
    run(s, "component.activate", json!({"component": "root"}));
    run(s, "component.create", json!({"name": name, "grounded": grounded}));
    run(s, "solid.box", json!({"length": size[0], "width": size[1], "height": size[2], "corner": corner}));
}

/// A grounded slab 200 × 200 × 10 whose top is z = 0.
fn slab(s: &mut Session) {
    part(s, "Slab", true, [200.0, 200.0, 10.0], [-100.0, -100.0, -10.0]);
}

/// Where a played group's frame is now.
fn origin(s: &mut Session, group: usize) -> [f64; 3] {
    let state = run(s, "play.state", json!({}));
    let pose = &state["groups"][group];
    [0, 1, 2].map(|i| num(&pose["origin"][i]))
}

fn first_joint(s: &mut Session) -> Value {
    run(s, "play.state", json!({}))["joints"][0].clone()
}

#[test]
fn a_block_falls_onto_a_grounded_slab_and_the_design_is_untouched() {
    let mut s = Session::default();
    slab(&mut s);
    part(&mut s, "Block", false, [20.0; 3], [-10.0, -10.0, 50.0]);
    let setup = super::Setup::new(&s, &json!({})).unwrap();
    assert_eq!(setup.measure.len(), 1, "measure the moving block and retain the slab as collision geometry");
    let (doc, undo) = (s.doc.clone(), s.undo.len());
    assert!(refused(&mut s, "play.step", json!({})).contains("not playing"));
    let started = run(&mut s, "play.start", json!({}));
    assert_eq!(started["playing"], true);
    let panel = run(&mut s, "play.state", json!({"compact":true,"contacts":true}));
    assert!(panel.get("groups").is_none() && panel.get("touching").is_none());
    assert!(panel["contacts"].is_array());
    assert_eq!(started["floor"], false, "the slab is the ground");
    assert_eq!(started["groups"].as_array().map(Vec::len), Some(1));
    assert!(num(&started["groups"][0]["mass_kg"]) > 0.0, "{started}");
    assert_eq!(started["ignored_pairs"], json!([]));
    assert!(s.playing());

    // 0.05 s of free fall: g·t²/2 = 12.3 mm.
    let step = num(&started["step_s"]);
    let stepped = run(&mut s, "play.step", json!({"steps": (0.05 / step).round() as u32}));
    assert_eq!(stepped["moving"], true);
    let fallen = 60.0 - origin(&mut s, 0)[2];
    assert!((fallen - 12.3).abs() < 1.5, "fell {fallen} mm in {} s", stepped["time"]);
    // The view shows the block there: its occurrence's move, over the design.
    let block = s.doc.occurrences.iter().find(|o| o.name.starts_with("Block")).map(|o| o.id).unwrap();
    let shown = s.drag_moves().get(&block).copied().unwrap();
    assert!((shown[3][2] + fallen).abs() < 1e-6, "{shown:?}");

    run(&mut s, "play.step", json!({"steps": (1.0 / step).round() as u32}));
    let at = origin(&mut s, 0);
    assert!((at[2] - 10.0).abs() < 0.3 && at[0].abs() < 0.5 && at[1].abs() < 0.5, "rests on the slab: {at:?}");
    let state = run(&mut s, "play.state", json!({}));
    assert_eq!(state["touching"], json!([["Block:1", "ground"]]));

    let stopped = run(&mut s, "play.stop", json!({}));
    assert_eq!(stopped["playing"], false);
    assert!(!s.playing() && s.drag_moves().is_empty() && s.play_preview.is_none());
    assert!(std::sync::Arc::ptr_eq(&doc, &s.doc), "play replaced the document");
    assert_eq!(s.undo.len(), undo);
    assert_eq!(run(&mut s, "play.state", json!({})), json!({"playing": false}));
}

#[test]
fn assigned_material_controls_rebound_on_a_grounded_body() {
    let mut s = Session::default();
    slab(&mut s);
    let slab_body = s.model.state().bodies[0].name.clone();
    run(&mut s, "material.assign", json!({"bodies": slab_body, "material": "Steel"}));
    part(&mut s, "Block", false, [20.0; 3], [-10.0, -10.0, 100.0]);
    let block_body = s.model.state().bodies.last().unwrap().name.clone();
    run(&mut s, "material.assign", json!({"bodies": block_body, "material": "Aluminum"}));
    let height = |s: &mut Session, e| {
        let params = json!({"step": 0.001, "restitution": 0.0, "contact_materials": {"steel": {"restitution": e, "friction": 0.4}}});
        run(s, "play.start", params);
        run(s, "play.step", json!({"steps": 210}));
        let z = origin(s, 0)[2];
        run(s, "play.stop", json!({}));
        z
    };
    // From 100 mm, an effective restitution of 0.5 returns the box about 25 mm above the slab.
    assert!((height(&mut s, 0.0) - 10.0).abs() < 1.0);
    assert!((height(&mut s, 1.0) - 35.0).abs() < 4.0);
    assert!(refused(&mut s, "play.prepare", json!({"contact_materials":{"Steel":{"restitution":1.1,"friction":0.4}}})).contains("restitution"));
}

#[test]
fn a_design_with_no_ground_gets_a_floor_and_parts_land_on_each_other() {
    let mut s = Session::default();
    part(&mut s, "Lower", false, [40.0, 40.0, 20.0], [-20.0, -20.0, 0.0]);
    part(&mut s, "Upper", false, [20.0; 3], [-10.0, -10.0, 60.0]);
    let started = run(&mut s, "play.start", json!({}));
    assert_eq!(started["floor"], true);
    let step = num(&started["step_s"]);
    run(&mut s, "play.step", json!({"steps": (1.0 / step).round() as u32}));
    let (lower, upper) = (origin(&mut s, 0), origin(&mut s, 1));
    assert!((lower[2] - 10.0).abs() < 0.3, "the lower block stays on the floor through its lowest face: {lower:?}");
    assert!((upper[2] - 30.0).abs() < 0.5, "the upper block lands on it, 40 mm down: {upper:?}");
    // Bodies in the root component do not move: with only those, there is nothing to play.
    let mut bare = Session::default();
    run(&mut bare, "solid.box", json!({"length": 10, "width": 10, "height": 10}));
    assert!(refused(&mut bare, "play.start", json!({})).contains("component"));
}

/// A grounded post and a bar 10 × 10 × 100 hinged to it about Y at the origin, lying along +X.
fn hinged_bar() -> Session {
    let mut s = Session::default();
    part(&mut s, "Post", true, [10.0, 10.0, 10.0], [-5.0, 20.0, -5.0]);
    part(&mut s, "Bar", false, [100.0, 10.0, 10.0], [0.0, -5.0, -5.0]);
    run(
        &mut s,
        "joint.create",
        json!({"type": "revolute", "name": "Hinge", "flip": true,
               "a": {"occurrence": "Post", "point": [0, 0, 0], "z": [0, 1, 0]},
               "b": {"occurrence": "Bar", "point": [0, 0, 0], "z": [0, 1, 0]}}),
    );
    s
}

#[test]
fn a_hinge_swings_free_is_held_and_is_driven() {
    let mut s = hinged_bar();
    let started = run(&mut s, "play.start", json!({"floor": false}));
    assert_eq!(started["joints"][0]["name"], "Hinge");
    assert_eq!(started["joints"][0]["motors"], json!(["free"]));
    assert_eq!(started["joints"][0]["units"], json!(["deg"]));
    let step = num(&started["step_s"]);
    let steps = |seconds: f64| json!({"steps": (seconds / step).round() as u32});
    // Free, the level bar falls about +Y: a right-handed turn about Y takes +X down.
    run(&mut s, "play.step", steps(0.1));
    let fallen = num(&first_joint(&mut s)["values"][0]);
    assert!(fallen > 20.0 && fallen < 90.0, "swings down: {fallen}°");
    // Held where it is, it stays.
    let held = run(&mut s, "play.drive", json!({"joint": "Hinge", "hold": true}));
    assert_eq!(held["motor"], "hold");
    run(&mut s, "play.step", steps(0.5));
    let stays = num(&first_joint(&mut s)["values"][0]);
    assert!((stays - num(&held["value"])).abs() < 3.0, "held near {}: {stays}", held["value"]);
    // Sent to −30°, above level, at up to 90°/s.
    run(&mut s, "play.drive", json!({"joint": "Hinge", "value": -30, "max_rate": 90}));
    run(&mut s, "play.step", steps(2.5));
    let joint = first_joint(&mut s);
    assert!((num(&joint["values"][0]) + 30.0).abs() < 0.5, "{joint}");
    assert_eq!(joint["motors"], json!(["hold"]));
    // Turned at 90°/s for a second.
    run(&mut s, "play.drive", json!({"joint": "Hinge", "rate": 90}));
    run(&mut s, "play.step", steps(1.0));
    assert!((num(&first_joint(&mut s)["values"][0]) - 60.0).abs() < 8.0, "{}", first_joint(&mut s));
    assert_eq!(run(&mut s, "play.drive", json!({"joint": "Hinge", "free": true}))["motor"], "free");

    assert!(refused(&mut s, "play.drive", json!({"joint": "Hinge"})).contains("one of"));
    assert!(refused(&mut s, "play.drive", json!({"joint": "Hinge", "value": 1, "rate": 1})).contains("one of"));
    assert!(refused(&mut s, "play.drive", json!({"joint": "Hinge", "hold": true, "index": 1})).contains("index"));
    assert!(refused(&mut s, "play.drive", json!({"joint": "Nope", "hold": true})).contains("Nope"));
    assert!(refused(&mut s, "play.step", json!({"steps": 1, "seconds": 0.1})).contains("not both"));
    assert!(refused(&mut s, "play.step", json!({"seconds": 5})).contains("0 to 1"));
}

#[test]
fn a_joint_named_as_powered_holds_from_the_start_and_reaches_for_a_point() {
    let mut s = hinged_bar();
    let started = run(&mut s, "play.start", json!({"floor": false, "powered": ["Hinge"]}));
    assert_eq!(started["joints"][0]["motors"], json!(["hold"]));
    let step = num(&started["step_s"]);
    run(&mut s, "play.step", json!({"steps": (0.5 / step).round() as u32}));
    assert!(num(&first_joint(&mut s)["values"][0]).abs() < 0.5, "held level against gravity: {}", first_joint(&mut s));
    // The bar's tip, sent straight up the hinge's circle: the hinge turns −90° about Y.
    let reached = run(&mut s, "play.reach", json!({"occurrence": "Bar", "point": [100, 0, 0], "to": [0, 0, 100]}));
    assert_eq!(reached["reached"], true, "{reached}");
    assert!((num(&reached["targets"][0]["values"][0]) + 90.0).abs() < 1.0, "{reached}");
    run(&mut s, "play.step", json!({"steps": (3.0 / step).round() as u32}));
    assert!((num(&first_joint(&mut s)["values"][0]) + 90.0).abs() < 1.0, "{}", first_joint(&mut s));
    // The same point again, by no `point`: half way back down.
    assert!(refused(&mut s, "play.reach", json!({"occurrence": "Post", "to": [0, 0, 0]})).contains("first time"));
    let again = run(&mut s, "play.reach", json!({"occurrence": "Bar", "to": [100, 0, 100]}));
    assert!((num(&again["targets"][0]["values"][0]) + 45.0).abs() < 1.0, "{again}");
    // With no powered joint there is nothing to reach with.
    run(&mut s, "play.drive", json!({"joint": "Hinge", "free": true}));
    assert!(refused(&mut s, "play.reach", json!({"occurrence": "Bar", "point": [0, 0, 100], "to": [100, 0, 0]})).contains("powered"));
}

#[test]
fn a_grabbed_part_is_carried_and_dropped() {
    let mut s = Session::default();
    slab(&mut s);
    part(&mut s, "Block", false, [20.0; 3], [-10.0, -10.0, 0.0]);
    let started = run(&mut s, "play.start", json!({}));
    let step = num(&started["step_s"]);
    assert!(refused(&mut s, "play.drag", json!({"to": [0, 0, 0]})).contains("nothing is held"));
    assert!(refused(&mut s, "play.grab", json!({"occurrence": "Slab", "point": [0, 0, 0]})).contains("does not move"));
    let held = run(&mut s, "play.grab", json!({"occurrence": "Block", "point": [0, 0, 10]}));
    assert_eq!(held["held"], true);
    run(&mut s, "play.drag", json!({"to": [50, 0, 60]}));
    run(&mut s, "play.step", json!({"steps": (1.0 / step).round() as u32}));
    let at = origin(&mut s, 0);
    // The spring carries the weight with a sag of g/ω² = 16 mm.
    assert!((at[0] - 50.0).abs() < 3.0 && at[2] > 25.0 && at[2] < 55.0, "carried by its top face's centre: {at:?}");
    assert_eq!(run(&mut s, "play.release", json!({}))["held"], false);
    run(&mut s, "play.step", json!({"steps": (1.0 / step).round() as u32}));
    let at = origin(&mut s, 0);
    assert!((at[2] - 10.0).abs() < 0.5 && (at[0] - 50.0).abs() < 10.0, "dropped back on the slab: {at:?}");
}

#[test]
fn a_change_to_the_design_ends_play() {
    let mut s = Session::default();
    slab(&mut s);
    part(&mut s, "Block", false, [20.0; 3], [-10.0, -10.0, 50.0]);
    run(&mut s, "play.start", json!({}));
    run(&mut s, "play.step", json!({"seconds": 0.02}));
    assert!(!s.drag_moves().is_empty());
    run(&mut s, "solid.box", json!({"length": 5, "width": 5, "height": 5, "corner": [80, 80, 80]}));
    assert!(!s.playing() && s.drag_moves().is_empty(), "the edited design is shown as designed");
    assert!(refused(&mut s, "play.step", json!({})).contains("not playing"));
    // Starting again plays the design as it is now; starting twice starts over.
    let again = run(&mut s, "play.start", json!({}));
    assert_eq!(again["playing"], true);
    run(&mut s, "play.step", json!({"seconds": 0.02}));
    run(&mut s, "play.start", json!({"gravity": [0, 0, 0]}));
    let before = origin(&mut s, 0);
    run(&mut s, "play.step", json!({"seconds": 0.05}));
    assert!((origin(&mut s, 0)[2] - before[2]).abs() < 1e-3, "no gravity, no fall");
    assert!(refused(&mut s, "play.start", json!({"friction": -1})).contains("friction"));
    assert!(refused(&mut s, "play.start", json!({"gravity": [0, 0, 1e300]})).contains("gravity"));
    assert!(refused(&mut s, "play.start", json!({"powered": ["Nope"]})).contains("Nope"));
}

#[test]
fn the_falling_shapes_example_drops_collides_and_settles_on_its_ground() {
    let mut s = Session::default();
    s.run_script(&serde_json::from_str(include_str!("../../../../examples/play-falling-shapes.json")).unwrap()).unwrap();
    let started = run(&mut s, "play.start", json!({}));
    assert_eq!(started["groups"].as_array().map(Vec::len), Some(9), "{started}");
    assert_eq!(started["floor"], false, "the example's own ground catches the shapes");
    assert_eq!(started["ignored_pairs"], json!([]));
    let before: Vec<[f64; 3]> = (0..9).map(|g| origin(&mut s, g)).collect();
    let step = num(&started["step_s"]);
    let mut met = std::collections::BTreeSet::new();
    for _ in 0..40 {
        run(&mut s, "play.step", json!({"steps": (0.1 / step).round() as u32}));
        let state = run(&mut s, "play.state", json!({}));
        for pair in state["touching"].as_array().into_iter().flatten() {
            if pair[1] != "ground" {
                met.insert(pair.to_string());
            }
        }
    }
    assert!(met.len() >= 3, "shapes hit each other on the way down: {met:?}");
    for (group, start) in before.iter().enumerate() {
        let at = origin(&mut s, group);
        // Each fell, and lies on the ground (top at z = 0) inside the walls and the slab's ends.
        assert!(at[2] < start[2] - 50.0 && at[2] > 15.0 && at[2] < 130.0, "group {group}: {start:?} to {at:?}");
        assert!(at[0].abs() < 330.0 && at[1].abs() < 260.0, "group {group} left the ground: {at:?}");
    }
}

/// Shapes with hollows: the rings, which move, fall over the pegs of the fixed ground (their
/// convex pieces keep the hole a single hull would fill) and the balls fall into the cup, which
/// moves too (its pieces keep the hollow): none rests on a lid that is not there.
#[test]
fn the_concave_shapes_example_drops_rings_over_pegs_and_balls_into_the_cup() {
    let mut s = Session::default();
    s.run_script(&serde_json::from_str(include_str!("../../../../examples/play-concave-shapes.json")).unwrap()).unwrap();
    let started = run(&mut s, "play.start", json!({}));
    assert_eq!(started["groups"].as_array().map(Vec::len), Some(6), "{started}");
    let step = num(&started["step_s"]);
    for _ in 0..50 {
        run(&mut s, "play.step", json!({"steps": (0.1 / step).round() as u32}));
    }
    // Rings A and B (groups 0 and 1) lie flat on the ground (their tube 9 mm round) round their pegs.
    for (group, peg) in [(0, [-170.0, -80.0]), (1, [-170.0, 90.0])] {
        let at = origin(&mut s, group);
        assert!(at[2] < 15.0, "ring {group} rests on its peg's top or the ring's hull: {at:?}");
        assert!((at[0] - peg[0]).det_hypot(at[1] - peg[1]) < 31.0, "ring {group} is round its peg: {at:?}");
    }
    // The balls (groups 3 to 5) are inside the cup (group 2): below its rim (80) and within its
    // hollow (radius 45), the lowest on its floor (10) .
    let cup = origin(&mut s, 2);
    let mut lowest = f64::INFINITY;
    for ball in 3..6 {
        let at = origin(&mut s, ball);
        assert!(at[2] < 80.0 - 10.0, "ball {ball} rests on the cup's rim or a lid: {at:?}");
        assert!((at[0] - cup[0]).det_hypot(at[1] - cup[1]) < 45.0 - 10.0, "ball {ball} is in the cup ({cup:?}): {at:?}");
        lowest = lowest.min(at[2]);
    }
    assert!((lowest - 26.0).abs() < 4.0, "a ball lies on the cup's floor: {lowest}");
}

/// Both report recipes play exactly the same cup. A hull spans the rim, so a
/// ball that is still above the base must be above the top of the cup. The
/// pieces expose the floor inside the cup, 10 mm above its base.
#[test]
fn contact_replays_locate_impacts_with_each_collider_fit() {
    let mut s = Session::default();
    s.run_script(&serde_json::from_str(include_str!("../../../../examples/play-concave-shapes.json")).unwrap()).unwrap();
    for (recipe, hollow) in [
        (include_str!("../../../../examples/play-convex-contacts.json"), false),
        (include_str!("../../../../examples/play-concave-contacts.json"), true),
    ] {
        let replies = s.run_script(&serde_json::from_str(recipe).unwrap()).unwrap();
        let state = &replies[4];
        assert!((num(&state["time"]) - 2.0).abs() < 1e-8);
        let contacts = state["contacts"].as_array().unwrap();
        let peak = contacts.iter().max_by(|a, b| num(&a["peak_n"]).total_cmp(&num(&b["peak_n"]))).unwrap();
        assert!(num(&peak["peak_n"]) > 0.0);
        assert!((num(&peak["peak_mpa"]) * 100.0 - num(&peak["peak_n"])).abs() < 1e-6);
        assert!(num(&peak["peak_time"]) <= num(&state["time"]));
        assert_eq!(peak["local_mm"].as_array().unwrap().len(), 3);
        assert_eq!(peak["world_mm"].as_array().unwrap().len(), 3);

        let cup = &state["groups"][2]["origin"];
        for ball in &state["groups"].as_array().unwrap()[3..6] {
            let at = &ball["origin"];
            let within_opening = (num(&at[0]) - num(&cup[0])).det_hypot(num(&at[1]) - num(&cup[1])) < 45.0;
            let inside = within_opening && (20.0..75.0).contains(&num(&at[2]));
            assert_eq!(inside, hollow, "ball at {at}, cup at {cup}");
        }
        assert!(!s.playing());
    }
}

#[test]
fn the_concave_shapes_sample_is_the_example_recipe() {
    let recipe: Value = serde_json::from_str(include_str!("../../../../examples/play-concave-shapes.json")).unwrap();
    let steps: Vec<Value> = recipe["commands"].as_array().unwrap().iter().filter(|step| step["command"] != "file.new").cloned().collect();
    let sample = crate::sample::samples().into_iter().find(|sample| sample.name == "Concave Shapes").unwrap();
    assert_eq!((sample.script)()["commands"], Value::Array(steps));
}

#[test]
fn the_falling_shapes_sample_is_the_example_recipe() {
    let recipe: Value = serde_json::from_str(include_str!("../../../../examples/play-falling-shapes.json")).unwrap();
    let steps: Vec<Value> = recipe["commands"].as_array().unwrap().iter().filter(|step| step["command"] != "file.new").cloned().collect();
    let sample = crate::sample::samples().into_iter().find(|sample| sample.name == "Falling Shapes").unwrap();
    assert_eq!((sample.script)()["commands"], Value::Array(steps));
}

#[test]
fn play_prepared_a_little_a_call_starts_as_play_started_at_once() {
    let script: Value = serde_json::from_str(include_str!("../../../../examples/play-falling-shapes.json")).unwrap();
    let mut at_once = Session::default();
    at_once.run_script(&script).unwrap();
    let mut whole = run(&mut at_once, "play.start", json!({"friction": 0.4}));

    let mut s = Session::default();
    s.run_script(&script).unwrap();
    let mut calls = 0;
    let mut last = 0;
    loop {
        let prepared = run(&mut s, "play.prepare", json!({"friction": 0.4, "work": 300}));
        let (done, total) = (prepared["done"].as_u64().unwrap(), prepared["total"].as_u64().unwrap());
        assert!(done >= last && done <= total, "{prepared}");
        assert!(prepared["completed"].as_u64().unwrap() <= prepared["count"].as_u64().unwrap());
        assert!(matches!(prepared["phase"].as_str(), Some("mass" | "mesh" | "joints" | "colliders" | "install" | "contacts" | "restore" | "ready")));
        last = done;
        calls += 1;
        assert!(calls < 500, "never ready: {prepared}");
        if prepared["ready"] == true {
            assert_eq!(done, total);
            break;
        }
    }
    assert!(calls > 5, "300 triangles a call takes many calls: {calls}");
    assert!(!s.playing(), "preparing starts nothing");
    let mut started = run(&mut s, "play.start", json!({"friction": 0.4, "game": true}));
    assert!(s.play_view().game);
    assert_eq!(started["prepared"], true, "play.start takes what was prepared");
    assert_eq!(whole["prepared"], false);
    for reply in [&mut started, &mut whole] {
        reply.as_object_mut().unwrap().remove("prepared");
    }
    assert_eq!(started, whole);
    // Other parameters, or a changed design, are prepared from the start.
    run(&mut s, "play.stop", json!({}));
    assert_eq!(run(&mut s, "play.prepare", json!({"friction": 0.4, "work": 300}))["ready"], false);
    for _ in 0..500 {
        if run(&mut s, "play.prepare", json!({"friction": 0.9, "work": 100000000}))["ready"] == true {
            break;
        }
    }
    assert_eq!(run(&mut s, "play.start", json!({"friction":0.9}))["prepared"], true);
    assert!(refused(&mut s, "play.prepare", json!({"work": 0})).contains("work"));
    assert!(refused(&mut s, "play.prepare", json!({"friction": -1})).contains("friction"));
}

#[test]
fn baked_assembly_skips_measurement_after_reopening_and_refuses_stale_or_damaged_mass() {
    let mut session = Session::default();
    for i in 0..16 {
        part(&mut session, &format!("Part{i}"), false, [5.0; 3], [10.0 * f64::from(i), 0.0, 0.0]);
    }
    let cold = run(&mut session, "play.prepare", json!({"work":1}));
    assert_eq!(cold["phase"], "mass");
    let initial = run(&mut session, "play.start", json!({}));
    run(&mut session, "play.stop", json!({}));
    let saved = solidcraft_io::write_design_container(&session.doc).unwrap();
    let doc = solidcraft_io::read_design(&saved).unwrap();
    assert!(doc.play_mass_table.get().is_some() && doc.play_world.get().is_some());
    let mut reopened = Session::new(doc.clone());
    let warm = run(&mut reopened, "play.prepare", json!({"work":1}));
    assert!(matches!(warm["phase"].as_str(), Some("restore" | "ready")), "{warm}");
    let restored = run(&mut reopened, "play.start", json!({}));
    assert_eq!(initial["groups"], restored["groups"]);
    run(&mut reopened, "play.stop", json!({}));
    part(&mut reopened, "Added", false, [7.0; 3], [180.0, 0.0, 0.0]);
    assert_eq!(run(&mut reopened, "play.prepare", json!({"work":1}))["phase"], "mass");
    let broken_world = doc.clone();
    let mut world_bytes = broken_world.play_world.get().unwrap().as_bytes().to_vec();
    *world_bytes.last_mut().unwrap() ^= 1;
    broken_world.play_world.set(Some(world_bytes.into()));
    let mut rebuilt = Session::new(broken_world);
    assert_eq!(run(&mut rebuilt, "play.prepare", json!({"work":1}))["phase"], "mesh");
    assert_eq!(run(&mut rebuilt, "play.start", json!({}))["groups"], initial["groups"]);
    let damaged = doc;
    let mut bytes = damaged.play_mass_table.get().unwrap().as_bytes().to_vec();
    *bytes.last_mut().unwrap() ^= 1;
    damaged.play_mass_table.set(Some(bytes.into()));
    assert_eq!(run(&mut Session::new(damaged), "play.prepare", json!({"work":1}))["phase"], "mass");
}
