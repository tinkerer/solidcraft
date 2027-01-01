//! The audio director: each frame it reads the world and the events of that frame and says what
//! to play, as [`AudioCommand`]s.
//!
//! - An active object whose `audio_source` has `play_on_start` plays when the scene starts, when
//!   it is spawned and when a scene loads.
//! - Behaviours ask for sounds with messages (the `audio` API of scripts and the Logic Graph
//!   sound nodes send them):
//!   - [`MESSAGE_PLAY`] `{"object"?, "clip"?, "volume"?, "pitch"?, "loop"?, "channel"?, "at"?}`:
//!     the object (default: the sender) plays its `audio_source`, or `clip` with the source's
//!     placement settings. `at` plays a one-shot at a point in the scene instead.
//!   - [`MESSAGE_STOP`] `{"object"?, "channel"?}`: stops the object's sounds (on one channel).
//!   - [`MESSAGE_SET`] `{"object"?, "channel"?, "param", "value"}`: `volume` and `pitch` scale a
//!     playing sound; a procedural engine also takes `rpm` and `load`.
//!   - [`MESSAGE_STOP_ALL`] and [`MESSAGE_MASTER`] `{"volume"}` for the whole game.
//! - A looping sound replaces the one on its object's channel; one-shots layer.
//! - Spatial sounds follow their object and are panned and faded relative to the listener, the
//!   highest-priority camera.
//!
//! Every request is hostile input: bad ones are skipped and noted in [`AudioDirector::problems`].
use std::collections::BTreeMap;
use std::sync::Arc;

use game_core::{AudioSource, Component, GameEvent, ObjectId, SCENE_LOADED, Vec3, World};
use serde_json::Value as Json;

use crate::clip::{Clip, decode_wav};
use crate::spatial::{Listener, spatialize};
use crate::synth::{SynthKind, SynthSpec};
use crate::{AudioCommand, AudioError, ClipId, MAX_CLIPS, MAX_VOICES, VoiceId, clamp_gain, clamp_pitch};

/// Message names behaviours send (their `audio.` prefix is the engine's own).
pub const MESSAGE_PLAY: &str = "audio.play";
pub const MESSAGE_STOP: &str = "audio.stop";
pub const MESSAGE_SET: &str = "audio.set";
pub const MESSAGE_STOP_ALL: &str = "audio.stop_all";
pub const MESSAGE_MASTER: &str = "audio.master";
/// The most problems kept (oldest dropped first).
pub const MAX_PROBLEMS: usize = 64;
/// The longest channel name.
const MAX_CHANNEL: usize = 64;
/// How long a one-shot of unknown length (an encoded clip not yet measured) is assumed to last.
const UNKNOWN_SECONDS: f64 = 10.0;

/// A clip as the backends get it.
#[derive(Debug, Clone)]
pub enum ClipData {
    /// Decoded samples (WAV files and procedural sounds): every backend plays these.
    Pcm(Arc<Clip>),
    /// A compressed file (Ogg, MP3, ...) for a backend that can decode it (the browser can).
    Encoded(Arc<[u8]>),
}

#[derive(Debug, Clone)]
struct ClipEntry {
    data: ClipData,
    synth: Option<SynthSpec>,
    /// Seconds at pitch 1, when known.
    duration: Option<f64>,
}

#[derive(Debug, Clone)]
struct VoiceState {
    object: Option<ObjectId>,
    channel: String,
    clip: ClipId,
    volume: f32,
    pitch: f32,
    looping: bool,
    spatial: bool,
    at: Vec3,
    min: f64,
    max: f64,
    started: f64,
    last: (f32, f32, f32),
}

/// What the director did, for reports and tests.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct DirectorStats {
    pub plays: u64,
    pub stops: u64,
    pub sets: u64,
    /// Requests skipped (bad data, unknown clips, no voice free).
    pub refused: u64,
}

