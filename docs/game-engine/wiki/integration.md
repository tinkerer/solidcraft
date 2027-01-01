# Integration

Workstream 0 of [GameEngine.md](../../../GameEngine.md) · [wiki home](Home.md)

`feat/game-engine`: Play mode merged onto current upstream, every workstream merged, CI, and deploys to the live site's `/game/`.

## Status

In progress: Play mode, the Play panel fix and `game/base` are merged on current upstream, pass their gates and are live at `/game/` (v0.79.0); workstream branches are not merged yet.

## Design

`feat/game-engine` is the one branch every workstream lands on. It is built in its own worktree,
`/home/azureuser/solidcraft-game`, never in the shared checkout `/home/azureuser/solidcraft`.

How it is put together, oldest first:

| Step | Commit | What it brings |
|---|---|---|
| Base | `ee84b4bc877` (`origin/sync/upstream-2027-01-01`) | Upstream `tangency-labs/solidcraft` main of 2027-01-01 merged into the fork. |
| 1 | `7ae5a3e1ec2` Merge feat/play-mode-physics onto current upstream | The fork's rigid-body Play mode and Game View ([physics](physics.md) builds on it): `crates/physics`, the `play.*` commands, `ui-egui/src/play_mode.rs`, the web collider and mass workers, the Play caches and the Play design-format pending files. |
| 2 | `ecd4541f064` Merge fix/play-panel-hint | Drops the Play panel's always-on drag and joint hint. |
| 3 | `cd94507cc44` Merge game/base | [GameEngine.md](../../../GameEngine.md), this wiki and the `game-*` crate skeletons with `game-core` v0 ([core](core.md)). |
| next | one merge per workstream branch | `game/<workstream>` branches, as their pages say they are ready. |

### What the Play merge had to adapt

The Play branch was based about 33k upstream commits back. 23 files conflicted; the rule was to
keep upstream's current structure and re-apply what Play needs on top of it:

- **Browser compute worker wire** (`apps/solidcraft-web/src/compute_protocol.rs`): upstream took
  frame kinds 12 and 13 for gear previews, so Play's `Collider`, `ColliderReady`, `Mass` and
  `MassReady` are kinds 14 to 17. The worker became asynchronous for Play's cache (the browser's
  private file system); it answers gear previews as well.
- **Navigation** (`ui-egui/src/navigation.rs`): preferences moved under
  `preferences.navigation`. In the Game View the wheel zooms toward the Play world's collision
  surface (`Session::play_hit`); elsewhere upstream's `surface_under` pick is kept.
- **Viewport** (`ui-egui/src/viewport.rs`): upstream now locks the appearance cache in a scope,
  so Play's textured surfaces are kept as an `Arc` and shared out of it. The Game View keeps its
  own level of detail, no silhouettes, no picking, and returns before CAD interaction.
- **Shader** (`viewport-gpu/shaders/viewport.wgsl`): upstream took bit 3 of `sky.w` for the
  classic look, so the Game View's mapped surfaces use bit 4 (`surface_uv`). A mapped colour,
  roughness, metalness and normal feed upstream's dark-metal and brushed-metal shading.
- **Joint markers** (`ui-egui/src/dialogs_assembly.rs`): upstream passes the frames markers are
  drawn at, and keeps a provisional size cache; both now key on session and revision.
- **`motion.simulate`**: one `run_document` serves the simulation, upstream's joint-settings report
  and Play, and no longer copies the design when nothing was moved.
- **Ribbon**: the sections moved to `engine::ribbon`; `play.start` and `play.stop` are in
  ASSEMBLE › MOTION there.
- **wasm**: upstream now needs `Session: Sync` in the browser (it shares it with worker pools).
  Play's worker reply channels sit behind a `Mutex`.
- **Script export** (`engine/src/cmd/script.rs`): Play's derived caches on `Document` are listed
  as non-scripted fields.
- **Docs**: the `samples.json` hosting note moved with upstream's web section to the install
  reference; `physics` joins layer L1 in `docs/architecture.md`.
- `Cargo.lock` was taken from upstream and re-resolved by cargo (`rapier3d` 0.36.1,
  `parry3d` 0.31.1, `nalgebra` 0.35.0, as on the Play branch).

## API

Nothing of its own: this page tracks the branch. The Play commands are documented in
[`docs/play-mode.md`](../../play-mode.md); the game API in [core](core.md).

## How to try it

The live build is at <https://propanes-vm-sc.myworkbench.ai/game/> (on the VM,
<http://127.0.0.1:3088/game/>). The root site is not touched by it.

- Open the Play sample: <https://propanes-vm-sc.myworkbench.ai/game/?open=/models/falling-shapes.sc>,
  then ASSEMBLE › MOTION › Play.
- Append `&webgl` to force WebGL2 instead of WebGPU.

