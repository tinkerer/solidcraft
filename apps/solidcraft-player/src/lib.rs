//! SolidCraft's standalone game player (GameEngine.md, docs/game-engine/wiki/player.md).
//!
//! The player runs a *built* game: `game.json` (a [`game_core::Game`]) and the CAD the build
//! step baked into `baked/*.json` ([`game_core::BakedModel`]). It has no CAD kernel. A game comes
//! as a folder, as a `.scgame` zip of that folder, or (on the web) through a `player.json`
//! manifest; with none, the player runs a small built-in demo.
//!
//! The pieces, from the data up:
//! - [`bundle`]: loading and checking a game (sizes are bounded; every file is hostile input).
//! - [`player`]: a [`game_core::World`] with its systems, stepped at the scene's fixed rate.
//! - [`systems`]: where behaviour comes from. [`systems::SystemProvider`] is the extension point
//!   the Logic Graph, TypeScript and physics crates plug into; the player ships a few Rust
//!   behaviours of its own ([`systems::RustBehaviours`]).
//! - [`input`]: window, keyboard, pointer and gamepad input named as `key:W`, `mouse:left`,
//!   `pad:south`, `axis:pad_left_x`, the bindings a game's input map uses.
//! - [`frame`]: what to draw this frame (camera, meshes with world matrices, lights), without a
//!   GPU, so it is tested headless.
//! - [`renderer`]: the [`renderer::Renderer`] trait and the built-in flat-shaded wgpu renderer.
//!   The full game renderer (`crates/game-render`) plugs in behind the same trait.
//! - [`hud`]: the text overlay a game publishes in a `hud` component (the web host draws it).
//! - `native` (winit window) and `web` (canvas and `requestAnimationFrame`) hosts.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

extern crate solidcraft_game_core as game_core;
extern crate solidcraft_game_foundry as game_foundry;

pub mod bundle;
pub mod demo;
pub mod frame;
pub mod headless;
pub mod hud;
pub mod input;
pub mod logger;
pub mod player;
pub mod renderer;
pub mod systems;

#[cfg(not(target_arch = "wasm32"))]
pub mod native;
#[cfg(target_arch = "wasm32")]
pub mod web;

/// Why the player could not load or run a game.
#[derive(Debug, thiserror::Error)]
pub enum PlayerError {
    #[error("{0}")]
    Game(#[from] game_core::GameError),
    #[error("reading {path}: {message}")]
    Read { path: String, message: String },
    #[error("the bundle is not valid: {0}")]
    Bundle(String),
    #[error("graphics: {0}")]
    Gpu(String),
    #[error("{0}")]
    Usage(String),
}

#[cfg(test)]
mod tests;
