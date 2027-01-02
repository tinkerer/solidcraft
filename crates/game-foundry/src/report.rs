//! A markdown report of a match's economy, from the same `game-erp` data the HUD reads: each
//! unit's bill of materials (from its CAD assembly tree), standard costs, the MRP plan of the
//! first order, the work-centre load, the factory's events and its closing stock.
use std::fmt::Write as _;

use solidcraft_game_erp::mrp::{MrpResult, OrderKind};
use solidcraft_game_erp::report::{bom_tree, cost_table, stock_table};
use solidcraft_game_erp::{Catalog, Event, ItemId, Qty, costing};

use crate::config::{Kind, Side};
use crate::economy::{fmt_clock, fmt_qty};
use crate::sim::FoundryFront;

fn name(cat: &Catalog, id: &ItemId) -> String {
    cat.items.get(id).map_or_else(|| id.to_string(), |i| i.name.clone())
}

fn event_line(cat: &Catalog, e: &Event) -> Option<(u64, String)> {
    Some(match e {
        Event::WorkOrderStarted { id, item, at } => (*at, format!("WO {id} started: {}", name(cat, item))),
        Event::WorkOrderCompleted { id, item, qty, at, .. } => (*at, format!("WO {id} completed: {qty} x {}", name(cat, item))),
        Event::Shortage { id, item, needed, available, at, .. } => {
            (*at, format!("WO {id} short of {}: need {}, have {}", name(cat, item), fmt_qty(cat, item, *needed), fmt_qty(cat, item, *available)))
        }
        Event::WorkCentreIdle { work_centre, at } => (*at, format!("{} idle", cat.work_centres.get(work_centre).map_or("?", |w| w.name.as_str()))),
        _ => return None,
    })
}

/// MRP's planned orders with `m:ss` times (a match lasts minutes, not days).
fn plan_table(cat: &Catalog, plan: &MrpResult) -> String {
    let mut s = String::from("| Item | Make/buy | Qty | Start | Due | Late |\n|---|---|---|---|---|---|\n");
    for p in &plan.planned {
        let kind = match p.kind {
            OrderKind::Make => "make",
            OrderKind::Buy => "refinery",
        };
        let late = if p.late { "late" } else { "" };
        let _ = writeln!(
            s,
            "| {} | {kind} | {} | {} | {} | {late} |",
            name(cat, &p.item),
            fmt_qty(cat, &p.item, p.qty),
            fmt_clock(p.start_ms),
            fmt_clock(p.due_ms)
        );
    }
    s
}

/// The report for one side's factory.
pub fn side_report(ff: &FoundryFront, side: Side, max_events: usize) -> String {
    let mut s = String::new();
    let Some(f) = ff.factories.get(&side) else { return s };
    let cat = &f.econ.catalog;
    let _ = writeln!(s, "### Bills of materials (from the CAD assembly trees)\n");
    for b in f.buildable.values() {
        let _ = writeln!(s, "{}", bom_tree(cat, &b.item, Qty::ONE).unwrap_or_default());
    }
    if let Ok(costs) = costing::roll_up(cat) {
        let made: std::collections::BTreeMap<_, _> = costs
            .into_iter()
            .filter(|(id, _)| cat.items.get(id).is_some_and(|i| i.kind.is_made() && cat.boms.get(id).is_some_and(|b| b.lines.len() > 1)))
            .collect();
        let _ = writeln!(s, "### Standard costs (assemblies)\n\n{}", cost_table(cat, &made));
    }
    if let Some(plan) = &f.first_plan {
        let _ = writeln!(s, "### MRP plan of the first order (game time)\n\n{}", plan_table(cat, plan));
    }
    let _ = writeln!(s, "### Work-centre load (one column per 5 s; `#` busy, `+` partly, `.` a little, `-` no power)\n\n{}", f.timeline.render(cat));
    let lines: Vec<(u64, String)> = f.events.iter().filter_map(|e| event_line(cat, e)).collect();
    let _ = writeln!(s, "### Events (operation completions left out)\n\n| Time | Event |\n|---|---|");
    for (at, text) in lines.iter().take(max_events) {
        let _ = writeln!(s, "| {} | {text} |", fmt_clock(*at));
    }
    if lines.len() > max_events {
        let _ = writeln!(s, "| | ... {} more |", lines.len() - max_events);
    }
    let _ = writeln!(s, "\n### Stock at the {} factory at the end\n\n{}", side.name(), stock_table(&f.econ, &f.loc));
    s
}

/// The summary table and both sides' factories.
pub fn match_report(ff: &FoundryFront, seed: u64, frames: u64, max_events: usize) -> String {
    let mut s = String::new();
    let end_ms = (frames as f64 * ff.step_ms()) as u64;
    let _ = writeln!(s, "## Foundry Front match report\n");
    let _ = writeln!(s, "Seed {seed}, {frames} steps ({}), winner: {}\n", fmt_clock(end_ms), ff.winner.map_or("none yet", |w| w.name()));
    let _ = writeln!(s, "| | Player | Enemy |\n|---|---|---|");
    let both = |f: &dyn Fn(Side) -> String| format!("{} | {}", f(Side::Player), f(Side::Enemy));
    let get = |side: Side| ff.factories.get(&side);
    let _ =
        writeln!(s, "| Harvesters built | {} |", both(&|sd| get(sd).map_or(0, |f| f.built.get(&Kind::Harvester).copied().unwrap_or(0)).to_string()));
    let _ = writeln!(s, "| Tanks built | {} |", both(&|sd| get(sd).map_or(0, |f| f.built.get(&Kind::Tank).copied().unwrap_or(0)).to_string()));
    let _ = writeln!(s, "| Units ordered | {} |", both(&|sd| get(sd).map_or(0, |f| f.ordered.values().sum::<u32>()).to_string()));
    let _ = writeln!(s, "| Harvester trips | {} |", both(&|sd| ff.stats.trips.get(&sd).copied().unwrap_or(0).to_string()));
    let _ =
        writeln!(s, "| Ore refined | {} |", both(&|sd| get(sd).map_or("0".into(), |f| crate::economy::fmt_kg(crate::economy::kg(f.ore_refined_kg)))));
    let _ = writeln!(s, "| Work orders | {} |", both(&|sd| get(sd).map_or(0, |f| f.econ.work_orders.len()).to_string()));
    let _ = writeln!(s, "| Shots fired | {} |", both(&|sd| ff.stats.shots.get(&sd).copied().unwrap_or(0).to_string()));
    let _ = writeln!(s, "| Kills | {} |", both(&|sd| ff.stats.kills.get(&sd).copied().unwrap_or(0).to_string()));
    let _ = writeln!(s, "| Losses | {} |", both(&|sd| ff.stats.losses.get(&sd).map_or(0, Vec::len).to_string()));
    let _ = writeln!(s, "| Power (MW) | {} |", both(&|sd| get(sd).map_or("-".into(), |f| format!("{:.0}/{:.0}", f.power_supply, f.power_demand))));
    let _ = writeln!(s, "| Economy checksum | {} |\n", both(&|sd| get(sd).map_or("-".into(), |f| format!("`{:016x}`", f.econ.checksum()))));
    let _ = writeln!(s, "### The HUD at the end\n\n```\n{}\n```\n", ff.hud);
    let _ = writeln!(s, "## The player's factory\n\n{}", side_report(ff, Side::Player, max_events));
    s
}
