//! Image-based lighting on the CPU side: an equirectangular HDR environment (decoded from a
//! Radiance `.hdr` file), its mip chain, its diffuse irradiance as nine spherical-harmonic
//! coefficients, and the split-sum BRDF table the specular term reads.
//!
//! The GPU side (the prefiltered specular cube) is in `ibl.rs`. Everything here is plain maths on
//! bounded input: a hostile file is an error, never a panic.
//!
//! Orientation (as the starter environments' manifest states it): world +Z is up; `u` runs with
//! the azimuth from −X through −Y, +X and +Y; `v` runs from +Z (top row) to −Z (bottom row):
//! `phi = 2π(u − 0.5)`, `theta = πv`, direction `(sin θ cos φ, sin θ sin φ, cos θ)`.
use cad_geom::det::DetMath;

use crate::RenderError;

/// The largest `.hdr` file accepted, in bytes.
pub const MAX_HDR_BYTES: usize = 64 * 1024 * 1024;
/// The largest equirectangular image accepted (wider inputs are refused, not resampled).
pub const MAX_HDR_WIDTH: u32 = 8192;
pub const MAX_HDR_HEIGHT: u32 = 4096;
/// The largest level uploaded to the GPU: larger images are box-filtered down to this width.
pub const MAX_ENVIRONMENT_UPLOAD_WIDTH: u32 = 1024;
/// Radiance above this is clamped (it must fit a half float).
pub const MAX_RADIANCE: f32 = 60_000.0;
/// The BRDF table's side in texels.
pub const BRDF_LUT_SIZE: u32 = 32;

/// An equirectangular environment: linear RGB radiance (display-linear, like ambient light),
/// rows top (+Z) to bottom (−Z).
#[derive(Debug, Clone, PartialEq)]
pub struct EnvironmentMap {
    width: u32,
    height: u32,
    pixels: Vec<[f32; 3]>,
}

impl EnvironmentMap {
    /// A map from pixels: `width * height` of them, each side 1 to the maximum. Values that are
    /// not finite or are negative become 0; values above [`MAX_RADIANCE`] are clamped.
    pub fn from_rgb(width: u32, height: u32, pixels: Vec<[f32; 3]>) -> Result<Self, RenderError> {
        if width == 0 || height == 0 || width > MAX_HDR_WIDTH || height > MAX_HDR_HEIGHT {
            return Err(RenderError::Texture(format!(
                "an environment of {width} × {height}: each side must be 1 to {MAX_HDR_WIDTH} × {MAX_HDR_HEIGHT}"
            )));
        }
        if pixels.len() != width as usize * height as usize {
            return Err(RenderError::Texture(format!("{} pixels for an environment of {width} × {height}", pixels.len())));
        }
        let pixels = pixels.into_iter().map(|p| p.map(clean)).collect();
        let mut map = EnvironmentMap { width, height, pixels };
        while map.width > MAX_ENVIRONMENT_UPLOAD_WIDTH {
            map = map.half();
        }
        Ok(map)
    }

    /// A map of `width` × `height` whose radiance in each world direction is `f(direction)`.
    pub fn from_fn(width: u32, height: u32, f: impl Fn([f32; 3]) -> [f32; 3]) -> Result<Self, RenderError> {
        let (w, h) = (width.clamp(1, MAX_HDR_WIDTH), height.clamp(1, MAX_HDR_HEIGHT));
        let mut pixels = Vec::with_capacity(w as usize * h as usize);
        for y in 0..h {
            for x in 0..w {
                pixels.push(f(texel_direction(x, y, w, h)));
            }
        }
        EnvironmentMap::from_rgb(w, h, pixels)
    }

