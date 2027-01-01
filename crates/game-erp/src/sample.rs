//! A sample tank factory: the Warden light tank as an assembly tree, a factory with four work
//! centres, resource nodes for its materials, and a two-day run. Tests and the wiki use it, and
//! Foundry Front can start from it.

use std::collections::BTreeMap;

use crate::assembly::{AssemblyNode, BuildOptions, build_catalog};
use crate::catalog::{Catalog, ItemId, LocationId, Operation, Routing, Shifts, WorkCentre, WorkCentreId};
use crate::costing::roll_up;
use crate::error::ErpError;
use crate::mrp::{Demand, run as run_mrp};
use crate::qty::{HOUR_MS, MINUTE_MS, Millis, Money, Qty};
use crate::report::{Timeline, bom_tree, cost_table, event_log, mrp_table, stock_table};
use crate::sim::{Economy, Event, ResourceNode};

/// The sample factory's location.
pub const FACTORY: &str = "foundry-1";
/// The end unit's item id.
pub const TANK: &str = "warden-tank";

/// The Warden light tank as a CAD assembly tree (masses in grams, as a design's mass properties
/// would give them).
pub fn tank_assembly() -> AssemblyNode {
    AssemblyNode::assembly(
        "Warden tank",
        1,
        vec![
            AssemblyNode::assembly(
                "Hull",
                1,
                vec![
                    AssemblyNode::part("Glacis plate", 1, "Armour steel", 1_200_000),
                    AssemblyNode::part("Side plate", 2, "Armour steel", 900_000),
                    AssemblyNode::part("Belly plate", 1, "Armour steel", 1_500_000),
                    AssemblyNode::bought("Engine", 1, 1_100_000),
                ],
            ),
            AssemblyNode::assembly(
                "Turret",
                1,
                vec![
                    AssemblyNode::part("Turret shell", 1, "Cast steel", 2_400_000),
                    AssemblyNode::part("Gun barrel", 1, "Gun steel", 1_300_000),
                    AssemblyNode::bought("Gun sight", 1, 20_000),
                ],
            ),
            AssemblyNode::assembly(
                "Running gear",
                2,
                vec![
                    AssemblyNode::part("Road wheel", 6, "Aluminium", 120_000),
                    AssemblyNode::part("Track link", 80, "Cast steel", 25_000),
                    AssemblyNode::part("Drive sprocket", 1, "Cast steel", 90_000),
                ],
            ),
        ],
    )
}

fn wc(id: &str) -> Result<WorkCentreId, ErpError> {
    WorkCentreId::new(id)
}

fn cr(n: i64) -> Result<Money, ErpError> {
    Money::credits(n)
}

/// The sample catalog: work centres, then the tank built from its assembly tree, then cast parts
/// rerouted through casting and machining.
pub fn tank_catalog() -> Result<Catalog, ErpError> {
    let mut cat = Catalog::new();
    let two_shifts = Shifts::daily_hours(&[(6, 14), (14, 22)])?;
    cat.add_work_centre(WorkCentre::new("cutting", "Plate cutting", 2, two_shifts.clone(), cr(60)?)?)?;
    cat.add_work_centre(WorkCentre::new("casting", "Casting", 1, Shifts::Always, cr(80)?)?)?;
    cat.add_work_centre(WorkCentre::new("machining", "Machining", 2, two_shifts.clone(), cr(70)?)?)?;
    cat.add_work_centre(WorkCentre::new("assembly", "Final assembly", 1, two_shifts, cr(50)?)?)?;

    let mut material_costs = BTreeMap::new();
    material_costs.insert("Armour steel".to_string(), cr(2)?);
    material_costs.insert("Cast steel".to_string(), Money::milli(1_500)?);
    material_costs.insert("Gun steel".to_string(), cr(3)?);
    material_costs.insert("Aluminium".to_string(), cr(4)?);
    let mut purchased_costs = BTreeMap::new();
    purchased_costs.insert("Engine".to_string(), cr(9_000)?);
    purchased_costs.insert("Gun sight".to_string(), cr(1_200)?);
    let opts = BuildOptions {
        material_scrap_permille: 100,
        material_costs,
        purchased_costs,
        purchased_lead_time_ms: 0,
        fabrication: Some(wc("cutting")?),
        fab_setup_ms: 10 * MINUTE_MS,
        fab_ms_per_kg: 2_000,
        assembly: Some(wc("assembly")?),
        asm_setup_ms: 10 * MINUTE_MS,
        asm_ms_per_component: MINUTE_MS,
    };
    build_catalog(&tank_assembly(), &opts, &mut cat)?;

    // Cast parts: pour, then machine.
    for (part, pour_ms, machine_ms) in
        [("turret-shell", 90 * MINUTE_MS, 60 * MINUTE_MS), ("track-link", 20_000, 30_000), ("drive-sprocket", 5 * MINUTE_MS, 10 * MINUTE_MS)]
    {
        let routing = Routing {
            operations: vec![
                Operation::new("pour", &wc("casting")?, 15 * MINUTE_MS, pour_ms),
                Operation::new("machine", &wc("machining")?, 10 * MINUTE_MS, machine_ms),
            ],
        };
        cat.set_routing(&ItemId::new(part)?, routing)?;
    }
    cat.set_routing(
        &ItemId::new("gun-barrel")?,
        Routing {
            operations: vec![
                Operation::new("forge", &wc("casting")?, 20 * MINUTE_MS, 45 * MINUTE_MS),
                Operation::new("bore and rifle", &wc("machining")?, 15 * MINUTE_MS, 2 * HOUR_MS),
            ],
        },
    )?;
    Ok(cat)
}

