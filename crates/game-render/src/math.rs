//! The 4×4 matrices the renderer needs: column-major `[f32; 16]` (element `c * 4 + r` is column
//! `c`, row `r`), as WGSL's `mat4x4<f32>` reads them and as [`game_core::Transform::to_matrix`]
//! writes them.
//!
//! Projections use reversed depth: the near plane maps to depth 1 and the far plane to 0, so the
//! 32-bit float depth buffer keeps its precision far away (RTS maps, tank ranges). Depth tests are
//! `Greater` and the depth buffer clears to 0.

use cad_geom::det::DetMath;

/// A column-major 4×4 matrix.
pub type Mat4 = [f32; 16];

pub const IDENTITY: Mat4 = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];

/// `a * b` (apply `b` first).
pub fn mul(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut out = [0.0; 16];
    for c in 0..4 {
        for r in 0..4 {
            let mut sum = 0.0;
            for k in 0..4 {
                sum += a[k * 4 + r] * b[c * 4 + k];
            }
            out[c * 4 + r] = sum;
        }
    }
    out
}

/// `m * [p, 1]`, the homogeneous result.
pub fn transform_point4(m: &Mat4, p: [f32; 3]) -> [f32; 4] {
    let mut out = [0.0; 4];
    for (r, o) in out.iter_mut().enumerate() {
        *o = m[r] * p[0] + m[4 + r] * p[1] + m[8 + r] * p[2] + m[12 + r];
    }
    out
}

/// `m * [p, 1]` divided by `w` (`None` when `w` is zero or the result is not finite).
pub fn project(m: &Mat4, p: [f32; 3]) -> Option<[f32; 3]> {
    let h = transform_point4(m, p);
    if h[3].abs() < 1e-12 {
        return None;
    }
    let out = [h[0] / h[3], h[1] / h[3], h[2] / h[3]];
    out.iter().all(|v| v.is_finite()).then_some(out)
}

/// `m * [v, 0]`.
pub fn transform_vector(m: &Mat4, v: [f32; 3]) -> [f32; 3] {
    let mut out = [0.0; 3];
    for (r, o) in out.iter_mut().enumerate() {
        *o = m[r] * v[0] + m[4 + r] * v[1] + m[8 + r] * v[2];
    }
    out
}

/// Column `c` of `m` as a 3-vector.
pub fn column3(m: &Mat4, c: usize) -> [f32; 3] {
    let c = c.min(3) * 4;
    [m[c], m[c + 1], m[c + 2]]
}

pub fn length3(v: [f32; 3]) -> f32 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

/// `v` scaled to unit length, or `fallback` when it has none.
pub fn unit3(v: [f32; 3], fallback: [f32; 3]) -> [f32; 3] {
    let n = length3(v);
    if n.is_finite() && n > 1e-12 { [v[0] / n, v[1] / n, v[2] / n] } else { fallback }
}

pub fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub fn add3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

