//! Rendering into a texture of the renderer's own and reading it back as RGBA8: thumbnails,
//! previews, golden-image tests.
use crate::renderer::{FrameStats, GameRenderer, Target};
use crate::{RenderError, RenderScene};

/// The offscreen texture's format: sRGB-encoded RGBA8, as PNGs hold it.
pub const OFFSCREEN_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// A texture to render into and read back.
pub struct Offscreen {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    format: wgpu::TextureFormat,
    width: u32,
    height: u32,
}

impl Offscreen {
    /// A `width` × `height` target (each 1 to the device's texture limit).
    pub fn new(device: &wgpu::Device, width: u32, height: u32) -> Result<Self, RenderError> {
        Offscreen::with_format(device, width, height, OFFSCREEN_FORMAT)
    }

    /// As [`Offscreen::new`] in another RGBA8 format: `Rgba8Unorm` makes the renderer encode sRGB
    /// in its shaders, as it does for a non-sRGB window surface or egui target.
    pub fn with_format(device: &wgpu::Device, width: u32, height: u32, format: wgpu::TextureFormat) -> Result<Self, RenderError> {
        if !matches!(format, wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Rgba8UnormSrgb) {
            return Err(RenderError::Target(format!("{format:?}: an offscreen target is Rgba8Unorm or Rgba8UnormSrgb")));
        }
        let limit = device.limits().max_texture_dimension_2d;
        if width == 0 || height == 0 || width > limit || height > limit {
            return Err(RenderError::Target(format!("{width} × {height} pixels: each side must be 1 to {limit}")));
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("game_offscreen"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Ok(Offscreen { texture, view, format, width, height })
    }

    pub fn target(&self) -> Target<'_> {
        Target { view: &self.view, format: self.format, width: self.width, height: self.height }
    }

    /// The texture, to show it elsewhere (an egui image, a material).
    pub fn texture(&self) -> &wgpu::Texture {
        &self.texture
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Bytes per row of the read-back buffer (a multiple of wgpu's copy alignment).
    fn padded_row(&self) -> u32 {
        let row = self.width * 4;
        row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT
    }

    /// Renders `scene` into this texture and waits for its pixels (native only: the web cannot
    /// block on the GPU). Returns `width * height * 4` bytes, rows top to bottom, sRGB-encoded.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn render_rgba(
        &self,
        renderer: &mut GameRenderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &RenderScene,
    ) -> Result<(Vec<u8>, FrameStats), RenderError> {
        let padded = self.padded_row();
        let read = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("game_offscreen_read"),
            size: u64::from(padded) * u64::from(self.height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("game_offscreen") });
        let stats = renderer.render(device, queue, &mut encoder, self.target(), scene)?;
        encoder.copy_texture_to_buffer(
            self.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &read,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded), rows_per_image: Some(self.height) },
            },
            wgpu::Extent3d { width: self.width, height: self.height, depth_or_array_layers: 1 },
        );
        let submission = queue.submit([encoder.finish()]);
        let slice = read.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        device
            .poll(wgpu::PollType::Wait { submission_index: Some(submission), timeout: Some(std::time::Duration::from_secs(30)) })
            .map_err(|e| RenderError::Gpu(format!("waiting for the picture: {e}")))?;
        match rx.recv_timeout(std::time::Duration::from_secs(30)) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(RenderError::Gpu(format!("reading the picture back: {e}"))),
            Err(e) => return Err(RenderError::Gpu(format!("reading the picture back: {e}"))),
        }
        let row = (self.width * 4) as usize;
        let mut rgba = Vec::with_capacity(row * self.height as usize);
        {
            let data = slice.get_mapped_range().map_err(|e| RenderError::Gpu(format!("reading the picture back: {e}")))?;
            for r in data.chunks(padded as usize).take(self.height as usize) {
                rgba.extend_from_slice(r.get(..row).unwrap_or_default());
            }
        }
        read.unmap();
        if rgba.len() != row * self.height as usize {
            return Err(RenderError::Gpu("the picture read back short".into()));
        }
        Ok((rgba, stats))
    }
}
