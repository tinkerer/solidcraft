//! Behaviours on a real world: TypeScript movers and spawners, Rust behaviours, runaway and failing
//! scripts.
// These run scripts, so only where craft-script builds QuickJS (its Cargo.toml lists the rest).
#![cfg(not(any(all(target_os = "windows", target_arch = "x86"), target_os = "freebsd")))]
use serde_json::{Map, Value as Json, json};
use solidcraft_game_core::{
    Behaviour as BehaviourComponent, BehaviourSource, Component, Game, GameError, GameEvent, GameObject, InputAction, InputBinding, ObjectId, Prefab,
    Scene, ScriptLanguage, System, Transform, World,
};

use super::*;

fn behaviour(language: ScriptLanguage, entry: &str, properties: Json) -> Component {
    let properties = match properties {
        Json::Object(m) => m,
        _ => Map::new(),
    };
    Component::Behaviour(BehaviourComponent { source: BehaviourSource::Script { language, entry: entry.into() }, properties, enabled: true })
}

fn ts(entry: &str, properties: Json) -> Component {
    behaviour(ScriptLanguage::TypeScript, entry, properties)
}

fn rs(entry: &str) -> Component {
    behaviour(ScriptLanguage::Rust, entry, json!({}))
}

/// A world of the given objects, a `bullet` prefab and a `move_x` action on A/D.
fn world(objects: Vec<GameObject>) -> World {
    let mut scene = Scene::new("main");
    for o in objects {
        if let Err(e) = scene.add(o) {
            panic!("{e}");
        }
    }
    let mut game = Game { start_scene: "main".into(), scenes: vec![scene], ..Game::default() };
    game.prefabs.push(Prefab { name: "bullet".into(), objects: vec![GameObject::new(ObjectId(1), "Bullet")] });
    game.input.actions.push(InputAction {
        name: "move_x".into(),
        positive: vec![InputBinding("key:D".into())],
        negative: vec![InputBinding("key:A".into())],
    });
    match World::new(game, None) {
        Ok(w) => w,
        Err(e) => panic!("{e}"),
    }
}

fn step(world: &mut World, system: &mut ScriptSystem, n: usize) {
    for _ in 0..n {
        let mut systems: [&mut dyn System; 1] = [system];
        if let Err(e) = world.step(&mut systems, 0.1) {
            panic!("step: {e}");
        }
    }
}

