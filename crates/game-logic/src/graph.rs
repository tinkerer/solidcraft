//! The saved form of a Logic Graph (`graphs/<name>.json`) and the edits the editor canvas makes.
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{ErrorCode, LogicError, PinType, Value, can_link, descriptor};

/// A node's id, unique within its graph and stable across saves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct NodeId(pub u32);

/// One end of a link: a node and one of its pins, by name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PinRef {
    pub node: NodeId,
    pub pin: String,
}

impl PinRef {
    pub fn new(node: NodeId, pin: impl Into<String>) -> Self {
        PinRef { node, pin: pin.into() }
    }
}

/// A node placed on the canvas.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub id: NodeId,
    /// The node kind, a name from the library (`flow.branch`).
    pub kind: String,
    /// Where the node sits on the editor canvas, in canvas units.
    #[serde(default)]
    pub position: [f32; 2],
    /// Values typed into unlinked inputs, by pin name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub values: BTreeMap<String, Value>,
    /// A note the author keeps on the node.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub comment: String,
}

/// Flow from an output `exec` pin to an input `exec` pin, or a value from an output data pin to
/// an input data pin.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Link {
    pub from: PinRef,
    pub to: PinRef,
}

/// A value each object running the graph keeps between steps (score, health, state).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Variable {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: PinType,
    /// The starting value; a behaviour property of the same name on the object overrides it.
    #[serde(default)]
    pub default: Value,
}

/// A Logic Graph: nodes, the links between their pins and the graph's variables.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Graph {
    pub format: String,
    pub name: String,
    pub nodes: Vec<Node>,
    pub links: Vec<Link>,
    pub variables: Vec<Variable>,
}

impl Default for Graph {
    fn default() -> Self {
        Graph { format: crate::FORMAT.to_owned(), name: String::new(), nodes: Vec::new(), links: Vec::new(), variables: Vec::new() }
    }
}

/// The most nodes one graph may hold.
pub const MAX_NODES: usize = 4096;
/// The most links one graph may hold.
pub const MAX_LINKS: usize = 16_384;
/// The most variables one graph may declare.
pub const MAX_VARIABLES: usize = 256;
/// The largest graph file read, in bytes.
pub const MAX_FILE_BYTES: usize = 8 * 1024 * 1024;

fn err(code: ErrorCode, node: Option<NodeId>, pin: Option<&str>, message: String) -> LogicError {
    LogicError { code, node, pin: pin.map(str::to_owned), message }
}

impl Graph {
    pub fn new(name: impl Into<String>) -> Self {
        Graph { name: name.into(), ..Graph::default() }
    }

    /// Reads a graph file, checking its size and format tag (its contents are checked by
    /// [`crate::compile`]).
    pub fn from_json(text: &str) -> Result<Graph, LogicError> {
        if text.len() > MAX_FILE_BYTES {
            return Err(err(ErrorCode::TooLarge, None, None, format!("the graph file is larger than {MAX_FILE_BYTES} bytes")));
        }
        let g: Graph =
            serde_json::from_str(text).map_err(|e| err(ErrorCode::BadFile, None, None, format!("the graph file could not be read: {e}")))?;
        if g.format != crate::FORMAT {
            return Err(err(ErrorCode::BadFile, None, None, format!("format {:?}, expected {:?}", g.format, crate::FORMAT)));
        }
        g.check_sizes()?;
        Ok(g)
    }

    pub fn to_json(&self) -> Result<String, LogicError> {
        serde_json::to_string_pretty(self).map_err(|e| err(ErrorCode::BadFile, None, None, e.to_string()))
    }

