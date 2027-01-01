use serde_json::json;
use solidcraft_game_core::{
    BakedJoint, BakedMesh, BakedModel, BakedPart, BodyKind, CadModel, Collider, ColliderShape, Component, Game, GameEvent, GameObject, ObjectId,
    RigidBody, Scene, System, Transform, World,
};

use crate::{COLLISION_END, JointDrive, PhysicsSystem, RAYCAST_HIT, TRIGGER_EXIT, VEHICLE_KIND, WARNING_MESSAGE};

const DT: f64 = 1.0 / 60.0;

fn world_of(objects: Vec<GameObject>, gravity: [f64; 3]) -> World {
    let mut scene = Scene::new("main");
    scene.settings.gravity = gravity;
    for o in objects {
        scene.add(o).unwrap();
    }
    let game = Game { start_scene: "main".into(), scenes: vec![scene], ..Game::default() };
    World::new(game, None).unwrap()
}

fn body(kind: BodyKind, mass: Option<f64>) -> Component {
    Component::RigidBody(RigidBody { kind, mass, ..RigidBody::default() })
}

fn cuboid(h: [f64; 3]) -> Component {
    Component::Collider(Collider { shape: ColliderShape::Box { half_extents: h }, ..Collider::default() })
}

fn trigger(h: [f64; 3]) -> Component {
    Component::Collider(Collider { shape: ColliderShape::Box { half_extents: h }, trigger: true, ..Collider::default() })
}

fn ground() -> GameObject {
    GameObject::new(ObjectId(1), "Ground").with(cuboid([20.0, 20.0, 0.5])).at(Transform::from_translation([0.0, 0.0, -0.5]))
}

fn crate_at(id: u64, z: f64) -> GameObject {
    GameObject::new(ObjectId(id), "Crate")
        .with(body(BodyKind::Dynamic, Some(10.0)))
        .with(cuboid([0.5; 3]))
        .at(Transform::from_translation([0.0, 0.0, z]))
}

/// Steps `n` times, returning every event sent.
fn run(world: &mut World, physics: &mut PhysicsSystem, n: usize) -> Vec<GameEvent> {
    let mut all = Vec::new();
    for _ in 0..n {
        world.step(&mut [physics], DT).unwrap();
        all.extend(world.drain_events());
    }
    all
}

fn started(objects: Vec<GameObject>, gravity: [f64; 3]) -> (World, PhysicsSystem) {
    let mut world = world_of(objects, gravity);
    let mut physics = PhysicsSystem::default();
    physics.start(&mut world).unwrap();
    (world, physics)
}

fn z_of(world: &World, id: u64) -> f64 {
    world.scene.get(ObjectId(id)).unwrap().transform.translation[2]
}

fn send(world: &mut World, name: &str, data: serde_json::Value) {
    world.message(name, None, data);
}

#[test]
fn a_falling_box_lands_and_rests() {
    let (mut world, mut physics) = started(vec![ground(), crate_at(2, 3.0)], [0.0, 0.0, -9.81]);
    run(&mut world, &mut physics, 30);
    let falling = z_of(&world, 2);
    assert!(falling < 3.0 && falling > 0.5, "after half a second the crate is on its way down: {falling}");
    run(&mut world, &mut physics, 150);
    let z = z_of(&world, 2);
    assert!((z - 0.5).abs() < 0.03, "the crate rests on the ground at z = 0.5: {z}");
    let (v, _) = physics.velocity(ObjectId(2)).unwrap();
    assert!(v.iter().all(|c| c.abs() < 0.05), "and is still: {v:?}");
    // The ground does not move.
    assert_eq!(world.scene.get(ObjectId(1)).unwrap().transform.translation, [0.0, 0.0, -0.5]);
}

#[test]
fn collision_events_fire_once_when_contact_begins() {
    let (mut world, mut physics) = started(vec![ground(), crate_at(2, 2.0)], [0.0, 0.0, -9.81]);
    let events = run(&mut world, &mut physics, 120);
    let hits: Vec<_> =
        events.iter().filter_map(|e| if let GameEvent::Collision { a, b, impulse } = e { Some((*a, *b, *impulse)) } else { None }).collect();
    assert_eq!(hits.len(), 1, "one contact start while it rests: {hits:?}");
    let (a, b, impulse) = hits[0];
    assert_eq!((a, b), (ObjectId(1), ObjectId(2)));
    assert!(impulse > 1.0, "a 10 kg crate falling 1.5 m lands with a real impulse: {impulse}");
    // Lifting it off ends the contact.
    let mut world2 = world;
    world2.scene.get_mut(ObjectId(2)).unwrap().transform.translation = [0.0, 0.0, 5.0];
    let events = run(&mut world2, &mut physics, 3);
    assert!(
        events.iter().any(|e| matches!(e, GameEvent::Message { name, data, .. } if name == COLLISION_END && data["b"] == json!(2))),
        "{events:?}"
    );
}

