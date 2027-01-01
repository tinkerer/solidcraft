//! The GPU side: resources kept between frames, per-frame instance data, and the passes.
use cad_geom::det::DetMath;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use game_core::{LightKind, ObjectId};

use crate::RenderError;
use crate::material::{ColorSpace, RenderMaterial, RenderTexture, Wrap};
use crate::math::{self, Mat4};
use crate::mesh::{RenderMesh, VERTEX_BYTES};
use crate::scene::{RenderCamera, RenderLight, RenderScene, Tonemap};
use crate::shader::{self, ShaderKey};

/// The depth buffer's format (WebGL2 has it; reversed depth keeps its precision far away).
pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// The most lights one camera's frame lights with (the rest: nearest first are kept).
pub const MAX_LIGHTS: usize = 16;
/// Bytes of per-instance data: model matrix, normal matrix (3 × vec4) and tint.
pub const INSTANCE_BYTES: u64 = 128;
const FRAME_UNIFORM_BYTES: u64 = 3 * 64 + 10 * 16 + MAX_LIGHTS as u64 * 64;
const MATERIAL_UNIFORM_BYTES: u64 = 9 * 16;
/// A resource not drawn for this many frames is released.
const EVICT_AFTER: u64 = 300;

/// How the renderer draws, fixed when it is made.
#[derive(Debug, Clone, PartialEq)]
pub struct RendererSettings {
    /// Multisampling: 1 (off) or 4 (WebGL2 and WebGPU guarantee both).
    pub sample_count: u32,
    /// The directional shadow map's side in texels (clamped to the device's limit).
    pub shadow_map_size: u32,
    pub shadows: bool,
}

impl Default for RendererSettings {
    fn default() -> Self {
        RendererSettings { sample_count: 1, shadow_map_size: 2048, shadows: true }
    }
}

/// Where a frame goes: a texture view (a window's surface, an egui paint target, an offscreen
/// texture) with its format and size in pixels.
#[derive(Debug, Clone, Copy)]
pub struct Target<'a> {
    pub view: &'a wgpu::TextureView,
    pub format: wgpu::TextureFormat,
    pub width: u32,
    pub height: u32,
}

/// What a frame drew, and anything it could not.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FrameStats {
    pub cameras: u32,
    /// Instanced draw calls of meshes (the sky's are not counted).
    pub draw_calls: u32,
    pub instances_drawn: u64,
    /// Instances outside a camera's view, not drawn.
    pub culled: u64,
    pub triangles_drawn: u64,
    pub shadow_draw_calls: u32,
    /// Problems that did not stop the frame (a mesh too large, a shader that failed its checks).
    pub warnings: Vec<String>,
}

struct GpuMesh {
    _keep: Arc<RenderMesh>,
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    index_count: u32,
    last_used: u64,
}

struct GpuTexture {
    _keep: Arc<RenderTexture>,
    view: wgpu::TextureView,
    last_used: u64,
}

