//! Surfaces: PBR parameters, RGBA8 textures and custom WGSL surface functions.
use cad_geom::det::DetMath;
use std::sync::Arc;

use crate::RenderError;

/// The largest texture side accepted (the device's own limit may be lower: 2048 on WebGL2's
/// guaranteed minimum; a larger texture is reported and drawn without it).
pub const MAX_TEXTURE_SIDE: u32 = 16_384;
/// The longest custom WGSL source accepted, in bytes.
pub const MAX_CUSTOM_WGSL: usize = 64 * 1024;

/// How texture texels are read as colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ColorSpace {
    /// Colour images (base colour, emission): sRGB-encoded, decoded to linear when sampled.
    #[default]
    Srgb,
    /// Data images (normals, metal-roughness): read as stored.
    Linear,
}

/// An RGBA8 image, rows top to bottom.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RenderTexture {
    pub width: u32,
    pub height: u32,
    /// `width * height * 4` bytes.
    pub rgba8: Vec<u8>,
    pub color_space: ColorSpace,
}

impl RenderTexture {
    /// A checked texture: non-empty, at most [`MAX_TEXTURE_SIDE`] a side, and exactly
    /// `width * height * 4` bytes.
    pub fn new(width: u32, height: u32, rgba8: Vec<u8>, color_space: ColorSpace) -> Result<Self, RenderError> {
        let t = RenderTexture { width, height, rgba8, color_space };
        t.check()?;
        Ok(t)
    }

    /// One colour, 1 × 1.
    pub fn solid(rgba: [u8; 4], color_space: ColorSpace) -> Self {
        RenderTexture { width: 1, height: 1, rgba8: rgba.to_vec(), color_space }
    }

    /// A `cells` × `cells` checkerboard of `a` and `b`, `side` texels square (each clamped to
    /// 1..=4096).
    pub fn checker(side: u32, cells: u32, a: [u8; 4], b: [u8; 4]) -> Self {
        let side = side.clamp(1, 4096);
        let cells = cells.clamp(1, side);
        let mut rgba8 = Vec::with_capacity((side * side * 4) as usize);
        for y in 0..side {
            for x in 0..side {
                let odd = ((x * cells / side) + (y * cells / side)) % 2 == 1;
                rgba8.extend_from_slice(if odd { &b } else { &a });
            }
        }
        RenderTexture { width: side, height: side, rgba8, color_space: ColorSpace::Srgb }
    }

    pub(crate) fn check(&self) -> Result<(), RenderError> {
        if self.width == 0 || self.height == 0 || self.width > MAX_TEXTURE_SIDE || self.height > MAX_TEXTURE_SIDE {
            return Err(RenderError::Texture(format!("{} × {} texels: each side must be 1 to {MAX_TEXTURE_SIDE}", self.width, self.height)));
        }
        let want = self.width as usize * self.height as usize * 4;
        if self.rgba8.len() != want {
            return Err(RenderError::Texture(format!("{} bytes for {} × {} RGBA8, expected {want}", self.rgba8.len(), self.width, self.height)));
        }
        Ok(())
    }

    /// The mip chain below level 0, each level half the last (at least 1), box-filtered (in
    /// linear light for sRGB images, so mips do not darken).
    pub(crate) fn mips(&self) -> Vec<(u32, u32, Vec<u8>)> {
        let mut out = Vec::new();
        let (mut w, mut h) = (self.width, self.height);
        let mut prev: Vec<u8> = self.rgba8.clone();
        let srgb = self.color_space == ColorSpace::Srgb;
        while w > 1 || h > 1 {
            let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
            let mut next = Vec::with_capacity((nw * nh * 4) as usize);
            for y in 0..nh {
                for x in 0..nw {
                    let mut sum = [0.0f32; 4];
                    let mut n = 0.0;
                    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        let (sx, sy) = ((x * 2 + dx).min(w - 1), (y * 2 + dy).min(h - 1));
                        let at = ((sy * w + sx) * 4) as usize;
                        if let Some(px) = prev.get(at..at + 4) {
                            for c in 0..4 {
                                let v = f32::from(px[c]) / 255.0;
                                sum[c] += if srgb && c < 3 { srgb_to_linear(v) } else { v };
                            }
                            n += 1.0;
                        }
                    }
                    for (c, s) in sum.iter().enumerate() {
                        let v = if n > 0.0 { s / n } else { 0.0 };
                        let v = if srgb && c < 3 { linear_to_srgb(v) } else { v };
                        next.push((v * 255.0 + 0.5).clamp(0.0, 255.0) as u8);
                    }
                }
            }
            out.push((nw, nh, next.clone()));
            prev = next;
            (w, h) = (nw, nh);
        }
        out
    }
}

