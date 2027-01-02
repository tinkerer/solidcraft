//! The command camera: where the pointer meets the ground, and where a ground point shows on
//! screen. The same conventions as the player's `FrameScene`: a camera looks along its local -Z
//! with +Y up; an orthographic camera's `half_height` is half the view's height in metres, and
//! its width follows the view's aspect. Picking uses this display projection only to turn the
//! pointer into a ground point; no CAD decision is made from it.
use solidcraft_game_core::{Component, Projection, Transform, Vec3, World};

/// The camera the player draws with, as the game sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    pub eye: Vec3,
    pub right: Vec3,
    pub up: Vec3,
    pub forward: Vec3,
    /// Orthographic half height in metres.
    pub half_height: f64,
    /// Width over height of the view.
    pub aspect: f64,
}

fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

impl View {
    pub fn from_transform(t: &Transform, half_height: f64, aspect: f64) -> View {
        let turn = Transform { rotation: t.rotation, ..Transform::IDENTITY };
        View {
            eye: t.translation,
            right: turn.apply([1.0, 0.0, 0.0]),
            up: turn.apply([0.0, 1.0, 0.0]),
            forward: turn.apply([0.0, 0.0, -1.0]),
            half_height: if half_height.is_finite() && half_height > 1e-6 { half_height } else { 1.0 },
            aspect: if aspect.is_finite() && aspect > 1e-6 { aspect } else { 16.0 / 9.0 },
        }
    }

    /// The highest-priority active orthographic camera in the world, with the view's aspect
    /// from the input's viewport size (16:9 when the host has not said).
    pub fn of_world(world: &World) -> Option<View> {
        let mut best: Option<(i32, View)> = None;
        for o in world.scene.objects.iter().filter(|o| o.active) {
            for c in &o.components {
                let Component::Camera(cam) = c else { continue };
                let Projection::Orthographic { half_height } = cam.projection else { continue };
                if best.as_ref().is_some_and(|(p, _)| *p >= cam.priority) {
                    continue;
                }
                let t = world.world_transform(o.id).unwrap_or(o.transform);
                let [w, h] = world.input.viewport;
                let aspect = if w > 0.0 && h > 0.0 { w / h } else { 16.0 / 9.0 };
                best = Some((cam.priority, View::from_transform(&t, half_height, aspect)));
            }
        }
        best.map(|(_, v)| v)
    }

    /// Where a pointer (0..1 from the top left) meets the ground plane Z = 0.
    pub fn ground_at(&self, pointer: [f64; 2]) -> Option<[f64; 2]> {
        let nx = pointer[0] * 2.0 - 1.0;
        let ny = 1.0 - pointer[1] * 2.0;
        let (ox, oy) = (nx * self.half_height * self.aspect, ny * self.half_height);
        let o = [
            self.eye[0] + self.right[0] * ox + self.up[0] * oy,
            self.eye[1] + self.right[1] * ox + self.up[1] * oy,
            self.eye[2] + self.right[2] * ox + self.up[2] * oy,
        ];
        let d = self.forward;
        if d[2] > -1e-6 {
            return None;
        }
        let t = -o[2] / d[2];
        let p = [o[0] + d[0] * t, o[1] + d[1] * t];
        (p[0].is_finite() && p[1].is_finite()).then_some(p)
    }

    /// Where a world point shows, 0..1 from the top left.
    pub fn screen_of(&self, p: Vec3) -> [f64; 2] {
        let v = [p[0] - self.eye[0], p[1] - self.eye[1], p[2] - self.eye[2]];
        let x = dot(v, self.right) / (self.half_height * self.aspect);
        let y = dot(v, self.up) / self.half_height;
        [(x + 1.0) * 0.5, (1.0 - y) * 0.5]
    }
}
