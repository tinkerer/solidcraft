//! Collision shapes from game components and baked CAD: primitives, convex hulls for moving parts,
//! the triangles themselves for the ground.
use rapier3d::prelude::{Pose, SharedShape, Vector};
use solidcraft_game_core::{BakedModel, BakedPart, CadModel, ColliderShape, Transform, Vec3};

use crate::convert::{max_scale, vector};

/// The most points one convex hull is built from (more are thinned evenly).
pub const MAX_HULL_POINTS: usize = 2048;
/// The most triangles one static mesh collider keeps (a finer mesh falls back to hulls).
pub const MAX_TRIMESH_TRIANGLES: usize = 1_000_000;
/// The most convex pieces one part brings.
pub const MAX_HULLS_PER_PART: usize = 256;
/// The smallest half size a shape may have (m); thinner ones are thickened to this.
pub const MIN_HALF_SIZE: f64 = 1.0e-4;
/// The largest half size a shape may have (m).
pub const MAX_HALF_SIZE: f64 = 1.0e5;

/// A shape placed in its object's frame, with its volume for sharing out a mass.
pub(crate) struct Piece {
    pub shape: SharedShape,
    pub at: Pose,
    /// The baked part it came from, if any (its `mass` is shared over the part's pieces).
    pub part: Option<usize>,
}

fn half(v: f64) -> Option<f32> {
    let v = v.abs();
    v.is_finite().then(|| v.clamp(MIN_HALF_SIZE, MAX_HALF_SIZE) as f32)
}

/// A primitive collider, scaled by its object's world scale.
pub(crate) fn primitive(shape: &ColliderShape, scale: Vec3) -> Result<Option<Piece>, String> {
    let s = max_scale(scale);
    let shape = match shape {
        ColliderShape::FromCad => return Ok(None),
        ColliderShape::Box { half_extents } => {
            let h = |i: usize| half(half_extents[i] * scale[i]);
            match (h(0), h(1), h(2)) {
                (Some(x), Some(y), Some(z)) => SharedShape::cuboid(x, y, z),
                _ => return Err("a box collider's half extents are not finite".into()),
            }
        }
        ColliderShape::Sphere { radius } => SharedShape::ball(half(radius * s).ok_or("a sphere collider's radius is not finite")?),
        ColliderShape::Capsule { half_height, radius } => {
            let hh = (half_height * s).abs();
            if !hh.is_finite() {
                return Err("a capsule collider's half height is not finite".into());
            }
            SharedShape::capsule_z(hh.min(MAX_HALF_SIZE) as f32, half(radius * s).ok_or("a capsule collider's radius is not finite")?)
        }
    };
    Ok(Some(Piece { shape, at: Pose::IDENTITY, part: None }))
}

/// The parts of a baked model that a `CadModel` names: all of them, or those under its `part`.
pub(crate) fn chosen_parts<'m>(model: &'m BakedModel, cad: &CadModel) -> Vec<(usize, &'m BakedPart)> {
    let want = cad.part.trim_matches('/');
    model
        .parts
        .iter()
        .enumerate()
        .filter(|(_, p)| want.is_empty() || p.path == want || p.path.strip_prefix(want).is_some_and(|rest| rest.starts_with('/')))
        .collect()
}

/// Points thinned to at most [`MAX_HULL_POINTS`], each through `place`.
fn thinned(points: &[[f32; 3]], place: &dyn Fn(Vec3) -> Vec3) -> Vec<Vector> {
    let stride = points.len().div_ceil(MAX_HULL_POINTS).max(1);
    points
        .iter()
        .step_by(stride)
        .map(|p| place([f64::from(p[0]), f64::from(p[1]), f64::from(p[2])]))
        .filter(|p| crate::convert::finite(*p))
        .map(vector)
        .collect()
}

