//! Where a game's behaviour comes from.
//!
//! Every behaviour crate implements [`game_core::System`]. The player asks each
//! [`SystemProvider`] it was built with for the systems a game needs, and runs them in order
//! each fixed step. The providers are the extension point for the crates written alongside the
//! player: Logic Graphs (`game-logic`), TypeScript (`game-script`) and physics
//! (`game-physics`) each add one provider when they are linked in (see the wiki page's
//! "Where the other crates plug in").
//!
//! The player ships [`RustBehaviours`]: Rust behaviours compiled into the player and named by
//! a `behaviour` component (`{"source": "script", "language": "rust", "entry": "spin"}`). Its
//! built-ins are `spin`, `move`, `emit` and `lifetime`; a game built with its own player adds more to a
//! [`RustBehaviourRegistry`].
use std::collections::{BTreeMap, BTreeSet};

use game_core::joint::Joints;
use game_core::{AnimationSystem, BehaviourSource, Component, GameError, GameEvent, ObjectId, ScriptLanguage, System, Transform, World};
use serde_json::{Map, Value};

use crate::PlayerError;
use crate::bundle::Bundle;

/// Makes the systems that run one kind of behaviour.
pub trait SystemProvider {
    fn name(&self) -> &str;
    /// The systems this game needs from this provider (none if it uses nothing it runs).
    fn systems(&self, bundle: &Bundle) -> Result<Vec<Box<dyn System>>, PlayerError>;
    /// This provider runs behaviours of this source (the player reports the ones nobody runs).
    fn handles(&self, _source: &BehaviourSource) -> bool {
        false
    }
}

/// Behaviour components no provider runs, as `object: source` lines (a game built for a player
/// with more crates linked in, or a typo in an entry name).
pub fn unhandled_behaviours(bundle: &Bundle, providers: &[Box<dyn SystemProvider>]) -> Vec<String> {
    let mut out = BTreeSet::new();
    let objects = bundle.game.scenes.iter().flat_map(|s| s.objects.iter()).chain(bundle.game.prefabs.iter().flat_map(|p| p.objects.iter()));
    for o in objects {
        for c in &o.components {
            if let Component::Behaviour(b) = c
                && !providers.iter().any(|p| p.handles(&b.source))
            {
                out.insert(format!("{}: {}", o.name, describe(&b.source)));
            }
        }
    }
    out.into_iter().collect()
}

fn describe(source: &BehaviourSource) -> String {
    match source {
        BehaviourSource::Graph { graph } => format!("Logic Graph {graph}"),
        BehaviourSource::Script { language: ScriptLanguage::TypeScript, entry } => format!("TypeScript {entry}"),
        BehaviourSource::Script { language: ScriptLanguage::Rust, entry } => format!("Rust behaviour {entry}"),
    }
}

/// One Rust behaviour on one object.
pub trait RustBehaviour {
    /// Runs each fixed step; `me` is the object the behaviour is on.
    fn step(&mut self, world: &mut World, me: ObjectId, dt: f64) -> Result<(), GameError>;
}

/// Makes a behaviour from the component's properties (hostile: check them).
pub type RustBehaviourFactory = fn(&Map<String, Value>) -> Result<Box<dyn RustBehaviour>, GameError>;

/// Rust behaviours by entry name.
#[derive(Clone)]
pub struct RustBehaviourRegistry {
    entries: BTreeMap<String, RustBehaviourFactory>,
}

impl Default for RustBehaviourRegistry {
    fn default() -> Self {
        let mut r = RustBehaviourRegistry { entries: BTreeMap::new() };
        r.register("emit", Emit::create);
        r.register(game_foundry::system::CAMERA, Foundry::camera);
        r.register(game_foundry::system::FRONT, Foundry::front);
        r.register("lifetime", Lifetime::create);
        r.register("move", Move::create);
        r.register("spin", Spin::create);
        r
    }
}

impl RustBehaviourRegistry {
    /// No behaviours at all (not even the built-ins).
    pub fn empty() -> Self {
        RustBehaviourRegistry { entries: BTreeMap::new() }
    }

    pub fn register(&mut self, entry: &str, factory: RustBehaviourFactory) {
        self.entries.insert(entry.to_owned(), factory);
    }

    pub fn contains(&self, entry: &str) -> bool {
        self.entries.contains_key(entry)
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.entries.keys().map(String::as_str)
    }
}

impl SystemProvider for RustBehaviourRegistry {
    fn name(&self) -> &str {
        "rust-behaviours"
    }

