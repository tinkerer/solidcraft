# ERP economy

Workstream 10 of [GameEngine.md](../../../GameEngine.md) · [wiki home](Home.md) · used by [Foundry Front](games/foundry-front.md)

`crates/game-erp`: BOMs from assemblies, inventory, work orders, routings, factory simulation.

## Status

In review: v1 on branch `game/erp` (catalog, assembly-tree BOM builder, inventory, MRP, costing, deterministic factory simulation, save games, report generator; 17 integration tests). Not yet wired into a game.

In review: purchasing on branch `game/erp-purchasing` (suppliers with lead times, seeded
reliability, currencies, freight and duty; approved sources per item with sourcing rules, second
sources, MOQs, order multiples, price breaks and purchase units; supplier purchase orders in the
simulation with transit and split deliveries; time-phased purchase planning with expedites;
subcontracted operations; BOM and operation yields; shelf-life lots; cost breakdowns; purchasing
reports; 14 more integration tests). Catalogs and saves without purchasing load, serialise and
simulate byte-identically (the sample run's checksum below is unchanged). No game or script
drives the crate yet (Foundry Front does not depend on it), so there was no scripting surface to
extend.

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
| `costing.rs` | `roll_up`: standard cost per item (material + conversion), bottom-up by low-level code; `breakdown` (raw, purchased, subcontract, labour per item) and `work_order_cost` |
| `sim.rs` | `Economy`: catalog + inventory + credits + resource nodes + work orders + purchase orders + clock; `step(dt)` emits `Event`s; `firm` turns an MRP plan into orders; save games |
| `report.rs` | Markdown: indented BOM, cost table, MRP table, work-centre timeline, event log, stock; purchase plan, open POs, shortages with their fixing order, spend, longest leads, single-source risks, stock in purchase units |
| `purchasing.rs` | `Supplier`, `Sourcing`/`ApprovedSource`/`SourcingRule`, `PriceBreak`, `PurchaseUnit`, `PriceKind`, `ProcurementClass`, `Subcontract`; exchange rates; `Catalog::source` (sourcing rules) and `Catalog::quote` (sizing and landed cost) |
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

## Purchasing

Purchasing turns "buy it from a resource node" into real procurement: named suppliers with lead
times and terms, an approved supplier list per item, purchase orders that arrive later (and
sometimes late), subcontracted operations, yields, shelf life and money in several currencies.
All of it is optional master data: a catalog without suppliers plans and simulates exactly as
before (bought items go to resource nodes).

**Time.** Everything is `Millis` of simulation time, like the rest of the crate (`DAY_MS`,
`HOUR_MS`, `MINUTE_MS` in `qty.rs`). Dates on prices are simulation times too.

**Suppliers** (`Catalog::suppliers`). A supplier has a lead time (placing an order to its first
delivery), a transit time (the last part of the lead time, when the order shows as in transit), a
currency, freight per order, duty in permille of the goods value, a number of deliveries per
order with an interval between them, and a reliability: the share of deliveries on time, in
permille. Whether a delivery is late, and by how much (1 ms to `late_spread_ms`), comes from an
FNV hash of the economy's `seed`, the order id and the delivery number, so every lockstep peer
computes the same arrival and no float or RNG state is involved. Games show the promised date
(`Delivery::promised_ms`); the real `arrive_ms` is in the save for the simulation.

**Approved sources** (`Catalog::sourcing`, per bought item). Each source names a supplier and a
`priority` (0 is preferred; higher numbers are alternates, the second sources), and carries the
commercial terms: purchase unit, own lead time, MOQ and order multiple (in purchase units), price
breaks, price currency, price kind (`estimate`, `quote`, `contract`), price date and expiry,
split share, and a `blocked` flag. A source is usable unless it is blocked or its supplier is
`on_hold`. The item's `rule` picks among usable sources:

| Rule | Picks |
|---|---|
| `preferred` (default) | the usable source with the lowest priority (ties by supplier id); if the preferred is on hold or blocked, the next alternate |
| `cheapest` | the lowest landed cost in credits for this quantity (goods at its price break, duty, freight, converted at the FX table); ties by priority |
| `fastest` | the shortest lead time; ties by priority |
| `split` | every usable source with a `share_permille` gets its share (shares normalised, the last takes the rounding remainder), each sized by its own terms; no shares: preferred |

With no usable source at all, MRP plans the buy without a supplier and `Economy::firm` falls back
to resource nodes, as before.

**Sizing an order** (`ApprovedSource::size`). A need in stock units becomes purchase units
(`ceil(need / per)`, whole units), then at least the MOQ, then up to a whole multiple, then whole
units again; the delivered stock quantity is purchase units × `per`. Without a purchase unit the
same happens in stock units, without whole-unit rounding. Price: the highest break whose
`min_qty` is at most the quantity (below the first break, the first break's price); no breaks at
all means the item's `standard_cost` in credits. Landed cost = goods + duty (in the price
currency) + freight (per order, in the supplier's currency, overridable per order with
`PoRequest::freight`), each converted to credits with `Catalog::fx` (millionths of a credit per
unit of currency; rounding half away from zero).

**Purchase orders** (`Economy::place_po(&PoRequest)`, `Economy::supplier_pos`). Placing sizes and
prices the order, pays the landed cost from `credits` up front (like resource-node purchases) and
schedules its deliveries. The simulation then, at chunk boundaries (so `step(a); step(b)` still
equals `step(a + b)`): marks a delivery shipped at `arrive_ms - transit_ms` (`PoShipped`), reports
a delivery that has not arrived by its promise once (`PoLate`), and receives deliveries at
`arrive_ms` (`PoDelivered`, with `late_by_ms` and `complete`). Status goes `open` → `in_transit` →
(`part_received`) → `received`; `cancel_po` refunds the undelivered share (`cancelled`).
Supplier orders share the id sequence with work and resource-node orders, count towards the open
order limit, and are MRP scheduled receipts at their promised dates.

**Time-phased MRP.** Netting is unchanged (per item and location, in due order). A bought item's
planned order is split over its sources by the rule; each carries `supplier`, `purchase_qty`,
`unit` and `est_cost`, and is released (`start_ms`) its source's lead time before it is due.
Late starts are `LateStart` exceptions as before. When a requirement goes short while an open
order for it is due later, MRP adds an `Expedite { order, need_ms, due_ms }` exception (receipts
carry their order id for this).

**Subcontracting.** An `Operation` with a `subcontract` (supplier, lead time, cost per unit,
setup cost per batch) is done outside: when a work order reaches it, the simulation pays the
charge (in credits, through FX) and sends the units out (`SentToSubcontractor`; the work order's
`outside` holds supplier, quantity, sent and due-back times, so the WIP is tracked at the
supplier); no work centre is used and its `work_centre` is only a label. It comes back after the
lead time plus the supplier's seeded lateness (`ReturnedFromSubcontractor`, then
`OperationCompleted`). Without the credits the order waits and `SubcontractHeld` is reported once.
The lead time counts in `Catalog::lead_time`, so MRP plans it.

