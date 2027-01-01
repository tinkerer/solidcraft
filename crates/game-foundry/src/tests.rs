use std::collections::BTreeSet;

use serde_json::{Map, Value, json};
use solidcraft_game_core::{Component, Game, ObjectId, System, World};
use solidcraft_game_erp::Qty;

use crate::config::{HUD_KIND, Kind, Rules, Side, UnitSpec};
use crate::economy::{Factory, build_factory_catalog};
use crate::sim::Order;
use crate::system::FoundrySystem;
use crate::view::View;

const GAME: &str = include_str!("../../../games/foundry-front/game.json");
const DT: f64 = 1.0 / 60.0;

fn world(scene: &str, seed: u64) -> World {
    let game = Game::from_json(GAME).unwrap();
    let mut w = World::with_seed(game, Some(scene), seed).unwrap();
    w.input.viewport = [1600.0, 900.0];
    w
}

fn run(w: &mut World, sys: &mut FoundrySystem, steps: u64) {
    for _ in 0..steps {
        w.step(&mut [sys as &mut dyn System], DT).unwrap();
        w.input.begin_frame();
    }
}

fn units() -> Vec<(Kind, String, UnitSpec)> {
    let game = Game::from_json(GAME).unwrap();
    let mut out = Vec::new();
    for p in &game.prefabs {
        for c in &p.objects[0].components {
            if let Component::Custom { kind, data } = c
                && kind == "ff_unit"
            {
                let s = UnitSpec::from_data(data).unwrap();
                out.push((s.kind, p.name.clone(), s));
            }
        }
    }
    out
}

#[test]
fn unit_boms_come_from_the_cad_assembly_trees() {
    let rules = Rules::default();
    let (cat, buildable) = build_factory_catalog(&rules, &units()).unwrap();
    let tank = &buildable[&Kind::Tank];
    assert_eq!(tank.item.as_str(), "light-tank");
    let x = cat.explode(&tank.item, Qty::ONE).unwrap();
    // Ten road wheels, each a tyre and a wheel, as in the CAD tree.
    let road = x.totals.iter().find(|(id, _)| id.as_str() == "road-wheel").map(|(_, q)| *q).unwrap();
    assert_eq!(road, Qty::units(10).unwrap());
    // Steel needed is the CAD steel mass plus 10 % offcuts.
    let steel = x.totals.iter().find(|(id, _)| id.as_str() == "mat-steel").map(|(_, q)| q.as_milli()).unwrap();
    assert!(steel > 9_000_000 && steel < 11_000_000, "steel {steel} g");
    assert!(buildable.contains_key(&Kind::Harvester));
}

#[test]
fn a_work_order_consumes_stock_takes_routing_time_and_reports_shortages() {
    let rules = Rules::default();
    let (cat, buildable) = build_factory_catalog(&rules, &units()).unwrap();
    let mut f = Factory::new(Side::Player, cat.clone(), buildable.clone(), &rules).unwrap();
    f.apply_power(100.0);
    let steel0 = f.on_hand("mat-steel");
    f.order(Kind::Tank).unwrap();
    assert_eq!(f.open_orders(Kind::Tank), 1);
    let done = f.run_until(1000).unwrap();
    assert!(done.is_empty(), "a tank takes longer than a second");
    let mut t = 1000;
    let mut got = Vec::new();
    while got.is_empty() && t < 300_000 {
        t += 1000;
        got = f.run_until(t).unwrap();
    }
    assert_eq!(got, vec![Kind::Tank]);
    assert!(t > 10_000, "routing time: done at {t} ms");
    assert!(f.on_hand("mat-steel") < steel0);
    assert!(f.on_hand("light-tank").is_zero(), "the tank rolled out of stock");

    // With no stock, the order waits and the HUD can say why.
    let empty = Rules { start_stock_kg: Default::default(), ..Rules::default() };
    let mut g = Factory::new(Side::Player, cat, buildable, &empty).unwrap();
    g.apply_power(100.0);
    g.order(Kind::Tank).unwrap();
    assert!(g.run_until(60_000).unwrap().is_empty());
    let short = g.shortages();
    assert!(short.iter().any(|s| s.item.as_str() == "mat-steel" && s.available.is_zero()), "{short:?}");
    // Refining ore fills the shortage and the tank gets built.
    g.refine(40_000.0).unwrap();
    let mut done = Vec::new();
    for k in 2..300 {
        done.extend(g.run_until(60_000 + k * 1000).unwrap());
    }
    assert_eq!(done, vec![Kind::Tank]);
}

