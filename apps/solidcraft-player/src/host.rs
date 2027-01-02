//! The part of a player host that does not depend on the window: play modes, the camera, the
//! animation transport, picking, and using objects' controls. The web page and the native window
//! feed a [`Host`] their input and real time, draw [`Host::player`], and show [`Host::ui`].
//! Everything here runs headless, so it is tested without a GPU or a browser.
//!
//! Input reaches the game first: a key or mouse button the game's input map binds is the game's,
//! and the player's own shortcuts only take keys the game leaves free.
use std::collections::{BTreeMap, BTreeSet};

use cad_geom::det;
use game_core::usable::{control_value, set_control_value, use_control};
use game_core::{Control, ControlKind, DriveMotion, ObjectId, PlayMode, SceneView, SeekMode, Transform, Usable, Vec3};

use crate::PlayerError;
use crate::bundle::Bundle;
use crate::camera::{OrbitView, Preset, ViewDirector, ViewSource, game_camera, game_cameras};
use crate::frame::FrameScene;
use crate::pick::{PickCache, Ray, bounds_of, project, ray_from_camera, selectable, subtree};
use crate::player::Player;
use crate::systems::SystemProvider;
use crate::transport::{SEEK_STEPS_PER_FRAME, SeekJob, Transport};
use crate::ui::{BookmarkItem, CameraItem, CameraUi, ControlUi, HotspotUi, InfoUi, MarkerItem, ModeItem, TransportUi, UiAction, UiModel};

/// Seconds without input after which a playing game's overlay may fade.
pub const IDLE_SECONDS: f64 = 3.0;
/// A pointer that moves less than this (CSS pixels) between down and up is a click.
pub const CLICK_SLOP: f64 = 5.0;
/// Two clicks this close in time (seconds) are a double click.
pub const DOUBLE_CLICK: f64 = 0.35;
/// Orbit radians per pixel dragged.
const ORBIT_PER_PX: f64 = 0.008;
/// The tint of the object under the pointer and of the selected one.
pub const HOVER_TINT: [f32; 4] = [1.25, 1.2, 1.0, 1.0];
pub const SELECT_TINT: [f32; 4] = [1.15, 1.3, 1.55, 1.0];
/// The most hotspots shown at once.
pub const MAX_HOTSPOTS: usize = 64;

/// The modes a game offers: its `modes` list (those that name a scene), else every scene.
pub fn modes_of(game: &game_core::Game) -> Vec<PlayMode> {
    let listed: Vec<PlayMode> = game.modes.iter().filter(|m| game.scene(&m.scene).is_some()).cloned().collect();
    if !listed.is_empty() {
        return listed;
    }
    game.scenes.iter().map(|s| PlayMode { scene: s.name.clone(), title: String::new(), description: String::new() }).collect()
}

