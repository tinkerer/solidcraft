//! The PBR surface (metal-roughness), texture references, samplers and texture transforms.
use serde::{Deserialize, Serialize};

use crate::texture::ProceduralTexture;
use crate::{MaterialError, Result, Rgba};

/// A 2D transform of texture coordinates: `uv' = R(rotation) · (uv · scale) + offset`, rotation
/// in radians counter-clockwise about the origin. `scale` 2 repeats a texture twice.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UvTransform {
    pub scale: [f32; 2],
    pub offset: [f32; 2],
    pub rotation: f32,
}

impl Default for UvTransform {
    fn default() -> Self {
        UvTransform::IDENTITY
    }
}

impl UvTransform {
    pub const IDENTITY: UvTransform = UvTransform { scale: [1.0, 1.0], offset: [0.0, 0.0], rotation: 0.0 };

    pub fn is_identity(&self) -> bool {
        *self == UvTransform::IDENTITY
    }

    pub fn is_finite(&self) -> bool {
        self.scale.iter().chain(self.offset.iter()).all(|v| v.is_finite()) && self.rotation.is_finite()
    }

    /// The 2×3 matrix `[[a, b, tx], [c, d, ty]]` with `u' = a·u + b·v + tx`, `v' = c·u + d·v + ty`.
    pub fn matrix(&self) -> [[f32; 3]; 2] {
        let (s, c) = cad_geom::det::sin_cos(f64::from(self.rotation));
        let (s, c) = (s as f32, c as f32);
        let [sx, sy] = self.scale;
        [[c * sx, -s * sy, self.offset[0]], [s * sx, c * sy, self.offset[1]]]
    }

    pub fn apply(&self, uv: [f32; 2]) -> [f32; 2] {
        let m = self.matrix();
        [m[0][0] * uv[0] + m[0][1] * uv[1] + m[0][2], m[1][0] * uv[0] + m[1][1] * uv[1] + m[1][2]]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wrap {
    #[default]
    Repeat,
    MirrorRepeat,
    ClampToEdge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Filter {
    Nearest,
    #[default]
    Linear,
}

/// How a texture is sampled. The renderer makes one GPU sampler per distinct value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Sampler {
    pub wrap_u: Wrap,
    pub wrap_v: Wrap,
    pub mag_filter: Filter,
    pub min_filter: Filter,
    /// Filter between mip levels (`Nearest` or `Linear`); `None`: no mipmaps.
    pub mipmap_filter: Option<Filter>,
    /// 1 (off) to 16.
    pub anisotropy: u8,
}

impl Default for Sampler {
    fn default() -> Self {
        Sampler {
            wrap_u: Wrap::Repeat,
            wrap_v: Wrap::Repeat,
            mag_filter: Filter::Linear,
            min_filter: Filter::Linear,
            mipmap_filter: Some(Filter::Linear),
            anisotropy: 4,
        }
    }
}

/// Whether a texture's texels are sRGB-encoded colour or linear data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorSpace {
    /// Colour maps: base colour, emission.
    #[default]
    Srgb,
    /// Data maps: normal, metallic-roughness, occlusion, masks.
    Linear,
}

/// Where a texture's pixels come from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum TextureSource {
    /// An image file of the game (`textures/steel.png`), relative to the game folder.
    File { path: String },
    /// Generated in Rust at build or load time (see [`ProceduralTexture`]).
    Procedural {
        pattern: ProceduralTexture,
        /// Pixels per side when generated (a power of two, 16..=4096).
        #[serde(default = "default_size")]
        size: u32,
    },
}

fn default_size() -> u32 {
    512
}

/// The longest texture file path.
pub const MAX_PATH: usize = 512;

/// One texture of a material's texture set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextureRef {
    pub source: TextureSource,
    #[serde(default)]
    pub color_space: ColorSpace,
    #[serde(default)]
    pub sampler: Sampler,
    /// Applied to the UV before sampling.
    #[serde(default, skip_serializing_if = "UvTransform::is_identity")]
    pub transform: UvTransform,
}

impl TextureRef {
    pub fn file(path: &str, color_space: ColorSpace) -> Self {
        TextureRef { source: TextureSource::File { path: path.into() }, color_space, sampler: Sampler::default(), transform: UvTransform::IDENTITY }
    }

    pub fn procedural(texture: ProceduralTexture, size: u32, color_space: ColorSpace) -> Self {
        TextureRef {
            source: TextureSource::Procedural { pattern: texture, size },
            color_space,
            sampler: Sampler::default(),
            transform: UvTransform::IDENTITY,
        }
    }