struct GpuMaterial {
    _keep: Arc<RenderMaterial>,
    bind_group: wgpu::BindGroup,
    shader: ShaderKey,
    blend: bool,
    double_sided: bool,
    last_used: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct PipelineKey {
    shader: ShaderKey,
    blend: bool,
    double_sided: bool,
    format: wgpu::TextureFormat,
    samples: u32,
}

struct Attachments {
    width: u32,
    height: u32,
    samples: u32,
    format: wgpu::TextureFormat,
    depth: wgpu::TextureView,
    msaa: Option<wgpu::TextureView>,
}

/// One draw: a mesh's index range, a material, and a run of instances in the instance buffer.
#[derive(Clone)]
struct Batch {
    mesh: usize,
    material: usize,
    indices: Range<u32>,
    instances: Range<u32>,
    pipeline: Option<PipelineKey>,
}

/// An instance after its resources were found.
struct Resolved {
    mesh: usize,
    material: usize,
    indices: Range<u32>,
    transform: Mat4,
    tint: [f32; 4],
    centre: [f32; 3],
    radius: f32,
    blend: bool,
    cast_shadows: bool,
    shader: ShaderKey,
    double_sided: bool,
}

/// The game renderer. Keep one per device; it caches GPU copies of the meshes, textures and
/// materials it is given (by `Arc` identity) and releases those not drawn for a while.
pub struct GameRenderer {
    settings: RendererSettings,
    frame_layout: wgpu::BindGroupLayout,
    material_layout: wgpu::BindGroupLayout,
    main_layout: wgpu::PipelineLayout,
    sky_layout: wgpu::PipelineLayout,
    shadow_pipeline: wgpu::RenderPipeline,
    shadow_uniform: wgpu::Buffer,
    shadow_bind_group: wgpu::BindGroup,
    shadow_view: wgpu::TextureView,
    shadow_size: u32,
    shadow_sampler: wgpu::Sampler,
    modules: HashMap<ShaderKey, Result<wgpu::ShaderModule, String>>,
    sky_module: wgpu::ShaderModule,
    pipelines: HashMap<PipelineKey, wgpu::RenderPipeline>,
    sky_pipelines: HashMap<(wgpu::TextureFormat, u32), wgpu::RenderPipeline>,
    meshes: HashMap<usize, GpuMesh>,
    textures: HashMap<usize, GpuTexture>,
    materials: HashMap<usize, GpuMaterial>,
    samplers: HashMap<(Wrap, bool), wgpu::Sampler>,
    white: wgpu::TextureView,
    flat_normal: wgpu::TextureView,
    cameras: Vec<(wgpu::Buffer, wgpu::BindGroup)>,
    instances: Option<(wgpu::Buffer, u64)>,
    attachments: Option<Attachments>,
    frame: u64,
}

impl GameRenderer {
    /// A renderer for `device`. Its pipelines stay within WebGL2's downlevel limits.
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, settings: RendererSettings) -> Self {
        let settings = RendererSettings { sample_count: if settings.sample_count >= 4 { 4 } else { 1 }, ..settings };
        let uniform = |binding, visibility| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        };
        let texture = |binding, sample_type| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture { sample_type, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
            count: None,
        };
        let both = wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT;
        let frame_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("game_frame"),
            entries: &[
                uniform(0, both),
                texture(1, wgpu::TextureSampleType::Depth),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                    count: None,
                },
            ],
        });
        let color = wgpu::TextureSampleType::Float { filterable: true };
        let material_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("game_material"),
            entries: &[
                uniform(0, both),
                texture(1, color),
                texture(2, color),
                texture(3, color),
                texture(4, color),
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let shadow_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("game_shadow"),
            entries: &[uniform(0, wgpu::ShaderStages::VERTEX)],
        });
        let main_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("game_main"),
            bind_group_layouts: &[Some(&frame_layout), Some(&material_layout)],
            immediate_size: 0,
        });
        let sky_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("game_sky"),
            bind_group_layouts: &[Some(&frame_layout)],
            immediate_size: 0,
        });
        let shadow_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("game_shadow"),
            bind_group_layouts: &[Some(&shadow_layout)],
            immediate_size: 0,
        });
        let shadow_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("game_shadow"),
            source: wgpu::ShaderSource::Wgsl(shader::SHADOW_WGSL.into()),
        });
        let shadow_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("game_shadow"),
            layout: Some(&shadow_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shadow_module,
                entry_point: Some("sc_shadow_vs"),
                buffers: &[
                    Some(wgpu::VertexBufferLayout {
                        array_stride: VERTEX_BYTES,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![0 => Float32x3],
                    }),
                    Some(wgpu::VertexBufferLayout {
                        array_stride: INSTANCE_BYTES,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &wgpu::vertex_attr_array![3 => Float32x4, 4 => Float32x4, 5 => Float32x4, 6 => Float32x4],
                    }),
                ],
                compilation_options: Default::default(),
            },
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, cull_mode: None, ..Default::default() },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Greater),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: None,
            multiview_mask: None,
            cache: None,
        });
        let max_side = device.limits().max_texture_dimension_2d.max(1);
        let shadow_size = settings.shadow_map_size.clamp(256.min(max_side), max_side);
        let shadow_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("game_shadow_map"),
            size: wgpu::Extent3d { width: shadow_size, height: shadow_size, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let shadow_view = shadow_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let shadow_uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("game_shadow"),
            size: 64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let shadow_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("game_shadow"),
            layout: &shadow_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: shadow_uniform.as_entire_binding() }],
        });
        let shadow_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("game_shadow"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::GreaterEqual),
            ..Default::default()
        });
        let sky_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("game_sky"),
            source: wgpu::ShaderSource::Wgsl(shader::sky_module().into()),
        });
        let white = upload_texture(device, queue, &RenderTexture::solid([255; 4], ColorSpace::Linear));
        let flat_normal = upload_texture(device, queue, &RenderTexture::solid([128, 128, 255, 255], ColorSpace::Linear));
        let mut modules = HashMap::new();
        for (key, source) in [(ShaderKey::Default, shader::DEFAULT_SURFACE_WGSL), (ShaderKey::Error, shader::ERROR_SURFACE_WGSL)] {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("game_main"),
                source: wgpu::ShaderSource::Wgsl(shader::main_module(source).into()),
            });
            modules.insert(key, Ok(module));
        }
        GameRenderer {
            settings,
            frame_layout,
            material_layout,
            main_layout,
            sky_layout,
            shadow_pipeline,
            shadow_uniform,
            shadow_bind_group,
            shadow_view,
            shadow_size,
            shadow_sampler,
            modules,
            sky_module,
            pipelines: HashMap::new(),
            sky_pipelines: HashMap::new(),
            meshes: HashMap::new(),
            textures: HashMap::new(),
            materials: HashMap::new(),
            samplers: HashMap::new(),
            white,
            flat_normal,
            cameras: Vec::new(),
            instances: None,
            attachments: None,
            frame: 0,
        }
    }

    pub fn settings(&self) -> &RendererSettings {
        &self.settings
    }

    /// How many meshes, textures and materials the renderer holds on the GPU.
    pub fn cached(&self) -> (usize, usize, usize) {
        (self.meshes.len(), self.textures.len(), self.materials.len())
    }

    /// Draws `scene` into `target`, recording the passes into `encoder` (the caller submits it).
    /// Every camera draws into its viewport, lowest priority first.
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: Target<'_>,
        scene: &RenderScene,
    ) -> Result<FrameStats, RenderError> {
        if target.width == 0 || target.height == 0 {
            return Err(RenderError::Target(format!("{} × {} pixels", target.width, target.height)));
        }
        let limit = device.limits().max_texture_dimension_2d;
        if target.width > limit || target.height > limit {
            return Err(RenderError::Target(format!("{} × {} pixels, more than the device's {limit}", target.width, target.height)));
        }
        self.frame += 1;
        let mut stats = FrameStats::default();
        self.ensure_attachments(device, target);

        // Resources for every instance; an instance whose resources fail is left out and reported.
        let mut resolved = Vec::with_capacity(scene.instances.len());
        for instance in &scene.instances {
            if !instance.transform.iter().all(|v| v.is_finite()) {
                stats.warnings.push(format!("{}: a transform is not finite", object_name(instance.object)));
                continue;
            }
            let mesh = match self.mesh(device, queue, &instance.mesh) {
                Ok(Some(key)) => key,
                Ok(None) => continue,
                Err(e) => {
                    stats.warnings.push(format!("{}: {e}", object_name(instance.object)));
                    continue;
                }
            };
            let material = self.material(device, queue, &instance.material, &mut stats.warnings);
            let Some(gm) = self.materials.get(&material) else { continue };
            let count = self.meshes.get(&mesh).map_or(0, |m| m.index_count);
            let indices = match &instance.indices {
                Some(r) => r.start.min(count)..r.end.min(count),
                None => 0..count,
            };
            if indices.is_empty() {
                continue;
            }
            let (c, r) = instance.mesh.bounding_sphere();
            let centre = math::project(&instance.transform, c).unwrap_or(c);
            let scale = (0..3).map(|k| math::length3(math::column3(&instance.transform, k))).fold(0.0f32, f32::max);
            resolved.push(Resolved {
                mesh,
                material,
                indices,
                transform: instance.transform,
                tint: instance.tint,
                centre,
                radius: r * scale,
                blend: gm.blend,
                cast_shadows: instance.cast_shadows && !gm.blend,
                shader: gm.shader,
                double_sided: gm.double_sided,
            });
        }

        let mut cameras: Vec<&RenderCamera> = scene.cameras.iter().collect();
        cameras.sort_by_key(|c| c.priority);
        if cameras.is_empty() {
            stats.warnings.push("the scene has no camera".into());
        }

        // The shadow map: fitted to the casters (or the first camera's surroundings).
        let shadow_light = if self.settings.shadows {
            scene.lights.iter().position(|l| l.kind == LightKind::Directional && l.shadows && l.intensity > 0.0)
        } else {
            None
        };
        let mut data: Vec<u8> = Vec::new();
        let mut shadow_batches = Vec::new();
        let shadow_fitted = shadow_light.and_then(|i| scene.lights.get(i)).and_then(|light| {
            let vp = shadow_fit(light, &resolved, cameras.last().copied(), scene.environment.shadow_distance)?;
            let casters: Vec<usize> = (0..resolved.len()).filter(|&i| resolved.get(i).is_some_and(|r| r.cast_shadows)).collect();
            shadow_batches = batch(&resolved, casters, &mut data, None, true);
            Some(vp)
        });
        let shadow_view_proj = shadow_fitted.map(|(vp, _)| vp);
        let shadow_radius = shadow_fitted.map_or(0.0, |(_, r)| r);

        // Per camera: cull, batch and write the instances, and the frame uniform.
        struct CameraDraw {
            slot: usize,
            rect: [u32; 4],
            opaque: Vec<Batch>,
            blended: Vec<Batch>,
        }
        let mut draws = Vec::new();
        for camera in &cameras {
            let rect = viewport_rect(camera.viewport, target.width, target.height);
            let Some(rect) = rect else { continue };
            let Some((view, proj)) = camera.view_proj(rect[2] as f32, rect[3] as f32) else {
                stats.warnings.push("a camera's transform cannot be inverted".into());
                continue;
            };
            let view_proj = math::mul(&proj, &view);
            let planes = frustum_planes(&view_proj);
            let eye = camera.position();
            let mut opaque = Vec::new();
            let mut blended = Vec::new();
            for (i, r) in resolved.iter().enumerate() {
                if !sphere_visible(&planes, r.centre, r.radius) {
                    stats.culled += 1;
                    continue;
                }
                if r.blend { blended.push(i) } else { opaque.push(i) }
            }
            // Blended surfaces farthest first.
            blended.sort_by(|&a, &b| {
                let d = |i: usize| resolved.get(i).map_or(0.0, |r| math::length3(math::sub3(r.centre, eye)));
                d(b).total_cmp(&d(a))
            });
            let slot = draws.len();
            let opaque = batch(&resolved, opaque, &mut data, Some((target.format, self.settings.sample_count)), true);
            let blended = batch(&resolved, blended, &mut data, Some((target.format, self.settings.sample_count)), false);
            let uniform =
                frame_uniform(camera, &view_proj, shadow_view_proj.as_ref(), shadow_radius, shadow_light, scene, target.format, self.shadow_size);
            self.write_camera_slot(device, queue, slot, &uniform);
            draws.push(CameraDraw { slot, rect, opaque, blended });
        }
        stats.cameras = draws.len() as u32;

        // Pipelines for every batch.
        for d in &draws {
            for b in d.opaque.iter().chain(&d.blended) {
                if let Some(key) = b.pipeline {
                    self.pipeline(device, key);
                }
            }
        }
        self.sky_pipeline(device, target.format);

        // Instance data.
        if !data.is_empty() {
            self.write_instances(device, queue, &data)?;
        }
        if let Some(vp) = &shadow_view_proj {
            queue.write_buffer(&self.shadow_uniform, 0, &mat_bytes(vp));
        }

        // Shadow pass.
        let instance_buffer = self.instances.as_ref().map(|(b, _)| b);
        if shadow_view_proj.is_some()
            && let Some(instance_buffer) = instance_buffer
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("game_shadow"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.shadow_view,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0.0), store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.shadow_pipeline);
            pass.set_bind_group(0, &self.shadow_bind_group, &[]);
            pass.set_vertex_buffer(1, instance_buffer.slice(..));
            for b in &shadow_batches {
                let Some(mesh) = self.meshes.get(&b.mesh) else { continue };
                pass.set_vertex_buffer(0, mesh.vertices.slice(..));
                pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(b.indices.clone(), 0, b.instances.clone());
                stats.shadow_draw_calls += 1;
            }
        }

        // Camera passes.
        let Some(att) = &self.attachments else {
            return Err(RenderError::Target("no attachments".into()));
        };
        let (color_view, resolve) = match &att.msaa {
            Some(ms) => (ms, Some(target.view)),
            None => (target.view, None),
        };
        let sky = self.sky_pipelines.get(&(target.format, self.settings.sample_count));
        if draws.is_empty() {
            // Nothing to draw: the target is still cleared, so it never shows stale pixels.
            let _pass = begin_camera_pass(encoder, color_view, resolve, true, &att.depth);
        }
        for (n, d) in draws.iter().enumerate() {
            let Some((_, frame_group)) = self.cameras.get(d.slot) else { continue };
            let mut pass = begin_camera_pass(encoder, color_view, resolve, n == 0, &att.depth);
            let [x, y, w, h] = d.rect;
            pass.set_viewport(x as f32, y as f32, w as f32, h as f32, 0.0, 1.0);
            pass.set_scissor_rect(x, y, w, h);
            pass.set_bind_group(0, frame_group, &[]);
            if let Some(sky) = sky {
                pass.set_pipeline(sky);
                pass.draw(0..3, 0..1);
            }
            let Some(instance_buffer) = instance_buffer else { continue };
            pass.set_vertex_buffer(1, instance_buffer.slice(..));
            for b in d.opaque.iter().chain(&d.blended) {
                let (Some(key), Some(mesh), Some(material)) = (b.pipeline, self.meshes.get(&b.mesh), self.materials.get(&b.material)) else {
                    continue;
                };
                let Some(pipeline) = self.pipelines.get(&key) else { continue };
                pass.set_pipeline(pipeline);
                pass.set_bind_group(1, &material.bind_group, &[]);
                pass.set_vertex_buffer(0, mesh.vertices.slice(..));
                pass.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(b.indices.clone(), 0, b.instances.clone());
                let n = u64::from(b.instances.end - b.instances.start);
                stats.draw_calls += 1;
                stats.instances_drawn += n;
                stats.triangles_drawn += n * u64::from((b.indices.end - b.indices.start) / 3);
            }
        }
        self.evict();
        Ok(stats)
    }

    fn ensure_attachments(&mut self, device: &wgpu::Device, target: Target<'_>) {
        let samples = self.settings.sample_count;
        if let Some(a) = &self.attachments
            && a.width == target.width
            && a.height == target.height
            && a.samples == samples
            && a.format == target.format
        {
            return;
        }
        let size = wgpu::Extent3d { width: target.width, height: target.height, depth_or_array_layers: 1 };
        let make = |format, label| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size,
                    mip_level_count: 1,
                    sample_count: samples,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                })
                .create_view(&wgpu::TextureViewDescriptor::default())
        };
        let depth = make(DEPTH_FORMAT, "game_depth");
        let msaa = (samples > 1).then(|| make(target.format, "game_msaa"));
        self.attachments = Some(Attachments { width: target.width, height: target.height, samples, format: target.format, depth, msaa });
    }

    /// The mesh's GPU copy (uploaded the first time), by its key; `None` for an empty mesh.
    fn mesh(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, mesh: &Arc<RenderMesh>) -> Result<Option<usize>, RenderError> {
        let key = Arc::as_ptr(mesh) as usize;
        if let Some(m) = self.meshes.get_mut(&key) {
            m.last_used = self.frame;
            return Ok(Some(key));
        }
        if mesh.indices.is_empty() || mesh.positions.is_empty() {
            return Ok(None);
        }
        let vertex_bytes = mesh.vertex_bytes();
        let index_bytes: Vec<u8> = mesh.indices.iter().flat_map(|i| i.to_le_bytes()).collect();
        let max = device.limits().max_buffer_size;
        if vertex_bytes.len() as u64 > max || index_bytes.len() as u64 > max {
            return Err(RenderError::Mesh(format!("a mesh of {} vertices is larger than the device's buffers ({max} bytes)", mesh.positions.len())));
        }
        let buffer = |label, bytes: &[u8], usage: wgpu::BufferUsages| -> Result<wgpu::Buffer, RenderError> {
            let scope = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
            let b = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: (bytes.len() as u64).max(4),
                usage: usage | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            if let Some(e) = popped(scope.pop()) {
                return Err(RenderError::Mesh(format!("the GPU refused a mesh buffer: {e}")));
            }
            queue.write_buffer(&b, 0, bytes);
            Ok(b)
        };
        let vertices = buffer("game_vertices", &vertex_bytes, wgpu::BufferUsages::VERTEX)?;
        let indices = buffer("game_indices", &index_bytes, wgpu::BufferUsages::INDEX)?;
        self.meshes.insert(key, GpuMesh { _keep: mesh.clone(), vertices, indices, index_count: mesh.indices.len() as u32, last_used: self.frame });
        Ok(Some(key))
    }

    fn texture(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, texture: &Arc<RenderTexture>) -> Result<usize, RenderError> {
        let key = Arc::as_ptr(texture) as usize;
        if let Some(t) = self.textures.get_mut(&key) {
            t.last_used = self.frame;
            return Ok(key);
        }
        texture.check()?;
        let limit = device.limits().max_texture_dimension_2d;
        if texture.width > limit || texture.height > limit {
            return Err(RenderError::Texture(format!("{} × {} texels, more than the device's {limit}", texture.width, texture.height)));
        }
        let view = upload_texture(device, queue, texture);
        self.textures.insert(key, GpuTexture { _keep: texture.clone(), view, last_used: self.frame });
        Ok(key)
    }

    /// The material's GPU copy (made the first time), by its key. A material whose custom shader
    /// fails its checks gets the error surface, and a texture that fails is left out; both are
    /// reported in `warnings` each frame they are drawn.
    fn material(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, material: &Arc<RenderMaterial>, warnings: &mut Vec<String>) -> usize {
        let key = Arc::as_ptr(material) as usize;
        if let Some(m) = self.materials.get_mut(&key) {
            m.last_used = self.frame;
            let shader = m.shader;
            // Keep the textures it binds alive in the cache.
            for t in [&material.base_color_texture, &material.metallic_roughness_texture, &material.normal_texture, &material.emissive_texture]
                .into_iter()
                .flatten()
            {
                if let Some(t) = self.textures.get_mut(&(Arc::as_ptr(t) as usize)) {
                    t.last_used = self.frame;
                }
            }
            if let ShaderKey::Error = shader
                && let Some(Err(e)) = material.custom.as_ref().and_then(|c| self.modules.get(&ShaderKey::Custom(shader::source_hash(&c.wgsl))))
            {
                warnings.push(format!("material {:?}: {e}", material.name));
            }
            return key;
        }
        let shader = match &material.custom {
            None => ShaderKey::Default,
            Some(custom) => {
                let key = ShaderKey::Custom(shader::source_hash(&custom.wgsl));
                if let std::collections::hash_map::Entry::Vacant(slot) = self.modules.entry(key) {
                    let module = shader::check_custom(&custom.wgsl).map_err(|e| e.to_string()).and_then(|full| {
                        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
                        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                            label: Some("game_custom"),
                            source: wgpu::ShaderSource::Wgsl(full.into()),
                        });
                        match popped(scope.pop()) {
                            Some(e) => Err(e.to_string()),
                            None => Ok(module),
                        }
                    });
                    slot.insert(module);
                }
                match self.modules.get(&key) {
                    Some(Ok(_)) => key,
                    Some(Err(e)) => {
                        warnings.push(format!("material {:?}: {e}", material.name));
                        ShaderKey::Error
                    }
                    None => ShaderKey::Error,
                }
            }
        };
        let white = self.white.clone();
        let flat = self.flat_normal.clone();
        let mut view_for = |t: &Option<Arc<RenderTexture>>, fallback: &wgpu::TextureView| -> wgpu::TextureView {
            match t {
                Some(t) => match self.texture(device, queue, t) {
                    Ok(k) => self.textures.get(&k).map_or_else(|| fallback.clone(), |g| g.view.clone()),
                    Err(e) => {
                        warnings.push(format!("material {:?}: {e}", material.name));
                        fallback.clone()
                    }
                },
                None => fallback.clone(),
            }
        };
        let base = view_for(&material.base_color_texture, &white);
        let mr = view_for(&material.metallic_roughness_texture, &white);
        let normal = view_for(&material.normal_texture, &flat);
        let emissive = view_for(&material.emissive_texture, &white);
        let sampler = self.sampler(device, material.wrap, material.nearest).clone();
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("game_material"),
            size: MATERIAL_UNIFORM_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&uniform, 0, &material.uniform_bytes());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("game_material"),
            layout: &self.material_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&base) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&mr) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&normal) },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(&emissive) },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::Sampler(&sampler) },
            ],
        });
        self.materials.insert(
            key,
            GpuMaterial {
                _keep: material.clone(),
                bind_group,
                shader,
                blend: material.is_blended(),
                double_sided: material.double_sided,
                last_used: self.frame,
            },
        );
        key
    }

    fn sampler(&mut self, device: &wgpu::Device, wrap: Wrap, nearest: bool) -> &wgpu::Sampler {
        self.samplers.entry((wrap, nearest)).or_insert_with(|| {
            let mode = match wrap {
                Wrap::Repeat => wgpu::AddressMode::Repeat,
                Wrap::Clamp => wgpu::AddressMode::ClampToEdge,
                Wrap::Mirror => wgpu::AddressMode::MirrorRepeat,
            };
            let filter = if nearest { wgpu::FilterMode::Nearest } else { wgpu::FilterMode::Linear };
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("game_material"),
                address_mode_u: mode,
                address_mode_v: mode,
                address_mode_w: mode,
                mag_filter: filter,
                min_filter: filter,
                mipmap_filter: if nearest { wgpu::MipmapFilterMode::Nearest } else { wgpu::MipmapFilterMode::Linear },
                ..Default::default()
            })
        })
    }

    fn pipeline(&mut self, device: &wgpu::Device, key: PipelineKey) {
        if self.pipelines.contains_key(&key) {
            return;
        }
        let Some(Ok(module)) = self.modules.get(&key.shader) else { return };
        let blend = if key.blend { Some(wgpu::BlendState::ALPHA_BLENDING) } else { None };
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("game_main"),
            layout: Some(&self.main_layout),
            vertex: wgpu::VertexState {
                module,
                entry_point: Some("sc_vs"),
                buffers: &[
                    Some(wgpu::VertexBufferLayout {
                        array_stride: VERTEX_BYTES,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x2],
                    }),
                    Some(wgpu::VertexBufferLayout {
                        array_stride: INSTANCE_BYTES,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &wgpu::vertex_attr_array![
                            3 => Float32x4, 4 => Float32x4, 5 => Float32x4, 6 => Float32x4,
                            7 => Float32x4, 8 => Float32x4, 9 => Float32x4, 10 => Float32x4
                        ],
                    }),
                ],
                compilation_options: Default::default(),
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: if key.double_sided { None } else { Some(wgpu::Face::Back) },
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(!key.blend),
                depth_compare: Some(wgpu::CompareFunction::Greater),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState { count: key.samples, mask: !0, alpha_to_coverage_enabled: false },
            fragment: Some(wgpu::FragmentState {
                module,
                entry_point: Some("sc_fs"),
                targets: &[Some(wgpu::ColorTargetState { format: key.format, blend, write_mask: wgpu::ColorWrites::ALL })],
                compilation_options: Default::default(),
            }),
            multiview_mask: None,
            cache: None,
        });
        match popped(scope.pop()) {
            Some(e) => log::warn!("game renderer: a pipeline failed: {e}"),
            None => {
                self.pipelines.insert(key, pipeline);
            }
        }
    }

    fn sky_pipeline(&mut self, device: &wgpu::Device, format: wgpu::TextureFormat) {
        let samples = self.settings.sample_count;
        if self.sky_pipelines.contains_key(&(format, samples)) {
            return;
        }
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("game_sky"),
            layout: Some(&self.sky_layout),
            vertex: wgpu::VertexState {
                module: &self.sky_module,
                entry_point: Some("sc_sky_vs"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, ..Default::default() },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState { count: samples, mask: !0, alpha_to_coverage_enabled: false },
            fragment: Some(wgpu::FragmentState {
                module: &self.sky_module,
                entry_point: Some("sc_sky_fs"),
                targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })],
                compilation_options: Default::default(),
            }),
            multiview_mask: None,
            cache: None,
        });
        self.sky_pipelines.insert((format, samples), pipeline);
    }

    fn write_camera_slot(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, slot: usize, uniform: &[u8]) {
        while self.cameras.len() <= slot {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("game_frame"),
                size: FRAME_UNIFORM_BYTES,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("game_frame"),
                layout: &self.frame_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&self.shadow_view) },
                    wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.shadow_sampler) },
                ],
            });
            self.cameras.push((buffer, group));
        }
        if let Some((buffer, _)) = self.cameras.get(slot) {
            queue.write_buffer(buffer, 0, uniform);
        }
    }

    fn write_instances(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, data: &[u8]) -> Result<(), RenderError> {
        let need = data.len() as u64;
        let fits = self.instances.as_ref().is_some_and(|(_, cap)| *cap >= need);
        if !fits {
            let cap = need.next_power_of_two().max(64 * INSTANCE_BYTES);
            if cap > device.limits().max_buffer_size {
                return Err(RenderError::Mesh(format!("{} instances are more than the device's buffers hold", need / INSTANCE_BYTES)));
            }
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("game_instances"),
                size: cap,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.instances = Some((buffer, cap));
        }
        if let Some((buffer, _)) = &self.instances {
            queue.write_buffer(buffer, 0, data);
        }
        Ok(())
    }

    fn evict(&mut self) {
        let now = self.frame;
        let stale = |last: u64| now.saturating_sub(last) > EVICT_AFTER;
        self.meshes.retain(|_, m| !stale(m.last_used));
        self.materials.retain(|_, m| !stale(m.last_used));
        self.textures.retain(|_, t| !stale(t.last_used));
    }
}

