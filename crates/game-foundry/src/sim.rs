//! The `foundry_front` behaviour: the RTS itself. It sits on one Command object and runs the
//! whole match in a fixed order each step, so the game is one deterministic function of the
//! seed and the inputs:
//!
//! 1. the player's input (selection box, right-click orders, build keys);
//! 2. the AI (the enemy, and the player's side too when `autoplay` is on);
//! 3. each side's factory: power sets its running machines, then `Economy::step` runs to this
//!    step's end in integer milliseconds from the tick count, and finished units roll out;
//! 4. units: harvesting, moving, firing; shells in flight; deaths and the end of the match;
//! 5. every few steps, the HUD text.
//!
//! Units and buildings are scene objects carrying an `ff_unit` component; the behaviour keeps
//! their game state (hit points, orders, cargo) and writes their transforms.
use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};
use solidcraft_game_core::{Component, GameError, MaterialRef, ObjectId, Transform, World};

use crate::ai;
use crate::config::{HUD_KIND, Kind, Rules, Side, UNIT_KIND, UnitSpec};
use crate::economy::{Factory, build_factory_catalog};
use crate::hud;
use crate::view::View;

/// Prefab of the ring drawn under a selected unit.
pub const RING_PREFAB: &str = "Selection ring";
/// Prefab of a tank round.
pub const SHELL_PREFAB: &str = "Shell";
/// Name of the child object that shows a unit's side.
pub const PENNANT: &str = "Pennant";
/// The message sent once when a side's factory falls.
pub const GAME_OVER: &str = "game_over";
/// A pointer drag shorter than this (view fractions) is a click.
const CLICK: f64 = 0.01;

/// What a unit is doing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Order {
    Idle,
    Move([f64; 2]),
    Harvest { node: ObjectId, leg: Leg },
    Attack(ObjectId),
}

/// Where a harvester is in its loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leg {
    ToNode,
    Loading,
    ToRefinery(ObjectId),
}

/// One unit, building or resource node.
#[derive(Debug, Clone)]
pub struct Entity {
    pub obj: ObjectId,
    pub spec: UnitSpec,
    pub pos: [f64; 2],
    pub yaw: f64,
    pub hp: f64,
    pub order: Order,
    pub cargo_kg: f64,
    pub cooldown: f64,
    pub ring: Option<ObjectId>,
    /// Ore left (resource nodes).
    pub ore_kg: f64,
}

impl Entity {
    pub fn side(&self) -> Side {
        self.spec.side
    }
    pub fn kind(&self) -> Kind {
        self.spec.kind
    }
}

/// A round in flight; it hits when it lands.
#[derive(Debug, Clone)]
pub struct Shell {
    pub obj: ObjectId,
    pub side: Side,
    pub target: ObjectId,
    pub from: [f64; 2],
    pub to: [f64; 2],
    pub t: f64,
    pub flight: f64,
    pub damage: f64,
}

/// Counters for the report.
#[derive(Debug, Clone, Default)]
pub struct Stats {
    pub shots: BTreeMap<Side, u64>,
    pub kills: BTreeMap<Side, u64>,
    pub losses: BTreeMap<Side, Vec<String>>,
    pub trips: BTreeMap<Side, u64>,
}

/// The whole match.
pub struct FoundryFront {
    pub rules: Rules,
    started: bool,
    pub entities: BTreeMap<ObjectId, Entity>,
    pub factories: BTreeMap<Side, Factory>,
    pub shells: Vec<Shell>,
    pub selected: BTreeSet<ObjectId>,
    /// Where a left drag started (view fractions).
    pub drag: Option<[f64; 2]>,
    prev_select: bool,
    prev_order: bool,
    ai_clock: f64,
    pub ai: BTreeMap<Side, ai::Brain>,
    /// The side that won.
    pub winner: Option<Side>,
    pub stats: Stats,
    /// Microseconds per fixed step.
    step_us: u64,
    pub hud: String,
    /// Unit prefabs: kind -> (prefab name, spec).
    pub unit_prefabs: BTreeMap<Kind, (String, UnitSpec)>,
    /// The last thing that went wrong (shown on the HUD; the game goes on).
    pub problem: Option<String>,
}