/// Which mode a `?mode=` value names: a scene name, a mode title, or a 1-based number.
pub fn find_mode(modes: &[PlayMode], asked: &str) -> Option<usize> {
    let asked = asked.trim();
    if asked.is_empty() || asked.len() > 256 {
        return None;
    }
    if let Some(i) = modes.iter().position(|m| m.scene == asked) {
        return Some(i);
    }
    if let Some(i) = modes.iter().position(|m| m.title.eq_ignore_ascii_case(asked)) {
        return Some(i);
    }
    asked.parse::<usize>().ok().filter(|n| *n >= 1 && *n <= modes.len()).map(|n| n - 1)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerKind {
    Mouse,
    Touch,
    Pen,
}

#[derive(Debug, Clone, Copy)]
struct Pointer {
    kind: PointerKind,
    button: i16,
    shift: bool,
    start: [f64; 2],
    at: [f64; 2],
    moved: bool,
}

/// A control being jogged: `dir` per second times its speed.
#[derive(Debug, Clone, PartialEq)]
struct Jog {
    object: ObjectId,
    control: String,
    dir: f64,
    /// The key holding it, or `None` for the overlay's button.
    key: Option<String>,
}

pub struct Host {
    pub player: Player,
    providers: Vec<Box<dyn SystemProvider>>,
    pub modes: Vec<PlayMode>,
    pub mode: usize,
    pub view: ViewDirector,
    pub transport: Transport,
    pub selected: Option<ObjectId>,
    pub hover: Option<ObjectId>,
    /// The toolbar is folded away.
    pub collapsed: bool,
    /// Driven objects' transforms before their first drive in this run of the scene.
    drive_bases: BTreeMap<ObjectId, Transform>,
    jogs: Vec<Jog>,
    /// Buttons to put back to 0 once the game has stepped past their use (the frame used).
    button_resets: Vec<(ObjectId, String, u64)>,
    pointers: BTreeMap<i32, Pointer>,
    pinch: Option<f64>,
    last_click: Option<(f64, [f64; 2])>,
    pending_hover: Option<[f64; 2]>,
    fly_keys: BTreeSet<String>,
    was_playing: bool,
    pick_cache: PickCache,
    /// The view's size in CSS pixels.
    pub viewport: [f64; 2],
    /// Real seconds since the host started.
    clock: f64,
    last_input: f64,
    /// The mode changed since the host last asked (the page updates its address).
    mode_changed: bool,
    /// Bumped whenever something the overlay shows changes shape (not values).
    pub revision: u64,
}

impl Host {
    /// Opens the bundle in `start` (a `?mode=` value) or else `fallback` (a manifest's scene),
    /// else the game's first mode.
    pub fn new(bundle: Bundle, start: Option<&str>, fallback: Option<&str>, providers: Vec<Box<dyn SystemProvider>>) -> Result<Host, PlayerError> {
        let modes = modes_of(&bundle.game);
        let index = start
            .and_then(|s| find_mode(&modes, s))
            .or_else(|| fallback.and_then(|s| find_mode(&modes, s)))
            .or_else(|| modes.iter().position(|m| m.scene == bundle.game.start_scene))
            .unwrap_or(0);
        let scene = modes.get(index).map(|m| m.scene.clone()).or_else(|| fallback.map(str::to_owned));
        let player = Player::new(bundle, scene.as_deref(), &providers)?;
        let mut h = Host {
            player,
            providers,
            modes,
            mode: index,
            view: ViewDirector::default(),
            transport: Transport::default(),
            selected: None,
            hover: None,
            collapsed: false,
            drive_bases: BTreeMap::new(),
            jogs: Vec::new(),
            button_resets: Vec::new(),
            pointers: BTreeMap::new(),
            pinch: None,
            last_click: None,
            pending_hover: None,
            fly_keys: BTreeSet::new(),
            was_playing: false,
            pick_cache: PickCache::default(),
            viewport: [1280.0, 720.0],
            clock: 0.0,
            last_input: 0.0,
            mode_changed: false,
            revision: 0,
        };
        h.enter_mode();
        Ok(h)
    }

    pub fn bundle(&self) -> &Bundle {
        self.player.bundle()
    }

    /// The scene the current mode plays.
    pub fn mode_scene(&self) -> &str {
        self.modes.get(self.mode).map_or(self.player.scene_name(), |m| m.scene.as_str())
    }

    fn scene_view(&self) -> SceneView {
        self.player.world.scene.settings.view.clone()
    }

    fn aspect(&self) -> f64 {
        let [w, h] = self.viewport;
        if w > 0.0 && h > 0.0 && (w / h).is_finite() { w / h } else { 16.0 / 9.0 }
    }

    /// Sets up the transport, camera and selection for the scene the player now runs.
    fn enter_mode(&mut self) {
        let view = self.scene_view();
        self.transport = Transport::new(view.timeline.clone());
        self.view.free_allowed = view.free_camera;
        self.view.follow = None;
        self.selected = None;
        self.hover = None;
        self.drive_bases.clear();
        self.jogs.clear();
        self.button_resets.clear();
        self.player.highlights.clear();
        let scene = self.mode_scene().to_owned();
        let cams = game_cameras(&self.player.world.scene);
        let frame = self.player.frame_scene_raw();
        let fov = OrbitView::default().fov_y;
        let framing =
            all_bounds(&mut self.pick_cache, self.player.bundle(), &frame).map_or(OrbitView::default(), |(c, r)| OrbitView::default().framing(c, r));
        if let Some(saved) = self.view.saved(&scene) {
            let source = match saved.source {
                ViewSource::Game(id) if cams.iter().any(|c| c.object == id) => ViewSource::Game(id),
                _ if !view.free_camera => cams.first().map_or(ViewSource::Free, |c| ViewSource::Game(c.object)),
                _ => ViewSource::Free,
            };
            self.view.jump(source, saved.orbit);
        } else if let Some(b) = view.bookmark(&view.start_view) {
            self.view.jump(ViewSource::Free, OrbitView::from_bookmark(b, fov));
        } else if let Some(c) = cams.first() {
            // Start at the game's camera; the free camera takes over from there when moved.
            let orbit = game_camera(&self.player.world.scene, c.object)
                .map_or(framing, |cam| OrbitView::from_camera(&cam, distance_to(&cam.transform.translation, &framing.target)));
            self.view.jump(ViewSource::Game(c.object), orbit);
        } else {
            self.view.jump(ViewSource::Free, framing);
        }
        self.mode_changed = true;
        self.revision += 1;
    }

    /// Switches to mode `index`: the world starts that scene afresh, every loaded model stays.
    pub fn switch_mode(&mut self, index: usize) -> Result<(), PlayerError> {
        let Some(m) = self.modes.get(index).cloned() else { return Ok(()) };
        if index == self.mode && self.player.scene_name() == m.scene {
            return Ok(());
        }
        let current = self.mode_scene().to_owned();
        self.view.save(&current);
        self.player.restart(&m.scene, &self.providers)?;
        self.mode = index;
        self.enter_mode();
        Ok(())
    }

    /// Whether the mode changed since the last call (so the page can update its address).
    pub fn take_mode_change(&mut self) -> bool {
        std::mem::take(&mut self.mode_changed)
    }

    /// Real time passed since the last frame: steps the game (or a seek), settles the camera,
    /// jogs held controls, picks under the pointer. Returns the game steps taken.
    pub fn tick(&mut self, real_dt: f64) -> Result<u32, PlayerError> {
        let dt = if real_dt.is_finite() { real_dt.clamp(0.0, 1.0) } else { 0.0 };
        self.clock += dt;
        let mut steps = 0;
        if let Some(job) = self.transport.seeking {
            steps += self.continue_seek(job, SEEK_STEPS_PER_FRAME)?;
        } else {
            self.apply_jogs(dt)?;
            self.fly(dt);
            steps = self.player.advance(dt)?;
            let events = self.player.take_events();
            let now = self.player.world.time;
            for (name, data) in self.transport.after_play(&events, now) {
                self.player.world.message(name, None, data);
            }
            if steps > 0 {
                let frame = self.player.world.frame;
                self.button_resets.retain(|(o, c, used)| {
                    if frame > *used {
                        let _ = set_control_value(&mut self.player.world, *o, c, 0.0);
                        false
                    } else {
                        true
                    }
                });
            }
            self.check_end()?;
            self.follow_scene_change();
        }
        self.update_view(dt);
        self.update_hover();
        self.update_highlights();
        Ok(steps)
    }

    /// The game changed its own scene (`world.load_scene`): show that mode if it is one.
    fn follow_scene_change(&mut self) {
        let now = self.player.scene_name().to_owned();
        if self.modes.get(self.mode).is_some_and(|m| m.scene != now) {
            if let Some(i) = self.modes.iter().position(|m| m.scene == now) {
                self.mode = i;
            }
            let view = self.scene_view();
            self.transport = Transport::new(view.timeline);
            self.view.free_allowed = view.free_camera;
            self.selected = None;
            self.mode_changed = true;
            self.revision += 1;
        }
    }

    fn check_end(&mut self) -> Result<(), PlayerError> {
        let Some(d) = self.transport.duration() else { return Ok(()) };
        if self.player.paused || self.player.world.time + 1e-9 < d {
            return Ok(());
        }
        if self.transport.looping {
            self.seek(0.0, false)?;
        } else {
            self.player.paused = true;
        }
        Ok(())
    }

    fn update_view(&mut self, dt: f64) {
        let scene = &self.player.world.scene;
        let clear = game_cameras(scene)
            .first()
            .and_then(|c| game_camera(scene, c.object))
            .map_or(game_core::Camera::default().clear_color, |c| c.clear_color);
        let cam = self.view.update(dt, scene, clear);
        self.player.view = Some(cam);
    }

    fn update_highlights(&mut self) {
        let mut h = BTreeMap::new();
        let scene = &self.player.world.scene;
        if let Some(o) = self.hover.filter(|o| Some(*o) != self.selected) {
            for id in subtree(scene, o) {
                h.insert(id, HOVER_TINT);
            }
        }
        if let Some(o) = self.selected {
            for id in subtree(scene, o) {
                h.insert(id, SELECT_TINT);
            }
        }
        self.player.highlights = h;
    }

    // ---- the transport ----

    /// Seeks the timeline to `t` seconds. `pause_after`: stay paused there (scrubbing).
    pub fn seek(&mut self, t: f64, pause_after: bool) -> Result<(), PlayerError> {
        let t = self.transport.clamp(t);
        let dt = self.player.world.scene.settings.fixed_dt;
        if !(dt.is_finite() && dt > 0.0) {
            return Ok(());
        }
        let was_paused = self.player.paused;
        let pause = pause_after || was_paused;
        self.transport.seeking = None;
        if self.transport.seek_mode() == SeekMode::Pure && t >= dt {
            // Every behaviour is a function of time: one step at the time shows it.
            self.player.world.time = t - dt;
            self.player.world.frame = (t / dt).round().max(1.0) as u64 - 1;
            self.player.step_once()?;
            let _ = self.player.take_events();
            self.transport.jumped(self.player.world.time);
            self.player.paused = pause;
            return Ok(());
        }
        // Replay: the scene from the start, stepped to the time.
        let scene = self.player.scene_name().to_owned();
        let selected = self.selected;
        self.player.restart(&scene, &self.providers)?;
        self.drive_bases.clear();
        self.jogs.clear();
        self.button_resets.clear();
        self.selected = selected.filter(|s| self.player.world.scene.get(*s).is_some());
        let total = (t / dt).round() as u64;
        let job = SeekJob { target: t, done: 0, total, pause_after: pause };
        self.player.paused = true;
        self.transport.seeking = Some(job);
        self.continue_seek(job, SEEK_STEPS_PER_FRAME)?;
        Ok(())
    }

    fn continue_seek(&mut self, mut job: SeekJob, budget: u64) -> Result<u32, PlayerError> {
        let n = job.total.saturating_sub(job.done).min(budget);
        for _ in 0..n {
            self.player.step_once()?;
        }
        let _ = self.player.take_events();
        job.done += n;
        if job.done >= job.total {
            self.transport.seeking = None;
            self.transport.jumped(self.player.world.time);
            self.player.paused = job.pause_after;
        } else {
            self.transport.seeking = Some(job);
        }
        Ok(u32::try_from(n).unwrap_or(u32::MAX))
    }

    /// Runs a replay seek to the end now (headless runs and tests).
    pub fn finish_seek(&mut self) -> Result<(), PlayerError> {
        while let Some(job) = self.transport.seeking {
            self.continue_seek(job, u64::MAX)?;
        }
        Ok(())
    }

    pub fn toggle_play(&mut self) -> Result<(), PlayerError> {
        if self.player.paused {
            // At the end of a timeline that does not loop, play starts it again.
            if let Some(d) = self.transport.duration()
                && self.player.world.time + 1e-9 >= d
            {
                self.seek(0.0, false)?;
            }
            self.player.paused = false;
        } else {
            self.player.paused = true;
        }
        Ok(())
    }

    pub fn set_speed(&mut self, s: f64) {
        if s.is_finite() {
            self.player.set_time_scale(s.clamp(crate::transport::MIN_SPEED, crate::transport::MAX_SPEED));
        }
    }

    // ---- the camera ----

    fn current_draws(&self) -> FrameScene {
        self.player.frame_scene_raw()
    }

    /// Frames everything (H).
    pub fn frame_all(&mut self) {
        let frame = self.current_draws();
        if let Some((c, r)) = all_bounds(&mut self.pick_cache, self.player.bundle(), &frame)
            && self.view.free_allowed
        {
            let goal = self.view.orbit.framing(c, r);
            self.view.go_to(goal);
        }
    }

    /// Focuses the selection (F), or frames everything when nothing is selected.
    pub fn focus(&mut self) {
        let Some(sel) = self.selected else {
            self.frame_all();
            return;
        };
        self.focus_on(sel);
    }

    fn focus_on(&mut self, object: ObjectId) {
        if !self.view.free_allowed {
            return;
        }
        let frame = self.current_draws();
        let objects = subtree(&self.player.world.scene, object);
        let bounds = bounds_of(&mut self.pick_cache, self.player.bundle(), &frame.draws, &objects)
            .or_else(|| self.player.world.scene.world_transform(object).ok().map(|t| (t.translation, 1.0)));
        if let Some((c, r)) = bounds {
            self.view.use_free();
            let goal = self.view.orbit.framing(c, r);
            self.view.go_to(goal);
        }
    }

    pub fn preset(&mut self, p: Preset) {
        if !self.view.free_allowed {
            return;
        }
        self.view.use_free();
        let goal = self.view.orbit.with_preset(p);
        self.view.go_to(goal);
    }

    pub fn bookmark(&mut self, name: &str) {
        let view = self.scene_view();
        if let Some(b) = view.bookmark(name) {
            let goal = OrbitView::from_bookmark(b, self.view.orbit.fov_y);
            self.view.go_to(goal);
        }
    }

    /// Follows the selection with the free camera, or stops following (G).
    pub fn toggle_follow(&mut self) {
        if self.view.follow.is_some() {
            self.view.follow = None;
        } else if let Some(sel) = self.selected
            && self.view.free_allowed
            && let Ok(t) = self.player.world.scene.world_transform(sel)
        {
            self.view.use_free();
            self.view.follow = Some((sel, t.translation));
            self.focus_on(sel);
        }
        self.revision += 1;
    }

    fn fly(&mut self, dt: f64) {
        if self.fly_keys.is_empty() || !self.view.free_allowed {
            return;
        }
        let held = |k: &str| self.fly_keys.contains(k);
        let axis = |pos: &str, neg: &str| f64::from(u8::from(held(pos))) - f64::from(u8::from(held(neg)));
        let (f, r, u) = (axis("key:W", "key:S"), axis("key:D", "key:A"), axis("key:E", "key:Q"));
        if f == 0.0 && r == 0.0 && u == 0.0 {
            return;
        }
        self.view.gesture();
        let s = self.view.fly_speed * dt;
        self.view.orbit.fly(f * s, r * s, u * s);
    }

    // ---- picking and selection ----

    /// The object under a point of the view (CSS pixels), before selection rules.
    pub fn pick_at(&mut self, px: [f64; 2]) -> Option<ObjectId> {
        let ray = self.ray_at(px)?;
        self.pick_ray(&ray)
    }

    fn ray_at(&self, px: [f64; 2]) -> Option<Ray> {
        let [w, h] = self.viewport;
        if !(w > 0.0 && h > 0.0) {
            return None;
        }
        let cam = self.player.view.clone().unwrap_or_else(|| self.player.frame_scene_raw().camera);
        ray_from_camera(&cam, self.aspect(), [px[0] / w, px[1] / h])
    }

    fn pick_ray(&mut self, ray: &Ray) -> Option<ObjectId> {
        let frame = self.player.frame_scene_raw();
        let scene = &self.player.world.scene;
        let hit = self.pick_cache.pick(self.player.bundle(), &frame.draws, ray, |o| selectable(scene, o).is_some())?;
        selectable(scene, hit.object)
    }

    pub fn select(&mut self, object: Option<ObjectId>) {
        let object = object.filter(|o| self.player.world.scene.get(*o).is_some());
        if self.selected != object {
            self.selected = object;
            if self.view.follow.is_some_and(|(f, _)| Some(f) != object) {
                self.view.follow = None;
            }
            self.revision += 1;
        }
    }

    fn update_hover(&mut self) {
        if let Some(p) = self.pending_hover.take() {
            let h = self.pick_at(p);
            if h != self.hover {
                self.hover = h;
            }
        }
    }

    // ---- controls ----

    /// Uses a control: stores the value, tells the game, and moves what it drives.
    pub fn use_control(&mut self, object: ObjectId, control: &str, value: f64) -> Result<f64, PlayerError> {
        let c = self.control(object, control).ok_or_else(|| PlayerError::Usage(format!("no control {control:?} on object {}", object.0)))?;
        let v = use_control(&mut self.player.world, object, control, value)?;
        if c.kind == ControlKind::Button {
            let f = self.player.world.frame;
            if self.button_resets.len() < 256 {
                self.button_resets.push((object, control.to_owned(), f));
            }
        }
        self.drive(object, &c, v);
        Ok(v)
    }

    fn control(&self, object: ObjectId, control: &str) -> Option<Control> {
        let o = self.player.world.scene.get(object)?;
        Usable::read(o).ok().flatten()?.control(control).cloned()
    }

    /// Moves a control's driven object to `value` from where it started.
    fn drive(&mut self, object: ObjectId, c: &Control, value: f64) {
        let Some(d) = &c.drive else { return };
        let Some(target) = find_driven(&self.player.world.scene, object, &d.object) else { return };
        let Some(o) = self.player.world.scene.get_mut(target) else { return };
        let base = *self.drive_bases.entry(target).or_insert(o.transform);
        let axis = normalized(d.axis);
        let t = match d.motion {
            DriveMotion::Rotate => {
                let r = Transform::from_axis_angle(axis, value);
                Transform { rotation: base.mul(&r).rotation, ..base }
            }
            DriveMotion::Slide => {
                let along = Transform { translation: [0.0; 3], rotation: base.rotation, scale: [1.0; 3] }.apply(axis);
                Transform {
                    translation: [
                        base.translation[0] + along[0] * value,
                        base.translation[1] + along[1] * value,
                        base.translation[2] + along[2] * value,
                    ],
                    ..base
                }
            }
        };
        if t.is_finite() {
            o.transform = t;
            self.player.world.refresh_transforms();
        }
    }

    fn apply_jogs(&mut self, dt: f64) -> Result<(), PlayerError> {
        if dt <= 0.0 || self.jogs.is_empty() {
            return Ok(());
        }
        for j in self.jogs.clone() {
            let Some(c) = self.control(j.object, &j.control) else { continue };
            let now = control_value(&self.player.world, j.object, &j.control).unwrap_or(c.value);
            let next = c.clamp(now + j.dir * c.speed.abs() * dt);
            if (next - now).abs() > 1e-12 {
                self.use_control(j.object, &j.control, next)?;
            }
        }
        Ok(())
    }

    fn start_jog(&mut self, object: ObjectId, control: &str, dir: f64, key: Option<String>) {
        self.jogs.retain(|j| !(j.object == object && j.control == control));
        if self.jogs.len() < 32 {
            self.jogs.push(Jog { object, control: control.to_owned(), dir: dir.signum(), key });
        }
    }

    /// Every usable object's controls that `binding` uses, as `(object, control, back)`.
    fn controls_for_key(&self, binding: &str) -> Vec<(ObjectId, Control, bool)> {
        let mut out = Vec::new();
        for o in self.player.world.scene.objects.iter().filter(|o| o.active) {
            let Ok(Some(u)) = Usable::read(o) else { continue };
            for c in u.controls {
                if c.key == binding {
                    out.push((o.id, c, false));
                } else if c.key_back == binding {
                    out.push((o.id, c, true));
                }
                if out.len() >= 16 {
                    return out;
                }
            }
        }
        out
    }

    /// A key went down or up. `game_binds`: the game's input map uses it, so it is the game's
    /// alone. Otherwise a control's key uses that control, else the player's own shortcuts.
    /// Returns whether the player used it.
    pub fn key(&mut self, binding: &str, down: bool, game_binds: bool) -> Result<bool, PlayerError> {
        self.last_input = self.clock;
        if !down {
            let before = self.jogs.len();
            self.jogs.retain(|j| j.key.as_deref() != Some(binding));
            let was_fly = self.fly_keys.remove(binding);
            return Ok(before != self.jogs.len() || was_fly);
        }
        if game_binds {
            return Ok(false);
        }
        let mut used = false;
        for (object, c, back) in self.controls_for_key(binding) {
            used = true;
            match c.kind {
                ControlKind::Button => {
                    self.use_control(object, &c.id, 1.0)?;
                }
                ControlKind::Toggle => {
                    let v = control_value(&self.player.world, object, &c.id).unwrap_or(0.0);
                    self.use_control(object, &c.id, if v >= 0.5 { 0.0 } else { 1.0 })?;
                }
                ControlKind::Choice => {
                    let v = control_value(&self.player.world, object, &c.id).unwrap_or(0.0);
                    let n = c.options.len().max(1) as f64;
                    let next = if back { (v - 1.0).rem_euclid(n) } else { (v + 1.0).rem_euclid(n) };
                    self.use_control(object, &c.id, next)?;
                }
                ControlKind::Slider => {
                    let v = control_value(&self.player.world, object, &c.id).unwrap_or(c.value);
                    let (lo, hi) = c.range();
                    let step = if c.step > 0.0 { c.step } else { (hi - lo) / 10.0 };
                    self.use_control(object, &c.id, if back { v - step } else { v + step })?;
                }
                ControlKind::Jog => self.start_jog(object, &c.id, if back { -1.0 } else { 1.0 }, Some(binding.to_owned())),
            }
        }
        if used {
            return Ok(true);
        }
        self.host_key(binding)
    }

    /// The player's own shortcuts.
    fn host_key(&mut self, binding: &str) -> Result<bool, PlayerError> {
        if let Some(d) = binding.strip_prefix("key:").and_then(|k| k.parse::<usize>().ok()).filter(|d| (1..=9).contains(d)) {
            if d <= self.modes.len() {
                self.switch_mode(d - 1)?;
                return Ok(true);
            }
            return Ok(false);
        }
        match binding {
            "key:Space" | "key:P" => self.toggle_play()?,
            "key:Period" => {
                self.player.paused = true;
                self.player.step_once()?;
            }
            "key:Comma" => self.step_back()?,
            "key:BracketLeft" => self.set_speed(Transport::step_speed(self.player.time_scale(), false)),
            "key:BracketRight" => self.set_speed(Transport::step_speed(self.player.time_scale(), true)),
            "key:Backslash" => self.set_speed(1.0),
            "key:L" => {
                self.transport.looping = !self.transport.looping;
            }
            "key:Home" => self.seek(0.0, self.player.paused)?,
            "key:End" => {
                let end = self.transport.duration().unwrap_or(self.player.world.time);
                self.seek(end, true)?;
            }
            "key:PageUp" => self.marker(false)?,
            "key:PageDown" => self.marker(true)?,
            "key:C" => {
                let cams = game_cameras(&self.player.world.scene);
                self.view.cycle(&cams);
            }
            "key:F" => self.focus(),
            "key:H" => self.frame_all(),
            "key:G" => self.toggle_follow(),
            "key:U" => {
                self.collapsed = !self.collapsed;
                self.revision += 1;
            }
            "key:Escape" => {
                self.jogs.clear();
                if self.view.follow.is_some() {
                    self.view.follow = None;
                } else {
                    self.select(None);
                }
            }
            "key:Numpad1" => self.preset(Preset::Front),
            "key:Numpad3" => self.preset(Preset::Side),
            "key:Numpad7" => self.preset(Preset::Top),
            "key:Numpad5" => self.preset(Preset::Iso),
            "key:W" | "key:A" | "key:S" | "key:D" | "key:Q" | "key:E" if self.view.free_allowed => {
                self.fly_keys.insert(binding.to_owned());
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// One fixed step back along the timeline (a seek), paused.
    pub fn step_back(&mut self) -> Result<(), PlayerError> {
        let dt = self.player.world.scene.settings.fixed_dt;
        let t = (self.player.world.time - dt).max(0.0);
        self.seek(t, true)
    }

    fn marker(&mut self, next: bool) -> Result<(), PlayerError> {
        let (prev, after) = self.transport.neighbours(self.player.world.time);
        let to = if next { after } else { prev.or(Some(0.0)) };
        if let Some(t) = to {
            self.seek(t, self.player.paused)?;
        }
        Ok(())
    }

    // ---- pointer ----

    /// A pointer went down at `at` (CSS pixels). `game_binds`: the game binds this mouse button.
    pub fn pointer_down(&mut self, id: i32, kind: PointerKind, button: i16, at: [f64; 2], shift: bool, game_binds: bool) {
        self.last_input = self.clock;
        if !(at[0].is_finite() && at[1].is_finite()) || self.pointers.len() >= 10 {
            return;
        }
        // A mouse button the game binds stays the game's; the camera uses the others.
        let button = if game_binds && kind == PointerKind::Mouse { -1 } else { button };
        self.pointers.insert(id, Pointer { kind, button, shift, start: at, at, moved: false });
        self.pinch = self.pinch_distance();
    }

    fn pinch_distance(&self) -> Option<f64> {
        let touches: Vec<&Pointer> = self.pointers.values().filter(|p| p.kind != PointerKind::Mouse).collect();
        if touches.len() == 2 {
            let (a, b) = (touches[0].at, touches[1].at);
            Some(det::hypot(a[0] - b[0], a[1] - b[1]))
        } else {
            None
        }
    }

    /// A pointer moved (held or hovering).
    pub fn pointer_move(&mut self, id: i32, at: [f64; 2]) {
        if !(at[0].is_finite() && at[1].is_finite()) {
            return;
        }
        let Some(p) = self.pointers.get(&id).copied() else {
            // A mouse hovering: pick what is under it next frame.
            self.pending_hover = Some(at);
            return;
        };
        self.last_input = self.clock;
        let d = [at[0] - p.at[0], at[1] - p.at[1]];
        let moved = p.moved || det::hypot(at[0] - p.start[0], at[1] - p.start[1]) > CLICK_SLOP;
        if let Some(q) = self.pointers.get_mut(&id) {
            q.at = at;
            q.moved = moved;
        }
        if !moved {
            return;
        }
        let h = self.viewport[1].max(1.0);
        if self.pointers.len() >= 2 {
            // Two fingers: pinch zooms, the pair's motion pans.
            let now = self.pinch_distance();
            if let (Some(before), Some(now)) = (self.pinch, now)
                && before > 1.0
                && now > 1.0
                && self.view.gesture()
            {
                self.view.orbit.zoom(before / now);
                self.view.orbit.pan(d[0] / h / 2.0, d[1] / h / 2.0);
            }
            self.pinch = now;
            return;
        }
        let pan = match (p.kind, p.button) {
            (PointerKind::Mouse, 0) => p.shift,
            (PointerKind::Mouse, 1) => true,
            // Right drag pans, or orbits when the left button is the game's.
            (PointerKind::Mouse, 2) => p.shift || !self.mouse_left_is_games(),
            (PointerKind::Mouse, _) => return,
            _ => false,
        };
        if !self.view.gesture() {
            return;
        }
        let right_orbits = p.kind == PointerKind::Mouse && p.button == 2 && self.mouse_left_is_games();
        if pan && !right_orbits {
            self.view.orbit.pan(d[0] / h, d[1] / h);
        } else {
            self.view.orbit.orbit(d[0] * ORBIT_PER_PX, d[1] * ORBIT_PER_PX);
        }
    }

    fn mouse_left_is_games(&self) -> bool {
        self.player.bundle().game.input.actions.iter().any(|a| a.positive.iter().chain(a.negative.iter()).any(|b| b.0 == "mouse:left"))
    }

    /// A pointer went up: a click selects (a double click focuses).
    pub fn pointer_up(&mut self, id: i32, at: [f64; 2]) {
        let Some(p) = self.pointers.remove(&id) else { return };
        self.pinch = self.pinch_distance();
        if p.moved || !(at[0].is_finite() && at[1].is_finite()) {
            return;
        }
        let picked = self.pick_at(at);
        let double = self.last_click.is_some_and(|(t, q)| self.clock - t < DOUBLE_CLICK && det::hypot(q[0] - at[0], q[1] - at[1]) < CLICK_SLOP * 2.0);
        self.select(picked);
        if double {
            self.focus();
            self.last_click = None;
        } else {
            self.last_click = Some((self.clock, at));
        }
    }

    /// Pointers cancelled (the window lost focus).
    pub fn pointer_cancel(&mut self) {
        self.pointers.clear();
        self.pinch = None;
        self.jogs.clear();
        self.fly_keys.clear();
    }

    /// The wheel: zoom, or the fly speed while flying. `delta` in pixels, positive away.
    pub fn wheel(&mut self, delta: f64) {
        self.last_input = self.clock;
        if !delta.is_finite() || delta == 0.0 {
            return;
        }
        let d = delta.clamp(-500.0, 500.0);
        if !self.fly_keys.is_empty() {
            self.view.fly_speed = (self.view.fly_speed * det::exp(-d * 0.002)).clamp(0.1, 500.0);
            return;
        }
        if self.view.gesture() {
            self.view.orbit.zoom(det::exp(d * 0.0015));
        }
    }

    /// Something on the overlay was used.
    pub fn action(&mut self, a: UiAction) -> Result<(), PlayerError> {
        self.last_input = self.clock;
        match a {
            UiAction::Mode(i) => self.switch_mode(i)?,
            UiAction::FreeCamera => {
                if self.view.free_allowed {
                    self.view.use_free();
                }
            }
            UiAction::GameCamera(id) => {
                if game_cameras(&self.player.world.scene).iter().any(|c| c.object == id) {
                    self.view.use_game(id);
                }
            }
            UiAction::CycleCamera => {
                let cams = game_cameras(&self.player.world.scene);
                self.view.cycle(&cams);
            }
            UiAction::Preset(p) => self.preset(p),
            UiAction::Bookmark(name) => self.bookmark(&name),
            UiAction::Focus => self.focus(),
            UiAction::FrameAll => self.frame_all(),
            UiAction::Follow => self.toggle_follow(),
            UiAction::TogglePlay => self.toggle_play()?,
            UiAction::Step => {
                self.player.paused = true;
                self.player.step_once()?;
            }
            UiAction::StepBack => self.step_back()?,
            UiAction::SpeedUp => self.set_speed(Transport::step_speed(self.player.time_scale(), true)),
            UiAction::SpeedDown => self.set_speed(Transport::step_speed(self.player.time_scale(), false)),
            UiAction::Speed(s) => self.set_speed(s),
            UiAction::Loop => self.transport.looping = !self.transport.looping,
            UiAction::Seek(t) => self.seek(t, true)?,
            UiAction::ScrubStart => {
                self.was_playing = !self.player.paused;
                self.player.paused = true;
            }
            UiAction::ScrubEnd => {
                if self.was_playing {
                    if let Some(job) = self.transport.seeking.as_mut() {
                        job.pause_after = false;
                    } else {
                        self.player.paused = false;
                    }
                }
                self.was_playing = false;
            }
            UiAction::PrevMarker => self.marker(false)?,
            UiAction::NextMarker => self.marker(true)?,
            UiAction::Select(o) => self.select(o),
            UiAction::Use { object, control, value } => {
                self.use_control(object, &control, value)?;
            }
            UiAction::Jog { object, control, dir } => {
                if self.control(object, &control).is_some_and(|c| c.kind == ControlKind::Jog) {
                    self.start_jog(object, &control, dir, None);
                }
            }
            UiAction::JogStop => self.jogs.retain(|j| j.key.is_some()),
            UiAction::ToggleToolbar => {
                self.collapsed = !self.collapsed;
                self.revision += 1;
            }
        }
        Ok(())
    }

    // ---- what the overlay shows ----

    pub fn ui(&self) -> UiModel {
        let scene = &self.player.world.scene;
        let view = &scene.settings.view;
        let cams = game_cameras(scene);
        let (source, game_camera) = match self.view.source {
            ViewSource::Free => ("free", None),
            ViewSource::Game(id) => ("game", Some(id.0)),
        };
        let time = self.transport.seeking.map_or(self.player.world.time, |j| j.target);
        let transport = TransportUi {
            paused: self.player.paused,
            speed: self.player.time_scale(),
            time,
            duration: self.transport.duration(),
            looping: self.transport.looping,
            seek: match self.transport.seek_mode() {
                SeekMode::Pure => "pure".into(),
                SeekMode::Replay => "replay".into(),
            },
            markers: self.transport.markers().into_iter().map(|m| MarkerItem { time: m.time, label: m.label, runtime: m.runtime }).collect(),
            seeking: self.transport.seeking.map(|j| j.progress()),
            caption: self.transport.caption(time),
        };
        UiModel {
            title: self.player.bundle().game.name.clone(),
            modes: self
                .modes
                .iter()
                .map(|m| ModeItem { scene: m.scene.clone(), title: m.display_title().to_owned(), description: m.description.clone() })
                .collect(),
            mode: self.mode,
            camera: CameraUi {
                source: source.into(),
                game_camera,
                free_allowed: self.view.free_allowed,
                cameras: cams.iter().map(|c| CameraItem { object: c.object.0, name: c.name.clone() }).collect(),
                bookmarks: view.bookmarks.iter().map(|b| BookmarkItem { name: b.name.clone(), title: b.display_title().to_owned() }).collect(),
                following: self.view.follow.is_some(),
                fly_speed: self.view.fly_speed,
            },
            transport,
            info: self.selected.and_then(|s| self.info(s)),
            hover: self.hover.and_then(|h| scene.get(h)).map(|o| {
                Usable::read(o).ok().flatten().map_or_else(|| o.name.clone(), |u| if u.title.is_empty() { o.name.clone() } else { u.title })
            }),
            hotspots: self.hotspots(),
            collapsed: self.collapsed,
            idle: !self.player.paused && self.clock - self.last_input > IDLE_SECONDS && self.selected.is_none(),
        }
    }

    fn info(&self, id: ObjectId) -> Option<InfoUi> {
        let o = self.player.world.scene.get(id)?;
        let u = Usable::read(o).ok().flatten().unwrap_or_default();
        let mut labels = u.labels.clone();
        if labels.is_empty() {
            labels = o.tags.clone();
        }
        let controls = u
            .controls
            .iter()
            .map(|c| {
                let (min, max) = c.range();
                let key_name = |k: &str| k.strip_prefix("key:").unwrap_or(k).to_owned();
                let keys = match (c.key.is_empty(), c.key_back.is_empty()) {
                    (false, false) => format!("{} / {}", key_name(&c.key_back), key_name(&c.key)),
                    (false, true) => key_name(&c.key),
                    (true, false) => key_name(&c.key_back),
                    (true, true) => String::new(),
                };
                ControlUi {
                    id: c.id.clone(),
                    label: c.display_label().to_owned(),
                    kind: c.kind,
                    value: u.value(&c.id).unwrap_or(c.value),
                    min,
                    max,
                    step: c.step,
                    unit: c.unit.clone(),
                    options: c.options.clone(),
                    tone: c.tone,
                    keys,
                    drives: c.drive.is_some(),
                }
            })
            .collect();
        Some(InfoUi {
            object: id.0,
            name: o.name.clone(),
            title: if u.title.is_empty() { o.name.clone() } else { u.title.clone() },
            description: u.description.clone(),
            labels,
            fields: u.fields.iter().map(|f| (f.label.clone(), f.value.clone())).collect(),
            controls,
        })
    }

    fn hotspots(&self) -> Vec<HotspotUi> {
        let Some(cam) = self.player.view.as_ref() else { return Vec::new() };
        let scene = &self.player.world.scene;
        let mut out = Vec::new();
        for o in scene.objects.iter().filter(|o| o.active) {
            let Ok(Some(u)) = Usable::read(o) else { continue };
            let spots: Vec<&Control> = u.controls.iter().filter(|c| c.hotspot).collect();
            if spots.is_empty() {
                continue;
            }
            let Ok(t) = scene.world_transform(o.id) else { continue };
            let Some([x, y]) = project(cam, self.aspect(), t.apply(u.hotspot)) else { continue };
            if !(-0.05..=1.05).contains(&x) || !(-0.05..=1.05).contains(&y) {
                continue;
            }
            for (i, c) in spots.into_iter().enumerate() {
                if out.len() >= MAX_HOTSPOTS {
                    return out;
                }
                out.push(HotspotUi {
                    object: o.id.0,
                    control: c.id.clone(),
                    label: c.display_label().to_owned(),
                    kind: c.kind,
                    tone: c.tone,
                    value: u.value(&c.id).unwrap_or(c.value),
                    x,
                    y: y + 0.045 * i as f64,
                });
            }
        }
        out
    }

    /// A one-line summary for a window title or a log line.
    pub fn status_line(&self) -> String {
        let m = self.modes.get(self.mode).map_or("", |m| m.display_title());
        let cam = match self.view.source {
            ViewSource::Free => crate::ui::text::FREE_CAMERA.to_owned(),
            ViewSource::Game(id) => self.player.world.scene.get(id).map_or_else(String::new, |o| o.name.clone()),
        };
        let t = self.player.world.time;
        let clock = match self.transport.duration() {
            Some(d) => format!("{t:.2} / {d:.2} s"),
            None => format!("{t:.2} s"),
        };
        let state = if self.player.paused { "paused" } else { "playing" };
        let sel = self.selected.and_then(|s| self.player.world.scene.get(s)).map_or_else(String::new, |o| format!(" · {}", o.name));
        format!("{m} · {cam} · {clock} {state} ×{}{sel}", self.player.time_scale())
    }
}

fn distance_to(a: &Vec3, b: &Vec3) -> f64 {
    let d = [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1.0)
}

fn normalized(v: Vec3) -> Vec3 {
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if n.is_finite() && n > 1e-12 { [v[0] / n, v[1] / n, v[2] / n] } else { [0.0, 0.0, 1.0] }
}

fn all_bounds(cache: &mut PickCache, bundle: &Bundle, frame: &FrameScene) -> Option<(Vec3, f64)> {
    let all: Vec<ObjectId> = frame.draws.iter().map(|d| d.object).collect();
    bounds_of(cache, bundle, &frame.draws, &all)
}

/// The object a drive names from `owner`: the owner itself (empty), a descendant by name or
/// path (`Turret pivot/Gun pivot`), else the first object in the scene with that name.
pub fn find_driven(scene: &game_core::Scene, owner: ObjectId, path: &str) -> Option<ObjectId> {
    let path = path.trim_matches('/');
    if path.is_empty() {
        return Some(owner);
    }
    let mut at = owner;
    let mut ok = true;
    for part in path.split('/') {
        match scene.children(at).find(|c| c.name == part) {
            Some(c) => at = c.id,
            None => {
                ok = false;
                break;
            }
        }
    }
    if ok {
        return Some(at);
    }
    // Any descendant with the last name, then any object.
    let last = path.rsplit('/').next().unwrap_or(path);
    subtree(scene, owner).into_iter().find(|id| scene.get(*id).is_some_and(|o| o.name == last)).or_else(|| scene.find(last).map(|o| o.id))
}