### Deploy recipe

Run from the integration worktree. Builds on this VM are serialised by the `cargo` wrapper
(`~/.cargo/bin/cargo` takes `/tmp/solidcraft-cargo.lock`), so a build may wait for others.

```sh
export PATH=$HOME/.cargo/bin:$PATH
export CARGO_TARGET_DIR=/home/azureuser/solidcraft/target
cd /home/azureuser/solidcraft-game/apps/solidcraft-web
# The web-release profile and wasm-opt come from index.html; the post-build hook writes sw.js.
trunk build --release --public-url ./ --dist /home/azureuser/sc-dist/game
# Publish under /game/ only: the root site (dist/web itself) is left as it is.
rsync -a --delete /home/azureuser/sc-dist/game/ /home/azureuser/solidcraft/dist/web/game/
curl -sI http://127.0.0.1:3088/game/ | head -1
```

`packaging/propanes/serve.mjs` already serves every directory under `dist/web`, so no server
change or restart is needed. The designs under `dist/web/models/` are shared with the root site
and open from `/game/` with `?open=/models/<name>.sc`.

## Progress log

### 2027-01-01

- Resolved the 23 conflicts of the Play merge on current upstream and committed it
  (`7ae5a3e1ec2`), then merged `fix/play-panel-hint` (`ecd4541f064`) and `game/base`
  (`cd94507cc44`).
- Checked: `cargo check` of `solidcraft-physics`, `solidcraft-engine` and `solidcraft-ui-egui`
  (native) and `solidcraft-web` (`wasm32-unknown-unknown`) build with no errors and no new
  warnings (the wasm build has upstream's own dead-code warnings only).
- Gates on the merged tree (`da260340902`), all passing:
  - `cargo clippy -p solidcraft-physics -p solidcraft-engine -p solidcraft-ui-egui --all-targets -- -D warnings`
  - `cargo test -p solidcraft-physics`: 19 passed.
  - `cargo test -p solidcraft-engine --lib play`: 145 passed.
  - `cargo test -p solidcraft-ui-egui --lib play_mode`: 6 passed; `-- home::tests joint_glyph`: 94 passed.
  - `cargo test -p solidcraft-game-core`: 6 passed.
  - `cargo xtask layers` (87 crates, no violations), `cargo xtask lists`, `cargo xtask licences --check`.
- Not a gate: `cargo clippy -p solidcraft-web --target wasm32-unknown-unknown -- -D warnings` stops
  in upstream's `solidcraft-control` (`drop` of a non-`Drop` value in `auth.rs`). Upstream CI only
  runs `cargo check` for wasm, which passes.

- First deploy to `/game/`, built from `c2a17f40a1e` by the recipe above (web-release build 20 min,
  wasm-opt and the offline hook 15 min more; 282 MB wasm). The build was stopped once when the
  disk fell to 19 GB free and restarted when it was back at 75 GB.
- Checked on the VM:
  - `curl http://127.0.0.1:3088/game/`: 200, the new build (`solidcraft-web-c60379c87417a608_bg.wasm`,
    served as `application/wasm`); `/` still serves the root site's own build
    (`solidcraft-web-d9d9fa8ff77fcc6_bg.wasm`). The public URL answers the Workbench login redirect,
    as `/` does.
  - Shared Playwright browser, `/game/?webgl`: the Start page of v0.79.0 with the Falling Shapes and
    Concave Shapes samples.
  - `/game/?webgl&open=/models/falling-shapes.sc`: the design opens; `play.start` (through
    `window.solidcraft.execute`) plays 9 bodies, the shapes land in the walled tray, the Play panel
    shows Pause, Restart, Stop, Game View and Contact pressure without the old hint;
    `play.view {game: true}` shows the Game View with its camera note; `play.stop` stops it.

## Needs from others

- Workstream branches: push `game/<name>` with your page's Status saying it is ready to merge,
  and keep changes to shared files (root `Cargo.toml`, `xtask/src/layers.rs`, `Home.md`) small
  and additive, so merges stay mechanical.
- Disk: a web-release build needs tens of GB; builds stop under 40 GB free. Please clear target
  directories you no longer need (only your own).
- Anything that must run in the browser: `cargo check -p <crate> --target wasm32-unknown-unknown`
  before asking for a merge. In the browser a `Session` must stay `Sync`.

## Open questions

- `/game/` shares the origin, and so the browser storage, of the root site: an older root build's
  saved panel layouts show "Saved panel layouts could not be restored" on the Start page of
  `/game/`. Harmless (the data is kept), but a separate host name for the game build would avoid
  it.
- The root site's service worker controls `/` and so also sees `/game/` requests; `/game/` has
  its own `sw.js` with scope `/game/`. If a browser shows a stale `/game/`, a reload with the
  cache bypassed picks up the new build.
