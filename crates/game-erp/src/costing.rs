//! Standard cost roll-up.
//!
//! Raw and purchased items cost their standard price, or, when they have approved suppliers,
//! the landed cost per stock unit (goods at the price break, duty and freight, in credits) of
//! the smallest order their sourcing rule places. A made item costs its material (each
//! component's rolled-up cost times the quantity per, scrap and yields included) plus its
//! conversion (each operation's machine time at the work centre's hourly rate, setup spread over
//! the item's minimum lot or one unit, and each subcontracted operation's charge). Items are
//! costed from the bottom of the structure up, by low-level code, so every component is costed
//! before its parents.
//!
//! [`breakdown`] splits the same costs into raw material, purchased parts, subcontract and
//! labour/machine through every level; [`work_order_cost`] does it for one work order.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::catalog::{Catalog, Item, ItemId};
use crate::error::ErpError;
use crate::purchasing::ProcurementClass;
use crate::qty::{HOUR_MS, Money, Qty};
use crate::sim::Economy;

/// The standard cost of one unit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StandardCost {
    /// Components (or the purchase price).
    pub material: Money,
    /// Machine and labour time.
    pub conversion: Money,
    /// `material + conversion`.
    pub total: Money,
}

/// Cost split by where it comes from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CostBreakdown {
    /// Raw material.
    pub raw: Money,
    /// Bought-in parts and consumables.
    pub purchased: Money,
    /// Outside operations.
    pub subcontract: Money,
    /// Machine and labour time in house.
    pub labour: Money,
    /// The sum.
    pub total: Money,
}

impl CostBreakdown {
    fn add_scaled(&mut self, other: &CostBreakdown, qty: Qty) -> Result<(), ErpError> {
        self.raw = self.raw.plus(other.raw.times(qty)?)?;
        self.purchased = self.purchased.plus(other.purchased.times(qty)?)?;
        self.subcontract = self.subcontract.plus(other.subcontract.times(qty)?)?;
        self.labour = self.labour.plus(other.labour.times(qty)?)?;
        Ok(())
    }

    fn sum(mut self) -> Result<CostBreakdown, ErpError> {
        self.total = self.raw.plus(self.purchased)?.plus(self.subcontract)?.plus(self.labour)?;
        Ok(self)
    }
}

/// The cost of one stock unit of a bought item: goods at the price break plus duty, in credits,
/// per unit of the smallest order (one unit, sized up to whole purchase units and the minimum)
/// its sourcing rule places; or its standard cost when it has no usable supplier. Freight is per
/// order and shows in purchase order totals and spend, not here.
pub fn bought_unit_cost(cat: &Catalog, id: &ItemId) -> Result<Money, ErpError> {
    let item = cat.item(id)?;
    let lines = cat.source(id, Qty::ONE)?;
    if lines.is_empty() {
        return Ok(item.standard_cost);
    }
    let (mut total, mut qty) = (Money::ZERO, Qty::ZERO);
    for l in &lines {
        total = total.plus(cat.to_credits(l.landed.goods.plus(l.landed.duty)?, l.landed.currency.as_ref())?)?;
        qty = qty.plus(l.qty)?;
    }
    total.ratio(1000, i128::from(qty.as_milli()))
}

/// Labour and subcontract cost of one good unit of a made item.
fn conversion(cat: &Catalog, id: &ItemId, item: &Item) -> Result<(Money, Money), ErpError> {
    let (mut labour, mut sub) = (Money::ZERO, Money::ZERO);
    let Some(r) = cat.routings.get(id) else { return Ok((labour, sub)) };
    let lot = if item.lot.min > Qty::ONE { item.lot.min } else { Qty::ONE };
    let lot_milli = i128::from(lot.as_milli().max(1));
    let inputs = r.input_qtys(lot, false)?;
    for (op, input) in r.operations.iter().zip(inputs) {
        if let Some(s) = &op.subcontract {
            sub = sub.plus(s.cost(cat, input)?.ratio(1000, lot_milli)?)?;
            continue;
        }
        let wc = cat.work_centre(&op.work_centre)?;
        // Machine-milliseconds per good unit, times 1000 to keep the setup share exact:
        // (setup * 1000 / lot_milli + run * input / lot) ms.
        let ms_x1000 =
            i128::from(op.setup_ms) * 1_000_000 / lot_milli + i128::from(op.run_ms_per_unit) * 1000 * i128::from(input.as_milli()) / lot_milli;
        labour = labour.plus(wc.rate_per_hour.ratio(ms_x1000, i128::from(HOUR_MS) * 1000)?)?;
    }
    Ok((labour, sub))
}

