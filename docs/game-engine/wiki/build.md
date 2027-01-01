# Build pipeline

Workstream 8 of [GameEngine.md](../../../GameEngine.md) · [wiki home](Home.md)

`crates/game-build` and `solidcraft-cli game`: bake CAD, pack `.scgame`, emit native and web players.

## Status

Designs bake to `BakedModel`s with a digest cache, the `.scgame` bundle and web/native/bundle folders build, and the `game.bake`/`game.build` commands and `solidcraft-cli game build|bake` work (merged). **Standalone packages** (branch `game/native-packaging`, in review): `game build --target native|web` and the `game.export` command ("Export Game") write a runnable package with the player, the bundle, an icon and a launcher, zipped as `<name>-<version>-<os>-<arch>.zip`, and, with `--embed`, one executable that carries the game. `scripts/package-game-cross.sh` builds packages for other systems. The player itself comes from [player](player.md).

## Design

A game folder (layout in [GameEngine.md](../../../GameEngine.md#architecture)) becomes a bundle in three steps:

1. **Collect.** `game.json` is read (at most 64 MiB) as a `game_core::Game`. Every `CadModel` in its scenes and prefabs is collected once per distinct `(design, part, configuration, keep_joints, tolerance_mm)`.
2. **Bake.** Each design is opened headlessly through the engine (`read_design_with_model`, then `Session::opened_at`, which keeps the model the file saved when it is current). It is baked as follows:
   - **Parts.** With `keep_joints`, a part is one rigid group from `assembly.mass_properties`: the occurrences that move as one. Its path is the group's frame occurrence path (`Turret/Barrel`), or `root` for the design's own bodies, and its transform is the group's frame. Without `keep_joints`, the design is one part in the design's frame. `part` keeps one component subtree (by occurrence path) or one body (by name).
   - **Meshes.** Each body is tessellated by the kernel at the chord tolerance, with the display angle. It is placed by its occurrence and expressed in the part's frame in metres (`MM_PER_M`). Normals are turned with it, and a mirrored placement reverses the winding. Each triangle keeps the persistent name of its B-rep face (`doc::naming::face_names`), so materials can be assigned per face.
   - **Mass.** Each body's mass comes from `assembly.mass_properties` at its material's density. Its centre comes from the exact B-rep measurement (`ModelBody::measure`). These combine per part into a mass in kg and a centre in the part's frame. A closed body that cannot be measured leaves its part without a mass and adds a warning. `cad_material` is the material of the heaviest body.
   - **Colliders.** `convex_hulls` come from [`hull.rs`](../../../crates/game-build/src/hull.rs). Each body's hull has at most 256 points. With `pieces` (the default), a body is split across the longest side of its box while the two halves' hulls hold at most 85% of the whole hull's volume, up to three times. An L-bracket becomes two boxes; a box stays one. The idea matches Play mode's pieces that follow a part's hollows, but the code is new here.
   - **Joints.** `joint.inspect` gives each unsuppressed, active joint whose two sides lie in different parts. It is baked as `BakedJoint {kind: the engine's type name, parent: side a's part, child: side b's part, frame: side a's frame in the parent's frame, limits: the first value's, in radians or metres}`.
   - **Cache.** The cache key is the sha-256 of (baker version, design digest, tolerance, part, configuration, keep_joints, hull mode). Bakes are kept in `<game>/.scbuild/cache/<key>.json`, and a cached bake is used only when its `source_digest` matches and it validates.
3. **Pack.** `manifest.json`, `game.json`, `baked/<stem>-<key12>.json` and every file under `graphs/ materials/ scripts/ sounds/ textures/` are zipped, deflated, with fixed times, so the same game gives the same bytes. Links and hidden files are skipped.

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

## Standalone packages

`solidcraft-cli game build <game> --target native|web --out <dir>` runs the engine command `game.export` ("Export Game", in the `game` family, so the editor, MCP and scripts reach the same code). `<game>` is a game folder or an already built `.scgame`. `--target bundle` (the default) is the old `game.build`: a bare `game.scgame` and `player.json`.

`<dir>` becomes the package folder. It runs as it is, so the same command deploys a web game to a static host. The zip holds the same files under one top folder of its name. The folder is written into and never emptied first.

| System | In `<dir>` | Launcher |
|---|---|---|
| linux | `solidcraft-player`, `game.scgame`, `player.json`, `icon.png`, `play.sh`, `<slug>.desktop`, `README.txt` | `play.sh` (or the player itself) |
| windows | `solidcraft-player.exe`, `game.scgame`, `player.json`, `icon.png`, `icon.ico`, `play.bat`, `README.txt` | `play.bat` (or the player itself) |
| macos | `<Name>.app/` (`Contents/MacOS/` holds the player, `game.scgame` and `player.json`; `Info.plist`; `Resources/icon.icns`), `icon.png`, `README.txt` | the app |
| web | the web player's files (`solidcraft_player.js`, `solidcraft_player_bg.wasm`, `index.html`, `env.js`), `game.scgame`, `player.json`, `icon.png`, `README.txt` | `index.html` over HTTP |

Then `<dir>/<slug>-<version>-<os>-<arch>.zip` (or `<slug>-<version>-web.zip`). `<slug>` is the game's name in lower case with `-` between words; the version is `game.json`'s.

- **The player.** `--player PATH` is the native player built for `--os`/`--arch`, or the web player folder that `scripts/build-player-web.sh` makes. Without it, the export looks at `SOLIDCRAFT_PLAYER_NATIVE`/`SOLIDCRAFT_PLAYER_WEB` and then next to the CLI, but only for this very system. `--build-player` builds one from the SolidCraft checkout around the current folder: `cargo build --release -p solidcraft-player [--target <triple>]` or `scripts/build-player-web.sh`. With no player, the export fails and says what to give. It does not write a half package.
- **The icon.** `--icon PNG`, else the game folder's `icon.png`, else one drawn from the game's name: a rounded tile in a colour hashed from the name, with a shaded isometric cube. It is original and made in code. Windows also gets `icon.ico` (the PNG in an ICO container) and macOS `icon.icns` (the PNG as `ic08`).
- **The launcher.** `play.sh` and `play.bat` change to their own folder and run `solidcraft-player game.scgame`, passing options through (`./play.sh --headless --frames 600`). The player started with no game also finds `game.scgame` (through `player.json`) beside itself, so double-clicking the player works too. The `.desktop` entry runs `play.sh` from its own folder.
- **One file (`--embed`).** `<dir>/<pkg>.run` on Linux, `<pkg>.exe` on Windows and `<pkg>-player` on macOS is the player executable followed by the `.scgame` bytes and a 16-byte trailer: the bundle's length (u64, little-endian) and `SCGAMEv1`. The player started without a game reads the last 16 bytes of its own file. When it finds the trailer, it reads just the bundle and plays it. A trailer that does not fit is an error, not a crash. ELF and PE loaders ignore data after the image, so the file runs anywhere. On macOS, appended data invalidates a code signature, so re-sign it (`codesign --force -s -`) or ship the `.app`. A player that already carries a game is refused as `--player`.
- **Web.** The player's `index.html` is kept, with its `<title>` set to the game's name. A folder without one gets a page of ours with the same import map (`env` → `./env.js`) and `<canvas id="player">`. Each of these is added only when missing. The player's `README.md` is left out. The folder needs HTTP (browsers do not run wasm modules from `file://`), and any static host works.

### Other systems

`scripts/package-game-cross.sh GAME OUT [linux-x86_64 linux-aarch64 windows-x86_64 windows-aarch64 macos-x86_64 macos-aarch64 web]` cross-builds the player per system and packs each into `OUT/<os>-<arch>/` (`EMBED=1` adds the one-file forms). What each needs on a Linux machine:

| Target | Needs |
|---|---|
| linux-x86_64 | nothing more on an x86_64 host |
| linux-aarch64 | `rustup target add aarch64-unknown-linux-gnu`, `apt install gcc-aarch64-linux-gnu` |
| windows-x86_64 | `rustup target add x86_64-pc-windows-gnu`, `apt install gcc-mingw-w64-x86-64` (wgpu uses DX12 and Vulkan there; GL is off on Windows, see the player's Cargo.toml) |
| windows-aarch64 | a Windows machine with MSVC: build the player there and pass `--player` |
| macos-x86_64 and aarch64 | a Mac (`rustup target add aarch64-apple-darwin x86_64-apple-darwin`), or osxcross with a macOS SDK you are licensed to use (`o64-clang`/`oa64-clang`). We cannot ship Apple's SDK. The `.app` is unsigned: users right-click and choose Open, or run `xattr -dr com.apple.quarantine`. Notarising needs an Apple developer account. |
| web | `rustup target add wasm32-unknown-unknown` and a matching `wasm-bindgen` CLI (`scripts/build-player-web.sh`) |

The packing itself runs on any system: `--os windows --arch x86_64 --player solidcraft-player.exe` packs a Windows game on Linux.

### Downloads

`/game/downloads/` on this VM's site lists the games in `games/` as Linux x86_64 packages (zip and one-file) and web zips. They are made from the build manager's published binaries (`/home/azureuser/sc-bin/`) by `scripts/package-game-downloads.sh`.

## API

Rust (`solidcraft-game-build`):

| Item | What |
|---|---|
| `bundle::{Bundle, BundleManifest, BakedEntry, PlayerManifest}` | The `.scgame` format. `Bundle::from_bytes` / `to_bytes`, `Bundle::baked_for(&CadModel)`, `PlayerManifest::from_json`. Needs no kernel: the player uses `default-features = false`. |
| `hull::{convex_hull, convex_pieces, Hull}` | Convex hulls and pieces, pure maths. |
| `bake_design_bytes(design, bytes, path, &BakeOptions) -> Baked` | Bakes one design file (feature `bake`, the default). |
| `bake_session(&mut Session, design, digest, &BakeOptions)` | Bakes an open session. |
| `build_game(folder, &BuildOptions) -> BuildReport`, `bundle_game`, `cad_models` | Builds a folder. |
| `package::{package_native, package_web, PackageOptions, PackageReport, Os, embed, embedded, icon}` | Standalone packages from built bytes. Needs no kernel: the player's tests use it with `default-features = false`. |
| `export_game(source, &ExportOptions) -> ExportReport` | A game folder or `.scgame` exported as a package (feature `bake`). |
| `COMMANDS` | `game.bake`, `game.build` and `game.export`. engine-app installs them as the `game` family. |

Engine commands (input and output schemas through `TypedContract` and `output_schema_for`):

- `game.bake {tolerance_mm?, part?, keep_joints?, hulls?: none|single|pieces, include_model?}` → `{design, parts: [{path, vertices, triangles, faces, mass_kg?, center_of_mass_m?, convex_pieces, material?}], joints, warnings, model?}`. It bakes the open design as it is now and only reads.
- `game.build {folder, out, target?: bundle|web|native, player?, default_tolerance_mm?, hulls?, rebake?}` → `BuildReport {name, target, bundle, bundle_bytes, models: [{design, part, file, cached, parts, joints, triangles, mass_kg}], assets, written, warnings}`. It works on desktop and in the CLI; the browser build refuses it.

- `game.export {source, out, target?: native|web, os?: linux|windows|macos, arch?, player?, build_player?, zip? (true), embed? (false), icon?, default_tolerance_mm?, hulls?, rebake?}` → `{target, name, version, os, arch, folder, files, launcher, zip?, zip_bytes?, single_file?, single_file_bytes?, player, player_built, bundle_bytes, models, warnings}`. It works on desktop and in the CLI; the browser build refuses it.

For the player ([player](player.md)): read `player.json` with `PlayerManifest::from_json`, fetch or read `bundle`, and call `Bundle::from_bytes`. For each object's `CadModel`, call `bundle.baked_for(model)`, which matches design, part, configuration, joints and tolerance. A zero tolerance means `manifest.default_tolerance_mm`.

## How to try it

```sh
export CARGO_TARGET_DIR=/home/azureuser/sc-targets/engine
cargo run -p solidcraft-cli -- game bake path/to/design.sc --keep-joints --out /tmp/design.baked.json
cargo run -p solidcraft-cli -- game build games/brickyard --target web --out /tmp/brickyard-web --player <web player folder>
# A Linux package (folder + zip + one file) with the published binaries:
/home/azureuser/sc-bin/solidcraft-cli-game game build games/player-demo --target native --embed \
  --player /home/azureuser/sc-bin/solidcraft-player --out /tmp/demo-pkg
/tmp/demo-pkg/play.sh --headless --frames 120        # or ./player-demo-*.run, or double-click
# Windows from Linux (needs mingw-w64; see "Other systems")
scripts/package-game-cross.sh games/player-demo /tmp/cross windows-x86_64
cargo run -p solidcraft-cli -- exec game.bake '{"tolerance_mm": 0.5}' --in path/to/design.sc
cargo test -p solidcraft-game-build
cargo test -p solidcraft-player --test headless package     # a package unzipped and run headless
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

- **2027-01-01, standalone packages** (`game/native-packaging`):
  - `game.export` and `game build --target native|web` write the package folder, its zip and, with `--embed`, the one-file form. They work for Linux, Windows and macOS layouts, from a game folder or from a built `.scgame`.
  - The player plays a game appended to its own executable.
  - The fallback web page uses the player's `<canvas id="player">` and import map, and `env.js` is written when the player folder has none. Before, the fallback page's canvas id did not match the player's.
  - `scripts/package-game-cross.sh` builds for the other systems.
  - Tests: the package layout per system, zip modes, icons, embed round trip and bad trailers, export from a folder and from a bundle, command parameter checks. In the player's `tests/headless.rs`, a package is zipped, unzipped elsewhere and run headless through the player, `play.sh` and the one-file form.

## Needs from others

- **player**: build the web player as `solidcraft_player.js` and `solidcraft_player_bg.wasm` (wasm-bindgen `--target web`, default export starts it) plus an optional `index.html`. Read `player.json`, then the bundle, through `solidcraft-game-build` with `default-features = false`. The native executable is `solidcraft-player[.exe]`, and it reads `player.json` next to itself.
- **physics**: `BakedPart.convex_hulls` are point clouds in the part frame, in metres; hull them again with rapier's `ConvexPolyline`/`convex_hull`. `mass` and `center_of_mass` are exact; the inertia tensor is not baked yet (see open questions).
- **materials / rendering**: `BakedMesh.uvs` is empty for now, so project UVs from the material (box, planar and so on) or ask for B-rep face-parameter UVs at bake time. `triangle_faces` and `face_names` carry the persistent face names for `MaterialRef.face_overrides`.
- **integration**: this branch adds a `game` command family. It touches `crates/engine/src/cmd/mod.rs` (`FAMILY_KEYS`), `crates/engine-app` (install, dependency) and `xtask/src/layers.rs` (intra-layer order `engine → engine-cam → game-build → engine-app`).

## Open questions

- Should the inertia tensor be baked (game-core `BakedPart` has no field for it yet)? `assembly.mass_properties` already gives it per rigid group, so an additive `inertia_kg_m2` would be easy.
- UVs: bake them from B-rep face parameters (exact, per face), or leave UVs to `game-material`'s projections?
- Level of detail: should one design be baked at several tolerances for LOD in one entry?
- `configuration` is applied with `config.activate` in the build's private session. `game.bake` on an open design bakes it as it is, so activate a configuration first.
