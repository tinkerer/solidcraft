//! Checking a graph and compiling it to a compact instruction list.
//!
//! Each flow input of each node becomes a block: first the pure nodes its data inputs need, in
//! dependency order, then the node itself. A flow link is a jump to the start of the target
//! block. Every data output has a register; pure nodes write theirs each time a block that
//! needs them runs, other nodes when they run.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use crate::library::Op;
use crate::{ErrorCode, Graph, LogicError, NodeDescriptor, NodeId, PinType, Value, Variable, can_link, descriptor};

/// The most instructions a compiled graph may hold (pure nodes shared by many blocks are
/// repeated in each, so a hostile graph could otherwise grow quadratically).
pub const MAX_INSTRUCTIONS: usize = 262_144;
/// The most errors one check reports.
pub const MAX_ERRORS: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Src {
    Reg(u32),
    Const(u32),
    SelfObject,
    Unset,
}

/// Where an input's value comes from, and the type it is read as.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Operand {
    pub src: Src,
    pub ty: PinType,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Instr {
    pub op: Op,
    pub node: NodeId,
    /// The node's index in the graph, for per-node state (gates, timers, only-once).
    pub slot: u32,
    /// Which flow input was entered.
    pub entry: u8,
    /// A node without flow pins (evaluated, then the next instruction runs).
    pub pure: bool,
    /// Op-specific: the variable index for graph-variable nodes.
    pub aux: u32,
    /// Data inputs, in descriptor order.
    pub inputs: Vec<Operand>,
    /// Registers of data outputs, in descriptor order.
    pub outputs: Vec<u32>,
    /// Jump targets of flow outputs, in descriptor order (`None`: the flow ends there).
    pub exits: Vec<Option<u32>>,
}

/// What starts flow at an event node.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Trigger {
    Start,
    Step,
    Action(String),
    Key(String),
    Collision,
    Overlap,
    Message(String),
    Timer {
        seconds: f64,
        repeat: bool,
    },
    /// A control on this object was used; empty: any control.
    Use(String),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Entry {
    pub trigger: Trigger,
    pub pc: u32,
}

/// A checked graph, ready to run.
#[derive(Debug, Clone, PartialEq)]
pub struct Program {
    pub(crate) name: String,
    pub(crate) code: Vec<Instr>,
    pub(crate) entries: Vec<Entry>,
    pub(crate) consts: Vec<Value>,
    pub(crate) registers: usize,
    pub(crate) variables: Vec<Variable>,
    pub(crate) slots: usize,
    /// Gates' starting state, by slot.
    pub(crate) gates: Vec<(u32, bool)>,
}

impl Program {
    pub fn name(&self) -> &str {
        &self.name
    }

    /// How many instructions the graph compiled to.
    pub fn len(&self) -> usize {
        self.code.len()
    }

    pub fn is_empty(&self) -> bool {
        self.code.is_empty()
    }

    /// The physical inputs (`key:Space`) the graph's key events listen to.
    pub(crate) fn keys(&self) -> impl Iterator<Item = &str> {
        self.entries.iter().filter_map(|e| match &e.trigger {
            Trigger::Key(k) => Some(k.as_str()),
            _ => None,
        })
    }

    /// A readable listing of the instructions, for debugging and the editor's inspector.
    pub fn disassemble(&self) -> String {
        let mut s = String::new();
        for (pc, i) in self.code.iter().enumerate() {
            let _ = write!(s, "{pc:5}  {:?} node={} entry={}", i.op, i.node.0, i.entry);
            if !i.inputs.is_empty() {
                let _ = write!(s, " in={:?}", i.inputs.iter().map(|o| o.src).collect::<Vec<_>>());
            }
            if !i.outputs.is_empty() {
                let _ = write!(s, " out={:?}", i.outputs);
            }
            if !i.exits.is_empty() {
                let _ = write!(s, " exits={:?}", i.exits);
            }
            s.push('\n');
        }
        s
    }
}

/// Checks a graph; an empty list means it compiles.
pub fn validate(graph: &Graph) -> Vec<LogicError> {
    match compile(graph) {
        Ok(_) => Vec::new(),
        Err(e) => e,
    }
}

