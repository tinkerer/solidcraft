//! Master data: items, bills of materials, routings and work centres.
//!
//! A [`Catalog`] is what a faction knows how to make. It is checked as it is built (every
//! reference resolves, no bill of materials contains itself, nothing is deeper or larger than
//! [`limits`]) and once more by [`Catalog::validate`] after it is read from a save game.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::error::ErpError;
use crate::qty::{Millis, Money, Qty};

/// Bounds on hostile input.
pub mod limits {
    /// Items in one catalog.
    pub const MAX_ITEMS: usize = 100_000;
    /// Lines in one bill of materials.
    pub const MAX_BOM_LINES: usize = 1_000;
    /// Levels below an end unit (its low-level code may not exceed this).
    pub const MAX_DEPTH: u32 = 32;
    /// Lines in one exploded bill of materials.
    pub const MAX_EXPLOSION_LINES: usize = 200_000;
    /// Operations in one routing.
    pub const MAX_OPERATIONS: usize = 100;
    /// Work centres in one catalog.
    pub const MAX_WORK_CENTRES: usize = 10_000;
    /// Parallel machines in one work centre.
    pub const MAX_MACHINES: u32 = 10_000;
    /// Shift windows in one pattern.
    pub const MAX_SHIFTS: usize = 64;
    /// Bytes in an id.
    pub const MAX_ID_LEN: usize = 128;
    /// Bytes in a display name.
    pub const MAX_NAME_LEN: usize = 256;
    /// The longest time any single duration may be: a year.
    pub const MAX_DURATION_MS: u64 = 365 * 24 * 3_600_000;
    /// Scrap allowance in thousandths (100%).
    pub const MAX_SCRAP_PERMILLE: u32 = 1_000;
}

macro_rules! id_type {
    ($(#[$m:meta])* $name:ident, $what:literal) => {
        $(#[$m])*
        #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub String);

        impl $name {
            /// A new id, checked for length and characters.
            pub fn new(s: impl Into<String>) -> Result<Self, ErpError> {
                let s = s.into();
                check_id(&s, $what)?;
                Ok(Self(s))
            }

            /// The id's text.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

id_type!(
    /// An item: a raw material, part, subassembly or end unit.
    ItemId,
    "item id"
);
id_type!(
    /// A work centre: a group of identical machines or crews.
    WorkCentreId,
    "work centre id"
);
id_type!(
    /// A stock location, usually one factory.
    LocationId,
    "location id"
);
id_type!(
    /// A resource node (a mine, well or supplier) that sells an item.
    NodeId,
    "resource node id"
);

pub(crate) fn check_id(s: &str, what: &str) -> Result<(), ErpError> {
    if s.is_empty() || s.len() > limits::MAX_ID_LEN {
        return Err(ErpError::Invalid(format!("{what} must be 1 to {} bytes", limits::MAX_ID_LEN)));
    }
    if !s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ':')) {
        return Err(ErpError::Invalid(format!("{what} `{s}` may only use letters, digits, - _ . :")));
    }
    Ok(())
}

fn check_name(s: &str) -> Result<(), ErpError> {
    if s.len() > limits::MAX_NAME_LEN {
        return Err(ErpError::TooLarge { what: "name".into(), limit: limits::MAX_NAME_LEN as u64 });
    }
    Ok(())
}

fn check_duration(ms: Millis, what: &str) -> Result<(), ErpError> {
    if ms > limits::MAX_DURATION_MS {
        return Err(ErpError::TooLarge { what: what.into(), limit: limits::MAX_DURATION_MS });
    }
    Ok(())
}

/// What an item is in the supply chain.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    /// Extracted from a resource node (ore, oil, rubber).
    Raw,
    /// Bought finished from a supplier node (engines, optics).
    Purchased,
    /// Made in a factory from its bill of materials.
    Manufactured,
    /// A finished unit the factory delivers to the battlefield.
    EndUnit,
}

impl ItemKind {
    /// Whether the item is made (has a bill of materials and a routing) rather than bought.
    pub fn is_made(self) -> bool {
        matches!(self, ItemKind::Manufactured | ItemKind::EndUnit)
    }

    /// A short label for reports.
    pub fn label(self) -> &'static str {
        match self {
            ItemKind::Raw => "raw",
            ItemKind::Purchased => "purchased",
            ItemKind::Manufactured => "made",
            ItemKind::EndUnit => "end unit",
        }
    }
}

/// Unit of measure of an item's quantities.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Uom {
    /// Pieces.
    Each,
    /// Kilograms (a milli-quantity is a gram).
    Kilogram,
    /// Litres.
    Litre,
    /// Metres.
    Metre,
    /// Square metres.
    SquareMetre,
}

