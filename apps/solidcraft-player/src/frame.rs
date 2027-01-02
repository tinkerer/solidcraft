//! What to draw this frame, worked out from the scene without a GPU: the camera, every baked part
//! with its world transform and colour, and the light. Renderers turn it into draw calls; tests
//! check it headless.
//!
//! Conventions (the same as `crates/game-render`): world +Z is up, metres; a camera looks along
//! its local −Z with +Y up on screen; a light shines along its local −Z; matrices are
//! column-major `[f32; 16]`; clip-space depth is 0..1.
use std::collections::HashMap;

use game_core::{Component, LightKind, MAX_DEPTH, ObjectId, Projection, Quat, Scene, Transform, Vec3};

use crate::bundle::Bundle;

pub type Mat4 = [f32; 16];

/// One baked part to draw.
#[derive(Debug, Clone, PartialEq)]
pub struct Draw {
    pub object: ObjectId,
    /// The bundle's key for the baked model ([`Bundle::model_key`]).
    pub model: String,
    /// The part's index in the baked model.
    pub part: usize,
    /// The part in scene space (object world transform, then the part's own transform).
    pub transform: Transform,
    pub color: [f32; 4],
}

/// The camera the frame is seen through.
#[derive(Debug, Clone, PartialEq)]
pub struct FrameCamera {
    /// The camera's world transform (scale ignored).
    pub transform: Transform,
    pub projection: Projection,
    pub near: f64,
    pub far: f64,
    pub clear_color: [f32; 4],
    /// The scene's object it came from; `None`: placed by the player to frame the scene.
    pub object: Option<ObjectId>,
}

/// A directional light: the direction it shines and its colour scaled by intensity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameLight {
    pub direction: [f32; 3],
    pub color: [f32; 3],
}

#[derive(Debug, Clone, PartialEq)]
pub struct FrameScene {
    pub camera: FrameCamera,
    pub draws: Vec<Draw>,
    pub light: FrameLight,
    pub ambient: [f32; 3],
    /// Designs that objects name but the bundle has not baked (drawn as nothing).
    pub missing_models: Vec<String>,
}

/// Lux that counts as "full" light in the flat renderer (the game renderer does real exposure).
const FULL_LUX: f32 = 10_000.0;

impl FrameScene {
    /// The scene as it is now.
    pub fn extract(scene: &Scene, bundle: &Bundle) -> FrameScene {
        let world = world_transforms(scene);
        let mut draws = Vec::new();
        let mut missing: Vec<String> = Vec::new();
        let mut cameras: Vec<(i32, ObjectId, &game_core::Camera)> = Vec::new();
        let mut light: Option<FrameLight> = None;
        for o in &scene.objects {
            let Some(&(t, true)) = world.get(&o.id) else { continue };
            let color = params_color(o).unwrap_or_else(|| object_color(o));
            for c in &o.components {
                match c {
                    Component::CadModel(cad) => {
                        let Some(key) = bundle.model_key(&cad.design) else {
                            if !missing.contains(&cad.design) {
                                missing.push(cad.design.clone());
                            }
                            continue;
                        };
                        for (i, part) in bundle.parts_for(cad) {
                            draws.push(Draw { object: o.id, model: key.to_owned(), part: i, transform: t.mul(&part.transform), color });
                        }
                    }
                    Component::Camera(cam) => cameras.push((cam.priority, o.id, cam)),
                    Component::Light(l) if l.kind == LightKind::Directional && light.is_none() => {
                        let d = game_core_rotate(t.rotation, [0.0, 0.0, -1.0]);
                        let k = (l.intensity / FULL_LUX).clamp(0.0, 2.0);
                        light = Some(FrameLight { direction: normalized_f32(d), color: l.color.map(|c| c * k) });
                    }
                    _ => {}
                }
            }
        }
        // Highest priority wins; among equals, the first in the scene.
        let best = cameras.iter().enumerate().max_by_key(|(i, (p, _, _))| (*p, std::cmp::Reverse(*i))).map(|(_, c)| *c);
        let camera = match best {
            Some((_, id, cam)) => FrameCamera {
                transform: world.get(&id).map_or(Transform::IDENTITY, |w| w.0),
                projection: cam.projection,
                near: cam.near,
                far: cam.far,
                clear_color: cam.clear_color,
                object: Some(id),
            },
            None => framing_camera(&draws),
        };
        let light = light.unwrap_or(FrameLight { direction: normalized_f32([0.35, 0.5, -0.8]), color: [1.0, 1.0, 1.0] });
        FrameScene { camera, draws, light, ambient: scene.settings.ambient, missing_models: missing }
    }
}