    /// Decodes a Radiance RGBE (`.hdr`) file: flat, run-length (new style) or old-style repeat
    /// scanlines, `-Y height +X width` orientation only.
    pub fn from_hdr(bytes: &[u8]) -> Result<Self, RenderError> {
        let (width, height, pixels) = decode_hdr(bytes).map_err(|e| RenderError::Texture(format!("HDR environment: {e}")))?;
        EnvironmentMap::from_rgb(width, height, pixels)
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn pixels(&self) -> &[[f32; 3]] {
        &self.pixels
    }

    /// The radiance stored nearest to a direction (for tests and tools).
    pub fn lookup(&self, direction: [f32; 3]) -> [f32; 3] {
        let [u, v] = direction_uv(direction);
        let x = ((u * self.width as f32) as u32).min(self.width - 1);
        let y = ((v * self.height as f32) as u32).min(self.height - 1);
        self.pixels.get((y * self.width + x) as usize).copied().unwrap_or_default()
    }

    /// The next mip level: half the size (at least 1), box-filtered.
    pub(crate) fn half(&self) -> EnvironmentMap {
        let (w, h) = (self.width, self.height);
        let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
        let mut pixels = Vec::with_capacity(nw as usize * nh as usize);
        for y in 0..nh {
            for x in 0..nw {
                let mut sum = [0.0f32; 3];
                let mut n = 0.0f32;
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let (sx, sy) = ((x * 2 + dx).min(w - 1), (y * 2 + dy).min(h - 1));
                    if let Some(p) = self.pixels.get((sy * w + sx) as usize) {
                        for c in 0..3 {
                            sum[c] += p[c];
                        }
                        n += 1.0;
                    }
                }
                pixels.push(sum.map(|s| if n > 0.0 { s / n } else { 0.0 }));
            }
        }
        EnvironmentMap { width: nw, height: nh, pixels }
    }

    /// This level and every smaller one down to 1 × 1.
    pub(crate) fn mip_chain(&self) -> Vec<EnvironmentMap> {
        let mut out = vec![self.clone()];
        while let Some(last) = out.last() {
            if last.width == 1 && last.height == 1 {
                break;
            }
            let next = last.half();
            out.push(next);
        }
        out
    }

    /// Diffuse irradiance as nine spherical-harmonic coefficients (linear RGB), already
    /// convolved with the cosine lobe and divided by π, so a white matte surface with normal `n`
    /// shows `Σ c[i] · Yᵢ(n)` (see [`sh9_basis`]). A uniform environment of radiance `L` gives `L`.
    pub fn irradiance_sh9(&self) -> [[f32; 3]; 9] {
        // A small level is plenty for the lowest nine frequencies.
        let mut level = self.clone();
        while level.width > 128 {
            level = level.half();
        }
        let (w, h) = (level.width, level.height);
        let mut sum = [[0.0f64; 3]; 9];
        let d_phi = std::f64::consts::TAU / f64::from(w);
        let d_theta = std::f64::consts::PI / f64::from(h);
        for y in 0..h {
            let theta = (f64::from(y) + 0.5) * d_theta;
            let weight = theta.det_sin() * d_theta * d_phi;
            for x in 0..w {
                let d = texel_direction(x, y, w, h);
                let basis = sh9_basis(d);
                let Some(p) = level.pixels.get((y * w + x) as usize) else { continue };
                for (i, b) in basis.iter().enumerate() {
                    for c in 0..3 {
                        sum[i][c] += f64::from(p[c]) * f64::from(*b) * weight;
                    }
                }
            }
        }
        // Cosine-lobe convolution (π, 2π/3, π/4 per band), then ÷ π.
        let band = [1.0, 2.0 / 3.0, 2.0 / 3.0, 2.0 / 3.0, 0.25, 0.25, 0.25, 0.25, 0.25];
        let mut out = [[0.0f32; 3]; 9];
        for i in 0..9 {
            for c in 0..3 {
                out[i][c] = (sum[i][c] * band[i]) as f32;
            }
        }
        out
    }
}

/// Replaces non-finite and negative radiance with 0 and clamps the rest to [`MAX_RADIANCE`].
fn clean(v: f32) -> f32 {
    if v.is_finite() && v > 0.0 { v.min(MAX_RADIANCE) } else { 0.0 }
}

