//! The Game workspace: the game edited next to the design (`game.*` commands, GameEngine.md),
//! in three views that all show one shared session:
//!
//! - the **Scene Editor**: the scene's hierarchy, the inspector, and a view of the scene with a
//!   move gizmo, its own scene camera and a preview of what the game's camera sees;
//! - the **GameObject Editor**: the open prefab (or the object selected in the scene), its
//!   components and behaviours, the Logic Graph canvas and the TypeScript editor beside the
//!   behaviour API (`game.d.ts`);
//! - the **Game View**: the game running (`game_core::World` with the TypeScript and Logic Graph
//!   behaviours), with play, pause, step and time scale.
//!
//! Each view can be the workspace's main view or a window of its own: on the desktop an OS
//! window of this app (an egui viewport that reads the same engine session), in the browser a
//! window of its own opened at `?window=<scene|object|game>&session=<id>`, which joins the
//! session over a `BroadcastChannel`. The panels come from `solidcraft-game-editor` and return
//! intents; every intent becomes a `game.*` command, so the panels change the game exactly as a
//! script or the control channel does.

use std::collections::HashMap;
use std::sync::Arc;

use egui::{Color32, Pos2, Rect, Sense, Stroke, Ui, Vec2};
use serde_json::{Value, json};
use solidcraft_game_core::{BakedModel, BehaviourSource, Component, GameObject, ObjectId, Scene, ScriptLanguage, System, Transform, World};
use solidcraft_game_editor::{
    EditorIntent, FrameStats, GameViewToolbar, GameViewToolbarState, GraphCanvas, GraphCanvasState, GraphDoc, Hierarchy, HierarchyState, Inspector,
    InspectorConfig, InspectorState, NodeLibrary, PlayAction, PlayState, PlayStatus, SceneCameraPanel, SceneCameraSettings, ScriptEditor,
    ScriptEditorState, SelectMode, ViewPreset,
};
use solidcraft_game_render as gr;
use solidcraft_game_session::{EditOp, PlayMode, SceneCamera, Session as GameSession, Target, WindowRole};

use crate::{SolveApp, tr, ui_kit};

/// The texture format the views are drawn into and egui samples.
const FORMAT: egui_wgpu::wgpu::TextureFormat = egui_wgpu::wgpu::TextureFormat::Rgba8Unorm;
/// The largest side of a view's picture, pixels.
const MAX_SIDE: u32 = 4096;
/// The most placeholder meshes kept (one per collider size).
const MAX_SHAPES: usize = 256;
/// The longest real time one frame advances the game by, seconds (a stalled window does not
/// make the game leap).
const LONGEST_FRAME: f64 = 0.1;
/// Screen length of a gizmo axis, points.
const GIZMO_LEN: f32 = 80.0;
/// How near the pointer must be to a gizmo axis or an object to pick it, points.
const PICK_RADIUS: f32 = 10.0;
/// The Game workspace's side columns, points.
const SIDE_WIDTH: f32 = 260.0;

/// Which of the game editor's views.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum View {
    #[default]
    Scene,
    Object,
    Game,
}

impl View {
    pub const ALL: [View; 3] = [View::Scene, View::Object, View::Game];

    pub fn role(self) -> WindowRole {
        match self {
            View::Scene => WindowRole::Scene,
            View::Object => WindowRole::Object,
            View::Game => WindowRole::Game,
        }
    }

    pub fn of(role: WindowRole) -> View {
        match role {
            WindowRole::Scene => View::Scene,
            WindowRole::Object => View::Object,
            WindowRole::Game => View::Game,
        }
    }

    fn index(self) -> usize {
        match self {
            View::Scene => 0,
            View::Object => 1,
            View::Game => 2,
        }
    }

    fn key(self) -> &'static str {
        match self {
            View::Scene => "scene",
            View::Object => "object",
            View::Game => "game",
        }
    }
}

/// Which page of the GameObject Editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum ObjectPage {
    #[default]
    Components,
    Graph,
    Script,
}

/// A running game in the Game View.
struct GameRun {
    generation: u64,
    world: World,
    scripts: solidcraft_game_script::ScriptSystem,
    logic: solidcraft_game_logic::LogicSystem,
    /// Camera rigs (follow, orbit, first person, top-down, rail), run after the behaviours.
    rigs: solidcraft_game_core::CameraRigs,
    steps_done: u64,
    errors: Vec<String>,
    stats: FrameStats,
}

/// A move gizmo drag under way: the object, the axis, and where it started.
#[derive(Debug, Clone, Copy)]
struct GizmoDrag {
    id: ObjectId,
    axis: usize,
    start: Transform,
    /// Screen direction of the axis and points per metre along it.
    screen_dir: Vec2,
    points_per_metre: f32,
    moved: f32,
}

/// One view's picture: a texture the game renderer draws into, shown by egui.
struct Slot {
    #[allow(dead_code, reason = "held for the view's life: egui samples it through `view`")]
    texture: egui_wgpu::wgpu::Texture,
    view: egui_wgpu::wgpu::TextureView,
    id: egui::TextureId,
    size: [u32; 2],
}

/// The window's GPU, once it has one, and the game renderer on it.
struct Gpu {
    rs: egui_wgpu::RenderState,
    renderer: gr::GameRenderer,
    slots: HashMap<&'static str, Slot>,
}

/// The Game workspace's state in the window (the game itself is the engine's).
pub struct State {
    /// The view the workspace shows in the main window.
    pub main: View,
    /// Views open in windows of their own (desktop).
    pub popped: Vec<View>,
    hierarchy: HierarchyState,
    object_hierarchy: HierarchyState,
    inspector: InspectorState,
    object_inspector: InspectorState,
    config: InspectorConfig,
    pub camera: SceneCamera,
    pub(crate) camera_settings: SceneCameraSettings,
    /// The Scene Editor camera's navigation state, bookmarks and piloted camera.
    pub(crate) nav: crate::game_scene_camera::SceneNav,
    show_camera_panel: bool,
    object_page: ObjectPage,
    graph: GraphCanvasState,
    library: Option<NodeLibrary>,
    graph_file: String,
    script: ScriptEditorState,
    toolbar: GameViewToolbarState,
    run: Option<GameRun>,
    gpu: Option<Gpu>,
    assets: gr::SceneAssets,
    assets_key: (String, u64),
    shapes: HashMap<String, Arc<gr::RenderMesh>>,
    material: Arc<gr::RenderMaterial>,
    drag: Option<GizmoDrag>,
    /// The last thing that went wrong, shown in the workspace's bar.
    pub message: Option<String>,
    last_time: Option<f64>,
    joined_from_location: bool,
    /// The session whose design was baked (once each).
    baked_for: String,
    /// The session the workspace was last brought forward for.
    shown_for: String,
    #[cfg(target_arch = "wasm32")]
    link: Option<(String, solidcraft_game_session::BroadcastTransport)>,
}

impl Default for State {
    fn default() -> Self {
        State {
            main: View::Scene,
            popped: Vec::new(),
            hierarchy: HierarchyState::default(),
            object_hierarchy: HierarchyState::default(),
            inspector: InspectorState::default(),
            object_inspector: InspectorState::default(),
            config: InspectorConfig::default(),
            camera: SceneCamera::default(),
            camera_settings: SceneCameraSettings::default(),
            nav: crate::game_scene_camera::SceneNav::default(),
            show_camera_panel: false,
            object_page: ObjectPage::Components,
            graph: GraphCanvasState::default(),
            library: None,
            graph_file: String::new(),
            script: ScriptEditorState::default(),
            toolbar: GameViewToolbarState::default(),
            run: None,
            gpu: None,
            assets: gr::SceneAssets::new(),
            assets_key: (String::new(), u64::MAX),
            shapes: HashMap::new(),
            material: Arc::new(gr::RenderMaterial::color([0.72, 0.74, 0.78, 1.0], 0.0, 0.6)),
            drag: None,
            message: None,
            last_time: None,
            joined_from_location: false,
            baked_for: String::new(),
            shown_for: String::new(),
            #[cfg(target_arch = "wasm32")]
            link: None,
        }
    }
}

impl State {
    /// Keeps the window's GPU, to draw the views with.
    pub fn adopt(&mut self, rs: &egui_wgpu::RenderState) {
        let renderer = gr::GameRenderer::new(&rs.device, &rs.queue, gr::RendererSettings::default());
        self.gpu = Some(Gpu { rs: rs.clone(), renderer, slots: HashMap::new() });
    }
}