/// Every object's world transform and whether it and all its parents are active.
pub fn world_transforms(scene: &Scene) -> HashMap<ObjectId, (Transform, bool)> {
    let index: HashMap<ObjectId, usize> = scene.objects.iter().enumerate().map(|(i, o)| (o.id, i)).collect();
    let mut out: HashMap<ObjectId, (Transform, bool)> = HashMap::with_capacity(scene.objects.len());
    for o in &scene.objects {
        if out.contains_key(&o.id) {
            continue;
        }
        // Walk up to a known ancestor (or the root), then fold back down.
        let mut chain = vec![o.id];
        let mut at = o.parent;
        let mut base = (Transform::IDENTITY, true);
        while let Some(p) = at {
            if let Some(known) = out.get(&p) {
                base = *known;
                break;
            }
            if chain.len() > MAX_DEPTH || chain.contains(&p) {
                break;
            }
            let Some(&i) = index.get(&p) else { break };
            chain.push(p);
            at = scene.objects.get(i).and_then(|o| o.parent);
        }
        let mut acc = base;
        for id in chain.into_iter().rev() {
            let Some(obj) = index.get(&id).and_then(|&i| scene.objects.get(i)) else { continue };
            acc = (acc.0.mul(&obj.transform), acc.1 && obj.active);
            out.insert(id, acc);
        }
    }
    out
}

/// The object's colour: a `material` component whose id is `#rrggbb` gives it exactly; another
/// id gives a stable colour from the id; no material, a light grey. (The material engine,
/// `crates/game-material`, replaces this in the game renderer.)
pub fn object_color(o: &game_core::GameObject) -> [f32; 4] {
    match o.component("material") {
        Some(Component::Material(m)) => parse_hex(&m.id).unwrap_or_else(|| palette(&m.id)),
        _ => [0.78, 0.79, 0.81, 1.0],
    }
}

/// Moves the draws of objects with joints (a `joints` component) to where their joints put each
/// baked part ([`game_core::Joints::part_transforms`]). Hosts call it on an extracted frame.
pub fn pose_joints(scene: &Scene, bundle: &Bundle, draws: &mut [Draw]) {
    let jointed: std::collections::HashSet<ObjectId> =
        scene.objects.iter().filter(|o| o.component(game_core::joint::JOINTS_KIND).is_some()).map(|o| o.id).collect();
    if jointed.is_empty() {
        return;
    }
    let world = world_transforms(scene);
    let mut placed: HashMap<(ObjectId, String), Option<std::collections::BTreeMap<String, Transform>>> = HashMap::new();
    for d in draws.iter_mut().filter(|d| jointed.contains(&d.object)) {
        let Some(&(t, _)) = world.get(&d.object) else { continue };
        let Some(model) = bundle.models().find(|(k, _)| *k == d.model).map(|(_, m)| m) else { continue };
        let parts = placed.entry((d.object, d.model.clone())).or_insert_with(|| {
            let joints = scene.get(d.object).and_then(|o| game_core::Joints::read(o).ok().flatten())?;
            Some(joints.part_transforms(model))
        });
        let Some(parts) = parts else { continue };
        if let Some(at) = model.parts.get(d.part).and_then(|p| parts.get(&p.path)) {
            d.transform = t.mul(at);
        }
    }
}

/// The `base_color` an animation's material track wrote (`material_params`), if any.
pub fn params_color(o: &game_core::GameObject) -> Option<[f32; 4]> {
    let Some(Component::Custom { data, .. }) = o.component(game_core::animation::MATERIAL_PARAMS_KIND) else { return None };
    let v = data.get("base_color")?.as_array()?;
    let c = |i: usize, d: f64| v.get(i).and_then(serde_json::Value::as_f64).filter(|x| x.is_finite()).unwrap_or(d).clamp(0.0, 1.0) as f32;
    (v.len() >= 3).then(|| [c(0, 0.0), c(1, 0.0), c(2, 0.0), c(3, 1.0)])
}