impl Uom {
    /// The symbol for reports.
    pub fn symbol(self) -> &'static str {
        match self {
            Uom::Each => "ea",
            Uom::Kilogram => "kg",
            Uom::Litre => "l",
            Uom::Metre => "m",
            Uom::SquareMetre => "m2",
        }
    }
}

/// How MRP rounds a net requirement into an order quantity: at least `min`, then up to a multiple
/// of `multiple`. Both zero is lot-for-lot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LotSizing {
    /// The smallest order.
    #[serde(default)]
    pub min: Qty,
    /// Orders are whole multiples of this (zero: any quantity).
    #[serde(default)]
    pub multiple: Qty,
}

impl LotSizing {
    /// Lot-for-lot: order exactly the net requirement.
    pub const LOT_FOR_LOT: LotSizing = LotSizing { min: Qty::ZERO, multiple: Qty::ZERO };

    /// The order quantity for a net requirement (zero stays zero).
    pub fn order_qty(&self, net: Qty) -> Result<Qty, ErpError> {
        if net.is_zero() {
            return Ok(Qty::ZERO);
        }
        let q = if net < self.min { self.min } else { net };
        q.round_up_to(self.multiple)
    }
}

/// An item in the catalog.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    /// Its id.
    pub id: ItemId,
    /// A display name.
    pub name: String,
    /// Raw, purchased, made or end unit.
    pub kind: ItemKind,
    /// Unit of measure.
    pub uom: Uom,
    /// Fixed lead time: for bought items the delivery time, for made items the queue and move
    /// time added to the routing's own time.
    #[serde(default)]
    pub lead_time_ms: Millis,
    /// Lot sizing for planned orders.
    #[serde(default)]
    pub lot: LotSizing,
    /// Stock MRP keeps in reserve.
    #[serde(default)]
    pub safety_stock: Qty,
    /// Standard price per unit for raw and purchased items (made items roll up, see
    /// [`crate::costing`]).
    #[serde(default)]
    pub standard_cost: Money,
    /// Mass of one unit in kilograms, when known (from the design's mass properties).
    #[serde(default)]
    pub unit_mass_kg: Option<Qty>,
}

impl Item {
    /// A new item with no lead time, lot-for-lot, no safety stock and no cost.
    pub fn new(id: &str, name: &str, kind: ItemKind, uom: Uom) -> Result<Item, ErpError> {
        check_name(name)?;
        Ok(Item {
            id: ItemId::new(id)?,
            name: name.to_string(),
            kind,
            uom,
            lead_time_ms: 0,
            lot: LotSizing::LOT_FOR_LOT,
            safety_stock: Qty::ZERO,
            standard_cost: Money::ZERO,
            unit_mass_kg: None,
        })
    }

    /// With a lead time.
    pub fn lead_time(mut self, ms: Millis) -> Item {
        self.lead_time_ms = ms;
        self
    }

    /// With a standard cost per unit.
    pub fn cost(mut self, c: Money) -> Item {
        self.standard_cost = c;
        self
    }

    /// With lot sizing.
    pub fn lot(mut self, lot: LotSizing) -> Item {
        self.lot = lot;
        self
    }