    fn systems(&self, _bundle: &Bundle) -> Result<Vec<Box<dyn System>>, PlayerError> {
        Ok(vec![Box::new(RustBehaviours::new(self.clone()))])
    }

    fn handles(&self, source: &BehaviourSource) -> bool {
        matches!(source, BehaviourSource::Script { language: ScriptLanguage::Rust, entry } if self.contains(entry))
    }
}

/// The system that runs Rust behaviours: it attaches one to each enabled `behaviour` component
/// naming a registered entry (objects spawned later included) and drops those of despawned
/// objects. A behaviour that fails is switched off and reported in [`RustBehaviours::errors`];
/// the game goes on.
pub struct RustBehaviours {
    registry: RustBehaviourRegistry,
    /// By object and the component's index on it.
    live: BTreeMap<(ObjectId, usize), Box<dyn RustBehaviour>>,
    /// Instances switched off after an error (not attached again).
    failed: BTreeSet<(ObjectId, usize)>,
    errors: Vec<String>,
}

/// The message event a behaviour switched off after an error sends.
pub const BEHAVIOUR_ERROR: &str = "behaviour_error";

/// The most behaviour errors kept for reporting.
const MAX_ERRORS: usize = 100;

impl RustBehaviours {
    pub fn new(registry: RustBehaviourRegistry) -> Self {
        RustBehaviours { registry, live: BTreeMap::new(), failed: BTreeSet::new(), errors: Vec::new() }
    }

    /// Behaviours running now.
    pub fn live(&self) -> usize {
        self.live.len()
    }

    pub fn errors(&self) -> &[String] {
        &self.errors
    }

    /// Switches a behaviour off and says so: in the log, in [`RustBehaviours::errors`] and as a
    /// `behaviour_error` message event (hosts show it; the headless run counts it).
    fn note(&mut self, world: &mut World, key: (ObjectId, usize), message: String) {
        log::warn!("{message}");
        self.failed.insert(key);
        if self.errors.len() < MAX_ERRORS {
            self.errors.push(message.clone());
            world.emit(GameEvent::Message { name: BEHAVIOUR_ERROR.to_owned(), from: Some(key.0), data: Value::String(message) });
        }
    }

    fn sync(&mut self, world: &mut World) {
        let mut seen = BTreeSet::new();
        let mut new = Vec::new();
        for o in world.scene.objects.iter().filter(|o| o.active) {
            for (k, c) in o.components.iter().enumerate() {
                let Component::Behaviour(b) = c else { continue };
                let BehaviourSource::Script { language: ScriptLanguage::Rust, entry } = &b.source else { continue };
                if !b.enabled {
                    continue;
                }
                let key = (o.id, k);
                seen.insert(key);
                if !self.live.contains_key(&key) && !self.failed.contains(&key) {
                    new.push((key, entry.clone(), b.properties.clone(), o.name.clone()));
                }
            }
        }
        self.live.retain(|k, _| seen.contains(k));
        for (key, entry, props, name) in new {
            let Some(factory) = self.registry.entries.get(&entry) else {
                self.note(world, key, format!("{name}: no Rust behaviour named {entry:?} in this player"));
                continue;
            };
            match factory(&props) {
                Ok(b) => {
                    self.live.insert(key, b);
                }
                Err(e) => self.note(world, key, format!("{name}: {entry}: {e}")),
            }
        }
    }
}

impl System for RustBehaviours {
    fn name(&self) -> &str {
        "rust-behaviours"
    }

    fn start(&mut self, world: &mut World) -> Result<(), GameError> {
        self.sync(world);
        Ok(())
    }

    fn step(&mut self, world: &mut World, dt: f64) -> Result<(), GameError> {
        self.sync(world);
        let keys: Vec<(ObjectId, usize)> = self.live.keys().copied().collect();
        for key in keys {
            let Some(mut b) = self.live.remove(&key) else { continue };
            match b.step(world, key.0, dt) {
                Ok(()) => {
                    self.live.insert(key, b);
                }
                Err(e) => {
                    let name = world.scene.get(key.0).map_or_else(|| format!("{:?}", key.0), |o| o.name.clone());
                    self.note(world, key, format!("{name}: {e}"));
                }
            }
        }
        Ok(())
    }
}

/// Foundry Front's behaviours (`foundry_camera`, `foundry_front`), from `game-foundry`.
pub struct Foundry(game_foundry::Behaviour);

