//! Play mode: the assembly played as rigid bodies in real time, by `solidcraft_physics`. Parts
//! fall under gravity, land on each other and on the grounded parts, slide with friction, and
//! stay on their joints; a joint's value can be held, moved at a rate or let go, a part dragged
//! by a point, and a point of a part sent somewhere by its powered joints.
//!
//! `motion.simulate` integrates the same model exactly and without contact, and answers a run's
//! numbers; play is for looking at the design move and for moving it by hand. It maps the design
//! the same way ([`super::motion_simulate::model_of`]): each moving rigid group is a body, a
//! joint between two groups a joint there, limits are stops and motion links links. Each closed
//! body's display mesh gives its group a collision shape: convex pieces on a moving part, its own
//! triangles on a part that does not move.
//!
//! Nothing in the design changes. Each step is shown as a joint drag's frame is
//! ([`crate::DragPreview`] over [`crate::PlayPreview`]), so the view moves the parts on the GPU and
//! evaluates nothing; `play.stop`, or any change to the design, shows it as it was.

use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::TAU;
use std::sync::Arc;

use cad_values::Vec3;
use serde_json::Value;
use solidcraft_doc::joints as assembly_joints;
use solidcraft_doc::{Document, IDENTITY, Mat, apply_point, is_placement, mat_inverse, mat_mul};
use solidcraft_dynamics::{Coord, Mat3, STANDARD_GRAVITY};
use solidcraft_geom::Vec3Geom;
use solidcraft_physics::{Collider, ContactMaterial, Fit, Mesh, Motor, Options, Prepared, Scene, World, WorldBuilder};

use super::CommandSpec;
use super::joints::{joint_id, occurrence_id};
use super::motion_simulate::{Mapping, frame_parts, model_with_design};
use crate::params::bad;
use crate::schema::play::{
    DragParams, DriveParams, GrabParams, PlayDriven, PlayGroup, PlayHeld, PlayJoint, PlayPose, PlayPrepared, PlayReached, PlayShapes, PlayStarted,
    PlayState, PlayStepped, PlayStopped, PlayView, PoweredParam, PoweredSet, PrepareParams, ReachParams, ReachTarget, StartParams, StateParams,
    StepParams, SurfaceLoad, ViewParams,
};
use crate::schema::render_info::NoParams;
use crate::schema::{TypedContract, output_schema_for};
use crate::{EngineError, Result, Session};

const START: &str = "play.start";
const PREPARE: &str = "play.prepare";
const STEP: &str = "play.step";
const DRIVE: &str = "play.drive";
const GRAB: &str = "play.grab";
const DRAG: &str = "play.drag";
const RELEASE: &str = "play.release";
const REACH: &str = "play.reach";
const VIEW: &str = "play.view";
const STATE: &str = "play.state";
const STOP: &str = "play.stop";

/// The fastest a held angle moves to its target unless `max_rate` says, rad/s (45°/s).
const TURN_RATE: f64 = std::f64::consts::FRAC_PI_4;
/// A motor's default effort carries this many times the weight of everything that moves, at a
/// metre's reach for a torque.
const STRENGTH: f64 = 20.0;
/// Most steps one `play.step` takes with `steps`.
const MAX_STEPS: u32 = 10_000;

const START_CONTRACT: TypedContract<StartParams> = TypedContract::new();
const PREPARE_CONTRACT: TypedContract<PrepareParams> = TypedContract::new();
const STEP_CONTRACT: TypedContract<StepParams> = TypedContract::new();
const DRIVE_CONTRACT: TypedContract<DriveParams> = TypedContract::new();
const GRAB_CONTRACT: TypedContract<GrabParams> = TypedContract::new();
const DRAG_CONTRACT: TypedContract<DragParams> = TypedContract::new();
const REACH_CONTRACT: TypedContract<ReachParams> = TypedContract::new();
const VIEW_CONTRACT: TypedContract<ViewParams> = TypedContract::new();
const STATE_CONTRACT: TypedContract<StateParams> = TypedContract::new();
const NONE_CONTRACT: TypedContract<NoParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new(START, "Play", crate::checked!("play.start", start))
        .icon("play")
        .noundo()
        .enabled(can_start)
        .contract(&START_CONTRACT)
        .output(output_schema_for::<PlayStarted>)
        .params(
            "gravity?: [x,y,z] mm/s² (default [0,0,-9806.65]); friction?: 0..10 (default 0.6); restitution?: 0..1 (default 0.05); \
             contact_materials?: coefficients by physical material name, each with friction and restitution; \
             step?: s (default from the parts' size, 1/960 to 1/120); shapes?: \"pieces\" (default: convex pieces that follow a moving part's hollows) | \"hull\"; \
             powered?: \"studies\" (default: the joints motion studies key are held where they are) | \"none\" | [joint id|name]; \
             floor?: bool (default: true when no grounded part has a solid body) \
             → playing, groups: [{group, occurrences, mass_kg}], joints: [{joint, name, kind, values, units, motors, limits}], ignored_pairs (parts that \
             start deep in each other never touch), floor, step_s, warnings. Starts real-time play of the assembly as rigid bodies: components that \
             are not grounded fall, collide and rest; joints hold them together. Bodies in the root component and grounded parts do not move. \
             The design does not change; play.stop shows it as it was",
        ),
    CommandSpec::new(PREPARE, "Prepare Play", crate::checked!("play.prepare", prepare))
        .icon("play")
        .noundo()
        .enabled(can_start)
        .contract(&PREPARE_CONTRACT)
        .output(output_schema_for::<PlayPrepared>)
        .params(
            "play.start's parameters, and work?: how much to do in this call, in triangles (default 60000) → ready, done, total (thousandths). \
             Does a part of what makes play.start slow on a large design (each body's mass, its mesh, its collision shape) and keeps it: \
             call it until `ready`, drawing in between, then play.start with the same parameters starts at once. \
             play.start alone does it all in one call",
        ),
    CommandSpec::new(STEP, "Step Play", crate::checked!("play.step", step))
        .icon("play")
        .noundo()
        .enabled(playing)
        .contract(&STEP_CONTRACT)
        .output(output_schema_for::<PlayStepped>)
        .params("seconds?: s (0..1, default one step; at most 32 steps a call) | steps?: 1..10000 → time, steps, moving. Moves play on and shows the parts there"),
    CommandSpec::new(DRIVE, "Drive Joint in Play", crate::checked!("play.drive", drive))
        .icon("joint")
        .noundo()
        .enabled(playing)
        .contract(&DRIVE_CONTRACT)
        .output(output_schema_for::<PlayDriven>)
        .params(
            "joint: id|name; index?: 0; one of value: deg|mm (go there and hold) | rate: deg/s|mm/s | hold: true (stay here) | free: true (no motor); \
             max_rate?: deg/s|mm/s; effort?: N·m|N → joint, index, motor, value. A motion link's follower follows its driver: drive the driver",
        ),
    CommandSpec::new(GRAB, "Grab Part in Play", crate::checked!("play.grab", grab))
        .icon("select")
        .noundo()
        .enabled(playing)
        .contract(&GRAB_CONTRACT)
        .output(output_schema_for::<PlayHeld>)
        .params("occurrence: id|name; point: [x,y,z] world mm on it now; strength?: N → held, point. play.drag then pulls that point by a spring"),
    CommandSpec::new(DRAG, "Drag Part in Play", crate::checked!("play.drag", drag))
        .icon("move")
        .noundo()
        .enabled(playing)
        .contract(&DRAG_CONTRACT)
        .output(output_schema_for::<PlayHeld>)
        .params("to: [x,y,z] world mm → held, point. Where the grabbed point is pulled to"),
    CommandSpec::new(RELEASE, "Release Part in Play", crate::checked!("play.release", release))
        .icon("select")
        .noundo()
        .enabled(playing)
        .contract(&NONE_CONTRACT)
        .output(output_schema_for::<PlayHeld>)
        .params("Lets go of the grabbed part"),
    CommandSpec::new(REACH, "Reach in Play", crate::checked!("play.reach", reach))
        .icon("joint")
        .noundo()
        .enabled(playing)
        .contract(&REACH_CONTRACT)
        .output(output_schema_for::<PlayReached>)
        .params(
            "occurrence: id|name; point?: [x,y,z] world mm on it now (left out: the point the last play.reach of it gave); to: [x,y,z] world mm → reached, targets: [{joint, values}]. \
             Solves the powered joints together so the point goes to `to` (as joint.reach does) and sets their motors to hold there",
        ),
    CommandSpec::new(VIEW, "Play View", crate::checked!("play.view", view))
        .icon("camera")
        .noundo().enabled(playing).contract(&VIEW_CONTRACT).output(output_schema_for::<PlayView>)
        .params("game?: bool, contact_map?: bool, lod_px?: 0.75..8 pixels → game, contact_map, lod_px"),
    CommandSpec::new(STATE, "Play State", crate::checked!("play.state", state))
        .icon("list")
        .noundo()
        .read_only()
        .contract(&STATE_CONTRACT)
        .output(output_schema_for::<PlayState>)
        .params("contacts?: bool (include surface loads in N, locations in mm and peak pressure over 100 mm² in MPa) → playing, time, moving, groups: [{group, origin, x, y, z}] (world mm), joints (deg and mm), touching: [[a, b]]"),
    CommandSpec::new(STOP, "Stop", crate::checked!("play.stop", stop))
        .icon("stop")
        .noundo()
        .enabled(|s| if s.play_setup.is_some() { Ok(()) } else { playing(s) })
        .contract(&NONE_CONTRACT)
        .output(output_schema_for::<PlayStopped>)
        .params("Ends play and shows the design as it was → playing: false, time"),
];