    /// With safety stock.
    pub fn safety(mut self, q: Qty) -> Item {
        self.safety_stock = q;
        self
    }

    fn validate(&self) -> Result<(), ErpError> {
        check_id(self.id.as_str(), "item id")?;
        check_name(&self.name)?;
        check_duration(self.lead_time_ms, "lead time")?;
        if self.standard_cost < Money::ZERO {
            return Err(ErpError::Invalid(format!("item `{}` has a negative cost", self.id)));
        }
        Ok(())
    }
}

/// One line of a bill of materials: `qty_per` of `component` for each unit of the parent, plus a
/// scrap allowance in thousandths (100 is 10% extra).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BomLine {
    /// The component item.
    pub component: ItemId,
    /// Quantity per one unit of the parent.
    pub qty_per: Qty,
    /// Extra consumed for scrap, in thousandths of `qty_per`.
    #[serde(default)]
    pub scrap_permille: u32,
}

impl BomLine {
    /// A line.
    pub fn new(component: &ItemId, qty_per: Qty, scrap_permille: u32) -> BomLine {
        BomLine { component: component.clone(), qty_per, scrap_permille }
    }

    /// What this line consumes to make `parent_qty` of the parent.
    pub fn requirement(&self, parent_qty: Qty) -> Result<Qty, ErpError> {
        self.qty_per.times_qty(parent_qty)?.with_scrap(self.scrap_permille)
    }
}

/// A single-level bill of materials.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bom {
    /// The components for one unit of the parent.
    pub lines: Vec<BomLine>,
}

/// One step of a routing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Operation {
    /// What happens ("cut plate", "weld hull").
    pub name: String,
    /// Where.
    pub work_centre: WorkCentreId,
    /// Once per work order.
    #[serde(default)]
    pub setup_ms: Millis,
    /// Per unit made.
    #[serde(default)]
    pub run_ms_per_unit: Millis,
}

impl Operation {
    /// A new operation.
    pub fn new(name: &str, wc: &WorkCentreId, setup_ms: Millis, run_ms_per_unit: Millis) -> Operation {
        Operation { name: name.to_string(), work_centre: wc.clone(), setup_ms, run_ms_per_unit }
    }

    /// Machine time for a work order of `qty`: setup plus run time, rounded up to the millisecond.
    pub fn duration(&self, qty: Qty) -> Result<Millis, ErpError> {
        let run = i128::from(self.run_ms_per_unit) * i128::from(qty.as_milli());
        let run = crate::qty::div_ceil_i128(run, 1000);
        let total = run + i128::from(self.setup_ms);
        u64::try_from(total).map_err(|_| ErpError::Overflow(format!("operation `{}` time", self.name)))
    }
}

/// The operations that make an item, in order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Routing {
    /// In sequence.
    pub operations: Vec<Operation>,
}

impl Routing {
    /// Total machine time for a work order of `qty`.
    pub fn duration(&self, qty: Qty) -> Result<Millis, ErpError> {
        let mut t: Millis = 0;
        for op in &self.operations {
            t = t.checked_add(op.duration(qty)?).ok_or_else(|| ErpError::Overflow("routing time".into()))?;
        }
        Ok(t)
    }
}

/// When a work centre is staffed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shifts {
    /// Around the clock.
    Always,
    /// A repeating cycle (usually a day) with working windows `[start, end)` inside it.
    Cycle {
        /// Length of the cycle.
        cycle_ms: Millis,
        /// Working windows, sorted and not overlapping, within `[0, cycle_ms]`.
        windows: Vec<(Millis, Millis)>,
    },
}

impl Shifts {
    /// A daily pattern from whole hours, e.g. `&[(6, 14), (14, 22)]` for two shifts.
    pub fn daily_hours(hours: &[(u64, u64)]) -> Result<Shifts, ErpError> {
        let h = crate::qty::HOUR_MS;
        let s = Shifts::Cycle { cycle_ms: 24 * h, windows: hours.iter().map(|&(a, b)| (a.saturating_mul(h), b.saturating_mul(h))).collect() };
        s.validate()?;
        Ok(s)
    }