    pub(crate) fn check_sizes(&self) -> Result<(), LogicError> {
        let too = |what: &str, max: usize| err(ErrorCode::TooLarge, None, None, format!("the graph has more than {max} {what}"));
        if self.nodes.len() > MAX_NODES {
            return Err(too("nodes", MAX_NODES));
        }
        if self.links.len() > MAX_LINKS {
            return Err(too("links", MAX_LINKS));
        }
        if self.variables.len() > MAX_VARIABLES {
            return Err(too("variables", MAX_VARIABLES));
        }
        Ok(())
    }

    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }

    pub fn node_mut(&mut self, id: NodeId) -> Option<&mut Node> {
        self.nodes.iter_mut().find(|n| n.id == id)
    }

    pub fn variable(&self, name: &str) -> Option<&Variable> {
        self.variables.iter().find(|v| v.name == name)
    }

    /// An id no node uses yet.
    pub fn next_id(&self) -> NodeId {
        NodeId(self.nodes.iter().map(|n| n.id.0).max().map_or(1, |m| m.saturating_add(1)))
    }

    /// Places a node of a library kind; returns its id.
    pub fn add_node(&mut self, kind: &str, position: [f32; 2]) -> Result<NodeId, LogicError> {
        if descriptor(kind).is_none() {
            return Err(err(ErrorCode::UnknownKind, None, None, format!("there is no node kind {kind:?}")));
        }
        if self.nodes.len() >= MAX_NODES {
            return Err(err(ErrorCode::TooLarge, None, None, format!("the graph has {MAX_NODES} nodes already")));
        }
        let id = self.next_id();
        let position = position.map(|v| if v.is_finite() { v } else { 0.0 });
        self.nodes.push(Node { id, kind: kind.to_owned(), position, values: BTreeMap::new(), comment: String::new() });
        Ok(id)
    }

    /// Removes a node and every link to or from it.
    pub fn remove_node(&mut self, id: NodeId) -> Result<(), LogicError> {
        if self.node(id).is_none() {
            return Err(err(ErrorCode::UnknownNode, Some(id), None, format!("there is no node {}", id.0)));
        }
        self.nodes.retain(|n| n.id != id);
        self.links.retain(|l| l.from.node != id && l.to.node != id);
        Ok(())
    }

    /// Types a value into an unlinked input.
    pub fn set_value(&mut self, id: NodeId, pin: &str, value: Value) -> Result<(), LogicError> {
        let ty = self.pin_type(id, pin, false)?;
        if !value.is_none() && !can_link(value.pin_type(), ty) {
            return Err(err(
                ErrorCode::TypeMismatch,
                Some(id),
                Some(pin),
                format!("a {:?} value does not fit the {:?} pin {pin:?}", value.pin_type(), ty),
            ));
        }
        if let Some(n) = self.node_mut(id) {
            n.values.insert(pin.to_owned(), value);
        }
        Ok(())
    }

    /// The type of a node's pin (`output` picks the side), with variable nodes typed by their
    /// variable.
    pub fn pin_type(&self, id: NodeId, pin: &str, output: bool) -> Result<PinType, LogicError> {
        let node = self.node(id).ok_or_else(|| err(ErrorCode::UnknownNode, Some(id), None, format!("there is no node {}", id.0)))?;
        let d = descriptor(&node.kind)
            .ok_or_else(|| err(ErrorCode::UnknownKind, Some(id), None, format!("node {} has the unknown kind {:?}", id.0, node.kind)))?;
        let p = if output { d.output(pin) } else { d.input(pin) };
        let p = p.ok_or_else(|| {
            let side = if output { "output" } else { "input" };
            err(ErrorCode::UnknownPin, Some(id), Some(pin), format!("node {} ({}) has no {side} {pin:?}", id.0, d.kind))
        })?;
        if p.ty == PinType::Any && pin == "value" && matches!(d.kind, "variable.get" | "variable.set") {
            let name = node.values.get("name").map(Value::as_text).unwrap_or_default();
            if let Some(v) = self.variable(&name) {
                return Ok(v.ty);
            }
        }
        Ok(p.ty)
    }

    /// Links an output pin to an input pin after checking both ends and their types. Linking a
    /// data input or a flow output that is already linked replaces the old link.
    pub fn connect(&mut self, from: PinRef, to: PinRef) -> Result<(), LogicError> {
        let ft = self.pin_type(from.node, &from.pin, true)?;
        let tt = self.pin_type(to.node, &to.pin, false)?;
        if !can_link(ft, tt) {
            return Err(err(
                ErrorCode::TypeMismatch,
                Some(to.node),
                Some(&to.pin),
                format!("a {ft:?} output cannot feed the {tt:?} input {:?} of node {}", to.pin, to.node.0),
            ));
        }
        let constant = self.node(to.node).and_then(|n| descriptor(&n.kind)).and_then(|d| d.input(&to.pin)).is_some_and(|p| p.constant);
        if constant {
            return Err(err(
                ErrorCode::LinkedConstant,
                Some(to.node),
                Some(&to.pin),
                format!("the input {:?} of node {} takes a typed value, not a link", to.pin, to.node.0),
            ));
        }
        if self.links.len() >= MAX_LINKS {
            return Err(err(ErrorCode::TooLarge, None, None, format!("the graph has {MAX_LINKS} links already")));
        }
        if ft == PinType::Exec {
            self.links.retain(|l| l.from != from);
        } else {
            self.links.retain(|l| l.to != to);
        }
        self.links.push(Link { from, to });
        Ok(())
    }

    /// Removes the link between two pins, if there is one.
    pub fn disconnect(&mut self, from: &PinRef, to: &PinRef) -> bool {
        let before = self.links.len();
        self.links.retain(|l| !(&l.from == from && &l.to == to));
        self.links.len() != before
    }

    /// Declares a graph variable (or changes the type and default of an existing one).
    pub fn set_variable(&mut self, name: &str, ty: PinType, default: Value) -> Result<(), LogicError> {
        if name.is_empty() || name.len() > 256 {
            return Err(err(ErrorCode::BadVariable, None, None, "a variable needs a name of 1 to 256 bytes".to_owned()));
        }
        if !ty.is_data() || ty == PinType::Any {
            return Err(err(ErrorCode::BadVariable, None, None, format!("variable {name:?} needs a data type other than any")));
        }
        let default = if default.is_none() { ty.zero() } else { default.coerce(ty) };
        if let Some(v) = self.variables.iter_mut().find(|v| v.name == name) {
            v.ty = ty;
            v.default = default;
        } else {
            if self.variables.len() >= MAX_VARIABLES {
                return Err(err(ErrorCode::TooLarge, None, None, format!("the graph has {MAX_VARIABLES} variables already")));
            }
            self.variables.push(Variable { name: name.to_owned(), ty, default });
        }
        Ok(())
    }
}

/// The path of a graph in a game folder: `graphs/<name>.json`.
pub fn graph_path(name: &str) -> String {
    format!("graphs/{name}.json")
}

/// The graph name a behaviour refers to, whether written as `spinner`, `spinner.json` or
/// `graphs/spinner.json`.
pub fn graph_name(reference: &str) -> &str {
    let r = reference.trim();
    let r = r.strip_prefix("graphs/").unwrap_or(r);
    r.strip_suffix(".json").unwrap_or(r)
}
