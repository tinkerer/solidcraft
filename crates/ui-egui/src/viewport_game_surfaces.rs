//! Low-resolution material maps for the interactive viewport. Each map uses the
//! definition-local projection saved in the render setup, carried by the rigid body.
use super::*;
use solidcraft_engine::io::{SurfaceMap, SurfacePlan};
use std::collections::HashMap;

const EDGE: usize = 32;
const PIXELS: usize = EDGE * EDGE;

pub(super) struct Surface {
    plan: SurfacePlan,
    flags: u32,
    pixels: Vec<[u8; 4]>,
}

pub(super) fn prepare(session: &solidcraft_engine::Session) -> HashMap<String, Surface> {
    let mut images = HashMap::new();
    session
        .game_surface_plans()
        .into_iter()
        .filter_map(|plan| {
            let mut map = |source: &Option<SurfaceMap>| {
                let source = source.as_ref()?;
                images
                    .entry(source.sha256.clone())
                    .or_insert_with(|| {
                        let img = image::load_from_memory(&source.bytes).ok()?;
                        Some(std::sync::Arc::new(img.resize_exact(EDGE as u32, EDGE as u32, image::imageops::FilterType::Triangle).to_rgba8()))
                    })
                    .clone()
            };
            let (color, rough, metal, normal) = (map(&plan.base_color), map(&plan.roughness), map(&plan.metallic), map(&plan.normal));
            let flags =
                u32::from(color.is_some()) | u32::from(rough.is_some()) << 1 | u32::from(metal.is_some()) << 2 | u32::from(normal.is_some()) << 3;
            if flags == 0 {
                return None;
            }
            let mut pixels = vec![[0; 4]; 2 * PIXELS];
            let (colors, data) = pixels.split_at_mut(PIXELS);
            for (i, (albedo, parameters)) in colors.iter_mut().zip(data).enumerate() {
                let x = (i % EDGE) as u32;
                let y = (i / EDGE) as u32;
                let sample = |img: &Option<std::sync::Arc<image::RgbaImage>>| img.as_ref().and_then(|v| v.get_pixel_checked(x, y)).map(|p| p.0);
                *albedo = sample(&color).unwrap_or([255; 4]);
                albedo[3] = sample(&rough).map_or(128, |p| p[0]);
                *parameters = sample(&normal).unwrap_or([128, 128, 255, 0]);
                for component in &mut parameters[..2] {
                    *component = (127.5 + (f64::from(*component) - 127.5) * plan.normal_strength).round() as u8;
                }
                parameters[3] = sample(&metal).map_or(0, |p| p[0]);
            }
            Some((plan.world.clone(), Surface { plan, flags, pixels }))
        })
        .collect()
}

impl Surface {
    pub(super) fn attach(
        &self,
        palette: &mut crate::gpu::Palette,
        slots: &crate::scene_palette::BodySlots,
        body: &solidcraft_engine::doc::ModelBody,
    ) {
        use solidcraft_viewport_gpu::view::{MAX_PALETTE, SurfaceTile};
        let first = palette.len();
        if first.saturating_add(self.pixels.len()) > MAX_PALETTE {
            return;
        }
        let vector = |p: [f64; 3]| Vec3::new(p[0], p[1], p[2]);
        let mat = &body.source_transform;
        let origin = solidcraft_engine::doc::apply_point(mat, vector(self.plan.origin)).to_f32();
        let axis = |p| solidcraft_engine::doc::apply_vector(mat, vector(p)).to_f32();
        let axes = [axis(self.plan.u), axis(self.plan.v).map(|v| if self.plan.flip_v { -v } else { v })];
        let surface = SurfaceTile { code: ((first as u32) << 4) | self.flags, origin, axes };
        for &pixel in &self.pixels {
            palette.own_entry(pixel);
        }
        for slot in [slots.instance, slots.body].into_iter().chain((0..body.body.face_count()).map(|f| slots.face(f))) {
            let mut material = palette.materials().get(slot.0 as usize).copied().unwrap_or_default();
            if !material.pbr {
                material.roughness = 0.5;
            }
            material.surface = Some(surface);
            palette.set_material(slot, material);
        }
    }
}
