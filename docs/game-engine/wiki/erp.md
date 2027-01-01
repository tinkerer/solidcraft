# ERP economy

Workstream 10 of [GameEngine.md](../../../GameEngine.md) · [wiki home](Home.md) · used by [Foundry Front](games/foundry-front.md)

`crates/game-erp`: BOMs from assemblies, inventory, work orders, routings, factory simulation.

## Status

In review: v1 on branch `game/erp` (catalog, assembly-tree BOM builder, inventory, MRP, costing, deterministic factory simulation, save games, report generator; 17 integration tests). Not yet wired into a game.

## Design

The crate is **standalone** (layer class `Standalone` in `xtask/src/layers.rs`): it depends only on
`serde`, `serde_json` and `thiserror`, never on another workspace crate, so the RTS, the editor,
a headless server or a test can all drive it. It builds for `wasm32-unknown-unknown`.

**Determinism first.** Foundry Front is meant for lockstep multiplayer, so no state is a float:

- `Qty` is an `i64` count of thousandths of the item's unit of measure (1 kg = 1000, so a gram
  is exact). `Money` is thousandths of a credit. Time is `Millis` (`u64` milliseconds).
- Every operation is checked. Past `Qty::MAX` (10^12 units) or `Money::MAX` is an
  `ErpError::Overflow`, never a wrap or a panic. Requirements round *up* (a BOM never
  understates what it consumes); money rounds half away from zero.
- Only `BTreeMap`s, so iteration order (and the JSON save) is the same on every platform.
  Work orders are prioritised by (due date, id); bought items go to the cheapest node, ties by id.
- `Economy::checksum()` is FNV-1a over the state (the inventory ledger, which is history, is left
  out). Peers compare it each turn to detect a desync.

**Modules** (`crates/game-erp/src/`):

| Module | What it holds |
|---|---|
| `qty.rs` | `Qty`, `Money`, `Millis`, checked fixed-point arithmetic, `fmt_time` |
| `catalog.rs` | `Item` (raw, purchased, manufactured, end unit; `Uom`; lead time; `LotSizing`; safety stock; standard cost; mass), `Bom`/`BomLine` (qty per, scrap in permille), `Routing`/`Operation` (work centre, setup, run per unit), `WorkCentre` (parallel machines, `Shifts`, hourly rate), `Catalog` (checked inserts, `validate`, low-level codes, cycle detection, `explode`, `lead_time`), `limits` |
| `assembly.rs` | `AssemblyNode` (a CAD assembly tree) and `build_catalog`: the tree becomes items, BOMs and routings |
| `inventory.rs` | `Inventory`: stock per location with on hand and reserved; receive, issue, reserve, unreserve, issue-reserved (backflush), transfer; a bounded ledger |
| `mrp.rs` | `run`: demands and scheduled receipts to planned orders, MRP records and late-start exceptions |
| `costing.rs` | `roll_up`: standard cost per item (material + conversion), bottom-up by low-level code |
| `sim.rs` | `Economy`: catalog + inventory + credits + resource nodes + work orders + purchase orders + clock; `step(dt)` emits `Event`s; `firm` turns an MRP plan into orders; save games |
| `report.rs` | Markdown: indented BOM, cost table, MRP table, work-centre timeline, event log, stock |
| `sample.rs` | The Warden light tank, its factory, resource nodes and the sample run below |

**Bills of materials.** A BOM line is `qty_per` of a component per one parent, plus
`scrap_permille` extra (100 = 10%). `Catalog::set_bom` rejects unknown components, zero quantities,
scrap over 100%, BOMs on bought items, and anything that would make a cycle (the error names it,
e.g. `a -> b -> c -> a`) or a structure deeper than 32 levels; the catalog is left unchanged.
Cycle detection and low-level codes use Kahn's algorithm (iterative, so hostile depth cannot blow
the stack). `explode` gives the indented multi-level tree and the totals per item, capped at
200,000 lines.

