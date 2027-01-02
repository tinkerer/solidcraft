//! [`ScriptSystem`]: the [`System`] that runs every script behaviour on a world, TypeScript and Rust.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use craft_script::ts::TsLimits;
use craft_script::{Run, ScriptError};
use serde::Serialize;
use serde_json::{Map, Value as Json, json};
use solidcraft_game_core::{BehaviourSource, Component, GameError, GameEvent, ObjectId, ScriptLanguage, System, UseEvent, World};

use crate::api::{BehaviourCtx, ERROR_MESSAGE, Letter, Shared, is_engine_message};
use crate::module::{BehaviourModule, ModuleError};
use crate::rust::{Behaviour, BehaviourRegistry};
use crate::ts::{self, TsBehaviours};

/// The most errors [`ScriptSystem::errors`] keeps (older ones are dropped).
pub const MAX_ERRORS: usize = 1000;
/// The most events one object gets in one step.
pub const MAX_EVENTS_PER_OBJECT: usize = 256;

/// A behaviour that failed: which object, which script and hook, where, and why.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BehaviourError {
    pub object: ObjectId,
    /// The TypeScript module's path, or the Rust behaviour's registered name.
    pub entry: String,
    pub language: &'static str,
    /// The hook that failed, when one did (`onStep`, `on_start`, ...).
    pub hook: Option<String>,
    pub line: Option<usize>,
    pub column: Option<usize>,
    pub message: String,
    /// The step it happened on.
    pub frame: u64,
}

impl std::fmt::Display for BehaviourError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.entry)?;
        if let Some(l) = self.line {
            write!(f, ":{l}")?;
            if let Some(c) = self.column {
                write!(f, ":{c}")?;
            }
        }
        f.write_str(": ")?;
        if let Some(h) = &self.hook {
            write!(f, "in {h}: ")?;
        }
        write!(f, "{} (object {})", self.message, self.object.0)
    }
}

/// Something that happened to one object since its behaviours last ran.
#[derive(Debug, Clone, PartialEq)]
enum Happening {
    Collision {
        other: ObjectId,
        impulse: f64,
    },
    Trigger {
        other: ObjectId,
    },
    Message {
        name: String,
        data: Json,
        from: Option<ObjectId>,
    },
    /// One of this object's controls was used in the player (`game_core::usable`).
    Use {
        control: String,
        value: f64,
        data: Json,
    },
}

impl Happening {
    fn to_json(&self) -> Json {
        match self {
            Happening::Collision { other, impulse } => json!({"kind": "collision", "other": other.0, "impulse": impulse}),
            Happening::Trigger { other } => json!({"kind": "trigger", "other": other.0}),
            Happening::Message { name, data, from } => json!({"kind": "message", "name": name, "data": data, "from": from.map(|f| f.0)}),
            Happening::Use { control, value, data } => json!({"kind": "use", "control": control, "value": value, "data": data}),
        }
    }
}

enum Instance {
    Rust { entry: String, behaviour: Box<dyn Behaviour>, started: bool },
    Ts { entry: String, state: Json, started: bool },
}

impl Instance {
    fn matches(&self, language: ScriptLanguage, entry: &str) -> bool {
        match self {
            Instance::Rust { entry: e, .. } => language == ScriptLanguage::Rust && e == entry,
            Instance::Ts { entry: e, .. } => language == ScriptLanguage::TypeScript && e == entry,
        }
    }
}

/// Where the last step's reading of the world's events stopped. The host may drain the events
/// between steps, so the last event read is kept too: if it is not where it was, the list was
/// drained and reading starts again from the top.
#[derive(Default)]
struct Cursor {
    len: usize,
    last: Option<GameEvent>,
}