pub(crate) fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).det_powf(2.4) }
}

pub(crate) fn linear_to_srgb(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.det_powf(1.0 / 2.4) - 0.055 }
}

/// How a material's alpha is used.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum AlphaMode {
    /// Alpha is ignored.
    #[default]
    Opaque,
    /// Fragments below `cutoff` are discarded (foliage, fences, decals).
    Mask { cutoff: f32 },
    /// Blended over what is behind, drawn after the opaque objects, farthest first.
    Blend,
}

/// How textures repeat and filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Wrap {
    #[default]
    Repeat,
    Clamp,
    Mirror,
}

/// A custom surface function in WGSL (see the custom-shader contract in
/// `docs/game-engine/wiki/rendering.md` and [`crate::CUSTOM_SHADER_CONTRACT`]).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CustomShader {
    /// WGSL defining `fn surface(input: SurfaceInput, base: Surface) -> Surface`, and any helper
    /// functions, constants and structs it needs. No bindings, entry points or `sc_` names.
    pub wgsl: String,
    /// Sixteen numbers the function reads as `input.params[0..4]` (colours, speeds, scales).
    pub params: [[f32; 4]; 4],
}

/// A surface as the renderer draws it. Colours are linear RGB(A). Shared through an `Arc` by
/// every instance that uses it; the renderer keeps its GPU copy while the same `Arc` is drawn.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderMaterial {
    pub name: String,
    /// Linear RGBA, multiplied by the base colour texture and the instance tint.
    pub base_color: [f32; 4],
    pub metallic: f32,
    /// Perceptual roughness, 0 (mirror) to 1 (chalk).
    pub roughness: f32,
    /// Linear RGB light the surface gives off, added after exposure (1.0 is full white before
    /// tone mapping), multiplied by the emission texture.
    pub emissive: [f32; 3],
    /// How strongly the normal map bends the normal (1: as painted).
    pub normal_scale: f32,
    pub alpha: AlphaMode,
    /// Both sides drawn (sheets, leaves); otherwise back faces are culled.
    pub double_sided: bool,
    /// Lighting skipped: the surface shows its base colour and emission (HUD markers, skies).
    pub unlit: bool,
    /// UV scale (xy) and offset (zw), applied before any texture is read.
    pub uv_transform: [f32; 4],
    pub wrap: Wrap,
    /// Nearest-texel sampling (pixel art); otherwise linear with mipmaps.
    pub nearest: bool,
    pub base_color_texture: Option<Arc<RenderTexture>>,
    /// Metalness in blue, roughness in green (multiplied by `metallic` and `roughness`).
    pub metallic_roughness_texture: Option<Arc<RenderTexture>>,
    /// A tangent-space normal map (needs UVs).
    pub normal_texture: Option<Arc<RenderTexture>>,
    pub emissive_texture: Option<Arc<RenderTexture>>,
    pub custom: Option<CustomShader>,
    /// How much light passes through (glass), 0..1. A transmissive surface shows the scene
    /// behind it bent by `ior` over `thickness`, blurred by roughness, tinted by the base colour
    /// and the attenuation; where the renderer has no scene copy (no float render targets) it is
    /// blended over what is behind instead.
    pub transmission: f32,
    /// Index of refraction, 1 (air: no bending) to 3; glass is about 1.5.
    pub ior: f32,
    /// Metres the refracted ray travels inside (solid parts); 0..10.
    pub thickness: f32,
    /// A thin sheet (a window pane): light passes straight through, no bending.
    pub thin_walled: bool,
    /// Beer–Lambert absorption: white light takes this linear colour after `attenuation_distance`
    /// metres inside (0: no absorption).
    pub attenuation_color: [f32; 3],
    pub attenuation_distance: f32,
}

