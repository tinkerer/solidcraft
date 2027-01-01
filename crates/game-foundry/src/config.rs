//! Game data read from `game.json`: each unit's and building's `ff_unit` component, and the
//! rules on the Command object's `foundry_front` behaviour. Everything here is hostile input:
//! a missing or odd value falls back to a default and every number is clamped to a sane range.
use std::collections::BTreeMap;

use serde_json::{Map, Value};
use solidcraft_game_erp::assembly::AssemblyNode;

/// The custom component kind that marks a Foundry Front unit, building or resource node.
pub const UNIT_KIND: &str = "ff_unit";
/// The custom component kind the Command object writes its heads-up display into.
pub const HUD_KIND: &str = "hud";

/// Who owns something.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Side {
    Player,
    Enemy,
    Neutral,
}

impl Side {
    pub fn parse(s: &str) -> Side {
        match s {
            "player" => Side::Player,
            "enemy" => Side::Enemy,
            _ => Side::Neutral,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Side::Player => "player",
            Side::Enemy => "enemy",
            Side::Neutral => "neutral",
        }
    }

    /// The other army (neutral has none).
    pub fn foe(self) -> Option<Side> {
        match self {
            Side::Player => Some(Side::Enemy),
            Side::Enemy => Some(Side::Player),
            Side::Neutral => None,
        }
    }

    /// The pennant colour.
    pub fn colour(self) -> &'static str {
        match self {
            Side::Player => "#2f7bf5",
            Side::Enemy => "#e0453a",
            Side::Neutral => "#c8c8c8",
        }
    }
}

/// What something is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Harvester,
    Tank,
    Factory,
    Refinery,
    PowerPlant,
    Node,
}

impl Kind {
    pub fn parse(s: &str) -> Option<Kind> {
        Some(match s {
            "harvester" => Kind::Harvester,
            "tank" => Kind::Tank,
            "factory" => Kind::Factory,
            "refinery" => Kind::Refinery,
            "power_plant" => Kind::PowerPlant,
            "node" => Kind::Node,
            _ => return None,
        })
    }

    pub fn is_unit(self) -> bool {
        matches!(self, Kind::Harvester | Kind::Tank)
    }

    pub fn is_building(self) -> bool {
        matches!(self, Kind::Factory | Kind::Refinery | Kind::PowerPlant)
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Harvester => "harvester",
            Kind::Tank => "light tank",
            Kind::Factory => "factory",
            Kind::Refinery => "refinery",
            Kind::PowerPlant => "power plant",
            Kind::Node => "resource node",
        }
    }
}

/// One `ff_unit` component, checked.
#[derive(Debug, Clone, PartialEq)]
pub struct UnitSpec {
    pub side: Side,
    pub kind: Kind,
    pub hp: f64,
    /// Footprint radius in metres (selection, arrival, hits).
    pub radius: f64,
    /// Metres per second (0 for buildings).
    pub speed: f64,
    /// Weapon range in metres (0: unarmed).
    pub range: f64,
    pub damage: f64,
    /// Seconds between shots.
    pub reload: f64,
    /// Ore a harvester carries, in kilograms.
    pub capacity_kg: f64,
    /// How fast a harvester fills its hopper, in kilograms per second.
    pub load_kg_per_s: f64,
    /// Ore left in a resource node, in kilograms.
    pub ore_kg: f64,
    /// Megawatts a power plant supplies.
    pub power_mw: f64,
    /// The unit's assembly tree, from its CAD design (units only).
    pub erp: Option<AssemblyNode>,
}

fn num(data: &Map<String, Value>, key: &str, default: f64, lo: f64, hi: f64) -> f64 {
    let v = data.get(key).and_then(Value::as_f64).unwrap_or(default);
    if v.is_finite() { v.clamp(lo, hi) } else { default }
}

impl UnitSpec {
    /// Reads an `ff_unit` component's data; `None` when it names no known kind.
    pub fn from_data(data: &Value) -> Option<UnitSpec> {
        let d = data.as_object()?;
        let kind = Kind::parse(d.get("kind").and_then(Value::as_str).unwrap_or(""))?;
        let side = Side::parse(d.get("side").and_then(Value::as_str).unwrap_or(""));
        let (hp, radius, speed) = match kind {
            Kind::Harvester => (400.0, 5.0, 9.0),
            Kind::Tank => (260.0, 4.5, 11.0),
            Kind::Factory => (2400.0, 15.0, 0.0),
            Kind::Refinery => (1400.0, 12.0, 0.0),
            Kind::PowerPlant => (900.0, 12.0, 0.0),
            Kind::Node => (1.0, 4.0, 0.0),
        };
        // An assembly tree that does not parse is left out (the unit then cannot be built).
        let erp = d.get("erp").and_then(|v| serde_json::from_value::<AssemblyNode>(v.clone()).ok());
        Some(UnitSpec {
            side,
            kind,
            hp: num(d, "hp", hp, 1.0, 1e6),
            radius: num(d, "radius", radius, 0.5, 100.0),
            speed: if kind.is_unit() { num(d, "speed", speed, 0.0, 100.0) } else { 0.0 },
            range: num(d, "range", if kind == Kind::Tank { 38.0 } else { 0.0 }, 0.0, 500.0),
            damage: num(d, "damage", if kind == Kind::Tank { 30.0 } else { 0.0 }, 0.0, 1e6),
            reload: num(d, "reload", 1.6, 0.05, 60.0),
            capacity_kg: num(d, "capacity_kg", 6000.0, 1.0, 1e6),
            load_kg_per_s: num(d, "load_kg_per_s", 1500.0, 1.0, 1e6),
            ore_kg: num(d, "ore_kg", 250_000.0, 0.0, 1e9),
            power_mw: num(d, "power_mw", 14.0, 0.0, 1e4),
            erp,
        })
    }
}

