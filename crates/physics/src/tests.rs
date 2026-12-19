//! Scenes with answers known by hand: a box at rest on the ground, a hinge's period, a motor's
//! target, a link's ratio, a stop, a slope's friction angle.

use solidcraft_dynamics::{Body, Coord, Joint, JointKind, Link, Marker, Model, STANDARD_GRAVITY, Stop};
use solidcraft_math::Vec3;
use solidcraft_math::prelude::*;

use crate::{Collider, Fit, Mesh, Motor, PhysicsError, Prepared, Scene, World, WorldBuilder};

/// A box mesh centred on the origin, 12 triangles facing out.
fn box_mesh(x: f64, y: f64, z: f64) -> Mesh {
    let (a, b, c) = (x / 2.0, y / 2.0, z / 2.0);
    let points = vec![
        Vec3::new(-a, -b, -c),
        Vec3::new(a, -b, -c),
        Vec3::new(a, b, -c),
        Vec3::new(-a, b, -c),
        Vec3::new(-a, -b, c),
        Vec3::new(a, -b, c),
        Vec3::new(a, b, c),
        Vec3::new(-a, b, c),
    ];
    let faces =
        vec![[0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7], [0, 1, 5], [0, 5, 4], [1, 2, 6], [1, 6, 5], [2, 3, 7], [2, 7, 6], [3, 0, 4], [3, 4, 7]];
    Mesh { points, faces }
}

/// A steel box body at rest: its mass, and its inertia about its centre.
fn box_body(x: f64, y: f64, z: f64, at: Vec3) -> Body {
    let mass = 7.85e-6 * x * y * z;
    Body::at_rest(mass, Vec3::new(mass * (y * y + z * z) / 12.0, mass * (x * x + z * z) / 12.0, mass * (x * x + y * y) / 12.0), at)
}

fn gravity() -> Vec3 {
    Vec3::new(0.0, 0.0, -STANDARD_GRAVITY)
}

/// A 2 m square floor slab whose top is z = 0, as the ground's exact triangles (mesh 0).
fn floor() -> (Mesh, Collider) {
    (box_mesh(2000.0, 2000.0, 100.0), Collider { origin: Vec3::new(0.0, 0.0, -50.0), ..Collider::in_place(0, Fit::Exact) })
}

fn run(world: &mut World, seconds: f64) {
    world.run((seconds / world.step()).ceil() as usize).unwrap();
}

#[test]
fn a_dropped_box_lands_and_rests_on_the_floor() {
    let (slab, on_floor) = floor();
    let scene = Scene {
        model: Model { bodies: vec![box_body(100.0, 100.0, 100.0, Vec3::new(0.0, 0.0, 250.0))], gravity: gravity(), ..Model::default() },
        meshes: vec![slab, box_mesh(100.0, 100.0, 100.0)],
        colliders: vec![vec![Collider::in_place(1, Fit::Hull)]],
        ground: vec![on_floor],
        ..Scene::default()
    };
    let mut world = World::new(&scene).unwrap();
    assert!(world.ignored().is_empty() && world.notes().is_empty(), "{:?} {:?}", world.ignored(), world.notes());
    // Free fall first: after 0.1 s it has dropped g·t²/2 = 49 mm.
    run(&mut world, 0.1);
    let fallen = 250.0 - world.pose(0).unwrap().position.z;
    assert!((fallen - 49.0).abs() < 2.5, "fell {fallen} mm in 0.1 s");
    run(&mut world, 1.4);
    let at = world.pose(0).unwrap().position;
    assert!((at.z - 50.0).abs() < 0.5, "rests with its centre 50 mm above the floor: {at:?}");
    assert!(at.x.abs() < 0.5 && at.y.abs() < 0.5, "it did not wander: {at:?}");
    assert_eq!(world.touching(), vec![(Some(0), None)]);
    let (source, hit) = world.hit(Vec3::new(0.0, 0.0, 400.0), -Vec3::Z).unwrap();
    assert_eq!(source, 1);
    assert!((hit.z - 100.0).abs() < 1.0, "ray hits the settled top: {hit:?}");
    assert!(world.hit(Vec3::new(500.0, 0.0, 400.0), -Vec3::Z).is_none());
    let (loads, truncated) = world.contact_loads();
    assert!(!truncated);
    let block: Vec<_> = loads.iter().filter(|p| p.source == 1).collect();
    let weight = scene.model.bodies[0].mass * STANDARD_GRAVITY / 1000.0;
    let supported: f64 = block.iter().map(|p| p.current_n).sum();
    assert!((supported - weight).abs() < 0.08 * weight, "support {supported} N, weight {weight} N");
    assert!(block.iter().any(|p| p.peak_n > weight && p.peak_time < 0.4));
    assert!(block.iter().all(|p| (p.local_mm[2] + 50.0).abs() < 1.0 && p.world_mm[2].abs() < 1.0));
    run(&mut world, 2.0);
    assert!(!world.moving(), "a box at rest falls asleep");
}