impl Foundry {
    fn make(entry: &str, props: &Map<String, Value>) -> Result<Box<dyn RustBehaviour>, GameError> {
        game_foundry::Behaviour::make(entry, props)
            .map(|b| Box::new(Foundry(b)) as Box<dyn RustBehaviour>)
            .ok_or_else(|| GameError::Invalid(format!("no Foundry Front behaviour {entry:?}")))
    }

    fn camera(props: &Map<String, Value>) -> Result<Box<dyn RustBehaviour>, GameError> {
        Foundry::make(game_foundry::system::CAMERA, props)
    }

    fn front(props: &Map<String, Value>) -> Result<Box<dyn RustBehaviour>, GameError> {
        Foundry::make(game_foundry::system::FRONT, props)
    }
}

impl RustBehaviour for Foundry {
    fn step(&mut self, world: &mut World, me: ObjectId, dt: f64) -> Result<(), GameError> {
        self.0.step(world, me, dt)
    }
}

fn number(props: &Map<String, Value>, key: &str, default: f64) -> Result<f64, GameError> {
    match props.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v.as_f64().filter(|x| x.is_finite()).ok_or_else(|| GameError::Invalid(format!("{key} is not a finite number"))),
    }
}

fn text(props: &Map<String, Value>, key: &str, default: &str) -> Result<String, GameError> {
    match props.get(key) {
        None | Some(Value::Null) => Ok(default.to_owned()),
        Some(Value::String(s)) if s.len() <= 256 => Ok(s.clone()),
        Some(_) => Err(GameError::Invalid(format!("{key} is not a short text"))),
    }
}

fn vec3(props: &Map<String, Value>, key: &str, default: [f64; 3]) -> Result<[f64; 3], GameError> {
    match props.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Array(a)) if a.len() == 3 => {
            let mut out = [0.0; 3];
            for (o, v) in out.iter_mut().zip(a) {
                *o = v
                    .as_f64()
                    .filter(|x| x.is_finite())
                    .ok_or_else(|| GameError::Invalid(format!("{key} holds a value that is not a finite number")))?;
            }
            Ok(out)
        }
        Some(_) => Err(GameError::Invalid(format!("{key} is not three numbers"))),
    }
}

/// `spin`: turns the object about its own `axis` (default +Z) at `speed` rad/s; while the
/// `boost_action` input action is held, `boost` times as fast.
pub struct Spin {
    axis: [f64; 3],
    speed: f64,
    boost_action: String,
    boost: f64,
}

impl Spin {
    pub fn create(props: &Map<String, Value>) -> Result<Box<dyn RustBehaviour>, GameError> {
        Ok(Box::new(Spin {
            axis: vec3(props, "axis", [0.0, 0.0, 1.0])?,
            speed: number(props, "speed", 1.0)?,
            boost_action: text(props, "boost_action", "")?,
            boost: number(props, "boost", 4.0)?,
        }))
    }
}

impl RustBehaviour for Spin {
    fn step(&mut self, world: &mut World, me: ObjectId, dt: f64) -> Result<(), GameError> {
        let held = if self.boost_action.is_empty() { 0.0 } else { world.input.action(&world.game.input, &self.boost_action).abs() };
        let rate = self.speed * (1.0 + (self.boost - 1.0) * held);
        let turn = Transform::from_axis_angle(self.axis, rate * dt);
        let o = world.scene.get_mut(me).ok_or(GameError::NoObject(me))?;
        o.transform = o.transform.mul(&turn);
        Ok(())
    }
}

/// `move`: moves the object in its parent's X, Y and Z by the `x_action`, `y_action` and
/// `z_action` input actions (defaults `move_x`, `move_y`, none) at `speed` m/s, kept within
/// `limit` metres of where it started (0: no limit).
pub struct Move {
    speed: f64,
    actions: [String; 3],
    limit: f64,
    home: Option<[f64; 3]>,
}

impl Move {
    pub fn create(props: &Map<String, Value>) -> Result<Box<dyn RustBehaviour>, GameError> {
        Ok(Box::new(Move {
            speed: number(props, "speed", 2.0)?,
            actions: [text(props, "x_action", "move_x")?, text(props, "y_action", "move_y")?, text(props, "z_action", "")?],
            limit: number(props, "limit", 0.0)?.max(0.0),
            home: None,
        }))
    }
}

