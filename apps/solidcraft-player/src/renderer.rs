//! Drawing a frame. Hosts hold a `Box<dyn Renderer>` and call it once per displayed frame with
//! the window's texture; the player's own [`FlatRenderer`] draws baked meshes flat-shaded with
//! one directional light, so the player runs before (and without) the full game renderer.
//!
//! The full renderer (`crates/game-render`, PBR, custom WGSL, shadows) plugs in by implementing
//! [`Renderer`]: build its `SceneAssets` from [`Bundle::models`], then each frame
//! `build_render_scene(&player.world.scene, &assets)` and `GameRenderer::render` into
//! [`RenderTarget::view`]. See docs/game-engine/wiki/player.md.
use std::collections::HashMap;

use crate::PlayerError;
use crate::bundle::Bundle;
use crate::frame::{FrameScene, normal_matrix};
use crate::player::Player;

/// The texture to draw into this frame and the device that owns it.
pub struct RenderTarget<'a> {
    pub device: &'a wgpu::Device,
    pub queue: &'a wgpu::Queue,
    pub view: &'a wgpu::TextureView,
    pub format: wgpu::TextureFormat,
    pub width: u32,
    pub height: u32,
}

/// What a frame drew.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RenderStats {
    pub draws: usize,
    pub triangles: u64,
}

pub trait Renderer {
    fn name(&self) -> &str;
    /// Draws the player's current scene into `target`.
    fn render(&mut self, target: &RenderTarget<'_>, player: &Player) -> Result<RenderStats, PlayerError>;
}

pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// Bytes per vertex: position and normal.
const VERTEX_BYTES: u64 = 24;
/// Bytes per instance: model matrix (4 columns), normal matrix (3 columns), colour.
const INSTANCE_BYTES: u64 = 128;
/// Bytes of the frame uniform: view-projection, light direction, light colour, ambient.
const FRAME_BYTES: u64 = 112;
/// The most instances drawn in one frame (the rest are skipped, with a warning once).
pub const MAX_INSTANCES: usize = 65_536;

const SHADER: &str = r#"
struct Frame {
    view_proj: mat4x4<f32>,
    light_dir: vec4<f32>,
    light_color: vec4<f32>,
    // rgb: ambient; w: 1 when the target stores sRGB (the hardware encodes), else 0.
    ambient: vec4<f32>,
};
@group(0) @binding(0) var<uniform> frame: Frame;

struct VsIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) m0: vec4<f32>,
    @location(3) m1: vec4<f32>,
    @location(4) m2: vec4<f32>,
    @location(5) m3: vec4<f32>,
    @location(6) n0: vec4<f32>,
    @location(7) n1: vec4<f32>,
    @location(8) n2: vec4<f32>,
    @location(9) color: vec4<f32>,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) color: vec4<f32>,
};

@vertex
fn vs_main(v: VsIn) -> VsOut {
    let model = mat4x4<f32>(v.m0, v.m1, v.m2, v.m3);
    let nm = mat3x3<f32>(v.n0.xyz, v.n1.xyz, v.n2.xyz);
    var out: VsOut;
    out.clip = frame.view_proj * model * vec4<f32>(v.position, 1.0);
    out.normal = nm * v.normal;
    out.color = v.color;
    return out;
}

@fragment
fn fs_main(in: VsOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    var n = normalize(in.normal);
    if !front {
        n = -n;
    }
    let base = pow(in.color.rgb, vec3<f32>(2.2));
    let diffuse = max(dot(n, -frame.light_dir.xyz), 0.0);
    // Sky above, ground below (world +Z is up).
    let sky = frame.ambient.rgb * (0.7 + 0.3 * n.z);
    var lit = base * (sky + frame.light_color.rgb * diffuse);
    if frame.ambient.w < 0.5 {
        lit = pow(lit, vec3<f32>(1.0 / 2.2));
    }
    return vec4<f32>(lit, in.color.a);
}
"#;

struct GpuMesh {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    count: u32,
}

/// The built-in renderer: flat-shaded baked meshes, one directional light, sky-and-ground
/// ambient, a depth buffer. WebGL2-safe (no storage buffers, ten vertex attributes).
pub struct FlatRenderer {
    pipeline: wgpu::RenderPipeline,
    frame_buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    instances: Option<(wgpu::Buffer, u64)>,
    depth: Option<(wgpu::TextureView, u32, u32)>,
    meshes: HashMap<(String, usize), Option<GpuMesh>>,
    format: wgpu::TextureFormat,
    warned_overflow: bool,
}

