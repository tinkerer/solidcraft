//! Play mode in the window: the assembly played as rigid bodies (`play.start`), stepped each
//! frame by the frame's time, with a small panel to pause, restart and stop it and to drive its
//! joints, and the pointer to pull a part by a spring or (Shift) send it somewhere by its
//! powered joints.
//!
//! The window holds no physics: every step, drive, grab and reach is the engine's `play.*`
//! command, the ones a script calls, and each step is shown as a joint drag's frame is (the
//! bodies moved on the GPU, `viewport_joint_motions`).

use egui::Pos2;
use serde_json::{Value, json};
use solidcraft_engine::geom::Vec3Geom;

use crate::viewport::Proj;
use crate::{SolveApp, tr, ui_kit};

/// The longest a frame's time counts for: a slow frame slows play rather than taking long steps.
const LONGEST_FRAME: f64 = 1.0 / 20.0;
/// The most a frame's step should take, seconds: past it play slows down, down to `SLOWEST` of
/// real time.
const STEP_TIME: f64 = 0.03;
const SLOWEST: f64 = 0.02;
/// How often the panel reads the joints' values again, seconds.
const READ_EVERY: f64 = 0.1;
/// How fast a held panel button turns an angle, degrees per second.
const TURN: f64 = 30.0;
/// How fast a held panel button moves a distance with no limits to judge by, mm per second.
const SLIDE: f64 = 50.0;

/// A part held by the pointer.
struct Held {
    occurrence: u64,
    /// How far along the pointer's ray the held point stays.
    depth: f64,
    /// Its powered joints reach for the pointer (Shift), in place of a spring pulling it.
    reach: bool,
    last_target: cad_values::Vec3,
    last_reach: f64,
}

/// A joint value as the panel lists it.
struct Row {
    joint: u64,
    index: usize,
    name: String,
    value: f64,
    unit: String,
    motor: String,
    span: Option<f64>,
}

/// Play mode's state in the window.
#[derive(Default)]
pub(crate) struct State {
    paused: bool,
    joint_list: bool,
    pub(crate) plain_shading: bool,
    keyboard: [i8; 6],
    held: Option<Held>,
    rows: Vec<Row>,
    loads: Vec<(cad_values::Vec3, f64, String)>,
    read_at: f64,
    time: f64,
    /// The joint value a held panel button is driving.
    driving: Option<(u64, usize)>,
    /// What `play.start` was last run with from here, for Restart.
    params: Option<Value>,
    /// Where the panel was drawn, so a press on it pulls no part behind it.
    panel: Option<egui::Rect>,
    /// Play being prepared a little a frame (`play.prepare`): how far it is, and how much one
    /// frame does.
    preparing: Option<Preparing>,
    /// The share of real time played while stepping is slower than the frames (`None`: all).
    pace: Option<f64>,
    /// The step of the world played (seconds), and how long one takes here (seconds).
    step: Option<f64>,
    step_time: Option<f64>,
    /// Whether the last start took what was prepared (tests).
    prepared: bool,
}

struct Preparing {
    shown: bool,
    phase: String,
    completed: u64,
    count: u64,
    done: usize,
    total: usize,
    work: usize,
}

/// The least and the most one frame prepares, in `play.prepare`'s units.
const WORK: std::ops::RangeInclusive<usize> = 4_000..=4_000_000;
/// Preparing that takes longer than this in a frame does half as much next time, seconds; under
/// half of it, twice as much.
const SLOW_FRAME: f64 = 0.05;

/// Start play from the window: prepared a little a frame, so the window keeps drawing while a
/// large design's shapes are made, then started.
pub(crate) fn begin(app: &mut SolveApp) {
    if let Some(spec) = solidcraft_engine::find_command("play.start")
        && let Err(why) = (spec.enabled)(&app.session)
    {
        app.set_status(why, true);
        return;
    }
    let view = app.session.play_view();
    if !playing(app) {
        app.viewport.play.params = Some(json!({}));
    }
    if let Some(params) = app.viewport.play.params.as_mut() {
        params["game"] = json!(view.game);
    }
    app.viewport.play.preparing = Some(Preparing { shown: false, phase: String::new(), completed: 0, count: 0, done: 0, total: 0, work: 60_000 });
}

