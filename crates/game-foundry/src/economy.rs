//! One side's factory: a `game-erp` [`Economy`] whose catalog comes from the units' CAD
//! assembly trees, whose raw materials come from refined ore, and whose work centres run only as
//! many machines as the side's power plants can feed.
use std::collections::{BTreeMap, VecDeque};

use solidcraft_game_erp::assembly::{BuildOptions, build_catalog};
use solidcraft_game_erp::mrp::{self, Demand, MrpResult};
use solidcraft_game_erp::report::Timeline;
use solidcraft_game_erp::{
    Catalog, Economy, ErpError, Event, Inventory, ItemId, LocationId, Millis, Money, Qty, Shifts, Uom, WoStatus, WorkCentre, WorkCentreId,
};

use crate::config::{Kind, Rules, Side, UnitSpec};

/// Work centre ids.
pub const FABRICATION: &str = "fabrication";
pub const ASSEMBLY: &str = "assembly";
/// The most events a side keeps for the report.
const MAX_EVENTS: usize = 20_000;
/// Lines of recent news the HUD shows.
const RECENT: usize = 6;
/// Timeline resolution for the report.
pub const TIMELINE_MS: Millis = 5_000;

/// A unit this side can build.
#[derive(Debug, Clone)]
pub struct Buildable {
    pub item: ItemId,
    pub prefab: String,
    pub name: String,
}

/// A raw material that is short for the released work orders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shortage {
    pub item: ItemId,
    pub name: String,
    pub needed: Qty,
    pub available: Qty,
    pub orders: usize,
}

/// One side's production.
pub struct Factory {
    pub side: Side,
    pub econ: Economy,
    pub loc: LocationId,
    pub buildable: BTreeMap<Kind, Buildable>,
    /// End-unit work orders not yet delivered, by order id.
    pub end_orders: BTreeMap<u64, Kind>,
    /// Every event (capped) for the report.
    pub events: Vec<Event>,
    /// Recent news for the HUD: (time, text).
    pub recent: VecDeque<(Millis, String)>,
    pub timeline: Timeline,
    next_timeline: Millis,
    /// Power: supplied and wanted megawatts, running machines per centre.
    pub power_supply: f64,
    pub power_demand: f64,
    pub fab_on: u32,
    pub asm_on: u32,
    pub ordered: BTreeMap<Kind, u32>,
    pub built: BTreeMap<Kind, u32>,
    /// Ore refined, kilograms.
    pub ore_refined_kg: f64,
    /// The first order's MRP plan (for the report).
    pub first_plan: Option<MrpResult>,
    rules: Rules,
}

fn err(e: ErpError) -> String {
    e.to_string()
}

/// Kilograms as a [`Qty`] (grams exact), clamped at zero.
pub fn kg(v: f64) -> Qty {
    let g = if v.is_finite() { (v * 1000.0).round().clamp(0.0, 1e15) as i64 } else { 0 };
    Qty::milli(g).unwrap_or(Qty::ZERO)
}

/// `1,234 kg`, `12.5 t`.
pub fn fmt_kg(q: Qty) -> String {
    let kg = q.as_milli() as f64 / 1000.0;
    if kg >= 10_000.0 { format!("{:.1} t", kg / 1000.0) } else { format!("{kg:.0} kg") }
}

/// A quantity in its unit: `1,234 kg` for kilograms, `x6` for pieces.
pub fn fmt_qty(cat: &Catalog, item: &ItemId, q: Qty) -> String {
    match cat.items.get(item).map(|i| i.uom) {
        Some(Uom::Kilogram) => fmt_kg(q),
        _ => format!("x{q}"),
    }
}

/// How long a whole unit takes when every level waits for the one below: the slowest item of
/// each level of its exploded tree, summed.
pub fn cumulative_lead(cat: &Catalog, item: &ItemId) -> Result<Millis, ErpError> {
    let x = cat.explode(item, Qty::ONE)?;
    let mut per_level: BTreeMap<u32, Millis> = BTreeMap::new();
    for l in &x.lines {
        let t = cat.lead_time(&l.item, l.qty)?;
        let e = per_level.entry(l.level).or_insert(0);
        *e = (*e).max(t);
    }
    Ok(per_level.values().fold(0u64, |a, t| a.saturating_add(*t)))
}