/// Items deepest first, ties by id, so components are costed before their parents.
fn bottom_up(cat: &Catalog) -> Result<Vec<ItemId>, ErpError> {
    let llc = cat.low_level_codes()?;
    let mut order: Vec<(&ItemId, u32)> = llc.iter().map(|(k, v)| (k, *v)).collect();
    order.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    Ok(order.into_iter().map(|(k, _)| k.clone()).collect())
}

/// Rolls up the standard cost of every item in the catalog.
pub fn roll_up(cat: &Catalog) -> Result<BTreeMap<ItemId, StandardCost>, ErpError> {
    let mut out: BTreeMap<ItemId, StandardCost> = BTreeMap::new();
    for id in bottom_up(cat)? {
        let item = cat.item(&id)?;
        let cost = if !item.kind.is_made() {
            let c = bought_unit_cost(cat, &id)?;
            StandardCost { material: c, conversion: Money::ZERO, total: c }
        } else {
            let mut material = Money::ZERO;
            if let Some(bom) = cat.boms.get(&id) {
                let start = cat.routings.get(&id).map_or(Ok(Qty::ONE), |r| r.start_qty(Qty::ONE, false))?;
                for l in &bom.lines {
                    let per = l.requirement(start)?;
                    let c = out.get(&l.component).map(|c| c.total).unwrap_or(Money::ZERO);
                    material = material.plus(c.times(per)?)?;
                }
            }
            let (labour, sub) = conversion(cat, &id, item)?;
            let conversion = labour.plus(sub)?;
            StandardCost { material, conversion, total: material.plus(conversion)? }
        };
        out.insert(id, cost);
    }
    Ok(out)
}

/// The cost of one unit of every item split into raw material, purchased parts, subcontract and
/// labour, through every level of the structure.
pub fn breakdown(cat: &Catalog) -> Result<BTreeMap<ItemId, CostBreakdown>, ErpError> {
    let mut out: BTreeMap<ItemId, CostBreakdown> = BTreeMap::new();
    for id in bottom_up(cat)? {
        let item = cat.item(&id)?;
        let mut b = CostBreakdown::default();
        if !item.kind.is_made() {
            let c = bought_unit_cost(cat, &id)?;
            match item.procurement_class() {
                ProcurementClass::Raw => b.raw = c,
                _ => b.purchased = c,
            }
        } else {
            if let Some(bom) = cat.boms.get(&id) {
                let start = cat.routings.get(&id).map_or(Ok(Qty::ONE), |r| r.start_qty(Qty::ONE, false))?;
                for l in &bom.lines {
                    let per = l.requirement(start)?;
                    let c = out.get(&l.component).copied().unwrap_or_default();
                    b.add_scaled(&c, per)?;
                }
            }
            let (labour, sub) = conversion(cat, &id, item)?;
            b.labour = b.labour.plus(labour)?;
            b.subcontract = b.subcontract.plus(sub)?;
        }
        out.insert(id, b.sum()?);
    }
    Ok(out)
}

/// The cost of one work order: its kit at the components' rolled-up costs, its in-house
/// operations at the work centres' rates, and its outside operations at what was paid (or, for
/// those not yet sent, the subcontractor's charge).
pub fn work_order_cost(econ: &Economy, id: u64) -> Result<CostBreakdown, ErpError> {
    let cat = &econ.catalog;
    let wo = econ.work_orders.get(&id).ok_or(ErpError::UnknownOrder(id))?;
    let unit = breakdown(cat)?;
    let mut b = CostBreakdown::default();
    for (c, q) in econ.kit(&wo.item, wo.qty)? {
        b.add_scaled(&unit.get(&c).copied().unwrap_or_default(), q)?;
    }
    b.subcontract = b.subcontract.plus(wo.subcontract_cost)?;
    if let Some(r) = cat.routings.get(&wo.item) {
        let inputs = cat.op_input_qtys(&wo.item, wo.qty)?;
        for (i, (op, q)) in r.operations.iter().zip(inputs).enumerate() {
            match &op.subcontract {
                Some(s) => {
                    let paid = i < wo.op_index || (i == wo.op_index && wo.outside.is_some()) || wo.completed_ms.is_some();
                    if !paid {
                        b.subcontract = b.subcontract.plus(s.cost(cat, q)?)?;
                    }
                }
                None => {
                    let wc = cat.work_centre(&op.work_centre)?;
                    b.labour = b.labour.plus(wc.rate_per_hour.ratio(i128::from(op.duration(q)?), i128::from(HOUR_MS))?)?;
                }
            }
        }
    }
    b.sum()
}
