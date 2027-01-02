use std::f64::consts::FRAC_PI_2;

use solidcraft_game_core::{
    Behaviour, BehaviourSource, Collider, Component, Game, GameError, GameEvent, GameObject, InputAction, InputBinding, InputMap, ObjectId, Prefab,
    Scene, System, Transform, World,
};

use crate::*;

const DT: f64 = 1.0 / 60.0;

/// A small graph builder for tests: nodes by kind, typed-in values and links.
struct B(Graph);

impl B {
    fn new(name: &str) -> B {
        B(Graph::new(name))
    }
    fn node(&mut self, kind: &str) -> NodeId {
        self.0.add_node(kind, [0.0, 0.0]).unwrap()
    }
    fn val(&mut self, n: NodeId, pin: &str, v: Value) -> &mut Self {
        self.0.set_value(n, pin, v).unwrap();
        self
    }
    fn link(&mut self, a: NodeId, pa: &str, b: NodeId, pb: &str) -> &mut Self {
        self.0.connect(PinRef::new(a, pa), PinRef::new(b, pb)).unwrap();
        self
    }
    /// A link pushed without the editor's checks (for error cases).
    fn raw_link(&mut self, a: NodeId, pa: &str, b: NodeId, pb: &str) -> &mut Self {
        self.0.links.push(Link { from: PinRef::new(a, pa), to: PinRef::new(b, pb) });
        self
    }
}

fn graph_behaviour(graph: &str) -> Component {
    Component::Behaviour(Behaviour { source: BehaviourSource::Graph { graph: graph.into() }, properties: serde_json::Map::new(), enabled: true })
}

fn game(objects: Vec<GameObject>) -> Game {
    let mut scene = Scene::new("main");
    for o in objects {
        scene.add(o).unwrap();
    }
    let brick = Prefab { name: "Brick".into(), objects: vec![GameObject::new(ObjectId(1), "Brick").with(Component::Collider(Collider::default()))] };
    let input = InputMap {
        actions: vec![
            InputAction { name: "move_x".into(), positive: vec![InputBinding("key:D".into())], negative: vec![InputBinding("key:A".into())] },
            InputAction { name: "fire".into(), positive: vec![InputBinding("key:Space".into())], negative: vec![] },
        ],
    };
    Game { name: "Test".into(), start_scene: "main".into(), scenes: vec![scene], prefabs: vec![brick], input, ..Game::default() }
}

fn world_with(graph: &Graph) -> (World, LogicSystem) {
    let o = GameObject::new(ObjectId(1), "Hero").with(graph_behaviour(&graph.name));
    let w = World::new(game(vec![o]), None).unwrap();
    let mut sys = LogicSystem::new(7);
    sys.add_graph(graph).unwrap();
    (w, sys)
}

fn steps(w: &mut World, sys: &mut LogicSystem, n: usize) {
    for _ in 0..n {
        w.step(&mut [sys], DT).unwrap();
    }
}

fn messages(w: &mut World, name: &str) -> Vec<serde_json::Value> {
    w.drain_events()
        .into_iter()
        .filter_map(|e| match e {
            GameEvent::Message { name: n, data, .. } if n == name => Some(data),
            _ => None,
        })
        .collect()
}

fn spinner() -> Graph {
    let mut b = B::new("spinner");
    b.0.set_variable("speed", PinType::Number, Value::Number(FRAC_PI_2)).unwrap();
    let step = b.node("event.step");
    let speed = b.node("variable.get");
    let mul = b.node("maths.multiply");
    let rot = b.node("object.rotate");
    b.val(speed, "name", Value::Text("speed".into()));
    b.link(step, "then", rot, "in").link(step, "dt", mul, "a").link(speed, "value", mul, "b").link(mul, "result", rot, "angle");
    b.0
}

#[test]
fn a_spinning_object_turns_at_its_speed() {
    let g = spinner();
    let (mut w, mut sys) = world_with(&g);
    steps(&mut w, &mut sys, 60);
    let rot = quat_to_euler(w.scene.get(ObjectId(1)).unwrap().transform.rotation);
    assert!((rot[2] - FRAC_PI_2).abs() < 1e-9, "{rot:?}");
    assert!(sys.errors().is_empty(), "{:?}", sys.errors());
}

#[test]
fn a_behaviour_property_overrides_a_variable_default() {
    let g = spinner();
    let mut props = serde_json::Map::new();
    props.insert("speed".into(), serde_json::json!(-1.0));
    let o = GameObject::new(ObjectId(1), "Fan").with(Component::Behaviour(Behaviour {
        source: BehaviourSource::Graph { graph: "graphs/spinner.json".into() },
        properties: props,
        enabled: true,
    }));
    let mut w = World::new(game(vec![o]), None).unwrap();
    let mut sys = LogicSystem::default();
    sys.add_graph(&g).unwrap();
    steps(&mut w, &mut sys, 30);
    assert_eq!(sys.variable(ObjectId(1), "spinner", "speed"), Some(&Value::Number(-1.0)));
    let rot = quat_to_euler(w.scene.get(ObjectId(1)).unwrap().transform.rotation);
    assert!((rot[2] + 0.5).abs() < 1e-9, "{rot:?}");
}

