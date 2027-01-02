//! Markdown reports: an indented bill of materials, standard costs, an MRP plan, a work-centre
//! timeline, the event log and stock. The wiki's sample factory run is produced by
//! [`crate::sample::sample_report`] with these.
//!
//! Purchasing reports: the purchase plan, open supplier orders, shortages with the order that
//! fixes them, spend by supplier, category and procurement class, the longest lead times,
//! single-source risks and stock in stock and purchase units. Each has a data form (rows an
//! editor panel or a game UI can draw) and a markdown table.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use crate::catalog::{Catalog, ItemId, LocationId, SupplierId, WorkCentreId};
use crate::costing::StandardCost;
use crate::error::ErpError;
use crate::mrp::{MrpResult, OrderKind};
use crate::qty::{Millis, Money, Qty, fmt_time};
use crate::sim::{Economy, Event, PoStatus, WoStatus};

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
            Event::PoShipped { id, item, qty, eta, at } => {
                (*at, format!("PO {id} shipped: {qty} {} {}, due {}", uom(cat, item), name(cat, item), fmt_time(*eta)))
            }
            Event::PoDelivered { id, item, qty, complete, late_by_ms, at, .. } => {
                let late = if *late_by_ms > 0 { format!(", {} late", fmt_duration(*late_by_ms)) } else { String::new() };
                let part = if *complete { "delivered" } else { "part delivered" };
                (*at, format!("PO {id} {part}: {qty} {} {}{late}", uom(cat, item), name(cat, item)))
            }
            Event::PoLate { id, item, promised_ms, at } => (*at, format!("PO {id} late: {} promised {}", name(cat, item), fmt_time(*promised_ms))),
            Event::LotExpired { item, qty, at, .. } => (*at, format!("{qty} {} {} expired", uom(cat, item), name(cat, item))),
            Event::SentToSubcontractor { id, supplier, qty, back_ms, at, .. } => {
                (*at, format!("WO {id} sent to {}: {qty}, back {}", supplier_name(cat, supplier), fmt_time(*back_ms)))
            }
            Event::ReturnedFromSubcontractor { id, supplier, at, .. } => (*at, format!("WO {id} back from {}", supplier_name(cat, supplier))),
            Event::SubcontractHeld { id, supplier, needed, at } => {
                (*at, format!("WO {id} waits for credits to pay {} ({needed})", supplier_name(cat, supplier)))
            }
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

fn supplier_name(cat: &Catalog, id: &SupplierId) -> String {
    cat.suppliers.get(id).map_or_else(|| id.to_string(), |s| s.name.clone())
}

/// A duration as `1d 2h`, `3h 05m` or `40m`.
pub fn fmt_duration(ms: Millis) -> String {
    let (d, h, m) = (ms / 86_400_000, (ms / 3_600_000) % 24, (ms / 60_000) % 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m:02}m")
    } else if m > 0 {
        format!("{m}m")
    } else {
        format!("{ms}ms")
    }
}

