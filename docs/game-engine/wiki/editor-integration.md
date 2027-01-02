# Editor in the app

Workstream 13 of [GameEngine.md](../../../GameEngine.md) · [wiki home](Home.md)

The Game workspace in `ui-egui`, the three windows on desktop and in the browser, commands and schemas.

## Status

On branch `game/editor-app` (pushed to the fork; not merged into `feat/game-engine` yet). The Game
workspace runs in the desktop app with its three views: the Scene Editor, the GameObject Editor
and the Game View. Each view can open in a window of its own, and all windows share one session.
29 `game.*` commands have input and output schemas.

Verified (2027-01-01):

- `cargo test -p solidcraft-engine cmd::game` and `hostile_params_never_panic`: 15 passed.
- `cargo test -p solidcraft-game-session` (26) and `-p solidcraft-game-editor` (24): passed.
- `cargo test -p solidcraft-ui-egui game_workspace` (with the label and help checks): 19 of 21
  passed on the last run. Two still fail: `each_view_draws_and_a_selection_in_one_shows_in_another`
  (no inspector name field is drawn after switching to the GameObject Editor) and
  `a_saved_script_reaches_the_next_run` (a click on Save does not write the file). Both now print
  what they saw, for the next pass.
- `cargo clippy -D warnings` on engine, ui-egui, game-editor, game-session and game-render: clean.
- `cargo xtask layers`: no violations.

Not verified yet: the browser build (`?window=…&session=…` over BroadcastChannel) has not been
built or deployed to `/game/editor/`, so there are no browser screenshots yet.

## Design

- **One session, many windows.** The engine keeps the game (`Session::game`, `cmd/game.rs`), as
  this window's `game_session::Peer` on a `QueueTransport`. That transport only queues frames, so
  the engine session stays `Send` and `Sync`. Once a frame, the UI carries the queued frames to and
  from the real channel with `Session::game_pump`.
  - **Desktop:** every window is an egui viewport of the same app and reads the same engine session,
    so there is nothing to carry.
  - **Browser:** each window is a page at `?window=<scene|object|game>&session=<id>`. It runs
    `game.join` on its first frame, and its frames travel over a `BroadcastChannel` named after the
    session. The host answers, numbers each change and sends snapshots (see
    [session](session.md)).
- **Everything is a command.** The panels from `solidcraft-game-editor` return `EditorIntent`s, and
  `game_workspace::apply_intents` turns each one into a `game.*` command. A script, the control
  channel and MCP therefore edit a game exactly as the panels do. No command opens a window or a
  dialog. `game.window.open` only queues a request, which the UI takes with
  `GameWork::take_window_requests`.
- **Nothing in the design changes.** The game is not part of the design's history or its file. It
  lives in its own folder:
  - `game.json`;
  - text files under `scripts/`, `graphs/`, `materials/` and `shaders/`, held in
    `GameWork::files`;
  - baked models under `baked/`, held in `GameWork::baked`.

  `game.save` writes the folder.
- **Drawing.** `solidcraft-game-render` draws each view into its own texture on the window's GPU
  (the `RenderState` from `adopt_wgpu`). The texture is registered with egui and shown as an image.
  This works on native and on WebGL2/WebGPU, with no paint callback. The scene camera
  (`game_session::SceneCamera`) is the Scene Editor's own camera. The design's camera path
  (`navigation::handle`) is untouched.
  - An object whose design has not been baked yet is drawn as its collider's shape (box, sphere or
    capsule), so a new scene shows where things are.
  - The selection is tinted in the theme's accent.
- **Game View.** On each Play press (`play.generation`), a fresh `game_core::World` starts from the
  edited scene.
  - It runs with `game_script::ScriptSystem` (the TypeScript modules in `scripts/`) and
    `game_logic::LogicSystem` (the graphs in `graphs/`).
  - While playing, the game runs in real time times the time scale. While paused, it runs the steps
    asked for (`steps_requested`), so every window's Game View agrees.
  - Keys over the view reach the game as `key:<Name>`.
  - The edited scene never changes while playing.