/// Turns the world's audio sources and requests into [`AudioCommand`]s.
#[derive(Debug, Clone, Default)]
pub struct AudioDirector {
    files: BTreeMap<String, Arc<[u8]>>,
    clips: Vec<ClipEntry>,
    by_name: BTreeMap<String, Result<ClipId, String>>,
    voices: BTreeMap<VoiceId, VoiceState>,
    next_voice: u64,
    started: bool,
    clock: f64,
    master: f32,
    listener: Listener,
    /// What went wrong, newest last (at most [`MAX_PROBLEMS`]).
    pub problems: Vec<String>,
    pub stats: DirectorStats,
}

/// `sounds/x.wav` for `x.wav`, `./sounds/x.wav` or `sounds/x.wav`.
pub fn sound_path(name: &str) -> String {
    let n = name.trim().trim_start_matches("./").trim_start_matches('/');
    if n.starts_with("sounds/") { n.to_owned() } else { format!("sounds/{n}") }
}

impl AudioDirector {
    /// A director for a game whose files are `files` (paths such as `sounds/boom.wav`; only
    /// `sounds/` is kept).
    pub fn new<'a>(files: impl IntoIterator<Item = (&'a str, &'a [u8])>) -> AudioDirector {
        let files = files.into_iter().filter(|(p, _)| p.starts_with("sounds/")).map(|(p, b)| (p.to_owned(), Arc::from(b))).collect();
        AudioDirector { files, master: 1.0, ..AudioDirector::default() }
    }

    /// A clip's data, for the backend to upload the first time a `Play` names it.
    pub fn clip(&self, id: ClipId) -> Option<&ClipData> {
        self.clips.get(id.0 as usize).map(|c| &c.data)
    }

    /// Tells the director how long a clip lasts (a backend that decoded an encoded file).
    pub fn set_clip_duration(&mut self, id: ClipId, seconds: f64) {
        if let Some(c) = self.clips.get_mut(id.0 as usize)
            && seconds.is_finite()
            && seconds >= 0.0
        {
            c.duration = Some(seconds);
        }
    }

    /// Voices the director believes are playing.
    pub fn voice_count(&self) -> usize {
        self.voices.len()
    }

    /// The listener used for the last update.
    pub fn listener(&self) -> Listener {
        self.listener
    }

    pub fn master(&self) -> f32 {
        self.master
    }

    fn problem(&mut self, text: String) {
        log::warn!("audio: {text}");
        self.stats.refused += 1;
        if self.problems.len() >= MAX_PROBLEMS {
            self.problems.remove(0);
        }
        self.problems.push(text);
    }

    /// Finds or loads a clip by name: `synth:...`, a `.synth.json` description, a WAV file, or any
    /// other file kept encoded for a backend that can decode it.
    pub fn load(&mut self, name: &str) -> Result<ClipId, String> {
        if let Some(r) = self.by_name.get(name) {
            return r.clone();
        }
        if self.by_name.len() >= MAX_CLIPS * 4 {
            return Err("too many different clip names".into());
        }
        let r = self.make(name).map_err(|e| e.to_string());
        self.by_name.insert(name.to_owned(), r.clone());
        r
    }

    fn make(&mut self, name: &str) -> Result<ClipId, AudioError> {
        if self.clips.len() >= MAX_CLIPS {
            return Err(AudioError::BadClip(format!("more than {MAX_CLIPS} clips")));
        }
        let (data, synth) = if name.trim_start().starts_with("synth:") {
            let spec = SynthSpec::parse_uri(name.trim())?;
            (ClipData::Pcm(Arc::new(spec.render())), Some(spec))
        } else {
            let path = sound_path(name);
            let bytes = self.files.get(&path).cloned().ok_or_else(|| AudioError::NoClip(name.chars().take(120).collect()))?;
            let lower = path.to_ascii_lowercase();
            if lower.ends_with(".synth.json") {
                let v: Json = serde_json::from_slice(&bytes).map_err(|e| AudioError::BadClip(format!("{path}: {e}")))?;
                let spec = SynthSpec::from_json(&v)?;
                (ClipData::Pcm(Arc::new(spec.render())), Some(spec))
            } else if lower.ends_with(".wav") || bytes.starts_with(b"RIFF") {
                (ClipData::Pcm(Arc::new(decode_wav(&bytes).map_err(|e| AudioError::BadClip(format!("{path}: {e}")))?)), None)
            } else {
                (ClipData::Encoded(bytes), None)
            }
        };
        let duration = match &data {
            ClipData::Pcm(c) => Some(c.duration()),
            ClipData::Encoded(_) => None,
        };
        let id = ClipId(u32::try_from(self.clips.len()).map_err(|_| AudioError::BadClip("too many clips".into()))?);
        self.clips.push(ClipEntry { data, synth, duration });
        Ok(id)
    }

    /// One frame: `events` are the world's events since the last update, `elapsed` the real
    /// seconds since then. Returns what the backend should do, in order.
    pub fn update(&mut self, world: &World, events: &[GameEvent], elapsed: f64) -> Vec<AudioCommand> {
        let mut out = Vec::new();
        if elapsed.is_finite() && elapsed > 0.0 {
            self.clock += elapsed.min(1.0);
        }
        self.listener = listener(world);
        if !self.started {
            self.started = true;
            self.start_pass(world, None, &mut out);
        }
        for e in events {
            match e {
                GameEvent::Spawned { id, .. } => self.start_pass(world, Some(*id), &mut out),
                GameEvent::Despawned { id } => self.object_gone(*id, &mut out),
                GameEvent::Message { name, from, data } => self.message(world, name, *from, data, &mut out),
                _ => {}
            }
        }
        self.follow(world, &mut out);
        out
    }

    /// Plays every `play_on_start` source in the scene (or under `root`) not already playing.
    fn start_pass(&mut self, world: &World, root: Option<ObjectId>, out: &mut Vec<AudioCommand>) {
        let starts: Vec<(ObjectId, AudioSource)> = world
            .scene
            .objects
            .iter()
            .filter(|o| o.active && root.is_none_or(|r| under(world, o.id, r)))
            .filter_map(|o| match o.component("audio_source") {
                Some(Component::AudioSource(a)) if a.play_on_start && !a.clip.is_empty() => Some((o.id, a.clone())),
                _ => None,
            })
            .collect();
        for (id, a) in starts {
            let busy = self.voices.values().any(|v| v.object == Some(id) && v.channel.is_empty());
            if !busy {
                self.play(world, Some(id), &a, &PlayRequest::default(), out);
            }
        }
    }

    fn object_gone(&mut self, id: ObjectId, out: &mut Vec<AudioCommand>) {
        let mine: Vec<VoiceId> = self.voices.iter().filter(|(_, v)| v.object == Some(id)).map(|(k, _)| *k).collect();
        for k in mine {
            let looping = self.voices.get(&k).is_some_and(|v| v.looping);
            if looping {
                self.stop_voice(k, out);
            } else if let Some(v) = self.voices.get_mut(&k) {
                // A one-shot finishes where the object last was.
                v.object = None;
            }
        }
    }

    fn stop_voice(&mut self, k: VoiceId, out: &mut Vec<AudioCommand>) {
        if self.voices.remove(&k).is_some() {
            out.push(AudioCommand::Stop { voice: k });
            self.stats.stops += 1;
        }
    }

    fn message(&mut self, world: &World, name: &str, from: Option<ObjectId>, data: &Json, out: &mut Vec<AudioCommand>) {
        if !name.starts_with("audio.") {
            if name == SCENE_LOADED {
                self.scene_changed(world, out);
            }
            return;
        }
        let object = data.get("object").or_else(|| data.get("target")).and_then(Json::as_u64).map(ObjectId).or(from);
        let channel = match data.get("channel") {
            None | Some(Json::Null) => None,
            Some(Json::String(s)) if s.chars().count() <= MAX_CHANNEL => Some(s.clone()),
            Some(_) => {
                self.problem(format!("{name}: channel is not a short text"));
                return;
            }
        };
        match name {
            MESSAGE_PLAY => {
                let req = match PlayRequest::read(data) {
                    Ok(r) => PlayRequest { channel: channel.unwrap_or_default(), ..r },
                    Err(e) => return self.problem(format!("{name}: {e}")),
                };
                let source = if req.at.is_some() && data.get("object").is_none() {
                    None
                } else {
                    object.and_then(|id| world.scene.get(id)).and_then(|o| match o.component("audio_source") {
                        Some(Component::AudioSource(a)) => Some(a.clone()),
                        _ => None,
                    })
                };
                let on = if req.at.is_some() && data.get("object").is_none() { None } else { object };
                if on.is_some_and(|id| world.scene.get(id).is_none()) {
                    return self.problem(format!("{name}: no object {}", on.map_or(0, |o| o.0)));
                }
                let a = match (source, &req.clip) {
                    (Some(a), _) => a,
                    // No source to say where it is heard: a clip on an object plays flat (UI, music);
                    // `at` places it.
                    (None, Some(_)) => AudioSource { spatial: req.at.is_some(), ..AudioSource::default() },
                    (None, None) => return self.problem(format!("{name}: no clip given and the object has no audio_source")),
                };
                self.play(world, on, &a, &req, out);
            }
            MESSAGE_STOP => {
                let mine: Vec<VoiceId> = self
                    .voices
                    .iter()
                    .filter(|(_, v)| v.object == object && object.is_some() && channel.as_ref().is_none_or(|c| *c == v.channel))
                    .map(|(k, _)| *k)
                    .collect();
                for k in mine {
                    self.stop_voice(k, out);
                }
            }
            MESSAGE_SET => {
                let Some(param) = data.get("param").and_then(Json::as_str) else { return self.problem(format!("{name}: no param")) };
                let Some(value) = data.get("value").and_then(Json::as_f64).filter(|v| v.is_finite()) else {
                    return self.problem(format!("{name}: {param} needs a finite number value"));
                };
                let mine: Vec<VoiceId> = self
                    .voices
                    .iter()
                    .filter(|(_, v)| v.object == object && channel.as_ref().is_none_or(|c| *c == v.channel))
                    .map(|(k, _)| *k)
                    .collect();
                for k in mine {
                    if let Err(e) = self.set_param(k, param, value) {
                        return self.problem(format!("{name}: {e}"));
                    }
                }
                self.stats.sets += 1;
            }
            MESSAGE_STOP_ALL => {
                self.voices.clear();
                out.push(AudioCommand::StopAll);
            }
            MESSAGE_MASTER => match data.get("volume").and_then(Json::as_f64) {
                Some(v) if v.is_finite() => {
                    self.master = clamp_gain(v as f32);
                    out.push(AudioCommand::Master { volume: self.master });
                }
                _ => self.problem(format!("{name}: volume needs a finite number")),
            },
            _ => self.problem(format!("unknown audio request {:?}", name.chars().take(64).collect::<String>())),
        }
    }

    /// `volume` and `pitch` set the voice's own; an engine's `rpm` and `load` move its pitch and
    /// loudness relative to the values it was made with.
    fn set_param(&mut self, k: VoiceId, param: &str, value: f64) -> Result<(), String> {
        let Some(v) = self.voices.get(&k) else { return Ok(()) };
        let synth = self.clips.get(v.clip.0 as usize).and_then(|c| c.synth.clone());
        let Some(v) = self.voices.get_mut(&k) else { return Ok(()) };
        match (param, synth) {
            ("volume", _) => v.volume = clamp_gain(value as f32),
            ("pitch", _) => v.pitch = clamp_pitch(value as f32),
            ("rpm", Some(s)) if s.kind == SynthKind::Engine => {
                let base = s.get("rpm").max(1.0);
                v.pitch = clamp_pitch((value.clamp(0.0, 20_000.0) / base) as f32);
            }
            ("load", Some(s)) if s.kind == SynthKind::Engine => {
                let base = s.get("load");
                v.volume = clamp_gain(((0.4 + value.clamp(0.0, 1.0)) / (0.4 + base)) as f32);
            }
            _ => return Err(format!("no parameter {param:?} on this sound (volume, pitch; an engine also has rpm, load)")),
        }
        Ok(())
    }

    fn play(&mut self, world: &World, object: Option<ObjectId>, a: &AudioSource, req: &PlayRequest, out: &mut Vec<AudioCommand>) {
        let name = req.clip.clone().unwrap_or_else(|| a.clip.clone());
        let clip = match self.load(&name) {
            Ok(c) => c,
            Err(e) => return self.problem(e),
        };
        let looping = req.looping.unwrap_or(a.looping);
        let channel = req.channel.clone();
        if looping {
            let same: Vec<VoiceId> =
                self.voices.iter().filter(|(_, v)| v.object == object && object.is_some() && v.channel == channel).map(|(k, _)| *k).collect();
            for k in same {
                self.stop_voice(k, out);
            }
        }
        if self.voices.len() >= MAX_VOICES {
            let oldest = self.voices.iter().filter(|(_, v)| !v.looping).min_by(|x, y| x.1.started.total_cmp(&y.1.started)).map(|(k, _)| *k);
            match oldest {
                Some(k) => self.stop_voice(k, out),
                None => return self.problem(format!("{MAX_VOICES} looping sounds already play")),
            }
        }
        let at = match (req.at, object) {
            (Some(p), _) => p,
            (None, Some(id)) => world.world_transform(id).map_or([0.0; 3], |t| t.translation),
            (None, None) => self.listener.position,
        };
        let voice = VoiceId(self.next_voice);
        self.next_voice += 1;
        let mut v = VoiceState {
            object: if req.at.is_some() { None } else { object },
            channel,
            clip,
            volume: clamp_gain(a.volume * req.volume),
            pitch: clamp_pitch(a.pitch * req.pitch),
            looping,
            spatial: a.spatial || req.at.is_some(),
            at,
            min: f64::from(a.min_distance),
            max: f64::from(a.max_distance),
            started: self.clock,
            last: (0.0, 0.0, 0.0),
        };
        let (gain, pan, pitch) = self.mix_of(&v);
        v.last = (gain, pan, pitch);
        self.voices.insert(voice, v);
        self.stats.plays += 1;
        out.push(AudioCommand::Play { voice, clip, gain, pan, pitch, looping });
    }

    fn mix_of(&self, v: &VoiceState) -> (f32, f32, f32) {
        let (g, pan) = if v.spatial { spatialize(&self.listener, v.at, v.min, v.max) } else { (1.0, 0.0) };
        (clamp_gain(v.volume * g as f32), pan as f32, v.pitch)
    }

    /// After a scene load: stop what belonged to objects now gone, start the new scene's sources.
    fn scene_changed(&mut self, world: &World, out: &mut Vec<AudioCommand>) {
        let gone: Vec<ObjectId> = self.voices.values().filter_map(|v| v.object).filter(|id| world.scene.get(*id).is_none()).collect();
        for id in gone {
            self.object_gone(id, out);
        }
        self.start_pass(world, None, out);
    }

    /// Moves spatial voices with their objects, sends changed settings, forgets finished one-shots.
    fn follow(&mut self, world: &World, out: &mut Vec<AudioCommand>) {
        let keys: Vec<VoiceId> = self.voices.keys().copied().collect();
        for k in keys {
            let Some(v) = self.voices.get(&k) else { continue };
            if let Some(id) = v.object
                && world.scene.get(id).is_none()
            {
                self.object_gone(id, out);
                continue;
            }
            let duration = self.clips.get(v.clip.0 as usize).and_then(|c| c.duration).unwrap_or(UNKNOWN_SECONDS);
            if !v.looping && self.clock - v.started > duration / f64::from(v.pitch.max(0.01)) + 0.25 {
                self.voices.remove(&k);
                continue;
            }
            let at = v.object.and_then(|id| world.world_transform(id)).map(|t| t.translation);
            let Some(v) = self.voices.get_mut(&k) else { continue };
            if let Some(at) = at.filter(|p| p.iter().all(|x| x.is_finite())) {
                v.at = at;
            }
            let v = v.clone();
            let now = self.mix_of(&v);
            let (g0, p0, s0) = v.last;
            if (now.0 - g0).abs() > 1e-3 || (now.1 - p0).abs() > 1e-3 || (now.2 - s0).abs() > 1e-4 {
                if let Some(s) = self.voices.get_mut(&k) {
                    s.last = now;
                }
                out.push(AudioCommand::Update { voice: k, gain: now.0, pan: now.1, pitch: now.2 });
            }
        }
    }
}

