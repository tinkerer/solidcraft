//! UV mapping: fills a [`BakedMesh`]'s texture coordinates by a projection, or tidies the
//! coordinates the CAD bake gave it (B-rep face parameters).
//!
//! Projections are computed per triangle corner, then vertices whose corners disagree are split,
//! so box mapping gets a clean edge between sides and cylindrical and spherical mapping get a
//! clean seam (no triangle whose U runs backwards across the whole texture). Original vertex
//! indices stay valid: split copies are appended at the end.
use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use solidcraft_game_core::BakedMesh;

use crate::{MaterialError, Result, UvTransform};

/// The most vertices a mapped mesh may have: game-core's limit for a baked mesh.
const MAX_VERTICES: usize = 4_000_000;

/// How coordinates are made. Lengths are metres (baked meshes are in metres); each projection's
/// size says how many metres one repeat of the texture covers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum UvProjection {
    /// Onto a plane: `u = (p - origin)·û / |u_axis|`, likewise `v`. An axis's length is the
    /// metres one repeat covers.
    Planar { origin: [f32; 3], u_axis: [f32; 3], v_axis: [f32; 3] },
    /// Each triangle onto the side of a box it faces most (the bake-time form of tri-planar
    /// mapping). `size` metres per repeat.
    Box { origin: [f32; 3], size: f32 },
    /// Around an axis: U goes once round (starting at `reference`, counter-clockwise about
    /// `axis`), V along the axis at `height` metres per repeat.
    Cylindrical { origin: [f32; 3], axis: [f32; 3], reference: [f32; 3], height: f32 },
    /// Latitude and longitude about `center`: U once round as for cylindrical, V from the
    /// south pole (0) to the north pole (1) along `axis`.
    Spherical { center: [f32; 3], axis: [f32; 3], reference: [f32; 3] },
    /// Keep the coordinates baked from the CAD faces' own parameters (`u`, `v` of each B-rep
    /// face), normalised per face.
    FaceParameters {
        #[serde(default)]
        normalize: FaceUvNormalize,
    },
}

/// What to do with B-rep face parameters, face by face.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum FaceUvNormalize {
    /// As baked (parameter units: radians, millimetres, or 0..1 for splines).
    Keep,
    /// Each face's parameter range stretched to the unit square: one copy of the texture per face.
    UnitSquare,
    /// Scaled (U and V separately) so texture distances match surface distances: `size` metres
    /// per repeat on every face, whatever its parameterisation.
    #[default]
    Metric,
}

/// A projection, an optional transform after it and the CAD faces it applies to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UvMapping {
    pub projection: UvProjection,
    #[serde(default, skip_serializing_if = "UvTransform::is_identity")]
    pub transform: UvTransform,
    /// Persistent face names; empty: every face.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub faces: Vec<String>,
}

impl UvMapping {
    pub fn new(projection: UvProjection) -> Self {
        UvMapping { projection, transform: UvTransform::IDENTITY, faces: Vec::new() }
    }

    pub fn validate(&self) -> Result<()> {
        if !self.transform.is_finite() {
            return Err(MaterialError::NotFinite("UV transform"));
        }
        if self.faces.len() > 100_000 {
            return Err(MaterialError::TooLarge { what: "UV face list", size: self.faces.len(), max: 100_000 });
        }
        let finite = |vs: &[[f32; 3]]| vs.iter().flatten().all(|v| v.is_finite());
        let positive = |s: f32, what: &str| {
            if s.is_finite() && s > 0.0 { Ok(()) } else { Err(MaterialError::Invalid(format!("{what} {s} must be above zero"))) }
        };
        match &self.projection {
            UvProjection::Planar { origin, u_axis, v_axis } => {
                if !finite(&[*origin, *u_axis, *v_axis]) {
                    return Err(MaterialError::NotFinite("planar projection"));
                }
                if len2(d3(*u_axis)) <= 0.0 || len2(d3(*v_axis)) <= 0.0 {
                    return Err(MaterialError::Invalid("a planar axis has zero length".into()));
                }
                Ok(())
            }
            UvProjection::Box { origin, size } => {
                if !finite(&[*origin]) {
                    return Err(MaterialError::NotFinite("box projection"));
                }
                positive(*size, "box size")
            }
            UvProjection::Cylindrical { origin, axis, reference, height } => {
                if !finite(&[*origin, *axis, *reference]) {
                    return Err(MaterialError::NotFinite("cylindrical projection"));
                }
                frame(*axis, *reference)?;
                positive(*height, "cylinder height")
            }
            UvProjection::Spherical { center, axis, reference } => {
                if !finite(&[*center, *axis, *reference]) {
                    return Err(MaterialError::NotFinite("spherical projection"));
                }
                frame(*axis, *reference).map(|_| ())
            }
            UvProjection::FaceParameters { .. } => Ok(()),
        }
    }
}