fn dist(a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    (dx * dx + dy * dy).sqrt()
}

/// Yaw about +Z of a rotation (exact for pure yaw rotations).
fn yaw_of(t: &Transform) -> f64 {
    let q = t.rotation;
    let siny = 2.0 * (q[3] * q[2] + q[0] * q[1]);
    let cosy = 1.0 - 2.0 * (q[1] * q[1] + q[2] * q[2]);
    cad_geom::det::atan2(siny, cosy)
}

fn unit_spec(o: &solidcraft_game_core::GameObject) -> Option<UnitSpec> {
    o.components.iter().find_map(|c| match c {
        Component::Custom { kind, data } if kind == UNIT_KIND => UnitSpec::from_data(data),
        _ => None,
    })
}

impl FoundryFront {
    pub fn new(properties: &Map<String, Value>) -> FoundryFront {
        FoundryFront {
            rules: Rules::from_properties(properties),
            started: false,
            entities: BTreeMap::new(),
            factories: BTreeMap::new(),
            shells: Vec::new(),
            selected: BTreeSet::new(),
            drag: None,
            prev_select: false,
            prev_order: false,
            ai_clock: 0.0,
            ai: BTreeMap::new(),
            winner: None,
            stats: Stats::default(),
            step_us: 16_667,
            hud: String::new(),
            unit_prefabs: BTreeMap::new(),
            problem: None,
        }
    }

    fn start(&mut self, world: &mut World) -> Result<(), GameError> {
        self.started = true;
        let dt = world.scene.settings.fixed_dt;
        self.step_us = if dt.is_finite() && dt > 0.0 { (dt * 1e6).round().clamp(1.0, 1e7) as u64 } else { 16_667 };
        for p in &world.game.prefabs {
            let Some(root) = p.objects.first() else { continue };
            let Some(spec) = unit_spec(root) else { continue };
            if spec.kind.is_unit() && !self.unit_prefabs.contains_key(&spec.kind) {
                self.unit_prefabs.insert(spec.kind, (p.name.clone(), spec));
            }
        }
        let objects: Vec<(ObjectId, UnitSpec, Transform)> = world
            .scene
            .objects
            .iter()
            .filter(|o| o.active)
            .filter_map(|o| unit_spec(o).map(|s| (o.id, s, world.world_transform(o.id).unwrap_or(o.transform))))
            .collect();
        for (id, spec, t) in objects {
            self.add_entity(id, spec, &t);
        }
        // Harvesters on the map at the start go to work at their nearest node.
        let harvesters: Vec<(ObjectId, [f64; 2])> = self.entities.values().filter(|e| e.kind() == Kind::Harvester).map(|e| (e.obj, e.pos)).collect();
        for (id, pos) in harvesters {
            if let Some(node) = self.nearest_node(pos) {
                self.set_order(id, Order::Harvest { node, leg: Leg::ToNode });
            }
        }
        let units: Vec<(Kind, String, UnitSpec)> = self.unit_prefabs.iter().map(|(k, (p, s))| (*k, p.clone(), s.clone())).collect();
        let (catalog, buildable) = build_factory_catalog(&self.rules, &units).map_err(GameError::Invalid)?;
        for side in [Side::Player, Side::Enemy] {
            if self.entities.values().any(|e| e.side() == side && e.kind() == Kind::Factory) {
                let f = Factory::new(side, catalog.clone(), buildable.clone(), &self.rules).map_err(GameError::Invalid)?;
                self.factories.insert(side, f);
                self.ai.insert(side, ai::Brain::default());
            }
        }
        Ok(())
    }

    fn add_entity(&mut self, id: ObjectId, spec: UnitSpec, t: &Transform) {
        let e = Entity {
            obj: id,
            pos: [t.translation[0], t.translation[1]],
            yaw: yaw_of(t),
            hp: spec.hp,
            order: Order::Idle,
            cargo_kg: 0.0,
            cooldown: 0.0,
            ring: None,
            ore_kg: spec.ore_kg,
            spec,
        };
        self.entities.insert(id, e);
    }