/// A played joint, and how its values there map to the design's.
struct PlayedJoint {
    id: u64,
    name: String,
    kind: assembly_joints::JointKind,
    /// The design's value less the world's, per value (whole turns of an angle).
    ahead: Vec<f64>,
    angular: Vec<bool>,
    /// Limits in the design's values (rad and mm).
    limits: Vec<Option<(f64, f64)>>,
    /// Which values follow a motion link.
    follows: Vec<bool>,
}

/// An occurrence being shown: where it started, what it sits in and what moves it.
struct Shown {
    id: u64,
    start: Mat,
    /// Index of the occurrence it sits in.
    parent: Option<usize>,
    /// The body that carries it; `None`: it does not move.
    body: Option<usize>,
}

/// A design being played.
pub struct Running {
    revision: u64,
    /// The design play started on: play stands while it is the session's.
    design: Arc<Document>,
    world: World,
    /// Per body: the inverse of its starting frame, and its group.
    bodies: Vec<(Mat, usize)>,
    /// Per body: the name of its first occurrence.
    names: Vec<String>,
    surfaces: Vec<(u64, String)>,
    view: PlayView,
    shown: Vec<Shown>,
    joints: Vec<PlayedJoint>,
    groups: Vec<PlayGroup>,
    /// Occurrence → body.
    carried: BTreeMap<u64, usize>,
    /// A motor's default effort on a distance (mN) and on an angle (mN·mm).
    effort: (f64, f64),
    floor: bool,
    /// The occurrence and the point of it (in its own coordinates) the last `play.reach` sent.
    aim: Option<(u64, Vec3)>,
}

impl Session {
    /// First coordinate in design units (millimetres or radians), without building a report of every joint.
    pub fn play_joint_coordinate(&self, id: u64) -> Option<f64> {
        let play = self.play.as_ref()?;
        let (at, coord) = play.coord(STATE, id, 0).ok()?;
        play.world.joint_values(at).get(coord.dof).copied()
    }

    /// Whether the design shown is being played.
    pub fn playing(&self) -> bool {
        self.play.as_ref().is_some_and(|p| p.revision == self.model_revision())
    }

    pub fn play_hit(&self, eye: Vec3, direction: Vec3) -> Option<(u64, Vec3)> {
        let play = self.play.as_ref().filter(|_| self.playing())?;
        let (source, point) = play.world.hit(eye, direction)?;
        Some((play.surfaces.get(source)?.0, point))
    }

    pub fn play_view(&self) -> PlayView {
        self.play.as_ref().filter(|_| self.playing()).map_or_else(PlayView::default, |p| p.view)
    }

    /// Ends play, if any, and shows the design as it was.
    pub fn end_play(&mut self) {
        if self.play.take().is_some() {
            self.drag_preview = None;
            self.play_preview = None;
            self.refresh_display();
        }
    }
}

fn can_start(s: &Session) -> std::result::Result<(), String> {
    if s.doc.active_occurrences().any(|o| !o.grounded) {
        Ok(())
    } else {
        Err("needs a component that is not grounded: only components move in play".into())
    }
}

fn playing(s: &Session) -> std::result::Result<(), String> {
    if s.playing() { Ok(()) } else { Err("not playing (Play first)".into()) }
}

/// The play under way, or why there is none: a design that changed under it ends it.
fn running<'a>(s: &'a mut Session, cmd: &str) -> Result<&'a mut Running> {
    if s.play.is_some() && !s.playing() {
        s.end_play();
        return Err(bad(cmd, "the design changed, so play ended: start it again"));
    }
    s.play.as_deref_mut().ok_or_else(|| bad(cmd, "not playing: run play.start first"))
}

fn typed<T: serde::Serialize>(cmd: &str, reply: T) -> Result<Value> {
    serde_json::to_value(reply).map_err(|e| bad(cmd, e.to_string()))
}

fn vec3(v: [f64; 3]) -> Vec3 {
    Vec3::new(v[0], v[1], v[2])
}

fn arr(v: Vec3) -> [f64; 3] {
    [v.x, v.y, v.z]
}

fn point(cmd: &str, key: &str, v: [f64; 3]) -> Result<Vec3> {
    if v.iter().all(|c| c.is_finite() && c.abs() < 1e9) { Ok(vec3(v)) } else { Err(bad(cmd, format!("`{key}` must be [x, y, z] in mm"))) }
}

/// A frame as a transform: its axes and origin as columns.
fn frame_mat(origin: Vec3, axes: &Mat3) -> Mat {
    let (x, y, z) = (axes.col(0), axes.col(1), axes.col(2));
    [[x.x, x.y, x.z, 0.0], [y.x, y.y, y.z, 0.0], [z.x, z.y, z.z, 0.0], [origin.x, origin.y, origin.z, 1.0]]
}

/// An angle in the half turn each side of zero.
fn in_a_turn(angle: f64) -> f64 {
    angle - TAU * (angle / TAU).round()
}

fn shown_value(value: f64, angular: bool) -> f64 {
    if angular { value.to_degrees() } else { value }
}

fn given_value(value: f64, angular: bool) -> f64 {
    if angular { value.to_radians() } else { value }
}

impl Running {
    /// A played joint's index and value index, by the design's joint.
    fn coord(&self, cmd: &str, joint: u64, index: usize) -> Result<(usize, Coord)> {
        let at = self
            .joints
            .iter()
            .position(|j| j.id == joint)
            .ok_or_else(|| bad(cmd, "that joint is not played: it is suppressed, inside one rigid group, or between parts that do not move"))?;
        let values = self.joints.get(at).map_or(0, |j| j.angular.len());
        if index >= values {
            return Err(bad(cmd, format!("`index` must be below {values}, the joint's number of values")));
        }
        Ok((at, Coord::new(at, index)))
    }

    /// A joint's values as the design counts them (rad and mm).
    fn values(&self, at: usize) -> Vec<f64> {
        let Some(joint) = self.joints.get(at) else { return Vec::new() };
        self.world.joint_values(at).iter().zip(&joint.ahead).map(|(v, ahead)| v + ahead).collect()
    }

