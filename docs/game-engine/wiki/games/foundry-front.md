# Foundry Front (RTS)

Workstream 16 of [GameEngine.md](../../../../GameEngine.md) · [wiki home](../Home.md) · economy: [ERP](../erp.md) · models: [CAD assets](../cad-assets.md)

`games/foundry-front` and `crates/game-foundry`: a real-time strategy game where every factory runs an ERP.

## Status

Playable first slice (2027-01-01), branch `game/foundry-front`. You can select units with a box, order them to move, harvest and attack, and build harvesters and light tanks. Each unit's bill of materials comes from its CAD assembly tree. Factories run `game-erp` work orders that consume refined ore and take routing time on power-limited work centres. The HUD lists shortages. An enemy AI harvests, builds and attacks. A match is deterministic for a seed.

It runs in a web player built from this branch (the player registers the game's Rust behaviours, draws the HUD text and reads the mouse wheel). The deploy is at `/home/azureuser/solidcraft/dist/web/game/play/foundry-front/`. The runtime agent's player with TypeScript and Logic Graphs had not been published when this was written (see Notes for the integrator).

**Physics: none, on purpose** (2027-01-01). Foundry Front stays kinematic. Its units move on the RTS grid by `game-foundry`'s own maths, so that a match is deterministic for a seed and cheap with hundreds of units. Its scenes have no `rigid_body` components, so the [player](../player.md) does not add the physics system at all (it is added only for games with rigid bodies). Physics could come later for cosmetic debris; the economy and combat must stay deterministic.

## How to play

- **Camera**: WASD or the arrow keys pan. Moving the pointer to a screen edge scrolls too. Q/E, `-`/`=` or the mouse wheel zoom.
- **Select**: drag a box with the left button around your units. A click picks one unit. Hold Shift to add to the selection. A yellow ring marks each selected unit.
- **Orders** (right click):
  - on open ground: move there (a group spreads out around the point);
  - on a resource node, with harvesters selected: harvest it;
  - on an enemy unit or building, with tanks selected: attack it.
- **Build**: T orders a light tank and H orders a harvester from your factory. The factory door faces east. New harvesters go straight to the nearest node. New tanks drive 18 m out to a rally point.
- **Win** by destroying the enemy factory (red pennants, east side). You lose if yours falls.
- Tanks fire at the nearest enemy in range (38 m) on their own. They target units before buildings. A tank with an attack order fires at its target once the target is in range.

## Design

### Files

```
games/foundry-front/
  game.json              scenes "skirmish" (you against the AI) and "demo" (AI against AI); prefabs; input map
  models/*.sc            the CAD: harvester, light tank, factory, refinery, power plant, resource node (workstream 11)
                         and ground, shell, selection ring, pennant (this workstream)
  erp/<unit>.json        each unit's assembly tree for game-erp (games/tools/foundry_front_erp.py)
games/tools/foundry_front_game.py   writes game.json (--check: fails if it is stale)
crates/game-foundry/     the game: Rust behaviours on the game world
apps/solidcraft-player   registers foundry_camera and foundry_front; draws the HUD (src/hud.rs)
```

`game.json` is generated. The layout, the unit stats and the ERP rules live in `foundry_front_game.py`. Each unit prefab embeds its assembly tree from `erp/<unit>.json` in its `ff_unit` component, so the tree travels inside the `.scgame`. The build does not pack `erp/` yet.

### The game is two Rust behaviours

Speed and determinism matter more than hot reload here, and the economy is Rust (`game-erp`). So the game logic is two Rust behaviours in `crates/game-foundry` (layer L2, beside `game-script`):

- **`foundry_camera`**, on the camera. This is an orthographic camera tilted 35 degrees from straight down, looking north. It pans on the ground with `pan_x`/`pan_y` and with the pointer within 2% of an edge. Edge scrolling waits until the pointer first moves, because hosts start it at 0,0. It zooms its `half_height` between `zoom_min` (25 m) and `zoom_max` (170 m) with `zoom` and the wheel (`zoom_in_step`/`zoom_out_step`). The target stays inside `bounds`.
- **`foundry_front`**, on the Command object. It runs the whole match in a fixed order each step:
  1. **Input**: the selection box, right-click orders and the build keys. Picking turns the pointer into a ground point through the camera (`view.rs`, the same projection as the player's `FrameScene`, using `InputState::viewport` for the aspect ratio). This is display geometry, used only to find the point clicked; no CAD decision is made from it.
  2. **AI**: the enemy every `ai_period` seconds. The player's side also has an AI when `autoplay` is on (the `demo` scene).
  3. **Factories**: power sets each side's running machines. Then `Economy::step` runs to the end of the step, in integer milliseconds from the tick count: `(frame + 1) × fixed_dt_us / 1000`, never summed floats. Units that come off the line roll out of the factory door.
  4. **Units**: harvesting, driving, firing, shells in flight, pushing apart, deaths and the end of the match.
  5. **HUD**: every `hud_every` steps.

Units and buildings are ordinary scene objects. Each carries a `custom` component of kind `ff_unit` (`{side, kind, hp, radius, speed, range, damage, reload, capacity_kg, load_kg_per_s, ore_kg, power_mw, erp}`). The behaviour keeps their state (hit points, orders, cargo) and writes their transforms. Every value in that component and in the rules is hostile input: missing or odd values fall back to defaults, and numbers are clamped.

A host without the player uses `FoundrySystem`, a `game_core::System` that attaches both behaviours. The tests and the report example use it.

### From CAD to a bill of materials

Each unit's BOM comes from its own assembly tree, with exact masses:

1. `games/tools/foundry_front_erp.py` runs `assembly.mass_properties` on the saved design with `solidcraft-cli`. That command gives every component occurrence with its bodies, and each body's material, density and exact B-rep mass.
2. It folds the occurrences into a `game_erp::assembly::AssemblyNode` tree (serde form) and writes `erp/<unit>.json`:
   - the design is the root (an end unit), and each occurrence is a node under its parent occurrence;
   - a component with one body is a part with that body's material and mass;
   - a component with several bodies is a subassembly whose children are its bodies. A body named like its component becomes `<name> body` (Hull → Hull body), so the two items keep distinct ids;
   - instance names drop their side and index (`Road wheel L3:1` → `Road wheel`). Siblings that then share a name and have the same bodies merge into one node with a count (ten road wheels, two tracks);
   - all units share one factory catalog, where items are keyed by name. A name that two units use for different things is qualified by the unit (`Harvester tyre`, `Light tank tyre`);
   - masses are in grams, rounded.
3. `foundry_front_game.py` copies each tree into its unit prefab's `ff_unit.erp`.
4. When the match starts, `build_factory_catalog` runs `game_erp::assembly::build_catalog` on each tree into one catalog with two work centres:
   - **Fabrication**: a part's routing is `fab_setup_ms` plus `fab_ms_per_kg` × its mass;
   - **Assembly**: a subassembly's routing is `asm_setup_ms` plus `asm_ms_per_component` × the instances fitted.

   A part's BOM is its CAD mass of `mat-<material>` plus 10% offcuts. Each side gets its own `Economy` on that catalog.

The totals match the CAD manifest: harvester 14,157.7 kg, light tank 11,984.8 kg. When `game-build` writes `erp/<unit>.json` itself (see [erp](../erp.md#from-a-design-to-a-bom)), the script can go.

### The economy in play

- **Ordering a unit** runs `mrp::run` on a demand for one unit, due after the unit's cumulative lead time (the slowest item of each BOM level, summed). It plans against an empty inventory, so every order carries its own sub-orders and two orders can never claim the same finished hull. `Economy::firm` turns the plan into work orders: 14 for a light tank, 11 for a harvester. The planned raw-material buys have no resource node to buy from and are left unsourced, because raw material comes from the refinery.
- **Work orders** start only when their whole kit is in stock (game-erp reserves it all at once). Each operation takes its routing time on a free machine, and completion backflushes the components. When the end unit's order completes, the unit is issued out of stock and spawned at the factory door.
- **Ore**: a harvester drives to a node and loads at `load_kg_per_s` up to `capacity_kg` (6 t). It then drives to its side's nearest refinery and unloads. The refinery calls `Economy::receive` for each raw material by the assay (per kilogram of ore: 720 g steel, 180 g aluminium, 80 g rubber, 20 g glass). Nodes hold 250 t each and run dry.
- **Power**: each power plant supplies `power_mw` (14 MW). Each running machine draws `fab_mw` (4 MW) or `asm_mw` (3 MW). Before each step, machines are switched on one at a time, fabrication and assembly in turn, until the power runs out. One plant runs 2 of 3 fabrication machines and 2 of 2 assembly machines (14 of 18 MW). A centre with no power is set unstaffed (`Shifts::Cycle` with no windows), so its orders wait. The work centre's `machines` is never set to 0, which `validate` would refuse. Destroying a power plant stalls that side's factory.
- **Shortages**: the HUD adds up the kits of the released orders that cannot start, and lists the raw materials short of what is on hand. It also shows the latest `Shortage` events for raw materials.

### The HUD

The Command object publishes a `custom` component of kind `hud`: `{"text": "...", "box": [x0, y0, x1, y1] | null}`. The player's web host draws the text in a `<pre id="hud">` over the canvas and the box as the selection rectangle. The headless report prints the text. The HUD shows:

- the clock and the army sizes;
- power and the machines running;
- stock of the four raw materials, credits and ore refined;
- orders, the work orders in progress (with % done) and the number waiting for their kit;
- shortages, with needed, available and the number of orders;
- recent news (orders, completions, refinery deliveries, losses) and the key help.

HUD strings are English in Rust. The player does not link `ui-text` yet (see Open questions).

### The enemy AI

Every 2 s the AI (`ai.rs`) does the following:

1. It sends idle harvesters to one of the two nearest nodes with ore. The pick uses the world's seeded RNG, the only chance in the game.
2. It orders a harvester if it has fewer than `ai_harvesters` (2) and none is on order, or else a light tank if none is on order.
3. It sends idle tanks at any enemy unit within 70 m of its buildings.
4. Once `attack_wave` (4) tanks stand idle, it sends them at the nearest enemy building.

### Determinism

- All state lives in ordered maps and is stepped in a fixed order.
- The ERP runs on integer milliseconds from the tick count.
- Angles use `cad_geom::det` (atan2, sin, cos).
- The one random choice comes from `World::rng`.

The test `an_ai_match_is_deterministic_and_plays_out` plays 4 minutes of AI against AI twice with the same seed. It compares both economies' `checksum()` and every unit's position and hit points.

## API

```rust
use solidcraft_game_foundry::{Behaviour, FoundrySystem, system::{CAMERA, FRONT, ENTRIES}};
Behaviour::make(entry, &properties) -> Option<Behaviour>   // foundry_camera | foundry_front
behaviour.step(&mut world, me, dt) -> Result<(), GameError>
FoundrySystem::new()                                        // a game_core::System for hosts without the player
system.front() -> Option<&FoundryFront>                     // the match: entities, factories, stats, hud
report::match_report(&front, seed, frames, max_events) -> String   // markdown
economy::build_factory_catalog(&rules, &units) / Factory::{order, refine, apply_power, run_until, shortages}
view::View::{of_world, ground_at, screen_of}                // pointer <-> ground through the ortho camera
```

Engine changes this needed:

- `game_core::InputState::viewport`: the view's size in pixels, set by the hosts.
- The player's `mouse:wheel_up` / `mouse:wheel_down` bindings (a notch is a press and a release, seen by one step).
- The player's `hud` module and overlay. `headless::Report::hud`.

## How to try it

```sh
export PATH=$HOME/.cargo/bin:$PATH CARGO_TARGET_DIR=/home/azureuser/sc-targets/p2-foundry

# Play in the browser (already deployed on this VM)
python3 -m http.server 3197 -d /home/azureuser/solidcraft/dist/web/game/play/foundry-front   # http://127.0.0.1:3197/
# or http://127.0.0.1:3088/game/play/foundry-front/ once the app's service worker lets /game/ through

# Rebuild: game.json, the web player with the game's behaviours, then the game
python3 games/tools/foundry_front_game.py
(cd apps/solidcraft-player && trunk build --release --dist /home/azureuser/sc-dist/foundry-player-web)
/home/azureuser/sc-bin/solidcraft-cli-game game build games/foundry-front --target web \
    --out /home/azureuser/solidcraft/dist/web/game/play/foundry-front --player /home/azureuser/sc-dist/foundry-player-web

# Headless: 10 s with T held at frame 10 (orders a tank), printing the HUD in the JSON report
cargo run -p solidcraft-player -- /home/azureuser/solidcraft/dist/web/game/play/foundry-front/game.scgame --headless --frames 600 --hold key:T@10..12

# AI against AI, and the ERP report below
cargo run --release -p solidcraft-game-foundry --example skirmish_report -- games/foundry-front/game.json 42 10

# Tests
cargo test -p solidcraft-game-foundry

# Rebuild the unit BOMs from the CAD (needs a solidcraft-cli build)
SOLIDCRAFT_CLI=/home/azureuser/sc-bin/solidcraft-cli python3 games/tools/foundry_front_erp.py
```

## Sample ERP report from a real run

Generated by `cargo run --release -p solidcraft-game-foundry --example skirmish_report -- games/foundry-front/game.json 42 10`: the `demo` scene (the AI plays both sides), seed 42, played headless until a factory fell. Both bases start alike and their AIs make the same choices, so the numbers match until the armies meet. The report reads the player's `Economy`: the same data the HUD shows.

Seed 42, 15374 steps (4:16), winner: enemy

| | Player | Enemy |
|---|---|---|
| Harvesters built | 1 | 1 |
| Tanks built | 7 | 7 |
| Units ordered | 9 | 9 |
| Harvester trips | 23 | 23 |
| Ore refined | 138.0 t | 138.0 t |
| Work orders | 123 | 123 |
| Shots fired | 141 | 143 |
| Kills | 5 | 6 |
| Losses | 6 | 5 |
| Power (MW) | 14/18 | 14/18 |
| Economy checksum | `2444cbfb563534b5` | `a321659914d6a0b1` |

#### The HUD at the end

```
FOUNDRY FRONT  4:16
Army: 2 harvesters, 4 tanks   Enemy: 2 harvesters, 4 tanks
Power 14/18 MW  Fabrication 2/3  Assembly 2/2
Stock: Steel 28.3 t  Aluminum 6889 kg  Rubber 8438 kg  Glass 2890 kg
Credits 100000 cr  Ore refined 138.0 t
Orders: light tank x1  (9 work orders running, 4 waiting for kit)
  WO 113 Idler 0%
  WO 115 Sprocket 0%
  WO 116 Track 0%
  WO 117 Turret 0%
Shortages: none
  4:14 ordered Light tank: WO 110 + 13 sub-orders
  4:12 WO 96 completed: Light tank rolled out
  4:02 refinery: 6000 kg of ore refined
  3:56 refinery: 6000 kg of ore refined
[T] light tank  [H] harvester  drag: select  right click: move / harvest / attack  WASD, wheel: camera
```

### The player's factory

#### Bills of materials (from the CAD assembly trees)

```
Harvester x1 ea (end unit)
  Chassis x1 ea (made)
    Arm x2 ea (made)
      Steel x582.864 kg (raw)
    Cab x1 ea (made)
      Aluminum x325.834 kg (raw)
    Chassis body x1 ea (made)
      Steel x1945.629 kg (raw)
    Glass x1 ea (made)
      Glass x169.813 kg (raw)
  Collector drum x1 ea (made)
    Steel x1854.633 kg (raw)
  Harvester wheel x6 ea (made)
    Harvester tyre x6 ea (made)
      Rubber x2403.542 kg (raw)
    Hub x6 ea (made)
      Steel x4314.599 kg (raw)
  Hopper x1 ea (made)
    Steel x3976.581 kg (raw)
```

```
Light tank x1 ea (end unit)
  Gun x1 ea (made)
    Barrel x1 ea (made)
      Steel x427.722 kg (raw)
    Mantlet x1 ea (made)
      Steel x406.098 kg (raw)
  Hull x1 ea (made)
    Hull body x1 ea (made)
      Aluminum x2427.51 kg (raw)
    Track guard x2 ea (made)
      Steel x487.014 kg (raw)
  Idler x2 ea (made)
    Steel x542.553 kg (raw)
  Road wheel x10 ea (made)
    Light tank tyre x10 ea (made)
      Rubber x174.856 kg (raw)
    Light tank wheel x10 ea (made)
      Steel x2712.765 kg (raw)
  Sprocket x2 ea (made)
    Steel x520.221 kg (raw)
  Track x2 ea (made)
    Steel x4965.581 kg (raw)
  Turret x1 ea (made)
    Aluminum x519.009 kg (raw)
```

#### Standard costs (assemblies)

| Item | Kind | Material | Conversion | Standard cost |
|---|---|---|---|---|
| Chassis | made | 3845.709 cr | 0.067 cr | 3845.776 cr |
| Gun | made | 833.85 cr | 0.037 cr | 833.887 cr |
| Harvester | end unit | 18799.207 cr | 0.107 cr | 18799.314 cr |
| Harvester wheel | made | 1520.315 cr | 0.037 cr | 1520.352 cr |
| Hull | made | 7769.613 cr | 0.047 cr | 7769.66 cr |
| Light tank | end unit | 19252.158 cr | 0.207 cr | 19252.365 cr |
| Road wheel | made | 306.27 cr | 0.037 cr | 306.307 cr |

#### MRP plan of the first order (game time)

| Item | Make/buy | Qty | Start | Due | Late |
|---|---|---|---|---|---|
| Harvester | make | x1 | 0:14 | 0:21 |  |
| Chassis | make | x1 | 0:10 | 0:14 |  |
| Collector drum | make | x1 | 0:12 | 0:14 |  |
| Harvester wheel | make | x6 | 0:06 | 0:14 |  |
| Hopper | make | x1 | 0:10 | 0:14 |  |
| Arm | make | x2 | 0:09 | 0:10 |  |
| Cab | make | x1 | 0:09 | 0:10 |  |
| Chassis body | make | x1 | 0:08 | 0:10 |  |
| Glass | make | x1 | 0:09 | 0:10 |  |
| Harvester tyre | make | x6 | 0:03 | 0:06 |  |
| Hub | make | x6 | 0:02 | 0:06 |  |
| Aluminum | refinery | 326 kg | 0:09 | 0:09 |  |
| Glass | refinery | 170 kg | 0:09 | 0:09 |  |
| Rubber | refinery | 2404 kg | 0:03 | 0:03 |  |
| Steel | refinery | 4315 kg | 0:02 | 0:02 |  |
| Steel | refinery | 1946 kg | 0:08 | 0:08 |  |
| Steel | refinery | 583 kg | 0:09 | 0:09 |  |
| Steel | refinery | 3977 kg | 0:10 | 0:10 |  |
| Steel | refinery | 1855 kg | 0:12 | 0:12 |  |

#### Work-centre load (one column per 5 s; `#` busy, `+` partly, `.` a little, `-` no power)

```
             |     |     |     |     |     |     |     |     |  
Assembly    [ +#+... .###.+++++.++++++++++++.#+++++++++++.#++++.]
Fabrication [+#+. +  +.  #++.  +#+    #+.   +#+   .#+    +#.   .]
```

#### Events (operation completions left out)

| Time | Event |
|---|---|
| 0:00 | Assembly idle |
| 0:00 | Fabrication idle |
| 0:02 | WO 10 short of Rubber: need 2404 kg, have 1200 kg |
| 0:02 | WO 11 started: Hub |
| 0:02 | WO 6 started: Arm |
| 0:02 | WO 7 started: Cab |
| 0:02 | WO 8 started: Chassis body |
| 0:02 | WO 9 started: Glass |
| 0:02 | WO 2 short of Arm: need x2, have x0 |
| 0:02 | WO 3 started: Collector drum |
| 0:02 | WO 4 short of Harvester tyre: need x6, have x0 |
| 0:02 | WO 5 short of Steel: need 3977 kg, have 3302 kg |
| 0:02 | WO 1 short of Chassis: need x1, have x0 |
| 0:03 | WO 6 completed: 2 x Arm |
| 0:03 | WO 7 completed: 1 x Cab |
| 0:04 | WO 22 started: Light tank tyre |
| 0:04 | WO 23 started: Light tank wheel |
| 0:04 | WO 21 started: Hull body |
| 0:04 | WO 25 started: Track guard |
| 0:04 | WO 20 short of Steel: need 428 kg, have 102 kg |
| 0:04 | WO 24 short of Steel: need 406 kg, have 102 kg |
| 0:04 | WO 13 short of Barrel: need x1, have x0 |
| 0:04 | WO 14 short of Hull body: need x1, have x0 |
| 0:04 | WO 15 short of Steel: need 543 kg, have 102 kg |
| 0:04 | WO 16 short of Light tank tyre: need x10, have x0 |
| 0:04 | WO 17 short of Steel: need 520 kg, have 102 kg |
| 0:04 | WO 18 short of Steel: need 4966 kg, have 102 kg |
| 0:04 | WO 19 short of Aluminum: need 519 kg, have 247 kg |
| 0:04 | WO 12 short of Gun: need x1, have x0 |
| 0:04 | WO 22 completed: 10 x Light tank tyre |
| 0:06 | WO 11 completed: 6 x Hub |
| 0:07 | WO 23 completed: 10 x Light tank wheel |
| 0:07 | WO 16 started: Road wheel |
| 0:08 | WO 9 completed: 1 x Glass |
| 0:08 | WO 8 completed: 1 x Chassis body |
| 0:08 | WO 2 started: Chassis |
| 0:10 | WO 3 completed: 1 x Collector drum |
| 0:11 | WO 21 completed: 1 x Hull body |
| 0:11 | WO 25 completed: 2 x Track guard |
| 0:11 | WO 14 started: Hull |
| 0:11 | Fabrication idle |
| 0:12 | WO 2 completed: 1 x Chassis |
| 0:13 | WO 5 started: Hopper |
| 0:13 | WO 20 started: Barrel |
| 0:13 | WO 19 started: Turret |
| 0:14 | WO 20 completed: 1 x Barrel |
| 0:14 | WO 14 completed: 1 x Hull |
| 0:15 | WO 19 completed: 1 x Turret |
| 0:17 | WO 5 completed: 1 x Hopper |
| 0:17 | Fabrication idle |
| 0:21 | WO 16 completed: 10 x Road wheel |
| 0:21 | Assembly idle |
| 0:27 | WO 24 started: Mantlet |
| 0:27 | WO 15 started: Idler |
| 0:27 | WO 17 started: Sprocket |
| 0:28 | WO 24 completed: 1 x Mantlet |
| 0:28 | WO 13 started: Gun |
| 0:28 | WO 15 completed: 2 x Idler |
| 0:29 | WO 17 completed: 2 x Sprocket |
| 0:29 | Fabrication idle |
| | ... 237 more |

#### Stock at the player factory at the end

| Item | On hand | Reserved |
|---|---|---|
| Light tank tyre | 10 ea | 0 ea |
| Aluminum | 6888.533 kg | 2946.519 kg |
| Glass | 2890.187 kg | 0 kg |
| Rubber | 8437.61 kg | 0 kg |
| Steel | 28252.016 kg | 10061.954 kg |

## Progress log

### 2027-01-01 (later)

- Landed:
  - `13facd7a254`: the ground, shell, selection ring and pennant designs, built and checked with `solidcraft-cli`.
  - `4a8808846cd`: `InputState::viewport` in game-core.
  - `2d59c069e3c`: `crates/game-foundry` (camera, selection and orders, harvesting, combat, factories on game-erp, power, HUD, AI, report, 10 tests), `games/tools/foundry_front_game.py` and `game.json`.
  - `cbf1d6ded17`: the player runs `foundry_camera` and `foundry_front`, draws the HUD over the web canvas, reads the mouse wheel and sets the viewport.
- Checked (target dir `/home/azureuser/sc-targets/p2-foundry`):
  - `cargo fmt`: clean.
  - `cargo clippy -p solidcraft-game-foundry -p solidcraft-player -p solidcraft-game-core --all-targets -- -D warnings`: clean.
  - `cargo clippy -p solidcraft-player --target wasm32-unknown-unknown -- -D warnings` and `cargo check -p solidcraft-game-foundry -p solidcraft-game-core --target wasm32-unknown-unknown`: clean.
  - Tests pass: `cargo test -p solidcraft-game-foundry` (10), `-p solidcraft-player` (30 + 4) and `-p solidcraft-game-core` (29).
  - `cargo xtask layers` and `cargo xtask lists`: OK.
- Built: the web player with `trunk build --release` (into `/home/azureuser/sc-dist/foundry-player-web`). The game was built with `/home/azureuser/sc-bin/solidcraft-cli-game game build games/foundry-front --target web` and deployed to `/home/azureuser/solidcraft/dist/web/game/play/foundry-front/`. The native player ran the bundle headless (`--frames 600 --hold key:T@10..12`): 31 draws, no missing models, no unhandled behaviours, and the HUD shows the tank's work orders.
- Seen working in Chromium (shared Playwright, WebGL2, served on port 3197). Screenshots are in `/home/azureuser/sc-dist/foundry-front-shots/`:
  - `ff-orders.png`: T then H ordered a light tank and a harvester. The HUD shows 8 work orders running, 10 waiting, and steel and rubber shortages with needed and available.
  - `ff-drag.png` and `ff-selected.png`: a box drag shows the yellow rectangle and selects three tanks (the two on the map and the one the factory had just rolled out, "WO 1 completed: Light tank rolled out"), each with a ring.
  - `ff-move.png`: a right click sends them east.
  - `ff-zoomed.png`: the wheel zoomed out and D panned.
  - `ff-combat-1.png`: the enemy's first wave (red pennants) fights the player's tanks at the base.
  - `ff-defeat.png`: a later run with no player input ends in DEFEAT on the HUD.
- The page at `http://127.0.0.1:3088/game/play/foundry-front/` answered "This page's version of the app is no longer kept" in the shared browser. The app's service worker on that origin still catches `/game/`, so it was checked from a static server on its own port.

### 2027-01-01

- Landed: `games/tools/foundry_front_erp.py` and `games/foundry-front/erp/{harvester,light-tank}.json`: each unit's BOM from its CAD assembly tree, with exact masses.
- Checked: the script ran against `/home/azureuser/sc-bin/solidcraft-cli` on the saved designs. The tree totals equal the manifest's masses (14,157.7 kg and 11,984.8 kg). No item name means two different things across the two units.

## Needs from others

- **[build](../build.md)**: pack `erp/` into the `.scgame`, or write `erp/<unit>.json` from the design at bake time as [erp](../erp.md#from-a-design-to-a-bom) describes. Until then the trees travel inside `game.json`.
- **[player](../player.md)** / runtime: keep what this branch added to the player when merging the TypeScript and Logic Graph providers:
  - `foundry_camera` and `foundry_front` in `RustBehaviourRegistry::default()`;
  - the `hud` overlay (`src/hud.rs`, `#hud` and `#hud-box` in `index.html`);
  - the wheel bindings;
  - `InputState::viewport`, set by the web, native and headless hosts.
- **[erp](../erp.md)**: a checked way to power a work centre down (0 machines), rather than the empty shift cycle used here. Also `fmt_time` with seconds: report times are h:mm, too coarse for a match that lasts minutes, so this game formats its own.
- **[rendering](../rendering.md)**: text drawing for the HUD, so the native window shows it too. Today only the web host draws it.

## Open questions

- Should ore be one raw item that the refinery splits into materials (as now), or should nodes yield each material?
- Should tyres and glass be bought (`erp.purchased` in the designs) rather than made?
- HUD strings are English in Rust, because the player has no `ui-text`. Move them to `assets/locales/pending/` when the player gets localisation?
- Units drive in straight lines and push apart. Is pathfinding around buildings a game-core service, or per game?