/// What a mapping did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct UvReport {
    /// Triangles given new coordinates.
    pub triangles: usize,
    /// Vertices appended where corners disagreed (box edges, seams, poles, face borders).
    pub vertices_added: usize,
}

/// Fills `mesh.uvs` for the mapping's faces. Other faces keep their coordinates (or get zeros
/// if the mesh had none). The mesh is left unchanged on error.
pub fn apply_uv_mapping(mesh: &mut BakedMesh, mapping: &UvMapping) -> Result<UvReport> {
    mesh.validate()?;
    mapping.validate()?;
    let tri_count = mesh.indices.len() / 3;
    let selected = selected_triangles(mesh, &mapping.faces)?;
    let old_uv = |v: u32| mesh.uvs.get(v as usize).copied().unwrap_or([0.0, 0.0]);
    let mut corners: Vec<[f32; 2]> = mesh.indices.iter().map(|&v| old_uv(v)).collect();

    match &mapping.projection {
        UvProjection::FaceParameters { normalize } => {
            if mesh.uvs.is_empty() {
                return Err(MaterialError::Mesh("the mesh has no face parameters (it was baked without UVs)".into()));
            }
            face_parameters(mesh, &selected, *normalize, &mut corners);
        }
        projection => {
            for t in 0..tri_count {
                if !selected.get(t).copied().unwrap_or(false) {
                    continue;
                }
                let p = tri_positions(mesh, t);
                let uv = project_triangle(projection, p, tri_normal(mesh, t, p))?;
                for (k, c) in uv.iter().enumerate() {
                    if let Some(slot) = corners.get_mut(t * 3 + k) {
                        *slot = *c;
                    }
                }
            }
        }
    }

    if !mapping.transform.is_identity() {
        for t in (0..tri_count).filter(|t| selected.get(*t).copied().unwrap_or(false)) {
            for k in 0..3 {
                if let Some(c) = corners.get_mut(t * 3 + k) {
                    *c = mapping.transform.apply(*c);
                }
            }
        }
    }
    if corners.iter().flatten().any(|v| !v.is_finite()) {
        return Err(MaterialError::NotFinite("computed UVs"));
    }
    let added = weld(mesh, &corners)?;
    Ok(UvReport { triangles: selected.iter().filter(|s| **s).count(), vertices_added: added })
}

fn selected_triangles(mesh: &BakedMesh, faces: &[String]) -> Result<Vec<bool>> {
    let tri_count = mesh.indices.len() / 3;
    if faces.is_empty() {
        return Ok(vec![true; tri_count]);
    }
    if mesh.triangle_faces.is_empty() {
        return Err(MaterialError::Mesh("faces are named but the mesh has no face ids".into()));
    }
    let mut wanted = HashSet::new();
    for name in faces {
        let i = mesh.face_names.iter().position(|n| n == name).ok_or_else(|| MaterialError::Mesh(format!("no face {name:?} in the mesh")))?;
        wanted.insert(i as u32);
    }
    Ok(mesh.triangle_faces.iter().map(|f| wanted.contains(f)).collect())
}

type P3 = [f64; 3];

fn d3(v: [f32; 3]) -> P3 {
    [f64::from(v[0]), f64::from(v[1]), f64::from(v[2])]
}
fn sub(a: P3, b: P3) -> P3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: P3, b: P3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: P3, b: P3) -> P3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn scale(a: P3, k: f64) -> P3 {
    [a[0] * k, a[1] * k, a[2] * k]
}
fn len2(a: P3) -> f64 {
    dot(a, a)
}
fn len(a: P3) -> f64 {
    cad_geom::det::sqrt(len2(a))
}
fn normalized(a: P3) -> Option<P3> {
    let l = len(a);
    (l > 1e-12 && l.is_finite()).then(|| scale(a, 1.0 / l))
}

/// An orthonormal frame: the axis, the reference made perpendicular to it, and their cross.
fn frame(axis: [f32; 3], reference: [f32; 3]) -> Result<(P3, P3, P3)> {
    let a = normalized(d3(axis)).ok_or_else(|| MaterialError::Invalid("the projection axis has zero length".into()))?;
    let r0 = d3(reference);
    let r = normalized(sub(r0, scale(a, dot(r0, a))))
        .or_else(|| {
            // Reference along the axis: take whichever world axis is least parallel.
            let pick = if a[0].abs() < 0.9 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
            normalized(sub(pick, scale(a, dot(pick, a))))
        })
        .ok_or_else(|| MaterialError::Invalid("no reference direction perpendicular to the axis".into()))?;
    Ok((a, r, cross(a, r)))
}

fn tri_positions(mesh: &BakedMesh, t: usize) -> [P3; 3] {
    let mut p = [[0.0; 3]; 3];
    for (k, slot) in p.iter_mut().enumerate() {
        let v = mesh.indices.get(t * 3 + k).copied().unwrap_or(0) as usize;
        *slot = d3(mesh.positions.get(v).copied().unwrap_or([0.0; 3]));
    }
    p
}