#[test]
fn rebound_uses_both_contact_materials() {
    let height = |restitution| {
        let (slab, on_floor) = floor();
        let scene = Scene {
            model: Model { bodies: vec![box_body(20.0, 20.0, 20.0, Vec3::new(0.0, 0.0, 110.0))], gravity: gravity(), ..Model::default() },
            meshes: vec![slab, box_mesh(20.0, 20.0, 20.0)],
            colliders: vec![vec![Collider::in_place(1, Fit::Hull)]],
            ground: vec![Collider { contact: Some(crate::ContactMaterial { friction: 0.4, restitution }), ..on_floor }],
            options: crate::Options { restitution: 0.0, step: Some(0.001), ..crate::Options::default() },
            ..Scene::default()
        };
        let mut world = World::new(&scene).unwrap();
        world.run(210).unwrap();
        world.pose(0).unwrap().position.z
    };
    // Both surfaces with zero restitution stop at contact. A perfectly elastic floor against
    // the same box averages to 0.5, returning a quarter of the 100 mm drop height.
    assert!((height(0.0) - 10.0).abs() < 1.0);
    let bounced = height(1.0);
    assert!((bounced - 35.0).abs() < 4.0, "box centre after rebound: {bounced}");
}

#[test]
fn a_box_stays_on_a_gentle_slope_and_slides_down_a_steep_one() {
    // Friction 0.6 holds up to atan(0.6) = 31°: gravity is tilted instead of the floor.
    let slide = |degrees: f64, surface| {
        let (slab, on_floor) = floor();
        let tilt = degrees.to_radians();
        let scene = Scene {
            model: Model {
                bodies: vec![box_body(200.0, 200.0, 50.0, Vec3::new(0.0, 0.0, 25.0))],
                gravity: Vec3::new(STANDARD_GRAVITY * tilt.det_sin(), 0.0, -STANDARD_GRAVITY * tilt.det_cos()),
                ..Model::default()
            },
            meshes: vec![slab, box_mesh(200.0, 200.0, 50.0)],
            colliders: vec![vec![Collider::in_place(1, Fit::Hull)]],
            ground: vec![Collider { contact: surface, ..on_floor }],
            ..Scene::default()
        };
        let mut world = World::new(&scene).unwrap();
        run(&mut world, 0.5);
        world.pose(0).unwrap().position.x
    };
    assert!(slide(20.0, None).abs() < 2.0, "held by friction at 20°: {}", slide(20.0, None));
    // A frictionless slab against the default box gives a mean of 0.3, below tan(20°).
    assert!(slide(20.0, Some(crate::ContactMaterial { friction: 0.0, restitution: 0.05 })) > 45.0);
    // At 40° it accelerates at g(sin − μ·cos) = 1797 mm/s², 225 mm in 0.5 s.
    assert!((slide(40.0, None) - 225.0).abs() < 25.0, "slides at 40°: {}", slide(40.0, None));
}

/// A bar hinged to the ground at one end about Y, starting level along +X.
fn hinged_bar(length: f64) -> Model {
    let mut bar = box_body(length, 20.0, 20.0, Vec3::new(length / 2.0, 0.0, 0.0));
    bar.inertia = solidcraft_dynamics::Mat3::diagonal(Vec3::new(1.0, bar.mass * length * length / 12.0, bar.mass * length * length / 12.0));
    Model {
        bodies: vec![bar],
        joints: vec![Joint {
            kind: JointKind::Revolute,
            a: Marker::ground(Vec3::ZERO, Vec3::Y, Vec3::X),
            b: Marker::new(Some(0), Vec3::new(-length / 2.0, 0.0, 0.0), Vec3::Y, Vec3::X),
        }],
        gravity: gravity(),
        ..Model::default()
    }
}

