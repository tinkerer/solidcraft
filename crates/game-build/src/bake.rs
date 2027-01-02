//! Baking a design: its bodies meshed at a chosen detail, in metres, grouped into the parts that
//! move as one, with each part's exact mass and centre of mass, convex pieces for colliders, and
//! the assembly joints between parts.
//!
//! Everything comes from the engine's own commands and measurements: the occurrences, their
//! placements and rigid groups and each body's mass from `assembly.mass_properties`, each
//! body's centre from its exact B-rep measurement, the joints from `joint.inspect`, the meshes
//! from the kernel's tessellation at the asked chord tolerance, and the face names from the
//! design's persistent naming.
use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use solidcraft_engine::Session;
use solidcraft_engine::kernel::MeshTolerance;
use solidcraft_engine::schema::mass_properties::{AssemblyMassResult, MassFrame, OccurrenceMass};
use solidcraft_game_core::{BakedAppearance, BakedJoint, BakedMesh, BakedModel, BakedPart, BakedPlanarMapping, CadModel, MM_PER_M, Transform};

use crate::appearance::{BodyLook, SurfaceIndex, body_look, make_material};
use crate::hull::{convex_hull, convex_pieces};
use crate::{BuildError, DEFAULT_TOLERANCE_MM};

/// The finest chord tolerance a bake takes, in millimetres.
pub const MIN_TOLERANCE_MM: f64 = 0.001;
/// The coarsest chord tolerance a bake takes, in millimetres.
pub const MAX_TOLERANCE_MM: f64 = 1000.0;
/// The most vertices one part's mesh may hold (as `BakedMesh::validate` allows).
pub const MAX_VERTICES: usize = 4_000_000;
/// The most convex pieces one part carries.
pub const MAX_PIECES_PER_PART: usize = 64;
/// The part path of the design's own bodies when joints are kept.
pub const ROOT_PART: &str = "root";
/// Bumped when a bake of the same design and settings would come out differently: it is part
/// of the cache key.
pub const BAKER_VERSION: u32 = 2;

/// How a part's collider pieces are made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HullMode {
    /// None: the part collides only as a static mesh, or with shapes the game sets.
    None,
    /// One hull per body.
    Single,
    /// Convex pieces per body that follow its hollows (at most 8 per body).
    #[default]
    Pieces,
}

/// What to bake of a design, and how finely.
#[derive(Debug, Clone, PartialEq)]
pub struct BakeOptions {
    /// Chord tolerance in millimetres.
    pub tolerance_mm: f64,
    /// A component path (`Turret/Barrel`) or body name; empty: the whole design.
    pub part: String,
    pub configuration: Option<String>,
    pub keep_joints: bool,
    pub hulls: HullMode,
}

impl Default for BakeOptions {
    fn default() -> Self {
        BakeOptions { tolerance_mm: DEFAULT_TOLERANCE_MM, part: String::new(), configuration: None, keep_joints: false, hulls: HullMode::Pieces }
    }
}

impl BakeOptions {
    /// The options a game's CAD model asks for; its zero tolerance means `default_tolerance_mm`.
    pub fn for_model(model: &CadModel, default_tolerance_mm: f64) -> BakeOptions {
        BakeOptions {
            tolerance_mm: if model.tolerance_mm > 0.0 { model.tolerance_mm } else { default_tolerance_mm },
            part: model.part.clone(),
            configuration: model.configuration.clone(),
            keep_joints: model.keep_joints,
            hulls: HullMode::Pieces,
        }
    }

    /// Refuses a tolerance that is not a finite number in range, and a part or configuration
    /// name that is too long.
    pub fn check(&self) -> Result<(), BuildError> {
        if !(self.tolerance_mm.is_finite() && (MIN_TOLERANCE_MM..=MAX_TOLERANCE_MM).contains(&self.tolerance_mm)) {
            return Err(BuildError::Refused(format!(
                "tolerance_mm must be between {MIN_TOLERANCE_MM} and {MAX_TOLERANCE_MM} mm, not {}",
                self.tolerance_mm
            )));
        }
        if self.part.len() > 1024 || self.configuration.as_ref().is_some_and(|c| c.len() > 1024) {
            return Err(BuildError::Refused("part or configuration name is longer than 1024 characters".into()));
        }
        Ok(())
    }