#[test]
fn trigger_events_fire_on_entry_and_exit() {
    let zone = GameObject::new(ObjectId(3), "Zone").with(trigger([1.0, 1.0, 0.25])).at(Transform::from_translation([0.0, 0.0, 2.0]));
    let (mut world, mut physics) = started(vec![ground(), crate_at(2, 4.0), zone], [0.0, 0.0, -9.81]);
    let events = run(&mut world, &mut physics, 120);
    let entered: Vec<_> = events.iter().filter(|e| matches!(e, GameEvent::Trigger { .. })).collect();
    assert_eq!(entered, vec![&GameEvent::Trigger { trigger: ObjectId(3), other: ObjectId(2) }]);
    assert!(events.iter().any(|e| matches!(e, GameEvent::Message { name, data, .. } if name == TRIGGER_EXIT && data["other"] == json!(2))));
    // A trigger does not push: the crate fell through it to the ground.
    assert!((z_of(&world, 2) - 0.5).abs() < 0.05);
}

#[test]
fn impulses_forces_and_velocities_from_behaviours() {
    let free = GameObject::new(ObjectId(1), "Puck").with(body(BodyKind::Dynamic, Some(2.0))).with(cuboid([0.5; 3]));
    let (mut world, mut physics) = started(vec![free], [0.0; 3]);
    // The Logic Graph form ({object}) and the script form ({target}).
    send(&mut world, "physics.impulse", json!({"object": 1, "impulse": [4.0, 0.0, 0.0]}));
    run(&mut world, &mut physics, 1);
    let (v, _) = physics.velocity(ObjectId(1)).unwrap();
    assert!((v[0] - 2.0).abs() < 1e-3, "4 N·s on 2 kg is 2 m/s: {v:?}");
    send(&mut world, "physics.set_velocity", json!({"target": 1, "velocity": [0.0, 1.0, 0.0]}));
    run(&mut world, &mut physics, 1);
    let (v, _) = physics.velocity(ObjectId(1)).unwrap();
    assert!((v[1] - 1.0).abs() < 1e-3 && v[0].abs() < 1e-3, "{v:?}");
    // A force lasts one step: 120 N on 2 kg for 1/60 s adds 1 m/s.
    send(&mut world, "physics.force", json!({"target": 1, "force": [0.0, 0.0, 120.0]}));
    run(&mut world, &mut physics, 2);
    let (v, _) = physics.velocity(ObjectId(1)).unwrap();
    assert!((v[2] - 1.0).abs() < 1e-3, "{v:?}");
    // A request with no target acts on its sender.
    world.message("physics.torque_impulse", Some(ObjectId(1)), json!({"torque": [0.0, 0.0, 1.0]}));
    run(&mut world, &mut physics, 1);
    let (_, w) = physics.velocity(ObjectId(1)).unwrap();
    assert!(w[2] > 0.0, "{w:?}");
    // The body's motion is written back to the object.
    let t = world.scene.get(ObjectId(1)).unwrap().transform.translation;
    assert!(t[1] > 0.0 && t[2] > 0.0, "{t:?}");
}

/// A box-shaped part: its mesh and one convex piece.
fn box_part(path: &str, at: [f64; 3], h: [f32; 3], mass: f64) -> BakedPart {
    let mut points = Vec::new();
    for sx in [-1.0f32, 1.0] {
        for sy in [-1.0f32, 1.0] {
            for sz in [-1.0f32, 1.0] {
                points.push([sx * h[0], sy * h[1], sz * h[2]]);
            }
        }
    }
    let mesh = BakedMesh { positions: points.clone(), normals: vec![[0.0, 0.0, 1.0]; 8], ..BakedMesh::default() };
    BakedPart {
        path: path.into(),
        transform: Transform::from_translation(at),
        mesh,
        mass: Some(mass),
        convex_hulls: vec![points],
        ..BakedPart::default()
    }
}

