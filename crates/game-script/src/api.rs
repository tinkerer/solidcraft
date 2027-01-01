//! The game API behaviours call, in Rust. TypeScript's `world`, `input`, `physics`, `time` and
//! `random` (game.d.ts) are thin wrappers that reach these same functions through the host, so a
//! Rust behaviour and a TypeScript one can do exactly the same things.
use serde_json::{Map, Value as Json, json};
use solidcraft_game_core::{Component, GameError, GameEvent, ObjectId, Transform, Vec3, World};

/// Message names that belong to the engine: they go to their systems, not to `onMessage`.
pub const ENGINE_MESSAGE_PREFIXES: &[&str] = &["audio.", "physics.", "script."];
/// The message the physics bridge reads to push a body (see the scripting wiki page).
pub const IMPULSE_MESSAGE: &str = "physics.impulse";
/// The messages the audio director reads (see the audio wiki page): play, stop and set a
/// sound's parameter.
pub const AUDIO_PLAY: &str = "audio.play";
pub const AUDIO_STOP: &str = "audio.stop";
pub const AUDIO_SET: &str = "audio.set";
/// The options `audio.play` takes.
pub const AUDIO_PLAY_OPTIONS: &[&str] = &["channel", "clip", "loop", "pitch", "volume"];
/// The physics requests a behaviour may send with [`BehaviourCtx::physics_request`] (the contract
/// is `solidcraft_game_physics::requests`; the physics wiki page lists each one's data).
pub const PHYSICS_REQUESTS: &[&str] =
    &["physics.force", "physics.impulse", "physics.joint", "physics.raycast", "physics.set_velocity", "physics.torque_impulse", "physics.vehicle"];
/// The most bytes of JSON one physics request may carry.
pub const MAX_PHYSICS_REQUEST_BYTES: usize = 16 * 1024;
/// The message a behaviour's error is reported with, for the Game View's console.
pub const ERROR_MESSAGE: &str = "script.error";
/// The most messages one step may queue for single objects.
pub const MAX_OUTBOX: usize = 10_000;

/// Whether a message is the engine's own.
pub fn is_engine_message(name: &str) -> bool {
    ENGINE_MESSAGE_PREFIXES.iter().any(|p| name.starts_with(p))
}

/// A message for one object's behaviours, delivered at the next step.
#[derive(Debug, Clone, PartialEq)]
pub struct Letter {
    pub to: ObjectId,
    pub from: Option<ObjectId>,
    pub name: String,
    pub data: Json,
}

/// A deterministic random stream (SplitMix64): the same seed gives the same game on every platform.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// 0 <= x < 1, with 53 random bits.
    pub fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
    }
}

/// What behaviours share across one step besides the world: the random stream and the messages
/// queued for single objects.
#[derive(Debug, Clone)]
pub struct Shared {
    pub rng: Rng,
    pub outbox: Vec<Letter>,
}

impl Shared {
    pub fn new(seed: u64) -> Shared {
        Shared { rng: Rng::new(seed), outbox: Vec::new() }
    }
}

/// What a behaviour's hook can reach: the world, as the object it sits on.
pub struct BehaviourCtx<'a> {
    pub(crate) world: &'a mut World,
    pub(crate) shared: &'a mut Shared,
    pub(crate) me: ObjectId,
    /// The index of this behaviour's component on its object.
    pub(crate) index: usize,
    pub(crate) dt: f64,
}

fn component_json(c: &Component) -> Result<Json, GameError> {
    serde_json::to_value(c).map_err(|e| GameError::Invalid(e.to_string()))
}

impl<'a> BehaviourCtx<'a> {
    pub fn new(world: &'a mut World, shared: &'a mut Shared, me: ObjectId, index: usize, dt: f64) -> Self {
        BehaviourCtx { world, shared, me, index, dt }
    }

    /// The object this behaviour sits on.
    pub fn id(&self) -> ObjectId {
        self.me
    }

    /// The world, for anything the API below doesn't cover.
    pub fn world(&mut self) -> &mut World {
        self.world
    }