/// One frame of preparing; starts play once everything is ready.
fn prepare(app: &mut SolveApp, ctx: &egui::Context, fresh_input: bool) {
    ctx.request_repaint();
    if !fresh_input {
        return;
    }
    let Some(preparing) = app.viewport.play.preparing.as_mut() else { return };
    if !preparing.shown || ctx.input(|i| i.pointer.any_pressed() || i.pointer.any_released() || i.key_pressed(egui::Key::Escape)) {
        return;
    }
    let mut params = app.viewport.play.params.clone().unwrap_or_else(|| json!({}));
    if let Some(map) = params.as_object_mut() {
        map.insert("work".into(), json!(preparing.work));
    }
    // Paced by how long preparing takes, not the whole frame: a large design draws slowly
    // whatever is prepared beside it.
    let began = web_time::Instant::now();
    let answer = app.session.execute("play.prepare", &params);
    let took = began.elapsed().as_secs_f64();
    if let Some(preparing) = app.viewport.play.preparing.as_mut() {
        if took > SLOW_FRAME {
            preparing.work = (preparing.work / 2).max(*WORK.start());
        } else if took < SLOW_FRAME / 2.0 {
            preparing.work = (preparing.work * 2).min(*WORK.end());
        }
    }
    let Some(preparing) = app.viewport.play.preparing.as_mut() else { return };
    match answer {
        Ok(v) => {
            let count = |key: &str| v.get(key).and_then(Value::as_u64).and_then(|n| usize::try_from(n).ok()).unwrap_or(0);
            preparing.phase = v["phase"].as_str().unwrap_or_default().to_owned();
            preparing.completed = v["completed"].as_u64().unwrap_or_default();
            preparing.count = v["count"].as_u64().unwrap_or_default();
            (preparing.done, preparing.total) = (count("done"), count("total"));
            if v.get("ready").and_then(Value::as_bool) == Some(true) {
                app.viewport.play.preparing = None;
                restart(app);
            }
        }
        Err(e) => {
            app.viewport.play.preparing = None;
            app.set_status(e.to_string(), true);
        }
    }
}

pub(crate) fn is_preparing(app: &SolveApp) -> bool {
    app.viewport.play.preparing.is_some()
}

pub(crate) fn preparation_status(app: &SolveApp) -> Option<Value> {
    app.viewport.play.preparing.as_ref().map(|p| {
        json!({
            "phase": if p.phase.is_empty() { "layout" } else { &p.phase },
            "completed": p.completed, "count": p.count, "done": p.done, "total": p.total
        })
    })
}

pub(crate) fn paused(app: &SolveApp) -> bool {
    app.viewport.play.paused
}

/// Whether the design is being played.
pub(crate) fn playing(app: &SolveApp) -> bool {
    app.session.playing()
}

/// Esc while play is being prepared: it is not started. True when there was one to stop.
pub(crate) fn stop_preparing(app: &mut SolveApp) -> bool {
    if app.viewport.play.preparing.take().is_none() {
        return false;
    }
    let _ = app.session.execute("play.stop", &json!({}));
    true
}

fn note(app: &mut SolveApp, result: Result<Value, solidcraft_engine::EngineError>) -> Option<Value> {
    match result {
        Ok(v) => Some(v),
        Err(e) => {
            app.set_status(e.to_string(), true);
            None
        }
    }
}

// The loader's travel slide constrains it to its authored rail. Its other controls
// drive the powered heads of the saved motion links, including the paired cylinders.
const LOADER_AXES: [(&str, egui::Key, egui::Key, f64); 6] = [
    ("J_Travel", egui::Key::W, egui::Key::S, 600.0),
    ("J_Slew", egui::Key::A, egui::Key::D, 25.0),
    ("J_BoomCylL", egui::Key::I, egui::Key::K, 100.0),
    ("J_StickCyl", egui::Key::J, egui::Key::L, 100.0),
    ("J_TiltCyl", egui::Key::U, egui::Key::O, 75.0),
    ("J_JawCylA", egui::Key::R, egui::Key::F, 60.0),
];

