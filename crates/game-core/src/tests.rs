use crate::*;

fn sample() -> Game {
    let mut scene = Scene::new("main");
    let root = scene.add(GameObject::new(ObjectId(1), "Paddle").at(Transform::from_translation([1.0, 0.0, 0.0]))).unwrap_or(ObjectId(0));
    let mut child = GameObject::new(ObjectId(2), "Tip").at(Transform::from_translation([0.0, 2.0, 0.0]));
    child.parent = Some(root);
    scene.add(child).ok();
    let brick = Prefab { name: "Brick".into(), objects: vec![GameObject::new(ObjectId(1), "Brick").with(Component::Collider(Collider::default()))] };
    Game { name: "Test".into(), start_scene: "main".into(), scenes: vec![scene], prefabs: vec![brick], ..Game::default() }
}

#[test]
fn round_trips_through_json() {
    let g = sample();
    let text = g.to_json().unwrap_or_default();
    assert_eq!(Game::from_json(&text).ok(), Some(g));
}

#[test]
fn world_transform_composes_parents() {
    let g = sample();
    let t = g.scenes[0].world_transform(ObjectId(2)).unwrap_or_default();
    assert_eq!(t.translation, [1.0, 2.0, 0.0]);
}

#[test]
fn refuses_parent_loops_and_bad_files() {
    let mut g = sample();
    assert!(matches!(g.scenes[0].set_parent(ObjectId(1), Some(ObjectId(2))), Err(GameError::ParentLoop { .. })));
    g.scenes[0].objects[0].parent = Some(ObjectId(2));
    assert!(g.scenes[0].validate().is_err());
    for bad in ["", "{", "[1]", "null", r#"{"format":"other"}"#, r#"{"format":"solidcraft-game/1","start_scene":"nope"}"#] {
        assert!(Game::from_json(bad).is_err(), "{bad}");
    }
}

struct Spawner;
impl System for Spawner {
    fn name(&self) -> &str {
        "spawner"
    }
    fn step(&mut self, world: &mut World, _dt: f64) -> Result<(), GameError> {
        if world.frame == 0 {
            world.spawn("Brick", Transform::IDENTITY, None)?;
        }
        Ok(())
    }
}

#[test]
fn world_spawns_steps_and_despawns() {
    let Ok(mut w) = World::new(sample(), None) else { panic!("world") };
    let mut s = Spawner;
    let steps = w.advance(&mut [&mut s], 0.05).unwrap_or(0);
    assert_eq!(steps, 3);
    assert_eq!(w.scene.objects.len(), 3);
    let spawned = w.drain_events().into_iter().find_map(|e| match e {
        GameEvent::Spawned { id, .. } => Some(id),
        _ => None,
    });
    let Some(id) = spawned else { panic!("spawned") };
    w.despawn(id);
    w.step(&mut [], 1.0 / 60.0).ok();
    assert_eq!(w.scene.objects.len(), 2);
    assert!(w.advance(&mut [], f64::NAN).is_ok());
}

#[test]
fn input_actions_combine_keys_and_axes() {
    let map = InputMap {
        actions: vec![InputAction {
            name: "throttle".into(),
            positive: vec![InputBinding("key:W".into())],
            negative: vec![InputBinding("key:S".into())],
        }],
    };
    let mut i = InputState::default();
    i.press("key:W");
    assert_eq!(i.action(&map, "throttle"), 1.0);
    assert!(i.action_pressed(&map, "throttle"));
    i.begin_frame();
    i.press("key:S");
    assert_eq!(i.action(&map, "throttle"), 0.0);
    i.set_axis("key:W", f64::NAN);
    assert_eq!(i.action(&map, "throttle"), -1.0);
}

#[test]
fn baked_meshes_refuse_bad_indices() {
    let mut m = BakedMesh { positions: vec![[0.0; 3]; 3], normals: vec![[0.0, 0.0, 1.0]; 3], indices: vec![0, 1, 2], ..BakedMesh::default() };
    assert!(m.validate().is_ok());
    m.indices[2] = 7;
    assert!(m.validate().is_err());
    m.indices[2] = 2;
    m.positions[0][0] = f32::NAN;
    assert!(m.validate().is_err());
}

// ---- queries ------------------------------------------------------------------------------

fn tree() -> Scene {
    let mut s = Scene::new("tree");
    let add = |id: u64, parent: Option<u64>, x: f64, tags: &[&str]| {
        let mut o = GameObject::new(ObjectId(id), format!("o{id}")).at(Transform::from_translation([x, 0.0, 0.0]));
        o.parent = parent.map(ObjectId);
        o.tags = tags.iter().map(|t| (*t).to_owned()).collect();
        o
    };
    // Listed children-first on purpose: hierarchy order must not depend on list order.
    let objects = vec![
        add(3, Some(2), 100.0, &["enemy"]),
        add(1, None, 1.0, &[]),
        add(2, Some(1), 10.0, &["enemy", "boss"]),
        add(4, Some(1), 20.0, &[]),
        add(5, None, 2.0, &["enemy"]),
    ];
    s.objects = objects;
    s.objects[3].components.push(Component::Camera(Camera::default()));
    s.objects[4].components.push(Component::Camera(Camera::default()));
    s
}

#[test]
fn index_orders_the_hierarchy_and_finds_tags_and_kinds() {
    let s = tree();
    assert!(s.validate().is_ok());
    let ix = s.index();
    assert_eq!(ix.hierarchy_order(), &[ObjectId(1), ObjectId(2), ObjectId(3), ObjectId(4), ObjectId(5)]);
    assert_eq!(ix.roots(), &[ObjectId(1), ObjectId(5)]);
    assert_eq!(ix.children(ObjectId(1)), &[ObjectId(2), ObjectId(4)]);
    assert_eq!(ix.depth(ObjectId(3)), Some(2));
    assert_eq!(ix.with_tag("enemy"), &[ObjectId(2), ObjectId(3), ObjectId(5)]);
    assert_eq!(ix.with_tag("nobody"), &[] as &[ObjectId]);
    assert_eq!(ix.with_component("camera"), &[ObjectId(4), ObjectId(5)]);
    assert_eq!(ix.subtree(ObjectId(2)), vec![ObjectId(2), ObjectId(3)]);
    assert_eq!(ix.get(&s, ObjectId(4)).map(|o| o.name.as_str()), Some("o4"));
    assert_eq!(s.descendants(ObjectId(1)).len(), 4);
    assert_eq!(s.with_tag("boss").count(), 1);
    assert_eq!(s.with_component("camera").count(), 2);
}

#[test]
fn transform_cache_matches_world_transform() {
    let mut s = tree();
    s.objects[2].transform = Transform { rotation: quat_axis(0.7), scale: [2.0, 2.0, 2.0], ..s.objects[2].transform };
    let cache = s.world_transforms();
    assert_eq!(cache.len(), 5);
    for o in &s.objects {
        let Ok(slow) = s.world_transform(o.id) else { panic!("world transform") };
        assert_eq!(cache.get(o.id), Some(slow), "{:?}", o.id);
    }
    assert_eq!(cache.position(ObjectId(4)), Some([21.0, 0.0, 0.0]));
}

fn quat_axis(angle: f64) -> Quat {
    Transform::from_axis_angle([0.0, 0.0, 1.0], angle).rotation
}

#[test]
fn index_survives_broken_scenes() {
    let mut s = tree();
    s.objects[1].parent = Some(ObjectId(3)); // 1 -> 3 -> 2 -> 1: a loop
    s.objects.push(GameObject::new(ObjectId(5), "duplicate"));
    let ix = s.index();
    assert_eq!(ix.len(), 5);
    assert!(ix.subtree(ObjectId(1)).len() <= 6);
    assert_eq!(s.world_transforms().len(), 5);
}

// ---- random numbers and timers ------------------------------------------------------------

