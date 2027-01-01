//! What the Logic Graph canvas draws: node descriptors (title, category, pins with a type and a
//! colour role) gathered in a [`NodeLibrary`], and a [`GraphDoc`] of placed nodes and links.
//!
//! The model is generic: the library and the graph can be read from the Logic Graphs crate's JSON
//! (`game_logic::library_json()` and a graph file) with [`NodeLibrary::from_logic_json`] and
//! [`GraphDoc::from_logic_json`], or built in code by any other node system (shader graphs).
use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The most nodes and links a graph the canvas draws may hold (the Logic Graphs' own caps).
pub const MAX_NODES: usize = 4096;
pub const MAX_LINKS: usize = 16384;
/// The most node kinds a library may describe, and pins a node may have.
pub const MAX_KINDS: usize = 4096;
pub const MAX_PINS: usize = 64;

/// Which theme colour a pin and its links are drawn in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ColorRole {
    /// Flow (execution order).
    Flow,
    Bool,
    Number,
    Vector,
    Text,
    Object,
    /// Any data type.
    #[default]
    Any,
    /// Colours, textures and other types a node system defines.
    Other,
}

impl ColorRole {
    /// The usual role of a pin type's name (`exec`, `number`, `vector`…).
    pub fn for_type(ty: &str) -> ColorRole {
        match ty {
            "exec" | "flow" => ColorRole::Flow,
            "bool" => ColorRole::Bool,
            "number" | "float" | "int" => ColorRole::Number,
            "vector" | "vec2" | "vec3" | "vec4" => ColorRole::Vector,
            "text" | "string" => ColorRole::Text,
            "object" => ColorRole::Object,
            "any" => ColorRole::Any,
            _ => ColorRole::Other,
        }
    }
}

/// One pin of a node kind.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PinDesc {
    /// The stable name saved in links.
    pub name: String,
    /// The label drawn beside the pin (may be empty).
    pub label: String,
    /// The pin's type name (`exec`, `number`…), compared by [`NodeLibrary::can_link`].
    pub ty: String,
    pub role: ColorRole,
    /// Takes a typed value, never a link.
    #[serde(default)]
    pub constant: bool,
}

impl PinDesc {
    pub fn new(name: &str, ty: &str) -> PinDesc {
        PinDesc { name: name.into(), label: name.into(), ty: ty.into(), role: ColorRole::for_type(ty), constant: false }
    }
}

/// One node kind, as the canvas and the palette draw it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeDesc {
    /// The stable kind saved in graphs (`flow.branch`).
    pub kind: String,
    pub title: String,
    /// The palette group (`events`, `maths`).
    pub category: String,
    /// One or two sentences for the palette.
    #[serde(default)]
    pub help: String,
    pub inputs: Vec<PinDesc>,
    pub outputs: Vec<PinDesc>,
    /// Starts flow (drawn with an accent header).
    #[serde(default)]
    pub event: bool,
}

impl NodeDesc {
    pub fn input(&self, name: &str) -> Option<&PinDesc> {
        self.inputs.iter().find(|p| p.name == name)
    }

    pub fn output(&self, name: &str) -> Option<&PinDesc> {
        self.outputs.iter().find(|p| p.name == name)
    }
}

/// Why a library or graph could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelError(pub String);

impl std::fmt::Display for ModelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ModelError {}

/// Every node kind a graph may use, and which pin types may be linked.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeLibrary {
    pub nodes: Vec<NodeDesc>,
    /// The flow type's name (`exec`).
    pub flow_type: String,
    /// The type that links to and from every data type (`any`).
    pub any_type: String,
    /// Links allowed between different types, `(from, to)`.
    pub conversions: BTreeSet<(String, String)>,
}

impl Default for NodeLibrary {
    fn default() -> Self {
        NodeLibrary { nodes: Vec::new(), flow_type: "exec".into(), any_type: "any".into(), conversions: BTreeSet::new() }
    }
}

impl NodeLibrary {
    pub fn get(&self, kind: &str) -> Option<&NodeDesc> {
        self.nodes.iter().find(|n| n.kind == kind)
    }

    /// Whether an output of type `from` may be linked to an input of type `to`.
    pub fn can_link(&self, from: &str, to: &str) -> bool {
        let flow = |t: &str| t == self.flow_type;
        if flow(from) || flow(to) {
            return flow(from) && flow(to);
        }
        from == to || from == self.any_type || to == self.any_type || self.conversions.contains(&(from.to_owned(), to.to_owned()))
    }

    /// The categories in the order their first node appears.
    pub fn categories(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for n in &self.nodes {
            if !out.contains(&n.category.as_str()) {
                out.push(&n.category);
            }
        }
        out
    }

