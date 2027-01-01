//! Images and procedural textures, generated in pure Rust.
//!
//! Every pattern is a function of `(u, v)` in the unit square that repeats with period 1 in
//! both directions, so a generated image tiles without seams. Only integer hashing, `+ - * /`
//! and `floor` are used, so every platform generates the same bytes. Images are sRGB RGBA8
//! (like image files); a normal map generated from a height is linear data.
use serde::{Deserialize, Serialize};

use crate::{MaterialError, Result, Rgba8};

/// The largest image side.
pub const MAX_SIDE: u32 = 4096;

/// An RGBA8 image, rows top to bottom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    /// `width * height * 4` bytes.
    pub pixels: Vec<u8>,
}

impl RgbaImage {
    pub fn new(width: u32, height: u32) -> Result<Self> {
        if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
            return Err(MaterialError::Invalid(format!("image {width}×{height} is not within 1..={MAX_SIDE} per side")));
        }
        Ok(RgbaImage { width, height, pixels: vec![0; width as usize * height as usize * 4] })
    }

    fn index(&self, x: u32, y: u32) -> Option<usize> {
        (x < self.width && y < self.height).then(|| (y as usize * self.width as usize + x as usize) * 4)
    }

    /// The pixel at `(x, y)`, or transparent black outside the image.
    pub fn get(&self, x: u32, y: u32) -> Rgba8 {
        let mut out = [0u8; 4];
        if let Some(i) = self.index(x, y)
            && let Some(p) = self.pixels.get(i..i + 4)
        {
            out.copy_from_slice(p);
        }
        Rgba8(out)
    }

    pub fn put(&mut self, x: u32, y: u32, c: Rgba8) {
        if let Some(i) = self.index(x, y)
            && let Some(p) = self.pixels.get_mut(i..i + 4)
        {
            p.copy_from_slice(&c.0);
        }
    }
}

/// A texture made by a pattern, not read from a file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProceduralTexture {
    /// `cells` × `cells` squares of two colours.
    Checker { cells: u32, a: Rgba8, b: Rgba8 },
    /// Smooth fractal value noise between two colours; `scale` features per tile.
    Noise { scale: u32, octaves: u32, seed: u32, a: Rgba8, b: Rgba8 },
    /// Fine streaks along U, as left by grinding or brushing metal. `streaks` 0..=1.
    BrushedMetal { base: Rgba8, streaks: f32, seed: u32 },
    /// Blotches of 2 to 6 colours, domain-warped for an organic edge (vehicle camouflage).
    Camo { colors: Vec<Rgba8>, scale: u32, seed: u32 },
    /// Running-bond brickwork: `rows` courses (even, so it tiles) of `columns` bricks, with
    /// `mortar` joints as a fraction of a brick's height and per-brick colour `variation`.
    Brick { rows: u32, columns: u32, mortar: f32, brick: Rgba8, mortar_color: Rgba8, variation: f32, seed: u32 },
    /// Growth rings across V, warped by noise, with grain along U.
    WoodGrain { rings: u32, light: Rgba8, dark: Rgba8, seed: u32 },
    /// A tangent-space normal map (linear) from another pattern's height: brick courses stand
    /// out of their mortar; other patterns use their brightness as height.
    NormalFromHeight { source: Box<ProceduralTexture>, strength: f32 },
}

/// How deep `NormalFromHeight` may nest.
const MAX_DEPTH: usize = 4;

impl ProceduralTexture {
    pub fn validate(&self) -> Result<()> {
        self.validate_at(0)
    }

