//! The ERP economy: BOMs, assembly trees, MRP, costing, the factory simulation, purchasing and
//! hostile input.

use solidcraft_game_erp::assembly::{AssemblyNode, BuildOptions, build_catalog};
use solidcraft_game_erp::catalog::limits;
use solidcraft_game_erp::costing::roll_up;
use solidcraft_game_erp::mrp::{self, Demand, MrpException, OrderKind, ScheduledReceipt};
use solidcraft_game_erp::qty::{HOUR_MS, MINUTE_MS};
use solidcraft_game_erp::sample::{self, FACTORY, TANK};
use solidcraft_game_erp::sim::{MAX_STEP_MS, PoStatus};
use solidcraft_game_erp::*;

fn id(s: &str) -> ItemId {
    ItemId::new(s).unwrap()
}
fn loc() -> LocationId {
    LocationId::new(FACTORY).unwrap()
}
fn u(n: i64) -> Qty {
    Qty::units(n).unwrap()
}
fn kg(g: i64) -> Qty {
    Qty::milli(g).unwrap()
}
fn cr(n: i64) -> Money {
    Money::credits(n).unwrap()
}

/// A one-level widget: 2 kg steel (10% scrap) pressed at `press` for `run_ms` each.
fn widget_catalog(machines: u32, shifts: Shifts, run_ms: Millis) -> Catalog {
    let mut c = Catalog::new();
    c.add_work_centre(WorkCentre::new("press", "Press", machines, shifts, cr(60)).unwrap()).unwrap();
    c.add_item(Item::new("steel", "Steel", ItemKind::Raw, Uom::Kilogram).unwrap().cost(cr(2))).unwrap();
    c.add_item(Item::new("widget", "Widget", ItemKind::Manufactured, Uom::Each).unwrap()).unwrap();
    c.set_bom(&id("widget"), Bom { lines: vec![BomLine::new(&id("steel"), u(2), 100)] }).unwrap();
    let press = WorkCentreId::new("press").unwrap();
    c.set_routing(&id("widget"), Routing { operations: vec![Operation::new("press", &press, 0, run_ms)] }).unwrap();
    c
}

fn completions(events: &[Event]) -> Vec<(u64, Millis)> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::WorkOrderCompleted { id, at, .. } => Some((*id, *at)),
            _ => None,
        })
        .collect()
}

// ---- quantities ----

#[test]
fn quantities_are_checked_fixed_point() {
    assert_eq!(u(3).times_qty(kg(1_500)).unwrap(), kg(4_500));
    // Rounded up, never understated: 0.001 * 0.001 is 0.000001 -> 0.001.
    assert_eq!(kg(1).times_qty(kg(1)).unwrap(), kg(1));
    assert_eq!(u(10).with_scrap(100).unwrap(), u(11));
    assert_eq!(u(7).round_up_to(u(5)).unwrap(), u(10));
    assert_eq!(format!("{}", kg(4_950_500)), "4950.5");
    assert!(Qty::milli(-1).is_err());
    assert!(Qty::units(i64::MAX).is_err());
    assert!(matches!(Qty::MAX.times_qty(u(2)), Err(ErpError::Overflow(_))));
    assert!(Qty::MAX.plus(Qty::ONE).is_err());
    assert!(serde_json::from_str::<Qty>("-5").is_err());
    assert_eq!(cr(3).times(kg(1_500)).unwrap(), Money::milli(4_500).unwrap());
    assert!(Money::milli(i64::MIN).is_err());
}

// ---- BOMs and the assembly tree ----

#[test]
fn tank_assembly_becomes_a_multi_level_bom() {
    let cat = sample::tank_catalog().unwrap();
    let tank = id(TANK);
    assert_eq!(cat.item(&tank).unwrap().kind, ItemKind::EndUnit);
    assert_eq!(cat.item(&id("engine")).unwrap().kind, ItemKind::Purchased);
    assert_eq!(cat.item(&id("mat-armour-steel")).unwrap().uom, Uom::Kilogram);
    // Tank mass from the tree: plates 4500 kg, engine 1100, turret 3720, gear 2 x 2810.
    assert_eq!(cat.item(&tank).unwrap().unit_mass_kg, Some(kg(14_940_000)));

    let ex = cat.explode(&tank, Qty::ONE).unwrap();
    let t = |s: &str| ex.totals.get(&id(s)).copied().unwrap_or_default();
    assert_eq!(t("running-gear"), u(2));
    assert_eq!(t("track-link"), u(160));
    assert_eq!(t("road-wheel"), u(12));
    assert_eq!(t("side-plate"), u(2));
    // (1200 + 2 x 900 + 1500) kg + 10% scrap.
    assert_eq!(t("mat-armour-steel"), u(4_950));
    // turret 2400 + 160 links x 25 + 2 sprockets x 90 = 6580 kg + 10%.
    assert_eq!(t("mat-cast-steel"), u(7_238));
    assert_eq!(t("mat-aluminium"), kg(1_584_000));
    assert_eq!(ex.lines.first().map(|l| l.level), Some(0));
    assert_eq!(ex.lines.iter().map(|l| l.level).max(), Some(3));

    let llc = cat.low_level_codes().unwrap();
    assert_eq!(llc.get(&tank), Some(&0));
    assert_eq!(llc.get(&id("hull")), Some(&1));
    assert_eq!(llc.get(&id("mat-cast-steel")), Some(&3));
    // Routings came from the builder and the sample's rerouting of cast parts.
    assert_eq!(cat.routings.get(&id("track-link")).unwrap().operations.len(), 2);
    assert_eq!(cat.routings.get(&id("glacis-plate")).unwrap().operations[0].work_centre.as_str(), "cutting");
    // Five instances fitted into the hull at one minute each.
    assert_eq!(cat.routings.get(&id("hull")).unwrap().operations[0].run_ms_per_unit, 5 * MINUTE_MS);
}

#[test]
fn assembly_builder_merges_equal_components_and_rejects_conflicts() {
    let bolt = AssemblyNode::part("Bolt", 4, "Steel", 50);
    let tree = AssemblyNode::assembly(
        "Cart",
        1,
        vec![AssemblyNode::assembly("Axle", 2, vec![bolt.clone()]), bolt.clone(), AssemblyNode::bought("Seat", 1, 0)],
    );
    let mut cat = Catalog::new();
    let built = build_catalog(&tree, &BuildOptions::default(), &mut cat).unwrap();
    assert_eq!(built.root, id("cart"));
    let ex = cat.explode(&id("cart"), Qty::ONE).unwrap();
    assert_eq!(ex.totals.get(&id("bolt")), Some(&u(12)));
    // No work centres named: no routings.
    assert!(cat.routings.is_empty());

    let mut bad_bolt = bolt.clone();
    bad_bolt.mass_g = 60;
    let conflict = AssemblyNode::assembly("Cart 2", 1, vec![bolt, bad_bolt]);
    let before = cat.clone();
    assert!(matches!(build_catalog(&conflict, &BuildOptions::default(), &mut cat), Err(ErpError::Duplicate(_))));
    assert_eq!(cat, before, "a failed build leaves the catalog unchanged");

    let zero = AssemblyNode::assembly("Cart 3", 1, vec![AssemblyNode::part("Pin", 0, "Steel", 5)]);
    assert!(matches!(build_catalog(&zero, &BuildOptions::default(), &mut cat), Err(ErpError::InvalidQuantity(_))));
    let massless = AssemblyNode::assembly("Cart 4", 1, vec![AssemblyNode::part("Ghost", 1, "Steel", 0)]);
    assert!(build_catalog(&massless, &BuildOptions::default(), &mut cat).is_err());
    let unnamed = AssemblyNode::assembly("!!!", 1, vec![AssemblyNode::bought("Seat", 1, 0)]);
    assert!(build_catalog(&unnamed, &BuildOptions::default(), &mut cat).is_err());
    let opts = BuildOptions { fabrication: Some(WorkCentreId::new("nowhere").unwrap()), ..Default::default() };
    assert!(matches!(build_catalog(&tree, &opts, &mut cat), Err(ErpError::UnknownWorkCentre(_))));
    assert_eq!(cat, before);
}

