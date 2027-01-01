//! One game session shared by the Scene Editor, GameObject Editor and Game View windows: edits,
//! selection and play state as messages.
//!
//! Part of SolidCraft's game engine: see GameEngine.md and docs/game-engine/wiki/session.md.
//!
//! - [`Session`] is the shared state: the [`Game`](solidcraft_game_core::Game), the selection,
//!   the open prefab, [`PlayState`], each window's [`SceneCamera`] and the undo history. It
//!   changes only through [`Session::apply`], so every window that applies the same changes in
//!   the same order holds the same session.
//! - [`EditOp`] is an undoable edit; [`ops::apply`] does it and returns its inverse.
//! - [`Peer`] is a window's end: the host numbers every change, replicas ask the host and follow
//!   its numbering, a late window gets a [`Message::Snapshot`], and when the host leaves the
//!   replica with the smallest id takes over.
//! - [`Transport`] carries the [`Envelope`] frames: [`LocalBus`] between native windows in one
//!   process, `BroadcastTransport` (wasm only) between browser windows of one origin.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

pub mod ops;
mod peer;
mod protocol;
mod session;
mod transport;
mod view;

pub use ops::{EditOp, Target};
pub use peer::{HELLO_RETRY_POLLS, MAX_EARLY, MAX_EVENTS, MAX_FRAMES_PER_POLL, Peer, SessionEvent};
pub use protocol::{
    Envelope, GameViewStats, Launch, MAX_FRAME_BYTES, MAX_SESSION_ID, Message, PROTOCOL_VERSION, WindowId, WindowRole, valid_session_id,
};
pub use session::{
    Change, MAX_SELECTION, MAX_STEPS, MAX_TIME_SCALE, MAX_UNDO, MAX_WINDOWS, ObjectRef, PlayControl, PlayMode, PlayState, Request, Selection,
    Session, UndoEntry, WindowInfo,
};
#[cfg(target_arch = "wasm32")]
pub use transport::{BroadcastTransport, launch_from_location, random_u64};
pub use transport::{LocalBus, LocalTransport, MAX_QUEUED_FRAMES, QueueTransport, Transport};
pub use view::{MAX_DISTANCE, MAX_PITCH, MIN_DISTANCE, Navigation, SceneCamera};

use solidcraft_game_core::GameError;

/// Why a request, frame or snapshot was refused.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum SessionError {
    #[error(transparent)]
    Game(#[from] GameError),
    #[error("too large: {0}")]
    TooLarge(String),
    #[error("{0}")]
    Invalid(String),
    #[error("a malformed frame: {0}")]
    Protocol(String),
    #[error("protocol version {got}, this window speaks {want}")]
    Version { got: u32, want: u32 },
    #[error("a frame for another session")]
    OtherSession,
    #[error("window {0:?} has not joined the session")]
    NotJoined(WindowId),
    #[error("nothing to {0}")]
    NothingTo(&'static str),
    #[error("the game is playing; stop it to edit")]
    Playing,
    #[error("transport: {0}")]
    Transport(String),
}

#[cfg(test)]
mod tests;