/// Runs every enabled `Behaviour` component whose source is a script, in TypeScript or Rust, once
/// per fixed step. A behaviour's error is reported ([`ScriptSystem::errors`], and a
/// `script.error` message) and the world keeps running.
///
/// Each step: the events since the last step are handed out (collisions and triggers to both
/// objects, messages to everyone or to their one object), then Rust behaviours run in scene order,
/// then each TypeScript module runs once for all of its objects, modules in the order their first
/// object appears.
pub struct ScriptSystem {
    registry: BehaviourRegistry,
    sources: BTreeMap<String, String>,
    modules: BTreeMap<String, Result<BehaviourModule, ModuleError>>,
    ts: Option<TsBehaviours>,
    ts_setup_error: Option<String>,
    shared: Shared,
    instances: BTreeMap<(ObjectId, usize), Instance>,
    inbox: Vec<Letter>,
    cursor: Cursor,
    errors: Vec<BehaviourError>,
    reported: BTreeSet<(ObjectId, usize, String)>,
    stop: Arc<AtomicBool>,
    clock: Option<Arc<dyn Fn() -> u64 + Send + Sync>>,
    /// Rust behaviour components are left to another system (a player with its own registry).
    typescript_only: bool,
}

/// Which behaviour components a step runs: `(object, component index, language, entry, properties)`.
type Slot = (ObjectId, usize, ScriptLanguage, String, Map<String, Json>);

impl ScriptSystem {
    /// A system with these Rust behaviours, the default step limits and random seed 0.
    pub fn new(registry: BehaviourRegistry) -> ScriptSystem {
        ScriptSystem::with_limits(registry, ts::step_limits(), 0)
    }

    /// A system whose TypeScript steps run under `limits`, with the random stream seeded by `seed`.
    pub fn with_limits(registry: BehaviourRegistry, limits: TsLimits, seed: u64) -> ScriptSystem {
        let (ts, ts_setup_error) = match TsBehaviours::new(limits, seed) {
            Ok(t) => (Some(t), None),
            Err(e) => (None, Some(e.to_string())),
        };
        ScriptSystem {
            registry,
            sources: BTreeMap::new(),
            modules: BTreeMap::new(),
            ts,
            ts_setup_error,
            shared: Shared::new(seed),
            instances: BTreeMap::new(),
            inbox: Vec::new(),
            cursor: Cursor::default(),
            errors: Vec::new(),
            reported: BTreeSet::new(),
            stop: Arc::new(AtomicBool::new(false)),
            clock: None,
            typescript_only: false,
        }
    }

    /// Adds (or replaces) a TypeScript module, by its path in the game (`scripts/mover.ts`).
    /// Objects already running it start again with the new code and their state kept.
    pub fn add_script(&mut self, path: &str, source: &str) -> &mut Self {
        self.sources.insert(path.to_owned(), source.to_owned());
        self.modules.remove(path);
        self.reported.retain(|(_, _, e)| e != path);
        self
    }

    /// Runs only TypeScript behaviours and leaves Rust ones alone, for a host that runs Rust
    /// behaviours through its own system (the standalone player's built-ins).
    pub fn typescript_only(mut self) -> ScriptSystem {
        self.typescript_only = true;
        self
    }

    pub fn registry_mut(&mut self) -> &mut BehaviourRegistry {
        &mut self.registry
    }

    /// Setting it to true stops the TypeScript run in progress (and every later one) with an error.
    pub fn stop_flag(&self) -> Arc<AtomicBool> {
        self.stop.clone()
    }

    /// A millisecond clock for the runs' wall-time limit. Native builds have one already; a web
    /// host passes `performance.now()`.
    pub fn set_clock(&mut self, clock: impl Fn() -> u64 + Send + Sync + 'static) {
        self.clock = Some(Arc::new(clock));
    }

    /// Errors so far, oldest first (at most [`MAX_ERRORS`]).
    pub fn errors(&self) -> &[BehaviourError] {
        &self.errors
    }

    pub fn take_errors(&mut self) -> Vec<BehaviourError> {
        std::mem::take(&mut self.errors)
    }

    /// The `state` a TypeScript behaviour keeps, for inspectors and tests.
    pub fn ts_state(&self, object: ObjectId, index: usize) -> Option<&Json> {
        match self.instances.get(&(object, index)) {
            Some(Instance::Ts { state, .. }) => Some(state),
            _ => None,
        }
    }