/// A small tank: a hull, a turret that turns about z and a barrel that pitches about the turret's y.
fn tank_model() -> BakedModel {
    let yaw_frame = Transform::from_translation([0.0, 0.0, 0.5]);
    // The pitch axis is the turret's y: a frame whose z is y.
    let pitch_frame = Transform { translation: [0.5, 0.0, 0.0], ..Transform::from_axis_angle([1.0, 0.0, 0.0], -std::f64::consts::FRAC_PI_2) };
    BakedModel {
        design: "models/tank.sc".into(),
        parts: vec![
            box_part("Hull", [0.0, 0.0, 0.0], [1.5, 1.0, 0.5], 2000.0),
            box_part("Turret", [0.0, 0.0, 0.8], [0.6, 0.6, 0.3], 400.0),
            box_part("Turret/Barrel", [1.3, 0.0, 0.8], [0.8, 0.08, 0.08], 50.0),
        ],
        joints: vec![
            BakedJoint {
                name: "Turret yaw".into(),
                kind: "revolute".into(),
                parent: "Hull".into(),
                child: "Turret".into(),
                frame: yaw_frame,
                limits: None,
            },
            BakedJoint {
                name: "Barrel pitch".into(),
                kind: "revolute".into(),
                parent: "Turret".into(),
                child: "Turret/Barrel".into(),
                frame: pitch_frame,
                limits: Some([-0.2, 0.3]),
            },
        ],
        ..BakedModel::default()
    }
}

fn tank(id: u64, z: f64) -> GameObject {
    let cad = CadModel { design: "models/tank.sc".into(), keep_joints: true, ..CadModel::default() };
    GameObject::new(ObjectId(id), "Tank")
        .with(Component::CadModel(cad))
        .with(body(BodyKind::Dynamic, None))
        .with(Component::Collider(Collider::default()))
        .at(Transform::from_translation([0.0, 0.0, z]))
}

fn tank_world(extra: Vec<GameObject>) -> (World, PhysicsSystem) {
    let mut objects = vec![ground(), tank(2, 0.52)];
    objects.extend(extra);
    let mut world = world_of(objects, [0.0, 0.0, -9.81]);
    let mut physics = PhysicsSystem::default();
    physics.add_model(tank_model()).unwrap();
    physics.start(&mut world).unwrap();
    (world, physics)
}

#[test]
fn a_joint_motor_turns_a_turret_and_limits_hold_the_barrel() {
    let (mut world, mut physics) = tank_world(vec![]);
    let names: Vec<String> = physics.joints(ObjectId(2)).into_iter().map(|j| j.name).collect();
    assert_eq!(names, vec!["Turret yaw", "Barrel pitch"], "notes: {:?}", physics.notes());
    run(&mut world, &mut physics, 30);
    send(&mut world, "physics.joint", json!({"target": 2, "joint": "Turret yaw", "drive": "velocity", "value": 1.0}));
    run(&mut world, &mut physics, 60);
    let yaw = physics.joint_value(ObjectId(2), "Turret yaw").unwrap();
    assert!((yaw - 1.0).abs() < 0.1, "a turret driven at 1 rad/s for 1 s turned about 1 rad: {yaw}");
    // The hull barely turned: the turret is light and the hull sits on the ground with friction.
    let hull = world.scene.get(ObjectId(2)).unwrap().transform.rotation;
    assert!(hull[3].abs() > 0.99, "{hull:?}");
    // Hold the turret, and ask the barrel for more than its limit.
    physics.set_joint_drive(ObjectId(2), "Turret yaw", JointDrive::Position { target: 1.0, max_force: None }).unwrap();
    send(&mut world, "physics.joint", json!({"target": 2, "joint": "Barrel pitch", "drive": "position", "value": 2.0}));
    run(&mut world, &mut physics, 90);
    let pitch = physics.joint_value(ObjectId(2), "Barrel pitch").unwrap();
    assert!((pitch - 0.3).abs() < 0.05, "the barrel stops at its upper limit: {pitch}");
    let yaw = physics.joint_value(ObjectId(2), "Turret yaw").unwrap();
    assert!((yaw - 1.0).abs() < 0.05, "the held turret stays put: {yaw}");
    // The parts' places follow their joints.
    let parts = physics.part_transforms(ObjectId(2));
    assert_eq!(parts.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>(), vec!["Turret", "Turret/Barrel"]);
    // Unknown joints and objects are refused, not a crash.
    assert!(physics.set_joint_drive(ObjectId(2), "Nope", JointDrive::Free).is_err());
    assert!(physics.set_joint_drive(ObjectId(99), "Turret yaw", JointDrive::Free).is_err());
    assert!(physics.set_joint_drive(ObjectId(2), "Turret yaw", JointDrive::Velocity { rate: f64::NAN, max_force: None }).is_err());
}

