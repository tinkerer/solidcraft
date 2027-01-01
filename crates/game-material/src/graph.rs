//! Shader graphs: small node graphs compiled to the WGSL `sc_material` function.
//!
//! A graph is a list of nodes. Each node has an `id`, an `op` and `inputs`: a map from input
//! pin to a link, which is another node's id (`"tex"`), an id with a swizzle (`"tex.rgb"`,
//! `"uv.x"`), a number (`0.5`) or a vector (`[1, 0, 0]`). Exactly one node has op `output`; its
//! pins (`base_color`, `alpha`, `metallic`, `roughness`, `normal`, `emission`, `occlusion`,
//! `clearcoat`, `clearcoat_roughness`) are all optional, and unconnected ones keep the
//! material's PBR surface values.
//!
//! Types are `float`, `vec2`, `vec3` and `vec4`. A float widens to any vector (all components
//! equal); a vector narrows to a shorter one (its first components); any other mismatch is an
//! error on the node. Maths ops are generic: their result has the widest type of their inputs.
//!
//! Every error names the node it is about, including WGSL problems naga finds in the code a
//! node produced.
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use crate::wgsl::{HELPERS, binding_declarations, check_material_code};
use crate::{MaterialError, PbrSurface, Result, TextureRef, WgslLocation};

/// The most nodes in a graph.
pub const MAX_NODES: usize = 512;
/// The longest node id.
pub const MAX_ID: usize = 64;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ShaderGraph {
    pub nodes: Vec<GraphNode>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphNode {
    /// Letters, digits, `_` and `-`; unique in the graph.
    pub id: String,
    #[serde(flatten)]
    pub op: NodeOp,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub inputs: BTreeMap<String, Link>,
    /// Where the node sits on the editor canvas.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<[f32; 2]>,
}

impl GraphNode {
    pub fn new(id: &str, op: NodeOp) -> Self {
        GraphNode { id: id.into(), op, inputs: BTreeMap::new(), position: None }
    }

    /// Connects input `pin` (builder style).
    pub fn with(mut self, pin: &str, link: impl Into<Link>) -> Self {
        self.inputs.insert(pin.into(), link.into());
        self
    }
}

/// What feeds a pin.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Link {
    /// `"node"` or `"node.swizzle"` (`xyzw` or `rgba`, 1 to 4 letters).
    Node(String),
    Float(f32),
    Vector(Vec<f32>),
}