    fn validate_at(&self, depth: usize) -> Result<()> {
        let bad = |m: String| Err(MaterialError::Invalid(m));
        match self {
            ProceduralTexture::Checker { cells, .. } if !(1..=256).contains(cells) => bad(format!("checker cells {cells} not in 1..=256")),
            ProceduralTexture::Noise { scale, octaves, .. } if !(1..=256).contains(scale) || !(1..=8).contains(octaves) => {
                bad(format!("noise scale {scale} (1..=256) or octaves {octaves} (1..=8) out of range"))
            }
            ProceduralTexture::BrushedMetal { streaks, .. } if !(0.0..=1.0).contains(streaks) => bad(format!("streaks {streaks} not in 0..=1")),
            ProceduralTexture::Camo { colors, scale, .. } if !(2..=6).contains(&colors.len()) || !(1..=64).contains(scale) => {
                bad(format!("camo needs 2..=6 colours (has {}) and scale 1..=64 (is {scale})", colors.len()))
            }
            ProceduralTexture::Brick { rows, columns, mortar, variation, .. }
                if !(2..=64).contains(rows) || !rows.is_multiple_of(2) || !(1..=64).contains(columns) =>
            {
                let _ = (mortar, variation);
                bad(format!("brick rows {rows} must be even in 2..=64 and columns {columns} in 1..=64"))
            }
            ProceduralTexture::Brick { mortar, variation, .. } if !(0.0..=0.45).contains(mortar) || !(0.0..=1.0).contains(variation) => {
                bad(format!("brick mortar {mortar} (0..=0.45) or variation {variation} (0..=1) out of range"))
            }
            ProceduralTexture::WoodGrain { rings, .. } if !(1..=128).contains(rings) => bad(format!("wood rings {rings} not in 1..=128")),
            ProceduralTexture::NormalFromHeight { source, strength } => {
                if depth >= MAX_DEPTH {
                    return bad("procedural textures nest too deep".into());
                }
                if !(0.0..=64.0).contains(strength) {
                    return bad(format!("normal strength {strength} not in 0..=64"));
                }
                source.validate_at(depth + 1)
            }
            _ => Ok(()),
        }
    }

    /// The colour at `(u, v)`; repeats with period 1.
    pub fn sample(&self, u: f32, v: f32) -> Rgba8 {
        let (u, v) = (wrap01(u), wrap01(v));
        match self {
            ProceduralTexture::Checker { cells, a, b } => {
                let n = (*cells).max(1) as f32;
                let (i, j) = ((u * n).floor() as i64, (v * n).floor() as i64);
                if (i + j).rem_euclid(2) == 0 { *a } else { *b }
            }
            ProceduralTexture::Noise { scale, octaves, seed, a, b } => {
                let p = (*scale).max(1);
                a.mix(*b, fbm(u * p as f32, v * p as f32, p, p, (*octaves).clamp(1, 8), *seed))
            }
            ProceduralTexture::BrushedMetal { base, streaks, seed } => {
                // Long in U, thin in V: 4 features across, 512 down.
                let fine = value_noise(u * 4.0, v * 512.0, 4, 512, *seed);
                let coarse = value_noise(u * 2.0, v * 64.0, 2, 64, seed.wrapping_add(1));
                let k = 1.0 + streaks.clamp(0.0, 1.0) * ((fine - 0.5) * 0.35 + (coarse - 0.5) * 0.15);
                base.scaled(k)
            }
            ProceduralTexture::Camo { colors, scale, seed } => {
                let n = colors.len();
                if n == 0 {
                    return Rgba8([0, 0, 0, 255]);
                }
                let band = (camo_field(u, v, *scale, *seed) * n as f32).floor().clamp(0.0, (n - 1) as f32) as usize;
                colors.get(band).copied().unwrap_or(Rgba8([0, 0, 0, 255]))
            }
            ProceduralTexture::Brick { rows, columns, mortar, brick, mortar_color, variation, seed } => {
                let b = brick_cell(u, v, *rows, *columns, *mortar);
                if b.in_mortar {
                    let grit = value_noise(u * 64.0, v * 64.0, 64, 64, seed.wrapping_add(7));
                    return mortar_color.scaled(0.92 + 0.16 * grit);
                }
                let tone = unit(hash(b.column, b.row, *seed)) * 2.0 - 1.0;
                let speckle = value_noise(u * 128.0, v * 128.0, 128, 128, seed.wrapping_add(3)) - 0.5;
                brick.scaled(1.0 + variation.clamp(0.0, 1.0) * (0.25 * tone + 0.15 * speckle))
            }
            ProceduralTexture::WoodGrain { rings, light, dark, seed } => {
                let warp = fbm(u * 2.0, v * 2.0, 2, 2, 3, *seed) - 0.5;
                let t = v * (*rings).max(1) as f32 + warp * 1.5;
                let ring = t - t.floor();
                // Late wood is a thin dark band at the end of each ring.
                let late = smoothstep(0.6, 0.95, ring);
                let grain = value_noise(u * 8.0, v * 256.0, 8, 256, seed.wrapping_add(11)) - 0.5;
                light.mix(*dark, (late + grain * 0.3).clamp(0.0, 1.0))
            }
            ProceduralTexture::NormalFromHeight { .. } => Rgba8([128, 128, 255, 255]),
        }
    }