fn object_name(object: Option<ObjectId>) -> String {
    object.map_or_else(|| "an instance".to_owned(), |o| format!("object {}", o.0))
}

/// Polls a popped error scope once: wgpu-core backends (native, WebGL2) report synchronously.
fn popped(f: impl std::future::Future<Output = Option<wgpu::Error>>) -> Option<wgpu::Error> {
    let mut f = std::pin::pin!(f);
    match f.as_mut().poll(&mut std::task::Context::from_waker(std::task::Waker::noop())) {
        std::task::Poll::Ready(e) => e,
        std::task::Poll::Pending => None,
    }
}

fn begin_camera_pass<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    resolve: Option<&wgpu::TextureView>,
    clear: bool,
    depth: &wgpu::TextureView,
) -> wgpu::RenderPass<'e> {
    let load = if clear { wgpu::LoadOp::Clear(wgpu::Color::BLACK) } else { wgpu::LoadOp::Load };
    let attachments = [Some(wgpu::RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target: resolve,
        ops: wgpu::Operations { load, store: wgpu::StoreOp::Store },
    })];
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("game_camera"),
        color_attachments: &attachments,
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: depth,
            depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0.0), store: wgpu::StoreOp::Discard }),
            stencil_ops: None,
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

/// A texture with its mip chain, uploaded.
fn upload_texture(device: &wgpu::Device, queue: &wgpu::Queue, texture: &RenderTexture) -> wgpu::TextureView {
    let mips = texture.mips();
    let format = match texture.color_space {
        ColorSpace::Srgb => wgpu::TextureFormat::Rgba8UnormSrgb,
        ColorSpace::Linear => wgpu::TextureFormat::Rgba8Unorm,
    };
    let t = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("game_texture"),
        size: wgpu::Extent3d { width: texture.width, height: texture.height, depth_or_array_layers: 1 },
        mip_level_count: 1 + mips.len() as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let levels =
        std::iter::once((texture.width, texture.height, texture.rgba8.as_slice())).chain(mips.iter().map(|(w, h, d)| (*w, *h, d.as_slice())));
    for (level, (w, h, bytes)) in levels.enumerate() {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &t, mip_level: level as u32, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            bytes,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: Some(h) },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
    }
    t.create_view(&wgpu::TextureViewDescriptor::default())
}

