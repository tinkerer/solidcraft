//! The Scene Editor's camera, the way game-engine scene views move (original implementation):
//!
//! - **Orbit, pan and dolly** about a pivot go through the app's one camera path
//!   ([`crate::navigation::handle`]), with the user's navigation preset, wheel and trackpad
//!   settings: the scene camera is lent to it as a design camera for the frame and read back.
//! - **Fly**: hold the secondary button over the view and look around by dragging; W A S D move,
//!   Q E go down and up, Shift is faster, and the wheel (read through the same camera path)
//!   changes the fly speed. With the Fly navigation setting, W A S D Q E move without the button.
//! - **F** frames the selection; **1–9** go to a camera bookmark, **Ctrl+1–9** keep the view in
//!   one.
//! - The **axis gizmo** in the top-right corner: a click on an axis looks along it (top, front,
//!   side and their opposites); a click on its centre or on the label under it switches between
//!   perspective and orthographic.
//! - The **grid** on the ground (Z = 0), its spacing stepping by tens with the distance.
//! - The game's cameras show their frustums; the selected camera (else the one of highest
//!   priority) is previewed in a corner, and **Pilot** puts the scene view in that camera: moving
//!   the view moves the camera object, one undo step per gesture.
use egui::{Color32, Pos2, Rect, Sense, Stroke, Ui, Vec2};
use solidcraft_game_core::camera_rig::{camera_forward, look_rotation, relative_to};
use solidcraft_game_core::{Camera, Component, ObjectId, Projection, Scene, Transform, Vec3};
use solidcraft_game_editor::{CameraProjection, EditorIntent, NavigationMode, SceneCameraSettings};
use solidcraft_game_session::{Navigation, SceneCamera};

use crate::SolveApp;

/// Camera bookmarks a window keeps (keys 1–9).
pub const BOOKMARKS: usize = 9;
/// The axis gizmo's radius, points.
const AXIS_RADIUS: f32 = 34.0;
/// An axis end's click radius, points.
const AXIS_KNOB: f32 = 8.0;
/// Fly speed limits, metres per second.
const MIN_FLY: f64 = 0.05;
const MAX_FLY: f64 = 5000.0;
/// How many grid lines each side of the pivot.
const GRID_LINES: i32 = 40;

/// The piloted camera: the scene view is its eye, and moving the view moves it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pilot {
    pub id: ObjectId,
    /// The object's transform the view last gave it, not yet sent (one undo step per gesture).
    pub pending: Option<Transform>,
}

/// What the Scene Editor's camera keeps between frames, besides the camera itself.
#[derive(Default)]
pub struct SceneNav {
    /// The navigation state the shared camera path keeps (drags under way, the orbit pivot),
    /// this view's own, swapped in around its navigation.
    viewport: crate::viewport::ViewportState,
    /// The secondary button is held: looking and flying.
    pub flying: bool,
    pub bookmarks: [Option<SceneCamera>; BOOKMARKS],
    pub pilot: Option<Pilot>,
}

/// The scene camera as a design camera (orthographic, Z up), for the shared camera path.
pub(crate) fn to_view(cam: &SceneCamera) -> solidcraft_viewport::Camera {
    solidcraft_viewport::Camera {
        target: cad_values::Vec3::new(cam.pivot[0], cam.pivot[1], cam.pivot[2]),
        yaw: cam.yaw,
        pitch: cam.pitch,
        roll: 0.0,
        distance: cam.distance,
        fov: 0.0,
        up: solidcraft_viewport::UpAxis::Z,
        frame: None,
    }
}

/// Takes back what the shared camera path did to the design camera.
pub(crate) fn from_view(cam: &mut SceneCamera, v: &solidcraft_viewport::Camera) {
    let target = [v.target.x, v.target.y, v.target.z];
    if !(target.iter().all(|x| x.is_finite()) && v.yaw.is_finite() && v.pitch.is_finite() && v.distance.is_finite() && v.distance > 0.0) {
        return;
    }
    let factor = v.distance / cam.distance.max(solidcraft_game_session::MIN_DISTANCE);
    cam.pivot = target;
    cam.yaw = v.yaw.rem_euclid(std::f64::consts::TAU);
    cam.pitch = v.pitch.clamp(-solidcraft_game_session::MAX_PITCH, solidcraft_game_session::MAX_PITCH);
    if (factor - 1.0).abs() > 1e-12 {
        cam.zoom(factor);
    }
}

