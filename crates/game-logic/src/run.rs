//! The interpreter: [`LogicSystem`] runs compiled graphs on every object whose behaviour names
//! them, as a [`System`] of the game world.
use std::collections::{BTreeMap, BTreeSet};

use solidcraft_game_core::animation::{self, PlayOptions};
use solidcraft_game_core::joint;
use solidcraft_game_core::{Behaviour, BehaviourSource, Component, GameError, GameEvent, MAX_COMPONENTS, ObjectId, System, Transform, Vec3, World};

use crate::compile::{Instr, Src, Trigger};
use crate::library::{COMPARE_TESTS, Op};
use crate::{ErrorCode, Graph, LogicError, NodeId, PinType, Program, Value, compile, finite, graph_name};

/// How much work graphs may do, so an endless loop in a hostile graph is cut off, never hangs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Instructions one run of one event may take.
    pub per_run: u64,
    /// Instructions all graphs together may take in one step.
    pub per_step: u64,
    /// How deeply loops and sequences may nest.
    pub stack: usize,
    /// Waits one object's graph may have pending.
    pub delays: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { per_run: 100_000, per_step: 2_000_000, stack: 256, delays: 1024 }
    }
}

/// A problem while a graph ran, with the object and graph it ran on.
#[derive(Debug, Clone, PartialEq)]
pub struct RuntimeError {
    pub object: ObjectId,
    pub graph: String,
    pub frame: u64,
    pub error: LogicError,
}

/// The custom component kind object variables are kept in: `{"type": "custom", "kind":
/// "variables", "data": {"name": value, …}}`, so they save with the object and scripts see them.
pub const OBJECT_VARIABLES: &str = "variables";
/// The message names physics requests go out as, from the graph's object: data `{"object": id,
/// "impulse": [x, y, z]}` (newton-seconds) or `{"object": id, "velocity": [x, y, z]}` (m/s), in
/// scene axes. The physics bridge carries them out.
pub const PHYSICS_IMPULSE: &str = "physics.impulse";
pub const PHYSICS_SET_VELOCITY: &str = "physics.set_velocity";
/// The request `physics.joint` sends: `{"object", "joint", "drive": "velocity", "value"}`.
pub const PHYSICS_JOINT: &str = "physics.joint";
/// The request `physics.vehicle` sends: `{"object", "drive", "steer"}`.
pub const PHYSICS_VEHICLE: &str = "physics.vehicle";
/// The message `Show in log` sends; data is the text.
pub const PRINT_MESSAGE: &str = "logic.print";
/// The message sent when a run is cut off (data is the error's text).
pub const ERROR_MESSAGE: &str = "logic.error";
/// The most runtime errors kept (oldest dropped first).
pub const MAX_KEPT_ERRORS: usize = 256;

/// One object running one graph.
#[derive(Debug, Clone)]
struct Instance {
    object: ObjectId,
    /// The index of the behaviour component among the object's components.
    component: usize,
    graph: String,
    regs: Vec<Value>,
    vars: Vec<Value>,
    flags: Vec<bool>,
    timer_acc: Vec<f64>,
    timer_count: Vec<f64>,
    /// Pending waits: (game time due, where flow carries on).
    delays: Vec<(f64, u32)>,
    started: bool,
}

impl Instance {
    fn new(
        object: ObjectId,
        component: usize,
        graph: &str,
        prog: &Program,
        properties: Option<&serde_json::Map<String, serde_json::Value>>,
    ) -> Instance {
        let vars = prog
            .variables
            .iter()
            .map(|v| {
                let over = properties.and_then(|p| p.get(&v.name)).map(Value::from_json).filter(|x| !x.is_none());
                over.unwrap_or_else(|| v.default.clone()).coerce(v.ty)
            })
            .collect();
        let mut flags = vec![false; prog.slots];
        for &(slot, open) in &prog.gates {
            if let Some(f) = flags.get_mut(slot as usize) {
                *f = open;
            }
        }
        Instance {
            object,
            component,
            graph: graph.to_owned(),
            regs: vec![Value::None; prog.registers],
            vars,
            flags,
            timer_acc: vec![0.0; prog.slots],
            timer_count: vec![0.0; prog.slots],
            delays: Vec::new(),
            started: false,
        }
    }
}

/// Continuation of a node that runs several flows (in order, loops).
#[derive(Debug, Clone)]
struct Cont {
    pc: u32,
    next: u64,
    limit: u64,
    items: Vec<ObjectId>,
}

/// Runs Logic Graphs on a [`World`]: every active object with an enabled behaviour whose source
/// is a graph this system has loaded gets its own copy of the graph's state.
///
/// Put it after physics in the world's system list, so collisions of a step reach graphs in the
/// same step. Messages graphs send reach other graphs in the next step.
#[derive(Debug, Clone)]
pub struct LogicSystem {
    programs: BTreeMap<String, Program>,
    instances: Vec<Instance>,
    errors: Vec<RuntimeError>,
    rng: u64,
    limits: Limits,
    cursor: usize,
    last_seen: Option<GameEvent>,
    carry: Vec<GameEvent>,
    prev_held: BTreeSet<String>,
    missing: BTreeSet<(ObjectId, String)>,
}

impl Default for LogicSystem {
    fn default() -> Self {
        LogicSystem::new(0x5eed_1061c)
    }
}