pub fn parse_hex(s: &str) -> Option<[f32; 4]> {
    let h = s.strip_prefix('#')?;
    if h.len() != 6 || !h.is_ascii() {
        return None;
    }
    let c = |i: usize| u8::from_str_radix(h.get(i..i + 2)?, 16).ok().map(|v| f32::from(v) / 255.0);
    Some([c(0)?, c(2)?, c(4)?, 1.0])
}

fn palette(id: &str) -> [f32; 4] {
    const COLORS: [[f32; 4]; 8] = [
        [0.86, 0.50, 0.23, 1.0],
        [0.29, 0.56, 0.85, 1.0],
        [0.42, 0.72, 0.38, 1.0],
        [0.84, 0.33, 0.35, 1.0],
        [0.62, 0.47, 0.80, 1.0],
        [0.90, 0.76, 0.30, 1.0],
        [0.35, 0.70, 0.70, 1.0],
        [0.60, 0.62, 0.66, 1.0],
    ];
    // FNV-1a: stable across platforms and runs.
    let h = id.bytes().fold(0x811c_9dc5u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193));
    COLORS[(h % COLORS.len() as u32) as usize]
}

/// A camera that frames everything drawn, from the front and above.
fn framing_camera(draws: &[Draw]) -> FrameCamera {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for d in draws {
        for k in 0..3 {
            lo[k] = lo[k].min(d.transform.translation[k]);
            hi[k] = hi[k].max(d.transform.translation[k]);
        }
    }
    let (center, radius) = if lo[0].is_finite() {
        let c = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0, (lo[2] + hi[2]) / 2.0];
        let d = [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]];
        let r = dot(d, d).sqrt() / 2.0;
        (c, r.max(1.0))
    } else {
        ([0.0; 3], 1.0)
    };
    let eye = [center[0], center[1] - 3.0 * radius, center[2] + 2.0 * radius];
    FrameCamera {
        transform: Transform { translation: eye, rotation: look_rotation(eye, center), scale: [1.0; 3] },
        projection: Projection::Perspective { fov_y: 50f64.to_radians() },
        near: 0.05,
        far: 100.0 * radius.max(10.0),
        clear_color: game_core::Camera::default().clear_color,
        object: None,
    }
}

/// The rotation that points a camera at `eye` (looking along its −Z, +Y up) at `target`, with
/// world +Z up on screen. Looking straight up or down falls back to world +Y as up.
pub fn look_rotation(eye: Vec3, target: Vec3) -> Quat {
    let f = normalized([target[0] - eye[0], target[1] - eye[1], target[2] - eye[2]]);
    let mut right = cross(f, [0.0, 0.0, 1.0]);
    if dot(right, right) < 1e-12 {
        right = cross(f, [0.0, 1.0, 0.0]);
    }
    let right = normalized(right);
    let up = cross(right, f);
    let back = [-f[0], -f[1], -f[2]];
    quat_from_basis(right, up, back)
}

/// The quaternion whose rotation matrix has these columns.
fn quat_from_basis(x: Vec3, y: Vec3, z: Vec3) -> Quat {
    let (m00, m11, m22) = (x[0], y[1], z[2]);
    let trace = m00 + m11 + m22;
    let q = if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        [(y[2] - z[1]) / s, (z[0] - x[2]) / s, (x[1] - y[0]) / s, 0.25 * s]
    } else if m00 > m11 && m00 > m22 {
        let s = (1.0 + m00 - m11 - m22).sqrt() * 2.0;
        [0.25 * s, (y[0] + x[1]) / s, (z[0] + x[2]) / s, (y[2] - z[1]) / s]
    } else if m11 > m22 {
        let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
        [(y[0] + x[1]) / s, 0.25 * s, (z[1] + y[2]) / s, (z[0] - x[2]) / s]
    } else {
        let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
        [(z[0] + x[2]) / s, (z[1] + y[2]) / s, 0.25 * s, (x[1] - y[0]) / s]
    };
    let n = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if n.is_finite() && n > 1e-12 { [q[0] / n, q[1] / n, q[2] / n, q[3] / n] } else { [0.0, 0.0, 0.0, 1.0] }
}

