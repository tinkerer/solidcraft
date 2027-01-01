//! The built-in demo, played when the player is given no game: a spinning cube with a small cube
//! circling it, over a floor. Space (or the left mouse button, or a gamepad's south button)
//! spins it faster and throws off a spark; WASD or the arrow keys (or the left stick) slide it about.
//!
//! It is made in code, so it needs no files, and it exercises what a real game does: a baked
//! model, a parent and child, a camera, a light, an input map and Rust behaviours.
use game_core::{
    BakedMesh, BakedModel, BakedPart, Behaviour, BehaviourSource, CadModel, Camera, Component, Game, GameObject, InputAction, InputBinding, InputMap,
    Light, MaterialRef, ObjectId, Prefab, Projection, Scene, ScriptLanguage, Transform,
};
use serde_json::{Map, Value, json};

use crate::PlayerError;
use crate::bundle::Bundle;
use crate::frame::look_rotation;

/// The demo cube's design path (no file: [`cube_model`] bakes it in code).
pub const CUBE_DESIGN: &str = "builtin/cube.sc";

/// A cube of side `size` metres centred on the origin, as the build step would bake it: flat
/// normals, a UV square per face, and per-triangle face names.
pub fn cube_mesh(size: f32) -> BakedMesh {
    let h = size / 2.0;
    // (normal, u axis, v axis, name)
    let faces: [([f32; 3], [f32; 3], [f32; 3], &str); 6] = [
        ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], "Right"),
        ([-1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, 1.0], "Left"),
        ([0.0, 1.0, 0.0], [-1.0, 0.0, 0.0], [0.0, 0.0, 1.0], "Back"),
        ([0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0], "Front"),
        ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], "Top"),
        ([0.0, 0.0, -1.0], [1.0, 0.0, 0.0], [0.0, -1.0, 0.0], "Bottom"),
    ];
    let mut m = BakedMesh::default();
    for (fi, (n, u, v, name)) in faces.iter().enumerate() {
        let base = m.positions.len() as u32;
        for (su, sv) in [(-1.0f32, -1.0f32), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            m.positions.push([0, 1, 2].map(|k| (n[k] + su * u[k] + sv * v[k]) * h));
            m.normals.push(*n);
            m.uvs.push([(su + 1.0) / 2.0, (sv + 1.0) / 2.0]);
        }
        m.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        m.triangle_faces.extend_from_slice(&[fi as u32, fi as u32]);
        m.face_names.push((*name).to_owned());
    }
    m
}

/// The cube baked as a one-part model.
pub fn cube_model() -> BakedModel {
    BakedModel {
        design: CUBE_DESIGN.to_owned(),
        source_digest: "builtin".to_owned(),
        parts: vec![BakedPart {
            path: "Cube".to_owned(),
            mesh: cube_mesh(1.0),
            cad_material: Some("Aluminium".to_owned()),
            mass: Some(2.7),
            center_of_mass: Some([0.0; 3]),
            ..BakedPart::default()
        }],
        joints: Vec::new(),
    }
}