#[test]
fn rng_is_seeded_and_pinned() {
    let mut a = Rng::new(42);
    let mut b = Rng::new(42);
    let xs: Vec<u64> = (0..4).map(|_| a.next_u64()).collect();
    assert_eq!(xs, (0..4).map(|_| b.next_u64()).collect::<Vec<_>>());
    assert_ne!(Rng::new(1).next_u64(), Rng::new(2).next_u64());
    // Pinned: a change here breaks every recorded replay.
    let mut z = Rng::new(0);
    assert_eq!([z.next_u64(), z.next_u64()], PINNED_SEED_0);
    // Saving and loading continues the same sequence.
    let saved = serde_json::to_string(&a).unwrap_or_default();
    let Ok(mut c) = serde_json::from_str::<Rng>(&saved) else { panic!("rng json") };
    assert_eq!(a.next_u64(), c.next_u64());
    // A zeroed state from a hand-edited save still produces numbers.
    let Ok(mut zero) = serde_json::from_str::<Rng>(r#"{"state":[0,0,0,0]}"#) else { panic!("zero") };
    assert_ne!(zero.next_u64(), 0);
}

// Checked against an independent implementation of SplitMix64 seeding and xoshiro256**.
const PINNED_SEED_0: [u64; 2] = [11091344671253066420, 13793997310169335082];

#[test]
fn rng_ranges_stay_in_bounds() {
    let mut r = Rng::new(7);
    let mut hits = [0u32; 6];
    for _ in 0..6000 {
        let f = r.next_f64();
        assert!((0.0..1.0).contains(&f));
        let v = r.range(5.0, -5.0);
        assert!((-5.0..=5.0).contains(&v));
        let i = r.range_i64(1, 6);
        assert!((1..=6).contains(&i));
        hits[(i - 1) as usize] += 1;
        assert!(r.below(3) < 3);
        let u = r.unit_vector();
        assert!(((u[0] * u[0] + u[1] * u[1] + u[2] * u[2]) - 1.0).abs() < 1e-12);
        let d = r.in_unit_disc();
        assert!(d[0] * d[0] + d[1] * d[1] <= 1.0 + 1e-12);
    }
    assert!(hits.iter().all(|&h| (800..1200).contains(&h)), "{hits:?}");
    assert_eq!(r.below(0), 0);
    assert_eq!(r.range(f64::NAN, 1.0), 0.0);
    assert_eq!(r.range(2.0, f64::INFINITY), 2.0);
    assert!(!r.chance(f64::NAN));
    assert!(r.chance(1.0));
    assert!(!r.chance(0.0));
    let _ = r.range_i64(i64::MIN, i64::MAX);
    assert_eq!(r.pick::<u8>(&[]), None);
    let mut v: Vec<u32> = (0..50).collect();
    r.shuffle(&mut v);
    let mut sorted = v.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, (0..50).collect::<Vec<_>>());
    assert_ne!(v, sorted);
    let mean = (0..20_000).map(|_| r.normal(3.0, 2.0)).sum::<f64>() / 20_000.0;
    assert!((mean - 3.0).abs() < 0.1, "{mean}");
    assert_eq!(r.normal(f64::NAN, 1.0), 0.0);
    let mut f1 = Rng::new(9);
    let mut child = f1.fork();
    assert_ne!(child.next_u64(), f1.next_u64());
}

#[test]
fn timers_fire_in_order_and_repeat() {
    let Ok(mut w) = World::new(sample(), None) else { panic!("world") };
    let dt = 0.1;
    let Ok(once) = w.after(0.25, "once", None) else { panic!("after") };
    let Ok(_) = w.every(0.2, "tick", Some(ObjectId(1))) else { panic!("every") };
    assert!(w.after(f64::NAN, "bad", None).is_err());
    assert!(w.every(0.0, "bad", None).is_err());
    assert!(w.after(-1.0, "bad", None).is_err());
    let mut fired = Vec::new();
    for _ in 0..10 {
        w.step(&mut [], dt).ok();
        for e in w.drain_events() {
            if let GameEvent::Message { name, .. } = e {
                fired.push((w.frame, name));
            }
        }
    }
    let ticks = fired.iter().filter(|(_, n)| n == "tick").count();
    assert_eq!(ticks, 4, "{fired:?}"); // due 0.2, 0.4, 0.6, 0.8 (time before the last step is 0.9)
    let once_at: Vec<u64> = fired.iter().filter(|(_, n)| n == "once").map(|(f, _)| *f).collect();
    assert_eq!(once_at, vec![4]); // fires at the start of the step beginning at t = 0.3
    assert!(w.timers.get(once).is_none());
    // Despawning the target cancels its timers.
    w.despawn(ObjectId(1));
    w.step(&mut [], dt).ok();
    assert!(w.timers.is_empty());
}

#[test]
fn a_fast_timer_falls_behind_without_spinning() {
    let mut t = Timers::default();
    let Ok(_) = t.every(0.0, MIN_PERIOD_FOR_TEST, "fast", None) else { panic!("every") };
    let fired = t.take_due(1.0);
    assert_eq!(fired.len(), 64);
    assert!(t.take_due(1.0).is_empty());
}

const MIN_PERIOD_FOR_TEST: f64 = 1e-4;

// ---- edit ops -----------------------------------------------------------------------------

fn round_trip(scene: &mut Scene, op: &EditOp) -> EditOp {
    let before = scene.clone();
    let Ok(inv) = op.apply(scene) else { panic!("apply {op:?}") };
    assert!(scene.validate().is_ok());
    // The op and its inverse go over the wire as JSON.
    let text = serde_json::to_string(&inv).unwrap_or_default();
    let Ok(inv2) = serde_json::from_str::<EditOp>(&text) else { panic!("inverse json {text}") };
    let after = scene.clone();
    let Ok(redo) = inv2.apply(scene) else { panic!("undo {inv2:?}") };
    assert_eq!(*scene, before, "undo of {op:?}");
    let Ok(_) = redo.apply(scene) else { panic!("redo") };
    assert_eq!(*scene, after, "redo of {op:?}");
    inv
}

#[test]
fn every_edit_op_undoes_and_redoes() {
    let mut s = tree();
    let ops = vec![
        EditOp::AddObject { object: GameObject::new(ObjectId(9), "new").at(Transform::from_translation([1.0, 2.0, 3.0])), index: Some(1) },
        EditOp::RemoveObject { id: ObjectId(1) },
        EditOp::SetTransform { id: ObjectId(2), transform: Transform::from_translation([0.0, 5.0, 0.0]) },
        EditOp::SetComponent { id: ObjectId(4), kind: "camera".into(), nth: 0, component: None },
        EditOp::SetComponent { id: ObjectId(4), kind: "light".into(), nth: 0, component: Some(Component::Light(Light::default())) },
        EditOp::SetComponent {
            id: ObjectId(5),
            kind: "camera".into(),
            nth: 0,
            component: Some(Component::Camera(Camera { priority: 3, ..Camera::default() })),
        },
        EditOp::InsertComponent { id: ObjectId(1), index: 0, component: Component::Light(Light::default()) },
        EditOp::Reparent { id: ObjectId(4), parent: Some(ObjectId(3)) },
        EditOp::Reparent { id: ObjectId(2), parent: None },
        EditOp::Rename { id: ObjectId(3), name: "Turret".into() },
        EditOp::SetActive { id: ObjectId(3), active: false },
        EditOp::SetTags { id: ObjectId(3), tags: vec!["player".into()] },
        EditOp::MoveObject { id: ObjectId(5), index: 0 },
        EditOp::SetSettings { settings: SceneSettings { gravity: [0.0, -9.81, 0.0], ..SceneSettings::default() } },
        EditOp::SetObject { object: GameObject::new(ObjectId(2), "replaced") },
        EditOp::Batch { ops: vec![EditOp::Rename { id: ObjectId(1), name: "a".into() }, EditOp::RemoveObject { id: ObjectId(2) }] },
    ];
    for op in &ops {
        round_trip(&mut tree(), op);
    }
    // In sequence too, each on the result of the last.
    for i in [0, 2, 3, 6, 7, 1] {
        round_trip(&mut s, &ops[i]);
    }
}