/// `m:ss` game time.
pub fn fmt_clock(ms: Millis) -> String {
    let s = ms / 1000;
    format!("{}:{:02}", s / 60, s % 60)
}

/// The catalog every side shares: the two work centres and each unit's tree.
pub fn build_factory_catalog(rules: &Rules, units: &[(Kind, String, UnitSpec)]) -> Result<(Catalog, BTreeMap<Kind, Buildable>), String> {
    let mut cat = Catalog::new();
    let rate = Money::credits(60).map_err(err)?;
    cat.add_work_centre(WorkCentre::new(FABRICATION, "Fabrication", rules.fab_machines, Shifts::Always, rate).map_err(err)?).map_err(err)?;
    cat.add_work_centre(WorkCentre::new(ASSEMBLY, "Assembly", rules.asm_machines, Shifts::Always, rate).map_err(err)?).map_err(err)?;
    let mut opts = BuildOptions {
        material_scrap_permille: rules.scrap_permille,
        fabrication: Some(WorkCentreId::new(FABRICATION).map_err(err)?),
        fab_setup_ms: rules.fab_setup_ms,
        fab_ms_per_kg: rules.fab_ms_per_kg,
        assembly: Some(WorkCentreId::new(ASSEMBLY).map_err(err)?),
        asm_setup_ms: rules.asm_setup_ms,
        asm_ms_per_component: rules.asm_ms_per_component,
        ..BuildOptions::default()
    };
    for (m, c) in &rules.material_cost_per_kg {
        // The tree names materials as the design does ("Steel"); costs are keyed the same way.
        let name = m.strip_prefix("mat-").unwrap_or(m);
        let mut cap = name.chars();
        let title: String = cap.next().map(|f| f.to_uppercase().chain(cap).collect()).unwrap_or_default();
        opts.material_costs.insert(title, Money::credits(*c).map_err(err)?);
    }
    let mut out = BTreeMap::new();
    for (kind, prefab, spec) in units {
        let Some(tree) = &spec.erp else { continue };
        if out.contains_key(kind) {
            continue;
        }
        let built = build_catalog(tree, &opts, &mut cat).map_err(|e| format!("{}: {e}", tree.name))?;
        out.insert(*kind, Buildable { item: built.root, prefab: prefab.clone(), name: tree.name.clone() });
    }
    Ok((cat, out))
}

impl Factory {
    pub fn new(side: Side, catalog: Catalog, buildable: BTreeMap<Kind, Buildable>, rules: &Rules) -> Result<Factory, String> {
        let mut econ = Economy::new(catalog, Money::credits(rules.credits).map_err(err)?).map_err(err)?;
        let loc = LocationId::new(format!("{}-factory", side.name())).map_err(err)?;
        for (item, amount) in &rules.start_stock_kg {
            let Ok(id) = ItemId::new(item.as_str()) else { continue };
            if econ.catalog.items.contains_key(&id) && *amount > 0 {
                econ.receive(&loc, &id, Qty::units(*amount).map_err(err)?).map_err(err)?;
            }
        }
        let timeline = Timeline::new(&econ, TIMELINE_MS);
        Ok(Factory {
            side,
            econ,
            loc,
            buildable,
            end_orders: BTreeMap::new(),
            events: Vec::new(),
            recent: VecDeque::new(),
            timeline,
            next_timeline: TIMELINE_MS,
            power_supply: 0.0,
            power_demand: 0.0,
            fab_on: 0,
            asm_on: 0,
            ordered: BTreeMap::new(),
            built: BTreeMap::new(),
            ore_refined_kg: 0.0,
            first_plan: None,
            rules: rules.clone(),
        })
    }

    fn note(&mut self, at: Millis, text: String) {
        if self.recent.len() >= RECENT {
            self.recent.pop_front();
        }
        self.recent.push_back((at, text));
    }

    fn item_name(&self, id: &ItemId) -> String {
        self.econ.catalog.items.get(id).map_or_else(|| id.to_string(), |i| i.name.clone())
    }