    /// Reads the Logic Graphs' library JSON (`{"format", "pin_types", "conversions", "nodes"}`).
    pub fn from_logic_json(json: &Value) -> Result<NodeLibrary, ModelError> {
        let nodes = json.get("nodes").and_then(Value::as_array).ok_or_else(|| ModelError("the library has no \"nodes\" list".into()))?;
        if nodes.len() > MAX_KINDS {
            return Err(ModelError(format!("the library describes more than {MAX_KINDS} kinds")));
        }
        let text = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
        let pins = |v: &Value, key: &str| -> Result<Vec<PinDesc>, ModelError> {
            let list = v.get(key).and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
            if list.len() > MAX_PINS {
                return Err(ModelError(format!("a node has more than {MAX_PINS} pins")));
            }
            Ok(list
                .iter()
                .map(|p| {
                    let ty = text(p, "type");
                    PinDesc {
                        name: text(p, "name"),
                        label: text(p, "label"),
                        role: ColorRole::for_type(&ty),
                        ty,
                        constant: p.get("constant").and_then(Value::as_bool).unwrap_or(false),
                    }
                })
                .collect())
        };
        let mut lib = NodeLibrary::default();
        for n in nodes {
            let kind = text(n, "kind");
            if kind.is_empty() {
                return Err(ModelError("a node kind has no name".into()));
            }
            lib.nodes.push(NodeDesc {
                title: text(n, "title"),
                category: text(n, "category"),
                help: text(n, "help"),
                inputs: pins(n, "inputs")?,
                outputs: pins(n, "outputs")?,
                event: n.get("event").and_then(Value::as_bool).unwrap_or(false),
                kind,
            });
        }
        if let Some(conv) = json.get("conversions").and_then(Value::as_array) {
            for pair in conv.iter().take(1024) {
                if let (Some(a), Some(b)) = (pair.get(0).and_then(Value::as_str), pair.get(1).and_then(Value::as_str)) {
                    lib.conversions.insert((a.to_owned(), b.to_owned()));
                }
            }
        }
        Ok(lib)
    }
}

/// A pin of a placed node.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PinRef {
    pub node: u32,
    pub pin: String,
}

impl PinRef {
    pub fn new(node: u32, pin: &str) -> PinRef {
        PinRef { node, pin: pin.into() }
    }
}

/// A link from an output pin to an input pin.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct GraphLink {
    pub from: PinRef,
    pub to: PinRef,
}

/// A node placed on the canvas.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphNode {
    pub id: u32,
    pub kind: String,
    /// Top-left corner in graph units.
    pub position: [f32; 2],
    #[serde(default)]
    pub comment: String,
}

/// The nodes and links the canvas draws.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct GraphDoc {
    /// The graph's name, which the canvas's intents carry.
    pub name: String,
    pub nodes: Vec<GraphNode>,
    pub links: Vec<GraphLink>,
}

impl GraphDoc {
    pub fn node(&self, id: u32) -> Option<&GraphNode> {
        self.nodes.iter().find(|n| n.id == id)
    }

    /// Reads a Logic Graph file (`{"name", "nodes": [{id, kind, position}], "links": [{from, to}]}`).
    pub fn from_logic_json(json: &Value) -> Result<GraphDoc, ModelError> {
        let nodes = json.get("nodes").and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
        let links = json.get("links").and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
        if nodes.len() > MAX_NODES || links.len() > MAX_LINKS {
            return Err(ModelError(format!("the graph holds more than {MAX_NODES} nodes or {MAX_LINKS} links")));
        }
        let mut doc = GraphDoc { name: json.get("name").and_then(Value::as_str).unwrap_or_default().to_owned(), ..GraphDoc::default() };
        for n in nodes {
            let id = n.get("id").and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok()).ok_or_else(|| ModelError("a node has no id".into()))?;
            let pos = n.get("position").and_then(Value::as_array);
            let coord =
                |i: usize| pos.and_then(|p| p.get(i)).and_then(Value::as_f64).filter(|v| v.is_finite()).unwrap_or(0.0).clamp(-1e6, 1e6) as f32;
            doc.nodes.push(GraphNode {
                id,
                kind: n.get("kind").and_then(Value::as_str).unwrap_or_default().to_owned(),
                position: [coord(0), coord(1)],
                comment: n.get("comment").and_then(Value::as_str).unwrap_or_default().to_owned(),
            });
        }
        let pin = |v: Option<&Value>| -> Option<PinRef> {
            let v = v?;
            Some(PinRef { node: u32::try_from(v.get("node")?.as_u64()?).ok()?, pin: v.get("pin")?.as_str()?.to_owned() })
        };
        for l in links {
            if let (Some(from), Some(to)) = (pin(l.get("from")), pin(l.get("to"))) {
                doc.links.push(GraphLink { from, to });
            }
        }
        Ok(doc)
    }
}