struct Checker<'g> {
    graph: &'g Graph,
    descs: Vec<Option<&'static NodeDescriptor>>,
    index: BTreeMap<NodeId, usize>,
    vars: BTreeMap<&'g str, usize>,
    errors: Vec<LogicError>,
}

impl<'g> Checker<'g> {
    fn error(&mut self, code: ErrorCode, node: Option<NodeId>, pin: Option<&str>, message: String) {
        if self.errors.len() < MAX_ERRORS {
            let mut e = LogicError::new(code, node, message);
            if let Some(p) = pin {
                e = e.at_pin(p);
            }
            self.errors.push(e);
        }
    }

    /// The variable a variable node names, if it is declared.
    fn node_var(&self, i: usize) -> Option<usize> {
        let node = self.graph.nodes.get(i)?;
        let name = node.values.get("name").map(Value::as_text).unwrap_or_default();
        self.vars.get(name.as_str()).copied()
    }

    /// A pin's type, with graph-variable nodes typed by their variable.
    fn pin_type(&self, i: usize, pin: &str, output: bool) -> Option<PinType> {
        let d = (*self.descs.get(i)?)?;
        let p = if output { d.output(pin)? } else { d.input(pin)? };
        if p.ty == PinType::Any
            && pin == "value"
            && matches!(d.op, Op::GetVariable | Op::SetVariable)
            && let Some(v) = self.node_var(i).and_then(|v| self.graph.variables.get(v))
        {
            return Some(v.ty);
        }
        Some(p.ty)
    }
}