impl From<&str> for Link {
    fn from(s: &str) -> Self {
        Link::Node(s.into())
    }
}
impl From<f32> for Link {
    fn from(v: f32) -> Self {
        Link::Float(v)
    }
}
impl<const N: usize> From<[f32; N]> for Link {
    fn from(v: [f32; N]) -> Self {
        Link::Vector(v.to_vec())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum NodeOp {
    // Surface inputs.
    /// vec2: the mesh's UV.
    Uv,
    /// vec3: world-space unit normal.
    Normal,
    /// vec3: world-space position (metres).
    WorldPosition,
    /// vec3: unit vector from the surface to the eye.
    ViewDir,
    /// float: seconds since play started.
    Time,
    /// vec4: vertex colour.
    VertexColor,
    /// A constant of 1 to 4 components.
    Constant {
        value: Vec<f32>,
    },
    /// vec4: a texture of the material's texture set, sampled at pin `uv` (default: the mesh UV).
    Texture {
        texture: String,
    },
    // Maths: generic over float and vectors.
    Add,
    Subtract,
    Multiply,
    Divide,
    Min,
    Max,
    Pow,
    /// 0 where `x` < `edge`, else 1.
    Step,
    Negate,
    OneMinus,
    Abs,
    Floor,
    Fract,
    Sqrt,
    Sin,
    Cos,
    /// Clamp to 0..1.
    Saturate,
    /// `a` to `b` by `t`.
    Mix,
    Clamp,
    Smoothstep,
    // Vector maths.
    /// float.
    Dot,
    /// vec3.
    Cross,
    Normalize,
    /// float.
    Length,
    /// float.
    Distance,
    /// A vector from floats `x`, `y` and optional `z`, `w`.
    Combine,
    // Patterns and surface helpers.
    /// float 0 or 1: a checkerboard of `scale` squares per UV unit.
    Checker,
    /// float 0..1: value noise, `scale` features per UV unit.
    Noise,
    /// float 0..1: four octaves of value noise.
    Fbm,
    /// vec2: `uv` scaled, rotated (radians) and offset.
    UvTransform,
    /// vec3: the surface normal bent by a tangent-space normal-map colour (`color`, 0..1).
    NormalMap,
    /// float: how grazing the view is, `(1 − n·v)^power`.
    Fresnel,
    /// The material's outputs.
    Output,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ValueType {
    Float = 1,
    Vec2 = 2,
    Vec3 = 3,
    Vec4 = 4,
}

impl ValueType {
    fn of_len(n: usize) -> Option<ValueType> {
        match n {
            1 => Some(ValueType::Float),
            2 => Some(ValueType::Vec2),
            3 => Some(ValueType::Vec3),
            4 => Some(ValueType::Vec4),
            _ => None,
        }
    }
    fn len(self) -> usize {
        self as usize
    }
    pub fn wgsl(self) -> &'static str {
        match self {
            ValueType::Float => "f32",
            ValueType::Vec2 => "vec2<f32>",
            ValueType::Vec3 => "vec3<f32>",
            ValueType::Vec4 => "vec4<f32>",
        }
    }
}

/// A pin's type: fixed, or shared with the node's other generic pins.
#[derive(Clone, Copy)]
enum Pin {
    Gen,
    Is(ValueType),
}

/// What an unconnected pin gets.
#[derive(Clone, Copy)]
enum PinDefault {
    None,
    Num(f32),
    Vec2(f32, f32),
    Expr(&'static str, ValueType),
}

use Pin::{Gen, Is};
use PinDefault as D;
use ValueType::{Float as F, Vec2 as V2, Vec3 as V3, Vec4 as V4};

const UV: PinDefault = D::Expr("input.uv", V2);

/// Input pins of an op: name, type and default.
fn pins(op: &NodeOp) -> &'static [(&'static str, Pin, PinDefault)] {
    match op {
        NodeOp::Uv | NodeOp::Normal | NodeOp::WorldPosition | NodeOp::ViewDir | NodeOp::Time | NodeOp::VertexColor | NodeOp::Constant { .. } => &[],
        NodeOp::Texture { .. } => &[("uv", Is(V2), UV)],
        NodeOp::Add | NodeOp::Subtract => &[("a", Gen, D::Num(0.0)), ("b", Gen, D::Num(0.0))],
        NodeOp::Multiply | NodeOp::Divide => &[("a", Gen, D::Num(1.0)), ("b", Gen, D::Num(1.0))],
        NodeOp::Min | NodeOp::Max => &[("a", Gen, D::None), ("b", Gen, D::None)],
        NodeOp::Pow => &[("a", Gen, D::None), ("b", Gen, D::Num(1.0))],
        NodeOp::Step => &[("edge", Gen, D::Num(0.5)), ("x", Gen, D::None)],
        NodeOp::Negate
        | NodeOp::OneMinus
        | NodeOp::Abs
        | NodeOp::Floor
        | NodeOp::Fract
        | NodeOp::Sqrt
        | NodeOp::Sin
        | NodeOp::Cos
        | NodeOp::Saturate
        | NodeOp::Normalize
        | NodeOp::Length => &[("x", Gen, D::None)],
        NodeOp::Mix => &[("a", Gen, D::Num(0.0)), ("b", Gen, D::Num(1.0)), ("t", Gen, D::Num(0.5))],
        NodeOp::Clamp => &[("x", Gen, D::None), ("lo", Gen, D::Num(0.0)), ("hi", Gen, D::Num(1.0))],
        NodeOp::Smoothstep => &[("lo", Gen, D::Num(0.0)), ("hi", Gen, D::Num(1.0)), ("x", Gen, D::None)],
        NodeOp::Dot | NodeOp::Distance => &[("a", Gen, D::None), ("b", Gen, D::None)],
        NodeOp::Cross => &[("a", Is(V3), D::None), ("b", Is(V3), D::None)],
        NodeOp::Combine => &[("x", Is(F), D::Num(0.0)), ("y", Is(F), D::Num(0.0)), ("z", Is(F), D::None), ("w", Is(F), D::None)],
        NodeOp::Checker | NodeOp::Noise | NodeOp::Fbm => &[("uv", Is(V2), UV), ("scale", Is(F), D::Num(8.0))],
        NodeOp::UvTransform => {
            &[("uv", Is(V2), UV), ("scale", Is(V2), D::Vec2(1.0, 1.0)), ("offset", Is(V2), D::Vec2(0.0, 0.0)), ("rotation", Is(F), D::Num(0.0))]
        }
        NodeOp::NormalMap => &[("color", Is(V3), D::None), ("strength", Is(F), D::Num(1.0)), ("uv", Is(V2), UV)],
        NodeOp::Fresnel => &[("power", Is(F), D::Num(5.0)), ("normal", Is(V3), D::Expr("input.normal", V3))],
        NodeOp::Output => OUTPUT_PINS,
    }
}

const OUTPUT_PINS: &[(&str, Pin, PinDefault)] = &[
    ("base_color", Is(V3), D::None),
    ("alpha", Is(F), D::None),
    ("metallic", Is(F), D::None),
    ("roughness", Is(F), D::None),
    ("normal", Is(V3), D::None),
    ("emission", Is(V3), D::None),
    ("occlusion", Is(F), D::None),
    ("clearcoat", Is(F), D::None),
    ("clearcoat_roughness", Is(F), D::None),
];

/// A WGSL float literal (finite numbers only; callers check).
fn lit(v: f32) -> String {
    let s = format!("{v:?}");
    if s.contains('.') || s.contains('e') || s.contains("inf") || s.contains("NaN") { s } else { format!("{s}.0") }
}

fn vec_lit(vs: &[f32]) -> String {
    match vs {
        [x] => lit(*x),
        _ => format!("vec{}<f32>({})", vs.len(), vs.iter().map(|v| lit(*v)).collect::<Vec<_>>().join(", ")),
    }
}

/// Converts `expr` of type `from` to `to`, or says why it cannot.
fn coerce(expr: &str, from: ValueType, to: ValueType) -> std::result::Result<String, String> {
    use std::cmp::Ordering::*;
    match (from.len().cmp(&to.len()), from) {
        (Equal, _) => Ok(expr.to_string()),
        (Less, ValueType::Float) => Ok(format!("{}({expr})", to.wgsl())),
        (Greater, _) if to != ValueType::Float => Ok(format!("({expr}).{}", &"xyzw"[..to.len()])),
        _ => Err(format!("cannot use a {} where a {} is needed (pick components with a swizzle such as \".x\")", name(from), name(to))),
    }
}

fn name(t: ValueType) -> &'static str {
    match t {
        ValueType::Float => "float",
        ValueType::Vec2 => "vec2",
        ValueType::Vec3 => "vec3",
        ValueType::Vec4 => "vec4",
    }
}

