# SolidCraft Game Engine wiki

The plan is [GameEngine.md](../../../GameEngine.md). Each workstream keeps its page here: status, design, API, a dated progress log and what it needs from others.

| # | Page | Scope | Status |
|---|---|---|---|
| 0 | [Integration](integration.md) | `feat/game-engine`: Play mode merged onto current upstream, every workstream merged, CI, and deploys to the live site's `/game/`. | Integrated: phase 1 and phase 2 (runtime, physics, editor-app, Brickyard, Iron Tread, Foundry Front) merged on `feat/game-engine` (2027-01-01); live at `/game/`, games at `/game/play/`. |
| 1 | [Core model and world](core.md) | `crates/game-core`: objects, components, scenes, prefabs, the fixed-step world, input actions. | In review on branch `game/core` (2027-01-01). Edit ops, prefab instances (nested, with overrides), fast que… |
| 2 | [Logic Graphs](logic-graphs.md) | `crates/game-logic`: visual behaviour graphs, their node library, type checks and interpreter. | In review: the data model, the 61-node library, the compiler and the interpreter are done and tested on bra… |
| 3 | [TypeScript and Rust behaviours](scripting.md) | `crates/game-script`: TypeScript behaviours on the embedded runtime, Rust behaviours, the typed game API. | In progress: TypeScript and Rust behaviours run in `ScriptSystem` with limits, errors and tests; branch `ga… |
| 4 | [Material engine](materials.md) | `crates/game-material`: physical + PBR materials, UV mapping, texture sets, shader graphs to WGSL. | In review. The crate is on branch `game/material` and is waiting to be merged into `feat/game-engine`. |
| 5 | [Game renderer](rendering.md) | `crates/game-render`: wgpu renderer for game scenes, native, WebGPU and WebGL2. | In progress. v0 is on branch `game/render`: PBR, textures, custom WGSL surfaces, sun shadows, |
| 6 | [Shared session and windows](session.md) | `crates/game-session`: one session for Scene Editor, GameObject Editor and Game View windows. | In review: session model, edit ops with undo, the host/replica protocol, the in-process and |
| 7 | [Editor panels](editor.md) | `crates/game-editor`: hierarchy, inspector, Logic Graph canvas, material editor, gizmos, Game View panel. | In review: the six panels, tested headless, are on branch `game/editor`. Next: ui-egui hosts them |
| 8 | [Build pipeline](build.md) | `crates/game-build` and `solidcraft-cli game build`: bake CAD, pack `.scgame`, emit native and web players. | In review (branch `game/build`): designs bake to `BakedModel`s with a digest cache, the `.scgame` bundle an… |
| 9 | [Standalone player](player.md) | `apps/solidcraft-player`: runs a built game natively (winit + wgpu) and on the web (wasm). | Runs real games (merged from `game/runtime`): TypeScript, Logic Graphs and Rust behaviours, the PBR renderer with game materials, a HUD, pause/step/time scale. Physics still to plug in. |
| 10 | [ERP economy](erp.md) | `crates/game-erp`: BOMs from assemblies, inventory, work orders, routings, factory simulation. | In review: v1 on branch `game/erp` (catalog, assembly-tree BOM builder, inventory, MRP, costing, determinis… |
| 11 | [CAD assets for the games](cad-assets.md) | `games/*/models`: the real CAD designs (tanks, paddles, factories) built with SolidCraft itself. | Done for v0 (2027-01-01): 15 designs for the three games, built headlessly by `solidcraft-cli` from |
| 12 | [Physics bridge](physics.md) | `crates/game-physics`: game-core components on the Play-mode physics crate. | Working (merged from `game/physics`): Rapier bodies, CAD colliders, kept joints with motors and limits, vehicles, requests, events, raycasts; 12 tests. Not yet plugged into the player or Game View. |
| 13 | [Editor in the app](editor-integration.md) | The Game workspace in `ui-egui`, the three windows on desktop and in the browser, commands and schemas. | In review (merged from `game/editor-app`): the Game workspace with Scene Editor, GameObject Editor and Game View, each in its own window on one session; 29 `game.*` commands with schemas. |
| 14 | [Brickyard (brick-breaker)](games/brickyard.md) | `games/brickyard`: brick-breaker with parametric CAD paddle, ball and bricks. | Playable: title, 3 levels, clay/steel/glass bricks, score, lives and HUD in the standalone player (web and headless); at `/game/play/brickyard/`. |
| 15 | [Iron Tread (tank combat)](games/iron-tread.md) | `games/iron-tread`: first-person tank combat with full CAD tanks. | In review, playable in the native and web players: drive the CAD heavy tank on its own joints against TypeScript-AI enemy waves; at `/game/play/iron-tread/`. |
| 16 | [Foundry Front (RTS)](games/foundry-front.md) | `games/foundry-front`: real-time strategy where every factory runs an ERP. | Playable first slice: box-select, move, harvest, attack, build; unit BOMs from CAD assembly trees and factories running `game-erp` work orders; at `/game/play/foundry-front/`. |

## Conventions

- Newest progress entries go at the top of a page's log, dated (`2027-01-01`). Each says what landed (commit), what was checked and what is next.
- Link related pages by relative path, so the wiki reads on GitHub and in the repository.
- A page's **Status** is one line: not started, in progress, in review, integrated, or blocked (and on what).