impl Default for RenderMaterial {
    fn default() -> Self {
        RenderMaterial {
            name: String::new(),
            base_color: [0.8, 0.8, 0.8, 1.0],
            metallic: 0.0,
            roughness: 0.5,
            emissive: [0.0; 3],
            normal_scale: 1.0,
            alpha: AlphaMode::Opaque,
            double_sided: false,
            unlit: false,
            uv_transform: [1.0, 1.0, 0.0, 0.0],
            wrap: Wrap::Repeat,
            nearest: false,
            base_color_texture: None,
            metallic_roughness_texture: None,
            normal_texture: None,
            emissive_texture: None,
            custom: None,
            transmission: 0.0,
            ior: 1.5,
            thickness: 0.05,
            thin_walled: false,
            attenuation_color: [1.0; 3],
            attenuation_distance: 0.0,
        }
    }
}

impl RenderMaterial {
    /// A plain surface of one linear colour.
    pub fn color(base_color: [f32; 4], metallic: f32, roughness: f32) -> Self {
        RenderMaterial { base_color, metallic, roughness, ..RenderMaterial::default() }
    }

    /// Clear glass: fully transmissive, IOR 1.5, lightly tinted green-blue through its
    /// thickness (CAD `Glass` materials and `Glass - …` appearances draw with it by default).
    pub fn glass() -> Self {
        RenderMaterial {
            name: "Glass".into(),
            base_color: [1.0; 4],
            roughness: 0.02,
            transmission: 1.0,
            ior: 1.5,
            thickness: 0.1,
            attenuation_color: [0.85, 0.95, 0.93],
            attenuation_distance: 0.5,
            double_sided: false,
            ..RenderMaterial::default()
        }
    }

    /// Whether a CAD material or appearance name means glass (`Glass`, `Glass - Clear`,
    /// `Tempered glass`).
    pub fn is_glass_name(name: &str) -> bool {
        name.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w.eq_ignore_ascii_case("glass"))
    }

    /// The transmission parameters as the shader reads them: transmission, IOR, thickness and
    /// thin-walled, then the attenuation colour and distance, each clamped to its range.
    pub(crate) fn transmission_params(&self) -> ([f32; 4], [f32; 4]) {
        let finite = |v: f32, d: f32| if v.is_finite() { v } else { d };
        let t = finite(self.transmission, 0.0).clamp(0.0, 1.0);
        let ior = finite(self.ior, 1.5).clamp(1.0, 3.0);
        let thickness = finite(self.thickness, 0.0).clamp(0.0, 10.0);
        let c = self.attenuation_color.map(|v| finite(v, 1.0).clamp(0.0, 1.0));
        let d = finite(self.attenuation_distance, 0.0).clamp(0.0, 1.0e6);
        ([t, ior, thickness, f32::from(u8::from(self.thin_walled))], [c[0], c[1], c[2], d])
    }

    /// Whether it refracts the scene behind it (drawn after the opaque objects and the scene copy).
    pub fn is_transmissive(&self) -> bool {
        !self.unlit && self.transmission_params().0[0] > 0.0
    }

    /// The material's uniform block as the shaders read it (see `Material` in the WGSL).
    pub(crate) fn uniform_bytes(&self) -> Vec<u8> {
        let finite = |v: f32, d: f32| if v.is_finite() { v } else { d };
        let (mode, cutoff) = match self.alpha {
            AlphaMode::Opaque => (0.0, 0.0),
            AlphaMode::Mask { cutoff } => (1.0, finite(cutoff, 0.5)),
            AlphaMode::Blend => (2.0, 0.0),
        };
        let params = self.custom.as_ref().map(|c| c.params).unwrap_or_default();
        let mut w = Vec::with_capacity(176);
        let mut push = |v: [f32; 4]| {
            for x in v {
                w.extend_from_slice(&finite(x, 0.0).to_le_bytes());
            }
        };
        push(self.base_color);
        push([self.emissive[0], self.emissive[1], self.emissive[2], finite(self.normal_scale, 1.0)]);
        // metallic, roughness, alpha mode, alpha cutoff
        push([finite(self.metallic, 0.0).clamp(0.0, 1.0), finite(self.roughness, 0.5).clamp(0.0, 1.0), mode, cutoff]);
        // unlit, has normal map, reserved, reserved
        push([f32::from(u8::from(self.unlit)), f32::from(u8::from(self.normal_texture.is_some())), 0.0, 0.0]);
        push(self.uv_transform);
        for p in params {
            push(p);
        }
        let (transmission, attenuation) = self.transmission_params();
        push(transmission);
        push(attenuation);
        w
    }

    /// Whether it is drawn after the opaque objects.
    pub fn is_blended(&self) -> bool {
        matches!(self.alpha, AlphaMode::Blend)
    }
}
