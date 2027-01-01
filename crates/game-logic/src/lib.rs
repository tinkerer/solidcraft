//! Logic Graphs: SolidCraft's visual behaviour graphs, checked and run on a game world.
//!
//! A [`Graph`] holds nodes (each of a kind from the node library, placed on the editor canvas),
//! links between their pins and the graph's variables. Pins are typed ([`PinType`]): flow pins
//! say what runs next, data pins carry values. [`compile`] checks a graph (unknown kinds, wrong
//! types, missing inputs, data cycles), reporting each problem with the node it is on, and turns
//! it into a compact instruction list. [`LogicSystem`] runs compiled graphs as a
//! `game_core::System`, one copy of the graph's state per object, with instruction limits so a
//! hostile graph is cut off rather than hanging the game.
//!
//! Graphs are saved as JSON in a game's `graphs/` folder. [`library_json`] describes every node
//! kind for the editor canvas. See GameEngine.md and docs/game-engine/wiki/logic-graphs.md.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

mod compile;
mod error;
mod graph;
mod library;
mod run;
mod value;

pub use compile::{MAX_ERRORS, MAX_INSTRUCTIONS, Program, compile, validate};
pub use error::{ErrorCode, LogicError};
pub use graph::{Graph, Link, MAX_FILE_BYTES, MAX_LINKS, MAX_NODES, MAX_VARIABLES, Node, NodeId, PinRef, Variable, graph_name, graph_path};
pub use library::{COMPARE_TESTS, Category, NodeDescriptor, PinDescriptor, SOUND_PARAMS, SPACES, descriptor, descriptors, library_json};
pub use run::{
    AUDIO_PLAY, AUDIO_SET, AUDIO_STOP, ERROR_MESSAGE, Limits, LogicSystem, OBJECT_VARIABLES, PHYSICS_IMPULSE, PHYSICS_JOINT, PHYSICS_SET_VELOCITY,
    PHYSICS_VEHICLE, PRINT_MESSAGE, RuntimeError, euler_to_quat, quat_to_euler,
};
pub use value::{MAX_TEXT, PinType, Value, can_link, conversions, finite};

/// The format tag written into graph files.
pub const FORMAT: &str = "solidcraft-logic/1";
/// The format tag of [`library_json`].
pub const LIBRARY_FORMAT: &str = "solidcraft-logic-library/1";

#[cfg(test)]
mod tests;