/// The Command object's rules (its `foundry_front` behaviour's properties).
#[derive(Debug, Clone, PartialEq)]
pub struct Rules {
    /// Raw material each side starts with, in kilograms, by ERP item id (`mat-steel`).
    pub start_stock_kg: BTreeMap<String, i64>,
    /// What a kilogram of ore refines into, in thousandths per raw item.
    pub assay_permille: BTreeMap<String, i64>,
    pub credits: i64,
    /// Credits per kilogram of each raw item, for standard costs.
    pub material_cost_per_kg: BTreeMap<String, i64>,
    pub fab_machines: u32,
    pub asm_machines: u32,
    /// Megawatts one running machine draws.
    pub fab_mw: f64,
    pub asm_mw: f64,
    pub fab_ms_per_kg: u64,
    pub fab_setup_ms: u64,
    pub asm_ms_per_component: u64,
    pub asm_setup_ms: u64,
    pub scrap_permille: u32,
    /// The player's side is played by the AI too (demos and the headless report).
    pub autoplay: bool,
    /// Idle enemy tanks it takes to launch an attack.
    pub attack_wave: usize,
    /// Harvesters the AI keeps.
    pub ai_harvesters: usize,
    /// Seconds between AI decisions.
    pub ai_period: f64,
    /// Steps between HUD refreshes.
    pub hud_every: u64,
    /// Seconds a shell takes per 100 m.
    pub shell_s_per_100m: f64,
}

impl Default for Rules {
    fn default() -> Rules {
        let kg = |pairs: &[(&str, i64)]| pairs.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect::<BTreeMap<_, _>>();
        Rules {
            start_stock_kg: kg(&[("mat-aluminum", 3000), ("mat-glass", 300), ("mat-rubber", 1200), ("mat-steel", 12000)]),
            assay_permille: kg(&[("mat-aluminum", 180), ("mat-glass", 20), ("mat-rubber", 80), ("mat-steel", 720)]),
            credits: 100_000,
            material_cost_per_kg: kg(&[("mat-aluminum", 3), ("mat-glass", 2), ("mat-rubber", 2), ("mat-steel", 1)]),
            fab_machines: 3,
            asm_machines: 2,
            fab_mw: 4.0,
            asm_mw: 3.0,
            fab_ms_per_kg: 1,
            fab_setup_ms: 500,
            asm_ms_per_component: 600,
            asm_setup_ms: 1000,
            scrap_permille: 100,
            autoplay: false,
            attack_wave: 4,
            ai_harvesters: 2,
            ai_period: 2.0,
            hud_every: 6,
            shell_s_per_100m: 0.6,
        }
    }
}

fn kg_map(v: Option<&Value>, default: &BTreeMap<String, i64>, hi: i64) -> BTreeMap<String, i64> {
    let Some(m) = v.and_then(Value::as_object) else { return default.clone() };
    m.iter()
        .take(64)
        .filter_map(|(k, v)| {
            let n = v.as_f64().filter(|n| n.is_finite())?;
            Some((k.clone(), (n.clamp(0.0, hi as f64)) as i64))
        })
        .collect()
}

impl Rules {
    pub fn from_properties(p: &Map<String, Value>) -> Rules {
        let d = Rules::default();
        let int = |key: &str, default: u64, hi: u64| -> u64 {
            p.get(key).and_then(Value::as_f64).filter(|v| v.is_finite()).map_or(default, |v| v.clamp(0.0, hi as f64) as u64)
        };
        Rules {
            start_stock_kg: kg_map(p.get("start_stock_kg"), &d.start_stock_kg, 1_000_000_000),
            assay_permille: kg_map(p.get("assay_permille"), &d.assay_permille, 1000),
            credits: int("credits", d.credits as u64, 1_000_000_000) as i64,
            material_cost_per_kg: kg_map(p.get("material_cost_per_kg"), &d.material_cost_per_kg, 1_000_000),
            fab_machines: int("fab_machines", u64::from(d.fab_machines), 16).max(1) as u32,
            asm_machines: int("asm_machines", u64::from(d.asm_machines), 16).max(1) as u32,
            fab_mw: num(p, "fab_mw", d.fab_mw, 0.0, 1e4),
            asm_mw: num(p, "asm_mw", d.asm_mw, 0.0, 1e4),
            fab_ms_per_kg: int("fab_ms_per_kg", d.fab_ms_per_kg, 60_000),
            fab_setup_ms: int("fab_setup_ms", d.fab_setup_ms, 3_600_000),
            asm_ms_per_component: int("asm_ms_per_component", d.asm_ms_per_component, 3_600_000),
            asm_setup_ms: int("asm_setup_ms", d.asm_setup_ms, 3_600_000),
            scrap_permille: int("scrap_permille", u64::from(d.scrap_permille), 1000) as u32,
            autoplay: p.get("autoplay").and_then(Value::as_bool).unwrap_or(d.autoplay),
            attack_wave: int("attack_wave", d.attack_wave as u64, 100).max(1) as usize,
            ai_harvesters: int("ai_harvesters", d.ai_harvesters as u64, 20) as usize,
            ai_period: num(p, "ai_period", d.ai_period, 0.1, 60.0),
            hud_every: int("hud_every", d.hud_every, 600).max(1),
            shell_s_per_100m: num(p, "shell_s_per_100m", d.shell_s_per_100m, 0.01, 10.0),
        }
    }
}
