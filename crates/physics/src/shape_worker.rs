//! Browser worker protocol for moving colliders. The worker computes the expensive convex hull
//! or decomposition. The page receives indexed convex faces, ready for insertion into Rapier.
use rapier3d::prelude::SharedShape;
#[cfg(any(target_arch = "wasm32", test))]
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
    let mut parts = Vec::<Faces>::new();
    let mut append = |s: &SharedShape| -> Result<(), String> {
        let (vertices, indices) = s.as_convex_polyhedron().ok_or("expected convex collider")?.to_trimesh();
        parts.push((vertices.into_iter().map(|v| v.to_array()).collect(), indices));
        Ok(())
    };
    if let Some(shape) = shape {
        if let Some(c) = shape.as_compound() {
            for (_, part) in c.shapes() {
                append(part)?;
            }
        } else {
            append(&shape)?;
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

#[cfg(any(target_arch = "wasm32", test))]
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

#[cfg(target_arch = "wasm32")]
pub mod browser {
    use std::{cell::RefCell, rc::Rc, sync::mpsc::Sender};
    pub type Submit = dyn Fn(Vec<u8>, std::sync::Weak<()>, Sender<Result<Vec<u8>, String>>) -> Result<(), String>;
    thread_local! {pub(crate) static HOST: RefCell<Option<Rc<Submit>>> = RefCell::new(None);}
    pub fn install(host: Rc<Submit>) {
        HOST.with(|slot| *slot.borrow_mut() = Some(host));
    }
}