#[test]
fn vehicles_drive_joints_or_push_their_body() {
    // Joint drive: a tracked vehicle's left and right joints turn against each other to steer.
    let (mut world, mut physics) = tank_world(vec![]);
    let vehicle = json!({"kind": "tracked", "left": ["Turret yaw"], "right": ["Barrel pitch"], "max_rate": 0.5});
    world.scene.get_mut(ObjectId(2)).unwrap().components.push(Component::Custom { kind: VEHICLE_KIND.into(), data: vehicle });
    run(&mut world, &mut physics, 10);
    send(&mut world, "physics.vehicle", json!({"target": 2, "drive": 0.0, "steer": 1.0}));
    run(&mut world, &mut physics, 30);
    let left = physics.joint_value(ObjectId(2), "Turret yaw").unwrap();
    let right = physics.joint_value(ObjectId(2), "Barrel pitch").unwrap();
    assert!(left > 0.2, "steering right runs the left side forward: {left}");
    assert!(right < -0.1, "and the right side back: {right}");

    // Rigid running gear: the vehicle pushes its body along its forward axis.
    let hover = GameObject::new(ObjectId(1), "Hover")
        .with(body(BodyKind::Dynamic, Some(100.0)))
        .with(cuboid([1.0, 0.5, 0.5]))
        .with(Component::Custom { kind: VEHICLE_KIND.into(), data: json!({"force": 1000.0, "torque": 100.0, "forward": [0.0, 1.0, 0.0]}) });
    let (mut world, mut physics) = started(vec![hover], [0.0; 3]);
    send(&mut world, "physics.vehicle", json!({"target": 1, "drive": 1.0, "steer": 0.5}));
    run(&mut world, &mut physics, 60);
    let (v, w) = physics.velocity(ObjectId(1)).unwrap();
    assert!(v[1] > 5.0, "1000 N on 100 kg for 1 s is about 10 m/s along +y: {v:?}");
    assert!(w[2] < 0.0, "steering right turns clockwise seen from above: {w:?}");
}

fn joint(data: serde_json::Value) -> Component {
    Component::Custom { kind: crate::JOINT_KIND.into(), data }
}

fn angle_about(q: [f64; 4], axis: usize) -> f64 {
    2.0 * q[axis].atan2(q[3])
}

/// A hull on the ground with a turret pivot (jointed to the hull), a gun pivot (jointed to the
/// turret) and two wheel pivots with no collider of their own: a tank built from scene objects.
fn rig_tank() -> Vec<GameObject> {
    let child = |id: u64, name: &str, parent: u64, at: [f64; 3]| {
        let mut o = GameObject::new(ObjectId(id), name).at(Transform::from_translation(at));
        o.parent = Some(ObjectId(parent));
        o
    };
    let mut hull_box = child(3, "Hull collider", 2, [0.0, 0.0, 0.5]).with(cuboid([2.0, 1.0, 0.5]));
    hull_box.tags = vec!["hull".into()];
    let vehicle = json!({"left": ["Wheel L"], "right": ["Wheel R"], "max_rate": 4.0, "force": 40000.0, "torque": 20000.0});
    vec![
        ground(),
        GameObject::new(ObjectId(2), "Tank")
            .with(body(BodyKind::Dynamic, Some(4000.0)))
            .with(Component::Custom { kind: VEHICLE_KIND.into(), data: vehicle }),
        hull_box,
        child(4, "Turret pivot", 2, [0.0, 0.0, 1.0])
            .with(body(BodyKind::Dynamic, Some(800.0)))
            .with(cuboid([0.8, 0.6, 0.3]))
            .with(joint(json!({"name": "Turret yaw", "axis": [0.0, 0.0, 1.0]}))),
        child(5, "Gun pivot", 4, [0.8, 0.0, 0.2])
            .with(body(BodyKind::Dynamic, Some(100.0)))
            .with(joint(json!({"name": "Gun pitch", "axis": [0.0, -1.0, 0.0], "limits": [-0.1, 0.3]}))),
        child(6, "Barrel", 5, [1.0, 0.0, 0.0]).with(cuboid([1.0, 0.08, 0.08])),
        child(7, "Wheel L", 2, [0.0, 1.1, 0.4]).with(body(BodyKind::Dynamic, Some(50.0))).with(joint(json!({"axis": [0.0, 1.0, 0.0]}))),
        child(8, "Wheel R", 2, [0.0, -1.1, 0.4]).with(body(BodyKind::Dynamic, Some(50.0))).with(joint(json!({"axis": [0.0, 1.0, 0.0]}))),
    ]
}