#[test]
fn power_limits_the_running_machines() {
    let rules = Rules::default();
    let (cat, buildable) = build_factory_catalog(&rules, &units()).unwrap();
    let mut f = Factory::new(Side::Player, cat, buildable, &rules).unwrap();
    f.apply_power(14.0);
    assert_eq!((f.fab_on, f.asm_on), (2, 2));
    f.apply_power(4.0);
    assert_eq!((f.fab_on, f.asm_on), (1, 0));
    f.apply_power(0.0);
    assert_eq!((f.fab_on, f.asm_on), (0, 0));
    // With no power nothing is made.
    f.order(Kind::Harvester).unwrap();
    assert!(f.run_until(600_000).unwrap().is_empty());
    assert!(f.econ.work_centres.values().all(|w| w.busy_ms == 0));
    f.apply_power(100.0);
    assert_eq!((f.fab_on, f.asm_on), (3, 2));
    // The starting stock is a little short of a harvester's steel: refine a hopper or two.
    f.refine(20_000.0).unwrap();
    let mut done = Vec::new();
    for k in 1..300 {
        done.extend(f.run_until(600_000 + k * 1000).unwrap());
    }
    assert_eq!(done, vec![Kind::Harvester]);
}

#[test]
fn the_camera_picks_the_ground_and_projects_back() {
    let w = world("skirmish", 1);
    let v = View::of_world(&w).unwrap();
    let centre = v.ground_at([0.5, 0.5]).unwrap();
    assert!((centre[0] + 140.0).abs() < 1e-3 && centre[1].abs() < 1e-3, "{centre:?}");
    for p in [[0.1, 0.2], [0.9, 0.7], [0.5, 0.95]] {
        let g = v.ground_at(p).unwrap();
        let s = v.screen_of([g[0], g[1], 0.0]);
        assert!((s[0] - p[0]).abs() < 1e-9 && (s[1] - p[1]).abs() < 1e-9, "{p:?} -> {g:?} -> {s:?}");
    }
}

fn player_tanks(sys: &FoundrySystem) -> Vec<ObjectId> {
    sys.front().unwrap().entities.values().filter(|e| e.side() == Side::Player && e.kind() == Kind::Tank).map(|e| e.obj).collect()
}

#[test]
fn box_select_and_right_click_orders() {
    let mut w = world("skirmish", 3);
    let mut sys = FoundrySystem::new();
    run(&mut w, &mut sys, 1);
    let v = View::of_world(&w).unwrap();
    let tanks = player_tanks(&sys);
    assert_eq!(tanks.len(), 2);
    // A box around both tanks (and nothing else of ours).
    let pos: Vec<[f64; 2]> = tanks.iter().map(|t| sys.front().unwrap().entities[t].pos).collect();
    let c = [(pos[0][0] + pos[1][0]) / 2.0, (pos[0][1] + pos[1][1]) / 2.0];
    let a = v.screen_of([c[0] - 6.0, c[1] - 14.0, 0.0]);
    let b = v.screen_of([c[0] + 6.0, c[1] + 14.0, 0.0]);
    w.input.pointer = [a[0].min(b[0]), a[1].min(b[1])];
    w.input.press("mouse:left");
    run(&mut w, &mut sys, 2);
    w.input.pointer = [a[0].max(b[0]), a[1].max(b[1])];
    run(&mut w, &mut sys, 2);
    // The HUD carries the selection box while dragging.
    let hud = w.scene.find("Command").unwrap().components.iter().find_map(|c| match c {
        Component::Custom { kind, data } if kind == HUD_KIND => Some(data.clone()),
        _ => None,
    });
    assert!(hud.unwrap()["box"].is_array());
    w.input.release("mouse:left");
    run(&mut w, &mut sys, 1);
    let sel: BTreeSet<ObjectId> = sys.front().unwrap().selected.clone();
    assert_eq!(sel, tanks.iter().copied().collect());
    // Each selected unit has a ring under it.
    let rings = w.scene.objects.iter().filter(|o| o.name == "Selection ring").count();
    assert_eq!(rings, 2);
    // Right click on open ground: move there.
    let goal = v.screen_of([-100.0, 0.0, 0.0]);
    w.input.pointer = goal;
    w.input.press("mouse:right");
    run(&mut w, &mut sys, 1);
    w.input.release("mouse:right");
    for t in &tanks {
        assert!(matches!(sys.front().unwrap().entities[t].order, Order::Move(_)));
    }
    let before = sys.front().unwrap().entities[&tanks[0]].pos;
    run(&mut w, &mut sys, 60);
    let after = sys.front().unwrap().entities[&tanks[0]].pos;
    assert!(after[0] > before[0] + 5.0, "{before:?} -> {after:?}");
    // The world object follows.
    let o = w.scene.get(tanks[0]).unwrap();
    assert!((o.transform.translation[0] - after[0]).abs() < 1e-9);
    // Right click on an enemy building: attack it.
    let enemy_factory = sys.front().unwrap().entities.values().find(|e| e.side() == Side::Enemy && e.kind() == Kind::Factory).unwrap().obj;
    let ep = sys.front().unwrap().entities[&enemy_factory].pos;
    let v = View::of_world(&w).unwrap();
    w.input.pointer = v.screen_of([ep[0], ep[1], 0.0]);
    w.input.press("mouse:right");
    run(&mut w, &mut sys, 1);
    w.input.release("mouse:right");
    assert_eq!(sys.front().unwrap().entities[&tanks[0]].order, Order::Attack(enemy_factory));
}

