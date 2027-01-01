//! The session every window shares: the game being edited, what is selected, the open prefab,
//! play state, each window's scene camera and the undo history.
//!
//! A [`Session`] changes only through [`Session::apply`], with a [`Change`]. The host and every
//! replica run the same function on the same changes in the same order, so they hold the same
//! session, undo stacks included. That is what lets any window undo any window's edit, and any
//! replica take over as host.
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use solidcraft_game_core::{Game, ObjectId};

use crate::ops::{self, EditOp, Target};
use crate::view::SceneCamera;
use crate::{SessionError, WindowId, WindowRole};

/// The most undo steps kept; the oldest go first.
pub const MAX_UNDO: usize = 512;
/// The most objects one selection may hold.
pub const MAX_SELECTION: usize = 100_000;
/// The most windows one session may have open.
pub const MAX_WINDOWS: usize = 64;
/// The most single steps one request may ask for.
pub const MAX_STEPS: u32 = 10_000;
/// The fastest time scale.
pub const MAX_TIME_SCALE: f64 = 64.0;

/// One selected object.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ObjectRef {
    pub target: Target,
    pub id: ObjectId,
}

/// What is selected, in the order it was picked (the last is the active object).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Selection {
    pub objects: Vec<ObjectRef>,
}

impl Selection {
    pub fn single(target: Target, id: ObjectId) -> Self {
        Selection { objects: vec![ObjectRef { target, id }] }
    }

    /// The object the inspector shows: the one picked last.
    pub fn active(&self) -> Option<&ObjectRef> {
        self.objects.last()
    }

    pub fn contains(&self, target: &Target, id: ObjectId) -> bool {
        self.objects.iter().any(|o| &o.target == target && o.id == id)
    }

    pub fn is_empty(&self) -> bool {
        self.objects.is_empty()
    }
}

/// Whether the Game View is running the game.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlayMode {
    #[default]
    Editing,
    Playing,
    Paused,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlayState {
    pub mode: PlayMode,
    /// Simulated seconds per real second (1: real time).
    pub time_scale: f64,
    /// Counts Play presses: a Game View builds a fresh world when this changes.
    pub generation: u64,
    /// Single steps asked for since Play, in total. A Game View that has run fewer steps while
    /// paused runs the difference, so the count is the same in every window however often it
    /// polls.
    pub steps_requested: u64,
}

impl Default for PlayState {
    fn default() -> Self {
        PlayState { mode: PlayMode::Editing, time_scale: 1.0, generation: 0, steps_requested: 0 }
    }
}

/// A Game View button or shortcut.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum PlayControl {
    Play,
    Pause,
    Resume,
    Stop,
    /// Advance a paused game by this many fixed steps.
    Step {
        steps: u32,
    },
    SetTimeScale {
        scale: f64,
    },
}

/// A window taking part in the session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowInfo {
    pub role: WindowRole,
    /// Where the window's scene camera is (Scene and GameObject Editors).
    #[serde(default)]
    pub camera: SceneCamera,
}

/// Something a window asks the session to do.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "request", rename_all = "snake_case")]
pub enum Request {
    Edit {
        op: EditOp,
    },
    Undo,
    Redo,
    Select {
        selection: Selection,
    },
    PlayControl {
        control: PlayControl,
    },
    /// Open a prefab in the GameObject Editor (`None`: close it).
    OpenPrefab {
        prefab: Option<String>,
    },
    /// The scene the Scene Editor shows and Play starts.
    SetActiveScene {
        scene: String,
    },
    /// The sending window's scene camera moved.
    SetCamera {
        camera: SceneCamera,
    },
}

/// One step in the session's history, as the host orders them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "snake_case")]
pub enum Change {
    /// A window asked for something and the host accepted it.
    Request {
        request: Box<Request>,
    },
    Joined {
        role: WindowRole,
    },
    Left,
    /// The window that sent this is now the host.
    HostChanged,
}

/// One undoable step: the operation as done, and the operation that undoes it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UndoEntry {
    pub label: String,
    pub done: EditOp,
    pub undo: EditOp,
    pub window: WindowId,
}

/// The shared state of one editing session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub game: Game,
    pub active_scene: String,
    pub open_prefab: Option<String>,
    pub selection: Selection,
    pub play: PlayState,
    #[serde(with = "pairs")]
    pub windows: BTreeMap<WindowId, WindowInfo>,
    pub host: WindowId,
    pub undo: Vec<UndoEntry>,
    pub redo: Vec<UndoEntry>,
    /// The number of changes applied so far; the host numbers each new change with the next one.
    pub seq: u64,
    /// The last request number the host accepted from each window (to drop repeats).
    #[serde(with = "pairs")]
    pub accepted: BTreeMap<WindowId, u64>,
}

impl Default for Session {
    fn default() -> Self {
        Session::new(Game::default())
    }
}