**MRP** (`mrp::run`) plans level by level in low-level-code order, so an item's gross
requirements from all its parents are known before it is netted. Per item and location, in due
order: gross requirement, less available (on hand minus reserved minus safety stock) and scheduled
receipts due by then, gives the net requirement; lot sizing (`min`, then round up to `multiple`)
gives the planned order; it starts its lead time earlier (the item's fixed lead time plus, for made
items, the routing's machine time for that quantity); its components become gross requirements due
at its start. A start before `now` marks the order late and adds a `LateStart` exception.

**Costing** (`costing::roll_up`): raw and purchased items cost their standard price; made items
cost their components (rolled-up cost × qty per × scrap) plus conversion: each operation's run time
plus its setup spread over the minimum lot, at the work centre's hourly rate.

**Simulation** (`Economy::step(dt)`) is event-exact. A step is cut into chunks at every moment
something can change: an operation finishing, a shift starting or ending, a purchase order filling.
At the start of each chunk the economy

1. finishes operations whose machine time is done; after the last operation it **backflushes**
   (issues the reserved components) and receives the output;
2. starts released work orders whose whole kit is available, reserving it all at once (so two
   orders can never deadlock on half a kit each), or emits one `Shortage` per order until it starts;
3. gives each staffed work centre's machines to waiting orders in priority order, one machine per
   order, and emits `WorkCentreIdle` when a staffed centre has nothing to run.

Resource nodes deliver at their rate into their open purchase orders, oldest first, with an exact
sub-milli carry. When a node runs dry, it emits `NodeDepleted` and the rest of its open orders is
cancelled and refunded (`PurchaseCancelled`). Because decisions depend only on state and state
changes only at chunk boundaries, `step(a); step(b)` ends in the same state as `step(a + b)`
(tested with uneven slices down to 1 ms): peers with different frame times still agree.

Limits on hostile input: 30 days per step, 1,000,000 chunks per step, 100,000 open orders, 10,000
resource nodes, 10,000 assembly nodes, 1,000 BOM lines, 100 operations, ids of 1–128 characters
from `[A-Za-z0-9-_.:]`, durations up to a year, 64 MiB save games. Loading a save runs
`Economy::validate` (references, routing positions, reserved ≤ on hand, id consistency).

### From a design to a BOM

`AssemblyNode { name, count, material, mass_g, purchased, children }` mirrors what a SolidCraft
design knows about an assembly. `build_catalog(&tree, &BuildOptions, &mut catalog)` makes:

- a node with children → a made subassembly (the root an end unit); its BOM lists each distinct
  child with its instance count; its routing is one operation at `BuildOptions::assembly` with
  `asm_setup_ms` plus `asm_ms_per_component` × instances fitted;
- a leaf with a material → a made part whose BOM is its own mass of the raw item
  `mat-<material>` (kilograms) plus `material_scrap_permille` for offcuts; its routing is one
  operation at `BuildOptions::fabrication` with `fab_ms_per_kg` × mass;
- a leaf marked `purchased`, or with no material → a purchased part (price from
  `purchased_costs`).

Item ids are slugs of the names (`Road wheel` → `road-wheel`). Components with the same name merge
into one item if they are identical and are rejected if they differ; a failed build leaves the
catalog unchanged. The sample then reroutes cast parts through casting and machining, which is how
a game refines the generated routings.

**How the build step fills it** (for [build](build.md) / [cad-assets](cad-assets.md)): for a unit
design, `game-build` walks the design's assembly (the engine's assembly tree of component
instances). For each component it emits one `AssemblyNode` with `name` = the component's name,
`count` = the number of instances of that component under the parent, `material` = the name of
the material assigned to the component's body, `mass_g` = the body's mass from the design's mass
properties (density × volume, in grams), and `purchased` = `true` when the component carries an
`erp.purchased` property or is an imported, non-parametric body. It serialises the tree as JSON
next to the baked unit (`erp/<unit>.json`, the serde form of `AssemblyNode`), and the game runs
`build_catalog` on load. Shift patterns, work centres, prices and resource nodes are game data,
not CAD.

## API