fn rust_behaviour(entry: &str, props: Value) -> Component {
    let properties = match props {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    Component::Behaviour(Behaviour {
        source: BehaviourSource::Script { language: ScriptLanguage::Rust, entry: entry.to_owned() },
        properties,
        enabled: true,
    })
}

fn cube(design_part: &str) -> Component {
    Component::CadModel(CadModel { design: CUBE_DESIGN.to_owned(), part: design_part.to_owned(), ..CadModel::default() })
}

fn material(hex: &str) -> Component {
    Component::Material(MaterialRef { id: hex.to_owned(), face_overrides: Vec::new() })
}

fn action(name: &str, positive: &[&str], negative: &[&str]) -> InputAction {
    let b = |v: &[&str]| v.iter().map(|s| InputBinding((*s).to_owned())).collect();
    InputAction { name: name.to_owned(), positive: b(positive), negative: b(negative) }
}

/// The demo game.
pub fn demo_game() -> Game {
    let mut scene = Scene::new("demo");
    let eye = [0.0, -4.5, 2.6];
    let camera = GameObject::new(ObjectId(1), "Camera")
        .at(Transform { translation: eye, rotation: look_rotation(eye, [0.0, 0.0, 0.2]), scale: [1.0; 3] })
        .with(Component::Camera(Camera { projection: Projection::Perspective { fov_y: 50f64.to_radians() }, ..Camera::default() }));
    let sun_from = [2.0, -3.0, 5.0];
    let sun = GameObject::new(ObjectId(2), "Sun")
        .at(Transform { translation: sun_from, rotation: look_rotation(sun_from, [0.0; 3]), scale: [1.0; 3] })
        .with(Component::Light(Light::default()));
    let floor = GameObject::new(ObjectId(3), "Floor")
        .at(Transform { translation: [0.0, 0.0, -0.9], scale: [6.0, 6.0, 0.1], ..Transform::IDENTITY })
        .with(cube(""))
        .with(material("#59606b"));
    let spinner = GameObject::new(ObjectId(4), "Cube")
        .at(Transform::from_axis_angle([1.0, 1.0, 0.0], 0.5))
        .with(cube(""))
        .with(material("#e0803a"))
        .with(rust_behaviour("spin", json!({ "axis": [0.0, 0.0, 1.0], "speed": 1.2, "boost_action": "boost", "boost": 4.0 })))
        .with(rust_behaviour("move", json!({ "speed": 1.5, "limit": 2.0 })))
        .with(rust_behaviour("emit", json!({ "action": "boost", "prefab": "spark", "offset": [0.0, 0.0, 0.9] })));
    let mut moon = GameObject::new(ObjectId(5), "Moon")
        .at(Transform { translation: [1.1, 0.0, 0.0], scale: [0.3; 3], ..Transform::IDENTITY })
        .with(cube("Cube"))
        .with(material("#4a90d9"))
        .with(rust_behaviour("spin", json!({ "axis": [1.0, 0.0, 0.0], "speed": -3.0 })));
    moon.parent = Some(ObjectId(4));
    for o in [camera, sun, floor, spinner, moon] {
        // The ids above are unique and parents come first, so these never fail; a failure
        // would only leave the demo with fewer objects.
        let _ = scene.add(o);
    }
    let spark = GameObject::new(ObjectId(1), "Spark")
        .at(Transform { scale: [0.15; 3], ..Transform::IDENTITY })
        .with(cube(""))
        .with(material("#f2d04b"))
        .with(rust_behaviour("lifetime", json!({ "seconds": 0.5 })));
    Game {
        name: "Spinning cube".to_owned(),
        start_scene: "demo".to_owned(),
        scenes: vec![scene],
        prefabs: vec![Prefab { name: "spark".to_owned(), objects: vec![spark] }],
        input: InputMap {
            actions: vec![
                action("boost", &["key:Space", "mouse:left", "pad:south"], &[]),
                action("move_x", &["key:D", "key:Right", "axis:pad_left_x"], &["key:A", "key:Left"]),
                action("move_y", &["key:W", "key:Up", "axis:pad_left_y"], &["key:S", "key:Down"]),
            ],
        },
        ..Game::default()
    }
}

/// The demo as a bundle.
pub fn demo_bundle() -> Result<Bundle, PlayerError> {
    Bundle::new(demo_game(), vec![cube_model()], "built-in demo")
}

/// Writes the demo as a game folder (`game.json`, `baked/cube.json`) with a `player.json` for
/// the web player beside them: a sample of the layout the build step writes.
#[cfg(not(target_arch = "wasm32"))]
pub fn export(dir: &std::path::Path) -> Result<(), PlayerError> {
    let err = |p: &std::path::Path, e: std::io::Error| PlayerError::Read { path: p.display().to_string(), message: e.to_string() };
    let baked = dir.join("baked");
    std::fs::create_dir_all(&baked).map_err(|e| err(&baked, e))?;
    let game = demo_game().to_json()?;
    let model = serde_json::to_string(&cube_model()).map_err(|e| PlayerError::Bundle(e.to_string()))?;
    let manifest = crate::bundle::WebManifest { game: Some("game.json".into()), baked: vec!["baked/cube.json".into()], ..Default::default() };
    let manifest = serde_json::to_string_pretty(&manifest).map_err(|e| PlayerError::Bundle(e.to_string()))?;
    for (path, text) in [(dir.join("game.json"), game), (baked.join("cube.json"), model), (dir.join("player.json"), manifest)] {
        std::fs::write(&path, text).map_err(|e| err(&path, e))?;
    }
    Ok(())
}