    /// Seconds of one step.
    pub fn dt(&self) -> f64 {
        self.dt
    }

    /// Seconds of game time since the scene started.
    pub fn time(&self) -> f64 {
        self.world.time
    }

    pub fn frame(&self) -> u64 {
        self.world.frame
    }

    pub fn find(&self, name: &str) -> Option<ObjectId> {
        self.world.scene.find(name).map(|o| o.id)
    }

    pub fn find_all(&self, tag: &str) -> Vec<ObjectId> {
        self.world.scene.objects.iter().filter(|o| o.has_tag(tag)).map(|o| o.id).collect()
    }

    pub fn exists(&self, id: ObjectId) -> bool {
        self.world.scene.get(id).is_some()
    }

    pub fn name(&self, id: ObjectId) -> Option<&str> {
        self.world.scene.get(id).map(|o| o.name.as_str())
    }

    pub fn transform(&self, id: ObjectId) -> Result<Transform, GameError> {
        self.world.scene.get(id).map(|o| o.transform).ok_or(GameError::NoObject(id))
    }

    pub fn set_transform(&mut self, id: ObjectId, t: Transform) -> Result<(), GameError> {
        if !t.is_finite() {
            return Err(GameError::NotFinite { field: "transform" });
        }
        let o = self.world.scene.get_mut(id).ok_or(GameError::NoObject(id))?;
        o.transform = t;
        Ok(())
    }

    pub fn position(&self, id: ObjectId) -> Result<Vec3, GameError> {
        self.transform(id).map(|t| t.translation)
    }

    pub fn set_position(&mut self, id: ObjectId, p: Vec3) -> Result<(), GameError> {
        let mut t = self.transform(id)?;
        t.translation = p;
        self.set_transform(id, t)
    }

    pub fn world_transform(&self, id: ObjectId) -> Result<Transform, GameError> {
        self.world.scene.world_transform(id)
    }

    /// The first component of a kind, as JSON.
    pub fn component(&self, id: ObjectId, kind: &str) -> Result<Option<Json>, GameError> {
        let o = self.world.scene.get(id).ok_or(GameError::NoObject(id))?;
        o.component(kind).map(component_json).transpose()
    }

    /// Replaces the first component of the value's kind, or adds it.
    pub fn set_component(&mut self, id: ObjectId, value: Json) -> Result<(), GameError> {
        let c: Component = serde_json::from_value(value).map_err(|e| GameError::Invalid(format!("not a component: {e}")))?;
        let o = self.world.scene.get_mut(id).ok_or(GameError::NoObject(id))?;
        let kind = c.kind().to_owned();
        let count = o.components.len();
        match o.components.iter_mut().find(|x| x.kind() == kind) {
            Some(slot) => *slot = c,
            None if count < solidcraft_game_core::MAX_COMPONENTS => o.components.push(c),
            None => return Err(GameError::TooManyComponents(id, solidcraft_game_core::MAX_COMPONENTS)),
        }
        Ok(())
    }

    /// The properties of the behaviour at `index` on `id`, or of the first behaviour that has
    /// `name` (then of the first behaviour) when `index` is `None`.
    fn properties_mut(&mut self, id: ObjectId, index: Option<usize>, name: &str) -> Result<&mut Map<String, Json>, GameError> {
        let o = self.world.scene.get_mut(id).ok_or(GameError::NoObject(id))?;
        let at = match index {
            Some(i) => Some(i),
            None => {
                let behaviours = || o.components.iter().enumerate().filter(|(_, c)| matches!(c, Component::Behaviour(_)));
                behaviours()
                    .find(|(_, c)| matches!(c, Component::Behaviour(b) if b.properties.contains_key(name)))
                    .or_else(|| behaviours().next())
                    .map(|(i, _)| i)
            }
        };
        match at.and_then(|i| o.components.get_mut(i)) {
            Some(Component::Behaviour(b)) => Ok(&mut b.properties),
            _ => Err(GameError::Invalid(format!("object {} has no behaviour to hold the property {name:?}", id.0))),
        }
    }