fn loader_controls(app: &SolveApp) -> bool {
    LOADER_AXES.iter().all(|(name, ..)| app.session.doc.assembly.joints.iter().any(|j| j.name == *name))
}

/// Claim loader key presses, repeats and their text events before editor shortcuts
/// or plugins can treat them as CAD commands. egui has already updated key_down.
pub(crate) fn reserve_loader_keys(app: &SolveApp, ctx: &egui::Context) {
    let game =
        app.session.play_view().game || (is_preparing(app) && app.viewport.play.params.as_ref().and_then(|p| p["game"].as_bool()) == Some(true));
    if !game || app.dialog.is_some() || ctx.egui_wants_keyboard_input() || !loader_controls(app) {
        return;
    }
    ctx.input_mut(|input| {
        let keep = |event: &egui::Event| match event {
            egui::Event::Key { key, modifiers, .. } if modifiers.is_none() => !LOADER_AXES.iter().any(|(_, a, b, _)| key == a || key == b),
            egui::Event::Text(text) if input.modifiers.is_none() => {
                !LOADER_AXES.iter().any(|(_, a, b, _)| text.eq_ignore_ascii_case(a.name()) || text.eq_ignore_ascii_case(b.name()))
            }
            _ => true,
        };
        input.events.retain(keep);
        input.raw.events.retain(keep);
    });
}

fn drive_keyboard(app: &mut SolveApp, ctx: &egui::Context) {
    let enabled = app.session.play_view().game
        && !app.viewport.play.paused
        && app.dialog.is_none()
        && !ctx.egui_wants_keyboard_input()
        && ctx.input(|i| i.focused && i.modifiers.is_none())
        && loader_controls(app);
    for ((joint, positive, negative, rate), held) in LOADER_AXES.into_iter().zip(&mut app.viewport.play.keyboard) {
        let direction = if enabled { ctx.input(|i| i8::from(i.key_down(positive)) - i8::from(i.key_down(negative))) } else { 0 };
        if *held != direction {
            let params =
                if direction == 0 { json!({"joint":joint, "hold":true}) } else { json!({"joint":joint, "rate":rate * f64::from(direction)}) };
            if let Err(e) = app.session.execute("play.drive", &params) {
                log::warn!("Play keyboard drive failed: {e}");
            }
            *held = direction;
        }
    }
}

/// Use the loader's saved Travel study as the tread phase curve. Its two sprockets
/// repeat one pitch at a time while the travel slider continues along the rail.
fn travel_tracks(app: &mut SolveApp) {
    let doc = &app.session.doc;
    let Some(study) = doc.assembly.studies.iter().find(|s| s.name == "Travel") else { return };
    let key = |name: &str| {
        let joint = doc.assembly.joints.iter().find(|j| j.name == name)?;
        study.keys.iter().find(|k| k.joint == joint.id && k.index == 0)
    };
    let Some(rail) = key("J_Travel") else { return };
    let Some((a, b)) = rail.points.first().zip(rail.points.last()) else { return };
    if (b.1 - a.1).abs() < f64::EPSILON {
        return;
    }
    let Some(travel) = app.session.play_joint_coordinate(rail.joint) else { return };
    let phase = a.0 + ((travel - a.1) / (b.1 - a.1)).rem_euclid(1.0) * (b.0 - a.0);
    let targets = ["J_Sprocket_L", "J_Sprocket_R"].map(|name| key(name).and_then(|k| Some((k.joint, k.value_at(phase)?.to_degrees()))));
    for (joint, value) in targets.into_iter().flatten() {
        let _ = app.session.execute("play.drive", &json!({"joint":joint,"value":value}));
    }
}