/// One frame of the Scene Editor's camera input over `rect`. Returns whether the camera moved.
pub(crate) fn navigate(app: &mut SolveApp, ui: &mut Ui, rect: Rect, response: &egui::Response) -> bool {
    let before = app.game_ws.camera.clone();
    let settings = app.game_ws.camera_settings;
    let (secondary_down, pressed_here) = ui.input(|i| {
        let down = i.pointer.secondary_down();
        let pressed = i.pointer.button_pressed(egui::PointerButton::Secondary) && i.pointer.interact_pos().is_some_and(|p| rect.contains(p));
        (down, pressed)
    });
    if pressed_here && response.hovered() {
        app.game_ws.nav.flying = true;
    }
    if !secondary_down {
        app.game_ws.nav.flying = false;
    }
    let keys_fly = app.game_ws.nav.flying || (settings.navigation == NavigationMode::Fly && response.hovered());
    if app.game_ws.nav.flying {
        // Look: turn where the eye stands.
        let d = ui.input(|i| i.pointer.delta());
        let turn = (settings.orbit_speed.max(1.0) / 100.0).to_radians();
        let cam = &mut app.game_ws.camera;
        let nav = cam.navigation;
        cam.navigation = Navigation::Fly;
        cam.turn(f64::from(d.x) * turn, f64::from(d.y) * turn);
        cam.navigation = nav;
        // The wheel sets the speed: whatever zoom the camera path would make, inverted.
        let scratch = SceneCamera { projection: Projection::Perspective { fov_y: 1.0 }, ..app.game_ws.camera.clone() };
        let mut probe = to_view(&scratch);
        lend(app, ui, rect, response, &mut probe);
        let ratio = probe.distance / scratch.distance.max(1e-9);
        if ratio.is_finite() && ratio > 0.0 && (ratio - 1.0).abs() > 1e-9 {
            let speed = &mut app.game_ws.camera_settings.fly_speed;
            *speed = (*speed / ratio).clamp(MIN_FLY, MAX_FLY);
            app.game_ws.camera.fly_speed = *speed;
        }
    } else {
        let mut view = to_view(&app.game_ws.camera);
        lend(app, ui, rect, response, &mut view);
        from_view(&mut app.game_ws.camera, &view);
    }
    if keys_fly && !ui.ctx().egui_wants_keyboard_input() {
        let dt = f64::from(ui.input(|i| i.stable_dt)).min(0.1);
        let key = |k: egui::Key| if ui.input(|i| i.key_down(k)) { 1.0 } else { 0.0 };
        let forward = key(egui::Key::W) - key(egui::Key::S);
        let right = key(egui::Key::D) - key(egui::Key::A);
        let up = key(egui::Key::E) - key(egui::Key::Q);
        if forward != 0.0 || right != 0.0 || up != 0.0 {
            let boost = if ui.input(|i| i.modifiers.shift) { 3.0 } else { 1.0 };
            let cam = &mut app.game_ws.camera;
            cam.fly_speed = app.game_ws.camera_settings.fly_speed * boost;
            cam.fly(forward, right, up, dt);
            cam.fly_speed = app.game_ws.camera_settings.fly_speed;
            ui.ctx().request_repaint();
        }
    }
    app.game_ws.camera != before
}

/// Runs the shared camera path on `cam` over `rect`, with this view's own navigation state.
fn lend(app: &mut SolveApp, ui: &mut Ui, rect: Rect, response: &egui::Response, cam: &mut solidcraft_viewport::Camera) {
    std::mem::swap(&mut app.game_ws.nav.viewport, &mut app.viewport);
    app.viewport.rect = Some(rect);
    crate::navigation::with_camera(app, cam, |app| {
        crate::navigation::handle(app, ui, rect, response, crate::navigation::NavCaps { orbit: true, pick: false });
    });
    std::mem::swap(&mut app.game_ws.nav.viewport, &mut app.viewport);
}

