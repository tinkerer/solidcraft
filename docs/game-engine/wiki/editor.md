# Editor panels

Workstream 7 of [GameEngine.md](../../../GameEngine.md) · [wiki home](Home.md)

`crates/game-editor`: hierarchy, inspector, Logic Graph canvas, material panel, Game View toolbar
and Scene camera settings, as egui widgets.

## Status

In review: the six panels, tested headless, are on branch `game/editor`. Next: ui-egui hosts them
([editor in the app](editor-integration.md)), and the session routes their intents
([session](session.md)).

## Design

- **Widgets, not windows.** Each panel draws into an `egui::Ui` the host gives it. The crate
  creates no outer container, window, popup or tooltip (`cargo xtask ui-containers` passes), so
  ui-egui can put a panel in the Game workspace, a pop-out window or a browser window with its own
  `ui_kit` containers. Context actions are drawn inline (under the row), not in a popup.
- **Intents, not edits.** A panel reads the session's data (`&Scene`, `&GameObject`, `&GraphDoc`,
  `&MaterialFields`, `&PlayStatus`, `&SceneCameraSettings`) and returns `Vec<EditorIntent>`. It
  never changes that data. The session turns each intent into an undoable operation and shares it
  between windows. `EditorIntent` is serde-tagged (`{"intent": "set_transform", …}`), so it can
  cross a `BroadcastChannel` as it is. Each panel keeps only its view state (folds, the gesture
  under way, zoom, the rename being typed) in a `*State` struct that the host owns.
- **Theme and text.** Colours and sizes come from `solidcraft_theme::Tokens`, and labels from the
  message catalogs (`solidcraft_ui_text::tr_by_id`). The crate's 180 messages are in
  `assets/locales/pending/game-editor-panels.json` in en, ar, de, he, ja, ko, vi and zh. A test
  checks that every id the code reads is there in every language, with the same placeholders.
  Field, choice and component labels are looked up by key (`game_editor.field.<key>`), and fall
  back to the key made readable (`half_extents` → "Half extents") for custom kinds.
- **Findable by name.** Every control publishes a `solidcraft_ui_registry` handle
  (`game_editor.hierarchy.row.<id>`, `game_editor.graph.pin.<node>.<in|out>.<pin>`,
  `game_editor.inspector.choice.<field>.<name>` and so on). Tests, UI scenarios and the control
  channel click and drag by name.
- **Hostile input.** Scenes with parent loops or missing parents, JSON nested 200 deep, arrays of
  5000 items, unknown node kinds, links to missing pins and NaN material values all draw without
  panicking. Rows, items, depth, text length and tags are capped. Drawing a value never changes it
  (`clamp_existing_to_range(false)`), so a panel with an out-of-range value asks for nothing until
  someone edits it.

### Hierarchy

The scene's tree is shown in scene order. Folding, a name filter (shown as a flat list), click to
select (Shift adds, Ctrl or Cmd toggles), double click or F2 to rename (Enter commits, Escape
cancels), a dot that turns an object on or off, and Delete for the selection. Drag a row onto
another row to make it that row's child. A drop onto the object's own subtree, or onto its
current parent, is refused. Drop onto the strip below the tree to make the object top-level.
Right click opens the row's actions inline: Rename, Add child, Duplicate, Make prefab, Focus and
Delete. Prefab instances are drawn in the accent colour, and inactive objects dimmed.

### Inspector

This panel shows the object's name, its on/off state, its tags (comma separated) and the prefab it
came from. The transform shows position (m), rotation as angles about X, Y and Z in degrees, and
scale. Rotation uses the Logic Graphs' convention, `q = qz·qy·qx` about the parent's axes, worked
out with `cad_geom::det`. The angles last shown are kept, so editing one angle does not make the
others jump to an equivalent set.

Every component is edited by one generic editor driven by its `serde_json` form, so custom
components (`Component::Custom`) get fields too:

- numbers are drag fields (integers stay integers), booleans are check boxes, and text commits
  when editing ends (one intent, not one per key);
- arrays of up to four numbers show on one line, with a swatch when the key names a colour;
  other arrays can gain items (a candidate the component accepts) and lose them;
- an unset option (`null`) has a **Set** button, which tries `0`, `""`, `false`, `[]` and `{}`
  and keeps the first the component accepts. A set option the component allows to be empty has
  **Clear**;