    /// The module a TypeScript entry names: the path itself, under `scripts/`, with `.ts` added.
    fn resolve(&self, entry: &str) -> Option<String> {
        let candidates = [entry.to_owned(), format!("scripts/{entry}"), format!("{entry}.ts"), format!("scripts/{entry}.ts")];
        candidates.into_iter().find(|c| self.sources.contains_key(c))
    }

    fn module(&mut self, path: &str) -> Option<&Result<BehaviourModule, ModuleError>> {
        if !self.modules.contains_key(path) {
            let source = self.sources.get(path)?;
            let parsed = BehaviourModule::parse(path, source);
            self.modules.insert(path.to_owned(), parsed);
        }
        self.modules.get(path)
    }

    fn report(&mut self, world: &mut World, index: usize, e: BehaviourError) {
        // The same error from the same behaviour every step is reported once.
        let key = (e.object, index, format!("{}|{:?}|{:?}|{}", e.entry, e.hook, e.line, e.message));
        if !self.reported.insert(key) {
            return;
        }
        if self.reported.len() > 10 * MAX_ERRORS {
            self.reported.clear();
        }
        world.emit(GameEvent::Message { name: ERROR_MESSAGE.to_owned(), from: Some(e.object), data: serde_json::to_value(&e).unwrap_or(Json::Null) });
        if self.errors.len() >= MAX_ERRORS {
            self.errors.remove(0);
        }
        self.errors.push(e);
    }

    /// The events since the last step, per object.
    fn gather(&mut self, world: &World, slots: &[Slot]) -> BTreeMap<ObjectId, Vec<Happening>> {
        let events = world.events();
        let start = match &self.cursor.last {
            Some(last) if self.cursor.len <= events.len() && self.cursor.len > 0 && events.get(self.cursor.len - 1) == Some(last) => self.cursor.len,
            _ => 0,
        };
        let with_behaviours: BTreeSet<ObjectId> = slots.iter().map(|s| s.0).collect();
        let mut out: BTreeMap<ObjectId, Vec<Happening>> = BTreeMap::new();
        let mut give = |id: ObjectId, h: Happening| {
            if with_behaviours.contains(&id) {
                let list = out.entry(id).or_default();
                if list.len() < MAX_EVENTS_PER_OBJECT {
                    list.push(h);
                }
            }
        };
        for e in events.iter().skip(start) {
            match e {
                GameEvent::Collision { a, b, impulse } => {
                    give(*a, Happening::Collision { other: *b, impulse: *impulse });
                    give(*b, Happening::Collision { other: *a, impulse: *impulse });
                }
                GameEvent::Trigger { trigger, other } => {
                    give(*trigger, Happening::Trigger { other: *other });
                    give(*other, Happening::Trigger { other: *trigger });
                }
                GameEvent::Message { name, from, data } if !is_engine_message(name) => {
                    for id in &with_behaviours {
                        give(*id, Happening::Message { name: name.clone(), data: data.clone(), from: *from });
                    }
                }
                _ => {}
            }
            // A used control reaches its own object's behaviours as `onUse` too.
            if let Some(u) = UseEvent::from_event(e) {
                let data = match e {
                    GameEvent::Message { data, .. } => data.clone(),
                    _ => Json::Null,
                };
                give(ObjectId(u.object), Happening::Use { control: u.control, value: u.value, data });
            }
        }
        for l in std::mem::take(&mut self.inbox) {
            give(l.to, Happening::Message { name: l.name, data: l.data, from: l.from });
        }
        self.cursor = Cursor { len: events.len(), last: events.last().cloned() };
        out
    }

    fn slots(world: &World) -> Vec<Slot> {
        let mut slots = Vec::new();
        for o in world.scene.objects.iter().filter(|o| o.active) {
            for (i, c) in o.components.iter().enumerate() {
                if let Component::Behaviour(b) = c
                    && b.enabled
                    && let BehaviourSource::Script { language, entry } = &b.source
                {
                    slots.push((o.id, i, *language, entry.clone(), b.properties.clone()));
                }
            }
        }
        slots
    }