#[test]
fn a_hinged_bar_swings_as_a_pendulum_and_stays_on_its_pin() {
    // Released level, a uniform bar reaches the bottom (a quarter turn about +Y) with
    // ω² = 3g/L: for L = 300 mm, ω = 9.9 rad/s.
    let mut world = World::new(&Scene { model: hinged_bar(300.0), ..Scene::default() }).unwrap();
    let mut fastest: f64 = 0.0;
    let mut lowest: f64 = 0.0;
    for _ in 0..400 {
        world.run(1).unwrap();
        fastest = fastest.max(world.joint_rates(0)[0].abs());
        lowest = lowest.max(world.joint_values(0)[0]);
        let pose = world.pose(0).unwrap();
        let end = pose.position + pose.orientation.rotate(Vec3::new(-150.0, 0.0, 0.0));
        assert!(end.len() < 1.0, "the pinned end stays at the origin: {end:?}");
    }
    assert!((fastest - 9.9).abs() < 0.5, "angular speed at the bottom: {fastest}");
    assert!(lowest > 1.5 && lowest < 3.2, "swings through the bottom, about +Y: {lowest}");
}

#[test]
fn a_motor_takes_a_hinge_to_its_target_and_holds_it_against_gravity() {
    let mut world = World::new(&Scene { model: hinged_bar(300.0), ..Scene::default() }).unwrap();
    let at = Coord::new(0, 0);
    world.set_motor(at, Motor::Hold { value: -0.5, max_rate: 1.0 }, None).unwrap();
    run(&mut world, 0.25);
    let on_the_way = world.joint_values(0)[0];
    assert!(on_the_way > -0.26 && on_the_way < -0.2, "at most 1 rad/s, after a short run-up: {on_the_way}");
    run(&mut world, 1.0);
    assert!((world.joint_values(0)[0] + 0.5).abs() < 0.005, "held at −0.5 rad: {}", world.joint_values(0)[0]);
    // With no more than a tenth of the torque its weight needs (m·g·L/2 at level), it sags.
    let weight_torque = 7.85e-6 * 300.0 * 400.0 * STANDARD_GRAVITY * 150.0;
    world.set_motor(at, Motor::Hold { value: -0.5, max_rate: 1.0 }, Some(weight_torque / 10.0)).unwrap();
    run(&mut world, 0.5);
    assert!(world.joint_values(0)[0] > 0.5, "too weak to hold: {}", world.joint_values(0)[0]);
    assert!(world.set_motor(Coord::new(0, 1), Motor::Free, None).is_err());
    assert!(world.set_motor(at, Motor::Rate { rate: f64::NAN }, None).is_err());
}

#[test]
fn a_stop_holds_a_hinge_at_its_limit() {
    let mut model = hinged_bar(300.0);
    model.stops = vec![Stop { at: Coord::new(0, 0), lower: -0.2, upper: 0.3 }];
    let mut world = World::new(&Scene { model, ..Scene::default() }).unwrap();
    run(&mut world, 1.5);
    assert!((world.joint_values(0)[0] - 0.3).abs() < 0.02, "rests on its upper limit: {}", world.joint_values(0)[0]);
}

#[test]
fn a_sprocket_with_many_followers_uses_smaller_steps_unless_overridden() {
    let mut model = hinged_bar(100.0);
    model.gravity = Vec3::ZERO;
    for i in 1..=32 {
        let origin = Vec3::new(0.0, 300.0 * i as f64, 0.0);
        model.bodies.push(box_body(50.0, 50.0, 50.0, origin));
        model.joints.push(Joint {
            kind: JointKind::Slider,
            a: Marker::ground(origin, Vec3::X, Vec3::Y),
            b: Marker::new(Some(i), Vec3::ZERO, Vec3::X, Vec3::Y),
        });
        model.links.push(Link { driver: Coord::new(0, 0), follower: Coord::new(i, 0), ratio: 395.0, offset: None });
    }
    let mut scene = Scene { model, ..Scene::default() };
    let mut world = World::new(&scene).unwrap();
    assert_eq!(world.step(), 1.0 / 240.0);
    world.set_motor(Coord::new(0, 0), Motor::Rate { rate: 0.25 }, None).unwrap();
    run(&mut world, 0.5);
    for i in 1..=32 {
        assert!((world.joint_values(i)[0] - 395.0 * world.joint_values(0)[0]).abs() < 1.0);
    }
    scene.options.step = Some(1.0 / 120.0);
    assert_eq!(World::new(&scene).unwrap().step(), 1.0 / 120.0);
}

