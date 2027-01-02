# Scene view and cameras

Part of workstream 13, [Editor in the app](editor-integration.md) · [GameEngine.md](../../../GameEngine.md) · [wiki home](Home.md)

The Scene Editor's own camera (the way game-engine scene views move), game cameras as
components, camera rigs as behaviours, the camera preview and piloting, and the player
honouring all of it. The implementation is original.

## Status

In review on branch `game/scene-cameras` (2027-01-01): fly/orbit/pan/dolly through the app's
camera path, F to frame, the axis gizmo with snapping and the projection switch, the grid, camera
bookmarks, frustums, the preview inset, Pilot, five camera rigs running in the Game View and the
player, and split-screen viewports in the player.

## Design

### The Scene Editor's camera

The scene camera is `game_session::SceneCamera`: a pivot, a heading, a pitch, a distance and a
projection, one per window. `crates/ui-egui/src/game_scene_camera.rs` moves it.

- **One camera path.** Orbit, pan and dolly go through `navigation::handle`, the same as the
  design's viewport. For the frame, the scene camera is lent to it as a design camera (Z up,
  orthographic for the navigation maths) with its own `ViewportState` swapped in, then read back.
  The user's navigation preset, wheel, trackpad and pinch settings therefore apply unchanged, and
  no Scene Editor code reads the wheel itself (`hand_rolled_camera_input_is_rejected` stays green).
- **Fly** (secondary button held over the view): the drag looks around and keeps the eye in place.
  W A S D move, Q E go down and up, and Shift moves three times faster. The wheel changes the fly
  speed. It is read by running the camera path on a scratch camera: whatever zoom the wheel would
  make divides the speed. With the Fly navigation setting, W A S D Q E work without the button.
- **F** frames the selection (the scene when nothing is selected).
- **Bookmarks:** 1–9 go to a camera bookmark, and Ctrl+1–9 keep the view in one. The panel under
  the inspector has a button per kept slot (a secondary click forgets it) and Keep view.
- **Axis gizmo** (top-right corner): the six axis ends are drawn far to near.
  - A click on an end looks along that axis toward the pivot: Z is top, −Y is front, X is right,
    and the other ends are the opposite views.
  - The centre dot, or the Perspective/Orthographic label under it, switches projection.
    `SceneCamera::toggle_projection` keeps what is at the pivot about the same size.
  - The panel's projection fields follow (`sync_settings`).
- **Grid** on Z = 0 under the pivot. Its spacing is the set spacing times a power of ten, so about
  twenty lines span the view (`grid_step`). Every tenth line is stronger, and the X and Y axes
  are drawn in their colours. It is drawn over the picture, faintly.

### Game cameras

- **Component** (`game_core::Camera`): the projection (perspective with a field of view, or
  orthographic with a half height), near, far, priority, a viewport rectangle (`[x, y, w, h]` in
  0..1 from the top left) and a clear colour.
  - `game_core::cameras_by_priority(scene)` lists the active cameras in drawing order. The lowest
    priority draws first, so the highest is on top; among equals, the first in the scene wins.
  - `game_core::active_camera(scene)` is the main camera.
- **In the Scene Editor**
  - Every game camera shows its frustum to 2 m, with a notch for its up. Selected cameras are drawn
    in the accent colour.
  - The preview inset (bottom right) shows the selected object's camera, or else the main camera,
    and names it.
  - **Pilot this camera**, under the bookmarks, puts the view at that camera's eye, with its lens.
    Moving the view then moves the camera object. The move shows at once, and it is sent as one
    `SetTransform` (one undo step) when the gesture ends. Stop piloting sends anything still
    waiting.

### Camera rigs (behaviours)

A rig is a `behaviour` component: a Rust behaviour whose entry starts with `camera.`. Its
settings are the behaviour's `properties`. `game_core::CameraRigs` is the `System` that runs
rigs. It runs after the other behaviours, so it sees where their targets moved to this step.

- The TypeScript/Rust host (`game-script`) leaves `camera.*` entries to it.
- The player adds it when its game has a rig.
- The editor's Game View always runs it.

The maths is deterministic (`cad_geom::det`). A rig whose settings do not read is reported once as
a `camera_rig_error` message, and its camera stays still.

| Entry | What it does | Main settings |
|---|---|---|
| `camera.follow` | Trails a target at an offset. The offset turns with the target's heading. The rig smooths its movement and looks at the target. | `target`, `offset`, `local_offset`, `smoothing`, `look_offset` |
| `camera.orbit` | Circles a target (or `centre`) at a distance. Inputs turn, tilt and zoom it, or it turns by itself. | `target`, `distance`, `yaw`, `pitch`, `auto_rotate`, `yaw_input`, `pitch_input`, `zoom_input`, `min_distance`, `max_distance` |
| `camera.first_person` | Sits at a body's eyes. Look inputs or the pointer (`mouse_look`) turn it; move inputs walk the body; the body turns with the view. | `target`, `eye`, `look_x`, `look_y`, `mouse_look`, `sensitivity`, `move_forward`, `move_right`, `move_speed`, `turn_body` |
| `camera.top_down` | A strategy-game camera over a focus point. It pans with inputs and at the view's edges (once the pointer has moved) and zooms by height. The focus stays inside bounds. | `focus`, `height`, `pitch`, `yaw`, `pan_x`, `pan_y`, `zoom_input`, `edge_scroll`, `edge_margin`, `bounds_min`, `bounds_max` |
| `camera.rail` | Rides a Catmull–Rom spline through timed keys. It looks at `target`, at the keys' `look_at` (eased between keys) or along the rail. It loops, or stops and sends `camera_rail_done`. It can wait for a `camera_rail_play` message. | `keys: [{time, position, look_at?}]`, `looping`, `speed`, `target`, `wait_for_message` |

