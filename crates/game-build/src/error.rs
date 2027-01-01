//! Why a build, bake or bundle was refused.
use solidcraft_game_core::GameError;

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum BuildError {
    /// A file could not be read or written.
    #[error("{path}: {message}")]
    Io { path: String, message: String },
    /// `game.json`, a scene or a baked model is not valid.
    #[error("{0}")]
    Game(GameError),
    /// A design could not be opened, evaluated or baked.
    #[error("{0}")]
    Design(String),
    /// A `.scgame` bundle or `player.json` is malformed.
    #[error("bundle: {0}")]
    Bundle(String),
    /// More than a bound allows (entries, bytes, vertices).
    #[error("{what} is larger than the limit of {limit}")]
    TooLarge { what: String, limit: u64 },
    /// The request itself is refused (a parameter out of range, a path outside the game).
    #[error("{0}")]
    Refused(String),
}

impl BuildError {
    #[cfg(feature = "bake")]
    pub(crate) fn io(path: impl AsRef<std::path::Path>, e: impl std::fmt::Display) -> BuildError {
        BuildError::Io { path: path.as_ref().display().to_string(), message: e.to_string() }
    }
}