    fn validate(&self) -> Result<(), ErpError> {
        let Shifts::Cycle { cycle_ms, windows } = self else { return Ok(()) };
        if *cycle_ms == 0 {
            return Err(ErpError::Invalid("shift cycle of zero length".into()));
        }
        check_duration(*cycle_ms, "shift cycle")?;
        if windows.len() > limits::MAX_SHIFTS {
            return Err(ErpError::TooLarge { what: "shift windows".into(), limit: limits::MAX_SHIFTS as u64 });
        }
        let mut last_end = 0;
        for &(a, b) in windows {
            if a >= b || b > *cycle_ms || a < last_end {
                return Err(ErpError::Invalid(format!("shift window {a}..{b} must be non-empty, sorted, not overlapping and inside the cycle")));
            }
            last_end = b;
        }
        Ok(())
    }

    /// Whether the centre is staffed at `t`.
    pub fn is_on(&self, t: Millis) -> bool {
        match self {
            Shifts::Always => true,
            Shifts::Cycle { cycle_ms, windows } => {
                let p = t % (*cycle_ms).max(1);
                windows.iter().any(|&(a, b)| p >= a && p < b)
            }
        }
    }

    /// The next time after `t` at which staffing may change (`None` around the clock).
    pub fn next_change(&self, t: Millis) -> Option<Millis> {
        let Shifts::Cycle { cycle_ms, windows } = self else { return None };
        let cycle = (*cycle_ms).max(1);
        let p = t % cycle;
        let bounds = windows.iter().flat_map(|&(a, b)| [a, b]);
        if let Some(b) = bounds.clone().filter(|&b| b > p).min() {
            return t.checked_add(b - p);
        }
        let first = bounds.min().unwrap_or(0);
        t.checked_add(cycle - p)?.checked_add(first)
    }

    /// Staffed time per cycle (a day for daily patterns).
    pub fn staffed_per_cycle(&self) -> Option<Millis> {
        match self {
            Shifts::Always => None,
            Shifts::Cycle { windows, .. } => Some(windows.iter().map(|&(a, b)| b - a).sum()),
        }
    }
}

/// A group of identical machines (or crews) that run operations, one work order per machine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkCentre {
    /// Its id.
    pub id: WorkCentreId,
    /// A display name.
    pub name: String,
    /// Machines working in parallel.
    pub machines: u32,
    /// When it is staffed.
    pub shifts: Shifts,
    /// Cost of one machine-hour (labour and overhead) for costing.
    #[serde(default)]
    pub rate_per_hour: Money,
}

impl WorkCentre {
    /// A new work centre.
    pub fn new(id: &str, name: &str, machines: u32, shifts: Shifts, rate_per_hour: Money) -> Result<WorkCentre, ErpError> {
        let wc = WorkCentre { id: WorkCentreId::new(id)?, name: name.to_string(), machines, shifts, rate_per_hour };
        wc.validate()?;
        Ok(wc)
    }

    fn validate(&self) -> Result<(), ErpError> {
        check_id(self.id.as_str(), "work centre id")?;
        check_name(&self.name)?;
        if self.machines == 0 || self.machines > limits::MAX_MACHINES {
            return Err(ErpError::Invalid(format!("work centre `{}` needs 1 to {} machines", self.id, limits::MAX_MACHINES)));
        }
        if self.rate_per_hour < Money::ZERO {
            return Err(ErpError::Invalid(format!("work centre `{}` has a negative rate", self.id)));
        }
        self.shifts.validate()
    }
}

/// Everything a faction knows how to make.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Catalog {
    /// Items by id.
    pub items: BTreeMap<ItemId, Item>,
    /// Bills of materials by parent item.
    #[serde(default)]
    pub boms: BTreeMap<ItemId, Bom>,
    /// Routings by made item.
    #[serde(default)]
    pub routings: BTreeMap<ItemId, Routing>,
    /// Work centres by id.
    #[serde(default)]
    pub work_centres: BTreeMap<WorkCentreId, WorkCentre>,
}