/// Each frame: move play on by the frame's time.
pub(crate) fn tick(app: &mut SolveApp, ctx: &egui::Context, fresh_input: bool) {
    if app.viewport.play.preparing.is_some() {
        prepare(app, ctx, fresh_input);
        return;
    }
    if !playing(app) {
        if app.viewport.play.panel.is_some() || app.viewport.play.held.is_some() {
            app.viewport.play = State { params: app.viewport.play.params.take(), ..State::default() };
        }
        return;
    }
    ctx.request_repaint();
    if fresh_input {
        drive_keyboard(app, ctx);
        if app.viewport.play.keyboard[0] != 0 {
            travel_tracks(app);
        }
    }
    if !fresh_input || app.viewport.play.paused {
        return;
    }
    let seconds = ctx.input(|i| f64::from(i.stable_dt));
    let seconds = if seconds.is_finite() { seconds.clamp(0.0, LONGEST_FRAME) } else { 0.0 };
    // A design too large to step in real time plays slower, so the window keeps drawing: a
    // frame plays no more steps than fit in `STEP_TIME`, by how long the last ones took, and
    // the first frame one step.
    let step = app.viewport.play.step.unwrap_or(1.0 / 120.0);
    let fit = app.viewport.play.step_time.map_or(1.0, |each| (STEP_TIME / each).floor().max(1.0));
    let played = seconds.min(fit * step).max(seconds * SLOWEST);
    app.viewport.play.pace = Some(played / seconds.max(f64::EPSILON)).filter(|pace| *pace < 0.95);
    let began = web_time::Instant::now();
    let answer = app.session.execute("play.step", &json!({"seconds": played}));
    let took = began.elapsed().as_secs_f64();
    if let Some(steps) = answer.as_ref().ok().and_then(|v| v.get("steps")).and_then(Value::as_u64).filter(|n| *n > 0) {
        let each = took / steps as f64;
        // Smoothed, so that one slow frame does not halve the next one's play.
        app.viewport.play.step_time = Some(app.viewport.play.step_time.map_or(each, |before| 0.7 * before + 0.3 * each));
    }
    match answer {
        Ok(v) => app.viewport.play.time = v.get("time").and_then(Value::as_f64).unwrap_or(0.0),
        Err(e) => app.set_status(e.to_string(), true),
    }
}

fn read_rows(app: &mut SolveApp) {
    let contacts = app.session.play_view().contact_map;
    let Ok(state) = app.session.execute("play.state", &json!({"compact":true,"contacts":contacts})) else { return };
    app.viewport.play.loads = state["contacts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|load| {
            let [x, y, z]: [f64; 3] = serde_json::from_value(load["world_mm"].clone()).ok()?;
            let peak = load["peak_mpa"].as_f64()?;
            let [lx, ly, lz]: [f64; 3] = serde_json::from_value(load["local_mm"].clone()).ok()?;
            let label = format!(
                "{} #{}   ({lx:.1}, {ly:.1}, {lz:.1}) mm   {:.2} N   {peak:.3} MPa   {:.3} s",
                load["body"].as_str()?,
                load["occurrence"].as_u64()?,
                load["peak_n"].as_f64()?,
                load["peak_time"].as_f64()?
            );
            Some((cad_values::Vec3::new(x, y, z), peak, label))
        })
        .collect();
    let mut rows = Vec::new();
    for joint in state.get("joints").and_then(Value::as_array).into_iter().flatten() {
        let Some(id) = joint.get("joint").and_then(Value::as_u64) else { continue };
        let name = joint.get("name").and_then(Value::as_str).unwrap_or_default();
        let values = joint.get("values").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
        for (index, value) in values.iter().enumerate() {
            let text = |key: &str| joint.get(key).and_then(|v| v.get(index)).and_then(Value::as_str).unwrap_or_default().to_owned();
            let motor = text("motors");
            if motor == "link" {
                continue;
            }
            let limits = joint.get("limits").and_then(|l| l.get(index)).and_then(Value::as_array);
            let span = limits.and_then(|l| Some(l.get(1)?.as_f64()? - l.first()?.as_f64()?));
            let name = if values.len() > 1 { format!("{name} {}", index + 1) } else { name.to_owned() };
            rows.push(Row { joint: id, index, name, value: value.as_f64().unwrap_or(0.0), unit: text("units"), motor, span });
        }
    }
    // The joints with a motor first: the ones a design means to be driven.
    rows.sort_by_key(|r| r.motor == "free");
    app.viewport.play.rows = rows;
    app.viewport.play.read_at = app.now;
}