/// Keeps the panel's projection settings in step with the camera (the wheel zooms an
/// orthographic view's height; the gizmo switches projection).
pub(crate) fn sync_settings(app: &mut SolveApp) {
    let s = &mut app.game_ws.camera_settings;
    match app.game_ws.camera.projection {
        Projection::Perspective { fov_y } => {
            s.projection = CameraProjection::Perspective;
            s.fov_deg = fov_y.to_degrees();
        }
        Projection::Orthographic { half_height } => {
            s.projection = CameraProjection::Orthographic;
            s.ortho_half_height = half_height;
        }
    }
}

/// Applies settings from the panel to the camera: a new projection keeps what is in view about
/// the same size.
pub(crate) fn apply_settings(app: &mut SolveApp, settings: SceneCameraSettings) {
    let old = app.game_ws.camera_settings;
    let settings = settings.sanitized();
    app.game_ws.camera_settings = settings;
    let cam = &mut app.game_ws.camera;
    cam.fly_speed = settings.fly_speed;
    cam.navigation = match settings.navigation {
        NavigationMode::Orbit => Navigation::Orbit,
        NavigationMode::Fly => Navigation::Fly,
    };
    if settings.projection != old.projection {
        cam.toggle_projection();
    } else {
        cam.projection = match settings.projection {
            CameraProjection::Perspective => Projection::Perspective { fov_y: settings.fov_deg.to_radians() },
            CameraProjection::Orthographic => Projection::Orthographic { half_height: settings.ortho_half_height },
        };
    }
    sync_settings(app);
}

/// Switches the Scene Editor's view between perspective and orthographic.
pub(crate) fn toggle_projection(app: &mut SolveApp) {
    app.game_ws.camera.toggle_projection();
    sync_settings(app);
}

/// Keeps the view in bookmark `slot` (0-based).
pub(crate) fn keep_bookmark(app: &mut SolveApp, slot: usize) {
    if let Some(b) = app.game_ws.nav.bookmarks.get_mut(slot) {
        *b = Some(app.game_ws.camera.clone());
    }
}

/// Goes to bookmark `slot`; false when it is empty.
pub(crate) fn recall_bookmark(app: &mut SolveApp, slot: usize) -> bool {
    let Some(Some(b)) = app.game_ws.nav.bookmarks.get(slot).cloned() else { return false };
    app.game_ws.camera = b;
    sync_settings(app);
    true
}

const DIGITS: [egui::Key; BOOKMARKS] = [
    egui::Key::Num1,
    egui::Key::Num2,
    egui::Key::Num3,
    egui::Key::Num4,
    egui::Key::Num5,
    egui::Key::Num6,
    egui::Key::Num7,
    egui::Key::Num8,
    egui::Key::Num9,
];

/// The view's keys while the pointer is over it: F frames the selection, 1–9 and Ctrl+1–9 go to
/// and keep bookmarks.
pub(crate) fn keys(app: &mut SolveApp, ui: &Ui, hovered: bool, intents: &mut Vec<EditorIntent>) {
    if !hovered || ui.ctx().egui_wants_keyboard_input() {
        return;
    }
    let (frame, digits) = ui.input(|i| {
        let plain = !i.modifiers.command && !i.modifiers.alt && !i.modifiers.shift;
        let frame = plain && i.key_pressed(egui::Key::F);
        let digits: Vec<(usize, bool)> =
            DIGITS.iter().enumerate().filter(|(_, k)| i.key_pressed(**k) && !i.modifiers.alt).map(|(n, _)| (n, i.modifiers.command)).collect();
        (frame, digits)
    });
    if frame {
        intents.push(EditorIntent::FrameSelection);
    }
    for (slot, keep) in digits {
        if keep {
            keep_bookmark(app, slot);
        } else {
            recall_bookmark(app, slot);
        }
    }
}

