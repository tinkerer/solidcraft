# Logic Graphs

Workstream 2 of [GameEngine.md](../../../GameEngine.md) · [wiki home](Home.md)

`crates/game-logic`: visual behaviour graphs, their node library, type checks and interpreter.

## Status

In review: the data model, the 69-node library, the compiler and the interpreter are done and tested on branch `game/logic`. Next: merge into `feat/game-engine`.

## Design

A **Logic Graph** is SolidCraft's own visual behaviour format, designed from scratch. It borrows
no node names, icons or docs from any other engine. A graph is a file `graphs/<name>.json` in a
game folder. An object runs it through a behaviour component,
`{"type": "behaviour", "source": "graph", "graph": "spinner"}` (see [core](core.md)). Every object
that runs a graph gets its own copy of the graph's state.

### Data model

- `Graph { format: "solidcraft-logic/1", name, nodes, links, variables }`.
- `Node { id, kind, position, values, comment }`. `kind` is a stable dotted name from the library
  (`flow.branch`, `object.move`). `position` is the node's place on the editor canvas. `values`
  holds the values typed into unlinked inputs, by pin name.
- `Link { from: {node, pin}, to: {node, pin} }` always runs from an output pin to an input pin.
- `Variable { name, type, default }`. Each object keeps its own values. If the object's behaviour
  has a property with the same name (set in the inspector), that property overrides the default.
- A `Value` in JSON is tagged with its type: `{"number": 2}`, `{"vector": [0, 0, 1]}`,
  `{"text": "fire"}`, `{"bool": true}`, `{"object": 12}`, `{"object": null}`, or `"none"`.

### Pins and type rules

Pin types are `exec` (flow), `bool`, `number`, `vector`, `text`, `object` and `any`.

| Link | Allowed? |
|---|---|
| `exec` to `exec` | yes. Each flow output has at most one link. An input may receive many. |
| data to the same type | yes. Each data input has at most one link. An output may feed many. |
| `any` to or from any data type | yes. The value is converted where it is read. |
| `number` to `vector` | yes, as a splat: `n` becomes `(n, n, n)` |
| `bool` to `number` | yes: false is 0, true is 1 |
| any data type to `text` | yes, written out the way the editor shows it |
| everything else | no (`type_mismatch`) |

An input pin can also be:

- **required**: it must have a link or a typed value (for example If's condition, or a prefab
  name);
- **constant**: it takes a typed value, never a link (event names, a timer's period, compare
  tests, choices);
- **self-default**: an object input left unlinked means the graph's own object.

A number that comes out non-finite (NaN or infinity) reads as 0. A node that would place an
object at a non-finite transform is refused with a runtime error.

### Node library (69 kinds)

The list below is also `library_json()`. Titles and help text are English. Each descriptor
carries `text_key` (`logic.node.<kind>`), which the editor can use to look up translations.

- **Events** (flow starts here): When the game starts, Every step (step seconds, game time),
  When an action is pressed, When a key is pressed, When this touches something (other,
  impulse), When something enters a trigger (other), When a message arrives (from, data), On a
  timer (seconds, repeat; times run).
- **Flow**: If (yes/no), In order (four outputs, run one after another), For each tagged object
  (each/object/index/done), Repeat (each/index/done), Gate (enter/open/close/toggle, starts
  open), Wait (carries on after N seconds of game time; flow before the wait goes on straight
  away), Only once (with reset).
- **Maths**: add, subtract, multiply, divide (dividing by 0 gives 0), compare (`<` `<=` `==` `!=`
  `>=` `>`), keep between, blend, random number (from the seeded generator), both, either, not,
  sine, cosine, size.
- **Vectors**: make, split, add, subtract, scale, dot, cross, length, direction, distance.
- **Objects**: this object, find by name, find by tag, still here, placement (position, rotation,
  scale, scene position, facing), place (inputs left unset keep their current value), move
  (along the parent's axes or its own), turn (about the parent's axis or its own), face towards,
  create from prefab (returns the new object), remove, get or set a behaviour property.
