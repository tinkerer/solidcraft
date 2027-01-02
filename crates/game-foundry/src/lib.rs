//! Foundry Front, SolidCraft's sample real-time strategy game (docs/game-engine/wiki/games/foundry-front.md).
//!
//! Every unit and building is a CAD design; each unit's bill of materials comes from its
//! design's assembly tree, and each side's factory is a `game-erp` [`Economy`](solidcraft_game_erp::Economy):
//! ordering a unit runs MRP over that tree, work orders wait for their whole kit of refined ore
//! and take their routing time on work centres, and power plants decide how many machines run.
//!
//! The game is two Rust behaviours on the game world ([`system::ENTRIES`]): `foundry_camera`
//! (the command camera) and `foundry_front` (everything else: selection and orders, harvesting,
//! combat, factories, the enemy AI and the HUD text). It is deterministic: the same game, seed
//! and inputs give the same match, and the ERP runs on integer milliseconds from the tick count.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

pub mod ai;
pub mod camera;
pub mod config;
pub mod economy;
pub mod hud;
pub mod report;
pub mod sim;
pub mod system;
pub mod view;

#[cfg(test)]
mod tests;

pub use config::{Kind, Rules, Side, UnitSpec};
pub use sim::FoundryFront;
pub use system::{Behaviour, FoundrySystem};