#[test]
fn scene_joints_link_objects_into_a_mechanism() {
    let (mut world, mut physics) = started(rig_tank(), [0.0, 0.0, -9.81]);
    run(&mut world, &mut physics, 30);
    assert!(physics.notes().is_empty(), "{:?}", physics.notes());
    let names: Vec<String> = physics.joints(ObjectId(2)).into_iter().map(|j| j.name).collect();
    assert_eq!(names, ["Turret yaw", "Gun pitch", "Wheel L", "Wheel R"], "the chain's joints are the tank's");
    // The hull settles on its collider; the turret rides on it without touching it.
    let z = z_of(&world, 2);
    assert!(z.abs() < 0.05, "the tank rests on the ground: {z}");

    // A velocity drive named on the tank turns the turret pivot's object about +Z.
    send(&mut world, "physics.joint", json!({"target": 2, "joint": "Turret yaw", "drive": "velocity", "value": 1.0, "max_force": 1.0e5}));
    run(&mut world, &mut physics, 60);
    let yaw = physics.joint_value(ObjectId(2), "Turret yaw").unwrap();
    assert!((yaw - 1.0).abs() < 0.1, "1 rad/s for 1 s: {yaw}");
    let local = angle_about(world.scene.get(ObjectId(4)).unwrap().transform.rotation, 2);
    assert!((local - yaw).abs() < 0.02, "the pivot object shows the joint: {local} vs {yaw}");
    // The gun is held by its limit (named on the pivot itself this time).
    send(&mut world, "physics.joint", json!({"target": 5, "joint": "Gun pitch", "drive": "position", "value": 2.0, "max_force": 1.0e5}));
    run(&mut world, &mut physics, 60);
    let pitch = physics.joint_value(ObjectId(5), "Gun pitch").unwrap();
    assert!((pitch - 0.3).abs() < 0.05, "the gun stops at its 0.3 rad limit: {pitch}");
    let barrel = world.scene.world_transform(ObjectId(6)).unwrap().translation;
    assert!(barrel[2] > 1.9, "raising the gun lifts the barrel: {barrel:?}");

    // The vehicle drives the wheel joints (no collider: each has its own mass) and pushes the hull.
    let x0 = world.scene.get(ObjectId(2)).unwrap().transform.translation[0];
    send(&mut world, "physics.vehicle", json!({"target": 2, "drive": 1.0, "steer": 0.0}));
    run(&mut world, &mut physics, 60);
    let x1 = world.scene.get(ObjectId(2)).unwrap().transform.translation[0];
    assert!(x1 - x0 > 0.5, "the tank moves forward: {x0} -> {x1}");
    let wheel = physics.joint_value(ObjectId(2), "Wheel L").unwrap();
    assert!(wheel > 2.0, "the left wheel turns forward at 4 rad/s: {wheel}");
    let all_finite = world.scene.objects.iter().all(|o| o.transform.is_finite());
    assert!(all_finite);

    // A teleport of the tank takes its jointed parts along.
    world.scene.get_mut(ObjectId(2)).unwrap().transform.translation = [10.0, 5.0, 0.0];
    run(&mut world, &mut physics, 5);
    let turret = world.scene.world_transform(ObjectId(4)).unwrap().translation;
    assert!((turret[0] - 10.0).abs() < 0.5 && (turret[1] - 5.0).abs() < 0.5, "{turret:?}");
}

#[test]
fn a_lever_on_a_world_joint_swings_and_throws() {
    // A trebuchet-like beam: 4 m long on a fulcrum 0.5 m from its heavy end, linked to the world.
    let beam = GameObject::new(ObjectId(2), "Beam")
        .with(body(BodyKind::Dynamic, Some(50.0)))
        .with(cuboid([2.0, 0.1, 0.1]))
        .with(joint(json!({"kind": "revolute", "axis": [0.0, 1.0, 0.0], "anchor": [-1.5, 0.0, 0.0], "world": true})))
        .at(Transform::from_translation([1.5, 0.0, 3.0]));
    let mut weight = GameObject::new(ObjectId(3), "Counterweight").with(body(BodyKind::Dynamic, Some(500.0))).with(cuboid([0.3; 3]));
    weight.transform = Transform::from_translation([-2.0, 0.0, 0.0]);
    weight.parent = Some(ObjectId(2));
    let weight = weight.with(joint(json!({"axis": [0.0, 1.0, 0.0], "kind": "fixed"})));
    let (mut world, mut physics) = started(vec![ground(), beam, weight], [0.0, 0.0, -9.81]);
    run(&mut world, &mut physics, 30);
    assert!(physics.notes().is_empty(), "{:?}", physics.notes());
    let tip = world.scene.world_transform(ObjectId(2)).unwrap().apply([2.0, 0.0, 0.0]);
    assert!(tip[2] > 3.5, "the heavy end drops and the long arm swings up: {tip:?}");
    let fulcrum_beam = world.scene.world_transform(ObjectId(2)).unwrap().apply([-1.5, 0.0, 0.0]);
    assert!((fulcrum_beam[0]).abs() < 0.05 && (fulcrum_beam[2] - 3.0).abs() < 0.05, "the beam stays on its fulcrum: {fulcrum_beam:?}");
    // Bad joints are warned about, not fatal.
    let bad = GameObject::new(ObjectId(9), "Bad").with(body(BodyKind::Dynamic, None)).with(joint(json!({"axis": [0.0, 0.0, 0.0]})));
    let odd = GameObject::new(ObjectId(10), "Odd").with(body(BodyKind::Dynamic, None)).with(joint(json!({"kind": "wobbly"})));
    let lost = GameObject::new(ObjectId(11), "Lost").with(body(BodyKind::Dynamic, None)).with(joint(json!({"connected": 999})));
    let (mut world, mut physics) = started(vec![ground(), bad, odd, lost], [0.0, 0.0, -9.81]);
    run(&mut world, &mut physics, 3);
    assert_eq!(physics.notes().len(), 3, "{:?}", physics.notes());
}

