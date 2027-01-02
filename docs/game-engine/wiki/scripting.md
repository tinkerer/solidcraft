# TypeScript and Rust behaviours

Workstream 3 of [GameEngine.md](../../../GameEngine.md) · [wiki home](Home.md)

`crates/game-script`: TypeScript behaviours on the embedded runtime, Rust behaviours, the typed game API.

Related pages: [core](core.md) (the `World`, `System` and `Behaviour` component this runs on),
[logic-graphs](logic-graphs.md) (the third kind of behaviour, exchanging messages with these),
[physics](physics.md) (reads `physics.impulse`), [editor](editor.md) (script editor, error console),
[player](player.md) and [build](build.md) (pack `scripts/*.ts`, register Rust behaviours).

## Status

In progress: TypeScript and Rust behaviours run in `ScriptSystem` with limits, errors and tests; branch `game/script`.

## Design

- **One runtime.** TypeScript runs on `craft-script` (QuickJS-NG through rquickjs, types blanked by oxc),
  the same sandbox the CAD code mode uses: no files, network, clock, `eval`, `import` or
  `Math.random`, and the host's deterministic `Math.sin` and friends (`cad_geom::det`). No second JS
  engine was added.
- **A behaviour module** is a `.ts` file in the game's `scripts/` folder. It exports hooks by name:
  `onStart(self)`, `onStep(self, dt)`, `onCollision(self, other, impulse)`, `onTrigger(self, other)`,
  `onMessage(self, name, data, from)`. craft-script runs scripts, not modules, so
  `BehaviourModule::parse` blanks each top-level `export` keyword in place (and removes
  `export { a as onStep }` lists, remembering the names). Lines and columns stay the author's, so
  errors read `scripts/mover.ts:12:5`. A default export is refused with the fix in the message.
- **One run per module per step.** craft-script gives each run a fresh QuickJS runtime. A step of a
  module is one run: the game prelude (`prelude.ts`, the API), the module, then a call to the driver,
  which runs the hooks of every object carrying that module. Each object's hooks sit in their own
  `try`, so one object's error leaves the others running. A limit (operations, memory, stack, wall
  time) or Stop ends the whole run: every object of that module gets the error for that step, the
  rest of the world carries on.
- **State.** The module's top level runs again every step, so what must last lives on `self.state`
  (any JSON value), which the system keeps per object and behaviour component. Editing a module
  (`add_script` again) keeps the state: hot reload.
- **The world is lent to the run.** `ScriptSystem` swaps the real `World` into the host's shared
  state for the run's length (a small placeholder world stands in its place) and takes it back after,
  so `obj.transform = ...`, `world.spawn` and `setProperty` act on the world directly and are seen
  by later calls in the same step. Data crosses as JSON (`serde_json`) through craft-script's
  profile functions (`__game.*`, captured and removed from the global scope by the prelude).
- **Rust behaviours** implement `Behaviour` (the same hooks, snake_case) and get a `BehaviourCtx`
  with the same API. A `BehaviourRegistry` maps names to factories (given the component's
  properties), so `{"source": "script", "language": "rust", "entry": "spinner"}` runs the behaviour
  registered as `spinner`. Each component gets its own instance, which keeps state in its fields.
  A Rust hook's `Err` or panic (native) is reported like a script error.
- **Order of a step** (`ScriptSystem::step`): hand out the events since the last step, run Rust
  behaviours in scene order, then each TypeScript module once, modules in the order of their first
  object. Only active objects and enabled components run. `onStart` runs on an object's first step
  (spawned objects included), then events, then `onStep`.
- **Events.** `GameEvent::Collision` and `Trigger` go to both objects. `GameEvent::Message`
  (broadcast) goes to every behaviour, except engine messages (`physics.*`, `script.*`). Messages
  to one object (`world.send(name, data, to)`, `obj.send`) go through the system's own mailbox.
  Everything sent during a step arrives in the next one (one-step latency, deterministic). The
  system reads `world.events()` from where it stopped last step, and starts from the top if the
  host drained the list in between.
