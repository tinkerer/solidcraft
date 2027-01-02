//! Prints a purchasing run of the generic bracket catalog in `purchasing_catalog.json` as
//! markdown (pasted into docs/game-engine/wiki/erp.md): MRP sources the sheet steel, the plan is
//! firmed, and the factory runs ten days in one-day steps while purchase orders arrive, the
//! plating is subcontracted and the brackets are finished.
#![allow(clippy::print_stdout, clippy::print_stderr)]

use solidcraft_game_erp::mrp::{self, Demand};
use solidcraft_game_erp::qty::HOUR_MS;
use solidcraft_game_erp::{Catalog, Economy, ErpError, ItemId, LocationId, Money, Qty, report};

fn run() -> Result<String, ErpError> {
    let cat: Catalog = serde_json::from_str(include_str!("purchasing_catalog.json")).map_err(|e| ErpError::Invalid(e.to_string()))?;
    let mut e = Economy::new(cat, Money::credits(50_000)?)?.with_seed(42);
    let loc = LocationId::new("works-1")?;
    e.receive(&loc, &ItemId::new("adhesive")?, Qty::units(10)?)?;
    let day = 24 * HOUR_MS;
    let demand = Demand { item: ItemId::new("bracket")?, location: loc.clone(), qty: Qty::units(40)?, due_ms: 12 * day };
    let plan = mrp::run(&e.catalog, &e.inventory, &[demand], &e.scheduled_receipts(), e.clock_ms)?;
    let mut s = String::new();
    s.push_str("#### Purchase plan\n\n");
    s.push_str(&report::purchase_plan(&e.catalog, &plan));
    e.firm(&plan)?;
    let mut events = e.step(1)?;
    s.push_str("\n#### Open purchase orders after firming\n\n");
    s.push_str(&report::open_pos(&e));
    s.push_str("\n#### Shortages and the orders that fix them\n\n");
    s.push_str(&report::shortage_table(&e)?);
    for _ in 0..10 {
        events.extend(e.step(day)?);
    }
    s.push_str("\n#### Events\n\n");
    s.push_str(&report::event_log(&e.catalog, &events, 40));
    s.push_str("\n#### Spend\n\n");
    s.push_str(&report::spend_table(&e)?);
    s.push_str("\n#### Longest lead times\n\n");
    s.push_str(&report::lead_table(&e.catalog, 5));
    s.push_str("\n#### Single-source risks\n\n");
    s.push_str(&report::risk_table(&e.catalog));
    s.push_str("\n#### Stock at works-1 after ten days\n\n");
    s.push_str(&report::stock_table_dual(&e, &loc));
    Ok(s)
}

fn main() {
    match run() {
        Ok(s) => print!("{s}"),
        Err(e) => {
            eprintln!("purchasing run failed: {e}");
            std::process::exit(1);
        }
    }
}