#[test]
fn raycasts_answer_the_api_and_requests() {
    let (mut world, mut physics) = started(vec![ground(), crate_at(2, 0.5)], [0.0, 0.0, -9.81]);
    run(&mut world, &mut physics, 2);
    let hit = physics.raycast([0.0, 0.0, 10.0], [0.0, 0.0, -1.0], 100.0, None).unwrap();
    assert_eq!((hit.object, hit.body), (ObjectId(2), ObjectId(2)));
    assert!((hit.distance - 9.0).abs() < 0.02 && hit.normal[2] > 0.99, "{hit:?}");
    // Leaving the crate out reaches the ground.
    let hit = physics.raycast([0.0, 0.0, 10.0], [0.0, 0.0, -1.0], 100.0, Some(ObjectId(2))).unwrap();
    assert_eq!(hit.object, ObjectId(1));
    assert!(physics.raycast([0.0, 0.0, 10.0], [0.0, 0.0, 1.0], 100.0, None).is_none());
    assert!(physics.raycast([0.0, 0.0, 10.0], [0.0, 0.0, 0.0], 100.0, None).is_none());
    // As a message: the answer comes back the same step under the reply name.
    world.message("physics.raycast", Some(ObjectId(7)), json!({"origin": [3.0, 0.0, 5.0], "direction": [0.0, 0.0, -2.0], "tag": "aim"}));
    let events = run(&mut world, &mut physics, 1);
    let answer = events.iter().find_map(|e| match e {
        GameEvent::Message { name, data, .. } if name == RAYCAST_HIT => Some(data.clone()),
        _ => None,
    });
    let answer = answer.unwrap();
    assert_eq!(answer["for"], json!(7));
    assert_eq!(answer["tag"], json!("aim"));
    assert_eq!(answer["hit"]["object"], json!(1));
    assert!((answer["hit"]["distance"].as_f64().unwrap() - 5.0).abs() < 0.02);
}

#[test]
fn kinematic_bodies_follow_and_teleports_move_bodies() {
    let paddle = GameObject::new(ObjectId(3), "Paddle").with(body(BodyKind::Kinematic, None)).with(cuboid([1.0, 0.2, 0.1]));
    let (mut world, mut physics) = started(vec![ground(), crate_at(2, 0.5), paddle], [0.0, 0.0, -9.81]);
    run(&mut world, &mut physics, 5);
    world.scene.get_mut(ObjectId(3)).unwrap().transform.translation = [5.0, 0.0, 3.0];
    world.scene.get_mut(ObjectId(2)).unwrap().transform.translation = [-5.0, 0.0, 0.5];
    run(&mut world, &mut physics, 2);
    let hit = physics.raycast([5.0, 0.0, 10.0], [0.0, 0.0, -1.0], 100.0, None).unwrap();
    assert_eq!(hit.object, ObjectId(3), "the kinematic paddle is where its object is");
    let t = world.scene.get(ObjectId(2)).unwrap().transform.translation;
    assert!((t[0] + 5.0).abs() < 0.02, "the crate was teleported: {t:?}");
    // A child collider rides on its parent's body.
    let mut world2 = world_of(
        vec![
            ground(),
            GameObject::new(ObjectId(2), "Cart").with(body(BodyKind::Dynamic, Some(5.0))).at(Transform::from_translation([0.0, 0.0, 2.0])),
            {
                let mut wheel = GameObject::new(ObjectId(3), "Skid").with(cuboid([0.5, 0.5, 0.25]));
                wheel.parent = Some(ObjectId(2));
                wheel.transform = Transform::from_translation([0.0, 0.0, -0.5]);
                wheel
            },
        ],
        [0.0, 0.0, -9.81],
    );
    let mut physics2 = PhysicsSystem::default();
    physics2.start(&mut world2).unwrap();
    run(&mut world2, &mut physics2, 120);
    let z = z_of(&world2, 2);
    assert!((z - 0.75).abs() < 0.03, "the cart rests on its skid: {z}");
    assert_eq!(physics2.bodies().collect::<Vec<_>>(), vec![ObjectId(1), ObjectId(2)]);
}