/// The world direction through the centre of texel `(x, y)` of a `w` × `h` equirectangular image.
pub fn texel_direction(x: u32, y: u32, w: u32, h: u32) -> [f32; 3] {
    let u = (x as f32 + 0.5) / w.max(1) as f32;
    let v = (y as f32 + 0.5) / h.max(1) as f32;
    let phi = std::f32::consts::TAU * (u - 0.5);
    let theta = std::f32::consts::PI * v;
    let (st, ct) = theta.det_sin_cos();
    let (sp, cp) = phi.det_sin_cos();
    [st * cp, st * sp, ct]
}

/// The equirectangular `[u, v]` (0..1) of a world direction.
pub fn direction_uv(d: [f32; 3]) -> [f32; 2] {
    let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    if !(len > 1e-20) || !len.is_finite() {
        return [0.5, 0.0];
    }
    let (x, y, z) = (d[0] / len, d[1] / len, d[2] / len);
    let phi = y.det_atan2(x);
    let theta = z.clamp(-1.0, 1.0).det_acos();
    [(phi / std::f32::consts::TAU + 0.5).clamp(0.0, 1.0), (theta / std::f32::consts::PI).clamp(0.0, 1.0)]
}

/// The nine real spherical-harmonic basis functions at a unit direction (the same constants and
/// order as the shader's `sc_sh9`).
pub fn sh9_basis(d: [f32; 3]) -> [f32; 9] {
    let [x, y, z] = d;
    [
        0.282_095,
        0.488_603 * y,
        0.488_603 * z,
        0.488_603 * x,
        1.092_548 * x * y,
        1.092_548 * y * z,
        0.315_392 * (3.0 * z * z - 1.0),
        1.092_548 * x * z,
        0.546_274 * (x * x - y * y),
    ]
}

/// Evaluates SH9 irradiance (as [`EnvironmentMap::irradiance_sh9`] returns it) at a normal.
pub fn sh9_irradiance(sh: &[[f32; 3]; 9], n: [f32; 3]) -> [f32; 3] {
    let b = sh9_basis(n);
    let mut out = [0.0f32; 3];
    for (i, c) in sh.iter().enumerate() {
        for k in 0..3 {
            out[k] += c[k] * b[i];
        }
    }
    out.map(|v| v.max(0.0))
}

// ---------------------------------------------------------------------------------------------
// Radiance RGBE

fn decode_hdr(bytes: &[u8]) -> Result<(u32, u32, Vec<[f32; 3]>), String> {
    if bytes.len() > MAX_HDR_BYTES {
        return Err(format!("{} bytes, more than {MAX_HDR_BYTES}", bytes.len()));
    }
    let mut at = 0usize;
    let line = |at: &mut usize| next_line(bytes, at);
    let first = line(&mut at).ok_or("no header")?;
    if !(first.starts_with(b"#?RADIANCE") || first.starts_with(b"#?RGBE")) {
        return Err("not a Radiance file (it must start with #?RADIANCE)".into());
    }
    let mut exposure = 1.0f64;
    let mut lines = 0;
    loop {
        lines += 1;
        if lines > 512 {
            return Err("the header is too long".into());
        }
        let l = line(&mut at).ok_or("the header never ends")?;
        if l.is_empty() {
            break;
        }
        let text = std::str::from_utf8(l).unwrap_or("");
        if let Some(format) = text.strip_prefix("FORMAT=") {
            if format.trim() != "32-bit_rle_rgbe" {
                return Err(format!("format {format:?}: only 32-bit_rle_rgbe is read"));
            }
        } else if let Some(e) = text.strip_prefix("EXPOSURE=") {
            let e: f64 = e.trim().parse().map_err(|_| "an EXPOSURE that is not a number")?;
            if !(e.is_finite() && e > 1e-12 && e < 1e12) {
                return Err("an EXPOSURE out of range".into());
            }
            exposure *= e;
        }
    }
    let res = line(&mut at).ok_or("no resolution line")?;
    let res = std::str::from_utf8(res).map_err(|_| "a resolution line that is not text")?;
    let parts: Vec<&str> = res.split_whitespace().collect();
    let (height, width) = match parts.as_slice() {
        ["-Y", h, "+X", w] => (h.parse::<u32>().map_err(|_| "a bad height")?, w.parse::<u32>().map_err(|_| "a bad width")?),
        _ => return Err(format!("resolution {res:?}: only \"-Y <height> +X <width>\" is read")),
    };
    if width == 0 || height == 0 || width > MAX_HDR_WIDTH || height > MAX_HDR_HEIGHT {
        return Err(format!("{width} × {height}: each side must be 1 to {MAX_HDR_WIDTH} × {MAX_HDR_HEIGHT}"));
    }
    let w = width as usize;
    let data = bytes.get(at..).unwrap_or_default();
    let mut pos = 0usize;
    let mut rgbe = vec![[0u8; 4]; w * height as usize];
    let mut row = vec![[0u8; 4]; w];
    for y in 0..height as usize {
        read_scanline(data, &mut pos, &mut row)?;
        if let Some(dst) = rgbe.get_mut(y * w..(y + 1) * w) {
            dst.copy_from_slice(&row);
        }
    }
    let scale = 1.0 / exposure;
    let pixels = rgbe
        .iter()
        .map(|p| {
            if p[3] == 0 {
                return [0.0; 3];
            }
            let f = pow2(i32::from(p[3]) - 136) * scale;
            [(f64::from(p[0]) + 0.5) * f, (f64::from(p[1]) + 0.5) * f, (f64::from(p[2]) + 0.5) * f].map(|v| v as f32)
        })
        .collect();
    Ok((width, height, pixels))
}

