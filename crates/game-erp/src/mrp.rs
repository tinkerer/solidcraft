//! Material requirements planning.
//!
//! [`run`] turns demands for end units into planned orders for everything below them. Items are
//! planned level by level (low-level code), so an item's gross requirements from every parent are
//! known before it is netted. For each item and location, in due-date order:
//!
//! 1. gross requirement from demands and from parents' planned orders,
//! 2. less what is available (on hand minus reserved, minus safety stock) and scheduled receipts
//!    (open work and purchase orders) due by then,
//! 3. is the net requirement, rounded up by the item's lot sizing into a planned order,
//! 4. which starts its lead time before it is due (the item's fixed lead time plus, for made
//!    items, the routing's machine time for that quantity),
//! 5. and whose components become gross requirements due at its start.
//!
//! A planned order that should have started before `now` is flagged late and reported as an
//! exception: the demand cannot be met on time from the current position. An open order that
//! would cover a requirement but is due after it is reported as an expedite exception.
//!
//! A bought item with approved suppliers is sourced by its sourcing rule
//! ([`Catalog::source`]): each planned purchase names its supplier, is sized in whole purchase
//! units with the supplier's minimum and multiple, costed at its price break, and released the
//! supplier's lead time before it is due. Made items start enough units to cover their routing's
//! yields, and their components are exploded from that start quantity.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::catalog::{Catalog, ItemId, LocationId, SupplierId};
use crate::error::ErpError;
use crate::inventory::Inventory;
use crate::qty::{Millis, Money, Qty};

/// Demands, receipts or planned orders in one run.
pub const MAX_MRP_ORDERS: usize = 100_000;

/// Independent demand: units the player (or the AI) wants delivered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Demand {
    /// What.
    pub item: ItemId,
    /// At which factory.
    pub location: LocationId,
    /// How many.
    pub qty: Qty,
    /// By when.
    pub due_ms: Millis,
}

/// Supply already on its way: an open work order or purchase order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduledReceipt {
    /// What.
    pub item: ItemId,
    /// Where it will arrive.
    pub location: LocationId,
    /// How much is still to come.
    pub qty: Qty,
    /// When it is expected.
    pub due_ms: Millis,
    /// The order it comes from, for expedite exceptions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<u64>,
}

/// Make it or buy it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrderKind {
    /// A work order.
    Make,
    /// A purchase order (from a resource node).
    Buy,
}

/// An order MRP proposes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedOrder {
    /// What.
    pub item: ItemId,
    /// Where.
    pub location: LocationId,
    /// How much (after lot sizing).
    pub qty: Qty,
    /// When it must start.
    pub start_ms: Millis,
    /// When it is needed.
    pub due_ms: Millis,
    /// Make or buy.
    pub kind: OrderKind,
    /// The start is before `now`: it cannot be on time.
    pub late: bool,
    /// The supplier, for purchases sourced from approved suppliers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supplier: Option<SupplierId>,
    /// The quantity in the supplier's purchase units.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purchase_qty: Option<Qty>,
    /// The purchase unit's symbol.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// Estimated landed cost in credits (goods at the price break, duty, freight).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub est_cost: Option<Money>,
}

/// The netting of one item at one location.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MrpRecord {
    /// What.
    pub item: ItemId,
    /// Where.
    pub location: LocationId,
    /// Low-level code.
    pub level: u32,
    /// Sum of gross requirements.
    pub gross: Qty,
    /// On hand minus reserved when the run started.
    pub available: Qty,
    /// Sum of scheduled receipts.
    pub scheduled: Qty,
    /// Safety stock kept back.
    pub safety: Qty,
    /// Requirements not covered by stock and receipts.
    pub net: Qty,
    /// Sum of planned order quantities.
    pub planned: Qty,
}

/// Something the planner should look at.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum MrpException {
    /// A planned order should have started already.
    LateStart {
        /// What.
        item: ItemId,
        /// Where.
        location: LocationId,
        /// How late the start is.
        late_by_ms: Millis,
    },
    /// An open order would cover a requirement but is due after it: bring it forward.
    Expedite {
        /// The open order.
        order: u64,
        /// What.
        item: ItemId,
        /// Where.
        location: LocationId,
        /// When the material is needed.
        need_ms: Millis,
        /// When the order is due.
        due_ms: Millis,
    },
}

