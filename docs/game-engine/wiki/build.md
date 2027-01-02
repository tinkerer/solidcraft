# Build pipeline

Workstream 8 of [GameEngine.md](../../../GameEngine.md) · [wiki home](Home.md)

`crates/game-build` and `solidcraft-cli game`: bake CAD, pack `.scgame`, emit native and web players.

## Status

In review (branch `game/build`): designs bake to `BakedModel`s with a digest cache, the `.scgame` bundle and web/native/bundle folders build, `game.bake`/`game.build` commands and `solidcraft-cli game build|bake` work; the player itself comes from [player](player.md).

## Design

A game folder (layout in [GameEngine.md](../../../GameEngine.md#architecture)) becomes a bundle in three steps:

1. **Collect.** `game.json` is read (at most 64 MiB) as a `game_core::Game`. Every `CadModel` in its scenes and prefabs is collected once per distinct `(design, part, configuration, keep_joints, tolerance_mm)`.
2. **Bake.** Each design is opened headlessly through the engine (`read_design_with_model`, then `Session::opened_at`, which keeps the model the file saved when it is current). It is baked as follows:
   - **Parts.** With `keep_joints`, a part is one rigid group from `assembly.mass_properties`: the occurrences that move as one. Its path is the group's frame occurrence path (`Turret/Barrel`), or `root` for the design's own bodies, and its transform is the group's frame. Without `keep_joints`, the design is one part in the design's frame. `part` keeps one component subtree (by occurrence path) or one body (by name).
   - **Meshes.** Each body is tessellated by the kernel at the chord tolerance, with the display angle. It is placed by its occurrence and expressed in the part's frame in metres (`MM_PER_M`). Normals are turned with it, and a mirrored placement reverses the winding. Each triangle keeps the persistent name of its B-rep face (`doc::naming::face_names`), so materials can be assigned per face.
   - **Mass.** Each body's mass comes from `assembly.mass_properties` at its material's density. Its centre comes from the exact B-rep measurement (`ModelBody::measure`). These combine per part into a mass in kg and a centre in the part's frame. A closed body that cannot be measured leaves its part without a mass and adds a warning. `cad_material` is the material of the heaviest body.
   - **Colliders.** `convex_hulls` come from [`hull.rs`](../../../crates/game-build/src/hull.rs). Each body's hull has at most 256 points. With `pieces` (the default), a body is split across the longest side of its box while the two halves' hulls hold at most 85% of the whole hull's volume, up to three times. An L-bracket becomes two boxes; a box stays one. The idea matches Play mode's pieces that follow a part's hollows, but the code is new here.
   - **Joints.** `joint.inspect` gives each unsuppressed, active joint whose two sides lie in different parts. It is baked as `BakedJoint {kind: the engine's type name, parent: side a's part, child: side b's part, frame: side a's frame in the parent's frame, limits: the first value's, in radians or metres}`.
   - **Looks.** Each part's look in its design becomes `BakedPart::appearance` and a game material. The look is the assigned appearance, its PBR values and glow, and the image maps of the `Game` render setup (else of another setup) with their planar projection. The material is written as `materials/cad-<hash>.json`, with its images in `materials/textures/`. See [materials](materials.md#upstream-appearances-and-textures). A part whose only look is its physical material's has no `appearance` and is drawn as before.
   - **Cache.** The cache key is the sha-256 of (baker version, design digest, tolerance, part, configuration, keep_joints, hull mode). Bakes are kept in `<game>/.scbuild/cache/<key>.json`, and the materials and images they made are kept under `<game>/.scbuild/cache/assets/`. A cached bake is used only when its `source_digest` matches, it validates, and the files its looks need are still there. `BAKER_VERSION` 2 (with looks) bakes again what version 1 cached.
3. **Pack.** `manifest.json`, `game.json`, `baked/<stem>-<key12>.json` and every file under `graphs/ materials/ scripts/ sounds/ textures/` are zipped, deflated, with fixed times, so the same game gives the same bytes. Links and hidden files are skipped. The materials and images the bakes made of the parts' looks are added next. A file of the game's own with the same name wins, with a warning.

Output folder (`--out`):

```
<out>/                      --target web                  --target native           --target bundle
  player.json               {format, bundle, name, version, target}
  game.scgame               the bundle
  index.html                the player's own, else ours
  solidcraft_player.js      from the web player folder
  solidcraft_player_bg.wasm from the web player folder
  solidcraft-player[.exe]                                 the player executable
```

The player is found at `--player PATH`, then at `SOLIDCRAFT_PLAYER_WEB` or `SOLIDCRAFT_PLAYER_NATIVE`, then at `player-web/` or `solidcraft-player` next to the running program. If no player is found, the bundle is still built and a warning says what is missing. The fallback `index.html` imports `./solidcraft_player.js` and awaits its default export (wasm-bindgen `--target web`).

Everything is hostile input:
- Design paths must be relative with `/`, must not contain `..`, and must not resolve outside the game folder, links included.
- Sizes are bounded: designs up to 1 GiB, bundle entries up to 512 MiB, bundles up to 2 GiB unpacked, at most 20,000 entries, and baked meshes up to `MAX_VERTICES`.
- Bundle entry names are checked when writing and when reading. Only `manifest.json`, `game.json`, `baked/…` and the asset folders are allowed; `..`, absolute paths, backslashes, colons and control characters are refused.
- Sizes a zip declares are not trusted: each entry is read up to one byte past its limit.

## API

Rust (`solidcraft-game-build`):

| Item | What |
|---|---|
| `bundle::{Bundle, BundleManifest, BakedEntry, PlayerManifest}` | The `.scgame` format. `Bundle::from_bytes` / `to_bytes`, `Bundle::baked_for(&CadModel)`, `PlayerManifest::from_json`. Needs no kernel: the player uses `default-features = false`. |
| `hull::{convex_hull, convex_pieces, Hull}` | Convex hulls and pieces, pure maths. |
| `bake_design_bytes(design, bytes, path, &BakeOptions) -> Baked` | Bakes one design file (feature `bake`, the default). `Baked::files` holds the materials and images made of its parts' looks. |
| `appearance::{SurfaceIndex, body_look, make_material, decode_map}` | A part's look in its design made a game material (feature `bake`). |
| `bake_session(&mut Session, design, digest, &BakeOptions)` | Bakes an open session. |
| `build_game(folder, &BuildOptions) -> BuildReport`, `bundle_game`, `cad_models` | Builds a folder. |
| `COMMANDS` | `game.bake`, `game.build`. engine-app installs them as the `game` family. |

Engine commands (input and output schemas through `TypedContract` and `output_schema_for`):

- `game.bake {tolerance_mm?, part?, keep_joints?, hulls?: none|single|pieces, include_model?}` → `{design, parts: [{path, vertices, triangles, faces, mass_kg?, center_of_mass_m?, convex_pieces, material?, appearance?, game_material?, texture_maps?}], joints, warnings, model?}`. It bakes the open design as it is now and only reads.
- `game.build {folder, out, target?: bundle|web|native, player?, default_tolerance_mm?, hulls?, rebake?}` → `BuildReport {name, target, bundle, bundle_bytes, models: [{design, part, file, cached, parts, joints, triangles, mass_kg}], assets, written, warnings}`. It works on desktop and in the CLI; the browser build refuses it.

For the player ([player](player.md)): read `player.json` with `PlayerManifest::from_json`, fetch or read `bundle`, and call `Bundle::from_bytes`. For each object's `CadModel`, call `bundle.baked_for(model)`, which matches design, part, configuration, joints and tolerance. A zero tolerance means `manifest.default_tolerance_mm`.

## How to try it

```sh
export CARGO_TARGET_DIR=/home/azureuser/sc-targets/engine
cargo run -p solidcraft-cli -- game bake path/to/design.sc --keep-joints --out /tmp/design.baked.json
cargo run -p solidcraft-cli -- game build games/brickyard --target web --out /tmp/brickyard-web --player <web player folder>
cargo run -p solidcraft-cli -- exec game.bake '{"tolerance_mm": 0.5}' --in path/to/design.sc
cargo test -p solidcraft-game-build
```

## Progress log

- **2027-01-01**: First working pipeline on `game/build`:
  - the bundle format, bounded and checked both ways;
  - convex hulls and convex pieces;
  - baking through `assembly.mass_properties`, `joint.inspect` and kernel tessellation, with a digest-keyed cache;
  - the folder build with web, native and bundle targets;
  - the `game.bake` and `game.build` commands, installed as the engine's `game` family;
  - `solidcraft-cli game build|bake`.

  Tests cover the `examples/material-card.json` box (exact 0.8 g, 12 triangles, 6 named faces, one 8-point hull), a plate and knob on a revolute joint kept as two parts and a joint, building web and native folders, cache hits and misses, a bundle round trip, and hostile bundles and game folders.

- **2027-01-01**: Design looks bake into games (branch `game/appearance-bridge`):
  - each part's appearance, PBR values, glow and render-setup image maps become `BakedPart::appearance` and a game material with its textures in the bundle;
  - the player draws a part with it unless the game gives the object a material;
  - the cache keeps the generated files, and `BAKER_VERSION` is 2;
  - `Session::surface_plans(setup)` (engine) gives a setup's maps with their bytes.

  Tests: a board with `Steel - Satin PBR` and colour, normal and roughness maps bakes to the right scalars, roles, planar mapping and packed roughness; a design with no look of its own bakes as before; hostile and oversized images are left out without panics; a built game carries the files through the cache; an author's file of the same name wins.

## Needs from others

- **player**: build the web player as `solidcraft_player.js` and `solidcraft_player_bg.wasm` (wasm-bindgen `--target web`, default export starts it) plus an optional `index.html`. Read `player.json`, then the bundle, through `solidcraft-game-build` with `default-features = false`. The native executable is `solidcraft-player[.exe]`, and it reads `player.json` next to itself.
- **physics**: `BakedPart.convex_hulls` are point clouds in the part frame, in metres; hull them again with rapier's `ConvexPolyline`/`convex_hull`. `mass` and `center_of_mass` are exact; the inertia tensor is not baked yet (see open questions).
- **materials / rendering**: `BakedMesh.uvs` is empty for now, so project UVs from the material (box, planar and so on) or ask for B-rep face-parameter UVs at bake time. A part's baked look (`BakedPart::appearance.material`) names a material in the bundle; draw it when the object has no material component. `triangle_faces` and `face_names` carry the persistent face names for `MaterialRef.face_overrides`.
- **integration**: this branch adds a `game` command family. It touches `crates/engine/src/cmd/mod.rs` (`FAMILY_KEYS`), `crates/engine-app` (install, dependency) and `xtask/src/layers.rs` (intra-layer order `engine → engine-cam → game-build → engine-app`).

## Open questions

- Should the inertia tensor be baked (game-core `BakedPart` has no field for it yet)? `assembly.mass_properties` already gives it per rigid group, so an additive `inertia_kg_m2` would be easy.
- UVs: bake them from B-rep face parameters (exact, per face), or leave UVs to `game-material`'s projections?
- Level of detail: should one design be baked at several tolerances for LOD in one entry?
- `configuration` is applied with `config.activate` in the build's private session. `game.bake` on an open design bakes it as it is, so activate a configuration first.