impl FlatRenderer {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> FlatRenderer {
        let module =
            device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("player_flat"), source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("player_frame"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("player_flat"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("player_flat"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                buffers: &[
                    Some(wgpu::VertexBufferLayout {
                        array_stride: VERTEX_BYTES,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3],
                    }),
                    Some(wgpu::VertexBufferLayout {
                        array_stride: INSTANCE_BYTES,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &wgpu::vertex_attr_array![
                            2 => Float32x4, 3 => Float32x4, 4 => Float32x4, 5 => Float32x4,
                            6 => Float32x4, 7 => Float32x4, 8 => Float32x4, 9 => Float32x4
                        ],
                    }),
                ],
                compilation_options: Default::default(),
            },
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, cull_mode: None, ..Default::default() },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            multiview_mask: None,
            cache: None,
        });
        let frame_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("player_frame"),
            size: FRAME_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("player_frame"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: frame_buffer.as_entire_binding() }],
        });
        FlatRenderer { pipeline, frame_buffer, bind_group, instances: None, depth: None, meshes: HashMap::new(), format, warned_overflow: false }
    }

    fn mesh(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, bundle: &Bundle, model: &str, part: usize) -> Option<&GpuMesh> {
        let key = (model.to_owned(), part);
        if !self.meshes.contains_key(&key) {
            let uploaded = bundle.model_for(model).and_then(|m| m.parts.get(part)).and_then(|p| upload(device, queue, &p.mesh));
            self.meshes.insert(key.clone(), uploaded);
        }
        self.meshes.get(&key).and_then(Option::as_ref)
    }

    fn ensure_depth(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        let stale = !matches!(&self.depth, Some((_, w, h)) if *w == width && *h == height);
        if stale {
            let tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("player_depth"),
                size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: DEPTH_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            self.depth = Some((tex.create_view(&wgpu::TextureViewDescriptor::default()), width, height));
        }
    }
}

fn upload(device: &wgpu::Device, queue: &wgpu::Queue, mesh: &game_core::BakedMesh) -> Option<GpuMesh> {
    if mesh.indices.is_empty() || mesh.positions.is_empty() {
        return None;
    }
    let mut v = Vec::with_capacity(mesh.positions.len() * VERTEX_BYTES as usize);
    for (p, n) in mesh.positions.iter().zip(mesh.normals.iter()) {
        for x in p.iter().chain(n.iter()) {
            v.extend_from_slice(&x.to_le_bytes());
        }
    }
    let i: Vec<u8> = mesh.indices.iter().flat_map(|x| x.to_le_bytes()).collect();
    let vertices = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("player_vertices"),
        size: v.len() as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&vertices, 0, &v);
    let indices = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("player_indices"),
        size: i.len() as u64,
        usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&indices, 0, &i);
    Some(GpuMesh { vertices, indices, count: u32::try_from(mesh.indices.len()).ok()? })
}

/// The per-instance bytes for every draw of the frame, in order.
pub fn instance_bytes(frame: &FrameScene) -> Vec<u8> {
    let mut out = Vec::with_capacity(frame.draws.len().min(MAX_INSTANCES) * INSTANCE_BYTES as usize);
    for d in frame.draws.iter().take(MAX_INSTANCES) {
        let m = d.transform.to_matrix();
        let n = normal_matrix(&d.transform);
        let mut floats: Vec<f32> = m.to_vec();
        for col in n {
            floats.extend_from_slice(&[col[0], col[1], col[2], 0.0]);
        }
        floats.extend_from_slice(&d.color);
        out.extend(floats.iter().flat_map(|f| f.to_le_bytes()));
    }
    out
}

/// The frame uniform's bytes.
pub fn frame_bytes(frame: &FrameScene, aspect: f64, srgb_target: bool) -> Vec<u8> {
    let vp = frame.camera.view_projection(aspect);
    let l = frame.light.direction;
    let c = frame.light.color;
    let a = frame.ambient;
    let mut floats: Vec<f32> = vp.to_vec();
    floats.extend_from_slice(&[l[0], l[1], l[2], 0.0, c[0], c[1], c[2], 1.0, a[0], a[1], a[2], if srgb_target { 1.0 } else { 0.0 }]);
    floats.iter().flat_map(|f| f.to_le_bytes()).collect()
}

impl Renderer for FlatRenderer {
    fn name(&self) -> &str {
        "flat"
    }

