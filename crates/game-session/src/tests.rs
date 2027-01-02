use solidcraft_game_core::{
    Camera, Component, Game, GameObject, InputAction, InputMap, ObjectId, Prefab, Projection, Scene, SceneSettings, Transform,
};

use crate::*;

const SID: &str = "test-session";

fn game() -> Game {
    let mut level = Scene::new("Level");
    level.add(GameObject::new(ObjectId(1), "Ground")).unwrap();
    level.add(GameObject::new(ObjectId(2), "Tank")).unwrap();
    let mut turret = GameObject::new(ObjectId(3), "Turret");
    turret.parent = Some(ObjectId(2));
    level.add(turret).unwrap();
    let mut barrel = GameObject::new(ObjectId(4), "Barrel");
    barrel.parent = Some(ObjectId(3));
    level.add(barrel).unwrap();
    level.add(GameObject::new(ObjectId(5), "Camera").with(Component::Camera(Camera::default()))).unwrap();
    let brick = Prefab { name: "Brick".into(), objects: vec![GameObject::new(ObjectId(1), "Brick")] };
    Game { name: "Test".into(), start_scene: "Level".into(), scenes: vec![level], prefabs: vec![brick], ..Game::default() }
}

fn level() -> Target {
    Target::Scene("Level".into())
}

fn at(x: f64) -> Transform {
    Transform::from_translation([x, 0.0, 0.0])
}

type P = Peer<LocalTransport>;

/// Polls every peer until a whole round brings nothing new.
fn settle(peers: &mut [&mut P]) {
    for _ in 0..100 {
        let mut quiet = true;
        for p in peers.iter_mut() {
            if !p.poll().is_empty() {
                quiet = false;
            }
        }
        if quiet && peers.iter().all(|p| p.is_synced()) {
            return;
        }
    }
}

fn three() -> (LocalBus, P, P, P) {
    let bus = LocalBus::new();
    let mut host = Peer::host(SID, WindowId(10), WindowRole::Scene, game(), bus.connect()).unwrap();
    let mut obj = Peer::join(SID, WindowId(20), WindowRole::Object, bus.connect()).unwrap();
    let mut view = Peer::join(SID, WindowId(30), WindowRole::Game, bus.connect()).unwrap();
    settle(&mut [&mut host, &mut obj, &mut view]);
    assert!(obj.is_synced() && view.is_synced());
    (bus, host, obj, view)
}

fn assert_same(a: &P, b: &P) {
    assert_eq!(a.session(), b.session(), "windows {:?} and {:?} disagree", a.window(), b.window());
}

// ---- edit operations ----

fn every_op() -> Vec<EditOp> {
    let t = level();
    vec![
        EditOp::AddObject { target: t.clone(), object: GameObject::new(ObjectId(9), "New") },
        EditOp::RemoveObject { target: t.clone(), id: ObjectId(2) },
        EditOp::SetTransform { target: t.clone(), id: ObjectId(1), transform: at(3.0) },
        EditOp::SetName { target: t.clone(), id: ObjectId(1), name: "Floor".into() },
        EditOp::SetParent { target: t.clone(), id: ObjectId(1), parent: Some(ObjectId(5)) },
        EditOp::SetParent { target: t.clone(), id: ObjectId(3), parent: None },
        EditOp::SetActive { target: t.clone(), id: ObjectId(5), active: false },
        EditOp::SetTags { target: t.clone(), id: ObjectId(2), tags: vec!["enemy".into()] },
        EditOp::AddComponent {
            target: t.clone(),
            id: ObjectId(5),
            index: Some(0),
            component: Component::Custom { kind: "x".into(), data: 1.into() },
        },
        EditOp::RemoveComponent { target: t.clone(), id: ObjectId(5), index: 0 },
        EditOp::SetComponent {
            target: t.clone(),
            id: ObjectId(5),
            index: 0,
            component: Component::Camera(Camera { projection: Projection::Orthographic { half_height: 5.0 }, ..Camera::default() }),
        },
        EditOp::AddScene { scene: Scene::new("Menu"), index: Some(0) },
        EditOp::SetSceneSettings { scene: "Level".into(), settings: SceneSettings { fixed_dt: 0.01, ..SceneSettings::default() } },
        EditOp::SetStartScene { name: String::new() },
        EditOp::AddPrefab { prefab: Prefab { name: "Tank".into(), objects: vec![] }, index: None },
        EditOp::RemovePrefab { name: "Brick".into() },
        EditOp::AddObject { target: Target::Prefab("Brick".into()), object: GameObject::new(ObjectId(2), "Crack") },
        EditOp::SetTransform { target: Target::Prefab("Brick".into()), id: ObjectId(1), transform: at(1.0) },
        EditOp::SetInputMap { input: InputMap { actions: vec![InputAction { name: "fire".into(), ..Default::default() }] } },
    ]
}

