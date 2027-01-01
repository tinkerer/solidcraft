//! Game audio for SolidCraft games: the `audio_source` component made audible.
//!
//! - [`clip`]: decoded sound ([`Clip`]) and the WAV reader and writer.
//! - [`synth`]: procedural sounds from parameters (engine hum, impacts, clicks, glass, booms,
//!   tones), so CAD games need no sample files.
//! - [`spatial`]: distance fall-off and stereo pan from the listening camera.
//! - [`mixer`]: the software mixer the native player and headless runs use.
//! - [`director`]: reads the world each frame (audio sources, spawns, despawns and the `audio.*`
//!   messages behaviours send) and says what to play as [`AudioCommand`]s. A backend (the mixer,
//!   or WebAudio in the web player) carries them out, so both sound the same.
//!
//! See docs/game-engine/wiki/audio.md.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

extern crate solidcraft_game_core as game_core;

pub mod clip;
pub mod director;
pub mod mixer;
pub mod spatial;
pub mod synth;

pub use clip::{Clip, decode_wav, encode_wav};
pub use director::{AudioDirector, ClipData, DirectorStats, MESSAGE_MASTER, MESSAGE_PLAY, MESSAGE_SET, MESSAGE_STOP, MESSAGE_STOP_ALL};
pub use mixer::{Mixer, MixerStats, soft_limit};
pub use spatial::{Listener, distance_gain, pan_gains, spatialize};
pub use synth::{SynthKind, SynthSpec};

/// The most voices that play at once (the oldest one-shot gives way to a new sound).
pub const MAX_VOICES: usize = 64;
/// The most distinct clips one game may load.
pub const MAX_CLIPS: usize = 256;
/// The range of a voice's loudness.
pub const MAX_GAIN: f32 = 4.0;
/// The range of a voice's pitch (playback speed): four octaves down to four up.
pub const MIN_PITCH: f32 = 0.0625;
pub const MAX_PITCH: f32 = 16.0;

/// Which clip: an index into the director's clip table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ClipId(pub u32);

/// One playing sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VoiceId(pub u64);

/// What a backend does: the director's output, the same for the native mixer and WebAudio.
#[derive(Debug, Clone, PartialEq)]
pub enum AudioCommand {
    /// Start `clip` as `voice`. `gain` 0..4, `pan` -1..1 (equal-power), `pitch` as playback speed.
    Play { voice: VoiceId, clip: ClipId, gain: f32, pan: f32, pitch: f32, looping: bool },
    /// Glide a playing voice to new settings.
    Update { voice: VoiceId, gain: f32, pan: f32, pitch: f32 },
    /// Fade a voice out and drop it.
    Stop { voice: VoiceId },
    /// Fade every voice out.
    StopAll,
    /// Overall loudness, 0..4.
    Master { volume: f32 },
}

/// Why a clip could not be read or made.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum AudioError {
    #[error("{0}")]
    BadClip(String),
    #[error("no sound {0:?} in the game's sounds/ folder")]
    NoClip(String),
}

/// A loudness clamped to 0..=[`MAX_GAIN`] (non-finite: silent).
pub fn clamp_gain(g: f32) -> f32 {
    if g.is_finite() { g.clamp(0.0, MAX_GAIN) } else { 0.0 }
}

/// A pitch clamped to [`MIN_PITCH`]..=[`MAX_PITCH`] (non-finite: 1).
pub fn clamp_pitch(p: f32) -> f32 {
    if p.is_finite() { p.clamp(MIN_PITCH, MAX_PITCH) } else { 1.0 }
}

#[cfg(test)]
mod tests;