    fn render(&mut self, target: &RenderTarget<'_>, player: &Player) -> Result<RenderStats, PlayerError> {
        if target.width == 0 || target.height == 0 {
            return Ok(RenderStats::default());
        }
        if target.format != self.format {
            return Err(PlayerError::Gpu(format!("the renderer was made for {:?}, the target is {:?}", self.format, target.format)));
        }
        let frame = player.frame_scene();
        if frame.draws.len() > MAX_INSTANCES && !self.warned_overflow {
            self.warned_overflow = true;
            log::warn!("{} parts to draw; the flat renderer draws the first {MAX_INSTANCES}", frame.draws.len());
        }
        let (device, queue) = (target.device, target.queue);
        let aspect = f64::from(target.width) / f64::from(target.height);
        queue.write_buffer(&self.frame_buffer, 0, &frame_bytes(&frame, aspect, target.format.is_srgb()));
        let data = instance_bytes(&frame);
        if !data.is_empty() {
            let need = data.len() as u64;
            if self.instances.as_ref().is_none_or(|(_, cap)| *cap < need) {
                let cap = need.next_power_of_two().max(INSTANCE_BYTES * 64);
                let buf = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("player_instances"),
                    size: cap,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                self.instances = Some((buf, cap));
            }
            if let Some((buf, _)) = &self.instances {
                queue.write_buffer(buf, 0, &data);
            }
        }
        // Upload what this frame needs before the pass borrows the buffers.
        let bundle = player.bundle();
        for d in frame.draws.iter().take(MAX_INSTANCES) {
            let _ = self.mesh(device, queue, bundle, &d.model, d.part);
        }
        self.ensure_depth(device, target.width, target.height);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("player_frame") });
        let mut stats = RenderStats::default();
        {
            let c = frame.camera.clear_color.map(f64::from);
            let Some((depth, _, _)) = &self.depth else { return Err(PlayerError::Gpu("no depth buffer".into())) };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("player_main"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r: c[0], g: c[1], b: c[2], a: c[3] }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Discard }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if let Some((instances, _)) = &self.instances {
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &self.bind_group, &[]);
                pass.set_vertex_buffer(1, instances.slice(..));
                for (i, d) in frame.draws.iter().take(MAX_INSTANCES).enumerate() {
                    let Some(Some(mesh)) = self.meshes.get(&(d.model.clone(), d.part)) else { continue };
                    let i = i as u32;
                    pass.set_vertex_buffer(0, mesh.vertices.slice(..));
                    pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..mesh.count, 0, i..i + 1);
                    stats.draws += 1;
                    stats.triangles += u64::from(mesh.count / 3);
                }
            }
        }
        queue.submit([encoder.finish()]);
        Ok(stats)
    }
}

/// The surface format to ask for: an sRGB one if offered (the shader then leaves encoding to
/// the hardware), else the first.
pub fn pick_format(formats: &[wgpu::TextureFormat]) -> Option<wgpu::TextureFormat> {
    formats.iter().copied().find(wgpu::TextureFormat::is_srgb).or_else(|| formats.first().copied())
}

/// Draws with `primary` until it fails once, then with `fallback` for good (the game renderer
/// first, the flat renderer when the device cannot do something it needs).
pub struct Fallback {
    primary: Option<Box<dyn Renderer>>,
    fallback: Box<dyn Renderer>,
}

impl Fallback {
    pub fn new(primary: Box<dyn Renderer>, fallback: Box<dyn Renderer>) -> Fallback {
        Fallback { primary: Some(primary), fallback }
    }
}

impl Renderer for Fallback {
    fn name(&self) -> &str {
        self.primary.as_ref().map_or_else(|| self.fallback.name(), |p| p.name())
    }

    fn render(&mut self, target: &RenderTarget<'_>, player: &Player) -> Result<RenderStats, PlayerError> {
        if let Some(p) = &mut self.primary {
            match p.render(target, player) {
                Ok(stats) => return Ok(stats),
                Err(e) => {
                    log::warn!("the {} renderer failed ({e}); drawing with the {} renderer from now on", p.name(), self.fallback.name());
                    self.primary = None;
                }
            }
        }
        self.fallback.render(target, player)
    }
}

/// Which renderer a host makes: `pbr` (the game renderer, falling back to flat) or `flat`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RendererChoice {
    #[default]
    Pbr,
    Flat,
}

impl RendererChoice {
    pub fn parse(s: &str) -> Option<RendererChoice> {
        match s {
            "pbr" | "game" => Some(RendererChoice::Pbr),
            "flat" => Some(RendererChoice::Flat),
            _ => None,
        }
    }

    /// The renderer for a device and surface format.
    pub fn make(self, device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat, bundle: &Bundle) -> Box<dyn Renderer> {
        self.make_with(device, queue, format, bundle, crate::gpu::PbrRenderer::web_settings())
    }

    /// As [`RendererChoice::make`], with the game renderer's settings (anti-aliasing, float targets).
    pub fn make_with(
        self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        bundle: &Bundle,
        settings: game_render::RendererSettings,
    ) -> Box<dyn Renderer> {
        let flat = Box::new(FlatRenderer::new(device, format));
        match self {
            RendererChoice::Flat => flat,
            RendererChoice::Pbr => {
                let pbr = crate::gpu::PbrRenderer::new(device, queue, bundle, settings);
                Box::new(Fallback::new(Box::new(pbr), flat))
            }
        }
    }
}