    fn joint_report(&self, at: usize) -> Option<PlayJoint> {
        let joint = self.joints.get(at)?;
        let values = self.values(at);
        let motors = (0..joint.angular.len())
            .map(|dof| {
                if joint.follows.get(dof) == Some(&true) {
                    return "link".to_owned();
                }
                match self.world.motor(Coord::new(at, dof)) {
                    Some(Motor::Hold { .. }) => "hold",
                    Some(Motor::Rate { .. }) => "rate",
                    _ => "free",
                }
                .to_owned()
            })
            .collect();
        Some(PlayJoint {
            joint: joint.id,
            name: joint.name.clone(),
            kind: format!("{:?}", joint.kind).to_lowercase(),
            values: values.iter().zip(&joint.angular).map(|(v, a)| shown_value(*v, *a)).collect(),
            units: joint.angular.iter().map(|a| if *a { "deg" } else { "mm" }.to_owned()).collect(),
            motors,
            limits: joint
                .limits
                .iter()
                .zip(&joint.angular)
                .map(|(l, a)| l.map(|(low, high)| [shown_value(low, *a), shown_value(high, *a)]))
                .collect(),
        })
    }

    fn joint_reports(&self) -> Vec<PlayJoint> {
        (0..self.joints.len()).filter_map(|at| self.joint_report(at)).collect()
    }

    /// How far each body has moved from its start, as a transform.
    fn moved(&self) -> Vec<Mat> {
        self.bodies
            .iter()
            .enumerate()
            .map(|(i, (back, _))| self.world.pose(i).map_or(IDENTITY, |pose| mat_mul(&frame_mat(pose.position, &pose.orientation.to_mat3()), back)))
            .collect()
    }

    /// Where every shown occurrence is now (world).
    fn placed(&self) -> Vec<Mat> {
        let moved = self.moved();
        self.shown.iter().map(|o| o.body.and_then(|b| moved.get(b)).map_or(o.start, |m| mat_mul(m, &o.start))).collect()
    }

    /// The occurrences play has moved, each where it is now in its parent.
    fn moves(&self) -> BTreeMap<u64, Mat> {
        let placed = self.placed();
        let mut moves = BTreeMap::new();
        for (o, world) in self.shown.iter().zip(&placed) {
            let parent = o.parent.and_then(|p| self.shown.get(p).zip(placed.get(p)));
            if o.body.is_none() && parent.is_none_or(|(p, _)| p.body.is_none()) {
                continue;
            }
            let local = match parent.and_then(|(_, at)| mat_inverse(at)) {
                Some(back) => mat_mul(&back, world),
                None => *world,
            };
            moves.insert(o.id, local);
        }
        moves
    }

    fn name(&self, body: Option<usize>) -> String {
        body.and_then(|b| self.names.get(b)).cloned().unwrap_or_else(|| "ground".to_owned())
    }

    fn pairs(&self, pairs: &[(Option<usize>, Option<usize>)]) -> Vec<[String; 2]> {
        pairs.iter().map(|(a, b)| [self.name(*a), self.name(*b)]).collect()
    }

    /// Where an occurrence is now (world), by id.
    fn occurrence_now(&self, id: u64) -> Option<Mat> {
        let at = self.shown.iter().position(|o| o.id == id)?;
        self.placed().get(at).copied()
    }
}

/// Shows the parts where play has them.
fn show(s: &mut Session) {
    let Some(play) = s.play.as_ref() else { return };
    let moves = play.moves();
    if let Some(preview) = s.play_preview.as_mut() {
        preview.design = s.doc.clone();
    }
    s.drag_preview = Some(crate::DragPreview { design: s.doc.clone(), moves });
}

/// An error of the model builder, said by this command.
fn said_by(cmd: &'static str) -> impl Fn(EngineError) -> EngineError {
    move |e| match e {
        EngineError::BadParams { msg, .. } => bad(cmd, msg),
        other => other,
    }
}

/// The joints powered from the start.
fn powered(s: &Session, asked: Option<&PoweredParam>) -> Result<BTreeSet<u64>> {
    match asked {
        None | Some(PoweredParam::Named(PoweredSet::Studies)) => {
            Ok(s.doc.assembly.studies.iter().flat_map(|m| m.keys.iter().map(|k| k.joint)).collect())
        }
        Some(PoweredParam::Named(PoweredSet::None)) => Ok(BTreeSet::new()),
        Some(PoweredParam::Joints(list)) => list.iter().map(|key| joint_id(s, Some(&Value::String(key.0.clone())), START)).collect(),
    }
}

/// One collision shape to make: a body of the model, where an occurrence places it.
#[derive(serde::Serialize)]
struct Use {
    occurrence: u64,
    /// The body, by its place in the model's list.
    body: usize,
    /// The world body that carries it; `None`: the ground.
    carrier: Option<usize>,
    frame: (Vec3, Vec3, Vec3, Vec3),
}

/// The collision shapes of the design: each closed body, on the body of the group that carries
/// its occurrence, or on the ground.
fn uses(state: &solidcraft_doc::ModelState, doc: &Document, map: &Mapping, warnings: &mut Vec<String>) -> Vec<Use> {
    let owners = doc.model_body_components(state);
    let mut by_component = BTreeMap::<u64, Vec<usize>>::new();
    for (k, (component, body)) in owners.iter().zip(&state.bodies).enumerate() {
        if body.is_closed() {
            by_component.entry(*component).or_default().push(k);
        }
    }
    let mut skipped = 0_usize;
    let mut uses = Vec::new();
    // The root's own bodies do not move; then each occurrence's, where it is placed.
    let placements =
        std::iter::once((0_u64, 0_u64, IDENTITY)).chain(doc.occurrences.iter().zip(&map.worlds).map(|(o, world)| (o.id, o.component, *world)));
    for (occurrence, component, world) in placements {
        if !is_placement(&world) {
            skipped += 1;
            continue;
        }
        let carrier = map.group_of.get(&occurrence).and_then(|g| map.bodies.get(g));
        let frame = match carrier {
            Some(placed) => match mat_inverse(&frame_mat(placed.center, &placed.axes)) {
                Some(back) => mat_mul(&back, &world),
                None => continue,
            },
            None => world,
        };
        for &k in by_component.get(&component).into_iter().flatten() {
            uses.push(Use { occurrence, body: k, carrier: carrier.map(|placed| placed.index), frame: frame_parts(&frame) });
        }
    }
    if skipped > 0 {
        warnings.push(format!("{skipped} occurrences are scaled or mirrored and touch nothing in play"));
    }
    uses
}

/// What one unit of a preparation call's `work` stands for: a triangle meshed or made into a
/// shape. A body measured for its mass counts as this many.
const MEASURE_WORK: usize = 4_000;
/// `play.prepare`'s `total`: how far it is, in thousandths.
const PROGRESS: usize = 1000;
/// The `work` one `play.prepare` does unless it says: a frame's worth on a desktop.
const WORK: usize = 60_000;

/// Play being prepared (`play.prepare`): the slow parts of starting it, done a little a call.
pub struct Setup {
    /// The model revision and the parameters it is for: another design, or other parameters,
    /// start over.
    revision: u64,
    params: Value,
    state: Arc<solidcraft_doc::ModelState>,
    /// The bodies to measure for their mass, and how many are.
    measure: Vec<usize>,
    mass_shapes: BTreeMap<usize, super::mass_properties::Shape>,
    measured: usize,
    mass_key: Option<[u8; 32]>,
    #[cfg(target_arch = "wasm32")]
    measuring: Option<super::mass_properties::play_worker::browser::Job>,
    built: Option<Box<Built>>,
}

/// A preparation past its measuring: the model mapped, its shapes being fetched and made.
struct Built {
    doc: Arc<Document>,
    map: Mapping,
    joints: Vec<PlayedJoint>,
    scene: Scene,
    warnings: Vec<String>,
    gravity: Vec3,
    powered: BTreeSet<u64>,
    fit: Fit,
    contact_materials: BTreeMap<String, ContactMaterial>,
    floor: Option<bool>,
    uses: Vec<Use>,
    /// The bodies to mesh, each once, and how many are; then each body's mesh in the scene.
    fetch: Vec<usize>,
    fetched: usize,
    mesh_of: BTreeMap<usize, usize>,
    mesh_by_hash: BTreeMap<[u8; 32], Vec<usize>>,
    mesh_keys: Vec<[u8; 32]>,
    restoring: Option<solidcraft_physics::WorldRestore>,
    recipe_key: Option<[u8; 32]>,
    recipe: Option<solidcraft_physics::WorldRecipe>,
    shapes: Option<Prepared>,
    placing: Option<WorldBuilder>,
    world: Option<World>,
}