#[test]
fn every_op_is_undone_exactly_by_its_inverse() {
    for op in every_op() {
        let mut g = game();
        let before = g.clone();
        let label = op.label().to_owned();
        let inverse = ops::apply(&mut g, op.clone()).unwrap_or_else(|e| panic!("{label}: {e}"));
        assert_ne!(g, before, "{label} changed nothing");
        let redo = ops::apply(&mut g, inverse).unwrap();
        assert_eq!(g, before, "{label} not undone");
        ops::apply(&mut g, redo).unwrap();
        let mut once = before.clone();
        ops::apply(&mut once, op).unwrap();
        assert_eq!(g, once, "{label} not redone");
    }
}

#[test]
fn removing_a_subtree_and_undoing_restores_order() {
    let mut g = game();
    let before = g.clone();
    let inv = ops::apply(&mut g, EditOp::RemoveObject { target: level(), id: ObjectId(2) }).unwrap();
    let names: Vec<_> = g.scenes[0].objects.iter().map(|o| o.name.as_str()).collect();
    assert_eq!(names, ["Ground", "Camera"]);
    ops::apply(&mut g, inv).unwrap();
    assert_eq!(g, before);
}

#[test]
fn a_failing_batch_changes_nothing() {
    let mut g = game();
    let before = g.clone();
    let batch = EditOp::Batch {
        label: "move two".into(),
        ops: vec![
            EditOp::SetTransform { target: level(), id: ObjectId(1), transform: at(1.0) },
            EditOp::RemoveObject { target: level(), id: ObjectId(3) },
            EditOp::SetName { target: level(), id: ObjectId(77), name: "nobody".into() },
        ],
    };
    assert!(ops::apply(&mut g, batch).is_err());
    assert_eq!(g, before);
    let ok = EditOp::Batch {
        label: "move two".into(),
        ops: vec![
            EditOp::SetTransform { target: level(), id: ObjectId(1), transform: at(1.0) },
            EditOp::RemoveObject { target: level(), id: ObjectId(3) },
        ],
    };
    let inv = ops::apply(&mut g, ok).unwrap();
    ops::apply(&mut g, inv).unwrap();
    assert_eq!(g, before);
}

#[test]
fn bad_ops_are_refused_and_change_nothing() {
    let nan = Transform { translation: [f64::NAN, 0.0, 0.0], ..Transform::IDENTITY };
    let deep = (0..10).fold(EditOp::SetInputMap { input: Default::default() }, |op, _| EditOp::Batch { label: "b".into(), ops: vec![op] });
    let bad = vec![
        EditOp::SetTransform { target: level(), id: ObjectId(1), transform: nan },
        EditOp::AddObject { target: level(), object: GameObject::new(ObjectId(1), "duplicate") },
        EditOp::AddObject { target: Target::Scene("Nowhere".into()), object: GameObject::new(ObjectId(9), "x") },
        EditOp::SetParent { target: level(), id: ObjectId(2), parent: Some(ObjectId(4)) },
        EditOp::SetName { target: level(), id: ObjectId(1), name: "x".repeat(10_000) },
        EditOp::RemoveComponent { target: level(), id: ObjectId(1), index: 3 },
        EditOp::RemoveScene { name: "Level".into() },
        EditOp::AddScene { scene: Scene::new("Level"), index: None },
        EditOp::SetSceneSettings { scene: "Level".into(), settings: SceneSettings { fixed_dt: 0.0, ..SceneSettings::default() } },
        EditOp::InsertObjects { target: level(), objects: vec![(3, GameObject::new(ObjectId(50), "a")), (1, GameObject::new(ObjectId(51), "b"))] },
        EditOp::Batch { label: "big".into(), ops: vec![EditOp::SetInputMap { input: Default::default() }; ops::MAX_BATCH_OPS + 1] },
        deep,
    ];
    for op in bad {
        let mut g = game();
        let label = op.label().to_owned();
        assert!(ops::apply(&mut g, op).is_err(), "{label} accepted");
        assert_eq!(g, game(), "{label} changed the game");
    }
}