    fn run_rust(&mut self, world: &mut World, slot: &Slot, happenings: &[Happening], dt: f64) {
        let (id, index, _, entry, properties) = slot;
        let key = (*id, *index);
        if !self.instances.contains_key(&key) {
            match self.registry.make(entry, properties) {
                Some(behaviour) => {
                    self.instances.insert(key, Instance::Rust { entry: entry.clone(), behaviour, started: false });
                }
                None => {
                    let message = format!("no Rust behaviour is registered as {entry:?} (registered: {})", self.registry.names().join(", "));
                    let e = BehaviourError {
                        object: *id,
                        entry: entry.clone(),
                        language: "rust",
                        hook: None,
                        line: None,
                        column: None,
                        message,
                        frame: world.frame,
                    };
                    self.report(world, *index, e);
                    return;
                }
            }
        }
        let Some(Instance::Rust { behaviour, started, .. }) = self.instances.get_mut(&key) else { return };
        let mut ctx = BehaviourCtx::new(world, &mut self.shared, *id, *index, dt);
        let mut failure: Option<(&'static str, String)> = None;
        let mut hook = |name: &'static str, f: &mut dyn FnMut(&mut dyn Behaviour, &mut BehaviourCtx<'_>) -> Result<(), GameError>| {
            if failure.is_some() {
                return;
            }
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(behaviour.as_mut(), &mut ctx)));
            match outcome {
                Ok(Ok(())) => {}
                Ok(Err(e)) => failure = Some((name, e.to_string())),
                Err(p) => {
                    let text = p.downcast_ref::<&str>().map(|s| (*s).to_owned()).or_else(|| p.downcast_ref::<String>().cloned()).unwrap_or_default();
                    failure = Some((name, format!("panicked: {text}")));
                }
            }
        };
        if !*started {
            *started = true;
            hook("on_start", &mut |b, c| b.on_start(c));
        }
        for h in happenings {
            match h {
                Happening::Collision { other, impulse } => hook("on_collision", &mut |b, c| b.on_collision(c, *other, *impulse)),
                Happening::Trigger { other } => hook("on_trigger", &mut |b, c| b.on_trigger(c, *other)),
                Happening::Message { name, data, from } => hook("on_message", &mut |b, c| b.on_message(c, name, data, *from)),
                Happening::Use { control, value, .. } => hook("on_use", &mut |b, c| b.on_use(c, control, *value)),
            }
        }
        hook("on_step", &mut |b, c| b.on_step(c, dt));
        if let Some((h, message)) = failure {
            let e = BehaviourError {
                object: *id,
                entry: entry.clone(),
                language: "rust",
                hook: Some(h.to_owned()),
                line: None,
                column: None,
                message,
                frame: world.frame,
            };
            self.report(world, *index, e);
        }
    }

    fn run_ts(&mut self, world: &mut World, path_entry: &str, slots: &[&Slot], happenings: &BTreeMap<ObjectId, Vec<Happening>>, dt: f64) {
        let fail_all = |this: &mut ScriptSystem, world: &mut World, entry: &str, line: Option<usize>, column: Option<usize>, message: String| {
            for s in slots {
                let e = BehaviourError {
                    object: s.0,
                    entry: entry.to_owned(),
                    language: "typescript",
                    hook: None,
                    line,
                    column,
                    message: message.clone(),
                    frame: world.frame,
                };
                this.report(world, s.1, e);
            }
        };
        let Some(path) = self.resolve(path_entry) else {
            fail_all(self, world, path_entry, None, None, format!("no TypeScript module {path_entry:?} in the game's scripts"));
            return;
        };
        let module = match self.module(&path) {
            Some(Ok(m)) => m.clone(),
            Some(Err(e)) => {
                let e = e.clone();
                fail_all(self, world, &path, Some(e.line), Some(e.column), format!("does not parse: {}", e.message));
                return;
            }
            None => return,
        };
        if self.ts.is_none() {
            let why = self.ts_setup_error.clone().unwrap_or_else(|| "the TypeScript runtime is not available on this platform".into());
            fail_all(self, world, &path, None, None, why);
            return;
        }
        let mut instances = Vec::new();
        for s in slots {
            let key = (s.0, s.1);
            let fresh = !matches!(self.instances.get(&key), Some(i) if i.matches(ScriptLanguage::TypeScript, &s.3));
            if fresh {
                self.instances.insert(key, Instance::Ts { entry: s.3.clone(), state: json!({}), started: false });
            }
            let (state, start) = match self.instances.get(&key) {
                Some(Instance::Ts { state, started, .. }) => (state.clone(), !*started),
                _ => (json!({}), true),
            };
            let events: Vec<Json> = happenings.get(&s.0).map(|l| l.iter().map(Happening::to_json).collect()).unwrap_or_default();
            instances.push(json!({"id": s.0.0, "index": s.1, "props": s.4, "state": state, "start": start, "events": events}));
            if let Some(Instance::Ts { started, .. }) = self.instances.get_mut(&key) {
                // A run that ends early (a limit) doesn't start the object again next step.
                *started = true;
            }
        }
        let frame = json!({"dt": dt, "now": world.time, "frame": world.frame, "instances": instances});
        let stop = self.stop.clone();
        let mut run = Run::new().stop_when(move || stop.load(Ordering::Relaxed));
        if let Some(clock) = self.clock.clone() {
            run = run.clock_ms(move || clock());
        }
        // The shared random stream and outbox go to the host for the run and come back after it.
        let Some(ts) = self.ts.as_mut() else { return };
        std::mem::swap(&mut crate::ts::lock(&ts.host).shared, &mut self.shared);
        let outcome = ts.run(&module, world, frame, &run);
        std::mem::swap(&mut crate::ts::lock(&ts.host).shared, &mut self.shared);
        match outcome {
            Ok(results) => {
                for r in results {
                    if let Some(Instance::Ts { state, .. }) = self.instances.get_mut(&(r.id, r.index))
                        && let Some(s) = r.state
                    {
                        *state = s;
                    }
                    if let Some((hook, message, line, column)) = r.error {
                        let (line, column) = if line.is_some_and(|l| l > module.lines) { (None, None) } else { (line, column) };
                        let e = BehaviourError {
                            object: r.id,
                            entry: path.clone(),
                            language: "typescript",
                            hook: Some(hook),
                            line,
                            column,
                            message,
                            frame: world.frame,
                        };
                        self.report(world, r.index, e);
                    }
                }
            }
            Err(e) => {
                let (line, column) = match &e {
                    ScriptError::Compile { line, column, .. }
                    | ScriptError::Runtime { line, column, .. }
                    | ScriptError::Command { line, column, .. } => {
                        if line.is_some_and(|l| l > module.lines) {
                            (None, None)
                        } else {
                            (*line, *column)
                        }
                    }
                    _ => (None, None),
                };
                fail_all(self, world, &path, line, column, e.to_string());
            }
        }
    }
}

