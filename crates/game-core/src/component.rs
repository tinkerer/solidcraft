//! What an object is and does. Components are plain data; systems in other crates give them
//! behaviour (rendering in `game-render`, physics in `game-physics`, scripts in `game-script`,
//! Logic Graphs in `game-logic`).
use serde::{Deserialize, Serialize};

use crate::Vec3;

/// One part of a game object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Component {
    /// Geometry from a SolidCraft design, baked to meshes and colliders at build time.
    CadModel(CadModel),
    /// The surface look, from `game-material`.
    Material(MaterialRef),
    Camera(Camera),
    Light(Light),
    RigidBody(RigidBody),
    Collider(Collider),
    /// A behaviour: a Logic Graph, a TypeScript module or a Rust behaviour.
    Behaviour(Behaviour),
    AudioSource(AudioSource),
    /// Anything a crate defines for itself (ERP stations, RTS units, …): its `kind` names the
    /// owner, `data` is the owner's own JSON. Unknown kinds load and save untouched.
    Custom {
        kind: String,
        data: serde_json::Value,
    },
}

impl Component {
    /// A short name for inspectors and messages.
    pub fn kind(&self) -> &str {
        match self {
            Component::CadModel(_) => "cad_model",
            Component::Material(_) => "material",
            Component::Camera(_) => "camera",
            Component::Light(_) => "light",
            Component::RigidBody(_) => "rigid_body",
            Component::Collider(_) => "collider",
            Component::Behaviour(_) => "behaviour",
            Component::AudioSource(_) => "audio_source",
            Component::Custom { kind, .. } => kind,
        }
    }
}

/// A design (by path or URL relative to the game) and, optionally, one body, component or
/// configuration in it.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CadModel {
    /// The `.sc` design, relative to the game's folder (`models/tank.sc`).
    pub design: String,
    /// A body or component path inside the design (`Hull`, `Turret/Barrel`); empty: all of it.
    pub part: String,
    /// A named configuration of the design, if it has configurations.
    pub configuration: Option<String>,
    /// Keep the design's assembly joints as game joints (turret yaw, barrel pitch, wheels).
    pub keep_joints: bool,
    /// Mesh detail for display, as a chord tolerance in millimetres (0: the build's default).
    pub tolerance_mm: f64,
}

/// A material by id in the game's material library.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MaterialRef {
    pub id: String,
    /// Faces of the CAD model (by persistent face name) that use another material.
    pub face_overrides: Vec<(String, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Projection {
    /// Vertical field of view in radians.
    Perspective { fov_y: f64 },
    /// Half the view's height in metres.
    Orthographic { half_height: f64 },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Camera {
    pub projection: Projection,
    pub near: f64,
    pub far: f64,
    /// The highest-priority active camera renders the Game View.
    pub priority: i32,
    /// Where on the screen it draws, as `[x, y, w, h]` in 0..1 (split screen, minimaps).
    pub viewport: [f64; 4],
    pub clear_color: [f32; 4],
}

impl Default for Camera {
    fn default() -> Self {
        Camera {
            projection: Projection::Perspective { fov_y: 60f64.to_radians() },
            near: 0.05,
            far: 5000.0,
            priority: 0,
            viewport: [0.0, 0.0, 1.0, 1.0],
            clear_color: [0.05, 0.06, 0.08, 1.0],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LightKind {
    #[default]
    Directional,
    Point,
    Spot,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Light {
    pub kind: LightKind,
    pub color: [f32; 3],
    /// Lux for directional lights, lumens for point and spot lights.
    pub intensity: f32,
    pub range: f64,
    pub spot_angle: f64,
    pub shadows: bool,
}

impl Default for Light {
    fn default() -> Self {
        Light { kind: LightKind::Directional, color: [1.0; 3], intensity: 10_000.0, range: 50.0, spot_angle: 0.6, shadows: true }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BodyKind {
    #[default]
    Dynamic,
    Kinematic,
    Static,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RigidBody {
    pub kind: BodyKind,
    /// Kilograms; `None`: measured from the CAD model's volume and material density.
    pub mass: Option<f64>,
    pub linear_damping: f64,
    pub angular_damping: f64,
    pub gravity_scale: Option<f64>,
    pub initial_velocity: Vec3,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "shape", rename_all = "snake_case")]
pub enum ColliderShape {
    /// Fitted from the object's CAD model (convex pieces for moving bodies, exact mesh for static).
    FromCad,
    Box {
        half_extents: Vec3,
    },
    Sphere {
        radius: f64,
    },
    Capsule {
        half_height: f64,
        radius: f64,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Collider {
    pub shape: ColliderShape,
    /// A trigger reports overlaps and does not push.
    pub trigger: bool,
    /// Friction and restitution; `None`: from the physical material.
    pub friction: Option<f64>,
    pub restitution: Option<f64>,
}

impl Default for Collider {
    fn default() -> Self {
        Collider { shape: ColliderShape::FromCad, trigger: false, friction: None, restitution: None }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScriptLanguage {
    TypeScript,
    Rust,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum BehaviourSource {
    /// A Logic Graph in the game's `graphs/` folder.
    Graph { graph: String },
    /// A script: TypeScript module path, or the registered name of a Rust behaviour.
    Script { language: ScriptLanguage, entry: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Behaviour {
    #[serde(flatten)]
    pub source: BehaviourSource,
    /// Values the behaviour exposes to the inspector (speed, health, …).
    #[serde(default)]
    pub properties: serde_json::Map<String, serde_json::Value>,
    #[serde(default = "yes")]
    pub enabled: bool,
}

fn yes() -> bool {
    true
}

/// A sound an object plays (the audio wiki page: `docs/game-engine/wiki/audio.md`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioSource {
    /// A sound file in the game's `sounds/` folder (`sounds/boom.wav`, or just `boom.wav`), a
    /// procedural sound description there (`sounds/engine.synth.json`), or a procedural sound
    /// written inline (`synth:engine?rpm=900&cylinders=6`).
    pub clip: String,
    /// Loudness, 0..=4 (1 is the clip as made).
    pub volume: f32,
    /// Playback speed and pitch, 1 as made, 2 an octave up.
    pub pitch: f32,
    pub looping: bool,
    pub play_on_start: bool,
    /// Heard from where the object is, relative to the listening camera.
    pub spatial: bool,
    /// Metres within which a spatial sound plays at full volume.
    pub min_distance: f32,
    /// Metres beyond which a spatial sound is silent.
    pub max_distance: f32,
}

impl Default for AudioSource {
    fn default() -> Self {
        AudioSource {
            clip: String::new(),
            volume: 1.0,
            pitch: 1.0,
            looping: false,
            play_on_start: false,
            spatial: false,
            min_distance: 1.0,
            max_distance: 100.0,
        }
    }
}
