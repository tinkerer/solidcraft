//! Builds a game: bakes CAD designs to meshes and colliders, packs scenes, materials and scripts into a bundle for the native and web players.
//!
//! Part of SolidCraft's game engine: see GameEngine.md and docs/game-engine/wiki/build.md.
//!
//! - [`bundle`]: the `.scgame` format (a zip of the built game) and `player.json`. This part needs
//!   no CAD kernel: the player depends on this crate with `default-features = false`.
//! - [`hull`]: convex hulls and convex pieces for moving colliders.
//! - `bake` (feature `bake`): a design opened through the engine and baked to a
//!   [`solidcraft_game_core::BakedModel`].
//! - `build` (feature `bake`): a game folder built into a bundle and a player folder.
//! - [`package`]: standalone packages: the bundle beside the native or web player, with an icon,
//!   a launcher, a zip and a one-file form. Needs no kernel.
//! - `COMMANDS` (feature `bake`): the engine commands `game.bake`, `game.build` and `game.export`.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

#[cfg(feature = "bake")]
mod bake;
#[cfg(feature = "bake")]
mod build;
pub mod bundle;
#[cfg(feature = "bake")]
mod commands;
mod error;
pub mod hull;
pub mod package;

#[cfg(feature = "bake")]
pub use bake::{
    BAKER_VERSION, BakeOptions, Baked, HullMode, MAX_TOLERANCE_MM, MIN_TOLERANCE_MM, ROOT_PART, bake_design_bytes, bake_session, digest, open_design,
};
#[cfg(feature = "bake")]
pub use build::{
    BuildOptions, BuildReport, BuiltModel, ExportOptions, ExportReport, NATIVE_PLAYER, Target, WEB_PLAYER_FILES, build_game, bundle_game, cad_models,
    export_game,
};
pub use bundle::{BakedEntry, Bundle, BundleManifest, PlayerManifest};
#[cfg(feature = "bake")]
pub use commands::COMMANDS;
pub use error::BuildError;

/// The chord tolerance a CAD model that asks for none is meshed at, in millimetres.
pub const DEFAULT_TOLERANCE_MM: f64 = 0.25;

#[cfg(test)]
mod tests;