    /// Integer milliseconds at the end of step `frame` (0-based), from the tick count.
    fn ms_after(&self, frame: u64) -> u64 {
        let us = u128::from(frame.saturating_add(1)) * u128::from(self.step_us);
        u64::try_from(us / 1000).unwrap_or(u64::MAX)
    }

    /// One fixed step.
    pub fn step(&mut self, world: &mut World, me: ObjectId, dt: f64) -> Result<(), GameError> {
        if !self.started {
            self.start(world)?;
        }
        if self.winner.is_none() {
            self.player_input(world);
            self.ai_clock += dt;
            if self.ai_clock >= self.rules.ai_period {
                self.ai_clock = 0.0;
                let mut sides = vec![Side::Enemy];
                if self.rules.autoplay {
                    sides.insert(0, Side::Player);
                }
                for side in sides {
                    ai::think(self, world, side);
                }
            }
        }
        let until = self.ms_after(world.frame);
        self.run_factories(world, until);
        self.update_units(world, dt);
        self.update_shells(world, dt);
        self.separate();
        self.bury_dead(world);
        self.write_transforms(world);
        if world.frame.is_multiple_of(self.rules.hud_every) || self.hud.is_empty() {
            self.hud = hud::compose(self, world, until);
            let box_ = self.drag.filter(|_| self.prev_select).map(|a| {
                let b = world.input.pointer;
                json!([a[0].min(b[0]), a[1].min(b[1]), a[0].max(b[0]), a[1].max(b[1])])
            });
            let data = json!({ "text": self.hud, "box": box_ });
            set_custom(world, me, HUD_KIND, data);
        } else if self.prev_select {
            // Keep the selection box in step with the pointer between text refreshes.
            let b = world.input.pointer;
            if let Some(a) = self.drag {
                let data = json!({ "text": self.hud, "box": [a[0].min(b[0]), a[1].min(b[1]), a[0].max(b[0]), a[1].max(b[1])] });
                set_custom(world, me, HUD_KIND, data);
            }
        }
        Ok(())
    }

    // --- the player's input ------------------------------------------------------------------

    fn player_input(&mut self, world: &mut World) {
        let map = world.game.input.clone();
        let held = |name: &str| world.input.action(&map, name) > 0.5;
        let select = held("select");
        let order = held("order");
        let additive = held("add_select");
        let pointer = world.input.pointer;
        if !self.rules.autoplay {
            if world.input.action_pressed(&map, "build_tank") {
                self.order_unit(Side::Player, Kind::Tank);
            }
            if world.input.action_pressed(&map, "build_harvester") {
                self.order_unit(Side::Player, Kind::Harvester);
            }
        }
        let view = View::of_world(world);
        if select && !self.prev_select {
            self.drag = Some(pointer);
        }
        if !select && self.prev_select {
            if let (Some(a), Some(view)) = (self.drag, view) {
                self.finish_selection(world, &view, a, pointer, additive);
            }
            self.drag = None;
        }
        if order
            && !self.prev_order
            && let Some(p) = view.and_then(|v| v.ground_at(pointer))
        {
            self.command(Side::Player, p);
        }
        self.prev_select = select;
        self.prev_order = order;
    }

