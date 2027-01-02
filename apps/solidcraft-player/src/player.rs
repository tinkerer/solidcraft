//! A game while it plays: the [`World`], the systems that act on it and the clock that steps it.
//! Hosts (the native window, the web page, the headless run) own a [`Player`], feed it input
//! and real time, and draw [`Player::frame_scene`].
use std::collections::BTreeMap;

use game_core::{GameEvent, ObjectId, System, World};

use crate::PlayerError;
use crate::bundle::Bundle;
use crate::frame::{FrameCamera, FrameScene};
use crate::hud::Hud;
use crate::providers::{LogicProvider, ScriptProvider};
use crate::systems::{RustBehaviourRegistry, SystemProvider, unhandled_behaviours};

/// The most fixed steps one [`Player::advance`] takes (as `game_core::World::advance`).
pub const MAX_STEPS_PER_ADVANCE: u32 = 8;

/// The most recent events a player keeps for its host to show.
pub const RECENT_EVENTS: usize = 64;

/// How long the world's event list grows before the player empties it (well under
/// `game_core::world::MAX_EVENTS`).
pub const DRAIN_EVENTS_AT: usize = 8192;

pub struct Player {
    pub world: World,
    bundle: Bundle,
    systems: Vec<Box<dyn System>>,
    /// Behaviour components no linked-in provider runs.
    pub unhandled: Vec<String>,
    /// Stepping is stopped (the host still draws).
    pub paused: bool,
    /// Game seconds per real second (0..=8).
    time_scale: f64,
    accumulator: f64,
    started: bool,
    /// Events seen, by kind (`spawned`, `collision`, message names as `message:<name>`).
    pub event_counts: BTreeMap<String, u64>,
    /// The last [`RECENT_EVENTS`] events, oldest first.
    pub recent: Vec<GameEvent>,
    /// Text the game shows over the view.
    pub hud: Hud,
    /// How many of the world's events the player has read.
    seen: usize,
    /// The camera the host shows the scene through (the free camera, a chosen game camera);
    /// `None`: the scene's highest-priority camera.
    pub view: Option<FrameCamera>,
    /// Objects drawn tinted (hover and selection), with the tint.
    pub highlights: BTreeMap<ObjectId, [f32; 4]>,
    /// Events since the host last took them ([`Player::take_events`]), at most
    /// [`DRAIN_EVENTS_AT`].
    fresh: Vec<GameEvent>,
}

/// The providers every player has, in step order: the Rust behaviours compiled into it,
/// TypeScript, then Logic Graphs. Physics (`game-physics`) goes between TypeScript and the
/// graphs when it is linked in, so the graphs see the step's collisions.
pub fn default_providers() -> Vec<Box<dyn SystemProvider>> {
    vec![Box::new(RustBehaviourRegistry::default()), Box::new(ScriptProvider), Box::new(LogicProvider)]
}

impl Player {
    /// Opens `scene` (or the game's start scene) and makes each provider's systems, in order.
    pub fn new(bundle: Bundle, scene: Option<&str>, providers: &[Box<dyn SystemProvider>]) -> Result<Player, PlayerError> {
        let world = World::new(bundle.game.clone(), scene)?;
        let mut systems = Vec::new();
        for p in providers {
            systems.extend(p.systems(&bundle)?);
        }
        let unhandled = unhandled_behaviours(&bundle, providers);
        for u in &unhandled {
            log::warn!("not run by this player: {u}");
        }
        Ok(Player {
            world,
            bundle,
            systems,
            unhandled,
            paused: false,
            time_scale: 1.0,
            accumulator: 0.0,
            started: false,
            event_counts: BTreeMap::new(),
            recent: Vec::new(),
            hud: Hud::default(),
            seen: 0,
            view: None,
            highlights: BTreeMap::new(),
            fresh: Vec::new(),
        })
    }

    pub fn bundle(&self) -> &Bundle {
        &self.bundle
    }

    pub fn time_scale(&self) -> f64 {
        self.time_scale
    }

    /// Slow motion or fast forward; a non-finite value is ignored.
    pub fn set_time_scale(&mut self, scale: f64) {
        if scale.is_finite() {
            self.time_scale = scale.clamp(0.0, 8.0);
        }
    }