fn read_mass_table(bytes: &[u8], key: &[u8; 32], indices: &[usize]) -> Option<BTreeMap<usize, super::mass_properties::Shape>> {
    if bytes.len() > 1 << 20 {
        return None;
    }
    let (checksum, payload) = bytes.strip_prefix(key.as_slice())?.split_at_checked(32)?;
    if checksum != &Sha256::digest(payload)[..] {
        return None;
    }
    let table: BTreeMap<usize, super::mass_properties::Shape> = serde_json::from_slice(payload).ok()?;
    table.keys().eq(indices).then_some(table)
}

impl Setup {
    fn new(s: &Session, p: &Value) -> Result<Setup> {
        let state = s.model.state();
        let owners = s.doc.model_body_components(&state);
        // Only moving groups need mass and inertia. Keep all placements for collision meshes.
        let layout = super::mass_properties::assembly_with_shapes(&s.doc.active_assembly(), &state, false, Some(BTreeMap::new()))?;
        let placed: BTreeSet<u64> =
            layout.occurrences.iter().filter(|o| layout.groups.get(o.group).is_some_and(|g| !g.fixed)).map(|o| o.component).collect();
        let measure: Vec<_> = (0..state.bodies.len()).filter(|k| owners.get(*k).is_some_and(|c| placed.contains(c))).collect();
        // A table is worthwhile for an assembly. Its key includes the exact moving-body
        // membership: grounding a component can change this list without rebuilding solids.
        let mass_key = (measure.len() >= 16 && !s.model.is_stale()).then(|| s.model.evaluation_digest(&s.doc)).flatten().map(|digest| {
            let mut hash = Sha256::new();
            hash.update(b"SC-play-mass-1");
            for (family, version) in solidcraft_kernel::result_versions::RESULT_VERSIONS {
                hash.update(family.name().as_bytes());
                hash.update(version.to_le_bytes());
            }
            hash.update(digest.to_le_bytes());
            for &index in &measure {
                let body = &state.bodies[index];
                hash.update((index as u64).to_le_bytes());
                hash.update(body.feature.to_le_bytes());
                hash.update((body.name.len() as u64).to_le_bytes());
                hash.update(body.name.as_bytes());
            }
            hash.finalize().into()
        });
        let cached = mass_key.as_ref().and_then(|key| read_mass_table(&s.doc.play_mass_table.get()?, key, &measure));
        let measured = if cached.is_some() { measure.len() } else { 0 };
        let mass_key = mass_key.filter(|_| cached.is_none());
        Ok(Setup {
            revision: s.model_revision(),
            params: p.clone(),
            state,
            measure,
            mass_shapes: cached.unwrap_or_default(),
            measured,
            mass_key,
            #[cfg(target_arch = "wasm32")]
            measuring: None,
            built: None,
        })
    }

    /// Prepared for this design as it is now, and these parameters. The window hands the
    /// session a new document or model to hold now and then without changing either (a view
    /// saved, a selection): what counts is the session's model revision.
    fn fits(&self, s: &Session, p: &Value) -> bool {
        self.revision == s.model_revision() && self.params == *p && self.state.bodies.len() == s.model.state().bodies.len()
    }

    /// Does up to `work` of what is left. `(done, total, ready)`, in the same units.
    fn advance(&mut self, s: &mut Session, params: &StartParams, mut work: usize) -> Result<(usize, usize, bool)> {
        // Keep the complete mass result, including the mesh fallback, for the assembly calculation.
        let sliced = work <= 100_000_000;
        let began = web_time::Instant::now();
        #[cfg(target_arch = "wasm32")]
        if !sliced {
            self.measuring = None;
        }
        while work > 0 && self.measured < self.measure.len() {
            #[cfg(target_arch = "wasm32")]
            if sliced {
                if let Some(job) = &self.measuring {
                    let Some(shapes) = job.poll().map_err(|e| bad(PREPARE, e))? else { break };
                    for shape in shapes {
                        if let Some(&k) = self.measure.get(self.measured) {
                            self.mass_shapes.insert(k, shape);
                        }
                        self.measured += 1;
                    }
                    self.measuring = None;
                    if self.measured >= self.measure.len() {
                        work = 0;
                        break;
                    }
                }
                let remaining = self.measure.get(self.measured..).unwrap_or_default();
                let limit = work.div_ceil(MEASURE_WORK).min(remaining.len());
                self.measuring =
                    super::mass_properties::play_worker::browser::submit(&self.state, &remaining[..limit]).map_err(|e| bad(PREPARE, e))?;
                if self.measuring.is_some() || remaining.is_empty() {
                    break;
                }
            }
            if let Some(&k) = self.measure.get(self.measured) {
                self.mass_shapes.insert(k, super::mass_properties::measure_shape(&self.state, k));
                work = work.saturating_sub(MEASURE_WORK);
            }
            self.measured += 1;
            if sliced && began.elapsed().as_millis() >= 8 {
                work = 0;
            }
        }
        if self.measured >= self.measure.len() && self.built.is_none() && work > 0 {
            if let Some(key) = self.mass_key.take()
                && !s.read_only
                && !s.provisional
                && let Ok(payload) = serde_json::to_vec(&self.mass_shapes)
                && payload.len() <= (1 << 20) - 64
            {
                let mut table = key.to_vec();
                table.extend(Sha256::digest(&payload));
                table.extend(payload);
                s.doc.play_mass_table.set(Some(table.into()));
            }
            self.built = Some(Box::new(Built::new(s, &self.state, params, std::mem::take(&mut self.mass_shapes))?));
        }
        if let Some(built) = self.built.as_mut() {
            built.advance(&self.state, &mut work)?;
            if let Some(world) = &built.world
                && let (Some(key), Some(recipe)) = (built.recipe_key.take(), built.recipe.take())
                && !s.read_only
                && !s.provisional
                && let Some(payload) = recipe.encode(world)
            {
                let mut blob = Vec::with_capacity(64 + payload.len());
                blob.extend(key);
                blob.extend(Sha256::digest(&payload));
                blob.extend(payload);
                s.doc.play_world.set(Some(blob.into()));
            }
        }
        // In thousandths, each stage its share of the time it takes on a large design (measuring
        // about as long as meshing and shaping together), so it only ever goes up.
        let part = |done: usize, of: usize| if of == 0 { 1.0 } else { done.min(of) as f64 / of as f64 };
        let (fetched, shaped) = self.built.as_deref().map_or((0.0, 0.0), Built::progress);
        let ready = self.built.as_ref().is_some_and(|b| b.ready());
        let share = 450.0 * part(self.measured, self.measure.len()) + 270.0 * fetched + 280.0 * shaped;
        let done = if ready { PROGRESS } else { (share.floor() as usize).min(PROGRESS - 1) };
        Ok((done, PROGRESS, ready))
    }
}