**Scrap and yield.** `BomLine::scrap_permille` (0–1000, extra on top of the quantity per) is
unchanged. `BomLine::yield_permille` is the share of what is issued that ends up in the parent:
0 means unset (100%); otherwise 10–1000, so a line can issue up to 100 times its quantity per
(bar stock machined mostly away is yield 250: four times). It applies after scrap:
`ceil(qty_per × parent × (1 + scrap) / yield)`. `Operation::yield_permille` (0 unset, else
100–1000) is the share of units entering an operation that come out good; a work order for `n`
good units starts `n` divided by every yield from the last operation back, rounded up to whole
units for items counted in pieces (`Catalog::start_qty`). Components, operation times and MRP
requirements use the started quantity; the order still delivers `n` and records the loss in
`WorkOrder::scrapped`. Bounds keep hostile values from exploding quantities; past `Qty::MAX` is
an `Overflow` error as everywhere.

**Shelf life.** An item with `shelf_life_ms` is received as dated lots
(`Inventory::lots`, earliest expiry first); issues, backflushes and transfers take lots
first-expired-first-out, and transfers keep the expiry. When a lot expires, its unreserved stock
is scrapped (`LotExpired`); stock already promised to a work order is used. Stock received
before an item had a shelf life has no date and never expires. Past 1,000 lots per item and
location, a receipt joins the lot that expires first (it expires early, never late).