    pub fn validate(&self) -> Result<()> {
        if !self.transform.is_finite() {
            return Err(MaterialError::NotFinite("texture transform"));
        }
        if !(1..=16).contains(&self.sampler.anisotropy) {
            return Err(MaterialError::Invalid(format!("anisotropy {} is not in 1..=16", self.sampler.anisotropy)));
        }
        match &self.source {
            TextureSource::File { path } => {
                if path.is_empty() || path.len() > MAX_PATH {
                    return Err(MaterialError::Invalid("a texture path is empty or longer than 512 bytes".into()));
                }
                // Relative and inside the game: no parent steps, roots or drive letters.
                let bad = path.starts_with('/')
                    || path.starts_with('\\')
                    || path.contains(':')
                    || path.split(['/', '\\']).any(|p| p == "..")
                    || path.chars().any(|c| c.is_control());
                if bad {
                    return Err(MaterialError::Invalid(format!("texture path {path:?} must be relative to the game folder")));
                }
                Ok(())
            }
            TextureSource::Procedural { pattern, size } => {
                if !(16..=crate::texture::MAX_SIDE).contains(size) || !size.is_power_of_two() {
                    return Err(MaterialError::Invalid(format!("procedural size {size} is not a power of two in 16..=4096")));
                }
                pattern.validate()
            }
        }
    }
}

/// How a surface's alpha is used.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum AlphaMode {
    /// Alpha ignored; fully opaque.
    #[default]
    Opaque,
    /// Cut out where alpha is below `cutoff` (foliage, grilles, decals).
    Mask { cutoff: f32 },
    /// Blended over what is behind, sorted back to front (glass, smoke).
    Blend,
}

/// A metal-roughness PBR surface. Each constant multiplies its map when the map is set, as in
/// the common interchange formats. Maps name textures in the material's texture set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PbrSurface {
    /// Linear RGBA; alpha is coverage (see `alpha_mode`).
    pub base_color: Rgba,
    pub base_color_map: Option<String>,
    /// 0 dielectric, 1 metal.
    pub metallic: f32,
    /// Perceptual roughness, 0 mirror to 1 matte.
    pub roughness: f32,
    /// Green channel roughness, blue channel metallic (linear).
    pub metallic_roughness_map: Option<String>,
    /// A tangent-space normal map (linear, +Y up).
    pub normal_map: Option<String>,
    pub normal_strength: f32,
    /// Red channel ambient occlusion (linear).
    pub occlusion_map: Option<String>,
    pub occlusion_strength: f32,
    /// Linear RGB emitted light, times `emission_strength`.
    pub emission: [f32; 3],
    pub emission_strength: f32,
    pub emission_map: Option<String>,
    /// A clear lacquer layer over the base (car paint, varnished wood), 0..=1.
    pub clearcoat: f32,
    pub clearcoat_roughness: f32,
    pub alpha_mode: AlphaMode,
    /// Draw back faces too (thin sheets, leaves).
    pub double_sided: bool,
    /// Light that passes through and refracts (glass, clear plastic), 0..=1.
    pub transmission: f32,
    /// Index of refraction, 1..=3 (glass about 1.5).
    pub ior: f32,
    /// Metres light travels inside (solid parts), 0..=10.
    pub thickness: f32,
    /// A thin sheet (a window pane): light passes straight through.
    pub thin_walled: bool,
    /// Beer–Lambert absorption: the linear colour white light takes after `attenuation_distance`
    /// metres inside (0: no absorption).
    pub attenuation_color: [f32; 3],
    pub attenuation_distance: f32,
}

impl Default for PbrSurface {
    fn default() -> Self {
        PbrSurface {
            base_color: Rgba([0.8, 0.8, 0.8, 1.0]),
            base_color_map: None,
            metallic: 0.0,
            roughness: 0.5,
            metallic_roughness_map: None,
            normal_map: None,
            normal_strength: 1.0,
            occlusion_map: None,
            occlusion_strength: 1.0,
            emission: [0.0; 3],
            emission_strength: 1.0,
            emission_map: None,
            clearcoat: 0.0,
            clearcoat_roughness: 0.03,
            alpha_mode: AlphaMode::Opaque,
            double_sided: false,
            transmission: 0.0,
            ior: 1.5,
            thickness: 0.05,
            thin_walled: false,
            attenuation_color: [1.0; 3],
            attenuation_distance: 0.0,
        }
    }
}

impl PbrSurface {
    /// The texture names this surface uses, in a fixed order.
    pub fn maps(&self) -> impl Iterator<Item = &str> {
        [&self.base_color_map, &self.metallic_roughness_map, &self.normal_map, &self.occlusion_map, &self.emission_map]
            .into_iter()
            .filter_map(|m| m.as_deref())
    }

