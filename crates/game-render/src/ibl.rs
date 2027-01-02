//! Image-based lighting on the GPU: the equirectangular source (RGBA16F with CPU mips), the
//! prefiltered specular cube made with render passes (one per face and mip: WebGL2 has no
//! compute), and the split-sum BRDF table.
use std::collections::HashMap;
use std::sync::Arc;

use crate::RenderError;
use crate::environment::{BRDF_LUT_SIZE, EnvironmentMap, brdf_lut, f16_bits};
use crate::renderer::popped;
use crate::shader;

/// The float format the IBL source, the cube and the HDR frame use where the device renders to it.
pub const HDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// The cube's format where float render targets are missing: RGBM in RGBA8 (range 0..16).
pub const RGBM_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// Samples per texel of the rough mips.
const PREFILTER_SAMPLES: f32 = 64.0;
/// The most mips of the specular cube (roughness 0 to 1 across them).
const MAX_CUBE_MIPS: u32 = 6;

/// An environment map ready to light with.
pub(crate) struct GpuEnvironment {
    pub key: usize,
    _keep: Arc<EnvironmentMap>,
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub texture: wgpu::Texture,
    pub cube: wgpu::TextureView,
    pub mips: u32,
    pub rgbm: bool,
    pub sh: [[f32; 3]; 9],
    pub last_used: u64,
}

/// The prefilter's pipeline objects, made once per renderer.
pub(crate) struct Prefilter {
    layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    module: wgpu::ShaderModule,
    sampler: wgpu::Sampler,
    pipelines: HashMap<wgpu::TextureFormat, wgpu::RenderPipeline>,
}

impl Prefilter {
    pub fn new(device: &wgpu::Device) -> Prefilter {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("game_prefilter"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("game_prefilter"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("game_prefilter"),
            source: wgpu::ShaderSource::Wgsl(shader::prefilter_module().into()),
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("game_prefilter"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        Prefilter { layout, pipeline_layout, module, sampler, pipelines: HashMap::new() }
    }

    fn pipeline(&mut self, device: &wgpu::Device, format: wgpu::TextureFormat) -> &wgpu::RenderPipeline {
        let (layout, module) = (&self.pipeline_layout, &self.module);
        self.pipelines.entry(format).or_insert_with(|| fullscreen_pipeline(device, "game_prefilter", layout, module, "sc_prefilter_fs", format, None))
    }

    /// Uploads `map` and records the passes that prefilter it into a cube of `face` texels a
    /// side (float where `hdr` is given, RGBM otherwise). Errors leave nothing half made.
    pub fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        map: &Arc<EnvironmentMap>,
        face: u32,
        hdr: bool,
        frame: u64,
    ) -> Result<GpuEnvironment, RenderError> {
        let limit = device.limits().max_texture_dimension_2d;
        let mut chain = map.mip_chain();
        while chain.first().is_some_and(|l| l.width() > limit || l.height() > limit) {
            chain.remove(0);
        }
        let Some(top) = chain.first() else {
            return Err(RenderError::Texture("the environment map is larger than the device's textures".into()));
        };
        let face = face.clamp(16, 512).min(limit.max(16));
        let mips = (face.ilog2() + 1).min(MAX_CUBE_MIPS);
        let format = if hdr { HDR_FORMAT } else { RGBM_FORMAT };
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let source = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("game_environment_source"),
            size: wgpu::Extent3d { width: top.width(), height: top.height(), depth_or_array_layers: 1 },
            mip_level_count: chain.len() as u32,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let cube = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("game_environment_cube"),
            size: wgpu::Extent3d { width: face, height: face, depth_or_array_layers: 6 },
            mip_level_count: mips,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        if let Some(e) = popped(scope.pop()) {
            return Err(RenderError::Gpu(format!("the environment textures: {e}")));
        }
        for (level, l) in chain.iter().enumerate() {
            let bytes: Vec<u8> = l.pixels().iter().flat_map(|p| [p[0], p[1], p[2], 1.0]).flat_map(|v| f16_bits(v).to_le_bytes()).collect();
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &source,
                    mip_level: level as u32,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &bytes,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(l.width() * 8), rows_per_image: Some(l.height()) },
                wgpu::Extent3d { width: l.width(), height: l.height(), depth_or_array_layers: 1 },
            );
        }
        let source_view = source.create_view(&wgpu::TextureViewDescriptor::default());
        let texel_solid_angle = 4.0 * std::f32::consts::PI / (top.width() as f32 * top.height() as f32);
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        self.pipeline(device, format);
        let Some(pipeline) = self.pipelines.get(&format) else {
            return Err(RenderError::Gpu("no prefilter pipeline".into()));
        };
        for mip in 0..mips {
            let rough = if mips > 1 { mip as f32 / (mips - 1) as f32 } else { 0.0 };
            for f in 0..6u32 {
                let mut uniform = Vec::with_capacity(32);
                let samples = if mip == 0 { 1.0 } else { PREFILTER_SAMPLES };
                let rgbm = if hdr { 0.0 } else { 1.0 };
                for v in [f as f32, rough, samples, texel_solid_angle, rgbm, (chain.len() - 1) as f32, 0.0, 0.0] {
                    uniform.extend_from_slice(&v.to_le_bytes());
                }
                let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("game_prefilter"),
                    size: 32,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                queue.write_buffer(&buffer, 0, &uniform);
                let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("game_prefilter"),
                    layout: &self.layout,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&source_view) },
                        wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                    ],
                });
                let view = cube.create_view(&wgpu::TextureViewDescriptor {
                    label: Some("game_environment_face"),
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_mip_level: mip,
                    mip_level_count: Some(1),
                    base_array_layer: f,
                    array_layer_count: Some(1),
                    ..Default::default()
                });
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("game_prefilter"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &group, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        let cube_view = cube.create_view(&wgpu::TextureViewDescriptor {
            label: Some("game_environment_cube"),
            dimension: Some(wgpu::TextureViewDimension::Cube),
            ..Default::default()
        });
        if let Some(e) = popped(scope.pop()) {
            return Err(RenderError::Gpu(format!("prefiltering the environment: {e}")));
        }
        Ok(GpuEnvironment {
            key: Arc::as_ptr(map) as usize,
            _keep: map.clone(),
            texture: cube,
            cube: cube_view,
            mips,
            rgbm: !hdr,
            sh: map.irradiance_sh9(),
            last_used: frame,
        })
    }
}