/// Start play again from the design, as it was started.
fn restart(app: &mut SolveApp) {
    let mut view = app.session.play_view();
    let params = app.viewport.play.params.clone().unwrap_or_else(|| json!({}));
    if let Some(game) = params.get("game").and_then(Value::as_bool) {
        view.game = game;
    }
    match app.run("play.start", params) {
        Ok(started) => {
            let _ = app.session.execute("play.view", &json!({"game":view.game,"lod_px":view.lod_px,"contact_map":view.contact_map}));
            app.viewport.play.step = started.get("step_s").and_then(Value::as_f64).filter(|h| *h > 0.0);
            app.viewport.play.prepared = started.get("prepared").and_then(Value::as_bool).unwrap_or(false);
        }
        Err(why) => app.set_status(why, true),
    }
    // How long a step takes is found again: the first frame plays one.
    app.viewport.play.step_time = None;
    app.viewport.play.paused = false;
    app.viewport.play.read_at = 0.0;
}

/// The panel over the view while the design is played.
pub(crate) fn show(app: &mut SolveApp, ui: &mut egui::Ui, free: egui::Rect) {
    if let Some(preparing) = &app.viewport.play.preparing {
        let percent = preparing.done.saturating_mul(100).checked_div(preparing.total).unwrap_or(0);
        let (label, cancel) = (tr!(app, "ui.play.preparing", percent = &percent.to_string()).to_string(), tr!(app, "ui.play.cancel"));
        let t = solidcraft_theme::Tokens::get();
        let top = crate::shell::panel_bounds(app, free)
            .top()
            .max(app.shell.ribbon_overlay.map_or(free.top(), |ribbon| ribbon.bottom().clamp(free.top(), free.bottom())));
        let container = ui_kit::Container::new(ui.ctx(), ui_kit::Surface::ViewportStatus);
        let game_label = tr!(app, "ui.play.game");
        let mut game = app.viewport.play.params.as_ref().and_then(|p| p.get("game")).and_then(Value::as_bool).unwrap_or(false);
        let phase = match preparing.phase.as_str() {
            "restore" => tr!(app, "ui.play.restore_world"),
            "mass" => tr!(app, "ui.play.mass"),
            "joints" => tr!(app, "ui.play.joints"),
            "mesh" => tr!(app, "ui.play.mesh"),
            "colliders" => tr!(app, "ui.play.colliders"),
            "install" => tr!(app, "ui.play.install"),
            "contacts" => tr!(app, "ui.play.check_contacts"),
            _ => tr!(app, "ui.play.layout"),
        };
        let detail = if preparing.count > 1 { format!("{phase}   {} / {}", preparing.completed, preparing.count) } else { phase.to_string() };
        let mut stop = false;
        let result = container
            .area(egui::Id::unique("sc_play_preparing"))
            .order(egui::Order::Middle)
            .movable(false)
            .pivot(egui::Align2::CENTER_TOP)
            .fixed_pos(egui::pos2(free.center().x, top + t.space_12))
            .show(ui.ctx(), |ui| {
                let frame = container.frame(ui.ctx(), t.overlay, crate::frame::Side::Right).inner_margin(t.space_8);
                container.show_frame(ui, frame, free, |ui| {
                    ui.set_width((free.width() - 2.0 * t.space_12).clamp(t.control_height, t.control_height * 15.0));
                    ui_kit::text(ui, &detail, ui_kit::Text::Inline);
                    let response = ui_kit::progress_action(ui, "play_preparing", &label, "", percent as f32 / 100.0, cancel);
                    crate::scenario::publish_target("play_cancel", response.rect);
                    stop = response.clicked();
                    ui_kit::checkbox(ui, game_label, &mut game);
                });
            });
        crate::scenario::publish_target("play_mode", result.response.rect);
        if let Some(params) = app.viewport.play.params.as_mut() {
            params["game"] = json!(game);
        }
        if let Some(preparing) = app.viewport.play.preparing.as_mut() {
            preparing.shown = true;
        }
        if stop {
            stop_preparing(app);
        }
        return;
    }
    if !playing(app) {
        return;
    }
    let view = app.session.play_view();
    if (!view.game || app.viewport.play.joint_list || view.contact_map)
        && (app.now - app.viewport.play.read_at >= READ_EVERY || app.viewport.play.read_at == 0.0)
    {
        read_rows(app);
    }
    let t = solidcraft_theme::Tokens::get();
    let (pause, resume, restart_label, stop) =
        (tr!(app, "ui.play.pause"), tr!(app, "ui.play.resume"), tr!(app, "ui.play.restart"), tr!(app, "ui.play.stop"));
    let (hold, release, hint) = (tr!(app, "ui.play.hold"), tr!(app, "ui.play.free"), tr!(app, "ui.play.hint"));
    let mut clock = tr!(app, "ui.play.time", seconds = &format!("{:.1}", app.viewport.play.time)).to_string();
    if let Some(pace) = app.viewport.play.pace.filter(|pace| *pace < 0.95) {
        clock.push_str(&format!(" \u{d7}{pace:.2}"));
    }
    let view = app.session.play_view();
    let game_label = if view.game { tr!(app, "ui.play.editor") } else { tr!(app, "ui.play.game") };
    let map_label = tr!(app, "ui.play.map");
    let paused = app.viewport.play.paused;
    let mut asked: Vec<(&str, Value)> = Vec::new();
    let mut pressed: Option<(u64, usize, f64)> = None;
    let (mut toggle_pause, mut again) = (false, false);
    // In the editor, leave room for the Browser. In Game View, leave the part under the center accessible.
    let top = crate::shell::panel_bounds(app, free)
        .top()
        .max(app.shell.ribbon_overlay.map_or(free.top(), |ribbon| ribbon.bottom().clamp(free.top(), free.bottom())));
    let container = ui_kit::Container::new(ui.ctx(), ui_kit::Surface::ViewportStatus);
    let (pivot, x) = if view.game { (egui::Align2::LEFT_TOP, free.left() + t.space_12) } else { (egui::Align2::CENTER_TOP, free.center().x) };
    let result = container
        .area(egui::Id::unique("sc_play_mode"))
        .order(egui::Order::Middle)
        .movable(false)
        .pivot(pivot)
        .fixed_pos(egui::pos2(x, top + t.space_12))
        .show(ui.ctx(), |ui| {
            let frame = container.frame(ui.ctx(), t.overlay, crate::frame::Side::Right).inner_margin(t.space_8);
            container.show_frame(ui, frame, free, |ui| {
                ui.set_max_width(t.control_height * 11.0);
                ui.horizontal(|ui| {
                    toggle_pause = ui_kit::text_button(ui, if paused { resume } else { pause }, true).clicked();
                    again = ui_kit::text_button(ui, restart_label, true).clicked();
                    if ui_kit::text_button(ui, stop, true).clicked() {
                        asked.push(("play.stop", json!({})));
                    }
                    ui_kit::text(ui, &clock, ui_kit::Text::Note("play_time"));
                });
                ui.horizontal(|ui| {
                    if ui_kit::text_button(ui, game_label, true).clicked() {
                        asked.push(("play.view", json!({"game":!view.game})));
                    }
                    if ui_kit::text_button(ui, map_label, true).clicked() {
                        asked.push(("play.view", json!({"contact_map":!view.contact_map})));
                    }
                    if view.game && ui_kit::text_button(ui, &format!("LOD {:.2} px", view.lod_px), true).clicked() {
                        let next = if view.lod_px < 2.0 {
                            2.0
                        } else if view.lod_px < 4.0 {
                            4.0
                        } else {
                            0.75
                        };
                        asked.push(("play.view", json!({"lod_px":next})));
                    }
                });
                if view.contact_map {
                    let max = app.viewport.play.loads.iter().map(|(_, p, _)| *p).fold(0.0, f64::max);
                    ui_kit::text(ui, &format!("0 – {max:.3} MPa"), ui_kit::Text::Note("play_pressure"));
                }
                ui_kit::text(ui, hint, ui_kit::Text::Note("play_hint"));
                if view.game {
                    ui_kit::text(ui, tr!(app, "ui.play.camera_mouse"), ui_kit::Text::Note("play_camera"));
                    if loader_controls(app) {
                        ui_kit::text(ui, tr!(app, "ui.play.loader_keys"), ui_kit::Text::Note("play_keys"));
                    }
                    ui.horizontal(|ui| {
                        if ui_kit::text_button(ui, tr!(app, "ui.play.toggle_joints"), true).clicked() {
                            app.viewport.play.joint_list = !app.viewport.play.joint_list;
                        }
                        let mode =
                            if app.viewport.play.plain_shading { tr!(app, "ui.play.material_shading") } else { tr!(app, "ui.play.plain_shading") };
                        if ui_kit::text_button(ui, mode, true).clicked() {
                            app.viewport.play.plain_shading = !app.viewport.play.plain_shading;
                        }
                    });
                    if !app.viewport.play.joint_list {
                        return;
                    }
                }
                let rows = &app.viewport.play.rows;
                if rows.is_empty() {
                    return;
                }
                let list_height = if view.game {
                    (free.center().y - ui.cursor().top() - t.space_12).clamp(ui_kit::row_height(), free.height().max(ui_kit::row_height()))
                } else {
                    free.height() * 0.5
                };
                egui::ScrollArea::vertical().id_salt("sc_play_joints").max_height(list_height).show_rows(
                    ui,
                    ui_kit::row_height(),
                    rows.len(),
                    |ui, visible| {
                        for row in rows.get(visible).unwrap_or_default() {
                            ui.horizontal(|ui| {
                                let value = format!("{} {:.1} {}", row.name, row.value, row.unit);
                                ui_kit::text(ui, &value, ui_kit::Text::Note("play_joint"));
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    let powered = row.motor != "free";
                                    if ui_kit::text_button(ui, if powered { release } else { hold }, true).clicked() {
                                        let how = if powered { "free" } else { "hold" };
                                        asked.push(("play.drive", json!({"joint": row.joint, "index": row.index, how: true})));
                                    }
                                    let rate = if row.unit == "deg" { TURN } else { row.span.map_or(SLIDE, |span| span.abs() / 4.0) };
                                    for (label, sign) in [("+", 1.0), ("\u{2212}", -1.0)] {
                                        if ui_kit::text_button(ui, label, true).is_pointer_button_down_on() {
                                            pressed = Some((row.joint, row.index, sign * rate));
                                        }
                                    }
                                });
                            });
                        }
                    },
                );
            });
        });
    let rect = result.response.rect;
    crate::scenario::publish_target("play_mode", rect);
    app.viewport.play.panel = Some(rect);
    if toggle_pause {
        app.viewport.play.paused = !paused;
    }
    // A held + or − moves the value while it is down; let go, the value is held where it got to.
    let driving = app.viewport.play.driving;
    match (pressed, driving) {
        (Some((joint, index, rate)), was) if was != Some((joint, index)) => {
            if let Some((joint, index)) = was {
                asked.push(("play.drive", json!({"joint": joint, "index": index, "hold": true})));
            }
            asked.push(("play.drive", json!({"joint": joint, "index": index, "rate": rate})));
            app.viewport.play.driving = Some((joint, index));
        }
        (None, Some((joint, index))) => {
            asked.push(("play.drive", json!({"joint": joint, "index": index, "hold": true})));
            app.viewport.play.driving = None;
        }
        _ => {}
    }
    for (id, params) in asked {
        let done = if id == "play.stop" {
            app.run(id, params).map_err(|e| e.clone()).map(|_| ())
        } else {
            app.session.execute(id, &params).map(|_| ()).map_err(|e| e.to_string())
        };
        if let Err(why) = done {
            app.set_status(why, true);
        }
        app.viewport.play.read_at = 0.0;
    }
    if again {
        begin(app);
    }
}