    /// The cache key of baking a design with `digest` with these options.
    pub fn cache_key(&self, digest: &str) -> String {
        let key = json!({
            "baker": BAKER_VERSION,
            "digest": digest,
            "tolerance_mm": self.tolerance_mm,
            "part": self.part,
            "configuration": self.configuration,
            "keep_joints": self.keep_joints,
            "hulls": self.hulls,
        });
        hex(&Sha256::digest(key.to_string().as_bytes()))
    }
}

/// A baked design and what the bake had to say about it.
#[derive(Debug, Clone, PartialEq)]
pub struct Baked {
    pub model: BakedModel,
    pub warnings: Vec<String>,
    /// Bundle files the bake made: the game materials of its parts' looks
    /// (`materials/<id>.json`) and their images (`materials/textures/…`).
    pub files: BTreeMap<String, Vec<u8>>,
}

/// The sha-256 of a design file's bytes, in hex: [`BakedModel::source_digest`].
pub fn digest(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Opens a design file's bytes headlessly: the model the file keeps when it is current,
/// otherwise the timeline evaluated. `path` (the file's place on disk, when known) resolves
/// linked components next to it.
pub fn open_design(bytes: &[u8], path: Option<&str>) -> Result<Session, BuildError> {
    let (doc, saved) = solidcraft_engine::io::read_design_with_model(bytes).map_err(|e| BuildError::Design(e.to_string()))?;
    Ok(Session::opened_at(doc, saved.as_ref(), path))
}

/// Opens and bakes a design file's bytes. `design` is the name the game gives it.
pub fn bake_design_bytes(design: &str, bytes: &[u8], path: Option<&str>, options: &BakeOptions) -> Result<Baked, BuildError> {
    options.check()?;
    let mut session = open_design(bytes, path)?;
    bake_session(&mut session, design, &digest(bytes), options)
}

/// A rigid frame: origin (mm) and orthonormal axes, as the engine reports placements.
#[derive(Debug, Clone, Copy)]
struct Frame {
    origin: [f64; 3],
    axes: [[f64; 3]; 3],
}

impl Frame {
    const IDENTITY: Frame = Frame { origin: [0.0; 3], axes: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] };

    fn of(f: &MassFrame) -> Frame {
        Frame { origin: f.origin, axes: [f.x, f.y, f.z] }
    }

    /// A local point in the world.
    fn point(&self, p: [f64; 3]) -> [f64; 3] {
        let a = &self.axes;
        [0, 1, 2].map(|k| self.origin[k] + a[0][k] * p[0] + a[1][k] * p[1] + a[2][k] * p[2])
    }

    /// A local direction in the world.
    fn dir(&self, d: [f64; 3]) -> [f64; 3] {
        let a = &self.axes;
        [0, 1, 2].map(|k| a[0][k] * d[0] + a[1][k] * d[1] + a[2][k] * d[2])
    }

    /// A world point in this frame.
    fn point_to_local(&self, p: [f64; 3]) -> [f64; 3] {
        let d = [p[0] - self.origin[0], p[1] - self.origin[1], p[2] - self.origin[2]];
        self.dir_to_local(d)
    }

    /// A world direction in this frame.
    fn dir_to_local(&self, d: [f64; 3]) -> [f64; 3] {
        self.axes.map(|a| a[0] * d[0] + a[1] * d[1] + a[2] * d[2])
    }

    /// Whether the axes make a reflection (a mirrored placement).
    fn mirrors(&self) -> bool {
        let [x, y, z] = self.axes;
        let c = [x[1] * y[2] - x[2] * y[1], x[2] * y[0] - x[0] * y[2], x[0] * y[1] - x[1] * y[0]];
        c[0] * z[0] + c[1] * z[1] + c[2] * z[2] < 0.0
    }

    /// The game transform of this frame, in metres.
    fn transform(&self) -> Transform {
        let [x, y, z] = if self.mirrors() { [self.axes[0], self.axes[1], self.axes[2].map(|v| -v)] } else { self.axes };
        Transform { translation: self.origin.map(|v| v / MM_PER_M), rotation: quat_from_axes(x, y, z), scale: [1.0; 3] }
    }
}

/// The unit quaternion `[x, y, z, w]` of the rotation whose columns are `x`, `y`, `z`.
fn quat_from_axes(x: [f64; 3], y: [f64; 3], z: [f64; 3]) -> [f64; 4] {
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
    let n = q.iter().map(|v| v * v).sum::<f64>().sqrt();
    if n.is_finite() && n > 0.0 { q.map(|v| v / n) } else { [0.0, 0.0, 0.0, 1.0] }
}