### The three views

- **Scene Editor**
  - Hierarchy on the left, inspector on the right (with the scene camera settings, camera
    bookmarks and Pilot under it), and the scene's view in the middle.
  - The view navigates like a game engine's scene view, through the app's camera path (see
    [Scene cameras](#scene-cameras)).
  - A click picks the nearest object marker; Shift adds it to the selection.
  - The selected object has a move gizmo with an X, Y and Z axis. The drag shows live, and one
    `SetTransform` (one undo step) is sent on release.
  - A corner inset shows what the selected camera sees, or else the game's main camera.
- **GameObject Editor**
  - On the left: the prefabs (open one with `game.prefab.open`, or edit the scene's objects) and
    their hierarchy.
  - On the right, three pages:
    - **Components:** a turntable view of what is edited and the inspector. The selection is shared,
      so picking an object in the Scene Editor shows it here.
    - **Logic Graph:** the canvas on the object's graph, or any graph of the game. Its intents edit
      the graph file, which `game.file.write` stores.
    - **TypeScript:** the behaviour module with the behaviour API (`game.d.ts`) beside it. The API
      is searchable. Save (or Ctrl/Cmd+S) stores the module, and the next Play runs it.
- **Game View**
  - The toolbar: Play, Pause, Resume, Stop, Step n and time scale, with frame stats.
  - The running game, drawn from its own highest-priority camera.

## Scene cameras

The Scene Editor's camera and the game's cameras are covered on their own page,
[Scene view and cameras](scene-cameras.md). In short:

- **Scene view** (`crates/ui-egui/src/game_scene_camera.rs`):
  - Orbit, pan and dolly go through `navigation::handle`, with the user's navigation preset.
  - Fly with the secondary button held and W A S D Q E. The wheel sets the fly speed.
  - F frames the selection. 1–9 and Ctrl+1–9 go to and keep camera bookmarks.
  - The axis gizmo snaps to the top, front and side views. Its centre switches between perspective
    and orthographic.
  - A grid lies on the ground.
- **Game cameras:**
  - Each camera component has a perspective or orthographic projection, near and far planes, a
    priority and a viewport rectangle.
  - The Scene Editor shows the cameras' frustums and a preview of the selected camera.
  - Pilot this camera moves the camera object with the view, one undo step per gesture.
- **Camera rigs** are behaviours run by `game_core::CameraRigs`, in the Game View and in the
  player: `camera.follow`, `camera.orbit`, `camera.first_person`, `camera.top_down` (an RTS
  camera with edge scrolling) and `camera.rail` (a spline through timed keyframes).
- **The player** draws every active camera into its viewport, by priority.

## API

Commands (`crates/engine/src/cmd/game.rs`, schemas in `crates/engine/src/schema/game.rs`):

| Command | What it does |
|---|---|
| `game.new {name?, template?: empty\|starter, session?}` | A new game hosted by this window. `starter`: a floor, a block a TypeScript behaviour spins, a ball a Logic Graph turns. |
| `game.open {path? \| json?, files?, session?}` | A game folder, its `game.json`, or its text (the browser, an unpacked `.scgame`). |
| `game.from_design {name?, design?, session?}` | A scene showing the open design, with a camera and a light. The window bakes the design so it shows. On the ribbon under ASSEMBLE › MOTION. |
| `game.join {session, window, id?}` | Follow a session another window hosts. |
| `game.save {path?}` · `game.close` · `game.state {target?}` · `game.workspace {shown}` | |
| `game.object.add {name?, parent?, position?, components?, target?, select?}` | |
| `game.object.remove` · `game.object.duplicate` · `game.object.move {id, position?, rotation?, scale?}` | |
| `game.component.set {id, component, index?}` · `game.component.remove {id, index}` | |
| `game.edit {op}` | Any `game_session::EditOp`, as JSON. |
| `game.select {ids, target?}` · `game.undo` · `game.redo` | Shared by every window. |
| `game.play` · `game.pause` · `game.resume` · `game.stop` · `game.step {steps?}` · `game.time_scale {scale}` | |
| `game.window.open {window}` | Returns `query` (`?window=game&session=…`). |
| `game.prefab.open {prefab?}` · `game.prefab.make {id, name?}` · `game.scene.activate {scene}` | |
| `game.file.write {path, text}` | A script, graph, material or shader file of the game. |

For other crates:

- The engine: `Session::game()`, `game_mut()` and `game_pump(incoming) -> (outgoing, events)`.
  `GameWork` provides `session()`, `is_host()`, `files`, `baked` and `add_baked(BakedModel)`.
- `game_session::QueueTransport`.
- `game_editor::ScriptEditor` / `ScriptEditorState`.
- `game_render::world_transforms` (now public).

## How to try it

- **Desktop:**
  1. Open a design.
  2. Go to ASSEMBLE › MOTION › New Game from Design (or New Game), or run
     `game.new {"template": "starter"}` from the command palette or the control channel.
  3. To move a view into its own OS window, use "In its own window" on the workspace bar.
- **Browser (not deployed yet):** once the web build is deployed, at
  <https://propanes-vm-sc.myworkbench.ai/game/editor/>:
  1. Run New Game.
  2. Use "In its own window" on each view. This opens `?window=<view>&session=<id>`; allow pop-ups.
  3. Edit in one window (select, rename, move with the gizmo, change a component) and see the other
     windows follow.
- **Tests:**
  - `cargo test -p solidcraft-engine cmd::game`: the commands, two windows over queued frames, and
    the starter's behaviours.
  - `cargo test -p solidcraft-ui-egui game_workspace`: the views, a joined window's edit reaching
    the host window, the gizmo, the graph canvas's file edits, the Game View running, and hostile
    scenes.
  - `cargo test -p solidcraft-game-session queue`.

## Progress log

- 2027-01-01: scene cameras (branch `game/scene-cameras`):
  - navigation through `navigation::handle`, fly, the axis gizmo, the grid and bookmarks;
  - the camera preview, Pilot and camera rigs in the Game View.

  See [scene-cameras](scene-cameras.md).
- 2027-01-01: `QueueTransport` in game-session.
- 2027-01-01: the `game.*` commands with schemas, and their tests.
- 2027-01-01: the Game workspace in ui-egui, with the three views, desktop windows and browser
  windows.
- 2027-01-01: the TypeScript editor widget in game-editor.
- 2027-01-01: the workspace is laid out in the part of the window that the ribbon, the Browser and
  the History leave free. Before this, the ribbon covered the bar and the views ran past the
  window's right edge.

## What's left

- The two failing ui-egui tests above.
- The web build: `cargo check -p solidcraft-web --target wasm32-unknown-unknown`, then a trunk
  build into `/game/editor/`, and browser screenshots of the three windows following one another.
  Queued behind the VM's one-build-at-a-time lock, so not done in this pass.
- Merge `game/editor-app` into `feat/game-engine` (the integrator).
- Opening a game folder or `.scgame` from a file picker (see the open questions below).

## Needs from others

- **Runtime ([runtime](runtime.md)):** the Game View runs `World` with the script and logic
  systems directly. When the runtime crate has a `Runtime` with physics and audio, the Game View
  should run that instead.
- **Physics ([physics](physics.md)):** rigid bodies do not move in the Game View until
  `game-physics` has a `System`.
- **Session ([session](session.md)):** the game's text files (scripts, graphs) are not part of the
  shared session. A browser window that joins sees the host's files only if they are in its own
  engine. Desktop windows share them. A `files` operation in `EditOp` would fix this.

## Open questions

- The material panel (`MaterialPanel`) is not hosted yet: a `Material` component is edited in the
  inspector as its id. A material library file format (materials/*.json) would let the panel edit
  it.
- Opening a game folder or a `.scgame` from the window needs a file picker. Today it goes through
  the command (`game.open {path}`, or `{json, files}` after unpacking).