    /// Orders one unit: MRP explodes its assembly tree (ignoring stock, so every order carries
    /// its own sub-orders) and the plan is firmed into work orders. Raw materials are not bought:
    /// they come from the refinery.
    pub fn order(&mut self, kind: Kind) -> Result<u64, String> {
        let b = self.buildable.get(&kind).ok_or_else(|| format!("{} cannot be built", kind.label()))?;
        let item = b.item.clone();
        let now = self.econ.clock_ms;
        let lead = cumulative_lead(&self.econ.catalog, &item).map_err(err)?;
        let demand = Demand { item: item.clone(), location: self.loc.clone(), qty: Qty::ONE, due_ms: now.saturating_add(lead) };
        let plan = mrp::run(&self.econ.catalog, &Inventory::new(), &[demand], &[], now).map_err(err)?;
        let firmed = self.econ.firm(&plan).map_err(err)?;
        if self.first_plan.is_none() {
            self.first_plan = Some(plan);
        }
        let end = firmed.work_orders.iter().copied().find(|id| self.econ.work_orders.get(id).is_some_and(|w| w.item == item));
        let Some(end) = end else { return Err(format!("no work order for {}", b.name)) };
        self.end_orders.insert(end, kind);
        *self.ordered.entry(kind).or_default() += 1;
        let n = firmed.work_orders.len();
        let name = b.name.clone();
        self.note(now, format!("ordered {name}: WO {end} + {} sub-orders", n.saturating_sub(1)));
        Ok(end)
    }

    /// Open end-unit orders of a kind.
    pub fn open_orders(&self, kind: Kind) -> usize {
        self.end_orders.values().filter(|k| **k == kind).count()
    }

    /// Refined ore goes into stock, split by the assay.
    pub fn refine(&mut self, ore_kg: f64) -> Result<(), String> {
        if !(ore_kg > 0.0) {
            return Ok(());
        }
        for (item, permille) in self.rules.assay_permille.clone() {
            let Ok(id) = ItemId::new(item.as_str()) else { continue };
            if !self.econ.catalog.items.contains_key(&id) {
                continue;
            }
            let q = kg(ore_kg * permille as f64 / 1000.0);
            if !q.is_zero() {
                self.econ.receive(&self.loc, &id, q).map_err(err)?;
            }
        }
        self.ore_refined_kg += ore_kg;
        let now = self.econ.clock_ms;
        self.note(now, format!("refinery: {} of ore refined", fmt_kg(kg(ore_kg))));
        Ok(())
    }

    /// Sets each work centre's running machines to what `supply_mw` feeds: one machine at a
    /// time, fabrication and assembly in turn, until the power runs out. A centre with none is
    /// unstaffed (it stops; its orders wait).
    pub fn apply_power(&mut self, supply_mw: f64) {
        let supply = if supply_mw.is_finite() { supply_mw.max(0.0) } else { 0.0 };
        let (fab_max, asm_max) = (self.rules.fab_machines, self.rules.asm_machines);
        let (fab_mw, asm_mw) = (self.rules.fab_mw, self.rules.asm_mw);
        let (mut fab, mut asm, mut used) = (0u32, 0u32, 0.0f64);
        loop {
            let mut grew = false;
            if fab < fab_max && used + fab_mw <= supply + 1e-9 {
                fab += 1;
                used += fab_mw;
                grew = true;
            }
            if asm < asm_max && used + asm_mw <= supply + 1e-9 {
                asm += 1;
                used += asm_mw;
                grew = true;
            }
            if !grew {
                break;
            }
        }
        self.power_supply = supply;
        self.power_demand = f64::from(fab_max) * fab_mw + f64::from(asm_max) * asm_mw;
        if (fab, asm) != (self.fab_on, self.asm_on) {
            let now = self.econ.clock_ms;
            if fab < self.fab_on || asm < self.asm_on {
                self.note(now, format!("power {supply:.0} MW: fabrication {fab}/{fab_max}, assembly {asm}/{asm_max}"));
            }
            self.fab_on = fab;
            self.asm_on = asm;
        }
        for (id, on) in [(FABRICATION, fab), (ASSEMBLY, asm)] {
            let Ok(id) = WorkCentreId::new(id) else { continue };
            if let Some(wc) = self.econ.catalog.work_centres.get_mut(&id) {
                if on == 0 {
                    // No machine may run: unstaffed until power returns.
                    wc.shifts = Shifts::Cycle { cycle_ms: 60_000, windows: Vec::new() };
                } else {
                    wc.shifts = Shifts::Always;
                    wc.machines = on;
                }
            }
        }
    }

