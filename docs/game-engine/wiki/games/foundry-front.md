# Foundry Front (RTS)

Workstream 16 of [GameEngine.md](../../../../GameEngine.md) · [wiki home](../Home.md) · economy: [ERP](../erp.md) · models: [CAD assets](../cad-assets.md)

`games/foundry-front`: real-time strategy where every factory runs an ERP.

## Status

Blocked (2027-01-01) on disk space: the VM had 27–30 GB free, under the 35 GB floor for builds, and the prebuilt `solidcraft-cli-game` and player-web were not published. The unit BOMs from CAD are done (`games/foundry-front/erp/`); the playable game is designed below but not built.

## Design

A first slice of an original RTS. Two bases, one map, one resource, two units (harvester, light tank), four buildings (factory, refinery, power plant, resource node). Everything is a CAD design from `games/foundry-front/models`.

### Game folder

```
games/foundry-front/
  models/*.sc            the CAD (workstream 11)
  erp/<unit>.json        each unit's assembly tree for game-erp (games/tools/foundry_front_erp.py)
  game.json              scene "skirmish": map, two bases, camera, light, prefabs   (to do)
  scripts/*.ts           camera, selection and orders, harvest loop, enemy AI        (to do)
```

### From CAD to a bill of materials (done)

Each unit's BOM comes from its own assembly tree, with exact masses:

1. `games/tools/foundry_front_erp.py` runs `assembly.mass_properties` on the saved design with `solidcraft-cli`. That command gives every component occurrence with its bodies, each body's material, density and exact B-rep mass.
2. It folds the occurrences into a `game_erp::assembly::AssemblyNode` tree (serde form) and writes `erp/<unit>.json`:
   - the design is the root (an end unit); each occurrence is a node under its parent occurrence;
   - a component with one body is a part with that body's material and mass;
   - a component with several bodies is a subassembly whose children are its bodies; a body named like its component becomes `<name> body` (Hull → Hull body), so the two items keep distinct ids;
   - instance names drop their side and index (`Road wheel L3:1` → `Road wheel`, `Tyre R2` → `Tyre`). Siblings that then share a name and have the same bodies (material and mass to the gram) merge into one node with a count (ten road wheels, two tracks);
   - all units share one factory catalog, where items are keyed by name, so a name that two units use for different things is qualified by the unit (`Harvester tyre`, `Light tank tyre`);
   - masses are grams, rounded. Nothing is purchased yet: no component carries `erp.purchased`.
3. At load the game runs `build_catalog` on each tree into one `Catalog`, with the factory's work centres. Raw items are `mat-steel`, `mat-aluminum`, `mat-rubber`, `mat-glass`.

