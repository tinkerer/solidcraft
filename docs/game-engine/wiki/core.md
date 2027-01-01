# Core model and world

Workstream 1 of [GameEngine.md](../../../GameEngine.md) · [wiki home](Home.md)

`crates/game-core` (package `solidcraft-game-core`) holds the objects, components, scenes, prefabs, the fixed-step world and input actions. Every other workstream builds on it.

## Status

In review on branch `game/core` (2027-01-01). Edit ops, prefab instances (nested, with overrides), fast queries, timers, a seeded RNG, scene loading and format versioning are done and tested. The v0 names are unchanged.

## Design

- **Plain data, checked at the door.** `Game`, `Scene`, `GameObject`, `Component` and `Prefab` are serde structs. Loading (`Game::from_json`) and every edit check sizes, references, loops and finite numbers, and return a `GameError`. They never panic. The crate denies `unwrap`, `expect`, `panic` and `unsafe`.
- **Edits are data.** Every change an editor makes is an `EditOp` (one scene) or a `GameOp` (the whole game). `apply()` returns the inverse op, so undo and redo are just more ops. Ops are JSON tagged by `"op"`, and the [session](session.md) sends them between windows. A refused op, or a batch with one refused step, leaves the target unchanged.
- **Prefab instances are linked, not copied.** An instance root carries a `PrefabInstance` link. It is stored as `Component::Custom { kind: "prefab_instance" }`, so code written against v0 keeps it untouched. The link maps each prefab object (by **key**) to its scene object and lists the instance's **overrides**.
  - Keys are the prefab-local id as a decimal (`"3"`). An object of a nested prefab has the placeholder's key, then a slash, then its key inside the nested prefab (`"5/2"`). A nested prefab's root takes its placeholder's key.
  - Keys do not change when the prefab gains or loses other objects, so overrides stay attached.
- **Nested prefabs** are placeholder objects inside a prefab that carry a `prefab_instance` link with no `objects`. The nested prefab is placed there, with the placeholder's name and transform and the placeholder's overrides. Nesting stops at 16 levels and may not loop.
- **Queries.** `Scene::get` walks the list, which is fine for one lookup. `SceneIndex` is built once per frame (linear time) and answers each lookup in log time: children, hierarchy order, tag, component kind and depth. `TransformCache` computes every world transform in one pass, each object once.
- **Determinism.** `World::rng` is xoshiro256** seeded through SplitMix64 (public-domain algorithms), and its output is pinned in a test. Angles and Gaussian samples use `cad_geom::det`. Timers fire in due-time order, with ties broken by creation order. There is no platform randomness and no wall clock, so replays and lockstep agree.
- **Scenes at run time.**
  - `load_scene` replaces the world's scene. Timers and additive scenes go; time, RNG and events continue.
  - `load_scene_additive` adds another scene's objects with fresh ids and renumbers their prefab links. `unload_scene` removes them again.
  - A behaviour calls `request_scene` during a step; the change happens when the step ends.

## API

Every public type, in brief. The rustdoc in `crates/game-core/src` has the details.