fn valid_id(id: &str) -> bool {
    (1..=MAX_ID).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// A shader graph compiled to WGSL material code.
#[derive(Debug, Clone, PartialEq)]
pub struct GraphCode {
    /// Material code: bindings, helpers and `sc_material`.
    pub wgsl: String,
    /// For each line of `wgsl` (0-based index) the node whose code it is, if any.
    pub line_nodes: Vec<Option<String>>,
}

/// One value a node computed: the WGSL name it is bound to and its type.
#[derive(Clone)]
struct Value {
    name: String,
    ty: ValueType,
}

struct Compiler<'a> {
    graph: &'a ShaderGraph,
    textures: &'a BTreeMap<String, TextureRef>,
    index: HashMap<&'a str, usize>,
    /// 0 unvisited, 1 in progress, 2 done.
    state: Vec<u8>,
    values: Vec<Option<Value>>,
    /// (line text, node id).
    body: Vec<(String, Option<String>)>,
}

impl ShaderGraph {
    /// Checks ids, links, ops and types without generating code.
    pub fn validate(&self, textures: &BTreeMap<String, TextureRef>) -> Result<()> {
        self.compile(&PbrSurface::default(), textures).map(|_| ())
    }

    /// Compiles to material code with `sc_material`, validated by naga. Unconnected outputs
    /// take `surface`'s constants. `textures` is the material's texture set (slot order is
    /// its key order).
    pub fn compile(&self, surface: &PbrSurface, textures: &BTreeMap<String, TextureRef>) -> Result<GraphCode> {
        let code = self.generate(surface, textures)?;
        check_material_code(&code.wgsl).map_err(|p| {
            let node = p.line.and_then(|l| code.line_nodes.get(l.saturating_sub(1) as usize).cloned().flatten());
            MaterialError::Wgsl { message: p.message, location: WgslLocation { line: p.line, column: p.column, node } }
        })?;
        Ok(code)
    }

    /// Generates WGSL without running naga (see [`ShaderGraph::compile`]).
    pub fn generate(&self, surface: &PbrSurface, textures: &BTreeMap<String, TextureRef>) -> Result<GraphCode> {
        if self.nodes.len() > MAX_NODES {
            return Err(MaterialError::TooLarge { what: "shader graph nodes", size: self.nodes.len(), max: MAX_NODES });
        }
        let mut index = HashMap::new();
        for (i, n) in self.nodes.iter().enumerate() {
            if !valid_id(&n.id) {
                return Err(MaterialError::node(&n.id.chars().take(MAX_ID).collect::<String>(), "an id is 1 to 64 letters, digits, '_' or '-'"));
            }
            if index.insert(n.id.as_str(), i).is_some() {
                return Err(MaterialError::node(&n.id, "two nodes have this id"));
            }
            if n.inputs.len() > 16 {
                return Err(MaterialError::node(&n.id, "more than 16 inputs"));
            }
            let known = pins(&n.op);
            if let Some(pin) = n.inputs.keys().find(|p| !known.iter().any(|(k, ..)| k == p)) {
                return Err(MaterialError::node(&n.id, format!("{:?} has no input {pin:?}", op_name(&n.op))));
            }
        }
        let outputs: Vec<usize> = self.nodes.iter().enumerate().filter(|(_, n)| n.op == NodeOp::Output).map(|(i, _)| i).collect();
        let out = match outputs.as_slice() {
            [one] => *one,
            [] => return Err(MaterialError::Invalid("the shader graph has no output node".into())),
            [_, second, ..] => {
                return Err(MaterialError::node(&self.nodes.get(*second).map(|n| n.id.clone()).unwrap_or_default(), "a second output node"));
            }
        };
        let mut c =
            Compiler { graph: self, textures, index, state: vec![0; self.nodes.len()], values: vec![None; self.nodes.len()], body: Vec::new() };
        // Every node, reachable or not, so the editor sees every error.
        for i in 0..self.nodes.len() {
            if i != out {
                c.visit(i)?;
            }
        }
        let assigns = c.output_assignments(out)?;

        let names: Vec<String> = textures.keys().cloned().collect();
        let mut wgsl = String::new();
        let mut line_nodes = Vec::new();
        let mut push = |wgsl: &mut String, text: &str, node: Option<String>| {
            for l in text.lines() {
                wgsl.push_str(l);
                wgsl.push('\n');
                line_nodes.push(node.clone());
            }
        };
        push(&mut wgsl, &binding_declarations(&names), None);
        push(&mut wgsl, HELPERS, None);
        push(&mut wgsl, "fn sc_material(input: ScSurfaceIn) -> ScSurfaceOut {", None);
        push(&mut wgsl, &surface_defaults(surface), None);
        for (line, node) in c.body.iter().chain(assigns.iter()) {
            push(&mut wgsl, line, node.clone());
        }
        push(&mut wgsl, "    return out;\n}", None);
        Ok(GraphCode { wgsl, line_nodes })
    }
}

/// `var out` with the surface's constants, for outputs the graph leaves unconnected.
fn surface_defaults(s: &PbrSurface) -> String {
    let [r, g, b, a] = s.base_color.0;
    let e = s.emission.map(|c| c * s.emission_strength);
    let mut t = String::new();
    let _ = writeln!(t, "    var out: ScSurfaceOut;");
    let _ = writeln!(t, "    out.base_color = {};", vec_lit(&[r, g, b]));
    let _ = writeln!(t, "    out.alpha = {};", lit(a));
    let _ = writeln!(t, "    out.metallic = {};", lit(s.metallic));
    let _ = writeln!(t, "    out.roughness = {};", lit(s.roughness));
    let _ = writeln!(t, "    out.normal = input.normal;");
    let _ = writeln!(t, "    out.emission = {};", vec_lit(&e));
    let _ = writeln!(t, "    out.occlusion = 1.0;");
    let _ = writeln!(t, "    out.clearcoat = {};", lit(s.clearcoat));
    let _ = write!(t, "    out.clearcoat_roughness = {};", lit(s.clearcoat_roughness));
    t
}