#[test]
fn a_link_makes_a_slider_follow_a_hinge() {
    // A rack 5 mm per radian of the pinion, weightless here (no gravity).
    let mut model = hinged_bar(100.0);
    model.gravity = Vec3::ZERO;
    model.bodies.push(box_body(50.0, 50.0, 50.0, Vec3::new(0.0, 300.0, 0.0)));
    model.joints.push(Joint {
        kind: JointKind::Slider,
        a: Marker::ground(Vec3::new(0.0, 300.0, 0.0), Vec3::X, Vec3::Y),
        b: Marker::new(Some(1), Vec3::ZERO, Vec3::X, Vec3::Y),
    });
    model.links = vec![Link { driver: Coord::new(0, 0), follower: Coord::new(1, 0), ratio: 5.0, offset: None }];
    let mut world = World::new(&Scene { model, ..Scene::default() }).unwrap();
    world.set_motor(Coord::new(0, 0), Motor::Rate { rate: 2.0 }, None).unwrap();
    run(&mut world, 1.0);
    let (angle, travel) = (world.joint_values(0)[0], world.joint_values(1)[0]);
    assert!((angle - 2.0).abs() < 0.05, "the hinge turns at 2 rad/s: {angle}");
    assert!((travel - 5.0 * angle).abs() < 0.2, "the slider follows at 5 mm/rad: {travel} for {angle}");
    assert!((world.pose(1).unwrap().position.x - travel).abs() < 0.05);
    // Several turns on: the angle keeps counting, and the rack with it.
    run(&mut world, 4.0);
    let (angle, travel) = (world.joint_values(0)[0], world.joint_values(1)[0]);
    assert!((angle - 10.0).abs() < 0.2 && (travel - 5.0 * angle).abs() < 0.3, "{angle} {travel}");
}

#[test]
fn a_grabbed_box_follows_the_drag_and_drops_when_let_go() {
    let (slab, on_floor) = floor();
    let scene = Scene {
        model: Model { bodies: vec![box_body(100.0, 100.0, 100.0, Vec3::new(0.0, 0.0, 50.0))], gravity: gravity(), ..Model::default() },
        meshes: vec![slab, box_mesh(100.0, 100.0, 100.0)],
        colliders: vec![vec![Collider::in_place(1, Fit::Hull)]],
        ground: vec![on_floor],
        ..Scene::default()
    };
    let mut world = World::new(&scene).unwrap();
    assert!(world.grab(0, Vec3::new(0.0, 0.0, 50.0), None));
    assert!(!world.grab(7, Vec3::ZERO, None));
    assert!(world.grab(0, Vec3::new(0.0, 0.0, 50.0), None));
    world.drag(Vec3::new(300.0, 0.0, 400.0));
    run(&mut world, 1.5);
    let held = world.grabbed().unwrap();
    // The spring carries the weight with a sag of g/ω² = 16 mm.
    assert!((held - Vec3::new(300.0, 0.0, 400.0)).len() < 25.0, "carried to the target: {held:?}");
    world.release();
    run(&mut world, 1.5);
    let at = world.pose(0).unwrap().position;
    assert!((at.z - 50.0).abs() < 1.0 && (at.x - 300.0).abs() < 30.0, "dropped back onto the floor: {at:?}");
}

#[test]
fn a_corner_grab_settles_at_the_target() {
    let target = Vec3::new(100.0, 60.0, 50.0);
    for step in [1.0 / 120.0, 0.05] {
        let scene = Scene {
            model: Model { bodies: vec![box_body(60.0, 60.0, 60.0, Vec3::ZERO)], gravity: Vec3::ZERO, ..Model::default() },
            options: crate::Options { step: Some(step), ..crate::Options::default() },
            ..Scene::default()
        };
        let mut world = World::new(&scene).unwrap();
        assert!(world.grab(0, Vec3::new(30.0, 30.0, 30.0), Some(50000.0)));
        world.drag(target);
        run(&mut world, 2.0);
        for _ in 0..20 {
            world.run(1).unwrap();
            let error = (world.grabbed().unwrap() - target).len();
            assert!(error < 2.0, "corner moved {error} mm from its target at step {step}");
        }
    }
}

#[test]
fn releasing_a_corner_leaves_no_drag_torque() {
    let scene = Scene {
        model: Model { bodies: vec![box_body(100.0, 100.0, 100.0, Vec3::ZERO)], gravity: Vec3::ZERO, ..Model::default() },
        ..Scene::default()
    };
    let mut world = World::new(&scene).unwrap();
    assert!(world.grab(0, Vec3::new(50.0, 0.0, 0.0), Some(100000.0)));
    world.drag(Vec3::new(50.0, 30.0, 0.0));
    world.run(1).unwrap();
    world.release();
    // A freely spinning cube turns through the same angle each step.
    let mut angle = || {
        world.run(1).unwrap();
        let q = world.pose(0).unwrap().orientation;
        2.0 * q.z.det_atan2(q.w)
    };
    let (a, b, c) = (angle(), angle(), angle());
    assert!((b - a).abs() > 1e-5);
    assert!(((c - b) - (b - a)).abs() < 1e-5, "angles after release: {a}, {b}, {c}");
}