/// One line of an exploded (indented) bill of materials.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExplodedLine {
    /// 0 is the item exploded; its components are 1, theirs 2 and so on.
    pub level: u32,
    /// The item.
    pub item: ItemId,
    /// Total quantity needed at this position, scrap included.
    pub qty: Qty,
}

/// A multi-level explosion: the indented tree and the totals per item.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Explosion {
    /// Depth-first, in BOM line order.
    pub lines: Vec<ExplodedLine>,
    /// Sum of every line per item (the exploded item itself excluded).
    pub totals: BTreeMap<ItemId, Qty>,
}

impl Catalog {
    /// An empty catalog.
    pub fn new() -> Catalog {
        Catalog::default()
    }

    /// The item, or [`ErpError::UnknownItem`].
    pub fn item(&self, id: &ItemId) -> Result<&Item, ErpError> {
        self.items.get(id).ok_or_else(|| ErpError::UnknownItem(id.to_string()))
    }

    /// The work centre, or [`ErpError::UnknownWorkCentre`].
    pub fn work_centre(&self, id: &WorkCentreId) -> Result<&WorkCentre, ErpError> {
        self.work_centres.get(id).ok_or_else(|| ErpError::UnknownWorkCentre(id.to_string()))
    }

    /// Adds an item; its id must be new.
    pub fn add_item(&mut self, item: Item) -> Result<(), ErpError> {
        item.validate()?;
        if self.items.len() >= limits::MAX_ITEMS {
            return Err(ErpError::TooLarge { what: "items".into(), limit: limits::MAX_ITEMS as u64 });
        }
        if self.items.contains_key(&item.id) {
            return Err(ErpError::Duplicate(format!("item `{}`", item.id)));
        }
        self.items.insert(item.id.clone(), item);
        Ok(())
    }

    /// Adds a work centre; its id must be new.
    pub fn add_work_centre(&mut self, wc: WorkCentre) -> Result<(), ErpError> {
        wc.validate()?;
        if self.work_centres.len() >= limits::MAX_WORK_CENTRES {
            return Err(ErpError::TooLarge { what: "work centres".into(), limit: limits::MAX_WORK_CENTRES as u64 });
        }
        if self.work_centres.contains_key(&wc.id) {
            return Err(ErpError::Duplicate(format!("work centre `{}`", wc.id)));
        }
        self.work_centres.insert(wc.id.clone(), wc);
        Ok(())
    }

    /// Sets the bill of materials of a made item. Rejected (and the catalog left unchanged) when
    /// a component is unknown, the parent is bought, or the result would contain a cycle or be
    /// too deep.
    pub fn set_bom(&mut self, parent: &ItemId, bom: Bom) -> Result<(), ErpError> {
        self.check_bom(parent, &bom)?;
        let old = self.boms.insert(parent.clone(), bom);
        if let Err(e) = self.low_level_codes() {
            match old {
                Some(b) => self.boms.insert(parent.clone(), b),
                None => self.boms.remove(parent),
            };
            return Err(e);
        }
        Ok(())
    }

    fn check_bom(&self, parent: &ItemId, bom: &Bom) -> Result<(), ErpError> {
        let p = self.item(parent)?;
        if !p.kind.is_made() {
            return Err(ErpError::Invalid(format!("`{parent}` is {} and cannot have a bill of materials", p.kind.label())));
        }
        if bom.lines.len() > limits::MAX_BOM_LINES {
            return Err(ErpError::TooLarge { what: format!("bill of materials of `{parent}`"), limit: limits::MAX_BOM_LINES as u64 });
        }
        for l in &bom.lines {
            self.item(&l.component)?;
            if l.component == *parent {
                return Err(ErpError::BomCycle(vec![parent.to_string(), parent.to_string()]));
            }
            if l.qty_per.is_zero() {
                return Err(ErpError::InvalidQuantity(format!("`{}` in `{parent}` has quantity zero", l.component)));
            }
            if l.scrap_permille > limits::MAX_SCRAP_PERMILLE {
                return Err(ErpError::Invalid(format!("scrap {} permille is over 100%", l.scrap_permille)));
            }
        }
        Ok(())
    }

