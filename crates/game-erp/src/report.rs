//! Markdown reports: an indented bill of materials, standard costs, an MRP plan, a work-centre
//! timeline, the event log and stock. The wiki's sample factory run is produced by
//! [`crate::sample::sample_report`] with these.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::catalog::{Catalog, ItemId, LocationId, WorkCentreId};
use crate::costing::StandardCost;
use crate::error::ErpError;
use crate::mrp::{MrpResult, OrderKind};
use crate::qty::{Millis, Qty, fmt_time};
use crate::sim::{Economy, Event};

fn uom(cat: &Catalog, id: &ItemId) -> &'static str {
    cat.items.get(id).map_or("", |i| i.uom.symbol())
}

fn name(cat: &Catalog, id: &ItemId) -> String {
    cat.items.get(id).map_or_else(|| id.to_string(), |i| i.name.clone())
}

/// An indented multi-level bill of materials as a fenced block.
pub fn bom_tree(cat: &Catalog, item: &ItemId, qty: Qty) -> Result<String, ErpError> {
    let ex = cat.explode(item, qty)?;
    let mut s = String::from("```\n");
    for l in &ex.lines {
        let indent = "  ".repeat(l.level as usize);
        let kind = cat.items.get(&l.item).map_or("", |i| i.kind.label());
        let _ = writeln!(s, "{indent}{} x{} {} ({kind})", name(cat, &l.item), l.qty, uom(cat, &l.item));
    }
    s.push_str("```\n");
    Ok(s)
}

/// Rolled-up standard costs of the made items.
pub fn cost_table(cat: &Catalog, costs: &BTreeMap<ItemId, StandardCost>) -> String {
    let mut s = String::from("| Item | Kind | Material | Conversion | Standard cost |\n|---|---|---|---|---|\n");
    for (id, c) in costs {
        let Some(it) = cat.items.get(id) else { continue };
        let _ = writeln!(s, "| {} | {} | {} | {} | {} |", it.name, it.kind.label(), c.material, c.conversion, c.total);
    }
    s
}

/// Planned orders.
pub fn mrp_table(cat: &Catalog, plan: &MrpResult) -> String {
    let mut s = String::from("| Item | Make/buy | Qty | Start | Due | Late |\n|---|---|---|---|---|---|\n");
    for p in &plan.planned {
        let kind = match p.kind {
            OrderKind::Make => "make",
            OrderKind::Buy => "buy",
        };
        let _ = writeln!(
            s,
            "| {} | {kind} | {} {} | {} | {} | {} |",
            name(cat, &p.item),
            p.qty,
            uom(cat, &p.item),
            fmt_time(p.start_ms),
            fmt_time(p.due_ms),
            if p.late { "late" } else { "" }
        );
    }
    s
}

/// Work-centre load sampled at a fixed interval, drawn one character per interval.
#[derive(Clone, Debug, Default)]
pub struct Timeline {
    interval_ms: Millis,
    last_busy: BTreeMap<WorkCentreId, Millis>,
    cells: BTreeMap<WorkCentreId, String>,
}

impl Timeline {
    /// Starts recording; call [`Timeline::record`] after each step of `interval_ms`.
    pub fn new(econ: &Economy, interval_ms: Millis) -> Timeline {
        let last_busy = econ.work_centres.iter().map(|(k, v)| (k.clone(), v.busy_ms)).collect();
        Timeline { interval_ms: interval_ms.max(1), last_busy, cells: BTreeMap::new() }
    }