/// Whether `id` is `root` or below it.
fn under(world: &World, id: ObjectId, root: ObjectId) -> bool {
    let mut at = Some(id);
    for _ in 0..=game_core::MAX_DEPTH + 1 {
        match at {
            Some(a) if a == root => return true,
            Some(a) => at = world.scene.get(a).and_then(|o| o.parent),
            None => return false,
        }
    }
    false
}

/// The ear: the highest-priority active camera (the first among equals), else the origin.
fn listener(world: &World) -> Listener {
    let mut best: Option<(i32, ObjectId)> = None;
    for o in world.scene.objects.iter().filter(|o| o.active) {
        if let Some(Component::Camera(c)) = o.component("camera")
            && best.is_none_or(|(p, _)| c.priority > p)
        {
            best = Some((c.priority, o.id));
        }
    }
    best.and_then(|(_, id)| world.world_transform(id)).map(|t| Listener::from_camera(&t)).unwrap_or_default()
}

/// The fields of an [`MESSAGE_PLAY`] request.
#[derive(Debug, Clone, PartialEq)]
struct PlayRequest {
    clip: Option<String>,
    volume: f32,
    pitch: f32,
    looping: Option<bool>,
    channel: String,
    at: Option<Vec3>,
}

impl Default for PlayRequest {
    fn default() -> Self {
        PlayRequest { clip: None, volume: 1.0, pitch: 1.0, looping: None, channel: String::new(), at: None }
    }
}