fn normalize(v: [f64; 3]) -> [f64; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l.is_finite() && l > 0.0 { v.map(|c| c / l) } else { [0.0, 0.0, 1.0] }
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// One occurrence as the bake sees it.
struct Placed<'a> {
    mass: &'a OccurrenceMass,
    /// Occurrence names from the top, `/` between (empty for the design itself): unique, so the
    /// parts' paths.
    path: String,
    /// The same by component names (`Turret/Barrel`), which a part filter may use instead.
    component_path: String,
    /// Occurrence ids from the top (empty for the design itself), as render setups name
    /// placements.
    ids: Vec<u64>,
    frame: Frame,
}

/// Part being gathered.
#[derive(Default)]
struct PartAcc {
    path: String,
    frame: Option<Frame>,
    mesh: BakedMesh,
    face_index: HashMap<String, u32>,
    mass: f64,
    moment: [f64; 3],
    massless: bool,
    materials: BTreeMap<String, f64>,
    hulls: Vec<Vec<[f32; 3]>>,
    /// Each body's own look and how much it weighs (kg, else its triangles), for the part's look.
    looks: Vec<(BodyLook, f64)>,
}

/// Bakes the design open in `session`. `design` and `digest` are recorded in the result.
pub fn bake_session(session: &mut Session, design: &str, digest: &str, options: &BakeOptions) -> Result<Baked, BuildError> {
    options.check()?;
    let mut warnings = Vec::new();
    if let Some(configuration) = &options.configuration {
        session
            .execute("config.activate", &json!({"row": configuration, "refuse_failures": true, "reply": "short"}))
            .map_err(|e| BuildError::Design(format!("configuration {configuration:?}: {e}")))?;
    }
    let masses: AssemblyMassResult = session.mass_properties().map_err(|e| BuildError::Design(e.to_string()))?;
    warnings.extend(masses.warnings.iter().cloned());
    let state = session.model.state();
    let owners = session.doc.model_body_components(&state);

    let names: HashMap<u64, &str> = masses.occurrences.iter().map(|o| (o.occurrence, o.name.as_str())).collect();
    let components_of: HashMap<u64, u64> = masses.occurrences.iter().map(|o| (o.occurrence, o.component)).collect();
    let doc = session.doc.clone();
    let component_names: HashMap<u64, &str> = doc.components.iter().map(|c| (c.id, c.name.as_str())).collect();
    let placed: Vec<Placed<'_>> = masses
        .occurrences
        .iter()
        .map(|o| {
            let mut ids = o.path.clone();
            if o.occurrence != 0 && ids.last() != Some(&o.occurrence) {
                ids.push(o.occurrence);
            }
            let ids: Vec<u64> = ids.into_iter().filter(|id| *id != 0).collect();
            let path = ids.iter().map(|id| names.get(id).copied().unwrap_or("?")).collect::<Vec<_>>().join("/");
            let component_path =
                ids.iter().map(|id| components_of.get(id).and_then(|c| component_names.get(c)).copied().unwrap_or("?")).collect::<Vec<_>>().join("/");
            Placed { mass: o, path, component_path, ids, frame: if o.occurrence == 0 { Frame::IDENTITY } else { Frame::of(&o.frame) } }
        })
        .collect();

    // What the part filter keeps: whole occurrences by path, else bodies by name.
    let part = options.part.trim_matches('/');
    let under = |path: &str| path == part || path.starts_with(&format!("{part}/"));
    let by_path = |p: &Placed<'_>| part.is_empty() || under(&p.path) || under(&p.component_path);
    let any_occurrence = part.is_empty() || placed.iter().any(|p| !p.path.is_empty() && by_path(p));
    let keeps_body = |p: &Placed<'_>, body: &str| if any_occurrence { by_path(p) } else { body == part };

    let group_frames: HashMap<usize, (Frame, u64)> = masses
        .groups
        .iter()
        .map(|g| (g.group, (if g.frame_occurrence == 0 { Frame::IDENTITY } else { Frame::of(&g.frame) }, g.frame_occurrence)))
        .collect();
    let surfaces = SurfaceIndex::new(session, &mut warnings);
    let tolerance = MeshTolerance { chord: options.tolerance_mm, angle: Some(solidcraft_engine::kernel::DISPLAY_ANGLE) };
    let mut parts: BTreeMap<usize, PartAcc> = BTreeMap::new();
    let mut baked_bodies = 0usize;
    for p in &placed {
        let key = if options.keep_joints { p.mass.group } else { 0 };
        for (k, body) in state.bodies.iter().enumerate() {
            if owners.get(k) != Some(&p.mass.component) || body.envelope || !keeps_body(p, &body.name) {
                continue;
            }
            let acc = parts.entry(key).or_default();
            if acc.frame.is_none() {
                let (frame, path) = if options.keep_joints {
                    let (frame, at) = group_frames.get(&p.mass.group).copied().unwrap_or((p.frame, p.mass.occurrence));
                    let path = placed.iter().find(|q| q.mass.occurrence == at).map(|q| q.path.clone()).unwrap_or_default();
                    (frame, if path.is_empty() { ROOT_PART.to_owned() } else { path })
                } else {
                    (Frame::IDENTITY, part.to_owned())
                };
                acc.frame = Some(frame);
                acc.path = path;
            }
            let frame = acc.frame.unwrap_or(Frame::IDENTITY);
            let mesh = body.body.mesh(&tolerance).map_err(|e| BuildError::Design(format!("meshing body {:?}: {e}", body.name)))?;
            let face_names = solidcraft_engine::doc::naming::face_names(body);
            let base = acc.mesh.positions.len();
            if base + mesh.positions.len() > MAX_VERTICES {
                return Err(BuildError::TooLarge { what: format!("part {:?}'s mesh (vertices)", acc.path), limit: MAX_VERTICES as u64 });
            }
            let to_part = |v: [f64; 3]| frame.point_to_local(p.frame.point(v));
            let mut local_points = Vec::with_capacity(mesh.positions.len());
            for v in &mesh.positions {
                let q = to_part([v.x, v.y, v.z]).map(|c| c / MM_PER_M);
                local_points.push(q);
                acc.mesh.positions.push(q.map(|c| c as f32));
            }
            for (i, _) in mesh.positions.iter().enumerate() {
                let n = mesh.normals.get(i).map(|n| [n.x, n.y, n.z]).unwrap_or([0.0, 0.0, 1.0]);
                acc.mesh.normals.push(normalize(frame.dir_to_local(p.frame.dir(n))).map(|c| c as f32));
            }
            let flip = p.frame.mirrors() != frame.mirrors();
            let mut tris = Vec::with_capacity(mesh.triangles.len());
            for (t, tri) in mesh.triangles.iter().enumerate() {
                if tri.iter().any(|&i| i as usize >= mesh.positions.len()) {
                    return Err(BuildError::Design(format!("body {:?}'s mesh has a triangle out of range", body.name)));
                }
                let tri = if flip { [tri[0], tri[2], tri[1]] } else { *tri };
                tris.push(tri);
                for i in tri {
                    acc.mesh.indices.push(
                        u32::try_from(base + i as usize)
                            .map_err(|_| BuildError::TooLarge { what: format!("part {:?}'s mesh (indices)", acc.path), limit: u32::MAX as u64 })?,
                    );
                }
                let face = mesh.tri_face.get(t).copied().unwrap_or(0) as usize;
                let name = face_names.get(face).cloned().unwrap_or_else(|| format!("{}:face{face}", body.name));
                let next = acc.face_index.len() as u32;
                let index = *acc.face_index.entry(name.clone()).or_insert_with(|| {
                    acc.mesh.face_names.push(name);
                    next
                });
                acc.mesh.triangle_faces.push(index);
            }
            // Exact mass: the engine's mass of the body at its material's density, placed at its
            // exact centre.
            let entry = p.mass.bodies.iter().find(|b| b.name == body.name);
            match (entry.and_then(|e| e.mass_kg), body.is_closed().then(|| body.measure()).transpose()) {
                (Some(m), Ok(Some(measure))) if m.is_finite() && m > 0.0 => {
                    let c = measure.centroid;
                    let c = frame.point_to_local(p.frame.point([c.x, c.y, c.z]));
                    acc.mass += m;
                    for k in 0..3 {
                        acc.moment[k] += m * c[k];
                    }
                    if let Some(e) = entry {
                        *acc.materials.entry(e.material.clone()).or_default() += m;
                    }
                }
                (_, Err(e)) => {
                    acc.massless = true;
                    warnings.push(format!("body {:?} could not be measured ({e}); its part has no mass", body.name));
                }
                _ => {
                    if body.is_closed() {
                        acc.massless = true;
                    }
                    if let Some(e) = entry {
                        acc.materials.entry(e.material.clone()).or_default();
                    }
                }
            }
            match options.hulls {
                HullMode::None => {}
                HullMode::Single => acc.hulls.extend(convex_hull(&local_points).map(|h| h.points.iter().map(|p| p.map(|c| c as f32)).collect())),
                HullMode::Pieces => {
                    acc.hulls.extend(convex_pieces(&local_points, &tris).into_iter().map(|piece| piece.iter().map(|p| p.map(|c| c as f32)).collect()))
                }
            }
            if acc.hulls.len() > MAX_PIECES_PER_PART {
                acc.hulls.truncate(MAX_PIECES_PER_PART);
                warnings.push(format!("part {:?} has more than {MAX_PIECES_PER_PART} convex pieces; the rest are left out", acc.path));
            }
            // The body's look, and its maps' projection from its definition frame (mm) into the
            // part's frame (m).
            let plan = surfaces.find(body.definition_name(), p.mass.component, &p.ids);
            let look = body_look(session, &state, body);
            if look.is_some() || plan.is_some() {
                let surface = plan.map(|plan| {
                    let axis = |a: [f64; 3]| frame.dir_to_local(p.frame.dir(a)).map(|c| c / MM_PER_M);
                    let mapping = BakedPlanarMapping {
                        origin: to_part(plan.origin).map(|c| c / MM_PER_M),
                        u: axis(plan.u),
                        v: axis(plan.v),
                        flip_v: plan.flip_v,
                    };
                    (plan.clone(), mapping)
                });
                let face_looks = !session.doc.face_colors(body).is_empty();
                // A body with maps but no look of its own takes its maps over the default white.
                let look = look.unwrap_or_else(|| solidcraft_engine::doc::appearance::Look::custom([255, 255, 255], 1.0));
                let weight = entry.and_then(|e| e.mass_kg).filter(|m| m.is_finite() && *m > 0.0).unwrap_or(0.0);
                acc.looks.push((BodyLook { look, surface, face_looks }, weight));
            }
            baked_bodies += 1;
        }
    }
    if baked_bodies == 0 {
        return Err(if part.is_empty() {
            BuildError::Design("the design has no bodies to bake".into())
        } else {
            BuildError::Design(format!("no component or body {part:?} in the design"))
        });
    }

    let mut out_parts = Vec::new();
    let mut part_of_group: HashMap<usize, (String, Frame)> = HashMap::new();
    let mut files = BTreeMap::new();
    let mut images = Vec::new();
    for (key, acc) in parts {
        let frame = acc.frame.unwrap_or(Frame::IDENTITY);
        part_of_group.insert(key, (acc.path.clone(), frame));
        let (mass, center_of_mass) =
            if acc.mass > 0.0 && !acc.massless { (Some(acc.mass), Some(acc.moment.map(|m| m / acc.mass / MM_PER_M))) } else { (None, None) };
        let cad_material = acc.materials.iter().max_by(|a, b| a.1.total_cmp(b.1)).map(|(name, _)| name.clone()).filter(|n| !n.is_empty());
        let appearance = part_appearance(&acc.path, &acc.looks, cad_material.as_deref(), &mut images, &mut files, &mut warnings);
        out_parts.push(BakedPart {
            path: acc.path,
            transform: if options.keep_joints { frame.transform() } else { Transform::IDENTITY },
            mesh: acc.mesh,
            cad_material,
            mass,
            center_of_mass,
            convex_hulls: acc.hulls,
            appearance,
        });
    }

    let joints = if options.keep_joints { bake_joints(session, &masses, &part_of_group, &mut warnings)? } else { Vec::new() };
    let model = BakedModel { design: design.to_owned(), source_digest: digest.to_owned(), parts: out_parts, joints };
    model.validate().map_err(BuildError::Game)?;
    Ok(Baked { model, warnings, files })
}