/// The purchases in an MRP plan: what to order, from whom, when to release it, when it is due
/// and its estimated landed cost.
pub fn purchase_plan(cat: &Catalog, plan: &MrpResult) -> String {
    let mut s = String::from("| Item | Supplier | Qty | Purchase qty | Release | Due | Est. cost | Late |\n|---|---|---|---|---|---|---|---|\n");
    for p in plan.planned.iter().filter(|p| p.kind == OrderKind::Buy) {
        let supplier = p.supplier.as_ref().map_or_else(|| "(resource node)".to_string(), |x| supplier_name(cat, x));
        let pq = match (&p.purchase_qty, &p.unit) {
            (Some(q), Some(u)) => format!("{q} {u}"),
            (Some(q), None) => format!("{q} {}", uom(cat, &p.item)),
            _ => String::new(),
        };
        let cost = p.est_cost.map_or_else(String::new, |c| c.to_string());
        let _ = writeln!(
            s,
            "| {} | {supplier} | {} {} | {pq} | {} | {} | {cost} | {} |",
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

/// Open supplier purchase orders: status, what has arrived, the promised date of the next
/// delivery and whether it is late (past its promise, or promised after it is needed).
pub fn open_pos(econ: &Economy) -> String {
    let cat = &econ.catalog;
    let mut s = String::from("| PO | Item | Supplier | Ordered | Received | Status | ETA | Cost | Flag |\n|---|---|---|---|---|---|---|---|---|\n");
    for p in econ.supplier_pos.values().filter(|p| p.status.is_open()) {
        let u = uom(cat, &p.item);
        let eta = p.eta_ms();
        let flag = match (eta, p.need_ms) {
            (Some(e), _) if e < econ.clock_ms => "late",
            (Some(e), Some(n)) if e > n => "expedite",
            _ => "",
        };
        let _ = writeln!(
            s,
            "| {} | {} | {} | {} {u} | {} {u} | {} | {} | {} | {flag} |",
            p.id,
            name(cat, &p.item),
            supplier_name(cat, &p.supplier),
            p.qty,
            p.received,
            p.status.label(),
            eta.map_or_else(String::new, fmt_time),
            p.total_credits,
        );
    }
    s
}

/// A component a released work order is waiting for, and the open order that will bring it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortageRow {
    /// The waiting work order.
    pub work_order: u64,
    /// The short component.
    pub item: ItemId,
    /// Factory.
    pub location: LocationId,
    /// Needed for the whole kit.
    pub needed: Qty,
    /// Available now.
    pub available: Qty,
    /// The open order due first that brings the component there (work, resource-node or
    /// supplier order), and when it is due; none: nothing is on order.
    pub fix: Option<(u64, Millis)>,
}

/// Every component short for a released work order, in priority order.
pub fn shortages(econ: &Economy) -> Result<Vec<ShortageRow>, ErpError> {
    let receipts = econ.scheduled_receipts();
    let mut released: Vec<_> = econ.work_orders.values().filter(|w| w.status == WoStatus::Released).collect();
    released.sort_by_key(|w| (w.due_ms, w.id));
    let mut out = Vec::new();
    for wo in released {
        for (c, needed) in econ.kit(&wo.item, wo.qty)? {
            let available = econ.inventory.get(&wo.location, &c).available();
            if available >= needed {
                continue;
            }
            let fix = receipts
                .iter()
                .filter(|r| r.item == c && r.location == wo.location && r.order.is_some_and(|o| o != wo.id))
                .filter_map(|r| r.order.map(|o| (r.due_ms, o)))
                .min()
                .map(|(due, o)| (o, due));
            out.push(ShortageRow { work_order: wo.id, item: c, location: wo.location.clone(), needed, available, fix });
        }
    }
    Ok(out)
}

/// Shortages as a table.
pub fn shortage_table(econ: &Economy) -> Result<String, ErpError> {
    let cat = &econ.catalog;
    let mut s = String::from("| WO | Short of | Need | Have | Fixed by | ETA |\n|---|---|---|---|---|---|\n");
    for r in shortages(econ)? {
        let u = uom(cat, &r.item);
        let (by, eta) = match r.fix {
            Some((o, t)) => {
                let kind = if econ.supplier_pos.contains_key(&o) || econ.purchase_orders.contains_key(&o) { "PO" } else { "WO" };
                (format!("{kind} {o}"), fmt_time(t))
            }
            None => ("nothing on order".to_string(), String::new()),
        };
        let _ = writeln!(s, "| {} | {} | {} {u} | {} {u} | {by} | {eta} |", r.work_order, name(cat, &r.item), r.needed, r.available);
    }
    Ok(s)
}

/// Credits spent, by supplier, spend category and procurement class.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Spend {
    /// By supplier name (resource nodes as `node <id>`).
    pub by_supplier: BTreeMap<String, Money>,
    /// By the item's category (`uncategorised` when unset; outside operations as `subcontract`).
    pub by_category: BTreeMap<String, Money>,
    /// By procurement class label.
    pub by_class: BTreeMap<String, Money>,
    /// Everything.
    pub total: Money,
}

impl Spend {
    fn add(&mut self, supplier: String, category: String, class: &str, m: Money) -> Result<(), ErpError> {
        for (map, k) in [(&mut self.by_supplier, supplier), (&mut self.by_category, category), (&mut self.by_class, class.to_string())] {
            let e = map.entry(k).or_insert(Money::ZERO);
            *e = e.plus(m)?;
        }
        self.total = self.total.plus(m)?;
        Ok(())
    }
}

/// What the economy has spent on supplier orders (cancelled ones only for what arrived),
/// resource-node orders (what was delivered) and subcontractors.
pub fn spend(econ: &Economy) -> Result<Spend, ErpError> {
    let cat = &econ.catalog;
    let mut out = Spend::default();
    let cat_of = |item: &ItemId| cat.items.get(item).and_then(|i| i.category.clone()).unwrap_or_else(|| "uncategorised".into());
    let class_of = |item: &ItemId| cat.items.get(item).map_or("", |i| i.procurement_class().label());
    for p in econ.supplier_pos.values() {
        let m = if p.status == crate::sim::SpoStatus::Cancelled {
            p.total_credits.ratio(i128::from(p.received.as_milli()), i128::from(p.qty.as_milli()))?
        } else {
            p.total_credits
        };
        out.add(supplier_name(cat, &p.supplier), cat_of(&p.item), class_of(&p.item), m)?;
    }
    for p in econ.purchase_orders.values() {
        let m = if p.status == PoStatus::Cancelled { p.price.times(p.received)? } else { p.price.times(p.qty)? };
        out.add(format!("node {}", p.node), cat_of(&p.item), class_of(&p.item), m)?;
    }
    for w in econ.work_orders.values() {
        if w.subcontract_cost == Money::ZERO {
            continue;
        }
        let mut per: BTreeMap<SupplierId, Money> = BTreeMap::new();
        if let Some(r) = cat.routings.get(&w.item) {
            // Attribute the order's outside spend to the subcontractors of the operations it
            // has been through (or is at), split evenly when there are several.
            let subs: Vec<&SupplierId> = r
                .operations
                .iter()
                .enumerate()
                .filter(|(i, _)| *i < w.op_index || (*i == w.op_index && w.outside.is_some()) || w.completed_ms.is_some())
                .filter_map(|(_, o)| o.subcontract.as_ref().map(|s| &s.supplier))
                .collect();
            let n = i128::try_from(subs.len()).unwrap_or(1).max(1);
            for s in subs {
                let e = per.entry(s.clone()).or_insert(Money::ZERO);
                *e = e.plus(w.subcontract_cost.ratio(1, n)?)?;
            }
        }
        if per.is_empty() {
            out.add("subcontract".into(), "subcontract".into(), "make", w.subcontract_cost)?;
        }
        for (s, m) in per {
            out.add(supplier_name(cat, &s), "subcontract".into(), "make", m)?;
        }
    }
    Ok(out)
}

/// Spend as three small tables.
pub fn spend_table(econ: &Economy) -> Result<String, ErpError> {
    let sp = spend(econ)?;
    let mut s = String::new();
    for (title, map) in [("Supplier", &sp.by_supplier), ("Category", &sp.by_category), ("Class", &sp.by_class)] {
        let _ = writeln!(s, "| {title} | Spend |\n|---|---|");
        for (k, v) in map {
            let _ = writeln!(s, "| {k} | {v} |");
        }
        s.push('\n');
    }
    let _ = writeln!(s, "Total: {}", sp.total);
    Ok(s)
}

/// A bought item's purchase lead time and where it comes from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeadRow {
    /// The item.
    pub item: ItemId,
    /// The lead time of its first usable source (or its own lead time without suppliers).
    pub lead_ms: Millis,
    /// That source's supplier.
    pub supplier: Option<SupplierId>,
}