#[test]
fn refused_edit_ops_change_nothing() {
    let mut s = tree();
    let before = s.clone();
    let bad = vec![
        EditOp::AddObject { object: GameObject::new(ObjectId(1), "dup"), index: None },
        EditOp::AddObject {
            object: {
                let mut o = GameObject::new(ObjectId(9), "orphan");
                o.parent = Some(ObjectId(77));
                o
            },
            index: None,
        },
        EditOp::RemoveObject { id: ObjectId(77) },
        EditOp::SetTransform { id: ObjectId(1), transform: Transform::from_translation([f64::NAN, 0.0, 0.0]) },
        EditOp::Reparent { id: ObjectId(1), parent: Some(ObjectId(3)) },
        EditOp::SetObject {
            object: {
                let mut o = GameObject::new(ObjectId(1), "loop");
                o.parent = Some(ObjectId(3));
                o
            },
        },
        EditOp::SetComponent { id: ObjectId(1), kind: "camera".into(), nth: 0, component: None },
        EditOp::SetComponent { id: ObjectId(1), kind: "camera".into(), nth: 3, component: Some(Component::Camera(Camera::default())) },
        EditOp::SetComponent { id: ObjectId(1), kind: "light".into(), nth: 0, component: Some(Component::Camera(Camera::default())) },
        EditOp::RemoveComponent { id: ObjectId(1), index: 0 },
        EditOp::SetSettings { settings: SceneSettings { fixed_dt: 0.0, ..SceneSettings::default() } },
        EditOp::RestoreObjects { objects: vec![(0, GameObject::new(ObjectId(1), "dup"))] },
        // A batch whose second step fails rolls back its first.
        EditOp::Batch { ops: vec![EditOp::Rename { id: ObjectId(1), name: "x".into() }, EditOp::RemoveObject { id: ObjectId(77) }] },
    ];
    for op in bad {
        assert!(op.apply(&mut s).is_err(), "{op:?}");
        assert_eq!(s, before, "{op:?}");
    }
}

#[test]
fn history_undoes_and_redoes_game_ops() {
    let mut g = sample();
    let original = g.clone();
    let mut h = EditHistory::new(2);
    let ops = [
        GameOp::scene("main", EditOp::Rename { id: ObjectId(1), name: "Bat".into() }),
        GameOp::SetPrefab { prefab: Prefab { name: "Ball".into(), objects: vec![GameObject::new(ObjectId(1), "Ball")] } },
        GameOp::AddScene { scene: Scene::new("level2"), index: None },
    ];
    for op in &ops {
        assert!(h.apply(&mut g, op).is_ok());
    }
    assert_eq!(g.scenes.len(), 2);
    assert_eq!(h.undo(&mut g).ok(), Some(true));
    assert_eq!(h.undo(&mut g).ok(), Some(true));
    assert_eq!(h.undo(&mut g).ok(), Some(false)); // the limit dropped the oldest step
    assert_eq!(g.scenes[0].objects[0].name, "Bat");
    assert!(g.prefab("Ball").is_none());
    assert_eq!(h.redo(&mut g).ok(), Some(true));
    assert!(g.prefab("Ball").is_some());
    assert!(h.can_redo());
    let Ok(inv) = GameOp::scene("main", EditOp::Rename { id: ObjectId(1), name: "Paddle".into() }).apply(&mut g) else { panic!("rename") };
    let _ = inv;
    let mut fresh = original.clone();
    assert!(GameOp::RemoveScene { name: "main".into() }.apply(&mut fresh).is_err()); // the start scene
    assert!(GameOp::scene("nope", EditOp::Rename { id: ObjectId(1), name: "x".into() }).apply(&mut fresh).is_err());
    assert!(GameOp::SetStartScene { name: "nope".into() }.apply(&mut fresh).is_err());
    assert_eq!(fresh, original);
}

// ---- prefabs ------------------------------------------------------------------------------

/// A tank prefab with a nested turret prefab (which has a barrel).
fn tank_game() -> Game {
    let mut barrel = GameObject::new(ObjectId(2), "Barrel").at(Transform::from_translation([0.0, 1.0, 0.0]));
    barrel.parent = Some(ObjectId(1));
    let turret =
        Prefab { name: "Turret".into(), objects: vec![GameObject::new(ObjectId(1), "TurretRoot").with(Component::Light(Light::default())), barrel] };
    let hull = GameObject::new(ObjectId(1), "Hull").with(Component::RigidBody(RigidBody::default()));
    let Ok(mut placeholder) = PrefabInstance::placeholder(ObjectId(5), "Turret", "Turret") else { panic!("placeholder") };
    placeholder.parent = Some(ObjectId(1));
    placeholder.transform = Transform::from_translation([0.0, 0.0, 2.0]);
    let mut track = GameObject::new(ObjectId(3), "Track");
    track.parent = Some(ObjectId(1));
    track.tags = vec!["track".into()];
    let tank = Prefab { name: "Tank".into(), objects: vec![hull, placeholder, track] };
    Game { name: "Tanks".into(), start_scene: "main".into(), scenes: vec![Scene::new("main")], prefabs: vec![tank, turret], ..Game::default() }
}

#[test]
fn nested_prefabs_expand_with_stable_keys() {
    let g = tank_game();
    let Ok(flat) = g.expand_prefab("Tank") else { panic!("expand") };
    let keys: Vec<&str> = flat.iter().map(|f| f.key.as_str()).collect();
    assert_eq!(keys, vec!["1", "5", "5/2", "3"]);
    assert_eq!(flat[1].object.name, "Turret"); // the placeholder's name
    assert_eq!(flat[1].parent.as_deref(), Some("1"));
    assert_eq!(flat[2].parent.as_deref(), Some("5"));
    assert!(flat[1].object.component(PREFAB_INSTANCE_KIND).is_none());
    assert!(flat[1].object.component("light").is_some());

    // A prefab that contains itself, directly or not, is refused, not expanded forever.
    let mut looped = g.clone();
    if let Some(p) = looped.prefabs.iter_mut().find(|p| p.name == "Turret")
        && let Ok(o) = PrefabInstance::placeholder(ObjectId(9), "Again", "Tank")
    {
        p.objects.push(o);
    }
    assert!(looped.expand_prefab("Tank").is_err());
    assert!(g.expand_prefab("Nope").is_err());
}