    /// The height at `(u, v)` in 0..=1, for normal maps.
    pub fn height(&self, u: f32, v: f32) -> f32 {
        let (u, v) = (wrap01(u), wrap01(v));
        match self {
            ProceduralTexture::Brick { rows, columns, mortar, seed, .. } => {
                let b = brick_cell(u, v, *rows, *columns, *mortar);
                if b.in_mortar {
                    0.0
                } else {
                    let bevel = smoothstep(0.0, 0.08, b.edge_distance);
                    let pits = value_noise(u * 96.0, v * 96.0, 96, 96, seed.wrapping_add(5));
                    bevel * (0.92 + 0.08 * pits)
                }
            }
            ProceduralTexture::NormalFromHeight { source, .. } => source.height(u, v),
            other => {
                let c = other.sample(u, v).0;
                (0.2126 * f32::from(c[0]) + 0.7152 * f32::from(c[1]) + 0.0722 * f32::from(c[2])) / 255.0
            }
        }
    }

    /// The image of this pattern, `size` × `size` pixels.
    pub fn generate(&self, size: u32) -> Result<RgbaImage> {
        self.validate()?;
        let mut img = RgbaImage::new(size, size)?;
        let s = size as f32;
        match self {
            ProceduralTexture::NormalFromHeight { source, strength } => {
                let n = size as usize;
                let mut h = vec![0f32; n * n];
                for y in 0..size {
                    for x in 0..size {
                        if let Some(slot) = h.get_mut(y as usize * n + x as usize) {
                            // Row 0 is the top of the image, where V is 1 (as for colour).
                            *slot = source.height((x as f32 + 0.5) / s, 1.0 - (y as f32 + 0.5) / s);
                        }
                    }
                }
                let at = |x: i64, y: i64| {
                    let (x, y) = (x.rem_euclid(n as i64) as usize, y.rem_euclid(n as i64) as usize);
                    h.get(y * n + x).copied().unwrap_or(0.0)
                };
                // Slopes per texel, scaled so `strength` 1 means a full height step across 1/64 of the tile.
                let k = strength * s / 64.0 * 0.5;
                for y in 0..size {
                    for x in 0..size {
                        let (xi, yi) = (i64::from(x), i64::from(y));
                        let dx = (at(xi + 1, yi) - at(xi - 1, yi)) * k;
                        // Image rows go down, V (and +Y of the normal) goes up.
                        let dy = (at(xi, yi - 1) - at(xi, yi + 1)) * k;
                        let len = cad_geom::det::sqrt(f64::from(dx * dx + dy * dy + 1.0)) as f32;
                        let enc = |c: f32| ((c / len * 0.5 + 0.5) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                        img.put(x, y, Rgba8([enc(-dx), enc(-dy), enc(1.0), 255]));
                    }
                }
            }
            _ => {
                for y in 0..size {
                    for x in 0..size {
                        // Row 0 is the top of the image, where V is 1.
                        let u = (x as f32 + 0.5) / s;
                        let v = 1.0 - (y as f32 + 0.5) / s;
                        img.put(x, y, self.sample(u, v));
                    }
                }
            }
        }
        Ok(img)
    }
}

fn wrap01(x: f32) -> f32 {
    if !x.is_finite() {
        return 0.0;
    }
    let f = x - x.floor();
    if f >= 1.0 { 0.0 } else { f }
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A 32-bit integer hash of a lattice point (an original mix of multiply and xorshift steps).
fn hash(x: u32, y: u32, seed: u32) -> u32 {
    let mut h = seed.wrapping_mul(0x9E37_79B1) ^ x.wrapping_mul(0x85EB_CA77) ^ y.wrapping_mul(0xC2B2_AE3D).rotate_left(13);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^= h >> 15;
    h
}

/// A hash as a number in 0..1.
fn unit(h: u32) -> f32 {
    (h >> 8) as f32 / 16_777_216.0
}

/// Value noise in 0..=1 on an integer lattice that repeats every `px` × `py` cells.
fn value_noise(x: f32, y: f32, px: u32, py: u32, seed: u32) -> f32 {
    let (px, py) = (i64::from(px.max(1)), i64::from(py.max(1)));
    let (xf, yf) = (x.floor(), y.floor());
    let (fx, fy) = (x - xf, y - yf);
    // Reduce to one period first, so huge coordinates cannot overflow `+ 1`.
    let (xi, yi) = ((xf as i64).rem_euclid(px), (yf as i64).rem_euclid(py));
    let corner = |i: i64, j: i64| unit(hash(i.rem_euclid(px) as u32, j.rem_euclid(py) as u32, seed));
    // Quintic fade: flat ends, so the gradient is continuous across cells.
    let fade = |t: f32| t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
    let (sx, sy) = (fade(fx), fade(fy));
    let a = corner(xi, yi) + (corner(xi + 1, yi) - corner(xi, yi)) * sx;
    let b = corner(xi, yi + 1) + (corner(xi + 1, yi + 1) - corner(xi, yi + 1)) * sx;
    a + (b - a) * sy
}

/// Fractal sums of value noise: each octave twice the frequency and half the weight.
fn fbm(x: f32, y: f32, px: u32, py: u32, octaves: u32, seed: u32) -> f32 {
    let (mut sum, mut weight, mut amp, mut f) = (0.0, 0.0, 1.0, 1u32);
    for o in 0..octaves {
        sum += amp * value_noise(x * f as f32, y * f as f32, px.saturating_mul(f), py.saturating_mul(f), seed.wrapping_add(o * 101));
        weight += amp;
        amp *= 0.5;
        f = f.saturating_mul(2);
    }
    if weight > 0.0 { sum / weight } else { 0.0 }
}

/// 0..1 field for camouflage: warped fractal noise, stretched so colour bands are about even.
fn camo_field(u: f32, v: f32, scale: u32, seed: u32) -> f32 {
    let s = scale.max(1);
    let wx = fbm(u * 2.0, v * 2.0, 2, 2, 2, seed.wrapping_add(17)) - 0.5;
    let wy = fbm(u * 2.0, v * 2.0, 2, 2, 2, seed.wrapping_add(29)) - 0.5;
    let (wu, wv) = (u + 0.25 * wx, v + 0.25 * wy);
    let n = fbm(wu * s as f32, wv * s as f32, s, s, 4, seed);
    ((n - 0.5) * 2.6 + 0.5).clamp(0.0, 0.9999)
}

struct BrickCell {
    row: u32,
    column: u32,
    in_mortar: bool,
    /// Distance to the nearest joint, in brick heights.
    edge_distance: f32,
}

fn brick_cell(u: f32, v: f32, rows: u32, columns: u32, mortar: f32) -> BrickCell {
    let (rows, columns) = (rows.max(1), columns.max(1));
    let y = v * rows as f32;
    let row = (y.floor() as u32).min(rows - 1);
    let shift = if row % 2 == 1 { 0.5 } else { 0.0 };
    let x = u * columns as f32 + shift;
    let column = (x.floor() as i64).rem_euclid(i64::from(columns)) as u32;
    let (fx, fy) = (x - x.floor(), y - y.floor());
    // A brick is 1/columns wide and 1/rows tall, so rows/columns brick heights wide: measure
    // both distances in brick heights.
    let aspect = rows as f32 / columns as f32;
    let dx = fx.min(1.0 - fx) * aspect;
    let dy = fy.min(1.0 - fy);
    let half = mortar * 0.5;
    let d = dx.min(dy);
    BrickCell { row, column, in_mortar: d < half, edge_distance: d - half }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> Vec<ProceduralTexture> {
        let c = |r, g, b| Rgba8::rgb(r, g, b);
        vec![
            ProceduralTexture::Checker { cells: 8, a: c(0, 0, 0), b: c(255, 255, 255) },
            ProceduralTexture::Noise { scale: 8, octaves: 4, seed: 3, a: c(0, 0, 0), b: c(255, 255, 255) },
            ProceduralTexture::BrushedMetal { base: c(180, 184, 190), streaks: 0.8, seed: 1 },
            ProceduralTexture::Camo { colors: vec![c(80, 90, 50), c(120, 110, 70), c(50, 45, 35), c(150, 140, 100)], scale: 3, seed: 9 },
            ProceduralTexture::Brick {
                rows: 8,
                columns: 4,
                mortar: 0.12,
                brick: c(150, 60, 40),
                mortar_color: c(190, 185, 175),
                variation: 0.5,
                seed: 2,
            },
            ProceduralTexture::WoodGrain { rings: 12, light: c(200, 150, 95), dark: c(130, 85, 45), seed: 4 },
        ]
    }

    #[test]
    fn every_pattern_repeats_with_period_one() {
        for p in all() {
            for (u, v) in [(0.0f32, 0.0f32), (0.25, 0.5), (0.125, 0.875), (0.5, 0.0625)] {
                assert_eq!(p.sample(u, v), p.sample(u + 1.0, v), "{p:?} u");
                assert_eq!(p.sample(u, v), p.sample(u, v - 1.0), "{p:?} v");
            }
        }
    }

    #[test]
    fn images_tile_without_a_seam() {
        // The jump across the wrap (last column to first) is no bigger than jumps inside.
        for p in all()
            .into_iter()
            .filter(|p| !matches!(p, ProceduralTexture::Checker { .. } | ProceduralTexture::Brick { .. } | ProceduralTexture::Camo { .. }))
        {
            let img = p.generate(64).unwrap_or_else(|e| panic!("{e}"));
            let diff = |a: Rgba8, b: Rgba8| a.0.iter().zip(b.0.iter()).map(|(x, y)| i32::from(*x).abs_diff(i32::from(*y))).max().unwrap_or(0);
            let mut inner = 0;
            let mut across = 0;
            for y in 0..64 {
                for x in 0..63 {
                    inner = inner.max(diff(img.get(x, y), img.get(x + 1, y)));
                }
                across = across.max(diff(img.get(63, y), img.get(0, y)));
            }
            assert!(across <= inner + 2, "{p:?}: across {across} inner {inner}");
        }
    }

    #[test]
    fn generation_is_deterministic_and_sized() {
        for p in all() {
            let a = p.generate(32).unwrap_or_else(|e| panic!("{e}"));
            let b = p.generate(32).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(a, b);
            assert_eq!(a.pixels.len(), 32 * 32 * 4);
            // Not a flat colour.
            let first = a.get(0, 0);
            assert!(a.pixels.chunks(4).any(|px| px != first.0), "{p:?} is flat");
        }
    }

    #[test]
    fn checker_is_a_checker() {
        let p = ProceduralTexture::Checker { cells: 2, a: Rgba8::rgb(0, 0, 0), b: Rgba8::rgb(255, 255, 255) };
        let img = p.generate(16).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(img.get(0, 15), Rgba8::rgb(0, 0, 0)); // bottom-left: u, v near 0
        assert_eq!(img.get(15, 15), Rgba8::rgb(255, 255, 255));
        assert_eq!(img.get(15, 0), Rgba8::rgb(0, 0, 0));
    }

    #[test]
    fn camo_uses_every_colour() {
        let p = &all()[3];
        let img = p.generate(128).unwrap_or_else(|e| panic!("{e}"));
        if let ProceduralTexture::Camo { colors, .. } = p {
            for c in colors {
                let n = img.pixels.chunks(4).filter(|px| *px == c.0).count();
                assert!(n > 128 * 128 / 20, "colour {c:?} covers only {n} pixels");
            }
        }
    }

    #[test]
    fn brick_normals_point_out_of_the_mortar() {
        let brick = all()[4].clone();
        let n = ProceduralTexture::NormalFromHeight { source: Box::new(brick), strength: 2.0 };
        let img = n.generate(128).unwrap_or_else(|e| panic!("{e}"));
        // The middle of a brick is flat: straight up.
        let mid = img.get(32, 8);
        assert!(mid.0[2] > 240, "{mid:?}");
        // Somewhere the normal tilts strongly (brick edges).
        assert!(img.pixels.chunks(4).any(|p| p[2] < 200));
        // The normal map lines up with the colour map: where a brick starts after a joint
        // (going right), its edge faces left (red below the middle).
        let colour = all()[4].generate(128).unwrap_or_else(|e| panic!("{e}"));
        let mortar = |x: u32| colour.get(x, 8).0[1] > 150;
        assert!(!mortar(32), "the middle pixel is brick");
        let start = (1..127).find(|&x| mortar(x - 1) && !mortar(x)).unwrap_or(0);
        assert!(start > 0);
        assert!((start.saturating_sub(2)..start + 3).any(|x| img.get(x, 8).0[0] < 100), "edge at {start}");
    }

    #[test]
    fn hostile_patterns_are_rejected() {
        let c = Rgba8::rgb(1, 2, 3);
        let bad = [
            ProceduralTexture::Checker { cells: 0, a: c, b: c },
            ProceduralTexture::Noise { scale: 1, octaves: 99, seed: 0, a: c, b: c },
            ProceduralTexture::BrushedMetal { base: c, streaks: f32::NAN, seed: 0 },
            ProceduralTexture::Camo { colors: vec![c], scale: 2, seed: 0 },
            ProceduralTexture::Brick { rows: 3, columns: 2, mortar: 0.1, brick: c, mortar_color: c, variation: 0.1, seed: 0 },
            ProceduralTexture::Brick { rows: 4, columns: 2, mortar: 0.9, brick: c, mortar_color: c, variation: 0.1, seed: 0 },
            ProceduralTexture::WoodGrain { rings: 0, light: c, dark: c, seed: 0 },
        ];
        for p in bad {
            assert!(p.validate().is_err(), "{p:?}");
            assert!(p.generate(16).is_err());
        }
        let mut deep = ProceduralTexture::Checker { cells: 2, a: c, b: c };
        for _ in 0..10 {
            deep = ProceduralTexture::NormalFromHeight { source: Box::new(deep), strength: 1.0 };
        }
        assert!(deep.validate().is_err());
        assert!(RgbaImage::new(0, 4).is_err() && RgbaImage::new(MAX_SIDE + 1, 1).is_err());
        // Sampling never panics, whatever the coordinates.
        for p in all() {
            for x in [f32::NAN, f32::INFINITY, -1e30, 1e30, -0.0] {
                let _ = p.sample(x, x);
                let _ = p.height(x, x);
            }
        }
    }
}