fn position(world: &World, id: u64) -> [f64; 3] {
    match world.scene.get(ObjectId(id)) {
        Some(o) => o.transform.translation,
        None => panic!("no object {id}"),
    }
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

const MOVER: &str = r#"
interface MoverState { steps: number }

export function onStart(self: Self) {
  self.state.steps = 0;
}

export function onStep(self: Self, dt: number) {
  const speed = (self.props.speed as number) ?? 1;
  const p = self.position;
  self.position = [p[0] + speed * dt + input.action("move_x"), p[1], p[2]];
  (self.state as any as MoverState).steps += 1;
}
"#;

#[test]
fn ts_mover_moves_its_object_and_keeps_state() {
    let mut w = world(vec![GameObject::new(ObjectId(1), "Paddle").with(ts("scripts/mover.ts", json!({"speed": 2.0})))]);
    let mut sys = ScriptSystem::new(BehaviourRegistry::new());
    sys.add_script("scripts/mover.ts", MOVER);
    step(&mut w, &mut sys, 5);
    assert!(sys.errors().is_empty(), "{:?}", sys.errors());
    assert!(close(position(&w, 1)[0], 1.0), "{:?}", position(&w, 1));
    assert_eq!(sys.ts_state(ObjectId(1), 0), Some(&json!({"steps": 5})));
    // Input reaches the script through its action.
    w.input.press("key:D");
    step(&mut w, &mut sys, 1);
    assert!(close(position(&w, 1)[0], 2.2), "{:?}", position(&w, 1));
}

#[test]
fn ts_entry_resolves_without_folder_or_extension() {
    let mut w = world(vec![GameObject::new(ObjectId(1), "Paddle").with(ts("mover", json!({})))]);
    let mut sys = ScriptSystem::new(BehaviourRegistry::new());
    sys.add_script("scripts/mover.ts", MOVER);
    step(&mut w, &mut sys, 1);
    assert!(sys.errors().is_empty(), "{:?}", sys.errors());
    assert!(close(position(&w, 1)[0], 0.1));
}

#[test]
fn typescript_only_leaves_rust_behaviours_to_another_system() {
    let mut w = world(vec![GameObject::new(ObjectId(1), "Paddle").with(rs("spin")).with(ts("mover", json!({})))]);
    let mut sys = ScriptSystem::new(BehaviourRegistry::new()).typescript_only();
    sys.add_script("scripts/mover.ts", MOVER);
    step(&mut w, &mut sys, 1);
    // No "no Rust behaviour is registered" error: the Rust component is someone else's.
    assert!(sys.errors().is_empty(), "{:?}", sys.errors());
    assert!(close(position(&w, 1)[0], 0.1));
}

const SPAWNER: &str = r#"
export function onStep(self: Self, dt: number) {
  const n = (self.state.n as number | undefined) ?? 0;
  if (n < 3) {
    const b = world.spawn("bullet", [n, 0, 1]);
    b.send("fired", { by: self.name });
    self.state.n = n + 1;
  }
  const bullets = world.findAll("bullet").length;
  self.state.seen = bullets;
  if (n === 3 && time.frame === 4) {
    world.despawn(world.find("Bullet")!);
  }
}
"#;

const BULLET: &str = r#"
export function onMessage(self: Self, name: string, data: Json, from: GameObject | null) {
  self.state.got = name;
  self.state.from = from ? from.name : null;
  self.state.by = (data as any).by;
}
"#;

#[test]
fn ts_spawner_spawns_despawns_and_messages_arrive() {
    let mut w = world(vec![GameObject::new(ObjectId(1), "Gun").with(ts("scripts/spawner.ts", json!({})))]);
    if let Some(p) = w.game.prefabs.first_mut()
        && let Some(o) = p.objects.first_mut()
    {
        o.tags.push("bullet".into());
        o.components.push(ts("scripts/bullet.ts", json!({})));
    }
    let mut sys = ScriptSystem::new(BehaviourRegistry::new());
    sys.add_script("scripts/spawner.ts", SPAWNER).add_script("scripts/bullet.ts", BULLET);
    step(&mut w, &mut sys, 3);
    assert!(sys.errors().is_empty(), "{:?}", sys.errors());
    let bullets: Vec<&GameObject> = w.scene.objects.iter().filter(|o| o.name == "Bullet").collect();
    assert_eq!(bullets.len(), 3);
    let spawned = w.events().iter().filter(|e| matches!(e, GameEvent::Spawned { prefab, .. } if prefab == "bullet")).count();
    assert_eq!(spawned, 3);
    // The first bullet got its message on the step after it was fired.
    let first = bullets[0].id;
    assert!(close(position(&w, first.0)[0], 0.0));
    assert_eq!(sys.ts_state(first, 0), Some(&json!({"got": "fired", "from": "Gun", "by": "Gun"})));
    step(&mut w, &mut sys, 2);
    assert_eq!(w.scene.objects.iter().filter(|o| o.name == "Bullet").count(), 2, "one bullet despawned on frame 4");
    assert!(sys.errors().is_empty(), "{:?}", sys.errors());
}

/// A Rust behaviour: spins its object and counts collisions, and asks for more ammunition by message.
#[derive(Default)]
struct Spinner {
    turns: u32,
    hits: u32,
}

impl Behaviour for Spinner {
    fn on_start(&mut self, ctx: &mut BehaviourCtx<'_>) -> Result<(), GameError> {
        let me = ctx.id();
        ctx.set_property("started", json!(true))?;
        ctx.send("hello", json!({"from": me.0}), None)
    }
    fn on_step(&mut self, ctx: &mut BehaviourCtx<'_>, dt: f64) -> Result<(), GameError> {
        self.turns += 1;
        let me = ctx.id();
        let mut t = ctx.transform(me)?;
        t.translation[2] += dt;
        ctx.set_transform(me, t)?;
        ctx.set_property("turns", json!(self.turns))
    }
    fn on_collision(&mut self, ctx: &mut BehaviourCtx<'_>, other: ObjectId, _impulse: f64) -> Result<(), GameError> {
        self.hits += 1;
        ctx.set_property("hits", json!(self.hits))?;
        ctx.apply_impulse(other, [0.0, 0.0, 5.0], None)
    }
}

#[test]
fn rust_behaviour_runs_by_registered_name() {
    let mut w = world(vec![GameObject::new(ObjectId(1), "Top").with(rs("spinner")), GameObject::new(ObjectId(2), "Wall")]);
    let mut reg = BehaviourRegistry::new();
    reg.register_default::<Spinner>("spinner");
    let mut sys = ScriptSystem::new(reg);
    step(&mut w, &mut sys, 3);
    w.emit(GameEvent::Collision { a: ObjectId(2), b: ObjectId(1), impulse: 1.0 });
    step(&mut w, &mut sys, 1);
    assert!(sys.errors().is_empty(), "{:?}", sys.errors());
    assert!(close(position(&w, 1)[2], 0.4));
    let props = match w.scene.get(ObjectId(1)).and_then(|o| o.component("behaviour")) {
        Some(Component::Behaviour(b)) => b.properties.clone(),
        other => panic!("{other:?}"),
    };
    assert_eq!(props.get("turns"), Some(&json!(4)));
    assert_eq!(props.get("hits"), Some(&json!(1)));
    assert_eq!(props.get("started"), Some(&json!(true)));
    let impulse =
        w.events().iter().any(|e| matches!(e, GameEvent::Message { name, data, .. } if name == IMPULSE_MESSAGE && data["target"] == json!(2)));
    assert!(impulse, "{:?}", w.events());
    assert!(w.events().iter().any(|e| matches!(e, GameEvent::Message { name, .. } if name == "hello")));
}

#[test]
fn unregistered_rust_behaviour_is_reported_once() {
    let mut w = world(vec![GameObject::new(ObjectId(1), "Top").with(rs("nope"))]);
    let mut sys = ScriptSystem::new(BehaviourRegistry::new());
    step(&mut w, &mut sys, 3);
    assert_eq!(sys.errors().len(), 1);
    assert!(sys.errors()[0].message.contains("no Rust behaviour"), "{}", sys.errors()[0]);
}

#[test]
fn rust_panic_is_an_error_not_a_crash() {
    struct Bad;
    impl Behaviour for Bad {
        #[allow(clippy::panic)]
        fn on_step(&mut self, _: &mut BehaviourCtx<'_>, _: f64) -> Result<(), GameError> {
            panic!("boom")
        }
    }
    let mut w = world(vec![GameObject::new(ObjectId(1), "A").with(rs("bad"))]);
    let mut reg = BehaviourRegistry::new();
    reg.register("bad", |_| Box::new(Bad));
    let mut sys = ScriptSystem::new(reg);
    step(&mut w, &mut sys, 2);
    assert_eq!(sys.errors().len(), 1);
    assert!(sys.errors()[0].message.contains("boom"));
    assert_eq!(w.frame, 2);
}

#[test]
fn ts_and_rust_exchange_messages() {
    const LISTENER: &str = r#"
export function onMessage(self: Self, name: string, data: Json) {
  if (name === "hello") { self.state.heard = data; world.send("reply", 7, world.find("Top")); }
}
"#;
    #[derive(Default)]
    struct Replied(bool);
    impl Behaviour for Replied {
        fn on_start(&mut self, ctx: &mut BehaviourCtx<'_>) -> Result<(), GameError> {
            ctx.send("hello", json!("hi"), None)
        }
        fn on_message(&mut self, ctx: &mut BehaviourCtx<'_>, name: &str, data: &Json, _: Option<ObjectId>) -> Result<(), GameError> {
            if name == "reply" {
                self.0 = true;
                ctx.set_property("reply", data.clone())?;
            }
            Ok(())
        }
    }
    let mut w = world(vec![
        GameObject::new(ObjectId(1), "Top").with(rs("replied")),
        GameObject::new(ObjectId(2), "Ear").with(ts("scripts/listener.ts", json!({}))),
    ]);
    let mut reg = BehaviourRegistry::new();
    reg.register_default::<Replied>("replied");
    let mut sys = ScriptSystem::new(reg);
    sys.add_script("scripts/listener.ts", LISTENER);
    step(&mut w, &mut sys, 3);
    assert!(sys.errors().is_empty(), "{:?}", sys.errors());
    assert_eq!(sys.ts_state(ObjectId(2), 0), Some(&json!({"heard": "hi"})));
    let reply = match w.scene.get(ObjectId(1)).and_then(|o| o.component("behaviour")) {
        Some(Component::Behaviour(b)) => b.properties.get("reply").cloned(),
        _ => None,
    };
    assert_eq!(reply, Some(json!(7)));
}

#[test]
fn endless_loop_is_stopped_with_an_error_and_the_world_runs_on() {
    const LOOP: &str = "export function onStep(self: Self) {\n  for (;;) {}\n}\n";
    let mut w = world(vec![
        GameObject::new(ObjectId(1), "Stuck").with(ts("scripts/loop.ts", json!({}))),
        GameObject::new(ObjectId(2), "Paddle").with(ts("scripts/mover.ts", json!({"speed": 1.0}))),
    ]);
    let mut sys = ScriptSystem::new(BehaviourRegistry::new());
    sys.add_script("scripts/loop.ts", LOOP).add_script("scripts/mover.ts", MOVER);
    step(&mut w, &mut sys, 2);
    assert_eq!(w.frame, 2);
    let e = sys.errors().first().cloned();
    let Some(e) = e else { panic!("no error") };
    assert_eq!(e.entry, "scripts/loop.ts");
    assert!(e.message.contains("operations"), "{e}");
    // The other module still ran both steps.
    assert!(close(position(&w, 2)[0], 0.2), "{:?}", position(&w, 2));
}

#[test]
fn stop_flag_stops_a_script() {
    const LOOP: &str = "export function onStep(self: Self) { for (;;) {} }\n";
    let mut w = world(vec![GameObject::new(ObjectId(1), "Stuck").with(ts("scripts/loop.ts", json!({})))]);
    let mut sys = ScriptSystem::new(BehaviourRegistry::new());
    sys.add_script("scripts/loop.ts", LOOP);
    sys.stop_flag().store(true, std::sync::atomic::Ordering::Relaxed);
    step(&mut w, &mut sys, 1);
    assert!(sys.errors().iter().any(|e| e.message.contains("Stop")), "{:?}", sys.errors());
}

#[test]
fn script_error_reports_file_line_and_keeps_the_world_running() {
    const BROKEN: &str = "export function onStep(self: Self) {\n  const o: any = null;\n  o.explode();\n}\n";
    let mut w = world(vec![
        GameObject::new(ObjectId(1), "Broken").with(ts("scripts/broken.ts", json!({}))),
        GameObject::new(ObjectId(2), "Paddle").with(ts("scripts/mover.ts", json!({"speed": 1.0}))),
    ]);
    let mut sys = ScriptSystem::new(BehaviourRegistry::new());
    sys.add_script("scripts/broken.ts", BROKEN).add_script("scripts/mover.ts", MOVER);
    step(&mut w, &mut sys, 3);
    assert_eq!(w.frame, 3);
    // Reported once, not every step.
    assert_eq!(sys.errors().len(), 1, "{:?}", sys.errors());
    let e = &sys.errors()[0];
    assert_eq!((e.line, e.hook.as_deref()), (Some(3), Some("onStep")), "{e}");
    assert!(e.to_string().starts_with("scripts/broken.ts:3:"), "{e}");
    assert!(e.message.contains("TypeError"), "{e}");
    assert!(close(position(&w, 2)[0], 0.3));
    assert!(w.events().iter().any(|e| matches!(e, GameEvent::Message { name, .. } if name == ERROR_MESSAGE)));
}

#[test]
fn one_objects_error_leaves_the_others_of_its_module_running() {
    const PICKY: &str = "export function onStep(self: Self) {\n  if (self.props.bad) throw new Error('bad object');\n  self.state.ok = true;\n}\n";
    let mut w = world(vec![
        GameObject::new(ObjectId(1), "Bad").with(ts("scripts/picky.ts", json!({"bad": true}))),
        GameObject::new(ObjectId(2), "Good").with(ts("scripts/picky.ts", json!({}))),
    ]);
    let mut sys = ScriptSystem::new(BehaviourRegistry::new());
    sys.add_script("scripts/picky.ts", PICKY);
    step(&mut w, &mut sys, 1);
    assert_eq!(sys.errors().len(), 1);
    assert_eq!(sys.errors()[0].line, Some(2));
    assert_eq!(sys.ts_state(ObjectId(2), 0), Some(&json!({"ok": true})));
}

#[test]
fn parse_errors_and_bad_modules_are_reported_with_positions() {
    let mut w = world(vec![
        GameObject::new(ObjectId(1), "A").with(ts("scripts/syntax.ts", json!({}))),
        GameObject::new(ObjectId(2), "B").with(ts("scripts/default.ts", json!({}))),
        GameObject::new(ObjectId(3), "C").with(ts("scripts/missing.ts", json!({}))),
        GameObject::new(ObjectId(4), "D").with(ts("scripts/import.ts", json!({}))),
    ]);
    let mut sys = ScriptSystem::new(BehaviourRegistry::new());
    sys.add_script("scripts/syntax.ts", "export function onStep( {\n")
        .add_script("scripts/default.ts", "\nexport default function () {}\n")
        .add_script("scripts/import.ts", "import { x } from './other';\n");
    step(&mut w, &mut sys, 2);
    let errs = sys.errors();
    assert_eq!(errs.len(), 4, "{errs:?}");
    assert_eq!(errs[0].entry, "scripts/syntax.ts");
    assert!(errs[0].line.is_some(), "{}", errs[0]);
    assert_eq!(errs[1].line, Some(2));
    assert!(errs[1].message.contains("by name"), "{}", errs[1]);
    assert!(errs[2].message.contains("no TypeScript module"));
    assert!(errs[3].message.contains("import"), "{}", errs[3]);
    assert_eq!(w.frame, 2);
}

#[test]
fn host_errors_are_catchable_and_uncaught_ones_carry_the_line() {
    const SPAWN_BAD: &str = "export function onStep(self: Self) {\n  try { world.spawn('nothing'); } catch (e) { self.state.caught = String(e); }\n  world.spawn('nothing');\n}\n";
    let mut w = world(vec![GameObject::new(ObjectId(1), "A").with(ts("scripts/s.ts", json!({})))]);
    let mut sys = ScriptSystem::new(BehaviourRegistry::new());
    sys.add_script("scripts/s.ts", SPAWN_BAD);
    step(&mut w, &mut sys, 1);
    assert_eq!(sys.errors().len(), 1, "{:?}", sys.errors());
    assert_eq!(sys.errors()[0].line, Some(3), "{}", sys.errors()[0]);
    assert!(sys.errors()[0].message.contains("no prefab"), "{}", sys.errors()[0]);
}

#[test]
fn random_is_seeded_and_the_same_for_the_same_seed() {
    const DICE: &str = "export function onStep(self: Self) { self.state.r = random.next(); self.state.i = random.int(1, 6); }\n";
    let run = |seed: u64| {
        let mut w = world(vec![GameObject::new(ObjectId(1), "Dice").with(ts("scripts/dice.ts", json!({})))]);
        let mut sys = ScriptSystem::with_limits(BehaviourRegistry::new(), step_limits(), seed);
        sys.add_script("scripts/dice.ts", DICE);
        step(&mut w, &mut sys, 3);
        sys.ts_state(ObjectId(1), 0).cloned()
    };
    assert_eq!(run(42), run(42));
    assert_ne!(run(42), run(43));
    let s = run(1).unwrap_or(Json::Null);
    let i = s["i"].as_f64().unwrap_or(0.0);
    assert!((1.0..=6.0).contains(&i), "{s}");
}

#[test]
fn components_properties_and_time_reach_scripts() {
    const INSPECT: &str = r#"
export function onStep(self: Self, dt: number) {
  self.state.kind = self.getComponent("light") ? "lit" : "dark";
  self.setComponent({ type: "light", kind: "point", intensity: 5 });
  self.setProperty("score", ((self.getProperty("score") as number) ?? 0) + 1);
  self.state.t = [time.now, time.frame, dt];
  self.state.sin = Math.sin(0);
  self.state.other = world.find("Other")!.getProperty("hp");
}
"#;
    let mut w = world(vec![
        GameObject::new(ObjectId(1), "A").with(ts("scripts/i.ts", json!({}))),
        GameObject::new(ObjectId(2), "Other").with(rs("x")).with(ts("scripts/none.ts", json!({"hp": 3}))),
    ]);
    let mut sys = ScriptSystem::new(BehaviourRegistry::new());
    sys.add_script("scripts/i.ts", INSPECT).add_script("scripts/none.ts", "");
    step(&mut w, &mut sys, 2);
    let errors: Vec<&BehaviourError> = sys.errors().iter().filter(|e| e.entry == "scripts/i.ts").collect();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(sys.ts_state(ObjectId(1), 0), Some(&json!({"kind": "lit", "t": [0.1, 1, 0.1], "sin": 0, "other": 3})));
    let Some(Component::Light(l)) = w.scene.get(ObjectId(1)).and_then(|o| o.component("light")) else { panic!("no light") };
    assert!(close(f64::from(l.intensity), 5.0));
    let Some(Component::Behaviour(b)) = w.scene.get(ObjectId(1)).and_then(|o| o.component("behaviour")) else { panic!() };
    assert_eq!(b.properties.get("score"), Some(&json!(2)));
}

#[test]
fn collisions_reach_both_ts_objects() {
    const BUMP: &str = "export function onCollision(self: Self, other: GameObject, impulse: number) {\n  self.state.hit = other.name;\n  physics.applyImpulse(self, [0, 0, impulse]);\n}\n";
    let mut w = world(vec![
        GameObject::new(ObjectId(1), "Ball").with(ts("scripts/bump.ts", json!({}))),
        GameObject::new(ObjectId(2), "Brick").with(ts("scripts/bump.ts", json!({}))),
    ]);
    let mut sys = ScriptSystem::new(BehaviourRegistry::new());
    sys.add_script("scripts/bump.ts", BUMP);
    step(&mut w, &mut sys, 1);
    w.emit(GameEvent::Collision { a: ObjectId(1), b: ObjectId(2), impulse: 2.0 });
    step(&mut w, &mut sys, 1);
    assert!(sys.errors().is_empty(), "{:?}", sys.errors());
    assert_eq!(sys.ts_state(ObjectId(1), 0), Some(&json!({"hit": "Brick"})));
    assert_eq!(sys.ts_state(ObjectId(2), 0), Some(&json!({"hit": "Ball"})));
    let impulses = w.events().iter().filter(|e| matches!(e, GameEvent::Message { name, .. } if name == IMPULSE_MESSAGE)).count();
    assert_eq!(impulses, 2);
    // Drained events are not handed out again.
    w.drain_events();
    step(&mut w, &mut sys, 1);
    assert_eq!(w.events().iter().filter(|e| matches!(e, GameEvent::Message { name, .. } if name == IMPULSE_MESSAGE)).count(), 0);
}

#[test]
fn physics_requests_reach_the_bridge() {
    const DRIVER: &str = r#"
export function onStart(self: Self) {
  physics.addForce(self, [0, 0, 10]);
  physics.applyTorqueImpulse(self, [0, 0, 1]);
  physics.setVelocity(self, [1, 0, 0]);
  physics.driveJoint(self, "Turret yaw", 0.5, 2000);
  physics.holdJoint(self, "Barrel pitch", 0.1);
  physics.freeJoint(self, "Hatch");
  physics.drive(self, 1, -0.5);
  physics.raycast([0, 0, 2], [1, 0, 0], { maxDistance: 50, reply: "aim", tag: 3 });
}
"#;
    let mut w = world(vec![GameObject::new(ObjectId(1), "Tank").with(ts("scripts/drive.ts", json!({})))]);
    let mut sys = ScriptSystem::new(BehaviourRegistry::new());
    sys.add_script("scripts/drive.ts", DRIVER);
    step(&mut w, &mut sys, 1);
    assert!(sys.errors().is_empty(), "{:?}", sys.errors());
    let sent: Vec<(String, Json)> = w
        .events()
        .iter()
        .filter_map(|e| match e {
            GameEvent::Message { name, from: Some(ObjectId(1)), data } if name.starts_with("physics.") => Some((name.clone(), data.clone())),
            _ => None,
        })
        .collect();
    let names: Vec<&str> = sent.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(
        names,
        [
            "physics.force",
            "physics.torque_impulse",
            "physics.set_velocity",
            "physics.joint",
            "physics.joint",
            "physics.joint",
            "physics.vehicle",
            "physics.raycast"
        ]
    );
    assert_eq!(sent[3].1, json!({"target": 1, "joint": "Turret yaw", "drive": "velocity", "value": 0.5, "max_force": 2000}));
    assert_eq!(sent[6].1, json!({"target": 1, "drive": 1, "steer": -0.5}));
    assert_eq!(sent[7].1["reply"], json!("aim"));
    // Rust behaviours use the same call; only physics requests pass, with object data.
    let mut shared = crate::api::Shared::new(0);
    let mut ctx = BehaviourCtx::new(&mut w, &mut shared, ObjectId(1), 0, 0.0);
    assert!(ctx.physics_request("physics.impulse", json!({"impulse": [0, 0, 1]})).is_ok());
    assert!(ctx.physics_request("script.error", json!({})).is_err());
    assert!(ctx.physics_request("physics.force", json!(5)).is_err());
    assert!(ctx.physics_request("physics.force", json!({"target": 999, "force": [1, 0, 0]})).is_err());
    assert!(ctx.physics_request("physics.raycast", json!({"tag": "x".repeat(MAX_PHYSICS_REQUEST_BYTES)})).is_err());
}

#[test]
fn hostile_calls_fail_cleanly() {
    const HOSTILE: &str = r#"
export function onStep(self: Self) {
  const tries: Array<() => void> = [
    () => { self.position = [NaN, 0, 0] as any; },
    () => { (self as any).transform = { translation: "x" }; },
    () => { world.get(-1 as any); },
    () => { self.setComponent({ type: "camera", projection: 5 } as any); },
    () => { world.send("physics.impulse", 1); },
    () => { physics.applyImpulse(99999, [1, 2, 3]); },
    () => { (globalThis as any).__game.frame(); },
  ];
  let n = 0;
  for (const t of tries) { try { t(); } catch (e) { n++; } }
  self.state.failed = n;
}
"#;
    let mut w = world(vec![GameObject::new(ObjectId(1), "A").with(ts("scripts/h.ts", json!({})))]);
    let mut sys = ScriptSystem::new(BehaviourRegistry::new());
    sys.add_script("scripts/h.ts", HOSTILE);
    step(&mut w, &mut sys, 1);
    assert!(sys.errors().is_empty(), "{:?}", sys.errors());
    assert_eq!(sys.ts_state(ObjectId(1), 0), Some(&json!({"failed": 7})));
    assert_eq!(w.scene.get(ObjectId(1)).map(|o| o.transform), Some(Transform::IDENTITY));
}

#[test]
fn module_exports_are_blanked_in_place() {
    let m = match BehaviourModule::parse(
        "a.ts",
        "export function onStep() {}\nconst x = 1;\nfunction f() {}\nexport { f as onStart, x };\nexport type T = number;\n",
    ) {
        Ok(m) => m,
        Err(e) => panic!("{e:?}"),
    };
    assert_eq!(m.hook("onStep"), Some("onStep"));
    assert_eq!(m.hook("onStart"), Some("f"));
    assert_eq!(m.hook("x"), Some("x"));
    assert!(m.source.starts_with("       function onStep"), "{:?}", m.source);
    assert_eq!(m.source.lines().count(), 5);
    assert!(!m.source.contains("export {"));
}

#[test]
fn game_d_ts_declares_the_whole_api() {
    for name in [
        "world",
        "input",
        "physics",
        "time",
        "random",
        "onStart",
        "onStep",
        "onCollision",
        "onMessage",
        "applyImpulse",
        "driveJoint",
        "raycast",
        "spawn",
        "despawn",
        "send",
    ] {
        assert!(GAME_D_TS.contains(name), "{name}");
    }
    // The shipped copy in the docs is the same file.
    let doc = include_str!("../../../docs/game-engine/game.d.ts");
    assert_eq!(doc, GAME_D_TS);
}

/// Joints and clips from both kinds of behaviour: a TypeScript module drives a joint, reads the
/// kept joint's baked data, plays a clip and hears its events; a Rust behaviour does the same
/// through `BehaviourCtx`.
#[test]
fn behaviours_drive_joints_and_play_clips() {
    use solidcraft_game_core::animation::ANIMATION_KIND;
    use solidcraft_game_core::joint::JOINTS_KIND;
    use solidcraft_game_core::{AnimationSystem, PlayOptions};

    const TURRET: &str = r#"
export function onStart(self: Self) {
  const j = self.joint("turret")!;
  j.driveTo(1, 2);
  self.state.kind = j.kind;
  self.state.baked = self.bakedJoint("turret")!.parent;
  self.state.names = self.joints();
  self.state.none = self.joint("nope") === null;
  self.state.clips = self.animation.clips();
  self.animation.play("raise");
}
export function onStep(self: Self) {
  self.state.value = self.joint("turret")!.value;
  self.state.time = self.animation.state.time;
}
export function onMessage(self: Self, name: string, data: Json, from: GameObject | null) {
  if (from === null || from.id !== self.id) return;
  if (name === "raised") self.state.raised = true;
  if (name === "animation_finished") {
    const lift = self.joint("lift")!;
    lift.value = 5;
    self.state.lift = lift.value;
  }
}
"#;
    let joints = json!({"joints": [
        {"name": "turret", "kind": "revolute", "parent": "Hull", "child": "Turret"},
        {"name": "lift", "kind": "slider", "parent": "Turret", "child": "Barrel", "limits": [0.0, 0.15]}
    ]});
    let anim = json!({"clips": [{"name": "raise", "tracks": [
        {"property": "joint", "name": "lift", "keys": [{"t": 0, "v": 0}, {"t": 0.2, "v": 0.05, "event": "raised"}, {"t": 0.3, "v": 0.1}]}
    ]}]});
    let tank = |id: u64, behaviour: Component| {
        GameObject::new(ObjectId(id), format!("Tank{id}"))
            .with(behaviour)
            .with(Component::Custom { kind: JOINTS_KIND.into(), data: joints.clone() })
            .with(Component::Custom { kind: ANIMATION_KIND.into(), data: anim.clone() })
    };

    #[derive(Default)]
    struct Gunner {
        log: Vec<String>,
    }
    impl Behaviour for Gunner {
        fn on_start(&mut self, ctx: &mut BehaviourCtx<'_>) -> Result<(), GameError> {
            let me = ctx.id();
            ctx.drive_joint(me, "turret", -1.0, 0.0)?;
            self.log.push(ctx.baked_joint(me, "lift")?.child);
            ctx.play_clip(me, "raise", PlayOptions { speed: 2.0, ..PlayOptions::default() })?;
            if ctx.set_joint(me, "nope", 1.0).is_err() {
                self.log.push("refused".into());
            }
            Ok(())
        }
        fn on_message(&mut self, ctx: &mut BehaviourCtx<'_>, name: &str, _data: &Json, from: Option<ObjectId>) -> Result<(), GameError> {
            // Clip messages are broadcast: this one is about our own clip.
            let me = ctx.id();
            if name == "animation_finished" && from == Some(me) {
                let s = ctx.animation_state(me)?;
                ctx.set_property("finished_at", json!(s.time))?;
                ctx.seek_clip(me, 0.0)?;
                ctx.set_clip_speed(me, 0.0)?;
            }
            Ok(())
        }
    }

    let mut w = world(vec![tank(1, ts("scripts/turret.ts", json!({}))), tank(2, rs("gunner"))]);
    let mut reg = BehaviourRegistry::new();
    reg.register_default::<Gunner>("gunner");
    let mut scripts = ScriptSystem::new(reg);
    scripts.add_script("scripts/turret.ts", TURRET);
    let mut anim_sys = AnimationSystem::new();
    for _ in 0..8 {
        let mut systems: [&mut dyn System; 2] = [&mut scripts, &mut anim_sys];
        if let Err(e) = w.step(&mut systems, 0.1) {
            panic!("step: {e}");
        }
    }
    assert!(scripts.errors().is_empty(), "{:?}", scripts.errors());
    assert!(anim_sys.errors().is_empty(), "{:?}", anim_sys.errors());
    let joint = |id: u64, name: &str| solidcraft_game_core::joint::joint(&w, ObjectId(id), name).map(|j| j.value).unwrap_or(f64::NAN);
    // TypeScript: driven at 2 rad/s to 1 rad; the clip ran, fired `raised`, finished, and then the
    // script set the lift past its limit (clamped to 0.15), which the finished clip leaves alone.
    let Some(st) = scripts.ts_state(ObjectId(1), 0) else { panic!("no state") };
    assert_eq!(st["kind"], json!("revolute"));
    assert_eq!(st["baked"], json!("Hull"));
    assert_eq!(st["names"], json!(["turret", "lift"]));
    assert_eq!(st["none"], json!(true));
    assert_eq!(st["clips"], json!(["raise"]));
    assert_eq!(st["raised"], json!(true));
    assert!(close(joint(1, "turret"), 1.0));
    assert_eq!(st["lift"], json!(0.15));
    assert!(close(joint(1, "lift"), 0.15));
    // Rust: a drive of speed 0 arrives in one step; the clip at double speed finished, and the
    // behaviour sought it back to the start and paused it.
    assert!(close(joint(2, "turret"), -1.0));
    assert!(close(joint(2, "lift"), 0.0));
    let s = solidcraft_game_core::animation::state(&w, ObjectId(2)).unwrap_or_default();
    assert!(s.clip == "raise" && close(s.time, 0.0) && !s.playing, "{s:?}");
    let finished = w.scene.get(ObjectId(2)).and_then(|o| match o.component("behaviour") {
        Some(Component::Behaviour(b)) => b.properties.get("finished_at").cloned(),
        _ => None,
    });
    assert_eq!(finished, Some(json!(0.3)));
    // Hostile calls from TypeScript are errors in the hook, not crashes.
    let mut w2 = world(vec![tank(1, ts("scripts/bad.ts", json!({})))]);
    let mut scripts2 = ScriptSystem::new(BehaviourRegistry::new());
    scripts2.add_script("scripts/bad.ts", "export function onStep(self: Self) { self.joint(\"turret\")!.driveTo(NaN, 1); }");
    step(&mut w2, &mut scripts2, 1);
    assert_eq!(scripts2.errors().len(), 1);
    assert!(scripts2.errors()[0].message.contains("finite"), "{:?}", scripts2.errors());
}

#[test]
#[ignore = "timing probe: cargo test -p solidcraft-game-script -- --ignored --nocapture"]
fn timing_probe() {
    let objects = (1..=50).map(|i| GameObject::new(ObjectId(i), format!("P{i}")).with(ts("scripts/mover.ts", json!({"speed": 1.0})))).collect();
    let mut w = world(objects);
    let mut sys = ScriptSystem::new(BehaviourRegistry::new());
    sys.add_script("scripts/mover.ts", MOVER);
    let t = std::time::Instant::now();
    step(&mut w, &mut sys, 100);
    println!("100 steps of one module on 50 objects: {:?} per step", t.elapsed() / 100);
    let mut w = world(vec![GameObject::new(ObjectId(1), "P").with(ts("scripts/mover.ts", json!({"speed": 1.0})))]);
    let t = std::time::Instant::now();
    step(&mut w, &mut sys, 100);
    println!("100 steps of one module on 1 object: {:?} per step", t.elapsed() / 100);
}

/// A small brick-breaker, all behaviours: the paddle and ball in TypeScript, the score in Rust.
#[test]
fn brick_breaker_round_in_scripts() {
    const PADDLE: &str = r#"
export function onStep(self: Self, dt: number) {
  const p = self.position;
  const ball = world.find("Ball");
  const x = self.props.autopilot && ball ? ball.position[0] : p[0] + input.action("move_x") * 8 * dt;
  self.position = [Math.max(-5, Math.min(5, x)), p[1], p[2]];
}
"#;
    const BALL: &str = r#"
export function onStart(self: Self) {
  self.state.v = [1.5, 3, 0];
}
export function onStep(self: Self, dt: number) {
  const v = self.state.v as number[];
  let [x, y, z] = self.position;
  x += v[0] * dt;
  y += v[1] * dt;
  if (x < -5 || x > 5) { v[0] = -v[0]; x = Math.max(-5, Math.min(5, x)); }
  if (y > 10) v[1] = -Math.abs(v[1]);
  const p = world.find("Paddle")!.position;
  if (v[1] < 0 && Math.abs(y - p[1]) <= 0.25 && Math.abs(x - p[0]) <= 1.5) v[1] = Math.abs(v[1]);
  for (const b of world.findAll("brick")) {
    const q = b.position;
    if (Math.abs(x - q[0]) <= 0.6 && Math.abs(y - q[1]) <= 0.35) {
      b.despawn();
      v[1] = -v[1];
      world.send("score", { points: 10 });
      break;
    }
  }
  if (y < -1) { world.send("lost"); y = 1; v[1] = Math.abs(v[1]); }
  self.position = [x, y, z];
  self.state.v = v;
}
"#;
    #[derive(Default)]
    struct ScoreKeeper {
        score: i64,
        lost: u32,
    }
    impl Behaviour for ScoreKeeper {
        fn on_message(&mut self, ctx: &mut BehaviourCtx<'_>, name: &str, data: &Json, _: Option<ObjectId>) -> Result<(), GameError> {
            match name {
                "score" => self.score += data["points"].as_i64().unwrap_or(0),
                "lost" => self.lost += 1,
                _ => return Ok(()),
            }
            ctx.set_property("score", json!(self.score))?;
            ctx.set_property("lost", json!(self.lost))
        }
    }
    let mut objects = vec![
        GameObject::new(ObjectId(1), "Rules").with(rs("score_keeper")),
        GameObject::new(ObjectId(2), "Paddle").with(ts("scripts/paddle.ts", json!({"autopilot": true}))),
        GameObject::new(ObjectId(3), "Ball").at(Transform::from_translation([0.0, 1.0, 0.0])).with(ts("scripts/ball.ts", json!({}))),
    ];
    for (i, x) in [-3.0, -1.0, 1.0, 3.0].into_iter().enumerate() {
        let mut b = GameObject::new(ObjectId(10 + i as u64), "Brick").at(Transform::from_translation([x, 8.0, 0.0]));
        b.tags.push("brick".into());
        objects.push(b);
    }
    let mut w = world(objects);
    let mut reg = BehaviourRegistry::new();
    reg.register_default::<ScoreKeeper>("score_keeper");
    let mut sys = ScriptSystem::new(reg);
    sys.add_script("scripts/paddle.ts", PADDLE).add_script("scripts/ball.ts", BALL);
    step(&mut w, &mut sys, 300);
    assert!(sys.errors().is_empty(), "{:?}", sys.errors());
    let left = w.scene.objects.iter().filter(|o| o.has_tag("brick")).count();
    assert!(left < 4, "the ball broke no brick");
    let props = match w.scene.get(ObjectId(1)).and_then(|o| o.component("behaviour")) {
        Some(Component::Behaviour(b)) => b.properties.clone(),
        other => panic!("{other:?}"),
    };
    let score = props.get("score").and_then(Json::as_i64).unwrap_or(0);
    let broken = (4 - left) as i64;
    // The last brick's message may still be on its way (messages arrive the next step).
    assert!(score == 10 * broken || score == 10 * (broken - 1), "score {score}, broken {broken}");
    assert_eq!(props.get("lost").and_then(Json::as_u64).unwrap_or(0), 0, "the autopilot paddle never misses");
}