fn op_name(op: &NodeOp) -> String {
    serde_json::to_value(op).ok().and_then(|v| v.get("op").and_then(|o| o.as_str()).map(str::to_string)).unwrap_or_default()
}

impl<'a> Compiler<'a> {
    fn node(&self, i: usize) -> Result<&'a GraphNode> {
        self.graph.nodes.get(i).ok_or_else(|| MaterialError::Invalid("node index out of range".into()))
    }

    /// Resolves a link feeding `pin` of node `id` to an expression and type.
    fn link(&mut self, id: &str, pin: &str, link: &Link) -> Result<(String, ValueType)> {
        let bad = |m: String| MaterialError::node(id, format!("input {pin:?}: {m}"));
        match link {
            Link::Float(v) if v.is_finite() => Ok((lit(*v), ValueType::Float)),
            Link::Float(_) => Err(bad("not a finite number".into())),
            Link::Vector(vs) => {
                let ty = ValueType::of_len(vs.len()).ok_or_else(|| bad("a vector has 1 to 4 numbers".into()))?;
                if vs.iter().any(|v| !v.is_finite()) {
                    return Err(bad("not a finite number".into()));
                }
                Ok((vec_lit(vs), ty))
            }
            Link::Node(s) => {
                let (target, swizzle) = match s.split_once('.') {
                    Some((t, sw)) => (t, Some(sw)),
                    None => (s.as_str(), None),
                };
                let &j = self.index.get(target).ok_or_else(|| bad(format!("no node {target:?}")))?;
                if self.node(j)?.op == NodeOp::Output {
                    return Err(bad("the output node has no value".into()));
                }
                self.visit(j)?;
                let v = self.values.get(j).cloned().flatten().ok_or_else(|| bad(format!("node {target:?} has no value")))?;
                let Some(sw) = swizzle else { return Ok((v.name, v.ty)) };
                let comps: Option<Vec<usize>> = sw.chars().map(|c| "xyzw".find(c).or_else(|| "rgba".find(c))).collect();
                let comps = comps.filter(|c| (1..=4).contains(&c.len())).ok_or_else(|| bad(format!("{sw:?} is not a swizzle of xyzw or rgba")))?;
                if comps.iter().any(|&c| c >= v.ty.len()) {
                    return Err(bad(format!("{sw:?} picks a component a {} does not have", name(v.ty))));
                }
                let out_ty = ValueType::of_len(comps.len()).ok_or_else(|| bad("bad swizzle".into()))?;
                if v.ty == ValueType::Float {
                    // Every component is `x`: a scalar, or the scalar repeated.
                    return Ok((if out_ty == ValueType::Float { v.name } else { format!("{}({})", out_ty.wgsl(), v.name) }, out_ty));
                }
                let letters: String = comps.iter().filter_map(|&c| "xyzw".chars().nth(c)).collect();
                Ok((format!("{}.{letters}", v.name), out_ty))
            }
        }
    }

    /// Resolves every pin of node `i`: (expr, type) per pin, `None` for unconnected optional pins.
    fn resolve_pins(&mut self, i: usize) -> Result<(Vec<Option<(String, ValueType)>>, ValueType)> {
        let n = self.node(i)?;
        let spec = pins(&n.op);
        let mut raw = Vec::with_capacity(spec.len());
        for (pin, _, default) in spec {
            let v = match n.inputs.get(*pin) {
                Some(l) => Some(self.link(&n.id, pin, l)?),
                None => match default {
                    D::None => None,
                    D::Num(v) => Some((lit(*v), ValueType::Float)),
                    D::Vec2(a, b) => Some((vec_lit(&[*a, *b]), ValueType::Vec2)),
                    D::Expr(e, t) => Some(((*e).to_string(), *t)),
                },
            };
            raw.push(v);
        }
        // The generic type: the widest connected generic pin (defaults are floats and widen).
        let generic = spec
            .iter()
            .zip(&raw)
            .filter(|((p, ..), _)| n.inputs.contains_key(*p))
            .filter(|((_, k, _), _)| matches!(k, Gen))
            .filter_map(|(_, v)| v.as_ref().map(|(_, t)| *t))
            .max()
            .unwrap_or(ValueType::Float);
        let mut out = Vec::with_capacity(spec.len());
        for ((pin, kind, _), v) in spec.iter().zip(raw) {
            let want = match kind {
                Gen => generic,
                Is(t) => *t,
            };
            out.push(match v {
                Some((e, t)) => Some((coerce(&e, t, want).map_err(|m| MaterialError::node(&n.id, format!("input {pin:?}: {m}")))?, want)),
                None => None,
            });
        }
        Ok((out, generic))
    }

    fn visit(&mut self, i: usize) -> Result<()> {
        match self.state.get(i).copied() {
            Some(2) => return Ok(()),
            Some(1) => return Err(MaterialError::node(&self.node(i)?.id, "is part of a cycle")),
            Some(_) => {}
            None => return Err(MaterialError::Invalid("node index out of range".into())),
        }
        if let Some(s) = self.state.get_mut(i) {
            *s = 1;
        }
        let n = self.node(i)?;
        let (args, generic) = self.resolve_pins(i)?;
        let id = n.id.as_str();
        let need = |k: usize| -> Result<String> {
            args.get(k).cloned().flatten().map(|(e, _)| e).ok_or_else(|| {
                let pin = pins(&n.op).get(k).map(|p| p.0).unwrap_or("?");
                MaterialError::node(id, format!("input {pin:?} is not connected"))
            })
        };
        let (expr, ty): (String, ValueType) = match &n.op {
            NodeOp::Uv => ("input.uv".into(), V2),
            NodeOp::Normal => ("input.normal".into(), V3),
            NodeOp::WorldPosition => ("input.world_position".into(), V3),
            NodeOp::ViewDir => ("input.view_dir".into(), V3),
            NodeOp::Time => ("input.time".into(), F),
            NodeOp::VertexColor => ("input.color".into(), V4),
            NodeOp::Constant { value } => {
                let ty = ValueType::of_len(value.len()).ok_or_else(|| MaterialError::node(id, "a constant has 1 to 4 numbers"))?;
                if value.iter().any(|v| !v.is_finite()) {
                    return Err(MaterialError::node(id, "a constant is not a finite number"));
                }
                (vec_lit(value), ty)
            }
            NodeOp::Texture { texture } => {
                let t = self.textures.get(texture).ok_or_else(|| MaterialError::node(id, format!("no texture {texture:?} in the material")))?;
                let uv = need(0)?;
                let uv = if t.transform.is_identity() {
                    uv
                } else {
                    let m = t.transform.matrix();
                    format!(
                        "vec2<f32>({} * {uv}.x + {} * {uv}.y + {}, {} * {uv}.x + {} * {uv}.y + {})",
                        lit(m[0][0]),
                        lit(m[0][1]),
                        lit(m[0][2]),
                        lit(m[1][0]),
                        lit(m[1][1]),
                        lit(m[1][2])
                    )
                };
                (format!("textureSample(scm_t_{texture}, scm_s_{texture}, {uv})"), V4)
            }
            NodeOp::Add => (format!("({}) + ({})", need(0)?, need(1)?), generic),
            NodeOp::Subtract => (format!("({}) - ({})", need(0)?, need(1)?), generic),
            NodeOp::Multiply => (format!("({}) * ({})", need(0)?, need(1)?), generic),
            NodeOp::Divide => (format!("({}) / ({})", need(0)?, need(1)?), generic),
            NodeOp::Min => (format!("min({}, {})", need(0)?, need(1)?), generic),
            NodeOp::Max => (format!("max({}, {})", need(0)?, need(1)?), generic),
            NodeOp::Pow => (format!("pow({}, {})", need(0)?, need(1)?), generic),
            NodeOp::Step => (format!("step({}, {})", need(0)?, need(1)?), generic),
            NodeOp::Negate => (format!("-({})", need(0)?), generic),
            NodeOp::OneMinus => (format!("1.0 - ({})", need(0)?), generic),
            NodeOp::Abs => (format!("abs({})", need(0)?), generic),
            NodeOp::Floor => (format!("floor({})", need(0)?), generic),
            NodeOp::Fract => (format!("fract({})", need(0)?), generic),
            NodeOp::Sqrt => (format!("sqrt({})", need(0)?), generic),
            NodeOp::Sin => (format!("sin({})", need(0)?), generic),
            NodeOp::Cos => (format!("cos({})", need(0)?), generic),
            NodeOp::Saturate => (format!("clamp({}, {z}, {o})", need(0)?, z = splat(0.0, generic), o = splat(1.0, generic)), generic),
            NodeOp::Mix => (format!("mix({}, {}, {})", need(0)?, need(1)?, need(2)?), generic),
            NodeOp::Clamp => (format!("clamp({}, {}, {})", need(0)?, need(1)?, need(2)?), generic),
            NodeOp::Smoothstep => (format!("smoothstep({}, {}, {})", need(0)?, need(1)?, need(2)?), generic),
            NodeOp::Dot if generic == F => (format!("({}) * ({})", need(0)?, need(1)?), F),
            NodeOp::Dot => (format!("dot({}, {})", need(0)?, need(1)?), F),
            NodeOp::Cross => (format!("cross({}, {})", need(0)?, need(1)?), V3),
            NodeOp::Normalize if generic == F => return Err(MaterialError::node(id, "normalize needs a vector")),
            NodeOp::Normalize => (format!("normalize({})", need(0)?), generic),
            NodeOp::Length if generic == F => (format!("abs({})", need(0)?), F),
            NodeOp::Length => (format!("length({})", need(0)?), F),
            NodeOp::Distance if generic == F => (format!("abs(({}) - ({}))", need(0)?, need(1)?), F),
            NodeOp::Distance => (format!("distance({}, {})", need(0)?, need(1)?), F),
            NodeOp::Combine => {
                let parts: Vec<String> = args.iter().flatten().map(|(e, _)| e.clone()).collect();
                // `w` without `z` puts z at 0.
                let parts = if args.get(2).is_some_and(|a| a.is_none()) && args.get(3).is_some_and(|a| a.is_some()) {
                    vec![need(0)?, need(1)?, "0.0".into(), need(3)?]
                } else {
                    parts
                };
                let ty = ValueType::of_len(parts.len()).ok_or_else(|| MaterialError::node(id, "combine makes 2 to 4 components"))?;
                (format!("{}({})", ty.wgsl(), parts.join(", ")), ty)
            }
            NodeOp::Checker => (format!("scm_checker({}, {})", need(0)?, need(1)?), F),
            NodeOp::Noise => (format!("scm_value_noise(({}) * ({}))", need(0)?, need(1)?), F),
            NodeOp::Fbm => (format!("scm_fbm(({}) * ({}))", need(0)?, need(1)?), F),
            NodeOp::UvTransform => (format!("scm_uv_transform({}, {}, {}, {})", need(0)?, need(1)?, need(2)?, need(3)?), V2),
            NodeOp::NormalMap => (format!("scm_perturb_normal(input.normal, input.world_position, {}, {}, {})", need(2)?, need(0)?, need(1)?), V3),
            NodeOp::Fresnel => (format!("scm_fresnel({}, input.view_dir, {})", need(1)?, need(0)?), F),
            NodeOp::Output => return Err(MaterialError::node(id, "the output node has no value")),
        };
        let var = format!("n{i}");
        self.body.push((format!("    let {var}: {} = {expr};", ty.wgsl()), Some(n.id.clone())));
        if let Some(slot) = self.values.get_mut(i) {
            *slot = Some(Value { name: var, ty });
        }
        if let Some(s) = self.state.get_mut(i) {
            *s = 2;
        }
        Ok(())
    }

    fn output_assignments(&mut self, out: usize) -> Result<Vec<(String, Option<String>)>> {
        let (args, _) = self.resolve_pins(out)?;
        let id = self.node(out)?.id.clone();
        let mut lines = Vec::new();
        for ((pin, ..), arg) in OUTPUT_PINS.iter().zip(args) {
            if let Some((e, _)) = arg {
                let e = if *pin == "normal" { format!("normalize({e})") } else { e };
                lines.push((format!("    out.{pin} = {e};"), Some(id.clone())));
            }
        }
        Ok(lines)
    }
}