/// Whether the Game workspace is shown in place of the design's view.
pub fn active(app: &SolveApp) -> bool {
    app.session.game().is_some_and(|g| g.shown)
}

fn game(app: &SolveApp) -> Option<&GameSession> {
    app.session.game().map(|g| g.session())
}

/// Runs a `game.*` command; a refusal is shown in the workspace's bar.
fn run(app: &mut SolveApp, id: &str, params: Value) -> Option<Value> {
    match app.run(id, params) {
        Ok(v) => Some(v),
        Err(e) => {
            app.game_ws.message = Some(e);
            None
        }
    }
}

fn edit(app: &mut SolveApp, op: EditOp) {
    match serde_json::to_value(&op) {
        Ok(op) => {
            run(app, "game.edit", json!({ "op": op }));
        }
        Err(e) => app.game_ws.message = Some(e.to_string()),
    }
}

/// Once a frame, before anything is drawn: joins the session the browser window was opened for,
/// carries the session's frames, opens the windows commands asked for, runs the game and draws
/// the views that have windows of their own.
pub fn tick(app: &mut SolveApp, ctx: &egui::Context) {
    join_from_location(app);
    pump(app);
    let Some(g) = app.session.game_mut() else {
        app.game_ws.run = None;
        app.game_ws.popped.clear();
        return;
    };
    for role in g.take_window_requests() {
        open_window(app, View::of(role));
    }
    auto_bake(app);
    // A game that opens (here or from another window's link) is shown in place of the Home page,
    // once: the person may go back to it.
    if let Some(g) = app.session.game()
        && g.shown
        && app.game_ws.shown_for != g.session_id()
    {
        app.game_ws.shown_for = g.session_id().to_owned();
        app.home.open = false;
    }
    advance(app, ctx);
    show_windows(app, ctx);
}

