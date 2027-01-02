//! The player's cameras: a free camera (orbit, pan, zoom, fly, preset views, focus, follow) and
//! the scene's own game cameras, with smooth moves between them. [`ViewDirector`] decides what
//! the frame is seen through; hosts feed it gestures and draw [`ViewDirector::camera`].
//!
//! Conventions as [`crate::frame`]: +Z up, a camera looks along its local −Z. The free camera
//! orbits `target` at `distance`, `yaw` measured from +X about +Z, `pitch` up from the XY plane.
use std::collections::BTreeMap;

use cad_geom::det;
use game_core::{CameraBookmark, Component, ObjectId, Projection, Quat, Scene, Transform, Vec3};
use serde::Serialize;

use crate::frame::{FrameCamera, look_rotation};

/// The free camera's default vertical field of view, degrees.
pub const DEFAULT_FOV_DEG: f64 = 50.0;
/// Closest and farthest orbit distance, metres.
pub const MIN_DISTANCE: f64 = 0.05;
pub const MAX_DISTANCE: f64 = 100_000.0;
/// How quickly programmatic moves settle (per second); ~95 % in 0.3 s.
const SETTLE_RATE: f64 = 10.0;
/// How long a switch between cameras blends, seconds.
pub const BLEND_SECONDS: f64 = 0.45;
/// Pitch stops short of straight up or down, radians.
const PITCH_LIMIT: f64 = 1.5533; // 89°

/// Where the free camera is: a point it orbits and how it looks at it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct OrbitView {
    pub target: Vec3,
    pub distance: f64,
    pub yaw: f64,
    pub pitch: f64,
    /// Radians.
    pub fov_y: f64,
}

impl Default for OrbitView {
    fn default() -> Self {
        OrbitView { target: [0.0; 3], distance: 10.0, yaw: -std::f64::consts::FRAC_PI_2 + 0.6, pitch: 0.45, fov_y: DEFAULT_FOV_DEG.to_radians() }
    }
}

/// The preset views: from the front (−Y looking +Y), the right side (+X), the top, and an
/// isometric view from the front right.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    Front,
    Side,
    Top,
    Iso,
}

impl Preset {
    pub const ALL: [Preset; 4] = [Preset::Front, Preset::Side, Preset::Top, Preset::Iso];

    pub fn name(self) -> &'static str {
        match self {
            Preset::Front => "front",
            Preset::Side => "side",
            Preset::Top => "top",
            Preset::Iso => "iso",
        }
    }

    pub fn parse(s: &str) -> Option<Preset> {
        Preset::ALL.into_iter().find(|p| p.name() == s)
    }

    /// `(yaw, pitch)`.
    pub fn angles(self) -> (f64, f64) {
        use std::f64::consts::{FRAC_PI_2, FRAC_PI_4};
        match self {
            Preset::Front => (-FRAC_PI_2, 0.0),
            Preset::Side => (0.0, 0.0),
            Preset::Top => (-FRAC_PI_2, PITCH_LIMIT),
            Preset::Iso => (-FRAC_PI_4, 0.6155), // atan(1/√2)
        }
    }
}

fn finite_or(v: f64, d: f64) -> f64 {
    if v.is_finite() { v } else { d }
}

fn add(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(a: Vec3, k: f64) -> Vec3 {
    [a[0] * k, a[1] * k, a[2] * k]
}

fn length(a: Vec3) -> f64 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}

fn lerp3(a: Vec3, b: Vec3, t: f64) -> Vec3 {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

/// The shortest way from angle `a` to `b`.
fn angle_delta(a: f64, b: f64) -> f64 {
    let tau = std::f64::consts::TAU;
    let d = (b - a).rem_euclid(tau);
    if d > std::f64::consts::PI { d - tau } else { d }
}

/// Normalised lerp of two rotations along the shorter arc (good enough for a camera blend).
pub fn nlerp(a: Quat, b: Quat, t: f64) -> Quat {
    let dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    let b = if dot < 0.0 { [-b[0], -b[1], -b[2], -b[3]] } else { b };
    let q = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t, a[3] + (b[3] - a[3]) * t];
    let n = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if n.is_finite() && n > 1e-12 { [q[0] / n, q[1] / n, q[2] / n, q[3] / n] } else { b }
}

