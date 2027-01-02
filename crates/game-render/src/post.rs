//! After the camera passes: the HDR frame, the mip-chained scene copy that glass refracts,
//! bloom, the composite (bloom, tone mapping, sRGB), and FXAA.
//!
//! Every pass is a render pass over one full-target triangle (WebGL2 has no compute). Each
//! blur level is its own texture, so no pass samples the texture it draws into, except the scene
//! copy's mips, which read the level above the one drawn.
use std::collections::HashMap;

use crate::ibl::{HDR_FORMAT, fullscreen_pipeline};
use crate::scene::{Bloom, Tonemap};
use crate::shader;

/// The intermediate FXAA reads: sRGB-encoded values in a plain RGBA8 texture.
pub const LDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// The most bloom levels (each half the last).
pub const MAX_BLOOM_LEVELS: u32 = 7;
/// The most mips of the scene copy glass samples (roughness picks among them).
pub const MAX_COPY_MIPS: u32 = 6;

/// What the post targets are made for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PostShape {
    pub width: u32,
    pub height: u32,
    /// An HDR frame (bloom, glass).
    pub hdr: bool,
    pub bloom_levels: u32,
    pub copy: bool,
    pub fxaa: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Copy,
    Down,
    Up,
    Composite,
    Fxaa,
}

/// One post pass's inputs: its uniform and bind group.
struct Step {
    uniform: wgpu::Buffer,
    group: wgpu::BindGroup,
}

struct Targets {
    shape: PostShape,
    hdr: Option<wgpu::TextureView>,
    ldr: Option<wgpu::TextureView>,
    bloom: Vec<(wgpu::TextureView, u32, u32)>,
    copy: Option<(wgpu::TextureView, Vec<wgpu::TextureView>)>,
    down: Vec<Step>,
    up: Vec<Step>,
    copy_steps: Vec<Step>,
    composite: Option<Step>,
    fxaa: Option<Step>,
}

pub(crate) struct Post {
    layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    module: wgpu::ShaderModule,
    sampler: wgpu::Sampler,
    black: wgpu::TextureView,
    pipelines: HashMap<(Kind, wgpu::TextureFormat), wgpu::RenderPipeline>,
    targets: Option<Targets>,
    /// Bumped whenever the scene copy is made again (frame bind groups refer to it).
    pub generation: u64,
}

fn step_uniform(a: [f32; 4], b: [f32; 4]) -> Vec<u8> {
    a.iter().chain(b.iter()).flat_map(|v| (if v.is_finite() { *v } else { 0.0 }).to_le_bytes()).collect()
}