#[test]
fn a_key_driven_mover_follows_its_action() {
    let mut b = B::new("mover");
    let step = b.node("event.step");
    let axis = b.node("input.action");
    let make = b.node("vector.make");
    let speed = b.node("maths.multiply");
    let mv = b.node("object.move");
    b.val(axis, "action", Value::Text("move_x".into())).val(speed, "b", Value::Number(3.0));
    b.link(step, "then", mv, "in").link(axis, "value", make, "x").link(make, "vector", mv, "offset");
    // offset = (action, 0, 0) * (dt * 3): the multiply takes dt and the vector is scaled after
    let scale = b.node("vector.scale");
    b.0.links.retain(|l| !(l.from.node == make && l.to.node == mv));
    b.link(make, "vector", scale, "vector").link(step, "dt", speed, "a").link(speed, "result", scale, "factor").link(scale, "result", mv, "offset");
    let (mut w, mut sys) = world_with(&b.0);
    steps(&mut w, &mut sys, 10);
    assert_eq!(w.scene.get(ObjectId(1)).unwrap().transform.translation, [0.0; 3]);
    w.input.press("key:D");
    steps(&mut w, &mut sys, 60);
    let x = w.scene.get(ObjectId(1)).unwrap().transform.translation[0];
    assert!((x - 3.0).abs() < 1e-9, "{x}");
    w.input.release("key:D");
    w.input.press("key:A");
    steps(&mut w, &mut sys, 30);
    let x = w.scene.get(ObjectId(1)).unwrap().transform.translation[0];
    assert!((x - 1.5).abs() < 1e-9, "{x}");
}

#[test]
fn a_timer_spawns_prefabs() {
    let mut b = B::new("spawner");
    let timer = b.node("event.timer");
    let spawn = b.node("object.spawn");
    let print = b.node("debug.print");
    let pos = b.node("vector.make");
    b.val(timer, "seconds", Value::Number(0.5)).val(spawn, "prefab", Value::Text("Brick".into()));
    b.link(timer, "then", spawn, "in").link(timer, "count", pos, "x").link(pos, "vector", spawn, "position");
    b.link(spawn, "then", print, "in").link(spawn, "spawned", print, "value");
    let (mut w, mut sys) = world_with(&b.0);
    steps(&mut w, &mut sys, 61);
    let bricks: Vec<&GameObject> = w.scene.objects.iter().filter(|o| o.name == "Brick").collect();
    assert_eq!(bricks.len(), 2);
    assert_eq!(bricks[0].transform.translation, [1.0, 0.0, 0.0]);
    assert_eq!(bricks[1].transform.translation, [2.0, 0.0, 0.0]);
    let printed = messages(&mut w, PRINT_MESSAGE);
    assert_eq!(printed.len(), 2);
    assert!(printed[0].as_str().unwrap().starts_with('#'));
}