- **Input**: action value (−1..1, and whether it is held).
- **Messages**: send message (name and data, to everyone listening).
- **Physics**: push (impulse), set speed (velocity), drive joint (a joint the object's design
  kept, at a rate), drive vehicle (drive and steer, -1..1). Each is a request for the
  [physics bridge](physics.md#calling-physics-from-behaviours); **Send message** with a
  `physics.*` name and a data object reaches its other requests (forces, raycasts).
- **Variables**: get or set a graph variable (typed by the variable's declaration), get or set
  an object variable (shared by every graph and script on the object).
- **Debug**: show in log.
- **Animation**: joint, set joint, drive joint, kept joint, play clip, stop clip, seek clip, clip
  state (see "Joints and animation" below).

Conventions: positions and rotations are relative to the object's parent. Rotation appears on
pins as angles in radians about X, Y and Z, applied in that order about the parent's axes
(`q = qz·qy·qx`). An object's front is its own +Y, and +Z is up. All trigonometry goes through
`cad_geom::det`, so the native and web builds compute the same bits.

### Joints and animation

Eight nodes in the Animation category reach the joints an object kept from its CAD assembly and
its animation clips (design on the [animation](animation.md) page). Each has an object input that
defaults to the graph's own object.

| Kind | Title | Pins |
|---|---|---|
| `joint.get` | Joint | joint → value, target (the value when not driven), speed, lower and upper limit (0 and 0 without limits), found |
| `joint.set` | Set joint | flow; joint, value: places it now within its limits and ends a drive |
| `joint.drive` | Drive joint | flow; joint, target, speed (default 1/s; 0: in one step) |
| `joint.baked` | Kept joint | joint → kind, parent part, child part, position and axis in the parent part's frame, found |
| `animation.play` | Play clip | flow; clip, fade seconds, speed (default 1) |
| `animation.stop` | Stop clip | flow |
| `animation.seek` | Seek clip | flow; time: shows that pose now, no events fire |
| `animation.state` | Clip state | → clip, time, length, playing |

A missing joint or clip is a runtime error of that node only. Clip events arrive as messages:
catch them with *When a message arrives* named after the event (or `animation_finished`, `hud`).

### Compiler

`compile(&graph)` checks the whole graph and returns either a `Program` or every problem it
found, each as a `LogicError { code, node, pin, message }` (up to 500). It checks for:

- sizes over the caps (4096 nodes, 16384 links, 256 variables, an 8 MB file, 262144
  instructions);
- duplicate node ids, unknown kinds, unknown pins, links that point the wrong way, wrong types;
- more than one link into a data input or out of a flow output, and links into constant pins;
- missing required inputs;
- unknown or badly typed variables, and values that are not one of a pin's choices;
- **data cycles**: data links that feed back into themselves, found by a depth-first search.
  Flow loops are allowed and are bounded at run time.

**Compiled form.** Each flow input of each node becomes a block. A block first runs the pure
nodes (nodes with no flow pins) that its data inputs need, in dependency order, and then the
node itself. A flow link becomes a jump to the target's block. Every data output has a register.
A pure node writes its registers each time a block that needs it runs. Any other node writes its
registers when it runs, so a value from an event, a loop index or a new object stays readable
further along the flow. `Program::disassemble()` prints the instruction list.

### Interpreter

`LogicSystem` implements `game_core::System`. On every step it does the following:

1. It matches instances to the scene. Every active object with an enabled graph behaviour whose
   graph is loaded gets an instance. Instances of removed objects are dropped.
2. For each instance, in order: waits that are due, When the game starts (the first time only),
   Every step, timers, pressed actions and keys, then collisions, triggers and messages since
   the last step.

**Limits** (`Limits`, all adjustable):

- 100000 instructions per event run;
- 2000000 instructions per step for all graphs together;
- nesting 256 deep (loops inside sequences inside loops);
- 1024 pending waits per object.

A run that goes over a limit is cut off with a `step_limit` or `stack_overflow` error. The error
is kept in `LogicSystem::errors()`, announced as a `logic.error` message, and the game goes on.
A wait of 0 seconds carries on in the next step, so a loop through a wait cannot spin inside one
step. Failed requests, such as an unknown prefab or a removed object, are `runtime` errors. They
skip that node's effect, and flow carries on.

**Events and messages.** Put `LogicSystem` after physics in the world's system list, so the
collisions of a step reach graphs in the same step. Messages that graphs send reach other graphs
in the next step. The system carries them forward itself, so they arrive even if the host drains
the world's events between frames.

**Random numbers** come from a SplitMix64 sequence seeded by `LogicSystem::new(seed)`. The same
seed, inputs and graphs give the same game.

## API

```rust
use solidcraft_game_logic::*;

let mut g = Graph::new("spinner");
g.set_variable("speed", PinType::Number, Value::Number(1.57))?;
let step = g.add_node("event.step", [0.0, 0.0])?;
let speed = g.add_node("variable.get", [0.0, 120.0])?;
g.set_value(speed, "name", Value::Text("speed".into()))?;
let mul = g.add_node("maths.multiply", [200.0, 60.0])?;
let turn = g.add_node("object.rotate", [400.0, 0.0])?;
g.connect(PinRef::new(step, "then"), PinRef::new(turn, "in"))?;   // checks types
g.connect(PinRef::new(step, "dt"), PinRef::new(mul, "a"))?;
g.connect(PinRef::new(speed, "value"), PinRef::new(mul, "b"))?;
g.connect(PinRef::new(mul, "result"), PinRef::new(turn, "angle"))?;
let problems: Vec<LogicError> = validate(&g);                     // empty: it compiles
std::fs::write(graph_path("spinner"), g.to_json()?)?;             // graphs/spinner.json

let mut logic = LogicSystem::new(seed);
logic.add_graph(&g)?;                          // or add_graph_json("graphs/spinner.json", text)
world.step(&mut [&mut physics, &mut logic], dt)?;
for e in logic.take_errors() { /* show in the Game View log, highlight e.error.node */ }
```

For the editor canvas:

- `descriptors()` and `descriptor(kind)` describe every node kind: kind, title, category, help,
  text key, pins with type, default, required, constant, self-default and choices, and whether
  the node is pure or an event.
- `library_json()` returns the same as JSON, together with the pin types and the implicit
  conversions.
- `can_link(from, to)` tells the canvas, while the user drags a link, whether it may drop there.
- `Graph::{add_node, remove_node, connect, disconnect, set_value, set_variable, pin_type}` are the
  edits. Each one checks its input, so the editor commands can wrap them directly.

## How to try it

```sh
export CARGO_TARGET_DIR=/home/azureuser/sc-targets/logic
cargo test -p solidcraft-game-logic
```

The tests in `crates/game-logic/src/tests.rs` are working examples:

- a spinning object, and a behaviour property overriding its speed;
- a mover driven by the A and D keys;
- a prefab spawned on a timer;
- every flow node;
- for each, and waits;
- messages, collisions and physics requests;
- placement and face towards;
- endless loops cut off;
- every check error, with the node it is on;
- a JSON round trip;
- the library JSON;
- random numbers that follow the seed;
- 400 fuzzed graphs (half of them wild, half keeping to the rules), none of which panics or
  leaves a non-finite transform;
- refusal of hostile sizes.

## Progress log

- **2027-01-01** (branch `game/animation-api`): the eight Animation nodes above, run by
  `LogicSystem` through `game_core::joint` and `game_core::animation`. Test
  `joint_and_animation_nodes_drive_play_and_read`: a graph drives a joint to its limit, plays a
  clip, hears the clip's event, reads the joint and the kept joint, and a missing joint is one
  node's runtime error.
- **2027-01-01**: The first complete version is on branch `game/logic`. It covers the value and
  pin type rules, the graph file format and its edits, the 61-node library with descriptors and
  `library_json`, the compiler (all the checks above, and blocks with registers), and
  `LogicSystem` with limits, waits, timers, gates, loops, messages, collisions, physics requests
  and object variables. Checked with `cargo fmt`, `cargo clippy -p solidcraft-game-logic
  --all-targets -D warnings`, `cargo test -p solidcraft-game-logic` (16 tests), `cargo check
  --target wasm32-unknown-unknown`, `cargo xtask layers` and `cargo xtask lists`. Next: merge
  into `feat/game-engine`, then commands for the editor canvas with [editor](editor.md) and
  [editor in the app](editor-integration.md).

## Needs from others

- **[Physics bridge](physics.md)**: done (2027-01-01). `crates/game-physics` carries out
  `physics.impulse`, `physics.set_velocity`, `physics.joint` and `physics.vehicle` (the constants
  `PHYSICS_IMPULSE`, `PHYSICS_SET_VELOCITY`, `PHYSICS_JOINT`, `PHYSICS_VEHICLE`) and emits
  `GameEvent::Collision` and `GameEvent::Trigger`.
- **[Core](core.md)**: two small additive requests.
  1. A running event count, or `World::events_since(seq)`. Logic Graphs now detect a drained
     event list by comparing the last event they saw. An exact sequence number would make that
     detection watertight.
  2. A world-level seeded generator (`World::rng`), so graphs, scripts and AI draw from one
     sequence. Logic Graphs have their own seeded SplitMix64 for now.
- **[Editor](editor.md)**: draw the canvas from `library_json()`. Show `LogicError.node` and
  `pin` as highlights. Show runtime errors and the `logic.print` and `logic.error` messages in
  the Game View's log.
- **[Scripting](scripting.md)**: object variables are kept in a custom component,
  `{"type": "custom", "kind": "variables", "data": {name: value}}` (`OBJECT_VARIABLES`).
  TypeScript behaviours can share them by reading and writing the same component. Message data
  uses plain JSON: a vector is `[x, y, z]` and an object is `{"object": id}`.
- **[Build](build.md)**: bundle the `graphs/*.json` files, and check them with `validate` at
  build time so a broken graph fails the build rather than the player.

## Open questions

- Should messages carry an optional target object? `GameEvent::Message` has no recipient, so
  sending a message reaches every graph listening for that name. Graphs can filter on the From
  output.
- Should graphs be able to call other graphs (subgraphs or functions)? This is not in v1.
- Node titles and help are English strings owned by this crate. When the editor shows them, it
  should add their translations under `logic.node.<kind>` to `assets/locales/pending/`.