fn rotate(q: Quat, v: Vec3) -> Vec3 {
    Transform { translation: [0.0; 3], rotation: q, scale: [1.0; 3] }.apply(v)
}

impl OrbitView {
    /// Numbers a hostile or degenerate input cannot break: finite, distance and pitch in range.
    pub fn sanitized(mut self) -> OrbitView {
        let d = OrbitView::default();
        for t in &mut self.target {
            *t = finite_or(*t, 0.0).clamp(-1e7, 1e7);
        }
        self.distance = finite_or(self.distance, d.distance).clamp(MIN_DISTANCE, MAX_DISTANCE);
        self.yaw = finite_or(self.yaw, d.yaw).rem_euclid(std::f64::consts::TAU);
        self.pitch = finite_or(self.pitch, d.pitch).clamp(-PITCH_LIMIT, PITCH_LIMIT);
        self.fov_y = finite_or(self.fov_y, d.fov_y).clamp(5f64.to_radians(), 150f64.to_radians());
        self
    }

    /// The unit vector from the target to the eye.
    pub fn back(&self) -> Vec3 {
        let (cp, sp) = (det::cos(self.pitch), det::sin(self.pitch));
        [cp * det::cos(self.yaw), cp * det::sin(self.yaw), sp]
    }

    pub fn eye(&self) -> Vec3 {
        add(self.target, scale(self.back(), self.distance))
    }

    /// The view looking from `eye` at `target`.
    pub fn look(eye: Vec3, target: Vec3, fov_y: f64) -> OrbitView {
        let d = sub(eye, target);
        let distance = length(d);
        if !(distance.is_finite() && distance > 1e-9) {
            return OrbitView { target, fov_y, ..OrbitView::default() }.sanitized();
        }
        let pitch = det::asin((d[2] / distance).clamp(-1.0, 1.0));
        let yaw = det::atan2(d[1], d[0]);
        OrbitView { target, distance, yaw, pitch, fov_y }.sanitized()
    }

    /// The free view that matches a camera: same eye and direction, orbiting a point `distance`
    /// ahead of it.
    pub fn from_camera(cam: &FrameCamera, distance: f64) -> OrbitView {
        let eye = cam.transform.translation;
        let forward = rotate(cam.transform.rotation, [0.0, 0.0, -1.0]);
        let fov = match cam.projection {
            Projection::Perspective { fov_y } => fov_y,
            Projection::Orthographic { .. } => DEFAULT_FOV_DEG.to_radians(),
        };
        let distance = finite_or(distance, 10.0).clamp(MIN_DISTANCE, MAX_DISTANCE);
        OrbitView::look(eye, add(eye, scale(forward, distance)), fov)
    }

    pub fn camera(&self, clear_color: [f32; 4]) -> FrameCamera {
        let eye = self.eye();
        FrameCamera {
            transform: Transform { translation: eye, rotation: look_rotation(eye, self.target), scale: [1.0; 3] },
            projection: Projection::Perspective { fov_y: self.fov_y },
            near: (self.distance * 0.002).clamp(0.005, 1.0),
            far: (self.distance * 200.0).max(2000.0),
            clear_color,
            object: None,
        }
    }

    /// The camera's right and up directions in the scene.
    fn basis(&self) -> (Vec3, Vec3) {
        let q = look_rotation(self.eye(), self.target);
        (rotate(q, [1.0, 0.0, 0.0]), rotate(q, [0.0, 1.0, 0.0]))
    }

    /// Turns about the target: `dx`, `dy` in radians (drag right turns the view right).
    pub fn orbit(&mut self, dx: f64, dy: f64) {
        self.yaw -= finite_or(dx, 0.0);
        self.pitch = (self.pitch + finite_or(dy, 0.0)).clamp(-PITCH_LIMIT, PITCH_LIMIT);
        *self = self.sanitized();
    }