/// A part's look: that of its heaviest body with maps, else of its heaviest body with a look.
/// Its game material and images are added to `files`.
fn part_appearance(
    path: &str,
    looks: &[(BodyLook, f64)],
    cad_material: Option<&str>,
    images: &mut Vec<String>,
    files: &mut BTreeMap<String, Vec<u8>>,
    warnings: &mut Vec<String>,
) -> Option<BakedAppearance> {
    let (chosen, _) =
        looks.iter().max_by(|a, b| (a.0.surface.is_some(), a.1).partial_cmp(&(b.0.surface.is_some(), b.1)).unwrap_or(std::cmp::Ordering::Equal))?;
    let distinct = looks
        .iter()
        .filter(|(l, _)| l.look != chosen.look || l.surface.as_ref().map(|s| &s.0.world) != chosen.surface.as_ref().map(|s| &s.0.world))
        .count();
    if distinct > 0 {
        warnings.push(format!("part {path:?}: its bodies have different looks; it is drawn with {:?}", chosen.look.name));
    }
    if looks.iter().any(|(l, _)| l.face_looks) {
        warnings.push(format!("part {path:?}: face appearances are not carried into the game; it takes its body look"));
    }
    match make_material(chosen, cad_material, images, warnings, path) {
        Ok(made) => {
            for (name, data) in made.files {
                files.entry(name).or_insert(data);
            }
            Some(made.appearance)
        }
        Err(e) => {
            warnings.push(format!("part {path:?}: its look {:?} is left out: {e}", chosen.look.name));
            None
        }
    }
}