/// The BRDF table as an RGBA16F texture (scale in red, bias in green).
pub(crate) fn upload_brdf_lut(device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::TextureView {
    let lut = brdf_lut(BRDF_LUT_SIZE);
    let bytes: Vec<u8> = lut.iter().flat_map(|[a, b]| [*a, *b, 0.0, 1.0]).flat_map(|v| f16_bits(v).to_le_bytes()).collect();
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("game_brdf_lut"),
        size: wgpu::Extent3d { width: BRDF_LUT_SIZE, height: BRDF_LUT_SIZE, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: HDR_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        texture.as_image_copy(),
        &bytes,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(BRDF_LUT_SIZE * 8), rows_per_image: Some(BRDF_LUT_SIZE) },
        wgpu::Extent3d { width: BRDF_LUT_SIZE, height: BRDF_LUT_SIZE, depth_or_array_layers: 1 },
    );
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

/// A black 1 × 1 cube, bound when there is no environment map.
pub(crate) fn dummy_cube(device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("game_no_environment"),
        size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 6 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: RGBM_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        texture.as_image_copy(),
        &[0u8; 24],
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4), rows_per_image: Some(1) },
        wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 6 },
    );
    texture.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::Cube), ..Default::default() })
}

/// A pipeline that draws one full-target triangle with `entry` into `format` (`blend`: how it
/// combines with what is there).
pub(crate) fn fullscreen_pipeline(
    device: &wgpu::Device,
    label: &str,
    layout: &wgpu::PipelineLayout,
    module: &wgpu::ShaderModule,
    entry: &str,
    format: wgpu::TextureFormat,
    blend: Option<wgpu::BlendState>,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState { module, entry_point: Some("sc_fullscreen_vs"), buffers: &[], compilation_options: Default::default() },
        primitive: wgpu::PrimitiveState { topology: wgpu::PrimitiveTopology::TriangleList, ..Default::default() },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some(entry),
            targets: &[Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })],
            compilation_options: Default::default(),
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// Reads every mip of the cube back as linear RGB (faces in order, rows top to bottom), for
/// tests and tools (native only: the web cannot block on the GPU).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn read_cube(device: &wgpu::Device, queue: &wgpu::Queue, env: &GpuEnvironment) -> Result<Vec<(u32, Vec<[f32; 3]>)>, RenderError> {
    let size = env.texture.width();
    let texel = if env.rgbm { 4u32 } else { 8u32 };
    let mut out = Vec::new();
    for mip in 0..env.mips {
        let side = (size >> mip).max(1);
        let row = side * texel;
        let padded = row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("game_environment_read"),
            size: u64::from(padded) * u64::from(side) * 6,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("game_environment_read") });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture: &env.texture, mip_level: mip, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded), rows_per_image: Some(side) },
            },
            wgpu::Extent3d { width: side, height: side, depth_or_array_layers: 6 },
        );
        let submission = queue.submit([encoder.finish()]);
        let slice = buffer.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        device
            .poll(wgpu::PollType::Wait { submission_index: Some(submission), timeout: Some(std::time::Duration::from_secs(30)) })
            .map_err(|e| RenderError::Gpu(format!("reading the environment back: {e}")))?;
        match rx.recv_timeout(std::time::Duration::from_secs(30)) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(RenderError::Gpu(format!("reading the environment back: {e}"))),
            Err(e) => return Err(RenderError::Gpu(format!("reading the environment back: {e}"))),
        }
        let mut texels = Vec::with_capacity((side * side * 6) as usize);
        {
            let data = slice.get_mapped_range().map_err(|e| RenderError::Gpu(format!("reading the environment back: {e}")))?;
            for r in data.chunks(padded as usize) {
                for t in r.get(..row as usize).unwrap_or_default().chunks(texel as usize) {
                    texels.push(decode_texel(t, env.rgbm));
                }
            }
        }
        buffer.unmap();
        out.push((side, texels));
    }
    Ok(out)
}

#[cfg(not(target_arch = "wasm32"))]
fn decode_texel(t: &[u8], rgbm: bool) -> [f32; 3] {
    use crate::environment::f16_value;
    if rgbm {
        let c = |i: usize| f32::from(t.get(i).copied().unwrap_or(0)) / 255.0;
        let m = c(3) * 16.0;
        return [c(0) * m, c(1) * m, c(2) * m];
    }
    let h = |i: usize| f16_value(u16::from_le_bytes([t.get(i * 2).copied().unwrap_or(0), t.get(i * 2 + 1).copied().unwrap_or(0)]));
    [h(0), h(1), h(2)]
}
