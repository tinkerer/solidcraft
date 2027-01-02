//! CAD baked for play: what `game-build` writes and the renderer, physics and player read. A
//! standalone player has no CAD kernel, so everything it draws or collides with is here.
use serde::{Deserialize, Serialize};

use crate::{GameError, Transform};

/// The most vertices one baked mesh may hold.
pub const MAX_VERTICES: usize = 4_000_000;

/// A triangle mesh in metres, with per-vertex normals and UVs and, per triangle, the CAD face it
/// came from (an index into `face_names`) so materials can be assigned per face.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct BakedMesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
    pub triangle_faces: Vec<u32>,
    /// Persistent names of the design's faces.
    pub face_names: Vec<String>,
}

impl BakedMesh {
    /// Sizes agree, indices are in range and every number is finite.
    pub fn validate(&self) -> Result<(), GameError> {
        let n = self.positions.len();
        if n > MAX_VERTICES {
            return Err(GameError::Invalid(format!("{n} vertices, more than {MAX_VERTICES}")));
        }
        if self.normals.len() != n || (!self.uvs.is_empty() && self.uvs.len() != n) {
            return Err(GameError::Invalid("normals or uvs do not match positions".into()));
        }
        if !self.indices.len().is_multiple_of(3) || self.indices.iter().any(|&i| i as usize >= n) {
            return Err(GameError::Invalid("triangle indices out of range".into()));
        }
        if !self.triangle_faces.is_empty()
            && (self.triangle_faces.len() != self.indices.len() / 3 || self.triangle_faces.iter().any(|&f| f as usize >= self.face_names.len()))
        {
            return Err(GameError::Invalid("triangle faces do not match".into()));
        }
        let finite = self.positions.iter().chain(self.normals.iter()).flatten().chain(self.uvs.iter().flatten()).all(|v| v.is_finite());
        if !finite {
            return Err(GameError::NotFinite { field: "mesh" });
        }
        Ok(())
    }
}

/// One rigid part of a baked design (a body, or a component that moves as one).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct BakedPart {
    /// The body or component path in the design (`Turret/Barrel`).
    pub path: String,
    /// Where the part sits in the design's frame, in metres.
    pub transform: Transform,
    pub mesh: BakedMesh,
    /// The CAD material's name, for the material library's physical lookup.
    pub cad_material: Option<String>,
    /// Kilograms, from the exact B-rep volume and the material density.
    pub mass: Option<f64>,
    /// Centre of mass in the part's frame, metres.
    pub center_of_mass: Option<[f64; 3]>,
    /// Convex pieces for a moving collider, each a point cloud in the part's frame.
    pub convex_hulls: Vec<Vec<[f32; 3]>>,
    /// The look the part has in its design (its assigned appearance and texture maps), and the
    /// game material the build made of it. `None`: the design gives the part no look of its own
    /// (or it was baked before looks were), and the player goes by `cad_material` as before.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub appearance: Option<BakedAppearance>,
}

/// The most texture maps one baked appearance carries (base colour, normal, roughness, metallic).
pub const MAX_APPEARANCE_MAPS: usize = 8;
/// The longest name, path or id a baked appearance holds.
const MAX_APPEARANCE_TEXT: usize = 512;

/// A part's look as its design gives it, baked: the appearance's colour, opacity and PBR
/// parameters, its glow, and the image maps a render setup puts on the body with their planar
/// projection. `material` names the game material (`materials/<material>.json` in the bundle)
/// the build made of it, which the player draws the part with unless the game gives the object a
/// material of its own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct BakedAppearance {
    /// The game material's id: lower-case letters, digits, `-` and `_`.
    pub material: String,
    /// The look's name in the design (`Steel - Satin PBR`, `Custom`).
    pub name: String,
    /// sRGB base colour.
    pub color: [u8; 3],
    /// 1 is opaque.
    pub opacity: f64,
    /// The look's own PBR parameters, when it has them (a plain colour has none).
    pub metallic: Option<f64>,
    pub roughness: Option<f64>,
    /// Kept for the record: game materials have no index of refraction.
    pub dielectric_ior: Option<f64>,
    /// sRGB glow colour and strength, when the look gives off light.
    pub emissive: Option<BakedGlow>,
    /// The image maps, by role, as bundle files.
    pub maps: Vec<BakedTextureMap>,
    /// How the maps lie on the part; `None` when there are no maps.
    pub mapping: Option<BakedPlanarMapping>,
    /// How strongly the normal map tilts the surface, 0 to 1.
    pub normal_strength: f64,
    /// Where the maps came from: `<render setup>` and, for a built-in surface, its id.
    pub source: String,
}

/// A look's glow.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct BakedGlow {
    pub color: [u8; 3],
    pub strength: f64,
}