// ---- the session ----

#[test]
fn host_and_two_replicas_converge_under_interleaved_edits() {
    let (_bus, mut host, mut obj, mut view) = three();
    // Each window edits without waiting for the others, including the same object.
    let mut rng = 0x2545_f491_u64;
    for i in 0..300u32 {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        let who = rng % 3;
        let id = ObjectId(1 + (rng >> 8) % 5);
        let op = match (rng >> 16) % 4 {
            0 => EditOp::SetTransform { target: level(), id, transform: at(i as f64) },
            1 => EditOp::SetName { target: level(), id, name: format!("n{i}") },
            2 => EditOp::SetActive { target: level(), id, active: i.is_multiple_of(2) },
            _ => EditOp::SetTags { target: level(), id, tags: vec![format!("t{i}")] },
        };
        let p = match who {
            0 => &mut host,
            1 => &mut obj,
            _ => &mut view,
        };
        p.edit(op).unwrap();
        if rng.is_multiple_of(7) {
            p.poll();
        }
    }
    settle(&mut [&mut host, &mut obj, &mut view]);
    assert_same(&host, &obj);
    assert_same(&host, &view);
    assert_eq!(obj.pending(), 0);
    assert_eq!(host.session().undo.len(), 300);
    assert_eq!(host.refused_frames() + obj.refused_frames() + view.refused_frames(), 0);
}

#[test]
fn the_last_move_the_host_orders_wins_everywhere() {
    let (_bus, mut host, mut obj, mut view) = three();
    obj.edit(EditOp::SetTransform { target: level(), id: ObjectId(2), transform: at(1.0) }).unwrap();
    view.edit(EditOp::SetTransform { target: level(), id: ObjectId(2), transform: at(2.0) }).unwrap();
    // The host reads the object editor's request first (it was sent first).
    settle(&mut [&mut host, &mut obj, &mut view]);
    let x = host.session().game.scenes[0].get(ObjectId(2)).unwrap().transform.translation[0];
    assert_eq!(x, 2.0);
    assert_same(&host, &obj);
    assert_same(&host, &view);
}

#[test]
fn a_late_window_gets_a_snapshot_and_keeps_up() {
    let (bus, mut host, mut obj, mut view) = three();
    obj.edit(EditOp::SetName { target: level(), id: ObjectId(1), name: "Floor".into() }).unwrap();
    settle(&mut [&mut host, &mut obj, &mut view]);
    host.edit(EditOp::AddObject { target: level(), object: GameObject::new(ObjectId(8), "Crate") }).unwrap();
    settle(&mut [&mut host, &mut obj, &mut view]);
    let mut late = Peer::join(SID, WindowId(40), WindowRole::Scene, bus.connect()).unwrap();
    // The late window asks for something before it has the session: it waits, then goes out.
    let id = late.edit(EditOp::SetActive { target: level(), id: ObjectId(8), active: false }).unwrap();
    assert!(id > 0 && !late.is_synced());
    settle(&mut [&mut host, &mut obj, &mut view, &mut late]);
    assert!(late.is_synced());
    assert_same(&host, &late);
    assert_same(&host, &obj);
    assert!(!host.session().game.scenes[0].get(ObjectId(8)).unwrap().active);
    assert_eq!(host.session().windows.len(), 4);
    // Its history came with it: it can undo what others did before it joined.
    assert_eq!(late.session().undo_label(), Some("set active"));
    late.undo().unwrap();
    late.undo().unwrap();
    settle(&mut [&mut host, &mut obj, &mut view, &mut late]);
    assert!(host.session().game.scenes[0].get(ObjectId(8)).is_none());
    assert_same(&host, &late);
    assert_same(&host, &view);
}

