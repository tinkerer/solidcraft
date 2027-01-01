# SolidCraft Game Engine wiki

The plan is [GameEngine.md](../../../GameEngine.md). Each workstream keeps its page here: status, design, API, a dated progress log and what it needs from others.

| # | Page | Scope | Status |
|---|---|---|---|
| 0 | [Integration](integration.md) | `feat/game-engine`: Play mode merged onto current upstream, every workstream merged, CI, and deploys to the live site's `/game/`. | not started |
| 1 | [Core model and world](core.md) | `crates/game-core`: objects, components, scenes, prefabs, the fixed-step world, input actions. | in review (`game/core`) |
| 2 | [Logic Graphs](logic-graphs.md) | `crates/game-logic`: visual behaviour graphs, their node library, type checks and interpreter. | not started |
| 3 | [TypeScript and Rust behaviours](scripting.md) | `crates/game-script`: TypeScript behaviours on the embedded runtime, Rust behaviours, the typed game API. | in progress |
| 4 | [Material engine](materials.md) | `crates/game-material`: physical + PBR materials, UV mapping, texture sets, shader graphs to WGSL. | not started |
| 5 | [Game renderer](rendering.md) | `crates/game-render`: wgpu renderer for game scenes, native, WebGPU and WebGL2. | in progress |
| 6 | [Shared session and windows](session.md) | `crates/game-session`: one session for Scene Editor, GameObject Editor and Game View windows. | not started |
| 7 | [Editor panels](editor.md) | `crates/game-editor`: hierarchy, inspector, Logic Graph canvas, material editor, gizmos, Game View panel. | in review |
| 8 | [Build pipeline](build.md) | `crates/game-build` and `solidcraft-cli game build`: bake CAD, pack `.scgame`, emit native and web players. | not started |
| 9 | [Standalone player](player.md) | `apps/solidcraft-player`: runs a built game natively (winit + wgpu) and on the web (wasm). | in review |
| 10 | [ERP economy](erp.md) | `crates/game-erp`: BOMs from assemblies, inventory, work orders, routings, factory simulation. | not started |
| 11 | [CAD assets for the games](cad-assets.md) | `games/*/models`: the real CAD designs (tanks, paddles, factories) built with SolidCraft itself. | v0 done: 15 designs built and checked |
| 12 | [Physics bridge](physics.md) | `crates/game-physics`: game-core components on the Play-mode physics crate. | not started |
| 13 | [Editor in the app](editor-integration.md) | The Game workspace in `ui-egui`, the three windows on desktop and in the browser, commands and schemas. | not started |
| 14 | [Brickyard (brick-breaker)](games/brickyard.md) | `games/brickyard`: brick-breaker with parametric CAD paddle, ball and bricks. | not started |
| 15 | [Iron Tread (tank combat)](games/iron-tread.md) | `games/iron-tread`: first-person tank combat with full CAD tanks. | not started |
| 16 | [Foundry Front (RTS)](games/foundry-front.md) | `games/foundry-front`: real-time strategy where every factory runs an ERP. | not started |

## Conventions

- Newest progress entries go at the top of a page's log, dated (`2027-01-01`). Each says what landed (commit), what was checked and what is next.
- Link related pages by relative path, so the wiki reads on GitHub and in the repository.
- A page's **Status** is one line: not started, in progress, in review, integrated, or blocked (and on what).
