# Physics bridge

Workstream 12 of [GameEngine.md](../../../GameEngine.md) · [wiki home](Home.md)

`crates/game-physics` (package `solidcraft-game-physics`): a `game_core::System` that runs rigid bodies, CAD colliders, assembly joints and vehicles for a game world, on Rapier (the solver Play mode uses).

## Status

Working on branch `game/physics` (2027-01-01). The crate has bodies, colliders from components and baked CAD, kept joints with limits and motors, a vehicle helper, requests from behaviours, collision and trigger events, raycasts, transform write-back and a cross-platform `deterministic` feature. 12 tests pass, and the crate builds for wasm. TypeScript, Rust behaviours and Logic Graphs can call every request. Not yet plugged into the player or the editor's Game View (see "Needs from others").

## Design

- **One system, data in, events out.** `PhysicsSystem` implements `System`. Each step it:
  1. reads the `physics.*` requests sent since its last step;
  2. syncs bodies with the scene;
  3. steps Rapier at the world's `dt`, cut into substeps of at most `max_substep` (1/60 s);
  4. writes each dynamic body's place back into its object's local transform, parents first;
  5. sends `Collision` and `Trigger` events, and answers raycasts.
- **What gets a body.**
  - An active object with a `RigidBody` gets a body of its kind (dynamic, kinematic or static).
  - Its own `Collider`s and those of descendants without their own `RigidBody` become the body's shapes, at their place under it.
  - A `Collider` with no body above it becomes static ground. An inactive object, or one under an inactive parent, has none.
  - A body is rebuilt only when what it is made of changes: its body component, colliders, CAD model, or the local transforms between a collider and the body. Its speed carries over.
- **Who owns the transform.**
  - Physics moves dynamic bodies.
  - A kinematic body follows its object every step.
  - A behaviour that sets a dynamic or static object's transform teleports the body, along with an articulated object's parts.
- **Shapes.**
  - `box`, `sphere` and `capsule` are scaled by the object's world scale. A capsule runs along z (scenes are z-up).
  - `from_cad` takes the object's `CadModel` and its baked model (`add_model` or `add_model_for`). A moving body gets each part's baked `convex_hulls`, or the hull of its mesh. A static one gets the triangles, falling back to hulls when a part has none or more than 1 M.
  - A flat set of points gets a thin box.
- **Mass.** If `RigidBody.mass` is set, it is shared over the solid shapes by volume. Otherwise each CAD part's baked `mass` is shared over that part's pieces. Otherwise density is 1000 kg/m³. Triggers have no mass.
- **Contact material.** A collider's `friction` and `restitution` apply, else the settings' defaults (0.6 and 0.05, as in Play mode).
- **Joints kept from assemblies.** A dynamic or kinematic object uses them when three things hold: its `CadModel` has `keep_joints`, it has a `from_cad` collider, and its baked model has joints.
  - Every part that is a joint's child gets its own dynamic body. The other parts ride on the object's body.
  - Each `BakedJoint` becomes a Rapier joint between the two bodies, about or along its frame's z axis. Supported kinds: `revolute`, `slider`/`prismatic`, `cylindrical`, `ball`, `planar` and `rigid`/`fixed`.
  - The baked `limits` (rad or m) apply to the first free axis.
  - Parts of one object never collide with each other: they were designed to fit.
  - Joint values read 0 in the baked pose and keep whole turns.
  - A drive is `Velocity { rate }`, `Position { target }` (closes at up to 6 rad/s, held against load) or `Free`, with an optional `max_force`. Motors work like Play mode's: a firm rate motor capped by the force.