/// Checks a graph and compiles it, or returns every problem found (up to [`MAX_ERRORS`]).
pub fn compile(graph: &Graph) -> Result<Program, Vec<LogicError>> {
    graph.check_sizes().map_err(|e| vec![e])?;
    let mut c = Checker { graph, descs: Vec::new(), index: BTreeMap::new(), vars: BTreeMap::new(), errors: Vec::new() };

    // nodes
    for (i, n) in graph.nodes.iter().enumerate() {
        if c.index.insert(n.id, i).is_some() {
            c.error(ErrorCode::DuplicateNode, Some(n.id), None, format!("two nodes have the id {}", n.id.0));
        }
        let d = descriptor(&n.kind);
        if d.is_none() {
            c.error(ErrorCode::UnknownKind, Some(n.id), None, format!("node {} has the unknown kind {:?}", n.id.0, n.kind));
        }
        c.descs.push(d);
    }

    // variables
    for (i, v) in graph.variables.iter().enumerate() {
        if v.name.is_empty() {
            c.error(ErrorCode::BadVariable, None, None, format!("variable {} has no name", i + 1));
        } else if c.vars.insert(v.name.as_str(), i).is_some() {
            c.error(ErrorCode::BadVariable, None, None, format!("two variables are named {:?}", v.name));
        }
        if !v.ty.is_data() || v.ty == PinType::Any {
            c.error(ErrorCode::BadVariable, None, None, format!("variable {:?} needs a data type other than any", v.name));
        } else if !v.default.is_none() && !can_link(v.default.pin_type(), v.ty) {
            c.error(
                ErrorCode::TypeMismatch,
                None,
                None,
                format!("variable {:?} is {:?} but its default is {:?}", v.name, v.ty, v.default.pin_type()),
            );
        }
    }

    // typed-in values
    for (i, n) in graph.nodes.iter().enumerate() {
        let Some(d) = c.descs.get(i).copied().flatten() else { continue };
        for (pin, value) in &n.values {
            let Some(p) = d.input(pin).filter(|p| p.ty.is_data()) else {
                c.error(ErrorCode::UnknownPin, Some(n.id), Some(pin), format!("node {} ({}) has no data input {pin:?}", n.id.0, d.kind));
                continue;
            };
            let ty = c.pin_type(i, pin, false).unwrap_or(p.ty);
            if !value.is_none() && !can_link(value.pin_type(), ty) {
                c.error(
                    ErrorCode::TypeMismatch,
                    Some(n.id),
                    Some(pin),
                    format!("node {}: a {:?} value does not fit the {:?} input {pin:?}", n.id.0, value.pin_type(), ty),
                );
            }
            if !p.choices.is_empty() && !p.choices.contains(&value.as_text().as_str()) {
                c.error(
                    ErrorCode::TypeMismatch,
                    Some(n.id),
                    Some(pin),
                    format!("node {}: {:?} is not one of {:?}", n.id.0, value.as_text(), p.choices),
                );
            }
        }
        if matches!(d.op, Op::GetVariable | Op::SetVariable) && n.values.contains_key("name") && c.node_var(i).is_none() {
            let name = n.values.get("name").map(Value::as_text).unwrap_or_default();
            c.error(ErrorCode::UnknownVariable, Some(n.id), Some("name"), format!("node {}: the graph has no variable {name:?}", n.id.0));
        }
    }

    // links
    let mut data_in: BTreeMap<(usize, &str), (usize, &str)> = BTreeMap::new();
    let mut flow_out: BTreeMap<(usize, &str), (usize, &str)> = BTreeMap::new();
    for l in &graph.links {
        let (Some(&fi), Some(&ti)) = (c.index.get(&l.from.node), c.index.get(&l.to.node)) else {
            let missing = if c.index.contains_key(&l.from.node) { l.to.node } else { l.from.node };
            c.error(ErrorCode::UnknownNode, Some(missing), None, format!("a link refers to node {}, which is not in the graph", missing.0));
            continue;
        };
        let (Some(fd), Some(td)) = (c.descs.get(fi).copied().flatten(), c.descs.get(ti).copied().flatten()) else { continue };
        let Some(ft) = c.pin_type(fi, &l.from.pin, true) else {
            let (code, what) =
                if fd.input(&l.from.pin).is_some() { (ErrorCode::WrongDirection, "an input") } else { (ErrorCode::UnknownPin, "not a pin") };
            c.error(
                code,
                Some(l.from.node),
                Some(&l.from.pin),
                format!("a link starts at {:?} of node {}, which is {what}", l.from.pin, l.from.node.0),
            );
            continue;
        };
        let Some(tt) = c.pin_type(ti, &l.to.pin, false) else {
            let (code, what) =
                if td.output(&l.to.pin).is_some() { (ErrorCode::WrongDirection, "an output") } else { (ErrorCode::UnknownPin, "not a pin") };
            c.error(code, Some(l.to.node), Some(&l.to.pin), format!("a link ends at {:?} of node {}, which is {what}", l.to.pin, l.to.node.0));
            continue;
        };
        if !can_link(ft, tt) {
            c.error(
                ErrorCode::TypeMismatch,
                Some(l.to.node),
                Some(&l.to.pin),
                format!("node {}: a {ft:?} output of node {} cannot feed the {tt:?} input {:?}", l.to.node.0, l.from.node.0, l.to.pin),
            );
            continue;
        }
        if td.input(&l.to.pin).is_some_and(|p| p.constant) {
            c.error(
                ErrorCode::LinkedConstant,
                Some(l.to.node),
                Some(&l.to.pin),
                format!("node {}: the input {:?} takes a typed value, not a link", l.to.node.0, l.to.pin),
            );
            continue;
        }
        if ft == PinType::Exec {
            if flow_out.insert((fi, l.from.pin.as_str()), (ti, l.to.pin.as_str())).is_some() {
                c.error(
                    ErrorCode::MultipleLinks,
                    Some(l.from.node),
                    Some(&l.from.pin),
                    format!("node {}: the flow output {:?} has more than one link (use In order to run several things)", l.from.node.0, l.from.pin),
                );
            }
        } else if data_in.insert((ti, l.to.pin.as_str()), (fi, l.from.pin.as_str())).is_some() {
            c.error(
                ErrorCode::MultipleLinks,
                Some(l.to.node),
                Some(&l.to.pin),
                format!("node {}: the input {:?} has more than one link", l.to.node.0, l.to.pin),
            );
        }
    }

    // required inputs
    for (i, n) in graph.nodes.iter().enumerate() {
        let Some(d) = c.descs.get(i).copied().flatten() else { continue };
        for p in d.data_inputs().filter(|p| p.required) {
            let linked = data_in.contains_key(&(i, p.name));
            let typed = n.values.get(p.name).is_some_and(|v| match v {
                Value::None => false,
                Value::Text(t) => !t.trim().is_empty(),
                _ => true,
            });
            if !linked && !typed {
                c.error(
                    ErrorCode::MissingInput,
                    Some(n.id),
                    Some(p.name),
                    format!("node {} ({}): {:?} needs a link or a value", n.id.0, d.title, p.label),
                );
            }
        }
    }

    // data cycles: depth-first over data links, reporting each back edge
    let mut deps: Vec<Vec<usize>> = vec![Vec::new(); graph.nodes.len()];
    for (&(ti, _), &(fi, _)) in &data_in {
        if let Some(d) = deps.get_mut(ti) {
            d.push(fi);
        }
    }
    let mut state = vec![0u8; graph.nodes.len()]; // 0 new, 1 on the path, 2 done
    for start in 0..graph.nodes.len() {
        if state.get(start).copied() != Some(0) {
            continue;
        }
        let mut stack: Vec<(usize, usize)> = vec![(start, 0)];
        if let Some(s) = state.get_mut(start) {
            *s = 1;
        }
        while let Some(&mut (n, ref mut k)) = stack.last_mut() {
            let next = deps.get(n).and_then(|d| d.get(*k)).copied();
            *k += 1;
            match next {
                Some(m) => match state.get(m).copied() {
                    Some(0) => {
                        if let Some(s) = state.get_mut(m) {
                            *s = 1;
                        }
                        stack.push((m, 0));
                    }
                    Some(1) => {
                        let id = graph.nodes.get(m).map(|x| x.id);
                        c.error(ErrorCode::DataCycle, id, None, format!("node {}: its data links feed back into themselves", id.map_or(0, |x| x.0)));
                    }
                    _ => {}
                },
                None => {
                    if let Some(s) = state.get_mut(n) {
                        *s = 2;
                    }
                    stack.pop();
                }
            }
        }
    }

    if !c.errors.is_empty() {
        return Err(c.errors);
    }
    emit(&c, &data_in, &flow_out).map_err(|e| vec![e])
}