/// The `n` bought items with the longest purchase lead times, longest first (ties by id).
pub fn longest_leads(cat: &Catalog, n: usize) -> Vec<LeadRow> {
    let mut v: Vec<LeadRow> = cat
        .items
        .values()
        .filter(|i| !i.kind.is_made())
        .map(|i| match cat.usable_sources(&i.id).first() {
            Some(src) => LeadRow { item: i.id.clone(), lead_ms: cat.source_lead(src), supplier: Some(src.supplier.clone()) },
            None => LeadRow { item: i.id.clone(), lead_ms: i.lead_time_ms, supplier: None },
        })
        .collect();
    v.sort_by(|a, b| b.lead_ms.cmp(&a.lead_ms).then_with(|| a.item.cmp(&b.item)));
    v.truncate(n);
    v
}

/// Longest lead times as a table.
pub fn lead_table(cat: &Catalog, n: usize) -> String {
    let mut s = String::from("| Item | Lead time | Supplier |\n|---|---|---|\n");
    for r in longest_leads(cat, n) {
        let sup = r.supplier.as_ref().map_or_else(String::new, |x| supplier_name(cat, x));
        let _ = writeln!(s, "| {} | {} | {sup} |", name(cat, &r.item), fmt_duration(r.lead_ms));
    }
    s
}