An input setting names an action of the game's input map (`"turn"`). It can also name a binding,
read directly (`"key:Left"`, `"axis:pad_right_x"`). An empty string turns that input off. The
inspector's Add component list has each rig with its default settings.

### The player

`FrameScene::views` holds every active camera in drawing order. `FrameScene::camera` is the main
camera, as before. The flat renderer draws each view into its viewport with its own aspect, one
pass each:

- the first pass clears the screen, as does any camera that covers all of it;
- insets draw over what is beneath them.

If no camera covers a pixel, the screen is cleared. `Player::new` adds `CameraRigs` when the game
has a rig, so rigs run in the native and web players exactly as in the Game View. The Game View
also passes the pointer position to the game, for mouse look and edge scrolling.

## API

- `game_core::camera_rig`:
  - types: `RigKind` (`entry`, `from_entry`, `behaviour`, `default_properties`), `CameraRigs`,
    `FollowRig`, `OrbitRig`, `FirstPersonRig`, `TopDownRig`, `RailRig`, `RailKey`, `TargetRef`;
  - functions: `is_rig`, `look_rotation`, `camera_forward`, `direction`, `yaw_pitch`,
    `relative_to`, `catmull_rom`, `input_value`;
  - messages: `RIG_ERROR`, `RAIL_DONE`, `RAIL_PLAY`.
- `game_core::{active_camera, cameras_by_priority}`, `InputState::value(binding)`.
- `game_session::SceneCamera::{look_along, set_pose, right_up}`.
- Player: `FrameScene::views`, `FrameCamera::{viewport, viewport_px, full_screen}`, and
  `renderer::frame_bytes_for`.
- UI handles, for tests and agents:
  - the axis gizmo: `game.scene.axis.{x,-x,y,-y,z,-z}`, `game.scene.axis.projection` and
    `game.scene.projection_label`;
  - bookmarks: `game.scene.bookmark.{1..9}` and `game.scene.bookmark.keep`;
  - `game.scene.pilot` and `game.scene.camera_preview`.

## How to try it

- **Desktop or the web build** (`/game/editor/`):
  1. Run `game.new {"template": "starter"}`.
  2. In the Scene Editor:
     - Hold the right button and use W A S D to fly. The wheel sets the fly speed while the button
       is held.
     - Middle-drag and the wheel orbit, pan and zoom as the navigation preset says.
     - Click Z on the gizmo to look from the top, and click its centre to switch to orthographic.
     - Press Ctrl+1, then 1, to keep a view and come back to it.
     - Select Camera and click Pilot this camera.
- **A rig:**
  1. Select Camera and add "Camera rig: orbit" from Add component.
  2. Set `target` to `"Block"` and `auto_rotate` to 1.
  3. Press Play. The Game View circles the block.
- **Tests:**
  - `cargo test -p solidcraft-game-core rig`
  - `cargo test -p solidcraft-game-core camera`
  - `cargo test -p solidcraft-game-session scene_camera`
  - `cargo test -p solidcraft-game-script camera_rigs`
  - `cargo test -p solidcraft-player camera`
  - `cargo test -p solidcraft-ui-egui game_workspace`
  - `cargo test -p solidcraft-game-editor every_message`

## Progress log

- 2027-01-01:
  - `camera_rig` in game-core: five rigs, the rig system, the camera ordering and the look maths,
    with tests.
  - `SceneCamera::look_along`, `set_pose` and `right_up`.
  - Scene Editor: navigation through `navigation::handle`, fly, the axis gizmo, the grid,
    bookmarks, F, frustums, the preview of the selected camera and Pilot.
  - The Game View runs rigs and passes the pointer.
  - The player draws every camera's viewport and runs rigs.
  - UI text is in `assets/locales/pending/game-scene-cameras.json`.

## Needs from others

- **Rendering ([rendering](rendering.md)):** a depth-tested line pass would let the grid and the
  frustums hide behind objects. Today they are drawn over the picture.
- **Player ([player](player.md)):** a camera inset in the player shows the scene beneath its
  rectangle, not its clear colour. A scissored clear quad would fix this.
- **Commands:** bookmarks, pilot and the axis snap are window UI state, not `game.*` commands. A
  `game.view.camera {pose?, preset?, bookmark?}` command would let agents drive them without the UI
  handles.

## Open questions

- Should bookmarks be saved with the game (a `views` list in `game.json`) or with the window's
  preferences? Today they last for the session.