impl FrameCamera {
    /// The view matrix: the inverse of the camera's rigid transform.
    pub fn view(&self) -> Mat4 {
        let q = self.transform.rotation;
        let conj = [-q[0], -q[1], -q[2], q[3]];
        let t = game_core_rotate(conj, self.transform.translation);
        Transform { translation: [-t[0], -t[1], -t[2]], rotation: conj, scale: [1.0; 3] }.to_matrix()
    }

    /// The projection for a `width / height` aspect, into wgpu's clip space (depth 0..1).
    pub fn projection(&self, aspect: f64) -> Mat4 {
        let aspect = if aspect.is_finite() && aspect > 1e-6 { aspect } else { 1.0 };
        let near = if self.near.is_finite() && self.near > 1e-6 { self.near } else { 0.05 };
        let far = if self.far.is_finite() && self.far > near * 1.001 { self.far } else { near * 10_000.0 };
        let m: [f64; 16] = match self.projection {
            Projection::Perspective { fov_y } => {
                let fov = if fov_y.is_finite() && fov_y > 1e-3 && fov_y < 3.1 { fov_y } else { 1.0 };
                let f = 1.0 / cad_geom::det::tan(fov / 2.0);
                let nf = near - far;
                [f / aspect, 0.0, 0.0, 0.0, 0.0, f, 0.0, 0.0, 0.0, 0.0, far / nf, -1.0, 0.0, 0.0, near * far / nf, 0.0]
            }
            Projection::Orthographic { half_height } => {
                let h = if half_height.is_finite() && half_height > 1e-6 { half_height } else { 1.0 };
                let w = h * aspect;
                let nf = near - far;
                [1.0 / w, 0.0, 0.0, 0.0, 0.0, 1.0 / h, 0.0, 0.0, 0.0, 0.0, 1.0 / nf, 0.0, 0.0, 0.0, near / nf, 1.0]
            }
        };
        m.map(|v| v as f32)
    }

    pub fn view_projection(&self, aspect: f64) -> Mat4 {
        mat4_mul(&self.projection(aspect), &self.view())
    }
}

/// `a * b`, column-major.
pub fn mat4_mul(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut c = [0.0f32; 16];
    for col in 0..4 {
        for row in 0..4 {
            c[col * 4 + row] = (0..4).map(|k| a[k * 4 + row] * b[col * 4 + k]).sum();
        }
    }
    c
}

/// `m * [p, 1]`, the clip-space point.
pub fn mat4_apply(m: &Mat4, p: [f32; 3]) -> [f32; 4] {
    let v = [p[0], p[1], p[2], 1.0];
    let mut out = [0.0f32; 4];
    for (row, o) in out.iter_mut().enumerate() {
        *o = (0..4).map(|k| m[k * 4 + row] * v[k]).sum();
    }
    out
}

/// The matrix that carries normals for a transform: rotation times inverse scale (columns).
pub fn normal_matrix(t: &Transform) -> [[f32; 3]; 3] {
    let inv = t.scale.map(|s| if s.abs() > 1e-12 && s.is_finite() { 1.0 / s } else { 0.0 });
    let m = Transform { translation: [0.0; 3], rotation: t.rotation, scale: inv }.to_matrix();
    [[m[0], m[1], m[2]], [m[4], m[5], m[6]], [m[8], m[9], m[10]]]
}

fn game_core_rotate(q: Quat, v: Vec3) -> Vec3 {
    Transform { translation: [0.0; 3], rotation: q, scale: [1.0; 3] }.apply(v)
}

fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn normalized(v: Vec3) -> Vec3 {
    let n = dot(v, v).sqrt();
    if n.is_finite() && n > 1e-12 { [v[0] / n, v[1] / n, v[2] / n] } else { [0.0, 0.0, -1.0] }
}

fn normalized_f32(v: Vec3) -> [f32; 3] {
    normalized(v).map(|x| x as f32)
}