/// The bytes up to the next newline (at most 4 KiB), moving `at` past it.
fn next_line<'a>(bytes: &'a [u8], at: &mut usize) -> Option<&'a [u8]> {
    let rest = bytes.get(*at..)?;
    let end = rest.iter().take(4096).position(|&b| b == b'\n')?;
    *at += end + 1;
    rest.get(..end)
}

/// 2^k for an exponent an RGBE byte can give.
fn pow2(k: i32) -> f64 {
    let k = k.clamp(-1000, 1000);
    f64::from_bits(((k + 1023) as u64) << 52)
}

fn byte(data: &[u8], pos: &mut usize) -> Result<u8, String> {
    let b = *data.get(*pos).ok_or("the pixels end early")?;
    *pos += 1;
    Ok(b)
}

fn read_scanline(data: &[u8], pos: &mut usize, row: &mut [[u8; 4]]) -> Result<(), String> {
    let w = row.len();
    let head = data.get(*pos..*pos + 4);
    if let Some(&[2, 2, hi, lo]) = head
        && (8..0x8000).contains(&w)
        && hi & 0x80 == 0
    {
        if (usize::from(hi) << 8 | usize::from(lo)) != w {
            return Err("a run-length scanline of the wrong width".into());
        }
        *pos += 4;
        for c in 0..4 {
            let mut x = 0usize;
            while x < w {
                let count = byte(data, pos)?;
                if count > 128 {
                    let n = usize::from(count - 128);
                    let v = byte(data, pos)?;
                    if x + n > w {
                        return Err("a run overflows its scanline".into());
                    }
                    for px in row.iter_mut().skip(x).take(n) {
                        px[c] = v;
                    }
                    x += n;
                } else {
                    let n = usize::from(count);
                    if n == 0 || x + n > w {
                        return Err("a bad literal run".into());
                    }
                    for px in row.iter_mut().skip(x).take(n) {
                        px[c] = byte(data, pos)?;
                    }
                    x += n;
                }
            }
        }
        return Ok(());
    }
    // Flat pixels, with old-style repeats (1, 1, 1, n: the last pixel n << shift more times).
    let mut x = 0usize;
    let mut shift = 0u32;
    while x < w {
        let p = [byte(data, pos)?, byte(data, pos)?, byte(data, pos)?, byte(data, pos)?];
        if p[0] == 1 && p[1] == 1 && p[2] == 1 {
            if x == 0 || shift > 16 {
                return Err("an old-style repeat with nothing to repeat".into());
            }
            let n = usize::from(p[3]) << shift;
            if x + n > w {
                return Err("a repeat overflows its scanline".into());
            }
            let last = row.get(x - 1).copied().unwrap_or_default();
            for px in row.iter_mut().skip(x).take(n) {
                *px = last;
            }
            x += n;
            shift += 8;
        } else {
            if let Some(px) = row.get_mut(x) {
                *px = p;
            }
            x += 1;
            shift = 0;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Half floats and the BRDF table

/// An f32 as IEEE half-float bits (round to nearest; beyond the range: ±65504; tiny: 0).
pub fn f16_bits(v: f32) -> u16 {
    let v = if v.is_nan() { 0.0 } else { v.clamp(-65_504.0, 65_504.0) };
    let bits = v.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    let mant = bits & 0x7f_ffff;
    if exp <= 0 {
        if exp < -10 {
            return sign;
        }
        // Subnormal half.
        let m = (mant | 0x80_0000) >> (1 - exp);
        return sign | ((m + 0x1000) >> 13) as u16;
    }
    let rounded = ((exp as u32) << 10 | (mant >> 13)) + u32::from(mant & 0x1000 != 0);
    sign | rounded.min(0x7bff) as u16
}

/// Half-float bits as an f32.
pub fn f16_value(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = i32::from((h >> 10) & 0x1f);
    let mant = f32::from(h & 0x3ff);
    let v = match exp {
        0 => mant / 1024.0 * (pow2(-14) as f32),
        31 => 65_504.0,
        e => (1.0 + mant / 1024.0) * (pow2(e - 15) as f32),
    };
    sign * v
}

/// The split-sum BRDF table: `size` × `size`, `[scale, bias]` of F0 for the GGX specular lobe
/// at `n·v` (x, texel centres) and perceptual roughness (y). Computed once with 128 importance
/// samples per texel (Hammersley points, Smith visibility with k = α/2, α = roughness²).
pub fn brdf_lut(size: u32) -> Vec<[f32; 2]> {
    let size = size.clamp(2, 256);
    let samples = 128u32;
    let mut out = Vec::with_capacity((size * size) as usize);
    for y in 0..size {
        let rough = (y as f32 + 0.5) / size as f32;
        let a = rough * rough;
        let k = a / 2.0;
        for x in 0..size {
            let n_dot_v = ((x as f32 + 0.5) / size as f32).max(1e-3);
            let v = [(1.0 - n_dot_v * n_dot_v).max(0.0).sqrt(), 0.0, n_dot_v];
            let (mut sa, mut sb) = (0.0f32, 0.0f32);
            for i in 0..samples {
                let (e1, e2) = (i as f32 / samples as f32, radical_inverse(i));
                let phi = std::f32::consts::TAU * e1;
                let cos_t = ((1.0 - e2) / (1.0 + (a * a - 1.0) * e2)).max(0.0).sqrt();
                let sin_t = (1.0 - cos_t * cos_t).max(0.0).sqrt();
                let (sp, cp) = phi.det_sin_cos();
                let hv = [sin_t * cp, sin_t * sp, cos_t];
                let vdh = v[0] * hv[0] + v[1] * hv[1] + v[2] * hv[2];
                let l = [2.0 * vdh * hv[0] - v[0], 2.0 * vdh * hv[1] - v[1], 2.0 * vdh * hv[2] - v[2]];
                let (ndl, ndh, vdh) = (l[2].max(0.0), hv[2].max(0.0), vdh.max(0.0));
                if ndl > 0.0 {
                    let g1 = |c: f32| c / (c * (1.0 - k) + k);
                    let g = g1(n_dot_v) * g1(ndl);
                    let g_vis = g * vdh / (ndh * n_dot_v).max(1e-6);
                    let fc = (1.0 - vdh).det_powf(5.0);
                    sa += (1.0 - fc) * g_vis;
                    sb += fc * g_vis;
                }
            }
            out.push([(sa / samples as f32).clamp(0.0, 1.0), (sb / samples as f32).clamp(0.0, 1.0)]);
        }
    }
    out
}

/// Van der Corput radical inverse in base 2.
fn radical_inverse(i: u32) -> f32 {
    i.reverse_bits() as f32 * 2.328_306_4e-10
}
