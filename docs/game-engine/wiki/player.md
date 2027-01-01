# Standalone player

Workstream 9 of [GameEngine.md](../../../GameEngine.md) · [wiki home](Home.md)

`apps/solidcraft-player` runs a built game natively (winit + wgpu) and on the web (wasm).

## Status

In review. Branch `game/player`. The native window, the web canvas (WebGL2 and WebGPU), the headless CI mode and the built-in demo all work and are tested. It still needs the game renderer, physics, Logic Graph and TypeScript providers to be plugged in at integration.

## Design

The player has no CAD kernel. It runs a **built** game: `game.json` (a `game_core::Game`) plus the CAD that [build](build.md) baked into `baked/*.json` (`game_core::BakedModel`).

```
apps/solidcraft-player/src/
  bundle.rs     load and check a game: folder, .scgame zip, web player.json
  player.rs     Player: World + systems + fixed-step clock, pause, single-step, time scale
  systems.rs    SystemProvider (the extension point) and the built-in Rust behaviours
  input.rs      key / mouse / gamepad names -> InputState bindings (shared by winit and the DOM)
  frame.rs      FrameScene: camera, draws, light, worked out without a GPU
  renderer.rs   Renderer trait + FlatRenderer (flat-shaded wgpu, WebGL2-safe)
  headless.rs   --headless runs and the command line
  native.rs     winit window + wgpu surface (not on wasm)
  web.rs        canvas + requestAnimationFrame + DOM input + fetch (wasm only)
  demo.rs       the built-in spinning-cube game, made in code
  logger.rs     stderr / browser console logger
```

**Loading.** A game is a folder, the same folder zipped as `.scgame` (it can sit under one top folder), or a `game.json` path. The player reads `game.json`, `baked/*.json`, and keeps `graphs/`, `materials/`, `scripts/`, `sounds/` and `textures/` as raw bytes in `Bundle::files` for the systems that need them. CAD sources under `models/` are ignored. Every file is treated as hostile input: `game.json` is capped at 64 MB, each file at 512 MB, a bundle at 2 GB and 20,000 files. A zip's declared sizes are not trusted, because reads stop at the limit. Every baked model goes through `BakedModel::validate`.

**Which baked model.** A `cad_model` component finds its model by `design` (the design path, for example `models/tank.sc`). If no model has that path, it uses the design's file stem (`tank`), which is also the baked file's stem. `part` picks one part and the parts under it: `Turret` takes `Turret` and `Turret/Barrel` but not `TurretBase`.

**Clock.** `Player::advance(real_seconds)` runs its own accumulator of the scene's `fixed_dt`, at most 8 steps per call, so a tab that stalls does not spiral. After each step it calls `InputState::begin_frame`, so exactly one step sees each press or release, even when a frame takes no step or several. It supports pause, single-step (`step_once`) and a time scale from 0 to 8. Events are drained once per frame into `event_counts` and `recent`, the last 64 events.

**Systems.** The player asks each `SystemProvider` for its systems and steps them in order. The default provider set is the built-in Rust behaviours. Behaviour components that no provider handles (Logic Graphs, TypeScript, unknown Rust entries) are listed in `Player::unhandled` and in the headless report. The game still runs.

**Built-in Rust behaviours.** A component like `{"type":"behaviour","source":"script","language":"rust","entry":"spin"}` uses one of these:

| entry | properties | does |
|---|---|---|
| `spin` | `axis` [0,0,1], `speed` rad/s 1, `boost_action`, `boost` 4 | turns about its own axis, faster while the action is held |
| `move` | `speed` m/s 2, `x_action` `move_x`, `y_action` `move_y`, `z_action`, `limit` m | moves by input actions, clamped around its start |
| `emit` | `action` `fire`, `prefab`, `offset` | spawns the prefab each time the action goes down |
| `lifetime` | `seconds` 1 | despawns the object |

Properties are checked. A bad property, an unknown entry or a failing step switches that one behaviour off, logs it and emits a `behaviour_error` message event. The game goes on.

**Input names** match `game_core::InputState`:

- Keys are named by their position on a US layout: `key:W`, `key:7`, `key:Space`, `key:Up`, `key:LeftShift`, `key:F1`, `key:Numpad5`. Both hosts start from the W3C `code` names (`KeyW`, `ArrowUp`). The web gets these from `KeyboardEvent.code`, and winit's `KeyCode` variants have the same names.
- Mouse buttons: `mouse:left`, `mouse:right`, `mouse:middle`, `mouse:back`, `mouse:forward`.
- Pointer: `InputState::pointer`, 0..1 from the top left.
- Gamepad, standard layout: `pad:south`, `pad:east`, `pad:west`, `pad:north`, `pad:left_shoulder`, `pad:right_shoulder`, `pad:left_trigger`, `pad:right_trigger`, `pad:select`, `pad:start`, `pad:left_stick`, `pad:right_stick`, `pad:dpad_up`, `pad:dpad_down`, `pad:dpad_left`, `pad:dpad_right` and `pad:mode`.
- Gamepad axes: `axis:pad_left_x`, `axis:pad_left_y`, `axis:pad_right_x` and `axis:pad_right_y` (+Y is up, deadzone 0.15), plus `axis:pad_left_trigger` and `axis:pad_right_trigger` (0..1).

