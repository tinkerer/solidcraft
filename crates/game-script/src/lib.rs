//! Game behaviours in TypeScript (the embedded script runtime) and Rust, with the typed game API they call.
//!
//! Part of SolidCraft's game engine: see GameEngine.md and docs/game-engine/wiki/scripting.md.
//!
//! - A **TypeScript behaviour** is a module in the game's `scripts/` folder that exports hooks
//!   (`onStart`, `onStep`, `onCollision`, `onTrigger`, `onMessage`). It runs on craft-script's
//!   sandboxed QuickJS-NG runtime, with per-step operation, memory, stack and wall-time limits, and
//!   calls the API declared in [`GAME_D_TS`] (`world`, `input`, `physics`, `time`, `random`).
//! - A **Rust behaviour** implements [`Behaviour`] and is registered by name in a
//!   [`BehaviourRegistry`]; `BehaviourSource::Script { language: Rust, entry }` names it. Its
//!   [`BehaviourCtx`] is the same API.
//! - [`ScriptSystem`] is the `game_core::System` that runs both, every fixed step. A failing
//!   behaviour is reported with its `file:line:column` and the world keeps running.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

mod api;
mod module;
mod rust;
mod system;
mod ts;

pub use api::{BehaviourCtx, ENGINE_MESSAGE_PREFIXES, ERROR_MESSAGE, IMPULSE_MESSAGE, Letter, Rng, is_engine_message};
pub use module::{BehaviourModule, HOOKS, ModuleError};
pub use rust::{Behaviour, BehaviourFactory, BehaviourRegistry};
pub use system::{BehaviourError, MAX_ERRORS, MAX_EVENTS_PER_OBJECT, ScriptSystem};
pub use ts::{GAME_D_TS, PRELUDE, maths, step_limits};

// The tests run scripts, so only where craft-script builds QuickJS (its Cargo.toml lists the rest).
#[cfg(all(test, not(any(all(target_os = "windows", target_arch = "x86"), target_os = "freebsd"))))]
mod tests;