impl Post {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Post {
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("game_post"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                },
                texture(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                texture(3),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("game_post"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("game_post"),
            source: wgpu::ShaderSource::Wgsl(shader::post_module().into()),
        });
        let sampler = linear_clamp_sampler(device, "game_post");
        let black = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("game_black"),
            size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: LDR_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            black.as_image_copy(),
            &[0, 0, 0, 255],
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4), rows_per_image: Some(1) },
            wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        );
        let black = black.create_view(&wgpu::TextureViewDescriptor::default());
        Post { layout, pipeline_layout, module, sampler, black, pipelines: HashMap::new(), targets: None, generation: 0 }
    }

    /// A black 2D texture (bound in place of a scene copy that is not there).
    pub fn black(&self) -> &wgpu::TextureView {
        &self.black
    }

    /// Makes the targets for `shape` (again only when it changed).
    pub fn ensure(&mut self, device: &wgpu::Device, shape: PostShape) {
        if self.targets.as_ref().is_some_and(|t| t.shape == shape) {
            return;
        }
        let old_copy = self.targets.as_ref().is_some_and(|t| t.copy.is_some());
        let texture = |w: u32, h: u32, format, mips: u32, label| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: w.max(1), height: h.max(1), depth_or_array_layers: 1 },
                mip_level_count: mips,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        };
        let (w, h) = (shape.width, shape.height);
        let hdr = shape.hdr.then(|| texture(w, h, HDR_FORMAT, 1, "game_hdr").create_view(&wgpu::TextureViewDescriptor::default()));
        let ldr = shape.fxaa.then(|| texture(w, h, LDR_FORMAT, 1, "game_ldr").create_view(&wgpu::TextureViewDescriptor::default()));
        let mut bloom = Vec::new();
        if shape.hdr {
            for level in 1..=shape.bloom_levels {
                let (bw, bh) = ((w >> level).max(1), (h >> level).max(1));
                bloom.push((texture(bw, bh, HDR_FORMAT, 1, "game_bloom").create_view(&wgpu::TextureViewDescriptor::default()), bw, bh));
            }
        }
        let copy = (shape.hdr && shape.copy).then(|| {
            let mips = (w.max(h).max(1).ilog2() + 1).min(MAX_COPY_MIPS);
            let t = texture(w, h, HDR_FORMAT, mips, "game_scene_copy");
            let levels = (0..mips)
                .map(|m| t.create_view(&wgpu::TextureViewDescriptor { base_mip_level: m, mip_level_count: Some(1), ..Default::default() }))
                .collect::<Vec<_>>();
            (t.create_view(&wgpu::TextureViewDescriptor::default()), levels)
        });
        let step = |source: &wgpu::TextureView, bloom: &wgpu::TextureView| {
            let uniform = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("game_post"),
                size: 32,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("game_post"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(source) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                    wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(bloom) },
                ],
            });
            Step { uniform, group }
        };
        let black = &self.black;
        let mut down = Vec::new();
        let mut up = Vec::new();
        let mut copy_steps = Vec::new();
        let mut composite = None;
        if let Some(hdr) = &hdr {
            for i in 0..bloom.len() {
                let source = if i == 0 { hdr } else { bloom.get(i - 1).map_or(black, |b| &b.0) };
                down.push(step(source, black));
            }
            for i in 1..bloom.len() {
                up.push(step(bloom.get(i).map_or(black, |b| &b.0), black));
            }
            if let Some((_, levels)) = &copy {
                for m in 0..levels.len() {
                    let source = if m == 0 { hdr } else { levels.get(m - 1).unwrap_or(hdr) };
                    copy_steps.push(step(source, black));
                }
            }
            composite = Some(step(hdr, bloom.first().map_or(black, |b| &b.0)));
        }
        let fxaa = ldr.as_ref().map(|l| step(l, black));
        if copy.is_some() || old_copy {
            self.generation += 1;
        }
        self.targets = Some(Targets { shape, hdr, ldr, bloom, copy, down, up, copy_steps, composite, fxaa });
    }

    /// The HDR frame's view (the camera passes' target or resolve target).
    pub fn hdr_view(&self) -> Option<&wgpu::TextureView> {
        self.targets.as_ref()?.hdr.as_ref()
    }

    pub fn ldr_view(&self) -> Option<&wgpu::TextureView> {
        self.targets.as_ref()?.ldr.as_ref()
    }

    /// The scene copy (all mips) and its last mip, when the targets have one.
    pub fn copy_view(&self) -> Option<(&wgpu::TextureView, u32)> {
        let (view, levels) = self.targets.as_ref()?.copy.as_ref()?;
        Some((view, levels.len().saturating_sub(1) as u32))
    }

    fn pipeline(&mut self, device: &wgpu::Device, kind: Kind, format: wgpu::TextureFormat) {
        let (layout, module) = (&self.pipeline_layout, &self.module);
        self.pipelines.entry((kind, format)).or_insert_with(|| {
            let (entry, blend) = match kind {
                Kind::Copy => ("sc_copy_fs", None),
                Kind::Down => ("sc_bloom_down_fs", None),
                Kind::Up => (
                    "sc_bloom_up_fs",
                    Some(wgpu::BlendState {
                        color: wgpu::BlendComponent {
                            src_factor: wgpu::BlendFactor::One,
                            dst_factor: wgpu::BlendFactor::One,
                            operation: wgpu::BlendOperation::Add,
                        },
                        alpha: wgpu::BlendComponent::REPLACE,
                    }),
                ),
                Kind::Composite => ("sc_composite_fs", None),
                Kind::Fxaa => ("sc_fxaa_fs", None),
            };
            fullscreen_pipeline(device, "game_post", layout, module, entry, format, blend)
        });
    }

    fn run(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        kind: Kind,
        format: wgpu::TextureFormat,
        step: &Step,
        into: &wgpu::TextureView,
        load: bool,
    ) -> bool {
        let Some(pipeline) = self.pipelines.get(&(kind, format)) else { return false };
        let load = if load { wgpu::LoadOp::Load } else { wgpu::LoadOp::Clear(wgpu::Color::BLACK) };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("game_post"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: into,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load, store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &step.group, &[]);
        pass.draw(0..3, 0..1);
        true
    }

    /// Copies the HDR frame into the scene copy and fills its mips. Returns the passes run.
    pub fn copy_scene(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, encoder: &mut wgpu::CommandEncoder) -> u32 {
        self.pipeline(device, Kind::Copy, HDR_FORMAT);
        let Some(t) = &self.targets else { return 0 };
        let Some((_, levels)) = &t.copy else { return 0 };
        let mut passes = 0;
        for (m, (step, into)) in t.copy_steps.iter().zip(levels).enumerate() {
            let (sw, sh) = ((t.shape.width >> m.saturating_sub(1)).max(1), (t.shape.height >> m.saturating_sub(1)).max(1));
            queue.write_buffer(&step.uniform, 0, &step_uniform([1.0 / sw as f32, 1.0 / sh as f32, 0.0, 1.0], [0.0; 4]));
            passes += u32::from(self.run(encoder, Kind::Copy, HDR_FORMAT, step, into, false));
        }
        passes
    }

    /// Bloom (when `bloom` is on), then the composite into `out` (tone mapped, sRGB-encoded
    /// unless `out_format` encodes itself). Returns the passes run.
    #[allow(clippy::too_many_arguments)]
    pub fn finish_hdr(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        bloom: Option<&Bloom>,
        tonemap: Tonemap,
        out: &wgpu::TextureView,
        out_format: wgpu::TextureFormat,
    ) -> u32 {
        for (kind, format) in [(Kind::Down, HDR_FORMAT), (Kind::Up, HDR_FORMAT), (Kind::Composite, out_format)] {
            self.pipeline(device, kind, format);
        }
        let Some(t) = &self.targets else { return 0 };
        let mut passes = 0;
        let levels = t.bloom.len();
        let bloom = bloom.filter(|_| levels > 0);
        if let Some(b) = bloom {
            let finite = |v: f32, d: f32| if v.is_finite() { v } else { d };
            let threshold = finite(b.threshold, 1.0).clamp(0.0, 1000.0);
            let knee = finite(b.knee, 0.5).clamp(0.0, 100.0);
            for (i, step) in t.down.iter().enumerate() {
                let (sw, sh) = if i == 0 { (t.shape.width, t.shape.height) } else { t.bloom.get(i - 1).map_or((1, 1), |b| (b.1, b.2)) };
                let first = if i == 0 { 1.0 } else { 0.0 };
                queue.write_buffer(&step.uniform, 0, &step_uniform([1.0 / sw as f32, 1.0 / sh as f32, first, 1.0], [threshold, knee, 0.0, 0.0]));
                if let Some((into, _, _)) = t.bloom.get(i) {
                    passes += u32::from(self.run(encoder, Kind::Down, HDR_FORMAT, step, into, false));
                }
            }
            // Smallest first: each level adds the tent-filtered level below it.
            for i in (0..t.up.len()).rev() {
                let Some(step) = t.up.get(i) else { continue };
                let (sw, sh) = t.bloom.get(i + 1).map_or((1, 1), |b| (b.1, b.2));
                queue.write_buffer(&step.uniform, 0, &step_uniform([1.0 / sw as f32, 1.0 / sh as f32, 0.0, 1.0], [0.0; 4]));
                if let Some((into, _, _)) = t.bloom.get(i) {
                    passes += u32::from(self.run(encoder, Kind::Up, HDR_FORMAT, step, into, true));
                }
            }
        }
        if let Some(step) = &t.composite {
            let intensity = match bloom {
                Some(b) if b.intensity.is_finite() => b.intensity.clamp(0.0, 8.0) / levels.max(1) as f32,
                _ => 0.0,
            };
            let exponential = if tonemap == Tonemap::Exponential { 1.0 } else { 0.0 };
            let encode = if out_format.is_srgb() { 0.0 } else { 1.0 };
            queue.write_buffer(&step.uniform, 0, &step_uniform([0.0; 4], [intensity, exponential, encode, 0.0]));
            passes += u32::from(self.run(encoder, Kind::Composite, out_format, step, out, false));
        }
        passes
    }

    /// FXAA from the display intermediate into `out`. Returns the passes run.
    pub fn fxaa(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        out: &wgpu::TextureView,
        out_format: wgpu::TextureFormat,
    ) -> u32 {
        self.pipeline(device, Kind::Fxaa, out_format);
        let Some(t) = &self.targets else { return 0 };
        let Some(step) = &t.fxaa else { return 0 };
        let decode = if out_format.is_srgb() { 1.0 } else { 0.0 };
        queue.write_buffer(
            &step.uniform,
            0,
            &step_uniform([1.0 / t.shape.width as f32, 1.0 / t.shape.height as f32, 0.0, 0.0], [0.0, 0.0, decode, 0.0]),
        );
        u32::from(self.run(encoder, Kind::Fxaa, out_format, step, out, false))
    }
}

/// Linear filtering with mipmaps, clamped at the edges.
pub(crate) fn linear_clamp_sampler(device: &wgpu::Device, label: &str) -> wgpu::Sampler {
    device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some(label),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        address_mode_w: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        ..Default::default()
    })
}

/// How many bloom levels a `width` × `height` frame gets for a radius of 0..1.
pub(crate) fn bloom_levels(width: u32, height: u32, radius: f32) -> u32 {
    let most = width.min(height).max(1).ilog2().saturating_sub(1).clamp(1, MAX_BLOOM_LEVELS);
    let r = if radius.is_finite() { radius.clamp(0.0, 1.0) } else { 1.0 };
    ((most as f32 * r).round() as u32).clamp(1, most)
}
