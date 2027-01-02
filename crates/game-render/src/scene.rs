//! What one frame draws ([`RenderScene`]) and how it is built from a game scene.
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use game_core::{BakedModel, Component, LightKind, ObjectId, Projection, Scene, Transform};

use crate::environment::EnvironmentMap;
use crate::math::{self, Mat4};
use crate::{RenderError, RenderMaterial, RenderMesh};

/// One object drawn: a mesh, a material and where it is. Instances that share a mesh `Arc`, a
/// material `Arc` and an index range are drawn together in one instanced draw call.
#[derive(Debug, Clone)]
pub struct DrawInstance {
    pub mesh: Arc<RenderMesh>,
    pub material: Arc<RenderMaterial>,
    /// World from mesh, column-major.
    pub transform: Mat4,
    /// Multiplies the material's base colour (team colours, hit flashes); white leaves it.
    pub tint: [f32; 4],
    /// A part of the mesh's indices (one CAD face or several); `None`: all of it.
    pub indices: Option<Range<u32>>,
    pub cast_shadows: bool,
    /// The game object it draws, for picking and debugging.
    pub object: Option<ObjectId>,
}

impl DrawInstance {
    pub fn new(mesh: Arc<RenderMesh>, material: Arc<RenderMaterial>, transform: Mat4) -> Self {
        DrawInstance { mesh, material, transform, tint: [1.0; 4], indices: None, cast_shadows: true, object: None }
    }
}

/// A camera: where it is, how it projects and where on the target it draws.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderCamera {
    /// World from camera (any scale is ignored). The camera looks along its local −Z with its
    /// local +Y up on screen ([`math::look_at`] makes one).
    pub transform: Mat4,
    pub projection: Projection,
    pub near: f32,
    pub far: f32,
    /// Cameras draw lowest priority first, so the highest is on top where viewports overlap.
    pub priority: i32,
    /// `[x, y, w, h]` in 0..1 of the target, from its top-left corner.
    pub viewport: [f32; 4],
    /// Linear RGBA behind the scene when the environment has no sky.
    pub clear_color: [f32; 4],
}

impl RenderCamera {
    /// A perspective camera at `eye` looking at `target` (world +Z up), over the whole target.
    pub fn looking_at(eye: [f32; 3], target: [f32; 3], fov_y: f32) -> Self {
        RenderCamera {
            transform: math::look_at(eye, target, [0.0, 0.0, 1.0]),
            projection: Projection::Perspective { fov_y: f64::from(fov_y) },
            near: 0.05,
            far: 5000.0,
            priority: 0,
            viewport: [0.0, 0.0, 1.0, 1.0],
            clear_color: [0.05, 0.06, 0.08, 1.0],
        }
    }

    /// The view and projection for a viewport of `width` × `height` pixels.
    pub fn view_proj(&self, width: f32, height: f32) -> Option<(Mat4, Mat4)> {
        let view = math::invert(&math::without_scale(&self.transform))?;
        let aspect = if height > 0.0 { width / height } else { 1.0 };
        let proj = match self.projection {
            Projection::Perspective { fov_y } => math::perspective(fov_y as f32, aspect, self.near, self.far),
            Projection::Orthographic { half_height } => math::orthographic(half_height as f32, aspect, self.near, self.far),
        };
        Some((view, proj))
    }

    pub fn position(&self) -> [f32; 3] {
        math::column3(&self.transform, 3)
    }
}

/// A light. Directions are the way the light travels (a directional light shining down has
/// direction `[0, 0, -1]`).
#[derive(Debug, Clone, PartialEq)]
pub struct RenderLight {
    pub kind: LightKind,
    pub position: [f32; 3],
    pub direction: [f32; 3],
    /// Linear RGB.
    pub color: [f32; 3],
    /// Lux for directional lights, lumens for point and spot lights (as `game_core::Light`).
    pub intensity: f32,
    /// Metres; the light fades smoothly to nothing there.
    pub range: f32,
    /// Half-angle of a spot light's cone, radians.
    pub spot_angle: f32,
    /// Only the first directional light that casts shadows gets the shadow map.
    pub shadows: bool,
}