/// One image map of a baked appearance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct BakedTextureMap {
    /// `base_color`, `normal_open_gl`, `roughness` or `metallic`.
    pub role: String,
    /// The bundle file of the image as the design holds it (PNG).
    pub path: String,
    /// The SHA-256 (hex) of the design's image.
    pub sha256: String,
}

/// A planar projection in the part's frame, in metres: a point `p` is at
/// `((p − origin)·u / |u|², ±(p − origin)·v / |v|²)` in the images (minus when `flip_v`), so an
/// axis's length is the metres one repeat covers.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct BakedPlanarMapping {
    pub origin: [f64; 3],
    pub u: [f64; 3],
    pub v: [f64; 3],
    pub flip_v: bool,
}

impl BakedAppearance {
    /// Bounded text, finite numbers in range, and a mapping whose axes have a length.
    pub fn validate(&self) -> Result<(), GameError> {
        let id_ok = (1..=64).contains(&self.material.len())
            && self.material.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
        if !id_ok {
            return Err(GameError::Invalid(format!("appearance material id {:?} is not 1 to 64 of a-z, 0-9, '-', '_'", self.material)));
        }
        if self.name.len() > MAX_APPEARANCE_TEXT || self.source.len() > MAX_APPEARANCE_TEXT {
            return Err(GameError::Invalid("an appearance's name or source is too long".into()));
        }
        let unit = [Some(self.opacity), self.metallic, self.roughness, Some(self.normal_strength)];
        if unit.iter().flatten().any(|v| !v.is_finite()) || self.dielectric_ior.is_some_and(|v| !v.is_finite()) {
            return Err(GameError::NotFinite { field: "appearance" });
        }
        if unit.iter().flatten().any(|v| !(0.0..=1.0).contains(v)) {
            return Err(GameError::Invalid("an appearance's opacity, metallic, roughness or normal strength is not in 0..=1".into()));
        }
        if let Some(g) = self.emissive
            && !(g.strength.is_finite() && g.strength >= 0.0)
        {
            return Err(GameError::Invalid("an appearance's glow strength is not a number of at least 0".into()));
        }
        if self.maps.len() > MAX_APPEARANCE_MAPS {
            return Err(GameError::Invalid(format!("an appearance has more than {MAX_APPEARANCE_MAPS} maps")));
        }
        for m in &self.maps {
            let inside = !m.path.is_empty()
                && m.path.len() <= MAX_APPEARANCE_TEXT
                && !m.path.starts_with('/')
                && !m.path.contains(['\\', ':'])
                && !m.path.split('/').any(|p| p == ".." || p.is_empty())
                && !m.path.chars().any(char::is_control);
            if !inside || m.role.len() > 64 || m.sha256.len() > 128 {
                return Err(GameError::Invalid(format!("appearance map {:?} is not a bundle file", m.path)));
            }
        }
        if let Some(p) = &self.mapping {
            let len2 = |a: [f64; 3]| a.iter().map(|c| c * c).sum::<f64>();
            if p.origin.iter().chain(p.u.iter()).chain(p.v.iter()).any(|c| !c.is_finite()) {
                return Err(GameError::NotFinite { field: "appearance mapping" });
            }
            if !(len2(p.u) > 0.0 && len2(p.v) > 0.0) {
                return Err(GameError::Invalid("an appearance mapping's axis has no length".into()));
            }
        }
        Ok(())
    }
}

/// A joint kept from the design's assembly (turret yaw, barrel pitch, wheels).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct BakedJoint {
    pub name: String,
    /// `revolute`, `slider`, `rigid`, `cylindrical`, `ball`, `planar`.
    pub kind: String,
    pub parent: String,
    pub child: String,
    /// The joint frame in the parent part's frame.
    pub frame: Transform,
    pub limits: Option<[f64; 2]>,
}

/// A whole design baked: `baked/<design>.json` in a built game.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct BakedModel {
    pub design: String,
    /// A digest of the design file it was baked from, to tell when to bake again.
    pub source_digest: String,
    pub parts: Vec<BakedPart>,
    pub joints: Vec<BakedJoint>,
}

impl BakedModel {
    pub fn validate(&self) -> Result<(), GameError> {
        for p in &self.parts {
            p.mesh.validate()?;
            if !p.transform.is_finite() {
                return Err(GameError::NotFinite { field: "part transform" });
            }
            if let Some(a) = &p.appearance {
                a.validate()?;
            }
        }
        for j in &self.joints {
            let known = |n: &str| n.is_empty() || self.parts.iter().any(|p| p.path == n);
            if !known(&j.parent) || !known(&j.child) {
                return Err(GameError::Invalid(format!("joint {:?} names a part that is not baked", j.name)));
            }
        }
        Ok(())
    }
}