#[test]
fn despawned_objects_and_new_scenes_leave_physics() {
    let (mut world, mut physics) = started(vec![ground(), crate_at(2, 3.0)], [0.0, 0.0, -9.81]);
    run(&mut world, &mut physics, 5);
    world.despawn(ObjectId(2));
    run(&mut world, &mut physics, 2);
    assert_eq!(physics.bodies().collect::<Vec<_>>(), vec![ObjectId(1)]);
    // Spawning brings a body (prefab-free: add directly).
    world.scene.add(crate_at(5, 2.0)).unwrap();
    run(&mut world, &mut physics, 1);
    assert!(physics.bodies().any(|b| b == ObjectId(5)));
    // An inactive object has no body.
    world.scene.get_mut(ObjectId(5)).unwrap().active = false;
    run(&mut world, &mut physics, 1);
    assert!(!physics.bodies().any(|b| b == ObjectId(5)));
}

#[test]
fn the_same_game_plays_the_same_way_twice() {
    let scene = || {
        let mut objects = vec![ground()];
        for i in 0..12u64 {
            let x = (i % 4) as f64 * 0.3 - 0.45;
            objects.push(crate_at(10 + i, 1.0 + i as f64 * 1.05).at(Transform {
                translation: [x, (i % 3) as f64 * 0.2, 1.0 + i as f64 * 1.05],
                rotation: solidcraft_game_core::Transform::from_axis_angle([0.3, 0.2, 1.0], i as f64 * 0.4).rotation,
                scale: [1.0; 3],
            }));
        }
        objects
    };
    let play = || {
        let (mut world, mut physics) = started(scene(), [0.0, 0.0, -9.81]);
        let events = run(&mut world, &mut physics, 240);
        (world.scene.objects.iter().map(|o| o.transform).collect::<Vec<_>>(), events)
    };
    let (a, ea) = play();
    let (b, eb) = play();
    assert_eq!(a, b);
    assert_eq!(ea, eb);
}

#[test]
fn hostile_shapes_models_and_requests_never_panic() {
    let bad_box = GameObject::new(ObjectId(2), "Bad").with(body(BodyKind::Dynamic, Some(f64::NAN))).with(cuboid([f64::NAN, 1e300, -0.0]));
    let huge = GameObject::new(ObjectId(3), "Huge").with(body(BodyKind::Dynamic, Some(1e300))).with(cuboid([1e12, 1e12, 1e12]));
    let no_model = GameObject::new(ObjectId(4), "Ghost")
        .with(Component::CadModel(CadModel { design: "missing.sc".into(), ..CadModel::default() }))
        .with(body(BodyKind::Dynamic, None))
        .with(Component::Collider(Collider::default()));
    let bad_vehicle = GameObject::new(ObjectId(5), "Wreck")
        .with(body(BodyKind::Dynamic, None))
        .with(cuboid([0.5; 3]))
        .with(Component::Custom { kind: VEHICLE_KIND.into(), data: json!({"force": "fast", "left": 3}) });
    let mut world = world_of(vec![ground(), bad_box, huge, no_model, bad_vehicle, tank(6, 3.0)], [0.0, 0.0, -9.81]);
    let mut physics = PhysicsSystem::default();
    // A model with joints of unknown kinds, a non-finite frame and parts that are not there.
    let mut model = tank_model();
    model.joints.push(BakedJoint {
        name: "Warp".into(),
        kind: "wormhole".into(),
        parent: "Hull".into(),
        child: "Turret".into(),
        ..BakedJoint::default()
    });
    model.joints.push(BakedJoint {
        name: "Bad frame".into(),
        kind: "revolute".into(),
        parent: "Hull".into(),
        child: "Turret/Barrel".into(),
        frame: Transform::from_translation([f64::NAN, 0.0, 0.0]),
        limits: Some([f64::INFINITY, f64::NAN]),
    });
    model.parts.push(BakedPart { path: "Empty".into(), ..BakedPart::default() });
    physics.add_model(model).unwrap();
    let mut broken = tank_model();
    broken.joints.push(BakedJoint {
        name: "x".into(),
        kind: "revolute".into(),
        parent: "Nowhere".into(),
        child: "Hull".into(),
        ..BakedJoint::default()
    });
    assert!(physics.add_model(broken).is_err(), "a joint naming a part that was not baked is refused");
    physics.start(&mut world).unwrap();
    let junk = [
        json!(null),
        json!(1),
        json!({"target": 2, "impulse": [f64::MAX, 0, 0]}),
        json!({"target": "two", "impulse": [1, 2]}),
        json!({"target": 99999, "impulse": [1, 2, 3]}),
        json!({"target": 6, "joint": 7, "drive": "sideways", "value": "x"}),
        json!({"target": 6, "joint": "Turret yaw", "drive": "velocity", "value": 1e300}),
        json!({"origin": [0, 0, 1], "direction": [0, 0, 0]}),
        json!({"origin": [0, 0, 1], "direction": [0, 0, -1], "reply": ""}),
        json!({"target": 5, "drive": 1e9, "steer": -1e9}),
    ];
    for name in
        ["physics.impulse", "physics.force", "physics.torque_impulse", "physics.set_velocity", "physics.joint", "physics.vehicle", "physics.raycast"]
    {
        for data in &junk {
            world.message(name, Some(ObjectId(2)), data.clone());
        }
    }
    for _ in 0..5000 {
        world.message("physics.impulse", None, json!({"target": 3, "impulse": [0, 0, 1]}));
    }
    let events = run(&mut world, &mut physics, 120);
    assert!(events.iter().any(|e| matches!(e, GameEvent::Message { name, .. } if name == WARNING_MESSAGE)));
    assert!(physics.notes().iter().any(|n| n.contains("missing.sc")), "{:?}", physics.notes());
    assert!(physics.notes().iter().any(|n| n.contains("wormhole")), "{:?}", physics.notes());
    for o in &world.scene.objects {
        assert!(o.transform.is_finite(), "{o:?}");
    }
    // Hostile API calls are refused.
    assert!(physics.apply_impulse(ObjectId(5), [f64::NAN, 0.0, 0.0], None).is_err());
    assert!(physics.add_force(ObjectId(5), [0.0; 3], Some([f64::INFINITY, 0.0, 0.0])).is_err());
    assert!(physics.set_velocity(ObjectId(12345), Some([1.0; 3]), None).is_err());
    assert!(physics.raycast([f64::NAN; 3], [0.0, 0.0, 1.0], 10.0, None).is_none());
    assert!(physics.raycast([0.0; 3], [0.0, 0.0, 1.0], f64::NAN, None).is_none());
}

