//! The enemy commander (and the player's, with `autoplay`). A fixed plan, run every
//! `ai_period` seconds: keep the harvesters busy, keep the factory building (harvesters up to
//! `ai_harvesters`, then tanks), defend the base, and attack the nearest foe building once
//! `attack_wave` tanks stand idle. The only chance it takes (which of the two nearest resource
//! nodes a harvester goes to) comes from the world's seeded RNG, so a replay plays the same.
use solidcraft_game_core::{ObjectId, World};

use crate::config::{Kind, Side};
use crate::sim::{Entity, FoundryFront, Leg, Order};

/// What the AI remembers.
#[derive(Debug, Clone, Default)]
pub struct Brain {
    pub decisions: u64,
    pub waves: u32,
}

fn dist(a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    (dx * dx + dy * dy).sqrt()
}

/// One decision round for `side`.
pub fn think(ff: &mut FoundryFront, world: &mut World, side: Side) {
    let Some(foe) = side.foe() else { return };
    if let Some(b) = ff.ai.get_mut(&side) {
        b.decisions += 1;
    }
    // 1. Idle harvesters go back to work, at one of the two nearest nodes with ore.
    let idle_harvesters: Vec<(ObjectId, [f64; 2])> =
        ff.entities.values().filter(|e| e.side() == side && e.kind() == Kind::Harvester && e.order == Order::Idle).map(|e| (e.obj, e.pos)).collect();
    for (id, pos) in idle_harvesters {
        let mut nodes: Vec<(f64, ObjectId)> =
            ff.entities.values().filter(|e| e.kind() == Kind::Node && e.ore_kg > 0.0).map(|e| (dist(e.pos, pos), e.obj)).collect();
        nodes.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        nodes.truncate(2);
        if let Some(&(_, node)) = world.rng.pick(&nodes)
            && let Some(e) = ff.entities.get_mut(&id)
        {
            e.order = Order::Harvest { node, leg: Leg::ToNode };
        }
    }
    // 2. Production.
    let Some(f) = ff.factories.get(&side) else { return };
    let harvesters = ff.count(side, Kind::Harvester) + f.open_orders(Kind::Harvester);
    let want = if harvesters < ff.rules.ai_harvesters && f.open_orders(Kind::Harvester) == 0 {
        Some(Kind::Harvester)
    } else if f.open_orders(Kind::Tank) == 0 {
        Some(Kind::Tank)
    } else {
        None
    };
    if let Some(kind) = want {
        ff.order_unit(side, kind);
    }
    // 3. Defence: foe units near our buildings are engaged by idle tanks.
    let base: Vec<[f64; 2]> = ff.entities.values().filter(|e| e.side() == side && e.kind().is_building()).map(|e| e.pos).collect();
    let intruder =
        ff.entities.values().filter(|e| e.side() == foe && e.kind().is_unit() && base.iter().any(|b| dist(*b, e.pos) < 70.0)).map(|e| e.obj).next();
    let idle_tanks: Vec<ObjectId> =
        ff.entities.values().filter(|e| e.side() == side && e.kind() == Kind::Tank && e.order == Order::Idle).map(|e| e.obj).collect();
    if let Some(t) = intruder {
        for id in &idle_tanks {
            if let Some(e) = ff.entities.get_mut(id) {
                e.order = Order::Attack(t);
            }
        }
        return;
    }
    // 4. Attack when the wave is ready.
    if idle_tanks.len() >= ff.rules.attack_wave {
        let from = centroid(idle_tanks.iter().filter_map(|id| ff.entities.get(id)));
        let target = ff
            .entities
            .values()
            .filter(|e| e.side() == foe && e.kind().is_building())
            .map(|e| (dist(e.pos, from), e.obj))
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
            .map(|(_, id)| id);
        if let Some(t) = target {
            for id in &idle_tanks {
                if let Some(e) = ff.entities.get_mut(id) {
                    e.order = Order::Attack(t);
                }
            }
            if let Some(b) = ff.ai.get_mut(&side) {
                b.waves += 1;
            }
        }
    }
}

fn centroid<'a>(it: impl Iterator<Item = &'a Entity>) -> [f64; 2] {
    let (mut x, mut y, mut n) = (0.0, 0.0, 0.0);
    for e in it {
        x += e.pos[0];
        y += e.pos[1];
        n += 1.0;
    }
    if n > 0.0 { [x / n, y / n] } else { [0.0, 0.0] }
}