These are the same rules [erp](../erp.md#from-a-design-to-a-bom) asks `game-build` to follow; when game-build writes `erp/<unit>.json` itself, the script can go. The totals match the CAD manifest: harvester 14,157.7 kg, light tank 11,984.8 kg.

Light tank, as written to `erp/light-tank.json`:

```
Light tank x1
  Gun x1
    Barrel x1           Steel     388.838 kg
    Mantlet x1          Steel     369.180 kg
  Hull x1
    Hull body x1        Aluminum 2206.827 kg
    Track guard x2      Steel     221.370 kg
  Idler x2              Steel     246.615 kg
  Road wheel x10
    Light tank tyre x1  Rubber     15.896 kg
    Light tank wheel x1 Steel     246.615 kg
  Sprocket x2           Steel     236.464 kg
  Track x2              Steel    2257.082 kg
  Turret x1             Aluminum  471.826 kg
```

Harvester (`erp/harvester.json`):

```
Harvester x1
  Chassis x1
    Arm x2              Steel     264.938 kg
    Cab x1              Aluminum  296.212 kg
    Chassis body x1     Steel    1768.753 kg
    Glass x1            Glass     154.375 kg
  Collector drum x1     Steel    1686.030 kg
  Harvester wheel x6
    Harvester tyre x1   Rubber    364.173 kg
    Hub x1              Steel     653.727 kg
  Hopper x1             Steel    3615.073 kg
```

### The game (planned; not built)

- **Camera.** One orthographic game camera looking down at 60°, moved on the ground plane by WASD, arrows and the screen edge (pointer within 2% of an edge), zoomed by the mouse wheel between two limits. A Rust behaviour (`rts_camera`), because the player has no TypeScript provider yet.
- **Selection and orders.** Left drag draws a box in screen space; units whose projected centre is inside are selected (Shift adds). Right click on the ground moves, on a resource node harvests, on an enemy attacks. Picking uses the baked parts' bounds projected by the camera matrix from `FrameScene`, which is display geometry, allowed for picking in the player (no CAD decision is made).
- **Harvest loop.** A harvester drives to a node, fills its hopper at the node's rate, drives to the nearest refinery and unloads. The refinery turns ore into `mat-steel` and `mat-aluminum` in the factory's inventory (`Economy::receive`). The node runs dry after its `remaining`.
- **Production.** A factory's build button releases a work order (`release_work_order(unit, base, 1, now)`). `Economy::step(dt_ms)` runs each fixed step. `WorkOrderCompleted` spawns the unit prefab at the factory's door. Routings come from `build_catalog` (fabrication per kg, assembly per component fitted).
- **Shortages HUD.** A text panel lists the economy's events of the last minute: `Shortage` (item, needed, available), `WorkCentreIdle`, completed orders, credits and stock of the raw materials. The player draws no text yet, so the first version writes the panel into a DOM `<pre>` beside the canvas on the web and into the headless report natively.
- **Power.** Each power plant supplies a fixed number of megawatts; each work-centre machine draws some. Before each step the game sets each work centre's running machines to what the power allows, in a fixed order (fabrication, then assembly). No power, no production.
- **Enemy AI.** A fixed script: keep two harvesters busy, queue tanks while it can afford them, and when it has four, attack the nearest player building. Choices that need chance use `game-core`'s seeded RNG, so a replay with the same seed and inputs ends in the same state (compare `Economy::checksum()`).
- **Winning.** Destroy the other side's factory.

## API

Game data only; no crate of its own. The ERP tree format is `game_erp::assembly::AssemblyNode` (serde): `{name, count, material, mass_g, purchased, children}`.

## How to try it

```sh
# Rebuild the unit BOMs from the CAD (about a minute; needs a solidcraft-cli build)
SOLIDCRAFT_CLI=/home/azureuser/sc-bin/solidcraft-cli python3 games/tools/foundry_front_erp.py
```

The game itself is not playable yet (see Status).

## Progress log

### 2027-01-01

- Landed: `games/tools/foundry_front_erp.py` and `games/foundry-front/erp/{harvester,light-tank}.json`, each unit's BOM from its CAD assembly tree with exact masses.
- Checked: the script ran against `/home/azureuser/sc-bin/solidcraft-cli` on the saved designs; the tree totals equal the manifest's masses (14,157.7 kg and 11,984.8 kg); no item name means two different things across the two units.
- Not done: the game (game.json, camera, selection, orders, harvest loop, production, HUD, power, AI), a real ERP run and its report, the web deploy and screenshots. No cargo build ran: the disk had 27–30 GB free, under the 35 GB floor, and neither `solidcraft-cli-game` nor the web player was published.
- Next: when there is disk and the prebuilt tools are there, load the two trees into `build_catalog` and print the factory report for a real run (a tank and a harvester), then write the game.

## Needs from others

- **[build](../build.md)**: pack `erp/` into the `.scgame` (today only `graphs/ materials/ scripts/ sounds/ textures/` are packed), or write `erp/<unit>.json` from the design at bake time as [erp](../erp.md#from-a-design-to-a-bom) describes.
- **[player](../player.md)**: a way to draw text (the HUD) or a DOM hook for it on the web; a mouse-wheel input name; a TypeScript `SystemProvider`, or a way for a game to register Rust behaviours.
- **[erp](../erp.md)**: a checked way to change a work centre's running machines during a run, allowing 0 (a powered-down centre), for power capacity. `catalog.work_centres` is public, but writing to it skips the 1..MAX check and 0 is refused by `validate`.

## Open questions

- Should ore be one raw item the refinery splits into steel and aluminium, or should nodes yield each material?
- Are tyres and glass bought (marked `erp.purchased` in the designs) rather than made?
