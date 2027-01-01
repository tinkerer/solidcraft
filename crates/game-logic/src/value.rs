//! Pin types, the values that flow along data links, and the conversion rules between them.
use serde::{Deserialize, Serialize};
use solidcraft_game_core::{ObjectId, Vec3};

/// What a pin carries. `Exec` pins carry flow (which node runs next); every other type carries
/// data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PinType {
    Exec,
    Bool,
    Number,
    Vector,
    Text,
    Object,
    /// Accepts or produces any data type; the value is converted where it is read.
    Any,
}

impl PinType {
    /// Every pin type, in the order the editor lists them.
    pub const ALL: [PinType; 7] = [PinType::Exec, PinType::Bool, PinType::Number, PinType::Vector, PinType::Text, PinType::Object, PinType::Any];

    pub fn is_data(self) -> bool {
        self != PinType::Exec
    }

    /// The value an unset pin of this type reads.
    pub fn zero(self) -> Value {
        match self {
            PinType::Bool => Value::Bool(false),
            PinType::Number => Value::Number(0.0),
            PinType::Vector => Value::Vector([0.0; 3]),
            PinType::Text => Value::Text(String::new()),
            PinType::Object => Value::Object(None),
            PinType::Exec | PinType::Any => Value::None,
        }
    }
}

/// Whether an output of type `from` may be linked to an input of type `to`.
///
/// The rules:
/// - flow links only to flow (`exec` to `exec`), data only to data;
/// - the same type always links, and `any` links to and from every data type;
/// - a number links to a vector: it is splatted to `(n, n, n)`;
/// - a bool links to a number: `false` is 0 and `true` is 1;
/// - every data type links to text: the value is written out as the editor shows it.
pub fn can_link(from: PinType, to: PinType) -> bool {
    use PinType::*;
    match (from, to) {
        (Exec, Exec) => true,
        (Exec, _) | (_, Exec) => false,
        (a, b) if a == b => true,
        (Any, _) | (_, Any) => true,
        (Number, Vector) | (Bool, Number) | (_, Text) => true,
        _ => false,
    }
}

/// The implicit conversions [`can_link`] allows, besides `any` and same-type links, as
/// `(from, to)` pairs for the editor's legend.
pub fn conversions() -> Vec<(PinType, PinType)> {
    let mut out = Vec::new();
    for from in PinType::ALL {
        for to in PinType::ALL {
            if from != to && from != PinType::Any && to != PinType::Any && can_link(from, to) {
                out.push((from, to));
            }
        }
    }
    out
}

/// A value on a data pin, in a variable or in a node's stored pin value. In JSON a value is
/// tagged with its type: `{"number": 2}`, `{"vector": [0, 0, 1]}`, `{"text": "fire"}`,
/// `{"bool": true}`, `{"object": 12}`, `{"object": null}` or `"none"`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Value {
    /// Nothing: an unset `any` pin, a missing property. Reads as the zero of the wanted type.
    #[default]
    None,
    Bool(bool),
    Number(f64),
    Vector(Vec3),
    Text(String),
    Object(Option<ObjectId>),
}

/// The longest text a value may hold (hostile graphs and messages).
pub const MAX_TEXT: usize = 64 * 1024;

impl Value {
    /// The type this value has (`Any` for [`Value::None`]).
    pub fn pin_type(&self) -> PinType {
        match self {
            Value::None => PinType::Any,
            Value::Bool(_) => PinType::Bool,
            Value::Number(_) => PinType::Number,
            Value::Vector(_) => PinType::Vector,
            Value::Text(_) => PinType::Text,
            Value::Object(_) => PinType::Object,
        }
    }

    pub fn is_none(&self) -> bool {
        matches!(self, Value::None)
    }

    /// Converts to `ty` with the same rules a link applies (and, for values read through an
    /// `any` pin, the nearest sensible reading). Non-finite numbers read as 0.
    pub fn coerce(&self, ty: PinType) -> Value {
        match ty {
            PinType::Bool => Value::Bool(self.as_bool()),
            PinType::Number => Value::Number(self.as_number()),
            PinType::Vector => Value::Vector(self.as_vector()),
            PinType::Text => Value::Text(self.as_text()),
            PinType::Object => Value::Object(self.as_object()),
            PinType::Any | PinType::Exec => self.clone(),
        }
    }

