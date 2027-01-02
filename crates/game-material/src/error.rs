//! The one error type of the material engine. Every input (material JSON, graphs, WGSL, meshes)
//! is hostile, so every failure is a value, never a panic.
use thiserror::Error;

/// Where a WGSL problem is: a line and column in the text the author wrote (the hand-written
/// source, or the generated code) and, for generated code, the shader-graph node that made it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct WgslLocation {
    /// 1-based line in the author's text (for a custom WGSL material: in their source).
    pub line: Option<u32>,
    /// 1-based column in bytes.
    pub column: Option<u32>,
    /// The shader-graph node whose code the problem is in.
    pub node: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Error)]
pub enum MaterialError {
    #[error("invalid material: {0}")]
    Invalid(String),
    #[error("{0} is not a finite number")]
    NotFinite(&'static str),
    #[error("{what} is too large: {size}, at most {max}")]
    TooLarge { what: &'static str, size: usize, max: usize },
    #[error("node {node:?}: {message}")]
    Node { node: String, message: String },
    #[error("WGSL does not compile{}: {message}", at(.location))]
    Wgsl { message: String, location: WgslLocation },
    #[error("mesh: {0}")]
    Mesh(String),
    #[error("material JSON: {0}")]
    Json(String),
}

fn at(l: &WgslLocation) -> String {
    let mut s = String::new();
    if let Some(n) = &l.node {
        s.push_str(&format!(" in node {n:?}"));
    }
    if let Some(line) = l.line {
        s.push_str(&format!(" at line {line}"));
        if let Some(c) = l.column {
            s.push_str(&format!(":{c}"));
        }
    }
    s
}

impl MaterialError {
    pub(crate) fn node(node: &str, message: impl Into<String>) -> Self {
        MaterialError::Node { node: node.to_string(), message: message.into() }
    }

    /// The shader-graph node an error is about, if it is about one.
    pub fn node_id(&self) -> Option<&str> {
        match self {
            MaterialError::Node { node, .. } => Some(node),
            MaterialError::Wgsl { location, .. } => location.node.as_deref(),
            _ => None,
        }
    }
}

impl From<solidcraft_game_core::GameError> for MaterialError {
    fn from(e: solidcraft_game_core::GameError) -> Self {
        MaterialError::Mesh(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, MaterialError>;
