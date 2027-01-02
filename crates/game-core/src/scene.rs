//! Games, scenes, objects and prefabs, and the checks a loaded file must pass.
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{Component, GameError, InputMap, MAX_COMPONENTS, MAX_DEPTH, MAX_OBJECTS, Transform, Vec3};

/// An object's id, unique within its scene and stable across saves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ObjectId(pub u64);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GameObject {
    pub id: ObjectId,
    pub name: String,
    #[serde(default)]
    pub parent: Option<ObjectId>,
    #[serde(default)]
    pub transform: Transform,
    #[serde(default)]
    pub components: Vec<Component>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default = "yes")]
    pub active: bool,
    /// The prefab this object was made from, if any (its edits are overrides of the prefab).
    #[serde(default)]
    pub prefab: Option<String>,
}

fn yes() -> bool {
    true
}

impl GameObject {
    pub fn new(id: ObjectId, name: impl Into<String>) -> Self {
        GameObject {
            id,
            name: name.into(),
            parent: None,
            transform: Transform::IDENTITY,
            components: Vec::new(),
            tags: Vec::new(),
            active: true,
            prefab: None,
        }
    }

    pub fn with(mut self, c: Component) -> Self {
        self.components.push(c);
        self
    }

    pub fn at(mut self, t: Transform) -> Self {
        self.transform = t;
        self
    }

    /// The first component of this kind (`"camera"`, `"rigid_body"`, a custom kind).
    pub fn component(&self, kind: &str) -> Option<&Component> {
        self.components.iter().find(|c| c.kind() == kind)
    }

    pub fn component_mut(&mut self, kind: &str) -> Option<&mut Component> {
        self.components.iter_mut().find(|c| c.kind() == kind)
    }

    pub fn has_tag(&self, tag: &str) -> bool {
        self.tags.iter().any(|t| t == tag)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SceneSettings {
    /// m/s².
    pub gravity: Vec3,
    /// Seconds per simulation step.
    pub fixed_dt: f64,
    pub ambient: [f32; 3],
    /// An environment map in the game's `textures/` folder, if any: an equirectangular Radiance
    /// `.hdr` (+Z up) that lights the scene and, with `environment_background`, is its sky.
    pub environment: Option<String>,
    /// Multiplies the environment map's light.
    pub environment_intensity: f32,
    /// Turns the environment map about +Z, radians.
    pub environment_rotation: f32,
    /// Draws the environment map as the sky.
    pub environment_background: bool,
    /// Blurs that sky, 0 (sharp) to 1.
    pub environment_blur: f32,
    pub bloom: BloomSettings,
}

impl Default for SceneSettings {
    fn default() -> Self {
        SceneSettings {
            gravity: [0.0, 0.0, -9.81],
            fixed_dt: 1.0 / 60.0,
            ambient: [0.2, 0.2, 0.22],
            environment: None,
            environment_intensity: 1.0,
            environment_rotation: 0.0,
            environment_background: true,
            environment_blur: 0.0,
            bloom: BloomSettings::default(),
        }
    }
}

/// Light bleeding around the brightest parts of the picture (lamps, emissive parts, glints).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BloomSettings {
    pub enabled: bool,
    /// Brightness (linear, before tone mapping) where bloom starts.
    pub threshold: f32,
    /// Width of the soft ramp around the threshold.
    pub knee: f32,
    /// How much of the blurred light is added back.
    pub intensity: f32,
    /// How far it spreads, 0..1.
    pub radius: f32,
}

impl Default for BloomSettings {
    fn default() -> Self {
        BloomSettings { enabled: false, threshold: 1.2, knee: 0.4, intensity: 0.6, radius: 1.0 }
    }
}

/// A tree of objects: a level, a menu, a test arena.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Scene {
    pub name: String,
    pub settings: SceneSettings,
    pub objects: Vec<GameObject>,
}

impl Scene {
    pub fn new(name: impl Into<String>) -> Self {
        Scene { name: name.into(), ..Scene::default() }
    }

    /// An id no object uses yet.
    pub fn next_id(&self) -> ObjectId {
        ObjectId(self.objects.iter().map(|o| o.id.0).max().map_or(1, |m| m.saturating_add(1)))
    }

    pub fn get(&self, id: ObjectId) -> Option<&GameObject> {
        self.objects.iter().find(|o| o.id == id)
    }