/// The output of a run.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MrpResult {
    /// Planned orders, top level first.
    pub planned: Vec<PlannedOrder>,
    /// One record per item and location with requirements.
    pub records: Vec<MrpRecord>,
    /// Late starts.
    pub exceptions: Vec<MrpException>,
}

impl MrpResult {
    /// The total planned quantity of an item.
    pub fn planned_qty(&self, item: &ItemId) -> Qty {
        self.planned.iter().filter(|p| p.item == *item).fold(Qty::ZERO, |a, p| a.plus(p.qty).unwrap_or(Qty::MAX))
    }
}

/// Plans orders for `demands` given current stock and open orders.
pub fn run(cat: &Catalog, inv: &Inventory, demands: &[Demand], receipts: &[ScheduledReceipt], now: Millis) -> Result<MrpResult, ErpError> {
    if demands.len() > MAX_MRP_ORDERS || receipts.len() > MAX_MRP_ORDERS {
        return Err(ErpError::TooLarge { what: "MRP demands or receipts".into(), limit: MAX_MRP_ORDERS as u64 });
    }
    let llc = cat.low_level_codes()?;
    let max_level = llc.values().copied().max().unwrap_or(0);

    type Key = (ItemId, LocationId);
    let mut gross: BTreeMap<Key, Vec<(Millis, Qty)>> = BTreeMap::new();
    for d in demands {
        cat.item(&d.item)?;
        gross.entry((d.item.clone(), d.location.clone())).or_default().push((d.due_ms, d.qty));
    }
    let mut sched: BTreeMap<Key, Vec<(Millis, Qty, Option<u64>)>> = BTreeMap::new();
    for r in receipts {
        cat.item(&r.item)?;
        sched.entry((r.item.clone(), r.location.clone())).or_default().push((r.due_ms, r.qty, r.order));
    }
    let mut expedited: BTreeSet<u64> = BTreeSet::new();

    let mut out = MrpResult::default();
    for level in 0..=max_level {
        let keys: Vec<Key> = gross.keys().filter(|(i, _)| llc.get(i).copied().unwrap_or(0) == level).cloned().collect();
        for key in keys {
            let mut reqs = gross.remove(&key).unwrap_or_default();
            reqs.sort_by_key(|r| r.0);
            let mut recs = sched.get(&key).cloned().unwrap_or_default();
            recs.sort_by_key(|r| r.0);
            let (item_id, loc) = (&key.0, &key.1);
            let item = cat.item(item_id)?;
            let stock = inv.get(loc, item_id);
            let mut projected: i128 = i128::from(stock.available().as_milli()) - i128::from(item.safety_stock.as_milli());
            let mut record = MrpRecord {
                item: item_id.clone(),
                location: loc.clone(),
                level,
                gross: Qty::ZERO,
                available: stock.available(),
                scheduled: Qty::ZERO,
                safety: item.safety_stock,
                net: Qty::ZERO,
                planned: Qty::ZERO,
            };
            let mut next_rec = 0usize;
            for (due, q) in reqs {
                record.gross = record.gross.plus(q)?;
                while let Some(&(rd, rq, _)) = recs.get(next_rec) {
                    if rd > due {
                        break;
                    }
                    projected += i128::from(rq.as_milli());
                    record.scheduled = record.scheduled.plus(rq)?;
                    next_rec += 1;
                }
                projected -= i128::from(q.as_milli());
                if projected < 0 {
                    for &(rd, _, order) in recs.get(next_rec..).unwrap_or(&[]) {
                        if let Some(order) = order
                            && expedited.insert(order)
                        {
                            out.exceptions.push(MrpException::Expedite {
                                order,
                                item: item_id.clone(),
                                location: loc.clone(),
                                need_ms: due,
                                due_ms: rd,
                            });
                        }
                    }
                    let net = Qty::milli(i64::try_from(-projected).unwrap_or(i64::MAX))?;
                    let qty = plan(cat, &mut out, &mut gross, item_id, loc, net, due, now)?;
                    record.net = record.net.plus(net)?;
                    record.planned = record.planned.plus(qty)?;
                    projected += i128::from(qty.as_milli());
                }
            }
            // Later receipts, then top up safety stock if it is still short.
            for &(_, rq, _) in recs.get(next_rec..).unwrap_or(&[]) {
                projected += i128::from(rq.as_milli());
                record.scheduled = record.scheduled.plus(rq)?;
            }
            if projected < 0 {
                let net = Qty::milli(i64::try_from(-projected).unwrap_or(i64::MAX))?;
                let lead = match cat.usable_sources(item_id).first() {
                    Some(src) => cat.source_lead(src),
                    None => cat.lead_time(item_id, net)?,
                };
                let qty = plan(cat, &mut out, &mut gross, item_id, loc, net, now.saturating_add(lead), now)?;
                record.net = record.net.plus(net)?;
                record.planned = record.planned.plus(qty)?;
            }
            out.records.push(record);
        }
    }
    Ok(out)
}