    /// Slides the target across the view by a fraction of the view's height.
    pub fn pan(&mut self, dx: f64, dy: f64) {
        let (right, up) = self.basis();
        let h = 2.0 * self.distance * det::tan(self.fov_y / 2.0);
        let m = add(scale(right, -finite_or(dx, 0.0) * h), scale(up, finite_or(dy, 0.0) * h));
        self.target = add(self.target, m);
        *self = self.sanitized();
    }

    /// Moves closer (`factor` < 1) or farther.
    pub fn zoom(&mut self, factor: f64) {
        let f = finite_or(factor, 1.0).clamp(0.01, 100.0);
        self.distance *= f;
        *self = self.sanitized();
    }

    /// Flies: `forward`, `right`, `up` in metres (forward along the view, up along world +Z).
    pub fn fly(&mut self, forward: f64, right: f64, up: f64) {
        let back = self.back();
        let (r, _) = self.basis();
        let m = add(add(scale(back, -finite_or(forward, 0.0)), scale(r, finite_or(right, 0.0))), [0.0, 0.0, finite_or(up, 0.0)]);
        self.target = add(self.target, m);
        *self = self.sanitized();
    }

    /// One step of a smooth move toward `goal`; returns whether it arrived.
    pub fn approach(&mut self, goal: &OrbitView, dt: f64) -> bool {
        let k = 1.0 - det::exp(-SETTLE_RATE * finite_or(dt, 0.0).clamp(0.0, 1.0));
        self.target = lerp3(self.target, goal.target, k);
        let ratio = goal.distance / self.distance.max(MIN_DISTANCE);
        self.distance *= det::powf(ratio.max(1e-9), k);
        self.yaw += angle_delta(self.yaw, goal.yaw) * k;
        self.pitch += (goal.pitch - self.pitch) * k;
        self.fov_y += (goal.fov_y - self.fov_y) * k;
        let close = length(sub(self.target, goal.target)) < 1e-4 * goal.distance.max(1.0)
            && (self.distance / goal.distance.max(MIN_DISTANCE) - 1.0).abs() < 1e-4
            && angle_delta(self.yaw, goal.yaw).abs() < 1e-4
            && (self.pitch - goal.pitch).abs() < 1e-4
            && (self.fov_y - goal.fov_y).abs() < 1e-4;
        if close {
            *self = *goal;
        }
        *self = self.sanitized();
        close
    }

    /// A view that shows a sphere at `center` of `radius` whole, from this view's direction.
    pub fn framing(&self, center: Vec3, radius: f64) -> OrbitView {
        let r = finite_or(radius, 1.0).max(0.05);
        let half = (self.fov_y / 2.0).max(0.05);
        OrbitView { target: center, distance: r / det::sin(half) * 1.15, ..*self }.sanitized()
    }

    pub fn with_preset(&self, p: Preset) -> OrbitView {
        let (yaw, pitch) = p.angles();
        OrbitView { yaw, pitch, ..*self }.sanitized()
    }

    pub fn from_bookmark(b: &CameraBookmark, fov_y: f64) -> OrbitView {
        let fov = if b.fov_deg > 1.0 && b.fov_deg < 170.0 { b.fov_deg.to_radians() } else { fov_y };
        OrbitView::look(b.eye, b.target, fov)
    }

    /// This view as a bookmark named `name` (the round trip of [`OrbitView::from_bookmark`]).
    pub fn to_bookmark(&self, name: &str) -> CameraBookmark {
        CameraBookmark { name: name.to_owned(), title: String::new(), eye: self.eye(), target: self.target, fov_deg: self.fov_y.to_degrees() }
    }
}

/// What the view is seen through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "object", rename_all = "snake_case")]
pub enum ViewSource {
    /// The player's free camera.
    Free,
    /// One of the scene's cameras.
    Game(ObjectId),
}

/// A scene camera the player can switch to.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GameCamera {
    pub object: ObjectId,
    pub name: String,
    pub priority: i32,
}