    /// Samples the interval that just ended: `#` three quarters or more of the machines' time
    /// busy, `+` a quarter or more, `.` some, a space none, `-` off shift at the interval's end.
    pub fn record(&mut self, econ: &Economy) {
        for (id, wc) in &econ.catalog.work_centres {
            let busy = econ.work_centres.get(id).map_or(0, |s| s.busy_ms);
            let prev = self.last_busy.insert(id.clone(), busy).unwrap_or(0);
            let used = u128::from(busy.saturating_sub(prev));
            let cap = u128::from(self.interval_ms) * u128::from(wc.machines.max(1));
            let c = if used * 4 >= cap * 3 {
                '#'
            } else if used * 4 >= cap {
                '+'
            } else if used > 0 {
                '.'
            } else if !wc.shifts.is_on(econ.clock_ms.saturating_sub(1)) {
                '-'
            } else {
                ' '
            };
            self.cells.entry(id.clone()).or_default().push(c);
        }
    }

    /// The chart as a fenced block with an hour ruler every 6 cells.
    pub fn render(&self, cat: &Catalog) -> String {
        let width = cat.work_centres.values().map(|w| w.name.len()).max().unwrap_or(0).max(8);
        let cols = self.cells.values().map(|c| c.chars().count()).max().unwrap_or(0);
        let mut s = String::from("```\n");
        let mut ruler = String::new();
        for i in 0..cols {
            ruler.push(if i % 6 == 0 { '|' } else { ' ' });
        }
        let _ = writeln!(s, "{:width$}  {ruler}", "");
        for (id, wc) in &cat.work_centres {
            let row = self.cells.get(id).cloned().unwrap_or_default();
            let _ = writeln!(s, "{:width$} [{row}]", wc.name);
        }
        s.push_str("```\n");
        s
    }
}

/// One line per event.
pub fn event_log(cat: &Catalog, events: &[Event], max_lines: usize) -> String {
    let mut s = String::from("| Time | Event |\n|---|---|\n");
    for e in events.iter().take(max_lines) {
        let (at, text) = match e {
            Event::WorkOrderStarted { id, item, at } => (*at, format!("WO {id} started: {}", name(cat, item))),
            Event::OperationCompleted { id, op, work_centre, at } => {
                let wc = cat.work_centres.get(work_centre).map_or_else(|| work_centre.to_string(), |w| w.name.clone());
                (*at, format!("WO {id} op {} done at {wc}", op + 1))
            }
            Event::WorkOrderCompleted { id, item, qty, at, .. } => {
                (*at, format!("**WO {id} completed: {qty} {} {}**", uom(cat, item), name(cat, item)))
            }
            Event::Shortage { id, item, needed, available, at, .. } => {
                (*at, format!("WO {id} short of {}: need {needed} {u}, have {available} {u}", name(cat, item), u = uom(cat, item)))
            }
            Event::WorkCentreIdle { work_centre, at } => {
                let wc = cat.work_centres.get(work_centre).map_or_else(|| work_centre.to_string(), |w| w.name.clone());
                (*at, format!("{wc} idle"))
            }
            Event::PurchaseReceived { id, item, qty, at, .. } => (*at, format!("PO {id} received: {qty} {} {}", uom(cat, item), name(cat, item))),
            Event::NodeDepleted { node, at } => (*at, format!("node {node} depleted")),
            Event::PurchaseCancelled { id, short, refund, at } => (*at, format!("PO {id} cancelled, {short} short, {refund} refunded")),
        };
        let _ = writeln!(s, "| {} | {text} |", fmt_time(at));
    }
    if events.len() > max_lines {
        let _ = writeln!(s, "| | ... {} more |", events.len() - max_lines);
    }
    s
}

/// Stock at one location.
pub fn stock_table(econ: &Economy, loc: &LocationId) -> String {
    let mut s = String::from("| Item | On hand | Reserved |\n|---|---|---|\n");
    if let Some(m) = econ.inventory.stock.get(loc) {
        for (id, st) in m {
            if st.on_hand.is_zero() && st.reserved.is_zero() {
                continue;
            }
            let u = uom(&econ.catalog, id);
            let _ = writeln!(s, "| {} | {} {u} | {} {u} |", name(&econ.catalog, id), st.on_hand, st.reserved);
        }
    }
    s
}