fn emit(
    c: &Checker,
    data_in: &BTreeMap<(usize, &str), (usize, &str)>,
    flow_out: &BTreeMap<(usize, &str), (usize, &str)>,
) -> Result<Program, LogicError> {
    let graph = c.graph;
    let too_large = || LogicError::new(ErrorCode::TooLarge, None, format!("the graph compiles to more than {MAX_INSTRUCTIONS} instructions"));

    // registers for every data output
    let mut regs: BTreeMap<(usize, &str), u32> = BTreeMap::new();
    for (i, d) in c.descs.iter().enumerate() {
        for p in d.iter().flat_map(|d| d.data_outputs()) {
            let r = u32::try_from(regs.len()).map_err(|_| too_large())?;
            regs.insert((i, p.name), r);
        }
    }

    let mut consts: Vec<Value> = Vec::new();
    let mut code: Vec<Instr> = Vec::new();
    let mut blocks: BTreeMap<(usize, &str), u32> = BTreeMap::new();
    let mut entries = Vec::new();
    let mut gates = Vec::new();
    // flow exits to patch once every block has an address: (pc, exit index, target)
    let mut patches: Vec<(usize, usize, (usize, &str))> = Vec::new();

    let instr = |i: usize, d: &'static NodeDescriptor, entry: u8, consts: &mut Vec<Value>| -> Result<Instr, LogicError> {
        let node = graph.nodes.get(i).ok_or_else(too_large)?;
        let mut inputs = Vec::new();
        for p in d.data_inputs() {
            let ty = c.pin_type(i, p.name, false).unwrap_or(p.ty);
            let src = if let Some(from) = data_in.get(&(i, p.name)) {
                Src::Reg(regs.get(from).copied().ok_or_else(too_large)?)
            } else if let Some(v) = node.values.get(p.name).filter(|v| !v.is_none()) {
                consts.push(v.clone());
                Src::Const(u32::try_from(consts.len() - 1).map_err(|_| too_large())?)
            } else if p.self_default {
                Src::SelfObject
            } else if p.default.is_none() {
                Src::Unset
            } else {
                consts.push(p.default.clone());
                Src::Const(u32::try_from(consts.len() - 1).map_err(|_| too_large())?)
            };
            inputs.push(Operand { src, ty });
        }
        let outputs = d.data_outputs().map(|p| regs.get(&(i, p.name)).copied().unwrap_or(0)).collect();
        let exits = d.exec_outputs().map(|_| None).collect();
        let aux = c.node_var(i).and_then(|v| u32::try_from(v).ok()).unwrap_or(0);
        Ok(Instr { op: d.op, pure: d.pure, node: node.id, slot: u32::try_from(i).map_err(|_| too_large())?, entry, aux, inputs, outputs, exits })
    };

    for (i, n) in graph.nodes.iter().enumerate() {
        let Some(d) = c.descs.get(i).copied().flatten() else { continue };
        if d.pure {
            continue;
        }
        if d.op == Op::Gate {
            let open = n.values.get("start_open").is_none_or(Value::as_bool);
            gates.push((u32::try_from(i).map_err(|_| too_large())?, open));
        }
        let entry_pins: Vec<Option<&str>> = if d.event { vec![None] } else { d.exec_inputs().map(|p| Some(p.name)).collect() };
        for (e, pin) in entry_pins.into_iter().enumerate() {
            let start = u32::try_from(code.len()).map_err(|_| too_large())?;
            // pure dependencies, depth-first post-order (the graph has no data cycles)
            let mut order: Vec<usize> = Vec::new();
            let mut seen: BTreeSet<usize> = BTreeSet::new();
            let mut stack: Vec<(usize, bool)> = d.data_inputs().filter_map(|p| data_in.get(&(i, p.name)).map(|s| (s.0, false))).collect();
            stack.reverse();
            while let Some((m, expanded)) = stack.pop() {
                let Some(md) = c.descs.get(m).copied().flatten() else { continue };
                if !md.pure {
                    continue;
                }
                if expanded {
                    order.push(m);
                    if code.len() + order.len() > MAX_INSTRUCTIONS {
                        return Err(too_large());
                    }
                    continue;
                }
                if !seen.insert(m) {
                    continue;
                }
                stack.push((m, true));
                for p in md.data_inputs() {
                    if let Some(s) = data_in.get(&(m, p.name))
                        && !seen.contains(&s.0)
                    {
                        stack.push((s.0, false));
                    }
                }
            }
            for m in order {
                let Some(md) = c.descs.get(m).copied().flatten() else { continue };
                let ins = instr(m, md, 0, &mut consts)?;
                code.push(ins);
            }
            let entry = u8::try_from(e).unwrap_or(0);
            let ins = instr(i, d, entry, &mut consts)?;
            let pc = code.len();
            for (k, p) in d.exec_outputs().enumerate() {
                if let Some(t) = flow_out.get(&(i, p.name)) {
                    patches.push((pc, k, *t));
                }
            }
            code.push(ins);
            if code.len() > MAX_INSTRUCTIONS {
                return Err(too_large());
            }
            match pin {
                Some(p) => {
                    blocks.insert((i, p), start);
                }
                None => {
                    let text = |name: &str| n.values.get(name).map(Value::as_text).unwrap_or_default();
                    let trigger = match d.op {
                        Op::OnStart => Trigger::Start,
                        Op::OnStep => Trigger::Step,
                        Op::OnActionPressed => Trigger::Action(text("action")),
                        Op::OnKeyPressed => Trigger::Key(text("key")),
                        Op::OnCollision => Trigger::Collision,
                        Op::OnTrigger => Trigger::Overlap,
                        Op::OnMessage => Trigger::Message(text("name")),
                        Op::OnUse => Trigger::Use(text("control")),
                        Op::OnTimer => Trigger::Timer {
                            seconds: n.values.get("seconds").map_or(1.0, Value::as_number),
                            repeat: n.values.get("repeat").is_none_or(Value::as_bool),
                        },
                        _ => continue,
                    };
                    entries.push(Entry { trigger, pc: u32::try_from(pc).map_err(|_| too_large())? });
                }
            }
        }
    }
    for (pc, k, target) in patches {
        let to = blocks.get(&target).copied();
        if let Some(slot) = code.get_mut(pc).and_then(|i| i.exits.get_mut(k)) {
            *slot = to;
        }
    }
    Ok(Program {
        name: graph.name.clone(),
        code,
        entries,
        consts,
        registers: regs.len(),
        variables: graph.variables.clone(),
        slots: graph.nodes.len(),
        gates,
    })
}