    pub fn validate(&self) -> Result<()> {
        let scalars = [
            self.metallic,
            self.roughness,
            self.normal_strength,
            self.occlusion_strength,
            self.emission_strength,
            self.clearcoat,
            self.clearcoat_roughness,
            self.transmission,
            self.ior,
            self.thickness,
            self.attenuation_distance,
        ];
        if !self.base_color.is_finite() || scalars.iter().chain(self.emission.iter()).chain(self.attenuation_color.iter()).any(|v| !v.is_finite()) {
            return Err(MaterialError::NotFinite("surface"));
        }
        for (name, v) in [
            ("metallic", self.metallic),
            ("roughness", self.roughness),
            ("occlusion strength", self.occlusion_strength),
            ("clearcoat", self.clearcoat),
            ("clearcoat roughness", self.clearcoat_roughness),
            ("transmission", self.transmission),
            ("alpha", self.base_color.alpha()),
        ] {
            if !(0.0..=1.0).contains(&v) {
                return Err(MaterialError::Invalid(format!("{name} {v} is not in 0..=1")));
            }
        }
        if self.base_color.rgb().iter().any(|c| *c < 0.0) || self.emission.iter().any(|c| *c < 0.0) || self.emission_strength < 0.0 {
            return Err(MaterialError::Invalid("a colour is below zero".into()));
        }
        if !(1.0..=3.0).contains(&self.ior) {
            return Err(MaterialError::Invalid(format!("index of refraction {} is not in 1..=3", self.ior)));
        }
        if !(0.0..=10.0).contains(&self.thickness) || self.attenuation_distance < 0.0 {
            return Err(MaterialError::Invalid("thickness must be 0..=10 m and attenuation distance at least 0".into()));
        }
        if self.attenuation_color.iter().any(|c| !(0.0..=1.0).contains(c)) {
            return Err(MaterialError::Invalid("attenuation colour channels must be in 0..=1".into()));
        }
        if !(0.0..=10.0).contains(&self.normal_strength) {
            return Err(MaterialError::Invalid(format!("normal strength {} is not in 0..=10", self.normal_strength)));
        }
        if let AlphaMode::Mask { cutoff } = self.alpha_mode
            && !(0.0..=1.0).contains(&cutoff)
        {
            return Err(MaterialError::Invalid(format!("alpha cutoff {cutoff} is not in 0..=1")));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transform_scales_then_rotates_then_offsets() {
        let t = UvTransform { scale: [2.0, 1.0], offset: [0.5, 0.0], rotation: std::f32::consts::FRAC_PI_2 };
        let [u, v] = t.apply([1.0, 0.0]);
        // (1,0) -> scale (2,0) -> rotate 90° (0,2) -> offset (0.5,2)
        assert!((u - 0.5).abs() < 1e-6 && (v - 2.0).abs() < 1e-6, "{u} {v}");
        assert_eq!(UvTransform::IDENTITY.apply([0.25, 0.75]), [0.25, 0.75]);
    }

    #[test]
    fn texture_paths_stay_in_the_game() {
        for bad in ["", "/etc/passwd", "../x.png", "a/../../x.png", "C:\\x.png", "a\\..\\b.png", "a\nb.png"] {
            assert!(TextureRef::file(bad, ColorSpace::Srgb).validate().is_err(), "{bad:?}");
        }
        assert!(TextureRef::file("textures/steel.png", ColorSpace::Srgb).validate().is_ok());
    }

    #[test]
    fn surface_ranges() {
        assert!(PbrSurface::default().validate().is_ok());
        let s = PbrSurface { roughness: 1.5, ..PbrSurface::default() };
        assert!(s.validate().is_err());
        let s = PbrSurface { emission: [f32::NAN, 0.0, 0.0], ..PbrSurface::default() };
        assert!(s.validate().is_err());
        let s = PbrSurface { alpha_mode: AlphaMode::Mask { cutoff: 2.0 }, ..PbrSurface::default() };
        assert!(s.validate().is_err());
        let s: PbrSurface = serde_json::from_str(r##"{"base_color": "#ff8000", "alpha_mode": {"mode": "mask", "cutoff": 0.5}}"##).unwrap_or_default();
        assert_eq!(s.alpha_mode, AlphaMode::Mask { cutoff: 0.5 });
        assert!(serde_json::from_str::<PbrSurface>(r#"{"roughnes": 1}"#).is_err());
    }
}