    pub fn get_mut(&mut self, id: ObjectId) -> Option<&mut GameObject> {
        self.objects.iter_mut().find(|o| o.id == id)
    }

    pub fn find(&self, name: &str) -> Option<&GameObject> {
        self.objects.iter().find(|o| o.name == name)
    }

    pub fn children(&self, id: ObjectId) -> impl Iterator<Item = &GameObject> {
        self.objects.iter().filter(move |o| o.parent == Some(id))
    }

    pub fn roots(&self) -> impl Iterator<Item = &GameObject> {
        self.objects.iter().filter(|o| o.parent.is_none())
    }

    /// Adds an object; its parent, if any, must already be in the scene.
    pub fn add(&mut self, object: GameObject) -> Result<ObjectId, GameError> {
        if self.objects.len() >= MAX_OBJECTS {
            return Err(GameError::TooManyObjects { max: MAX_OBJECTS });
        }
        if self.get(object.id).is_some() {
            return Err(GameError::DuplicateId(object.id));
        }
        if let Some(p) = object.parent
            && self.get(p).is_none()
        {
            return Err(GameError::NoObject(p));
        }
        if object.components.len() > MAX_COMPONENTS {
            return Err(GameError::TooManyComponents(object.id, MAX_COMPONENTS));
        }
        if !object.transform.is_finite() {
            return Err(GameError::NotFinite { field: "transform" });
        }
        let id = object.id;
        self.objects.push(object);
        Ok(id)
    }

    /// Removes an object and everything under it; returns the removed ids.
    pub fn remove(&mut self, id: ObjectId) -> Result<Vec<ObjectId>, GameError> {
        if self.get(id).is_none() {
            return Err(GameError::NoObject(id));
        }
        let mut gone = BTreeSet::from([id]);
        loop {
            let before = gone.len();
            for o in &self.objects {
                if o.parent.is_some_and(|p| gone.contains(&p)) {
                    gone.insert(o.id);
                }
            }
            if gone.len() == before {
                break;
            }
        }
        self.objects.retain(|o| !gone.contains(&o.id));
        Ok(gone.into_iter().collect())
    }

    /// Moves `child` under `parent` (`None`: to the root), refusing loops.
    pub fn set_parent(&mut self, child: ObjectId, parent: Option<ObjectId>) -> Result<(), GameError> {
        if self.get(child).is_none() {
            return Err(GameError::NoObject(child));
        }
        if let Some(p) = parent {
            if self.get(p).is_none() {
                return Err(GameError::NoObject(p));
            }
            let mut at = Some(p);
            let mut depth = 0;
            while let Some(a) = at {
                if a == child {
                    return Err(GameError::ParentLoop { child, parent: p });
                }
                depth += 1;
                if depth > MAX_DEPTH {
                    return Err(GameError::TooDeep(child, MAX_DEPTH));
                }
                at = self.get(a).and_then(|o| o.parent);
            }
        }
        if let Some(o) = self.get_mut(child) {
            o.parent = parent;
        }
        Ok(())
    }

    /// The object's transform in scene space (its parents' transforms applied).
    pub fn world_transform(&self, id: ObjectId) -> Result<Transform, GameError> {
        let mut chain = Vec::new();
        let mut at = Some(id);
        while let Some(a) = at {
            let o = self.get(a).ok_or(GameError::NoObject(a))?;
            chain.push(o.transform);
            if chain.len() > MAX_DEPTH {
                return Err(GameError::TooDeep(id, MAX_DEPTH));
            }
            at = o.parent;
        }
        Ok(chain.iter().rev().fold(Transform::IDENTITY, |acc, t| acc.mul(t)))
    }

    /// Checks a scene read from a file: unique ids, parents that exist, no loops, finite numbers,
    /// sizes within bounds.
    pub fn validate(&self) -> Result<(), GameError> {
        if self.objects.len() > MAX_OBJECTS {
            return Err(GameError::TooManyObjects { max: MAX_OBJECTS });
        }
        validate_objects(&self.objects)
    }
}