#[test]
fn joint_and_animation_nodes_drive_play_and_read() {
    use solidcraft_game_core::{AnimationSystem, animation, joint};
    let mut b = B::new("hinge");
    let start = b.node("event.start");
    let seq = b.node("flow.sequence");
    let drive = b.node("joint.drive");
    let play = b.node("animation.play");
    let bad = b.node("joint.set");
    let done = b.node("event.message");
    let get = b.node("joint.get");
    let kept = b.node("joint.baked");
    let print = b.node("debug.print");
    let print_kind = b.node("debug.print");
    b.val(drive, "joint", Value::Text("yaw".into())).val(drive, "target", Value::Number(5.0)).val(drive, "speed", Value::Number(30.0));
    b.val(play, "clip", Value::Text("wave".into()));
    b.val(bad, "joint", Value::Text("nope".into()));
    b.val(done, "name", Value::Text("done".into())).val(get, "joint", Value::Text("yaw".into())).val(kept, "joint", Value::Text("lift".into()));
    b.link(start, "then", seq, "in").link(seq, "first", drive, "in").link(seq, "second", play, "in").link(seq, "third", bad, "in");
    b.link(done, "then", print, "in").link(get, "max", print, "value").link(print, "then", print_kind, "in").link(kept, "kind", print_kind, "value");
    let joints = serde_json::json!({"joints": [
        {"name": "yaw", "kind": "revolute", "limits": [-1.0, 1.0]},
        {"name": "lift", "kind": "slider"}
    ]});
    let clips = serde_json::json!({"clips": [{"name": "wave", "tracks": [
        {"property": "joint", "name": "lift", "keys": [{"t": 0, "v": 0}, {"t": 0.1, "v": 0.1, "event": "done"}]}
    ]}]});
    let o = GameObject::new(ObjectId(1), "Hinge")
        .with(graph_behaviour("hinge"))
        .with(Component::Custom { kind: joint::JOINTS_KIND.into(), data: joints })
        .with(Component::Custom { kind: animation::ANIMATION_KIND.into(), data: clips });
    let mut w = World::new(game(vec![o]), None).unwrap();
    let mut sys = LogicSystem::new(7);
    sys.add_graph(&b.0).unwrap();
    let mut anim = AnimationSystem::new();
    for _ in 0..10 {
        w.step(&mut [&mut sys, &mut anim], DT).unwrap();
    }
    assert!((joint::joint(&w, ObjectId(1), "yaw").unwrap().value - 1.0).abs() < 1e-12, "driven, clamped to the limit");
    let printed = messages(&mut w, PRINT_MESSAGE);
    assert_eq!(printed.len(), 2, "the clip's event reached the graph");
    assert!(printed[0].as_str().unwrap().starts_with('1'), "{printed:?}");
    assert_eq!(printed[1], serde_json::json!("slider"));
    let s = animation::state(&w, ObjectId(1)).unwrap();
    assert!(s.clip == "wave" && s.finished, "{s:?}");
    assert!((joint::joint(&w, ObjectId(1), "lift").unwrap().value - 0.1).abs() < 1e-12);
    // The missing joint is a runtime error for that node only.
    assert_eq!(sys.errors().len(), 1, "{:?}", sys.errors());
    assert!(sys.errors()[0].error.to_string().contains("nope"));
}

#[test]
fn a_one_shot_timer_runs_once_and_a_missing_prefab_is_reported() {
    let mut b = B::new("once");
    let timer = b.node("event.timer");
    let spawn = b.node("object.spawn");
    b.val(timer, "seconds", Value::Number(0.1)).val(timer, "repeat", Value::Bool(false)).val(spawn, "prefab", Value::Text("Nope".into()));
    b.link(timer, "then", spawn, "in");
    let (mut w, mut sys) = world_with(&b.0);
    steps(&mut w, &mut sys, 60);
    let errs = sys.take_errors();
    assert_eq!(errs.len(), 1, "{errs:?}");
    assert_eq!(errs[0].error.code, ErrorCode::Runtime);
    assert_eq!(errs[0].error.node, Some(spawn));
}

#[test]
fn flow_nodes_branch_sequence_loop_gate_and_once() {
    let mut b = B::new("flow");
    let start = b.node("event.start");
    let seq = b.node("flow.sequence");
    let p1 = b.node("debug.print");
    let rep = b.node("flow.repeat");
    let p2 = b.node("debug.print");
    let p3 = b.node("debug.print");
    let br = b.node("flow.branch");
    let cmp = b.node("maths.compare");
    let yes = b.node("debug.print");
    b.val(p1, "value", Value::Text("one".into())).val(rep, "count", Value::Number(3.0)).val(p3, "value", Value::Text("looped".into()));
    b.val(cmp, "a", Value::Number(2.0)).val(cmp, "b", Value::Number(1.0)).val(cmp, "test", Value::Text(">".into())).val(
        yes,
        "value",
        Value::Text("bigger".into()),
    );
    b.link(start, "then", seq, "in")
        .link(seq, "first", p1, "in")
        .link(seq, "second", rep, "in")
        .link(rep, "each", p2, "in")
        .link(rep, "index", p2, "value");
    b.link(rep, "done", p3, "in").link(seq, "fourth", br, "in").link(cmp, "result", br, "condition").link(br, "yes", yes, "in");
    let (mut w, mut sys) = world_with(&b.0);
    steps(&mut w, &mut sys, 2);
    let got: Vec<String> = messages(&mut w, PRINT_MESSAGE).iter().map(|v| v.as_str().unwrap_or("").to_owned()).collect();
    assert_eq!(got, ["one", "0", "1", "2", "looped", "bigger"]);

    let mut b = B::new("gate");
    let step = b.node("event.step");
    let seq = b.node("flow.sequence");
    let gate = b.node("flow.gate");
    let print = b.node("debug.print");
    let once = b.node("flow.do_once");
    b.val(gate, "start_open", Value::Bool(false));
    b.link(step, "then", seq, "in").link(seq, "first", gate, "enter").link(gate, "exit", print, "in");
    b.link(seq, "second", once, "in").link(once, "then", gate, "toggle");
    let (mut w, mut sys) = world_with(&b.0);
    steps(&mut w, &mut sys, 1);
    assert_eq!(messages(&mut w, PRINT_MESSAGE).len(), 0, "closed in the first step, opened after it");
    steps(&mut w, &mut sys, 3);
    assert_eq!(messages(&mut w, PRINT_MESSAGE).len(), 3, "open from then on: do-once toggled it only once");
}

