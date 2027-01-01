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