    /// One of this behaviour's own properties.
    pub fn property(&mut self, name: &str) -> Option<Json> {
        let (me, index) = (self.me, self.index);
        self.property_of(me, Some(index), name)
    }

    pub fn set_property(&mut self, name: &str, value: Json) -> Result<(), GameError> {
        let (me, index) = (self.me, self.index);
        self.set_property_of(me, Some(index), name, value)
    }

    /// A behaviour property of any object (see [`BehaviourCtx::properties_mut`] for which one).
    pub fn property_of(&mut self, id: ObjectId, index: Option<usize>, name: &str) -> Option<Json> {
        self.properties_mut(id, index, name).ok().and_then(|p| p.get(name).cloned())
    }

    pub fn set_property_of(&mut self, id: ObjectId, index: Option<usize>, name: &str, value: Json) -> Result<(), GameError> {
        self.properties_mut(id, index, name)?.insert(name.to_owned(), value);
        Ok(())
    }

    /// Places a copy of a prefab.
    pub fn spawn(&mut self, prefab: &str, at: Transform, parent: Option<ObjectId>) -> Result<ObjectId, GameError> {
        if !at.is_finite() {
            return Err(GameError::NotFinite { field: "transform" });
        }
        self.world.spawn(prefab, at, parent)
    }

    /// Removes an object and its children at the end of the step.
    pub fn despawn(&mut self, id: ObjectId) {
        self.world.despawn(id);
    }

    /// Sends a message: to one object's behaviours (next step), or to everyone as a
    /// [`GameEvent::Message`].
    pub fn send(&mut self, name: &str, data: Json, to: Option<ObjectId>) -> Result<(), GameError> {
        if is_engine_message(name) {
            return Err(GameError::Invalid(format!("the message name {name:?} belongs to the engine (audio., physics., script.)")));
        }
        let from = Some(self.me);
        match to {
            Some(to) => {
                if self.shared.outbox.len() >= MAX_OUTBOX {
                    return Err(GameError::Invalid(format!("more than {MAX_OUTBOX} messages in one step")));
                }
                self.shared.outbox.push(Letter { to, from, name: name.to_owned(), data });
            }
            None => self.world.emit(GameEvent::Message { name: name.to_owned(), from, data }),
        }
        Ok(())
    }

    /// Pushes a body: an impulse in newton-seconds at a point in scene space (`None`: its centre of
    /// mass). It goes to the physics bridge as a [`IMPULSE_MESSAGE`] event.
    pub fn apply_impulse(&mut self, target: ObjectId, impulse: Vec3, point: Option<Vec3>) -> Result<(), GameError> {
        if !impulse.iter().chain(point.iter().flatten()).all(|v| v.is_finite()) {
            return Err(GameError::NotFinite { field: "impulse" });
        }
        if !self.exists(target) {
            return Err(GameError::NoObject(target));
        }
        let data = json!({"target": target.0, "impulse": impulse, "point": point});
        self.world.emit(GameEvent::Message { name: IMPULSE_MESSAGE.to_owned(), from: Some(self.me), data });
        Ok(())
    }

    /// Sends a physics request ([`PHYSICS_REQUESTS`]): `data` is a JSON object, and without a
    /// `target` the request acts on this object. Physics reads it in the same step when it runs
    /// after behaviours. The answer to `physics.raycast` comes back as a message.
    pub fn physics_request(&mut self, name: &str, data: Json) -> Result<(), GameError> {
        if !PHYSICS_REQUESTS.contains(&name) {
            return Err(GameError::Invalid(format!("{name:?} is not a physics request ({})", PHYSICS_REQUESTS.join(", "))));
        }
        if !data.is_object() {
            return Err(GameError::Invalid(format!("{name}: the data must be an object")));
        }
        if data.to_string().len() > MAX_PHYSICS_REQUEST_BYTES {
            return Err(GameError::Invalid(format!("{name}: more than {MAX_PHYSICS_REQUEST_BYTES} bytes of data")));
        }
        if let Some(target) = data.get("target").and_then(Json::as_u64)
            && !self.exists(ObjectId(target))
        {
            return Err(GameError::NoObject(ObjectId(target)));
        }
        self.world.emit(GameEvent::Message { name: name.to_owned(), from: Some(self.me), data });
        Ok(())
    }

