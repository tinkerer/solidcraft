//! Meshes ready to draw: interleaved vertices, triangles grouped by CAD face, and bounds.
use cad_geom::det::DetMath;
use std::ops::Range;

use game_core::BakedMesh;

use crate::RenderError;
use crate::math::{add3, scale3, sub3};

/// Bytes per vertex on the GPU: position, normal (3 × f32 each) and UV (2 × f32).
pub const VERTEX_BYTES: u64 = 32;
/// The most vertices one [`RenderMesh`] may hold (as a baked mesh).
pub const MAX_MESH_VERTICES: usize = 4_000_000;

/// A triangle mesh in metres, as the renderer draws it. Built once per baked part and shared by
/// every instance through an `Arc`; the renderer keeps its GPU buffers while the same `Arc` is
/// drawn, so a changed mesh is a new `Arc` ([`std::sync::Arc::make_mut`] does that).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RenderMesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    /// Empty, or one per vertex.
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
    /// Index ranges of the CAD faces (triangles are sorted by face), by persistent face name, so
    /// a material can be set per face ([`crate::DrawInstance::indices`]).
    pub faces: Vec<(String, Range<u32>)>,
    /// Axis-aligned bounds in the mesh's frame, `[min, max]`.
    pub bounds: [[f32; 3]; 2],
}

impl RenderMesh {
    /// A mesh from its parts, checked: sizes agree, indices are in range, numbers are finite.
    pub fn new(positions: Vec<[f32; 3]>, normals: Vec<[f32; 3]>, uvs: Vec<[f32; 2]>, indices: Vec<u32>) -> Result<Self, RenderError> {
        let mut mesh = RenderMesh { positions, normals, uvs, indices, faces: Vec::new(), bounds: [[0.0; 3]; 2] };
        mesh.check()?;
        mesh.bounds = bounds(&mesh.positions);
        Ok(mesh)
    }

    /// A baked CAD mesh, its triangles sorted by face so each face is one index range.
    pub fn from_baked(baked: &BakedMesh) -> Result<Self, RenderError> {
        baked.validate().map_err(|e| RenderError::Mesh(e.to_string()))?;
        let triangle_count = baked.indices.len() / 3;
        let mut faces = Vec::new();
        let indices = if baked.triangle_faces.len() == triangle_count && !baked.face_names.is_empty() {
            let mut order: Vec<usize> = (0..triangle_count).collect();
            order.sort_by_key(|&t| baked.triangle_faces.get(t).copied().unwrap_or(u32::MAX));
            let mut sorted = Vec::with_capacity(baked.indices.len());
            let mut current: Option<(u32, u32)> = None;
            for t in order {
                let face = baked.triangle_faces.get(t).copied().unwrap_or(u32::MAX);
                let at = sorted.len() as u32;
                match current {
                    Some((f, _)) if f == face => {}
                    Some((f, start)) => {
                        faces.push((baked.face_names.get(f as usize).cloned().unwrap_or_default(), start..at));
                        current = Some((face, at));
                    }
                    None => current = Some((face, at)),
                }
                sorted.extend_from_slice(baked.indices.get(t * 3..t * 3 + 3).unwrap_or(&[0, 0, 0]));
            }
            if let Some((f, start)) = current {
                faces.push((baked.face_names.get(f as usize).cloned().unwrap_or_default(), start..sorted.len() as u32));
            }
            sorted
        } else {
            baked.indices.clone()
        };
        let mut mesh = RenderMesh::new(baked.positions.clone(), baked.normals.clone(), baked.uvs.clone(), indices)?;
        mesh.faces = faces;
        Ok(mesh)
    }

    fn check(&self) -> Result<(), RenderError> {
        let n = self.positions.len();
        if n > MAX_MESH_VERTICES {
            return Err(RenderError::Mesh(format!("{n} vertices, more than {MAX_MESH_VERTICES}")));
        }
        if self.normals.len() != n || (!self.uvs.is_empty() && self.uvs.len() != n) {
            return Err(RenderError::Mesh("normals or UVs do not match the positions".into()));
        }
        if !self.indices.len().is_multiple_of(3) || self.indices.iter().any(|&i| i as usize >= n) {
            return Err(RenderError::Mesh("triangle indices out of range".into()));
        }
        let finite = self.positions.iter().chain(self.normals.iter()).flatten().chain(self.uvs.iter().flatten()).all(|v| v.is_finite());
        if !finite {
            return Err(RenderError::Mesh("a vertex is not finite".into()));
        }
        Ok(())
    }

