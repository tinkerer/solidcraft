# Iron Tread (tank combat)

Workstream 15 of [GameEngine.md](../../../../GameEngine.md) · [wiki home](../Home.md)

`games/iron-tread`: tank combat in a walled arena, with full CAD tanks.

## Status

In review (2027-01-01, branch `game/iron-tread`): playable in the native and web players. You drive the CAD heavy tank, and the turret, gun and every road wheel turn on the assembly's own joints. You fight waves of enemy tanks that have a TypeScript AI. The game has shells, hits, damage, score, a chase camera and a gunner's sight. The game itself does not need the physics bridge; the player changes it needs are in separate commits.

On branch `game/physics-games` (2027-01-01) the game runs on the [physics bridge](../physics.md). Tanks drive through the vehicle helper, and their turrets, guns and road wheels turn on joint motors. Shells are physics bodies whose collisions report the hits. The obstacles and arena are static colliders, and tanks push loose supply crates about. The kinematic code is still there behind the scripts' `physics: false` property. See [Physics](#physics).

## How to play

| Input | Does |
|---|---|
| **W / S** (or Up / Down, pad triggers) | throttle forward and back (9 m/s top speed, 4 m/s reverse) |
| **A / D** (or Left / Right, left stick) | steer; a tracked hull turns on the spot at a standstill |
| **Q / E** (right stick), or the **mouse** | turn the turret (0.7 rad/s). Once the mouse has moved, moving the pointer away from the middle of the view turns the turret and raises or lowers the gun |
| **R / F** | raise or lower the gun, inside the CAD joint's limits (−8° to +20°) |
| **Space** (left mouse button, pad south) | fire, when loaded (2.2 s reload) |
| **C** (pad north) | switch between the chase camera and the gunner's sight |
| **Enter** (pad start) | after a knock-out, start again (Space also works after 2 s) |

- **Goal.** Knock out each wave of desert-camouflaged enemy tanks. A kill scores 100 times the wave number.
  - When a wave is cleared, the next wave rolls in 3 s later from the spawn points farthest from you: 2, 3, 3, 4, 4, then 5 tanks.
  - From wave 3, every second enemy is a heavy tank.
- **Armour.**
  - Your heavy tank takes 300 damage. A light enemy takes 120 and a heavy enemy 220.
  - A shell does 45 (light gun) or 60 (heavy gun) damage, plus 0 to 15.
- **Text** (where the player has the runtime workstream's text overlay): score, kills, wave, armour and the key help, sent as `hud` messages. Other players ignore them.
- **Shells** leave the muzzle at 170 m/s (the heavy gun) or 150 m/s (the light gun), plus the tank's own speed, and drop under gravity, so aim high at long range.
- **Gauges** in the top left of the view:
  - green: armour left;
  - amber: reload;
  - pale: score, one notch per kill.
- **Cover.**
  - Bunkers and boulders stop shells, and the AI cannot see you through them.
  - Tank traps are low: shells fly over them, but tanks cannot drive through them.

## Design

### Files

```
games/iron-tread/
  game.json            scene "arena", prefabs Player tank, Light tank, Heavy tank, Shell, Blast (generated)
  materials/*.json     16 game materials: camo paints, gun steel, rubber, concrete, granite, ... (generated)
  models/*.sc          the CAD: heavy-tank, light-tank, bunker, boulder, tank-trap (cad-assets),
                       and new here: shell, blast, arena, bar
  scripts/tank.ts      one tank: drive, joints, fire, AI, the player's camera and gauges
  scripts/shell.ts     a shell's flight and ray test, and the blast
  scripts/rules.ts     waves, score, game over and restart
games/tools/iron_tread_game.py   writes game.json and materials/ (--check: fails if stale)
games/tools/iron_tread.py        the CAD generator (shell, blast, arena and bar added)
```

`game.json` is generated because each tank is a rig of about 40 objects whose pivots must sit
exactly on the CAD joints. The generator reads each joint's origin and axis from
`models/manifest.json`, which [cad-assets](../cad-assets.md) writes from the designs. If a joint moves in
`tanks.py`, rebuild the models and run the generator, and the rigs follow.

### The tank rig: CAD joints as scene pivots

The build bakes every part of an assembly in the design's frame (`keep_joints: true`, one
`part` per object). A part turns about its joint when its mesh object hangs under a pivot
object placed at the joint origin, with the mesh at minus that origin:

