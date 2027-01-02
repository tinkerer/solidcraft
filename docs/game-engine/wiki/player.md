# Standalone player

Workstream 9 of [GameEngine.md](../../../GameEngine.md) · [wiki home](Home.md)

`apps/solidcraft-player` runs a built game natively (winit + wgpu) and on the web (wasm).

## Status

Runs real games. Branch `game/runtime` (from `feat/game-engine`). The player now steps TypeScript behaviours (`game-script`) and Logic Graphs (`game-logic`) beside its own Rust behaviours. It draws through the PBR game renderer (`game-render`), falling back to the flat renderer, with the game's `materials/*.json` (`game-material`) including procedural and PNG textures. It shows a HUD and has pause, single-step and time-scale keys. Physics is the one provider still to plug in (see "Where the other crates plug in").

**Prebuilt on this VM** (other agents: use these rather than building the player yourselves):

| What | Path |
|---|---|
| Native player | `/home/azureuser/sc-bin/solidcraft-player` (`--headless --frames N`, `--renderer pbr\|flat`) |
| Web player for `game build --target web` | `/home/azureuser/sc-bin/player-web/` (`solidcraft_player.js`, `solidcraft_player_bg.wasm`, `index.html`, `README.md`) |
| Runtime demo | `games/player-demo/`, live at `/game/play/demo/` on the deploy |

```sh
SOLIDCRAFT_PLAYER_WEB=/home/azureuser/sc-bin/player-web \
  /home/azureuser/sc-bin/solidcraft-cli-game game build games/<name> --target web --out /tmp/<name>-web
/home/azureuser/sc-bin/solidcraft-player /tmp/<name>-web/game.scgame --headless --frames 600
```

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
  providers.rs  TypeScript (game-script) and Logic Graph (game-logic) SystemProviders
  hud.rs        text over the view: `hud` messages, graph prints, behaviour errors
  gpu.rs        PbrRenderer: game-render's GameRenderer behind the Renderer trait
  materials.rs  game-material files, the starter library and colours -> RenderMaterial