    /// The index range of the face named `name`.
    pub fn face(&self, name: &str) -> Option<Range<u32>> {
        self.faces.iter().find(|(n, _)| n == name).map(|(_, r)| r.clone())
    }

    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    /// The bounding sphere `(centre, radius)` in the mesh's frame.
    pub fn bounding_sphere(&self) -> ([f32; 3], f32) {
        let [lo, hi] = self.bounds;
        let centre = scale3(add3(lo, hi), 0.5);
        (centre, crate::math::length3(sub3(hi, centre)))
    }

    /// The vertices interleaved as the GPU reads them ([`VERTEX_BYTES`] each, little-endian).
    pub(crate) fn vertex_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.positions.len() * VERTEX_BYTES as usize);
        for (i, (p, n)) in self.positions.iter().zip(&self.normals).enumerate() {
            let uv = self.uvs.get(i).copied().unwrap_or([0.0, 0.0]);
            for v in p.iter().chain(n).chain(&uv) {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        out
    }

    /// An axis-aligned box centred on the origin, with `half` extents; each side has its own
    /// normals and a 0..1 UV square.
    pub fn cuboid(half: [f32; 3]) -> RenderMesh {
        let [hx, hy, hz] = half.map(|h| if h.is_finite() { h.abs() } else { 0.5 });
        // (normal, u axis, v axis) per side; u × v = normal, so triangles wind outward.
        let sides: [([f32; 3], [f32; 3], [f32; 3]); 6] = [
            ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
            ([-1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, 1.0]),
            ([0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
            ([0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
            ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
            ([0.0, 0.0, -1.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
        ];
        let mut mesh = RenderMesh::default();
        let names = ["+x", "-x", "+y", "-y", "+z", "-z"];
        for ((n, u, v), name) in sides.into_iter().zip(names) {
            let base = mesh.positions.len() as u32;
            let start = mesh.indices.len() as u32;
            for (su, sv) in [(-1.0f32, -1.0f32), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                let p = [0, 1, 2].map(|k| (n[k] + u[k] * su + v[k] * sv) * [hx, hy, hz][k]);
                mesh.positions.push(p);
                mesh.normals.push(n);
                mesh.uvs.push([(su + 1.0) * 0.5, (1.0 - sv) * 0.5]);
            }
            mesh.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
            mesh.faces.push((name.to_owned(), start..start + 6));
        }
        mesh.bounds = [[-hx, -hy, -hz], [hx, hy, hz]];
        mesh
    }

    /// A flat square in the XY plane facing +Z, `half` metres from the centre to each side, UVs
    /// 0..1 (u along +X, v down −Y as images read).
    pub fn plane(half: f32) -> RenderMesh {
        let h = if half.is_finite() { half.abs() } else { 1.0 };
        RenderMesh {
            positions: vec![[-h, -h, 0.0], [h, -h, 0.0], [h, h, 0.0], [-h, h, 0.0]],
            normals: vec![[0.0, 0.0, 1.0]; 4],
            uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
            indices: vec![0, 1, 2, 0, 2, 3],
            faces: Vec::new(),
            bounds: [[-h, -h, 0.0], [h, h, 0.0]],
        }
    }

    /// A UV sphere of `radius` with `segments` around and `rings` from pole to pole (each
    /// clamped to 3..=256).
    pub fn sphere(radius: f32, segments: u32, rings: u32) -> RenderMesh {
        let r = if radius.is_finite() { radius.abs() } else { 0.5 };
        let (segments, rings) = (segments.clamp(3, 256), rings.clamp(3, 256));
        let mut mesh = RenderMesh::default();
        for ring in 0..=rings {
            let v = ring as f32 / rings as f32;
            let polar = v * std::f32::consts::PI;
            for seg in 0..=segments {
                let u = seg as f32 / segments as f32;
                let azimuth = u * std::f32::consts::TAU;
                let n = [polar.det_sin() * azimuth.det_cos(), polar.det_sin() * azimuth.det_sin(), polar.det_cos()];
                mesh.positions.push(scale3(n, r));
                mesh.normals.push(n);
                mesh.uvs.push([u, v]);
            }
        }
        let row = segments + 1;
        for ring in 0..rings {
            for seg in 0..segments {
                let a = ring * row + seg;
                let b = a + row;
                mesh.indices.extend_from_slice(&[a, b, a + 1, a + 1, b, b + 1]);
            }
        }
        mesh.bounds = [[-r; 3], [r; 3]];
        mesh
    }
}

fn bounds(positions: &[[f32; 3]]) -> [[f32; 3]; 2] {
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for p in positions {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    if positions.is_empty() { [[0.0; 3]; 2] } else { [lo, hi] }
}