/// The triangle's geometric normal, or its vertex normals' mean when it has no area.
fn tri_normal(mesh: &BakedMesh, t: usize, p: [P3; 3]) -> P3 {
    if let Some(n) = normalized(cross(sub(p[1], p[0]), sub(p[2], p[0]))) {
        return n;
    }
    let mut s = [0.0; 3];
    for k in 0..3 {
        let v = mesh.indices.get(t * 3 + k).copied().unwrap_or(0) as usize;
        let n = d3(mesh.normals.get(v).copied().unwrap_or([0.0; 3]));
        s = [s[0] + n[0], s[1] + n[1], s[2] + n[2]];
    }
    normalized(s).unwrap_or([0.0, 0.0, 1.0])
}

const TAU: f64 = std::f64::consts::TAU;

/// U of a point around a frame, 0..1, or `None` on the axis.
fn angle_u(d: P3, r: P3, b: P3, radius_floor: f64) -> Option<f64> {
    let (x, y) = (dot(d, r), dot(d, b));
    if x * x + y * y <= radius_floor * radius_floor {
        return None;
    }
    let u = cad_geom::det::atan2(y, x) / TAU;
    Some(if u < 0.0 { u + 1.0 } else { u })
}

/// Corner U values that wrap: shift the low side up by one so no triangle spans the texture
/// backwards, then give undefined corners (on the axis, at a pole) the mean of the others.
fn unwrap_seam(us: [Option<f64>; 3]) -> [f64; 3] {
    let known: Vec<f64> = us.iter().flatten().copied().collect();
    let (lo, hi) = known.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), u| (lo.min(*u), hi.max(*u)));
    let wraps = hi - lo > 0.5;
    let fixed: [Option<f64>; 3] = us.map(|u| u.map(|u| if wraps && u < 0.5 { u + 1.0 } else { u }));
    let defined: Vec<f64> = fixed.iter().flatten().copied().collect();
    let mean = if defined.is_empty() { 0.0 } else { defined.iter().sum::<f64>() / defined.len() as f64 };
    fixed.map(|u| u.unwrap_or(mean))
}

fn project_triangle(projection: &UvProjection, p: [P3; 3], n: P3) -> Result<[[f32; 2]; 3]> {
    let out = |uv: [[f64; 2]; 3]| uv.map(|[u, v]| [u as f32, v as f32]);
    match projection {
        UvProjection::Planar { origin, u_axis, v_axis } => {
            let (o, ua, va) = (d3(*origin), d3(*u_axis), d3(*v_axis));
            let (lu, lv) = (len2(ua), len2(va));
            Ok(out(p.map(|q| {
                let d = sub(q, o);
                [dot(d, ua) / lu, dot(d, va) / lv]
            })))
        }
        UvProjection::Box { origin, size } => {
            let (o, s) = (d3(*origin), f64::from(*size));
            let (ax, ay, az) = (n[0].abs(), n[1].abs(), n[2].abs());
            // Each side seen from outside, +Y up (Z up for the top and bottom), so text reads
            // the right way round on every side.
            Ok(out(p.map(|q| {
                let d = scale(sub(q, o), 1.0 / s);
                if ax >= ay && ax >= az {
                    if n[0] >= 0.0 { [-d[2], d[1]] } else { [d[2], d[1]] }
                } else if ay >= az {
                    if n[1] >= 0.0 { [d[0], -d[2]] } else { [d[0], d[2]] }
                } else if n[2] >= 0.0 {
                    [d[0], d[1]]
                } else {
                    [-d[0], d[1]]
                }
            })))
        }
        UvProjection::Cylindrical { origin, axis, reference, height } => {
            let (a, r, b) = frame(*axis, *reference)?;
            let o = d3(*origin);
            let size = p.iter().map(|q| len(sub(*q, o))).fold(0.0, f64::max);
            let us = unwrap_seam(p.map(|q| angle_u(sub(q, o), r, b, size * 1e-9)));
            let h = f64::from(*height);
            let mut uv = [[0.0; 2]; 3];
            for k in 0..3 {
                uv[k] = [us[k], dot(sub(p[k], o), a) / h];
            }
            Ok(out(uv))
        }
        UvProjection::Spherical { center, axis, reference } => {
            let (a, r, b) = frame(*axis, *reference)?;
            let c = d3(*center);
            let us = unwrap_seam(p.map(|q| {
                let d = sub(q, c);
                angle_u(d, r, b, len(d) * 1e-7)
            }));
            let mut uv = [[0.0; 2]; 3];
            for k in 0..3 {
                let d = sub(p[k], c);
                let l = len(d);
                let cos = if l > 0.0 { (dot(d, a) / l).clamp(-1.0, 1.0) } else { 0.0 };
                uv[k] = [us[k], 1.0 - cad_geom::det::acos(cos) / std::f64::consts::PI];
            }
            Ok(out(uv))
        }
        UvProjection::FaceParameters { .. } => Err(MaterialError::Invalid("face parameters are not a per-triangle projection".into())),
    }
}