impl Built {
    fn new(
        s: &Session,
        state: &solidcraft_doc::ModelState,
        params: &StartParams,
        mass_shapes: BTreeMap<usize, super::mass_properties::Shape>,
    ) -> Result<Built> {
        let gravity = match params.gravity {
            Some(g) => point(START, "gravity", g)?,
            None => Vec3::new(0.0, 0.0, -STANDARD_GRAVITY),
        };
        let powered = powered(s, params.powered.as_ref())?;
        let (mut model, map, doc) = model_with_design(s, gravity, Some(mass_shapes)).map_err(said_by(START))?;
        // Forces and drives are `motion.simulate`'s; a stop is where the design has the limit, and
        // the world counts an angle from the half turn each side of zero.
        let mut joints = Vec::with_capacity(map.joints.len());
        for (at, (id, kind)) in map.joints.iter().enumerate() {
            let names = solidcraft_dynamics_names(model.joints.get(at).map(|j| j.kind));
            let angular: Vec<bool> = names.iter().map(|n| matches!(*n, "angle" | "rx" | "ry" | "rz")).collect();
            let start = map.initial_values.get(id).cloned().unwrap_or_default();
            let ahead: Vec<f64> =
                angular.iter().enumerate().map(|(dof, a)| start.get(dof).map_or(0.0, |v| if *a { v - in_a_turn(*v) } else { 0.0 })).collect();
            for stop in model.stops.iter_mut().filter(|stop| stop.at.joint == at) {
                let back = ahead.get(stop.at.dof).copied().unwrap_or(0.0);
                (stop.lower, stop.upper) = (stop.lower - back, stop.upper - back);
            }
            let limits = (0..angular.len()).map(|dof| map.limits.get(id).and_then(|l| l.get(dof).copied().flatten())).collect();
            let follows = (0..angular.len()).map(|dof| model.links.iter().any(|l| l.follower == Coord::new(at, dof))).collect();
            joints.push(PlayedJoint { id: *id, name: map.names.get(id).cloned().unwrap_or_default(), kind: *kind, ahead, angular, limits, follows });
        }
        let mut warnings = map.warnings.clone();
        let mut scene = Scene {
            model,
            options: Options {
                friction: params.friction.unwrap_or(Options::default().friction),
                restitution: params.restitution.unwrap_or(Options::default().restitution),
                step: params.step,
                ..Options::default()
            },
            ..Scene::default()
        };
        scene.colliders = vec![Vec::new(); scene.model.bodies.len()];
        let fit = match params.shapes.unwrap_or_default() {
            PlayShapes::Pieces => Fit::Pieces,
            PlayShapes::Hull => Fit::Hull,
        };
        let uses = uses(state, &doc, &map, &mut warnings);
        let recipe_key = (!s.model.is_stale()).then(|| s.model.evaluation_digest(&s.doc)).flatten().and_then(|digest| {
            let mut hash = Sha256::new();
            hash.update(b"SC-world-recipe-1");
            for (family, version) in solidcraft_kernel::result_versions::RESULT_VERSIONS {
                hash.update(family.name().as_bytes());
                hash.update(version.to_le_bytes());
            }
            let materials: Vec<_> =
                if params.contact_materials.is_empty() { Vec::new() } else { state.bodies.iter().map(|b| doc.body_material(&b.name)).collect() };
            serde_json::to_writer(&mut hash, &(digest, &scene.model, &scene.options, fit, params.floor, &uses, &params.contact_materials, materials))
                .ok()?;
            Some(<[u8; 32]>::from(hash.finalize()))
        });
        let mut seen = BTreeSet::new();
        let fetch = uses.iter().map(|u| u.body).filter(|k| seen.insert(*k)).collect();
        let mut built = Built {
            doc,
            map,
            joints,
            scene,
            warnings,
            gravity,
            powered,
            fit,
            contact_materials: params
                .contact_materials
                .iter()
                .map(|(name, c)| (name.clone(), ContactMaterial { friction: c.friction, restitution: c.restitution }))
                .collect(),
            floor: params.floor,
            uses,
            fetch,
            fetched: 0,
            mesh_of: BTreeMap::new(),
            mesh_by_hash: BTreeMap::new(),
            mesh_keys: Vec::new(),
            restoring: None,
            recipe_key,
            recipe: None,
            shapes: None,
            placing: None,
            world: None,
        };
        built.restoring = recipe_key.and_then(|key| {
            let blob = s.doc.play_world.get()?;
            let bytes = blob.strip_prefix(key.as_slice())?;
            let (checksum, payload) = bytes.split_at_checked(32)?;
            if checksum != &Sha256::digest(payload)[..] {
                return None;
            }
            solidcraft_physics::WorldRecipe::open(payload, &built.scene, built.uses.len())
        });
        Ok(built)
    }

    fn advance(&mut self, state: &solidcraft_doc::ModelState, work: &mut usize) -> Result<()> {
        let synchronous = *work > 100_000_000;
        let began = web_time::Instant::now();
        if self.world.is_some() {
            return Ok(());
        }
        if let Some(restoring) = self.restoring.as_mut() {
            loop {
                match restoring.advance() {
                    Ok(Some(world)) => {
                        self.scene.floor = restoring.floor();
                        self.world = Some(world);
                        self.fetched = self.fetch.len();
                        self.restoring = None;
                        return Ok(());
                    }
                    Ok(None) if synchronous || began.elapsed().as_millis() < 8 => {}
                    Ok(None) => return Ok(()),
                    Err(_) => {
                        self.restoring = None;
                        break;
                    }
                }
            }
        }
        if let Some(placing) = self.placing.as_mut() {
            while *work > 0 && (synchronous || began.elapsed().as_millis() < 8) {
                if !placing.place_next(&self.scene) {
                    if let Some(done) = self.placing.take() {
                        #[cfg(target_arch = "wasm32")]
                        {
                            let scene = &self.scene;
                            let mut hash = Sha256::new();
                            let inputs = (&self.mesh_keys, &scene.model, &scene.colliders, &scene.ground, scene.floor, &scene.options);
                            self.world = Some(if serde_json::to_writer(&mut hash, &inputs).is_ok() {
                                let key: [u8; 32] = hash.finalize().into();
                                let cached = solidcraft_physics::shape_worker::browser::initial_contacts(&key);
                                let world = done.finish_with_overlaps(scene, cached.as_deref());
                                if cached.is_none() {
                                    solidcraft_physics::shape_worker::browser::remember_contacts(&key, world.ignored());
                                }
                                world
                            } else {
                                done.finish(scene)
                            });
                        }
                        #[cfg(not(target_arch = "wasm32"))]
                        {
                            self.world = Some(done.finish(&self.scene));
                        }
                    }
                    break;
                }
                *work = work.saturating_sub(1);
                let (placed, total) = placing.progress();
                if !synchronous && placed == total {
                    break;
                }
            }
            return Ok(());
        }
        while *work > 0 && self.fetched < self.fetch.len() {
            if let Some((k, body)) = self.fetch.get(self.fetched).and_then(|k| state.bodies.get(*k).map(|body| (*k, body))) {
                let shown = body.mesh();
                let solidcraft_geom::Mesh { positions, triangles: faces, .. } = shown.as_ref();
                *work = work.saturating_sub(faces.len().max(1));
                // Imported duplicate definitions can share a collider fit while retaining
                // separate occurrences, contact materials and surface IDs.
                let mut hash = Sha256::new();
                hash.update((faces.len() as u64).to_le_bytes());
                for face in faces {
                    for i in face {
                        hash.update(i.to_le_bytes());
                    }
                }
                for p in positions {
                    for v in [p.x, p.y, p.z] {
                        hash.update(v.to_le_bytes());
                    }
                }
                let key: [u8; 32] = hash.finalize().into();
                let bucket = self.mesh_by_hash.entry(key).or_default();
                let meshes = &mut self.scene.meshes;
                let shared = bucket.iter().copied().find(|&i| meshes.get(i).is_some_and(|m| m.points == *positions && m.faces == *faces));
                let index = shared.unwrap_or_else(|| {
                    let i = meshes.len();
                    self.mesh_keys.push(key);
                    meshes.push(Mesh { points: positions.clone(), faces: faces.clone() });
                    bucket.push(i);
                    i
                });
                self.mesh_of.insert(k, index);
            }
            self.fetched += 1;
            if !synchronous && began.elapsed().as_millis() >= 8 {
                return Ok(());
            }
        }
        if self.fetched < self.fetch.len() || *work == 0 {
            return Ok(());
        }
        if self.shapes.is_none() {
            // Every mesh is here: where each goes, and whether anything fixed is there to land on.
            let mut landing = false;
            // Repeated occurrences share their definition's contact material.
            let materials: BTreeMap<_, _> = if self.contact_materials.is_empty() {
                BTreeMap::new()
            } else {
                self.fetch
                    .iter()
                    .filter_map(|k| {
                        let name = self.doc.body_material(&state.bodies.get(*k)?.name);
                        self.contact_materials.get(&name).copied().map(|material| (*k, material))
                    })
                    .collect()
            };
            for (source, u) in self.uses.iter().enumerate() {
                let Some(mesh) = self.mesh_of.get(&u.body).copied() else { continue };
                let contact = materials.get(&u.body).copied();
                let (origin, x, y, z) = u.frame;
                match u.carrier.and_then(|index| self.scene.colliders.get_mut(index)) {
                    Some(list) => list.push(Collider { mesh, source, contact, fit: self.fit, origin, x, y, z }),
                    None => {
                        landing = true;
                        self.scene.ground.push(Collider { mesh, source, contact, fit: Fit::Exact, origin, x, y, z });
                    }
                }
            }
            self.scene.floor = self.floor.unwrap_or(!landing);
            self.shapes = Some(Prepared::new(&self.scene));
        }
        if let Some(shapes) = self.shapes.as_mut() {
            if synchronous {
                shapes.make(&self.scene, *work);
            } else {
                // A frame can fit several simple ground pieces. Yield as soon as it hits
                // either budget or hands a moving piece to the browser worker.
                while *work > 0 && began.elapsed().as_millis() < 8 {
                    let Some(cost) = shapes.next_work(&self.scene) else { break };
                    #[cfg(target_arch = "wasm32")]
                    {
                        let before = shapes.progress();
                        if shapes.make_in_browser(&self.scene, &self.mesh_keys).map_err(|e| bad(PREPARE, e.to_string()))? {
                            if shapes.progress() == before {
                                break;
                            }
                            // This shape is already available. The elapsed-time budget
                            // still bounds deserialization and cache-miss ground fits.
                            *work = work.saturating_sub(1);
                            continue;
                        }
                    }
                    shapes.make(&self.scene, 1);
                    *work = work.saturating_sub(cost);
                }
            }
        }
        if self.shapes.as_ref().is_some_and(|shapes| shapes.next_work(&self.scene).is_none())
            && let Some(shapes) = self.shapes.take()
        {
            if self.recipe_key.is_some() {
                self.recipe = solidcraft_physics::WorldRecipe::capture(&self.scene, &shapes, &self.mesh_keys);
            }
            self.placing = Some(WorldBuilder::new(&self.scene, shapes).map_err(|e| bad(PREPARE, e.to_string()))?);
        }
        Ok(())
    }

