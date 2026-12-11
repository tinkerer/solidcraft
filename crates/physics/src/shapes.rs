//! Collision shapes from meshes: a hull, convex pieces, or the triangles themselves. Placements
//! of one mesh with one fit share their shape.

use std::collections::BTreeMap;

use rapier3d::parry::bounding_volume::Aabb;
use rapier3d::parry::mass_properties::MassProperties;
use rapier3d::parry::transformation::vhacd::{VHACD, VHACDParameters};
use rapier3d::prelude::{Pose, SharedShape, TriMeshFlags, Vector};
use solidcraft_math::Vec3;

use crate::{Fit, Mesh, Options};

/// A mesh whose hull holds no more than this many times its own volume keeps the hull.
const NEARLY_CONVEX: f32 = 1.1;
/// Most triangles a mesh is cut into convex pieces from; a finer one keeps its hull.
const MAX_FACES_TO_CUT: usize = 400_000;

/// A point (mm) in the world's units.
pub(crate) fn point(p: Vec3, unit: f64) -> Vector {
    Vector::new((p.x / unit) as f32, (p.y / unit) as f32, (p.z / unit) as f32)
}

/// The size of a mesh (mm): the diagonal of its box. `None` for an empty mesh.
pub(crate) fn size(mesh: &Mesh) -> Option<f64> {
    if mesh.points.is_empty() {
        return None;
    }
    let extent = Aabb::from_points(mesh.points.iter().map(|p| point(*p, 1.0))).extents().length();
    extent.is_finite().then_some(f64::from(extent))
}

/// A small mesh whose fit takes no decomposition. The enclosing box bounds the
/// convex hull's volume, so this stronger version of the check in `pieces` can
/// certify a cheap fit before paying for a worker round trip.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn quick_fit(mesh: &Mesh, fit: Fit, unit: f64) -> bool {
    if fit == Fit::Exact {
        return true;
    }
    if mesh.faces.len() > 64 || mesh.points.len() > 192 {
        return false;
    }
    if fit == Fit::Hull || mesh.points.len() < 4 {
        return true;
    }
    // A worker also validates its input. Leave invalid indices to that check.
    if mesh.faces.iter().flatten().any(|&i| i as usize >= mesh.points.len()) {
        return false;
    }
    let points: Vec<_> = mesh.points.iter().map(|p| point(*p, unit)).collect();
    let volume = MassProperties::from_trimesh(1.0, &points, &mesh.faces).mass();
    let bound = Aabb::from_points(points).volume();
    volume > 0.0 && bound.is_finite() && bound <= volume * 1.05
}

/// The shapes made so far, by mesh and fit.
#[derive(Default)]
pub(crate) struct Shapes {
    pub(crate) made: BTreeMap<(usize, Fit), Option<SharedShape>>,
    /// What could not be made as asked, for the caller's notes.
    pub notes: Vec<String>,
}

impl Shapes {
    /// The shape of `mesh` (index `index`), scaled to the world's units. `None` when the mesh has
    /// no volume to collide with (empty, or all its points in one plane).
    pub fn of(&mut self, index: usize, mesh: &Mesh, fit: Fit, unit: f64, options: &Options) -> Option<SharedShape> {
        if let Some(known) = self.made.get(&(index, fit)) {
            return known.clone();
        }
        let points: Vec<Vector> = mesh.points.iter().map(|p| point(*p, unit)).collect();
        let shape = match fit {
            Fit::Hull => hull(&points),
            Fit::Pieces => pieces(&points, &mesh.faces, options),
            Fit::Exact => {
                SharedShape::trimesh_with_flags(points.clone(), mesh.faces.clone(), TriMeshFlags::FIX_INTERNAL_EDGES).ok().or_else(|| hull(&points))
            }
        };
        if shape.is_none() {
            self.notes.push(format!("mesh {index} has no volume to collide with and is left out"));
        }
        self.made.insert((index, fit), shape.clone());
        shape
    }
}

fn hull(points: &[Vector]) -> Option<SharedShape> {
    if points.len() < 4 {
        return None;
    }
    SharedShape::convex_hull(points)
}

/// Convex pieces that follow the mesh's hollows, or `None` to keep the hull: the mesh is nearly
/// convex, too fine to cut, or cutting it gave nothing.
fn pieces(points: &[Vector], faces: &[[u32; 3]], options: &Options) -> Option<SharedShape> {
    let whole = hull(points)?;
    if faces.is_empty() || faces.len() > MAX_FACES_TO_CUT || options.pieces < 2 {
        return Some(whole);
    }
    let filled = whole.mass_properties(1.0).mass();
    let solid = MassProperties::from_trimesh(1.0, points, faces).mass();
    if !(solid > 0.0 && filled.is_finite() && filled > solid * NEARLY_CONVEX) {
        return Some(whole);
    }
    let params = VHACDParameters { resolution: 48, max_convex_hulls: options.pieces, ..VHACDParameters::default() };
    let parts: Vec<(Pose, SharedShape)> = VHACD::decompose(&params, points, faces, true)
        .compute_exact_convex_hulls(points, faces)
        .into_iter()
        .filter_map(|(corners, _)| hull(&corners))
        .map(|part| (Pose::IDENTITY, part))
        .collect();
    Some(if parts.is_empty() { whole } else { SharedShape::compound(parts) })
}