- **Errors.** `BehaviourError { object, entry, language, hook, line, column, message, frame }`,
  shown as `scripts/broken.ts:3:5: in onStep: TypeError: ... (object 1)`. The same error from the
  same behaviour is reported once (not every step), kept in `ScriptSystem::errors()` (last 1000)
  and emitted as a `script.error` message for the Game View console.
- **Random** is one SplitMix64 stream per system, seeded (`ScriptSystem::with_limits(.., seed)`),
  shared by Rust and TypeScript behaviours in step order: the same game and seed play the same way.
- **Limits** (`step_limits()`): 20 M operations, 32 MiB heap, 512 KiB stack, 256 KiB source,
  100 000 host calls and 250 ms wall time per module run. The operation budget is what stops
  `for (;;) {}` the same way on every machine; the wall time needs a clock (native has one; a web
  host passes `ScriptSystem::set_clock`). `ScriptSystem::stop_flag()` is Stop.

## API

TypeScript (the full declaration is [`game.d.ts`](../game.d.ts), also `solidcraft_game_script::GAME_D_TS`):

| Global | What |
|---|---|
| `world` | `find(name)`, `findAll(tag)`, `get(id)`, `spawn(prefab, at?, parent?)`, `despawn(obj)`, `send(name, data?, to?)` |
| `input` | `action(name)` (−1..1), `pressed(name)` |
| `physics` | `applyImpulse(obj, impulse, point?)`, `applyTorqueImpulse(obj, torque)`, `addForce(obj, force, point?)`, `setVelocity(obj, velocity?, angular?)`, `driveJoint(obj, joint, rate, maxForce?)`, `holdJoint(obj, joint, value, maxForce?)`, `freeJoint(obj, joint)`, `drive(vehicle, drive, steer)`, `raycast(origin, direction, {maxDistance, exclude, reply, tag}?)` (answered by a `raycast_hit` message; see [physics](physics.md#calling-physics-from-behaviours)) |
| `time` | `dt`, `now`, `frame` |
| `random` | `next()`, `range(lo, hi)`, `int(lo, hi)` (seeded) |
| `GameObject` | `id`, `name`, `tags`, `alive`, `transform`, `position`, `rotation`, `worldTransform`, `getComponent(kind)`, `setComponent(value)`, `getProperty(name)`, `setProperty(name, value)`, `hasTag`, `send`, `despawn` |
| `Self` (hooks' `self`) | a `GameObject` plus `props` (this behaviour's properties), `state` (kept between steps) |

Rust (`solidcraft_game_script`):

| Item | What |
|---|---|
| `ScriptSystem` | `new(registry)`, `with_limits(registry, limits, seed)`, `add_script(path, source)`, `errors()`, `take_errors()`, `ts_state(id, index)`, `stop_flag()`, `set_clock(f)`, `registry_mut()`; implements `game_core::System` |
| `Behaviour` | `on_start`, `on_step`, `on_collision`, `on_trigger`, `on_message`, each `-> Result<(), GameError>` |
| `BehaviourCtx` | `id`, `dt`, `time`, `frame`, `find`, `find_all`, `exists`, `name`, `transform`/`set_transform`, `position`/`set_position`, `world_transform`, `component`/`set_component`, `property`/`set_property` (own), `property_of`/`set_property_of`, `spawn`, `despawn`, `send`, `apply_impulse`, `action`, `pressed`, `random`, `random_range`, `world()` |
| `BehaviourRegistry` | `register(name, factory)`, `register_default::<B>(name)`, `make`, `names`, `contains` |
| `BehaviourModule` | `parse(path, source)`: exports found and blanked, or a `ModuleError` with line and column |
| `GAME_D_TS`, `PRELUDE`, `step_limits()`, `maths()` | the declaration file, the API prelude, default limits, deterministic maths |
| `IMPULSE_MESSAGE`, `ERROR_MESSAGE`, `is_engine_message` | engine message names |

A mover:

```ts
export function onStart(self: Self) {
  self.state.steps = 0;
}

export function onStep(self: Self, dt: number) {
  const speed = (self.props.speed as number) ?? 1;
  const p = self.position;
  self.position = [p[0] + input.action("move_x") * speed * dt, p[1], p[2]];
  self.state.steps = (self.state.steps as number) + 1;
}
```

A Rust behaviour:

```rust
#[derive(Default)]
struct Spinner { angle: f64 }
impl Behaviour for Spinner {
    fn on_step(&mut self, ctx: &mut BehaviourCtx<'_>, dt: f64) -> Result<(), GameError> {
        self.angle += dt;
        let me = ctx.id();
        let mut t = ctx.transform(me)?;
        t.rotation = Transform::from_axis_angle([0.0, 0.0, 1.0], self.angle).rotation;
        ctx.set_transform(me, t)
    }
}
let mut registry = BehaviourRegistry::new();
registry.register_default::<Spinner>("spinner");
let mut scripts = ScriptSystem::new(registry);
scripts.add_script("scripts/mover.ts", include_str!("mover.ts"));
world.step(&mut [&mut scripts /*, physics, graphs */], dt)?;
```

### Joints and animation

Behaviours reach the joints an object kept from its CAD assembly and its animation clips (design
on the [animation](animation.md) page). Values are radians (revolute, cylindrical) or metres
(slider); they are clamped to the joint's limits.

| TypeScript | Rust (`BehaviourCtx`) | What |
|---|---|---|
| `obj.joint(name)` | `joint(id, name)` | a `Joint` handle (null if the object has no such joint) / the `Joint` |
| `obj.joints()` | `joint_names(id)` | the object's joint names |
| `obj.bakedJoint(name)`, `joint.baked` | `baked_joint(id, name)` | kind, parent and child part, frame (+Z is the axis), limits, as baked |
| `joint.value`, `joint.value = v` | `set_joint(id, name, v)` | read, or place now (ends a drive) |
| `joint.driveTo(target, speed?)` | `drive_joint(id, name, target, speed)` | move toward a target at `speed`/s (0: in one step) |
| `joint.stop()` | `stop_joint(id, name)` | end the drive where it is |
| `joint.target`, `.speed`, `.velocity`, `.limits`, `.kind` | fields of `Joint` | the drive and the joint's data |
| `obj.animation.play(clip, {fade, speed, from})` | `play_clip(id, clip, PlayOptions)` | start a clip, cross-fading over `fade` s |
| `obj.animation.stop()` | `stop_clip(id)` | |
| `obj.animation.seek(t)` | `seek_clip(id, t)` | show the clip at `t` now; no events fire |
| `obj.animation.pause()`, `.resume(speed?)`, `.speed` | `set_clip_speed(id, s)` | |
| `obj.animation.state` | `animation_state(id)` | `{clip, time, length, speed, playing, finished, blend}` |
| `obj.animation.clips()` | `clip_names(id)` | |

Clip events arrive in `onMessage` under their own names (from the clip's object, data
`{clip, time, data}`), with `animation_finished` when a `once` clip ends and `hud` when a HUD track
changes. Drives and clips move in `AnimationSystem`, which the player runs after the behaviours,
so a `driveTo` in `onStep` starts moving in the same step.

```ts
export function onStep(self: Self, dt: number) {
  const yaw = self.joint("turret_yaw");
  if (yaw) yaw.driveTo(yaw.value + input.action("turn") * 0.5, 1.2);
  if (input.pressed("open")) self.animation.play("hatch_open", { fade: 0.2 });
}
```

## How to try it

```
export CARGO_TARGET_DIR=...            # your own
cargo test -p solidcraft-game-script   # movers, spawners, Rust behaviours, runaway and broken scripts
cargo test --release -p solidcraft-game-script timing -- --ignored --nocapture   # per-step cost
cargo check -p solidcraft-game-script --target wasm32-unknown-unknown
```

To type-check a game's scripts in an editor, put [`game.d.ts`](../game.d.ts) next to them (or in
`tsconfig.json`'s `files`).

## Progress log

### 2027-01-01 (joints and animation, branch `game/animation-api`)

- The joint and animation API above, in `game.d.ts` (both copies), the prelude, the host
  functions and `BehaviourCtx`. Test `behaviours_drive_joints_and_play_clips`: a TypeScript
  module and a Rust behaviour each drive a joint, read the baked joint, play a clip, hear its event
  and `animation_finished`, seek and pause it, and a NaN drive is a hook error.

### 2027-01-01 (later)

- `7db3896`: writing `obj.position` / `obj.rotation` is one host call (one module on 50 objects:
  about 7 ms a step down to 4 ms, release). New test: a brick-breaker round played by behaviours
  alone (paddle and ball in TypeScript, score keeper in Rust, bricks despawned and scored by
  message). 20 tests pass; clippy `-D warnings`, fmt and the wasm32 check pass again (the first
  commit's test-module `cfg` tripped clippy's panic lint; fixed here).

### 2027-01-01

- Landed `game-script` v1 on `game/script`: `BehaviourModule` (exports blanked in place), the game
  prelude and `game.d.ts`, `BehaviourCtx`, `Behaviour` + `BehaviourRegistry`, `ScriptSystem`
  (events, mailbox, per-object errors, dedupe, seeded random, Stop, clock).
- Checked: `cargo test -p solidcraft-game-script` (19 tests: TS mover with input and state, TS
  spawner with despawn and targeted messages, Rust behaviour by name with collisions and impulses,
  TS and Rust exchanging messages, an endless loop stopped by the operation limit while the other
  module runs on, Stop, a runtime error reported once at `scripts/broken.ts:3`, one object's error
  not stopping its siblings, parse/default-export/import/missing-module errors, catchable host
  errors, seeded random, components/properties/time, hostile calls). Clippy `-D warnings`, fmt,
  `cargo xtask layers`, `cargo xtask licences --check` and the wasm32 check pass.
- rquickjs builds for `wasm32-unknown-unknown` here (craft-script compiles QuickJS with its own
  wasm libc; needs clang, which the VM has). On wasm there is no default clock, so only the
  operation budget bounds a run unless the host calls `set_clock`.
- Measured (release, this VM): one module-step costs about 2 ms with one object and about 7 ms with 50 (4 ms after `7db3896`)
  (a fresh QuickJS runtime per run plus JSON host calls). Fine for a few scripted objects at
  60 Hz; see Open questions.

## Needs from others

- **core**: a target on `GameEvent::Message` (`to: Option<ObjectId>`) would let targeted messages
  cross between Logic Graphs and scripts. Until then targeted messages stay inside `ScriptSystem`;
  broadcast ones are `GameEvent::Message`. (Not done here: adding a field breaks other crates'
  constructors.)
- **physics**: done (2027-01-01). `crates/game-physics` reads `physics.impulse` and the other requests
  `BehaviourCtx::physics_request` sends (`PHYSICS_REQUESTS`); Rust behaviours call
  `ctx.physics_request("physics.joint", json!({"joint": "Turret yaw", "drive": "velocity", "value": 1.0}))`.
- **editor / session**: show `script.error` messages (data is a `BehaviourError` as JSON) in the
  Game View console, and offer `BehaviourRegistry::names()` in the inspector's Rust picker.
- **build / player**: pack `scripts/*.ts` and pass each to `ScriptSystem::add_script(path, source)`;
  the player registers the game's Rust behaviours before building the system. On the web, call
  `set_clock` with `performance.now()`.
- **logic-graphs**: messages are plain `GameEvent::Message` (names without `physics.`/`script.`);
  anything a graph sends reaches scripts' `onMessage` the next step.

## Open questions

- **Per-step cost.** A persistent QuickJS context (module evaluated once, hooks called each step)
  would cut the ~2 ms floor to microseconds, but craft-script builds a fresh runtime per run by
  design (nothing leaks between runs). A `TsSession` in craft-script with the same limits per call
  is the clean fix; it belongs upstream in `crates/script`, as its own PR.
- Should a behaviour that errors every step be disabled after N steps? Today it keeps running and
  its error is reported once.
- Rust behaviours run before TypeScript ones in a step. If games need an explicit order, add a
  `priority` to the behaviour component (core).