#[test]
fn undo_and_redo_work_across_windows() {
    let (_bus, mut host, mut obj, mut view) = three();
    obj.edit(EditOp::RemoveObject { target: level(), id: ObjectId(2) }).unwrap();
    settle(&mut [&mut host, &mut obj, &mut view]);
    assert!(view.session().game.scenes[0].get(ObjectId(4)).is_none());
    assert!(view.session().can_undo());
    // The Scene Editor (host) undoes the GameObject Editor's removal.
    host.undo().unwrap();
    settle(&mut [&mut host, &mut obj, &mut view]);
    assert_eq!(obj.session().game, game());
    assert_eq!(obj.session().redo_label(), Some("remove object"));
    // The Game View redoes it.
    view.redo().unwrap();
    settle(&mut [&mut host, &mut obj, &mut view]);
    assert!(host.session().game.scenes[0].get(ObjectId(2)).is_none());
    assert_same(&host, &obj);
    assert_same(&host, &view);
    // A new edit clears redo everywhere.
    obj.undo().unwrap();
    settle(&mut [&mut host, &mut obj, &mut view]);
    obj.edit(EditOp::SetName { target: level(), id: ObjectId(1), name: "x".into() }).unwrap();
    settle(&mut [&mut host, &mut obj, &mut view]);
    assert!(!view.session().can_redo());
    assert!(view.redo().is_err());
    assert_same(&host, &view);
}

#[test]
fn selection_prefab_and_cameras_are_shared_and_tidied() {
    let (_bus, mut host, mut obj, mut view) = three();
    obj.select(Selection::single(level(), ObjectId(3))).unwrap();
    obj.request(Request::OpenPrefab { prefab: Some("Brick".into()) }).unwrap();
    let mut cam = SceneCamera::default();
    cam.turn(0.3, 0.1);
    obj.set_camera(cam.clone()).unwrap();
    settle(&mut [&mut host, &mut obj, &mut view]);
    assert!(view.session().selection.contains(&level(), ObjectId(3)));
    assert_eq!(view.session().open_prefab.as_deref(), Some("Brick"));
    assert_eq!(view.session().windows[&WindowId(20)].camera, cam);
    // Removing the selected object's parent drops it from the selection; removing the prefab
    // closes it.
    host.edit(EditOp::RemoveObject { target: level(), id: ObjectId(2) }).unwrap();
    host.edit(EditOp::RemovePrefab { name: "Brick".into() }).unwrap();
    settle(&mut [&mut host, &mut obj, &mut view]);
    assert!(obj.session().selection.is_empty());
    assert_eq!(obj.session().open_prefab, None);
    assert!(obj.select(Selection::single(level(), ObjectId(99))).is_err());
    assert_same(&host, &view);
}

#[test]
fn play_pause_step_and_stop() {
    let (_bus, mut host, mut obj, mut view) = three();
    assert!(view.play(PlayControl::Step { steps: 1 }).is_err(), "step needs a paused game");
    view.play(PlayControl::Play).unwrap();
    settle(&mut [&mut host, &mut obj, &mut view]);
    assert_eq!(obj.session().play.mode, PlayMode::Playing);
    assert_eq!(obj.session().play.generation, 1);
    // Edits wait until the game stops.
    assert!(obj.edit(EditOp::SetName { target: level(), id: ObjectId(1), name: "x".into() }).is_err());
    assert!(host.edit(EditOp::SetName { target: level(), id: ObjectId(1), name: "x".into() }).is_err());
    view.play(PlayControl::Pause).unwrap();
    settle(&mut [&mut host, &mut obj, &mut view]);
    view.play(PlayControl::Step { steps: 3 }).unwrap();
    obj.play(PlayControl::Step { steps: 1 }).unwrap();
    view.play(PlayControl::SetTimeScale { scale: 0.25 }).unwrap();
    settle(&mut [&mut host, &mut obj, &mut view]);
    assert_eq!(host.session().play.steps_requested, 4);
    assert_eq!(host.session().play.time_scale, 0.25);
    assert!(view.play(PlayControl::SetTimeScale { scale: f64::NAN }).is_err());
    assert!(view.play(PlayControl::Step { steps: MAX_STEPS + 1 }).is_err());
    view.play(PlayControl::Stop).unwrap();
    settle(&mut [&mut host, &mut obj, &mut view]);
    assert_eq!(host.session().play.mode, PlayMode::Editing);
    obj.edit(EditOp::SetName { target: level(), id: ObjectId(1), name: "x".into() }).unwrap();
    settle(&mut [&mut host, &mut obj, &mut view]);
    assert_same(&host, &obj);
    assert_same(&host, &view);
}

