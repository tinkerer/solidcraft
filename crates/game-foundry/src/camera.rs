//! The `foundry_camera` behaviour: an orthographic command camera over the battlefield. WASD or
//! the arrows (actions `pan_x`, `pan_y`) and the pointer at a screen edge scroll it over the
//! ground; `zoom` (Q/E) and the mouse wheel (`zoom_in_step`, `zoom_out_step`) change its
//! half height between two limits. It keeps its tilt: only its ground target and zoom change.
use serde_json::{Map, Value};
use solidcraft_game_core::{Component, GameError, ObjectId, Projection, World};

use crate::view::View;

/// How far behind its target the camera stands (it is orthographic: this only keeps the ground
/// inside the clip range).
const STAND_OFF: f64 = 400.0;

#[derive(Debug, Clone, PartialEq)]
pub struct FoundryCamera {
    /// Metres per second at a half height of 50 m (faster zoomed out).
    pub pan_speed: f64,
    /// Pointer within this fraction of an edge scrolls.
    pub edge: f64,
    pub zoom_min: f64,
    pub zoom_max: f64,
    /// Half height change per wheel notch, as a factor.
    pub zoom_step: f64,
    /// Ground rectangle the target stays in: `[x0, y0, x1, y1]`.
    pub bounds: [f64; 4],
    target: Option<[f64; 2]>,
    moved_pointer: bool,
    /// The pointer when first seen (edge scrolling waits until it moves: hosts start it at 0,0).
    last_pointer: Option<[f64; 2]>,
}

fn num(p: &Map<String, Value>, key: &str, default: f64, lo: f64, hi: f64) -> f64 {
    let v = p.get(key).and_then(Value::as_f64).unwrap_or(default);
    if v.is_finite() { v.clamp(lo, hi) } else { default }
}

impl FoundryCamera {
    pub fn new(p: &Map<String, Value>) -> FoundryCamera {
        let zoom_min = num(p, "zoom_min", 25.0, 1.0, 10_000.0);
        let b = p.get("bounds").and_then(Value::as_array);
        let bound = |i: usize, d: f64| b.and_then(|b| b.get(i)).and_then(Value::as_f64).filter(|v| v.is_finite()).unwrap_or(d);
        FoundryCamera {
            pan_speed: num(p, "pan_speed", 60.0, 0.0, 10_000.0),
            edge: num(p, "edge", 0.02, 0.0, 0.2),
            zoom_min,
            zoom_max: num(p, "zoom_max", 170.0, zoom_min, 10_000.0),
            zoom_step: num(p, "zoom_step", 1.15, 1.01, 4.0),
            bounds: [bound(0, -230.0), bound(1, -150.0), bound(2, 230.0), bound(3, 150.0)],
            target: None,
            moved_pointer: false,
            last_pointer: None,
        }
    }

    pub fn step(&mut self, world: &mut World, me: ObjectId, dt: f64) -> Result<(), GameError> {
        let Some(o) = world.scene.get(me) else { return Ok(()) };
        let mut half = o
            .components
            .iter()
            .find_map(|c| match c {
                Component::Camera(cam) => match cam.projection {
                    Projection::Orthographic { half_height } => Some(half_height),
                    Projection::Perspective { .. } => None,
                },
                _ => None,
            })
            .unwrap_or(60.0);
        let view = View::from_transform(&o.transform, half, 16.0 / 9.0);
        let target = match self.target {
            Some(t) => t,
            None => view.ground_at([0.5, 0.5]).unwrap_or([0.0, 0.0]),
        };
        let map = world.game.input.clone();
        let input = &world.input;
        // Pan along the camera's own right and the ground projection of its forward.
        let mut px = input.action(&map, "pan_x");
        let mut py = input.action(&map, "pan_y");
        match self.last_pointer {
            None => self.last_pointer = Some(input.pointer),
            Some(p) if p != input.pointer => self.moved_pointer = true,
            Some(_) => {}
        }
        // Edge scrolling once the pointer has been seen on the view.
        if self.moved_pointer && input.viewport[0] > 0.0 {
            let [x, y] = input.pointer;
            if x <= self.edge {
                px -= 1.0;
            } else if x >= 1.0 - self.edge {
                px += 1.0;
            }
            if y <= self.edge {
                py += 1.0;
            } else if y >= 1.0 - self.edge {
                py -= 1.0;
            }
        }
        let (px, py) = (px.clamp(-1.0, 1.0), py.clamp(-1.0, 1.0));
        let fwd = {
            let (fx, fy) = (view.forward[0], view.forward[1]);
            let n = (fx * fx + fy * fy).sqrt();
            if n > 1e-6 { [fx / n, fy / n] } else { [0.0, 1.0] }
        };
        let right = [view.right[0], view.right[1]];
        let speed = self.pan_speed * (half / 50.0) * dt;
        let mut t = [target[0] + (right[0] * px + fwd[0] * py) * speed, target[1] + (right[1] * px + fwd[1] * py) * speed];
        t[0] = t[0].clamp(self.bounds[0].min(self.bounds[2]), self.bounds[0].max(self.bounds[2]));
        t[1] = t[1].clamp(self.bounds[1].min(self.bounds[3]), self.bounds[1].max(self.bounds[3]));
        // Zoom: held keys glide, wheel notches jump.
        let z = input.action(&map, "zoom");
        half *= 1.0 - z * 1.2 * dt;
        if input.action_pressed(&map, "zoom_in_step") {
            half /= self.zoom_step;
        }
        if input.action_pressed(&map, "zoom_out_step") {
            half *= self.zoom_step;
        }
        let half = half.clamp(self.zoom_min, self.zoom_max);
        self.target = Some(t);
        let Some(o) = world.scene.get_mut(me) else { return Ok(()) };
        o.transform.translation = [t[0] - view.forward[0] * STAND_OFF, t[1] - view.forward[1] * STAND_OFF, -view.forward[2] * STAND_OFF];
        for c in &mut o.components {
            if let Component::Camera(cam) = c
                && let Projection::Orthographic { half_height } = &mut cam.projection
            {
                *half_height = half;
            }
        }
        Ok(())
    }
}
