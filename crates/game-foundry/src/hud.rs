//! The heads-up display: plain text the Command object publishes in its `hud` component
//! (`{"text": ..., "box": [x0, y0, x1, y1] | null}`). The web player draws it over the canvas; the
//! headless run prints it. It shows the player's factory as the ERP sees it: stock, power, work
//! orders in progress, and which raw materials the waiting orders are short of.
use std::fmt::Write as _;

use solidcraft_game_core::World;

use crate::config::{Kind, Side};
use crate::economy::{fmt_clock, fmt_kg};
use crate::sim::FoundryFront;

/// Raw materials in the order the HUD lists them.
const RAW: [(&str, &str); 4] = [("mat-steel", "Steel"), ("mat-aluminum", "Aluminum"), ("mat-rubber", "Rubber"), ("mat-glass", "Glass")];

pub fn compose(ff: &FoundryFront, _world: &World, now_ms: u64) -> String {
    let mut s = String::new();
    let _ = writeln!(s, "FOUNDRY FRONT  {}", fmt_clock(now_ms));
    match ff.winner {
        Some(Side::Player) => {
            let _ = writeln!(s, "VICTORY: the enemy factory is destroyed");
        }
        Some(_) => {
            let _ = writeln!(s, "DEFEAT: your factory is destroyed");
        }
        None => {}
    }
    let side = Side::Player;
    let Some(f) = ff.factories.get(&side) else {
        let _ = writeln!(s, "(no factory)");
        return s;
    };
    let units = |side: Side| format!("{} harvesters, {} tanks", ff.count(side, Kind::Harvester), ff.count(side, Kind::Tank));
    let _ = writeln!(s, "Army: {}   Enemy: {}", units(Side::Player), units(Side::Enemy));
    let _ = writeln!(
        s,
        "Power {:.0}/{:.0} MW  Fabrication {}/{}  Assembly {}/{}",
        f.power_supply, f.power_demand, f.fab_on, ff.rules.fab_machines, f.asm_on, ff.rules.asm_machines
    );
    let stock: Vec<String> = RAW.iter().map(|(id, name)| format!("{name} {}", fmt_kg(f.on_hand(id)))).collect();
    let _ = writeln!(s, "Stock: {}", stock.join("  "));
    let _ = writeln!(s, "Credits {}  Ore refined {}", f.econ.credits, fmt_kg(crate::economy::kg(f.ore_refined_kg)));
    let open: Vec<String> =
        [Kind::Harvester, Kind::Tank].iter().filter(|k| f.open_orders(**k) > 0).map(|k| format!("{} x{}", k.label(), f.open_orders(*k))).collect();
    let _ = writeln!(
        s,
        "Orders: {}  ({} work orders running, {} waiting for kit)",
        if open.is_empty() { "none".to_owned() } else { open.join(", ") },
        f.in_progress().len(),
        f.waiting_orders()
    );
    for (id, name, frac) in f.in_progress().into_iter().take(4) {
        let _ = writeln!(s, "  WO {id} {name} {:.0}%", frac * 100.0);
    }
    let short = f.shortages();
    if short.is_empty() {
        let _ = writeln!(s, "Shortages: none");
    } else {
        let _ = writeln!(s, "SHORTAGES:");
        for sh in short.iter().take(4) {
            let _ = writeln!(s, "  {}: need {}, have {} ({} orders waiting)", sh.name, fmt_kg(sh.needed), fmt_kg(sh.available), sh.orders);
        }
    }
    if f.fab_on == 0 || f.asm_on == 0 {
        let _ = writeln!(s, "NO POWER for {}: build orders wait", if f.fab_on == 0 { "fabrication" } else { "assembly" });
    }
    for (at, text) in f.recent.iter().rev().take(4) {
        let _ = writeln!(s, "  {} {text}", fmt_clock(*at));
    }
    if let Some(p) = &ff.problem {
        let _ = writeln!(s, "! {p}");
    }
    if !ff.selected.is_empty() {
        let _ = writeln!(s, "Selected: {}", ff.selected.len());
    }
    let _ = write!(s, "[T] light tank  [H] harvester  drag: select  right click: move / harvest / attack  WASD, wheel: camera");
    s
}