#[test]
fn stats_reach_every_window_without_touching_history() {
    let (_bus, mut host, mut obj, mut view) = three();
    let seq = host.session().seq;
    view.report_stats(GameViewStats { fps: 60.0, steps: 120, ..Default::default() });
    settle(&mut [&mut host, &mut obj, &mut view]);
    assert_eq!(host.stats()[&WindowId(30)].steps, 120);
    assert_eq!(obj.stats()[&WindowId(30)].fps, 60.0);
    assert_eq!(host.session().seq, seq);
}

#[test]
fn when_the_host_leaves_the_smallest_replica_takes_over() {
    let (_bus, mut host, mut obj, mut view) = three();
    host.edit(EditOp::SetName { target: level(), id: ObjectId(1), name: "before".into() }).unwrap();
    settle(&mut [&mut host, &mut obj, &mut view]);
    // The Game View asks for something the old host never answers.
    view.edit(EditOp::SetName { target: level(), id: ObjectId(2), name: "in flight".into() }).unwrap();
    host.leave();
    drop(host);
    settle(&mut [&mut obj, &mut view]);
    assert!(obj.is_host());
    assert!(!view.is_host());
    assert_eq!(view.session().host, WindowId(20));
    assert_eq!(view.session().windows.len(), 2);
    assert_eq!(obj.session().game.scenes[0].get(ObjectId(2)).unwrap().name, "in flight");
    view.undo().unwrap();
    view.undo().unwrap();
    settle(&mut [&mut obj, &mut view]);
    assert_eq!(obj.session().game, game());
    assert_same(&obj, &view);
    assert_eq!(view.pending(), 0);
}

#[test]
fn a_replica_that_misses_frames_catches_up() {
    let (_bus, mut host, mut obj, mut view) = three();
    // Drop everything the Game View was sent.
    host.edit(EditOp::SetName { target: level(), id: ObjectId(1), name: "a".into() }).unwrap();
    host.edit(EditOp::SetName { target: level(), id: ObjectId(1), name: "b".into() }).unwrap();
    while view_recv(&mut view) {}
    host.edit(EditOp::SetName { target: level(), id: ObjectId(1), name: "c".into() }).unwrap();
    settle(&mut [&mut host, &mut obj, &mut view]);
    assert_same(&host, &view);
    assert_eq!(view.session().game.scenes[0].get(ObjectId(1)).unwrap().name, "c");
}

/// Throws away one frame waiting for `p` by reading it off its transport.
fn view_recv(p: &mut P) -> bool {
    p.transport_mut().try_recv().is_some()
}

#[test]
fn a_replica_that_joins_before_the_host_waits_for_it() {
    let bus = LocalBus::new();
    let mut obj = Peer::join(SID, WindowId(20), WindowRole::Object, bus.connect()).unwrap();
    settle(&mut [&mut obj]);
    assert!(!obj.is_synced());
    let mut host = Peer::host(SID, WindowId(10), WindowRole::Scene, game(), bus.connect()).unwrap();
    settle(&mut [&mut host, &mut obj]);
    assert!(obj.is_synced());
    assert_same(&host, &obj);
}

// ---- hostile frames ----

fn inject(bus: &LocalBus, frame: &str) {
    bus.connect().send(frame).unwrap();
}