    fn finish_selection(&mut self, world: &mut World, view: &View, a: [f64; 2], b: [f64; 2], additive: bool) {
        let mut picked = BTreeSet::new();
        if (a[0] - b[0]).abs() < CLICK && (a[1] - b[1]).abs() < CLICK {
            if let Some(p) = view.ground_at(b) {
                let hit = self
                    .entities
                    .values()
                    .filter(|e| e.side() == Side::Player && e.kind().is_unit())
                    .map(|e| (dist(e.pos, p) - e.spec.radius, e.obj))
                    .filter(|(d, _)| *d <= 2.0)
                    .min_by(|x, y| x.0.total_cmp(&y.0));
                if let Some((_, id)) = hit {
                    picked.insert(id);
                }
            }
        } else {
            let (x0, y0, x1, y1) = (a[0].min(b[0]), a[1].min(b[1]), a[0].max(b[0]), a[1].max(b[1]));
            for e in self.entities.values().filter(|e| e.side() == Side::Player && e.kind().is_unit()) {
                let s = view.screen_of([e.pos[0], e.pos[1], 1.0]);
                if s[0] >= x0 && s[0] <= x1 && s[1] >= y0 && s[1] <= y1 {
                    picked.insert(e.obj);
                }
            }
        }
        let next: BTreeSet<ObjectId> = if additive { self.selected.union(&picked).copied().collect() } else { picked };
        self.set_selection(world, next);
    }

    /// Replaces the selection, moving the rings.
    pub fn set_selection(&mut self, world: &mut World, next: BTreeSet<ObjectId>) {
        for id in self.selected.difference(&next).copied().collect::<Vec<_>>() {
            if let Some(e) = self.entities.get_mut(&id)
                && let Some(r) = e.ring.take()
            {
                world.despawn(r);
            }
        }
        for id in next.difference(&self.selected).copied().collect::<Vec<_>>() {
            let Some(e) = self.entities.get_mut(&id) else { continue };
            let s = (e.spec.radius / 5.0).clamp(0.2, 10.0);
            let t = Transform { translation: [0.0, 0.0, 0.05], scale: [s, s, 1.0], ..Transform::IDENTITY };
            if let Ok(r) = world.spawn(RING_PREFAB, t, Some(id)) {
                e.ring = Some(r);
            }
        }
        self.selected = next;
    }

    /// A right click at ground point `p` for `side`'s selected units: attack a foe there,
    /// harvest a resource node there, or move there.
    pub fn command(&mut self, side: Side, p: [f64; 2]) {
        let hit = |e: &Entity| dist(e.pos, p) <= e.spec.radius + 2.0;
        let foe = side.foe();
        let target = self.entities.values().filter(|e| Some(e.side()) == foe && hit(e)).map(|e| e.obj).next();
        let node = self.entities.values().filter(|e| e.kind() == Kind::Node && e.ore_kg > 0.0 && hit(e)).map(|e| e.obj).next();
        let ids: Vec<ObjectId> = self.selected.iter().copied().collect();
        let n = ids.len().max(1) as f64;
        for (i, id) in ids.into_iter().enumerate() {
            let Some(e) = self.entities.get_mut(&id) else { continue };
            if e.side() != side {
                continue;
            }
            e.order = match (e.kind(), target, node) {
                (Kind::Tank, Some(t), _) => Order::Attack(t),
                (Kind::Harvester, _, Some(n)) => Order::Harvest { node: n, leg: Leg::ToNode },
                _ => {
                    // Spread a group over a small disc so they do not pile onto one point.
                    let a = std::f64::consts::TAU * i as f64 / n;
                    let r = if n > 1.0 { 3.0 + n.sqrt() * 2.0 } else { 0.0 };
                    Order::Move([p[0] + r * cad_geom::det::cos(a), p[1] + r * cad_geom::det::sin(a)])
                }
            };
        }
    }

    /// Orders a unit from a side's factory; a refusal shows on the HUD.
    pub fn order_unit(&mut self, side: Side, kind: Kind) {
        if let Some(f) = self.factories.get_mut(&side)
            && let Err(e) = f.order(kind)
        {
            self.problem = Some(e);
        }
    }

    // --- factories ------------------------------------------------------------------------------

    fn run_factories(&mut self, world: &mut World, until: u64) {
        let sides: Vec<Side> = self.factories.keys().copied().collect();
        for side in sides {
            let supply: f64 = self.entities.values().filter(|e| e.side() == side && e.kind() == Kind::PowerPlant).map(|e| e.spec.power_mw).sum();
            let Some(f) = self.factories.get_mut(&side) else { continue };
            f.apply_power(supply);
            let done = match f.run_until(until) {
                Ok(d) => d,
                Err(e) => {
                    self.problem = Some(format!("{} factory: {e}", side.name()));
                    Vec::new()
                }
            };
            for kind in done {
                self.roll_out(world, side, kind);
            }
        }
    }