/// Unique ids, parents that exist, no loops, finite transforms, component counts within bounds.
pub(crate) fn validate_objects(objects: &[GameObject]) -> Result<(), GameError> {
    let mut parent: BTreeMap<ObjectId, Option<ObjectId>> = BTreeMap::new();
    for o in objects {
        if parent.insert(o.id, o.parent).is_some() {
            return Err(GameError::DuplicateId(o.id));
        }
        if o.components.len() > MAX_COMPONENTS {
            return Err(GameError::TooManyComponents(o.id, MAX_COMPONENTS));
        }
        if !o.transform.is_finite() {
            return Err(GameError::NotFinite { field: "transform" });
        }
    }
    // Each object's depth once known, so the walk is linear in the object count.
    let mut depth: BTreeMap<ObjectId, usize> = BTreeMap::new();
    for o in objects {
        let mut chain = vec![o.id];
        let mut at = o.parent;
        let base = loop {
            let Some(a) = at else { break 0 };
            if let Some(d) = depth.get(&a) {
                break *d + 1;
            }
            let p = parent.get(&a).ok_or(GameError::NoObject(a))?;
            if chain.contains(&a) || chain.len() > MAX_DEPTH {
                return Err(GameError::ParentLoop { child: o.id, parent: a });
            }
            chain.push(a);
            at = *p;
        };
        for (i, id) in chain.iter().rev().enumerate() {
            let d = base + i;
            if d > MAX_DEPTH {
                return Err(GameError::TooDeep(*id, MAX_DEPTH));
            }
            depth.insert(*id, d);
        }
    }
    Ok(())
}

/// A reusable object template: what the GameObject Editor edits (a tank, a brick, a factory).
/// Its root is the first object; the rest are its children, with ids local to the prefab.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Prefab {
    pub name: String,
    pub objects: Vec<GameObject>,
}

/// A whole game: what `game.json` holds and what the build step bundles.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Game {
    pub format: String,
    pub name: String,
    pub version: String,
    pub start_scene: String,
    pub scenes: Vec<Scene>,
    pub prefabs: Vec<Prefab>,
    pub input: InputMap,
}

impl Default for Game {
    fn default() -> Self {
        Game {
            format: crate::FORMAT.to_owned(),
            name: String::new(),
            version: "0.1.0".to_owned(),
            start_scene: String::new(),
            scenes: Vec::new(),
            prefabs: Vec::new(),
            input: InputMap::default(),
        }
    }
}

impl Game {
    /// Reads `game.json`: checks its size and format, upgrades an older version (see
    /// [`crate::format`]), then checks every scene and prefab.
    pub fn from_json(text: &str) -> Result<Game, GameError> {
        if text.len() > crate::format::MAX_GAME_JSON_BYTES {
            return Err(GameError::Format(format!("the file is larger than {} bytes", crate::format::MAX_GAME_JSON_BYTES)));
        }
        let mut value: serde_json::Value = serde_json::from_str(text).map_err(|e| GameError::Format(e.to_string()))?;
        crate::format::upgrade_game_json(&mut value)?;
        let game: Game = serde_json::from_value(value).map_err(|e| GameError::Format(e.to_string()))?;
        game.validate()?;
        Ok(game)
    }

    /// Checks a whole game: every scene and prefab, unique scene and prefab names, and a start
    /// scene that exists.
    pub fn validate(&self) -> Result<(), GameError> {
        if self.format != crate::FORMAT {
            return Err(GameError::Format(format!("format {:?}, expected {:?}", self.format, crate::FORMAT)));
        }
        let mut names = BTreeSet::new();
        for s in &self.scenes {
            if !names.insert(s.name.as_str()) {
                return Err(GameError::Invalid(format!("two scenes are named {:?}", s.name)));
            }
            s.validate()?;
        }
        let mut names = BTreeSet::new();
        for p in &self.prefabs {
            if !names.insert(p.name.as_str()) {
                return Err(GameError::Invalid(format!("two prefabs are named {:?}", p.name)));
            }
            p.validate()?;
        }
        if !self.start_scene.is_empty() && self.scene(&self.start_scene).is_none() {
            return Err(GameError::NoScene(self.start_scene.clone()));
        }
        Ok(())
    }

    pub fn to_json(&self) -> Result<String, GameError> {
        serde_json::to_string_pretty(self).map_err(|e| GameError::Format(e.to_string()))
    }

    pub fn scene(&self, name: &str) -> Option<&Scene> {
        self.scenes.iter().find(|s| s.name == name)
    }

    pub fn prefab(&self, name: &str) -> Option<&Prefab> {
        self.prefabs.iter().find(|p| p.name == name)
    }
}