/// The scene's cameras, the one that draws first (game-core's [`game_core::active_camera`]), then
/// by priority. Cameras on inactive objects (or under inactive parents) are left out.
pub fn game_cameras(scene: &Scene) -> Vec<GameCamera> {
    game_core::cameras_by_priority(scene)
        .into_iter()
        .rev()
        .map(|(id, c)| GameCamera { object: id, name: scene.get(id).map_or_else(String::new, |o| o.name.clone()), priority: c.priority })
        .collect()
}

/// One of the scene's cameras as the frame's camera.
pub fn game_camera(scene: &Scene, id: ObjectId) -> Option<FrameCamera> {
    let o = scene.get(id)?;
    let Some(Component::Camera(cam)) = o.component("camera") else { return None };
    let t = scene.world_transform(id).ok()?;
    Some(FrameCamera {
        transform: Transform { scale: [1.0; 3], ..t },
        projection: cam.projection,
        near: cam.near,
        far: cam.far,
        clear_color: cam.clear_color,
        object: Some(id),
    })
}

/// What one mode remembers of its view when the player switches away.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SavedView {
    pub orbit: OrbitView,
    pub source: ViewSource,
}

/// Decides the camera: the free camera or a game camera, smooth moves and blends, following an
/// object, and each mode's last view.
#[derive(Debug, Clone)]
pub struct ViewDirector {
    pub source: ViewSource,
    pub orbit: OrbitView,
    /// Where a programmatic move (preset, focus, bookmark) is heading.
    pub goal: Option<OrbitView>,
    /// The free camera may be moved by the person playing (the scene can lock it).
    pub free_allowed: bool,
    /// The object the free camera follows, and where it was last frame.
    pub follow: Option<(ObjectId, Vec3)>,
    /// Metres per second when flying.
    pub fly_speed: f64,
    /// The camera shown last frame and the blend from it to the current source.
    shown: Option<FrameCamera>,
    blend: Option<(FrameCamera, f64)>,
    /// Each mode's view, by scene name.
    saved: BTreeMap<String, SavedView>,
}

impl Default for ViewDirector {
    fn default() -> Self {
        ViewDirector {
            source: ViewSource::Free,
            orbit: OrbitView::default(),
            goal: None,
            free_allowed: true,
            follow: None,
            fly_speed: 4.0,
            shown: None,
            blend: None,
            saved: BTreeMap::new(),
        }
    }
}

impl ViewDirector {
    /// Starts a blend from what is on screen now (after a change of source or a jump).
    fn start_blend(&mut self) {
        if let Some(s) = self.shown.clone() {
            self.blend = Some((s, 0.0));
        }
    }

    /// Switches to the free camera (keeping the view where it is, so nothing jumps).
    pub fn use_free(&mut self) {
        if self.source != ViewSource::Free {
            if let Some(s) = &self.shown {
                self.orbit = OrbitView::from_camera(s, self.orbit.distance);
            }
            self.source = ViewSource::Free;
            self.goal = None;
        }
    }

    /// Switches to a game camera, blending.
    pub fn use_game(&mut self, id: ObjectId) {
        if self.source != ViewSource::Game(id) {
            self.start_blend();
            self.source = ViewSource::Game(id);
            self.goal = None;
        }
    }

    /// Moves the free camera smoothly to `goal` (and switches to it).
    pub fn go_to(&mut self, goal: OrbitView) {
        if self.source != ViewSource::Free {
            self.start_blend();
            self.source = ViewSource::Free;
            self.orbit = goal.sanitized();
            self.goal = None;
        } else {
            self.goal = Some(goal.sanitized());
        }
    }

    /// Jumps without a transition (a mode's first view, tests).
    pub fn jump(&mut self, source: ViewSource, orbit: OrbitView) {
        self.source = source;
        self.orbit = orbit.sanitized();
        self.goal = None;
        self.blend = None;
    }