/// Adds one planned order for `net` due at `due` and explodes it into its components' gross
/// requirements. Returns the lot-sized quantity.
fn plan(
    cat: &Catalog,
    out: &mut MrpResult,
    gross: &mut BTreeMap<(ItemId, LocationId), Vec<(Millis, Qty)>>,
    item_id: &ItemId,
    loc: &LocationId,
    net: Qty,
    due: Millis,
    now: Millis,
) -> Result<Qty, ErpError> {
    if out.planned.len() >= MAX_MRP_ORDERS {
        return Err(ErpError::TooLarge { what: "planned orders".into(), limit: MAX_MRP_ORDERS as u64 });
    }
    let item = cat.item(item_id)?;
    let qty = item.lot.order_qty(net)?;
    let kind = if item.kind.is_made() { OrderKind::Make } else { OrderKind::Buy };
    if kind == OrderKind::Buy {
        let sourced = cat.source(item_id, qty)?;
        if !sourced.is_empty() {
            let mut total = Qty::ZERO;
            for s in sourced {
                if out.planned.len() >= MAX_MRP_ORDERS {
                    return Err(ErpError::TooLarge { what: "planned orders".into(), limit: MAX_MRP_ORDERS as u64 });
                }
                let late = push_late(out, item_id, loc, due, now, s.lead_ms);
                total = total.plus(s.qty)?;
                out.planned.push(PlannedOrder {
                    item: item_id.clone(),
                    location: loc.clone(),
                    qty: s.qty,
                    start_ms: due.saturating_sub(s.lead_ms),
                    due_ms: due,
                    kind,
                    late,
                    supplier: Some(s.supplier),
                    purchase_qty: Some(s.purchase_qty),
                    unit: s.unit,
                    est_cost: Some(s.landed.total_credits),
                });
            }
            return Ok(total);
        }
    }
    let lead = cat.lead_time(item_id, qty)?;
    let start = due.saturating_sub(lead);
    let late = push_late(out, item_id, loc, due, now, lead);
    out.planned.push(PlannedOrder {
        item: item_id.clone(),
        location: loc.clone(),
        qty,
        start_ms: start,
        due_ms: due,
        kind,
        late,
        supplier: None,
        purchase_qty: None,
        unit: None,
        est_cost: None,
    });
    if kind == OrderKind::Make
        && let Some(bom) = cat.boms.get(item_id)
    {
        let started = cat.start_qty(item_id, qty)?;
        for l in &bom.lines {
            let need = l.requirement(started)?;
            gross.entry((l.component.clone(), loc.clone())).or_default().push((start, need));
        }
    }
    Ok(qty)
}

/// Flags an order that cannot start in time and records the exception.
fn push_late(out: &mut MrpResult, item: &ItemId, loc: &LocationId, due: Millis, now: Millis, lead: Millis) -> bool {
    let latest_on_time = now.saturating_add(lead);
    let late = due < latest_on_time;
    if late {
        out.exceptions.push(MrpException::LateStart { item: item.clone(), location: loc.clone(), late_by_ms: latest_on_time - due });
    }
    late
}