/// The camera's viewport in pixels, `[x, y, w, h]`, inside the target; `None` when empty.
fn viewport_rect(v: [f32; 4], width: u32, height: u32) -> Option<[u32; 4]> {
    let v = v.map(|x| if x.is_finite() { x.clamp(0.0, 1.0) } else { 0.0 });
    let (fw, fh) = (width as f32, height as f32);
    let x0 = (v[0] * fw).round() as u32;
    let y0 = (v[1] * fh).round() as u32;
    let x1 = ((v[0] + v[2]).min(1.0) * fw).round() as u32;
    let y1 = ((v[1] + v[3]).min(1.0) * fh).round() as u32;
    let (x0, y0) = (x0.min(width), y0.min(height));
    let (x1, y1) = (x1.min(width), y1.min(height));
    (x1 > x0 && y1 > y0).then_some([x0, y0, x1 - x0, y1 - y0])
}

/// The six clip planes of `view_proj` (reversed depth: 0 ≤ z ≤ w), each `[a, b, c, d]` with
/// the inside positive.
fn frustum_planes(m: &Mat4) -> [[f32; 4]; 6] {
    let row = |r: usize| [m[r], m[4 + r], m[8 + r], m[12 + r]];
    let (r0, r1, r2, r3) = (row(0), row(1), row(2), row(3));
    let add = |a: [f32; 4], b: [f32; 4]| [a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3]];
    let sub = |a: [f32; 4], b: [f32; 4]| [a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3] - b[3]];
    [add(r3, r0), sub(r3, r0), add(r3, r1), sub(r3, r1), r2, sub(r3, r2)]
}