When the window loses focus, all held bindings are released.

**Drawing.** `FrameScene::extract(scene, bundle)` works out the frame without a GPU:

- every active object's baked parts, with world transforms (parents applied in one memoised pass) and colours;
- the highest-priority camera, or, when the scene has none, a camera that frames everything;
- the first directional light, or a default light.

The conventions match [rendering](rendering.md): +Z up, a camera looks along its local -Z, matrices are column-major, and clip depth runs 0..1. Until [materials](materials.md) lands, a colour comes from the object's `material` component. An id of `#rrggbb` gives that colour exactly. Any other id gives a stable palette colour.

`FlatRenderer` draws instanced, flat-shaded triangles. It uses one directional light and sky/ground ambient, stores a depth buffer, renders both sides of each face and applies sRGB correctly. It uses ten vertex attributes and no storage buffers, so it runs on WebGL2.

**Native host.** winit 0.30 (vendored) with a wgpu surface on Vulkan, Metal, DX12 or GL. It redraws continuously with vsync. Escape quits, P pauses, `.` single-steps while paused, and F3 shows frame statistics in the title. Each of these only applies if the game does not bind that key itself.

**Web host.** The page has a `<canvas id="player">`. wgpu detects WebGPU and falls back to WebGL2. The player runs a `requestAnimationFrame` loop and listens for keyboard events on the window and pointer events on the canvas (with pointer capture). It polls `navigator.getGamepads()` each frame and follows the canvas size in device pixels. It stops the browser from handling keys the game binds, so arrows and Space do not scroll the page. It chooses a game in this order:

1. `?game=URL` (a `.scgame`, or a `player.json`);
2. otherwise `player.json` next to the page;
3. otherwise, if there is no such file, the demo.

`?demo` forces the demo. The canvas has `data-frames`, `data-steps`, `data-draws`, `data-objects` and `data-backend` attributes, so tests can check it is running without reading pixels.

### Where the other crates plug in (integration)

- **[game-render](rendering.md)** implements `player::renderer::Renderer` for `GameRenderer` with a small adapter, about 40 lines in the player:
  1. Build `SceneAssets` from `bundle.models()` with `add_model(key, model)`.
  2. Each frame, call `build_render_scene(&player.world.scene, &assets)` and then `GameRenderer::render` into `RenderTarget::view`.
  3. In `native.rs` and `web.rs`, replace `FlatRenderer::new` with it, and keep `FlatRenderer` as the fallback when `GameRenderer::new` fails.
- **[physics](physics.md)**, **[logic-graphs](logic-graphs.md)** and **[scripting](scripting.md)** each add a `SystemProvider`:
  - `systems(bundle)` returns its `Box<dyn System>`s, reading graphs and scripts from `bundle.files`.
  - `handles(source)` claims its `BehaviourSource` kinds, so they leave the unhandled list.
  - Add the providers to `player::default_providers()`. The order is the step order: input-driven behaviours, then physics.
- **[build](build.md)** writes the folder or `.scgame` described above. `solidcraft-player --headless --frames N GAME` is its smoke test. The web output is this crate's trunk `dist/` plus a `player.json` (or `game.scgame` with `{"bundle": "game.scgame"}`).
- **[audio](audio.md)** is linked in: `Player::audio` is the game's `AudioDirector`, and hosts call `player.audio_commands(elapsed)` once a frame. The native window sends the commands to the software mixer, which plays through cpal when built with `--features native-audio`. The web page sends them to WebAudio. A headless run mixes them offline: the report gains an `audio` block, and `--audio-wav FILE` saves what was played.
- **[session](session.md)** and **[editor-integration](editor-integration.md)**: the editor's Game View can reuse `Player`, `FrameScene` and `Renderer` unchanged. Only the host loop differs.

## API

```rust
// Loading
Bundle::load_path(&Path) -> Result<Bundle, PlayerError>        // folder, .scgame, game.json (native)
Bundle::from_zip(&[u8], source) / from_files(Vec<(path, bytes)>, source) / from_texts(game_json, &[(file, text)], source)
Bundle::new(Game, Vec<BakedModel>, source)                      // in-memory (demo, editor)
bundle.model_for(design) / model_key(design) / parts_for(&CadModel) -> (index, &BakedPart)
WebManifest { bundle, game, baked, scene }                      // player.json

// Running
Player::new(bundle, scene: Option<&str>, &[Box<dyn SystemProvider>])
player.advance(real_seconds) -> steps | step_once() | paused | set_time_scale(x) | alpha()
player.world (game_core::World: input, scene, time) | frame_scene() -> FrameScene
player.unhandled | event_counts | recent | system_names()
player::default_providers()

// Extending
trait SystemProvider { fn name(&self) -> &str; fn systems(&self, &Bundle) -> Result<Vec<Box<dyn System>>, PlayerError>; fn handles(&self, &BehaviourSource) -> bool }
trait RustBehaviour { fn step(&mut self, &mut World, me: ObjectId, dt) -> Result<(), GameError> }
RustBehaviourRegistry::default().register("my_entry", factory)  // fn(&Map<String, Value>) -> Result<Box<dyn RustBehaviour>, GameError>

// Drawing
trait Renderer { fn name(&self) -> &str; fn render(&mut self, &RenderTarget, &Player) -> Result<RenderStats, PlayerError> }
FlatRenderer::new(&Device, TextureFormat) | renderer::pick_format(&[TextureFormat])

// Headless
headless::run(bundle, scene, frames, &[Hold]) -> Report   // JSON-serialisable
```

