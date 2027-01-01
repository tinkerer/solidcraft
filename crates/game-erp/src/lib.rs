//! Game economy on real manufacturing: bills of materials, inventory, work orders, routings and factory simulation.
//!
//! Part of SolidCraft's game engine: see GameEngine.md and docs/game-engine/wiki/erp.md.
//!
//! A faction's [`Catalog`] holds items, multi-level bills of materials (built by hand or from a
//! CAD assembly tree with [`assembly::build_catalog`]), routings and work centres. An
//! [`Economy`] adds stock per factory, resource nodes to buy raw materials from, work and purchase
//! orders, and [`Economy::step`], a deterministic factory simulation. [`mrp::run`] plans what to
//! make and buy, [`costing::roll_up`] gives standard costs and [`report`] renders markdown.
//!
//! All state is integer or fixed point ([`Qty`], [`Money`], milliseconds), ordered maps only, so
//! lockstep peers agree and [`Economy::checksum`] can detect a desync.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

pub mod assembly;
pub mod catalog;
pub mod costing;
pub mod error;
pub mod inventory;
pub mod mrp;
pub mod qty;
pub mod report;
pub mod sample;
pub mod sim;

pub use catalog::{
    Bom, BomLine, Catalog, Item, ItemId, ItemKind, LocationId, LotSizing, NodeId, Operation, Routing, Shifts, Uom, WorkCentre, WorkCentreId,
};
pub use error::ErpError;
pub use inventory::Inventory;
pub use qty::{Millis, Money, Qty};
pub use sim::{Economy, Event, ResourceNode, WoStatus};