    /// A finished unit leaves its factory's door and drives to the rally point.
    fn roll_out(&mut self, world: &mut World, side: Side, kind: Kind) {
        let Some((prefab, spec)) = self.unit_prefabs.get(&kind).cloned() else { return };
        let Some(factory) = self.entities.values().find(|e| e.side() == side && e.kind() == Kind::Factory) else { return };
        let (c, s) = (cad_geom::det::cos(factory.yaw), cad_geom::det::sin(factory.yaw));
        let reach = factory.spec.radius + spec.radius + 2.0;
        let door = [factory.pos[0] + c * reach, factory.pos[1] + s * reach];
        let rally = [door[0] + c * 18.0, door[1] + s * 18.0];
        let yaw = factory.yaw;
        let t = Transform { translation: [door[0], door[1], 0.0], ..Transform::from_axis_angle([0.0, 0.0, 1.0], yaw) };
        let id = match world.spawn(&prefab, t, None) {
            Ok(id) => id,
            Err(e) => {
                self.problem = Some(format!("rolling out a {}: {e}", kind.label()));
                return;
            }
        };
        paint_pennant(world, id, side);
        let spec = UnitSpec { side, ..spec };
        self.add_entity(id, spec, &t);
        let order = if kind == Kind::Harvester {
            match self.nearest_node([door[0], door[1]]) {
                Some(n) => Order::Harvest { node: n, leg: Leg::ToNode },
                None => Order::Move(rally),
            }
        } else {
            Order::Move(rally)
        };
        if let Some(e) = self.entities.get_mut(&id) {
            e.order = order;
        }
    }

    pub fn nearest_node(&self, p: [f64; 2]) -> Option<ObjectId> {
        self.entities
            .values()
            .filter(|e| e.kind() == Kind::Node && e.ore_kg > 0.0)
            .map(|e| (dist(e.pos, p), e.obj))
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
            .map(|(_, id)| id)
    }

    fn nearest_refinery(&self, side: Side, p: [f64; 2]) -> Option<ObjectId> {
        self.entities
            .values()
            .filter(|e| e.side() == side && e.kind() == Kind::Refinery)
            .map(|e| (dist(e.pos, p), e.obj))
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
            .map(|(_, id)| id)
    }

    // --- units ----------------------------------------------------------------------------------

    fn update_units(&mut self, world: &mut World, dt: f64) {
        let ids: Vec<ObjectId> = self.entities.keys().copied().collect();
        for id in ids {
            let Some(e) = self.entities.get(&id).cloned() else { continue };
            if !e.kind().is_unit() || e.hp <= 0.0 {
                continue;
            }
            match e.kind() {
                Kind::Harvester => self.harvester(id, dt),
                Kind::Tank => self.tank(world, id, dt),
                _ => {}
            }
        }
    }

    /// Moves toward `to`; true once within `near`.
    fn drive(&mut self, id: ObjectId, to: [f64; 2], near: f64, dt: f64) -> bool {
        let Some(e) = self.entities.get_mut(&id) else { return true };
        let d = dist(e.pos, to);
        if d <= near.max(0.5) {
            return true;
        }
        let step = (e.spec.speed * dt).min(d - near.max(0.5) + 0.01);
        let (ux, uy) = ((to[0] - e.pos[0]) / d, (to[1] - e.pos[1]) / d);
        e.pos = [e.pos[0] + ux * step, e.pos[1] + uy * step];
        e.yaw = cad_geom::det::atan2(uy, ux);
        false
    }