#[test]
fn keys_order_units_and_the_factory_rolls_them_out() {
    let mut w = world("skirmish", 5);
    let mut sys = FoundrySystem::new();
    run(&mut w, &mut sys, 1);
    w.input.press("key:T");
    run(&mut w, &mut sys, 1);
    w.input.release("key:T");
    let f = &sys.front().unwrap().factories[&Side::Player];
    assert_eq!(f.open_orders(Kind::Tank), 1);
    let before = player_tanks(&sys).len();
    run(&mut w, &mut sys, 60 * 90);
    assert!(player_tanks(&sys).len() > before, "a tank rolled out within 90 s");
    let spawned = w.scene.objects.iter().filter(|o| o.prefab.as_deref() == Some("Light tank") && o.parent.is_none()).count();
    assert!(spawned >= 1);
    // The HUD names the ERP state.
    let text = &sys.front().unwrap().hud;
    assert!(text.contains("Power") && text.contains("Stock:") && text.contains("Shortages"), "{text}");
}

#[test]
fn harvesters_bring_ore_to_the_refinery() {
    let mut w = world("skirmish", 7);
    let mut sys = FoundrySystem::new();
    run(&mut w, &mut sys, 1);
    // Harvesters start work on their own; send ours by hand too: select it and right-click a node.
    let (h, node) = {
        let ff = sys.front().unwrap();
        let h = ff.entities.values().find(|e| e.side() == Side::Player && e.kind() == Kind::Harvester).unwrap().obj;
        (h, ff.nearest_node(ff.entities[&h].pos).unwrap())
    };
    let ff = sys.front_mut().unwrap();
    ff.set_selection(&mut w, [h].into_iter().collect());
    let np = ff.entities[&node].pos;
    ff.command(Side::Player, np);
    assert!(matches!(ff.entities[&h].order, Order::Harvest { .. }));
    run(&mut w, &mut sys, 60 * 60);
    let ff = sys.front().unwrap();
    assert!(ff.factories[&Side::Player].ore_refined_kg >= 6000.0, "{}", ff.factories[&Side::Player].ore_refined_kg);
    assert!(ff.entities[&node].ore_kg < 250_000.0);
}

fn fingerprint(sys: &FoundrySystem) -> (Vec<u64>, Vec<(u64, i64, i64)>) {
    let ff = sys.front().unwrap();
    let sums = ff.factories.values().map(|f| f.econ.checksum()).collect();
    let pos = ff.entities.values().map(|e| (e.obj.0, (e.pos[0] * 1e6) as i64, (e.hp * 1e3) as i64)).collect();
    (sums, pos)
}

