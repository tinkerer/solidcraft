//! The small amount of vector maths the data model needs: plain arrays, no linear-algebra crate,
//! so every crate (and the web build) reads the same values.
use serde::{Deserialize, Serialize};

/// A point or direction in metres.
pub type Vec3 = [f64; 3];
/// A unit quaternion `[x, y, z, w]`.
pub type Quat = [f64; 4];

/// Where an object sits relative to its parent.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Transform {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl Default for Transform {
    fn default() -> Self {
        Transform::IDENTITY
    }
}

impl Transform {
    pub const IDENTITY: Transform = Transform { translation: [0.0; 3], rotation: [0.0, 0.0, 0.0, 1.0], scale: [1.0; 3] };

    pub fn from_translation(t: Vec3) -> Self {
        Transform { translation: t, ..Transform::IDENTITY }
    }

    /// A rotation of `angle` radians about `axis` (normalised here; a zero axis gives identity).
    pub fn from_axis_angle(axis: Vec3, angle: f64) -> Self {
        Transform { rotation: quat_axis_angle(axis, angle), ..Transform::IDENTITY }
    }

    /// Every number is finite (a file may hold NaN or infinities).
    pub fn is_finite(&self) -> bool {
        self.translation.iter().chain(self.rotation.iter()).chain(self.scale.iter()).all(|v| v.is_finite())
    }

    /// `self` after `child`: the child's transform expressed in this transform's parent space.
    pub fn mul(&self, child: &Transform) -> Transform {
        let scaled = [child.translation[0] * self.scale[0], child.translation[1] * self.scale[1], child.translation[2] * self.scale[2]];
        let rotated = quat_rotate(self.rotation, scaled);
        Transform {
            translation: [self.translation[0] + rotated[0], self.translation[1] + rotated[1], self.translation[2] + rotated[2]],
            rotation: quat_normalize(quat_mul(self.rotation, child.rotation)),
            scale: [self.scale[0] * child.scale[0], self.scale[1] * child.scale[1], self.scale[2] * child.scale[2]],
        }
    }

    /// A point in this transform's local space, in its parent's space.
    pub fn apply(&self, p: Vec3) -> Vec3 {
        let s = [p[0] * self.scale[0], p[1] * self.scale[1], p[2] * self.scale[2]];
        let r = quat_rotate(self.rotation, s);
        [r[0] + self.translation[0], r[1] + self.translation[1], r[2] + self.translation[2]]
    }

    /// Column-major 4×4 matrix (for renderers).
    pub fn to_matrix(&self) -> [f32; 16] {
        let [x, y, z, w] = self.rotation;
        let (sx, sy, sz) = (self.scale[0], self.scale[1], self.scale[2]);
        let m = [
            (1.0 - 2.0 * (y * y + z * z)) * sx,
            (2.0 * (x * y + z * w)) * sx,
            (2.0 * (x * z - y * w)) * sx,
            0.0,
            (2.0 * (x * y - z * w)) * sy,
            (1.0 - 2.0 * (x * x + z * z)) * sy,
            (2.0 * (y * z + x * w)) * sy,
            0.0,
            (2.0 * (x * z + y * w)) * sz,
            (2.0 * (y * z - x * w)) * sz,
            (1.0 - 2.0 * (x * x + y * y)) * sz,
            0.0,
            self.translation[0],
            self.translation[1],
            self.translation[2],
            1.0,
        ];
        m.map(|v| v as f32)
    }
}

pub fn quat_mul(a: Quat, b: Quat) -> Quat {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

pub fn quat_normalize(q: Quat) -> Quat {
    let n = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if n.is_finite() && n > 1e-12 { [q[0] / n, q[1] / n, q[2] / n, q[3] / n] } else { [0.0, 0.0, 0.0, 1.0] }
}

pub fn quat_axis_angle(axis: Vec3, angle: f64) -> Quat {
    let n = (axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]).sqrt();
    if !(n.is_finite() && n > 1e-12 && angle.is_finite()) {
        return [0.0, 0.0, 0.0, 1.0];
    }
    let (s, c) = cad_geom::det::sin_cos(angle * 0.5);
    [axis[0] / n * s, axis[1] / n * s, axis[2] / n * s, c]
}

pub fn quat_rotate(q: Quat, v: Vec3) -> Vec3 {
    let u = [q[0], q[1], q[2]];
    let s = q[3];
    let dot_uv = u[0] * v[0] + u[1] * v[1] + u[2] * v[2];
    let dot_uu = u[0] * u[0] + u[1] * u[1] + u[2] * u[2];
    let cross = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
    [
        2.0 * dot_uv * u[0] + (s * s - dot_uu) * v[0] + 2.0 * s * cross[0],
        2.0 * dot_uv * u[1] + (s * s - dot_uu) * v[1] + 2.0 * s * cross[1],
        2.0 * dot_uv * u[2] + (s * s - dot_uu) * v[2] + 2.0 * s * cross[2],
    ]
}
