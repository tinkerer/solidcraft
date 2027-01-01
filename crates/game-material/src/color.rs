//! Colours. Materials store linear RGBA; authors may write `"#rrggbb"` / `"#rrggbbaa"` (sRGB),
//! which is converted on load. Saved files always hold the linear array.
use serde::{Deserialize, Deserializer, Serialize};

use crate::{MaterialError, Result};

/// A linear-light RGBA colour, each channel 0..=1 (emission may go above 1).
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(transparent)]
pub struct Rgba(pub [f32; 4]);

impl Default for Rgba {
    fn default() -> Self {
        Rgba::WHITE
    }
}

impl Rgba {
    pub const WHITE: Rgba = Rgba([1.0, 1.0, 1.0, 1.0]);
    pub const BLACK: Rgba = Rgba([0.0, 0.0, 0.0, 1.0]);

    /// From sRGB bytes, as CAD appearances and colour pickers give them.
    pub fn from_srgb8(rgb: [u8; 3], alpha: f32) -> Rgba {
        Rgba([srgb_to_linear(rgb[0]), srgb_to_linear(rgb[1]), srgb_to_linear(rgb[2]), alpha])
    }

    /// `#rgb`, `#rrggbb` or `#rrggbbaa` (sRGB; alpha is linear coverage).
    pub fn from_hex(s: &str) -> Result<Rgba> {
        let h = s.trim().trim_start_matches('#');
        let bad = || MaterialError::Invalid(format!("{s:?} is not a #rrggbb colour"));
        if !h.is_ascii() {
            return Err(bad());
        }
        let byte = |i: usize| u8::from_str_radix(h.get(i..i + 2).unwrap_or("x"), 16).map_err(|_| bad());
        match h.len() {
            3 => {
                let d = |i: usize| u8::from_str_radix(h.get(i..i + 1).unwrap_or("x"), 16).map(|v| v * 17).map_err(|_| bad());
                Ok(Rgba::from_srgb8([d(0)?, d(1)?, d(2)?], 1.0))
            }
            6 => Ok(Rgba::from_srgb8([byte(0)?, byte(2)?, byte(4)?], 1.0)),
            8 => Ok(Rgba::from_srgb8([byte(0)?, byte(2)?, byte(4)?], f32::from(byte(6)?) / 255.0)),
            _ => Err(bad()),
        }
    }

    pub fn rgb(&self) -> [f32; 3] {
        [self.0[0], self.0[1], self.0[2]]
    }

    pub fn alpha(&self) -> f32 {
        self.0[3]
    }

    pub fn is_finite(&self) -> bool {
        self.0.iter().all(|c| c.is_finite())
    }

    /// Back to sRGB bytes (clamped), for images and pickers.
    pub fn to_srgb8(&self) -> [u8; 4] {
        let a = (self.0[3].clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        [linear_to_srgb(self.0[0]), linear_to_srgb(self.0[1]), linear_to_srgb(self.0[2]), a]
    }
}

impl<'de> Deserialize<'de> for Rgba {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            Hex(String),
            Rgb([f32; 3]),
            Rgba([f32; 4]),
        }
        match Wire::deserialize(d)? {
            Wire::Hex(s) => Rgba::from_hex(&s).map_err(serde::de::Error::custom),
            Wire::Rgb([r, g, b]) => Ok(Rgba([r, g, b, 1.0])),
            Wire::Rgba(c) => Ok(Rgba(c)),
        }
    }
}

/// An sRGB byte to linear light (the standard piecewise curve).
pub fn srgb_to_linear(c: u8) -> f32 {
    let c = f64::from(c) / 255.0;
    let l = if c <= 0.04045 { c / 12.92 } else { cad_geom::det::powf((c + 0.055) / 1.055, 2.4) };
    l as f32
}

/// Linear light to an sRGB byte, clamped to 0..=1 first.
pub fn linear_to_srgb(l: f32) -> u8 {
    let l = if l.is_finite() { f64::from(l).clamp(0.0, 1.0) } else { 0.0 };
    let c = if l <= 0.0031308 { l * 12.92 } else { 1.055 * cad_geom::det::powf(l, 1.0 / 2.4) - 0.055 };
    (c * 255.0 + 0.5).clamp(0.0, 255.0) as u8
}

/// An sRGB colour as bytes, for procedural textures (which are stored sRGB, like image files).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct Rgba8(pub [u8; 4]);

impl Rgba8 {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Rgba8 {
        Rgba8([r, g, b, 255])
    }

    /// Mixes in sRGB space: `t` 0 gives `self`, 1 gives `other`.
    pub fn mix(self, other: Rgba8, t: f32) -> Rgba8 {
        let t = if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.0 };
        let mut out = [0u8; 4];
        for (i, o) in out.iter_mut().enumerate() {
            let a = f32::from(self.0[i]);
            let b = f32::from(other.0[i]);
            *o = (a + (b - a) * t + 0.5).clamp(0.0, 255.0) as u8;
        }
        Rgba8(out)
    }

    /// Scales the colour channels (not alpha) by `k`.
    pub fn scaled(self, k: f32) -> Rgba8 {
        let k = if k.is_finite() { k.max(0.0) } else { 1.0 };
        let s = |c: u8| (f32::from(c) * k + 0.5).clamp(0.0, 255.0) as u8;
        Rgba8([s(self.0[0]), s(self.0[1]), s(self.0[2]), self.0[3]])
    }
}

impl<'de> Deserialize<'de> for Rgba8 {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Wire {
            Hex(String),
            Rgb([u8; 3]),
            Rgba([u8; 4]),
        }
        match Wire::deserialize(d)? {
            Wire::Hex(s) => {
                let c = Rgba::from_hex(&s).map_err(serde::de::Error::custom)?;
                Ok(Rgba8(c.to_srgb8()))
            }
            Wire::Rgb([r, g, b]) => Ok(Rgba8([r, g, b, 255])),
            Wire::Rgba(c) => Ok(Rgba8(c)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srgb_round_trips_every_byte() {
        for b in 0..=255u8 {
            assert_eq!(linear_to_srgb(srgb_to_linear(b)), b);
        }
    }

    #[test]
    fn hex_forms() {
        assert_eq!(Rgba::from_hex("#ffffff").ok(), Some(Rgba::WHITE));
        assert_eq!(Rgba::from_hex("#000").ok(), Some(Rgba::BLACK));
        let c = Rgba::from_hex("#80808080").ok();
        assert!(c.is_some_and(|c| (c.0[3] - 128.0 / 255.0).abs() < 1e-6 && (c.0[0] - 0.2158).abs() < 1e-3));
        for bad in ["", "#12", "#gggggg", "#ééé", "#1234567"] {
            assert!(Rgba::from_hex(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn json_accepts_hex_and_arrays() {
        let c: Rgba = serde_json::from_str("\"#ff0000\"").unwrap_or_default();
        assert_eq!(c, Rgba([1.0, 0.0, 0.0, 1.0]));
        let c: Rgba = serde_json::from_str("[0.5, 0.25, 0.0]").unwrap_or_default();
        assert_eq!(c, Rgba([0.5, 0.25, 0.0, 1.0]));
        let c: Rgba8 = serde_json::from_str("\"#102030\"").unwrap_or(Rgba8([0; 4]));
        assert_eq!(c, Rgba8([16, 32, 48, 255]));
    }
}