#[test]
fn for_each_visits_tagged_objects_and_waits_carry_on_later() {
    let mut b = B::new("each");
    let start = b.node("event.start");
    let each = b.node("flow.for_each");
    let mv = b.node("object.move");
    let wait = b.node("flow.delay");
    let print = b.node("debug.print");
    b.val(each, "tag", Value::Text("crate".into())).val(mv, "offset", Value::Vector([0.0, 0.0, 1.0])).val(wait, "seconds", Value::Number(0.25));
    b.val(print, "value", Value::Text("waited".into()));
    b.link(start, "then", each, "in")
        .link(each, "each", mv, "in")
        .link(each, "item", mv, "object")
        .link(each, "done", wait, "in")
        .link(wait, "then", print, "in");
    let hero = GameObject::new(ObjectId(1), "Hero").with(graph_behaviour("each"));
    let mut c1 = GameObject::new(ObjectId(2), "A");
    c1.tags.push("crate".into());
    let mut c2 = GameObject::new(ObjectId(3), "B");
    c2.tags.push("crate".into());
    let mut w = World::new(game(vec![hero, c1, c2, GameObject::new(ObjectId(4), "C")]), None).unwrap();
    let mut sys = LogicSystem::default();
    sys.add_graph(&b.0).unwrap();
    sys.start(&mut w).unwrap();
    assert_eq!(w.scene.get(ObjectId(2)).unwrap().transform.translation, [0.0, 0.0, 1.0]);
    assert_eq!(w.scene.get(ObjectId(3)).unwrap().transform.translation, [0.0, 0.0, 1.0]);
    assert_eq!(w.scene.get(ObjectId(4)).unwrap().transform.translation, [0.0; 3]);
    steps(&mut w, &mut sys, 14);
    assert!(messages(&mut w, PRINT_MESSAGE).is_empty());
    steps(&mut w, &mut sys, 2);
    assert_eq!(messages(&mut w, PRINT_MESSAGE).len(), 1);
}

#[test]
fn messages_collisions_and_physics_requests() {
    // the sender says "hit" when the fire action is pressed; the receiver pushes itself
    let mut s = B::new("sender");
    let fire = s.node("event.action_pressed");
    let send = s.node("message.send");
    s.val(fire, "action", Value::Text("fire".into())).val(send, "name", Value::Text("hit".into())).val(send, "data", Value::Number(5.0));
    s.link(fire, "then", send, "in");
    let mut r = B::new("receiver");
    let on = r.node("event.message");
    let push = r.node("physics.impulse");
    let setv = r.node("variable.set_object");
    r.val(on, "name", Value::Text("hit".into())).val(setv, "name", Value::Text("last_hit".into()));
    r.link(on, "then", push, "in").link(on, "data", push, "impulse").link(push, "then", setv, "in").link(on, "data", setv, "value");
    let col = r.node("event.collision");
    let gone = r.node("object.despawn");
    r.link(col, "then", gone, "in").link(col, "other", gone, "object");

    let a = GameObject::new(ObjectId(1), "Sender").with(graph_behaviour("sender"));
    let b = GameObject::new(ObjectId(2), "Receiver").with(graph_behaviour("receiver"));
    let c = GameObject::new(ObjectId(3), "Rock");
    let mut w = World::new(game(vec![a, b, c]), None).unwrap();
    let mut sys = LogicSystem::default();
    sys.add_graph(&s.0).unwrap();
    sys.add_graph(&r.0).unwrap();
    steps(&mut w, &mut sys, 1);
    w.input.begin_frame();
    w.input.press("key:Space");
    steps(&mut w, &mut sys, 1);
    w.input.begin_frame();
    // the host drains events between frames; the message still reaches the receiver
    let _ = w.drain_events();
    steps(&mut w, &mut sys, 1);
    let pushes = messages(&mut w, PHYSICS_IMPULSE);
    assert_eq!(pushes, vec![serde_json::json!({"object": 2, "impulse": [5.0, 5.0, 5.0]})]);
    let vars = w.scene.get(ObjectId(2)).unwrap().component(OBJECT_VARIABLES).cloned();
    assert_eq!(vars, Some(Component::Custom { kind: OBJECT_VARIABLES.into(), data: serde_json::json!({"last_hit": 5.0}) }));

    struct Physics;
    impl System for Physics {
        fn name(&self) -> &str {
            "fake physics"
        }
        fn step(&mut self, w: &mut World, _dt: f64) -> Result<(), GameError> {
            if w.frame == 3 {
                w.emit(GameEvent::Collision { a: ObjectId(3), b: ObjectId(2), impulse: 1.0 });
            }
            Ok(())
        }
    }
    let mut p = Physics;
    w.step(&mut [&mut p, &mut sys], DT).unwrap();
    assert!(w.scene.get(ObjectId(3)).is_none(), "the rock that hit the receiver is removed");
    assert!(sys.errors().is_empty(), "{:?}", sys.errors());
}

