//! Between game-core's plain arrays (f64, metres) and Rapier's vectors and poses (f32).
use rapier3d::prelude::{Pose, Rotation, Vector};
use solidcraft_game_core::{Quat, Transform, Vec3};

/// The largest coordinate or vector length the bridge passes to the solver (metres, N·s, m/s):
/// anything bigger is a mistake or an attack, and f32 has lost the centimetres by then.
pub const MAX_MAGNITUDE: f64 = 1.0e6;

pub(crate) fn finite(v: Vec3) -> bool {
    v.iter().all(|c| c.is_finite() && c.abs() <= MAX_MAGNITUDE)
}

pub(crate) fn vector(v: Vec3) -> Vector {
    Vector::new(v[0] as f32, v[1] as f32, v[2] as f32)
}

pub(crate) fn vec3(v: Vector) -> Vec3 {
    [f64::from(v.x), f64::from(v.y), f64::from(v.z)]
}

pub(crate) fn rotation(q: Quat) -> Rotation {
    let q = normalize_quat(q);
    Rotation::from_xyzw(q[0] as f32, q[1] as f32, q[2] as f32, q[3] as f32).normalize()
}

pub(crate) fn quat(r: Rotation) -> Quat {
    [f64::from(r.x), f64::from(r.y), f64::from(r.z), f64::from(r.w)]
}

/// A transform's placement (its scale is left out: the shapes carry it).
pub(crate) fn pose(t: &Transform) -> Pose {
    Pose::from_parts(vector(t.translation), rotation(t.rotation))
}

/// A pose as a transform with the given scale.
pub(crate) fn transform(p: &Pose, scale: Vec3) -> Transform {
    Transform { translation: vec3(p.translation), rotation: quat(p.rotation), scale }
}

fn normalize_quat(q: Quat) -> Quat {
    let n = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if n.is_finite() && n > 1e-12 { [q[0] / n, q[1] / n, q[2] / n, q[3] / n] } else { [0.0, 0.0, 0.0, 1.0] }
}

/// The inverse of a transform. Exact for a uniform scale (and for none); a non-uniform scale under
/// a rotation has no transform inverse, and this gives the nearest one.
pub(crate) fn inverse(t: &Transform) -> Transform {
    let inv = |s: f64| if s.abs() > 1e-12 && s.is_finite() { 1.0 / s } else { 1.0 };
    let scale = [inv(t.scale[0]), inv(t.scale[1]), inv(t.scale[2])];
    let q = normalize_quat(t.rotation);
    let conj = [-q[0], -q[1], -q[2], q[3]];
    let back = rotate(conj, t.translation);
    Transform { translation: [-back[0] * scale[0], -back[1] * scale[1], -back[2] * scale[2]], rotation: conj, scale }
}

pub(crate) fn rotate(q: Quat, v: Vec3) -> Vec3 {
    Transform { rotation: q, ..Transform::IDENTITY }.apply(v)
}

/// The largest absolute scale factor (for shapes that can only scale evenly: spheres, capsules).
pub(crate) fn max_scale(s: Vec3) -> f64 {
    s.iter().fold(0.0f64, |m, c| m.max(c.abs()))
}

/// Two transforms place an object in the same spot (within `eps` metres and about `eps` radians).
pub(crate) fn same_place(a: &Transform, b: &Transform, eps: f64) -> bool {
    let d = (0..3).map(|i| (a.translation[i] - b.translation[i]).abs()).fold(0.0, f64::max);
    let dot = (0..4).map(|i| a.rotation[i] * b.rotation[i]).sum::<f64>().abs();
    d <= eps && dot >= 1.0 - eps * eps
}

/// Parses `[x, y, z]` from JSON: finite and within [`MAX_MAGNITUDE`].
pub(crate) fn json_vec3(v: Option<&serde_json::Value>) -> Option<Vec3> {
    let a = v?.as_array()?;
    if a.len() != 3 {
        return None;
    }
    let out = [a.first()?.as_f64()?, a.get(1)?.as_f64()?, a.get(2)?.as_f64()?];
    finite(out).then_some(out)
}