#[test]
fn convex_pieces_let_a_peg_drop_into_a_cup_a_hull_would_fill() {
    // A cup: a 200 mm cube with a 120 mm square pocket 150 mm deep, open at the top (z up).
    // Its hull is the whole cube, so a peg would rest on top of it at z = 200.
    let cup = cup_mesh();
    let rest_height = |fit: Fit| {
        let scene = Scene {
            model: Model { bodies: vec![box_body(60.0, 60.0, 60.0, Vec3::new(0.0, 0.0, 300.0))], gravity: gravity(), ..Model::default() },
            meshes: vec![cup.clone(), box_mesh(60.0, 60.0, 60.0)],
            colliders: vec![vec![Collider::in_place(1, Fit::Hull)]],
            ground: vec![Collider::in_place(0, fit)],
            ..Scene::default()
        };
        let mut world = World::new(&scene).unwrap();
        run(&mut world, 2.0);
        world.pose(0).unwrap().position.z
    };
    assert!((rest_height(Fit::Hull) - 230.0).abs() < 1.0, "on the hull's lid: {}", rest_height(Fit::Hull));
    assert!((rest_height(Fit::Exact) - 80.0).abs() < 1.0, "on the pocket's floor: {}", rest_height(Fit::Exact));
    let in_pieces = rest_height(Fit::Pieces);
    assert!((in_pieces - 80.0).abs() < 8.0, "pieces follow the pocket: {in_pieces}");
}

/// The cup of the test above: outer cube 200, pocket 120 × 120 × 150 from the top.
fn cup_mesh() -> Mesh {
    let mut mesh = Mesh::default();
    let mut quad = |corners: [[f64; 3]; 4]| {
        let base = mesh.points.len() as u32;
        mesh.points.extend(corners.iter().map(|c| Vec3::new(c[0], c[1], c[2])));
        mesh.faces.extend([[base, base + 1, base + 2], [base, base + 2, base + 3]]);
    };
    let (o, i, top, pocket) = (100.0, 60.0, 200.0, 50.0);
    quad([[-o, -o, 0.0], [-o, o, 0.0], [o, o, 0.0], [o, -o, 0.0]]);
    quad([[-o, -o, 0.0], [o, -o, 0.0], [o, -o, top], [-o, -o, top]]);
    quad([[o, -o, 0.0], [o, o, 0.0], [o, o, top], [o, -o, top]]);
    quad([[o, o, 0.0], [-o, o, 0.0], [-o, o, top], [o, o, top]]);
    quad([[-o, o, 0.0], [-o, -o, 0.0], [-o, -o, top], [-o, o, top]]);
    // The rim, as four strips round the pocket.
    quad([[-o, -o, top], [o, -o, top], [i, -i, top], [-i, -i, top]]);
    quad([[o, -o, top], [o, o, top], [i, i, top], [i, -i, top]]);
    quad([[o, o, top], [-o, o, top], [-i, i, top], [i, i, top]]);
    quad([[-o, o, top], [-o, -o, top], [-i, -i, top], [-i, i, top]]);
    // The pocket's walls and floor.
    quad([[-i, -i, top], [i, -i, top], [i, -i, pocket], [-i, -i, pocket]]);
    quad([[i, -i, top], [i, i, top], [i, i, pocket], [i, -i, pocket]]);
    quad([[i, i, top], [-i, i, top], [-i, i, pocket], [i, i, pocket]]);
    quad([[-i, i, top], [-i, -i, top], [-i, -i, pocket], [-i, i, pocket]]);
    quad([[-i, -i, pocket], [i, -i, pocket], [i, i, pocket], [-i, i, pocket]]);
    mesh
}