/// The bookmarks row of the camera panel: a button per slot (kept ones go there; a secondary
/// click forgets one) and one to keep the view in the first free slot.
pub(crate) fn bookmarks_ui(app: &mut SolveApp, ui: &mut Ui) {
    let label = crate::tr!(app, "ui.game.bookmarks");
    ui.label(label);
    ui.horizontal_wrapped(|ui| {
        for slot in 0..BOOKMARKS {
            let kept = app.game_ws.nav.bookmarks.get(slot).is_some_and(Option::is_some);
            let r = ui.add_enabled(kept, egui::Button::new((slot + 1).to_string()).small());
            crate::scenario::publish_target(&format!("game.scene.bookmark.{}", slot + 1), r.rect);
            if r.clicked() {
                recall_bookmark(app, slot);
            }
            if r.secondary_clicked()
                && let Some(b) = app.game_ws.nav.bookmarks.get_mut(slot)
            {
                *b = None;
            }
        }
        let keep = crate::tr!(app, "ui.game.bookmark_keep");
        let r = ui.button(keep);
        crate::scenario::publish_target("game.scene.bookmark.keep", r.rect);
        if r.clicked() {
            let free = app.game_ws.nav.bookmarks.iter().position(Option::is_none).unwrap_or(BOOKMARKS - 1);
            keep_bookmark(app, free);
        }
    });
}

/// A view's projection of world points into `rect`.
pub(crate) struct ScreenMap {
    pub rect: Rect,
    pub view_proj: [f32; 16],
}

impl ScreenMap {
    pub fn to_screen(&self, p: Vec3) -> Option<Pos2> {
        let ndc = solidcraft_game_render::math::project(&self.view_proj, p.map(|v| v as f32))?;
        (ndc[2] >= 0.0 && ndc[2] <= 1.0 && ndc[0].is_finite() && ndc[1].is_finite()).then(|| {
            Pos2::new(self.rect.left() + (ndc[0] + 1.0) * 0.5 * self.rect.width(), self.rect.top() + (1.0 - ndc[1]) * 0.5 * self.rect.height())
        })
    }

    /// Draws the segment `a`–`b`, the parts of it in front of the camera.
    fn segment(&self, painter: &egui::Painter, a: Vec3, b: Vec3, stroke: Stroke) {
        const PIECES: usize = 16;
        let at = |u: f64| [a[0] + (b[0] - a[0]) * u, a[1] + (b[1] - a[1]) * u, a[2] + (b[2] - a[2]) * u];
        let mut last = self.to_screen(a);
        for k in 1..=PIECES {
            let p = self.to_screen(at(k as f64 / PIECES as f64));
            if let (Some(p0), Some(p1)) = (last, p) {
                painter.line_segment([p0, p1], stroke);
            }
            last = p;
        }
    }
}

/// The grid's spacing for a view `distance` metres from its pivot: the set spacing times a
/// power of ten, so about twenty lines span the view.
pub fn grid_step(base: f64, distance: f64) -> f64 {
    let base = if base.is_finite() && base > 0.0 { base } else { 1.0 };
    let mut step = base;
    let want = if distance.is_finite() { distance / 10.0 } else { base };
    let mut n = 0;
    while step * 10.0 <= want && n < 12 {
        step *= 10.0;
        n += 1;
    }
    while step > want * 10.0 && step / 10.0 > 1e-4 && n > -12 {
        step /= 10.0;
        n -= 1;
    }
    step
}