    pub fn as_bool(&self) -> bool {
        match self {
            Value::None => false,
            Value::Bool(b) => *b,
            Value::Number(n) => n.is_finite() && *n != 0.0,
            Value::Vector(v) => v.iter().any(|c| c.is_finite() && *c != 0.0),
            Value::Text(t) => !t.is_empty(),
            Value::Object(o) => o.is_some(),
        }
    }

    pub fn as_number(&self) -> f64 {
        let n = match self {
            Value::Bool(b) => f64::from(u8::from(*b)),
            Value::Number(n) => *n,
            Value::Text(t) => t.trim().parse::<f64>().unwrap_or(0.0),
            Value::None | Value::Vector(_) | Value::Object(_) => 0.0,
        };
        finite(n)
    }

    pub fn as_vector(&self) -> Vec3 {
        match self {
            Value::Vector(v) => v.map(finite),
            Value::Number(_) | Value::Bool(_) => {
                let n = self.as_number();
                [n, n, n]
            }
            _ => [0.0; 3],
        }
    }

    pub fn as_text(&self) -> String {
        let mut s = match self {
            Value::None => String::new(),
            Value::Bool(b) => b.to_string(),
            Value::Number(n) => number_text(*n),
            Value::Vector(v) => format!("({}, {}, {})", number_text(v[0]), number_text(v[1]), number_text(v[2])),
            Value::Text(t) => t.clone(),
            Value::Object(Some(id)) => format!("#{}", id.0),
            Value::Object(None) => "none".to_owned(),
        };
        truncate(&mut s);
        s
    }

    pub fn as_object(&self) -> Option<ObjectId> {
        match self {
            Value::Object(o) => *o,
            _ => None,
        }
    }

    /// The value as plain JSON, for messages and behaviour properties: numbers, booleans and
    /// strings as themselves, a vector as `[x, y, z]`, an object as `{"object": id}`.
    pub fn to_json(&self) -> serde_json::Value {
        use serde_json::Value as J;
        match self {
            Value::None | Value::Object(None) => J::Null,
            Value::Bool(b) => J::Bool(*b),
            Value::Number(n) => serde_json::Number::from_f64(*n).map_or(J::Null, J::Number),
            Value::Vector(v) => J::Array(v.iter().map(|c| serde_json::Number::from_f64(*c).map_or(J::Null, J::Number)).collect()),
            Value::Text(t) => J::String(t.clone()),
            Value::Object(Some(id)) => serde_json::json!({ "object": id.0 }),
        }
    }

    /// Reads plain JSON back (the inverse of [`Value::to_json`]); anything else is `None`.
    pub fn from_json(json: &serde_json::Value) -> Value {
        use serde_json::Value as J;
        match json {
            J::Bool(b) => Value::Bool(*b),
            J::Number(n) => Value::Number(finite(n.as_f64().unwrap_or(0.0))),
            J::String(s) => {
                let mut s = s.clone();
                truncate(&mut s);
                Value::Text(s)
            }
            J::Array(a) if a.len() == 3 => {
                let c = |i: usize| finite(a.get(i).and_then(J::as_f64).unwrap_or(0.0));
                Value::Vector([c(0), c(1), c(2)])
            }
            J::Object(m) if m.len() == 1 => match m.get("object") {
                Some(J::Number(n)) => Value::Object(n.as_u64().map(ObjectId)),
                Some(J::Null) => Value::Object(None),
                _ => Value::None,
            },
            _ => Value::None,
        }
    }
}

/// `n`, or 0 when it is NaN or infinite, so no non-finite number reaches a transform.
pub fn finite(n: f64) -> f64 {
    if n.is_finite() { n } else { 0.0 }
}

fn number_text(n: f64) -> String {
    let n = finite(n);
    if n == n.trunc() && n.abs() < 1e15 { format!("{}", n as i64) } else { format!("{n}") }
}

fn truncate(s: &mut String) {
    if s.len() > MAX_TEXT {
        let mut cut = MAX_TEXT;
        while cut > 0 && !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
    }
}