/// A supply risk: an item or outside operation that depends on one supplier.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceRisk {
    /// The item bought, or the made item whose operation is outside.
    pub item: ItemId,
    /// The one supplier (none: no usable source at all).
    pub supplier: Option<SupplierId>,
    /// Why: `declared single source`, `one approved source`, `no usable source` or
    /// `outside operation <name>`.
    pub reason: String,
}

/// Single-source risks: bought items declared single-source or with at most one approved,
/// unblocked source, and outside operations (one subcontractor each).
pub fn single_source_risks(cat: &Catalog) -> Vec<SourceRisk> {
    let mut out = Vec::new();
    for (item, s) in &cat.sourcing {
        if !cat.single_source(item) {
            continue;
        }
        let active: Vec<&SupplierId> = s.sources.iter().filter(|x| !x.blocked).map(|x| &x.supplier).collect();
        let reason = if s.single_source {
            "declared single source"
        } else if active.is_empty() {
            "no usable source"
        } else {
            "one approved source"
        };
        out.push(SourceRisk { item: item.clone(), supplier: active.first().map(|x| (*x).clone()), reason: reason.into() });
    }
    for (item, r) in &cat.routings {
        for op in &r.operations {
            if let Some(sub) = &op.subcontract {
                out.push(SourceRisk { item: item.clone(), supplier: Some(sub.supplier.clone()), reason: format!("outside operation {}", op.name) });
            }
        }
    }
    out
}

/// Single-source risks as a table.
pub fn risk_table(cat: &Catalog) -> String {
    let mut s = String::from("| Item | Supplier | Why |\n|---|---|---|\n");
    for r in single_source_risks(cat) {
        let sup = r.supplier.as_ref().map_or_else(String::new, |x| supplier_name(cat, x));
        let _ = writeln!(s, "| {} | {sup} | {} |", name(cat, &r.item), r.reason);
    }
    s
}

/// Stock at one location in stock units and, for items bought in a purchase unit, in that unit.
pub fn stock_table_dual(econ: &Economy, loc: &LocationId) -> String {
    let cat = &econ.catalog;
    let mut s = String::from("| Item | On hand | In purchase units | Reserved |\n|---|---|---|---|\n");
    if let Some(m) = econ.inventory.stock.get(loc) {
        for (id, st) in m {
            if st.on_hand.is_zero() && st.reserved.is_zero() {
                continue;
            }
            let u = uom(cat, id);
            let pu =
                cat.report_unit(id).map_or_else(String::new, |src| format!("{} {}", src.to_purchase(st.on_hand), src.unit_symbol().unwrap_or("")));
            let _ = writeln!(s, "| {} | {} {u} | {pu} | {} {u} |", name(cat, id), st.on_hand, st.reserved);
        }
    }
    s
}