/// A convex hull of points, or (for a flat or tiny set) the box around them.
fn hull(points: &[Vector]) -> Option<SharedShape> {
    if points.is_empty() {
        return None;
    }
    if points.len() >= 4
        && let Some(h) = SharedShape::convex_hull(points)
    {
        return Some(h);
    }
    let (mut lo, mut hi) = (points.first().copied()?, points.first().copied()?);
    for p in points {
        lo = lo.min(*p);
        hi = hi.max(*p);
    }
    let c = (lo + hi) * 0.5;
    let h = (hi - lo) * 0.5;
    let m = MIN_HALF_SIZE as f32;
    let cuboid = SharedShape::cuboid(h.x.max(m), h.y.max(m), h.z.max(m));
    Some(SharedShape::compound(vec![(Pose::from_translation(c), cuboid)]))
}

/// The moving pieces of a part: its baked convex pieces, or the hull of its mesh; `place` takes a
/// point in the part's frame to the frame the pieces are wanted in.
pub(crate) fn part_hulls(part: &BakedPart, place: &dyn Fn(Vec3) -> Vec3) -> Vec<SharedShape> {
    let mut out: Vec<SharedShape> = part.convex_hulls.iter().take(MAX_HULLS_PER_PART).filter_map(|points| hull(&thinned(points, place))).collect();
    if out.is_empty()
        && let Some(h) = hull(&thinned(&part.mesh.positions, place))
    {
        out.push(h);
    }
    out
}

/// A part's own triangles (for ground that does not move), or `None` if it has none or too many.
pub(crate) fn part_trimesh(part: &BakedPart, place: &dyn Fn(Vec3) -> Vec3) -> Option<SharedShape> {
    let triangles = part.mesh.indices.len() / 3;
    if triangles == 0 || triangles > MAX_TRIMESH_TRIANGLES {
        return None;
    }
    let mut points = Vec::with_capacity(part.mesh.positions.len());
    for p in &part.mesh.positions {
        let q = place([f64::from(p[0]), f64::from(p[1]), f64::from(p[2])]);
        if !crate::convert::finite(q) {
            return None;
        }
        points.push(vector(q));
    }
    let n = points.len();
    let indices: Vec<[u32; 3]> = part.mesh.indices.as_chunks::<3>().0.to_vec();
    if indices.iter().flatten().any(|i| *i as usize >= n) {
        return None;
    }
    SharedShape::trimesh(points, indices).ok()
}

/// A point in a part's frame, in its object's frame, scaled by the object's world scale.
pub(crate) fn part_to_object(part: &Transform, scale: Vec3) -> impl Fn(Vec3) -> Vec3 + '_ {
    move |p| {
        let q = part.apply(p);
        [q[0] * scale[0], q[1] * scale[1], q[2] * scale[2]]
    }
}

/// The shapes a `FromCad` collider gets from its object's baked model: hulls for a body that moves,
/// triangles for one that does not (hulls where a part has no usable triangles).
pub(crate) fn from_cad(model: &BakedModel, cad: &CadModel, scale: Vec3, moving: bool, only: Option<&[usize]>) -> Vec<Piece> {
    let mut out = Vec::new();
    for (i, part) in chosen_parts(model, cad) {
        if only.is_some_and(|keep| !keep.contains(&i)) {
            continue;
        }
        let place = part_to_object(&part.transform, scale);
        let exact = if moving { None } else { part_trimesh(part, &place) };
        match exact {
            Some(shape) => out.push(Piece { shape, at: Pose::IDENTITY, part: Some(i) }),
            None => out.extend(part_hulls(part, &place).into_iter().map(|shape| Piece { shape, at: Pose::IDENTITY, part: Some(i) })),
        }
    }
    out
}

/// The volume of a shape (m³), for sharing out a mass; 0 for a shape with none (a triangle mesh).
pub(crate) fn volume(shape: &SharedShape) -> f64 {
    let v = f64::from(shape.mass_properties(1.0).mass());
    if v.is_finite() && v > 0.0 { v } else { 0.0 }
}
