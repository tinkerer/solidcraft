//! Game materials: physical materials tied to CAD material data, PBR surfaces, UV mapping,
//! textures and shader graphs compiled to WGSL.
//!
//! Part of SolidCraft's game engine: see GameEngine.md and docs/game-engine/wiki/materials.md.
//!
//! - [`PhysicalMaterial`]: density, friction, restitution and hardness, looked up from the CAD
//!   material name a baked part carries.
//! - [`PbrSurface`]: a metal-roughness surface with texture maps, clearcoat and alpha modes.
//! - [`apply_uv_mapping`]: fills a baked mesh's UVs by planar, box, cylindrical or spherical
//!   projection, or normalises the B-rep face parameters it was baked with.
//! - [`ProceduralTexture`]: checker, noise, brushed metal, camouflage, brick and wood images.
//! - [`ShaderGraph`]: node graphs compiled to WGSL; hand-written WGSL is accepted too. Both are
//!   checked with naga against the fixed renderer interface in [`wgsl`].
//! - [`GameMaterial`]: all of the above as one JSON file (`materials/*.json` in a game), and the
//!   [`starter_materials`] library.
//!
//! No GPU code lives here: the renderer consumes [`CompiledMaterial`].
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

mod color;
mod error;
pub mod graph;
mod material;
mod physical;
mod surface;
pub mod texture;
pub mod uv;
pub mod wgsl;

pub use color::{Rgba, Rgba8, linear_to_srgb, srgb_to_linear};
pub use error::{MaterialError, Result, WgslLocation};
pub use graph::{GraphNode, Link, NodeOp, ShaderGraph};
pub use material::{
    CompiledMaterial, GameMaterial, MAX_MATERIAL_JSON, ShaderSource, TextureBinding, starter_files, starter_material, starter_materials,
};
pub use physical::{CAD_PHYSICAL, CombineRule, ContactPair, PhysicalMaterial};
pub use surface::{AlphaMode, ColorSpace, Filter, PbrSurface, Sampler, TextureRef, TextureSource, UvTransform, Wrap};
pub use texture::{ProceduralTexture, RgbaImage};
pub use uv::{FaceUvNormalize, UvMapping, UvProjection, UvReport, apply_uv_mapping};