#[test]
fn joint_and_vehicle_drives_become_physics_requests() {
    let mut b = B::new("tank");
    let start = b.node("event.start");
    let joint = b.node("physics.joint");
    let vehicle = b.node("physics.vehicle");
    b.val(joint, "joint", Value::Text("Turret yaw".into())).val(joint, "rate", Value::Number(0.5));
    b.val(vehicle, "drive", Value::Number(3.0)).val(vehicle, "steer", Value::Number(-0.25));
    b.link(start, "then", joint, "in").link(joint, "then", vehicle, "in");
    let (mut w, mut sys) = world_with(&b.0);
    steps(&mut w, &mut sys, 1);
    assert!(sys.errors().is_empty(), "{:?}", sys.errors());
    let sent: Vec<(String, serde_json::Value)> = w
        .drain_events()
        .into_iter()
        .filter_map(|e| match e {
            GameEvent::Message { name, data, .. } if name.starts_with("physics.") => Some((name, data)),
            _ => None,
        })
        .collect();
    assert_eq!(
        sent,
        vec![
            (PHYSICS_JOINT.to_owned(), serde_json::json!({"object": 1, "joint": "Turret yaw", "drive": "velocity", "value": 0.5})),
            (PHYSICS_VEHICLE.to_owned(), serde_json::json!({"object": 1, "drive": 1.0, "steer": -0.25})),
        ]
    );
}

#[test]
fn transforms_look_at_and_properties() {
    let mut b = B::new("place");
    let start = b.node("event.start");
    let set = b.node("object.set_transform");
    let look = b.node("object.look_at");
    let prop = b.node("object.set_property");
    let get = b.node("object.get_transform");
    b.val(set, "position", Value::Vector([1.0, 1.0, 0.0])).val(look, "target", Value::Vector([1.0, 5.0, 0.0]));
    b.val(prop, "name", Value::Text("facing".into()));
    b.link(start, "then", set, "in").link(set, "then", look, "in").link(look, "then", prop, "in").link(get, "forward", prop, "value");
    let (mut w, mut sys) = world_with(&b.0);
    sys.start(&mut w).unwrap();
    let o = w.scene.get(ObjectId(1)).unwrap();
    assert_eq!(o.transform.translation, [1.0, 1.0, 0.0]);
    assert_eq!(o.transform.scale, [1.0; 3], "unset inputs keep their value");
    let Some(Component::Behaviour(beh)) = o.component("behaviour") else { panic!("behaviour") };
    let f = beh.properties.get("facing").and_then(|v| v.as_array()).unwrap();
    assert!((f[1].as_f64().unwrap() - 1.0).abs() < 1e-9, "{f:?}");

    // look along +X: yaw −90°
    let mut t = Transform::IDENTITY;
    t.rotation = euler_to_quat([0.0, 0.0, -FRAC_PI_2]);
    let fwd = t.apply([0.0, 1.0, 0.0]);
    assert!((fwd[0] - 1.0).abs() < 1e-12 && fwd[1].abs() < 1e-12, "{fwd:?}");
    for e in [[0.3, -0.4, 2.0], [0.0, 0.0, 0.0], [-1.0, 1.2, -3.0]] {
        let back = quat_to_euler(euler_to_quat(e));
        assert!(back.iter().zip(e).all(|(a, b)| (a - b).abs() < 1e-9), "{e:?} -> {back:?}");
    }
}

