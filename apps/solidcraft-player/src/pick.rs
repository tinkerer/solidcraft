//! Picking: which object is under a point of the view. A ray from the camera through the point
//! is tested against the baked meshes of everything drawn (a bounding box first, then each
//! triangle), exactly, in each part's own frame.
use std::collections::HashMap;

use cad_geom::det;
use game_core::{ObjectId, Projection, Scene, Transform, Usable, Vec3};

use crate::bundle::Bundle;
use crate::frame::{Draw, FrameCamera};

/// A ray in the scene: `dir` has unit length.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ray {
    pub origin: Vec3,
    pub dir: Vec3,
}

/// What a ray hit first.
#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    /// The object whose mesh was hit.
    pub object: ObjectId,
    pub model: String,
    pub part: usize,
    /// Metres from the ray's origin.
    pub distance: f64,
    pub point: Vec3,
}

fn rotate(q: [f64; 4], v: Vec3) -> Vec3 {
    Transform { translation: [0.0; 3], rotation: q, scale: [1.0; 3] }.apply(v)
}

fn norm(v: Vec3) -> Option<Vec3> {
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    (n.is_finite() && n > 1e-12).then(|| [v[0] / n, v[1] / n, v[2] / n])
}

/// The ray through `point` of the view (0..1 from the top left) for a view `aspect` wide per
/// unit of height. `None` for a camera or point that is not finite.
pub fn ray_from_camera(cam: &FrameCamera, aspect: f64, point: [f64; 2]) -> Option<Ray> {
    if !(point[0].is_finite() && point[1].is_finite() && aspect.is_finite() && aspect > 1e-6) {
        return None;
    }
    let x = point[0] * 2.0 - 1.0;
    let y = 1.0 - point[1] * 2.0;
    let q = cam.transform.rotation;
    let eye = cam.transform.translation;
    match cam.projection {
        Projection::Perspective { fov_y } => {
            let fov = if fov_y.is_finite() && fov_y > 1e-3 && fov_y < 3.1 { fov_y } else { 1.0 };
            let h = det::tan(fov / 2.0);
            let dir = norm(rotate(q, [x * h * aspect, y * h, -1.0]))?;
            Some(Ray { origin: eye, dir })
        }
        Projection::Orthographic { half_height } => {
            let h = if half_height.is_finite() && half_height > 1e-6 { half_height } else { 1.0 };
            let off = rotate(q, [x * h * aspect, y * h, 0.0]);
            let dir = norm(rotate(q, [0.0, 0.0, -1.0]))?;
            Some(Ray { origin: [eye[0] + off[0], eye[1] + off[1], eye[2] + off[2]], dir })
        }
    }
}

/// Where a point of the scene lands in the view (0..1 from the top left), or `None` behind the
/// camera.
pub fn project(cam: &FrameCamera, aspect: f64, p: Vec3) -> Option<[f64; 2]> {
    let q = cam.transform.rotation;
    let conj = [-q[0], -q[1], -q[2], q[3]];
    let e = cam.transform.translation;
    let v = rotate(conj, [p[0] - e[0], p[1] - e[1], p[2] - e[2]]);
    let aspect = if aspect.is_finite() && aspect > 1e-6 { aspect } else { 1.0 };
    let (x, y) = match cam.projection {
        Projection::Perspective { fov_y } => {
            if v[2] > -1e-6 {
                return None;
            }
            let h = det::tan(fov_y.clamp(1e-3, 3.1) / 2.0);
            (v[0] / (-v[2] * h * aspect), v[1] / (-v[2] * h))
        }
        Projection::Orthographic { half_height } => {
            let h = half_height.max(1e-6);
            (v[0] / (h * aspect), v[1] / h)
        }
    };
    let out = [(x + 1.0) / 2.0, (1.0 - y) / 2.0];
    (out[0].is_finite() && out[1].is_finite()).then_some(out)
}

