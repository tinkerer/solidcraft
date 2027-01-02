//! Standard cost roll-up.
//!
//! Raw and purchased items cost their standard price. A made item costs its material (each
//! component's rolled-up cost times the quantity per, scrap included) plus its conversion (each
//! operation's machine time at the work centre's hourly rate, setup spread over the item's
//! minimum lot or one unit). Items are costed from the bottom of the structure up, by low-level
//! code, so every component is costed before its parents.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::catalog::{Catalog, ItemId};
use crate::error::ErpError;
use crate::qty::{HOUR_MS, Money, Qty};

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

/// Rolls up the standard cost of every item in the catalog.
pub fn roll_up(cat: &Catalog) -> Result<BTreeMap<ItemId, StandardCost>, ErpError> {
    let llc = cat.low_level_codes()?;
    let mut order: Vec<(&ItemId, u32)> = llc.iter().map(|(k, v)| (k, *v)).collect();
    // Deepest first; ties by id so the result never depends on map order.
    order.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    let mut out: BTreeMap<ItemId, StandardCost> = BTreeMap::new();
    for (id, _) in order {
        let item = cat.item(id)?;
        let cost = if !item.kind.is_made() {
            StandardCost { material: item.standard_cost, conversion: Money::ZERO, total: item.standard_cost }
        } else {
            let mut material = Money::ZERO;
            if let Some(bom) = cat.boms.get(id) {
                for l in &bom.lines {
                    let per = l.requirement(Qty::ONE)?;
                    let c = out.get(&l.component).map(|c| c.total).unwrap_or(Money::ZERO);
                    material = material.plus(c.times(per)?)?;
                }
            }
            let mut conversion = Money::ZERO;
            if let Some(r) = cat.routings.get(id) {
                let lot = if item.lot.min > Qty::ONE { item.lot.min } else { Qty::ONE };
                for op in &r.operations {
                    let wc = cat.work_centre(&op.work_centre)?;
                    // Machine-milliseconds per unit, times 1000 to keep the setup share exact:
                    // (setup * 1000 / lot_milli + run) ms.
                    let ms_x1000 = i128::from(op.setup_ms) * 1_000_000 / i128::from(lot.as_milli().max(1)) + i128::from(op.run_ms_per_unit) * 1000;
                    conversion = conversion.plus(wc.rate_per_hour.ratio(ms_x1000, i128::from(HOUR_MS) * 1000)?)?;
                }
            }
            StandardCost { material, conversion, total: material.plus(conversion)? }
        };
        out.insert(id.clone(), cost);
    }
    Ok(out)
}