```

**Loading.** A game is a folder, the same folder zipped as `.scgame` (it can sit under one top folder), or a `game.json` path. The player reads `game.json`, `baked/*.json`, and keeps `graphs/`, `materials/`, `scripts/`, `sounds/` and `textures/` as raw bytes in `Bundle::files` for the systems that need them. CAD sources under `models/` are ignored. Every file is treated as hostile input: `game.json` is capped at 64 MB, each file at 512 MB, a bundle at 2 GB and 20,000 files. A zip's declared sizes are not trusted, because reads stop at the limit. Every baked model goes through `BakedModel::validate`.

**Which baked model.** A `cad_model` component finds its model by `design` (the design path, for example `models/tank.sc`). If no model has that path, it uses the design's file stem (`tank`), which is also the baked file's stem. `part` picks one part and the parts under it: `Turret` takes `Turret` and `Turret/Barrel` but not `TurretBase`.

**Clock.** `Player::advance(real_seconds)` runs its own accumulator of the scene's `fixed_dt`, at most 8 steps per call, so a tab that stalls does not spiral. After each step it calls `InputState::begin_frame`, so exactly one step sees each press or release, even when a frame takes no step or several. It supports pause, single-step (`step_once`) and a time scale from 0 to 8. Events are drained once per frame into `event_counts` and `recent`, the last 64 events.

**Systems.** The player asks each `SystemProvider` for its systems and steps them in order. The default providers, in step order, are:

1. the built-in Rust behaviours;
2. TypeScript (`ScriptProvider`): every `scripts/*.ts` of the bundle on one `game_script::ScriptSystem`, made only if some object uses TypeScript. It runs with `typescript_only()`, so Rust behaviour components stay with the player's registry;
3. (physics goes here when `game-physics` lands, so graphs see the step's collisions);
4. Logic Graphs (`LogicProvider`): every `graphs/*.json` compiled once into one `game_logic::LogicSystem`. A graph that does not compile is logged and left out.

Both use the seed `0x5eed1061c`, so a replay with the same input plays the same game. Behaviour components that no provider handles (unknown Rust entries) are listed in `Player::unhandled` and in the headless report. A graph or module the bundle lacks is a runtime error (`logic.error`, `script.error`) shown in the HUD log. The game still runs.

**Events.** Systems read the world's event list through their own cursors, and a message sent after a system ran reaches it in the next step. So the player does not empty the list every frame: it reads new events with its own cursor and empties the list only when it passes 8,192 events. (Emptying it every frame lost messages sent in a frame's last step, for example from a graph to a TypeScript behaviour.)

**HUD.** A game shows text by sending messages (TypeScript `world.send`, a graph's Send Message node, or a Rust behaviour):

| message | data | shows |
|---|---|---|
| `hud` | `"text"` | the text in the main slot |
| `hud` | `{"slot": "score", "text": "Score 120"}` | the text in that slot; slots are drawn in name order |
| `hud` | `{"slot": "score"}` | clears that slot |
| `hud.clear` | anything | clears every slot |
| `logic.print` | a value | a line in the log (the last 6) |

Behaviour errors (`logic.error`, `script.error`, `behaviour_error`) go to the log, marked ⚠. The web page draws the HUD in an overlay (`#hud`, made if the page has none) and puts it in the canvas's `data-hud`. The native window puts the first line and the clock state in its title and prints every change to stdout. The headless report has `hud` (the slots) and `errors`. Text is stripped of control characters and cut at 400 characters.

**Player keys** (only when the game does not bind the key): P pauses, `.` takes one step while paused, `[` and `]` halve and double the time scale (1/64 to 8), `\` sets it back to 1. The native window also has Escape (quit) and F3 (statistics in the title).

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

**Renderers.** Hosts draw with `PbrRenderer` (`gpu.rs`), which wraps `game_render::GameRenderer`:

- Each design the game's objects and prefabs name gets the bundle's baked model in a `SceneAssets`, once.
- Materials come from, in order: `materials/<id>.json` (a `game_material::GameMaterial`: PBR constants, alpha, double-sided, and textures, which are procedural patterns generated at load or PNG files of the bundle decoded with the `png` crate, at most 4096 a side); the starter library (`steel`, `concrete`, `camo`, …); a `#rrggbb` id (that sRGB colour); any other id (the same palette colour the flat renderer uses). A part with no material component uses the material named like its CAD material. Shader-graph and WGSL materials are drawn as their PBR surface, with their first colour texture as the colour map when the surface has none (the renderer's custom-shader contract is a different function; reported once).
- **UVs.** The build step bakes meshes without UVs. When a part has none, the player fills them with the UV mapping (`uv`) of the material it is drawn with: the first object's material component for that design, else the part's CAD material. So box, planar and other projections put textures on CAD parts.
- Each frame, `build_render_scene` turns the live scene into a `RenderScene`. A scene with no camera gets the player's framing camera, and one with no light gets a 10,000 lux sun (white at game-render's daylight exposure).
- `Fallback` draws with the PBR renderer until it fails once, then with `FlatRenderer` for good. `--renderer flat` (native) or `?renderer=flat` (web) picks the flat renderer from the start. The canvas's `data-renderer` says which one is drawing.

`FlatRenderer` draws instanced, flat-shaded triangles. It uses one directional light and sky/ground ambient, stores a depth buffer, renders both sides of each face and applies sRGB correctly. It uses ten vertex attributes and no storage buffers, so it runs on WebGL2.

**Native host.** winit 0.30 (vendored) with a wgpu surface on Vulkan, Metal, DX12 or GL. It redraws continuously with vsync. Escape quits, P pauses, `.` single-steps while paused, and F3 shows frame statistics in the title. Each of these only applies if the game does not bind that key itself.

**Web host.** The page has a `<canvas id="player">`. wgpu detects WebGPU and falls back to WebGL2. The player runs a `requestAnimationFrame` loop and listens for keyboard events on the window and pointer events on the canvas (with pointer capture). It polls `navigator.getGamepads()` each frame and follows the canvas size in device pixels. It stops the browser from handling keys the game binds, so arrows and Space do not scroll the page. The page's canvas is `#player`, or `#solidcraft-player` (the page `game build` writes), or one the player adds. It chooses a game in this order:

1. `?game=URL` (a `.scgame`, or a `player.json`);
2. otherwise `player.json` next to the page;
3. otherwise, if there is no such file, the demo.

`?demo` forces the demo. An unpacked game's `player.json` can list its other files (`"files": ["scripts/mover.ts", "graphs/turn.json"]`) beside `game` and `baked`. The canvas has `data-frames`, `data-steps`, `data-draws`, `data-objects`, `data-backend`, `data-renderer`, `data-paused`, `data-time-scale` and `data-hud` attributes, so tests can check it is running without reading pixels.

**Native player with a game beside it.** Given no game, the native player looks for `player.json` (its `bundle`) or `game.scgame` next to its executable, which is where `game build --target native` puts them, before falling back to the demo.

### Where the other crates plug in (integration)

- **[game-render](rendering.md)**, **[logic-graphs](logic-graphs.md)** and **[scripting](scripting.md)**: plugged in on `game/runtime` (`gpu.rs`, `providers.rs`). game-script gained `ScriptSystem::typescript_only()` for this.
- **[physics](physics.md)**: add a `SystemProvider` whose `systems(bundle)` returns the physics `System` (colliders and masses from the baked parts: `BakedPart::convex_hulls`, `mass`, `center_of_mass`). Put it in `player::default_providers()` between `ScriptProvider` and `LogicProvider`, and claim nothing in `handles` (physics is not a behaviour source). Impulses arrive as `physics.impulse` messages from TypeScript and graphs.
- **[build](build.md)** writes the folder or `.scgame` described above. `solidcraft-player --headless --frames N GAME` is its smoke test. The web output is this crate's trunk `dist/` plus a `player.json` (or `game.scgame` with `{"bundle": "game.scgame"}`).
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

## Playing: modes, cameras, the timeline and controls

Branch `game/player-experience`. Both hosts (web and native) drive one `host::Host`, which owns the `Player`, the camera (`camera::ViewDirector`), the transport (`transport::Transport`), picking (`pick`) and the overlay model (`ui::UiModel`). The web page draws the overlay as HTML over the canvas (`ui_html.rs`, styles injected by the wasm); the native window prints the info panel and shows the status in its title. Every string the overlay shows is in `ui::text` (the player has no i18n yet).

### Play modes: one build, every way to play

A game lists its modes in `game.json`; each mode plays one scene. Without `modes`, every scene is a mode.

```json
"modes": [
  {"scene": "showroom", "title": "Showroom", "description": "Use the tank"},
  {"scene": "drill", "title": "Turret drill"}
]
```

- The mode menu (top bar) and the keys **1**–**9** switch modes. Switching starts the mode's scene in a new `World` with fresh systems; the bundle (baked models, materials, textures, scripts) stays loaded, so nothing is fetched again and the page does not reload.
- `?mode=<scene>` (or the mode's title, or its 1-based number) picks the first mode; switching rewrites `?mode=` with `history.replaceState`. Unknown or over-long values are ignored (the game's start scene plays).
- `game build` writes the modes into `player.json` (`"modes": [{"scene", "title"}]`), so a page can list them before the game loads.
- Each mode remembers its free camera; coming back to a mode shows the view you left.

### Cameras

A scene's `settings.view` says what the player may do with the camera:

```json
"view": {
  "free_camera": true,
  "start_view": "front",
  "bookmarks": [
    {"name": "front", "title": "Front", "eye": [13, 0, 2.4], "target": [0, 0, 1.2]},
    {"name": "turret", "title": "Turret close-up", "eye": [2.6, -3.6, 3.4], "target": [0.4, 0, 1.8], "fov_deg": 40}
  ]
}
```

- **Free camera** (unless `free_camera` is false): left drag orbits, right or middle drag (or Shift+drag) pans, the wheel zooms, two-finger pinch zooms and pans on touch. **W A S D Q E** fly; the wheel while flying changes the fly speed. Presets: front, side, top, iso (buttons, or Numpad 1 3 7 5). **F** or a double-click focuses on the object under the pointer (or the selected one), **H** frames everything, **G** follows the selected object.
- **Game cameras**: **C** cycles through the scene's camera objects (highest `priority` first) and back to the free camera; the camera menu lists them. A camera that rides on a moving object (a gunner's sight) moves with it.
- **Bookmarks** are buttons; `?view=<bookmark or preset>` starts there. Every change of view is a short smooth blend (0.45 s), never a cut.
- With `free_camera: false` the player keeps to the game's cameras and bookmarks.

### The timeline (transport)

Every scene gets play/pause (**Space** or **P**), step forward (**.**) and back (**,**), speed 0.1×–8× (**[** **]**, **\\** resets to 1×) and a clock. A scene with a `timeline` also gets a scrub bar with markers, loop (**L**), **Home**/**End** and **PageUp**/**PageDown** (previous/next marker):

```json
"timeline": {
  "duration": 12, "looping": true, "seek": "pure",
  "markers": [{"time": 4.5, "name": "fire1", "label": "Fire 1", "caption": "Fire!", "until": 0}]
}
```

- `seek: "pure"`: the scene's behaviours compute their pose from `time.now` alone, so a seek sets the clock and runs one step: scrubbing is exact in both directions.
- `seek: "replay"` (the default): a seek back starts the scene again and steps forward to the time, 900 steps per frame, with a progress bar; a seek forward steps on. Always right, slower for long jumps.
- When play passes a marker the player sends the message `timeline.marker` (`{"name", "label", "time"}`); a marker's `caption` shows in the caption line above the bar until `until` or the next captioned marker. A game adds a marker at the current time by sending `timeline.mark` with a label (the showroom tank marks each shot).
- `?t=<seconds>` starts at a time, `?paused` starts paused.

### Using objects

Click or tap an object to select it (a ray against the baked meshes, nearest hit); hovering highlights it and names it. The selection is the nearest ancestor with a `usable` component, else the object's root. **Escape** clears it, **U** too. The info panel shows the object's title, description, labels, fields and controls:

```json
{"type": "custom", "kind": "usable", "data": {
  "title": "Iron Tread light tank",
  "labels": ["CAD assembly"],
  "fields": [{"label": "Design", "value": "models/light-tank.sc"}],
  "hotspot": [0.2, 0, 2.7],
  "controls": [
    {"id": "fire", "label": "Fire", "kind": "button", "key": "key:Enter", "tone": "danger", "hotspot": true},
    {"id": "turret", "label": "Turret traverse", "kind": "jog", "min": -3.14, "max": 3.14, "speed": 0.9,
     "key": "key:Left", "key_back": "key:Right", "drive": {"object": "Turret pivot", "motion": "rotate", "axis": [0, 0, 1]}},
    {"id": "engine", "label": "Engine", "kind": "toggle"},
    {"id": "direction", "label": "Direction", "kind": "choice", "options": ["Forward", "Reverse"]},
    {"id": "speed", "label": "Speed", "kind": "slider", "min": 0, "max": 4, "step": 0.5, "value": 2, "unit": "m/s"}
  ]}}
```

| Field | Meaning |
|---|---|
| `kind` | `button` (value 1 per press), `toggle` (0/1), `slider` (`min`..`max` in `step`s), `jog` (held ◀ ▶, moves at `speed`/s within `min`..`max`), `choice` (index into `options`) |
| `key`, `key_back` | Keys that use it (press, flip, jog forward/back, next/previous choice); only when the game's input map does not bind the key |
| `tone` | `normal`, `primary`, `danger` |
| `hotspot` | Also shown as a button on the object in the view (at the component's `hotspot`, object-local metres) |
| `drive` | The control moves an object directly from where it started: `object` is a child path (`Turret pivot/Gun pivot`) or a name, `motion` `rotate` (radians) or `slide` (metres) about/along `axis`. The game allows it by declaring it |
| `pickable` (component) | `false`: clicks go through it |

Using a control clamps the value, stores it in the component's `values` and sends the message `use` from the object (data `{"object", "control", "value", "kind"}`). Behaviours get it:

- TypeScript: `export function onUse(self, control, value, data)`; `self.control(name)` reads a control's value, `self.setControl(name, value)` sets it (and the panel follows). In `game.d.ts`.
- Logic Graphs: the **When used** event node (`event.use`, optional `control` filter; outputs `used`, `value`) and the **Control value** node (`object.control`).
- Rust: `Behaviour::on_use(ctx, control, value)`, `BehaviourCtx::control` / `set_control`.
- Anywhere: `game_core::usable::{use_control, control_value, set_control_value}`.

### URL parameters and page attributes (web)

| Parameter | Effect |
|---|---|
| `?game=` | the bundle or `player.json` (unchanged) |
| `?mode=` | the starting mode: scene name, title or number |
| `?view=` | a bookmark name or `front` / `side` / `top` / `iso` |
| `?t=` | start at this many seconds |
| `?paused` | start paused |
| `?ui=0` | no overlay (the canvas and HUD only) |

The canvas carries `data-mode`, `data-time`, `data-camera` (`free` or the camera's id) and `data-selected` beside the existing `data-frame`, `data-paused`, … for tests and embedding pages.

### The showcase

`games/player-showcase/` (written by `games/tools/player_showcase.py`) is the demo: the Iron Tread light tank in two modes. **Showroom**: click the tank; jog the turret (◀ ▶ or the arrow keys) and the gun (↑ ↓), **Fire** (Enter) spawns a shell and marks the timeline, start the engine (I), pick a direction (R) and a speed and the tank drives with rolling wheels; E-stop (X). Cameras: Overview and the gunner's sight (C), bookmarks Front, Side, Turret close-up, Overhead. **Turret drill**: a 12 s looping pure timeline (traverse, fire, elevate, fire, rest) with markers and captions, to scrub.

```sh
S=/home/azureuser/sc-bin
$S/solidcraft-cli-game game build games/player-showcase --target web --player <web player folder> --out /tmp/showcase-web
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

Build the web player folder `game build` uses (wasm-bindgen output named `solidcraft_player.*`, `index.html` with the `env` import map, `env.js`, `README.md`):

```sh
scripts/build-player-web.sh /home/azureuser/sc-bin/player-web
```

On this VM, `/home/azureuser/sc-dist/player-demo` holds a build with `sample/` (the exported demo, renamed "Spinning cube from files") and `sample.scgame`.

## The runtime demo

`games/player-demo/` is a real game folder, built by `solidcraft-cli game build` like any other: the Iron Tread light tank (a SolidCraft design, 50,786 triangles baked) sits on a turntable that the Logic Graph `graphs/turntable.json` turns (Space spins it faster through the `boost` action). The TypeScript behaviour `scripts/mover.ts` moves a boulder with WASD, the arrow keys or the left stick, kept inside a ring, and writes the HUD. The floor is the Brickyard arena scaled up, in the starter `concrete` material. The tank wears `materials/camo.json` with box-projected UVs. `games/tools/player_demo.py` writes its `game.json`.

```sh
S=/home/azureuser/sc-bin
$S/solidcraft-cli-game game build games/player-demo --target web --player $S/player-web --out /tmp/player-demo-web
$S/solidcraft-player /tmp/player-demo-web/game.scgame --headless --frames 120 --hold key:D@0..60 --hold key:Space@10..40
$S/solidcraft-player /tmp/player-demo-web/game.scgame            # a window
```

## Progress log

### 2027-01-01 (player experience, branch `game/player-experience`)

- One build holds every play mode: `Game::modes` (game-core `play.rs`), the mode menu and keys 1–9, switching without a reload or a fetch (new `World`, same bundle), `?mode=` kept in the address, `player.json` lists the modes (game-build `ManifestMode`).
- Cameras: the free camera (orbit, pan, zoom, pinch, WASD/QE fly, presets, focus, follow), the scene's cameras cycled with C, bookmarks from `SceneView::bookmarks`, smooth blends, a remembered free view per mode, `free_camera: false` to lock it.
- The transport: play/pause, step both ways, speed 0.1×–8×, loop, a scrub bar with markers and captions; pure seeks for time-driven scenes, replay seeks with a progress bar otherwise; `timeline.marker` / `timeline.mark` messages.
- Using objects: picking against the baked meshes, hover and selection tints, the info panel, controls (button, toggle, slider, jog, choice) with keys, hotspots and direct drives; the `use` message reaches TypeScript (`onUse`, `self.control`, `self.setControl`), Logic Graphs (`event.use`, `object.control`) and Rust (`on_use`).
- The web overlay: a top bar (modes, cameras, bookmarks), the info panel, the transport, hotspots; collapsible, fades when idle, fits phones.
- The showcase `games/player-showcase` (see above).

### 2027-01-01 (runtime, branch `game/runtime`)

- The player runs real games: the TypeScript and Logic Graph providers, the PBR renderer with the flat fallback, materials from game-material (procedural and PNG textures, UV mappings applied at load), the HUD, host keys (pause, step, time scale), `--renderer`, the game beside a native player, `files` in an unpacked `player.json`, and a canvas of the build step's page. game-script: `ScriptSystem::typescript_only()`.
- Fixed: the player emptied the world's event list every frame, which lost messages sent after a system ran in a frame's last step. It now reads with its own cursor and empties the list only past 8,192 events.
- Fixed for the web: the wasm imports `env.__rquickjs_host_now_us` (QuickJS's clock), which the page must supply; `index.html` maps `env` to `env.js`. A page without it fails with "Failed to resolve module specifier env".
- Checked: `cargo clippy -p solidcraft-player -p solidcraft-game-script --all-targets -- -D warnings` clean; `cargo test -p solidcraft-player -p solidcraft-game-script`: 36 + 4 player tests and 21 game-script tests pass (new: TypeScript and graphs in the player, the HUD, frame-edge messages, host keys, materials from files, the starter library and colours, hostile PNGs, renderer choice).
- Seen working: `games/player-demo` built with `game build --target web` and deployed at `/game/play/demo/`. In headless Chromium (WebGL2 through SwiftShader), the PBR renderer draws the camo tank with box-projected UVs on the concrete floor, with shadows. The turntable turns between screenshots, held `KeyD`/`KeyW`/`Space` move the boulder and count a boost in the HUD, `P` pauses (`data-paused`), `]` doubles the time scale. Headless native run: after 120 steps with Space held for 30, the turntable has turned 3.2 rad (0.6 rad/s × 2 s + 4 rad/s × 0.5 s), as the graph says.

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