pub fn scale3(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

pub fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// A right-handed perspective projection looking down −Z, reversed depth (near → 1, far → 0).
/// `fov_y` is the vertical field of view in radians; bad numbers are clamped to usable ones.
pub fn perspective(fov_y: f32, aspect: f32, near: f32, far: f32) -> Mat4 {
    let fov_y = if fov_y.is_finite() { fov_y.clamp(1e-3, 3.1) } else { 1.0 };
    let aspect = if aspect.is_finite() && aspect > 1e-6 { aspect } else { 1.0 };
    let (near, far) = clip_range(near, far);
    let f = 1.0 / (fov_y * 0.5).det_tan();
    let mut m = [0.0; 16];
    m[0] = f / aspect;
    m[5] = f;
    m[10] = near / (far - near);
    m[11] = -1.0;
    m[14] = far * near / (far - near);
    m
}

/// A right-handed orthographic projection looking down −Z, `half_height` metres above and below
/// the centre, reversed depth (near → 1, far → 0).
pub fn orthographic(half_height: f32, aspect: f32, near: f32, far: f32) -> Mat4 {
    let half_height = if half_height.is_finite() && half_height > 1e-6 { half_height } else { 1.0 };
    let aspect = if aspect.is_finite() && aspect > 1e-6 { aspect } else { 1.0 };
    let (near, far) = if near.is_finite() && far.is_finite() && far > near { (near, far) } else { (-1000.0, 1000.0) };
    let mut m = IDENTITY;
    m[0] = 1.0 / (half_height * aspect);
    m[5] = 1.0 / half_height;
    m[10] = 1.0 / (far - near);
    m[14] = far / (far - near);
    m
}

/// A usable `(near, far)` for a perspective projection.
fn clip_range(near: f32, far: f32) -> (f32, f32) {
    let near = if near.is_finite() && near > 1e-5 { near } else { 0.05 };
    let far = if far.is_finite() && far > near * 1.001 { far } else { near * 1e5 };
    (near, far)
}

/// A camera's placement (world from camera) looking from `eye` at `target` with `up` on screen
/// upward: the camera's local −Z points at the target and its local +Y is as near `up` as can be.
/// When the view direction is parallel to `up`, another up is chosen.
pub fn look_at(eye: [f32; 3], target: [f32; 3], up: [f32; 3]) -> Mat4 {
    let forward = unit3(sub3(target, eye), [0.0, 1.0, 0.0]);
    let mut right = cross3(forward, up);
    if length3(right) < 1e-6 {
        right = cross3(forward, if forward[2].abs() < 0.9 { [0.0, 0.0, 1.0] } else { [0.0, 1.0, 0.0] });
    }
    let right = unit3(right, [1.0, 0.0, 0.0]);
    let cam_up = cross3(right, forward);
    let back = scale3(forward, -1.0);
    [right[0], right[1], right[2], 0.0, cam_up[0], cam_up[1], cam_up[2], 0.0, back[0], back[1], back[2], 0.0, eye[0], eye[1], eye[2], 1.0]
}

/// The inverse of `m`, or `None` when it has none.
pub fn invert(m: &Mat4) -> Option<Mat4> {
    // Cofactor expansion in f64, so near-singular camera matrices keep their precision.
    let a: [f64; 16] = m.map(f64::from);
    let mut inv = [0.0f64; 16];
    inv[0] = a[5] * a[10] * a[15] - a[5] * a[11] * a[14] - a[9] * a[6] * a[15] + a[9] * a[7] * a[14] + a[13] * a[6] * a[11] - a[13] * a[7] * a[10];
    inv[4] = -a[4] * a[10] * a[15] + a[4] * a[11] * a[14] + a[8] * a[6] * a[15] - a[8] * a[7] * a[14] - a[12] * a[6] * a[11] + a[12] * a[7] * a[10];
    inv[8] = a[4] * a[9] * a[15] - a[4] * a[11] * a[13] - a[8] * a[5] * a[15] + a[8] * a[7] * a[13] + a[12] * a[5] * a[11] - a[12] * a[7] * a[9];
    inv[12] = -a[4] * a[9] * a[14] + a[4] * a[10] * a[13] + a[8] * a[5] * a[14] - a[8] * a[6] * a[13] - a[12] * a[5] * a[10] + a[12] * a[6] * a[9];
    inv[1] = -a[1] * a[10] * a[15] + a[1] * a[11] * a[14] + a[9] * a[2] * a[15] - a[9] * a[3] * a[14] - a[13] * a[2] * a[11] + a[13] * a[3] * a[10];
    inv[5] = a[0] * a[10] * a[15] - a[0] * a[11] * a[14] - a[8] * a[2] * a[15] + a[8] * a[3] * a[14] + a[12] * a[2] * a[11] - a[12] * a[3] * a[10];
    inv[9] = -a[0] * a[9] * a[15] + a[0] * a[11] * a[13] + a[8] * a[1] * a[15] - a[8] * a[3] * a[13] - a[12] * a[1] * a[11] + a[12] * a[3] * a[9];
    inv[13] = a[0] * a[9] * a[14] - a[0] * a[10] * a[13] - a[8] * a[1] * a[14] + a[8] * a[2] * a[13] + a[12] * a[1] * a[10] - a[12] * a[2] * a[9];
    inv[2] = a[1] * a[6] * a[15] - a[1] * a[7] * a[14] - a[5] * a[2] * a[15] + a[5] * a[3] * a[14] + a[13] * a[2] * a[7] - a[13] * a[3] * a[6];
    inv[6] = -a[0] * a[6] * a[15] + a[0] * a[7] * a[14] + a[4] * a[2] * a[15] - a[4] * a[3] * a[14] - a[12] * a[2] * a[7] + a[12] * a[3] * a[6];
    inv[10] = a[0] * a[5] * a[15] - a[0] * a[7] * a[13] - a[4] * a[1] * a[15] + a[4] * a[3] * a[13] + a[12] * a[1] * a[7] - a[12] * a[3] * a[5];
    inv[14] = -a[0] * a[5] * a[14] + a[0] * a[6] * a[13] + a[4] * a[1] * a[14] - a[4] * a[2] * a[13] - a[12] * a[1] * a[6] + a[12] * a[2] * a[5];
    inv[3] = -a[1] * a[6] * a[11] + a[1] * a[7] * a[10] + a[5] * a[2] * a[11] - a[5] * a[3] * a[10] - a[9] * a[2] * a[7] + a[9] * a[3] * a[6];
    inv[7] = a[0] * a[6] * a[11] - a[0] * a[7] * a[10] - a[4] * a[2] * a[11] + a[4] * a[3] * a[10] + a[8] * a[2] * a[7] - a[8] * a[3] * a[6];
    inv[11] = -a[0] * a[5] * a[11] + a[0] * a[7] * a[9] + a[4] * a[1] * a[11] - a[4] * a[3] * a[9] - a[8] * a[1] * a[7] + a[8] * a[3] * a[5];
    inv[15] = a[0] * a[5] * a[10] - a[0] * a[6] * a[9] - a[4] * a[1] * a[10] + a[4] * a[2] * a[9] + a[8] * a[1] * a[6] - a[8] * a[2] * a[5];
    let det = a[0] * inv[0] + a[1] * inv[4] + a[2] * inv[8] + a[3] * inv[12];
    if !det.is_finite() || det.abs() < 1e-30 {
        return None;
    }
    let out = inv.map(|v| (v / det) as f32);
    out.iter().all(|v| v.is_finite()).then_some(out)
}

/// The matrix that carries normals for the model matrix `m`: the inverse transpose of its upper
/// 3×3, as three columns (identity when `m` is singular, e.g. a zero scale).
pub fn normal_matrix(m: &Mat4) -> [[f32; 3]; 3] {
    let (a, b, c) = (column3(m, 0), column3(m, 1), column3(m, 2));
    // The inverse transpose is the cofactor matrix over the determinant.
    let cofactor = [cross3(b, c), cross3(c, a), cross3(a, b)];
    let det = dot3(a, cofactor[0]);
    if !det.is_finite() || det.abs() < 1e-20 {
        return [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    }
    cofactor.map(|col| scale3(col, 1.0 / det))
}

/// The placement `m` without its scale: unit axes, the same origin (a camera's view ignores any
/// scale its object carries).
pub fn without_scale(m: &Mat4) -> Mat4 {
    let x = unit3(column3(m, 0), [1.0, 0.0, 0.0]);
    let y0 = column3(m, 1);
    let z = unit3(cross3(x, y0), [0.0, 0.0, 1.0]);
    let y = cross3(z, x);
    // Keep the handedness the object had: a mirrored camera still looks where it looked.
    let z = if dot3(z, column3(m, 2)) < 0.0 { scale3(z, -1.0) } else { z };
    [x[0], x[1], x[2], 0.0, y[0], y[1], y[2], 0.0, z[0], z[1], z[2], 0.0, m[12], m[13], m[14], 1.0]
}