#[test]
fn hostile_frames_are_refused_without_harm() {
    let (bus, mut host, mut obj, mut view) = three();
    let before = host.session().clone();
    let good = |from: u64, msg: Message| Envelope::new(SID, WindowId(from), msg).encode().unwrap();
    let mut other_version = serde_json::to_value(Envelope::new(SID, WindowId(20), Message::Resync)).unwrap();
    other_version["v"] = 99.into();
    let frames = vec![
        other_version.to_string(),
        "not json at all".to_owned(),
        "{}".to_owned(),
        "[1,2,3]".to_owned(),
        r#"{"v":1,"session":"test-session","from":20,"msg":{"msg":"warp"}}"#.to_owned(),
        r#"{"v":1,"session":"test-session","from":-5,"msg":{"msg":"resync"}}"#.to_owned(),
        format!("{}{}", "[".repeat(100_000), "]".repeat(100_000)),
        format!(r#"{{"v":1,"session":"test-session","from":20,"msg":{{"msg":"hello","role":"{}"}}}}"#, "x".repeat(MAX_FRAME_BYTES)),
        // Well formed but not acceptable: an unknown window's request, a NaN-free but absurd
        // camera, a spoofed sequenced change from someone who is not the host.
        good(77, Message::Request { id: 1, request: Box::new(Request::Undo) }),
        good(20, Message::Request { id: 99, request: Box::new(Request::PlayControl { control: PlayControl::SetTimeScale { scale: 1e9 } }) }),
        good(
            20,
            Message::Request { id: 100, request: Box::new(Request::SetCamera { camera: SceneCamera { distance: -1.0, ..SceneCamera::default() } }) },
        ),
        good(
            77,
            Message::Sequenced {
                seq: before.seq + 1,
                origin: WindowId(77),
                id: 0,
                change: Change::Request { request: Box::new(Request::Edit { op: EditOp::RemoveScene { name: "Level".into() } }) },
            },
        ),
        good(
            77,
            Message::Snapshot {
                to: WindowId(30),
                session: Box::new(Session {
                    windows: Default::default(),
                    play: PlayState { time_scale: -1.0, ..Default::default() },
                    ..Session::default()
                }),
            },
        ),
        // Another session's frames are not even looked at.
        Envelope::new("elsewhere", WindowId(20), Message::Bye).encode().unwrap(),
    ];
    for f in &frames {
        inject(&bus, f);
    }
    settle(&mut [&mut host, &mut obj, &mut view]);
    assert_eq!(host.session().game, before.game);
    assert_eq!(host.session().windows, before.windows);
    assert_eq!(host.session().play, before.play);
    assert!(host.refused_frames() >= 7, "host refused {}", host.refused_frames());
    assert!(view.refused_frames() >= 1);
    assert_same(&host, &obj);
    assert_same(&host, &view);
    // Still works afterwards.
    obj.edit(EditOp::SetName { target: level(), id: ObjectId(1), name: "fine".into() }).unwrap();
    settle(&mut [&mut host, &mut obj, &mut view]);
    assert_same(&host, &view);
}

#[test]
fn decode_checks_version_session_and_size() {
    let frame = Envelope::new(SID, WindowId(1), Message::Bye).encode().unwrap();
    assert!(Envelope::decode(&frame, SID).is_ok());
    assert_eq!(Envelope::decode(&frame, "other"), Err(SessionError::OtherSession));
    let v2 = frame.replace("\"v\":1", "\"v\":2");
    assert_eq!(Envelope::decode(&v2, SID), Err(SessionError::Version { got: 2, want: PROTOCOL_VERSION }));
    let huge = " ".repeat(MAX_FRAME_BYTES + 1);
    assert!(matches!(Envelope::decode(&huge, SID), Err(SessionError::TooLarge(_))));
    // A snapshot too large to send is refused on the way out, not sent.
    let big = Message::Hello { role: WindowRole::Scene, host: false };
    assert!(Envelope::new(&"s".repeat(10), WindowId(1), big).encode().is_ok());
}

#[test]
fn a_flooded_bus_drops_the_oldest_and_replicas_resync() {
    let (bus, mut host, mut obj, mut view) = three();
    for i in 0..(MAX_QUEUED_FRAMES + 10) {
        host.edit(EditOp::SetTransform { target: level(), id: ObjectId(1), transform: at(i as f64) }).unwrap();
    }
    assert!(bus.dropped() > 0);
    settle(&mut [&mut host, &mut obj, &mut view]);
    assert_same(&host, &obj);
    assert_same(&host, &view);
}

#[test]
fn two_hosts_for_one_session_settle_on_the_smaller_id() {
    let bus = LocalBus::new();
    let mut a = Peer::host(SID, WindowId(5), WindowRole::Scene, game(), bus.connect()).unwrap();
    let mut b = Peer::host(SID, WindowId(3), WindowRole::Game, Game::default(), bus.connect()).unwrap();
    settle(&mut [&mut a, &mut b]);
    assert!(b.is_host() && !a.is_host());
    assert!(a.is_synced());
    assert_same(&a, &b);
}

// ---- launch and cameras ----

#[test]
fn launch_reads_the_url_query() {
    assert_eq!(Launch::from_query("?window=game&session=ab-12"), Launch { role: WindowRole::Game, session: Some("ab-12".into()) });
    assert_eq!(Launch::from_query("window=object"), Launch { role: WindowRole::Object, session: None });
    assert_eq!(Launch::from_query(""), Launch { role: WindowRole::Scene, session: None });
    assert_eq!(Launch::from_query("?window=evil&session=a%20b"), Launch { role: WindowRole::Scene, session: None });
    assert_eq!(Launch::from_query(&format!("?session={}", "a".repeat(65))).session, None);
    let q = Launch::query(WindowRole::Object, "s1");
    assert_eq!(Launch::from_query(&q), Launch { role: WindowRole::Object, session: Some("s1".into()) });
}

#[test]
fn scene_camera_orbits_flies_and_frames() {
    let mut c = SceneCamera::default();
    let pivot = c.pivot;
    c.turn(1.0, 0.2);
    assert_eq!(c.pivot, pivot, "orbit keeps the pivot");
    c.navigation = Navigation::Fly;
    let eye = c.eye();
    c.turn(0.5, -0.1);
    let e2 = c.eye();
    assert!((0..3).all(|i| (eye[i] - e2[i]).abs() < 1e-9), "fly keeps the eye");
    c.turn(0.0, 10.0);
    assert!(c.pitch <= MAX_PITCH);
    c.fly(1.0, 0.0, 0.0, 1.0);
    c.zoom(0.0);
    c.zoom(f64::NAN);
    c.turn(f64::INFINITY, 0.0);
    c.frame([-1.0, -1.0, -1.0], [1.0, 1.0, 1.0]);
    assert_eq!(c.pivot, [0.0; 3]);
    c.toggle_projection();
    assert!(matches!(c.projection, Projection::Orthographic { .. }));
    c.toggle_projection();
    c.check().unwrap();
    // The view matrix takes the pivot in front of the eye (negative camera z).
    let m = c.view_matrix();
    let z = m[2] as f64 * c.pivot[0] + m[6] as f64 * c.pivot[1] + m[10] as f64 * c.pivot[2] + m[14] as f64;
    assert!((z + c.distance).abs() < 1e-3, "pivot at camera z {z}, distance {}", c.distance);
    assert!(SceneCamera { pitch: 3.0, ..SceneCamera::default() }.check().is_err());
}

#[test]
fn scene_camera_snaps_to_axes_and_takes_a_pose() {
    let mut c = SceneCamera::default();
    let near = |a: [f64; 3], b: [f64; 3]| (0..3).all(|i| (a[i] - b[i]).abs() < 1e-6);
    for dir in [[0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [-1.0, 0.0, 0.0], [0.0, -1.0, 0.0]] {
        c.look_along(dir);
        assert!(near(c.forward(), dir), "{dir:?} -> {:?}", c.forward());
    }
    let yaw = c.yaw;
    c.look_along([0.0, 0.0, -1.0]);
    assert!((c.pitch - MAX_PITCH).abs() < 1e-12 && (c.yaw - yaw).abs() < 1e-12, "top keeps the heading");
    c.look_along([0.0; 3]);
    c.look_along([f64::NAN, 0.0, 0.0]);
    c.check().unwrap();
    c.set_pose([3.0, 4.0, 5.0], [1.0, 0.0, 0.0]);
    assert!(near(c.eye(), [3.0, 4.0, 5.0]));
    assert!(near(c.forward(), [1.0, 0.0, 0.0]));
    let (r, u) = c.right_up();
    assert!(near(r, [0.0, -1.0, 0.0]) && near(u, [0.0, 0.0, 1.0]), "{r:?} {u:?}");
}

#[test]
fn a_waiting_replica_refuses_a_snapshot_that_does_not_check() {
    let bus = LocalBus::new();
    let mut obj = Peer::join(SID, WindowId(20), WindowRole::Object, bus.connect()).unwrap();
    let mut bad = Session::new(game());
    bad.game.scenes[0].objects[2].parent = Some(ObjectId(404));
    let frame = Envelope::new(SID, WindowId(66), Message::Snapshot { to: WindowId(20), session: Box::new(bad) }).encode().unwrap();
    inject(&bus, &frame);
    obj.poll();
    assert!(!obj.is_synced());
    assert_eq!(obj.refused_frames(), 1);
    let mut host = Peer::host(SID, WindowId(10), WindowRole::Scene, game(), bus.connect()).unwrap();
    settle(&mut [&mut host, &mut obj]);
    assert_same(&host, &obj);
}

#[test]
fn a_huge_selection_is_checked_quickly() {
    let mut g = game();
    for i in 100..20_100 {
        g.scenes[0].add(GameObject::new(ObjectId(i), "crate")).unwrap();
    }
    let bus = LocalBus::new();
    let mut host = Peer::host(SID, WindowId(1), WindowRole::Scene, g, bus.connect()).unwrap();
    let all = Selection { objects: (100..20_100).map(|i| ObjectRef { target: level(), id: ObjectId(i) }).collect() };
    let start = std::time::Instant::now();
    host.select(all).unwrap();
    host.edit(EditOp::RemoveObject { target: level(), id: ObjectId(100) }).unwrap();
    assert_eq!(host.session().selection.objects.len(), 19_999);
    assert!(start.elapsed().as_secs() < 5, "took {:?}", start.elapsed());
}

// ---- the queue transport the engine keeps its peer on ----

/// Carries every queued frame to every other queue, as a broadcast channel would.
fn relay(peers: &mut [&mut Peer<QueueTransport>]) {
    let sent: Vec<(usize, Vec<String>)> = peers.iter_mut().enumerate().map(|(i, p)| (i, p.transport_mut().take_outgoing())).collect();
    for (from, frames) in sent {
        for (i, p) in peers.iter_mut().enumerate() {
            if i != from {
                for f in &frames {
                    p.transport_mut().push_incoming(f.clone());
                }
            }
        }
    }
}

#[test]
fn queue_transports_carried_by_hand_share_a_session() {
    let mut host = Peer::host(SID, WindowId(1), WindowRole::Scene, game(), QueueTransport::new()).unwrap();
    let mut view = Peer::join(SID, WindowId(2), WindowRole::Game, QueueTransport::new()).unwrap();
    for _ in 0..8 {
        relay(&mut [&mut host, &mut view]);
        host.poll();
        view.poll();
    }
    assert!(view.is_synced());
    view.edit(EditOp::SetName { target: level(), id: ObjectId(1), name: "Floor".into() }).unwrap();
    for _ in 0..8 {
        relay(&mut [&mut host, &mut view]);
        host.poll();
        view.poll();
    }
    assert_eq!(host.session().game.scenes[0].objects[0].name, "Floor");
    assert_eq!(host.session(), view.session());
}

#[test]
fn a_full_queue_drops_its_oldest_frames() {
    let mut q = QueueTransport::new();
    for i in 0..MAX_QUEUED_FRAMES + 3 {
        q.push_incoming(i.to_string());
    }
    assert_eq!(q.dropped(), 3);
    assert_eq!(q.try_recv().as_deref(), Some("3"));
}