impl RenderLight {
    /// A sun shining along `direction` with `lux`.
    pub fn directional(direction: [f32; 3], lux: f32) -> Self {
        RenderLight {
            kind: LightKind::Directional,
            position: [0.0; 3],
            direction: math::unit3(direction, [0.0, 0.0, -1.0]),
            color: [1.0; 3],
            intensity: lux,
            range: 0.0,
            spot_angle: 0.0,
            shadows: true,
        }
    }

    pub fn point(position: [f32; 3], lumens: f32, range: f32) -> Self {
        RenderLight {
            kind: LightKind::Point,
            position,
            direction: [0.0, 0.0, -1.0],
            color: [1.0; 3],
            intensity: lumens,
            range,
            spot_angle: 0.0,
            shadows: false,
        }
    }

    pub fn spot(position: [f32; 3], direction: [f32; 3], lumens: f32, range: f32, spot_angle: f32) -> Self {
        RenderLight {
            kind: LightKind::Spot,
            position,
            direction: math::unit3(direction, [0.0, 0.0, -1.0]),
            color: [1.0; 3],
            intensity: lumens,
            range,
            spot_angle,
            shadows: false,
        }
    }
}

/// A gradient sky with the sun drawn where the first directional light comes from.
#[derive(Debug, Clone, PartialEq)]
pub struct Sky {
    pub zenith: [f32; 3],
    pub horizon: [f32; 3],
    pub ground: [f32; 3],
    /// Angular radius of the sun disc, radians (0: none).
    pub sun_radius: f32,
}

impl Default for Sky {
    fn default() -> Self {
        Sky { zenith: [0.18, 0.36, 0.75], horizon: [0.62, 0.74, 0.88], ground: [0.22, 0.21, 0.2], sun_radius: 0.02 }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Fog {
    /// Linear RGB.
    pub color: [f32; 3],
    /// Per metre: about `3 / density` metres in, the fog hides the scene.
    pub density: f32,
}

/// How lit colours become displayable ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tonemap {
    /// Clamped to 0..1 (exact, for tests and flat art).
    Clamp,
    /// `1 − e^(−1.5x)`: highlights roll off instead of clipping.
    #[default]
    Exponential,
}

/// Light that is not from a light: ambient, sky, fog and exposure.
#[derive(Debug, Clone, PartialEq)]
pub struct Environment {
    /// Ambient light from above and from below (linear, after exposure); normals between blend.
    pub ambient_sky: [f32; 3],
    pub ambient_ground: [f32; 3],
    /// `None`: each camera clears to its own colour.
    pub sky: Option<Sky>,
    pub fog: Option<Fog>,
    /// Multiplies light intensities (lux, lumens) into display values. The default makes a
    /// 10 000 lux sun light a white matte surface facing it to 1.0.
    pub exposure: f32,
    pub tonemap: Tonemap,
    /// The directional shadow map covers at most this many metres (around the first camera
    /// when the casters spread wider).
    pub shadow_distance: f32,
    /// An HDR environment that lights the scene in place of the ambient hemisphere (diffuse
    /// irradiance and prefiltered reflections). `None`: the hemisphere.
    pub map: Option<Arc<EnvironmentMap>>,
    /// Multiplies the environment's radiance (display-linear, like ambient light).
    pub map_intensity: f32,
    /// Turns the environment about world +Z, radians.
    pub map_rotation: f32,
    /// Draws the environment as the sky, behind everything (otherwise the sky or clear colour).
    pub map_as_sky: bool,
    /// Blurs that sky: 0 sharp to 1 as blurred as the roughest reflection.
    pub sky_blur: f32,
    pub bloom: Bloom,
}

/// Bright parts of the frame bleed light around them (emissive lamps, sun glints). Needs float
/// render targets; where the device has none, the frame is drawn without it.
#[derive(Debug, Clone, PartialEq)]
pub struct Bloom {
    pub enabled: bool,
    /// Linear brightness (before tone mapping) where bloom starts.
    pub threshold: f32,
    /// Width of the soft ramp around the threshold (0: a hard cut).
    pub knee: f32,
    /// How much of the blurred light is added back (0..8).
    pub intensity: f32,
    /// How far it spreads, 0..1 of the largest blur the frame allows.
    pub radius: f32,
}

impl Default for Bloom {
    fn default() -> Self {
        Bloom { enabled: false, threshold: 1.2, knee: 0.4, intensity: 0.6, radius: 1.0 }
    }
}

/// The exposure under which 10 000 lux on a white matte surface gives 1.0.
pub const DAYLIGHT_EXPOSURE: f32 = std::f32::consts::PI / 10_000.0;

impl Default for Environment {
    fn default() -> Self {
        Environment {
            ambient_sky: [0.2, 0.2, 0.22],
            ambient_ground: [0.1, 0.1, 0.11],
            sky: Some(Sky::default()),
            fog: None,
            exposure: DAYLIGHT_EXPOSURE,
            tonemap: Tonemap::Exponential,
            shadow_distance: 150.0,
            map: None,
            map_intensity: 1.0,
            map_rotation: 0.0,
            map_as_sky: true,
            sky_blur: 0.0,
            bloom: Bloom::default(),
        }
    }
}

/// Everything one frame draws.
#[derive(Debug, Clone, Default)]
pub struct RenderScene {
    pub instances: Vec<DrawInstance>,
    pub cameras: Vec<RenderCamera>,
    pub lights: Vec<RenderLight>,
    pub environment: Environment,
    /// Seconds of game time, for custom shaders.
    pub time: f32,
}

/// A baked part, ready to draw.
#[derive(Debug, Clone)]
struct PreparedPart {
    path: String,
    transform: Transform,
    mesh: Arc<RenderMesh>,
    cad_material: Option<String>,
}

/// Meshes and materials a game scene's objects refer to: baked designs by their path in the game
/// (`models/tank.sc`) and materials by id. Built once; [`build_render_scene`] then makes each
/// frame's [`RenderScene`] cheaply (the meshes are shared, not copied).
#[derive(Debug, Clone, Default)]
pub struct SceneAssets {
    models: HashMap<String, Vec<PreparedPart>>,
    materials: HashMap<String, Arc<RenderMaterial>>,
    environments: HashMap<String, Arc<EnvironmentMap>>,
    /// For objects with no material (grey when unset).
    pub default_material: Option<Arc<RenderMaterial>>,
    /// The glass parts with a CAD glass material and no material of their own are drawn with.
    glass: std::sync::OnceLock<Arc<RenderMaterial>>,
}

impl SceneAssets {
    pub fn new() -> Self {
        SceneAssets::default()
    }