#[test]
fn an_ai_match_is_deterministic_and_plays_out() {
    let mut a = world("demo", 42);
    let mut b = world("demo", 42);
    let (mut sa, mut sb) = (FoundrySystem::new(), FoundrySystem::new());
    run(&mut a, &mut sa, 60 * 240);
    run(&mut b, &mut sb, 60 * 240);
    assert_eq!(fingerprint(&sa), fingerprint(&sb));
    let ff = sa.front().unwrap();
    for side in [Side::Player, Side::Enemy] {
        let f = &ff.factories[&side];
        assert!(f.built.values().sum::<u32>() >= 2, "{side:?} built {:?}", f.built);
        assert!(f.ore_refined_kg > 0.0);
    }
    assert!(ff.stats.shots.values().sum::<u64>() > 0, "the armies met");
    let report = crate::report::match_report(ff, 42, 60 * 240, 40);
    assert!(report.contains("Bills of materials") && report.contains("Light tank"));
}

#[test]
fn hostile_properties_and_unit_data_never_panic() {
    let junk = [
        json!(null),
        json!({}),
        json!({"kind": 3}),
        json!({"kind": "tank", "hp": "lots", "speed": -1e308, "range": f64::MAX, "erp": {"name": 7}}),
        json!({"kind": "node", "ore_kg": -5, "radius": 1e300}),
    ];
    for j in &junk {
        if let Some(s) = UnitSpec::from_data(j) {
            assert!(s.hp >= 1.0 && s.radius.is_finite() && s.speed >= 0.0);
        }
    }
    let mut p = Map::new();
    p.insert("fab_machines".into(), json!(-4));
    p.insert("start_stock_kg".into(), json!({"mat-steel": 1e300, "x": "y"}));
    p.insert("assay_permille".into(), json!([1, 2]));
    p.insert("hud_every".into(), json!(0));
    p.insert("ai_period".into(), Value::Null);
    let r = Rules::from_properties(&p);
    assert!(r.fab_machines >= 1 && r.hud_every >= 1 && r.ai_period > 0.0);
    // A game whose Command has junk rules still runs.
    let mut w = world("skirmish", 9);
    if let Some(o) = w.scene.objects.iter_mut().find(|o| o.name == "Command")
        && let Some(Component::Behaviour(b)) = o.components.first_mut()
    {
        b.properties = p;
    }
    let mut sys = FoundrySystem::new();
    run(&mut w, &mut sys, 120);
}

fn camera(w: &World) -> ([f64; 2], f64) {
    let v = View::of_world(w).unwrap();
    (v.ground_at([0.5, 0.5]).unwrap(), v.half_height)
}

#[test]
fn the_camera_pans_with_keys_and_the_edge_and_zooms_with_the_wheel() {
    let mut w = world("skirmish", 11);
    let mut sys = FoundrySystem::new();
    // The host starts the pointer at the corner: no edge scrolling until it moves.
    w.input.pointer = [0.0, 0.0];
    run(&mut w, &mut sys, 30);
    let (c0, h0) = camera(&w);
    assert!((c0[0] + 140.0).abs() < 1e-3 && c0[1].abs() < 1e-3, "{c0:?}");
    w.input.press("key:D");
    run(&mut w, &mut sys, 30);
    w.input.release("key:D");
    let (c1, _) = camera(&w);
    assert!(c1[0] > c0[0] + 10.0 && (c1[1] - c0[1]).abs() < 1e-6, "{c0:?} -> {c1:?}");
    // The pointer at the top edge scrolls north.
    w.input.pointer = [0.5, 0.001];
    run(&mut w, &mut sys, 30);
    let (c2, _) = camera(&w);
    assert!(c2[1] > c1[1] + 10.0, "{c1:?} -> {c2:?}");
    w.input.pointer = [0.5, 0.5];
    w.input.press("mouse:wheel_up");
    w.input.release("mouse:wheel_up");
    run(&mut w, &mut sys, 1);
    let (_, h1) = camera(&w);
    assert!(h1 < h0 * 0.9, "{h0} -> {h1}");
    // Zoom stays in its limits.
    w.input.press("key:Q");
    run(&mut w, &mut sys, 600);
    let (_, h2) = camera(&w);
    assert!((h2 - 170.0).abs() < 1e-9, "{h2}");
}