#[test]
fn parts_modelled_overlapping_are_left_out_of_contact_and_named() {
    // A pin through a block (both hulls, deep in each other) and a second block beside them.
    let model = Model {
        bodies: vec![
            box_body(100.0, 100.0, 100.0, Vec3::new(0.0, 0.0, 50.0)),
            box_body(20.0, 20.0, 300.0, Vec3::new(0.0, 0.0, 150.0)),
            box_body(100.0, 100.0, 100.0, Vec3::new(300.0, 0.0, 50.0)),
        ],
        gravity: gravity(),
        ..Model::default()
    };
    let (slab, on_floor) = floor();
    let scene = Scene {
        model,
        meshes: vec![slab, box_mesh(100.0, 100.0, 100.0), box_mesh(20.0, 20.0, 300.0)],
        colliders: vec![vec![Collider::in_place(1, Fit::Hull)], vec![Collider::in_place(2, Fit::Hull)], vec![Collider::in_place(1, Fit::Hull)]],
        ground: vec![on_floor],
        ..Scene::default()
    };
    let ground = crate::shapes::Shapes::default().of(0, &scene.meshes[0], Fit::Exact, 100.0, &scene.options).unwrap();
    let bytes = crate::shape_worker::cooked::encode_ground(&ground).unwrap();
    let restored_ground = crate::shape_worker::cooked::restore_shape(&bytes).unwrap();
    let original = ground.as_trimesh().unwrap();
    let restored = restored_ground.as_trimesh().unwrap();
    assert_eq!(restored.vertices(), original.vertices());
    assert_eq!(restored.indices(), original.indices());
    assert_eq!(restored.flags(), original.flags());
    assert!(crate::shape_worker::cooked::restore_shape(&bytes[..bytes.len() / 2]).is_none());
    let mut world = World::new(&scene).unwrap();
    assert_eq!(world.ignored(), &[(Some(0), Some(1))]);
    let rebuild = |pairs: &[(Option<usize>, Option<usize>)]| {
        let prepared = Prepared::new(&scene);
        WorldBuilder::new(&scene, prepared).unwrap().finish_with_overlaps(&scene, Some(pairs))
    };
    let mut restored = rebuild(world.ignored());
    assert_eq!(restored.ignored(), world.ignored());
    assert_eq!(rebuild(&[(Some(0), Some(999))]).ignored(), world.ignored());
    run(&mut restored, 1.0);
    run(&mut world, 1.0);
    for body in [0, 2] {
        assert!((restored.pose(body).unwrap().position.z - world.pose(body).unwrap().position.z).abs() < 0.5);
        let at = world.pose(body).unwrap().position;
        assert!((at.z - 50.0).abs() < 0.5, "block {body} stays on the floor, not thrown: {at:?}");
    }
}

#[test]
fn a_bad_scene_is_an_error_not_a_panic() {
    let body = box_body(10.0, 10.0, 10.0, Vec3::ZERO);
    let model = Model { bodies: vec![body.clone()], gravity: gravity(), ..Model::default() };
    let with = |change: &dyn Fn(&mut Scene)| {
        let mut scene = Scene {
            model: model.clone(),
            meshes: vec![box_mesh(10.0, 10.0, 10.0)],
            colliders: vec![vec![Collider::in_place(0, Fit::Hull)]],
            ..Scene::default()
        };
        change(&mut scene);
        World::new(&scene).err()
    };
    assert!(with(&|_| {}).is_none());
    assert!(matches!(with(&|s| s.model.bodies.clear()), Some(PhysicsError::InvalidScene(_))));
    assert!(matches!(with(&|s| s.colliders[0][0].mesh = 3), Some(PhysicsError::InvalidScene(_))));
    assert!(matches!(with(&|s| s.meshes[0].faces.push([0, 1, 99])), Some(PhysicsError::InvalidScene(_))));
    assert!(matches!(with(&|s| s.meshes[0].points[0].x = f64::NAN), Some(PhysicsError::InvalidScene(_))));
    assert!(matches!(with(&|s| s.options.friction = -1.0), Some(PhysicsError::InvalidScene(_))));
    assert!(matches!(with(&|s| s.options.step = Some(0.0)), Some(PhysicsError::InvalidScene(_))));
    assert!(matches!(with(&|s| s.options.pieces = 0), Some(PhysicsError::InvalidScene(_))));
    assert!(matches!(with(&|s| s.colliders.push(Vec::new())), Some(PhysicsError::InvalidScene(_))));
    // A mesh with too few points has no volume: the body is played without it, and a note says so.
    let flat = Mesh { points: vec![Vec3::ZERO, Vec3::X, Vec3::Y], faces: vec![[0, 1, 2]] };
    let scene = Scene {
        model,
        meshes: vec![flat, Mesh::default()],
        colliders: vec![vec![Collider::in_place(0, Fit::Pieces), Collider::in_place(1, Fit::Hull)]],
        ..Scene::default()
    };
    let mut world = World::new(&scene).unwrap();
    assert_eq!(world.notes().len(), 2, "{:?}", world.notes());
    assert_eq!(world.advance(f64::NAN).unwrap(), 0);
    assert_eq!(world.advance(10.0).unwrap(), crate::MAX_STEPS_PER_ADVANCE);
    assert!(world.pose(1).is_none() && world.joint_values(0).is_empty() && world.motor(Coord::new(0, 0)).is_none());
}