    /// Adds (or replaces) a baked design under the path objects name it by.
    pub fn add_model(&mut self, design: &str, model: &BakedModel) -> Result<(), RenderError> {
        model.validate().map_err(|e| RenderError::Mesh(e.to_string()))?;
        let mut parts = Vec::with_capacity(model.parts.len());
        for p in &model.parts {
            parts.push(PreparedPart {
                path: p.path.clone(),
                transform: p.transform,
                mesh: Arc::new(RenderMesh::from_baked(&p.mesh)?),
                cad_material: p.cad_material.clone(),
            });
        }
        self.models.insert(design.to_owned(), parts);
        Ok(())
    }

    /// Adds a mesh as a one-part design (primitives, generated terrain).
    pub fn add_mesh(&mut self, design: &str, mesh: Arc<RenderMesh>) {
        self.models.insert(design.to_owned(), vec![PreparedPart { path: String::new(), transform: Transform::IDENTITY, mesh, cad_material: None }]);
    }

    /// Adds (or replaces) a material by id. A CAD material name can be an id too: a part with
    /// no material component uses the material named as its CAD material.
    pub fn add_material(&mut self, id: &str, material: Arc<RenderMaterial>) {
        self.materials.insert(id.to_owned(), material);
    }

    pub fn material(&self, id: &str) -> Option<&Arc<RenderMaterial>> {
        self.materials.get(id)
    }

    pub fn has_model(&self, design: &str) -> bool {
        self.models.contains_key(design)
    }