    fn harvester(&mut self, id: ObjectId, dt: f64) {
        let Some(e) = self.entities.get(&id) else { return };
        let (side, radius) = (e.side(), e.spec.radius);
        match e.order {
            Order::Idle | Order::Attack(_) => {}
            Order::Move(to) => {
                if self.drive(id, to, 1.0, dt)
                    && let Some(e) = self.entities.get_mut(&id)
                {
                    e.order = Order::Idle;
                }
            }
            Order::Harvest { node, leg } => {
                let Some(n) = self.entities.get(&node).map(|n| (n.pos, n.spec.radius, n.ore_kg)) else {
                    self.set_order(id, Order::Idle);
                    return;
                };
                match leg {
                    Leg::ToNode => {
                        if n.2 <= 0.0 {
                            let next = self.nearest_node(n.0).map_or(Order::Idle, |m| Order::Harvest { node: m, leg: Leg::ToNode });
                            self.set_order(id, next);
                        } else if self.drive(id, n.0, n.1 + radius + 1.0, dt) {
                            self.set_order(id, Order::Harvest { node, leg: Leg::Loading });
                        }
                    }
                    Leg::Loading => {
                        let Some(e) = self.entities.get(&id) else { return };
                        let take = (e.spec.load_kg_per_s * dt).min(e.spec.capacity_kg - e.cargo_kg).min(n.2).max(0.0);
                        let full = e.cargo_kg + take >= e.spec.capacity_kg - 1e-6;
                        if let Some(e) = self.entities.get_mut(&id) {
                            e.cargo_kg += take;
                        }
                        if let Some(nd) = self.entities.get_mut(&node) {
                            nd.ore_kg = (nd.ore_kg - take).max(0.0);
                        }
                        if full || n.2 - take <= 0.0 {
                            let pos = self.entities.get(&id).map_or(n.0, |e| e.pos);
                            match self.nearest_refinery(side, pos) {
                                Some(r) => self.set_order(id, Order::Harvest { node, leg: Leg::ToRefinery(r) }),
                                None => self.set_order(id, Order::Idle),
                            }
                        }
                    }
                    Leg::ToRefinery(r) => {
                        let Some(rp) = self.entities.get(&r).map(|r| (r.pos, r.spec.radius)) else {
                            let pos = self.entities.get(&id).map_or(n.0, |e| e.pos);
                            let next = self.nearest_refinery(side, pos).map_or(Order::Idle, |r| Order::Harvest { node, leg: Leg::ToRefinery(r) });
                            self.set_order(id, next);
                            return;
                        };
                        if self.drive(id, rp.0, rp.1 + radius + 2.0, dt) {
                            let cargo = self.entities.get(&id).map_or(0.0, |e| e.cargo_kg);
                            if let Some(f) = self.factories.get_mut(&side)
                                && let Err(e) = f.refine(cargo)
                            {
                                self.problem = Some(e);
                            }
                            *self.stats.trips.entry(side).or_default() += 1;
                            if let Some(e) = self.entities.get_mut(&id) {
                                e.cargo_kg = 0.0;
                            }
                            let next = if n.2 > 0.0 { Some(node) } else { self.nearest_node(rp.0) };
                            self.set_order(id, next.map_or(Order::Idle, |m| Order::Harvest { node: m, leg: Leg::ToNode }));
                        }
                    }
                }
            }
        }
    }

    fn set_order(&mut self, id: ObjectId, order: Order) {
        if let Some(e) = self.entities.get_mut(&id) {
            e.order = order;
        }
    }