    /// Cycles free → each game camera (priority order) → free.
    pub fn cycle(&mut self, cameras: &[GameCamera]) {
        let next = match self.source {
            ViewSource::Free => cameras.first().map(|c| c.object),
            ViewSource::Game(id) => {
                let i = cameras.iter().position(|c| c.object == id);
                i.and_then(|i| cameras.get(i + 1)).map(|c| c.object)
            }
        };
        match next {
            Some(id) => self.use_game(id),
            None if self.free_allowed => {
                if let Some(s) = &self.shown {
                    self.orbit = OrbitView::from_camera(s, self.orbit.distance);
                }
                self.source = ViewSource::Free;
                self.goal = None;
            }
            None => {
                if let Some(c) = cameras.first() {
                    self.use_game(c.object);
                }
            }
        }
    }

    /// A direct gesture on the free camera (orbit, pan, zoom, fly): cancels a smooth move and,
    /// from a game camera, takes over from where it is. Returns false when the scene locks it.
    pub fn gesture(&mut self) -> bool {
        if !self.free_allowed {
            return false;
        }
        self.use_free();
        self.goal = None;
        true
    }

    /// Remembers this mode's view under `scene`.
    pub fn save(&mut self, scene: &str) {
        if self.saved.len() < 256 || self.saved.contains_key(scene) {
            self.saved.insert(scene.to_owned(), SavedView { orbit: self.orbit, source: self.source });
        }
    }

    pub fn saved(&self, scene: &str) -> Option<SavedView> {
        self.saved.get(scene).copied()
    }

    /// Per frame: settles smooth moves, follows the followed object, and returns the camera to
    /// draw with. `scene_camera` is a game camera by id; `clear` the colour for the free camera.
    pub fn update(&mut self, dt: f64, scene: &Scene, clear: [f32; 4]) -> FrameCamera {
        let dt = finite_or(dt, 0.0).clamp(0.0, 0.5);
        if let Some((id, last)) = self.follow {
            match scene.world_transform(id) {
                Ok(t) => {
                    let moved = sub(t.translation, last);
                    self.orbit.target = add(self.orbit.target, moved);
                    if let Some(g) = &mut self.goal {
                        g.target = add(g.target, moved);
                    }
                    self.follow = Some((id, t.translation));
                }
                Err(_) => self.follow = None,
            }
        }
        if let Some(g) = self.goal
            && self.orbit.approach(&g, dt)
        {
            self.goal = None;
        }
        let target = match self.source {
            ViewSource::Free => self.orbit.camera(clear),
            ViewSource::Game(id) => match game_camera(scene, id) {
                Some(c) => c,
                None => {
                    // The camera went away (despawned, scene changed): back to the free view.
                    self.source = ViewSource::Free;
                    self.orbit.camera(clear)
                }
            },
        };
        let shown = match &mut self.blend {
            Some((from, t)) => {
                *t += dt / BLEND_SECONDS;
                if *t >= 1.0 {
                    self.blend = None;
                    target
                } else {
                    let s = *t * *t * (3.0 - 2.0 * *t);
                    blend_cameras(from, &target, s)
                }
            }
            None => target,
        };
        self.shown = Some(shown.clone());
        shown
    }

    /// The camera shown last frame.
    pub fn shown(&self) -> Option<&FrameCamera> {
        self.shown.as_ref()
    }
}

/// A camera part way from `a` to `b`.
pub fn blend_cameras(a: &FrameCamera, b: &FrameCamera, t: f64) -> FrameCamera {
    let projection = match (a.projection, b.projection) {
        (Projection::Perspective { fov_y: x }, Projection::Perspective { fov_y: y }) => Projection::Perspective { fov_y: x + (y - x) * t },
        _ => b.projection,
    };
    FrameCamera {
        transform: Transform {
            translation: lerp3(a.transform.translation, b.transform.translation, t),
            rotation: nlerp(a.transform.rotation, b.transform.rotation, t),
            scale: [1.0; 3],
        },
        projection,
        near: a.near.min(b.near),
        far: a.far.max(b.far),
        clear_color: b.clear_color,
        object: b.object,
    }
}
