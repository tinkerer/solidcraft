//! The game renderer (`crates/game-render`: PBR, shadows, sky, textures) behind the player's
//! [`Renderer`] trait. Hosts try it first and fall back to [`crate::renderer::FlatRenderer`]
//! when it cannot start.
//!
//! The bundle's baked models and materials are prepared once ([`SceneAssets`]); each frame
//! builds a `RenderScene` from the live scene. A scene with no camera is seen through the
//! player's framing camera, and one with no light gets the player's default sun, as with the
//! flat renderer.
use std::collections::{BTreeMap, BTreeSet};

use game_core::{Component, Transform};
use game_material::apply_uv_mapping;
use game_render::{AntiAliasing, EnvironmentMap, GameRenderer, RenderCamera, RenderLight, RendererSettings, SceneAssets, Target, build_render_scene};

use crate::PlayerError;
use crate::bundle::Bundle;
use crate::frame::FrameScene;
use crate::materials::{game_materials, uv_mappings};
use crate::player::Player;
use crate::renderer::{RenderStats, RenderTarget, Renderer};

/// The sun's illuminance when the scene has no light of its own (lux): game-render's daylight
/// exposure shows a white matte surface facing it as white.
pub const DEFAULT_SUN_LUX: f32 = 10_000.0;
/// The most warnings logged by one renderer (the same warning is logged once).
const MAX_WARNINGS: usize = 64;

pub struct PbrRenderer {
    renderer: GameRenderer,
    assets: SceneAssets,
    warned: BTreeSet<String>,
}

/// The designs the game's objects name, each with the bundle's baked model for it. A part baked
/// without UVs gets them from the UV mapping of the material it is drawn with (the first object's
/// material component for that design, else the part's CAD material), so textures land on it.
fn prepare_assets(bundle: &Bundle, warnings: &mut Vec<String>) -> SceneAssets {
    let mut assets = SceneAssets::new();
    let objects = bundle.game.scenes.iter().flat_map(|s| s.objects.iter()).chain(bundle.game.prefabs.iter().flat_map(|p| p.objects.iter()));
    // design -> the material id its first object names, if any
    let mut designs: BTreeMap<String, Option<String>> = BTreeMap::new();
    for o in objects {
        let material = o.components.iter().find_map(|c| if let Component::Material(m) = c { Some(m.id.clone()) } else { None });
        for c in &o.components {
            if let Component::CadModel(cad) = c {
                let slot = designs.entry(cad.design.clone()).or_default();
                if slot.is_none() {
                    slot.clone_from(&material);
                }
            }
        }
    }
    let mappings = uv_mappings(bundle);
    for (design, material) in designs {
        let Some(model) = bundle.model_for(&design) else {
            warnings.push(format!("{design}: not baked into the bundle"));
            continue;
        };
        let mut model = model.clone();
        for part in &mut model.parts {
            if !part.mesh.uvs.is_empty() {
                continue;
            }
            let id = material.as_ref().or(part.cad_material.as_ref());
            if let Some(mapping) = id.and_then(|id| mappings.get(id))
                && let Err(e) = apply_uv_mapping(&mut part.mesh, mapping)
            {
                warnings.push(format!("{design} {}: UVs: {e}", part.path));
            }
        }
        if let Err(e) = assets.add_model(&design, &model) {
            warnings.push(format!("{design}: {e}"));
        }
    }
    for (id, m) in game_materials(bundle, warnings) {
        assets.add_material(&id, m);
    }
    add_environments(bundle, &mut assets, warnings);
    assets
}

/// Decodes each environment map the game's scenes name (`textures/*.hdr` in the bundle). One that
/// is missing or does not decode is reported; its scene is lit by the ambient hemisphere.
fn add_environments(bundle: &Bundle, assets: &mut SceneAssets, warnings: &mut Vec<String>) {
    let paths: BTreeSet<&str> = bundle.game.scenes.iter().filter_map(|s| s.settings.environment.as_deref()).filter(|p| !p.is_empty()).collect();
    for path in paths {
        match bundle.files.get(path) {
            Some(bytes) => match EnvironmentMap::from_hdr(bytes) {
                Ok(map) => assets.add_environment(path, std::sync::Arc::new(map)),
                Err(e) => warnings.push(format!("{path}: {e}")),
            },
            None => warnings.push(format!("{path}: the environment map is not in the bundle")),
        }
    }
}

impl PbrRenderer {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, bundle: &Bundle, settings: RendererSettings) -> PbrRenderer {
        let mut warnings = Vec::new();
        let assets = prepare_assets(bundle, &mut warnings);
        for w in warnings.iter().take(MAX_WARNINGS) {
            log::warn!("{w}");
        }
        PbrRenderer { renderer: GameRenderer::new(device, queue, settings), assets, warned: BTreeSet::new() }
    }

    /// Settings that every browser and GPU the player runs on can do.
    pub fn web_settings() -> RendererSettings {
        RendererSettings { antialiasing: AntiAliasing::Auto, shadow_map_size: 2048, shadows: true, hdr: true, environment_size: 256 }
    }

    fn warn(&mut self, w: String) {
        if self.warned.len() < MAX_WARNINGS && self.warned.insert(w.clone()) {
            log::warn!("{w}");
        }
    }
}

/// The player's framing camera as the game renderer's.
pub fn render_camera(frame: &FrameScene) -> RenderCamera {
    let c = &frame.camera;
    let transform = Transform { scale: [1.0; 3], ..c.transform }.to_matrix();
    RenderCamera {
        transform,
        projection: c.projection,
        near: c.near as f32,
        far: c.far as f32,
        priority: 0,
        viewport: [0.0, 0.0, 1.0, 1.0],
        clear_color: c.clear_color,
    }
}

/// The player's default light as the game renderer's.
pub fn render_light(frame: &FrameScene) -> RenderLight {
    RenderLight::directional(frame.light.direction, DEFAULT_SUN_LUX)
}

impl Renderer for PbrRenderer {
    fn name(&self) -> &str {
        "pbr"
    }

    fn render(&mut self, target: &RenderTarget<'_>, player: &Player) -> Result<RenderStats, PlayerError> {
        if target.width == 0 || target.height == 0 {
            return Ok(RenderStats::default());
        }
        let time = player.world.time as f32;
        let (mut scene, warnings) = build_render_scene(&player.world.scene, &self.assets, time);
        for w in warnings {
            self.warn(w);
        }
        if scene.cameras.is_empty() || scene.lights.is_empty() {
            let frame = player.frame_scene();
            if scene.cameras.is_empty() {
                scene.cameras.push(render_camera(&frame));
            }
            if scene.lights.is_empty() {
                scene.lights.push(render_light(&frame));
            }
        }
        let mut encoder = target.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("player_pbr") });
        let out = Target { view: target.view, format: target.format, width: target.width, height: target.height };
        let stats = self.renderer.render(target.device, target.queue, &mut encoder, out, &scene).map_err(|e| PlayerError::Gpu(e.to_string()))?;
        target.queue.submit([encoder.finish()]);
        for w in stats.warnings.iter().take(8) {
            self.warn(w.clone());
        }
        let triangles =
            scene.instances.iter().map(|i| i.indices.as_ref().map_or(i.mesh.triangle_count() as u64, |r| u64::from(r.end - r.start) / 3)).sum();
        Ok(RenderStats { draws: usize::try_from(stats.instances_drawn).unwrap_or(usize::MAX), triangles })
    }
}