#[test]
fn endless_loops_are_cut_off_and_the_game_goes_on() {
    // flow that jumps back into itself
    let mut b = B::new("spin_forever");
    let step = b.node("event.step");
    let br = b.node("flow.branch");
    b.val(br, "condition", Value::Bool(true));
    b.link(step, "then", br, "in").link(br, "yes", br, "in");
    let (mut w, mut sys) = world_with(&b.0);
    steps(&mut w, &mut sys, 3);
    let errs = sys.take_errors();
    assert_eq!(errs.len(), 3);
    assert!(errs.iter().all(|e| e.error.code == ErrorCode::StepLimit && e.error.node == Some(br)));
    assert_eq!(w.frame, 3);
    assert_eq!(messages(&mut w, ERROR_MESSAGE).len(), 3);

    // a loop of a trillion turns
    let mut b = B::new("huge");
    let start = b.node("event.start");
    let rep = b.node("flow.repeat");
    let add = b.node("variable.set");
    b.0.set_variable("n", PinType::Number, Value::None).unwrap();
    b.val(rep, "count", Value::Number(1e12)).val(add, "name", Value::Text("n".into()));
    b.link(start, "then", rep, "in").link(rep, "each", add, "in").link(rep, "index", add, "value");
    let (mut w, mut sys) = world_with(&b.0);
    steps(&mut w, &mut sys, 1);
    assert_eq!(sys.errors().len(), 1);
    assert_eq!(sys.errors()[0].error.code, ErrorCode::StepLimit);

    // a sequence that re-enters itself nests without end
    let mut b = B::new("nest");
    let start = b.node("event.start");
    let seq = b.node("flow.sequence");
    b.link(start, "then", seq, "in").link(seq, "first", seq, "in").link(seq, "second", seq, "in");
    let (mut w, mut sys) = world_with(&b.0);
    steps(&mut w, &mut sys, 1);
    assert_eq!(sys.errors()[0].error.code, ErrorCode::StackOverflow);

    // waits of zero seconds carry on next step, they never spin within one
    let mut b = B::new("wait_loop");
    let start = b.node("event.start");
    let wait = b.node("flow.delay");
    let print = b.node("debug.print");
    b.val(wait, "seconds", Value::Number(0.0));
    b.link(start, "then", wait, "in").link(wait, "then", print, "in").link(print, "then", wait, "in");
    let (mut w, mut sys) = world_with(&b.0);
    steps(&mut w, &mut sys, 5);
    assert_eq!(messages(&mut w, PRINT_MESSAGE).len(), 4);
    assert!(sys.errors().is_empty());
}

fn codes(g: &Graph) -> Vec<(ErrorCode, Option<NodeId>)> {
    validate(g).into_iter().map(|e| (e.code, e.node)).collect()
}

#[test]
fn checks_report_problems_with_their_nodes() {
    let mut b = B::new("bad");
    let step = b.node("event.step");
    let br = b.node("flow.branch");
    b.link(step, "then", br, "in");
    assert_eq!(codes(&b.0), vec![(ErrorCode::MissingInput, Some(br))]);

    // a vector cannot be a condition; a number may feed a vector (splat)
    let v = b.node("vector.make");
    b.raw_link(v, "vector", br, "condition");
    assert!(codes(&b.0).contains(&(ErrorCode::TypeMismatch, Some(br))));
    assert!(b.0.connect(PinRef::new(v, "vector"), PinRef::new(br, "condition")).is_err());
    let s = b.node("vector.scale");
    assert!(b.0.connect(PinRef::new(step, "dt"), PinRef::new(s, "vector")).is_ok());

    let mut b = B::new("bad2");
    let x = b.node("maths.add");
    let y = b.node("maths.add");
    b.link(x, "result", y, "a").link(y, "result", x, "a");
    assert!(codes(&b.0).iter().any(|c| c.0 == ErrorCode::DataCycle));

    let mut b = B::new("bad3");
    let m = b.node("event.message");
    let g = b.node("variable.get");
    let t = b.node("maths.add");
    b.raw_link(t, "result", m, "name");
    b.val(g, "name", Value::Text("nope".into()));
    b.raw_link(m, "then", t, "a");
    b.raw_link(g, "nothing", t, "b");
    b.0.nodes.push(Node { id: NodeId(99), kind: "made.up".into(), position: [0.0; 2], values: Default::default(), comment: String::new() });
    b.0.nodes.push(Node { id: g, kind: "maths.abs".into(), position: [0.0; 2], values: Default::default(), comment: String::new() });
    let c = codes(&b.0);
    for want in [
        (ErrorCode::LinkedConstant, Some(m)),
        (ErrorCode::UnknownVariable, Some(g)),
        (ErrorCode::TypeMismatch, Some(t)),
        (ErrorCode::UnknownPin, Some(g)),
        (ErrorCode::UnknownKind, Some(NodeId(99))),
        (ErrorCode::DuplicateNode, Some(g)),
    ] {
        assert!(c.contains(&want), "{want:?} not in {c:?}");
    }

    let mut b = B::new("bad4");
    let s = b.node("event.step");
    let p = b.node("debug.print");
    let q = b.node("debug.print");
    b.raw_link(s, "then", p, "in").raw_link(s, "then", q, "in").raw_link(p, "in", q, "in");
    let c = codes(&b.0);
    assert!(c.contains(&(ErrorCode::MultipleLinks, Some(s))), "{c:?}");
    assert!(c.contains(&(ErrorCode::WrongDirection, Some(p))), "{c:?}");
    let mut sys = LogicSystem::default();
    assert!(sys.add_graph(&b.0).is_err());
}