/// Peak nominal contact pressure, with each recorded point carried by its collider.
pub(crate) fn paint_loads(app: &SolveApp, ui: &egui::Ui, proj: &Proj, rect: egui::Rect) {
    if !app.session.play_view().contact_map {
        return;
    }
    let loads = &app.viewport.play.loads;
    let max = loads.iter().map(|(_, p, _)| *p).fold(0.0, f64::max);
    if max <= 0.0 {
        return;
    }
    let t = solidcraft_theme::Tokens::get();
    let painter = ui.painter_at(rect);
    let pointer = ui.input(|i| i.pointer.hover_pos());
    let mut nearest = None;
    let mut nearest_px_sq = 9.0 * 9.0;
    for (point, pressure, label) in loads {
        let Some(at) = proj.to_screen(*point).filter(|p| rect.contains(*p)) else { continue };
        let strength = (pressure / max).sqrt() as f32;
        painter.circle_filled(at, 3.0 + 5.0 * strength, t.accent.lerp_to_gamma(t.error, strength));
        if let Some(d) = pointer.map(|p| p.distance_sq(at)).filter(|d| *d < nearest_px_sq) {
            nearest = Some((at, label));
            nearest_px_sq = d;
        }
    }
    if let Some((at, label)) = nearest {
        painter.text(at, egui::Align2::LEFT_BOTTOM, label, egui::TextStyle::Body.resolve(ui.style()), t.text);
    }
}

