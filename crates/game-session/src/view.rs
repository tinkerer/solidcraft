//! A window's scene camera: the editor's own view of a scene, separate from the game's cameras.
//!
//! It orbits about a pivot or flies from where it is; either way its pose is a pivot, a yaw, a
//! pitch and a distance, so switching modes never jumps. Scenes are Z-up (gravity is −Z).
use cad_geom::det;
use serde::{Deserialize, Serialize};
use solidcraft_game_core::{Projection, Vec3};

use crate::SessionError;

/// The steepest pitch, just short of straight up or down (radians).
pub const MAX_PITCH: f64 = 1.55;
/// The nearest and farthest an orbit camera sits from its pivot (metres).
pub const MIN_DISTANCE: f64 = 0.01;
pub const MAX_DISTANCE: f64 = 1.0e6;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Navigation {
    /// Drag turns about the pivot; the pivot stays put.
    #[default]
    Orbit,
    /// Drag turns the view where it stands; moving carries the pivot along.
    Fly,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SceneCamera {
    pub projection: Projection,
    pub navigation: Navigation,
    /// The point the camera looks at and orbits (metres).
    pub pivot: Vec3,
    /// Heading about +Z, radians (0 looks along +Y).
    pub yaw: f64,
    /// Radians above the horizon the camera looks down from (positive: from above).
    pub pitch: f64,
    /// Metres from the eye to the pivot.
    pub distance: f64,
    /// Fly speed in metres per second.
    pub fly_speed: f64,
    /// Draw the game's cameras' frustums and previews.
    pub show_game_cameras: bool,
}

impl Default for SceneCamera {
    fn default() -> Self {
        SceneCamera {
            projection: Projection::Perspective { fov_y: 50f64.to_radians() },
            navigation: Navigation::Orbit,
            pivot: [0.0; 3],
            yaw: -0.6,
            pitch: 0.5,
            distance: 12.0,
            fly_speed: 5.0,
            show_game_cameras: true,
        }
    }
}

fn finite(v: &[f64]) -> bool {
    v.iter().all(|x| x.is_finite())
}

impl SceneCamera {
    /// Checks a camera from another window: finite numbers within range.
    pub fn check(&self) -> Result<(), SessionError> {
        let proj_ok = match self.projection {
            Projection::Perspective { fov_y } => fov_y > 0.0 && fov_y < std::f64::consts::PI,
            Projection::Orthographic { half_height } => half_height > 0.0 && half_height.is_finite(),
        };
        if !proj_ok
            || !finite(&self.pivot)
            || !finite(&[self.yaw, self.pitch, self.fly_speed])
            || !(self.distance >= MIN_DISTANCE && self.distance <= MAX_DISTANCE)
            || self.pitch.abs() > MAX_PITCH + 1e-9
        {
            return Err(SessionError::Invalid("a scene camera with numbers out of range".into()));
        }
        Ok(())
    }

    /// The unit direction the camera looks along.
    pub fn forward(&self) -> Vec3 {
        let (sy, cy) = det::sin_cos(self.yaw);
        let (sp, cp) = det::sin_cos(self.pitch);
        [sy * cp, cy * cp, -sp]
    }

    /// Where the eye is.
    pub fn eye(&self) -> Vec3 {
        let f = self.forward();
        [self.pivot[0] - f[0] * self.distance, self.pivot[1] - f[1] * self.distance, self.pivot[2] - f[2] * self.distance]
    }

    /// Turns the camera by `d_yaw` and `d_pitch` radians. Orbit keeps the pivot; fly keeps the eye.
    pub fn turn(&mut self, d_yaw: f64, d_pitch: f64) {
        if !(d_yaw.is_finite() && d_pitch.is_finite()) {
            return;
        }
        let eye = self.eye();
        self.yaw = (self.yaw + d_yaw).rem_euclid(std::f64::consts::TAU);
        self.pitch = (self.pitch + d_pitch).clamp(-MAX_PITCH, MAX_PITCH);
        if self.navigation == Navigation::Fly {
            let f = self.forward();
            self.pivot = [eye[0] + f[0] * self.distance, eye[1] + f[1] * self.distance, eye[2] + f[2] * self.distance];
        }
    }

    /// Moves pivot and eye together along the view's right and up (metres).
    pub fn pan(&mut self, right: f64, up: f64) {
        if !(right.is_finite() && up.is_finite()) {
            return;
        }
        let f = self.forward();
        let r = normalize([f[1], -f[0], 0.0]);
        let u = cross(r, f);
        for (i, p) in self.pivot.iter_mut().enumerate() {
            *p += r[i] * right + u[i] * up;
        }
    }

    /// Zooms by a factor (below 1: closer). An orthographic view scales its height as well.
    pub fn zoom(&mut self, factor: f64) {
        if !(factor.is_finite() && factor > 0.0) {
            return;
        }
        self.distance = (self.distance * factor).clamp(MIN_DISTANCE, MAX_DISTANCE);
        if let Projection::Orthographic { half_height } = &mut self.projection {
            *half_height = (*half_height * factor).clamp(MIN_DISTANCE, MAX_DISTANCE);
        }
    }

    /// Flies `dt` seconds with inputs in −1..1 along forward, right and world up.
    pub fn fly(&mut self, forward: f64, right: f64, up: f64, dt: f64) {
        if !finite(&[forward, right, up, dt]) {
            return;
        }
        let step = self.fly_speed * dt;
        let f = self.forward();
        let r = normalize([f[1], -f[0], 0.0]);
        for (i, p) in self.pivot.iter_mut().enumerate() {
            *p += (f[i] * forward.clamp(-1.0, 1.0) + r[i] * right.clamp(-1.0, 1.0)) * step;
        }
        self.pivot[2] += up.clamp(-1.0, 1.0) * step;
    }

    /// Looks at a box (`min`, `max`) so all of it fits in the view.
    pub fn frame(&mut self, min: Vec3, max: Vec3) {
        if !(finite(&min) && finite(&max)) {
            return;
        }
        let centre = [(min[0] + max[0]) * 0.5, (min[1] + max[1]) * 0.5, (min[2] + max[2]) * 0.5];
        let d = [max[0] - min[0], max[1] - min[1], max[2] - min[2]];
        let radius = ((d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() * 0.5).max(MIN_DISTANCE);
        self.pivot = centre;
        match &mut self.projection {
            Projection::Perspective { fov_y } => {
                let half = det::sin(*fov_y * 0.5).max(1e-3);
                self.distance = (radius / half).clamp(MIN_DISTANCE, MAX_DISTANCE);
            }
            Projection::Orthographic { half_height } => {
                *half_height = radius.clamp(MIN_DISTANCE, MAX_DISTANCE);
                self.distance = (radius * 3.0).clamp(MIN_DISTANCE, MAX_DISTANCE);
            }
        }
    }

    /// Switches between perspective and orthographic, keeping what is in view about the same
    /// size at the pivot.
    pub fn toggle_projection(&mut self) {
        self.projection = match self.projection {
            Projection::Perspective { fov_y } => Projection::Orthographic { half_height: (self.distance * det::tan(fov_y * 0.5)).max(MIN_DISTANCE) },
            Projection::Orthographic { half_height } => {
                let fov_y = 50f64.to_radians();
                self.distance = (half_height / det::tan(fov_y * 0.5)).clamp(MIN_DISTANCE, MAX_DISTANCE);
                Projection::Perspective { fov_y }
            }
        };
    }

    /// Turns to look along `dir` about the pivot (a view preset, a click on the axis gizmo).
    /// Straight up or down is held just short of the pole.
    pub fn look_along(&mut self, dir: Vec3) {
        let n = dot(dir, dir).sqrt();
        if !(n.is_finite() && n > 1e-12) {
            return;
        }
        let d = [dir[0] / n, dir[1] / n, dir[2] / n];
        let flat = (d[0] * d[0] + d[1] * d[1]).sqrt();
        // Straight down or up keeps the heading, so the view does not spin.
        if flat > 1e-9 {
            self.yaw = det::atan2(d[0], d[1]).rem_euclid(std::f64::consts::TAU);
        }
        self.pitch = det::asin((-d[2]).clamp(-1.0, 1.0)).clamp(-MAX_PITCH, MAX_PITCH);
    }

    /// Puts the eye at `eye` looking along `forward`, keeping the distance to the pivot (piloting
    /// a game camera, a bookmark taken from one).
    pub fn set_pose(&mut self, eye: Vec3, forward: Vec3) {
        if !finite(&eye) {
            return;
        }
        self.look_along(forward);
        let f = self.forward();
        self.pivot = [eye[0] + f[0] * self.distance, eye[1] + f[1] * self.distance, eye[2] + f[2] * self.distance];
    }

    /// The view's right and up directions (unit vectors).
    pub fn right_up(&self) -> (Vec3, Vec3) {
        let f = self.forward();
        let r = normalize([f[1], -f[0], 0.0]);
        (r, cross(r, f))
    }

    /// Column-major view matrix (world to camera, camera looking down −Z with +Y up).
    pub fn view_matrix(&self) -> [f32; 16] {
        let eye = self.eye();
        let f = self.forward();
        let s = normalize(cross(f, [0.0, 0.0, 1.0]));
        let u = cross(s, f);
        let m = [s[0], u[0], -f[0], 0.0, s[1], u[1], -f[1], 0.0, s[2], u[2], -f[2], 0.0, -dot(s, eye), -dot(u, eye), dot(f, eye), 1.0];
        m.map(|v| v as f32)
    }
}

fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn normalize(v: Vec3) -> Vec3 {
    let n = dot(v, v).sqrt();
    if n > 1e-12 && n.is_finite() { [v[0] / n, v[1] / n, v[2] / n] } else { [1.0, 0.0, 0.0] }
}