#[test]
fn graphs_round_trip_through_json_files() {
    let g = spinner();
    let text = g.to_json().unwrap();
    assert_eq!(Graph::from_json(&text).unwrap(), g);
    assert!(text.contains("\"kind\": \"object.rotate\""));
    assert_eq!(graph_path("spinner"), "graphs/spinner.json");
    assert_eq!(graph_name("graphs/spinner.json"), "spinner");
    let mut sys = LogicSystem::default();
    sys.add_graph_json("graphs/spinner.json", &text).unwrap();
    assert!(sys.program("spinner").is_some_and(|p| !p.is_empty() && p.disassemble().contains("Rotate")));
    for bad in ["", "{", "null", r#"{"format":"other"}"#, r#"{"format":"solidcraft-logic/1","nodes":[{"id":-1}]}"#] {
        assert!(Graph::from_json(bad).is_err(), "{bad}");
    }
}

#[test]
fn the_library_describes_every_node_for_the_editor() {
    let all = descriptors();
    assert!(all.len() >= 55);
    let mut kinds: Vec<&str> = all.iter().map(|d| d.kind).collect();
    kinds.sort_unstable();
    kinds.dedup();
    assert_eq!(kinds.len(), all.len(), "kinds are unique");
    for d in all {
        assert!(!d.title.is_empty() && d.help.ends_with('.'), "{}", d.kind);
        assert_eq!(d.pure, !d.inputs.iter().chain(&d.outputs).any(|p| p.ty == PinType::Exec), "{}", d.kind);
        let mut g = Graph::new("one");
        g.add_node(d.kind, [0.0, 0.0]).unwrap();
        // a lone node fails only for required inputs
        assert!(validate(&g).iter().all(|e| e.code == ErrorCode::MissingInput), "{}", d.kind);
    }
    let json = library_json();
    assert_eq!(json["format"], LIBRARY_FORMAT);
    assert_eq!(json["nodes"].as_array().map(Vec::len), Some(all.len()));
    assert_eq!(json["nodes"][0]["inputs"].as_array().map(Vec::len), Some(0));
    assert!(json["conversions"].as_array().unwrap().contains(&serde_json::json!(["number", "vector"])));
    for cat in ["events", "flow", "maths", "vectors", "objects", "input", "messages", "physics", "variables"] {
        assert!(all.iter().any(|d| serde_json::to_value(d.category).unwrap() == cat), "{cat}");
    }
}

#[test]
fn random_numbers_follow_the_seed() {
    let mut b = B::new("dice");
    let step = b.node("event.step");
    let rnd = b.node("maths.random");
    let p = b.node("debug.print");
    b.val(rnd, "min", Value::Number(1.0)).val(rnd, "max", Value::Number(7.0));
    b.link(step, "then", p, "in").link(rnd, "result", p, "value");
    let roll = |seed| {
        let o = GameObject::new(ObjectId(1), "Die").with(graph_behaviour("dice"));
        let mut w = World::new(game(vec![o]), None).unwrap();
        let mut sys = LogicSystem::new(seed);
        sys.add_graph(&b.0).unwrap();
        steps(&mut w, &mut sys, 20);
        messages(&mut w, PRINT_MESSAGE).into_iter().map(|v| v.as_str().unwrap().parse::<f64>().unwrap()).collect::<Vec<f64>>()
    };
    let a = roll(1);
    assert_eq!(a, roll(1));
    assert_ne!(a, roll(2));
    assert!(a.iter().all(|v| (1.0..7.0).contains(v)));
}

/// A tiny deterministic generator for the fuzz test.
struct Fuzz(u64);
impl Fuzz {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn value(&mut self) -> Value {
        match self.below(8) {
            0 => Value::None,
            1 => Value::Bool(self.next().is_multiple_of(2)),
            2 => Value::Number([0.0, -1.0, 1e300, f64::NAN, f64::INFINITY, 3.5, 1e12][self.below(7)]),
            3 => Value::Vector([f64::NAN, 1.0, -2.0]),
            4 => Value::Text(["", "fire", "Brick", "n", "<", "local", "key:Space"][self.below(7)].into()),
            5 => Value::Object(Some(ObjectId(self.next() % 5))),
            6 => Value::Object(None),
            _ => Value::Number(self.below(4) as f64),
        }
    }
}