#[cfg(target_arch = "wasm32")]
fn join_from_location(app: &mut SolveApp) {
    if std::mem::replace(&mut app.game_ws.joined_from_location, true) {
        return;
    }
    let launch = solidcraft_game_session::launch_from_location();
    let Some(session) = launch.session else { return };
    let window = View::of(launch.role);
    if run(app, "game.join", json!({"session": session, "window": window.key(), "id": solidcraft_game_session::random_u64() & 0xffff_ffff_ffff}))
        .is_some()
    {
        app.game_ws.main = window;
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn join_from_location(app: &mut SolveApp) {
    app.game_ws.joined_from_location = true;
}

/// Carries the session's frames between this window's engine and the other windows. On the
/// desktop every window reads the same engine session, so there is nothing to carry.
fn pump(app: &mut SolveApp) {
    #[cfg(target_arch = "wasm32")]
    {
        use solidcraft_game_session::Transport;
        let wanted = app.session.game().map(|g| g.session_id().to_owned());
        if app.game_ws.link.as_ref().map(|(id, _)| id) != wanted.as_ref() {
            app.game_ws.link = wanted.and_then(|id| solidcraft_game_session::BroadcastTransport::open(&id).ok().map(|t| (id, t)));
        }
        let mut incoming = Vec::new();
        if let Some((_, link)) = app.game_ws.link.as_mut() {
            while let Some(frame) = link.try_recv() {
                incoming.push(frame);
            }
        }
        let (outgoing, _) = app.session.game_pump(incoming);
        if let Some((_, link)) = app.game_ws.link.as_mut() {
            for frame in outgoing {
                if let Err(e) = link.send(&frame) {
                    app.game_ws.message = Some(e.to_string());
                }
            }
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        app.session.game_pump(Vec::new());
    }
}

/// Opens `view` in a window of its own: an OS window of this app on the desktop, a browser
/// window on the same session in the browser.
pub fn open_window(app: &mut SolveApp, view: View) {
    #[cfg(target_arch = "wasm32")]
    {
        let Some(session) = app.session.game().map(|g| g.session_id().to_owned()) else { return };
        let query = solidcraft_game_session::Launch::query(view.role(), &session);
        let opened = web_sys::window().and_then(|w| {
            let path = w.location().pathname().ok()?;
            w.open_with_url_and_target_and_features(
                &format!("{path}{query}"),
                &format!("solidcraft-game-{}-{session}", view.key()),
                "popup,width=1200,height=800",
            )
            .ok()
            .flatten()
        });
        if opened.is_none() {
            app.game_ws.message = Some(tr!(app, "ui.game.popup_blocked").to_owned());
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        if !app.game_ws.popped.contains(&view) {
            app.game_ws.popped.push(view);
        }
    }
}

fn window_title(app: &SolveApp, view: View) -> String {
    let name = game(app).map(|s| s.game.name.clone()).unwrap_or_default();
    let label = view_label(app, view);
    format!("{label} · {name}")
}

fn view_label(app: &SolveApp, view: View) -> &'static str {
    match view {
        View::Scene => tr!(app, "ui.game.scene_editor"),
        View::Object => tr!(app, "ui.game.object_editor"),
        View::Game => tr!(app, "ui.game.game_view"),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn show_windows(app: &mut SolveApp, ctx: &egui::Context) {
    let popped = app.game_ws.popped.clone();
    let mut closed = Vec::new();
    for view in popped {
        let id = egui::ViewportId::from_hash_of(("solidcraft-game-window", view.key()));
        let builder = egui::ViewportBuilder::default().with_title(window_title(app, view)).with_inner_size([1200.0, 780.0]);
        ctx.show_viewport_immediate(id, builder, |ui, _class| {
            let rect = ui.max_rect();
            ui.painter().rect_filled(rect, 0.0, solidcraft_theme::Tokens::get().panel);
            ui.scope_builder(egui::UiBuilder::new().max_rect(rect.shrink(6.0)), |ui| show_view(app, ui, view));
            if ui.ctx().input(|i| i.viewport().close_requested()) {
                closed.push(view);
            }
        });
    }
    app.game_ws.popped.retain(|v| !closed.contains(v));
}

#[cfg(target_arch = "wasm32")]
fn show_windows(_app: &mut SolveApp, _ctx: &egui::Context) {}

/// Draws the workspace: its bar (the views, a window of their own, play, undo, save) and the main
/// view.
pub fn show(app: &mut SolveApp, ui: &mut Ui) {
    let t = solidcraft_theme::Tokens::get();
    // The workspace is drawn under the whole window's content, with the ribbon, the Browser and
    // the status bar over it: its views go in the part nothing covers.
    let mut rect = crate::drawing_sheet_page::free_area(app, ui.max_rect());
    if let Some(bar) = app.shell.status_bar.filter(|b| crate::status_bar::shown(app) && b.intersects(rect)) {
        rect.max.y = rect.max.y.min(bar.top()).max(rect.min.y);
    }
    ui.painter().rect_filled(ui.max_rect(), 0.0, t.panel);
    let inner = rect.shrink(6.0);
    if !inner.is_positive() {
        return;
    }
    // The bar and the view each get a rect of their own, clipped to it, so neither can push the
    // other past the window's edge.
    let bar_height = 30.0_f32.min(inner.height());
    let bar_rect = Rect::from_min_max(inner.min, Pos2::new(inner.max.x, inner.min.y + bar_height));
    let view_rect = Rect::from_min_max(Pos2::new(inner.min.x, (bar_rect.max.y + 4.0).min(inner.max.y)), inner.max);
    ui.scope_builder(egui::UiBuilder::new().max_rect(bar_rect), |ui| {
        ui.set_clip_rect(bar_rect);
        bar(app, ui);
    });
    ui.scope_builder(egui::UiBuilder::new().max_rect(view_rect), |ui| {
        ui.set_clip_rect(view_rect);
        let main = app.game_ws.main;
        show_view(app, ui, main);
    });
}

fn bar(app: &mut SolveApp, ui: &mut Ui) {
    let t = solidcraft_theme::Tokens::get();
    ui.horizontal(|ui| {
        let name = game(app).map(|s| s.game.name.clone()).unwrap_or_default();
        ui.label(egui::RichText::new(name).strong().color(t.text));
        let labels = View::ALL.map(|v| view_label(app, v));
        let mut selected = app.game_ws.main.index();
        let targets = ["game.view.scene", "game.view.object", "game.view.game"];
        if ui_kit::segmented(ui, &mut selected, &labels, ui_kit::Segments { targets: &targets, intrinsic: true, ..Default::default() }) {
            app.game_ws.main = View::ALL.get(selected).copied().unwrap_or_default();
        }
        let main = app.game_ws.main;
        let r = ui_kit::text_button(ui, tr!(app, "ui.game.new_window"), true);
        crate::scenario::publish_target("game.window.open", r.rect);
        if r.clicked() {
            run(app, "game.window.open", json!({"window": main.key()}));
        }
        let (can_undo, can_redo) = game(app).map_or((false, false), |s| (s.can_undo(), s.can_redo()));
        if ui_kit::text_button(ui, tr!(app, "ui.game.undo"), can_undo).clicked() {
            run(app, "game.undo", json!({}));
        }
        if ui_kit::text_button(ui, tr!(app, "ui.game.redo"), can_redo).clicked() {
            run(app, "game.redo", json!({}));
        }
        let has_folder = app.session.game().is_some_and(|g| g.folder.is_some());
        if ui_kit::text_button(ui, tr!(app, "ui.game.save"), has_folder).clicked() {
            run(app, "game.save", json!({}));
        }
        if ui_kit::text_button(ui, tr!(app, "ui.game.back_to_design"), true).clicked() {
            run(app, "game.workspace", json!({"shown": false}));
        }
        let peers = game(app).map_or(0, |s| s.windows.len());
        let host = app.session.game().is_some_and(|g| g.is_host());
        let synced = app.session.game().is_some_and(|g| g.is_synced());
        let status = if !synced {
            tr!(app, "ui.game.joining").to_owned()
        } else {
            let role = if host { tr!(app, "ui.game.host") } else { tr!(app, "ui.game.follower") };
            format!("{} · {role}", tr!(app, "ui.game.windows", count = &peers.to_string()))
        };
        ui.label(egui::RichText::new(status).color(t.text_dim));
        if let Some(message) = app.game_ws.message.clone() {
            ui.label(egui::RichText::new(message).color(t.error));
            if ui_kit::text_button(ui, tr!(app, "ui.game.dismiss"), true).clicked() {
                app.game_ws.message = None;
            }
        }
    });
}

/// Draws one view into `ui`.
pub fn show_view(app: &mut SolveApp, ui: &mut Ui, view: View) {
    if game(app).is_none() {
        ui.label(tr!(app, "ui.game.no_game"));
        return;
    }
    match view {
        View::Scene => scene_view(app, ui),
        View::Object => object_view(app, ui),
        View::Game => game_view(app, ui),
    }
}

/// Splits `rect` into a left column, a middle and a right column.
fn columns(rect: Rect, left: f32, right: f32) -> (Rect, Rect, Rect) {
    let left = left.min(rect.width() * 0.3);
    let right = right.min(rect.width() * 0.35);
    let l = Rect::from_min_max(rect.min, Pos2::new(rect.left() + left, rect.bottom()));
    let r = Rect::from_min_max(Pos2::new(rect.right() - right, rect.top()), rect.max);
    let m = Rect::from_min_max(Pos2::new(l.right() + 6.0, rect.top()), Pos2::new(r.left() - 6.0, rect.bottom()));
    (l, m, r)
}

fn in_rect(ui: &mut Ui, rect: Rect, add: impl FnOnce(&mut Ui)) {
    let t = solidcraft_theme::Tokens::get();
    ui.painter().rect_filled(rect, 4.0, t.panel_header);
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect.shrink(6.0)), |ui| {
        ui.set_clip_rect(rect);
        egui::ScrollArea::vertical().id_salt(("game_ws", rect.min.x as i32, rect.min.y as i32)).auto_shrink([false, false]).show(ui, add);
    });
}

// ---- the Scene Editor ----

fn scene_target(session: &GameSession) -> Target {
    Target::Scene(session.active_scene.clone())
}

fn scene_view(app: &mut SolveApp, ui: &mut Ui) {
    let rect = ui.available_rect_before_wrap();
    ui.allocate_rect(rect, Sense::hover());
    let (left, middle, right) = columns(rect, SIDE_WIDTH, SIDE_WIDTH + 60.0);
    let Some(session) = game(app).cloned() else { return };
    let target = scene_target(&session);
    let Some(scene) = session.game.scene(&session.active_scene).cloned() else {
        ui.label(tr!(app, "ui.game.no_scene"));
        return;
    };
    let selection: Vec<ObjectId> = session.selection.objects.iter().filter(|o| o.target == target).map(|o| o.id).collect();
    let mut intents = Vec::new();
    in_rect(ui, left, |ui| {
        let mut state = std::mem::take(&mut app.game_ws.hierarchy);
        intents.extend(Hierarchy::new(&scene, &selection).show(ui, &mut state));
        app.game_ws.hierarchy = state;
    });
    in_rect(ui, right, |ui| {
        let active = selection.last().and_then(|id| scene.get(*id));
        let mut state = std::mem::take(&mut app.game_ws.inspector);
        intents.extend(Inspector::new(active, &app.game_ws.config).show(ui, &mut state));
        app.game_ws.inspector = state;
        ui.separator();
        let label = tr!(app, "ui.game.scene_camera");
        if ui_kit::text_button(ui, label, true).clicked() {
            app.game_ws.show_camera_panel = !app.game_ws.show_camera_panel;
        }
        if app.game_ws.show_camera_panel {
            crate::game_scene_camera::sync_settings(app);
            intents.extend(SceneCameraPanel::new(&app.game_ws.camera_settings).show(ui));
        }
        ui.separator();
        crate::game_scene_camera::bookmarks_ui(app, ui);
        pilot_row(app, ui, &scene, &selection, &mut intents);
    });
    scene_viewport(app, ui, middle, &session, &scene, &target, &selection, &mut intents);
    apply_intents(app, intents, &target, &selection, &scene);
}

/// The render camera the Scene Editor's camera gives, over the whole view.
fn editor_camera(camera: &SceneCamera, settings: &SceneCameraSettings) -> gr::RenderCamera {
    let eye = camera.eye().map(|v| v as f32);
    let pivot = camera.pivot.map(|v| v as f32);
    let mut c = gr::RenderCamera::looking_at(eye, pivot, 1.0);
    c.projection = match camera.projection {
        solidcraft_game_core::Projection::Perspective { fov_y } => solidcraft_game_core::Projection::Perspective { fov_y: fov_y.clamp(0.05, 3.0) },
        solidcraft_game_core::Projection::Orthographic { half_height } => {
            solidcraft_game_core::Projection::Orthographic { half_height: half_height.max(0.01) }
        }
    };
    c.near = (settings.near as f32).clamp(0.001, 10.0);
    c.far = (settings.far as f32).clamp(c.near * 2.0, 1.0e6);
    let t = solidcraft_theme::Tokens::get();
    let bg = t.viewport_middle.unwrap_or(t.panel);
    c.clear_color = [f32::from(bg.r()) / 255.0, f32::from(bg.g()) / 255.0, f32::from(bg.b()) / 255.0, 1.0];
    c
}

#[allow(clippy::too_many_arguments, reason = "one view's inputs, gathered by its caller")]
fn scene_viewport(
    app: &mut SolveApp,
    ui: &mut Ui,
    rect: Rect,
    session: &GameSession,
    scene: &Scene,
    target: &Target,
    selection: &[ObjectId],
    intents: &mut Vec<EditorIntent>,
) {
    use crate::game_scene_camera as sc;
    let response = ui.interact(rect, ui.scope_id().with("game_scene_view"), Sense::click_and_drag());
    crate::scenario::publish_rect("game.scene.viewport", rect);
    // The scene as the drag under way, or the piloted camera's pending move, shows it.
    let mut shown = scene.clone();
    if let Some(drag) = app.game_ws.drag
        && let Some(o) = shown.objects.iter_mut().find(|o| o.id == drag.id)
    {
        o.transform = dragged(&drag);
    }
    let pilot = app.game_ws.nav.pilot;
    if let Some(p) = pilot
        && let Some(t) = p.pending
        && let Some(o) = shown.objects.iter_mut().find(|o| o.id == p.id)
    {
        o.transform = t;
    }
    let mut camera = editor_camera(&app.game_ws.camera, &app.game_ws.camera_settings);
    // Piloting: the view sees through the game camera's lens.
    if let Some(p) = pilot
        && let Some(Component::Camera(c)) = shown.get(p.id).and_then(|o| o.component("camera"))
    {
        camera.projection = c.projection;
        camera.near = (c.near as f32).clamp(0.001, 10.0);
        camera.far = (c.far as f32).clamp(camera.near * 2.0, 1.0e6);
    }
    let (view, proj) = camera.view_proj(rect.width(), rect.height()).unwrap_or(([0.0; 16], [0.0; 16]));
    let map = sc::ScreenMap { rect, view_proj: gr::math::mul(&proj, &view) };
    let to_screen = |p: [f64; 3]| map.to_screen(p);
    let worlds = gr::world_transforms(&shown);
    // Draw: the scene from the editor camera, and the previewed game camera in a corner.
    let mut render = render_scene(app, &shown, selection, 0.0);
    render.cameras = vec![camera];
    let previewed = sc::previewed_camera(&shown, selection).filter(|id| pilot.is_none_or(|p| p.id != *id));
    let inset = [0.70, 0.70, 0.28, 0.28];
    let mut preview_name = None;
    if app.game_ws.camera.show_game_cameras
        && let Some(id) = previewed
        && let Some(i) = shown.objects.iter().position(|o| o.id == id)
        && let Some(Some(w)) = worlds.get(i)
        && let Some(Component::Camera(c)) = shown.objects.get(i).and_then(|o| o.component("camera"))
    {
        render.cameras.push(gr::RenderCamera {
            transform: w.to_matrix(),
            projection: c.projection,
            near: (c.near as f32).clamp(0.001, 10.0),
            far: (c.far as f32).clamp(0.01, 1.0e6),
            priority: i32::MAX,
            viewport: inset,
            clear_color: c.clear_color,
        });
        preview_name = shown.objects.get(i).map(|o| o.name.clone());
    }
    paint_render(app, ui, rect, "scene", &render);
    sc::draw_grid(ui, &map, &app.game_ws.camera, &app.game_ws.camera_settings);
    if app.game_ws.camera.show_game_cameras {
        sc::draw_frustums(ui, &map, &shown, &worlds, selection, pilot.map(|p| p.id));
    }
    let t = solidcraft_theme::Tokens::get();
    if let Some(name) = &preview_name {
        let inset = Rect::from_min_size(
            rect.min + Vec2::new(rect.width() * inset[0], rect.height() * inset[1]),
            Vec2::new(rect.width() * inset[2], rect.height() * inset[3]),
        );
        crate::scenario::publish_rect("game.scene.camera_preview", inset);
        ui.painter().rect_stroke(inset, 2.0, Stroke::new(1.5, t.accent), egui::StrokeKind::Outside);
        ui.painter().text(
            inset.left_top() + Vec2::new(4.0, 2.0),
            egui::Align2::LEFT_TOP,
            format!("{} · {name}", tr!(app, "ui.game.camera_preview")),
            egui::FontId::proportional(11.0),
            t.text,
        );
    }
    if let Some(p) = pilot {
        let name = shown.get(p.id).map(|o| o.name.clone()).unwrap_or_default();
        ui.painter().rect_stroke(rect.shrink(1.0), 0.0, Stroke::new(2.0, t.accent), egui::StrokeKind::Inside);
        ui.painter().text(
            rect.left_top() + Vec2::new(8.0, 6.0),
            egui::Align2::LEFT_TOP,
            format!("{} · {name}", tr!(app, "ui.game.piloting")),
            egui::FontId::proportional(12.0),
            t.accent,
        );
    }
    // Object markers and the gizmo on the active object.
    let mut markers = Vec::new();
    for (i, o) in shown.objects.iter().enumerate() {
        if let Some(Some(w)) = worlds.get(i)
            && let Some(p) = to_screen(w.translation)
        {
            let selected = selection.contains(&o.id);
            ui.painter().circle_filled(p, if selected { 4.0 } else { 3.0 }, if selected { t.accent } else { t.text_dim });
            markers.push((o.id, p));
        }
    }
    let active = selection.last().copied().filter(|id| pilot.is_none_or(|p| p.id != *id));
    let gizmo = active.and_then(|id| {
        let i = shown.objects.iter().position(|o| o.id == id)?;
        let w = (*worlds.get(i)?)?;
        let origin = to_screen(w.translation)?;
        let reach = app.game_ws.camera.distance.max(0.1) * 0.1;
        let mut axes = Vec::new();
        for axis in 0..3 {
            let mut tip = w.translation;
            tip[axis] += reach;
            let tip = to_screen(tip)?;
            let d = tip - origin;
            let len = d.length();
            if len < 1.0 {
                continue;
            }
            axes.push((axis, d / len, len / reach as f32));
        }
        Some((id, origin, axes))
    });
    let colors = sc::axis_colors();
    if let Some((_, origin, axes)) = &gizmo {
        for (axis, dir, _) in axes {
            let end = *origin + *dir * GIZMO_LEN;
            let hot = app.game_ws.drag.is_some_and(|d| d.axis == *axis);
            let color = colors.get(*axis).copied().unwrap_or(t.accent);
            ui.painter().line_segment([*origin, end], Stroke::new(if hot { 4.0 } else { 2.5 }, color));
            ui.painter().circle_filled(end, 5.0, color);
            crate::scenario::publish_target(
                &format!("game.scene.gizmo.{}", ["x", "y", "z"].get(*axis).copied().unwrap_or("x")),
                Rect::from_center_size(end, Vec2::splat(12.0)),
            );
        }
    }
    // The axis gizmo sits on top of the view, so its clicks are its own.
    sc::axis_gizmo(app, ui, rect);
    sc::keys(app, ui, response.hovered(), intents);
    // Input: the gizmo first, then picking, then the camera.
    let pointer = response.interact_pointer_pos().or(response.hover_pos());
    // A drag starts once the pointer has moved a little: the axis is the one under the press.
    let pressed = ui.input(|i| i.pointer.press_origin()).or(pointer);
    if response.drag_started_by(egui::PointerButton::Primary)
        && let (Some(p), Some((id, origin, axes))) = (pressed, &gizmo)
    {
        for (axis, dir, ppm) in axes {
            let end = *origin + *dir * GIZMO_LEN;
            if distance_to_segment(p, *origin, end) < PICK_RADIUS
                && let Some(o) = scene.get(*id)
            {
                app.game_ws.drag =
                    Some(GizmoDrag { id: *id, axis: *axis, start: o.transform, screen_dir: *dir, points_per_metre: ppm.max(1e-3), moved: 0.0 });
                break;
            }
        }
    }
    let mut moved = false;
    if let Some(drag) = app.game_ws.drag.as_mut() {
        if response.dragged_by(egui::PointerButton::Primary) {
            drag.moved += response.drag_delta().dot(drag.screen_dir);
        }
        if response.drag_stopped() || !ui.input(|i| i.pointer.primary_down()) {
            let done = *drag;
            app.game_ws.drag = None;
            if done.moved.abs() > 0.5 {
                intents.push(EditorIntent::SetTransform { id: done.id, transform: dragged(&done) });
            }
        }
    } else if response.clicked_by(egui::PointerButton::Primary)
        && let Some(p) = pointer
    {
        let hit = markers
            .iter()
            .filter(|(_, m)| m.distance(p) < PICK_RADIUS * 1.5)
            .min_by(|a, b| a.1.distance(p).total_cmp(&b.1.distance(p)))
            .map(|(id, _)| *id);
        let additive = ui.input(|i| i.modifiers.shift);
        match hit {
            Some(id) => intents.push(EditorIntent::Select { ids: vec![id], mode: if additive { SelectMode::Add } else { SelectMode::Replace } }),
            None if !additive => intents.push(EditorIntent::Select { ids: Vec::new(), mode: SelectMode::Replace }),
            None => {}
        }
    } else {
        moved = sc::navigate(app, ui, rect, &response);
    }
    sc::pilot_frame(app, ui, scene, moved, intents);
    let _ = (target, session);
}

/// The Pilot row under the camera panel: pilot the previewed camera, or stop.
fn pilot_row(app: &mut SolveApp, ui: &mut Ui, scene: &Scene, selection: &[ObjectId], intents: &mut Vec<EditorIntent>) {
    use crate::game_scene_camera as sc;
    let piloting = app.game_ws.nav.pilot.is_some();
    let candidate = sc::previewed_camera(scene, selection);
    let label = if piloting { tr!(app, "ui.game.stop_piloting") } else { tr!(app, "ui.game.pilot_camera") };
    let r = ui_kit::text_button(ui, label, piloting || candidate.is_some());
    crate::scenario::publish_target("game.scene.pilot", r.rect);
    if r.clicked() {
        if piloting {
            sc::stop_pilot(app, intents);
        } else if let Some(id) = candidate {
            sc::start_pilot(app, scene, id);
        }
    }
}

/// The transform a gizmo drag shows.
fn dragged(drag: &GizmoDrag) -> Transform {
    let mut t = drag.start;
    if let Some(v) = t.translation.get_mut(drag.axis) {
        *v += f64::from(drag.moved / drag.points_per_metre);
    }
    t
}

fn distance_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let len2 = ab.length_sq();
    if len2 <= f32::EPSILON {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

/// Frames a point and a radius in the Scene Editor's view.
fn frame(app: &mut SolveApp, centre: [f64; 3], radius: f64) {
    let r = radius.max(0.25);
    app.game_ws.camera.frame([centre[0] - r, centre[1] - r, centre[2] - r], [centre[0] + r, centre[1] + r, centre[2] + r]);
}

fn preset(app: &mut SolveApp, p: ViewPreset) {
    app.game_ws.camera.look_along(p.look_direction());
}

// ---- drawing ----

/// A placeholder mesh for a collider with no baked model: its own shape, so a scene built before
/// its designs are baked still shows where things are.
fn collider_mesh(shapes: &mut HashMap<String, Arc<gr::RenderMesh>>, shape: &solidcraft_game_core::ColliderShape) -> Option<Arc<gr::RenderMesh>> {
    use solidcraft_game_core::ColliderShape as S;
    let key = match shape {
        S::Box { half_extents: h } => format!("box {:.4} {:.4} {:.4}", h[0], h[1], h[2]),
        S::Sphere { radius } => format!("sphere {radius:.4}"),
        S::Capsule { half_height, radius } => format!("capsule {half_height:.4} {radius:.4}"),
        S::FromCad => return None,
    };
    if let Some(m) = shapes.get(&key) {
        return Some(m.clone());
    }
    let clampf = |v: f64| (v as f32).clamp(0.001, 1.0e4);
    let mesh = match shape {
        S::Box { half_extents: h } => gr::RenderMesh::cuboid(h.map(clampf)),
        S::Sphere { radius } => gr::RenderMesh::sphere(clampf(*radius), 24, 12),
        S::Capsule { half_height, radius } => gr::RenderMesh::cuboid([clampf(*radius), clampf(*radius), clampf(*half_height + *radius)]),
        S::FromCad => return None,
    };
    if shapes.len() >= MAX_SHAPES {
        shapes.clear();
    }
    let mesh = Arc::new(mesh);
    shapes.insert(key, mesh.clone());
    Some(mesh)
}

/// Keeps the renderer's assets in step with the game's baked models.
fn refresh_assets(app: &mut SolveApp) {
    let Some(g) = app.session.game() else { return };
    let key = (g.session_id().to_owned(), g.assets_revision);
    if key == app.game_ws.assets_key {
        return;
    }
    let mut assets = gr::SceneAssets::new();
    let mut failed = Vec::new();
    for (design, model) in &g.baked {
        if let Err(e) = assets.add_model(design, model) {
            failed.push(format!("{design}: {e}"));
        }
    }
    app.game_ws.assets = assets;
    app.game_ws.assets_key = key;
    if let Some(first) = failed.into_iter().next() {
        app.game_ws.message = Some(first);
    }
}

/// The frame a scene makes: its baked models, a placeholder for each collider whose object has
/// none, its lights and cameras, the selection tinted.
fn render_scene(app: &mut SolveApp, scene: &Scene, selection: &[ObjectId], time: f32) -> gr::RenderScene {
    refresh_assets(app);
    let (mut out, _warnings) = gr::build_render_scene(scene, &app.game_ws.assets, time);
    let drawn: std::collections::HashSet<ObjectId> = out.instances.iter().filter_map(|i| i.object).collect();
    let worlds = gr::world_transforms(scene);
    for (i, o) in scene.objects.iter().enumerate() {
        if drawn.contains(&o.id) {
            continue;
        }
        let Some(Some(w)) = worlds.get(i) else { continue };
        for c in &o.components {
            if let Component::Collider(collider) = c
                && let Some(mesh) = collider_mesh(&mut app.game_ws.shapes, &collider.shape)
            {
                let mut instance = gr::DrawInstance::new(mesh, app.game_ws.material.clone(), w.to_matrix());
                instance.object = Some(o.id);
                out.instances.push(instance);
            }
        }
    }
    let accent = solidcraft_theme::Tokens::get().accent;
    let tint = [f32::from(accent.r()) / 255.0 * 1.4, f32::from(accent.g()) / 255.0 * 1.4, f32::from(accent.b()) / 255.0 * 1.4, 1.0];
    for instance in &mut out.instances {
        if instance.object.is_some_and(|id| selection.contains(&id)) {
            instance.tint = tint;
        }
    }
    if out.lights.is_empty() {
        out.environment.ambient_sky = [0.5, 0.5, 0.55];
        out.environment.ambient_ground = [0.25, 0.25, 0.28];
    }
    out
}

/// Draws `render` into the view's texture and shows it in `rect`. Without a GPU (tests, a
/// window whose device was lost) the view shows its background.
fn paint_render(app: &mut SolveApp, ui: &Ui, rect: Rect, slot: &'static str, render: &gr::RenderScene) {
    let t = solidcraft_theme::Tokens::get();
    ui.painter().rect_filled(rect, 0.0, t.viewport_middle.unwrap_or(t.panel));
    let ppp = ui.ctx().pixels_per_point();
    let size = [((rect.width() * ppp) as u32).clamp(1, MAX_SIDE), ((rect.height() * ppp) as u32).clamp(1, MAX_SIDE)];
    let Some(gpu) = app.game_ws.gpu.as_mut() else { return };
    let device = &gpu.rs.device;
    let queue = &gpu.rs.queue;
    let wanted = gpu.slots.get(slot).is_none_or(|s| s.size != size);
    if wanted {
        let texture = device.create_texture(&egui_wgpu::wgpu::TextureDescriptor {
            label: Some("game view"),
            size: egui_wgpu::wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: egui_wgpu::wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: egui_wgpu::wgpu::TextureUsages::RENDER_ATTACHMENT | egui_wgpu::wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&egui_wgpu::wgpu::TextureViewDescriptor::default());
        let mut renderer = gpu.rs.renderer.write();
        let id = match gpu.slots.remove(slot) {
            Some(old) => {
                renderer.update_egui_texture_from_wgpu_texture(device, &view, egui_wgpu::wgpu::FilterMode::Linear, old.id);
                old.id
            }
            None => renderer.register_native_texture(device, &view, egui_wgpu::wgpu::FilterMode::Linear),
        };
        drop(renderer);
        gpu.slots.insert(slot, Slot { texture, view, id, size });
    }
    let Some(s) = gpu.slots.get(slot) else { return };
    let mut encoder = device.create_command_encoder(&egui_wgpu::wgpu::CommandEncoderDescriptor { label: Some("game view") });
    let target = gr::Target { view: &s.view, format: FORMAT, width: size[0], height: size[1] };
    match gpu.renderer.render(device, queue, &mut encoder, target, render) {
        Ok(stats) => {
            queue.submit([encoder.finish()]);
            if slot == "game"
                && let Some(run) = app.game_ws.run.as_mut()
            {
                run.stats.draw_calls = stats.draw_calls;
                run.stats.triangles = stats.triangles_drawn;
            }
            let id = s.id;
            ui.painter().image(id, rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        }
        Err(e) => app.game_ws.message = Some(e.to_string()),
    }
}

// ---- the GameObject Editor ----

/// What the GameObject Editor edits: the open prefab's objects, else the scene.
fn object_target(session: &GameSession) -> Target {
    match &session.open_prefab {
        Some(p) => Target::Prefab(p.clone()),
        None => scene_target(session),
    }
}

fn target_scene(session: &GameSession, target: &Target) -> Option<Scene> {
    match target {
        Target::Scene(name) => session.game.scene(name).cloned(),
        Target::Prefab(name) => session.game.prefab(name).map(|p| Scene { name: p.name.clone(), objects: p.objects.clone(), ..Scene::default() }),
    }
}

fn object_view(app: &mut SolveApp, ui: &mut Ui) {
    let rect = ui.available_rect_before_wrap();
    ui.allocate_rect(rect, Sense::hover());
    let Some(session) = game(app).cloned() else { return };
    let target = object_target(&session);
    let Some(scene) = target_scene(&session, &target) else { return };
    let selection: Vec<ObjectId> = session.selection.objects.iter().filter(|o| o.target == target).map(|o| o.id).collect();
    let (left, middle, _) = columns(rect, SIDE_WIDTH, 0.0);
    let middle = Rect::from_min_max(middle.min, rect.max);
    let mut intents = Vec::new();
    in_rect(ui, left, |ui| {
        ui.label(egui::RichText::new(tr!(app, "ui.game.prefabs")).strong());
        let open = session.open_prefab.clone();
        let mut chosen = None;
        let scene_label = tr!(app, "ui.game.scene_objects");
        if ui_kit::text_button(ui, scene_label, open.is_some()).clicked() {
            chosen = Some(None);
        }
        for p in &session.game.prefabs {
            let here = open.as_deref() == Some(p.name.as_str());
            let r = ui_kit::text_button(ui, &p.name, !here);
            crate::scenario::publish_target(&format!("game.prefab.{}", p.name), r.rect);
            if r.clicked() {
                chosen = Some(Some(p.name.clone()));
            }
        }
        if let Some(prefab) = chosen {
            run(app, "game.prefab.open", json!({"prefab": prefab}));
        }
        ui.separator();
        let mut state = std::mem::take(&mut app.game_ws.object_hierarchy);
        intents.extend(Hierarchy::new(&scene, &selection).show(ui, &mut state));
        app.game_ws.object_hierarchy = state;
    });
    ui.scope_builder(egui::UiBuilder::new().max_rect(middle), |ui| {
        let labels = [tr!(app, "ui.game.components"), tr!(app, "ui.game.logic_graph"), tr!(app, "ui.game.script")];
        let pages = [ObjectPage::Components, ObjectPage::Graph, ObjectPage::Script];
        let mut selected = pages.iter().position(|p| *p == app.game_ws.object_page).unwrap_or(0);
        let targets = ["game.object.page.components", "game.object.page.graph", "game.object.page.script"];
        if ui_kit::segmented(ui, &mut selected, &labels, ui_kit::Segments { targets: &targets, intrinsic: true, ..Default::default() }) {
            app.game_ws.object_page = pages.get(selected).copied().unwrap_or_default();
        }
        let active = selection.last().and_then(|id| scene.get(*id)).cloned();
        let body = ui.available_rect_before_wrap();
        match app.game_ws.object_page {
            ObjectPage::Components => {
                let (view_rect, inspector_rect) = (
                    Rect::from_min_max(body.min, Pos2::new(body.center().x - 3.0, body.bottom())),
                    Rect::from_min_max(Pos2::new(body.center().x + 3.0, body.top()), body.max),
                );
                // A turntable of what is edited, from a camera of its own.
                let mut render = render_scene(app, &scene, &selection, 0.0);
                let bounds = bounds_of(&scene);
                let mut cam = SceneCamera { pivot: bounds.0, distance: (bounds.1 * 3.0).max(2.0), ..SceneCamera::default() };
                cam.yaw = -0.6 + ui.input(|i| i.time) * 0.2 % std::f64::consts::TAU;
                render.cameras = vec![editor_camera(&cam, &app.game_ws.camera_settings)];
                paint_render(app, ui, view_rect, "object", &render);
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
                in_rect(ui, inspector_rect, |ui| {
                    let mut state = std::mem::take(&mut app.game_ws.object_inspector);
                    intents.extend(Inspector::new(active.as_ref(), &app.game_ws.config).show(ui, &mut state));
                    app.game_ws.object_inspector = state;
                });
            }
            ObjectPage::Graph => graph_page(app, ui, body, active.as_ref()),
            ObjectPage::Script => script_page(app, ui, body, active.as_ref()),
        }
    });
    apply_intents(app, intents, &target, &selection, &scene);
}

/// The centre of the scene's objects and how far they spread, metres.
fn bounds_of(scene: &Scene) -> ([f64; 3], f64) {
    let worlds = gr::world_transforms(scene);
    let points: Vec<[f64; 3]> = worlds.iter().flatten().map(|w| w.translation).collect();
    if points.is_empty() {
        return ([0.0; 3], 1.0);
    }
    let n = points.len() as f64;
    let c = [0, 1, 2].map(|k| points.iter().map(|p| p[k]).sum::<f64>() / n);
    let r = points
        .iter()
        .map(|p| {
            let d = [p[0] - c[0], p[1] - c[1], p[2] - c[2]];
            (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
        })
        .fold(0.5, f64::max);
    (c, r)
}

/// The graph files of the game, the one the object's behaviour names first.
fn graph_files(app: &SolveApp, active: Option<&GameObject>) -> Vec<String> {
    let mut files: Vec<String> =
        app.session.game().map(|g| g.files.keys().filter(|p| p.starts_with("graphs/")).cloned().collect()).unwrap_or_default();
    if let Some(o) = active {
        for c in &o.components {
            if let Component::Behaviour(b) = c
                && let BehaviourSource::Graph { graph } = &b.source
            {
                let path = solidcraft_game_logic::graph_path(solidcraft_game_logic::graph_name(graph));
                files.retain(|f| *f != path);
                files.insert(0, path);
            }
        }
    }
    files
}

fn script_files(app: &SolveApp, active: Option<&GameObject>) -> Vec<String> {
    let mut files: Vec<String> =
        app.session.game().map(|g| g.files.keys().filter(|p| p.starts_with("scripts/") && p.ends_with(".ts")).cloned().collect()).unwrap_or_default();
    if let Some(o) = active {
        for c in &o.components {
            if let Component::Behaviour(b) = c
                && let BehaviourSource::Script { language: ScriptLanguage::TypeScript, entry } = &b.source
            {
                let path = if entry.starts_with("scripts/") { entry.clone() } else { format!("scripts/{}", entry.trim_end_matches(".ts")) + ".ts" };
                files.retain(|f| *f != path);
                files.insert(0, path);
            }
        }
    }
    files
}

fn file_picker(app: &mut SolveApp, ui: &mut Ui, files: &[String], current: &str, new_label: &str, new_path: &str) -> Option<String> {
    let mut chosen = None;
    ui.horizontal_wrapped(|ui| {
        for f in files {
            if ui_kit::text_button(ui, f, f != current).clicked() {
                chosen = Some(f.clone());
            }
        }
        if !files.iter().any(|f| f == new_path) && ui_kit::text_button(ui, new_label, true).clicked() {
            chosen = Some(new_path.to_owned());
        }
    });
    let _ = app;
    chosen
}

fn graph_page(app: &mut SolveApp, ui: &mut Ui, body: Rect, active: Option<&GameObject>) {
    let files = graph_files(app, active);
    if app.game_ws.graph_file.is_empty() || !files.contains(&app.game_ws.graph_file) {
        app.game_ws.graph_file = files.first().cloned().unwrap_or_default();
    }
    let current = app.game_ws.graph_file.clone();
    if let Some(f) = file_picker(app, ui, &files, &current, tr!(app, "ui.game.new_graph"), "graphs/new_graph.json") {
        if !files.contains(&f) {
            let text = json!({"format": "solidcraft-logic/1", "name": "new_graph", "nodes": [], "links": [], "variables": []}).to_string();
            run(app, "game.file.write", json!({"path": f, "text": text}));
        }
        app.game_ws.graph_file = f;
    }
    let path = app.game_ws.graph_file.clone();
    let Some(text) = app.session.game().and_then(|g| g.files.get(&path).cloned()) else {
        ui.label(tr!(app, "ui.game.no_graph"));
        return;
    };
    let library =
        app.game_ws.library.get_or_insert_with(|| NodeLibrary::from_logic_json(&solidcraft_game_logic::library_json()).unwrap_or_default()).clone();
    let value: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let mut doc = GraphDoc::from_logic_json(&value).unwrap_or_default();
    doc.name = path.clone();
    let rect = Rect::from_min_max(ui.available_rect_before_wrap().min, body.max);
    let mut intents = Vec::new();
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
        let mut state = std::mem::take(&mut app.game_ws.graph);
        intents = GraphCanvas::new(&library, &doc).show(ui, &mut state);
        app.game_ws.graph = state;
    });
    if intents.is_empty() {
        return;
    }
    let mut value = value;
    for intent in intents {
        apply_graph_intent(&mut value, &intent);
    }
    if let Ok(text) = serde_json::to_string_pretty(&value) {
        run(app, "game.file.write", json!({"path": path, "text": text}));
    }
}

/// Applies a Logic Graph canvas intent to the graph's file (`{"nodes", "links"}`).
pub fn apply_graph_intent(graph: &mut Value, intent: &EditorIntent) {
    if !graph.is_object() {
        *graph = json!({"format": "solidcraft-logic/1", "name": "", "nodes": [], "links": [], "variables": []});
    }
    let pin = |p: &solidcraft_game_editor::PinRef| json!({"node": p.node, "pin": p.pin});
    let same_link = |l: &Value, from: &Value, to: &Value| l.get("from") == Some(from) && l.get("to") == Some(to);
    match intent {
        EditorIntent::AddNode { kind, position, .. } => {
            let nodes = graph["nodes"].as_array().cloned().unwrap_or_default();
            let id = nodes.iter().filter_map(|n| n["id"].as_u64()).max().unwrap_or(0) + 1;
            if let Some(list) = graph["nodes"].as_array_mut() {
                list.push(json!({"id": id, "kind": kind, "position": position}));
            } else {
                graph["nodes"] = json!([{"id": id, "kind": kind, "position": position}]);
            }
        }
        EditorIntent::MoveNodes { nodes, delta, .. } => {
            if let Some(list) = graph["nodes"].as_array_mut() {
                for n in list.iter_mut() {
                    if n["id"].as_u64().is_some_and(|id| nodes.iter().any(|m| u64::from(*m) == id)) {
                        let x = n["position"][0].as_f64().unwrap_or(0.0) + f64::from(delta[0]);
                        let y = n["position"][1].as_f64().unwrap_or(0.0) + f64::from(delta[1]);
                        n["position"] = json!([x, y]);
                    }
                }
            }
        }
        EditorIntent::DeleteNodes { nodes, .. } => {
            let gone = |v: &Value| v.as_u64().is_some_and(|id| nodes.iter().any(|m| u64::from(*m) == id));
            if let Some(list) = graph["nodes"].as_array_mut() {
                list.retain(|n| !gone(&n["id"]));
            }
            if let Some(list) = graph["links"].as_array_mut() {
                list.retain(|l| !gone(&l["from"]["node"]) && !gone(&l["to"]["node"]));
            }
        }
        EditorIntent::Connect { from, to, replaces, .. } => {
            let (from, to) = (pin(from), pin(to));
            if let Some(list) = graph["links"].as_array_mut() {
                for r in replaces {
                    let (rf, rt) = (pin(&r.from), pin(&r.to));
                    list.retain(|l| !same_link(l, &rf, &rt));
                }
                if !list.iter().any(|l| same_link(l, &from, &to)) {
                    list.push(json!({"from": from, "to": to}));
                }
            } else {
                graph["links"] = json!([{"from": from, "to": to}]);
            }
        }
        EditorIntent::Disconnect { link, .. } => {
            let (from, to) = (pin(&link.from), pin(&link.to));
            if let Some(list) = graph["links"].as_array_mut() {
                list.retain(|l| !same_link(l, &from, &to));
            }
        }
        _ => {}
    }
}

fn script_page(app: &mut SolveApp, ui: &mut Ui, body: Rect, active: Option<&GameObject>) {
    let files = script_files(app, active);
    let current = app.game_ws.script.path.clone();
    let mut pick = file_picker(app, ui, &files, &current, tr!(app, "ui.game.new_script"), "scripts/new_behaviour.ts");
    if current.is_empty() || (!files.contains(&current) && pick.is_none()) {
        pick = pick.or_else(|| files.first().cloned());
    }
    if let Some(path) = pick {
        let text = app.session.game().and_then(|g| g.files.get(&path).cloned());
        let text = match text {
            Some(t) => t,
            None => {
                let starter =
                    "// A behaviour: export the hooks you need (see the API beside).\nexport function onStep(self: Self, dt: number) {\n}\n";
                run(app, "game.file.write", json!({"path": path, "text": starter}));
                starter.to_owned()
            }
        };
        app.game_ws.script.path = String::new();
        app.game_ws.script.load(&path, &text);
    } else if let Some(text) = app.session.game().and_then(|g| g.files.get(&app.game_ws.script.path).cloned()) {
        // Another window saved it: follow unless this one has unsaved changes.
        if text != app.game_ws.script.saved {
            let path = app.game_ws.script.path.clone();
            app.game_ws.script.load(&path, &text);
        }
    }
    if app.game_ws.script.path.is_empty() {
        ui.label(tr!(app, "ui.game.no_script"));
        return;
    }
    let rect = Rect::from_min_max(ui.available_rect_before_wrap().min, body.max);
    let mut saved = None;
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
        let mut state = std::mem::take(&mut app.game_ws.script);
        saved = ScriptEditor::new(solidcraft_game_script::GAME_D_TS).show(ui, &mut state);
        app.game_ws.script = state;
    });
    if let Some(text) = saved {
        let path = app.game_ws.script.path.clone();
        run(app, "game.file.write", json!({"path": path, "text": text}));
    }
}

// ---- the Game View ----

fn play_status(app: &SolveApp) -> PlayStatus {
    let Some(session) = game(app) else { return PlayStatus::default() };
    let state = match session.play.mode {
        PlayMode::Editing => PlayState::Stopped,
        PlayMode::Playing => PlayState::Playing,
        PlayMode::Paused => PlayState::Paused,
    };
    let (game_time, step, stats) = app.game_ws.run.as_ref().map_or((0.0, 0, FrameStats::default()), |r| (r.world.time, r.world.frame, r.stats));
    PlayStatus { state, time_scale: session.play.time_scale, game_time, step, stats }
}

fn game_view(app: &mut SolveApp, ui: &mut Ui) {
    let status = play_status(app);
    let mut intents = Vec::new();
    let mut toolbar = std::mem::take(&mut app.game_ws.toolbar);
    intents.extend(GameViewToolbar::new(&status).show(ui, &mut toolbar));
    app.game_ws.toolbar = toolbar;
    let rect = ui.available_rect_before_wrap();
    let response = ui.allocate_rect(rect, Sense::click());
    crate::scenario::publish_rect("game.game_view", rect);
    let Some(session) = game(app).cloned() else { return };
    let scene = match app.game_ws.run.as_ref() {
        Some(r) => r.world.scene.clone(),
        None => session.game.scene(&session.active_scene).cloned().unwrap_or_default(),
    };
    let time = app.game_ws.run.as_ref().map_or(0.0, |r| r.world.time as f32);
    let mut render = render_scene(app, &scene, &[], time);
    if render.cameras.is_empty() {
        render.cameras = vec![editor_camera(&app.game_ws.camera, &app.game_ws.camera_settings)];
    }
    paint_render(app, ui, rect, "game", &render);
    if let Some(run) = app.game_ws.run.as_ref()
        && let Some(e) = run.errors.last()
    {
        let t = solidcraft_theme::Tokens::get();
        ui.painter().text(rect.left_bottom() + Vec2::new(8.0, -8.0), egui::Align2::LEFT_BOTTOM, e, egui::FontId::monospace(12.0), t.error);
    }
    // Keys reach the game as `key:<name>` while the pointer is over the view, and the pointer as
    // 0..1 of the view from its top left (mouse look, edge scrolling).
    if response.hovered()
        && let Some(run) = app.game_ws.run.as_mut()
    {
        if let Some(p) = response.hover_pos() {
            let x = f64::from((p.x - rect.left()) / rect.width().max(1.0));
            let y = f64::from((p.y - rect.top()) / rect.height().max(1.0));
            run.world.input.pointer = [x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)];
        }
        ui.input(|i| {
            for event in &i.events {
                if let egui::Event::Key { key, pressed, repeat: false, .. } = event {
                    let binding = format!("key:{}", key.name());
                    if *pressed { run.world.input.press(&binding) } else { run.world.input.release(&binding) }
                }
            }
        });
    }
    apply_intents(app, intents, &scene_target(&session), &[], &scene);
}

fn new_run(app: &SolveApp, session: &GameSession) -> Result<GameRun, String> {
    let world = World::new(session.game.clone(), Some(&session.active_scene)).map_err(|e| e.to_string())?;
    let mut scripts = solidcraft_game_script::ScriptSystem::new(solidcraft_game_script::BehaviourRegistry::new());
    let mut logic = solidcraft_game_logic::LogicSystem::new(0);
    let mut errors = Vec::new();
    if let Some(g) = app.session.game() {
        for (path, text) in &g.files {
            if path.starts_with("scripts/") && path.ends_with(".ts") {
                scripts.add_script(path, text);
            } else if path.starts_with("graphs/")
                && let Err(e) = logic.add_graph_json(path, text)
            {
                errors.push(format!("{path}: {}", e.iter().map(ToString::to_string).collect::<Vec<_>>().join("; ")));
            }
        }
    }
    Ok(GameRun {
        generation: session.play.generation,
        world,
        scripts,
        logic,
        rigs: solidcraft_game_core::CameraRigs::new(),
        steps_done: 0,
        errors,
        stats: FrameStats::default(),
    })
}

/// Runs the game as the session's play state says: a fresh world at each Play, real time while
/// playing, the steps asked for while paused, nothing while editing.
fn advance(app: &mut SolveApp, ctx: &egui::Context) {
    let now = ctx.input(|i| i.time);
    let elapsed = app.game_ws.last_time.map_or(0.0, |t| (now - t).clamp(0.0, LONGEST_FRAME));
    app.game_ws.last_time = Some(now);
    let Some(session) = game(app).cloned() else { return };
    if session.play.mode == PlayMode::Editing {
        app.game_ws.run = None;
        return;
    }
    if app.game_ws.run.as_ref().is_none_or(|r| r.generation != session.play.generation) {
        match new_run(app, &session) {
            Ok(run) => app.game_ws.run = Some(run),
            Err(e) => {
                app.game_ws.message = Some(e);
                app.game_ws.run = None;
                return;
            }
        }
    }
    let Some(run) = app.game_ws.run.as_mut() else { return };
    let started = web_time::Instant::now();
    let fixed = run.world.scene.settings.fixed_dt.clamp(1e-4, 0.1);
    let result = {
        let mut systems: [&mut dyn System; 3] = [&mut run.scripts, &mut run.logic, &mut run.rigs];
        match session.play.mode {
            PlayMode::Playing => run.world.advance(&mut systems, elapsed * session.play.time_scale).map(|_| ()),
            PlayMode::Paused => {
                let mut r = Ok(());
                while run.steps_done < session.play.steps_requested && r.is_ok() {
                    r = run.world.step(&mut systems, fixed);
                    run.steps_done += 1;
                }
                r
            }
            PlayMode::Editing => Ok(()),
        }
    };
    if session.play.mode == PlayMode::Playing {
        run.steps_done = session.play.steps_requested;
    }
    if let Err(e) = result {
        run.errors.push(e.to_string());
    }
    for e in run.scripts.errors().iter().map(|e| e.to_string()).chain(run.logic.errors().iter().map(|e| format!("{}: {:?}", e.graph, e.error))) {
        if !run.errors.contains(&e) && run.errors.len() < 64 {
            run.errors.push(e);
        }
    }
    run.stats.step_ms = started.elapsed().as_secs_f32() * 1000.0;
    run.stats.frame_ms = (elapsed * 1000.0) as f32;
    run.stats.fps = if elapsed > 0.0 { (1.0 / elapsed) as f32 } else { 0.0 };
    run.stats.objects = run.world.scene.objects.len() as u32;
    if session.play.mode == PlayMode::Playing {
        ctx.request_repaint();
    }
}

// ---- intents ----

fn selected_after(current: &[ObjectId], ids: &[ObjectId], mode: SelectMode) -> Vec<ObjectId> {
    match mode {
        SelectMode::Replace => ids.to_vec(),
        SelectMode::Add => {
            let mut out = current.to_vec();
            out.retain(|id| !ids.contains(id));
            out.extend_from_slice(ids);
            out
        }
        SelectMode::Toggle => {
            let mut out = current.to_vec();
            for id in ids {
                if let Some(i) = out.iter().position(|x| x == id) {
                    out.remove(i);
                } else {
                    out.push(*id);
                }
            }
            out
        }
    }
}

fn target_param(target: &Target) -> Value {
    match target {
        Target::Scene(s) => json!({"scene": s}),
        Target::Prefab(p) => json!({"prefab": p}),
    }
}

/// Turns the panels' intents into `game.*` commands.
fn apply_intents(app: &mut SolveApp, intents: Vec<EditorIntent>, target: &Target, selection: &[ObjectId], scene: &Scene) {
    for intent in intents {
        let t = target.clone();
        match intent {
            EditorIntent::Select { ids, mode } => {
                let ids: Vec<u64> = selected_after(selection, &ids, mode).into_iter().map(|id| id.0).collect();
                run(app, "game.select", json!({"ids": ids, "target": target_param(target)}));
            }
            EditorIntent::Reparent { child, parent } => edit(app, EditOp::SetParent { target: t, id: child, parent }),
            EditorIntent::Rename { id, name } => edit(app, EditOp::SetName { target: t, id, name }),
            EditorIntent::CreateObject { parent } => {
                run(app, "game.object.add", json!({"parent": parent.map(|p| p.0), "target": target_param(target)}));
            }
            EditorIntent::Duplicate { id } => {
                run(app, "game.object.duplicate", json!({"id": id.0, "target": target_param(target)}));
            }
            EditorIntent::Delete { ids } => {
                let ops = ids.into_iter().map(|id| EditOp::RemoveObject { target: t.clone(), id }).collect();
                edit(app, EditOp::Batch { label: "Delete".into(), ops });
            }
            EditorIntent::SetActive { id, active } => edit(app, EditOp::SetActive { target: t, id, active }),
            EditorIntent::Focus { id } => {
                let worlds = gr::world_transforms(scene);
                if let Some(Some(w)) = scene.objects.iter().position(|o| o.id == id).and_then(|i| worlds.get(i)) {
                    frame(app, w.translation, 1.0);
                }
            }
            EditorIntent::FrameSelection => {
                let worlds = gr::world_transforms(scene);
                if let Some(Some(w)) = selection.last().and_then(|id| scene.objects.iter().position(|o| o.id == *id)).and_then(|i| worlds.get(i)) {
                    frame(app, w.translation, 1.0);
                } else {
                    let (c, r) = bounds_of(scene);
                    frame(app, c, r);
                }
            }
            EditorIntent::MakePrefab { id } => {
                run(app, "game.prefab.make", json!({"id": id.0}));
            }
            EditorIntent::SetTransform { id, transform } => edit(app, EditOp::SetTransform { target: t, id, transform }),
            EditorIntent::SetTags { id, tags } => edit(app, EditOp::SetTags { target: t, id, tags }),
            EditorIntent::SetComponent { id, index, component } => edit(app, EditOp::SetComponent { target: t, id, index, component }),
            EditorIntent::AddComponent { id, component } => edit(app, EditOp::AddComponent { target: t, id, index: None, component }),
            EditorIntent::RemoveComponent { id, index } => edit(app, EditOp::RemoveComponent { target: t, id, index }),
            EditorIntent::Play { action } => {
                let (cmd, params) = match action {
                    PlayAction::Play => ("game.play", json!({})),
                    PlayAction::Pause => ("game.pause", json!({})),
                    PlayAction::Resume => ("game.resume", json!({})),
                    PlayAction::Stop => ("game.stop", json!({})),
                    PlayAction::Step { steps } => ("game.step", json!({"steps": steps})),
                    PlayAction::SetTimeScale { scale } => ("game.time_scale", json!({"scale": scale})),
                };
                run(app, cmd, params);
            }
            EditorIntent::SetSceneCamera { settings } => crate::game_scene_camera::apply_settings(app, settings),
            EditorIntent::ViewPreset { preset: p } => preset(app, p),
            // Graph intents are applied where the canvas is drawn; the material panel and texture
            // picking are not hosted in this workspace yet.
            _ => {}
        }
    }
}

/// Bakes the open design for the game's display, under the path the game names it by.
pub fn bake_design(app: &mut SolveApp, design: &str) -> Result<(), String> {
    let options = solidcraft_game_build::BakeOptions::default();
    let baked = solidcraft_game_build::bake_session(&mut app.session, design, "", &options).map_err(|e| e.to_string())?;
    let model: BakedModel = baked.model;
    app.session.game_mut().ok_or("no game is open")?.add_baked(model)
}

/// The path `game.from_design` gives the open design in the game (`models/<file name>`).
fn design_path(app: &SolveApp) -> String {
    let file = app.session.path.as_deref().and_then(|p| std::path::Path::new(p).file_name()).map(|n| n.to_string_lossy().into_owned());
    format!("models/{}", file.unwrap_or_else(|| "design.sc".into()))
}

/// A game this window hosts that shows the open design and has no baked model of it yet gets
/// one, once per session: `game.from_design` from the ribbon, a script or an agent then shows
/// the design in every window.
fn auto_bake(app: &mut SolveApp) {
    let Some(g) = app.session.game() else { return };
    if !g.is_host() || app.game_ws.baked_for == g.session_id() {
        return;
    }
    app.game_ws.baked_for = g.session_id().to_owned();
    let design = design_path(app);
    let Some(g) = app.session.game() else { return };
    let shows = g
        .session()
        .game
        .scenes
        .iter()
        .flat_map(|s| s.objects.iter())
        .flat_map(|o| o.components.iter())
        .any(|c| matches!(c, Component::CadModel(m) if m.design == design));
    if shows
        && !g.baked.contains_key(&design)
        && let Err(e) = bake_design(app, &design)
    {
        app.game_ws.message = Some(e);
    }
}

#[cfg(test)]
#[path = "game_workspace_tests.rs"]
mod tests;