/// The pointer on the view while the design is played: a press on a part that moves takes hold of
/// it, the drag pulls it (or, with Shift, its powered joints reach), the release lets go.
pub(crate) fn pointer(app: &mut SolveApp, ui: &egui::Ui, resp: &egui::Response, proj: &Proj, rect: egui::Rect) {
    let (down, shift, at, origin) = ui.input(|i| (i.pointer.primary_down(), i.modifiers.shift, i.pointer.interact_pos(), i.pointer.press_origin()));
    if app.viewport.play.held.is_none() {
        let start = if app.session.play_view().game {
            resp.contains_pointer() && down && ui.input(|i| i.pointer.primary_pressed())
        } else {
            resp.drag_started_by(egui::PointerButton::Primary)
        };
        if start
            && let Some(a) = origin
            && rect.contains(a)
            && !crate::shell::covered(app, a)
            && app.viewport.play.panel.is_none_or(|panel| !panel.contains(a))
        {
            take(app, proj, a, shift);
        }
        return;
    }
    if !down || resp.drag_stopped() {
        let _ = app.session.execute("play.release", &json!({}));
        app.viewport.play.held = None;
        return;
    }
    ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    let (Some(p), Some(held)) = (at.filter(|p| p.is_finite()), app.viewport.play.held.as_ref()) else { return };
    let (eye, along) = proj.ray(p);
    let to = eye + along * held.depth;
    if !to.is_finite() || (to - held.last_target).len() < 1e-6 || held.reach && app.now - held.last_reach < 1.0 / 20.0 {
        return;
    }
    let target = to;
    let to = json!([to.x, to.y, to.z]);
    let result = if held.reach {
        app.session.execute("play.reach", &json!({"occurrence": held.occurrence, "to": to}))
    } else {
        app.session.execute("play.drag", &json!({"to": to}))
    };
    // A point out of the joints' reach is an everyday answer while dragging, not an error to show.
    if let Some(held) = app.viewport.play.held.as_mut() {
        held.last_target = target;
        held.last_reach = app.now;
    }
    let _ = result;
}

/// Take hold of the part under `a`, if one that moves is there.
fn take(app: &mut SolveApp, proj: &Proj, a: Pos2, reach: bool) {
    let (eye, along) = proj.ray(a);
    let Some((occurrence, at)) = app.session.play_hit(eye, along) else { return };
    let depth = (at - eye).len();
    let point = json!([at.x, at.y, at.z]);
    let taken = if reach {
        app.session.execute("play.reach", &json!({"occurrence": occurrence, "point": point, "to": point}))
    } else {
        app.session.execute("play.grab", &json!({"occurrence": occurrence, "point": point}))
    };
    // A part that does not move, or a reach with no powered joint, says why in the status line.
    if note(app, taken).is_some() {
        app.viewport.hover = None;
        app.viewport.play.held = Some(Held { occurrence, depth, reach, last_target: at, last_reach: app.now });
    }
}

#[cfg(test)]
#[path = "play_mode_tests.rs"]
mod tests;