```
Player tank (root: behaviour tank.ts, kinematic body, box collider; tags tank, player)
├─ Hull                   cad Hull:1      camo-forest
├─ Track L / Track R      cad Track L:1   track-steel   (rigid to the hull)
├─ Turret pivot           at the "Turret yaw" origin; tank.ts turns it about +Z
│  ├─ Turret              cad Turret:1 at −origin
│  └─ Gun pivot           at the "Gun pitch" origin; turned about −Y (positive raises the muzzle)
│     ├─ Gun              cad Gun:1 at −origin   gun-steel
│     └─ Muzzle           marker at the barrel's end (the design's front face)
├─ Sprocket L pivot ─ Sprocket L     cad Sprocket L:1  track-steel
├─ Idler L pivot ─ Idler L ...
└─ Road wheel L1..L6 pivot ─ Road wheel L1..L6   cad Road wheel L1:1  tyre-rubber
```

`tank.ts` finds its rig objects through the root's `prefab_instance` link, which maps prefab
keys to scene ids. The keys are in the behaviour's `rig` property. This works the same for
tanks placed in the scene and for tanks spawned by the rules. The gun's limits are the CAD
joint's limits (`gun_min` and `gun_max`, in radians).

**Running gear.** Each side's track speed is the hull speed minus or plus the turn rate times half
the track width. Every wheel on that side turns at track speed divided by its radius. For road wheels the
radius is the wheel centre's height above the ground, less the track. Sprockets and idlers take
the CAD motion links' ratios, so the whole running gear turns as the assembly's
links say.

### Physics

With `physics: true` on `tank.ts` and `shell.ts` (the default in `game.json`), the rig above becomes a physics mechanism. The [player](../player.md) adds the physics system because the game has rigid bodies:

