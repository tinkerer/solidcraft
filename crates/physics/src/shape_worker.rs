//! Browser worker protocol for moving colliders. The worker computes the expensive convex hull
//! or decomposition. The page receives indexed convex faces, ready for insertion into Rapier.
use rapier3d::prelude::SharedShape;
use rapier3d::prelude::{Pose, Vector};
use serde::{Deserialize, Serialize};

use crate::{Fit, MAX_PIECES, Mesh, Options, shapes::Shapes};

pub const MAX_BYTES: usize = 96 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
struct Input<M> {
    mesh: M,
    unit: f64,
    pieces: u32,
    decompose: bool,
}

type Faces = (Vec<[f32; 3]>, Vec<[u32; 3]>);

fn fail(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// Runs in the worker's own wasm instance.
pub fn run(input: &[u8]) -> Result<Vec<u8>, String> {
    if input.len() > MAX_BYTES {
        return Err("collision mesh exceeds worker transfer limit".into());
    }
    let Input { mesh, unit, pieces, decompose } = postcard::from_bytes::<Input<Mesh>>(input).map_err(fail)?;
    if !(1.0..=1000.0).contains(&unit)
        || !(1..=MAX_PIECES).contains(&pieces)
        || mesh.faces.iter().flatten().any(|&i| i as usize >= mesh.points.len())
        || mesh.points.iter().any(|p| !p.x.is_finite() || !p.y.is_finite() || !p.z.is_finite())
    {
        return Err("invalid collider worker input".into());
    }
    let mut shapes = Shapes::default();
    let shape = shapes.of(0, &mesh, if decompose { Fit::Pieces } else { Fit::Hull }, unit, &Options { pieces, ..Options::default() });
    let bytes = encode_convex(shape.as_ref())?;
    if bytes.len() > MAX_BYTES {
        return Err("collider result exceeds worker transfer limit".into());
    }
    Ok(bytes)
}

pub(crate) fn encode_convex(shape: Option<&SharedShape>) -> Result<Vec<u8>, String> {
    let mut parts = Vec::<Faces>::new();
    let mut append = |s: &SharedShape| -> Result<(), String> {
        let (vertices, indices) = s.as_convex_polyhedron().ok_or("expected convex collider")?.to_trimesh();
        parts.push((vertices.into_iter().map(|v| v.to_array()).collect(), indices));
        Ok(())
    };
    if let Some(shape) = shape {
        if let Some(c) = shape.as_compound() {
            for (pose, part) in c.shapes() {
                if *pose != Pose::IDENTITY {
                    return Err("unexpected convex piece transform".into());
                }
                append(part)?;
            }
        } else {
            append(shape)?;
        }
    }
    let bytes = postcard::to_allocvec(&parts).map_err(fail)?;
    if bytes.len() > MAX_BYTES {
        return Err("collider result exceeds worker transfer limit".into());
    }
    Ok(bytes)
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn encode(mesh: &Mesh, unit: f64, pieces: u32, fit: Fit) -> Result<Vec<u8>, String> {
    if mesh.points.len().saturating_mul(24).saturating_add(mesh.faces.len().saturating_mul(15)) > MAX_BYTES {
        return Err("collision mesh exceeds worker transfer limit".into());
    }
    postcard::to_allocvec(&Input { mesh, unit, pieces, decompose: fit == Fit::Pieces }).map_err(fail)
}

pub(crate) fn decode(bytes: &[u8]) -> Result<Option<SharedShape>, String> {
    if bytes.len() > MAX_BYTES {
        return Err("oversized collider result".into());
    }
    let faces: Vec<Faces> = postcard::from_bytes(bytes).map_err(fail)?;
    if faces.len() > MAX_PIECES as usize {
        return Err("too many convex pieces".into());
    }
    let mut parts = Vec::with_capacity(faces.len());
    for (vertices, indices) in faces {
        if indices.iter().flatten().any(|&i| i as usize >= vertices.len()) || vertices.iter().flatten().any(|v| !v.is_finite()) {
            return Err("invalid convex collider".into());
        }
        let points: Vec<_> = vertices.into_iter().map(Vector::from_array).collect();
        // Triangulating a convex piece can leave coplanar edges that the convex-mesh
        // constructor rejects. Its extreme points still describe precisely that same piece.
        let shape = SharedShape::convex_mesh(points.clone(), &indices)
            .or_else(|| SharedShape::convex_hull(&points))
            .ok_or("worker returned a degenerate convex piece")?;
        parts.push((Pose::IDENTITY, shape));
    }
    Ok(match parts.len() {
        0 => None,
        1 => parts.pop().map(|(_, s)| s),
        _ => Some(SharedShape::compound(parts)),
    })
}

pub(crate) mod cooked {
    use super::{Faces, decode};
    pub type Cooked = rapier3d::prelude::SharedShape;
    /// Small, portable cooked triangle meshes store welded vertices and final face indices.
    /// Rapier constructs its private acceleration structures from checked arrays.
    pub const GROUND_TAG: &[u8] = b"SCG1";
    #[cfg(any(target_arch = "wasm32", test))]
    pub fn encode_ground(shape: &Cooked) -> Option<Vec<u8>> {
        encode_ground_limited(shape, 1024 * 1024)
    }
    pub(crate) fn encode_ground_limited(shape: &Cooked, limit: usize) -> Option<Vec<u8>> {
        let mesh = shape.as_trimesh()?;
        if mesh.vertices().len().saturating_mul(12) + mesh.indices().len().saturating_mul(15) > limit {
            return None;
        }
        let vertices: Vec<_> = mesh.vertices().iter().map(|p| p.to_array()).collect();
        let mut bytes = GROUND_TAG.to_vec();
        bytes.extend(postcard::to_allocvec(&(vertices, mesh.indices())).ok()?);
        Some(bytes)
    }
    #[cfg(any(target_arch = "wasm32", test))]
    pub fn restore_shape(bytes: &[u8]) -> Option<Cooked> {
        restore_shape_limited(bytes, 1024 * 1024)
    }
    pub(crate) fn restore_shape_limited(bytes: &[u8], limit: usize) -> Option<Cooked> {
        if bytes.len() > limit {
            return None;
        }
        if let Some(bytes) = bytes.strip_prefix(GROUND_TAG) {
            let (vertices, indices): Faces = postcard::from_bytes(bytes).ok()?;
            if vertices.is_empty()
                || indices.is_empty()
                || !vertices.iter().flatten().all(|v| v.is_finite())
                || indices.iter().flatten().any(|&i| i as usize >= vertices.len())
            {
                return None;
            }
            let points = vertices.into_iter().map(rapier3d::prelude::Vector::from_array).collect();
            return Cooked::trimesh_with_flags(points, indices, rapier3d::prelude::TriMeshFlags::FIX_INTERNAL_EDGES).ok();
        }
        decode(bytes).ok().flatten()
    }
}

#[cfg(target_arch = "wasm32")]
pub mod browser {
    pub use super::cooked::{Cooked, GROUND_TAG, encode_ground, restore_shape};
    use std::{cell::RefCell, rc::Rc, sync::mpsc::Sender};
    pub type ShapeRead = dyn Fn(u8, &[u8]) -> Option<Cooked>;
    pub type ShapeWrite = dyn Fn(&[u8], &Cooked);
    pub type FitIndexWrite = dyn Fn(&[u8], &[u8]);
    type ShapeCache = (Rc<ShapeRead>, Rc<ShapeWrite>, Rc<FitIndexWrite>);
    thread_local! {static SHAPES:RefCell<Option<ShapeCache>>=const {RefCell::new(None)};}
    pub fn install_shapes(read: Rc<ShapeRead>, write: Rc<ShapeWrite>, index: Rc<FitIndexWrite>) {
        SHAPES.with_borrow_mut(|s| *s = Some((read, write, index)))
    }
    pub(crate) fn cooked(kind: u8, input: &[u8]) -> Option<Cooked> {
        SHAPES.with_borrow(|s| (s.as_ref()?.0)(kind, input))
    }
    pub(crate) fn save_ground(input: &[u8], shape: &Cooked) {
        SHAPES.with_borrow(|s| {
            if let Some((_, write, _)) = s {
                write(input, shape)
            }
        })
    }
    pub(crate) fn index_fit(recipe: &[u8], input: &[u8]) {
        SHAPES.with_borrow(|s| {
            if let Some((_, _, index)) = s {
                index(recipe, input)
            }
        });
    }
    pub type Pairs = Vec<(Option<usize>, Option<usize>)>;
    pub type ContactRead = dyn Fn(&[u8; 32]) -> Option<Pairs>;
    pub type ContactWrite = dyn Fn(&[u8; 32], &[(Option<usize>, Option<usize>)]);
    thread_local! {
        static CONTACTS: RefCell<Option<(Rc<ContactRead>,Rc<ContactWrite>)>> = const { RefCell::new(None) };
    }
    pub fn install_contacts(read: Rc<ContactRead>, write: Rc<ContactWrite>) {
        CONTACTS.with_borrow_mut(|c| *c = Some((read, write)));
    }
    pub fn initial_contacts(key: &[u8; 32]) -> Option<Pairs> {
        CONTACTS.with_borrow(|c| (c.as_ref()?.0)(key))
    }
    pub fn remember_contacts(key: &[u8; 32], pairs: &[(Option<usize>, Option<usize>)]) {
        CONTACTS.with_borrow(|c| {
            if let Some((_, write)) = c {
                write(key, pairs)
            }
        });
    }
    pub type Submit = dyn Fn(Vec<u8>, std::sync::Weak<()>, Sender<Result<Vec<u8>, String>>) -> Result<(), String>;
    thread_local! {pub(crate) static HOST: RefCell<Option<Rc<Submit>>> = RefCell::new(None);}
    pub fn install(host: Rc<Submit>) {
        HOST.with(|slot| *slot.borrow_mut() = Some(host));
    }
}