    /// Sets the routing of a made item.
    pub fn set_routing(&mut self, item: &ItemId, routing: Routing) -> Result<(), ErpError> {
        self.check_routing(item, &routing)?;
        self.routings.insert(item.clone(), routing);
        Ok(())
    }

    fn check_routing(&self, item: &ItemId, routing: &Routing) -> Result<(), ErpError> {
        if !self.item(item)?.kind.is_made() {
            return Err(ErpError::Invalid(format!("`{item}` is bought and cannot have a routing")));
        }
        if routing.operations.len() > limits::MAX_OPERATIONS {
            return Err(ErpError::TooLarge { what: format!("routing of `{item}`"), limit: limits::MAX_OPERATIONS as u64 });
        }
        for op in &routing.operations {
            check_name(&op.name)?;
            self.work_centre(&op.work_centre)?;
            check_duration(op.setup_ms, "setup time")?;
            check_duration(op.run_ms_per_unit, "run time")?;
        }
        Ok(())
    }

    /// Checks a whole catalog (after reading one from a save game or a mod).
    pub fn validate(&self) -> Result<(), ErpError> {
        if self.items.len() > limits::MAX_ITEMS {
            return Err(ErpError::TooLarge { what: "items".into(), limit: limits::MAX_ITEMS as u64 });
        }
        if self.work_centres.len() > limits::MAX_WORK_CENTRES {
            return Err(ErpError::TooLarge { what: "work centres".into(), limit: limits::MAX_WORK_CENTRES as u64 });
        }
        for (id, item) in &self.items {
            if *id != item.id {
                return Err(ErpError::Invalid(format!("item filed under `{id}` has id `{}`", item.id)));
            }
            item.validate()?;
        }
        for (id, wc) in &self.work_centres {
            if *id != wc.id {
                return Err(ErpError::Invalid(format!("work centre filed under `{id}` has id `{}`", wc.id)));
            }
            wc.validate()?;
        }
        for (parent, bom) in &self.boms {
            self.check_bom(parent, bom)?;
        }
        for (item, r) in &self.routings {
            self.check_routing(item, r)?;
        }
        self.low_level_codes().map(|_| ())
    }

    /// The low-level code of every item: the deepest level at which it appears in any bill of
    /// materials (0 for items that are no one's component). MRP plans in this order so an item's
    /// requirements are complete before it is netted. Fails on a cycle (naming it) or on a
    /// structure deeper than [`limits::MAX_DEPTH`].
    pub fn low_level_codes(&self) -> Result<BTreeMap<ItemId, u32>, ErpError> {
        // Kahn's algorithm over parent -> component edges; iterative, so hostile depth cannot
        // exhaust the stack.
        let mut indegree: BTreeMap<&ItemId, usize> = self.items.keys().map(|k| (k, 0)).collect();
        for bom in self.boms.values() {
            let distinct: BTreeSet<&ItemId> = bom.lines.iter().map(|l| &l.component).collect();
            for c in distinct {
                *indegree.entry(c).or_insert(0) += 1;
            }
        }
        let mut llc: BTreeMap<ItemId, u32> = BTreeMap::new();
        let mut queue: Vec<&ItemId> = indegree.iter().filter(|(_, d)| **d == 0).map(|(k, _)| *k).collect();
        queue.reverse();
        for k in &queue {
            llc.insert((*k).clone(), 0);
        }
        let mut done = 0usize;
        while let Some(p) = queue.pop() {
            done += 1;
            let level = llc.get(p).copied().unwrap_or(0);
            let Some(bom) = self.boms.get(p) else { continue };
            let distinct: BTreeSet<&ItemId> = bom.lines.iter().map(|l| &l.component).collect();
            for c in distinct {
                let next = level + 1;
                if next > limits::MAX_DEPTH {
                    return Err(ErpError::TooLarge { what: format!("depth below `{p}`"), limit: u64::from(limits::MAX_DEPTH) });
                }
                let e = llc.entry(c.clone()).or_insert(0);
                *e = (*e).max(next);
                if let Some(d) = indegree.get_mut(c) {
                    *d = d.saturating_sub(1);
                    if *d == 0 {
                        queue.push(c);
                    }
                }
            }
        }
        if done < indegree.len() {
            return Err(ErpError::BomCycle(self.find_cycle(&indegree)));
        }
        Ok(llc)
    }

