# SolidCraft Game Engine

SolidCraft becomes a game engine in which every object is real CAD. A tank's hull, turret and
tracks are parametric designs with joints and mass properties. A factory's output follows a bill
of materials. Players and designers edit the same session in three connected windows and ship
the result as a native or web game.

This file is the plan and the hub of the wiki in [`docs/game-engine/wiki/`](docs/game-engine/wiki/Home.md).
Every workstream keeps its own page there, with its status, design, API and progress log, and links
back here.

## Where we are (2027-01-01)

| Area | State | Where |
|---|---|---|
| Rigid-body Play mode | Works on the web build: gravity, contacts, drag, powered joints, Stop restores the pose. It runs a 196-joint tracked loader. | fork PR #7 (`feat/play-mode-physics`), `crates/physics`, `crates/engine/src/cmd/play.rs`, [docs/play-mode.md](docs/play-mode.md) |
| Game View | Has a camera, keyboard joint drives, contact map and material shading (base colour, roughness, metallic, normal maps). It is one panel in the editor window. | `crates/ui-egui/src/play_mode.rs`, `viewport_game_surfaces.rs` |
| Baked play data in designs | Mass tables, fitted colliders and the world recipe are saved in the `.sc`, so Play starts fast. | `crates/doc/src/format/pending/play-*.rs` |
| Scripting runtime | Upstream ships TypeScript on QuickJS-NG (through oxc) in a sandbox with limits and Stop. | `crates/script` (`craft-script`) |
| Multi-window | Native pop-out view windows exist (egui viewports). The web build has no second window yet. | `crates/ui-egui/src/view_windows.rs` |
| Rendering | There is a viewport renderer (wgpu, WebGL2 fallback) and an offline path tracer with texture mapping. There is no game renderer, no shader authoring and no UV editing yet. | `crates/viewport-gpu`, `crates/render` |
| Game data model, behaviours, editors, standalone builds | Not started before this plan; `game-core` v0 is in this branch. | this plan |
| Upstream | Fork `main` is at upstream 0.21 (Oct 2026). `sync/upstream-2027-01-01` brings it to upstream `main` of 2027-01-01. Our viewport LOD PR (#30463) merged upstream. Play mode is fork-only. | fork PRs #10 and #5 are replaced by the new sync PR |

## Goals

1. **A hierarchy of editors, each its own window, all on one session.**
   - **GameObject Editor**: edits a prefab, such as a tank or a brick. It sets the prefab's CAD model,
     components, materials and behaviours, and holds the Logic Graph canvas and the script editor.
   - **Scene Editor**: edits a level, the way game-engine scene views do. It has a hierarchy,
     an inspector, move/rotate/scale gizmos, snapping, scene cameras (perspective and
     orthographic, fly and orbit), placed game cameras with previews, lights and the environment.
   - **Game View**: runs the game, with input, pause, single-step, time scale and stats.
   - On desktop each is an OS window. On the web each is a browser window. All of them share one
     session, so an edit in one shows in the others and Play in the Game View uses the current scene.
2. **Behaviour three ways, interchangeably.** Logic Graphs are visual node graphs of events,
   flow, maths, objects, physics and messages. TypeScript modules run on the embedded
   QuickJS runtime, with a typed `d.ts` API. Rust behaviours implement `game_core::System` or a
   `Behaviour` trait, built into the player. A graph, a script and a Rust behaviour can
   sit on the same object and exchange messages.
3. **A deeper material engine.** A physical material (density, friction, restitution,
   hardness) comes from the CAD material and drives mass and contacts. It
   carries a PBR surface (metal-roughness, normal, occlusion, emission, clearcoat). UV mapping
   can come from B-rep face parameters or from planar, box, cylindrical or spherical projection,
   with a UV view in the editor. Texture sets can be imported or procedural. A shader graph
   compiles to WGSL, checked with naga, and hand-written WGSL is also accepted.
4. **Cameras and scenes** as in the well-known engines (original implementation): camera
   components with priority and viewports, a scene camera separate from game cameras, and
   cinematic follow and orbit rigs as behaviours.
5. **Standalone games.** `solidcraft-cli game build --target native|web` bakes the designs to
   meshes and colliders at chosen detail and packs scenes, materials, textures, graphs and
   scripts into a `.scgame` bundle. It then produces a native player executable or a static
   web folder (wasm). The player has no CAD kernel: it runs baked data only.
6. **Games that prove it**, all original (names, art and levels are ours; only the genres
   are borrowed):
   - **Brickyard**: a brick-breaker whose paddle, ball and bricks are parametric
     designs. The bricks' material decides how they bounce and crack.
   - **Iron Tread**: first-person tank combat. The tanks are full CAD assemblies with
     turret-yaw and barrel-pitch joints and tracked running gear, driven by physics.
   - **Foundry Front**: a real-time strategy game. Every vehicle and building is CAD, and every factory
     runs a small ERP: bills of materials taken from the unit's own assembly tree, inventory,
     work orders, routings and capacity. Resources become parts, parts become units.

## Architecture

```
            apps/solidcraft (desktop)          apps/solidcraft-web (browser)          apps/solidcraft-player (native + web)
                      │                                   │                                        │
   L5  ui-egui ── game-editor ── game-render ─────────────┴────────────────────────────────────────┘
                      │               │
   L4  engine ── game-build (bake designs → meshes, colliders, bundle)
   L2  game-logic   game-script   game-session   game-physics ── physics (rapier, Play mode)
   L1  game-core (objects, components, scenes, prefabs, world, input)   game-material
   L0  game-erp (standalone)
```

- **`game-core`** (L1) is the data model and the fixed-step `World`. Everything else
  speaks its types. Scenes are in metres; CAD millimetres are divided by `MM_PER_M` on
  placement. Its maths uses the deterministic functions (`cad_geom::det`), so lockstep
  multiplayer and replays agree across platforms.
- **`game-material`** (L1) covers physical and PBR materials, UV projections, texture sets and shader
  graphs (WGSL output checked with naga).
- **`game-logic`** and **`game-script`** (L2) each implement `System`. Graphs are JSON files in
  `graphs/`. Scripts are `.ts` modules in `scripts/`, type-stripped by oxc and run by
  `craft-script` with step and memory limits.
- **`game-session`** (L2) is the editor session as messages: scene edits (as undoable
  operations), selection, play state and Game View frames. Transports are in-process for native
  windows and `BroadcastChannel` for browser windows of the same origin.
- **`game-physics`** (L2) connects `game-core` components to `crates/physics` from Play mode:
  colliders fitted from CAD, joints kept from assemblies, vehicles.
- **`game-build`** (L4) bakes CAD designs through the engine and packs the bundle.
- **`game-render`** (L5) is a wgpu renderer for game scenes that runs on native, WebGPU and WebGL2.
- **`game-editor`** (L5) holds the panels. `ui-egui` hosts them as the **Game** workspace and in
  the three windows.
- **`apps/solidcraft-player`** is the standalone runtime: winit and wgpu natively, wasm on the web.

A game on disk is a folder (or a `.scgame` zip of it):

```
my-game/
  game.json            # game_core::Game: scenes, prefabs, input map
  models/*.sc          # SolidCraft designs (the CAD)
  materials/*.json     # game_material definitions
  textures/*           # PNG/JPEG/KTX2
  graphs/*.json        # Logic Graphs
  scripts/*.ts         # TypeScript behaviours
  sounds/*
```

## Rules every workstream keeps

The repository's [AGENTS.md](AGENTS.md) applies in full. In particular:

- **Clean room.** No code, text, icons or templates from any game engine or game. Names such as
  "Blueprint", "GameObject" are not ours to copy as product names; we say Logic Graph, object,
  prefab. Only open licences (MIT, Apache-2.0, BSD, Zlib); `cargo xtask licences --check`.
- **Never crash.** No `unwrap`, `expect` or `panic` outside tests. Game files, scripts and graphs
  are hostile input with bounded sizes and loops.
- **Everything is a command.** Editor actions (add object, set component, connect pins, build game)
  are engine or UI commands with input and output schemas, usable over MCP and the control
  channel. Programmatic calls never open dialogs.
- **Layering** as above (`cargo xtask layers`). Only `crates/kernel` uses truck. `wgpu` and `egui` appear
  only at L5 and in apps.
- **wasm.** Every crate except native-only player parts builds for `wasm32-unknown-unknown`
  (`cargo xtask wasm`).
- New UI strings go in `assets/locales/pending/<slug>.json`. A new saved format is one file in
  `crates/doc/src/format/pending/`.
- Regression tests go in the area's existing test file.

## Workstreams

Each has a wiki page. It owns its crate (or the files named) and edits others only through
the agreed API. When it needs something in another crate, it writes the request under "Needs
from others" on its page and, if it is small, makes the change itself in one clearly separate
commit.

| # | Workstream | Owns | Wiki |
|---|---|---|---|
| 0 | Integration: Play mode on current upstream, merges, CI, deploy | `feat/game-engine` | [integration](docs/game-engine/wiki/integration.md) |
| 1 | Core model and world | `crates/game-core` | [core](docs/game-engine/wiki/core.md) |
| 2 | Logic Graphs (visual scripting) | `crates/game-logic` | [logic-graphs](docs/game-engine/wiki/logic-graphs.md) |
| 3 | TypeScript and Rust behaviours | `crates/game-script` | [scripting](docs/game-engine/wiki/scripting.md) |
| 4 | Material engine | `crates/game-material` | [materials](docs/game-engine/wiki/materials.md) |
| 5 | Game renderer | `crates/game-render` | [rendering](docs/game-engine/wiki/rendering.md) |
| 6 | Shared session and windows | `crates/game-session` | [session](docs/game-engine/wiki/session.md) |
| 7 | Editor panels | `crates/game-editor` | [editor](docs/game-engine/wiki/editor.md) |
| 8 | Build pipeline | `crates/game-build`, `solidcraft-cli game` | [build](docs/game-engine/wiki/build.md) |
| 9 | Standalone player, native and web | `apps/solidcraft-player` | [player](docs/game-engine/wiki/player.md) |
| 10 | ERP economy | `crates/game-erp` | [erp](docs/game-engine/wiki/erp.md) |
| 11 | CAD assets for the games | `games/*/models` | [cad-assets](docs/game-engine/wiki/cad-assets.md) |
| 12 | Physics bridge | `crates/game-physics` | [physics](docs/game-engine/wiki/physics.md) |
| 13 | Editor in the app: Game workspace and windows | `crates/ui-egui/src/game_*.rs`, web windows | [editor-integration](docs/game-engine/wiki/editor-integration.md) |
| 14 | Brickyard | `games/brickyard` | [games/brickyard](docs/game-engine/wiki/games/brickyard.md) |
| 15 | Iron Tread | `games/iron-tread` | [games/iron-tread](docs/game-engine/wiki/games/iron-tread.md) |
| 16 | Foundry Front | `games/foundry-front` | [games/foundry-front](docs/game-engine/wiki/games/foundry-front.md) |

## Phases

1. **Foundations, in parallel** (workstreams 0–11). Each crate is built and tested on its own,
   against `game-core` v0. Integration meanwhile puts Play mode on current upstream.
2. **First integration.** Merge every branch into `feat/game-engine`, fix the seams, run CI, and
   deploy the web build to `/game/` on the live site.
3. **Connect and play, in parallel** (workstreams 12–16). Physics is bridged, the editor is inside the
   app, and the three games are built on the real pipeline.
4. **Second integration and release to the site.** Games are playable at `/game/play/<name>/`,
   and the editor with all three windows runs at `/game/`.
5. **Hardening** (later). Performance budgets, save-format review, upstream proposals (one topic
   per PR), multiplayer lockstep for Foundry Front, audio mixing, animation timelines and
   terrain.

## Milestones and acceptance

- **M1 (phase 2)**: a `game.json` with a CAD model, camera, light and a Logic Graph that spins it
  loads in the editor and plays in the Game View. The same game builds to a web folder that
  runs in Chromium.
- **M2**: TypeScript and Rust behaviours run next to graphs. Materials with UV projections
  and a custom WGSL shader render in editor and player. Three windows stay in sync in the browser.
- **M3**: Brickyard is playable on the web. Iron Tread drives a CAD tank with turret and barrel
  joints and fires projectiles. Foundry Front builds a unit from a factory whose work order
  consumes inventory per its BOM.

## Live site

Integrated builds deploy to `https://propanes-vm-sc.myworkbench.ai/game/`; games go under `/game/play/<name>/`.
The site is behind Workbench sign-in; on the VM, use `http://127.0.0.1:3088/game/`. The root of the
site keeps the current Play-mode build until the game engine branch replaces it.