    /// How far along it is: the share of the bodies meshed and of the shapes made.
    fn progress(&self) -> (f64, f64) {
        let part = |done: usize, of: usize| if of == 0 { 1.0 } else { done.min(of) as f64 / of as f64 };
        if let Some(r) = &self.restoring {
            let (done, total) = r.progress();
            return (part(done, total), part(done, total));
        }
        let shaped = if self.world.is_some() {
            1.0
        } else if let Some(builder) = &self.placing {
            let (placed, total) = builder.progress();
            0.9 + 0.1 * part(placed, total)
        } else {
            self.shapes.as_ref().map_or(0.0, |shapes| {
                let (made, wanted) = shapes.progress();
                0.9 * part(made, wanted)
            })
        };
        (part(self.fetched, self.fetch.len()), shaped)
    }

    fn ready(&self) -> bool {
        self.world.is_some()
    }
}

/// The parameters of a start, less what only paces its preparation.
fn start_params(doc: &Document, cmd: &'static str, p: &Value) -> Result<(StartParams, Value)> {
    let mut kept = p.clone();
    if let Some(map) = kept.as_object_mut() {
        map.remove("work");
    }
    let mut params = crate::schema::read::<StartParams>(cmd, &kept).map_err(said_by(cmd))?;
    // Numbers out of range are refused before anything is prepared for them.
    let options = Options {
        friction: params.friction.unwrap_or(Options::default().friction),
        restitution: params.restitution.unwrap_or(Options::default().restitution),
        step: params.step,
        ..Options::default()
    };
    for (name, c) in std::mem::take(&mut params.contact_materials) {
        let canonical = doc.material_name(&name).ok_or_else(|| bad(cmd, format!("unknown contact material: {name}")))?;
        ContactMaterial { friction: c.friction, restitution: c.restitution }.validate().map_err(|e| bad(cmd, format!("{name}: {e}")))?;
        if params.contact_materials.insert(canonical, c).is_some() {
            return Err(bad(cmd, format!("duplicate contact material: {name}")));
        }
    }
    options.validate().map_err(|e| bad(cmd, e.to_string()))?;
    // Changing the viewport while preparation is under way reuses the same physics world.
    if let Some(map) = kept.as_object_mut() {
        map.remove("game");
    }
    Ok((params, kept))
}

fn prepare(s: &mut Session, p: &Value) -> Result<Value> {
    let asked = crate::schema::read::<PrepareParams>(PREPARE, p)?;
    let work = match asked.work {
        Some(work) if (1..=100_000_000).contains(&work) => work,
        Some(_) => return Err(bad(PREPARE, "`work` must be 1 to 100000000")),
        None => WORK,
    };
    let (params, kept) = start_params(&s.doc, PREPARE, p)?;
    let mut setup = match s.play_setup.take() {
        Some(setup) if setup.fits(s, &kept) => setup,
        _ => Box::new(Setup::new(s, &kept)?),
    };
    let (done, total, ready) = setup.advance(s, &params, work).map_err(said_by(PREPARE))?;
    let (phase, completed, count) = match setup.built.as_deref() {
        None if setup.measured < setup.measure.len() => ("mass", setup.measured, setup.measure.len()),
        None => ("joints", 0, 1),
        Some(b) if let Some(r) = &b.restoring => {
            let (done, total) = r.progress();
            ("restore", done, total)
        }
        Some(b) if b.ready() => ("ready", 1, 1),
        Some(b) if let Some(builder) = &b.placing => {
            let (n, total) = builder.progress();
            if n == total { ("contacts", 0, 1) } else { ("install", n, total) }
        }
        Some(b) if let Some(shapes) = &b.shapes => {
            let (n, total) = shapes.progress();
            ("colliders", n, total)
        }
        Some(b) => ("mesh", b.fetched, b.fetch.len()),
    };
    s.play_setup = Some(setup);
    typed(PREPARE, PlayPrepared { ready, done, total, phase, completed, count, continuous: true })
}