#[test]
fn instances_record_revert_and_sync() {
    let mut g = tank_game();
    let mut s = g.scenes[0].clone();
    let Ok(root) = s.instantiate(&g, "Tank", Transform::from_translation([10.0, 0.0, 0.0]), None) else { panic!("instantiate") };
    assert_eq!(s.objects.len(), 4);
    assert!(s.validate().is_ok());
    let Ok(Some(link)) = s.get(root).map_or(Ok(None), PrefabInstance::read) else { panic!("link") };
    let barrel = link.objects.get("5/2").copied().unwrap_or(ObjectId(0));
    let track = link.objects.get("3").copied().unwrap_or(ObjectId(0));
    assert_eq!(s.world_transform(barrel).map(|t| t.translation).ok(), Some([10.0, 1.0, 2.0]));

    // Edit the instance: rename the barrel, drop the track, move the root (not an override).
    let edits = EditOp::Batch {
        ops: vec![
            EditOp::Rename { id: barrel, name: "Long barrel".into() },
            EditOp::RemoveObject { id: track },
            EditOp::SetTransform { id: root, transform: Transform::from_translation([20.0, 0.0, 0.0]) },
            EditOp::SetComponent { id: root, kind: "light".into(), nth: 0, component: Some(Component::Light(Light::default())) },
        ],
    };
    assert!(edits.apply(&mut s).is_ok());
    assert!(s.record_overrides(&g, root).is_ok());
    let Ok(ovs) = g.instance_overrides(&s, root) else { panic!("overrides") };
    assert_eq!(ovs.len(), 3, "{ovs:?}");
    assert!(ovs.contains(&PrefabOverride { object: "3".into(), change: PrefabChange::Removed }));

    // The prefab changes: the hull gains a tag and the turret's barrel moves. Sync keeps the
    // instance's overrides and takes the rest.
    if let Some(p) = g.prefabs.iter_mut().find(|p| p.name == "Tank") {
        p.objects[0].tags.push("vehicle".into());
    }
    if let Some(p) = g.prefabs.iter_mut().find(|p| p.name == "Turret") {
        p.objects[1].transform = Transform::from_translation([0.0, 3.0, 0.0]);
    }
    assert!(s.sync_instance(&g, root).is_ok());
    assert!(s.validate().is_ok());
    let o = |s: &Scene, id| s.get(id).cloned().unwrap_or_else(|| GameObject::new(ObjectId(0), "missing"));
    assert_eq!(o(&s, root).tags, vec!["vehicle".to_owned()]);
    assert_eq!(o(&s, root).transform.translation, [20.0, 0.0, 0.0]);
    assert_eq!(o(&s, barrel).name, "Long barrel");
    assert_eq!(o(&s, barrel).transform.translation, [0.0, 3.0, 0.0]);
    assert!(s.get(track).is_none());
    assert_eq!(s.objects.len(), 3);

    // Revert brings back the prefab as it is, track included, and keeps the placement.
    let mut reverted = s.clone();
    assert!(reverted.revert_instance(&g, root).is_ok());
    assert!(reverted.validate().is_ok());
    assert_eq!(reverted.objects.len(), 4);
    assert_eq!(o(&reverted, barrel).name, "Barrel");
    assert_eq!(o(&reverted, root).transform.translation, [20.0, 0.0, 0.0]);
    assert!(o(&reverted, root).component("light").is_none());
    let Ok(Some(l)) = reverted.get(root).map_or(Ok(None), PrefabInstance::read) else { panic!("link") };
    assert!(l.overrides.is_empty());
    assert_eq!(g.instance_overrides(&reverted, root).ok().map(|v| v.len()), Some(0));

    // Revert is one undoable op.
    let Ok(op) = g.revert_instance_op(&s, root) else { panic!("op") };
    let before = s.clone();
    let Ok(inv) = op.apply(&mut s) else { panic!("apply") };
    assert!(inv.apply(&mut s).is_ok());
    assert_eq!(s, before);
}

#[test]
fn applying_an_instance_updates_the_prefab_and_every_instance() {
    let mut g = tank_game();
    let mut s = g.scenes[0].clone();
    let Ok(a) = s.instantiate(&g, "Tank", Transform::IDENTITY, None) else { panic!("a") };
    let Ok(b) = s.instantiate(&g, "Tank", Transform::from_translation([5.0, 0.0, 0.0]), None) else { panic!("b") };
    g.scenes[0] = s;
    let link = |g: &Game, root| g.scenes[0].get(root).and_then(|o| PrefabInstance::read(o).ok().flatten()).unwrap_or_default();
    let la = link(&g, a);
    let a_track = la.objects.get("3").copied().unwrap_or(ObjectId(0));
    let a_barrel = la.objects.get("5/2").copied().unwrap_or(ObjectId(0));
    // Instance A: a new antenna under the hull, a renamed track, a re-tagged barrel.
    let next = g.scenes[0].next_id();
    let mut antenna = GameObject::new(next, "Antenna");
    antenna.parent = Some(a);
    let edit = GameOp::scene(
        "main",
        EditOp::Batch {
            ops: vec![
                EditOp::AddObject { object: antenna, index: None },
                EditOp::Rename { id: a_track, name: "Left track".into() },
                EditOp::SetTags { id: a_barrel, tags: vec!["gun".into()] },
            ],
        },
    );
    assert!(edit.apply(&mut g).is_ok());
    let before = g.clone();
    let Ok(op) = g.apply_instance_op("main", a) else { panic!("apply op") };
    let Ok(undo) = op.apply(&mut g) else { panic!("apply") };
    assert!(g.validate().is_ok());

    // The prefab took the changes: the track renamed, the antenna added, the barrel's tag as an
    // override on the turret placeholder.
    let Some(tank) = g.prefab("Tank") else { panic!("tank") };
    assert!(tank.objects.iter().any(|o| o.name == "Left track"));
    assert!(tank.objects.iter().any(|o| o.name == "Antenna" && o.parent == Some(ObjectId(1))));
    let Some(Ok(Some(pl))) = tank.objects.iter().find(|o| o.id == ObjectId(5)).map(PrefabInstance::read) else { panic!("placeholder") };
    assert_eq!(pl.overrides, vec![PrefabOverride { object: "2".into(), change: PrefabChange::Tags { tags: vec!["gun".into()] } }]);

    // Instance B was synced: it has an antenna and the renamed track.
    let lb = link(&g, b);
    let scene = &g.scenes[0];
    let names_b: Vec<&str> = lb.objects.values().filter_map(|id| scene.get(*id)).map(|o| o.name.as_str()).collect();
    assert!(names_b.contains(&"Antenna") && names_b.contains(&"Left track"), "{names_b:?}");
    let b_barrel = lb.objects.get("5/2").and_then(|id| scene.get(*id)).map(|o| o.tags.clone());
    assert_eq!(b_barrel, Some(vec!["gun".to_owned()]));
    // A has no overrides left and owns the antenna.
    let la = link(&g, a);
    assert!(la.overrides.is_empty());
    assert_eq!(la.objects.len(), 5);
    assert_eq!(g.instance_overrides(&g.scenes[0], a).ok().map(|v| v.len()), Some(0));
    assert_eq!(scene.objects.len(), 10, "{:#?}", scene.objects.iter().map(|o| (o.id, o.name.clone(), o.parent)).collect::<Vec<_>>());

    // One undo puts everything back.
    assert!(undo.apply(&mut g).is_ok());
    assert_eq!(g, before);
}

#[test]
fn spawning_expands_nested_prefabs() {
    let g = tank_game();
    let Ok(mut w) = World::new(g, None) else { panic!("world") };
    let Ok(root) = w.spawn("Tank", Transform::from_translation([0.0, 0.0, 1.0]), None) else { panic!("spawn") };
    assert_eq!(w.scene.objects.len(), 4);
    assert!(w.scene.validate().is_ok());
    assert!(w.scene.objects.iter().all(|o| o.prefab.as_deref() == Some("Tank")));
    w.refresh_transforms();
    let barrel = w.scene.find("Barrel").map(|o| o.id).unwrap_or(ObjectId(0));
    assert_eq!(w.world_transform(barrel).map(|t| t.translation), Some([0.0, 1.0, 3.0]));
    assert_eq!(w.scene.get(root).map(|o| o.name.as_str()), Some("Hull"));
    assert!(w.spawn("Tank", Transform::from_translation([f64::NAN, 0.0, 0.0]), None).is_err());
    assert!(w.spawn("Tank", Transform::IDENTITY, Some(ObjectId(999))).is_err());
    assert_eq!(w.scene.objects.len(), 4);
}

// ---- scenes -------------------------------------------------------------------------------

