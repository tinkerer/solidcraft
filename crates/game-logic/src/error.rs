use serde::{Deserialize, Serialize};

use crate::NodeId;

/// What kind of problem a [`LogicError`] reports, for the editor to pick an icon and tests to
/// match on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// The file is not a Logic Graph (bad JSON, wrong format tag).
    BadFile,
    /// More nodes, links, variables or instructions than a graph may have.
    TooLarge,
    DuplicateNode,
    UnknownNode,
    UnknownKind,
    UnknownPin,
    /// A link starts at an input or ends at an output.
    WrongDirection,
    TypeMismatch,
    /// A data input or a flow output with more than one link.
    MultipleLinks,
    /// A link into an input that takes a typed value only.
    LinkedConstant,
    /// A required input with neither a link nor a value.
    MissingInput,
    UnknownVariable,
    BadVariable,
    /// Data links that feed back into themselves.
    DataCycle,
    /// A run took more instructions than allowed (an endless loop, or too much work in one step).
    StepLimit,
    /// Loops and sequences nested deeper than allowed.
    StackOverflow,
    /// Something a node asked the world to do failed (no such prefab, object gone).
    Runtime,
}

/// A problem with a graph, found when it is checked or while it runs. `node` points the editor
/// at the node to highlight.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, thiserror::Error)]
#[error("{message}")]
pub struct LogicError {
    pub code: ErrorCode,
    pub node: Option<NodeId>,
    pub pin: Option<String>,
    pub message: String,
}

impl LogicError {
    pub fn new(code: ErrorCode, node: Option<NodeId>, message: impl Into<String>) -> Self {
        LogicError { code, node, pin: None, message: message.into() }
    }

    pub fn at_pin(mut self, pin: &str) -> Self {
        self.pin = Some(pin.to_owned());
        self
    }
}
