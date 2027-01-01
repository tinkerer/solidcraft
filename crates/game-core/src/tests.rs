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