/// The ground grid (Z = 0) under the pivot, with the X and Y axes in their colours.
pub(crate) fn draw_grid(ui: &Ui, map: &ScreenMap, cam: &SceneCamera, settings: &SceneCameraSettings) {
    if !settings.show_grid {
        return;
    }
    let t = solidcraft_theme::Tokens::get();
    let painter = ui.painter_at(map.rect);
    let step = grid_step(settings.grid_size, cam.distance);
    let cx = (cam.pivot[0] / step).round();
    let cy = (cam.pivot[1] / step).round();
    let half = f64::from(GRID_LINES) * step;
    let faint = Stroke::new(1.0, t.text_dim.gamma_multiply(0.25));
    let major = Stroke::new(1.0, t.text_dim.gamma_multiply(0.45));
    for k in -GRID_LINES..=GRID_LINES {
        let n = k as f64;
        let x = (cx + n) * step;
        let y = (cy + n) * step;
        let x_major = ((cx + n) as i64).rem_euclid(10) == 0;
        let y_major = ((cy + n) as i64).rem_euclid(10) == 0;
        if x.abs() > 1e-9 {
            map.segment(&painter, [x, cy * step - half, 0.0], [x, cy * step + half, 0.0], if x_major { major } else { faint });
        }
        if y.abs() > 1e-9 {
            map.segment(&painter, [cx * step - half, y, 0.0], [cx * step + half, y, 0.0], if y_major { major } else { faint });
        }
    }
    // The axes through the origin.
    let [xc, yc, _] = axis_colors();
    map.segment(&painter, [cx * step - half, 0.0, 0.0], [cx * step + half, 0.0, 0.0], Stroke::new(1.5, xc.gamma_multiply(0.8)));
    map.segment(&painter, [0.0, cy * step - half, 0.0], [0.0, cy * step + half, 0.0], Stroke::new(1.5, yc.gamma_multiply(0.8)));
}

/// The colours of the X, Y and Z axes (the move gizmo's too).
pub(crate) fn axis_colors() -> [Color32; 3] {
    [Color32::from_rgb(230, 80, 80), Color32::from_rgb(90, 200, 90), Color32::from_rgb(80, 130, 240)]
}

/// The directions of a camera frustum's four corners at depth 1, in camera space (−Z ahead),
/// and the half sizes of an orthographic one.
fn frustum_corners(camera: &Camera, aspect: f64, depth: f64) -> [Vec3; 4] {
    let (hw, hh, d) = match camera.projection {
        Projection::Perspective { fov_y } => {
            let h = cad_geom::det::tan(fov_y.clamp(0.01, 3.1) * 0.5) * depth;
            (h * aspect, h, depth)
        }
        Projection::Orthographic { half_height } => (half_height * aspect, half_height, depth),
    };
    [[-hw, -hh, -d], [hw, -hh, -d], [hw, hh, -d], [-hw, hh, -d]]
}

/// Each game camera's frustum (to a depth of a few metres), the selected ones in the accent.
pub(crate) fn draw_frustums(ui: &Ui, map: &ScreenMap, scene: &Scene, worlds: &[Option<Transform>], selection: &[ObjectId], skip: Option<ObjectId>) {
    let t = solidcraft_theme::Tokens::get();
    let painter = ui.painter_at(map.rect);
    for (i, o) in scene.objects.iter().enumerate() {
        if Some(o.id) == skip {
            continue;
        }
        let Some(Some(w)) = worlds.get(i) else { continue };
        for c in &o.components {
            let Component::Camera(cam) = c else { continue };
            let aspect = cam.viewport[2].abs().max(1e-3) / cam.viewport[3].abs().max(1e-3) * 16.0 / 9.0;
            let aspect = if aspect.is_finite() { aspect.clamp(0.1, 10.0) } else { 16.0 / 9.0 };
            let pose = Transform { translation: w.translation, rotation: w.rotation, scale: [1.0; 3] };
            let near = frustum_corners(cam, aspect, cam.near.clamp(0.001, 1.0));
            let far_local = frustum_corners(cam, aspect, 2.0);
            // A notch above the far edge shows which way is up on its screen.
            let top = pose.apply([0.0, far_local[2][1] * 1.3, -2.0]);
            let near = near.map(|p| pose.apply(p));
            let far = far_local.map(|p| pose.apply(p));
            let color = if selection.contains(&o.id) { t.accent } else { t.text_dim };
            let stroke = Stroke::new(1.2, color);
            for k in 0..4 {
                let n = (k + 1) % 4;
                map.segment(&painter, near[k], near[n], stroke);
                map.segment(&painter, far[k], far[n], stroke);
                map.segment(&painter, near[k], far[k], stroke);
            }
            map.segment(&painter, far[2], top, stroke);
            map.segment(&painter, far[3], top, stroke);
        }
    }
}