#[test]
fn a_floor_under_everything_catches_what_falls_whichever_way_gravity_points() {
    for pull in [Vec3::new(0.0, 0.0, -STANDARD_GRAVITY), Vec3::new(STANDARD_GRAVITY, 0.0, 0.0)] {
        let scene = Scene {
            model: Model {
                bodies: vec![box_body(100.0, 100.0, 100.0, Vec3::new(0.0, 0.0, 50.0)), box_body(100.0, 100.0, 100.0, Vec3::new(0.0, 0.0, 400.0))],
                gravity: pull,
                ..Model::default()
            },
            meshes: vec![box_mesh(100.0, 100.0, 100.0)],
            colliders: vec![vec![Collider::in_place(0, Fit::Hull)], vec![Collider::in_place(0, Fit::Hull)]],
            floor: true,
            ..Scene::default()
        };
        let mut world = World::new(&scene).unwrap();
        run(&mut world, 2.0);
        let (low, high) = (world.pose(0).unwrap().position, world.pose(1).unwrap().position);
        if pull.z < 0.0 {
            // The floor is at z = 0, the lowest face: the lower box stays, the upper lands on it.
            assert!((low.z - 50.0).abs() < 0.5 && (high.z - 150.0).abs() < 1.0, "{low:?} {high:?}");
        } else {
            // Gravity along +X: both slide to the plane x = 50, the far side of their box.
            assert!((low.x - 0.0).abs() < 0.5 && (high.x - 0.0).abs() < 0.5, "{low:?} {high:?}");
        }
    }
}

#[test]
fn followers_of_a_held_driver_carry_their_parts_against_gravity() {
    // A carrier on a hinge and a shoe on a vertical slider on the carrier, both following the
    // held bar's hinge: neither sags or falls.
    let mut model = hinged_bar(100.0);
    model.bodies.push(box_body(20.0, 20.0, 20.0, Vec3::new(0.0, 300.0, 0.0)));
    model.bodies.push(box_body(20.0, 20.0, 20.0, Vec3::new(40.0, 300.0, 0.0)));
    model.joints.push(Joint {
        kind: JointKind::Revolute,
        a: Marker::ground(Vec3::new(0.0, 300.0, 0.0), Vec3::Y, Vec3::X),
        b: Marker::new(Some(1), Vec3::ZERO, Vec3::Y, Vec3::X),
    });
    model.joints.push(Joint {
        kind: JointKind::Slider,
        a: Marker::new(Some(1), Vec3::new(40.0, 0.0, 0.0), Vec3::Z, Vec3::X),
        b: Marker::new(Some(2), Vec3::ZERO, Vec3::Z, Vec3::X),
    });
    model.links = vec![
        Link { driver: Coord::new(0, 0), follower: Coord::new(1, 0), ratio: 1.0, offset: None },
        Link { driver: Coord::new(0, 0), follower: Coord::new(2, 0), ratio: 400.0, offset: None },
    ];
    let mut world = World::new(&Scene { model, ..Scene::default() }).unwrap();
    let hold = world.joint_values(0)[0];
    world.set_motor(Coord::new(0, 0), Motor::Hold { value: hold, max_rate: 1.0 }, None).unwrap();
    run(&mut world, 2.0);
    let (carrier, shoe) = (world.joint_values(1)[0], world.joint_values(2)[0]);
    assert!(carrier.abs() < 0.01 && shoe.abs() < 0.5, "carrier {carrier} rad, shoe {shoe} mm");
}