fn sphere_visible(planes: &[[f32; 4]; 6], c: [f32; 3], r: f32) -> bool {
    planes.iter().all(|p| {
        let n = math::length3([p[0], p[1], p[2]]);
        if !(n > 1e-12) {
            return true;
        }
        (p[0] * c[0] + p[1] * c[1] + p[2] * c[2] + p[3]) / n >= -r
    })
}

/// Groups `order` into instanced draws, appending their instance data to `data`. Opaque
/// (`sort`) instances are grouped by pipeline, material and mesh; blended ones keep their
/// (back-to-front) order and only merge with their neighbour. `pipeline`: the target's format and
/// sample count (`None` for the shadow pass, which groups by mesh alone).
fn batch(resolved: &[Resolved], mut order: Vec<usize>, data: &mut Vec<u8>, pipeline: Option<(wgpu::TextureFormat, u32)>, sort: bool) -> Vec<Batch> {
    let key = |r: &Resolved| (r.shader, r.double_sided, if pipeline.is_some() { r.material } else { 0 }, r.mesh, r.indices.start, r.indices.end);
    if sort {
        order.sort_by_key(|&i| resolved.get(i).map(key));
    }
    let mut out: Vec<Batch> = Vec::new();
    let mut last = None;
    for i in order {
        let Some(r) = resolved.get(i) else { continue };
        let at = (data.len() as u64 / INSTANCE_BYTES) as u32;
        write_instance(data, r);
        let k = key(r);
        if last == Some(k)
            && let Some(b) = out.last_mut()
        {
            b.instances.end = at + 1;
            continue;
        }
        last = Some(k);
        out.push(Batch {
            mesh: r.mesh,
            material: r.material,
            indices: r.indices.clone(),
            instances: at..at + 1,
            pipeline: pipeline.map(|(format, samples)| PipelineKey {
                shader: r.shader,
                blend: r.blend,
                double_sided: r.double_sided,
                format,
                samples,
            }),
        });
    }
    out
}