    /// Every item left with a nonzero in-degree after Kahn's algorithm is on a cycle or below one,
    /// so it has a parent that is also left; walking parents must repeat, and the repeat is a cycle.
    fn find_cycle(&self, indegree: &BTreeMap<&ItemId, usize>) -> Vec<String> {
        let left: BTreeSet<&ItemId> = indegree.iter().filter(|(_, d)| **d > 0).map(|(k, _)| *k).collect();
        let parent_of = |c: &ItemId| -> Option<&ItemId> {
            self.boms.iter().find(|(p, b)| left.contains(p) && b.lines.iter().any(|l| l.component == *c)).map(|(p, _)| p)
        };
        let Some(mut cur) = left.iter().next().copied() else { return Vec::new() };
        let mut walk: Vec<&ItemId> = Vec::new();
        for _ in 0..=left.len() {
            if let Some(pos) = walk.iter().position(|w| *w == cur) {
                let mut cycle: Vec<String> = walk[pos..].iter().rev().map(|i| i.to_string()).collect();
                if let Some(first) = cycle.first().cloned() {
                    cycle.push(first);
                }
                return cycle;
            }
            walk.push(cur);
            match parent_of(cur) {
                Some(p) => cur = p,
                None => break,
            }
        }
        walk.iter().map(|i| i.to_string()).collect()
    }

    /// Explodes `qty` of `item` through every level of its bill of materials.
    pub fn explode(&self, item: &ItemId, qty: Qty) -> Result<Explosion, ErpError> {
        self.item(item)?;
        self.low_level_codes()?;
        let mut out = Explosion::default();
        out.lines.push(ExplodedLine { level: 0, item: item.clone(), qty });
        self.explode_into(item, qty, 1, &mut out)?;
        Ok(out)
    }

    fn explode_into(&self, item: &ItemId, qty: Qty, level: u32, out: &mut Explosion) -> Result<(), ErpError> {
        // Depth is bounded by the low-level-code check in `explode`.
        let Some(bom) = self.boms.get(item) else { return Ok(()) };
        for l in &bom.lines {
            if out.lines.len() >= limits::MAX_EXPLOSION_LINES {
                return Err(ErpError::TooLarge { what: "exploded bill of materials".into(), limit: limits::MAX_EXPLOSION_LINES as u64 });
            }
            let need = l.requirement(qty)?;
            out.lines.push(ExplodedLine { level, item: l.component.clone(), qty: need });
            let t = out.totals.entry(l.component.clone()).or_insert(Qty::ZERO);
            *t = t.plus(need)?;
            self.explode_into(&l.component, need, level + 1, out)?;
        }
        Ok(())
    }

    /// Lead time of an order of `qty`: the item's fixed lead time plus, for made items, the
    /// routing's machine time.
    pub fn lead_time(&self, item: &ItemId, qty: Qty) -> Result<Millis, ErpError> {
        let it = self.item(item)?;
        let run = match self.routings.get(item) {
            Some(r) if it.kind.is_made() => r.duration(qty)?,
            _ => 0,
        };
        it.lead_time_ms.checked_add(run).ok_or_else(|| ErpError::Overflow("lead time".into()))
    }
}