impl Session {
    pub fn new(game: Game) -> Self {
        let active_scene =
            if !game.start_scene.is_empty() { game.start_scene.clone() } else { game.scenes.first().map(|s| s.name.clone()).unwrap_or_default() };
        Session {
            game,
            active_scene,
            open_prefab: None,
            selection: Selection::default(),
            play: PlayState::default(),
            windows: BTreeMap::new(),
            host: WindowId(0),
            undo: Vec::new(),
            redo: Vec::new(),
            seq: 0,
            accepted: BTreeMap::new(),
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// The label of the step Undo would take back.
    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|e| e.label.as_str())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|e| e.label.as_str())
    }

    /// The window's role, if it is in the session.
    pub fn role(&self, window: WindowId) -> Option<WindowRole> {
        self.windows.get(&window).map(|w| w.role)
    }

    /// Checks a request without changing anything, so a host can refuse it cheaply.
    pub fn check(&self, from: WindowId, request: &Request) -> Result<(), SessionError> {
        if !self.windows.contains_key(&from) {
            return Err(SessionError::NotJoined(from));
        }
        match request {
            Request::Edit { op } => {
                op.check_shape()?;
                self.editing()
            }
            Request::Undo => {
                self.editing()?;
                if self.undo.is_empty() { Err(SessionError::NothingTo("undo")) } else { Ok(()) }
            }
            Request::Redo => {
                self.editing()?;
                if self.redo.is_empty() { Err(SessionError::NothingTo("redo")) } else { Ok(()) }
            }
            Request::Select { selection } => {
                if selection.objects.len() > MAX_SELECTION {
                    return Err(SessionError::TooLarge(format!("more than {MAX_SELECTION} selected objects")));
                }
                let mut index = ops::ObjectIndex::new(&self.game);
                match selection.objects.iter().find(|o| !index.contains(&o.target, o.id)) {
                    Some(o) => Err(SessionError::Game(solidcraft_game_core::GameError::NoObject(o.id))),
                    None => Ok(()),
                }
            }
            Request::PlayControl { control } => self.check_play(*control),
            Request::OpenPrefab { prefab } => match prefab {
                Some(name) if self.game.prefab(name).is_none() => Err(solidcraft_game_core::GameError::NoPrefab(name.clone()).into()),
                _ => Ok(()),
            },
            Request::SetActiveScene { scene } => {
                if self.game.scene(scene).is_none() {
                    return Err(solidcraft_game_core::GameError::NoScene(scene.clone()).into());
                }
                self.editing()
            }
            Request::SetCamera { camera } => camera.check(),
        }
    }

    fn editing(&self) -> Result<(), SessionError> {
        if self.play.mode == PlayMode::Editing { Ok(()) } else { Err(SessionError::Playing) }
    }

    fn check_play(&self, control: PlayControl) -> Result<(), SessionError> {
        let mode = self.play.mode;
        let ok = match control {
            PlayControl::Play => mode == PlayMode::Editing && self.game.scene(&self.active_scene).is_some(),
            PlayControl::Pause => mode == PlayMode::Playing,
            PlayControl::Resume => mode == PlayMode::Paused,
            PlayControl::Stop => mode != PlayMode::Editing,
            PlayControl::Step { steps } => {
                if steps == 0 || steps > MAX_STEPS {
                    return Err(SessionError::TooLarge(format!("a step count must be 1 to {MAX_STEPS}")));
                }
                mode == PlayMode::Paused
            }
            PlayControl::SetTimeScale { scale } => {
                if !(scale > 0.0 && scale <= MAX_TIME_SCALE) {
                    return Err(SessionError::Invalid(format!("the time scale must be more than 0 and at most {MAX_TIME_SCALE}")));
                }
                true
            }
        };
        if ok { Ok(()) } else { Err(SessionError::Invalid(format!("{control:?} is not possible while {mode:?}"))) }
    }

    /// Applies a change from `from` and counts it. On an error nothing changed (not even the
    /// count), so the host refuses the request and replicas that fail resynchronise.
    pub fn apply(&mut self, from: WindowId, change: Change) -> Result<(), SessionError> {
        match change {
            Change::Joined { role } => {
                if !self.windows.contains_key(&from) && self.windows.len() >= MAX_WINDOWS {
                    return Err(SessionError::TooLarge(format!("more than {MAX_WINDOWS} windows")));
                }
                let camera = self.windows.get(&from).map(|w| w.camera.clone()).unwrap_or_default();
                self.windows.insert(from, WindowInfo { role, camera });
            }
            Change::Left => {
                self.windows.remove(&from);
                self.accepted.remove(&from);
            }
            Change::HostChanged => self.host = from,
            Change::Request { request } => {
                self.check(from, &request)?;
                self.apply_request(from, *request)?;
            }
        }
        self.seq = self.seq.saturating_add(1);
        Ok(())
    }

    fn apply_request(&mut self, from: WindowId, request: Request) -> Result<(), SessionError> {
        match request {
            Request::Edit { op } => {
                let label = op.label().to_owned();
                let undo = ops::apply(&mut self.game, op.clone())?;
                self.push_undo(UndoEntry { label, done: op, undo, window: from });
                self.redo.clear();
                self.tidy();
            }
            Request::Undo => {
                let Some(entry) = self.undo.pop() else { return Err(SessionError::NothingTo("undo")) };
                match ops::apply(&mut self.game, entry.undo.clone()) {
                    Ok(redo) => {
                        self.redo.push(UndoEntry { label: entry.label, done: entry.undo, undo: redo, window: from });
                        self.tidy();
                    }
                    Err(e) => {
                        self.undo.push(entry);
                        return Err(e);
                    }
                }
            }
            Request::Redo => {
                let Some(entry) = self.redo.pop() else { return Err(SessionError::NothingTo("redo")) };
                match ops::apply(&mut self.game, entry.undo.clone()) {
                    Ok(undo) => {
                        self.push_undo(UndoEntry { label: entry.label, done: entry.undo, undo, window: from });
                        self.tidy();
                    }
                    Err(e) => {
                        self.redo.push(entry);
                        return Err(e);
                    }
                }
            }
            Request::Select { selection } => {
                let mut seen = std::collections::BTreeSet::new();
                let objects = selection.objects.into_iter().filter(|o| seen.insert(o.clone())).collect();
                self.selection = Selection { objects };
            }
            Request::PlayControl { control } => match control {
                PlayControl::Play => {
                    self.play.mode = PlayMode::Playing;
                    self.play.generation = self.play.generation.saturating_add(1);
                    self.play.steps_requested = 0;
                }
                PlayControl::Pause => self.play.mode = PlayMode::Paused,
                PlayControl::Resume => self.play.mode = PlayMode::Playing,
                PlayControl::Stop => self.play.mode = PlayMode::Editing,
                PlayControl::Step { steps } => self.play.steps_requested = self.play.steps_requested.saturating_add(u64::from(steps)),
                PlayControl::SetTimeScale { scale } => self.play.time_scale = scale,
            },
            Request::OpenPrefab { prefab } => self.open_prefab = prefab,
            Request::SetActiveScene { scene } => self.active_scene = scene,
            Request::SetCamera { camera } => {
                if let Some(w) = self.windows.get_mut(&from) {
                    w.camera = camera;
                }
            }
        }
        Ok(())
    }

    fn push_undo(&mut self, entry: UndoEntry) {
        self.undo.push(entry);
        if self.undo.len() > MAX_UNDO {
            let extra = self.undo.len() - MAX_UNDO;
            self.undo.drain(..extra);
        }
    }

    /// After an edit: drop selected objects that are gone, close a prefab that is gone, and
    /// keep the active scene pointing at a scene.
    fn tidy(&mut self) {
        let game = &self.game;
        let mut index = ops::ObjectIndex::new(game);
        self.selection.objects.retain(|o| index.contains(&o.target, o.id));
        if self.open_prefab.as_ref().is_some_and(|p| game.prefab(p).is_none()) {
            self.open_prefab = None;
        }
        if game.scene(&self.active_scene).is_none() {
            self.active_scene = game.scenes.first().map(|s| s.name.clone()).unwrap_or_default();
        }
    }

    /// Checks a session read from a snapshot: every scene and prefab valid, sizes within bounds,
    /// cameras finite.
    pub fn validate(&self) -> Result<(), SessionError> {
        if self.game.scenes.len() > ops::MAX_SCENES || self.game.prefabs.len() > ops::MAX_SCENES {
            return Err(SessionError::TooLarge(format!("more than {} scenes or prefabs", ops::MAX_SCENES)));
        }
        for s in &self.game.scenes {
            s.validate()?;
        }
        for p in &self.game.prefabs {
            solidcraft_game_core::Scene { objects: p.objects.clone(), ..Default::default() }.validate()?;
        }
        if self.undo.len() > MAX_UNDO || self.redo.len() > MAX_UNDO {
            return Err(SessionError::TooLarge(format!("more than {MAX_UNDO} undo steps")));
        }
        if self.windows.len() > MAX_WINDOWS || self.accepted.len() > MAX_WINDOWS {
            return Err(SessionError::TooLarge(format!("more than {MAX_WINDOWS} windows")));
        }
        if self.selection.objects.len() > MAX_SELECTION {
            return Err(SessionError::TooLarge(format!("more than {MAX_SELECTION} selected objects")));
        }
        if !(self.play.time_scale > 0.0 && self.play.time_scale <= MAX_TIME_SCALE) {
            return Err(SessionError::Invalid("time scale out of range".into()));
        }
        self.windows.values().try_for_each(|w| w.camera.check())
    }
}

/// Maps keyed by window as lists of pairs: JSON object keys are strings, and a snapshot travels
/// inside a tagged message, where a string key cannot turn back into a number.
mod pairs {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<K: Serialize + Ord, V: Serialize, S: Serializer>(map: &BTreeMap<K, V>, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(map.iter())
    }

    pub fn deserialize<'de, K: Deserialize<'de> + Ord, V: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<K, V>, D::Error> {
        Ok(Vec::<(K, V)>::deserialize(d)?.into_iter().collect())
    }
}