fn write_instance(data: &mut Vec<u8>, r: &Resolved) {
    for v in r.transform {
        data.extend_from_slice(&v.to_le_bytes());
    }
    for col in math::normal_matrix(&r.transform) {
        for v in [col[0], col[1], col[2], 0.0] {
            data.extend_from_slice(&v.to_le_bytes());
        }
    }
    for v in r.tint {
        data.extend_from_slice(&(if v.is_finite() { v } else { 1.0 }).to_le_bytes());
    }
}

fn mat_bytes(m: &Mat4) -> Vec<u8> {
    m.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// The directional light's view-projection: an orthographic box around the shadow casters'
/// bounding sphere, or, when they spread wider than `distance`, around the camera's surroundings.
fn shadow_fit(light: &RenderLight, resolved: &[Resolved], camera: Option<&RenderCamera>, distance: f32) -> Option<(Mat4, f32)> {
    let casters: Vec<&Resolved> = resolved.iter().filter(|r| r.cast_shadows).collect();
    if casters.is_empty() {
        return None;
    }
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for r in &casters {
        for k in 0..3 {
            lo[k] = lo[k].min(r.centre[k] - r.radius);
            hi[k] = hi[k].max(r.centre[k] + r.radius);
        }
    }
    let mut centre = math::scale3(math::add3(lo, hi), 0.5);
    let mut radius = math::length3(math::sub3(hi, centre)).max(0.01);
    let distance = if distance.is_finite() && distance > 1.0 { distance } else { 150.0 };
    if radius > distance * 0.5
        && let Some(camera) = camera
    {
        let forward = math::unit3(math::scale3(math::column3(&camera.transform, 2), -1.0), [0.0, 1.0, 0.0]);
        radius = distance * 0.5;
        centre = math::add3(camera.position(), math::scale3(forward, radius));
    }
    if !centre.iter().all(|v| v.is_finite()) || !radius.is_finite() {
        return None;
    }
    let d = math::unit3(light.direction, [0.0, 0.0, -1.0]);
    let eye = math::sub3(centre, math::scale3(d, radius * 2.0));
    let up = if d[2].abs() > 0.99 { [0.0, 1.0, 0.0] } else { [0.0, 0.0, 1.0] };
    let view = math::invert(&math::look_at(eye, centre, up))?;
    let proj = math::orthographic(radius, 1.0, radius * 0.5, radius * 3.5);
    Some((math::mul(&proj, &view), radius))
}

/// The frame uniform for one camera (see `ScFrame` in the WGSL).
fn frame_uniform(
    camera: &RenderCamera,
    view_proj: &Mat4,
    shadow: Option<&Mat4>,
    shadow_radius: f32,
    shadow_light: Option<usize>,
    scene: &RenderScene,
    format: wgpu::TextureFormat,
    shadow_size: u32,
) -> Vec<u8> {
    let env = &scene.environment;
    let exposure = if env.exposure.is_finite() && env.exposure >= 0.0 { env.exposure } else { crate::scene::DAYLIGHT_EXPOSURE };
    let eye = camera.position();
    let mut w: Vec<u8> = Vec::with_capacity(FRAME_UNIFORM_BYTES as usize);
    let mut push = |v: [f32; 4]| {
        for x in v {
            w.extend_from_slice(&(if x.is_finite() { x } else { 0.0 }).to_le_bytes());
        }
    };
    let push_mat = |push: &mut dyn FnMut([f32; 4]), m: &Mat4| {
        for c in 0..4 {
            push([m[c * 4], m[c * 4 + 1], m[c * 4 + 2], m[c * 4 + 3]]);
        }
    };
    push_mat(&mut push, view_proj);
    push_mat(&mut push, &math::invert(view_proj).unwrap_or(math::IDENTITY));
    push_mat(&mut push, shadow.unwrap_or(&math::IDENTITY));

    // Lights: directional first, then the nearest point and spot lights, at most MAX_LIGHTS.
    let mut lights: Vec<(usize, &RenderLight)> =
        scene.lights.iter().enumerate().filter(|(_, l)| l.intensity > 0.0 && l.intensity.is_finite()).collect();
    lights.sort_by(|(_, a), (_, b)| {
        let rank = |l: &RenderLight| match l.kind {
            LightKind::Directional => f32::NEG_INFINITY,
            _ => math::length3(math::sub3(l.position, eye)) - l.range.max(0.0),
        };
        rank(a).total_cmp(&rank(b))
    });
    lights.truncate(MAX_LIGHTS);

    push([eye[0], eye[1], eye[2], scene.time]);
    let [a, b, c] = env.ambient_sky;
    push([a, b, c, lights.len() as f32]);
    let [a, b, c] = env.ambient_ground;
    push([a, b, c, if env.tonemap == Tonemap::Exponential { 1.0 } else { 0.0 }]);
    let encode = if format.is_srgb() { 0.0 } else { 1.0 };
    let sun = lights.iter().find(|(_, l)| l.kind == LightKind::Directional).map(|(_, l)| l);
    match &env.sky {
        Some(sky) => {
            let [a, b, c] = sky.zenith;
            push([a, b, c, 1.0]);
            let [a, b, c] = sky.horizon;
            let disc = if sun.is_some() && sky.sun_radius > 0.0 { sky.sun_radius.min(0.5).det_cos() } else { 0.0 };
            push([a, b, c, disc]);
            let [a, b, c] = sky.ground;
            push([a, b, c, encode]);
        }
        None => {
            let [a, b, c, _] = camera.clear_color;
            push([a, b, c, 0.0]);
            push([a, b, c, 0.0]);
            push([a, b, c, encode]);
        }
    }
    let (sun_dir, sun_color) = match sun {
        Some(l) => (math::scale3(math::unit3(l.direction, [0.0, 0.0, -1.0]), -1.0), l.color),
        None => ([0.0, 0.0, 1.0], [1.0; 3]),
    };
    push([sun_dir[0], sun_dir[1], sun_dir[2], 0.0]);
    push([sun_color[0].max(0.0) * 1.5 + 0.5, sun_color[1].max(0.0) * 1.5 + 0.5, sun_color[2].max(0.0) * 1.5 + 0.5, 0.0]);
    match &env.fog {
        Some(f) => push([f.color[0], f.color[1], f.color[2], f.density.max(0.0)]),
        None => push([0.0; 4]),
    }
    let texel = 1.0 / shadow_size.max(1) as f32;
    // Bias: 1.5 texels in depth, and a normal offset of 1.5 texels of the fitted box in metres.
    push([if shadow.is_some() { 1.0 } else { 0.0 }, texel * 1.5, 2.0 * shadow_radius * texel * 1.5, texel]);
    for i in 0..MAX_LIGHTS {
        match lights.get(i) {
            Some((index, l)) => {
                let kind = match l.kind {
                    LightKind::Directional => 0.0,
                    LightKind::Point => 1.0,
                    LightKind::Spot => 2.0,
                };
                let d = math::unit3(l.direction, [0.0, 0.0, -1.0]);
                let scale = match l.kind {
                    LightKind::Directional => l.intensity * exposure,
                    // Lumens to candela over the whole sphere, so a spot is as bright as the point
                    // light it would be without its cone.
                    _ => l.intensity * exposure / (4.0 * std::f32::consts::PI),
                };
                let casts = if Some(*index) == shadow_light && shadow.is_some() { 1.0 } else { 0.0 };
                let outer = l.spot_angle.clamp(0.001, 1.55);
                push([l.position[0], l.position[1], l.position[2], kind]);
                push([d[0], d[1], d[2], l.range.max(0.001)]);
                push([l.color[0] * scale, l.color[1] * scale, l.color[2] * scale, casts]);
                push([outer.det_cos(), (outer * 0.8).det_cos(), 0.0, 0.0]);
            }
            None => {
                for _ in 0..4 {
                    push([0.0; 4]);
                }
            }
        }
    }
    w
}