/// Each baked part's bounding box, worked out once.
#[derive(Debug, Default, Clone)]
pub struct PickCache {
    boxes: HashMap<(String, usize), ([f32; 3], [f32; 3])>,
}

impl PickCache {
    fn bounds(&mut self, bundle: &Bundle, model: &str, part: usize) -> Option<([f32; 3], [f32; 3])> {
        if let Some(b) = self.boxes.get(&(model.to_owned(), part)) {
            return Some(*b);
        }
        let p = bundle.model(model)?.parts.get(part)?;
        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        for v in &p.mesh.positions {
            for k in 0..3 {
                lo[k] = lo[k].min(v[k]);
                hi[k] = hi[k].max(v[k]);
            }
        }
        if !lo[0].is_finite() {
            return None;
        }
        if self.boxes.len() < 65_536 {
            self.boxes.insert((model.to_owned(), part), (lo, hi));
        }
        Some((lo, hi))
    }

    /// The nearest hit of `ray` among `draws`, optionally keeping only hits `keep` accepts.
    pub fn pick(&mut self, bundle: &Bundle, draws: &[Draw], ray: &Ray, keep: impl Fn(ObjectId) -> bool) -> Option<Hit> {
        let mut best: Option<Hit> = None;
        for d in draws {
            if !keep(d.object) {
                continue;
            }
            let Some((lo, hi)) = self.bounds(bundle, &d.model, d.part) else { continue };
            let Some((o, v)) = to_local(&d.transform, ray) else { continue };
            let limit = best.as_ref().map_or(f64::INFINITY, |b| b.distance);
            let Some(enter) = slab(o, v, lo, hi) else { continue };
            if enter > limit {
                continue;
            }
            let Some(mesh) = bundle.model(&d.model).and_then(|m| m.parts.get(d.part)).map(|p| &p.mesh) else { continue };
            let mut nearest = limit;
            for tri in mesh.indices.as_chunks::<3>().0 {
                let p = |i: u32| mesh.positions.get(i as usize).map(|p| [f64::from(p[0]), f64::from(p[1]), f64::from(p[2])]);
                let (Some(a), Some(b), Some(c)) = (p(tri[0]), p(tri[1]), p(tri[2])) else { continue };
                if let Some(t) = triangle(o, v, a, b, c)
                    && t < nearest
                {
                    nearest = t;
                }
            }
            if nearest < limit {
                let point = [ray.origin[0] + ray.dir[0] * nearest, ray.origin[1] + ray.dir[1] * nearest, ray.origin[2] + ray.dir[2] * nearest];
                best = Some(Hit { object: d.object, model: d.model.clone(), part: d.part, distance: nearest, point });
            }
        }
        best
    }
}

/// The ray in a part's frame: the same parameter `t` measures metres along the world ray.
fn to_local(t: &Transform, ray: &Ray) -> Option<(Vec3, Vec3)> {
    let q = t.rotation;
    let conj = [-q[0], -q[1], -q[2], q[3]];
    let inv = |v: Vec3| -> Option<Vec3> {
        let r = rotate(conj, v);
        let s = t.scale;
        if s.iter().any(|x| !x.is_finite() || x.abs() < 1e-12) {
            return None;
        }
        Some([r[0] / s[0], r[1] / s[1], r[2] / s[2]])
    };
    let o = inv([ray.origin[0] - t.translation[0], ray.origin[1] - t.translation[1], ray.origin[2] - t.translation[2]])?;
    let v = inv(ray.dir)?;
    Some((o, v))
}

/// Where the ray enters the box (0 if it starts inside), if it meets it ahead.
fn slab(o: Vec3, v: Vec3, lo: [f32; 3], hi: [f32; 3]) -> Option<f64> {
    let (mut t0, mut t1) = (0.0f64, f64::INFINITY);
    for k in 0..3 {
        let (l, h) = (f64::from(lo[k]) - 1e-6, f64::from(hi[k]) + 1e-6);
        if v[k].abs() < 1e-15 {
            if o[k] < l || o[k] > h {
                return None;
            }
            continue;
        }
        let a = (l - o[k]) / v[k];
        let b = (h - o[k]) / v[k];
        t0 = t0.max(a.min(b));
        t1 = t1.min(a.max(b));
        if t0 > t1 {
            return None;
        }
    }
    Some(t0)
}