    /// An input action's value this step, -1..1.
    pub fn action(&self, name: &str) -> f64 {
        self.world.input.action(&self.world.game.input, name)
    }

    /// Whether an input action went down this step.
    pub fn pressed(&self, name: &str) -> bool {
        self.world.input.action_pressed(&self.world.game.input, name)
    }

    /// Plays a sound on `target` (default: this object): its `audio_source`, or the options'
    /// `clip` (`{"clip", "volume", "pitch", "loop", "channel"}`, each optional). It goes to the
    /// audio director as an [`AUDIO_PLAY`] event.
    pub fn play_sound(&mut self, target: Option<ObjectId>, options: Json) -> Result<(), GameError> {
        let target = target.unwrap_or(self.me);
        if !self.exists(target) {
            return Err(GameError::NoObject(target));
        }
        let mut data = sound_options(options)?;
        data.insert("object".into(), json!(target.0));
        self.world.emit(GameEvent::Message { name: AUDIO_PLAY.to_owned(), from: Some(self.me), data: Json::Object(data) });
        Ok(())
    }

    /// Plays `clip` once at a point in the scene, heard from there.
    pub fn play_sound_at(&mut self, clip: &str, at: Vec3, options: Json) -> Result<(), GameError> {
        if !at.iter().all(|v| v.is_finite()) {
            return Err(GameError::NotFinite { field: "at" });
        }
        let mut data = sound_options(options)?;
        data.insert("clip".into(), json!(clip));
        data.insert("at".into(), json!(at));
        self.world.emit(GameEvent::Message { name: AUDIO_PLAY.to_owned(), from: Some(self.me), data: Json::Object(data) });
        Ok(())
    }

    /// Stops `target`'s sounds (default: this object's), or only those on `channel`.
    pub fn stop_sound(&mut self, target: Option<ObjectId>, channel: Option<&str>) -> Result<(), GameError> {
        let target = target.unwrap_or(self.me);
        let data = json!({"object": target.0, "channel": channel});
        self.world.emit(GameEvent::Message { name: AUDIO_STOP.to_owned(), from: Some(self.me), data });
        Ok(())
    }

    /// Changes a playing sound: `volume`, `pitch`, or a procedural engine's `rpm` and `load`.
    pub fn set_sound_param(&mut self, target: Option<ObjectId>, param: &str, value: f64, channel: Option<&str>) -> Result<(), GameError> {
        if !value.is_finite() {
            return Err(GameError::NotFinite { field: "value" });
        }
        let target = target.unwrap_or(self.me);
        let data = json!({"object": target.0, "param": param, "value": value, "channel": channel});
        self.world.emit(GameEvent::Message { name: AUDIO_SET.to_owned(), from: Some(self.me), data });
        Ok(())
    }

    /// 0 <= x < 1 from the game's seeded stream.
    pub fn random(&mut self) -> f64 {
        self.shared.rng.next_f64()
    }

    /// lo <= x < hi.
    pub fn random_range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.random()
    }
}

/// `audio.play`'s options: an object (or nothing) with only the known keys, numbers finite.
fn sound_options(options: Json) -> Result<Map<String, Json>, GameError> {
    let map = match options {
        Json::Null => Map::new(),
        Json::Object(m) => m,
        _ => return Err(GameError::Invalid("audio options must be an object".into())),
    };
    for (k, v) in &map {
        if !AUDIO_PLAY_OPTIONS.contains(&k.as_str()) {
            return Err(GameError::Invalid(format!("audio.play has no option {k:?} (it has {})", AUDIO_PLAY_OPTIONS.join(", "))));
        }
        if v.is_number() && !v.as_f64().is_some_and(f64::is_finite) {
            return Err(GameError::NotFinite { field: "audio option" });
        }
    }
    Ok(map)
}