fn two_scene_game() -> Game {
    let mut g = sample();
    let mut menu = Scene::new("menu");
    menu.objects.push(GameObject::new(ObjectId(1), "Title"));
    let mut hud = Scene::new("hud");
    hud.objects.push(GameObject::new(ObjectId(1), "Score"));
    let mut label = GameObject::new(ObjectId(2), "Label");
    label.parent = Some(ObjectId(1));
    hud.objects.push(label);
    g.scenes.push(menu);
    g.scenes.push(hud);
    g
}

struct SceneSwitcher;
impl System for SceneSwitcher {
    fn name(&self) -> &str {
        "switcher"
    }
    fn step(&mut self, world: &mut World, _dt: f64) -> Result<(), GameError> {
        if world.frame == 1 {
            world.request_scene(SceneRequest::Single { scene: "menu".into() });
            world.request_scene(SceneRequest::Additive { scene: "nope".into() });
        }
        Ok(())
    }
}

#[test]
fn scenes_load_replace_add_and_unload() {
    let Ok(mut w) = World::with_seed(two_scene_game(), None, 5) else { panic!("world") };
    assert_eq!(w.scene.objects.len(), 2);
    let Ok(ids) = w.load_scene_additive("hud") else { panic!("additive") };
    assert_eq!(ids, vec![ObjectId(3), ObjectId(4)]);
    assert_eq!(w.scene.get(ObjectId(4)).and_then(|o| o.parent), Some(ObjectId(3)));
    assert!(w.scene.validate().is_ok());
    let Ok(ids2) = w.load_scene_additive("hud") else { panic!("twice") };
    assert_eq!(ids2, vec![ObjectId(5), ObjectId(6)]);
    assert_eq!(w.additive_scenes().len(), 2);
    let Ok(gone) = w.unload_scene("hud") else { panic!("unload") };
    assert_eq!(gone, vec![ObjectId(5), ObjectId(6)]);
    assert!(w.unload_scene("menu").is_err());
    assert!(w.load_scene_additive("nope").is_err());

    // A behaviour asks for a new scene mid-step: it loads when the step ends; the bad request
    // reports an error message and changes nothing.
    let mut sw = SceneSwitcher;
    w.drain_events();
    w.step(&mut [&mut sw], 0.01).ok();
    w.step(&mut [&mut sw], 0.01).ok();
    assert_eq!(w.scene.name, "menu");
    assert_eq!(w.scene.objects.len(), 1);
    assert!(w.additive_scenes().is_empty());
    let names: Vec<String> =
        w.drain_events().into_iter().filter_map(|e| if let GameEvent::Message { name, .. } = e { Some(name) } else { None }).collect();
    assert_eq!(names, vec![SCENE_LOADED.to_owned(), "scene_error".to_owned()]);
}

#[test]
fn additive_scenes_renumber_prefab_links() {
    let mut g = tank_game();
    let mut level = Scene::new("level");
    assert!(level.instantiate(&g, "Tank", Transform::IDENTITY, None).is_ok());
    g.scenes.push(level);
    let Ok(mut w) = World::new(g, None) else { panic!("world") };
    let Ok(_) = w.spawn("Turret", Transform::IDENTITY, None) else { panic!("spawn") };
    let Ok(ids) = w.load_scene_additive("level") else { panic!("additive") };
    let Some(root) = w.scene.get(ids[0]) else { panic!("root") };
    let Ok(Some(link)) = PrefabInstance::read(root) else { panic!("link") };
    let mut linked: Vec<ObjectId> = link.objects.values().copied().collect();
    linked.sort();
    let mut expect = ids.clone();
    expect.sort();
    assert_eq!(linked, expect);
}

// ---- format -------------------------------------------------------------------------------