fn start(s: &mut Session, p: &Value) -> Result<Value> {
    let (params, kept) = start_params(&s.doc, START, p)?;
    s.end_play();
    // What `play.prepare` has done for this design and these parameters is not done again.
    let (mut setup, prepared) = match s.play_setup.take() {
        Some(setup) if setup.fits(s, &kept) => (setup, true),
        _ => (Box::new(Setup::new(s, &kept)?), false),
    };
    while !setup.advance(s, &params, usize::MAX)?.2 {}
    let Some(built) = setup.built.take() else { return Err(bad(START, "play could not be prepared")) };
    let Built { doc, map, joints, scene, mut warnings, gravity, powered, world, uses, .. } = *built;
    let surfaces = uses.iter().map(|u| (u.occurrence, setup.state.bodies.get(u.body).map(|b| b.name.clone()).unwrap_or_default())).collect();
    let mut world = world.ok_or_else(|| bad(START, "play world was not prepared"))?;
    warnings.extend(world.notes().iter().cloned());

    let weight: f64 = scene.model.bodies.iter().map(|b| b.mass).sum::<f64>() * gravity.len().max(STANDARD_GRAVITY);
    let effort = (STRENGTH * weight, STRENGTH * weight * 1000.0);
    for (at, joint) in joints.iter().enumerate().filter(|(_, j)| powered.contains(&j.id)) {
        let now = world.joint_values(at);
        for (dof, value) in now.iter().enumerate() {
            if joint.follows.get(dof) == Some(&true) || joint.kind == assembly_joints::JointKind::Ball {
                continue;
            }
            let turning = joint.angular.get(dof) == Some(&true);
            let motor = Motor::Hold { value: *value, max_rate: if turning { TURN_RATE } else { world.unit() } };
            world.set_motor(Coord::new(at, dof), motor, Some(if turning { effort.1 } else { effort.0 })).map_err(|e| bad(START, e.to_string()))?;
        }
    }

    let mut bodies = vec![(IDENTITY, 0_usize); scene.model.bodies.len()];
    let mut names = vec![String::new(); scene.model.bodies.len()];
    for (group, placed) in &map.bodies {
        if let (Some(slot), Some(back)) = (bodies.get_mut(placed.index), mat_inverse(&frame_mat(placed.center, &placed.axes))) {
            *slot = (back, *group);
        }
        let first = map.groups.iter().find(|g| g.group == *group).and_then(|g| g.occurrences.first());
        if let (Some(slot), Some(o)) = (names.get_mut(placed.index), first.and_then(|id| doc.occurrences.iter().find(|o| o.id == *id))) {
            slot.clone_from(&o.name);
        }
    }
    let mut first = BTreeMap::new();
    for (index, o) in doc.occurrences.iter().enumerate() {
        first.entry(o.component).or_insert(index);
    }
    let carried: BTreeMap<u64, usize> =
        map.group_of.iter().filter_map(|(occurrence, group)| map.bodies.get(group).map(|placed| (*occurrence, placed.index))).collect();
    let shown = doc
        .occurrences
        .iter()
        .zip(&map.worlds)
        .map(|(o, world)| Shown {
            id: o.id,
            start: *world,
            parent: (o.parent != 0).then(|| first.get(&o.parent).copied()).flatten(),
            body: carried.get(&o.id).copied(),
        })
        .collect();
    let groups: Vec<PlayGroup> =
        map.groups.iter().map(|g| PlayGroup { group: g.group, occurrences: g.occurrences.clone(), mass_kg: g.mass_kg }).collect();

    // The world the steps are shown over: placed once, with no frame's moves.
    s.drag_preview = None;
    let placed = s.world_state()?;
    s.play_preview = Some(crate::PlayPreview { design: s.doc.clone(), world: placed, pending: s.pending_moves.clone(), poses: false, warm: None });
    let play = Running {
        revision: s.model_revision(),
        design: doc,
        world,
        bodies,
        names,
        surfaces,
        view: PlayView { game: params.game, ..PlayView::default() },
        shown,
        joints,
        groups,
        carried,
        effort,
        floor: scene.floor,
        aim: None,
    };
    let reply = PlayStarted {
        playing: true,
        groups: play.groups.iter().map(|g| PlayGroup { group: g.group, occurrences: g.occurrences.clone(), mass_kg: g.mass_kg }).collect(),
        joints: play.joint_reports(),
        ignored_pairs: play.pairs(play.world.ignored()),
        floor: play.floor,
        step_s: play.world.step(),
        prepared,
        warnings,
    };
    s.play = Some(Box::new(play));
    s.refresh_display();
    show(s);
    typed(START, reply)
}

/// The names of a joint kind's values, as the dynamics model has them.
fn solidcraft_dynamics_names(kind: Option<solidcraft_dynamics::JointKind>) -> &'static [&'static str] {
    kind.map_or(&[], solidcraft_dynamics::JointKind::values)
}

fn step(s: &mut Session, p: &Value) -> Result<Value> {
    let params = crate::schema::read::<StepParams>(STEP, p)?;
    let play = running(s, STEP)?;
    let taken = match (params.steps, params.seconds) {
        (Some(_), Some(_)) => return Err(bad(STEP, "give `seconds` or `steps`, not both")),
        (Some(steps), None) => {
            if !(1..=MAX_STEPS).contains(&steps) {
                return Err(bad(STEP, format!("`steps` must be 1 to {MAX_STEPS}")));
            }
            play.world.run(steps as usize).map(|()| steps as usize)
        }
        (None, Some(seconds)) => {
            if !(0.0..=1.0).contains(&seconds) {
                return Err(bad(STEP, "`seconds` must be 0 to 1"));
            }
            play.world.advance(seconds)
        }
        (None, None) => play.world.run(1).map(|()| 1),
    };
    let steps = match taken {
        Ok(steps) => steps,
        Err(e) => {
            s.end_play();
            return Err(bad(STEP, format!("{e}: play ended")));
        }
    };
    let reply = PlayStepped { time: play.world.time(), steps, moving: play.world.moving(), continuous: true };
    // No step taken (a frame shorter than one step): nothing moved to show.
    if steps > 0 {
        show(s);
    }
    typed(STEP, reply)
}

fn drive(s: &mut Session, p: &Value) -> Result<Value> {
    let params = crate::schema::read::<DriveParams>(DRIVE, p)?;
    let id = joint_id(s, Some(&Value::String(params.joint.0.clone())), DRIVE)?;
    let play = running(s, DRIVE)?;
    let index = params.index.unwrap_or(0);
    let (at, coord) = play.coord(DRIVE, id, index)?;
    let Some(joint) = play.joints.get(at) else { return Err(bad(DRIVE, "joint")) };
    if joint.follows.get(index) == Some(&true) {
        return Err(bad(DRIVE, "a motion link sets this value: drive the link's driver"));
    }
    let turning = joint.angular.get(index) == Some(&true);
    let ahead = joint.ahead.get(index).copied().unwrap_or(0.0);
    let now = play.world.joint_values(at).get(index).copied().unwrap_or(0.0);
    let fine = |key: &str, v: f64| if v.is_finite() && v.abs() < 1e9 { Ok(v) } else { Err(bad(DRIVE, format!("`{key}` must be a number"))) };
    let most = match params.max_rate {
        Some(rate) => given_value(fine("max_rate", rate)?.abs(), turning),
        None => {
            if turning {
                TURN_RATE
            } else {
                play.world.unit()
            }
        }
    };
    let asked = [params.value.is_some(), params.rate.is_some(), params.hold == Some(true), params.free == Some(true)].iter().filter(|x| **x).count();
    if asked != 1 {
        return Err(bad(DRIVE, "give one of `value`, `rate`, `hold: true` or `free: true`"));
    }
    let motor = if let Some(value) = params.value {
        Motor::Hold { value: given_value(fine("value", value)?, turning) - ahead, max_rate: most }
    } else if let Some(rate) = params.rate {
        Motor::Rate { rate: given_value(fine("rate", rate)?, turning) }
    } else if params.hold == Some(true) {
        Motor::Hold { value: now, max_rate: most }
    } else {
        Motor::Free
    };
    // N·m and N to mN·mm and mN.
    let effort = match params.effort {
        Some(e) if e.is_finite() && e >= 0.0 => e * if turning { 1e6 } else { 1e3 },
        Some(_) => return Err(bad(DRIVE, "`effort` must be a number, not negative")),
        None => {
            if turning {
                play.effort.1
            } else {
                play.effort.0
            }
        }
    };
    play.world.set_motor(coord, motor, Some(effort)).map_err(|e| bad(DRIVE, e.to_string()))?;
    let name = match motor {
        Motor::Free => "free",
        Motor::Rate { .. } => "rate",
        Motor::Hold { .. } => "hold",
    };
    typed(DRIVE, PlayDriven { joint: id, index, motor: name.to_owned(), value: shown_value(now + ahead, turning), continuous: true })
}

fn held(play: &Running) -> PlayHeld {
    let point = play.world.grabbed().map(arr);
    PlayHeld { held: point.is_some(), point, continuous: true }
}