/// The joints between baked parts: each unsuppressed, active joint whose sides are in two
/// different parts, its frame (side a's) in the parent part's frame, and the limits of its first
/// value in radians or metres.
fn bake_joints(
    session: &mut Session,
    masses: &AssemblyMassResult,
    part_of_group: &HashMap<usize, (String, Frame)>,
    warnings: &mut Vec<String>,
) -> Result<Vec<BakedJoint>, BuildError> {
    let inspected = session.execute("joint.inspect", &json!({})).map_err(|e| BuildError::Design(format!("joint.inspect: {e}")))?;
    let group_of: HashMap<u64, usize> = masses.occurrences.iter().map(|o| (o.occurrence, o.group)).collect();
    let side_part = |side: &Value| -> Option<&(String, Frame)> {
        let inside = side.get("inside").and_then(Value::as_array).and_then(|a| a.last()).and_then(Value::as_u64);
        let occurrence = inside.or_else(|| side.get("occurrence").and_then(Value::as_u64))?;
        part_of_group.get(group_of.get(&occurrence)?)
    };
    let mut out = Vec::new();
    for j in inspected.get("joints").and_then(Value::as_array).into_iter().flatten() {
        let name = j.get("name").and_then(Value::as_str).unwrap_or_default().to_owned();
        let flag = |k: &str| j.get(k).and_then(Value::as_bool).unwrap_or(false);
        if flag("suppressed") || flag("inactive") {
            continue;
        }
        let (Some(a), Some(b)) = (j.get("a"), j.get("b")) else { continue };
        let (Some((parent, parent_frame)), Some((child, _))) = (side_part(a), side_part(b)) else {
            warnings.push(format!("joint {name:?} joins a part that was not baked; left out"));
            continue;
        };
        if parent == child {
            continue;
        }
        let Some(world) = a.get("frame").filter(|f| !f.is_null()) else {
            warnings.push(format!("joint {name:?} has lost its origin; left out"));
            continue;
        };
        let read = |k: &str| -> Option<[f64; 3]> {
            let v = world.get(k)?.as_array()?;
            let xyz = [v.first()?.as_f64()?, v.get(1)?.as_f64()?, v.get(2)?.as_f64()?];
            xyz.iter().all(|c| c.is_finite()).then_some(xyz)
        };
        let (Some(origin), Some(z), Some(x)) = (read("origin"), read("z"), read("x")) else {
            warnings.push(format!("joint {name:?}'s frame is not readable; left out"));
            continue;
        };
        let z = normalize(parent_frame.dir_to_local(z));
        let x = normalize(parent_frame.dir_to_local(x));
        let y = cross(z, x);
        let frame = Transform {
            translation: parent_frame.point_to_local(origin).map(|c| c / MM_PER_M),
            rotation: quat_from_axes(x, normalize(y), z),
            scale: [1.0; 3],
        };
        let first = j.get("values").and_then(Value::as_array).and_then(|v| v.first());
        let limits = first.and_then(|v| {
            let l = v.get("limits")?.as_array()?;
            let (lo, hi) = (l.first()?.as_f64()?, l.get(1)?.as_f64()?);
            let scale = match v.get("unit").and_then(Value::as_str) {
                Some("deg") => std::f64::consts::PI / 180.0,
                _ => 1.0 / MM_PER_M,
            };
            (lo.is_finite() && hi.is_finite()).then_some([lo * scale, hi * scale])
        });
        // The engine's own joint type names, snake case: `revolute`, `slider`, `cylindrical`, …
        let kind = j.get("type").and_then(Value::as_str).unwrap_or("rigid").to_owned();
        out.push(BakedJoint { name, kind, parent: parent.clone(), child: child.clone(), frame, limits });
    }
    Ok(out)
}
