//! The wire protocol between a session's windows: versioned JSON frames.
//!
//! Every frame is an [`Envelope`]: the protocol version, the session id, the sending window and
//! one [`Message`]. A frame from another version or session, a frame larger than
//! [`MAX_FRAME_BYTES`], or one that does not parse is refused with an error; nothing in here
//! panics on what another window sends.
use serde::{Deserialize, Serialize};

use crate::SessionError;
use crate::session::{Change, Request, Session};

/// The protocol version this build speaks. A frame of any other version is refused.
pub const PROTOCOL_VERSION: u32 = 1;
/// The largest frame accepted (a snapshot of a large game fits well inside).
pub const MAX_FRAME_BYTES: usize = 32 * 1024 * 1024;
/// The longest session id.
pub const MAX_SESSION_ID: usize = 64;

/// A window, unique within its session. The smallest id among the replicas takes over when the
/// host leaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
pub struct WindowId(pub u64);

/// What a window is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowRole {
    /// The Scene Editor: hierarchy, inspector, gizmos, scene camera.
    Scene,
    /// The GameObject Editor: one prefab, its components, behaviours and materials.
    Object,
    /// The Game View: runs the game.
    Game,
}

impl WindowRole {
    /// The name used in URLs (`?window=scene`).
    pub fn as_str(self) -> &'static str {
        match self {
            WindowRole::Scene => "scene",
            WindowRole::Object => "object",
            WindowRole::Game => "game",
        }
    }

    pub fn parse(s: &str) -> Option<WindowRole> {
        match s {
            "scene" => Some(WindowRole::Scene),
            "object" => Some(WindowRole::Object),
            "game" => Some(WindowRole::Game),
            _ => None,
        }
    }
}

/// What a Game View reports about its frames; shown in the other windows' status bars. Not part
/// of the session's history.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GameViewStats {
    pub fps: f32,
    pub frame_ms: f32,
    /// Fixed steps run since Play.
    pub steps: u64,
    /// Simulated seconds since Play.
    pub sim_time: f64,
    pub objects: u32,
    pub draw_calls: u32,
    pub triangles: u64,
}

/// One message between windows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "msg", rename_all = "snake_case")]
pub enum Message {
    /// A window opened and wants to join (a replica) or announces itself (a host).
    Hello {
        role: WindowRole,
        host: bool,
    },
    /// The whole session, for one window that joined late or fell behind.
    Snapshot {
        to: WindowId,
        session: Box<Session>,
    },
    /// A replica asks the host for something; `id` counts up per window.
    Request {
        id: u64,
        request: Box<Request>,
    },
    /// The host accepted a change and numbered it. `origin` is the window the change came
    /// from and `id` its request number there (0 for changes the host made itself).
    Sequenced {
        seq: u64,
        origin: WindowId,
        id: u64,
        change: Change,
    },
    /// The host refused request `id` from window `to`. `rejoin`: the host does not know the
    /// window (it restarted or took over), so the window should say hello again and resend.
    Rejected {
        to: WindowId,
        id: u64,
        reason: String,
        #[serde(default)]
        rejoin: bool,
    },
    /// A replica missed changes and asks for a snapshot.
    Resync,
    GameViewStats {
        stats: GameViewStats,
    },
    /// The window is closing.
    Bye,
}

/// One frame on the wire.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Envelope {
    pub v: u32,
    pub session: String,
    pub from: WindowId,
    pub msg: Message,
}

/// The part of a frame read before the rest, so another version is refused before its body is
/// interpreted.
#[derive(Deserialize)]
struct Header {
    v: u32,
    session: String,
}

/// Whether `id` can name a session: 1 to 64 letters, digits, `-` or `_`.
pub fn valid_session_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_SESSION_ID && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

impl Envelope {
    pub fn new(session: &str, from: WindowId, msg: Message) -> Self {
        Envelope { v: PROTOCOL_VERSION, session: session.to_owned(), from, msg }
    }

    pub fn encode(&self) -> Result<String, SessionError> {
        let text = serde_json::to_string(self).map_err(|e| SessionError::Protocol(e.to_string()))?;
        if text.len() > MAX_FRAME_BYTES {
            return Err(SessionError::TooLarge(format!("a frame of {} bytes (the most is {MAX_FRAME_BYTES})", text.len())));
        }
        Ok(text)
    }

    /// Reads a frame meant for `session`, refusing other versions and sessions, oversized frames
    /// and anything malformed.
    pub fn decode(frame: &str, session: &str) -> Result<Envelope, SessionError> {
        if frame.len() > MAX_FRAME_BYTES {
            return Err(SessionError::TooLarge(format!("a frame of {} bytes (the most is {MAX_FRAME_BYTES})", frame.len())));
        }
        let header: Header = serde_json::from_str(frame).map_err(|e| SessionError::Protocol(e.to_string()))?;
        if header.v != PROTOCOL_VERSION {
            return Err(SessionError::Version { got: header.v, want: PROTOCOL_VERSION });
        }
        if header.session != session {
            return Err(SessionError::OtherSession);
        }
        serde_json::from_str(frame).map_err(|e| SessionError::Protocol(e.to_string()))
    }
}

/// How a browser window joins: which window it is and which session, from its URL query
/// (`?window=scene&session=3f9a`). No session: the window starts a new one and hosts it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub role: WindowRole,
    pub session: Option<String>,
}

impl Launch {
    /// Reads `?window=<scene|object|game>&session=<id>` (the leading `?` is optional). A missing
    /// or unknown window role means the Scene Editor; an invalid session id is ignored.
    pub fn from_query(query: &str) -> Launch {
        let mut role = WindowRole::Scene;
        let mut session = None;
        for pair in query.trim_start_matches('?').split('&') {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            match key {
                "window" => role = WindowRole::parse(value).unwrap_or(WindowRole::Scene),
                "session" if valid_session_id(value) => session = Some(value.to_owned()),
                _ => {}
            }
        }
        Launch { role, session }
    }

    /// The query that opens `role` in `session` (to append to the page's path).
    pub fn query(role: WindowRole, session: &str) -> String {
        format!("?window={}&session={}", role.as_str(), session)
    }
}