/// The axis gizmo in the view's top-right corner. A click on an axis end looks along it; a
/// click on the centre, or on the projection label under it, switches the projection.
pub(crate) fn axis_gizmo(app: &mut SolveApp, ui: &mut Ui, rect: Rect) {
    let t = solidcraft_theme::Tokens::get();
    let centre = Pos2::new(rect.right() - AXIS_RADIUS - 14.0, rect.top() + AXIS_RADIUS + 14.0);
    let cam = app.game_ws.camera.clone();
    let (r, u) = cam.right_up();
    let f = cam.forward();
    let colors = axis_colors();
    // Six ends: +X +Y +Z and their opposites, drawn far to near.
    let mut ends: Vec<(usize, bool, Pos2, f64)> = Vec::new();
    for axis in 0..3 {
        for positive in [true, false] {
            let mut a = [0.0; 3];
            a[axis] = if positive { 1.0 } else { -1.0 };
            let sx = a[0] * r[0] + a[1] * r[1] + a[2] * r[2];
            let sy = a[0] * u[0] + a[1] * u[1] + a[2] * u[2];
            let depth = a[0] * f[0] + a[1] * f[1] + a[2] * f[2];
            let p = centre + Vec2::new(sx as f32, -sy as f32) * AXIS_RADIUS;
            ends.push((axis, positive, p, depth));
        }
    }
    ends.sort_by(|a, b| b.3.total_cmp(&a.3));
    let painter = ui.painter_at(rect);
    painter.circle_filled(centre, AXIS_RADIUS + 10.0, t.panel.gamma_multiply(0.55));
    let mut clicked_axis: Option<(usize, bool)> = None;
    for (axis, positive, p, _) in &ends {
        let color = colors.get(*axis).copied().unwrap_or(t.accent);
        let name = ["x", "y", "z"].get(*axis).copied().unwrap_or("x");
        let handle = format!("game.scene.axis.{}{name}", if *positive { "" } else { "-" });
        let hit = Rect::from_center_size(*p, Vec2::splat(AXIS_KNOB * 2.0));
        let resp = ui.interact(hit, ui.id().with(&handle), Sense::click());
        crate::scenario::publish_target(&handle, hit);
        let hot = resp.hovered();
        if *positive {
            painter.line_segment([centre, *p], Stroke::new(2.0, color));
            painter.circle_filled(*p, if hot { AXIS_KNOB + 1.5 } else { AXIS_KNOB }, color);
            painter.text(*p, egui::Align2::CENTER_CENTER, name.to_uppercase(), egui::FontId::proportional(10.0), Color32::BLACK);
        } else {
            painter.circle_filled(*p, AXIS_KNOB - 2.0, color.gamma_multiply(0.35));
            painter.circle_stroke(*p, if hot { AXIS_KNOB } else { AXIS_KNOB - 2.0 }, Stroke::new(1.5, color));
        }
        if resp.clicked() {
            clicked_axis = Some((*axis, *positive));
        }
    }
    let hub = Rect::from_center_size(centre, Vec2::splat(12.0));
    let hub_resp = ui.interact(hub, ui.id().with("game.scene.axis.projection"), Sense::click());
    crate::scenario::publish_target("game.scene.axis.projection", hub);
    painter.circle_filled(centre, if hub_resp.hovered() { 6.0 } else { 4.5 }, t.text);
    let label = match cam.projection {
        Projection::Perspective { .. } => crate::tr!(app, "ui.game.perspective"),
        Projection::Orthographic { .. } => crate::tr!(app, "ui.game.orthographic"),
    };
    let label_pos = centre + Vec2::new(0.0, AXIS_RADIUS + 18.0);
    let galley = painter.layout_no_wrap(label.to_owned(), egui::FontId::proportional(11.0), t.text);
    let label_rect = Rect::from_center_size(label_pos, galley.size() + Vec2::splat(4.0));
    let label_resp = ui.interact(label_rect, ui.id().with("game.scene.projection_label"), Sense::click());
    crate::scenario::publish_target("game.scene.projection_label", label_rect);
    painter.galley(label_rect.min + Vec2::splat(2.0), galley, t.text);
    if let Some((axis, positive)) = clicked_axis {
        // A click on +X looks from +X toward the pivot.
        let mut dir = [0.0; 3];
        dir[axis] = if positive { -1.0 } else { 1.0 };
        app.game_ws.camera.look_along(dir);
    }
    if hub_resp.clicked() || label_resp.clicked() {
        toggle_projection(app);
    }
}