    fn tank(&mut self, world: &mut World, id: ObjectId, dt: f64) {
        let Some(e) = self.entities.get(&id).cloned() else { return };
        let range = e.spec.range;
        // Movement.
        match e.order {
            Order::Idle | Order::Harvest { .. } => {}
            Order::Move(to) => {
                if self.drive(id, to, 1.0, dt) {
                    self.set_order(id, Order::Idle);
                }
            }
            Order::Attack(t) => match self.entities.get(&t).map(|t| (t.pos, t.spec.radius)) {
                None => self.set_order(id, Order::Idle),
                Some((tp, tr)) => {
                    self.drive(id, tp, (range + tr - 2.0).max(1.0), dt);
                }
            },
        }
        // Firing: the ordered target when in range, else the nearest foe in range (units first).
        let Some(e) = self.entities.get_mut(&id) else { return };
        e.cooldown = (e.cooldown - dt).max(0.0);
        if e.cooldown > 0.0 || e.spec.damage <= 0.0 {
            return;
        }
        let (pos, side) = (e.pos, e.side());
        let in_range = |t: &Entity| dist(pos, t.pos) <= range + t.spec.radius;
        let ordered = match e.order {
            Order::Attack(t) => self.entities.get(&t).filter(|t| in_range(t)).map(|t| t.obj),
            _ => None,
        };
        let foe = side.foe();
        let target = ordered.or_else(|| {
            self.entities
                .values()
                .filter(|t| Some(t.side()) == foe && t.hp > 0.0 && in_range(t))
                .map(|t| (u8::from(!t.kind().is_unit()), dist(pos, t.pos), t.obj))
                .min_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)))
                .map(|(_, _, id)| id)
        });
        let Some(target) = target else { return };
        let Some(to) = self.entities.get(&target).map(|t| t.pos) else { return };
        let (reload, damage) = (self.entities.get(&id).map_or(1.0, |e| e.spec.reload), self.entities.get(&id).map_or(0.0, |e| e.spec.damage));
        if let Some(e) = self.entities.get_mut(&id) {
            e.cooldown = reload;
            e.yaw = cad_geom::det::atan2(to[1] - pos[1], to[0] - pos[0]);
        }
        let flight = (dist(pos, to) / 100.0 * self.rules.shell_s_per_100m).max(0.05);
        let t = Transform::from_translation([pos[0], pos[1], 2.0]);
        let obj = world.spawn(SHELL_PREFAB, t, None).unwrap_or(ObjectId(0));
        self.shells.push(Shell { obj, side, target, from: pos, to, t: 0.0, flight, damage });
        *self.stats.shots.entry(side).or_default() += 1;
    }

    fn update_shells(&mut self, world: &mut World, dt: f64) {
        let mut keep = Vec::with_capacity(self.shells.len());
        for mut s in std::mem::take(&mut self.shells) {
            s.t += dt;
            if s.t >= s.flight {
                if s.obj != ObjectId(0) {
                    world.despawn(s.obj);
                }
                if let Some(t) = self.entities.get_mut(&s.target) {
                    t.hp -= s.damage;
                    if t.hp <= 0.0 {
                        *self.stats.kills.entry(s.side).or_default() += 1;
                    }
                }
                continue;
            }
            if s.obj != ObjectId(0)
                && let Some(o) = world.scene.get_mut(s.obj)
            {
                let f = s.t / s.flight;
                // A low arc: up to 4 m over a long shot.
                let arc = 4.0 * f * (1.0 - f) * (dist(s.from, s.to) / 60.0).min(1.0) * 4.0;
                o.transform.translation = [s.from[0] + (s.to[0] - s.from[0]) * f, s.from[1] + (s.to[1] - s.from[1]) * f, 2.0 + arc];
            }
            keep.push(s);
        }
        self.shells = keep;
    }

    /// Units do not overlap each other or buildings.
    fn separate(&mut self) {
        let items: Vec<(ObjectId, [f64; 2], f64, bool)> = self
            .entities
            .values()
            .filter(|e| e.kind() != Kind::Node || e.ore_kg >= 0.0)
            .map(|e| (e.obj, e.pos, e.spec.radius, e.kind().is_unit()))
            .collect();
        let mut push: BTreeMap<ObjectId, [f64; 2]> = BTreeMap::new();
        for (i, a) in items.iter().enumerate() {
            for b in items.iter().skip(i + 1) {
                if !a.3 && !b.3 {
                    continue;
                }
                let d = dist(a.1, b.1);
                let overlap = a.2 + b.2 - d;
                if overlap <= 0.0 {
                    continue;
                }
                // Coincident centres part along a fixed direction chosen by id (deterministic).
                let (ux, uy) = if d > 1e-6 {
                    ((b.1[0] - a.1[0]) / d, (b.1[1] - a.1[1]) / d)
                } else if a.0 < b.0 {
                    (1.0, 0.0)
                } else {
                    (-1.0, 0.0)
                };
                let (wa, wb) = match (a.3, b.3) {
                    (true, true) => (0.5, 0.5),
                    (true, false) => (1.0, 0.0),
                    _ => (0.0, 1.0),
                };
                let k = overlap.min(2.0) * 0.5;
                let pa = push.entry(a.0).or_insert([0.0, 0.0]);
                pa[0] -= ux * k * wa;
                pa[1] -= uy * k * wa;
                let pb = push.entry(b.0).or_insert([0.0, 0.0]);
                pb[0] += ux * k * wb;
                pb[1] += uy * k * wb;
            }
        }
        for (id, p) in push {
            if let Some(e) = self.entities.get_mut(&id)
                && e.kind().is_unit()
            {
                e.pos = [e.pos[0] + p[0], e.pos[1] + p[1]];
            }
        }
    }

    fn bury_dead(&mut self, world: &mut World) {
        let dead: Vec<ObjectId> = self.entities.values().filter(|e| e.hp <= 0.0 && e.kind() != Kind::Node).map(|e| e.obj).collect();
        for id in dead {
            let Some(e) = self.entities.remove(&id) else { continue };
            world.despawn(id);
            self.selected.remove(&id);
            self.stats.losses.entry(e.side()).or_default().push(e.kind().label().to_owned());
            let text = format!("{} {} destroyed", e.side().name(), e.kind().label());
            if let Some(f) = self.factories.get_mut(&e.side()) {
                let at = f.econ.clock_ms;
                f.recent.push_back((at, text));
                while f.recent.len() > 6 {
                    f.recent.pop_front();
                }
            }
            for other in self.entities.values_mut() {
                if matches!(other.order, Order::Attack(t) if t == id) {
                    other.order = Order::Idle;
                }
            }
            if e.kind() == Kind::Factory && self.winner.is_none() {
                let winner = e.side().foe().unwrap_or(Side::Neutral);
                self.winner = Some(winner);
                world.message(GAME_OVER, None, json!({ "winner": winner.name() }));
            }
        }
    }

    fn write_transforms(&self, world: &mut World) {
        for e in self.entities.values().filter(|e| e.kind().is_unit()) {
            if let Some(o) = world.scene.get_mut(e.obj) {
                let r = Transform::from_axis_angle([0.0, 0.0, 1.0], e.yaw);
                o.transform.translation = [e.pos[0], e.pos[1], o.transform.translation[2]];
                o.transform.rotation = r.rotation;
            }
        }
    }

    /// Alive entities of a side and kind.
    pub fn count(&self, side: Side, kind: Kind) -> usize {
        self.entities.values().filter(|e| e.side() == side && e.kind() == kind).count()
    }

    /// The step length in milliseconds (for reports).
    pub fn step_ms(&self) -> f64 {
        self.step_us as f64 / 1000.0
    }
}

/// Sets (or adds) a custom component on an object.
pub fn set_custom(world: &mut World, id: ObjectId, kind: &str, data: Value) {
    let Some(o) = world.scene.get_mut(id) else { return };
    for c in &mut o.components {
        if let Component::Custom { kind: k, data: d } = c
            && k == kind
        {
            *d = data;
            return;
        }
    }
    o.components.push(Component::Custom { kind: kind.to_owned(), data });
}

/// Colours the pennant under a freshly spawned unit in its side's colour.
pub fn paint_pennant(world: &mut World, root: ObjectId, side: Side) {
    let ids: Vec<ObjectId> = world.scene.objects.iter().filter(|o| o.parent == Some(root) && o.name == PENNANT).map(|o| o.id).collect();
    for id in ids {
        let Some(o) = world.scene.get_mut(id) else { continue };
        let m = Component::Material(MaterialRef { id: side.colour().to_owned(), face_overrides: Vec::new() });
        if let Some(c) = o.components.iter_mut().find(|c| matches!(c, Component::Material(_))) {
            *c = m;
        } else {
            o.components.push(m);
        }
    }
}