**Money and costs.** `costing::roll_up` is unchanged for items without suppliers; a sourced
item's standard cost becomes goods plus duty per stock unit of the smallest order its rule places
(freight is per order and shows in order totals and spend), and outside operations add their
charge to conversion. `costing::breakdown` splits every item's unit cost into raw material,
purchased, subcontract and labour through all levels; `costing::work_order_cost` does the same
for one work order (outside operations at what was paid, or the charge for those not yet sent).

**Item attributes** (all optional): `procurement` (`make`, `raw`, `bought_in`, `consumable`;
unset follows `kind`), `category` (for spend), `material_grade`, `certificate_required`,
`shelf_life_ms`, and `attributes`, a free string map (at most 64 entries).

**Hostile input.** Every new value is bounded and checked on insert and on load
(`Catalog::validate`, `Economy::validate`): ids, names and unit symbols; durations up to a year
(shelf life up to ten years); transit at most the lead time; reliability up to 1000, duty up to
10,000 permille, at most 100 deliveries per order, 32 sources per item, 32 price breaks
(ascending, non-negative), 10,000 suppliers, 256 currencies with rates of 1 to 10^12
millionths; known suppliers and currencies; no sourcing of made items and no supplier listed
twice; supplier orders whose deliveries add up; lots that fit in on hand. Negative numbers,
`NaN`, floats and out-of-range integers in JSON fail to parse into `Qty`/`Money`/`Millis`.

### Format reference

Every new field has a serde default and is left out when serialising if it is unused, so a
catalog or save without purchasing serialises byte-for-byte as before and hashes the same.
Quantities are thousandths of the unit (`Qty`), money thousandths of the currency (`Money`),
times milliseconds.