## How to try it

All commands run from the repository root of a checkout of `game/player` (or `feat/game-engine` after integration).

```sh
# Native window (the demo; Space spins faster and throws a spark, WASD/arrows move it)
cargo run -p solidcraft-player
cargo run -p solidcraft-player -- path/to/my-game            # or my-game.scgame, or my-game/game.json

# No window: step and print a JSON report (CI)
cargo run -p solidcraft-player -- --headless --frames 120 --hold key:Space@0..3
cargo run -p solidcraft-player -- my-game.scgame --headless --frames 600 --scene level1

# The demo as a game folder (game.json, baked/cube.json, player.json): a sample of the layout
cargo run -p solidcraft-player -- --export-demo /tmp/demo-game

# Web: build, then serve the folder
(cd apps/solidcraft-player && trunk build --release --dist /home/azureuser/sc-dist/player-demo)
cd /home/azureuser/sc-dist/player-demo && python3 -m http.server 3190
# http://127.0.0.1:3190/                       the demo (no player.json here)
# http://127.0.0.1:3190/?game=sample.scgame    a bundle
# http://127.0.0.1:3190/?game=sample/player.json   an unpacked game
```

On this VM, `/home/azureuser/sc-dist/player-demo` holds a build with `sample/` (the exported demo, renamed "Spinning cube from files") and `sample.scgame`.

## Progress log

### 2027-01-01

- Landed in `5a205f56932`: the player crate (bundle, player, systems, input, frame, renderer, headless, native and web hosts, demo, logger). `8389f83861f` added `--export-demo`.
- Checked:
  - `cargo fmt`, `cargo clippy -p solidcraft-player --all-targets -- -D warnings` and `cargo clippy -p solidcraft-player --target wasm32-unknown-unknown -- -D warnings` are clean.
  - `cargo test -p solidcraft-player` passes: 29 unit tests and 4 command-line tests.
  - `cargo xtask layers` and `cargo xtask licences --check` pass.
  - `cargo build -p solidcraft-player` builds.
  - `trunk build --release` builds the web player (4.2 MB wasm).
- Seen working:
  - In Chromium (shared Playwright) on the WebGL2 backend, the demo draws three parts. The canvas counters advance. A dispatched `KeyD` moves the cube and `Space` spawns a spark that despawns after 0.5 s.
  - `?game=sample/player.json` and `?game=sample.scgame` load the exported folder and zip. `?game=missing.json` shows an error message rather than crashing.
  - The native window runs under Xvfb (software GL) and draws the same scene, checked from a screenshot.
- Next: plug in game-render's `GameRenderer` behind `Renderer`, and add the physics, Logic Graph and TypeScript providers at integration.

## Needs from others

- **[build](build.md)**: write `baked/<stem>.json` with `BakedModel::design` set to the design path used in `cad_model.design`, so models are found by path and not only by stem. For the web, write `player.json` (`{"bundle": "game.scgame"}` is simplest) next to the trunk output.
- **[rendering](rendering.md)**: at integration, the player needs `GameRenderer::new` to be usable with the surface format the player picks (sRGB if the surface offers one), and a way to tell whether it failed so the player can fall back to `FlatRenderer`.
- **[physics](physics.md), [logic-graphs](logic-graphs.md), [scripting](scripting.md)**: a `SystemProvider`, or just the `System` constructor from which the integrator writes one, that builds from `&Bundle`. These crates should read their files from `Bundle::files` (`graphs/...`, `scripts/...`) and not from disk, so the web build works.
- **[core](core.md)**: nothing is blocking. `MAX_STEPS_PER_ADVANCE` is not re-exported from `game_core`, so the player keeps its own copy (8). Re-exporting it would let the two stay in step.

## Open questions

- Native gamepads: winit has no gamepad input. The player does not pull in `gilrs`, because it needs `libudev` on Linux. The web host supports gamepads. Should native gamepads be added behind a feature?
- Status text on the web page ("Loading…", error messages) and the native title statistics are English only. The player does not link `ui-text`. Should player strings go through `assets/locales/pending/` once the player has menus?
- The `player.json` manifest lists baked files, but not kept files such as `scripts/` and `graphs/`. For an unpacked web game, should it list them too, or should unpacked games be development-only, with `.scgame` the only shipping form?
- Interpolation: `Player::alpha()` is exposed, but the flat renderer draws the last step without interpolating. Should game-render interpolate?