impl PlayRequest {
    fn read(data: &Json) -> Result<PlayRequest, String> {
        let mut r = PlayRequest::default();
        if data.is_null() {
            return Ok(r);
        }
        if !data.is_object() {
            return Err("data is not an object".into());
        }
        let num = |k: &str, d: f32| -> Result<f32, String> {
            match data.get(k) {
                None | Some(Json::Null) => Ok(d),
                Some(v) => v.as_f64().filter(|x| x.is_finite()).map(|x| x as f32).ok_or_else(|| format!("{k} is not a finite number")),
            }
        };
        r.volume = num("volume", 1.0)?;
        r.pitch = num("pitch", 1.0)?;
        r.clip = match data.get("clip") {
            None | Some(Json::Null) => None,
            Some(Json::String(s)) if !s.is_empty() && s.len() <= 1024 => Some(s.clone()),
            Some(_) => return Err("clip is not a short text".into()),
        };
        r.looping = match data.get("loop") {
            None | Some(Json::Null) => None,
            Some(Json::Bool(b)) => Some(*b),
            Some(_) => return Err("loop is not true or false".into()),
        };
        r.at = match data.get("at") {
            None | Some(Json::Null) => None,
            Some(Json::Array(a)) if a.len() == 3 => {
                let p: Option<Vec<f64>> = a.iter().map(|v| v.as_f64().filter(|x| x.is_finite())).collect();
                match p.as_deref() {
                    Some(&[x, y, z]) => Some([x, y, z]),
                    _ => return Err("at is not three finite numbers".into()),
                }
            }
            Some(_) => return Err("at is not three finite numbers".into()),
        };
        Ok(r)
    }
}