mod hostile {
    use proptest::prelude::*;

    use super::*;

    fn value() -> impl Strategy<Value = serde_json::Value> {
        let leaf = prop_oneof![
            Just(json!(null)),
            any::<bool>().prop_map(|b| json!(b)),
            any::<f64>().prop_map(|f| serde_json::Number::from_f64(f).map_or(json!(0), serde_json::Value::Number)),
            (0u64..8).prop_map(|i| json!(i)),
            "[a-z ]{0,8}".prop_map(|s| json!(s)),
        ];
        leaf.prop_recursive(3, 24, 4, |inner| {
            prop_oneof![
                prop::collection::vec(inner.clone(), 0..4).prop_map(serde_json::Value::Array),
                prop::collection::btree_map(
                    prop_oneof![
                        Just("target".to_owned()),
                        Just("impulse".to_owned()),
                        Just("point".to_owned()),
                        Just("joint".to_owned()),
                        Just("drive".to_owned()),
                        Just("value".to_owned()),
                        Just("origin".to_owned()),
                        Just("direction".to_owned()),
                        Just("velocity".to_owned()),
                        "[a-z]{1,6}".prop_map(|s| s)
                    ],
                    inner,
                    0..6
                )
                .prop_map(|m| serde_json::Value::Object(m.into_iter().collect())),
            ]
        })
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 48, ..ProptestConfig::default() })]

        #[test]
        fn random_requests_never_panic(
            messages in prop::collection::vec((0usize..8, value()), 0..24),
            half in prop::collection::vec(any::<f64>(), 3),
            z in any::<f64>(),
        ) {
            let names = ["physics.impulse", "physics.force", "physics.torque_impulse", "physics.set_velocity", "physics.joint", "physics.vehicle", "physics.raycast", "physics.other"];
            let mut objects = vec![ground(), tank(6, 1.0)];
            let odd = GameObject::new(ObjectId(2), "Odd").with(body(BodyKind::Dynamic, None)).with(cuboid([half[0], half[1], half[2]]));
            objects.push(odd.at(Transform::from_translation([0.0, 0.0, if z.is_finite() { z.clamp(-1e5, 1e5) } else { 1.0 }])));
            let mut world = world_of(objects, [0.0, 0.0, -9.81]);
            let mut physics = PhysicsSystem::default();
            physics.add_model(tank_model()).unwrap();
            physics.start(&mut world).unwrap();
            for (n, data) in messages {
                world.message(names[n], Some(ObjectId(6)), data);
            }
            run(&mut world, &mut physics, 10);
            for o in &world.scene.objects {
                prop_assert!(o.transform.is_finite());
            }
        }
    }
}