```rust
use solidcraft_game_erp::{assembly::*, mrp, costing, sample, *};

let mut cat = Catalog::new();
cat.add_work_centre(WorkCentre::new("cutting", "Plate cutting", 2, Shifts::daily_hours(&[(6, 14), (14, 22)])?, Money::credits(60)?)?)?;
let built = build_catalog(&tank_tree, &BuildOptions { fabrication: Some(WorkCentreId::new("cutting")?), ..Default::default() }, &mut cat)?;
let explosion = cat.explode(&built.root, Qty::units(2)?)?;          // indented lines + totals
let costs = costing::roll_up(&cat)?;                                  // BTreeMap<ItemId, StandardCost>

let mut econ = Economy::new(cat, Money::credits(200_000)?)?;
econ.add_node(ResourceNode::new("iron-ridge", "Iron Ridge mine", &steel, Some(Qty::units(40_000)?), Qty::units(5)?, Money::milli(1_800)?)?)?;
let plan = mrp::run(&econ.catalog, &econ.inventory, &[demand], &econ.scheduled_receipts(), econ.clock_ms)?;
let firmed = econ.firm(&plan)?;                                       // work orders + purchase orders
let events: Vec<Event> = econ.step(1_000)?;                           // advance one second
let hash = econ.checksum();                                           // compare with peers
let save = econ.to_json()?; let back = Economy::from_json(&save)?;
```

Orders can also be placed by hand: `release_work_order(item, loc, qty, due)`, `cancel_work_order`,
`purchase(node, loc, qty)` (paid up front from `credits`). `Event` is serde-tagged
(`{"event":"work_order_completed",...}`), ready for the session or a Logic Graph.

## How to try it

```sh
cargo test -p solidcraft-game-erp                               # 17 tests
cargo run -p solidcraft-game-erp --example factory_report       # prints the report below
```

## Sample factory run

Generated by `cargo run -p solidcraft-game-erp --example factory_report`. Two Warden tanks are ordered for 24:00 on day 0 at `foundry-1`; MRP plans the orders, they are firmed (work orders released, materials bought from the resource nodes) and the factory runs for 48 hours in one-hour steps.

- Work orders: 12, purchase orders: 10, unsourced: 0
- Credits spent on purchases: 62548.8 cr
- Tanks finished: 2
- Final state checksum: `622de7080c4f65f5`

### Bill of materials (one tank)

```
Warden tank x1 ea (end unit)
  Hull x1 ea (made)
    Glacis plate x1 ea (made)
      Armour steel x1320 kg (raw)
    Side plate x2 ea (made)
      Armour steel x1980 kg (raw)
    Belly plate x1 ea (made)
      Armour steel x1650 kg (raw)
    Engine x1 ea (purchased)
  Turret x1 ea (made)
    Turret shell x1 ea (made)
      Cast steel x2640 kg (raw)
    Gun barrel x1 ea (made)
      Gun steel x1430 kg (raw)
    Gun sight x1 ea (purchased)
  Running gear x2 ea (made)
    Road wheel x12 ea (made)
      Aluminium x1584 kg (raw)
    Track link x160 ea (made)
      Cast steel x4400 kg (raw)
    Drive sprocket x2 ea (made)
      Cast steel x198 kg (raw)
```

### Standard costs

| Item | Kind | Material | Conversion | Standard cost |
|---|---|---|---|---|
| Belly plate | made | 3300 cr | 60 cr | 3360 cr |
| Drive sprocket | made | 148.5 cr | 50 cr | 198.5 cr |
| Glacis plate | made | 2640 cr | 50 cr | 2690 cr |
| Gun barrel | made | 4290 cr | 244.167 cr | 4534.167 cr |
| Hull | made | 19090 cr | 12.5 cr | 19102.5 cr |
| Road wheel | made | 528 cr | 14 cr | 542 cr |
| Running gear | made | 9366.02 cr | 80.833 cr | 9446.853 cr |
| Side plate | made | 1980 cr | 40 cr | 2020 cr |
| Track link | made | 41.25 cr | 32.694 cr | 73.944 cr |
| Turret | made | 9915.834 cr | 10.833 cr | 9926.667 cr |
| Turret shell | made | 3960 cr | 221.667 cr | 4181.667 cr |
| Warden tank | end unit | 47922.873 cr | 11.667 cr | 47934.54 cr |

### MRP plan