#[test]
fn format_versions_upgrade_or_refuse() {
    assert_eq!(format::format_version("solidcraft-game/1"), Some(1));
    assert_eq!(format::format_version("solidcraft-game/x"), None);
    assert_eq!(format::format_tag(format::FORMAT_VERSION), FORMAT);
    // No format: the v0 API wrote none, so it reads as the current version.
    assert!(Game::from_json("{}").is_ok());
    let newer = Game::from_json(r#"{"format":"solidcraft-game/2"}"#);
    assert!(matches!(&newer, Err(GameError::Format(m)) if m.contains("newer")), "{newer:?}");
    for bad in [r#"{"format":"solidcraft-game/0"}"#, r#"{"format":7}"#, r#"{"format":"solidcraft-game/99999999999"}"#, "[]", "1"] {
        assert!(Game::from_json(bad).is_err(), "{bad}");
    }
    // Unknown fields (from a newer minor build) are ignored.
    assert!(Game::from_json(r#"{"format":"solidcraft-game/1","future_field":{"a":1}}"#).is_ok());
    // Two scenes with one name, a prefab that does not hold together.
    assert!(Game::from_json(r#"{"scenes":[{"name":"a"},{"name":"a"}]}"#).is_err());
    assert!(Game::from_json(r#"{"prefabs":[{"name":"p","objects":[{"id":1,"name":"x","parent":9}]}]}"#).is_err());
    let huge = " ".repeat(format::MAX_GAME_JSON_BYTES + 1);
    assert!(Game::from_json(&huge).is_err());
}

#[test]
fn the_documented_example_loads() {
    let text = include_str!("../../../docs/game-engine/wiki/examples/core-game.json");
    let g = match Game::from_json(text) {
        Ok(g) => g,
        Err(e) => panic!("example game.json: {e}"),
    };
    let Ok(mut w) = World::new(g.clone(), None) else { panic!("world") };
    assert!(w.spawn("Brick", Transform::IDENTITY, None).is_ok());
    let Some(level) = g.scene("level1") else { panic!("level") };
    let Some(root) = level.instance_roots().next() else { panic!("instance") };
    assert_eq!(g.instance_overrides(level, root.id).ok().map(|v| v.len()), Some(1));
    let mut s = level.clone();
    assert!(s.sync_instance(&g, root.id).is_ok());
    assert_eq!(&s, level, "the example's instance is already in sync");
}

#[test]
fn the_wiki_pages_examples_load() {
    let page = include_str!("../../../docs/game-engine/wiki/core.md");
    let blocks: Vec<&str> = page.split("```json").skip(1).filter_map(|b| b.split("```").next()).collect();
    let Some(game) = blocks.first() else { panic!("no json block") };
    let g = match Game::from_json(game) {
        Ok(g) => g,
        Err(e) => panic!("wiki example: {e}"),
    };
    let Some(main) = g.scene("main") else { panic!("main") };
    assert_eq!(g.instance_overrides(main, ObjectId(2)).ok().map(|v| v.len()), Some(1));
    let mut s = main.clone();
    assert!(s.sync_instance(&g, ObjectId(2)).is_ok());
    assert_eq!(&s, main);
    let Some(ops) = blocks.get(1) else { panic!("no op block") };
    for line in ops.lines().filter(|l| !l.trim().is_empty()) {
        let edit = serde_json::from_str::<EditOp>(line).map(|_| ()).or_else(|_| serde_json::from_str::<GameOp>(line).map(|_| ()));
        assert!(edit.is_ok(), "{line}");
    }
}

// ---- joints and animation ----------------------------------------------------------------

fn hinge_model() -> BakedModel {
    let part = |path: &str, at: [f64; 3]| BakedPart { path: path.into(), transform: Transform::from_translation(at), ..BakedPart::default() };
    BakedModel {
        design: "models/hinge.sc".into(),
        parts: vec![part("Base", [0.0; 3]), part("Arm", [1.0, 0.0, 0.0]), part("Slide", [1.0, 0.0, 0.5])],
        joints: vec![
            BakedJoint {
                name: "yaw".into(),
                kind: "revolute".into(),
                parent: "Base".into(),
                child: "Arm".into(),
                frame: Transform::IDENTITY,
                limits: Some([-1.0, 1.0]),
            },
            BakedJoint {
                name: "lift".into(),
                kind: "slider".into(),
                parent: "Arm".into(),
                child: "Slide".into(),
                frame: Transform::from_translation([0.0, 0.0, 0.5]),
                limits: Some([0.0, 0.2]),
            },
        ],
        ..BakedModel::default()
    }
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

#[test]
fn joints_set_clamp_drive_and_move_their_parts() {
    let model = hinge_model();
    assert!(model.validate().is_ok());
    let mut joints = joint::Joints::from_baked(&model);
    assert_eq!(joints.names(), vec!["yaw".to_owned(), "lift".to_owned()]);
    let Some(yaw) = joints.get_mut("yaw") else { panic!("yaw") };
    assert_eq!(yaw.motion(), JointMotion::Angle);
    assert!(close(yaw.set(5.0), 1.0), "clamped to the upper limit");
    assert!(close(yaw.set(f64::NAN), 1.0), "a NaN keeps the value");
    assert!(yaw.drive(-3.0, 0.5).is_ok());
    assert_eq!(yaw.target, Some(-1.0));
    assert!(yaw.drive(f64::INFINITY, 1.0).is_err());
    // 0.5 rad/s for 1 s moves half a radian, then it arrives and the drive ends.
    for _ in 0..10 {
        joints.step(0.1);
    }
    let Some(yaw) = joints.get("yaw") else { panic!("yaw") };
    assert!(close(yaw.value, 0.5), "{}", yaw.value);
    assert!(close(yaw.velocity, -0.5));
    for _ in 0..40 {
        joints.step(0.1);
    }
    let Some(yaw) = joints.get("yaw") else { panic!("yaw") };
    assert!(close(yaw.value, -1.0) && yaw.target.is_none());

    // Turn the arm a quarter turn: the arm's part swings from +X to +Y about the base's origin,
    // and the slide on it (lifted 0.1) follows.
    if let Some(j) = joints.get_mut("yaw") {
        j.set(std::f64::consts::FRAC_PI_2);
    }
    if let Some(j) = joints.get_mut("lift") {
        j.set(0.1);
    }
    let Some(yaw) = joints.get_mut("yaw") else { panic!("yaw") };
    yaw.limits = None;
    yaw.set(std::f64::consts::FRAC_PI_2);
    let placed = joints.part_transforms(&model);
    let at = |p: &str| placed.get(p).map(|t| t.translation).unwrap_or([9.0; 3]);
    let near = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-9);
    assert!(near(at("Base"), [0.0; 3]));
    assert!(near(at("Arm"), [0.0, 1.0, 0.0]), "{:?}", at("Arm"));
    assert!(near(at("Slide"), [0.0, 1.0, 0.6]), "{:?}", at("Slide"));

    // The component round-trips on an object and refuses hostile data.
    let mut o = GameObject::new(ObjectId(1), "Hinge");
    assert!(joints.write(&mut o).is_ok());
    assert_eq!(joint::Joints::read(&o).ok().flatten(), Some(joints.clone()));
    let bad = Component::Custom { kind: joint::JOINTS_KIND.into(), data: serde_json::json!({"joints": [{"name": "a"}, {"name": "a"}]}) };
    let o2 = GameObject::new(ObjectId(2), "Bad").with(bad);
    assert!(joint::Joints::read(&o2).is_err());
}

fn clip_json() -> serde_json::Value {
    serde_json::json!({
        "type": "animation", "autoplay": "open",
        "clips": [
            {"name": "open", "tracks": [
                {"property": "joint", "name": "yaw", "keys": [{"t": 0, "v": 0}, {"t": 1, "v": 1, "event": "half"}, {"t": 2, "v": 1}]},
                {"property": "position", "keys": [{"t": 0, "v": [0, 0, 0]}, {"t": 2, "v": [2, 0, 0]}]},
                {"property": "material", "object": "Lamp", "name": "emission", "interpolation": "step", "keys": [{"t": 0, "v": [0, 0, 0]}, {"t": 1.5, "v": [1, 1, 0]}]},
                {"property": "hud", "keys": [{"t": 0, "text": "Opening"}, {"t": 2, "text": "Open"}]}
            ], "events": [{"t": 0.5, "name": "quarter", "data": 7}]},
            {"name": "spin", "wrap": "loop", "duration": 1, "tracks": [
                {"property": "position", "keys": [{"t": 0, "v": [0, 0, 0]}, {"t": 1, "v": [0, 0, 1]}]}
            ]}
        ]
    })
}

fn animated_world() -> World {
    let mut scene = Scene::new("main");
    let mut door = GameObject::new(ObjectId(1), "Door");
    let _ = joint::Joints::from_baked(&hinge_model()).write(&mut door);
    door.components.push(Component::Custom { kind: animation::ANIMATION_KIND.into(), data: clip_json() });
    let _ = scene.add(door);
    let mut lamp = GameObject::new(ObjectId(2), "Lamp");
    lamp.parent = Some(ObjectId(1));
    let _ = scene.add(lamp);
    scene.settings.fixed_dt = 0.25;
    let game = Game { start_scene: "main".into(), scenes: vec![scene], ..Game::default() };
    match World::new(game, None) {
        Ok(w) => w,
        Err(e) => panic!("world: {e}"),
    }
}

fn messages(world: &mut World) -> Vec<String> {
    world
        .drain_events()
        .into_iter()
        .filter_map(|e| match e {
            GameEvent::Message { name, .. } => Some(name),
            _ => None,
        })
        .collect()
}

#[test]
fn clips_sample_as_a_pure_function_of_time() {
    let Ok(anim) = serde_json::from_value::<Animation>(clip_json()) else { panic!("animation") };
    assert!(anim.validate().is_ok());
    let Some(open) = anim.clip("open") else { panic!("open") };
    assert!(close(open.length(), 2.0));
    let joint_at = |t: f64| open.sample(t).number(animation::TrackProperty::Joint, "", "yaw").unwrap_or(f64::NAN);
    assert!(close(joint_at(0.5), 0.5) && close(joint_at(1.5), 1.0) && close(joint_at(9.0), 1.0));
    assert_eq!(open.sample(1.25), open.sample(1.25), "the same time gives the same pose");
    let step = open.sample(1.4).get(animation::TrackProperty::Material, "Lamp", "emission").cloned();
    assert_eq!(step, Some(animation::Sample::Numbers(vec![0.0; 3])), "a step track holds until its next key");

    let mut spin = anim.clip("spin").cloned().unwrap_or_default();
    assert!(close(spin.wrap_time(2.25), 0.25));
    spin.wrap = Wrap::PingPong;
    assert!(close(spin.wrap_time(1.25), 0.75) && close(spin.wrap_time(2.25), 0.25));
    // Smooth keys pass through every key and ease at the ends.
    spin.tracks[0].interpolation = animation::Interpolation::Smooth;
    spin.tracks[0].keys.insert(1, animation::Key { t: 0.5, v: vec![0.0, 0.0, 0.25], ..animation::Key::default() });
    let z = |t: f64| match spin.sample(t).get(animation::TrackProperty::Position, "", "") {
        Some(animation::Sample::Numbers(v)) => v[2],
        _ => f64::NAN,
    };
    assert!(close(z(0.5), 0.25) && close(z(0.0), 0.0) && close(z(1.0), 1.0));
    assert!(z(0.05) < 0.05 * 0.5, "eases out of the first key: {}", z(0.05));

    // Events: forward, across loop cycles and backward.
    let names = |v: Vec<(f64, String, serde_json::Value)>| v.into_iter().map(|e| e.1).collect::<Vec<_>>();
    assert_eq!(names(open.events_between(0.0, 2.0)), vec!["quarter", "half"]);
    assert_eq!(names(open.events_between(0.5, 0.9)), Vec::<String>::new(), "the start time is not included");
    assert_eq!(names(open.events_between(2.0, 0.0)), vec!["half", "quarter"]);
    let mut looping = open.clone();
    looping.wrap = Wrap::Loop;
    assert_eq!(names(looping.events_between(0.0, 4.0)).len(), 4);
    looping.wrap = Wrap::PingPong;
    assert_eq!(names(looping.events_between(0.0, 4.0)), vec!["quarter", "half", "half", "quarter"]);

    // Blending: halfway between two poses.
    let a = spin.sample(0.0);
    let b = spin.sample(1.0);
    let mid = Pose::blend(&a, &b, 0.5);
    assert_eq!(mid.get(animation::TrackProperty::Position, "", ""), Some(&animation::Sample::Numbers(vec![0.0, 0.0, 0.5])));
}

#[test]
fn the_animation_system_plays_fires_events_seeks_and_blends() {
    let mut world = animated_world();
    let mut sys = AnimationSystem::new();
    assert!(sys.start(&mut world).is_ok());
    assert_eq!(messages(&mut world), vec!["hud"], "the first HUD text shows at start");
    let mut fired = Vec::new();
    for _ in 0..4 {
        assert!(world.step(&mut [&mut sys], 0.25).is_ok());
        fired.extend(messages(&mut world));
    }
    assert_eq!(fired, vec!["quarter", "half"]);
    let yaw = |w: &World| joint::joint(w, ObjectId(1), "yaw").map(|j| j.value).unwrap_or(f64::NAN);
    assert!(close(yaw(&world), 1.0));
    let x = |w: &World| w.scene.get(ObjectId(1)).map_or(f64::NAN, |o| o.transform.translation[0]);
    assert!(close(x(&world), 1.0));
    for _ in 0..8 {
        assert!(world.step(&mut [&mut sys], 0.25).is_ok());
        fired.extend(messages(&mut world));
    }
    assert!(fired.ends_with(&["hud".to_owned(), animation::FINISHED_MESSAGE.to_owned()]), "{fired:?}");
    let lamp = world.scene.get(ObjectId(2)).and_then(|o| o.component(animation::MATERIAL_PARAMS_KIND)).cloned();
    assert!(matches!(lamp, Some(Component::Custom { data, .. }) if data["emission"] == serde_json::json!([1.0, 1.0, 0.0])));
    let Ok(s) = animation::state(&world, ObjectId(1)) else { panic!("state") };
    assert!(s.finished && !s.playing && close(s.time, 2.0));

    // Seeking is exact, fires nothing, and the timeline reports it.
    assert!(animation::seek_timeline(&mut world, 0.5).is_ok());
    assert!(messages(&mut world).iter().all(|m| m == "hud"));
    assert!(close(yaw(&world), 0.5) && close(x(&world), 0.5));
    let Some(tl) = animation::timeline(&world) else { panic!("timeline") };
    assert!(close(tl.time, 0.5) && close(tl.length, 2.0) && tl.playing);
    // From there it plays on and passes `half` again.
    for _ in 0..3 {
        assert!(world.step(&mut [&mut sys], 0.25).is_ok());
    }
    assert!(messages(&mut world).contains(&"half".to_owned()));
    assert!(close(yaw(&world), 1.0));

    // A cross-fade to the looping clip: halfway through the fade the position is the blend.
    assert!(animation::play(&mut world, ObjectId(1), "spin", PlayOptions { fade: 1.0, ..PlayOptions::default() }).is_ok());
    for _ in 0..2 {
        assert!(world.step(&mut [&mut sys], 0.25).is_ok());
    }
    let Some(o) = world.scene.get(ObjectId(1)) else { panic!("door") };
    let t = o.transform.translation;
    // The old clip at 1.75 s is at x = 1.75, the new one at 0.5 s is at z = 0.5; the weight is 0.5.
    assert!(close(t[0], 0.875) && close(t[2], 0.25), "{t:?}");
    assert!(animation::play(&mut world, ObjectId(1), "nope", PlayOptions::default()).is_err());
    assert!(animation::stop(&mut world, ObjectId(1)).is_ok());
    assert!(animation::state(&world, ObjectId(1)).is_ok_and(|s| s.clip.is_empty()));
}

#[test]
fn replaying_from_a_seek_matches_playing_through() {
    // The pose after playing to 1.5 s equals the pose after seeking there.
    let mut a = animated_world();
    let mut sys = AnimationSystem::new();
    let _ = sys.start(&mut a);
    for _ in 0..6 {
        let _ = a.step(&mut [&mut sys], 0.25);
    }
    let mut b = animated_world();
    let mut sys_b = AnimationSystem::new();
    let _ = sys_b.start(&mut b);
    let _ = animation::seek_timeline(&mut b, 1.5);
    let pose = |w: &World| w.scene.get(ObjectId(1)).map(|o| (o.transform, joint::Joints::read(o).ok().flatten()));
    let (pa, pb) = (pose(&a), pose(&b));
    let (Some((ta, ja)), Some((tb, jb))) = (pa, pb) else { panic!("poses") };
    assert!((0..3).all(|k| close(ta.translation[k], tb.translation[k])));
    assert_eq!(ja.and_then(|j| j.get("yaw").map(|j| j.value)), jb.and_then(|j| j.get("yaw").map(|j| j.value)));
}

#[test]
fn hostile_animations_are_refused() {
    let bad = [
        serde_json::json!({"clips": [{"name": "a", "duration": -1}]}),
        serde_json::json!({"clips": [{"name": "a", "tracks": [{"property": "position", "keys": [{"t": 1, "v": [0, 0, 0]}, {"t": 0, "v": [0, 0, 0]}]}]}]}),
        serde_json::json!({"clips": [{"name": "a", "tracks": [{"property": "position", "keys": [{"t": 0, "v": [0, 0]}]}]}]}),
        serde_json::json!({"clips": [{"name": "a", "tracks": [{"property": "joint", "keys": [{"t": 0, "v": 1}]}]}]}),
        serde_json::json!({"clips": [{"name": "a", "tracks": [{"property": "joint", "name": "j", "keys": [{"t": 1e300, "v": 1}]}]}]}),
        serde_json::json!({"clips": [{"name": "a", "events": [{"t": 0, "name": ""}]}]}),
        serde_json::json!({"clips": [], "playing": {"clip": "a", "speed": "fast"}}),
        serde_json::json!({"clips": "no"}),
    ];
    for data in bad {
        let o = GameObject::new(ObjectId(1), "x").with(Component::Custom { kind: animation::ANIMATION_KIND.into(), data: data.clone() });
        assert!(Animation::read(&o).is_err(), "{data}");
    }
    let mut world = animated_world();
    if let Some(o) = world.scene.get_mut(ObjectId(1)) {
        if let Some(Component::Custom { data, .. }) = o.component_mut(animation::ANIMATION_KIND) {
            *data = serde_json::json!({"clips": 5});
        }
    }
    let mut sys = AnimationSystem::new();
    assert!(world.step(&mut [&mut sys], 0.25).is_ok(), "a broken component is reported, not fatal");
    assert_eq!(sys.errors().len(), 1);
    assert!(animation::seek_timeline(&mut world, f64::NAN).is_ok());
    assert!(animation::seek(&mut world, ObjectId(1), 0.0).is_err());
    assert!(joint::set_joint(&mut world, ObjectId(1), "yaw", f64::NAN).is_err());
    assert!(joint::set_joint(&mut world, ObjectId(1), "nope", 0.0).is_err());
    assert!(joint::drive_joint(&mut world, ObjectId(9), "yaw", 0.0, 1.0).is_err());
}

#[test]
fn the_animation_page_examples_load() {
    let page = include_str!("../../../docs/game-engine/wiki/animation.md");
    let blocks: Vec<&str> = page.split("```json").skip(1).filter_map(|b| b.split("```").next()).collect();
    assert!(!blocks.is_empty());
    for b in blocks {
        let v: serde_json::Value = match serde_json::from_str(b) {
            Ok(v) => v,
            Err(e) => panic!("not JSON: {e}\n{b}"),
        };
        let o = GameObject::new(ObjectId(1), "x").with(Component::Custom { kind: animation::ANIMATION_KIND.into(), data: v });
        assert!(matches!(Animation::read(&o), Ok(Some(_))), "{b}");
    }
}

// ---- hostile input ------------------------------------------------------------------------

mod hostile {
    use proptest::prelude::*;
    use serde_json::Value;

    use crate::*;

    const KEYS: &[&str] = &[
        "format",
        "name",
        "start_scene",
        "scenes",
        "prefabs",
        "objects",
        "id",
        "parent",
        "transform",
        "translation",
        "rotation",
        "scale",
        "components",
        "type",
        "kind",
        "data",
        "prefab",
        "overrides",
        "object",
        "change",
        "field",
        "tags",
        "active",
        "settings",
        "fixed_dt",
        "input",
        "actions",
        "op",
        "ops",
        "edit",
        "index",
        "component",
        "nth",
        "shape",
        "source",
        "graph",
        "projection",
    ];

    fn json() -> impl Strategy<Value = Value> {
        let leaf = prop_oneof![
            Just(Value::Null),
            any::<bool>().prop_map(Value::Bool),
            any::<i64>().prop_map(Value::from),
            (0u64..20).prop_map(Value::from),
            any::<f64>().prop_map(|v| serde_json::Number::from_f64(v).map_or(Value::Null, Value::Number)),
            prop_oneof![Just("solidcraft-game/1".to_owned()), Just("prefab_instance".to_owned()), Just("camera".to_owned()), ".{0,8}"]
                .prop_map(Value::String),
        ];
        leaf.prop_recursive(6, 64, 8, |inner| {
            prop_oneof![
                prop::collection::vec(inner.clone(), 0..6).prop_map(Value::Array),
                prop::collection::vec((prop::sample::select(KEYS), inner), 0..8)
                    .prop_map(|kv| Value::Object(kv.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())),
            ]
        })
    }

    fn edit_op() -> impl Strategy<Value = EditOp> {
        let id = (0u64..8).prop_map(ObjectId);
        let parent = prop::option::of(0u64..8).prop_map(|p| p.map(ObjectId));
        let num = prop_oneof![-10.0..10.0f64, Just(f64::NAN), Just(f64::INFINITY)];
        let transform = (num.clone(), num).prop_map(|(x, y)| Transform::from_translation([x, y, 0.0]));
        let component = prop_oneof![
            Just(Component::Camera(Camera::default())),
            Just(Component::Light(Light::default())),
            Just(Component::Custom { kind: "hp".into(), data: Value::from(3) }),
        ];
        prop_oneof![
            (id.clone(), parent.clone(), prop::option::of(0usize..10)).prop_map(|(id, parent, index)| EditOp::AddObject {
                object: {
                    let mut o = GameObject::new(id, "n");
                    o.parent = parent;
                    o
                },
                index
            }),
            id.clone().prop_map(|id| EditOp::RemoveObject { id }),
            (id.clone(), transform).prop_map(|(id, transform)| EditOp::SetTransform { id, transform }),
            (id.clone(), prop::sample::select(&["camera", "light", "hp"][..]), 0usize..3, prop::option::of(component.clone()))
                .prop_map(|(id, kind, nth, component)| EditOp::SetComponent { id, kind: kind.into(), nth, component }),
            (id.clone(), 0usize..4, component).prop_map(|(id, index, component)| EditOp::InsertComponent { id, index, component }),
            (id.clone(), 0usize..4).prop_map(|(id, index)| EditOp::RemoveComponent { id, index }),
            (id.clone(), parent.clone()).prop_map(|(id, parent)| EditOp::Reparent { id, parent }),
            (id.clone(), ".{0,4}").prop_map(|(id, name)| EditOp::Rename { id, name }),
            (id.clone(), 0usize..10).prop_map(|(id, index)| EditOp::MoveObject { id, index }),
            (id, parent).prop_map(|(id, parent)| EditOp::SetObject {
                object: {
                    let mut o = GameObject::new(id, "set");
                    o.parent = parent;
                    o
                }
            }),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 512, ..ProptestConfig::default() })]

        /// Random JSON, shaped like a game file or not, never panics the loader.
        #[test]
        fn random_json_never_panics(v in json()) {
            let text = v.to_string();
            let _ = Game::from_json(&text);
            let _ = serde_json::from_str::<EditOp>(&text);
            let _ = serde_json::from_str::<GameOp>(&text);
            let _ = serde_json::from_str::<PrefabInstance>(&text);
            let _ = serde_json::from_str::<Timers>(&text);
            let _ = serde_json::from_str::<crate::Rng>(&text).map(|mut r| r.next_u64());
            let _ = serde_json::from_value::<BakedModel>(v.clone()).map(|m| m.validate());
        }

        /// Random bytes never panic the loader.
        #[test]
        fn random_text_never_panics(text in ".{0,200}") {
            let _ = Game::from_json(&text);
        }

        /// A valid game with random JSON spliced into it loads or is refused, never panics, and
        /// what loads can be played, instanced and edited.
        #[test]
        fn spliced_game_files_never_panic(v in json(), at in 0usize..6) {
            let base = include_str!("../../../docs/game-engine/wiki/examples/core-game.json");
            let Ok(mut doc) = serde_json::from_str::<Value>(base) else { return Ok(()) };
            let slot = match at {
                0 => doc.pointer_mut("/scenes/0/objects/0"),
                1 => doc.pointer_mut("/scenes/1/objects/0/components/0/data"),
                2 => doc.pointer_mut("/prefabs/0/objects/0/components"),
                3 => doc.pointer_mut("/prefabs/1/objects/1"),
                4 => doc.pointer_mut("/input"),
                _ => doc.pointer_mut("/scenes/1/objects/0/components/0/data/overrides"),
            };
            if let Some(slot) = slot {
                *slot = v;
            }
            if let Ok(g) = Game::from_json(&doc.to_string()) {
                for s in &g.scenes {
                    for root in s.instance_roots() {
                        let _ = g.instance_overrides(s, root.id);
                        let _ = g.sync_instance_op(s, root.id).map(|op| op.apply(&mut s.clone()));
                        let _ = g.revert_instance_op(s, root.id);
                        let _ = g.apply_instance_op(&s.name, root.id).map(|op| op.apply(&mut g.clone()));
                    }
                }
                for p in &g.prefabs {
                    let _ = g.expand_prefab(&p.name);
                }
                if let Ok(mut w) = World::new(g.clone(), None) {
                    for p in &g.prefabs {
                        let _ = w.spawn(&p.name, Transform::IDENTITY, None);
                    }
                    let _ = w.advance(&mut [], 0.1);
                }
            }
        }

        /// Any sequence of edits keeps the scene valid, and undoing them in reverse restores it.
        #[test]
        fn random_edits_keep_scenes_valid_and_undo(ops in prop::collection::vec(edit_op(), 0..24)) {
            let mut scene = Scene::new("s");
            for i in 1..4 {
                let mut o = GameObject::new(ObjectId(i), format!("o{i}"));
                o.parent = (i > 1).then_some(ObjectId(1));
                scene.objects.push(o);
            }
            let original = scene.clone();
            let mut undo = Vec::new();
            for op in &ops {
                let before = scene.clone();
                match op.apply(&mut scene) {
                    Ok(inv) => undo.push(inv),
                    Err(_) => prop_assert_eq!(&scene, &before),
                }
                prop_assert!(scene.validate().is_ok());
            }
            for inv in undo.iter().rev() {
                prop_assert!(inv.apply(&mut scene).is_ok());
            }
            prop_assert_eq!(scene, original);
        }
    }
}
