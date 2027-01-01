//! The ERP economy: BOMs, assembly trees, MRP, costing, the factory simulation and hostile input.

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
    let rec = ScheduledReceipt { item: id("widget"), location: loc(), qty: u(5), due_ms: 0 };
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