/// The camera object the preview inset shows: the selected object's camera, else the game's
/// main camera (the active one of highest priority).
pub(crate) fn previewed_camera(scene: &Scene, selection: &[ObjectId]) -> Option<ObjectId> {
    selection
        .iter()
        .rev()
        .find(|id| scene.get(**id).is_some_and(|o| o.component("camera").is_some()))
        .copied()
        .or_else(|| solidcraft_game_core::active_camera(scene).map(|c| c.0))
}

/// Starts piloting camera object `id`: the scene view jumps to its eye.
pub(crate) fn start_pilot(app: &mut SolveApp, scene: &Scene, id: ObjectId) {
    let Ok(w) = scene.world_transform(id) else { return };
    if !w.is_finite() {
        return;
    }
    app.game_ws.camera.set_pose(w.translation, camera_forward(w.rotation));
    if let Some(Component::Camera(c)) = scene.get(id).and_then(|o| o.component("camera")) {
        app.game_ws.camera.projection = c.projection;
        sync_settings(app);
    }
    app.game_ws.nav.pilot = Some(Pilot { id, pending: None });
}

/// The piloted camera object's transform for the scene view's pose (its scale kept).
pub(crate) fn piloted_transform(scene: &Scene, id: ObjectId, cam: &SceneCamera) -> Option<Transform> {
    let o = scene.get(id)?;
    let pose = Transform { translation: cam.eye(), rotation: look_rotation(cam.forward()), scale: [1.0; 3] };
    let mut local = match o.parent.and_then(|p| scene.world_transform(p).ok()) {
        Some(parent) => relative_to(&parent, &pose),
        None => pose,
    };
    local.scale = o.transform.scale;
    local.is_finite().then_some(local)
}

/// While piloting: the moved view moves the camera object. The change shows at once and is sent
/// as one `SetTransform` when the gesture ends (no button, no fly key held).
pub(crate) fn pilot_frame(app: &mut SolveApp, ui: &Ui, scene: &Scene, moved: bool, intents: &mut Vec<EditorIntent>) {
    let Some(mut pilot) = app.game_ws.nav.pilot else { return };
    if scene.get(pilot.id).is_none() {
        app.game_ws.nav.pilot = None;
        return;
    }
    if moved {
        pilot.pending = piloted_transform(scene, pilot.id, &app.game_ws.camera);
    }
    // A frame that moved the view is part of the gesture; so is one with a button or a fly key down.
    let busy = moved
        || app.game_ws.nav.flying
        || ui.input(|i| {
            i.pointer.any_down() || [egui::Key::W, egui::Key::A, egui::Key::S, egui::Key::D, egui::Key::Q, egui::Key::E].iter().any(|k| i.key_down(*k))
        });
    if !busy && let Some(transform) = pilot.pending.take() {
        intents.push(EditorIntent::SetTransform { id: pilot.id, transform });
    }
    app.game_ws.nav.pilot = Some(pilot);
}

/// Stops piloting, sending what is not sent yet.
pub(crate) fn stop_pilot(app: &mut SolveApp, intents: &mut Vec<EditorIntent>) {
    if let Some(p) = app.game_ws.nav.pilot.take()
        && let Some(transform) = p.pending
    {
        intents.push(EditorIntent::SetTransform { id: p.id, transform });
    }
}