impl LogicSystem {
    /// A system whose random numbers follow `seed` (the same seed, inputs and graphs give the same
    /// game).
    pub fn new(seed: u64) -> Self {
        LogicSystem {
            programs: BTreeMap::new(),
            instances: Vec::new(),
            errors: Vec::new(),
            rng: seed,
            limits: Limits::default(),
            cursor: 0,
            last_seen: None,
            carry: Vec::new(),
            prev_held: BTreeSet::new(),
            missing: BTreeSet::new(),
        }
    }

    pub fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    /// Checks, compiles and loads a graph under its name (replacing one of the same name;
    /// objects running the old one start again).
    pub fn add_graph(&mut self, graph: &Graph) -> Result<(), Vec<LogicError>> {
        let prog = compile(graph)?;
        let name = graph_name(&graph.name).to_owned();
        self.instances.retain(|i| i.graph != name);
        self.programs.insert(name, prog);
        Ok(())
    }

    /// Reads a graph file (`graphs/<name>.json`) and loads it under `name`.
    pub fn add_graph_json(&mut self, name: &str, text: &str) -> Result<(), Vec<LogicError>> {
        let mut g = Graph::from_json(text).map_err(|e| vec![e])?;
        g.name = graph_name(name).to_owned();
        self.add_graph(&g)
    }

    pub fn program(&self, name: &str) -> Option<&Program> {
        self.programs.get(graph_name(name))
    }

    /// How many objects are running graphs.
    pub fn running(&self) -> usize {
        self.instances.len()
    }

    /// A graph variable of the graph running on `object` (for the inspector and tests).
    pub fn variable(&self, object: ObjectId, graph: &str, name: &str) -> Option<&Value> {
        let inst = self.instances.iter().find(|i| i.object == object && i.graph == graph_name(graph))?;
        let idx = self.programs.get(&inst.graph)?.variables.iter().position(|v| v.name == name)?;
        inst.vars.get(idx)
    }

    /// Problems while graphs ran, oldest first.
    pub fn errors(&self) -> &[RuntimeError] {
        &self.errors
    }

    pub fn take_errors(&mut self) -> Vec<RuntimeError> {
        std::mem::take(&mut self.errors)
    }

    fn record(&mut self, object: ObjectId, graph: &str, frame: u64, error: LogicError) {
        if self.errors.len() >= MAX_KEPT_ERRORS {
            self.errors.remove(0);
        }
        self.errors.push(RuntimeError { object, graph: graph.to_owned(), frame, error });
    }

    /// Matches instances to the objects whose behaviours name loaded graphs.
    fn sync(&mut self, world: &World) {
        let mut old: BTreeMap<(ObjectId, usize, String), Instance> =
            std::mem::take(&mut self.instances).into_iter().map(|i| ((i.object, i.component, i.graph.clone()), i)).collect();
        let mut missing = Vec::new();
        for o in world.scene.objects.iter().filter(|o| o.active) {
            for (ci, c) in o.components.iter().enumerate() {
                let Component::Behaviour(Behaviour { source: BehaviourSource::Graph { graph }, properties, enabled: true }) = c else { continue };
                let name = graph_name(graph);
                let Some(prog) = self.programs.get(name) else {
                    missing.push((o.id, name.to_owned()));
                    continue;
                };
                let inst = old.remove(&(o.id, ci, name.to_owned())).unwrap_or_else(|| Instance::new(o.id, ci, name, prog, Some(properties)));
                self.instances.push(inst);
            }
        }
        for (id, name) in missing {
            if self.missing.insert((id, name.clone())) {
                let e = LogicError::new(ErrorCode::Runtime, None, format!("object #{} runs the graph {name:?}, which is not loaded", id.0));
                self.record(id, &name, world.frame, e);
            }
        }
    }

    /// The events since this system last looked, then the messages its own graphs sent.
    fn new_events(&mut self, world: &World) -> Vec<GameEvent> {
        let events = world.events();
        let still_there = self.cursor > 0 && self.cursor <= events.len() && events.get(self.cursor - 1) == self.last_seen.as_ref();
        let from = if still_there { self.cursor } else { 0 };
        let mut out = std::mem::take(&mut self.carry);
        out.extend(events.get(from..).unwrap_or_default().iter().cloned());
        out
    }

    fn run_all(&mut self, world: &mut World, dt: f64) {
        self.sync(world);
        let events = self.new_events(world);
        let before = world.events().len();
        let keys: BTreeSet<String> = self.programs.values().flat_map(|p| p.keys().map(str::to_owned)).collect();
        let pressed: BTreeSet<String> = keys.iter().filter(|k| world.input.is_held(k) && !self.prev_held.contains(*k)).cloned().collect();
        let mut budget = self.limits.per_step;
        let mut instances = std::mem::take(&mut self.instances);
        let mut failures = Vec::new();
        for inst in &mut instances {
            let Some(prog) = self.programs.get(&inst.graph) else { continue };
            let mut run =
                Runner { world: &mut *world, prog, inst, rng: &mut self.rng, limits: self.limits, budget: &mut budget, failures: &mut failures };
            run.triggers(dt, &events, &pressed);
            if budget == 0 {
                break;
            }
        }
        self.instances = instances;
        // messages this system's graphs sent: they are in the world's list now, and reach graphs
        // next step from `carry` even if the host drains the list in between
        let mine: Vec<GameEvent> = world.events().get(before..).unwrap_or_default().to_vec();
        self.carry = mine.into_iter().filter(|e| matches!(e, GameEvent::Message { .. })).collect();
        self.cursor = world.events().len();
        self.last_seen = world.events().last().cloned();
        self.prev_held = keys.into_iter().filter(|k| world.input.is_held(k)).collect();
        for (object, graph, error) in failures {
            if error.code != ErrorCode::Runtime {
                world.emit(GameEvent::Message {
                    name: ERROR_MESSAGE.to_owned(),
                    from: Some(object),
                    data: serde_json::Value::String(error.message.clone()),
                });
                self.cursor = world.events().len();
                self.last_seen = world.events().last().cloned();
            }
            self.record(object, &graph, world.frame, error);
        }
    }
}