    /// The player's own keys, for a key the game does not bind: P pauses, `.` takes one step
    /// while paused, `[` and `]` halve and double the time scale, `\\` sets it back to 1.
    /// Returns whether the key was one of them. Errors of a single step are returned.
    pub fn host_key(&mut self, binding: &str) -> Result<bool, PlayerError> {
        match binding {
            "key:P" => self.paused = !self.paused,
            "key:Period" if self.paused => self.step_once()?,
            "key:BracketLeft" => self.set_time_scale(self.time_scale * 0.5),
            "key:BracketRight" => self.set_time_scale((self.time_scale * 2.0).max(1.0 / 64.0)),
            "key:Backslash" => self.set_time_scale(1.0),
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// One line about the clock for a host's status display: paused and time scale.
    pub fn clock_status(&self) -> String {
        let mut parts = Vec::new();
        if self.paused {
            parts.push("paused (P resumes, . steps)".to_owned());
        }
        if (self.time_scale - 1.0).abs() > 1e-9 {
            parts.push(format!("time × {}", self.time_scale));
        }
        parts.join(" · ")
    }

    /// The names of the systems, in the order they step.
    pub fn system_names(&self) -> Vec<String> {
        self.systems.iter().map(|s| s.name().to_owned()).collect()
    }

    /// Runs every system's `start` once (the first advance or step does it too).
    pub fn start(&mut self) -> Result<(), PlayerError> {
        if self.started {
            return Ok(());
        }
        self.started = true;
        for s in &mut self.systems {
            s.start(&mut self.world)?;
        }
        self.after_step();
        Ok(())
    }

    /// One fixed step of the scene's `fixed_dt`, whatever the clock says (single-step).
    pub fn step_once(&mut self) -> Result<(), PlayerError> {
        self.start()?;
        self.step_inner()?;
        self.after_step();
        Ok(())
    }

    fn step_inner(&mut self) -> Result<(), PlayerError> {
        let dt = self.world.scene.settings.fixed_dt;
        let mut refs: Vec<&mut dyn System> = self.systems.iter_mut().map(|s| s.as_mut() as &mut dyn System).collect();
        self.world.step(&mut refs, dt)?;
        // A press or release is seen by exactly one step.
        self.world.input.begin_frame();
        Ok(())
    }

    /// Real time passed since the last call, in seconds: takes the fixed steps it covers (at
    /// most [`MAX_STEPS_PER_ADVANCE`]; a stalled tab does not spiral) and returns how many.
    pub fn advance(&mut self, elapsed: f64) -> Result<u32, PlayerError> {
        self.start()?;
        let dt = self.world.scene.settings.fixed_dt;
        if !(dt.is_finite() && dt > 0.0) {
            return Err(PlayerError::Game(game_core::GameError::NotFinite { field: "fixed_dt" }));
        }
        if !self.paused && elapsed.is_finite() && elapsed > 0.0 {
            self.accumulator = (self.accumulator + elapsed * self.time_scale).min(dt * f64::from(MAX_STEPS_PER_ADVANCE));
        }
        let mut n = 0;
        while self.accumulator >= dt && n < MAX_STEPS_PER_ADVANCE {
            self.step_inner()?;
            self.accumulator -= dt;
            n += 1;
            self.after_step();
        }
        Ok(n)
    }

    /// How far between the last step and the next one the clock is (0..1), for hosts that
    /// interpolate.
    pub fn alpha(&self) -> f64 {
        let dt = self.world.scene.settings.fixed_dt;
        if dt > 0.0 { (self.accumulator / dt).clamp(0.0, 1.0) } else { 0.0 }
    }

    fn collect_events(&mut self) {
        let fresh: Vec<GameEvent> = self.world.events().get(self.seen..).unwrap_or_default().to_vec();
        self.seen = self.world.events().len();
        for e in fresh {
            self.hud.apply(&e);
            if self.fresh.len() < DRAIN_EVENTS_AT {
                self.fresh.push(e.clone());
            }
            let kind = match &e {
                GameEvent::Spawned { .. } => "spawned".to_owned(),
                GameEvent::Despawned { .. } => "despawned".to_owned(),
                GameEvent::Collision { .. } => "collision".to_owned(),
                GameEvent::Trigger { .. } => "trigger".to_owned(),
                GameEvent::Message { name, .. } => format!("message:{}", name.chars().take(64).collect::<String>()),
            };
            if self.event_counts.len() < 1024 || self.event_counts.contains_key(&kind) {
                *self.event_counts.entry(kind).or_insert(0) += 1;
            }
            if self.recent.len() >= RECENT_EVENTS {
                self.recent.remove(0);
            }
            self.recent.push(e);
        }
    }

    /// Reads the step's events, and empties the world's list once it is long. Systems read the
    /// list through their own cursors and a message sent after a system ran reaches it next step,
    /// so the list is kept across steps and frames and emptied only rarely.
    fn after_step(&mut self) {
        self.collect_events();
        if self.world.events().len() >= DRAIN_EVENTS_AT {
            self.world.drain_events();
            self.seen = 0;
        }
    }

    /// The events since the last call (the host's per-frame look at what happened).
    pub fn take_events(&mut self) -> Vec<GameEvent> {
        std::mem::take(&mut self.fresh)
    }

    /// The scene's name as it plays now (a behaviour may have loaded another).
    pub fn scene_name(&self) -> &str {
        &self.world.scene.name
    }

    /// The scene's draws and own camera, without the host's view or highlights.
    pub fn frame_scene_raw(&self) -> FrameScene {
        FrameScene::extract(&self.world.scene, &self.bundle)
    }

    /// What to draw now: the scene seen through [`Player::view`] when the host set one, with
    /// [`Player::highlights`] applied.
    pub fn frame_scene(&self) -> FrameScene {
        let mut f = FrameScene::extract(&self.world.scene, &self.bundle);
        if let Some(v) = &self.view {
            f.camera = v.clone();
        }
        if !self.highlights.is_empty() {
            for d in &mut f.draws {
                if let Some(t) = self.highlights.get(&d.object) {
                    for k in 0..3 {
                        d.color[k] = (d.color[k] * t[k]).min(1.0);
                    }
                }
            }
        }
        f
    }

    /// Starts `scene` afresh: a new world from the game and new systems from `providers`,
    /// keeping the bundle (and so every baked model, material and texture the host has
    /// uploaded), the clock's pause and time scale. Used to switch modes and to seek by replay.
    pub fn restart(&mut self, scene: &str, providers: &[Box<dyn SystemProvider>]) -> Result<(), PlayerError> {
        let world = World::new(self.bundle.game.clone(), Some(scene))?;
        let mut systems = Vec::new();
        for p in providers {
            systems.extend(p.systems(&self.bundle)?);
        }
        self.world = world;
        self.systems = systems;
        self.accumulator = 0.0;
        self.started = false;
        self.event_counts.clear();
        self.recent.clear();
        self.hud = Hud::default();
        self.seen = 0;
        self.highlights.clear();
        self.fresh.clear();
        Ok(())
    }
}