- **Bodies.**
  - The tank's root is a dynamic body with the hull's and tracks' mass from the manifest, and a `Hull collider` box.
  - Each pivot (turret, gun, sprockets, idlers, road wheels) is a dynamic body with a [scene joint](../physics.md#scene-joints) taken from the CAD joint: `Turret yaw` about +Z, `Gun pitch` about −Y with the CAD limits, and the wheels about +Y.
  - The turret and gun get box colliders (`Turret collider`, `Barrel collider`): the same boxes the kinematic hit test uses.
- **Driving.** The root carries a `vehicle` component (tracked). Its fields:
  - `left` and `right` are the sprocket, idler and road-wheel joints, so the running gear turns on joint motors;
  - `force` and `torque` come from the tank's mass (10 N/kg push, 20 N·m/kg turn);
  - `max_speed`, `reverse_speed` and `max_turn_rate` close the loop on speed;
  - `grip` 0.8 cancels sideways sliding.

  `tank.ts` sends `physics.drive(self, throttle, -steer)` when its controls change, and reads back speed and yaw from the transform. The hull's place, its bumps into obstacles and crates and its speed on slopes are all the solver's. The wheels do not carry the hull: the hull box slides on the ground on its own friction, and the wheels turn with the tracks (see the [physics page](../physics.md#player-and-games) for why).
- **Turret and gun.** `tank.ts` drives the `Turret yaw` and `Gun pitch` joints with `physics.driveJoint` at the same rates as before, and reads their angles back from the pivots. The joint's limit stops the gun. A knocked-out tank holds its gun at the bottom of its travel with `physics.holdJoint`.
- **Shells.** A shell is spawned 0.8 m ahead of the muzzle, then turned into a 20 kg dynamic body with the muzzle velocity plus the tank's velocity, and a 6 cm sphere collider. The solver runs it with CCD, and gravity is the scene's. `shell.ts` answers `onCollision`: it ignores its own tank, sends `hit` to the struck tank (found from any of the rig's objects through `prefab_instance`), broadcasts `shell_hit` with the struck object and the impulse, spawns a `Blast` and despawns. The shell's impulse also shoves what it hits.
- **Obstacles.** Bunkers and boulders are static bodies with `from_cad` colliders, built from the bake. The arena's slab and four walls are box colliders under a static body.
- **Supply crates.** Five stacks of 1.2 m pine crates (`models/crate.sc`, a new design; 250 kg each), dynamic boxes. Tanks shove them and shells knock them about.
- **Timing.** Scripts run before physics, so a collision reaches `shell.ts` one step after it happens.

### Movement (kinematic, `physics: false`)

[Physics](../physics.md) had not started when this was written, so the hull moves kinematically
in TypeScript:
- Speed follows the throttle with acceleration and braking, and steering slows at speed.
- The hull pushes itself out of obstacle circles, other tanks and the arena wall, and loses speed when it touches them.
- The root carries a kinematic `rigid_body` and a box `collider`, so the physics bridge can take the hull over later with the same prefab. A kinematic body still pushes dynamic ones.

### Shells and hits (ray tests, `physics: false`)

`tank.ts` fires by spawning the `Shell` prefab at the muzzle:
- `velocity` is along the barrel: the muzzle speed plus the tank's velocity.
- `shooter`, `team` and `damage` are also set as behaviour properties.

Each step `shell.ts` does the following:
1. Applies gravity and moves the shell.
2. Tests the segment it just flew, so a fast shell cannot skip through a thin plate, against:
   - every nearby tank's hull box and turret box (the `hull_box` and `turret_box` properties, in the tank's frame);
   - every obstacle's box (the CAD bounding box from the manifest, in the obstacle's frame);
   - the ground and the wall.
3. Takes the nearest hit. On a tank of the other side it sends that tank `hit {damage, team, shooter}`.
4. Whatever it hit, it spawns a `Blast`, broadcasts `shell_hit`, and despawns. A shell that hits nothing despawns after 4 s.

The `Blast` uses the same module with `kind: "blast"`. It grows to `size` metres over `life` seconds,
then goes. The muzzle flash is a small, short blast.

### Damage, knock-outs and score

- **Knock-out.** When `hit` brings a tank's armour to 0 or below:
  - its hull, turret and gun switch to the `burnt` material (`setComponent`);
  - the gun drops to its lower stop, and a large blast goes off;
  - it sends `knocked_out` to the `Rules` object and broadcasts `tank_destroyed`;
  - an enemy wreck despawns after 5 s.
- **Properties for other scripts.** `dead` and `armour` are behaviour properties, so other scripts read them with `getProperty`.
- **`rules.ts`** does the following:
  - counts kills and the score;
  - starts the next wave when no living enemy is left;
  - on the player's knock-out, enters the `over` phase and broadcasts `game_over`;
  - on restart, despawns every enemy and shell, sends `respawn` to the player tank, and spawns wave 1 again;
  - after each change, broadcasts `score {score, kills, wave, phase}` and sets the score gauge.

### The enemy AI (TypeScript, in tank.ts)

- **Patrol.** It drives to random waypoints in the open, chosen with the seeded `random` and at least 8 m from any obstacle. On the way the turret sweeps.
- **Detect.** It sees the player within `sight` (90 m) when the line to the player is not blocked by a bunker or a boulder. Tank traps are too low to block it. It engages within `engage` (70 m), or at once after being hit.
- **Engage.** It closes to `standoff` (35 m), backs off when too close, and otherwise circles the target.
  - It looks ahead and steers round obstacles and away from the wall.
- **Aim by the joints, with lead.**
  1. The target's velocity is smoothed from its motion.
  2. The intercept time is refined three times: time = distance to the aim point / muzzle speed.
  3. The turret's goal angle is the bearing to the aim point, relative to the hull. The gun's goal is the low ballistic solution `atan((v² − √(v⁴ − g(g x² + 2 y v²))) / (g x))`.
  4. Both joints slew at their own rates, as the player's do.
  5. It fires when both are within `aim_tolerance` and it has a clear line.
  6. After each shot, a random error of ±`accuracy` rad is drawn, so it does not hit every time.

### Cameras

There is one `Camera` object, moved each step by the player tank's behaviour. The gauges are its children, so they stay
in view in both modes.
- **Chase**: 16 m behind and 6.5 m above the tank, following the turret's direction and eased in, looking at a point 10 m ahead of the tank.
- **Gunner**: at the sight beside the mantlet (0.55 m left of and 0.45 m above the bore, in the turret's frame), looking down the barrel. This is the first-person view.

### Materials ([materials](../materials.md))

| Id | CAD material | Look |
|---|---|---|
| `camo-forest` | Steel | the player: procedural 4-colour `camo` texture (greens, browns), box UVs 4 m |
| `camo-desert` | Steel | enemies: sand and earth `camo`, so friend and foe read apart |
| `gun-steel` | Steel | brushed dark metal |
| `track-steel` | Steel | grimy cast steel (noise) |
| `tyre-rubber` | Rubber | black rubber with a grain normal map |
| `shell-brass` | Steel | brass with an orange tracer glow (emission) |
| `blast-fire` | Default | glowing orange, alpha-blended |
| `burnt` | Steel | soot-black (knocked-out tanks) |
| `arena-concrete`, `bunker-concrete` | Concrete | grainy concrete |
| `granite` | Granite | speckled grey |
| `trap-steel` | Steel | rust |
| `hud-armour`, `hud-reload`, `hud-score` | ABS Plastic | flat glowing gauge colours |

The phase-1 flat renderer in the player does not read material files yet. It gives each material id a
stable palette colour, so the screenshots show flat colours, not camouflage. When game-render
is plugged into the player, these files drive the look unchanged.

## API

Messages, for anything that wants to follow the game (the Game View console, a HUD, tests):

| Message | To | Data |
|---|---|---|
| `fired` | everyone | `{team, id}` |
| `shell_hit` | everyone | `{target: id or null, team, shooter, at: [x, y, z]}` |
| `hit` | the tank hit | `{damage, team, shooter}` |
| `knocked_out` | `Rules` | `{team, id, name, by}` |
| `tank_destroyed` | everyone | the same |
| `score` | everyone | `{score, kills, wave, phase}` |
| `wave` | everyone | `{wave, tanks}` |
| `game_over` | everyone | `{score, wave}` |
| `respawn` | the player tank | `{at: [x, y, yaw]}` |

The tank behaviour's properties, which the generator writes and an inspector can edit:
- `control` (`player`/`ai`) and `team`;
- `max_speed`, `reverse_speed`, `accel`, `turn_rate`, `turret_rate` and `pitch_rate`;
- `muzzle_speed`, `reload`, `armour` and `damage`;
- `gun_min` and `gun_max`;
- `radius`, `hull_box`, `turret_box` and `track_half`;
- `rig` (prefab keys);
- AI only: `sight`, `engage`, `standoff`, `aim_tolerance` and `accuracy`.

## How to try it

```sh
# From a checkout of game/iron-tread (or feat/game-engine once merged).
python3 games/tools/iron_tread_game.py --check          # game.json and materials are current

# Headless: the three Iron Tread tests (drive, turret, gun, camera, fire; a kill that scores;
# enemies that find the player, lead and hit it)
cargo test -p solidcraft-player iron_tread

# Build and play natively
solidcraft-cli game build games/iron-tread --target bundle --out /tmp/iron-tread
cargo run -p solidcraft-player --release -- /tmp/iron-tread/game.scgame
cargo run -p solidcraft-player -- /tmp/iron-tread/game.scgame --headless --frames 240 --hold key:W@0..200 --hold key:Space@100..102

# Web: build the web player from this branch, then the game beside it
(cd apps/solidcraft-player && trunk build --release --dist /tmp/player-web)
solidcraft-cli game build games/iron-tread --target web --player /tmp/player-web --out /tmp/iron-tread-web
python3 -m http.server 8790 -d /tmp/iron-tread-web       # http://127.0.0.1:8790/
```

On this VM the web build is deployed at <http://127.0.0.1:3088/game/play/iron-tread/> (public:
`https://propanes-vm-sc.myworkbench.ai/game/play/iron-tread/`, behind Workbench sign-in). Click
the canvas once so it has the keyboard.

## Progress log

### 2027-01-01

- **CAD.** Four new designs, built and checked by `build_models.py` like the rest: `shell` (120 mm round), `blast` (1 m sphere), `arena` (160 × 160 m apron with a 2 m wall) and `bar` (gauge bar).
- **Game.** `game.json`, 16 materials, and the generator `iron_tread_game.py`. The scripts `tank.ts`, `shell.ts` and `rules.ts`.
  - The game steps at 30 Hz (`fixed_dt` 1/30). Each step, each TypeScript module runs in a fresh QuickJS context. That costs about 1 to 2 ms per module natively and several times that in the browser. At 60 Hz the web build fell into the player's catch-up limit (7 steps a frame, 5 fps in headless Chromium). At 30 Hz it keeps up better. Merging all three scripts into one file saved about 15 %. That was not worth losing the separate files, so the files stay separate.
  - Enemies spread their shots by `accuracy` 0.03 rad (0.02 for heavies), and hold their first shot for 3 s. With tighter aim a human player lasted under 30 s.
  - Rules and the player's tank send `hud` text slots (`a_score`, `b_armour`, `c_status`) for players that have a text overlay.
- **Player.** In separate commits, so the integrator can take them or the runtime workstream's equivalents:
  - a `TypeScriptProvider` runs `scripts/*.ts` with `solidcraft-game-script` in `default_providers()`. On the web it gets a `performance.now()` clock.
  - The pointer is also fed as the axes `pointer:x` and `pointer:y`, so an input map can bind it.
  - Several bakes of one design (one per `part`) merge into one model. Before this, only the last bake of a design was drawn. A rigid group part, such as `Track L`, bakes under the name of the part it is fixed to (`Hull:1`), so same-path parts merge their triangles by face name.
  - `index.html` has an import map that supplies `env.__rquickjs_host_now_us`. The QuickJS wasm shim imports it, and without it the wasm module does not instantiate, so the page stays on "Loading…".
- **Checked.** Three Iron Tread tests in `apps/solidcraft-player/src/tests.rs` play the real `game.json` and scripts headless:
  - driving, wheel spin, turret, gun, steering, camera switch, firing and the shell landing;
  - a kill that scores;
  - enemies that find a still player, fire and wear down its armour.

  The tests count steps in game seconds (`secs`), so they do not depend on `fixed_dt`.
- **Seen in the browser.** The web build ran in headless Chromium with the WebGL backend. It showed the heavy tank with its hull, tracks and road wheels, the enemies and the obstacles. It was driven with W, A and Q, and fired with Space. The reload gauge emptied and refilled, C switched to the gunner's sight, and enemy fire wore the armour gauge down to a knock-out (burnt paint).
- **Next.** Hand the hull to game-physics once the bridge has a vehicle helper (joint motors on the sprockets, contacts from the CAD colliders). Use game-render in the player so the camo materials show. Use the runtime workstream's TypeScript provider when it lands, and drop this branch's.

### 2027-01-01 (physics)

- On branch `game/physics-games`, the tanks, shells, obstacles and crates run on the physics bridge, as described under [Physics](#physics).
- Added `models/crate.sc` and the `crate-pine` material.
- The turret and gun colliders are now boxes, so a shell hits them without a bake.
- `iron_tread_drives_turns_the_turret_and_fires` now checks the same driving, turret, gun and firing under physics, with looser tolerances.
- New test `iron_tread_shells_collide_and_tanks_push_crates`: a shell's collision names the crate it hit, and the tank shoves a stack aside.

## Needs from others

- **[scripting](../scripting.md) and [player](../player.md): broadcast messages from scripts are lost in the player.**
  - The cause: `ScriptSystem::gather` moves its cursor to the end of `world.events()` *before* its hooks run. The player drains the events after every step. So a message a script broadcasts in step N is gone before step N+1's gather, and no behaviour ever receives it. Targeted messages are not affected, because they go through the system's own mailbox.
  - Iron Tread works round this by sending what the game logic needs (`knocked_out`, `hit`, `respawn`) to one object.
  - Two possible fixes, each needing a change in game-core and game-script:
    1. the player keeps each step's events in the world for one more step; or
    2. game-core adds an absolute event counter (`events_base`, advanced by `drain_events`), and `ScriptSystem` queues its own broadcasts for the next step.
  - Logic Graph messages to scripts will need the same fix.
- **[rendering](../rendering.md) and [player](../player.md)**: use `GameRenderer` in the player, so `materials/*.json` show: camo, emission on the tracers and blasts, alpha on the blast.
- **[player](../player.md)**: pointer lock on the canvas would suit mouse aiming. The web page (and game-build's fallback `index.html`) needs the `env.__rquickjs_host_now_us` import map, or any game with TypeScript behaviours hangs on load.
- **[scripting](../scripting.md)**: a QuickJS context kept across steps (or a compiled module cached per entry) would cut the per-step cost, which now limits the step rate on the web.
- ~~**[physics](../physics.md)**: a tracked-vehicle helper.~~ Done on `game/physics-games` (the vehicle helper's speed control and scene joints).

## Open questions

- Should the gunner view narrow the field of view (a sight's zoom)? The camera component's projection can be changed from a script with `setComponent`, but the renderer reads it only at the next frame.
- Tanks turn their turrets with `rotation` writes on pivot objects. When the physics bridge keeps assembly joints, should behaviours drive joints by name (`joint.drive`-like) instead?