impl System for ScriptSystem {
    fn name(&self) -> &str {
        "scripts"
    }

    fn step(&mut self, world: &mut World, dt: f64) -> Result<(), GameError> {
        let mut slots = Self::slots(world);
        if self.typescript_only {
            slots.retain(|s| s.2 == ScriptLanguage::TypeScript);
        }
        let happenings = self.gather(world, &slots);
        let live: BTreeSet<(ObjectId, usize)> = slots.iter().map(|s| (s.0, s.1)).collect();
        self.instances.retain(|k, i| live.contains(k) && slots.iter().any(|s| (s.0, s.1) == *k && i.matches(s.2, &s.3)));
        for s in slots.iter().filter(|s| s.2 == ScriptLanguage::Rust) {
            let h = happenings.get(&s.0).map(Vec::as_slice).unwrap_or_default();
            self.run_rust(world, s, h, dt);
        }
        let mut modules: Vec<(&str, Vec<&Slot>)> = Vec::new();
        for s in slots.iter().filter(|s| s.2 == ScriptLanguage::TypeScript) {
            match modules.iter_mut().find(|(e, _)| *e == s.3) {
                Some((_, list)) => list.push(s),
                None => modules.push((&s.3, vec![s])),
            }
        }
        for (entry, list) in modules {
            self.run_ts(world, entry, &list, &happenings, dt);
        }
        self.inbox = std::mem::take(&mut self.shared.outbox);
        Ok(())
    }
}