#[test]
fn a_part_of_a_few_milligrams_carries_a_heavy_one_by_its_joints() {
    // The carrier of the test above at a millionth of its mass: it plays heavier, and holds.
    let mut model = hinged_bar(100.0);
    let mut carrier = box_body(20.0, 20.0, 20.0, Vec3::new(0.0, 300.0, 0.0));
    carrier.mass *= 1e-6;
    carrier.inertia = solidcraft_dynamics::Mat3(carrier.inertia.0.map(|row| row.map(|v| v * 1e-6)));
    model.bodies.push(carrier);
    model.bodies.push(box_body(200.0, 200.0, 200.0, Vec3::new(40.0, 300.0, 0.0)));
    model.joints.push(Joint {
        kind: JointKind::Revolute,
        a: Marker::ground(Vec3::new(0.0, 300.0, 0.0), Vec3::Y, Vec3::X),
        b: Marker::new(Some(1), Vec3::ZERO, Vec3::Y, Vec3::X),
    });
    model.joints.push(Joint {
        kind: JointKind::Slider,
        a: Marker::new(Some(1), Vec3::new(40.0, 0.0, 0.0), Vec3::Z, Vec3::X),
        b: Marker::new(Some(2), Vec3::ZERO, Vec3::Z, Vec3::X),
    });
    model.links = vec![
        Link { driver: Coord::new(0, 0), follower: Coord::new(1, 0), ratio: 1.0, offset: None },
        Link { driver: Coord::new(0, 0), follower: Coord::new(2, 0), ratio: 400.0, offset: None },
    ];
    let mut world = World::new(&Scene { model, ..Scene::default() }).unwrap();
    assert!(world.notes().iter().any(|n| n.contains("play that heavy")), "{:?}", world.notes());
    let hold = world.joint_values(0)[0];
    world.set_motor(Coord::new(0, 0), Motor::Hold { value: hold, max_rate: 1.0 }, None).unwrap();
    run(&mut world, 2.0);
    let (carrier, shoe) = (world.joint_values(1)[0], world.joint_values(2)[0]);
    assert!(carrier.abs() < 0.01 && shoe.abs() < 0.5, "carrier {carrier} rad, shoe {shoe} mm");
}

#[test]
fn worker_shape_round_trip_preserves_hull_volume() {
    let mesh = box_mesh(20.0, 30.0, 40.0);
    assert!(crate::shapes::quick_fit(&mesh, Fit::Pieces, 10.0));
    assert!(!crate::shapes::quick_fit(&cup_mesh(), Fit::Pieces, 10.0));
    let request = crate::shape_worker::encode(&mesh, 10.0, 16, Fit::Pieces).unwrap();
    let reply = crate::shape_worker::run(&request).unwrap();
    let decoded = crate::shape_worker::decode(&reply).unwrap().unwrap();
    assert!((decoded.mass_properties(1.0).mass() - 24.0).abs() < 0.001);
    assert!(crate::shape_worker::run(&request[..4]).is_err());

    // Some workers return a degenerate triangulation of a face. The convex piece's
    // extreme points must still give the original solid, at its original scale.
    let mut pieces: Vec<(Vec<[f32; 3]>, Vec<[u32; 3]>)> = postcard::from_bytes(&reply).unwrap();
    pieces[0].1.pop();
    let decoded = crate::shape_worker::decode(&postcard::to_allocvec(&pieces).unwrap()).unwrap().unwrap();
    assert!((decoded.mass_properties(1.0).mass() - 24.0).abs() < 0.001);
    let request = crate::shape_worker::encode(&cup_mesh(), 10.0, 16, Fit::Pieces).unwrap();
    let decoded = crate::shape_worker::decode(&crate::shape_worker::run(&request).unwrap()).unwrap().unwrap();
    assert!(decoded.as_compound().unwrap().shapes().len() > 1);
}

#[test]
fn baked_world_reopens_with_shared_shapes_contacts_and_the_same_motion() {
    let (slab, on_floor) = floor();
    let scene = Scene {
        model: Model { bodies: vec![box_body(100.0, 100.0, 100.0, Vec3::new(0.0, 0.0, 250.0))], gravity: gravity(), ..Model::default() },
        meshes: vec![slab, box_mesh(100.0, 100.0, 100.0)],
        colliders: vec![vec![Collider::in_place(1, Fit::Hull)]],
        ground: vec![on_floor],
        ..Scene::default()
    };
    let mut shapes = Prepared::new(&scene);
    shapes.make(&scene, usize::MAX);
    let recipe = crate::WorldRecipe::capture(&scene, &shapes, &[[1; 32], [2; 32]]).unwrap();
    let mut cold = World::with(&scene, shapes).unwrap();
    let blob = recipe.encode(&cold).unwrap();
    let mut template = scene.clone();
    template.meshes.clear();
    template.colliders.clear();
    template.ground.clear();
    let mut restore = crate::WorldRecipe::open(&blob, &template, 4).unwrap();
    let mut warm = loop {
        if let Some(world) = restore.advance().unwrap() {
            break world;
        }
    };
    assert_eq!(cold.ignored(), warm.ignored());
    cold.run(180).unwrap();
    warm.run(180).unwrap();
    let a = cold.pose(0).unwrap().position;
    let b = warm.pose(0).unwrap().position;
    assert!((a - b).len() < 0.1, "{a:?} {b:?}");
    assert!(crate::WorldRecipe::open(&blob[..blob.len() / 2], &template, 4).is_none());
}
