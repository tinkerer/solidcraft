//! Where a sound is heard from: distance fall-off and stereo pan relative to the listening camera,
//! and the equal-power pan law every backend shares (WebAudio's `StereoPannerNode` uses the same
//! law, so the web and the native mixer sound alike).
use game_core::{Transform, Vec3};

/// The ear: where it is and which way is its right.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Listener {
    pub position: Vec3,
    /// A unit vector to the listener's right.
    pub right: Vec3,
}

impl Default for Listener {
    fn default() -> Self {
        Listener { position: [0.0; 3], right: [1.0, 0.0, 0.0] }
    }
}

impl Listener {
    /// A camera's ear: it looks along its local -Z with +Y up, so its right is local +X.
    pub fn from_camera(t: &Transform) -> Listener {
        // The rotation's first column: where local +X points.
        let [x, y, z, w] = t.rotation;
        let right = [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y + z * w), 2.0 * (x * z - y * w)];
        let n = (right[0] * right[0] + right[1] * right[1] + right[2] * right[2]).sqrt();
        let right = if n.is_finite() && n > 1e-9 { [right[0] / n, right[1] / n, right[2] / n] } else { [1.0, 0.0, 0.0] };
        let position = if t.translation.iter().all(|v| v.is_finite()) { t.translation } else { [0.0; 3] };
        Listener { position, right }
    }
}

/// How loud a sound `distance` metres away is, 0..1: full within `min`, silent from `max`,
/// falling as `min / d` between and eased to zero at `max` (so it never cuts off with a step).
pub fn distance_gain(distance: f64, min: f64, max: f64) -> f64 {
    let min = if min.is_finite() && min > 0.0 { min } else { 1.0 };
    let max = if max.is_finite() && max > min { max } else { min * 100.0 };
    if !distance.is_finite() {
        return 0.0;
    }
    if distance <= min {
        return 1.0;
    }
    if distance >= max {
        return 0.0;
    }
    let t = (distance - min) / (max - min);
    (min / distance) * (1.0 - t * t)
}

/// `(gain, pan)` for a source at `at` heard by `ear`: pan -1 (left) .. 1 (right).
pub fn spatialize(ear: &Listener, at: Vec3, min: f64, max: f64) -> (f64, f64) {
    let d = [at[0] - ear.position[0], at[1] - ear.position[1], at[2] - ear.position[2]];
    let dist = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    let gain = distance_gain(dist, min, max);
    let pan = if dist.is_finite() && dist > 1e-6 {
        ((d[0] * ear.right[0] + d[1] * ear.right[1] + d[2] * ear.right[2]) / dist).clamp(-1.0, 1.0)
    } else {
        0.0
    };
    // A source right at the ear is centred; panning eases in over the first metre so a sound
    // passing through the listener does not flip sides.
    let pan = pan * (dist / min.max(1e-3)).min(1.0);
    (gain, if pan.is_finite() { pan } else { 0.0 })
}

/// Equal-power pan: `(left, right)` gains for pan -1..1 (both 0.707 at the centre).
pub fn pan_gains(pan: f32) -> (f32, f32) {
    let pan = if pan.is_finite() { pan.clamp(-1.0, 1.0) } else { 0.0 };
    let angle = f64::from(pan + 1.0) * std::f64::consts::FRAC_PI_4;
    let (s, c) = cad_geom::det::sin_cos(angle);
    (c as f32, s as f32)
}
