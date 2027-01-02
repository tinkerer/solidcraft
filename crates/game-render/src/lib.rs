//! The game renderer on wgpu: meshes, PBR and custom WGSL materials, lights, shadows and cameras, native and WebGL2/WebGPU.
//!
//! Part of SolidCraft's game engine: see GameEngine.md and docs/game-engine/wiki/rendering.md.
//!
//! A frame is a [`RenderScene`]: [`DrawInstance`]s (a shared [`RenderMesh`], a shared
//! [`RenderMaterial`] and a world matrix), [`RenderCamera`]s, [`RenderLight`]s and an
//! [`Environment`]. [`build_render_scene`] makes one from a `game_core::Scene` and its baked
//! [`SceneAssets`]. A [`GameRenderer`] draws it into any [`Target`] texture view (a window's
//! surface, an egui paint target, an [`Offscreen`] texture read back as RGBA8).
//!
//! Conventions: world +Z is up (as the game's gravity), metres; matrices are column-major
//! `[f32; 16]`; a camera looks along its local −Z with +Y up on screen; lights shine along their
//! local −Z. Depth is reversed (near 1, far 0).
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

extern crate solidcraft_game_core as game_core;

pub mod environment;
mod ibl;
mod material;
pub mod math;
mod mesh;
mod offscreen;
mod post;
mod renderer;
mod scene;
pub mod shader;

pub use environment::EnvironmentMap;
pub use ibl::HDR_FORMAT;
pub use material::{AlphaMode, ColorSpace, CustomShader, MAX_CUSTOM_WGSL, MAX_TEXTURE_SIDE, RenderMaterial, RenderTexture, Wrap};
pub use mesh::{MAX_MESH_VERTICES, RenderMesh, VERTEX_BYTES};
pub use offscreen::{OFFSCREEN_FORMAT, Offscreen};
pub use renderer::{AntiAliasing, DEPTH_FORMAT, FrameStats, GameRenderer, INSTANCE_BYTES, MAX_LIGHTS, RendererSettings, Target};
pub use scene::{
    Bloom, DAYLIGHT_EXPOSURE, DrawInstance, Environment, Fog, RenderCamera, RenderLight, RenderScene, SceneAssets, Sky, Tonemap, build_render_scene,
};
pub use shader::CUSTOM_SHADER_CONTRACT;

/// What went wrong; nothing the renderer is given makes it panic.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum RenderError {
    #[error("mesh: {0}")]
    Mesh(String),
    #[error("texture: {0}")]
    Texture(String),
    #[error("shader: {0}")]
    Shader(String),
    #[error("render target: {0}")]
    Target(String),
    #[error("GPU: {0}")]
    Gpu(String),
}

#[cfg(test)]
mod tests;