impl System for LogicSystem {
    fn name(&self) -> &str {
        "logic graphs"
    }

    /// Fires the start events of every object present when the world starts.
    fn start(&mut self, world: &mut World) -> Result<(), GameError> {
        self.cursor = world.events().len();
        self.last_seen = world.events().last().cloned();
        self.sync(world);
        let mut budget = self.limits.per_step;
        let mut instances = std::mem::take(&mut self.instances);
        let mut failures = Vec::new();
        for inst in &mut instances {
            let Some(prog) = self.programs.get(&inst.graph) else { continue };
            let mut run =
                Runner { world: &mut *world, prog, inst, rng: &mut self.rng, limits: self.limits, budget: &mut budget, failures: &mut failures };
            run.start();
        }
        self.instances = instances;
        for (object, graph, error) in failures {
            self.record(object, &graph, world.frame, error);
        }
        Ok(())
    }

    /// Runs every graph's events for this step. A graph that fails or runs too long is cut
    /// off and the error kept in [`LogicSystem::errors`]; the game goes on.
    fn step(&mut self, world: &mut World, dt: f64) -> Result<(), GameError> {
        self.run_all(world, dt);
        Ok(())
    }
}

struct Runner<'a> {
    world: &'a mut World,
    prog: &'a Program,
    inst: &'a mut Instance,
    rng: &'a mut u64,
    limits: Limits,
    budget: &'a mut u64,
    failures: &'a mut Vec<(ObjectId, String, LogicError)>,
}

fn rt(node: NodeId, message: String) -> LogicError {
    LogicError::new(ErrorCode::Runtime, Some(node), message)
}