| Item | Make/buy | Qty | Start | Due | Late |
|---|---|---|---|---|---|
| Warden tank | make | 2 ea | 23:42 | d1 00:00 |  |
| Hull | make | 2 ea | 23:22 | 23:42 |  |
| Running gear | make | 4 ea | 17:44 | 23:42 |  |
| Turret | make | 2 ea | 23:26 | 23:42 |  |
| Belly plate | make | 2 ea | 21:32 | 23:22 |  |
| Drive sprocket | make | 4 ea | 16:19 | 17:44 |  |
| Engine | buy | 1 ea | 23:22 | 23:22 |  |
| Glacis plate | make | 2 ea | 21:52 | 23:22 |  |
| Gun barrel | make | 2 ea | 17:21 | 23:26 |  |
| Gun sight | buy | 2 ea | 23:26 | 23:26 |  |
| Road wheel | make | 24 ea | 15:58 | 17:44 |  |
| Side plate | make | 4 ea | 21:12 | 23:22 |  |
| Track link | make | 320 ea | 12:52 | 17:44 |  |
| Turret shell | make | 2 ea | 18:01 | 23:26 |  |
| Aluminium | buy | 3168 kg | 15:58 | 15:58 |  |
| Armour steel | buy | 1960 kg | 21:12 | 21:12 |  |
| Armour steel | buy | 3300 kg | 21:32 | 21:32 |  |
| Armour steel | buy | 2640 kg | 21:52 | 21:52 |  |
| Cast steel | buy | 8800 kg | 12:52 | 12:52 |  |
| Cast steel | buy | 396 kg | 16:19 | 16:19 |  |
| Cast steel | buy | 5280 kg | 18:01 | 18:01 |  |
| Gun steel | buy | 2860 kg | 17:21 | 17:21 |  |

### Work-centre load (one column per hour; `#` busy, `+` partly, `.` a little, `-` off shift)

```
                |     |     |     |     |     |     |     |     
Final assembly [------  .######+      --------                --]
Casting        [########                                        ]
Plate cutting  [------###+            --------                --]
Machining      [------#####.          --------                --]
```

### Events (operation completions left out)

| Time | Event |
|---|---|
| 00:00 | WO 6 short of Cast steel: need 396 kg, have 0 kg |
| 00:00 | WO 11 short of Aluminium: need 3168 kg, have 0 kg |
| 00:00 | WO 13 short of Cast steel: need 8800 kg, have 0 kg |
| 00:00 | WO 5 short of Armour steel: need 3300 kg, have 2000 kg |
| 00:00 | WO 8 short of Armour steel: need 2640 kg, have 2000 kg |
| 00:00 | WO 12 short of Armour steel: need 3960 kg, have 2000 kg |
| 00:00 | WO 9 short of Gun steel: need 2860 kg, have 0 kg |
| 00:00 | WO 14 short of Cast steel: need 5280 kg, have 0 kg |
| 00:00 | WO 2 short of Belly plate: need 2 ea, have 0 ea |
| 00:00 | WO 3 short of Drive sprocket: need 4 ea, have 0 ea |
| 00:00 | WO 4 short of Gun barrel: need 2 ea, have 0 ea |
| 00:00 | WO 1 short of Hull: need 2 ea, have 0 ea |
| 00:00 | Casting idle |
| 00:03 | PO 10 received: 2 ea Gun sight |
| 00:03 | WO 6 started: Drive sprocket |
| 00:03 | WO 8 started: Glacis plate |
| 00:06 | PO 16 received: 1960 kg Armour steel |
| 00:16 | PO 7 received: 1 ea Engine |
| 00:16 | WO 5 started: Belly plate |
| 00:17 | PO 17 received: 3300 kg Armour steel |
| 00:26 | PO 18 received: 2640 kg Armour steel |
| 00:26 | WO 12 started: Side plate |
| 00:26 | WO 14 started: Turret shell |
| 00:29 | PO 19 received: 8800 kg Cast steel |
| 00:30 | PO 20 received: 396 kg Cast steel |
| 00:47 | PO 22 received: 2860 kg Gun steel |
| 00:47 | WO 9 started: Gun barrel |
| 00:48 | PO 21 received: 5280 kg Cast steel |
| 00:48 | WO 13 started: Track link |
| 00:52 | PO 15 received: 3168 kg Aluminium |
| 00:52 | WO 11 started: Road wheel |
| 06:00 | Final assembly idle |
| 06:50 | **WO 6 completed: 4 ea Drive sprocket** |
| 07:45 | Casting idle |
| 07:46 | **WO 11 completed: 24 ea Road wheel** |
| 07:50 | **WO 5 completed: 2 ea Belly plate** |
| 08:50 | **WO 13 completed: 320 ea Track link** |
| 08:50 | WO 3 started: Running gear |
| 09:16 | **WO 8 completed: 2 ea Glacis plate** |
| 10:00 | **WO 12 completed: 4 ea Side plate** |
| 10:00 | WO 2 started: Hull |
| 10:00 | Plate cutting idle |
| 10:20 | **WO 2 completed: 2 ea Hull** |
| 11:00 | **WO 14 completed: 2 ea Turret shell** |
| 11:05 | **WO 9 completed: 2 ea Gun barrel** |
| 11:05 | WO 4 started: Turret |
| 11:05 | Machining idle |
| 15:08 | **WO 3 completed: 4 ea Running gear** |
| 15:24 | **WO 4 completed: 2 ea Turret** |
| 15:24 | WO 1 started: Warden tank |
| 15:42 | **WO 1 completed: 2 ea Warden tank** |
| 15:42 | Final assembly idle |
| d1 06:00 | Final assembly idle |
| d1 06:00 | Plate cutting idle |
| d1 06:00 | Machining idle |

