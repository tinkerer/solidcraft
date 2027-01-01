# Physics bridge

Workstream 12 of [GameEngine.md](../../../GameEngine.md) · [wiki home](Home.md)

`crates/game-physics` (package `solidcraft-game-physics`): a `game_core::System` that runs rigid bodies, CAD colliders, assembly joints and vehicles for a game world, on Rapier (the solver Play mode uses).

## Status

Working on branch `game/physics` (2027-01-01). The crate has bodies, colliders from components and baked CAD, kept joints with limits and motors, a vehicle helper, requests from behaviours, collision and trigger events, raycasts, transform write-back and a cross-platform `deterministic` feature. 12 tests pass, and the crate builds for wasm. TypeScript, Rust behaviours and Logic Graphs can call every request.

On branch `game/physics-games` (2027-01-01) the bridge is plugged into the standalone player, native and web, and three games use it; see [Player and games](#player-and-games). That branch also adds scene joints, speed control and grip on the vehicle helper, and contact materials from CAD materials. The editor's Game View does not run it yet.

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
- **Contact material.** A collider's own `friction` and `restitution` apply first. Otherwise the object's game material applies (its `Material` component, or that of the object whose body the collider rides), if the host registered it with `add_contact_material(id, friction, restitution)`; the player registers every game material from its `cad_material`'s physical properties. Otherwise the settings' defaults apply (0.6 and 0.05, as in Play mode). The larger restitution of two touching colliders wins (combine rule Max), so a steel ball bounces off a concrete wall as steel does.
- **Bodies with no solid shapes** (a pivot whose mesh has no collider) get mass `mass` (or 1 kg) with the inertia of a 0.3 m ball, so joints between them stay stable.
- **Joints kept from assemblies.** A dynamic or kinematic object uses them when three things hold: its `CadModel` has `keep_joints`, it has a `from_cad` collider, and its baked model has joints.
  - Every part that is a joint's child gets its own dynamic body. The other parts ride on the object's body.
  - Each `BakedJoint` becomes a Rapier joint between the two bodies, about or along its frame's z axis. Supported kinds: `revolute`, `slider`/`prismatic`, `cylindrical`, `ball`, `planar` and `rigid`/`fixed`.
  - The baked `limits` (rad or m) apply to the first free axis.
  - Parts of one object never collide with each other: they were designed to fit.
  - Joint values read 0 in the baked pose and keep whole turns.
  - A drive is `Velocity { rate }`, `Position { target }` (closes at up to 6 rad/s, held against load) or `Free`, with an optional `max_force`. Motors work like Play mode's: a firm rate motor capped by the force.
- **Scene joints.** A `{"type": "custom", "kind": "joint", "data": {...}}` component (`SceneJointSpec`) on an object with its own dynamic body joins that body to another. This links rigs built from objects (one pivot object per CAD joint, as the games build them) without a `keep_joints` bake.
  - Fields: `name`, `kind` (`revolute`, `slider`, `fixed`, `ball`; default revolute), `axis` (in the object's frame, default +Z), `anchor` (in the object's frame, default its origin), `limits` (rad or m), `drive` (`{mode, value, max_force}` at start), `collide` (default false), `enabled` (default true).
  - The other side is the object named by `connected` (an object id). If `world` is true, it is a fixed point in the scene. Otherwise it is the nearest ancestor with a body.
  - The joint reads 0 in the pose the scene was loaded in. The rest frames are kept per object, so a rebuilt body keeps its zero and limits.
  - Joints are named on the chain's root (the object at the top of the chain of linked bodies, such as a tank) and on the object itself. `physics.joint` requests, `joints(id)` and `joint_value` find them there, as they find kept joints.
  - Bodies linked by joints without `collide` never collide with each other.
  - Changing the component (say, `enabled: false` or a new `connected`) rebuilds the joint on the next step. This is how the sandbox crane grabs and lets go.
- **Vehicles.** A `{"type": "custom", "kind": "vehicle", "data": {...}}` component (`Vehicle`) turns inputs into joint drives or pushes:
  - `drive` and `steer` each run -1..1. Steer +1 turns right.
  - Tracked: the `left` joints run at (drive + steer) × `max_rate` and the `right` joints at (drive - steer) × `max_rate`.
  - Wheeled: the `drive` joints run at drive × `max_rate`, and the `steer` joints hold at steer × `max_steer`.
  - Rigid running gear (the Iron Tread tanks' track bands): `force` (N) pushes along the body's `forward` axis and `torque` (N·m) turns it about `up`.
  - Speed control: with `max_speed` (m/s), `reverse_speed` and `max_turn_rate` (rad/s) set, `drive` and `steer` ask for a speed and a turn rate. The push closes the gap in about 0.15 s, capped by `force` and `torque`. Without them, `drive` and `steer` scale the force and torque directly.
  - `grip` (0..1) cancels sideways sliding up to `grip × force`, like tracks biting into the ground.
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

## Player and games

The [standalone player](player.md) adds a `PhysicsProvider` (`apps/solidcraft-player/src/providers.rs`) when any scene or prefab of the game has a `rigid_body`. The order is Rust behaviours, scripts, **physics**, Logic Graphs, so a script's requests act in the same step. Collisions reach scripts on the next step.
- It feeds the bridge every CAD model's bake from the bundle, keyed as the bundle keys them, and registers every game material as a contact material (friction and restitution from its `cad_material`).
- It is the same on native and web: the crate builds for wasm, and the provider list is shared.

| Game | Physics |
|---|---|
| [Iron Tread](games/iron-tread.md#physics) | Tanks drive through the vehicle helper, with the running gear, turret and gun on scene-joint motors. Shells are dynamic bodies, and their collisions report the hits. Obstacles and the arena are static colliders. Tanks push loose crates. |
| [Brickyard](games/brickyard.md#physics-mode) | Kinematic by default. B switches the ball to a dynamic body whose bounce comes from its CAD material (Steel). |
| [Foundry Front](games/foundry-front.md) | None: an RTS with deterministic grid movement and no rigid bodies, so the player does not add the system. |
| [Physics sandbox](games/physics-sandbox.md) | A demo: a CAD jib crane on joint motors that grabs crates, a CAD trebuchet that throws a stone, and stacks of crates. |

**Why scene joints and not kept joints for the tanks.** Iron Tread bakes one `part` per object, so no bake holds the assembly's joints. A rig of pivot objects also lets the game hang cameras, muzzles and colliders on the moving parts. So the games copy each CAD joint's origin, axis and limits from the model manifest into a `joint` component on the pivot.

**Why the wheels do not carry the hull.** A tank's road wheels are dynamic bodies on hinge joints, turned by the track motors. But they have no colliders: the hull's box collider rests on the ground. On a real tank the tracks carry the hull, and here each track is one rigid part of the hull. Carrying a 60 t hull on 12 wheel joints at 30 Hz would need very stiff joints. Tracks as chains of links would be the next step.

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
| `SceneJointSpec`, `StartDrive`, `JOINT_KIND` | The scene joint component. |
| `add_contact_material(id, friction, restitution)` | A game material's contact values, for colliders on objects that use it. |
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

### 2027-01-01 (player and games, branch `game/physics-games`)

- The player's `PhysicsProvider` (see [Player and games](#player-and-games)).
- Scene joints (`scene_joint.rs`), vehicle speed control and grip, contact materials from game materials, the Max restitution rule, and mass for bodies with no solid shapes.
- New tests in `crates/game-physics/src/tests.rs`:
  - `scene_joints_link_objects_into_a_mechanism`: a tank of pivots. The turret motor turns it, the gun stops at its limit, the vehicle helper drives it, the wheels turn, and a teleport carries the parts.
  - `a_lever_on_a_world_joint_swings_and_throws`: a beam on a world joint with a counterweight on a fixed joint swings; bad joints are reported.
- Iron Tread, Brickyard and the new physics sandbox use the bridge. Their headless tests are in `apps/solidcraft-player/src/tests.rs`.

## Needs from others

- ~~**[Player](player.md)**: add a `SystemProvider` that makes a `PhysicsSystem`.~~ Done on `game/physics-games`.
- **[Editor](editor.md)**: the Game View should add the same provider, so games with bodies play there as in the player.
- **[Core](core.md)**: events emitted after physics in the last step of an `advance` are drained by the host before physics sees them. Events physics emits in the last step are likewise drained before the behaviours that run before physics see them. Game-script and game-logic have the same gap. A fix: `World` could keep the last step's events after `drain_events`, or give systems a sequence number to read from. Until then, put behaviours before physics: their requests act in the same step. Collisions reach them the next step, unless the host drains in between.
- **[Rendering](rendering.md)**: an articulated object's jointed parts move on their own. Draw them at `PhysicsSystem::part_transforms(id)`; the object's transform is the root part's.
- **[Build](build.md)**: joint frames and limits are used as baked. A `keep_joints` bake should keep `convex_hulls` per part; otherwise the hull of the whole part mesh is used.

## Open questions

- Object scale is applied to primitive and `from_cad` shapes, but not to articulated parts, which use the design's own size.
- Impulse joints are used. Long chains (linked tracks) would be stiffer as multibody joints.
- Should a Logic Graph get a raycast node with a result pin? Its answer is a message today.