impl Runner<'_> {
    fn start(&mut self) {
        if self.inst.started {
            return;
        }
        self.inst.started = true;
        let prog = self.prog;
        for e in prog.entries.iter().filter(|e| e.trigger == Trigger::Start) {
            self.fire(e.pc, &[]);
        }
    }

    fn triggers(&mut self, dt: f64, events: &[GameEvent], pressed: &BTreeSet<String>) {
        let me = self.inst.object;
        let now = self.world.time;
        // waits that are due (before start events, so a wait started this step never ends in it)
        let mut due: Vec<(f64, u32)> = Vec::new();
        self.inst.delays.retain(|d| {
            let go = d.0 <= now + 1e-9;
            if go {
                due.push(*d);
            }
            !go
        });
        for (_, pc) in due {
            self.run_from(Some(pc), None);
        }
        self.start();
        let prog = self.prog;
        for e in &prog.entries {
            match &e.trigger {
                Trigger::Step => self.fire(e.pc, &[Value::Number(dt), Value::Number(now)]),
                Trigger::Action(name) => {
                    if self.world.input.action_pressed(&self.world.game.input, name) {
                        self.fire(e.pc, &[]);
                    }
                }
                Trigger::Key(key) => {
                    if pressed.contains(key) {
                        self.fire(e.pc, &[]);
                    }
                }
                Trigger::Timer { seconds, repeat } => {
                    let Some(i) = prog.code.get(e.pc as usize).map(|i| i.slot as usize) else { continue };
                    if self.inst.flags.get(i).copied().unwrap_or(true) {
                        continue; // a one-shot timer that has run
                    }
                    let period = if seconds.is_finite() { seconds.max(1e-6) } else { f64::MAX };
                    let acc = self.inst.timer_acc.get(i).copied().unwrap_or(0.0) + dt;
                    let fires = acc + 1e-9 >= period;
                    let acc = if fires { (acc - period).min(period) } else { acc };
                    if let Some(a) = self.inst.timer_acc.get_mut(i) {
                        *a = acc;
                    }
                    if fires {
                        let count = self.inst.timer_count.get(i).copied().unwrap_or(0.0) + 1.0;
                        if let Some(c) = self.inst.timer_count.get_mut(i) {
                            *c = count;
                        }
                        if !repeat && let Some(f) = self.inst.flags.get_mut(i) {
                            *f = true;
                        }
                        self.fire(e.pc, &[Value::Number(count)]);
                    }
                }
                Trigger::Start | Trigger::Collision | Trigger::Overlap | Trigger::Message(_) => {}
            }
        }
        for ev in events {
            for e in &prog.entries {
                match (&e.trigger, ev) {
                    (Trigger::Collision, GameEvent::Collision { a, b, impulse }) if *a == me || *b == me => {
                        let other = if *a == me { *b } else { *a };
                        self.fire(e.pc, &[Value::Object(Some(other)), Value::Number(finite(*impulse))]);
                    }
                    (Trigger::Overlap, GameEvent::Trigger { trigger, other }) if *trigger == me || *other == me => {
                        let o = if *trigger == me { *other } else { *trigger };
                        self.fire(e.pc, &[Value::Object(Some(o))]);
                    }
                    (Trigger::Message(name), GameEvent::Message { name: n, from, data }) if name == n => {
                        self.fire(e.pc, &[Value::Object(*from), Value::from_json(data)]);
                    }
                    _ => {}
                }
            }
        }
    }

    /// Runs an event node: its outputs take the event's values, then flow carries on.
    fn fire(&mut self, pc: u32, payload: &[Value]) {
        let prog = self.prog;
        let Some(instr) = prog.code.get(pc as usize) else { return };
        for (r, v) in instr.outputs.iter().zip(payload) {
            self.set_reg(*r, v.clone());
        }
        let next = instr.exits.first().copied().flatten();
        let node = instr.node;
        self.run_from(next, Some(node));
    }

    fn fail(&mut self, e: LogicError) {
        self.failures.push((self.inst.object, self.inst.graph.clone(), e));
    }

    fn run_from(&mut self, start: Option<u32>, node: Option<NodeId>) {
        if start.is_none() {
            return;
        }
        if *self.budget == 0 {
            return;
        }
        if let Err(e) = self.run(start, node) {
            self.fail(e);
        }
    }

    fn run(&mut self, start: Option<u32>, event_node: Option<NodeId>) -> Result<(), LogicError> {
        let prog = self.prog;
        let mut used: u64 = 0;
        let mut stack: Vec<Cont> = Vec::new();
        let mut pc = start;
        let mut at = event_node;
        loop {
            used += 1;
            if used > self.limits.per_run || *self.budget == 0 {
                let why = if *self.budget == 0 {
                    "all graphs together ran too long this step"
                } else {
                    "the graph ran too long in one step (an endless loop?)"
                };
                return Err(LogicError::new(ErrorCode::StepLimit, at, format!("{why}; it was stopped after {used} instructions")));
            }
            *self.budget -= 1;
            let Some(p) = pc else {
                match stack.pop() {
                    Some(c) => {
                        pc = self.resume(c, &mut stack)?;
                        continue;
                    }
                    None => return Ok(()),
                }
            };
            let Some(instr) = prog.code.get(p as usize) else {
                return Err(rt(at.unwrap_or(NodeId(0)), format!("jump to {p}, past the end of the program")));
            };
            at = Some(instr.node);
            if instr.pure {
                self.eval(instr);
                pc = Some(p + 1);
            } else {
                pc = self.exec(p, instr, &mut stack)?;
            }
        }
    }

    fn push(&self, stack: &mut Vec<Cont>, c: Cont, node: NodeId) -> Result<(), LogicError> {
        if stack.len() >= self.limits.stack {
            return Err(LogicError::new(
                ErrorCode::StackOverflow,
                Some(node),
                format!("loops and sequences are nested more than {} deep", self.limits.stack),
            ));
        }
        stack.push(c);
        Ok(())
    }

    /// Carries on a node that runs several flows, after one of them ended.
    fn resume(&mut self, c: Cont, stack: &mut Vec<Cont>) -> Result<Option<u32>, LogicError> {
        let prog = self.prog;
        let Some(instr) = prog.code.get(c.pc as usize) else { return Ok(None) };
        let node = instr.node;
        match instr.op {
            Op::Sequence => {
                let mut k = c.next as usize;
                while k < instr.exits.len() {
                    if let Some(t) = instr.exits.get(k).copied().flatten() {
                        if k + 1 < instr.exits.len() {
                            self.push(stack, Cont { next: k as u64 + 1, ..c }, node)?;
                        }
                        return Ok(Some(t));
                    }
                    k += 1;
                }
                Ok(None)
            }
            Op::Repeat | Op::ForEachTagged => {
                let body = instr.exits.first().copied().flatten();
                let done = instr.exits.get(1).copied().flatten();
                if c.next >= c.limit || body.is_none() {
                    return Ok(done);
                }
                if instr.op == Op::Repeat {
                    self.out(instr, 0, Value::Number(c.next as f64));
                } else {
                    let item = c.items.get(c.next as usize).copied();
                    self.out(instr, 0, Value::Object(item));
                    self.out(instr, 1, Value::Number(c.next as f64));
                }
                self.push(stack, Cont { next: c.next + 1, ..c }, node)?;
                Ok(body)
            }
            _ => Ok(None),
        }
    }

    fn set_reg(&mut self, r: u32, v: Value) {
        if let Some(slot) = self.inst.regs.get_mut(r as usize) {
            *slot = v;
        }
    }

    fn out(&mut self, instr: &Instr, i: usize, v: Value) {
        if let Some(r) = instr.outputs.get(i) {
            self.set_reg(*r, v);
        }
    }

    fn raw(&self, instr: &Instr, i: usize) -> Value {
        let Some(o) = instr.inputs.get(i) else { return Value::None };
        match o.src {
            Src::Reg(r) => self.inst.regs.get(r as usize).cloned().unwrap_or_default(),
            Src::Const(c) => self.prog.consts.get(c as usize).cloned().unwrap_or_default(),
            Src::SelfObject => Value::Object(Some(self.inst.object)),
            Src::Unset => Value::None,
        }
    }

    fn arg(&self, instr: &Instr, i: usize) -> Value {
        let ty = instr.inputs.get(i).map_or(PinType::Any, |o| o.ty);
        self.raw(instr, i).coerce(ty)
    }

    fn num(&self, instr: &Instr, i: usize) -> f64 {
        self.raw(instr, i).as_number()
    }

    fn vec(&self, instr: &Instr, i: usize) -> Vec3 {
        self.raw(instr, i).as_vector()
    }

    fn text(&self, instr: &Instr, i: usize) -> String {
        self.raw(instr, i).as_text()
    }

    fn flag(&self, instr: &Instr, i: usize) -> bool {
        self.raw(instr, i).as_bool()
    }

    fn obj(&self, instr: &Instr, i: usize) -> Option<ObjectId> {
        self.raw(instr, i).as_object()
    }

    fn random(&mut self) -> f64 {
        // SplitMix64
        *self.rng = self.rng.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = *self.rng;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        (z >> 11) as f64 / (1u64 << 53) as f64
    }

    /// A pure node: reads its inputs, writes its outputs.
    fn eval(&mut self, i: &Instr) {
        let n = |v: f64| Value::Number(finite(v));
        let v3 = |v: Vec3| Value::Vector(v.map(finite));
        let outs: Vec<Value> = match i.op {
            Op::Add => vec![n(self.num(i, 0) + self.num(i, 1))],
            Op::Subtract => vec![n(self.num(i, 0) - self.num(i, 1))],
            Op::Multiply => vec![n(self.num(i, 0) * self.num(i, 1))],
            Op::Divide => {
                let b = self.num(i, 1);
                vec![n(if b == 0.0 { 0.0 } else { self.num(i, 0) / b })]
            }
            Op::Compare => {
                let (a, b) = (self.num(i, 0), self.num(i, 1));
                let test = self.text(i, 2);
                let r = match COMPARE_TESTS.iter().position(|t| *t == test) {
                    Some(0) => a < b,
                    Some(1) => a <= b,
                    Some(2) => a == b,
                    Some(3) => a != b,
                    Some(4) => a >= b,
                    Some(5) => a > b,
                    _ => false,
                };
                vec![Value::Bool(r)]
            }
            Op::Clamp => {
                let (v, lo, hi) = (self.num(i, 0), self.num(i, 1), self.num(i, 2));
                vec![n(if lo <= hi { v.clamp(lo, hi) } else { lo })]
            }
            Op::Lerp => {
                let (a, b, t) = (self.num(i, 0), self.num(i, 1), self.num(i, 2));
                vec![n(a + (b - a) * t)]
            }
            Op::Random => {
                let (lo, hi) = (self.num(i, 0), self.num(i, 1));
                let u = self.random();
                vec![n(lo + (hi - lo) * u)]
            }
            Op::And => vec![Value::Bool(self.flag(i, 0) && self.flag(i, 1))],
            Op::Or => vec![Value::Bool(self.flag(i, 0) || self.flag(i, 1))],
            Op::Not => vec![Value::Bool(!self.flag(i, 0))],
            Op::Sine => vec![n(cad_geom::det::sin(self.num(i, 0)))],
            Op::Cosine => vec![n(cad_geom::det::cos(self.num(i, 0)))],
            Op::Abs => vec![n(self.num(i, 0).abs())],
            Op::MakeVector => vec![v3([self.num(i, 0), self.num(i, 1), self.num(i, 2)])],
            Op::SplitVector => {
                let v = self.vec(i, 0);
                vec![n(v[0]), n(v[1]), n(v[2])]
            }
            Op::VecAdd => vec![v3(add(self.vec(i, 0), self.vec(i, 1)))],
            Op::VecSubtract => vec![v3(sub(self.vec(i, 0), self.vec(i, 1)))],
            Op::VecScale => vec![v3(scale(self.vec(i, 0), self.num(i, 1)))],
            Op::VecDot => vec![n(dot(self.vec(i, 0), self.vec(i, 1)))],
            Op::VecCross => vec![v3(cross(self.vec(i, 0), self.vec(i, 1)))],
            Op::VecLength => vec![n(length(self.vec(i, 0)))],
            Op::VecNormalize => vec![v3(normalize(self.vec(i, 0)))],
            Op::VecDistance => vec![n(length(sub(self.vec(i, 0), self.vec(i, 1))))],
            Op::SelfObject => vec![Value::Object(Some(self.inst.object))],
            Op::FindByName => {
                let name = self.text(i, 0);
                let id = self.world.scene.find(&name).map(|o| o.id);
                vec![Value::Object(id), Value::Bool(id.is_some())]
            }
            Op::FindByTag => {
                let tag = self.text(i, 0);
                let id = self.world.scene.objects.iter().find(|o| o.has_tag(&tag)).map(|o| o.id);
                vec![Value::Object(id), Value::Bool(id.is_some())]
            }
            Op::IsValid => vec![Value::Bool(self.obj(i, 0).is_some_and(|id| self.world.scene.get(id).is_some()))],
            Op::GetTransform => {
                let id = self.obj(i, 0);
                let local = id.and_then(|id| self.world.scene.get(id)).map(|o| o.transform);
                let world = id.and_then(|id| self.world.scene.world_transform(id).ok());
                match (local, world) {
                    (Some(l), Some(w)) => vec![
                        v3(l.translation),
                        v3(quat_to_euler(l.rotation)),
                        v3(l.scale),
                        v3(w.translation),
                        v3(normalize(sub(w.apply([0.0, 1.0, 0.0]), w.translation))),
                    ],
                    _ => vec![v3([0.0; 3]), v3([0.0; 3]), v3([1.0; 3]), v3([0.0; 3]), v3([0.0, 1.0, 0.0])],
                }
            }
            Op::GetProperty => {
                let name = self.text(i, 1);
                let v = self.obj(i, 0).and_then(|id| self.world.scene.get(id)).and_then(|o| {
                    o.components.iter().find_map(|c| match c {
                        Component::Behaviour(b) => b.properties.get(&name).map(Value::from_json),
                        _ => None,
                    })
                });
                vec![v.unwrap_or_default()]
            }
            Op::ActionValue => {
                let name = self.text(i, 0);
                let v = finite(self.world.input.action(&self.world.game.input, &name));
                vec![n(v), Value::Bool(v != 0.0)]
            }
            Op::GetVariable => vec![self.inst.vars.get(i.aux as usize).cloned().unwrap_or_default()],
            Op::GetObjectVariable => {
                let name = self.text(i, 1);
                let v = self.obj(i, 0).and_then(|id| self.world.scene.get(id)).and_then(|o| o.component(OBJECT_VARIABLES)).and_then(|c| match c {
                    Component::Custom { data, .. } => data.get(&name).map(Value::from_json),
                    _ => None,
                });
                vec![v.unwrap_or_default()]
            }
            Op::JointGet => {
                let name = self.text(i, 1);
                match self.obj(i, 0).map(|id| joint::joint(self.world, id, &name)) {
                    Some(Ok(j)) => {
                        let [lo, hi] = j.limits.unwrap_or([f64::NEG_INFINITY, f64::INFINITY]);
                        vec![n(j.value), n(j.target.unwrap_or(j.value)), n(j.velocity), n(lo), n(hi), Value::Bool(true)]
                    }
                    _ => vec![n(0.0), n(0.0), n(0.0), n(0.0), n(0.0), Value::Bool(false)],
                }
            }
            Op::JointBaked => {
                let name = self.text(i, 1);
                match self.obj(i, 0).map(|id| joint::joint(self.world, id, &name)) {
                    Some(Ok(j)) => {
                        let axis = j.frame.mul(&Transform::from_translation([0.0, 0.0, 1.0])).translation;
                        let axis = sub(axis, j.frame.translation);
                        vec![
                            Value::Text(j.kind),
                            Value::Text(j.parent),
                            Value::Text(j.child),
                            v3(j.frame.translation),
                            v3(normalize(axis)),
                            Value::Bool(true),
                        ]
                    }
                    _ => vec![
                        Value::Text(String::new()),
                        Value::Text(String::new()),
                        Value::Text(String::new()),
                        v3([0.0; 3]),
                        v3([0.0, 0.0, 1.0]),
                        Value::Bool(false),
                    ],
                }
            }
            Op::ClipState => match self.obj(i, 0).map(|id| animation::state(self.world, id)) {
                Some(Ok(s)) => vec![Value::Text(s.clip), n(s.time), n(s.length), Value::Bool(s.playing)],
                _ => vec![Value::Text(String::new()), n(0.0), n(0.0), Value::Bool(false)],
            },
            _ => Vec::new(),
        };
        for (k, v) in outs.into_iter().enumerate() {
            self.out(i, k, v);
        }
    }

    /// A node with flow: does its work, returns where flow goes next.
    fn exec(&mut self, pc: u32, i: &Instr, stack: &mut Vec<Cont>) -> Result<Option<u32>, LogicError> {
        let exit = |k: usize| i.exits.get(k).copied().flatten();
        let then = exit(0);
        let node = i.node;
        match i.op {
            Op::OnStart | Op::OnStep | Op::OnActionPressed | Op::OnKeyPressed | Op::OnCollision | Op::OnTrigger | Op::OnMessage | Op::OnTimer => {
                Ok(then)
            }
            Op::Branch => Ok(if self.flag(i, 0) { exit(0) } else { exit(1) }),
            Op::Sequence => self.resume(Cont { pc, next: 0, limit: 0, items: Vec::new() }, stack),
            Op::Repeat => {
                let n = self.num(i, 0).floor();
                let limit = if n >= 1.0 { n.min(1e15) as u64 } else { 0 };
                self.resume(Cont { pc, next: 0, limit, items: Vec::new() }, stack)
            }
            Op::ForEachTagged => {
                let tag = self.text(i, 0);
                let items: Vec<ObjectId> = self.world.scene.objects.iter().filter(|o| o.has_tag(&tag)).map(|o| o.id).collect();
                self.resume(Cont { pc, next: 0, limit: items.len() as u64, items }, stack)
            }
            Op::Gate => {
                let slot = i.slot as usize;
                let open = self.inst.flags.get(slot).copied().unwrap_or(false);
                let set = match i.entry {
                    0 => return Ok(if open { then } else { None }),
                    1 => true,
                    2 => false,
                    _ => !open,
                };
                if let Some(f) = self.inst.flags.get_mut(slot) {
                    *f = set;
                }
                Ok(None)
            }
            Op::DoOnce => {
                let slot = i.slot as usize;
                let done = self.inst.flags.get(slot).copied().unwrap_or(false);
                if i.entry == 1 {
                    if let Some(f) = self.inst.flags.get_mut(slot) {
                        *f = false;
                    }
                    return Ok(None);
                }
                if done {
                    return Ok(None);
                }
                if let Some(f) = self.inst.flags.get_mut(slot) {
                    *f = true;
                }
                Ok(then)
            }
            Op::Delay => {
                let secs = self.num(i, 0).max(0.0);
                if let Some(t) = then {
                    if self.inst.delays.len() >= self.limits.delays {
                        self.soft(rt(node, format!("more than {} waits are pending; this one was dropped", self.limits.delays)));
                    } else {
                        // a wait of 0 still carries on next step, so a wait loop cannot spin
                        let due = self.world.time + secs.max(1e-9);
                        self.inst.delays.push((due, t));
                    }
                }
                Ok(None)
            }
            Op::SetTransform => {
                let id = self.obj(i, 0);
                let (p, r, s) = (self.raw(i, 1), self.raw(i, 2), self.raw(i, 3));
                self.edit(id, node, |t| {
                    if !p.is_none() {
                        t.translation = p.as_vector();
                    }
                    if !r.is_none() {
                        t.rotation = euler_to_quat(r.as_vector());
                    }
                    if !s.is_none() {
                        t.scale = s.as_vector();
                    }
                });
                Ok(then)
            }
            Op::Move => {
                let (id, offset, local) = (self.obj(i, 0), self.vec(i, 1), self.text(i, 2) == "local");
                self.edit(id, node, |t| {
                    let d = if local { quat_rotate(t.rotation, offset) } else { offset };
                    t.translation = add(t.translation, d);
                });
                Ok(then)
            }
            Op::Rotate => {
                let (id, axis, angle, local) = (self.obj(i, 0), self.vec(i, 1), self.num(i, 2), self.text(i, 3) == "local");
                let q = Transform::from_axis_angle(axis, angle).rotation;
                self.edit(id, node, |t| {
                    t.rotation = quat_normalize(if local { quat_mul(t.rotation, q) } else { quat_mul(q, t.rotation) });
                });
                Ok(then)
            }
            Op::LookAt => {
                let (id, target) = (self.obj(i, 0), self.vec(i, 1));
                self.edit(id, node, |t| {
                    let d = sub(target, t.translation);
                    if length(d) > 1e-12 {
                        let yaw = cad_geom::det::atan2(-d[0], d[1]);
                        let pitch = cad_geom::det::atan2(d[2], cad_geom::det::hypot(d[0], d[1]));
                        t.rotation = euler_to_quat([pitch, 0.0, yaw]);
                    }
                });
                Ok(then)
            }
            Op::Spawn => {
                let prefab = self.text(i, 0);
                let at = Transform { translation: self.vec(i, 1), rotation: euler_to_quat(self.vec(i, 2)), scale: [1.0; 3] };
                let parent = self.obj(i, 3).filter(|p| self.world.scene.get(*p).is_some());
                match self.world.spawn(&prefab, at, parent) {
                    Ok(id) => self.out(i, 0, Value::Object(Some(id))),
                    Err(e) => {
                        self.out(i, 0, Value::Object(None));
                        self.soft(rt(node, format!("could not create {prefab:?}: {e}")));
                    }
                }
                Ok(then)
            }
            Op::Despawn => {
                match self.obj(i, 0) {
                    Some(id) if self.world.scene.get(id).is_some() => self.world.despawn(id),
                    _ => self.soft(rt(node, "the object to remove is not in the scene".to_owned())),
                }
                Ok(then)
            }
            Op::SetProperty => {
                let (id, name, value) = (self.obj(i, 0), self.text(i, 1), self.arg(i, 2));
                let ok = id.and_then(|id| self.world.scene.get_mut(id)).is_some_and(|o| {
                    let mut behaviours = o.components.iter_mut().filter_map(|c| match c {
                        Component::Behaviour(b) => Some(b),
                        _ => None,
                    });
                    let mut first = None;
                    for b in behaviours.by_ref() {
                        if b.properties.contains_key(&name) {
                            b.properties.insert(name.clone(), value.to_json());
                            return true;
                        }
                        if first.is_none() {
                            first = Some(b);
                        }
                    }
                    first.map(|b| b.properties.insert(name.clone(), value.to_json())).is_some()
                });
                if !ok {
                    self.soft(rt(node, format!("no behaviour to set {name:?} on")));
                }
                Ok(then)
            }
            Op::SendMessage => {
                let (name, data) = (self.text(i, 0), self.arg(i, 1));
                let from = Some(self.inst.object);
                self.world.emit(GameEvent::Message { name, from, data: data.to_json() });
                Ok(then)
            }
            Op::ApplyImpulse | Op::SetVelocity => {
                let (id, v) = (self.obj(i, 0), self.vec(i, 1));
                let (name, key) = if i.op == Op::ApplyImpulse { (PHYSICS_IMPULSE, "impulse") } else { (PHYSICS_SET_VELOCITY, "velocity") };
                match id {
                    Some(id) => {
                        let data = serde_json::json!({ "object": id.0, key: Value::Vector(v).to_json() });
                        self.world.emit(GameEvent::Message { name: name.to_owned(), from: Some(self.inst.object), data });
                    }
                    None => self.soft(rt(node, "no object to push".to_owned())),
                }
                Ok(then)
            }
            Op::DriveJoint | Op::DriveVehicle => {
                let data = match self.obj(i, 0) {
                    Some(id) if i.op == Op::DriveJoint => {
                        let rate = self.num(i, 2);
                        let rate = if rate.is_finite() { rate } else { 0.0 };
                        Some((PHYSICS_JOINT, serde_json::json!({ "object": id.0, "joint": self.text(i, 1), "drive": "velocity", "value": rate })))
                    }
                    Some(id) => {
                        let axis = |v: f64| if v.is_finite() { v.clamp(-1.0, 1.0) } else { 0.0 };
                        Some((PHYSICS_VEHICLE, serde_json::json!({ "object": id.0, "drive": axis(self.num(i, 1)), "steer": axis(self.num(i, 2)) })))
                    }
                    None => None,
                };
                match data {
                    Some((name, data)) => self.world.emit(GameEvent::Message { name: name.to_owned(), from: Some(self.inst.object), data }),
                    None => self.soft(rt(node, "no object to drive".to_owned())),
                }
                Ok(then)
            }
            Op::SetVariable => {
                let v = self.arg(i, 1);
                let ty = self.prog.variables.get(i.aux as usize).map_or(PinType::Any, |v| v.ty);
                let v = v.coerce(ty);
                if let Some(slot) = self.inst.vars.get_mut(i.aux as usize) {
                    *slot = v.clone();
                }
                self.out(i, 0, v);
                Ok(then)
            }
            Op::SetObjectVariable => {
                let (id, name, value) = (self.obj(i, 0), self.text(i, 1), self.arg(i, 2));
                let Some(o) = id.and_then(|id| self.world.scene.get_mut(id)) else {
                    self.soft(rt(node, format!("no object to set {name:?} on")));
                    return Ok(then);
                };
                if o.component(OBJECT_VARIABLES).is_none() {
                    if o.components.len() >= MAX_COMPONENTS {
                        self.soft(rt(node, format!("the object has {MAX_COMPONENTS} components; no room for variables")));
                        return Ok(then);
                    }
                    o.components
                        .push(Component::Custom { kind: OBJECT_VARIABLES.to_owned(), data: serde_json::Value::Object(serde_json::Map::new()) });
                }
                if let Some(Component::Custom { data, .. }) = o.component_mut(OBJECT_VARIABLES) {
                    if !data.is_object() {
                        *data = serde_json::Value::Object(serde_json::Map::new());
                    }
                    if let Some(m) = data.as_object_mut() {
                        m.insert(name, value.to_json());
                    }
                }
                Ok(then)
            }
            Op::JointSet | Op::JointDrive | Op::ClipPlay | Op::ClipStop | Op::ClipSeek => {
                let Some(id) = self.obj(i, 0) else {
                    self.soft(rt(node, "no object to animate".to_owned()));
                    return Ok(then);
                };
                let (name, a, b) = (self.text(i, 1), self.num(i, 2), self.num(i, 3));
                let result = match i.op {
                    Op::JointSet => joint::set_joint(self.world, id, &name, a).map(|_| ()),
                    Op::JointDrive => joint::drive_joint(self.world, id, &name, a, b),
                    Op::ClipPlay => animation::play(self.world, id, &name, PlayOptions { fade: a.max(0.0), speed: b, from: 0.0 }),
                    Op::ClipStop => animation::stop(self.world, id),
                    _ => {
                        let t = self.num(i, 1);
                        animation::seek(self.world, id, t)
                    }
                };
                if let Err(e) = result {
                    self.soft(rt(node, e.to_string()));
                }
                Ok(then)
            }
            Op::Print => {
                let text = self.text(i, 0);
                let from = Some(self.inst.object);
                self.world.emit(GameEvent::Message { name: PRINT_MESSAGE.to_owned(), from, data: serde_json::Value::String(text) });
                Ok(then)
            }
            _ => {
                self.eval(i);
                Ok(then)
            }
        }
    }

    fn soft(&mut self, e: LogicError) {
        self.fail(e);
    }

    /// Changes an object's transform, refusing non-finite results.
    fn edit(&mut self, id: Option<ObjectId>, node: NodeId, f: impl FnOnce(&mut Transform)) {
        let Some(o) = id.and_then(|id| self.world.scene.get_mut(id)) else {
            self.soft(rt(node, "the object is not in the scene".to_owned()));
            return;
        };
        let mut t = o.transform;
        f(&mut t);
        if t.is_finite() {
            o.transform = t;
        } else {
            self.soft(rt(node, "the new placement is not a finite number".to_owned()));
        }
    }
}