- **Vehicles.** A `{"type": "custom", "kind": "vehicle", "data": {...}}` component (`Vehicle`) turns inputs into joint drives or pushes:
  - `drive` and `steer` each run -1..1. Steer +1 turns right.
  - Tracked: the `left` joints run at (drive + steer) × `max_rate` and the `right` joints at (drive - steer) × `max_rate`.
  - Wheeled: the `drive` joints run at drive × `max_rate`, and the `steer` joints hold at steer × `max_steer`.
  - Rigid running gear (the Iron Tread tanks' track bands): `force` (N) pushes along the body's `forward` axis and `torque` (N·m) turns it about `up`.
  - Inputs come from the last `physics.vehicle` request, or else from the input actions `drive_action` and `steer_action`.
- **Events.**
  - A solid contact that begins sends `GameEvent::Collision { a, b, impulse }` (ids sorted, impulse in N·s summed over the step). When it ends, `collision_end {a, b}` is sent.
  - A collider entering a trigger sends `GameEvent::Trigger { trigger, other }`, and leaving sends `trigger_exit {trigger, other}`.
  - Each event is sent once per start or end, not every step.
- **Determinism.** Bodies are built in hierarchy order, every map is ordered, events go out sorted and the step is fixed. The same game with the same inputs therefore plays the same on one build, and a test checks this. The cargo feature `deterministic` (Rapier's `enhanced-determinism`, libm maths) makes stepping bit-identical across platforms, native and web, for lockstep and replays. It is off by default because it is slower, and in a binary that links both crates it would also change Play mode's numbers.
- **Hostile input.**
  - Bodies are capped at 20 000 and colliders at 50 000.
  - Limits per object and step: 256 joints, 4096 requests and 1024 raycasts.
  - Hull points are thinned to 2048. Sizes are clamped to 0.1 mm to 100 km, and magnitudes to 10⁶.
  - A NaN or other bad value drops that shape or request with a `physics.warning` message (each distinct problem is reported once). A body that diverges is removed with a warning. Nothing panics.
- **Why not `crates/physics`' `World`?** Play mode's world is built once from a `dynamics::Model` of an assembly, in millimetres, with no spawning, triggers, forces or queries. A game adds and removes bodies every frame, so this crate drives Rapier directly with the same version and the same motor approach, and keeps Play mode untouched.

## API

| Item | What |
|---|---|
| `PhysicsSystem::new(PhysicsSettings)`, `default()` | The system; put it in the world's systems. |
| `PhysicsSettings` | `friction`, `restitution`, `density`, `max_substep`, `solver_iterations`, `ccd`. |
| `add_model(BakedModel)`, `add_model_for(&CadModel, BakedModel)` | Baked data for `from_cad` colliders and kept joints. The first is keyed by design; the second by design, part, configuration and joints, as a bundle keys them. |
| `apply_impulse`, `add_force`, `set_velocity`, `velocity` | Direct calls for hosts and Rust code that holds the system. |
| `set_joint_drive(id, joint, JointDrive)`, `joints(id)`, `joint_value(id, joint)` | Kept joints. |
| `part_transforms(id)` | Scene-space transforms of an articulated object's jointed parts, for renderers. |
| `raycast(origin, direction, max_distance, exclude) -> Option<RayHit>` | `RayHit { object, body, point, normal, distance }`; triggers are not hit. |
| `bodies()`, `notes()` | The objects with bodies, and the warnings so far. |
| `Vehicle`, `VehicleKind`, `VEHICLE_KIND` | The vehicle component. |
| `requests::*` | Message names: `IMPULSE`, `TORQUE_IMPULSE`, `FORCE`, `SET_VELOCITY`, `JOINT`, `VEHICLE`, `RAYCAST`; plus `RAYCAST_HIT`, `COLLISION_END`, `TRIGGER_EXIT` and `WARNING_MESSAGE`. |

### Calling physics from behaviours

Behaviours send `GameEvent::Message`s. Physics reads them in the same step when it runs after behaviours.

- A request names its object with `target` (scripts), `object` (Logic Graphs) or `id`. Without one, it acts on the sender.
- Vectors are `[x, y, z]` in scene axes and SI units.

| Message | Data |
|---|---|
| `physics.impulse` | `{target, impulse: [N·s], point?: [m]}` |
| `physics.torque_impulse` | `{target, torque: [N·m·s]}` |
| `physics.force` | `{target, force: [N], point?}`, for this step only |
| `physics.set_velocity` | `{target, velocity?: [m/s], angular?: [rad/s]}` |
| `physics.joint` | `{target, joint, drive: "velocity" \| "position" \| "free", value, max_force?}`; it stays until changed |
| `physics.vehicle` | `{target, drive: -1..1, steer: -1..1}`; it stays until changed |
| `physics.raycast` | `{origin, direction, max_distance? (1000), exclude? (default: the sender), reply? ("raycast_hit"), tag?}` |

A raycast is answered after the step by a message named `reply`, with data `{for: sender id, tag, hit: {object, body, point, normal, distance} | null}`. The default name does not start with `physics.`, so scripts get it in `onMessage`.

- **TypeScript** (`game.d.ts`): `physics.applyImpulse`, `applyTorqueImpulse`, `addForce`, `setVelocity`, `driveJoint`, `holdJoint`, `freeJoint`, `drive`, `raycast(origin, direction, {maxDistance, exclude, reply, tag})`.
- **Rust behaviours**: `ctx.apply_impulse(...)`, or `ctx.physics_request("physics.joint", json!({"joint": "Turret yaw", "drive": "velocity", "value": 1.0}))` for any request in `game_script::PHYSICS_REQUESTS`.
- **Logic Graphs**: the Push, Set speed, **Drive joint** and **Drive vehicle** nodes. **Send message** with a `physics.*` name and a data object reaches any other request.

```ts
// scripts/turret.ts
export function onStep(self: Self) {
  physics.driveJoint(self, "Turret yaw", input.action("turret") * 0.8, 50000);
  physics.drive(self, input.action("drive"), input.action("steer"));
  if (input.pressed("fire")) physics.raycast(self.worldTransform.translation, [1, 0, 0], { reply: "aim" });
}
export function onMessage(self: Self, name: string, data: any) {
  if (name === "aim" && data.for === self.id && data.hit) world.send("hit", { at: data.hit.point });
}
```

```rust
let mut physics = PhysicsSystem::default();
physics.add_model_for(&cad, baked)?;            // from the bundle's baked/… entry
let mut world = World::new(game, None)?;
physics.start(&mut world)?;
world.step(&mut [&mut scripts, &mut graphs, &mut physics], dt)?;
let hit = physics.raycast([0.0, 0.0, 10.0], [0.0, 0.0, -1.0], 100.0, None);
```

## How to try it

```
export CARGO_TARGET_DIR=/home/azureuser/sc-targets/p2
cargo test -p solidcraft-game-physics                       # 12 tests, one a property test
cargo test -p solidcraft-game-physics --features deterministic
cargo check -p solidcraft-game-physics --target wasm32-unknown-unknown
```

Each test is a short example:

- `a_falling_box_lands_and_rests`: a box falls onto the ground and rests there.
- `a_joint_motor_turns_a_turret_and_limits_hold_the_barrel`: a baked tank has a hull, a turret and a barrel. The turret turns 1 rad at 1 rad/s, and the barrel stops at its 0.3 rad limit.
- `vehicles_drive_joints_or_push_their_body`: covers both tracked steering and a force-driven hull.
- `collision_events_fire_once_when_contact_begins` and `trigger_events_fire_on_entry_and_exit`: events.
- `raycasts_answer_the_api_and_requests`: the query API and the message form.
- `kinematic_bodies_follow_and_teleports_move_bodies`: kinematic bodies, teleports and a child collider riding its parent's body.
- `the_same_game_plays_the_same_way_twice`: determinism.
- `hostile_shapes_models_and_requests_never_panic` and `hostile::random_requests_never_panic`: hostile input.

## Progress log

### 2027-01-01

- Built `crates/game-physics` from its scaffold: the system, shapes from components and baked CAD, kept joints with limits and motors, the vehicle helper, the request contract, collision and trigger events, raycasts and transform write-back. Also added the `deterministic` feature.
- Added `BehaviourCtx::physics_request` and `PHYSICS_REQUESTS` to game-script, with TypeScript `physics.addForce`, `applyTorqueImpulse`, `setVelocity`, `driveJoint`, `holdJoint`, `freeJoint`, `drive` and `raycast` (declared in `game.d.ts`). Commit is separate.
- Added the Logic Graph nodes **Drive joint** (`physics.joint`) and **Drive vehicle** (`physics.vehicle`). Commit is separate.
- Checked:
  - `cargo fmt`: clean.
  - `cargo clippy --all-targets -D warnings`: clean for game-physics, game-script and game-logic.
  - `cargo test -p solidcraft-game-physics`: 12 passed, with and without `deterministic`.
  - `cargo test -p solidcraft-game-script`: 21 passed.
  - wasm `cargo check`: passes for game-physics and game-script.
  - `cargo xtask layers` and `cargo xtask lists`: OK.

## Needs from others

- **[Player](player.md)**: add a `SystemProvider` that makes a `PhysicsSystem`. For every `CadModel` in the scene, feed it `bundle.baked_for(cad)` through `add_model_for`, and step it after the script and graph systems. The crate has no dependency on game-build, so the player does this wiring.
- **[Core](core.md)**: events emitted after physics in the last step of an `advance` are drained by the host before physics sees them. Events physics emits in the last step are likewise drained before the behaviours that run before physics see them. Game-script and game-logic have the same gap. A fix: `World` could keep the last step's events after `drain_events`, or give systems a sequence number to read from. Until then, put behaviours before physics: their requests act in the same step. Collisions reach them the next step, unless the host drains in between.
- **[Rendering](rendering.md)**: an articulated object's jointed parts move on their own. Draw them at `PhysicsSystem::part_transforms(id)`; the object's transform is the root part's.
- **[Build](build.md)**: joint frames and limits are used as baked. A `keep_joints` bake should keep `convex_hulls` per part; otherwise the hull of the whole part mesh is used.

## Open questions

- Object scale is applied to primitive and `from_cad` shapes, but not to articulated parts, which use the design's own size.
- Impulse joints are used. Long chains (linked tracks) would be stiffer as multibody joints.
- Should a Logic Graph get a raycast node with a result pin? Its answer is a message today.