#[test]
fn hostile_assembly_trees_are_rejected() {
    // Too deep.
    let mut n = AssemblyNode::bought("Leaf", 1, 1);
    for i in 0..40 {
        n = AssemblyNode::assembly(&format!("Level {i}"), 1, vec![n]);
    }
    assert!(matches!(build_catalog(&n, &BuildOptions::default(), &mut Catalog::new()), Err(ErpError::TooLarge { .. })));
    // Too many nodes.
    let wide = AssemblyNode::assembly("Wide", 1, (0..20_000).map(|i| AssemblyNode::bought(&format!("P{i}"), 1, 1)).collect());
    assert!(matches!(build_catalog(&wide, &BuildOptions::default(), &mut Catalog::new()), Err(ErpError::TooLarge { .. })));
    // Huge counts multiply into an overflow, not a panic.
    let mut huge = AssemblyNode::part("Grain", 1_000_000, "Sand", u64::MAX);
    huge.mass_g = u64::MAX;
    let t = AssemblyNode::assembly("Dune", 1_000_000, vec![huge]);
    assert!(build_catalog(&t, &BuildOptions::default(), &mut Catalog::new()).is_err());
    // Serde of a tree from a file.
    let parsed: AssemblyNode = serde_json::from_str(r#"{"name":"Box","children":[{"name":"Lid","material":"Oak","mass_g":300}]}"#).unwrap();
    assert_eq!(parsed.count, 1);
    let mut cat = Catalog::new();
    build_catalog(&parsed, &BuildOptions::default(), &mut cat).unwrap();
    assert!(cat.items.contains_key(&id("mat-oak")));
}

fn chain_catalog() -> Catalog {
    let mut c = Catalog::new();
    for n in ["a", "b", "c"] {
        c.add_item(Item::new(n, n, ItemKind::Manufactured, Uom::Each).unwrap()).unwrap();
    }
    c.set_bom(&id("a"), Bom { lines: vec![BomLine::new(&id("b"), u(1), 0)] }).unwrap();
    c.set_bom(&id("b"), Bom { lines: vec![BomLine::new(&id("c"), u(1), 0)] }).unwrap();
    c
}

#[test]
fn bom_cycles_are_rejected_and_named() {
    let mut c = chain_catalog();
    let before = c.clone();
    match c.set_bom(&id("c"), Bom { lines: vec![BomLine::new(&id("a"), u(1), 0)] }) {
        Err(ErpError::BomCycle(path)) => {
            assert_eq!(path.first(), path.last());
            assert_eq!(path.len(), 4, "{path:?}");
            for n in ["a", "b", "c"] {
                assert!(path.iter().any(|p| p == n));
            }
        }
        other => panic!("expected a cycle, got {other:?}"),
    }
    assert_eq!(c, before);
    assert!(matches!(c.set_bom(&id("a"), Bom { lines: vec![BomLine::new(&id("a"), u(1), 0)] }), Err(ErpError::BomCycle(_))));

    // A cycle smuggled in through a save file is caught by validate, explode and MRP.
    let mut json: serde_json::Value = serde_json::to_value(&c).unwrap();
    json["boms"]["c"] = serde_json::json!({"lines": [{"component": "a", "qty_per": 1000}]});
    let bad: Catalog = serde_json::from_value(json).unwrap();
    assert!(matches!(bad.validate(), Err(ErpError::BomCycle(_))));
    assert!(matches!(bad.explode(&id("a"), Qty::ONE), Err(ErpError::BomCycle(_))));
    let d = Demand { item: id("a"), location: loc(), qty: u(1), due_ms: 0 };
    assert!(mrp::run(&bad, &Inventory::new(), &[d], &[], 0).is_err());
}

#[test]
fn hostile_boms_are_rejected_without_panic() {
    let mut c = chain_catalog();
    // Unknown component, zero quantity, too much scrap, BOM on a bought item.
    assert!(matches!(c.set_bom(&id("c"), Bom { lines: vec![BomLine::new(&id("zz"), u(1), 0)] }), Err(ErpError::UnknownItem(_))));
    assert!(c.set_bom(&id("c"), Bom { lines: vec![BomLine::new(&id("a"), Qty::ZERO, 0)] }).is_err());
    c.add_item(Item::new("ore", "Ore", ItemKind::Raw, Uom::Kilogram).unwrap()).unwrap();
    assert!(c.set_bom(&id("c"), Bom { lines: vec![BomLine::new(&id("ore"), u(1), 5_000)] }).is_err());
    assert!(c.set_bom(&id("ore"), Bom { lines: vec![BomLine::new(&id("c"), u(1), 0)] }).is_err());
    assert!(matches!(c.add_item(Item::new("a", "again", ItemKind::Raw, Uom::Each).unwrap()), Err(ErpError::Duplicate(_))));
    assert!(Item::new("bad id!", "x", ItemKind::Raw, Uom::Each).is_err());
    assert!(Item::new("", "x", ItemKind::Raw, Uom::Each).is_err());

    // Huge quantities overflow cleanly.
    c.set_bom(&id("c"), Bom { lines: vec![BomLine::new(&id("ore"), Qty::MAX, 0)] }).unwrap();
    assert!(matches!(c.explode(&id("a"), Qty::MAX), Err(ErpError::Overflow(_))));
    let d = Demand { item: id("a"), location: loc(), qty: Qty::MAX, due_ms: 0 };
    assert!(mrp::run(&c, &Inventory::new(), &[d], &[], 0).is_err());

    // A chain deeper than the limit.
    let mut deep = Catalog::new();
    for i in 0..=limits::MAX_DEPTH + 1 {
        deep.add_item(Item::new(&format!("p{i}"), "p", ItemKind::Manufactured, Uom::Each).unwrap()).unwrap();
    }
    let mut err = None;
    for i in 0..=limits::MAX_DEPTH {
        let r = deep.set_bom(&id(&format!("p{i}")), Bom { lines: vec![BomLine::new(&id(&format!("p{}", i + 1)), u(1), 0)] });
        if let Err(e) = r {
            err = Some(e);
        }
    }
    assert!(matches!(err, Some(ErpError::TooLarge { .. })));

    // An explosion that would fan out to a million lines.
    let mut fan = Catalog::new();
    for i in 0..7 {
        fan.add_item(Item::new(&format!("f{i}"), "f", ItemKind::Manufactured, Uom::Each).unwrap()).unwrap();
    }
    for i in 0..6 {
        let child = id(&format!("f{}", i + 1));
        fan.set_bom(&id(&format!("f{i}")), Bom { lines: (0..10).map(|_| BomLine::new(&child, u(1), 0)).collect() }).unwrap();
    }
    assert!(matches!(fan.explode(&id("f0"), Qty::ONE), Err(ErpError::TooLarge { .. })));
}

#[test]
fn hostile_master_data_is_rejected() {
    assert!(Shifts::daily_hours(&[(8, 16), (12, 20)]).is_err(), "overlap");
    assert!(Shifts::daily_hours(&[(8, 30)]).is_err(), "past the day");
    assert!(Shifts::daily_hours(&[(9, 9)]).is_err(), "empty");
    assert!(WorkCentre::new("w", "W", 0, Shifts::Always, Money::ZERO).is_err());
    assert!(WorkCentre::new("w", "W", 1, Shifts::Cycle { cycle_ms: 0, windows: vec![] }, Money::ZERO).is_err());
    let mut c = widget_catalog(1, Shifts::Always, 1);
    let nowhere = WorkCentreId::new("nowhere").unwrap();
    assert!(c.set_routing(&id("widget"), Routing { operations: vec![Operation::new("x", &nowhere, 0, 0)] }).is_err());
    assert!(c.set_routing(&id("steel"), Routing::default()).is_err());
    let press = WorkCentreId::new("press").unwrap();
    assert!(c.set_routing(&id("widget"), Routing { operations: vec![Operation::new("x", &press, u64::MAX, 0)] }).is_err());
}

// ---- costing ----

#[test]
fn standard_costs_roll_up() {
    let mut c = widget_catalog(1, Shifts::Always, HOUR_MS);
    // Setup of 30 minutes spread over a minimum lot of 10.
    let press = WorkCentreId::new("press").unwrap();
    c.set_routing(&id("widget"), Routing { operations: vec![Operation::new("press", &press, 30 * MINUTE_MS, HOUR_MS)] }).unwrap();
    c.items.get_mut(&id("widget")).unwrap().lot = LotSizing { min: u(10), multiple: Qty::ZERO };
    let costs = roll_up(&c).unwrap();
    let w = costs.get(&id("widget")).unwrap();
    assert_eq!(w.material, Money::milli(4_400).unwrap(), "2.2 kg at 2 cr");
    assert_eq!(w.conversion, cr(63), "one hour at 60 plus 3 minutes of setup");
    assert_eq!(w.total, Money::milli(67_400).unwrap());

    let tank = roll_up(&sample::tank_catalog().unwrap()).unwrap();
    let t = tank.get(&id(TANK)).unwrap();
    let hull = tank.get(&id("hull")).unwrap().total;
    let turret = tank.get(&id("turret")).unwrap().total;
    let gear = tank.get(&id("running-gear")).unwrap().total;
    assert_eq!(t.material, hull.plus(turret).unwrap().plus(gear.plus(gear).unwrap()).unwrap());
    assert!(t.total > cr(9_000 + 1_200), "more than the bought parts: {}", t.total);
}

// ---- MRP ----

#[test]
fn mrp_nets_explodes_and_sizes_lots() {
    let e = sample::tank_economy().unwrap();
    let d = Demand { item: id(TANK), location: loc(), qty: u(2), due_ms: 48 * HOUR_MS };
    let plan = mrp::run(&e.catalog, &e.inventory, &[d], &[], 0).unwrap();
    assert_eq!(plan.planned_qty(&id(TANK)), u(2));
    assert_eq!(plan.planned_qty(&id("track-link")), u(320));
    // 2 x 4950 kg less 2000 kg on hand.
    assert_eq!(plan.planned_qty(&id("mat-armour-steel")), u(7_900));
    // One engine is in stock.
    assert_eq!(plan.planned_qty(&id("engine")), u(1));
    let buy = plan.planned.iter().find(|p| p.item == id("engine")).unwrap();
    assert_eq!(buy.kind, OrderKind::Buy);
    // Components are due when their parent starts.
    let tank = plan.planned.iter().find(|p| p.item == id(TANK)).unwrap();
    let hull = plan.planned.iter().find(|p| p.item == id("hull")).unwrap();
    assert_eq!(hull.due_ms, tank.start_ms);
    assert!(tank.start_ms < tank.due_ms);
    assert!(plan.exceptions.is_empty(), "{:?}", plan.exceptions);
    let rec = plan.records.iter().find(|r| r.item == id("mat-armour-steel")).unwrap();
    assert_eq!((rec.gross, rec.available, rec.net), (u(9_900), u(2_000), u(7_900)));

    // Lot sizing and safety stock.
    let mut c = widget_catalog(1, Shifts::Always, MINUTE_MS);
    c.items.get_mut(&id("steel")).unwrap().lot = LotSizing { min: u(50), multiple: u(25) };
    c.items.get_mut(&id("widget")).unwrap().safety_stock = u(2);
    let d = Demand { item: id("widget"), location: loc(), qty: u(3), due_ms: HOUR_MS };
    let plan = mrp::run(&c, &Inventory::new(), &[d], &[], 0).unwrap();
    assert_eq!(plan.planned_qty(&id("widget")), u(5));
    // 5 x 2.2 = 11 kg -> at least 50 -> a multiple of 25.
    assert_eq!(plan.planned_qty(&id("steel")), u(50));

    // A scheduled receipt due in time covers the requirement.
    let rec = ScheduledReceipt { item: id("widget"), location: loc(), qty: u(5), due_ms: 0, order: None };
    let d = Demand { item: id("widget"), location: loc(), qty: u(3), due_ms: HOUR_MS };
    let plan = mrp::run(&c, &Inventory::new(), &[d], &[rec], 0).unwrap();
    assert!(plan.planned.is_empty(), "{:?}", plan.planned);
}

#[test]
fn mrp_reports_late_starts_when_short() {
    let e = sample::tank_economy().unwrap();
    // Due in one hour: nothing can make it.
    let d = Demand { item: id(TANK), location: loc(), qty: u(1), due_ms: HOUR_MS };
    let plan = mrp::run(&e.catalog, &e.inventory, &[d], &[], 0).unwrap();
    // Final assembly itself fits in the hour; the glacis plate (40 minutes of cutting) cannot.
    assert!(plan.planned.iter().any(|p| p.item == id(TANK) && !p.late));
    assert!(plan.planned.iter().any(|p| p.item == id("glacis-plate") && p.late));
    assert!(plan.exceptions.iter().any(|x| matches!(x, MrpException::LateStart { item, .. } if *item == id("glacis-plate"))));
    // Everything below a late order starts at time zero at the latest (no negative times).
    assert!(plan.planned.iter().all(|p| p.start_ms <= p.due_ms));
}

// ---- simulation ----

#[test]
fn capacity_limits_the_production_timeline() {
    // One machine, one hour per widget: three orders finish at 1, 2 and 3 hours, earliest due first.
    let mut e = Economy::new(widget_catalog(1, Shifts::Always, HOUR_MS), Money::ZERO).unwrap();
    e.receive(&loc(), &id("steel"), u(100)).unwrap();
    let late = e.release_work_order(&id("widget"), &loc(), u(1), 30 * HOUR_MS).unwrap();
    let early = e.release_work_order(&id("widget"), &loc(), u(1), 10 * HOUR_MS).unwrap();
    let mid = e.release_work_order(&id("widget"), &loc(), u(1), 20 * HOUR_MS).unwrap();
    let ev = e.step(5 * HOUR_MS).unwrap();
    assert_eq!(completions(&ev), vec![(early, HOUR_MS), (mid, 2 * HOUR_MS), (late, 3 * HOUR_MS)]);
    assert!(ev.iter().any(|x| matches!(x, Event::WorkCentreIdle { at, .. } if *at == 3 * HOUR_MS)));
    assert_eq!(e.work_centres.values().next().unwrap().busy_ms, 3 * HOUR_MS);
    // Backflushed: 3 x 2.2 kg issued, nothing left reserved, 3 widgets received.
    let steel = e.inventory.get(&loc(), &id("steel"));
    assert_eq!((steel.on_hand, steel.reserved), (kg(93_400), Qty::ZERO));
    assert_eq!(e.inventory.get(&loc(), &id("widget")).on_hand, u(3));

    // Two machines: two in parallel.
    let mut e = Economy::new(widget_catalog(2, Shifts::Always, HOUR_MS), Money::ZERO).unwrap();
    e.receive(&loc(), &id("steel"), u(100)).unwrap();
    for _ in 0..3 {
        e.release_work_order(&id("widget"), &loc(), u(1), 0).unwrap();
    }
    let times: Vec<Millis> = completions(&e.step(5 * HOUR_MS).unwrap()).into_iter().map(|c| c.1).collect();
    assert_eq!(times, vec![HOUR_MS, HOUR_MS, 2 * HOUR_MS]);

    // One shift of 08:00-16:00: ten hours of work started at midnight ends at 10:00 the next day.
    let mut e = Economy::new(widget_catalog(1, Shifts::daily_hours(&[(8, 16)]).unwrap(), HOUR_MS), Money::ZERO).unwrap();
    e.receive(&loc(), &id("steel"), u(100)).unwrap();
    let wo = e.release_work_order(&id("widget"), &loc(), u(10), 0).unwrap();
    let ev = e.step(60 * HOUR_MS).unwrap();
    assert_eq!(completions(&ev), vec![(wo, 34 * HOUR_MS)]);
    let idles: Vec<Millis> = ev.iter().filter_map(|x| if let Event::WorkCentreIdle { at, .. } = x { Some(*at) } else { None }).collect();
    assert_eq!(idles, vec![34 * HOUR_MS, 56 * HOUR_MS], "idle after the order, then at the next shift start");
}

#[test]
fn shortages_hold_work_orders_until_material_arrives() {
    let mut e = Economy::new(widget_catalog(1, Shifts::Always, MINUTE_MS), cr(1_000)).unwrap();
    // 1 kg/s at 2 cr/kg, 100 kg in the ground.
    e.add_node(ResourceNode::new("pit", "Pit", &id("steel"), Some(u(100)), u(1), cr(2)).unwrap()).unwrap();
    let wo = e.release_work_order(&id("widget"), &loc(), u(10), 0).unwrap();
    let ev = e.step(1_000).unwrap();
    assert!(ev.iter().any(|x| matches!(x, Event::Shortage { id, needed, available, .. }
        if *id == wo && *needed == u(22) && *available == Qty::ZERO)));
    // Reported once, not every step.
    assert!(!e.step(1_000).unwrap().iter().any(|x| matches!(x, Event::Shortage { .. })));

    let po = e.purchase(&NodeId::new("pit").unwrap(), &loc(), u(22)).unwrap();
    assert_eq!(e.credits, cr(956));
    let ev = e.step(60_000).unwrap();
    let got = ev.iter().position(|x| matches!(x, Event::PurchaseReceived { id, at, .. } if *id == po && *at == 24_000));
    let started = ev.iter().position(|x| matches!(x, Event::WorkOrderStarted { id, at, .. } if *id == wo && *at == 24_000));
    assert!(got.is_some() && started > got, "{ev:?}");
    let ev = e.step(10 * MINUTE_MS).unwrap();
    assert_eq!(completions(&ev), vec![(wo, 24_000 + 10 * MINUTE_MS)]);

    // The node runs dry: the rest of an order is refunded.
    let po2 = e.purchase(&NodeId::new("pit").unwrap(), &loc(), u(100)).unwrap();
    let before = e.credits;
    let ev = e.step(10 * MINUTE_MS).unwrap();
    assert!(ev.iter().any(|x| matches!(x, Event::NodeDepleted { .. })));
    assert!(ev.iter().any(|x| matches!(x, Event::PurchaseCancelled { id, short, .. } if *id == po2 && *short == u(22))));
    assert_eq!(e.purchase_orders.get(&po2).unwrap().status, PoStatus::Cancelled);
    assert_eq!(e.credits, before.plus(cr(44)).unwrap());
    assert!(e.purchase(&NodeId::new("pit").unwrap(), &loc(), u(1)).is_err(), "nothing left to sell");
    // Not enough credits.
    e.add_node(ResourceNode::new("mkt", "Market", &id("steel"), None, u(1), cr(1_000_000)).unwrap()).unwrap();
    assert!(matches!(e.purchase(&NodeId::new("mkt").unwrap(), &loc(), u(1)), Err(ErpError::InsufficientFunds { .. })));
}

#[test]
fn mining_rate_is_exact_across_step_sizes() {
    let mk = || {
        let mut e = Economy::new(widget_catalog(1, Shifts::Always, 1), cr(1_000_000)).unwrap();
        // Three grams per second: far below one kilogram per millisecond, so the carry matters.
        e.add_node(ResourceNode::new("pit", "Pit", &id("steel"), None, kg(3), Money::ZERO).unwrap()).unwrap();
        e.purchase(&NodeId::new("pit").unwrap(), &loc(), u(1)).unwrap();
        e
    };
    let mut a = mk();
    let mut b = mk();
    a.step(7_000).unwrap();
    for _ in 0..7_000 {
        b.step(1).unwrap();
    }
    // 3 milli-kg/s for 7 s = 21 grams, either way.
    assert_eq!(a.inventory.get(&loc(), &id("steel")).on_hand, kg(21));
    assert_eq!(a.checksum(), b.checksum());
}

#[test]
fn sample_run_builds_tanks_deterministically_and_step_size_does_not_matter() {
    let (a, events, report) = sample::sample_run().unwrap();
    let tanks = a.inventory.get(&loc(), &id(TANK)).on_hand;
    assert_eq!(tanks, u(2), "both tanks built in 48 hours\n{report}");
    assert!(events.iter().any(|x| matches!(x, Event::Shortage { .. })), "materials arrive after release");
    for s in ["### Bill of materials", "### MRP plan", "### Work-centre load", "Warden tank x1", "| Time | Event |"] {
        assert!(report.contains(s), "report lacks {s}");
    }
    let (again, events2, _) = sample::sample_run().unwrap();
    assert_eq!(a.checksum(), again.checksum());
    assert_eq!(events, events2);

    // Same plan stepped in uneven slices reaches the same state.
    let mut b = sample::tank_economy().unwrap();
    let d = Demand { item: id(TANK), location: loc(), qty: u(2), due_ms: 24 * HOUR_MS };
    let plan = mrp::run(&b.catalog, &b.inventory, &[d], &b.scheduled_receipts(), 0).unwrap();
    b.firm(&plan).unwrap();
    let mut uneven = Vec::new();
    let slices = [1, 999, 7 * MINUTE_MS, 13 * HOUR_MS, 3_333_333];
    let mut t = 0;
    let mut i = 0;
    while t < 48 * HOUR_MS {
        let dt = slices[i % slices.len()].min(48 * HOUR_MS - t);
        uneven.extend(b.step(dt).unwrap());
        t += dt;
        i += 1;
    }
    assert_eq!(b.checksum(), a.checksum());
    let done = |ev: &[Event]| completions(ev);
    assert_eq!(done(&uneven), done(&events));
}

#[test]
fn save_games_round_trip_and_hostile_saves_are_rejected() {
    let mut e = sample::tank_economy().unwrap();
    let d = Demand { item: id(TANK), location: loc(), qty: u(1), due_ms: 24 * HOUR_MS };
    let plan = mrp::run(&e.catalog, &e.inventory, &[d], &[], 0).unwrap();
    e.firm(&plan).unwrap();
    e.step(5 * HOUR_MS).unwrap();
    let json = e.to_json().unwrap();
    let mut loaded = Economy::from_json(&json).unwrap();
    assert_eq!(loaded, e);
    e.step(20 * HOUR_MS).unwrap();
    loaded.step(20 * HOUR_MS).unwrap();
    assert_eq!(loaded.checksum(), e.checksum());

    assert!(Economy::from_json("not json").is_err());
    assert!(Economy::from_json(&json.replacen("\"clock_ms\":", "\"clock_ms\":-", 1)).is_err());
    let mut v: serde_json::Value = serde_json::from_str(&json).unwrap();
    let first_wo = v["work_orders"].as_object().unwrap().keys().next().unwrap().clone();
    v["work_orders"][&first_wo]["op_index"] = serde_json::json!(999);
    assert!(Economy::from_json(&v.to_string()).is_err(), "past the routing");
    let mut v: serde_json::Value = serde_json::from_str(&json).unwrap();
    v["inventory"]["stock"][FACTORY]["engine"] = serde_json::json!({"on_hand": 0, "reserved": 5000});
    assert!(Economy::from_json(&v.to_string()).is_err(), "reserved over on hand");
    let mut v: serde_json::Value = serde_json::from_str(&json).unwrap();
    v["nodes"]["iron-ridge"]["item"] = serde_json::json!("unobtainium");
    assert!(Economy::from_json(&v.to_string()).is_err());
}

#[test]
fn hostile_orders_and_steps_are_rejected() {
    let mut e = Economy::new(widget_catalog(1, Shifts::Always, HOUR_MS), Money::ZERO).unwrap();
    assert!(e.step(MAX_STEP_MS + 1).is_err());
    assert!(e.release_work_order(&id("steel"), &loc(), u(1), 0).is_err(), "raw is not made");
    assert!(e.release_work_order(&id("widget"), &loc(), Qty::ZERO, 0).is_err());
    assert!(e.release_work_order(&id("nope"), &loc(), u(1), 0).is_err());
    assert!(e.release_work_order(&id("widget"), &loc(), Qty::MAX, 0).is_err(), "kit overflows");
    assert!(e.purchase(&NodeId::new("nope").unwrap(), &loc(), u(1)).is_err());
    assert!(e.add_node(ResourceNode::new("n", "N", &id("widget"), None, u(1), Money::ZERO).unwrap()).is_err());
    assert!(matches!(e.cancel_work_order(77), Err(ErpError::UnknownOrder(77))));

    // A cancelled order returns its reservation.
    e.receive(&loc(), &id("steel"), u(10)).unwrap();
    let wo = e.release_work_order(&id("widget"), &loc(), u(2), 0).unwrap();
    e.step(1).unwrap();
    assert_eq!(e.inventory.get(&loc(), &id("steel")).reserved, kg(4_400));
    e.cancel_work_order(wo).unwrap();
    assert_eq!(e.inventory.get(&loc(), &id("steel")).reserved, Qty::ZERO);
    assert!(e.cancel_work_order(wo).is_err());
    assert!(e.step(HOUR_MS).unwrap().iter().all(|x| !matches!(x, Event::WorkOrderCompleted { .. })));
    // A long clock keeps working near its limit without overflow panics.
    e.clock_ms = u64::MAX - 10;
    assert!(e.step(100).is_err());
}

#[test]
fn inventory_moves_are_checked() {
    let mut inv = Inventory::new();
    let (a, b) = (loc(), LocationId::new("depot").unwrap());
    let ore = id("ore");
    inv.receive(0, &a, &ore, u(10), "start").unwrap();
    inv.reserve(0, &a, &ore, u(4), "WO 1").unwrap();
    assert!(inv.issue(0, &a, &ore, u(7), "x").is_err(), "only 6 unreserved");
    assert!(inv.reserve(0, &a, &ore, u(7), "x").is_err());
    inv.transfer(0, &a, &b, &ore, u(6)).unwrap();
    assert!(inv.transfer(0, &a, &b, &ore, u(1)).is_err());
    assert_eq!(inv.total_on_hand(&ore), u(10));
    inv.issue_reserved(0, &a, &ore, u(4), "WO 1").unwrap();
    assert_eq!(inv.get(&a, &ore), inventory::Stock::default());
    assert!(inv.issue_reserved(0, &b, &ore, u(1), "x").is_err(), "nothing reserved there");
    assert_eq!(inv.ledger.len() as u64, inv.last_seq);
    for _ in 0..5_000 {
        inv.receive(0, &a, &ore, Qty::ONE, "spam").unwrap();
    }
    assert_eq!(inv.ledger.len(), inventory::LEDGER_CAPACITY);
    assert!(inv.receive(0, &a, &ore, Qty::MAX, "flood").is_err());
}

// ---- purchasing ----

use solidcraft_game_erp::costing::{breakdown, work_order_cost};
use solidcraft_game_erp::report;
use solidcraft_game_erp::sim::Delivery;

const DAY: Millis = 24 * HOUR_MS;

fn sup(s: &str) -> SupplierId {
    SupplierId::new(s).unwrap()
}

fn steel() -> ItemId {
    id("sheet-steel")
}

/// A generic bracket shop: sheet steel from two mills (one invoicing in EUR with freight and
/// duty, bought by the 23.55 kg sheet), bolts by the box of 100, one press.
fn shop() -> Catalog {
    let mut c = Catalog::new();
    c.set_fx_rate("EUR", 1_100_000).unwrap();
    c.add_work_centre(WorkCentre::new("press", "Press", 1, Shifts::Always, cr(60)).unwrap()).unwrap();
    c.add_item(Item::new("sheet-steel", "Sheet steel", ItemKind::Raw, Uom::Kilogram).unwrap().cost(cr(3))).unwrap();
    c.add_item(Item::new("bolt", "Bolt M8", ItemKind::Purchased, Uom::Each).unwrap().cost(Money::milli(100).unwrap())).unwrap();
    c.add_item(Item::new("bracket", "Bracket", ItemKind::Manufactured, Uom::Each).unwrap()).unwrap();
    c.set_bom(&id("bracket"), Bom { lines: vec![BomLine::new(&steel(), kg(2_500), 0), BomLine::new(&id("bolt"), u(4), 0)] }).unwrap();
    let press = WorkCentreId::new("press").unwrap();
    c.set_routing(&id("bracket"), Routing { operations: vec![Operation::new("press", &press, 0, 6 * MINUTE_MS)] }).unwrap();
    c.add_supplier(Supplier::new("mill-a", "Mill A", 5 * DAY).unwrap().currency("EUR").unwrap().landed(cr(50), 20)).unwrap();
    c.add_supplier(Supplier::new("mill-b", "Mill B", 2 * DAY).unwrap()).unwrap();
    c.add_supplier(Supplier::new("fasteners", "Fastener house", DAY).unwrap()).unwrap();
    let sheet = kg(23_550);
    let sources = vec![
        ApprovedSource::new(&sup("mill-a"), 0, cr(40)).unit("sheet", sheet).moq(u(2), u(1)).breaks(&[(Qty::ZERO, cr(40)), (u(10), cr(35))]),
        ApprovedSource::new(&sup("mill-b"), 1, cr(60)).unit("sheet", sheet),
    ];
    c.set_sourcing(&steel(), Sourcing { sources, ..Default::default() }).unwrap();
    let bolts = vec![ApprovedSource::new(&sup("fasteners"), 0, cr(8)).unit("box", u(100))];
    c.set_sourcing(&id("bolt"), Sourcing { sources: bolts, ..Default::default() }).unwrap();
    c
}

fn set_rule(c: &mut Catalog, item: &ItemId, rule: SourcingRule) {
    c.sourcing.get_mut(item).unwrap().rule = rule;
}

#[test]
fn supplier_orders_arrive_after_their_lead_time_in_transit_and_in_parts() {
    let mut c = shop();
    c.suppliers.get_mut(&sup("mill-b")).unwrap().transit_ms = 12 * HOUR_MS;
    let mut e = Economy::new(c.clone(), cr(10_000)).unwrap();
    // 50 kg is three 23.55 kg sheets at 60 cr.
    let po = e.place_po(&PoRequest::new(&steel(), &sup("mill-b"), &loc(), u(50))).unwrap();
    assert_eq!(e.credits, cr(10_000 - 180));
    let p = e.supplier_pos.get(&po).unwrap();
    assert_eq!((p.qty, p.purchase_qty, p.unit.as_deref()), (kg(70_650), u(3), Some("sheet")));
    assert_eq!(p.eta_ms(), Some(2 * DAY));
    assert!(!e.step(36 * HOUR_MS - 1).unwrap().iter().any(|x| matches!(x, Event::PoShipped { .. })));
    assert_eq!(e.supplier_pos.get(&po).unwrap().status, SpoStatus::Open);
    let ev = e.step(1).unwrap();
    assert!(ev.iter().any(|x| matches!(x, Event::PoShipped { id, at, .. } if *id == po && *at == 36 * HOUR_MS)), "{ev:?}");
    assert_eq!(e.supplier_pos.get(&po).unwrap().status, SpoStatus::InTransit);
    // MRP sees the open order as a receipt due at its promise.
    assert!(e.scheduled_receipts().iter().any(|r| r.order == Some(po) && r.due_ms == 2 * DAY && r.qty == kg(70_650)));
    let ev = e.step(12 * HOUR_MS).unwrap();
    assert!(ev.iter().any(|x| matches!(x, Event::PoDelivered { id, complete: true, late_by_ms: 0, at, .. } if *id == po && *at == 2 * DAY)));
    assert_eq!(e.inventory.get(&loc(), &steel()).on_hand, kg(70_650));
    assert_eq!(e.supplier_pos.get(&po).unwrap().status, SpoStatus::Received);
    assert!(e.scheduled_receipts().is_empty());

    // Two deliveries a day apart.
    c.suppliers.get_mut(&sup("mill-b")).unwrap().deliveries_per_po = 2;
    c.suppliers.get_mut(&sup("mill-b")).unwrap().delivery_interval_ms = DAY;
    let mk = || {
        let mut e = Economy::new(c.clone(), cr(10_000)).unwrap();
        e.place_po(&PoRequest::new(&steel(), &sup("mill-b"), &loc(), u(50))).unwrap();
        e.place_po(&PoRequest::new(&id("bolt"), &sup("fasteners"), &loc(), u(250))).unwrap();
        e
    };
    let mut a = mk();
    a.step(2 * DAY).unwrap();
    let p = a.supplier_pos.get(&1).unwrap();
    assert_eq!((p.status, p.received), (SpoStatus::PartiallyReceived, kg(35_325)));
    a.step(DAY).unwrap();
    let p = a.supplier_pos.get(&1).unwrap();
    assert_eq!((p.status, p.received), (SpoStatus::Received, kg(70_650)));
    // 250 bolts are three boxes.
    assert_eq!(a.inventory.get(&loc(), &id("bolt")).on_hand, u(300));
    // Step size does not matter.
    let mut b = mk();
    for dt in [1, 999, 7 * HOUR_MS, 13 * HOUR_MS, DAY, 3 * HOUR_MS] {
        b.step(dt).unwrap();
    }
    b.step(3 * DAY - b.clock_ms).unwrap();
    assert_eq!(a.checksum(), b.checksum());
    assert_eq!(a.supplier_pos, b.supplier_pos);
}

#[test]
fn supplier_reliability_is_seeded_and_deterministic() {
    let mut c = shop();
    c.add_supplier(Supplier::new("flaky", "Flaky metals", DAY).unwrap().reliability(0, 10 * HOUR_MS)).unwrap();
    c.add_supplier(Supplier::new("steady", "Steady metals", DAY).unwrap().reliability(1000, 10 * HOUR_MS)).unwrap();
    let s = c.sourcing.get_mut(&steel()).unwrap();
    s.sources.push(ApprovedSource::new(&sup("flaky"), 5, cr(1)));
    s.sources.push(ApprovedSource::new(&sup("steady"), 6, cr(1)));
    let arrivals = |seed: u64, who: &str| {
        let mut e = Economy::new(c.clone(), cr(100_000)).unwrap().with_seed(seed);
        for _ in 0..6 {
            e.place_po(&PoRequest::new(&steel(), &sup(who), &loc(), u(1))).unwrap();
        }
        let v: Vec<Millis> = e.supplier_pos.values().flat_map(|p| p.deliveries.iter().map(|d: &Delivery| d.arrive_ms)).collect();
        (e, v)
    };
    let (mut e, a) = arrivals(7, "flaky");
    assert!(a.iter().all(|&t| t > DAY && t <= DAY + 10 * HOUR_MS), "{a:?}");
    assert_eq!(arrivals(7, "flaky").1, a, "same seed, same lateness");
    assert_ne!(arrivals(8, "flaky").1, a, "another seed, other lateness");
    assert!(arrivals(7, "steady").1.iter().all(|&t| t == DAY));
    // Each late order is reported at its promise, then delivered late.
    let ev = e.step(2 * DAY).unwrap();
    let late = ev.iter().filter(|x| matches!(x, Event::PoLate { at, .. } if *at == DAY)).count();
    assert_eq!(late, 6);
    assert!(ev.iter().filter(|x| matches!(x, Event::PoDelivered { late_by_ms, .. } if *late_by_ms > 0)).count() == 6);
}

#[test]
fn mrp_releases_purchases_by_supplier_lead_time_and_flags_expedites() {
    let c = shop();
    let inv = Inventory::new();
    let d = |due: Millis| Demand { item: id("bracket"), location: loc(), qty: u(10), due_ms: due };
    let plan = mrp::run(&c, &inv, &[d(10 * DAY), d(20 * DAY)], &[], 0).unwrap();
    let buys: Vec<_> = plan.planned.iter().filter(|p| p.item == steel()).collect();
    assert_eq!(buys.len(), 2, "one purchase per time bucket");
    for (b, due) in buys.iter().zip([10 * DAY, 20 * DAY]) {
        // Due when the bracket order starts (one hour of pressing before its due date), released
        // the preferred mill's five days before that.
        assert_eq!(b.supplier, Some(sup("mill-a")));
        assert_eq!(b.due_ms, due - HOUR_MS);
        assert_eq!(b.start_ms, due - HOUR_MS - 5 * DAY);
        // 25 kg is two sheets (also the minimum): 80 EUR + 2% duty + 50 EUR freight at 1.1.
        assert_eq!((b.qty, b.purchase_qty, b.unit.as_deref()), (kg(47_100), Some(u(2)), Some("sheet")));
        assert_eq!(b.est_cost, Some(Money::milli(144_760).unwrap()));
        assert!(!b.late);
    }
    let bolts = plan.planned.iter().find(|p| p.item == id("bolt")).unwrap();
    assert_eq!((bolts.qty, bolts.start_ms), (u(100), 10 * DAY - HOUR_MS - DAY));
    // Due in three days: the mill cannot make it.
    let plan = mrp::run(&c, &inv, &[d(3 * DAY)], &[], 0).unwrap();
    assert!(plan.planned.iter().any(|p| p.item == steel() && p.late));
    assert!(plan.exceptions.iter().any(|x| matches!(x, MrpException::LateStart { item, .. } if *item == steel())));
    let md = report::purchase_plan(&c, &plan);
    assert!(md.contains("| Sheet steel | Mill A | 47.1 kg | 2 sheet |") && md.contains("late"), "{md}");

    // An open order due after the need is an expedite.
    let mut e = Economy::new(c, cr(10_000)).unwrap();
    let po = e.place_po(&PoRequest::new(&steel(), &sup("mill-b"), &loc(), u(30))).unwrap();
    let plan = mrp::run(&e.catalog, &e.inventory, &[d(DAY)], &e.scheduled_receipts(), 0).unwrap();
    assert!(
        plan.exceptions.iter().any(|x| matches!(x, MrpException::Expedite { order, due_ms, .. } if *order == po && *due_ms == 2 * DAY)),
        "{:?}",
        plan.exceptions
    );
}

#[test]
fn sourcing_rules_choose_suppliers_and_fall_back_to_the_second_source() {
    let mut c = shop();
    let pick = |c: &Catalog, q: Qty| c.source(&steel(), q).unwrap().into_iter().map(|s| (s.supplier.to_string(), s.purchase_qty)).collect::<Vec<_>>();
    assert_eq!(pick(&c, u(25)), vec![("mill-a".to_string(), u(2))]);
    // Cheapest: two sheets are cheaper from Mill B (120 cr against 144.76), ten from Mill A
    // (the 10-sheet price break: 407 EUR = 447.7 cr against 600).
    set_rule(&mut c, &steel(), SourcingRule::Cheapest);
    assert_eq!(pick(&c, u(25)), vec![("mill-b".to_string(), u(2))]);
    assert_eq!(pick(&c, kg(235_500)), vec![("mill-a".to_string(), u(10))]);
    let q = c.source(&steel(), kg(235_500)).unwrap().remove(0);
    assert_eq!(q.landed.total_credits, Money::milli(447_700).unwrap());
    set_rule(&mut c, &steel(), SourcingRule::Fastest);
    assert_eq!(pick(&c, u(25)), vec![("mill-b".to_string(), u(2))]);
    // Split 70/30.
    set_rule(&mut c, &steel(), SourcingRule::Split);
    for (s, share) in c.sourcing.get_mut(&steel()).unwrap().sources.iter_mut().zip([700, 300]) {
        s.share_permille = share;
    }
    assert_eq!(pick(&c, kg(235_500)), vec![("mill-a".to_string(), u(7)), ("mill-b".to_string(), u(3))]);

    // Preferred on hold: the second source takes over, in MRP and when firming.
    set_rule(&mut c, &steel(), SourcingRule::Preferred);
    c.suppliers.get_mut(&sup("mill-a")).unwrap().on_hold = true;
    assert_eq!(pick(&c, u(25)), vec![("mill-b".to_string(), u(2))]);
    let mut e = Economy::new(c.clone(), cr(10_000)).unwrap();
    let d = Demand { item: id("bracket"), location: loc(), qty: u(10), due_ms: 10 * DAY };
    let plan = mrp::run(&e.catalog, &e.inventory, std::slice::from_ref(&d), &[], 0).unwrap();
    assert!(plan.planned.iter().any(|p| p.item == steel() && p.supplier == Some(sup("mill-b")) && p.start_ms == 10 * DAY - HOUR_MS - 2 * DAY));
    let firmed = e.firm(&plan).unwrap();
    assert!(firmed.purchase_orders.iter().any(|id| e.supplier_pos.get(id).is_some_and(|p| p.supplier == sup("mill-b"))));
    assert!(e.place_po(&PoRequest::new(&steel(), &sup("mill-a"), &loc(), u(1))).is_err(), "on hold");
    // Both out: no supplier; MRP plans an unsourced buy (resource nodes, as before).
    c.sourcing.get_mut(&steel()).unwrap().sources[1].blocked = true;
    assert!(c.source(&steel(), u(25)).unwrap().is_empty());
    let plan = mrp::run(&c, &Inventory::new(), &[d], &[], 0).unwrap();
    assert!(plan.planned.iter().any(|p| p.item == steel() && p.supplier.is_none()));
    let mut e = Economy::new(c.clone(), cr(10_000)).unwrap();
    assert!(e.firm(&plan).unwrap().unsourced.iter().any(|(i, _)| *i == steel()));

    // Single-source risks: bolts have one source; steel now has one unblocked source.
    let risks = report::single_source_risks(&c);
    assert!(risks.iter().any(|r| r.item == id("bolt") && r.reason == "one approved source"));
    assert!(risks.iter().any(|r| r.item == steel()));
    assert!(!shop().single_source(&steel()));
    let mut declared = shop();
    declared.sourcing.get_mut(&steel()).unwrap().single_source = true;
    assert!(report::single_source_risks(&declared).iter().any(|r| r.item == steel() && r.reason == "declared single source"));
}

#[test]
fn moq_order_multiples_and_price_breaks_size_orders() {
    let c = shop();
    let src = ApprovedSource::new(&sup("fasteners"), 0, cr(2)).moq(u(100), u(25)).breaks(&[
        (Qty::ZERO, cr(2)),
        (u(200), Money::milli(1_500).unwrap()),
        (u(1_000), cr(1)),
    ]);
    assert_eq!(src.size(u(1)).unwrap(), (u(100), u(100)), "the minimum");
    assert_eq!(src.size(u(130)).unwrap(), (u(150), u(150)), "a multiple of 25");
    assert_eq!(src.size(u(210)).unwrap(), (u(225), u(225)));
    assert_eq!(src.unit_price(u(150)), Some(cr(2)));
    assert_eq!(src.unit_price(u(225)), Some(Money::milli(1_500).unwrap()));
    assert_eq!(src.unit_price(u(1_000)), Some(cr(1)));
    let q = c.quote(&id("bolt"), &src, u(210), None).unwrap();
    assert_eq!((q.qty, q.landed.goods, q.landed.total_credits), (u(225), Money::milli(337_500).unwrap(), Money::milli(337_500).unwrap()));
    // No price at all: the item's standard cost.
    let free = ApprovedSource { prices: Vec::new(), ..ApprovedSource::new(&sup("fasteners"), 0, cr(1)) };
    assert_eq!(c.quote(&id("bolt"), &free, u(10), None).unwrap().landed.goods, cr(1));

    let mut bad = shop();
    let unsorted = ApprovedSource::new(&sup("fasteners"), 0, cr(1)).breaks(&[(u(10), cr(1)), (u(5), cr(2))]);
    assert!(bad.set_sourcing(&id("bolt"), Sourcing { sources: vec![unsorted], ..Default::default() }).is_err());
    let negative = ApprovedSource::new(&sup("fasteners"), 0, Money::milli(-1).unwrap());
    assert!(bad.set_sourcing(&id("bolt"), Sourcing { sources: vec![negative], ..Default::default() }).is_err());
    assert_eq!(bad, shop(), "rejected sourcing leaves the catalog unchanged");
}

#[test]
fn purchase_units_convert_and_round_up_to_whole_units() {
    let c = shop();
    let src = c.source_of(&steel(), &sup("mill-b")).unwrap();
    assert_eq!(src.size(kg(24_000)).unwrap(), (u(2), kg(47_100)), "24 kg needs two whole sheets");
    assert_eq!(src.size(kg(23_550)).unwrap(), (u(1), kg(23_550)));
    assert_eq!(src.to_purchase(kg(47_100)), u(2));
    assert_eq!(src.to_purchase(kg(30_000)), Qty::milli(1_273).unwrap());
    let bolts = c.source_of(&id("bolt"), &sup("fasteners")).unwrap();
    assert_eq!(bolts.size(u(12_001)).unwrap().0, u(121), "boxes of 100");

    let mut e = Economy::new(c, cr(10_000)).unwrap();
    e.place_po(&PoRequest::new(&steel(), &sup("mill-b"), &loc(), kg(24_000))).unwrap();
    e.step(2 * DAY).unwrap();
    let md = report::stock_table_dual(&e, &loc());
    assert!(md.contains("| Sheet steel | 47.1 kg | 2 sheet | 0 kg |"), "{md}");
}

fn plated_shop(credits: i64) -> (Economy, u64) {
    let mut c = shop();
    c.add_supplier(Supplier::new("plater", "Plating shop", 2 * DAY).unwrap()).unwrap();
    let press = WorkCentreId::new("press").unwrap();
    let outside = WorkCentreId::new("outside").unwrap();
    let plate = Subcontract { setup_cost: cr(20), ..Subcontract::new(&sup("plater"), 2 * DAY, cr(3)) };
    c.set_routing(
        &id("bracket"),
        Routing { operations: vec![Operation::new("press", &press, 0, 6 * MINUTE_MS), Operation::outside("zinc plate", &outside, plate)] },
    )
    .unwrap();
    let mut e = Economy::new(c, cr(credits)).unwrap();
    e.receive(&loc(), &steel(), u(100)).unwrap();
    e.receive(&loc(), &id("bolt"), u(100)).unwrap();
    let wo = e.release_work_order(&id("bracket"), &loc(), u(10), 0).unwrap();
    (e, wo)
}

#[test]
fn subcontracted_operations_send_work_out_and_back() {
    let (mut e, wo) = plated_shop(1_000);
    assert_eq!(e.catalog.lead_time(&id("bracket"), u(10)).unwrap(), HOUR_MS + 2 * DAY, "MRP plans the outside lead time");
    let ev = e.step(HOUR_MS).unwrap();
    assert!(ev.iter().any(|x| matches!(x, Event::SentToSubcontractor { id, cost, back_ms, qty, at, .. }
        if *id == wo && *cost == cr(50) && *back_ms == HOUR_MS + 2 * DAY && *qty == u(10) && *at == HOUR_MS)));
    assert_eq!(e.credits, cr(950));
    // The work is at the supplier: tracked there, and the press is free.
    let w = e.work_orders.get(&wo).unwrap();
    assert_eq!(w.outside.as_ref().map(|o| o.supplier.clone()), Some(sup("plater")));
    assert!(ev.iter().any(|x| matches!(x, Event::WorkCentreIdle { at, .. } if *at == HOUR_MS)));
    assert!(report::single_source_risks(&e.catalog).iter().any(|r| r.reason.starts_with("outside operation")));
    let ev = e.step(2 * DAY).unwrap();
    assert!(ev.iter().any(|x| matches!(x, Event::ReturnedFromSubcontractor { id, at, .. } if *id == wo && *at == HOUR_MS + 2 * DAY)));
    assert_eq!(completions(&ev), vec![(wo, HOUR_MS + 2 * DAY)]);
    assert_eq!(e.inventory.get(&loc(), &id("bracket")).on_hand, u(10));
    let cost = work_order_cost(&e, wo).unwrap();
    assert_eq!((cost.subcontract, cost.labour), (cr(50), cr(60)));
    // Per unit: 3 cr plus the 20 cr batch charge over a lot of one.
    assert_eq!(breakdown(&e.catalog).unwrap().get(&id("bracket")).unwrap().subcontract, cr(23));
    assert!(report::spend(&e).unwrap().by_supplier.get("Plating shop") == Some(&cr(50)));

    // Without the credits the work waits, once reported, and goes when they are there.
    let (mut e, wo) = plated_shop(10);
    let ev = e.step(HOUR_MS).unwrap();
    assert!(ev.iter().any(|x| matches!(x, Event::SubcontractHeld { id, needed, .. } if *id == wo && *needed == cr(50))));
    assert!(!e.step(HOUR_MS).unwrap().iter().any(|x| matches!(x, Event::SubcontractHeld { .. })));
    e.credits = cr(100);
    let ev = e.step(1).unwrap();
    assert!(ev.iter().any(|x| matches!(x, Event::SentToSubcontractor { .. })));
    // Saved and loaded mid-flight, it carries on identically.
    let mut back = Economy::from_json(&e.to_json().unwrap()).unwrap();
    assert_eq!(back, e);
    assert_eq!(completions(&back.step(3 * DAY).unwrap()), completions(&e.step(3 * DAY).unwrap()));
    assert_eq!(back.checksum(), e.checksum());
}

#[test]
fn scrap_and_yield_gross_up_quantities() {
    assert_eq!(BomLine::new(&steel(), kg(1_000), 0).yielding(250).requirement(u(1)).unwrap(), kg(4_000), "a quarter ends up in the part");
    assert_eq!(BomLine::new(&steel(), kg(1_000), 100).yielding(500).requirement(u(1)).unwrap(), kg(2_200), "scrap, then yield");
    assert_eq!(BomLine::new(&steel(), kg(1_000), 0).yielding(1000).requirement(u(3)).unwrap(), kg(3_000));

    let mut c = shop();
    let press = WorkCentreId::new("press").unwrap();
    c.set_routing(&id("bracket"), Routing { operations: vec![Operation::new("press", &press, 0, 6 * MINUTE_MS).yielding(800)] }).unwrap();
    // 10 good at 80% is 12.5 started, whole brackets: 13.
    assert_eq!(c.start_qty(&id("bracket"), u(10)).unwrap(), u(13));
    assert_eq!(c.lead_time(&id("bracket"), u(10)).unwrap(), 78 * MINUTE_MS);
    let d = Demand { item: id("bracket"), location: loc(), qty: u(10), due_ms: 10 * DAY };
    let plan = mrp::run(&c, &Inventory::new(), &[d], &[], 0).unwrap();
    let rec = plan.records.iter().find(|r| r.item == steel()).unwrap();
    assert_eq!(rec.gross, kg(32_500), "13 x 2.5 kg");
    assert_eq!(plan.records.iter().find(|r| r.item == id("bolt")).unwrap().gross, u(52));

    let mut e = Economy::new(c.clone(), cr(0)).unwrap();
    e.receive(&loc(), &steel(), u(100)).unwrap();
    e.receive(&loc(), &id("bolt"), u(100)).unwrap();
    assert_eq!(e.kit(&id("bracket"), u(10)).unwrap(), vec![(id("bolt"), u(52)), (steel(), kg(32_500))]);
    let wo = e.release_work_order(&id("bracket"), &loc(), u(10), 0).unwrap();
    assert_eq!(completions(&e.step(2 * HOUR_MS).unwrap()), vec![(wo, 78 * MINUTE_MS)]);
    assert_eq!(e.work_orders.get(&wo).unwrap().scrapped, u(3));
    assert_eq!(e.inventory.get(&loc(), &id("bracket")).on_hand, u(10));
    assert_eq!(e.inventory.get(&loc(), &steel()).on_hand, kg(67_500));

    // Bounds: a 0.5% BOM yield, a 5% operation yield and 500% scrap are rejected.
    assert!(c.set_bom(&id("bracket"), Bom { lines: vec![BomLine::new(&steel(), u(1), 0).yielding(5)] }).is_err());
    assert!(c.set_routing(&id("bracket"), Routing { operations: vec![Operation::new("p", &press, 0, 1).yielding(50)] }).is_err());
    assert!(c.set_bom(&id("bracket"), Bom { lines: vec![BomLine::new(&steel(), u(1), 5_000)] }).is_err());
    // A hostile save with a yield out of bounds is caught on load.
    let mut v = serde_json::to_value(&e).unwrap();
    v["catalog"]["routings"]["bracket"]["operations"][0]["yield_permille"] = serde_json::json!(1);
    assert!(Economy::from_json(&v.to_string()).is_err());
}

#[test]
fn money_rolls_up_with_currencies_freight_and_duty() {
    let mut c = shop();
    c.items.get_mut(&steel()).unwrap().category = Some("sheet metal".into());
    let mut e = Economy::new(c, cr(1_000)).unwrap();
    // Ten sheets from Mill A: 350 EUR, 2% duty 7 EUR, freight 50 EUR; 407 EUR at 1.1.
    let po = e.place_po(&PoRequest::new(&steel(), &sup("mill-a"), &loc(), kg(235_500))).unwrap();
    let p = e.supplier_pos.get(&po).unwrap();
    assert_eq!(p.currency.as_ref().map(|c| c.as_str()), Some("EUR"));
    assert_eq!((p.goods, p.duty, p.freight, p.total_credits), (cr(350), cr(7), cr(50), Money::milli(447_700).unwrap()));
    assert_eq!(p.price_kind, PriceKind::Quote);
    assert_eq!(e.credits, Money::milli(552_300).unwrap());
    // Freight per order can be overridden (collected by our own truck).
    let req = PoRequest { freight: Some(Money::ZERO), ..PoRequest::new(&steel(), &sup("mill-a"), &loc(), kg(235_500)) };
    let po2 = e.place_po(&req).unwrap();
    assert_eq!(e.supplier_pos.get(&po2).unwrap().total_credits, Money::milli(392_700).unwrap());
    // Not enough credits.
    assert!(matches!(e.place_po(&PoRequest::new(&steel(), &sup("mill-a"), &loc(), u(10_000))), Err(ErpError::InsufficientFunds { .. })));
    // Cancelling refunds what has not arrived.
    let before = e.credits;
    assert_eq!(e.cancel_po(po2).unwrap(), Money::milli(392_700).unwrap());
    assert_eq!(e.credits, before.plus(Money::milli(392_700).unwrap()).unwrap());
    assert!(e.cancel_po(po2).is_err());

    let sp = report::spend(&e).unwrap();
    assert_eq!(sp.by_supplier.get("Mill A"), Some(&Money::milli(447_700).unwrap()));
    assert_eq!(sp.by_category.get("sheet metal"), Some(&Money::milli(447_700).unwrap()));
    assert_eq!(sp.by_class.get("raw"), Some(&Money::milli(447_700).unwrap()));
    assert!(report::spend_table(&e).unwrap().contains("| Mill A | 447.7 cr |"));
    assert!(report::open_pos(&e).contains("| Sheet steel | Mill A | 235.5 kg | 0 kg | open |"));

    // Cost roll-up: steel at Mill A's two-sheet minimum, 81.6 EUR (goods and duty) for 47.1 kg
    // is 1.906 cr/kg; bolts 8 cr a box of 100; six minutes of pressing at 60 cr/h.
    let b = breakdown(&e.catalog).unwrap();
    assert_eq!(b.get(&steel()).unwrap().raw, Money::milli(1_906).unwrap());
    let br = b.get(&id("bracket")).unwrap();
    assert_eq!((br.raw, br.purchased, br.labour, br.subcontract), (Money::milli(4_765).unwrap(), Money::milli(320).unwrap(), cr(6), Money::ZERO));
    assert_eq!(br.total, Money::milli(11_085).unwrap());
    assert_eq!(roll_up(&e.catalog).unwrap().get(&id("bracket")).unwrap().total, br.total);
    let wo = e.release_work_order(&id("bracket"), &loc(), u(10), 0).unwrap();
    assert_eq!(work_order_cost(&e, wo).unwrap().total, Money::milli(110_850).unwrap());

    // Exchange rates are checked.
    let mut c = shop();
    assert!(c.add_supplier(Supplier::new("far", "Far", DAY).unwrap().currency("XYZ").unwrap()).is_err(), "no rate");
    assert!(c.set_fx_rate("EUR", 0).is_err());
    assert!(c.set_fx_rate("EUR", -5).is_err());
    assert!(c.set_fx_rate("EUR", i64::MAX).is_err());
    assert!(c.set_fx_rate("bad code!", 1).is_err());
}

#[test]
fn shelf_life_lots_expire_first_in_first_out() {
    let mut c = shop();
    c.add_item(Item::new("glue", "Glue", ItemKind::Raw, Uom::Litre).unwrap().procured(ProcurementClass::Consumable).shelf_life(3 * DAY)).unwrap();
    let glue = id("glue");
    let mut e = Economy::new(c, cr(0)).unwrap();
    e.receive(&loc(), &glue, u(10)).unwrap();
    e.step(2 * DAY).unwrap();
    e.receive(&loc(), &glue, u(5)).unwrap();
    assert_eq!(e.inventory.lots_of(&loc(), &glue).len(), 2);
    // Issues take the oldest lot first.
    e.inventory.issue(e.clock_ms, &loc(), &glue, u(4), "use").unwrap();
    assert_eq!(e.inventory.lots_of(&loc(), &glue)[0].qty, u(6));
    // A transfer keeps the expiry.
    let depot = LocationId::new("depot").unwrap();
    e.inventory.transfer(e.clock_ms, &loc(), &depot, &glue, u(1)).unwrap();
    assert_eq!(e.inventory.lots_of(&depot, &glue)[0].expires_ms, 3 * DAY);
    let ev = e.step(DAY).unwrap();
    assert!(ev.iter().any(|x| matches!(x, Event::LotExpired { qty, at, location, .. } if *qty == u(5) && *at == 3 * DAY && *location == loc())));
    assert!(ev.iter().any(|x| matches!(x, Event::LotExpired { qty, location, .. } if *qty == u(1) && *location == depot)));
    assert_eq!(e.inventory.get(&loc(), &glue).on_hand, u(5));
    // Stock promised to a work order is used, not scrapped.
    e.inventory.reserve(e.clock_ms, &loc(), &glue, u(2), "WO").unwrap();
    let ev = e.step(2 * DAY).unwrap();
    assert!(ev.iter().any(|x| matches!(x, Event::LotExpired { qty, at, .. } if *qty == u(3) && *at == 5 * DAY)));
    let st = e.inventory.get(&loc(), &glue);
    assert_eq!((st.on_hand, st.reserved), (u(2), u(2)));
    assert!(e.inventory.lots.is_empty());
    e.inventory.validate().unwrap();
    // Save games keep lots; hostile lots are rejected.
    let mut e2 = Economy::new(shop(), cr(0)).unwrap();
    e2.catalog.add_item(Item::new("glue", "Glue", ItemKind::Raw, Uom::Litre).unwrap().shelf_life(DAY)).unwrap();
    e2.receive(&loc(), &glue, u(3)).unwrap();
    let json = e2.to_json().unwrap();
    assert_eq!(Economy::from_json(&json).unwrap(), e2);
    let mut v: serde_json::Value = serde_json::from_str(&json).unwrap();
    v["inventory"]["lots"][FACTORY]["glue"][0]["qty"] = serde_json::json!(99_000);
    assert!(Economy::from_json(&v.to_string()).is_err(), "lots over on hand");
    assert!(Catalog::new().add_item(Item::new("x", "x", ItemKind::Raw, Uom::Litre).unwrap().shelf_life(0)).is_err());
}

#[test]
fn purchase_orders_clear_shortages_over_time() {
    let mut c = shop();
    set_rule(&mut c, &steel(), SourcingRule::Fastest);
    let mut e = Economy::new(c, cr(10_000)).unwrap();
    let d = Demand { item: id("bracket"), location: loc(), qty: u(10), due_ms: 3 * DAY };
    let plan = mrp::run(&e.catalog, &e.inventory, &[d], &[], 0).unwrap();
    let firmed = e.firm(&plan).unwrap();
    assert_eq!((firmed.work_orders.len(), firmed.purchase_orders.len(), firmed.unsourced.len()), (1, 2, 0));
    let mut all = Vec::new();
    let ev = e.step(1).unwrap();
    all.extend(ev.clone());
    assert!(ev.iter().any(|x| matches!(x, Event::Shortage { .. })));
    let rows = report::shortages(&e).unwrap();
    assert_eq!(rows.len(), 2);
    for r in &rows {
        let (po, eta) = r.fix.unwrap();
        assert!(e.supplier_pos.contains_key(&po));
        assert_eq!(eta, if r.item == steel() { 2 * DAY } else { DAY });
    }
    assert!(report::shortage_table(&e).unwrap().contains("| PO "));
    all.extend(e.step(DAY).unwrap());
    assert_eq!(report::shortages(&e).unwrap().len(), 1, "bolts arrived");
    let ev = e.step(DAY).unwrap();
    all.extend(ev.clone());
    assert!(ev.iter().any(|x| matches!(x, Event::WorkOrderStarted { at, .. } if *at == 2 * DAY)));
    assert!(report::shortages(&e).unwrap().is_empty());
    e.step(DAY).unwrap();
    assert_eq!(e.inventory.get(&loc(), &id("bracket")).on_hand, u(10));
    // Report helpers run on it.
    assert!(report::lead_table(&e.catalog, 5).contains("| Sheet steel | 5d 0h | Mill A |"));
    let log = report::event_log(&e.catalog, &all, 50);
    assert!(log.contains("PO 2 delivered") && log.contains("PO 3 delivered"), "{log}");
    // A shortage with nothing on order says so.
    e.release_work_order(&id("bracket"), &loc(), u(100), 0).unwrap();
    e.step(1).unwrap();
    assert!(report::shortage_table(&e).unwrap().contains("nothing on order"));
}

#[test]
fn old_format_saves_load_and_simulate_identically() {
    // The sample factory has no suppliers, lots or yields: its state, saves and checksum are
    // those of the format before purchasing (the checksum documented in the wiki).
    let (a, _, report) = sample::sample_run().unwrap();
    assert_eq!(format!("{:016x}", a.checksum()), "622de7080c4f65f5", "{report}");
    let json = a.to_json().unwrap();
    for key in ["suppliers", "sourcing", "fx", "seed", "lots", "yield_permille", "subcontract", "outside", "scrapped", "procurement", "supplier_pos"]
    {
        let key = format!("\"{key}\"");
        assert!(!json.contains(&key), "an old save gains `{key}`");
    }
    let loaded = Economy::from_json(&json).unwrap();
    assert_eq!(loaded.to_json().unwrap(), json);
    // A pre-purchasing save (no new fields at all) loads, steps and hashes like the original.
    let mut e = sample::tank_economy().unwrap();
    let d = Demand { item: id(TANK), location: loc(), qty: u(1), due_ms: 24 * HOUR_MS };
    let plan = mrp::run(&e.catalog, &e.inventory, &[d], &e.scheduled_receipts(), 0).unwrap();
    assert!(plan.planned.iter().all(|p| p.supplier.is_none() && p.est_cost.is_none()));
    e.firm(&plan).unwrap();
    e.step(3 * HOUR_MS).unwrap();
    let mut old = Economy::from_json(&e.to_json().unwrap()).unwrap();
    assert_eq!(old.step(40 * HOUR_MS).unwrap(), e.step(40 * HOUR_MS).unwrap());
    assert_eq!(old.checksum(), e.checksum());
}

#[test]
fn the_documented_catalog_example_loads_and_plans() {
    let c: Catalog = serde_json::from_str(include_str!("../examples/purchasing_catalog.json")).unwrap();
    c.validate().unwrap();
    let s = c.suppliers.get(&sup("mill-north")).unwrap();
    assert_eq!((s.reliability_permille, s.deliveries()), (900, 2));
    let glue = c.items.get(&id("adhesive")).unwrap();
    assert_eq!(glue.procurement_class(), ProcurementClass::Consumable);
    assert_eq!(glue.attributes.get("hazard").map(String::as_str), Some("flammable"));
    assert!(c.items.get(&steel()).unwrap().certificate_required);
    let mut e = Economy::new(c, cr(1_000_000)).unwrap().with_seed(42);
    e.receive(&loc(), &id("adhesive"), u(10)).unwrap();
    let d = Demand { item: id("bracket"), location: loc(), qty: u(20), due_ms: 30 * DAY };
    let plan = mrp::run(&e.catalog, &e.inventory, &[d], &[], 0).unwrap();
    let buy = plan.planned.iter().find(|p| p.item == steel()).unwrap();
    assert!(buy.supplier.is_some() && buy.purchase_qty.unwrap() >= u(1));
    e.firm(&plan).unwrap();
    let mut events = Vec::new();
    for _ in 0..40 {
        events.extend(e.step(DAY).unwrap());
    }
    assert_eq!(e.inventory.get(&loc(), &id("bracket")).on_hand, u(20), "{:#?}", events);
    assert!(events.iter().any(|x| matches!(x, Event::SentToSubcontractor { .. })));
    // A round trip keeps every new field.
    let json = serde_json::to_string(&e.catalog).unwrap();
    assert_eq!(serde_json::from_str::<Catalog>(&json).unwrap(), e.catalog);
}

#[test]
fn hostile_purchasing_input_never_panics() {
    let base = serde_json::to_value(shop()).unwrap();
    let bad = |path: &[&str], v: serde_json::Value| {
        let mut j = base.clone();
        let mut cur = &mut j;
        for p in &path[..path.len() - 1] {
            cur = if let Ok(i) = p.parse::<usize>() { &mut cur[i] } else { &mut cur[*p] };
        }
        cur[path[path.len() - 1]] = v;
        serde_json::from_value::<Catalog>(j).map_err(|e| e.to_string()).and_then(|c| c.validate().map_err(|e| e.to_string()))
    };
    let src = ["sourcing", "sheet-steel", "sources", "0"];
    let at = |k: &'static str| -> Vec<&'static str> { [&src[..], &[k]].concat() };
    for (path, v) in [
        (at("moq"), serde_json::json!(-5)),
        (at("moq"), serde_json::json!(1e300)),
        (at("moq"), serde_json::json!(f64::NAN)),
        (at("share_permille"), serde_json::json!(2000)),
        (at("lead_time_ms"), serde_json::json!(u64::MAX)),
        (at("supplier"), serde_json::json!("nobody")),
        (at("unit"), serde_json::json!({"symbol": "sheet", "per": 0})),
        (at("unit"), serde_json::json!({"symbol": "a-very-long-unit-symbol", "per": 1})),
        (at("currency"), serde_json::json!("XYZ")),
        (vec!["suppliers", "mill-b", "reliability_permille"], serde_json::json!(1001)),
        (vec!["suppliers", "mill-b", "deliveries_per_po"], serde_json::json!(1000)),
        (vec!["suppliers", "mill-b", "transit_ms"], serde_json::json!(10 * DAY)),
        (vec!["suppliers", "mill-b", "duty_permille"], serde_json::json!(20_000)),
        (vec!["suppliers", "mill-b", "freight_per_po"], serde_json::json!(-1)),
        (vec!["suppliers", "mill-b", "id"], serde_json::json!("mill-c")),
        (vec!["fx", "EUR"], serde_json::json!(0)),
        (vec!["items", "bolt", "shelf_life_ms"], serde_json::json!(0)),
        (vec!["items", "bolt", "category"], serde_json::json!("x".repeat(10_000))),
        (vec!["sourcing", "bracket"], serde_json::json!({"sources": []})),
        (vec!["boms", "bolt"], serde_json::json!({"lines": [{"component": "bracket", "qty_per": 1000}]})),
    ] {
        assert!(bad(&path, v.clone()).is_err(), "{path:?} = {v} was accepted");
    }
    let many: serde_json::Map<String, serde_json::Value> = (0..100).map(|i| (format!("k{i}"), serde_json::json!("v"))).collect();
    assert!(bad(&["items", "bolt", "attributes"], serde_json::Value::Object(many)).is_err());

    // Huge quantities and prices overflow cleanly.
    let c = shop();
    let huge = ApprovedSource::new(&sup("mill-b"), 0, Money::MAX).unit("sheet", Qty::MAX);
    assert!(huge.size(Qty::MAX).is_ok_and(|(pu, _)| pu == u(1)));
    let _ = c.quote(&steel(), &huge, Qty::MAX, None);
    let pricey = ApprovedSource::new(&sup("mill-b"), 0, Money::MAX).moq(Qty::MAX, Qty::ZERO);
    assert!(matches!(c.quote(&steel(), &pricey, u(1), None), Err(ErpError::Overflow(_))));
    let mut e = Economy::new(c.clone(), Money::MAX).unwrap();
    assert!(e.place_po(&PoRequest::new(&steel(), &sup("mill-b"), &loc(), Qty::MAX)).is_err());
    assert!(e.place_po(&PoRequest::new(&steel(), &sup("mill-b"), &loc(), Qty::ZERO)).is_err());
    assert!(e.place_po(&PoRequest::new(&id("bracket"), &sup("mill-b"), &loc(), u(1))).is_err(), "made");
    assert!(e.place_po(&PoRequest::new(&id("bolt"), &sup("mill-b"), &loc(), u(1))).is_err(), "not approved");
    let neg = PoRequest { freight: Some(Money::milli(-5).unwrap()), ..PoRequest::new(&steel(), &sup("mill-b"), &loc(), u(1)) };
    assert!(e.place_po(&neg).is_err());
    assert!(matches!(e.cancel_po(999), Err(ErpError::UnknownOrder(999))));
    let d = Demand { item: id("bracket"), location: loc(), qty: Qty::MAX, due_ms: 0 };
    assert!(mrp::run(&c, &Inventory::new(), &[d], &[], 0).is_err());
    assert!(Supplier::new("s", "S", 400 * DAY).is_err(), "over a year");
    let mut c2 = c.clone();
    assert!(c2.set_sourcing(&id("bracket"), Sourcing::default()).is_err(), "made items are not sourced");
    let dup = vec![ApprovedSource::new(&sup("mill-b"), 0, cr(1)), ApprovedSource::new(&sup("mill-b"), 1, cr(1))];
    assert!(matches!(c2.set_sourcing(&steel(), Sourcing { sources: dup, ..Default::default() }), Err(ErpError::Duplicate(_))));
    assert!(c2.add_supplier(Supplier::new("mill-b", "Again", DAY).unwrap()).is_err());
    let press = WorkCentreId::new("press").unwrap();
    let ghost = Operation::outside("x", &press, Subcontract::new(&sup("ghost"), DAY, cr(1)));
    assert!(c2.set_routing(&id("bracket"), Routing { operations: vec![ghost] }).is_err());
    assert_eq!(c2, c);

    // Hostile saves: orders naming unknown suppliers or deliveries that do not add up.
    let mut e = Economy::new(shop(), cr(10_000)).unwrap();
    e.place_po(&PoRequest::new(&steel(), &sup("mill-b"), &loc(), u(30))).unwrap();
    let json = e.to_json().unwrap();
    let mut v: serde_json::Value = serde_json::from_str(&json).unwrap();
    v["supplier_pos"]["1"]["supplier"] = serde_json::json!("ghost");
    assert!(Economy::from_json(&v.to_string()).is_err());
    let mut v: serde_json::Value = serde_json::from_str(&json).unwrap();
    v["supplier_pos"]["1"]["deliveries"][0]["qty"] = serde_json::json!(1);
    assert!(Economy::from_json(&v.to_string()).is_err());
    let mut v: serde_json::Value = serde_json::from_str(&json).unwrap();
    v["supplier_pos"]["1"]["deliveries"] = serde_json::Value::Array(vec![serde_json::json!({"qty": 1, "promised_ms": 0, "arrive_ms": 0}); 200]);
    assert!(Economy::from_json(&v.to_string()).is_err());
    let mut v: serde_json::Value = serde_json::from_str(&json).unwrap();
    v["supplier_pos"]["1"]["deliveries"][0]["arrive_ms"] = serde_json::json!(u64::MAX);
    let mut far = Economy::from_json(&v.to_string()).unwrap();
    assert!(far.step(MAX_STEP_MS).is_ok(), "a delivery at the end of time just never comes");
}