fn add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(a: Vec3, s: f64) -> Vec3 {
    [a[0] * s, a[1] * s, a[2] * s]
}

fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn length(a: Vec3) -> f64 {
    cad_geom::det::sqrt(dot(a, a))
}

fn normalize(a: Vec3) -> Vec3 {
    let l = length(a);
    if l.is_finite() && l > 1e-12 { scale(a, 1.0 / l) } else { [0.0; 3] }
}

fn quat_mul(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

fn quat_normalize(q: [f64; 4]) -> [f64; 4] {
    let n = cad_geom::det::sqrt(q.iter().map(|c| c * c).sum());
    if n.is_finite() && n > 1e-12 { q.map(|c| c / n) } else { [0.0, 0.0, 0.0, 1.0] }
}

fn quat_rotate(q: [f64; 4], v: Vec3) -> Vec3 {
    Transform { rotation: q, ..Transform::IDENTITY }.apply(v)
}

/// Angles in radians about X, Y and Z (applied in that order, about the parent's axes) to a
/// quaternion: `q = qz · qy · qx`.
pub fn euler_to_quat(e: Vec3) -> [f64; 4] {
    let (sx, cx) = cad_geom::det::sin_cos(finite(e[0]) * 0.5);
    let (sy, cy) = cad_geom::det::sin_cos(finite(e[1]) * 0.5);
    let (sz, cz) = cad_geom::det::sin_cos(finite(e[2]) * 0.5);
    quat_normalize([sx * cy * cz - cx * sy * sz, cx * sy * cz + sx * cy * sz, cx * cy * sz - sx * sy * cz, cx * cy * cz + sx * sy * sz])
}

/// The inverse of [`euler_to_quat`] (Y kept within ±π/2).
pub fn quat_to_euler(q: [f64; 4]) -> Vec3 {
    let [x, y, z, w] = quat_normalize(q);
    let rx = cad_geom::det::atan2(2.0 * (w * x + y * z), 1.0 - 2.0 * (x * x + y * y));
    let ry = cad_geom::det::asin((2.0 * (w * y - z * x)).clamp(-1.0, 1.0));
    let rz = cad_geom::det::atan2(2.0 * (w * z + x * y), 1.0 - 2.0 * (y * y + z * z));
    [rx, ry, rz]
}