/// Normalises baked face parameters face by face (in `corners`, the per-corner UVs).
fn face_parameters(mesh: &BakedMesh, selected: &[bool], normalize: FaceUvNormalize, corners: &mut [[f32; 2]]) {
    if normalize == FaceUvNormalize::Keep {
        return;
    }
    let tri_count = mesh.indices.len() / 3;
    let mut groups: HashMap<u32, Vec<usize>> = HashMap::new();
    for t in (0..tri_count).filter(|t| selected.get(*t).copied().unwrap_or(false)) {
        groups.entry(mesh.triangle_faces.get(t).copied().unwrap_or(0)).or_default().push(t);
    }
    let corner = |corners: &[[f32; 2]], i: usize| corners.get(i).map(|c| [f64::from(c[0]), f64::from(c[1])]).unwrap_or([0.0; 2]);
    for tris in groups.values() {
        let (su, sv, u0, v0) = match normalize {
            FaceUvNormalize::UnitSquare => {
                let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
                for &t in tris {
                    for k in 0..3 {
                        let c = corner(corners, t * 3 + k);
                        lo = [lo[0].min(c[0]), lo[1].min(c[1])];
                        hi = [hi[0].max(c[0]), hi[1].max(c[1])];
                    }
                }
                let inv = |d: f64| if d > 1e-12 { 1.0 / d } else { 0.0 };
                (inv(hi[0] - lo[0]), inv(hi[1] - lo[1]), lo[0], lo[1])
            }
            _ => {
                let (su, sv) = metric_scale(mesh, tris, corners);
                (su, sv, 0.0, 0.0)
            }
        };
        for &t in tris {
            for k in 0..3 {
                let c = corner(corners, t * 3 + k);
                if let Some(slot) = corners.get_mut(t * 3 + k) {
                    *slot = [((c[0] - u0) * su) as f32, ((c[1] - v0) * sv) as f32];
                }
            }
        }
    }
}