    /// Adds (or replaces) an environment map under the path scene settings name it by
    /// (`textures/studio.hdr`).
    pub fn add_environment(&mut self, path: &str, map: Arc<EnvironmentMap>) {
        self.environments.insert(path.to_owned(), map);
    }

    pub fn environment(&self, path: &str) -> Option<&Arc<EnvironmentMap>> {
        self.environments.get(path)
    }

    /// The built-in glass ([`RenderMaterial::glass`]), one `Arc` so its GPU copy is kept.
    pub fn glass(&self) -> Arc<RenderMaterial> {
        self.glass.get_or_init(|| Arc::new(RenderMaterial::glass())).clone()
    }
}

/// The frame for `scene`: every active object's CAD model as instances, its cameras and lights,
/// and the scene's ambient light. Objects whose design or material is missing are reported in the
/// returned warnings (and drawn with the default material when only the material is missing).
pub fn build_render_scene(scene: &Scene, assets: &SceneAssets, time: f32) -> (RenderScene, Vec<String>) {
    let mut out = RenderScene { time, ..RenderScene::default() };
    let mut warnings = Vec::new();
    let settings = &scene.settings;
    let a = settings.ambient;
    out.environment.ambient_sky = a;
    out.environment.ambient_ground = a.map(|v| v * 0.5);
    if let Some(path) = settings.environment.as_deref().filter(|p| !p.is_empty()) {
        match assets.environments.get(path) {
            Some(map) => out.environment.map = Some(map.clone()),
            None => warnings.push(format!("the environment map {path:?} is not loaded; lit by the ambient hemisphere")),
        }
    }
    let finite = |v: f32, d: f32| if v.is_finite() { v } else { d };
    out.environment.map_intensity = finite(settings.environment_intensity, 1.0).clamp(0.0, 1000.0);
    out.environment.map_rotation = finite(settings.environment_rotation, 0.0);
    out.environment.map_as_sky = settings.environment_background;
    out.environment.sky_blur = finite(settings.environment_blur, 0.0).clamp(0.0, 1.0);
    let b = &settings.bloom;
    out.environment.bloom = Bloom { enabled: b.enabled, threshold: b.threshold, knee: b.knee, intensity: b.intensity, radius: b.radius };
    let default_material = assets.default_material.clone().unwrap_or_else(|| Arc::new(RenderMaterial::default()));
    let worlds = world_transforms(scene);
    for (index, object) in scene.objects.iter().enumerate() {
        let Some(Some(world)) = worlds.get(index) else { continue };
        let material_ref = object.components.iter().find_map(|c| if let Component::Material(m) = c { Some(m) } else { None });
        for component in &object.components {
            match component {
                Component::CadModel(cad) => {
                    let Some(parts) = assets.models.get(&cad.design) else {
                        warnings.push(format!("{}: the design {:?} is not baked", object.name, cad.design));
                        continue;
                    };
                    for part in parts {
                        let wanted = cad.part.is_empty()
                            || part.path == cad.part
                            || part.path.strip_prefix(cad.part.as_str()).is_some_and(|rest| rest.starts_with('/'));
                        if !wanted {
                            continue;
                        }
                        let transform = world.mul(&part.transform).to_matrix();
                        let material = match material_ref {
                            Some(m) => assets.materials.get(&m.id).cloned().unwrap_or_else(|| {
                                warnings.push(format!("{}: no material {:?}", object.name, m.id));
                                default_material.clone()
                            }),
                            None => match part.cad_material.as_deref() {
                                Some(n) => match assets.materials.get(n) {
                                    Some(m) => m.clone(),
                                    None if RenderMaterial::is_glass_name(n) => assets.glass(),
                                    None => default_material.clone(),
                                },
                                None => default_material.clone(),
                            },
                        };
                        let overrides: Vec<(Range<u32>, Arc<RenderMaterial>)> = material_ref
                            .map(|m| {
                                m.face_overrides
                                    .iter()
                                    .filter_map(|(face, id)| Some((part.mesh.face(face)?, assets.materials.get(id)?.clone())))
                                    .collect()
                            })
                            .unwrap_or_default();
                        push_with_overrides(&mut out.instances, &part.mesh, material, overrides, transform, object.id);
                    }
                }
                Component::Camera(camera) => {
                    let [x, y, w, h] = camera.viewport.map(|v| v as f32);
                    out.cameras.push(RenderCamera {
                        transform: Transform { scale: [1.0; 3], ..*world }.to_matrix(),
                        projection: camera.projection,
                        near: camera.near as f32,
                        far: camera.far as f32,
                        priority: camera.priority,
                        viewport: [x, y, w, h],
                        clear_color: camera.clear_color,
                    });
                }
                Component::Light(light) => {
                    let m = world.to_matrix();
                    out.lights.push(RenderLight {
                        kind: light.kind,
                        position: math::column3(&m, 3),
                        direction: math::unit3(math::scale3(math::column3(&m, 2), -1.0), [0.0, 0.0, -1.0]),
                        color: light.color,
                        intensity: light.intensity,
                        range: light.range as f32,
                        spot_angle: light.spot_angle as f32,
                        shadows: light.shadows,
                    });
                }
                _ => {}
            }
        }
    }
    (out, warnings)
}

/// Instances for one part: the whole mesh in `material`, or, with face overrides, one instance per
/// run of faces that share a material.
fn push_with_overrides(
    out: &mut Vec<DrawInstance>,
    mesh: &Arc<RenderMesh>,
    material: Arc<RenderMaterial>,
    overrides: Vec<(Range<u32>, Arc<RenderMaterial>)>,
    transform: Mat4,
    object: ObjectId,
) {
    let make = |material: Arc<RenderMaterial>, indices: Option<Range<u32>>| DrawInstance {
        mesh: mesh.clone(),
        material,
        transform,
        tint: [1.0; 4],
        indices,
        cast_shadows: true,
        object: Some(object),
    };
    if overrides.is_empty() || mesh.faces.is_empty() {
        out.push(make(material, None));
        return;
    }
    // Faces are contiguous and in order: walk them, merging neighbours with the same material.
    let mut run: Option<(Arc<RenderMaterial>, Range<u32>)> = None;
    for (_, range) in &mesh.faces {
        let m = overrides.iter().find(|(r, _)| r == range).map(|(_, m)| m.clone()).unwrap_or_else(|| material.clone());
        run = match run {
            Some((rm, rr)) if Arc::ptr_eq(&rm, &m) && rr.end == range.start => Some((rm, rr.start..range.end)),
            Some((rm, rr)) => {
                out.push(make(rm, Some(rr)));
                Some((m, range.clone()))
            }
            None => Some((m, range.clone())),
        };
    }
    if let Some((m, r)) = run {
        out.push(make(m, Some(r)));
    }
}

/// Each object's world transform, or `None` when it or a parent is inactive or its parent chain
/// is broken. Linear in the number of objects (the scene's own lookup is linear per object).
fn world_transforms(scene: &Scene) -> Vec<Option<Transform>> {
    let index: HashMap<ObjectId, usize> = scene.objects.iter().enumerate().map(|(i, o)| (o.id, i)).collect();
    let n = scene.objects.len();
    let mut out: Vec<Option<Option<Transform>>> = vec![None; n];
    for start in 0..n {
        // Walk up to the first object already known (or a root), then fill in on the way down.
        let mut chain = Vec::new();
        let mut at = Some(start);
        let mut base: Option<Transform> = Some(Transform::IDENTITY);
        while let Some(i) = at {
            if let Some(known) = out.get(i).copied().flatten() {
                base = known;
                break;
            }
            if chain.len() > game_core::MAX_DEPTH || chain.contains(&i) {
                base = None;
                break;
            }
            chain.push(i);
            at = match scene.objects.get(i).and_then(|o| o.parent) {
                Some(p) => match index.get(&p) {
                    Some(&pi) => Some(pi),
                    None => {
                        base = None;
                        break;
                    }
                },
                None => None,
            };
        }
        for &i in chain.iter().rev() {
            let Some(object) = scene.objects.get(i) else { continue };
            base = base.filter(|_| object.active).map(|b| b.mul(&object.transform));
            if let Some(slot) = out.get_mut(i) {
                *slot = Some(base);
            }
        }
    }
    out.into_iter().map(Option::flatten).collect()
}