impl RustBehaviour for Move {
    fn step(&mut self, world: &mut World, me: ObjectId, dt: f64) -> Result<(), GameError> {
        let v: Vec<f64> =
            self.actions.iter().map(|a| if a.is_empty() { 0.0 } else { world.input.action(&world.game.input, a) * self.speed * dt }).collect();
        let o = world.scene.get_mut(me).ok_or(GameError::NoObject(me))?;
        let home = *self.home.get_or_insert(o.transform.translation);
        for (k, dv) in v.iter().enumerate().take(3) {
            let mut x = o.transform.translation[k] + dv;
            if self.limit > 0.0 {
                x = x.clamp(home[k] - self.limit, home[k] + self.limit);
            }
            o.transform.translation[k] = x;
        }
        Ok(())
    }
}

/// `lifetime`: despawns the object after `seconds` (projectiles, effects).
pub struct Lifetime {
    left: f64,
}

impl Lifetime {
    pub fn create(props: &Map<String, Value>) -> Result<Box<dyn RustBehaviour>, GameError> {
        Ok(Box::new(Lifetime { left: number(props, "seconds", 1.0)? }))
    }
}

impl RustBehaviour for Lifetime {
    fn step(&mut self, world: &mut World, me: ObjectId, dt: f64) -> Result<(), GameError> {
        self.left -= dt;
        if self.left <= 0.0 {
            world.despawn(me);
        }
        Ok(())
    }
}

/// `emit`: each time the `action` input action goes down, places a copy of `prefab` at the
/// object's position plus `offset` metres (in scene space), at the scene's root.
pub struct Emit {
    action: String,
    prefab: String,
    offset: [f64; 3],
}

impl Emit {
    pub fn create(props: &Map<String, Value>) -> Result<Box<dyn RustBehaviour>, GameError> {
        let prefab = text(props, "prefab", "")?;
        if prefab.is_empty() {
            return Err(GameError::Invalid("emit needs a prefab".into()));
        }
        Ok(Box::new(Emit { action: text(props, "action", "fire")?, prefab, offset: vec3(props, "offset", [0.0; 3])? }))
    }
}

impl RustBehaviour for Emit {
    fn step(&mut self, world: &mut World, me: ObjectId, _dt: f64) -> Result<(), GameError> {
        if !world.input.action_pressed(&world.game.input, &self.action) {
            return Ok(());
        }
        let at = world.scene.world_transform(me)?;
        let p = at.translation;
        let place = Transform::from_translation([p[0] + self.offset[0], p[1] + self.offset[1], p[2] + self.offset[2]]);
        // The prefab's own scale and rotation are kept; only its position is set.
        let root = world.game.prefab(&self.prefab).and_then(|pf| pf.objects.first()).map(|o| o.transform).unwrap_or_default();
        world.spawn(&self.prefab, Transform { translation: place.translation, ..root }, None)?;
        Ok(())
    }
}

/// Animation clips and joints ([`AnimationSystem`]): every object whose `cad_model` keeps joints
/// gets the joints of its baked design, and `animation` components play.
#[derive(Debug, Clone, Copy, Default)]
pub struct AnimationProvider;

impl SystemProvider for AnimationProvider {
    fn name(&self) -> &str {
        "animation"
    }

    /// Only for a game that has clips or joints (an `animation` or `joints` component, or a
    /// `cad_model` that keeps joints).
    fn systems(&self, bundle: &Bundle) -> Result<Vec<Box<dyn System>>, PlayerError> {
        let objects = || bundle.game.scenes.iter().flat_map(|s| s.objects.iter()).chain(bundle.game.prefabs.iter().flat_map(|p| p.objects.iter()));
        let animated = objects().any(|o| {
            o.components.iter().any(|c| match c {
                Component::CadModel(cad) => cad.keep_joints,
                Component::Custom { kind, .. } => kind == game_core::animation::ANIMATION_KIND || kind == game_core::joint::JOINTS_KIND,
                _ => false,
            })
        });
        if !animated {
            return Ok(Vec::new());
        }
        let mut system = AnimationSystem::new();
        let mut seen = BTreeSet::new();
        for o in objects() {
            for c in &o.components {
                if let Component::CadModel(cad) = c
                    && cad.keep_joints
                    && seen.insert(cad.design.clone())
                    && let Some(model) = bundle.model_for(&cad.design)
                    && !model.joints.is_empty()
                {
                    system = system.with_joints(cad.design.clone(), Joints::from_baked(model));
                }
            }
        }
        Ok(vec![Box::new(system)])
    }
}