/// Per-axis scales that make UV distances metres on one face: least squares of
/// `su²·du² + sv²·dv² = L²` over the face's edges (exact for any affine parameterisation, such
/// as a cylinder's angle × length). Falls back to one scale when the axes are not separable.
fn metric_scale(mesh: &BakedMesh, tris: &[usize], corners: &[[f32; 2]]) -> (f64, f64) {
    let (mut a, mut b, mut c, mut r1, mut r2, mut qq, mut lq) = (0.0f64, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    for &t in tris {
        let p = tri_positions(mesh, t);
        for (i, j) in [(0, 1), (1, 2), (2, 0)] {
            let ci = corners.get(t * 3 + i).copied().unwrap_or([0.0; 2]);
            let cj = corners.get(t * 3 + j).copied().unwrap_or([0.0; 2]);
            let (du, dv) = (f64::from(cj[0] - ci[0]), f64::from(cj[1] - ci[1]));
            let (du2, dv2) = (du * du, dv * dv);
            let l2 = len2(sub(p[j], p[i]));
            a += du2 * du2;
            b += du2 * dv2;
            c += dv2 * dv2;
            r1 += l2 * du2;
            r2 += l2 * dv2;
            qq += (du2 + dv2) * (du2 + dv2);
            lq += l2 * (du2 + dv2);
        }
    }
    let det = a * c - b * b;
    if det > 1e-9 * a * c && det.is_finite() {
        let x = (r1 * c - b * r2) / det;
        let y = (a * r2 - b * r1) / det;
        if x > 0.0 && y > 0.0 {
            return (cad_geom::det::sqrt(x), cad_geom::det::sqrt(y));
        }
    }
    if qq > 0.0 {
        let s = cad_geom::det::sqrt((lq / qq).max(0.0));
        return (s, s);
    }
    (0.0, 0.0)
}

/// Sets `mesh.uvs` from per-corner UVs, splitting vertices whose corners disagree.
fn weld(mesh: &mut BakedMesh, corners: &[[f32; 2]]) -> Result<usize> {
    let n = mesh.positions.len();
    let canon = |c: [f32; 2]| [c[0] + 0.0, c[1] + 0.0];
    let mut uvs: Vec<[f32; 2]> = (0..n).map(|i| mesh.uvs.get(i).copied().unwrap_or([0.0, 0.0])).collect();
    let mut assigned = vec![false; n];
    let mut extra: HashMap<(u32, u32, u32), u32> = HashMap::new();
    let mut positions = mesh.positions.clone();
    let mut normals = mesh.normals.clone();
    let mut indices = mesh.indices.clone();
    for (slot, c) in indices.iter_mut().zip(corners) {
        let v = *slot as usize;
        let c = canon(*c);
        let Some(done) = assigned.get_mut(v) else { continue };
        if !*done {
            *done = true;
            if let Some(uv) = uvs.get_mut(v) {
                *uv = c;
            }
            continue;
        }
        if uvs.get(v).is_some_and(|uv| uv[0].to_bits() == c[0].to_bits() && uv[1].to_bits() == c[1].to_bits()) {
            continue;
        }
        let key = (*slot, c[0].to_bits(), c[1].to_bits());
        if let Some(&i) = extra.get(&key) {
            *slot = i;
            continue;
        }
        if positions.len() >= MAX_VERTICES {
            return Err(MaterialError::TooLarge { what: "mapped mesh vertices", size: positions.len() + 1, max: MAX_VERTICES });
        }
        let i = positions.len() as u32;
        positions.push(positions.get(v).copied().unwrap_or([0.0; 3]));
        normals.push(normals.get(v).copied().unwrap_or([0.0; 3]));
        uvs.push(c);
        extra.insert(key, i);
        *slot = i;
    }
    let added = positions.len() - n;
    mesh.positions = positions;
    mesh.normals = normals;
    mesh.indices = indices;
    mesh.uvs = uvs;
    Ok(added)
}

/// The mesh's axis-aligned bounds, `None` when it is empty.
pub fn bounds(mesh: &BakedMesh) -> Option<([f32; 3], [f32; 3])> {
    let mut it = mesh.positions.iter().filter(|p| p.iter().all(|v| v.is_finite()));
    let first = *it.next()?;
    Some(it.fold((first, first), |(lo, hi), p| {
        ([lo[0].min(p[0]), lo[1].min(p[1]), lo[2].min(p[2])], [hi[0].max(p[0]), hi[1].max(p[1]), hi[2].max(p[2])])
    }))
}

impl UvProjection {
    /// A box projection with one repeat across the mesh's largest side.
    pub fn box_fit(mesh: &BakedMesh) -> Option<UvProjection> {
        let (lo, hi) = bounds(mesh)?;
        let size = (0..3).map(|i| hi[i] - lo[i]).fold(0.0f32, f32::max);
        (size > 0.0).then_some(UvProjection::Box { origin: lo, size })
    }

    /// A cylindrical projection around the mesh's bounds along world axis `axis` (0 X, 1 Y,
    /// 2 Z), one repeat of V along its length.
    pub fn cylinder_fit(mesh: &BakedMesh, axis: usize) -> Option<UvProjection> {
        let (lo, hi) = bounds(mesh)?;
        let axis = axis.min(2);
        let mut origin = [(lo[0] + hi[0]) * 0.5, (lo[1] + hi[1]) * 0.5, (lo[2] + hi[2]) * 0.5];
        origin[axis] = lo[axis];
        let mut dir = [0.0; 3];
        dir[axis] = 1.0;
        let mut reference = [0.0; 3];
        reference[(axis + 1) % 3] = 1.0;
        let height = hi[axis] - lo[axis];
        (height > 0.0).then_some(UvProjection::Cylindrical { origin, axis: dir, reference, height })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quad() -> BakedMesh {
        BakedMesh {
            positions: vec![[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [2.0, 1.0, 0.0], [0.0, 1.0, 0.0]],
            normals: vec![[0.0, 0.0, 1.0]; 4],
            uvs: vec![],
            indices: vec![0, 1, 2, 0, 2, 3],
            triangle_faces: vec![0, 0],
            face_names: vec!["F1".into()],
        }
    }

    /// A unit cube with 8 shared vertices, 12 triangles, one face id per side.
    fn cube() -> BakedMesh {
        let positions: Vec<[f32; 3]> = (0..8).map(|i| [(i & 1) as f32, ((i >> 1) & 1) as f32, ((i >> 2) & 1) as f32]).collect();
        let quads = [[0, 4, 6, 2], [1, 3, 7, 5], [0, 1, 5, 4], [2, 6, 7, 3], [0, 2, 3, 1], [4, 5, 7, 6]];
        let mut indices = vec![];
        let mut triangle_faces = vec![];
        for (f, q) in quads.iter().enumerate() {
            indices.extend_from_slice(&[q[0], q[1], q[2], q[0], q[2], q[3]]);
            triangle_faces.extend_from_slice(&[f as u32, f as u32]);
        }
        let normals = positions.iter().map(|p| [p[0] - 0.5, p[1] - 0.5, p[2] - 0.5]).collect();
        BakedMesh { positions, normals, uvs: vec![], indices, triangle_faces, face_names: (0..6).map(|i| format!("S{i}")).collect() }
    }

    /// A tube of `n` segments around +Z, radius 1, length 2, vertices shared all round (no seam).
    fn tube(n: u32) -> BakedMesh {
        let mut positions = vec![];
        for ring in 0..2 {
            for i in 0..n {
                let a = f64::from(i) / f64::from(n) * TAU;
                let (s, c) = cad_geom::det::sin_cos(a);
                positions.push([c as f32, s as f32, ring as f32 * 2.0]);
            }
        }
        let normals = positions.iter().map(|p| [p[0], p[1], 0.0]).collect();
        let mut indices = vec![];
        for i in 0..n {
            let j = (i + 1) % n;
            indices.extend_from_slice(&[i, j, n + j, i, n + j, n + i]);
        }
        BakedMesh { positions, normals, uvs: vec![], indices, triangle_faces: vec![], face_names: vec![] }
    }

    /// A latitude-longitude sphere with one shared vertex at each pole.
    fn sphere(lat: u32, lon: u32) -> BakedMesh {
        let mut positions = vec![[0.0, 0.0, -1.0]];
        for i in 1..lat {
            let t = std::f64::consts::PI * f64::from(i) / f64::from(lat) - std::f64::consts::FRAC_PI_2;
            let (sz, cz) = cad_geom::det::sin_cos(t);
            for j in 0..lon {
                let (s, c) = cad_geom::det::sin_cos(TAU * f64::from(j) / f64::from(lon));
                positions.push([(c * cz) as f32, (s * cz) as f32, sz as f32]);
            }
        }
        positions.push([0.0, 0.0, 1.0]);
        let top = positions.len() as u32 - 1;
        let ring = |i: u32, j: u32| 1 + (i - 1) * lon + j % lon;
        let mut indices = vec![];
        for j in 0..lon {
            indices.extend_from_slice(&[0, ring(1, j + 1), ring(1, j)]);
            indices.extend_from_slice(&[top, ring(lat - 1, j), ring(lat - 1, j + 1)]);
        }
        for i in 1..lat - 1 {
            for j in 0..lon {
                indices.extend_from_slice(&[ring(i, j), ring(i, j + 1), ring(i + 1, j + 1), ring(i, j), ring(i + 1, j + 1), ring(i + 1, j)]);
            }
        }
        let normals = positions.clone();
        BakedMesh { positions, normals, uvs: vec![], indices, triangle_faces: vec![], face_names: vec![] }
    }

    fn corner_uvs(mesh: &BakedMesh, t: usize) -> [[f32; 2]; 3] {
        let mut out = [[0.0; 2]; 3];
        for (k, o) in out.iter_mut().enumerate() {
            *o = mesh.uvs[mesh.indices[t * 3 + k] as usize];
        }
        out
    }

    fn near(a: [f32; 2], b: [f32; 2]) -> bool {
        (a[0] - b[0]).abs() < 1e-5 && (a[1] - b[1]).abs() < 1e-5
    }

    #[test]
    fn planar_maps_positions_by_axis_length() {
        let mut m = quad();
        let map = UvMapping::new(UvProjection::Planar { origin: [0.0; 3], u_axis: [2.0, 0.0, 0.0], v_axis: [0.0, 1.0, 0.0] });
        let r = apply_uv_mapping(&mut m, &map).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(r, UvReport { triangles: 2, vertices_added: 0 });
        assert!(near(m.uvs[2], [1.0, 1.0]) && near(m.uvs[1], [1.0, 0.0]) && near(m.uvs[3], [0.0, 1.0]));
        assert!(m.validate().is_ok());
    }

    #[test]
    fn box_mapping_splits_the_cube_at_its_edges() {
        let mut m = cube();
        let r = apply_uv_mapping(&mut m, &UvMapping::new(UvProjection::Box { origin: [0.0; 3], size: 1.0 })).unwrap_or_else(|e| panic!("{e}"));
        assert!(m.validate().is_ok());
        assert!(r.vertices_added > 0 && m.positions.len() <= 24, "{r:?} {}", m.positions.len());
        // Each side is a full unit square, the right way round seen from outside.
        for t in 0..12 {
            let uv = corner_uvs(&m, t);
            for c in uv {
                assert!(c[0].abs() <= 1.0 + 1e-6 && c[1].abs() <= 1.0 + 1e-6);
            }
            let area = (uv[1][0] - uv[0][0]) * (uv[2][1] - uv[0][1]) - (uv[2][0] - uv[0][0]) * (uv[1][1] - uv[0][1]);
            // The cube's triangles are wound outward, so each keeps a counter-clockwise UV triangle.
            let p = tri_positions(&m, t);
            let n = tri_normal(&m, t, p);
            let outward = dot(n, sub(p[0], [0.5; 3])) > 0.0;
            // Twice the area: each triangle is half of a unit square.
            assert!((area.abs() - 1.0).abs() < 1e-5, "triangle {t} area {area}");
            assert_eq!(area > 0.0, outward, "triangle {t} is mirrored");
        }
        // +Z side: u = x, v = y.
        let top = (0..12).find(|&t| m.triangle_faces[t] == 5).unwrap_or(0);
        for k in 0..3 {
            let p = m.positions[m.indices[top * 3 + k] as usize];
            assert!(near(m.uvs[m.indices[top * 3 + k] as usize], [p[0], p[1]]));
        }
    }

    #[test]
    fn cylindrical_mapping_cuts_one_seam() {
        let n = 8;
        let mut m = tube(n);
        let map = UvMapping::new(UvProjection::Cylindrical { origin: [0.0; 3], axis: [0.0, 0.0, 1.0], reference: [1.0, 0.0, 0.0], height: 2.0 });
        let r = apply_uv_mapping(&mut m, &map).unwrap_or_else(|e| panic!("{e}"));
        // The two vertices on the seam (angle 0, bottom and top) gain a copy at U = 1.
        assert_eq!(r.vertices_added, 2);
        for t in 0..(n as usize * 2) {
            let uv = corner_uvs(&m, t);
            let (lo, hi) = uv.iter().fold((f32::MAX, f32::MIN), |(lo, hi), c| (lo.min(c[0]), hi.max(c[0])));
            assert!(hi - lo <= 1.0 / n as f32 + 1e-5, "triangle {t} spans {lo}..{hi}");
            for c in uv {
                assert!((0.0..=1.0 + 1e-6).contains(&c[0]) && (0.0..=1.0 + 1e-6).contains(&c[1]));
            }
        }
        // A quarter turn is U 0.25 whatever the ring.
        assert!(near(m.uvs[2], [0.25, 0.0]) && near(m.uvs[n as usize + 2], [0.25, 1.0]));
    }

    #[test]
    fn spherical_mapping_handles_seam_and_poles() {
        let mut m = sphere(6, 12);
        let map = UvMapping::new(UvProjection::Spherical { center: [0.0; 3], axis: [0.0, 0.0, 1.0], reference: [1.0, 0.0, 0.0] });
        let r = apply_uv_mapping(&mut m, &map).unwrap_or_else(|e| panic!("{e}"));
        assert!(m.validate().is_ok());
        assert!(r.vertices_added > 0);
        for t in 0..m.indices.len() / 3 {
            let uv = corner_uvs(&m, t);
            let (lo, hi) = uv.iter().fold((f32::MAX, f32::MIN), |(lo, hi), c| (lo.min(c[0]), hi.max(c[0])));
            assert!(hi - lo <= 1.0 / 12.0 + 1e-4, "triangle {t} spans {lo}..{hi}");
            for (k, c) in uv.iter().enumerate() {
                let z = m.positions[m.indices[t * 3 + k] as usize][2];
                assert!(
                    (c[1]
                        - (if z > 0.999 {
                            1.0
                        } else if z < -0.999 {
                            0.0
                        } else {
                            c[1]
                        }))
                    .abs()
                        < 1e-5
                );
            }
        }
        // A pole corner sits between its triangle's other two in U.
        let t = 0;
        let uv = corner_uvs(&m, t);
        assert!((uv[0][0] - (uv[1][0] + uv[2][0]) * 0.5).abs() < 1e-5);
    }

    #[test]
    fn face_parameters_become_metres() {
        // Parameters 0..1 across a 2 m × 1 m face: metric mapping makes them 0..2 × 0..1.
        let mut m = quad();
        m.uvs = vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        let map = UvMapping::new(UvProjection::FaceParameters { normalize: FaceUvNormalize::Metric });
        apply_uv_mapping(&mut m, &map).unwrap_or_else(|e| panic!("{e}"));
        assert!(near(m.uvs[2], [2.0, 1.0]), "{:?}", m.uvs);
        // Parameters in millimetres from 10 to 20: unit square maps them to 0..1.
        let mut m = quad();
        m.uvs = vec![[10.0, 10.0], [20.0, 10.0], [20.0, 20.0], [10.0, 20.0]];
        apply_uv_mapping(&mut m, &UvMapping::new(UvProjection::FaceParameters { normalize: FaceUvNormalize::UnitSquare }))
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(near(m.uvs[0], [0.0, 0.0]) && near(m.uvs[2], [1.0, 1.0]));
        // A mesh baked without parameters cannot keep them.
        let mut m = quad();
        assert!(apply_uv_mapping(&mut m, &map).is_err());
    }

    #[test]
    fn a_cylinder_face_in_radians_and_millimetres_becomes_metres() {
        // A B-rep cylinder face: u is the angle (radians), v the length in mm. Radius 0.5 m.
        let mut m = tube(16);
        for p in m.positions.iter_mut() {
            p[0] *= 0.5;
            p[1] *= 0.5;
        }
        let mut uvs = vec![];
        for ring in 0..2 {
            for i in 0..16 {
                uvs.push([i as f32 / 16.0 * std::f32::consts::TAU, ring as f32 * 2000.0]);
            }
        }
        m.uvs = uvs;
        // Drop the wrap-around strip, as a B-rep face ends at its seam.
        m.indices.truncate(15 * 6);
        let map = UvMapping::new(UvProjection::FaceParameters { normalize: FaceUvNormalize::Metric });
        apply_uv_mapping(&mut m, &map).unwrap_or_else(|e| panic!("{e}"));
        // Chords are a little shorter than arcs: U per radian ≈ radius 0.5, V per mm 0.001.
        let u1 = m.uvs[1][0];
        assert!((u1 / (std::f32::consts::TAU / 16.0) - 0.5).abs() < 0.01, "{u1}");
        assert!((m.uvs[16][1] - 2.0).abs() < 1e-3, "{}", m.uvs[16][1]);
    }

    #[test]
    fn only_named_faces_change_and_transforms_apply() {
        let mut m = cube();
        m.uvs = vec![[9.0, 9.0]; 8];
        let mut map = UvMapping::new(UvProjection::Box { origin: [0.0; 3], size: 1.0 });
        map.faces = vec!["S5".into()];
        map.transform = UvTransform { scale: [2.0, 2.0], offset: [0.5, 0.0], rotation: 0.0 };
        let r = apply_uv_mapping(&mut m, &map).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(r.triangles, 2);
        for t in 0..12 {
            let uv = corner_uvs(&m, t);
            if m.triangle_faces[t] == 5 {
                for k in 0..3 {
                    let p = m.positions[m.indices[t * 3 + k] as usize];
                    assert!(near(uv[k], [p[0] * 2.0 + 0.5, p[1] * 2.0]));
                }
            } else {
                assert!(uv.iter().all(|c| *c == [9.0, 9.0]));
            }
        }
        map.faces = vec!["nope".into()];
        assert!(apply_uv_mapping(&mut m, &map).is_err());
    }

    #[test]
    fn fits() {
        let m = cube();
        assert_eq!(UvProjection::box_fit(&m), Some(UvProjection::Box { origin: [0.0; 3], size: 1.0 }));
        let Some(UvProjection::Cylindrical { origin, height, .. }) = UvProjection::cylinder_fit(&tube(8), 2) else {
            panic!("no fit");
        };
        assert!(origin[2] == 0.0 && (height - 2.0).abs() < 1e-6 && origin[0].abs() < 1e-6);
        assert!(UvProjection::box_fit(&BakedMesh::default()).is_none());
    }

    #[test]
    fn hostile_mappings_never_panic() {
        let bad = [
            UvProjection::Planar { origin: [f32::NAN, 0.0, 0.0], u_axis: [1.0, 0.0, 0.0], v_axis: [0.0, 1.0, 0.0] },
            UvProjection::Planar { origin: [0.0; 3], u_axis: [0.0; 3], v_axis: [0.0, 1.0, 0.0] },
            UvProjection::Box { origin: [0.0; 3], size: 0.0 },
            UvProjection::Box { origin: [0.0; 3], size: f32::INFINITY },
            UvProjection::Cylindrical { origin: [0.0; 3], axis: [0.0; 3], reference: [1.0, 0.0, 0.0], height: 1.0 },
            UvProjection::Cylindrical { origin: [0.0; 3], axis: [0.0, 0.0, 1.0], reference: [1.0, 0.0, 0.0], height: -1.0 },
            UvProjection::Spherical { center: [0.0; 3], axis: [f32::INFINITY, 0.0, 0.0], reference: [1.0, 0.0, 0.0] },
        ];
        for p in bad {
            let mut m = cube();
            let before = m.clone();
            assert!(apply_uv_mapping(&mut m, &UvMapping::new(p.clone())).is_err(), "{p:?}");
            assert_eq!(m, before);
        }
        // A reference along the axis still gives a frame.
        let mut m = tube(8);
        let p = UvProjection::Cylindrical { origin: [0.0; 3], axis: [0.0, 0.0, 1.0], reference: [0.0, 0.0, 5.0], height: 1.0 };
        assert!(apply_uv_mapping(&mut m, &UvMapping::new(p)).is_ok());
        // Broken meshes are refused.
        let mut m = quad();
        m.indices.push(99);
        assert!(apply_uv_mapping(&mut m, &UvMapping::new(UvProjection::Box { origin: [0.0; 3], size: 1.0 })).is_err());
        // Degenerate triangles and points on the axis get finite coordinates.
        let mut m = BakedMesh { positions: vec![[0.0; 3]; 3], normals: vec![[0.0; 3]; 3], indices: vec![0, 1, 2], ..BakedMesh::default() };
        for p in [
            UvProjection::Box { origin: [0.0; 3], size: 1.0 },
            UvProjection::Cylindrical { origin: [0.0; 3], axis: [0.0, 0.0, 1.0], reference: [1.0, 0.0, 0.0], height: 1.0 },
            UvProjection::Spherical { center: [0.0; 3], axis: [0.0, 0.0, 1.0], reference: [1.0, 0.0, 0.0] },
        ] {
            assert!(apply_uv_mapping(&mut m, &UvMapping::new(p)).is_ok());
            assert!(m.uvs.iter().flatten().all(|v| v.is_finite()));
        }
    }
}
