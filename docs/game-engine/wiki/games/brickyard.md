# Brickyard (brick-breaker)

Workstream 14 of [GameEngine.md](../../../../GameEngine.md) · [wiki home](../Home.md)

`games/brickyard`: brick-breaker with parametric CAD paddle, ball and bricks.

## Status

Playable: the whole game (title, 3 levels, 7 designs, 2 Logic Graphs, 3 TypeScript behaviours, 9 game materials) runs in the phase-2 standalone player, in the browser at <http://127.0.0.1:3088/game/play/brickyard/> and headlessly. Keys, serving, bricks, glass shards, score, lives, levels and the HUD all work. The mouse does not move the paddle yet: the player does not feed the pointer to the input map (see Needs from others).

Physics mode (2027-01-01, branch `game/physics-games`): B (or the pad's north button) switches the ball, while it waits on the paddle, between kinematic play (the default) and a dynamic body on the [physics bridge](../physics.md). See [Physics mode](#physics-mode).

## How to play

- **Left / Right** or **A / D** (or the left stick) slide the paddle. Moving the **mouse** will put the paddle under the pointer once the player feeds the pointer to `pointer:x` (see Needs from others); today it does not.
- **Space**, the **left mouse button** or the pad's south button serves the ball. On the title, and after a game ends, the first press starts a new game and the next one serves.
- Break every brick to go to the next level. Level 3 cleared wins the game. A ball that gets past the paddle costs one of three lives.
- The bricks:

  | Brick | CAD material | Hits | Points (times the level) | When it breaks |
  |---|---|---|---|---|
  | Clay (red) | Concrete | 2 | 20 | goes |
  | Steel (grey) | Steel | 3 | 50 | goes |
  | Glass (pale blue) | Glass | 1 | 10 | shatters into 5 spinning shards |

  A hit that leaves a brick standing scores 1 point.
- The ball gets faster with every brick: 0.6, 0.7 or 0.8 m/s at the start of levels 1, 2 and 3, plus 0.012 m/s per brick, up to 1.25 m/s.
- The paddle angles the ball: from the centre it goes straight up, and from the ends up to 60 degrees off.
- Score (four digits, left), lives (three balls, right) and level (one digit, right) are read out on the table itself, as seven-segment digits made of CAD bars, and in the player's HUD at the top left (with what to press on the title and at the end).

## Design

### Files

```
games/brickyard/
  game.json              scenes title, level1, level2, level3; prefabs; input map (generated)
  models/*.sc            the CAD (games/tools/brickyard.py)
  materials/*.json       game materials, one per look (generated)
  graphs/brick.json      Logic Graph: a brick's hits, shattering, scoring (generated)
  graphs/paddle.json     Logic Graph: paddle by keys and pointer (generated)
  scripts/ball.ts        TypeScript: the ball (kinematic)
  scripts/rules.ts       TypeScript: score, lives, levels, ball speed, the display
  scripts/shard.ts       TypeScript: a flying glass shard
games/tools/brickyard_game.py   writes game.json, graphs/ and materials/ (--check: fails if stale)
games/tools/brickyard_check.py  plays the built bundle headlessly in solidcraft-player and checks the rules
```

`game.json` is generated because it is long (the level scenes hold every brick, and every digit holds 7 segments), and because layouts, sizes and scores must agree between scenes, prefabs and graphs. To change a layout, a score or a hit count, edit `LAYOUTS` or `BRICKS` in `brickyard_game.py` and run it. The scripts are written by hand; the numbers they share with the generator (arena, paddle and brick sizes) are named at the top of both.

### The CAD

Everything on the table is a SolidCraft design, built headlessly by `games/tools/build_models.py` (see [cad-assets](../cad-assets.md)). This workstream added four designs to the ones the CAD assets workstream made (paddle, ball, brick, arena):

| Design | What | Material | Mass |
|---|---|---|---|
| `brick-steel.sc` | the brick outline (parametric `BL BW BH BC`) in Steel | Steel | 222 g |
| `brick-glass.sc` | the same in Glass | Glass | 71 g |
| `glass-shard.sc` | an uneven triangular splinter, 4 mm thick | Glass | 1 g |
| `segment.sc` | one bar of a seven-segment digit, 36 x 8 x 4 mm, chamfered ends | ABS Plastic | 1 g |

The three bricks share one generator (`_brick` in `brickyard.py`), so they have the same size and collide the same way. The CAD material is what tells them apart. It sets the brick's weight in the bake, its colour in the design, and which game material and hit count the prefab gives it.

### Scenes

- **title**: the arena, paddle, ball, score, lives and level, and a legend: one brick of each kind with its hit count written under it. Launch clears the legend, places `Layout 1` and starts level 1.
- **level1**, **level2**, **level3**: the same table with that level's bricks. Each can be started on its own (`--scene level2`, or a `player.json` with `"scene"`).

A behaviour cannot change scenes yet (the TypeScript API has no `loadScene`). So the rules go from level to level inside the running scene: the `Layout 1`, `Layout 2` and `Layout 3` prefabs hold each level's bricks as nested brick prefabs, and the rules spawn the next one. The level scenes are built from the same layouts, so the two are always the same.

Axes: +Z up, the arena on the XY plane (inside ±0.4 m in X, back wall at +0.5 m in Y), the paddle at Y = −0.42 m on the open side. The camera stands behind the paddle (0, −0.75, 1.0) and looks down the table (turned 0.656 rad about X, 0.9 rad field of view).

### Prefabs

| Prefab | Components |
|---|---|
| Clay brick, Steel brick, Glass brick | `cad_model` (its design), `material`, `collider` from CAD, static `rigid_body`, the `brick` graph with properties `hits`, `points`, `shards`, `struck` |
| Paddle | `cad_model` paddle, `material` paddle-aluminium, `collider` from CAD, kinematic `rigid_body`, the `paddle` graph (`speed` 0.9 m/s, `limit` 0.34 m, `pointer_span` 1.4 m) |
| Ball | `cad_model` ball, `material` ball-bearing, sphere `collider` (restitution 1, friction 0), kinematic `rigid_body`, `scripts/ball.ts` (`speed`, `radius`) |
| Glass shard | `cad_model` glass-shard, `material` glass-shard, `scripts/shard.ts` (`life` 0.9 s) |
| Layout 1, 2, 3 | a root (tag `layout`) with one nested brick prefab per brick |

The ball and paddle are kinematic. That way the game does not depend on the physics bridge, and it will not fight physics once the bridge arrives: a kinematic body is moved by its behaviour and still pushes dynamic bodies.

### Behaviours

**Brick** (`graphs/brick.json`, a Logic Graph, 25 nodes):

1. Every step, it reads its own `struck` property, which is the number of hits the ball reported.
2. When `struck` is above 0, it takes that off its `hits` variable. The `hits` variable starts at the behaviour property `hits`, so the same graph serves every kind. It then sets `struck` back to 0.
3. If hits are left, it sends `brick_dented` with the hits left.
4. If none are left, it runs once (Only once):
   - it repeats `shards` times: create a `Glass shard` at its scene position plus a small random offset, turned at random (0 for clay and steel, 5 for glass);
   - it sends `brick_broken` with its `points`;
   - it removes itself.

**Paddle** (`graphs/paddle.json`, a Logic Graph, 30 nodes). Every step:

1. It moves along X by the `move` action × `speed` × step seconds.
2. It places itself back between −`limit` and `limit`.
3. If the `aim` action (the pointer's X, 0..1) is held and differs from last step, it jumps under the pointer: (aim − 0.5) × `pointer_span`, kept inside the limits.

**Ball** (`scripts/ball.ts`):
- While attached, it sits on the paddle. `launch` serves it at a small random angle from the seeded stream.
- In flight it keeps the speed the rules set, and moves in sub-steps no longer than a quarter of its size, so it cannot skip through a brick.
- It reflects off the side and back walls.
- The paddle sends it off at an angle set by where it struck.
- At a brick, it is pushed out along the shallower overlap and reflected on that axis, and it adds 1 to the brick's `struck`. It hits at most one brick per sub-step and each brick once per step.
- A path closer than 20 degrees to the walls' line is steepened, so the ball never crawls sideways for ever.
- Past the paddle by 0.1 m it sends `ball_lost` and attaches again.
- It listens for `ball_reset`, and for `score` to learn the rules' phase: it serves only in `play`, so the press that starts a game on the title (or after the end) does not also serve.

**Rules** (`scripts/rules.ts`). It keeps the phase (`title`, `play`, `over`, `won`), score, lives, level and bricks broken on `self.state`.
- `brick_broken` adds points × level and raises the ball's `speed` property. On the next step, if no `brick` is left, it places the next layout and sends `ball_reset`, or after level 3 it sends `game_won`.
- `brick_dented` adds 1.
- `ball_lost` takes a life. At 0 lives it sends `game_over`.
- Launch in `title`, `over` or `won` starts a new game.
- Each change lights the digits, by switching each segment's `material` between `segment-lit` and `segment-dark` and dimming lost lives. It also broadcasts `score` `{score, lives, level, phase}`, and sends two `hud` messages for the player's HUD: slot `score` ("Score 120   Lives 2   Level 1") and slot `status` (what to press on the title, after game over and after winning; empty in play).

**Shard** (`scripts/shard.ts`): it flies out in a random direction, falls under gravity, skitters on the floor, spins about Z, and removes itself after `life`.

### Physics mode

The kinematic ball stays the default: its bounces are exact, and the game's feel (speed, angles off the paddle) is tuned in `ball.ts`. The game has had rigid bodies all along (a kinematic ball and paddle, static bricks), so the [player](../player.md) now runs the physics system for it. But kinematic and static bodies make no contacts with each other, so nothing changes in the default mode.

B swaps the ball's components with `setComponent`:
- **Physics on.** A dynamic `rigid_body` (17 g, no gravity: the table is level) and a sphere collider with no friction and no restitution of its own. The bounce then comes from the contact materials: the ball's `ball-bearing` material is CAD Steel, restitution 0.6. The bricks, paddle and walls have their own CAD materials, and the larger restitution of the two wins (the bridge's combine rule is Max).
  - The bricks and paddle now have box colliders, and the arena has box colliders for its three walls under a static body.
  - Served, the ball gets its speed with `physics.setVelocity`.
  - `onCollision` counts a hit on a brick (`struck`, which the brick's Logic Graph reads), and re-aims the ball off the paddle by where it hit, as in kinematic play.
  - Each step, `ball.ts` keeps the speed between 0.7 and 1.4 times `speed`. Without that, steel's 0.6 restitution would stall the ball. It also keeps a minimum climb angle, holds the ball on the table's plane, and detects a lost ball.
- **Physics off.** The kinematic body and the ball's own maths again.

The HUD's `mode` slot shows which mode is on.

### How the pieces talk

```
ball.ts ── brick.setProperty("struck", n+1) ──▶ brick graph
brick graph ── message brick_dented / brick_broken ──▶ rules.ts
ball.ts ── message ball_lost / ball_served ──▶ rules.ts
rules.ts ── ball.setProperty("speed") / send ball_reset (to the ball) ──▶ ball.ts
rules.ts ── world.spawn("Layout N"), setComponent(material) on digits ──▶ scene
paddle graph ── moves Paddle ◀── ball.ts reads world.find("Paddle")
```

The brick hears about a hit through a behaviour property, not a message. A message from a script to one object stays inside the script system, and a broadcast message would make every brick's graph filter by sender, which the graph library cannot compare. Properties are shared by scripts and graphs on the same object, and `object.get_property` reads them.

### Materials

`materials/*.json` are game materials ([materials](../materials.md)). Each names the CAD material of the designs that use it, so physics takes density, friction and restitution from the CAD side.

| Id | CAD material | Look |
|---|---|---|
| `clay-brick` | Concrete | red, mottled (procedural noise, box UVs) |
| `steel-brick` | Steel | brushed metal (procedural, box UVs) |
| `glass-brick`, `glass-shard` | Glass | pale blue, alpha blend, double-sided |
| `paddle-aluminium` | Aluminum | satin metal with clear coat |
| `ball-bearing` | Steel | polished metal |
| `concrete-floor` | Concrete | dark grainy concrete |
| `segment-lit`, `segment-dark` | ABS Plastic | glowing amber (emission), dark brown |

The phase-2 player's PBR renderer reads these files: red clay, grey steel, pale blue glass, amber lit segments. The phase-1 flat renderer (`?renderer=flat`) still picks each id's colour from a fixed palette.

## API

Messages (broadcast unless noted), for anything that wants to follow the game:

| Message | From | Data |
|---|---|---|
| `score` | rules | `{score, lives, level, phase}` on every change |
| `hud` | rules | `{slot: "score" or "status", text}` on every change (the player's HUD) |
| `brick_broken` | brick graph | its points |
| `brick_dented` | brick graph | hits left |
| `ball_served`, `ball_lost` | ball | null |
| `game_over`, `game_won` | rules | `{score}` |
| `ball_reset` (to the ball) | rules | null |

Input actions: `move` (Right/D/stick positive, Left/A negative), `launch` (Space, mouse:left, pad:south), `aim` (`pointer:x`).

## How to try it

Play it: <http://127.0.0.1:3088/game/play/brickyard/> (the title; press Space or click to start, Space again to serve). `?game=level2.json` or `?game=level3.json` opens a level directly. If the page only says "This page's version of the app is no longer kept", a service worker from the SolidCraft app at `/` has taken the page over: open it in a fresh profile, or clear the site's service workers (see Needs from others).

```sh
# Regenerate (only after editing the generators) and check nothing is stale
python3 games/tools/brickyard_game.py --check
SOLIDCRAFT_CLI=/home/azureuser/sc-bin/solidcraft-cli python3 games/tools/build_models.py --build --only brickyard/brick-steel

# Build the web folder: bundle, player.json and the web player's files
/home/azureuser/sc-bin/solidcraft-cli-game game build games/brickyard --target web \
  --player /home/azureuser/sc-bin/player-web --out /tmp/brickyard-web

# Headless checks in the native player (4 cases: serving, scoring, game over, the paddle)
python3 games/tools/brickyard_check.py --player /home/azureuser/sc-bin/solidcraft-player \
  --bundle /tmp/brickyard-web/game.scgame

# One headless run, by hand (JSON report with events, HUD text and final positions)
/home/azureuser/sc-bin/solidcraft-player /tmp/brickyard-web/game.scgame --headless --frames 600 \
  --scene level1 --hold key:Space@5..6

# In the browser, from your own folder
python3 -m http.server 3471 -d /tmp/brickyard-web    # http://127.0.0.1:3471/

# Deploy
cp /tmp/brickyard-web/* /home/azureuser/solidcraft/dist/web/game/play/brickyard/
```

## Progress log

### 2027-01-01 (later: playable)

- The runtime agent published the phase-2 player (`sc-bin/solidcraft-player`, `sc-bin/player-web`) with the script and Logic Graph providers and a HUD. Brickyard now plays in it, unchanged apart from:
  - `rules.ts` writes score, lives, level and what to press to the HUD (`hud` messages, slots `score` and `status`);
  - `ball.ts` serves only in the `play` phase. Before, the press that started a game on the title also served the ball for one step, and the reset put it back (a stray `ball_served`).
  - `games/tools/brickyard_check.py`: four headless cases in the real player.
- Built with `solidcraft-cli-game game build games/brickyard --target web --player sc-bin/player-web` (no warnings) and deployed to `dist/web/game/play/brickyard/` with `level1.json`, `level2.json`, `level3.json`.
- Checked:
  - `brickyard_check.py` against `sc-bin/solidcraft-player`: 4 of 4 pass. The player reports the systems `rust-behaviours`, `scripts`, `logic graphs`, no unhandled behaviours, no missing models and no behaviour errors. In level 1, one serve breaks a glass brick (10 points, 5 shards spawned and removed), and the unmoved paddle loses a ball. From level 3, three lost balls give `game_over`, and the next press starts a new game at level 1. Holding A takes the paddle to its left limit (−0.34 m).
  - In Chromium (a private headless Playwright, SwiftShader WebGL, service workers blocked) at <http://127.0.0.1:3088/game/play/brickyard/>: the title shows the legend and the HUD. A click starts the game, Space serves, ArrowLeft moves the paddle, and the HUD goes from `Score 0   Lives 3` to `Score 10   Lives 2` to `Score 20   Lives 1`. The table's digits and life lamps follow. Level 3 (`?game=level3.json`) shows the steel frame, and glass shards flying from a broken brick, with `Score 30` (10 × level 3). Screenshots are in `/home/azureuser/sc-dist/brickyard-evidence/`: `web-1-title.png`, `web-2-started.png`, `web-3-left.png`, `web-4-served.png`, `web-5-after.png` and `web-level3.png`.
  - The Node stand-in still plays title to `game_won` with the changed scripts (7720 points, 146 broken, 120 dented).
  - Not run: cargo gates (this branch changes no Rust).
- Not working yet: the mouse does not move the paddle (no `pointer:x` axis from the player). The shared Playwright browser still gets the "no longer kept" page from the app's service worker at `/`.

### 2027-01-01

- Landed on `game/brickyard`:
  - the steel and glass bricks, the glass shard and the display segment, added to `brickyard.py` and built and checked with `build_models.py` (closed bodies, no interference, manifest and thumbnails);
  - `brickyard_game.py` and what it writes: `game.json` (4 scenes, 9 prefabs, input map), the brick and paddle Logic Graphs and 9 game materials;
  - `ball.ts`, `rules.ts` and `shard.ts`;
  - `games/.gitignore`, which ignores the `.scbuild` cache.
- Checked:
  - `solidcraft-cli-game game build games/brickyard --target web` loads and checks `game.json`, and bakes all 7 designs (no warnings but the missing web player).
  - The phase-1 native player (`sc-targets/trial`) loads the bundle headlessly: level1 has 90 objects and 81 draws, with 0 missing models. It reports the 119 graph and script behaviours as not run by that player.
  - The phase-1 web player in Chromium (WebGL2) draws the title (76 objects) and level 3 (108 objects, 99 draws): the table, bricks, paddle, ball, digits and lives. Screenshots: `/home/azureuser/sc-dist/brickyard-evidence/title-phase1-player.png` and `level3-phase1-player.png`.
  - Behaviours in a Node stand-in for the player (`/home/azureuser/sc-dist/brickyard-evidence/harness/`). It runs the real `scripts/*.ts` with Node's type stripping and interprets the real graph JSON with the documented semantics, and it checks every graph link, pin type, required pin and variable against the node library. Results:
    - A paddle bot driven by `key:Left`/`key:Right` and `key:Space` plays title to `game_won` in 23,232 steps (6.5 game minutes), through levels 1, 2 and 3.
    - 146 `brick_broken` and 120 `brick_dented`: exactly the clay (1 dent each) and steel (2 dents each) bricks in the three layouts.
    - The final score is 7720, and the display's digits show it.
    - A bot that never moves loses three balls and gets `game_over`.
    - `pointer:x` at 0.6 moves the paddle to 0.14 m, and at 0.95 it is clamped to 0.34 m.
  - Not run: cargo gates. This branch has no Rust changes, and the VM had under 35 GB free, so no cargo build was allowed. Keys and score were not checked in the browser, because no published player runs scripts or graphs yet.
- Next:
  - When the runtime agent's player (with game-script and game-logic providers) is published, rebuild with `--player`, deploy, and check keys and score in Chromium and headlessly.
  - Move the Node checks into a Rust test that plays a level headlessly.
  - Switch to collision events once game-physics lands.

### 2027-01-01 (physics mode)

- On branch `game/physics-games`, added physics mode (B), collider boxes for the bricks and the paddle, and box colliders for the arena walls.
- New player test `brickyard_ball_is_kinematic_by_default_and_bounces_by_its_materials_in_physics_mode`.

## Needs from others

- **[Player](../player.md)**:
  - ~~Run TypeScript and Logic Graph behaviours~~: done in the phase-2 player.
  - Feed the pointer to the input map as an axis as well as `InputState::pointer`: `set_axis("pointer:x", x)` and `pointer:y`, the names `InputBinding`'s docs already give (`web.rs` and `native.rs` set only `input.pointer` today). Then `aim` moves the paddle by mouse.
- **[Scripting](../scripting.md)**: a `world.loadScene(name)` (through `World::request_scene`) would let the rules move between the level scenes instead of spawning layouts. An `input.pointer` would let scripts read the mouse without the `pointer:x` axis.
- **[Integration](../integration.md)**: in a browser that opened the app at `/` before, the service worker on :3088 still takes over `/game/play/brickyard/` and shows "This page's version of the app is no longer kept" (seen in the shared Playwright browser on 2027-01-01, later in the day). Redeploying the app with `971b2a9c398` (network for sites beside the app) should fix that. A fresh profile plays the game.
- **[CAD assets](../cad-assets.md)**: four new Brickyard designs are in the manifest, and in `attribution/pending/game-cad-assets.md` through the generator; the table on that page does not list them yet.

## Open questions

- Should bricks be hit through `GameEvent::Collision` once physics lands? Both paths could stay, as long as the ball stays kinematic, because a physics collision between two kinematic or static bodies produces no impulse.
- The digits are 7 objects each (35 for score and level). Text or a HUD layer in the player would be cheaper. Is a HUD planned?