fn splat(v: f32, t: ValueType) -> String {
    match t {
        ValueType::Float => lit(v),
        _ => format!("{}({})", t.wgsl(), lit(v)),
    }
}

/// The graph a plain PBR surface compiles through: texture samples combined with the surface's
/// constants (outputs without a map keep the constants).
pub fn surface_graph(s: &PbrSurface) -> ShaderGraph {
    let mut nodes = Vec::new();
    let mut out = GraphNode::new("out", NodeOp::Output);
    let [r, g, b, a] = s.base_color.0;
    if let Some(t) = &s.base_color_map {
        nodes.push(GraphNode::new("base_tex", NodeOp::Texture { texture: t.clone() }));
        nodes.push(GraphNode::new("base", NodeOp::Multiply).with("a", "base_tex.rgb").with("b", [r, g, b]));
        nodes.push(GraphNode::new("alpha", NodeOp::Multiply).with("a", "base_tex.a").with("b", a));
        out = out.with("base_color", "base").with("alpha", "alpha");
    }
    if let Some(t) = &s.metallic_roughness_map {
        nodes.push(GraphNode::new("mr_tex", NodeOp::Texture { texture: t.clone() }));
        nodes.push(GraphNode::new("metallic", NodeOp::Multiply).with("a", "mr_tex.b").with("b", s.metallic));
        nodes.push(GraphNode::new("roughness", NodeOp::Multiply).with("a", "mr_tex.g").with("b", s.roughness));
        out = out.with("metallic", "metallic").with("roughness", "roughness");
    }
    if let Some(t) = &s.normal_map {
        nodes.push(GraphNode::new("normal_tex", NodeOp::Texture { texture: t.clone() }));
        nodes.push(GraphNode::new("normal", NodeOp::NormalMap).with("color", "normal_tex.rgb").with("strength", s.normal_strength));
        out = out.with("normal", "normal");
    }
    if let Some(t) = &s.occlusion_map {
        nodes.push(GraphNode::new("occlusion_tex", NodeOp::Texture { texture: t.clone() }));
        nodes.push(GraphNode::new("occlusion", NodeOp::Mix).with("a", 1.0).with("b", "occlusion_tex.r").with("t", s.occlusion_strength));
        out = out.with("occlusion", "occlusion");
    }
    if let Some(t) = &s.emission_map {
        let e = s.emission.map(|c| c * s.emission_strength);
        nodes.push(GraphNode::new("emission_tex", NodeOp::Texture { texture: t.clone() }));
        nodes.push(GraphNode::new("emission", NodeOp::Multiply).with("a", "emission_tex.rgb").with("b", e));
        out = out.with("emission", "emission");
    }
    nodes.push(out);
    ShaderGraph { nodes }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::texture::ProceduralTexture;
    use crate::{ColorSpace, Rgba8};

    fn tex() -> BTreeMap<String, TextureRef> {
        let mut m = BTreeMap::new();
        let checker = ProceduralTexture::Checker { cells: 4, a: Rgba8::rgb(0, 0, 0), b: Rgba8::rgb(255, 255, 255) };
        m.insert("base".to_string(), TextureRef::procedural(checker.clone(), 64, ColorSpace::Srgb));
        m.insert(
            "bump".to_string(),
            TextureRef::procedural(ProceduralTexture::NormalFromHeight { source: Box::new(checker), strength: 1.0 }, 64, ColorSpace::Linear),
        );
        m
    }

    fn compile(g: &ShaderGraph) -> Result<GraphCode> {
        g.compile(&PbrSurface::default(), &tex())
    }

    #[test]
    fn a_graph_using_every_op_compiles_and_validates() {
        let g = ShaderGraph {
            nodes: vec![
                GraphNode::new("uv", NodeOp::Uv),
                GraphNode::new("n", NodeOp::Normal),
                GraphNode::new("p", NodeOp::WorldPosition),
                GraphNode::new("v", NodeOp::ViewDir),
                GraphNode::new("t", NodeOp::Time),
                GraphNode::new("vc", NodeOp::VertexColor),
                GraphNode::new("k", NodeOp::Constant { value: vec![0.2, 0.4, 0.6] }),
                GraphNode::new("moved", NodeOp::UvTransform).with("uv", "uv").with("scale", [4.0, 4.0]).with("rotation", "t"),
                GraphNode::new("tex", NodeOp::Texture { texture: "base".into() }).with("uv", "moved"),
                GraphNode::new("bump", NodeOp::Texture { texture: "bump".into() }),
                GraphNode::new("nm", NodeOp::NormalMap).with("color", "bump.rgb").with("strength", 0.5),
                GraphNode::new("add", NodeOp::Add).with("a", "tex.rgb").with("b", 0.1),
                GraphNode::new("sub", NodeOp::Subtract).with("a", "add").with("b", "k"),
                GraphNode::new("mul", NodeOp::Multiply).with("a", "sub").with("b", "vc.rgb"),
                GraphNode::new("div", NodeOp::Divide).with("a", "mul").with("b", 2.0),
                GraphNode::new("mn", NodeOp::Min).with("a", "div").with("b", "k"),
                GraphNode::new("mx", NodeOp::Max).with("a", "mn").with("b", 0.0),
                GraphNode::new("pw", NodeOp::Pow).with("a", "mx").with("b", 2.2),
                GraphNode::new("st", NodeOp::Step).with("x", "uv.x"),
                GraphNode::new("ng", NodeOp::Negate).with("x", "st"),
                GraphNode::new("om", NodeOp::OneMinus).with("x", "ng"),
                GraphNode::new("ab", NodeOp::Abs).with("x", "om"),
                GraphNode::new("fl", NodeOp::Floor).with("x", "p"),
                GraphNode::new("fr", NodeOp::Fract).with("x", "fl"),
                GraphNode::new("sq", NodeOp::Sqrt).with("x", "ab"),
                GraphNode::new("si", NodeOp::Sin).with("x", "t"),
                GraphNode::new("co", NodeOp::Cos).with("x", "si"),
                GraphNode::new("sa", NodeOp::Saturate).with("x", "co"),
                GraphNode::new("mi", NodeOp::Mix).with("a", "pw").with("b", [1.0, 0.0, 0.0]).with("t", "sa"),
                GraphNode::new("cl", NodeOp::Clamp).with("x", "mi"),
                GraphNode::new("ss", NodeOp::Smoothstep).with("x", "sq"),
                GraphNode::new("dt", NodeOp::Dot).with("a", "n").with("b", "v"),
                GraphNode::new("cr", NodeOp::Cross).with("a", "n").with("b", "v"),
                GraphNode::new("nz", NodeOp::Normalize).with("x", "cr"),
                GraphNode::new("ln", NodeOp::Length).with("x", "nz"),
                GraphNode::new("ds", NodeOp::Distance).with("a", "p").with("b", "fr"),
                GraphNode::new("cb", NodeOp::Combine).with("x", "dt").with("y", "ln").with("w", "ds"),
                GraphNode::new("ch", NodeOp::Checker).with("scale", 4.0),
                GraphNode::new("no", NodeOp::Noise),
                GraphNode::new("fb", NodeOp::Fbm).with("uv", "cb.xy"),
                GraphNode::new("fs", NodeOp::Fresnel).with("normal", "nm"),
                GraphNode::new("rough", NodeOp::Mix).with("a", "ch").with("b", "no").with("t", "fb"),
                GraphNode::new("glow", NodeOp::Multiply).with("a", [0.0, 0.5, 1.0]).with("b", "fs"),
                GraphNode::new("out", NodeOp::Output)
                    .with("base_color", "cl")
                    .with("alpha", "ss")
                    .with("roughness", "rough")
                    .with("metallic", 1.0)
                    .with("normal", "nm")
                    .with("emission", "glow")
                    .with("occlusion", "tex.r")
                    .with("clearcoat", 0.5)
                    .with("clearcoat_roughness", 0.1),
            ],
        };
        let code = compile(&g).unwrap_or_else(|e| panic!("{e}"));
        assert!(code.wgsl.contains("fn sc_material(input: ScSurfaceIn) -> ScSurfaceOut"));
        assert_eq!(code.wgsl.lines().count(), code.line_nodes.len());
        // Lines are attributed to their nodes.
        let (l, _) = code.wgsl.lines().enumerate().find(|(_, l)| l.contains("let n") && l.contains("scm_fresnel(")).unwrap_or((0, ""));
        assert_eq!(code.line_nodes[l].as_deref(), Some("fs"));
    }

    #[test]
    fn json_round_trip() {
        let json = r#"{"nodes": [
            {"id": "tex", "op": "texture", "texture": "base", "position": [10, 20]},
            {"id": "tint", "op": "multiply", "inputs": {"a": "tex.rgb", "b": [1.0, 0.5, 0.5]}},
            {"id": "out", "op": "output", "inputs": {"base_color": "tint", "roughness": 0.8}}
        ]}"#;
        let g: ShaderGraph = serde_json::from_str(json).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(g.nodes.len(), 3);
        assert!(compile(&g).is_ok());
        let again: ShaderGraph = serde_json::to_string(&g).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        assert_eq!(again, g);
    }

    #[test]
    fn surface_graphs_compile() {
        let s = PbrSurface {
            base_color_map: Some("base".into()),
            metallic_roughness_map: Some("base".into()),
            normal_map: Some("bump".into()),
            occlusion_map: Some("base".into()),
            emission_map: Some("base".into()),
            emission: [1.0, 0.2, 0.0],
            ..PbrSurface::default()
        };
        let code = surface_graph(&s).compile(&s, &tex()).unwrap_or_else(|e| panic!("{e}"));
        assert!(code.wgsl.contains("scm_perturb_normal"));
        // Constants only: no texture sampled.
        let s = PbrSurface::default();
        let code = surface_graph(&s).compile(&s, &BTreeMap::new()).unwrap_or_else(|e| panic!("{e}"));
        assert!(!code.wgsl.contains("textureSample"));
    }

    fn err_node(g: &ShaderGraph) -> Option<String> {
        compile(g).err().and_then(|e| e.node_id().map(str::to_string))
    }

    #[test]
    fn errors_name_their_node() {
        let out = |link: &str| GraphNode::new("out", NodeOp::Output).with("base_color", link);
        // Unknown link target.
        let g = ShaderGraph { nodes: vec![out("ghost")] };
        assert_eq!(err_node(&g).as_deref(), Some("out"));
        // A vec2 where a vec3 is needed.
        let g = ShaderGraph { nodes: vec![GraphNode::new("uv", NodeOp::Uv), out("uv")] };
        assert_eq!(err_node(&g).as_deref(), Some("out"));
        // Bad swizzle.
        let g = ShaderGraph { nodes: vec![GraphNode::new("uv", NodeOp::Uv), GraphNode::new("s", NodeOp::Sin).with("x", "uv.z"), out("s")] };
        assert_eq!(err_node(&g).as_deref(), Some("s"));
        // A cycle.
        let g =
            ShaderGraph { nodes: vec![GraphNode::new("a", NodeOp::Add).with("a", "b"), GraphNode::new("b", NodeOp::Add).with("a", "a"), out("a")] };
        assert!(matches!(err_node(&g).as_deref(), Some("a") | Some("b")));
        // A missing required input.
        let g = ShaderGraph { nodes: vec![GraphNode::new("s", NodeOp::Sin), out("s")] };
        assert_eq!(err_node(&g).as_deref(), Some("s"));
        // Unknown texture, unknown pin, duplicate id, bad id, mixed vector sizes.
        let g = ShaderGraph { nodes: vec![GraphNode::new("t", NodeOp::Texture { texture: "nope".into() }), out("t.rgb")] };
        assert_eq!(err_node(&g).as_deref(), Some("t"));
        let g = ShaderGraph { nodes: vec![GraphNode::new("s", NodeOp::Sin).with("y", 1.0), out("s")] };
        assert_eq!(err_node(&g).as_deref(), Some("s"));
        let g = ShaderGraph { nodes: vec![GraphNode::new("s", NodeOp::Time), GraphNode::new("s", NodeOp::Time), out("s")] };
        assert_eq!(err_node(&g).as_deref(), Some("s"));
        let g = ShaderGraph { nodes: vec![GraphNode::new("bad id", NodeOp::Time), out("s")] };
        assert!(compile(&g).is_err());
        let g = ShaderGraph {
            nodes: vec![
                GraphNode::new("uv", NodeOp::Uv),
                GraphNode::new("n", NodeOp::Normal),
                GraphNode::new("a", NodeOp::Add).with("a", "uv").with("b", "n"),
                out("a"),
            ],
        };
        assert_eq!(err_node(&g).as_deref(), Some("a"));
        // Non-finite numbers.
        let g = ShaderGraph { nodes: vec![GraphNode::new("k", NodeOp::Constant { value: vec![f32::NAN] }), out("k")] };
        assert_eq!(err_node(&g).as_deref(), Some("k"));
        // No output, two outputs.
        assert!(compile(&ShaderGraph::default()).is_err());
        let g = ShaderGraph { nodes: vec![out("x"), GraphNode::new("out2", NodeOp::Output)] };
        assert!(compile(&g).is_err());
        // Too many nodes.
        let g = ShaderGraph { nodes: (0..=MAX_NODES).map(|i| GraphNode::new(&format!("t{i}"), NodeOp::Time)).collect() };
        assert!(matches!(compile(&g), Err(MaterialError::TooLarge { .. })));
    }

    #[test]
    fn naga_errors_map_to_the_node_that_made_the_line() {
        // Generated code is type-checked first, so naga should not fail; but when it does,
        // the failing line's node is reported. Force one by corrupting a generated line.
        let g =
            ShaderGraph { nodes: vec![GraphNode::new("s", NodeOp::Sin).with("x", 1.0), GraphNode::new("out", NodeOp::Output).with("alpha", "s")] };
        let mut code = g.generate(&PbrSurface::default(), &tex()).unwrap_or_else(|e| panic!("{e}"));
        let (i, line) = code.wgsl.lines().enumerate().find(|(_, l)| l.contains(": f32 = sin(")).map(|(i, l)| (i, l.to_string())).unwrap_or_default();
        code.wgsl = code.wgsl.replace(&line, &line.replace("sin(", "sinn("));
        let p = crate::wgsl::check_material_code(&code.wgsl).err();
        let node = p.and_then(|p| p.line).and_then(|l| code.line_nodes.get(l as usize - 1).cloned().flatten());
        assert_eq!(node.as_deref(), Some("s"));
        assert_eq!(code.line_nodes[i].as_deref(), Some("s"));
    }

    #[test]
    fn literals_are_wgsl_floats() {
        assert_eq!(lit(1.0), "1.0");
        assert_eq!(lit(-2.0), "-2.0");
        assert_eq!(lit(0.5), "0.5");
        assert!(lit(1e-20).contains('e'));
        // Big and tiny constants still validate.
        let g = ShaderGraph {
            nodes: vec![
                GraphNode::new("k", NodeOp::Constant { value: vec![1e30, -1e-30, 0.0] }),
                GraphNode::new("out", NodeOp::Output).with("emission", "k"),
            ],
        };
        assert!(compile(&g).is_ok());
    }
}
