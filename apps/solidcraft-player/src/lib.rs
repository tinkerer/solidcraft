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
//! - [`providers`]: the Logic Graph (`game-logic`) and TypeScript (`game-script`) providers.
//! - [`hud`]: text the game shows over the view (`hud` messages, graph prints, behaviour errors).
//! - [`renderer`]: the [`renderer::Renderer`] trait and the built-in flat-shaded wgpu renderer,
//!   the fallback when the game renderer cannot start.
//! - [`gpu`] and [`materials`]: the PBR game renderer (`crates/game-render`) behind the same
//!   trait, with the game's `materials/*.json` (`crates/game-material`) turned into its materials.
//! - [`host`]: the window-independent part of a host: play modes, the camera ([`camera`]), the
//!   animation transport ([`transport`]), picking ([`pick`]), using objects' controls, and the
//!   overlay's model ([`ui`]).
//! - `native` (winit window) and `web` (canvas and `requestAnimationFrame`) hosts.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

extern crate solidcraft_game_core as game_core;
extern crate solidcraft_game_logic as game_logic;
extern crate solidcraft_game_material as game_material;
extern crate solidcraft_game_render as game_render;
extern crate solidcraft_game_script as game_script;

pub mod bundle;
pub mod camera;
pub mod demo;
pub mod frame;
pub mod gpu;
pub mod headless;
pub mod host;
pub mod hud;
pub mod input;
pub mod logger;
pub mod materials;
pub mod pick;
pub mod player;
pub mod providers;
pub mod renderer;
pub mod systems;
pub mod transport;
pub mod ui;
pub mod ui_html;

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