#[test]
fn fuzzed_graphs_never_panic() {
    let all = descriptors();
    let mut f = Fuzz(0x1234_5678_9abc_def1);
    let mut compiled = 0;
    for round in 0..400 {
        let mut g = Graph::new("fuzz");
        if f.below(2) == 0 {
            g.set_variable("n", PinType::ALL[1 + f.below(5)], Value::None).unwrap();
        } else if round % 2 == 0 {
            g.set_variable("n", PinType::Number, Value::None).unwrap();
        }
        // odd rounds are wild; even rounds keep to the rules, so most of them compile and run
        let wild = round % 2 == 1;
        let count = 1 + f.below(14);
        for i in 0..count {
            let kind = if wild && f.below(10) == 0 { "no.such" } else { all[f.below(all.len())].kind };
            let id = if wild { f.below(count + 2) } else { i + 1 };
            g.nodes.push(Node {
                id: NodeId(id as u32),
                kind: kind.into(),
                position: [f32::NAN, 0.0],
                values: Default::default(),
                comment: String::new(),
            });
        }
        for n in &mut g.nodes {
            if let Some(d) = descriptor(&n.kind) {
                for p in d.inputs.iter().filter(|p| p.ty.is_data()) {
                    if wild && f.below(3) == 0 {
                        n.values.insert(p.name.into(), f.value());
                    } else if !wild && (p.required || f.below(3) == 0) {
                        let v = match (p.choices.is_empty(), p.ty) {
                            (false, _) => Value::Text(p.choices[f.below(p.choices.len())].into()),
                            (true, PinType::Text) => Value::Text(["fire", "Brick", "n", "key:Space"][f.below(4)].into()),
                            (true, ty) => f.value().coerce(ty),
                        };
                        n.values.insert(p.name.into(), v);
                    }
                }
                if matches!(d.kind, "variable.get" | "variable.set") && f.below(2) == 0 {
                    n.values.insert("name".into(), Value::Text("n".into()));
                }
            }
        }
        for _ in 0..f.below(count * 3) {
            let (a, b) = (&g.nodes[f.below(g.nodes.len())], &g.nodes[f.below(g.nodes.len())]);
            let pin = |n: &Node, out: bool, f: &mut Fuzz| {
                descriptor(&n.kind).map_or("x".to_owned(), |d| {
                    let ps = if out { &d.outputs } else { &d.inputs };
                    if ps.is_empty() { "x".to_owned() } else { ps[f.below(ps.len())].name.to_owned() }
                })
            };
            let link = Link { from: PinRef::new(a.id, pin(a, true, &mut f)), to: PinRef::new(b.id, pin(b, false, &mut f)) };
            if wild {
                g.links.push(link);
            } else {
                let _ = g.connect(link.from, link.to);
            }
        }
        let text = g.to_json().unwrap_or_default();
        let _ = Graph::from_json(&text);
        let cut = text.len() * (round % 7) / 7;
        let _ = Graph::from_json(text.get(..cut).unwrap_or(""));
        let Ok(_) = compile(&g) else { continue };
        compiled += 1;
        let hero = GameObject::new(ObjectId(1), "Hero").with(graph_behaviour("fuzz"));
        let mut other = GameObject::new(ObjectId(2), "Other").with(graph_behaviour("fuzz"));
        other.tags.push("n".into());
        let mut w = World::new(game(vec![hero, other]), None).unwrap();
        let mut sys = LogicSystem::new(round as u64).with_limits(Limits { per_run: 2_000, per_step: 20_000, stack: 16, delays: 8 });
        sys.add_graph(&g).unwrap();
        sys.start(&mut w).unwrap();
        for k in 0..12 {
            w.input.begin_frame();
            if k % 3 == 0 {
                w.input.press("key:Space");
            } else {
                w.input.release("key:Space");
            }
            w.emit(GameEvent::Message { name: "n".into(), from: Some(ObjectId(2)), data: serde_json::json!([1, 2, 3]) });
            w.emit(GameEvent::Collision { a: ObjectId(1), b: ObjectId(2), impulse: f64::NAN });
            w.step(&mut [&mut sys], DT).unwrap();
            for o in &w.scene.objects {
                assert!(o.transform.is_finite(), "round {round}: {:?}", o.transform);
            }
        }
    }
    assert!(compiled > 100, "only {compiled} fuzzed graphs compiled");
}

#[test]
fn hostile_sizes_are_refused() {
    let mut g = Graph::new("big");
    for i in 0..=MAX_NODES {
        g.nodes.push(Node { id: NodeId(i as u32), kind: "maths.add".into(), position: [0.0; 2], values: Default::default(), comment: String::new() });
    }
    assert_eq!(validate(&g)[0].code, ErrorCode::TooLarge);
    assert!(g.add_node("maths.add", [0.0; 2]).is_err());
    // many flow nodes all reading one long chain of pure nodes would repeat the chain in every
    // block; the compiler stops at its instruction cap
    let mut g = Graph::new("wide");
    let mut prev: Option<NodeId> = None;
    for _ in 0..1500 {
        let n = g.add_node("maths.add", [0.0; 2]).unwrap();
        if let Some(p) = prev {
            g.connect(PinRef::new(p, "result"), PinRef::new(n, "a")).unwrap();
        }
        prev = Some(n);
    }
    for _ in 0..1500 {
        let p = g.add_node("debug.print", [0.0; 2]).unwrap();
        g.connect(PinRef::new(prev.unwrap(), "result"), PinRef::new(p, "value")).unwrap();
    }
    assert_eq!(validate(&g).first().map(|e| e.code), Some(ErrorCode::TooLarge));
}