fn grab(s: &mut Session, p: &Value) -> Result<Value> {
    let params = crate::schema::read::<GrabParams>(GRAB, p)?;
    let occurrence = occurrence_id(s, Some(&Value::String(params.occurrence.0.clone())), GRAB)?;
    let at = point(GRAB, "point", params.point)?;
    let strength = match params.strength {
        Some(n) if n.is_finite() && n > 0.0 => Some(n * 1e3),
        Some(_) => return Err(bad(GRAB, "`strength` must be a positive number of newtons")),
        None => None,
    };
    let play = running(s, GRAB)?;
    let Some(body) = play.carried.get(&occurrence).copied() else {
        return Err(bad(GRAB, "that part does not move in play: it is grounded, fixed to a grounded part, or in the root component"));
    };
    play.world.grab(body, at, strength);
    typed(GRAB, held(play))
}

fn drag(s: &mut Session, p: &Value) -> Result<Value> {
    let params = crate::schema::read::<DragParams>(DRAG, p)?;
    let to = point(DRAG, "to", params.to)?;
    let play = running(s, DRAG)?;
    if play.world.grabbed().is_none() {
        return Err(bad(DRAG, "nothing is held: play.grab a part first"));
    }
    play.world.drag(to);
    typed(DRAG, held(play))
}

fn release(s: &mut Session, p: &Value) -> Result<Value> {
    crate::schema::read::<NoParams>(RELEASE, p)?;
    let play = running(s, RELEASE)?;
    play.world.release();
    typed(RELEASE, held(play))
}

fn reach(s: &mut Session, p: &Value) -> Result<Value> {
    let params = crate::schema::read::<ReachParams>(REACH, p)?;
    let occurrence = occurrence_id(s, Some(&Value::String(params.occurrence.0.clone())), REACH)?;
    let from = params.point.map(|at| point(REACH, "point", at)).transpose()?;
    let to = point(REACH, "to", params.to)?;
    let state = s.model.state();
    let play = running(s, REACH)?;
    // The design with its joints where play has them, and the point in the part's own coordinates.
    let powered: BTreeSet<u64> = play
        .joints
        .iter()
        .enumerate()
        .filter(|(at, j)| {
            (0..j.angular.len()).any(|dof| matches!(play.world.motor(Coord::new(*at, dof)), Some(Motor::Hold { .. } | Motor::Rate { .. })))
        })
        .map(|(_, j)| j.id)
        .collect();
    if powered.is_empty() {
        return Err(bad(REACH, "no joint is powered: play.drive a joint with `hold: true` first, or start play with `powered`"));
    }
    let mut doc = (*play.design).clone();
    for (at, played) in play.joints.iter().enumerate() {
        let now = play.values(at);
        if let Some(joint) = doc.assembly.joints.iter_mut().find(|j| j.id == played.id) {
            for (slot, value) in joint.values.iter_mut().zip(&now) {
                *slot = *value;
            }
        }
    }
    let solved = assembly_joints::solve(&doc, &state);
    if !solved.world.is_empty() {
        doc.apply_joint_solution(&solved);
    }
    let back =
        play.occurrence_now(occurrence).and_then(|m| mat_inverse(&m)).ok_or_else(|| bad(REACH, "that occurrence is not placed in the design"))?;
    let local = match (from, play.aim) {
        (Some(from), _) => apply_point(&back, from),
        (None, Some((aimed, local))) if aimed == occurrence => local,
        (None, _) => return Err(bad(REACH, "`point` must be [x, y, z] the first time an occurrence reaches")),
    };
    play.aim = Some((occurrence, local));
    let asked = assembly_joints::Reach {
        occurrence,
        point: local,
        to,
        axis: None,
        joints: Some(powered.clone()),
        path: Vec::new(),
        scope: Default::default(),
    };
    let reached = assembly_joints::reach(&doc, &state, &asked).map_err(|e| bad(REACH, e))?;
    let mut targets = Vec::new();
    for (id, values) in &reached.values {
        let Some(at) = play.joints.iter().position(|j| j.id == *id) else { continue };
        let Some(joint) = play.joints.get(at) else { continue };
        if !powered.contains(id) {
            continue;
        }
        for (dof, value) in values.iter().enumerate() {
            let coord = Coord::new(at, dof);
            let (Some(turning), Some(ahead)) = (joint.angular.get(dof), joint.ahead.get(dof)) else { continue };
            let most = match play.world.motor(coord) {
                Some(Motor::Hold { max_rate, .. }) => max_rate,
                Some(Motor::Rate { .. }) => {
                    if *turning {
                        TURN_RATE
                    } else {
                        play.world.unit()
                    }
                }
                _ => continue,
            };
            let effort = if *turning { play.effort.1 } else { play.effort.0 };
            play.world.set_motor(coord, Motor::Hold { value: value - ahead, max_rate: most }, Some(effort)).map_err(|e| bad(REACH, e.to_string()))?;
        }
        targets.push(ReachTarget { joint: *id, values: values.iter().zip(&joint.angular).map(|(v, a)| shown_value(*v, *a)).collect() });
    }
    let short = !reached.limits.is_empty() || reached.stopped_by_loop.is_some();
    typed(REACH, PlayReached { reached: !short, targets, continuous: true })
}

fn view(s: &mut Session, p: &Value) -> Result<Value> {
    let params = crate::schema::read::<ViewParams>(VIEW, p)?;
    if params.lod_px.is_some_and(|v| !(0.75..=8.0).contains(&v)) {
        return Err(bad(VIEW, "lod_px must be 0.75 to 8 pixels"));
    }
    let view = &mut running(s, VIEW)?.view;
    if let Some(v) = params.game {
        view.game = v;
    }
    if let Some(v) = params.contact_map {
        view.contact_map = v;
    }
    if let Some(v) = params.lod_px {
        view.lod_px = v;
    }
    typed(VIEW, *view)
}

fn state(s: &mut Session, p: &Value) -> Result<Value> {
    let params = crate::schema::read::<StateParams>(STATE, p)?;
    if !s.playing() {
        return typed(
            STATE,
            PlayState {
                playing: false,
                time: None,
                moving: None,
                groups: Vec::new(),
                joints: Vec::new(),
                touching: Vec::new(),
                contacts: params.contacts.then(Vec::new),
                contacts_truncated: params.contacts.then_some(false),
            },
        );
    }
    let play = running(s, STATE)?;
    let groups = if params.compact {
        Vec::new()
    } else {
        let moved = play.moved();
        play.bodies
            .iter()
            .zip(&moved)
            .filter_map(|((back, group), by)| {
                // The group's own frame: where its body's starting frame, which `back` undoes, is now.
                let start = mat_inverse(back)?;
                let (origin, x, y, z) = frame_parts(&mat_mul(by, &start));
                Some(PlayPose { group: *group, origin: arr(origin), x: arr(x), y: arr(y), z: arr(z) })
            })
            .collect()
    };
    let (contacts, contacts_truncated) = if params.contacts {
        let (loads, truncated) = play.world.contact_loads();
        let contacts = loads
            .into_iter()
            .filter_map(|load| {
                let (occurrence, body) = play.surfaces.get(load.source)?;
                Some(SurfaceLoad {
                    occurrence: *occurrence,
                    body: body.clone(),
                    local_mm: load.local_mm,
                    world_mm: load.world_mm,
                    current_n: load.current_n,
                    peak_n: load.peak_n,
                    peak_time: load.peak_time,
                    peak_mpa: load.peak_n / solidcraft_physics::PATCH_AREA_MM2,
                })
            })
            .collect();
        (Some(contacts), Some(truncated))
    } else {
        (None, None)
    };
    typed(
        STATE,
        PlayState {
            playing: true,
            time: Some(play.world.time()),
            moving: Some(play.world.moving()),
            groups,
            joints: play.joint_reports(),
            contacts,
            contacts_truncated,
            touching: if params.compact { Vec::new() } else { play.pairs(&play.world.touching()) },
        },
    )
}

fn stop(s: &mut Session, p: &Value) -> Result<Value> {
    crate::schema::read::<NoParams>(STOP, p)?;
    let preparing = s.play_setup.take().is_some();
    let time = if preparing && !s.playing() { 0.0 } else { running(s, STOP)?.world.time() };
    s.end_play();
    typed(STOP, PlayStopped { playing: false, time })
}

#[cfg(test)]
#[path = "play_tests.rs"]
mod tests;