| Type | What it is |
|---|---|
| `Game` | A whole `game.json`: `format`, `name`, `version`, `start_scene`, `scenes`, `prefabs`, `input`. `from_json` and `to_json` read and write it; `validate` checks it; `scene(name)` and `prefab(name)` look up by name. It also computes prefab ops: `expand_prefab`, `instantiate_op`, `instance_overrides`, `record_overrides_op`, `sync_instance_op`, `revert_instance_op`, `sync_all_op` and `apply_instance_op`. |
| `Scene`, `SceneSettings` | A tree of objects, plus gravity, `fixed_dt`, ambient light and the environment map. Methods: `add`, `remove`, `set_parent`, `get`, `find`, `children`, `roots` and `world_transform` (v0). New: `index`, `world_transforms`, `hierarchy_order`, `with_tag`, `with_component`, `descendants`, `instantiate`, `record_overrides`, `sync_instance`, `revert_instance` and `instance_roots`. |
| `GameObject`, `ObjectId` | An object has an `id`, `name`, `parent`, `transform`, `components`, `tags`, `active` and, for one made from a prefab, the prefab's name in `prefab`. Ids are unique in a scene. |
| `Component` and its structs | `CadModel`, `MaterialRef`, `Camera`/`Projection`, `Light`/`LightKind`, `RigidBody`/`BodyKind`, `Collider`/`ColliderShape`, `Behaviour`/`BehaviourSource`/`ScriptLanguage`, `AudioSource`, and `Custom { kind, data }` for anything a crate defines for itself. `kind()` names a component. |
| `Prefab` | A template: `name` and `objects`, whose first object is the root. `validate` and `root`. |
| `PrefabInstance` | The link on an instance root: `prefab`, `objects` (key to scene id) and `overrides`. `read`, `write`, `to_component` and `placeholder` (a nested-prefab placeholder object). |
| `PrefabOverride`, `PrefabChange` | One override: an object key and a change. The change is `name`, `transform` (never the root's), `active`, `tags`, `component { kind, nth, component? }` or `removed`. |
| `PrefabObject` | One object of an expanded prefab: its `key`, its `parent` key and the `object`. |
| `EditOp` | A scene edit. Variants: `add_object`, `remove_object`, `restore_objects`, `set_object`, `set_transform`, `set_component` (the nth of a kind: set, add or remove), `insert_component`, `remove_component`, `reparent`, `rename`, `set_active`, `set_tags`, `move_object`, `set_settings` and `batch`. `apply(&mut Scene) -> Result<EditOp>` returns the inverse. |
| `GameOp` | A game edit. Variants: `scene { scene, edit }`, `set_prefab`, `insert_prefab`, `remove_prefab`, `add_scene`, `remove_scene`, `set_scene`, `set_start_scene`, `set_input` and `batch`. `apply(&mut Game)` returns the inverse. |
| `EditHistory` | Undo and redo stacks of `GameOp`s, with a step limit. Methods: `apply`, `undo`, `redo`, `can_undo` and `can_redo`. |
| `SceneIndex` | Lookups built once. Methods: `position`, `contains`, `get`, `children`, `roots`, `hierarchy_order`, `depth`, `subtree`, `with_tag`, `with_component` and `tags`. |
| `TransformCache` | Every world transform. Methods: `get`, `position` and `iter`. |
| `World` | A scene while it plays. Public fields: `game`, `scene`, `input`, `time`, `frame`, `rng` and `timers`. |
| `World` methods | `new` and `with_seed` start a world. `step` and `advance` run it. `spawn` places a prefab, expanding nested ones, and `despawn` removes an object. `emit`, `message`, `events` and `drain_events` handle events. `after` and `every` set timers. `transforms`, `world_transform` and `refresh_transforms` use the transform cache. `load_scene`, `load_scene_additive`, `unload_scene`, `additive_scenes` and `request_scene` change scenes. |
| `System` | A behaviour that runs every step: `name`, `start` and `step`. Logic Graphs, scripts, physics and ERP implement it. |
| `GameEvent` | An event: `spawned`, `despawned`, `collision`, `trigger` or `message { name, from, data }`. Timers and scene loads arrive as messages. |
| `SceneRequest`, `LoadedScene` | A scene change deferred to the end of the step (`single`, `additive` or `unload`), and the record of an additive load. |
| `Rng` | Seeded random numbers. Methods: `next_u64`, `next_u32`, `next_f64`, `range`, `below`, `range_i64`, `chance`, `pick`, `shuffle`, `angle`, `unit_vector`, `in_unit_disc`, `normal` and `fork`. It serialises, so a save continues the same sequence. |
| `Timers`, `Timer`, `TimerId`, `FiredTimer` | Game-time timers. Methods: `after`, `every`, `cancel`, `cancel_target`, `take_due` and `iter`. |
| `InputMap`, `InputAction`, `InputBinding`, `InputState` | Named actions bound to keys and axes (v0). |
| `BakedModel`, `BakedPart`, `BakedMesh`, `BakedJoint` | CAD baked for play (v0). See [build](build.md). |
| `Transform`, `Vec3`, `Quat` | Local transforms in metres, with unit quaternions `[x, y, z, w]`. |
| `GameError` | Every refusal. |
| `format` module | Versioning: `FORMAT_VERSION`, `FORMAT_PREFIX`, `MAX_GAME_JSON_BYTES`, `UPGRADES`, `format_version`, `format_tag` and `upgrade_game_json`. |
| Constants | `MM_PER_M`, `MAX_OBJECTS`, `MAX_COMPONENTS`, `MAX_DEPTH`, `FORMAT`, `PREFAB_INSTANCE_KIND`, `MAX_PREFAB_NESTING`, `MAX_PREFAB_OBJECTS`, `MAX_EVENTS`, `SCENE_LOADED` and `SCENE_UNLOADED`. |

### game.json schema and versions

The format tag is `solidcraft-game/<N>`, and this build writes and reads `solidcraft-game/1`.

- An older file is upgraded in memory by `format::UPGRADES`: entry `i` turns version `i+1` into version `i+2`.
- A newer file is refused with "saved by a newer SolidCraft".
- A file with no `format` reads as the current version.
- Unknown fields are ignored, so a field added with `#[serde(default)]` needs no version bump.
- To change the meaning of a field: bump `FORMAT_VERSION` and `FORMAT`, append an upgrade function, and add a test that loads a file of the old version.
- Files over 64 MiB are refused.

A short example follows. The full, tested example is [examples/core-game.json](examples/core-game.json).

```json
{
  "format": "solidcraft-game/1",
  "name": "Core example",
  "start_scene": "main",
  "input": { "actions": [{ "name": "move", "positive": ["key:D"], "negative": ["key:A"] }] },
  "prefabs": [
    { "name": "Brick", "objects": [{ "id": 1, "name": "Brick", "tags": ["brick"],
        "components": [{ "type": "cad_model", "design": "models/brick.sc" },
                       { "type": "collider", "shape": { "shape": "from_cad" } }] }] },
    { "name": "Wall", "objects": [
        { "id": 1, "name": "Wall" },
        { "id": 2, "name": "Left brick", "parent": 1, "transform": { "translation": [-0.2, 0, 0] },
          "components": [{ "type": "custom", "kind": "prefab_instance", "data": { "prefab": "Brick" } }] }] }
  ],
  "scenes": [
    { "name": "main", "objects": [
        { "id": 1, "name": "Camera", "components": [{ "type": "camera", "projection": { "perspective": { "fov_y": 1.0 } } }] },
        { "id": 2, "name": "Wall", "prefab": "Wall", "components": [{ "type": "custom", "kind": "prefab_instance",
            "data": { "prefab": "Wall", "objects": { "1": 2, "2": 3 },
                      "overrides": [{ "object": "2", "change": { "field": "name", "name": "Cracked brick" } }] } }] },
        { "id": 3, "name": "Cracked brick", "parent": 2, "prefab": "Wall", "tags": ["brick"],
          "transform": { "translation": [-0.2, 0, 0] },
          "components": [{ "type": "cad_model", "design": "models/brick.sc" },
                         { "type": "collider", "shape": { "shape": "from_cad" } }] }
    ] }
  ]
}
```

An edit op on the wire, and its inverse:

```json
{ "op": "set_transform", "id": 3, "transform": { "translation": [0, 0, 1] } }
{ "op": "scene", "scene": "main", "edit": { "op": "rename", "id": 3, "name": "Gold brick" } }
```

### Using it

```rust
use solidcraft_game_core::*;

let mut game = Game::from_json(text)?;
// Editor: place an instance as one undoable step.
let scene = game.scene("main").ok_or(GameError::NoScene("main".into()))?;
let (root, op) = game.instantiate_op(scene, "Wall", Transform::from_translation([0.0, 0.0, 3.0]), None)?;
let mut history = EditHistory::default();
history.apply(&mut game, &GameOp::scene("main", op))?;
// After edits: push the instance's changes into the prefab and every other instance.
let apply = game.apply_instance_op("main", root)?;
history.apply(&mut game, &apply)?;
history.undo(&mut game)?;

// Play: seeded, with timers and queries.
let mut world = World::with_seed(game, None, 1234)?;
world.every(0.5, "spawn_wave", None)?;
let bricks = world.scene.index().with_tag("brick").to_vec();
let x = world.rng.range(-1.0, 1.0);
world.advance(&mut [], 1.0 / 60.0)?;
```

## How to try it

```
export CARGO_TARGET_DIR=/home/azureuser/sc-targets/core
cargo test -p solidcraft-game-core           # 29 tests, 4 of them property tests
cargo check -p solidcraft-game-core --target wasm32-unknown-unknown
```

The tests show each feature in a short, readable form:

- `instances_record_revert_and_sync` and `applying_an_instance_updates_the_prefab_and_every_instance`: prefabs.
- `every_edit_op_undoes_and_redoes`: edit ops.
- `scenes_load_replace_add_and_unload`: scene loading.
- The `hostile` module: the property tests.

## Progress log

### 2027-01-01

- Landed `ee10a493c6b`: edit ops and history, prefab instances with nested prefabs and overrides (record, sync, revert, apply), `SceneIndex` and `TransformCache`, timers, the seeded `Rng`, scene loading (single, additive, unload, deferred) and format versioning with an upgrade chain.
- Landed `364b7c3cbbf`: 22 new tests (plus one that loads this page's example), including property tests. Random JSON, random text and spliced game files never panic, and random edit sequences keep scenes valid and undo exactly. The RNG's output is pinned against an independent implementation.
- Checked:
  - `cargo fmt`: clean.
  - `cargo clippy -p solidcraft-game-core --all-targets -- -D warnings`: clean.
  - `cargo test -p solidcraft-game-core`: 29 passed.
  - `cargo check --target wasm32-unknown-unknown`: passes.
  - `cargo xtask layers` and `cargo xtask lists`: OK.
- Next: whatever the session and editor need from the ops as they wire them up. A rigid-body-aware `World` clock may follow if physics asks for it.

## Needs from others

- [Session](session.md): send `EditOp`/`GameOp` JSON as is. Apply it with `GameOp::apply` and keep the returned inverse for undo (or use `EditHistory`). Prefab actions (`instantiate_op`, `apply_instance_op`, `revert_instance_op`, `sync_all_op`) produce ops, so they broadcast like any other edit.
- [Editor](editor.md): build the hierarchy panel from `SceneIndex::hierarchy_order` and `depth`. Hide components of kind `prefab_instance` in the inspector, and show the instance's overrides from `Game::instance_overrides`. After editing an instance, call `record_overrides_op` so the overrides are saved.
- [Logic Graphs](logic-graphs.md) and [scripting](scripting.md): use `world.rng` for randomness and `world.after` and `world.every` for timers. Timers arrive as `GameEvent::Message { name, from, data: {"timer", "due"} }`. To change scenes mid-step, use `world.request_scene`.
- [Build](build.md) and [player](player.md): `Game::expand_prefab` gives the flat objects of a prefab, nested ones included. `World::spawn` uses it already.
- [Physics](physics.md): `World::transforms()` is refreshed after every step. Call `refresh_transforms()` after moving bodies mid-step if later systems read it.

## Open questions

- Reparenting an object *inside* an instance is not an override: sync puts it back under its prefab parent. Should it become one?
- Components are matched by kind and position among that kind (`nth`). Reordering two behaviours of the same kind shows as two changes. Stable component ids would fix this, but they would change the format.
- Ids inside `Custom` component data (an ERP station that names another object) are not renumbered by additive loads or instancing. Should a crate be able to register an id remapper?
- `sync_all_op` and `apply_instance_op` copy the scene for each instance. That is fine for editor actions, but with thousands of instances per scene it may need an in-place path.