/// The sample economy: the catalog, a little starting stock and a node per material.
pub fn tank_economy() -> Result<Economy, ErpError> {
    let mut e = Economy::new(tank_catalog()?, cr(200_000)?)?;
    let loc = LocationId::new(FACTORY)?;
    e.receive(&loc, &ItemId::new("mat-armour-steel")?, Qty::units(2_000)?)?;
    e.receive(&loc, &ItemId::new("engine")?, Qty::ONE)?;
    let nodes = [
        ("iron-ridge", "Iron Ridge mine", "mat-armour-steel", Some(40_000), 5_000, 1_800),
        ("slag-hollow", "Slag Hollow foundry yard", "mat-cast-steel", Some(40_000), 5_000, 1_300),
        ("deep-vein", "Deep Vein mine", "mat-gun-steel", Some(10_000), 1_000, 2_700),
        ("bauxite-flats", "Bauxite Flats", "mat-aluminium", Some(10_000), 1_000, 3_500),
        ("motor-works", "Motor works (supplier)", "engine", None, 1, 8_500_000),
        ("optics-house", "Optics house (supplier)", "gun-sight", None, 10, 1_100_000),
    ];
    for (id, name, item, remaining, rate_milli, price_milli) in nodes {
        let remaining = remaining.map(Qty::units).transpose()?;
        e.add_node(ResourceNode::new(id, name, &ItemId::new(item)?, remaining, Qty::milli(rate_milli)?, Money::milli(price_milli)?)?)?;
    }
    Ok(e)
}

/// Runs the sample: MRP for two tanks due at the end of day one, firm the plan, then simulate
/// two days in one-hour steps. Returns the economy, the events and the report.
pub fn sample_run() -> Result<(Economy, Vec<Event>, String), ErpError> {
    let mut e = tank_economy()?;
    let loc = LocationId::new(FACTORY)?;
    let tank = ItemId::new(TANK)?;
    let costs = roll_up(&e.catalog)?;
    let demand = Demand { item: tank.clone(), location: loc.clone(), qty: Qty::units(2)?, due_ms: 24 * HOUR_MS };
    let plan = run_mrp(&e.catalog, &e.inventory, &[demand], &e.scheduled_receipts(), e.clock_ms)?;
    let credits_before = e.credits;
    let firmed = e.firm(&plan)?;

    let step: Millis = HOUR_MS;
    let mut timeline = Timeline::new(&e, step);
    let mut events = Vec::new();
    for _ in 0..48 {
        events.extend(e.step(step)?);
        timeline.record(&e);
    }

    let made = e.inventory.get(&loc, &tank).on_hand;
    let mut s = String::new();
    s.push_str("## Sample factory run\n\n");
    s.push_str("Generated by `cargo run -p solidcraft-game-erp --example factory_report`. ");
    s.push_str("Two Warden tanks are ordered for 24:00 on day 0 at `foundry-1`; MRP plans the orders, ");
    s.push_str("they are firmed (work orders released, materials bought from the resource nodes) and the ");
    s.push_str("factory runs for 48 hours in one-hour steps.\n\n");
    s.push_str(&format!(
        "- Work orders: {}, purchase orders: {}, unsourced: {}\n- Credits spent on purchases: {}\n- Tanks finished: {made}\n- Final state checksum: `{:016x}`\n\n",
        firmed.work_orders.len(),
        firmed.purchase_orders.len(),
        firmed.unsourced.len(),
        credits_before.minus(e.credits)?,
        e.checksum()
    ));
    s.push_str("### Bill of materials (one tank)\n\n");
    s.push_str(&bom_tree(&e.catalog, &tank, Qty::ONE)?);
    s.push_str("\n### Standard costs\n\n");
    let made_costs = costs.into_iter().filter(|(k, _)| e.catalog.items.get(k).is_some_and(|i| i.kind.is_made())).collect();
    s.push_str(&cost_table(&e.catalog, &made_costs));
    s.push_str("\n### MRP plan\n\n");
    s.push_str(&mrp_table(&e.catalog, &plan));
    s.push_str("\n### Work-centre load (one column per hour; `#` busy, `+` partly, `.` a little, `-` off shift)\n\n");
    s.push_str(&timeline.render(&e.catalog));
    s.push_str("\n### Events (operation completions left out)\n\n");
    let shown: Vec<Event> = events.iter().filter(|ev| !matches!(ev, Event::OperationCompleted { .. })).cloned().collect();
    s.push_str(&event_log(&e.catalog, &shown, 80));
    s.push_str("\n### Stock at foundry-1 after 48 hours\n\n");
    s.push_str(&stock_table(&e, &loc));
    Ok((e, events, s))
}

/// Just the report of [`sample_run`].
pub fn sample_report() -> Result<String, ErpError> {
    sample_run().map(|(_, _, s)| s)
}