| Where | Field | Type, default | Meaning |
|---|---|---|---|
| `Catalog` | `suppliers` | map id → `Supplier`, `{}` | suppliers |
| `Catalog` | `sourcing` | map item → `Sourcing`, `{}` | approved sources of bought items |
| `Catalog` | `fx` | map currency → integer, `{}` | millionths of a credit per unit of the currency |
| `Item` | `procurement` | `make`/`raw`/`bought_in`/`consumable`, unset | procurement class (unset follows `kind`) |
| `Item` | `category` | string, unset | spend category |
| `Item` | `material_grade` | string, unset | material standard and grade |
| `Item` | `certificate_required` | bool, `false` | receipts need a certificate |
| `Item` | `shelf_life_ms` | ms, unset | lots expire this long after receipt |
| `Item` | `attributes` | map string → string, `{}` | free attributes |
| `BomLine` | `yield_permille` | 0 or 10–1000, `0` | share of the issue that ends up in the parent |
| `Operation` | `yield_permille` | 0 or 100–1000, `0` | share of units that come out good |
| `Operation` | `subcontract` | `Subcontract`, unset | done outside by a supplier |
| `Subcontract` | `supplier`, `lead_time_ms`, `cost_per_unit`, `setup_cost` | id, ms, money, money | who, how long, per unit and per batch charge in the supplier's currency |
| `Supplier` | `id`, `name` | required | |
| `Supplier` | `currency` | code, unset (credits) | invoice currency |
| `Supplier` | `lead_time_ms`, `transit_ms` | ms, `0` | lead time; its last part in transit |
| `Supplier` | `reliability_permille`, `late_spread_ms` | 0–1000 (`1000`), ms (`0`) | on-time share; how late a late delivery can be |
| `Supplier` | `freight_per_po`, `duty_permille` | money (`0`), permille (`0`) | landed-cost terms |
| `Supplier` | `deliveries_per_po`, `delivery_interval_ms` | 0–100 (`0` = 1), ms | split deliveries |
| `Supplier` | `on_hold` | bool, `false` | takes no new orders |
| `Sourcing` | `rule` | `preferred`/`cheapest`/`fastest`/`split`, `preferred` | |
| `Sourcing` | `single_source` | bool, `false` | declared single source |
| `Sourcing` | `sources` | list of `ApprovedSource`, `[]` | |
| `ApprovedSource` | `supplier` | required | |
| `ApprovedSource` | `priority` | integer, `0` | 0 preferred, higher alternates |
| `ApprovedSource` | `supplier_part` | string, unset | supplier's part number |
| `ApprovedSource` | `unit` | `{ "symbol", "per" }`, unset | purchase unit and stock units per purchase unit |
| `ApprovedSource` | `lead_time_ms` | ms, unset (supplier's) | |
| `ApprovedSource` | `moq`, `multiple` | purchase units, `0` | minimum order, order multiple |
| `ApprovedSource` | `prices` | list of `{ "min_qty", "price" }`, `[]` | price breaks per purchase unit, ascending |
| `ApprovedSource` | `currency` | code, unset (supplier's) | price currency |
| `ApprovedSource` | `price_kind` | `estimate`/`quote`/`contract`, `quote` | |
| `ApprovedSource` | `price_date_ms`, `price_valid_until_ms` | ms (`0`), ms (unset) | when given, until when valid |
| `ApprovedSource` | `share_permille` | 0–1000, `0` | split share |
| `ApprovedSource` | `blocked` | bool, `false` | not for new orders |
| `Economy` | `seed` | integer, `0` | seed of supplier lateness |
| `Economy` | `supplier_pos` | map id → `SupplierPo`, `{}` | supplier purchase orders (item, supplier, location, qty, purchase_qty, unit, received, currency, goods, duty, freight, total_credits, price_kind, status, created_ms, need_ms, deliveries, late_reported, closed_ms) |
| `Delivery` | `qty`, `promised_ms`, `arrive_ms`, `shipped`, `received` | | one delivery of a supplier order |
| `WorkOrder` | `outside` | `{ supplier, op, qty, sent_ms, back_ms, cost }`, unset | WIP at a subcontractor |
| `WorkOrder` | `subcontract_cost`, `scrapped`, `held_reported` | money, qty, bool | paid outside; lost to yields; hold reported |
| `Inventory` | `lots` | location → item → list of `{ received_ms, expires_ms, qty }`, `{}` | dated lots |
| `ScheduledReceipt` | `order` | id, unset | the order behind a receipt |
| `PlannedOrder` | `supplier`, `purchase_qty`, `unit`, `est_cost` | unset | sourced purchases |

A generic catalog using every purchasing field (also `crates/game-erp/examples/purchasing_catalog.json`,
loaded by a test so it stays valid): sheet steel bought by the sheet from a mill in EUR (contract
price breaks, MOQ and multiple of five sheets, freight, duty, two deliveries a week apart, 90%
on time) or from a stockist by the single sheet, cheapest landed cost wins; an adhesive with a
shelf life; a bracket laser-cut at 98% yield and zinc-plated by a subcontractor.

```json
{
  "items": {
    "sheet-steel": {
      "id": "sheet-steel", "name": "Sheet steel 2 mm", "kind": "raw", "uom": "kilogram", "standard_cost": 3000,
      "procurement": "raw", "category": "sheet metal", "material_grade": "EN 10025 S355", "certificate_required": true
    },
    "adhesive": {
      "id": "adhesive", "name": "Structural adhesive", "kind": "raw", "uom": "litre", "standard_cost": 12000,
      "procurement": "consumable", "shelf_life_ms": 7776000000, "attributes": { "hazard": "flammable" }
    },
    "bracket": { "id": "bracket", "name": "Bracket", "kind": "manufactured", "uom": "each" }
  },
  "boms": {
    "bracket": {
      "lines": [
        { "component": "sheet-steel", "qty_per": 2500, "scrap_permille": 50 },
        { "component": "adhesive", "qty_per": 20, "yield_permille": 800 }
      ]
    }
  },
  "routings": {
    "bracket": {
      "operations": [
        { "name": "laser cut", "work_centre": "laser", "setup_ms": 600000, "run_ms_per_unit": 90000, "yield_permille": 980 },
        {
          "name": "zinc plate", "work_centre": "outside",
          "subcontract": { "supplier": "plater", "lead_time_ms": 259200000, "cost_per_unit": 1500, "setup_cost": 40000 }
        }
      ]
    }
  },
  "work_centres": {
    "laser": { "id": "laser", "name": "Laser", "machines": 1, "shifts": "always", "rate_per_hour": 90000 }
  },
  "suppliers": {
    "mill-north": {
      "id": "mill-north", "name": "North mill", "currency": "EUR", "lead_time_ms": 864000000, "transit_ms": 172800000,
      "reliability_permille": 900, "late_spread_ms": 172800000, "freight_per_po": 120000, "duty_permille": 25,
      "deliveries_per_po": 2, "delivery_interval_ms": 604800000
    },
    "stockist": { "id": "stockist", "name": "Metal stockist", "lead_time_ms": 172800000 },
    "plater": { "id": "plater", "name": "Plating shop", "lead_time_ms": 259200000 }
  },
  "sourcing": {
    "sheet-steel": {
      "rule": "cheapest",
      "sources": [
        {
          "supplier": "mill-north", "priority": 0, "supplier_part": "S355-2-3015",
          "unit": { "symbol": "sheet", "per": 70650 }, "moq": 5000, "multiple": 5000,
          "prices": [ { "min_qty": 0, "price": 95000 }, { "min_qty": 50000, "price": 82000 } ],
          "price_kind": "contract", "price_date_ms": 0, "price_valid_until_ms": 31536000000
        },
        {
          "supplier": "stockist", "priority": 1, "unit": { "symbol": "sheet", "per": 70650 },
          "prices": [ { "price": 180000 } ], "price_kind": "quote"
        }
      ]
    }
  },
  "fx": { "EUR": 1100000 }
}
```

### Purchasing reports

`report.rs` has a data form and a markdown table for each: `purchase_plan` (buys in an MRP plan:
item, supplier, quantity in stock and purchase units, release and due dates, estimated landed
cost, late), `open_pos` (open supplier orders with status, received, ETA and a `late` or
`expedite` flag), `shortages`/`shortage_table` (every component a released work order waits for,
with the open order due first that brings it and its ETA, or "nothing on order"),
`spend`/`spend_table` (credits by supplier, category and procurement class, including resource
nodes and subcontractors), `longest_leads`/`lead_table`, `single_source_risks`/`risk_table`
(declared single source, one approved source, no usable source, outside operations) and
`stock_table_dual` (stock in stock units and in the first usable purchase unit).

Generated by `cargo run -p solidcraft-game-erp --example purchasing_report`: 40 brackets due on day
12 at `works-1`, with seed 42; MRP plans, the plan is firmed and the factory runs ten days in
one-day steps.

#### Purchase plan

| Item | Supplier | Qty | Purchase qty | Release | Due | Est. cost | Late |
|---|---|---|---|---|---|---|---|
| Sheet steel 2 mm | Metal stockist | 141.3 kg | 2 sheet | d6 22:48 | d8 22:48 | 360 cr |  |

#### Open purchase orders after firming

| PO | Item | Supplier | Ordered | Received | Status | ETA | Cost | Flag |
|---|---|---|---|---|---|---|---|---|
| 2 | Sheet steel 2 mm | Metal stockist | 141.3 kg | 0 kg | open | d2 00:00 | 360 cr |  |

#### Shortages and the orders that fix them

| WO | Short of | Need | Have | Fixed by | ETA |
|---|---|---|---|---|---|
| 1 | Sheet steel 2 mm | 107.625 kg | 0 kg | PO 2 | d2 00:00 |

#### Events

| Time | Event |
|---|---|
| 00:00 | WO 1 short of Sheet steel 2 mm: need 107.625 kg, have 0 kg |
| 00:00 | Laser idle |
| d2 00:00 | PO 2 shipped: 141.3 kg Sheet steel 2 mm, due d2 00:00 |
| d2 00:00 | PO 2 delivered: 141.3 kg Sheet steel 2 mm |
| d2 00:00 | WO 1 started: Bracket |
| d2 01:11 | WO 1 op 1 done at Laser |
| d2 01:11 | WO 1 sent to Plating shop: 40, back d5 01:11 |
| d2 01:11 | Laser idle |
| d5 01:11 | WO 1 back from Plating shop |
| d5 01:11 | WO 1 op 2 done at outside |
| d5 01:11 | **WO 1 completed: 40 ea Bracket** |

#### Spend

| Supplier | Spend |
|---|---|
| Metal stockist | 360 cr |
| Plating shop | 100 cr |

| Category | Spend |
|---|---|
| sheet metal | 360 cr |
| subcontract | 100 cr |

| Class | Spend |
|---|---|
| make | 100 cr |
| raw | 360 cr |

Total: 460 cr

#### Longest lead times

| Item | Lead time | Supplier |
|---|---|---|
| Sheet steel 2 mm | 10d 0h | North mill |
| Structural adhesive | 0ms |  |

#### Single-source risks

| Item | Supplier | Why |
|---|---|---|
| Bracket | Plating shop | outside operation zinc plate |

#### Stock at works-1 after ten days

| Item | On hand | In purchase units | Reserved |
|---|---|---|---|
| Structural adhesive | 8.975 l |  | 0 l |
| Bracket | 40 ea |  | 0 ea |
| Sheet steel 2 mm | 33.675 kg | 0.476 sheet | 0 kg |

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
cargo test -p solidcraft-game-erp                               # 31 tests
cargo run -p solidcraft-game-erp --example factory_report       # prints the report below
cargo run -p solidcraft-game-erp --example purchasing_report    # the purchasing run under "Purchasing reports"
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

- **2027-01-01** — purchasing on `game/erp-purchasing`: suppliers (lead time, transit, seeded
  reliability, currency, freight, duty, split deliveries, on hold), approved sources per item with
  preferred/cheapest/fastest/split rules and second-source fallback, MOQ, order multiple, price
  breaks, purchase units with whole-unit rounding, price kind and date; supplier purchase orders
  in `Economy::step` (open, in transit, part received, received, cancelled; `PoShipped`,
  `PoDelivered`, `PoLate` events); MRP sources purchases per supplier, releases them by the
  source's lead time and reports expedites; subcontracted operations with the WIP at the
  supplier; BOM-line and operation yields; shelf-life lots with first-expired-first-out issue and
  expiry; a fixed FX table; cost breakdowns per item and per work order; purchasing reports and
  the `purchasing_report` example. Every new field is serde-default and left out of saves when
  unused, so old saves round-trip byte for byte and the sample run's checksum is unchanged.
  Checked: `cargo fmt`, `cargo clippy -p solidcraft-game-erp --all-targets -- -D warnings`,
  `cargo test -p solidcraft-game-erp` (31 pass), `cargo check -p solidcraft-game-erp --target
  wasm32-unknown-unknown`, both examples, `cargo xtask layers`, `cargo xtask lists`. Next: pay on
  receipt or on terms, quality holds on expired lots, an `ErpSystem` adapter with purchasing
  events for Foundry Front's UI.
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

- Supplier orders are paid in full when placed, like resource-node orders. Should games pay on
  receipt (or on terms), which would need a credit line or negative balances?
- Supplier lateness is only ever late, never early, and a late delivery does not make later
  split deliveries late too. Enough for gameplay?
- Lots expire only their unreserved stock; a lot that expires while reserved is consumed by the
  work order. Should expiry cancel the reservation instead (a quality hold)?

- Should partially delivered purchase orders be usable before they are complete? (They are:
  deliveries go into stock as they arrive; only the completion event waits.)
- Preemption: a newly released, earlier-due work order takes a machine from a running one at the
  next chunk (its progress is kept). Is that the gameplay we want, or should running orders finish?
- One location per work order: components must be at the factory that builds. Inter-factory
  transfers exist (`Inventory::transfer`) but are instant; trucks with travel time are next.
- Should MRP top up safety stock for items with no requirements at all? Today it only does so for
  items that appear in the plan.