### Stock at foundry-1 after 48 hours

| Item | On hand | Reserved |
|---|---|---|
| Warden tank | 2 ea | 0 ea |

## Progress log

- **2027-01-01** — v1 landed on `game/erp`: fixed-point `Qty`/`Money`; catalog with items, UoM,
  multi-level BOMs with scrap, routings, work centres with shifts; cycle and depth checks (Kahn);
  assembly-tree BOM builder; inventory with reservations and ledger; MRP with lot sizing, lead
  times, scheduled receipts, safety stock and late-start exceptions; standard cost roll-up;
  event-exact `Economy::step` with backflushing, shortages, idle events, resource-node purchasing,
  depletion refunds; checksum; validated JSON saves; markdown report and the Warden tank sample.
  Checked: `cargo fmt`, `cargo clippy -p solidcraft-game-erp --all-targets -D warnings`,
  `cargo test -p solidcraft-game-erp` (17 pass), `cargo check --target wasm32-unknown-unknown`,
  `cargo xtask layers`. Next: transfers between factories as orders with travel time, an
  `ErpSystem` adapter for the game world, rework/scrap events.

## Needs from others

- **[Build](build.md)**: emit `erp/<unit>.json` (the `AssemblyNode` tree) for each unit design,
  as described under "How the build step fills it". Needs component instance counts, body material
  names and mass properties from the engine.
- **[Foundry Front](games/foundry-front.md)**: an `ErpSystem` (in the game or an L2 crate) that
  implements `game_core::System` and calls `Economy::step` with **integer** milliseconds derived
  from the world's fixed tick count (never from summed `f64` frame times), spawns a unit when a
  `WorkOrderCompleted` for an end unit arrives, and maps resource nodes to map objects.
- **[Session](session.md)**: carry `Event`s and `checksum()` per turn for lockstep.
- **[Editor](editor.md)**: panels for the BOM tree, MRP table and work-centre timeline can reuse
  `report.rs`'s data shapes.

## Open questions

- Should partially delivered purchase orders be usable before they are complete? (They are:
  deliveries go into stock as they arrive; only the completion event waits.)
- Preemption: a newly released, earlier-due work order takes a machine from a running one at the
  next chunk (its progress is kept). Is that the gameplay we want, or should running orders finish?
- One location per work order: components must be at the factory that builds. Inter-factory
  transfers exist (`Inventory::transfer`) but are instant; trucks with travel time are next.
- Should MRP top up safety stock for items with no requirements at all? Today it only does so for
  items that appear in the plan.