    /// Runs the factory to `until_ms`; returns the units finished, to be rolled out.
    pub fn run_until(&mut self, until_ms: Millis) -> Result<Vec<Kind>, String> {
        let dt = until_ms.saturating_sub(self.econ.clock_ms);
        if dt == 0 {
            return Ok(Vec::new());
        }
        let events = self.econ.step(dt).map_err(err)?;
        let mut done = Vec::new();
        for e in &events {
            match e {
                Event::WorkOrderCompleted { id, item, qty, at, .. } => {
                    if let Some(kind) = self.end_orders.remove(id) {
                        // The unit leaves the factory floor: out of stock, onto the map.
                        let _ = self.econ.inventory.issue(*at, &self.loc, item, *qty, "rolled out");
                        *self.built.entry(kind).or_default() += 1;
                        let name = self.item_name(item);
                        self.note(*at, format!("WO {id} completed: {name} rolled out"));
                        done.push(kind);
                    }
                }
                Event::Shortage { id, item, needed, available, at, .. } => {
                    // Parts still being made are not news; raw material that is not there is.
                    let raw = self.econ.catalog.items.get(item).is_some_and(|i| !i.kind.is_made());
                    if raw {
                        let name = self.item_name(item);
                        self.note(*at, format!("WO {id} short of {name}: need {}, have {}", fmt_kg(*needed), fmt_kg(*available)));
                    }
                }
                _ => {}
            }
            if self.events.len() < MAX_EVENTS {
                self.events.push(e.clone());
            }
        }
        while self.econ.clock_ms >= self.next_timeline {
            self.timeline.record(&self.econ);
            self.next_timeline = self.next_timeline.saturating_add(TIMELINE_MS);
        }
        Ok(done)
    }

    /// What the released work orders are waiting for, by component (raw materials and parts).
    pub fn shortages(&self) -> Vec<Shortage> {
        let mut need: BTreeMap<ItemId, (Qty, usize)> = BTreeMap::new();
        for wo in self.econ.work_orders.values().filter(|w| w.status == WoStatus::Released) {
            let Ok(kit) = self.econ.kit(&wo.item, wo.qty) else { continue };
            for (item, q) in kit {
                let e = need.entry(item).or_insert((Qty::ZERO, 0));
                e.0 = e.0.plus(q).unwrap_or(Qty::MAX);
                e.1 += 1;
            }
        }
        let mut out = Vec::new();
        for (item, (needed, orders)) in need {
            // Only raw materials: made parts are short because their own orders are still running.
            let raw = self.econ.catalog.items.get(&item).is_some_and(|i| !i.kind.is_made());
            if !raw {
                continue;
            }
            let available = self.econ.inventory.get(&self.loc, &item).available();
            if available < needed {
                out.push(Shortage { name: self.item_name(&item), item, needed, available, orders });
            }
        }
        out
    }

    /// On hand of an item at this factory.
    pub fn on_hand(&self, item: &str) -> Qty {
        ItemId::new(item).map_or(Qty::ZERO, |id| self.econ.inventory.get(&self.loc, &id).on_hand)
    }

    /// Work orders in progress, with their progress through the routing (0..1).
    pub fn in_progress(&self) -> Vec<(u64, String, f64)> {
        let mut out = Vec::new();
        for w in self.econ.work_orders.values().filter(|w| w.status == WoStatus::InProgress) {
            let total = self.econ.catalog.routings.get(&w.item).map_or(1, |r| r.operations.len().max(1));
            let op_total = self
                .econ
                .catalog
                .routings
                .get(&w.item)
                .and_then(|r| r.operations.get(w.op_index))
                .and_then(|op| op.duration(w.qty).ok())
                .unwrap_or(1)
                .max(1);
            let frac = (w.op_index as f64 + (w.op_progress_ms as f64 / op_total as f64).min(1.0)) / total as f64;
            out.push((w.id, self.item_name(&w.item), frac));
        }
        out
    }

    pub fn waiting_orders(&self) -> usize {
        self.econ.work_orders.values().filter(|w| w.status == WoStatus::Released).count()
    }
}