- `FieldHint`s turn fields into choices: string enums (light kind, body kind, script language),
  internally tagged variants (collider `shape`, behaviour `source`: switching keeps the
  fields the variants share, such as a behaviour's `properties`), and externally tagged ones
  (camera `projection`). Other crates add hints for their custom kinds through
  `InspectorConfig`;
- free-form objects (a custom component's `data`, a behaviour's `properties`) can gain a
  number, text or yes/no field and lose fields.

An edit is kept only if the result still deserialises as a `Component`. Otherwise it is dropped and
the panel says so. **Add component** lists the built-in components and any `ComponentTemplate`s a
crate registers (ERP stations, RTS units).

### Logic Graph canvas

The model is generic. A `NodeLibrary` holds `NodeDesc`s (kind, title, category, help, pins with a
type name and a `ColorRole`), plus the flow and any type names and the allowed conversions.
`can_link(from, to)` follows the Logic Graphs' rules. `NodeLibrary::from_logic_json` reads
`game_logic::library_json()` as it is. `GraphDoc::from_logic_json` reads a graph file. A shader
graph can build the same model in code.

The canvas does the following:

- draws a grid that pans with a middle or right drag and zooms with the wheel or a pinch about the
  pointer (0.2× to 3×). The first frame fits the graph, and F fits it again;
- draws nodes with a header (in the accent colour for events), typed pins (triangles for flow,
  circles for data, filled when linked) and labels. Constant pins take no links;
- lets you drag a link from an output to an input or the other way. The link is drawn in the
  pin's colour and turns to the error colour over a pin that refuses it. A drop emits
  `Connect` with the links it `replaces` (a data input takes one link, a flow output gives
  one). Dragging off a linked input picks its link up. Dropping it elsewhere emits
  `Disconnect`. A right click on a pin, or Alt and a click on a link, removes links;
- moves nodes by dragging (one `MoveNodes` when the drag ends), selects with a box (Shift
  adds), and selects all with Ctrl+A. Delete or Backspace emits `DeleteNodes`;
- has a minimap that shows every node and the view. A click or drag moves the view there;
- marks problems: `Problem { node, pin }` outlines nodes and rings pins in the error colour, for
  the errors of `game_logic::validate` and for runtime errors.

`node_palette` is a search field and the library by category. A click adds the node at the middle
of the view.

### Material panel

`MaterialFields` is the editor's view of a material. It has base colour (linear RGBA), metallic,
roughness, emission and its strength, normal map strength, occlusion, clear coat and its
roughness, alpha mode (opaque, mask with cutoff, or blend) and double-sided. Its physical
fields are density (kg/m³), static and sliding friction, restitution and hardness (HV). It
has texture slots (base colour, metallic-roughness, normal, occlusion, emission), each with a
path, a UV projection (face parameters, planar, box, cylindrical or spherical), a repeat and an
offset. Every edit emits the whole sanitised material (`SetMaterial`). **Browse…** emits
`PickTexture`, so the host chooses the file and no dialog opens from a programmatic call. The
preview swatch comes from the host through `MaterialPreview::paint` (the game renderer). Without
one, the panel shades a sphere on the CPU with Lambert and Blinn-Phong lighting, drawn on a
checker so see-through materials read as such.

### Game View toolbar

The toolbar shows Play, or Pause while playing and Resume while paused. Step (with a count, while
paused) and Stop are only active when they apply. The time scale is a field (0 to 16×) plus
presets (0.1×, 0.25×, 0.5×, 1×, 2×). The statistics line shows fps, frame, step and draw times,
objects, bodies, draw calls and triangles, then game time and the step number. It emits
`Play { action: PlayAction }`.

### Scene camera

This panel sets the projection (perspective with field of view, or orthographic with half-height),
orbit or fly navigation with their speeds, the near and far clip, grid spacing and visibility, and
snapping (move step in m, rotate step in °, scale step). It emits `SetSceneCamera` with the
sanitised settings. View presets (top, bottom, front, back, left, right, isometric) emit
`ViewPreset`, and Frame selection emits `FrameSelection`. `SnapSettings::snap_translation`,
`snap_angle_deg` and `snap_scale` are what the gizmos use. The view itself moves through the app's
one navigation path (ui-egui's `navigation::handle`). This panel only tunes it.

## API

```rust
use solidcraft_game_editor::*;

// Hierarchy
let mut h = HierarchyState::default();
let intents = Hierarchy::new(&scene, &selection).show(ui, &mut h);

// Inspector (InspectorConfig::default() has the built-in hints and templates; add your own)
let config = InspectorConfig::default();
let mut i = InspectorState::default();
let intents = Inspector::new(scene.get(id), &config).selected_count(selection.len()).show(ui, &mut i);

// Logic Graph canvas, from game-logic's JSON
let library = NodeLibrary::from_logic_json(&game_logic::library_json())?;
let doc = GraphDoc::from_logic_json(&serde_json::from_str(&graph_file)?)?;
let mut c = GraphCanvasState::default();
let intents = node_palette(ui, &library, &doc.name, &c, &mut search);
let intents = GraphCanvas::new(&library, &doc).problems(&problems).show(ui, &mut c);

// Material, Game View, camera
let intents = MaterialPanel::new(&material).preview(&mut renderer_preview).show(ui, &mut MaterialPanelState::default());
let intents = GameViewToolbar::new(&status).show(ui, &mut toolbar_state);
let intents = SceneCameraPanel::new(&camera_settings).show(ui);

for intent in intents {
    match intent {
        EditorIntent::SetTransform { id, transform } => { /* session: undoable edit */ }
        EditorIntent::Connect { graph, from, to, replaces } => { /* remove `replaces`, then connect */ }
        _ => {}
    }
}
```

The full list of intents is in `crates/game-editor/src/intent.rs`:

- Hierarchy: `Select`, `Reparent`, `Rename`, `CreateObject`, `Duplicate`, `Delete`,
  `SetActive`, `Focus`, `MakePrefab`.
- Inspector: `SetTransform`, `SetTags`, `SetComponent`, `AddComponent`, `RemoveComponent`.
- Logic Graph canvas: `AddNode`, `MoveNodes`, `DeleteNodes`, `Connect`, `Disconnect`.
- Material panel: `SetMaterial`, `PickTexture`.
- Game View: `Play`.
- Scene camera: `SetSceneCamera`, `ViewPreset`, `FrameSelection`.

## How to try it

```sh
export PATH=$HOME/.cargo/bin:$PATH CARGO_TARGET_DIR=/home/azureuser/sc-targets/editor
cargo test -p solidcraft-game-editor
```

The 26 tests in `crates/game-editor/src/tests.rs` run each panel in a headless egui context. They
click and drag the panels' published handles and check the intents that come back: reparenting
and refused loops, renaming by double click, the inline actions, transform drags, variant choices,
Set and Clear, custom JSON fields, linking by type with replacement, link pick-up, node moves, box
select and delete, zoom about the pointer, panning, the minimap, the palette, material textures and
UV choices, the preview hook, the play states and the camera settings. They also run hostile
scenes, graphs and JSON, and check the catalog in all eight languages.

## Progress log

- **2027-01-01**: All six panels landed on `game/editor`: Hierarchy, Inspector with the generic
  JSON component editor, Logic Graph canvas with node palette and minimap, Material panel with a
  CPU preview, Game View toolbar and Scene camera settings. `EditorIntent` and 180 messages in
  eight languages came with them. Checks run: `cargo fmt`; `cargo clippy -p
  solidcraft-game-editor --all-targets -D warnings`, which is clean; `cargo test -p
  solidcraft-game-editor`, where all 26 pass; `cargo check -p solidcraft-game-editor --target
  wasm32-unknown-unknown`; `cargo xtask layers`; `cargo xtask ui-containers`; and `cargo xtask
  lists`. Next: hosting in ui-egui, and routing the intents through the session.

## Needs from others

- **[Session](session.md)**: please route `EditorIntent`s. They are serde-tagged and can cross
  windows as they are. Drags emit `SetTransform` and `SetComponent` every frame while a value is
  dragged, so please merge consecutive edits of the same field into one undo step. `MoveNodes`
  and text fields already send one intent when the gesture ends. The session owns the selection
  (Hierarchy reads `&[ObjectId]`).
- **[Editor in the app](editor-integration.md)**: please host the panels in `ui_kit` containers,
  one per panel. Install the catalogs as usual: the strings are in the pending file. Call
  `solidcraft_ui_registry::clear_handles` each frame, as the app already does. The Logic Graph
  canvas pans and zooms itself. If the app's navigation preferences should drive it, call
  `GraphCanvas::own_navigation(false)` and drive `GraphCanvasState::pan` and `zoom_about` from
  `navigation::handle`.
- **[Logic Graphs](logic-graphs.md)**: nothing blocking. The canvas reads `library_json()` and
  graph files as they are. Please turn `validate` errors into `Problem { node, pin }`. Node titles
  are drawn from the descriptor's `title`; translated titles under `text_key` can come later.
- **[Materials](materials.md)**: please convert your material definition to and from
  `MaterialFields`, or tell me which fields to add (shader-graph materials will need a "shader"
  slot). Please also implement `MaterialPreview` with the game renderer when it can draw
  offscreen.
- **[Core](core.md)**: nothing needed. The inspector works from `Component`'s serde form. A
  `Component::Custom` kind can register `FieldHint`s and `ComponentTemplate`s through
  `InspectorConfig`.

## Open questions

- Should the Logic Graph canvas use ui-egui's `navigation::handle` for 2D pages? That rule
  covers 3D cameras and flat drawing pages. The canvas is a 2D graph view that keeps its own pan
  and zoom, and it can hand that to the host (see above).
- Gizmos (move, rotate, scale in the Scene Editor's viewport) need the viewport's projection,
  so they belong with the Scene Editor view in ui-egui and game-render. This crate provides the
  snapping they use. Should the gizmo maths (picking an axis, the drag along it) live here as
  plain functions?
- The inspector shows a behaviour's `properties` as free-form fields. When graphs and scripts
  declare typed properties, the inspector could show those types instead.