/// Möller–Trumbore, both sides: the ray parameter of the hit, if ahead.
fn triangle(o: Vec3, d: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<f64> {
    let sub = |x: Vec3, y: Vec3| [x[0] - y[0], x[1] - y[1], x[2] - y[2]];
    let cross = |x: Vec3, y: Vec3| [x[1] * y[2] - x[2] * y[1], x[2] * y[0] - x[0] * y[2], x[0] * y[1] - x[1] * y[0]];
    let dot = |x: Vec3, y: Vec3| x[0] * y[0] + x[1] * y[1] + x[2] * y[2];
    let e1 = sub(b, a);
    let e2 = sub(c, a);
    let p = cross(d, e2);
    let det = dot(e1, p);
    if det.abs() < 1e-14 {
        return None;
    }
    let inv = 1.0 / det;
    let s = sub(o, a);
    let u = dot(s, p) * inv;
    if !(-1e-9..=1.0 + 1e-9).contains(&u) {
        return None;
    }
    let q = cross(s, e1);
    let v = dot(d, q) * inv;
    if v < -1e-9 || u + v > 1.0 + 1e-9 {
        return None;
    }
    let t = dot(e2, q) * inv;
    (t > 1e-9 && t.is_finite()).then_some(t)
}

/// The object a click on `hit` selects: the nearest usable object at or above it, else the
/// top of its tree (a click on a road wheel selects the tank). `None` when that usable object
/// is not pickable.
pub fn selectable(scene: &Scene, hit: ObjectId) -> Option<ObjectId> {
    let mut at = Some(hit);
    let mut top = hit;
    let mut steps = 0;
    while let Some(id) = at {
        let o = scene.get(id)?;
        if let Ok(Some(u)) = Usable::read(o) {
            return u.pickable.then_some(id);
        }
        top = id;
        at = o.parent;
        steps += 1;
        if steps > game_core::MAX_DEPTH {
            break;
        }
    }
    Some(top)
}

/// The objects in `root`'s tree (itself, its children, theirs…).
pub fn subtree(scene: &Scene, root: ObjectId) -> Vec<ObjectId> {
    let mut out = vec![root];
    let mut i = 0;
    while let Some(&id) = out.get(i) {
        for c in scene.children(id) {
            if out.len() >= game_core::MAX_OBJECTS {
                return out;
            }
            out.push(c.id);
        }
        i += 1;
    }
    out
}

/// The centre and radius of everything `objects` draw, from their parts' boxes.
pub fn bounds_of(cache: &mut PickCache, bundle: &Bundle, draws: &[Draw], objects: &[ObjectId]) -> Option<(Vec3, f64)> {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for d in draws.iter().filter(|d| objects.contains(&d.object)) {
        let Some((a, b)) = cache.bounds(bundle, &d.model, d.part) else { continue };
        for corner in 0..8 {
            let c = [
                f64::from(if corner & 1 == 0 { a[0] } else { b[0] }),
                f64::from(if corner & 2 == 0 { a[1] } else { b[1] }),
                f64::from(if corner & 4 == 0 { a[2] } else { b[2] }),
            ];
            let w = d.transform.apply(c);
            for k in 0..3 {
                lo[k] = lo[k].min(w[k]);
                hi[k] = hi[k].max(w[k]);
            }
        }
    }
    if !lo[0].is_finite() {
        return None;
    }
    let c = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0, (lo[2] + hi[2]) / 2.0];
    let s = [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]];
    let r = (s[0] * s[0] + s[1] * s[1] + s[2] * s[2]).sqrt() / 2.0;
    Some((c, r.max(0.05)))
}
