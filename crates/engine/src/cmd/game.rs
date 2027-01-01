//! The game being edited next to the design (GameEngine.md): one shared `game_session::Session`
//! that the Scene Editor, the GameObject Editor and the Game View all show, in one window or in
//! several (desktop windows of one app, or browser windows of one origin).
//!
//! The engine keeps this window's [`Peer`] on a [`QueueTransport`], so the session stays `Send`
//! and `Sync`; the UI carries its frames to and from the real channel (a `BroadcastChannel` in the
//! browser) with [`Session::game_pump`]. Every change is a `game.*` command, so a script, the
//! control channel and MCP edit a game as the panels do; none of them opens a window or dialog
//! (`game.window.open` only asks the UI for one).
//!
//! Nothing here changes the design: the game is not part of its history or its file. It lives in
//! its own folder (`game.json` and its scripts, Logic Graphs and baked models).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;
use solidcraft_game_core::{
    BakedModel, Behaviour, BehaviourSource, BodyKind, CadModel, Camera, Collider, ColliderShape, Component, Game, GameObject, Light, LightKind,
    ObjectId, Prefab, RigidBody, Scene, ScriptLanguage, Transform,
};
use solidcraft_game_session::{
    EditOp, Launch, Peer, PlayControl, PlayMode, QueueTransport, Request, Selection, SessionEvent, Target, WindowId, WindowRole, valid_session_id,
};

use super::CommandSpec;
use crate::params::bad;
use crate::schema::game::{
    GameClosed, GameComponentRemoveParams, GameComponentSetParams, GameEditParams, GameEdited, GameFileWriteParams, GameFileWritten,
    GameFromDesignParams, GameJoinParams, GameNewParams, GameObjectAddParams, GameObjectAdded, GameObjectInfo, GameObjectMoveParams,
    GameObjectParams, GameOpenParams, GameOpened, GamePlayed, GamePrefabMakeParams, GamePrefabOpenParams, GameSaveParams, GameSaved, GameSceneParams,
    GameSelectParams, GameStateParams, GameStateReply, GameStepParams, GameTargetParam, GameTemplate, GameTimeScaleParams, GameWindow,
    GameWindowInfo, GameWindowOpenParams, GameWindowOpened, GameWorkspaceParams, GameWorkspaceShown,
};
use crate::schema::render_info::NoParams;
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

/// The most text files a game keeps open (scripts, graphs, materials).
pub const MAX_FILES: usize = 2048;
/// The largest text file a game keeps open, bytes.
pub const MAX_FILE_BYTES: usize = 4 << 20;
/// The most baked models a game keeps for display.
pub const MAX_BAKED: usize = 512;
/// How deep a game folder is read.
const MAX_DEPTH: usize = 6;

/// The game open in this window: its share of the session, and what the session does not carry.
pub struct GameWork {
    peer: Peer<QueueTransport>,
    /// The folder it was opened from or saved to (desktop).
    pub folder: Option<PathBuf>,
    /// Text files by path in the game's folder (`scripts/spin.ts`, `graphs/bounce.json`).
    pub files: BTreeMap<String, String>,
    /// Baked designs by the path objects name them by, for display.
    pub baked: BTreeMap<String, Arc<BakedModel>>,
    /// Whether the Game workspace is shown in place of the design's view.
    pub shown: bool,
    /// Windows asked for by `game.window.open`, for the UI to open.
    windows: Vec<WindowRole>,
    /// Counts changes to `files` and `baked` (the session counts its own).
    pub assets_revision: u64,
    /// The host's last refusal of one of this window's requests.
    pub last_refusal: Option<String>,
}

impl GameWork {
    fn new(peer: Peer<QueueTransport>) -> Self {
        GameWork {
            peer,
            folder: None,
            files: BTreeMap::new(),
            baked: BTreeMap::new(),
            shown: true,
            windows: Vec::new(),
            assets_revision: 0,
            last_refusal: None,
        }
    }

    /// The shared session as this window has it.
    pub fn session(&self) -> &solidcraft_game_session::Session {
        self.peer.session()
    }

    pub fn session_id(&self) -> &str {
        self.peer.session_id()
    }

    pub fn window(&self) -> WindowId {
        self.peer.window()
    }

    pub fn role(&self) -> WindowRole {
        self.peer.role()
    }

    pub fn is_host(&self) -> bool {
        self.peer.is_host()
    }

    pub fn is_synced(&self) -> bool {
        self.peer.is_synced()
    }

    /// The Game View's frame stats each window reported.
    pub fn stats(&self) -> &BTreeMap<WindowId, solidcraft_game_session::GameViewStats> {
        self.peer.stats()
    }

    /// A Game View shares its frame stats with the other windows.
    pub fn report_stats(&mut self, stats: solidcraft_game_session::GameViewStats) {
        self.peer.report_stats(stats);
    }

    /// The windows `game.window.open` asked for since the last call.
    pub fn take_window_requests(&mut self) -> Vec<WindowRole> {
        std::mem::take(&mut self.windows)
    }

    /// Keeps a baked design for display (the window bakes it: the engine cannot).
    pub fn add_baked(&mut self, model: BakedModel) -> std::result::Result<(), String> {
        model.validate().map_err(|e| e.to_string())?;
        if self.baked.len() >= MAX_BAKED && !self.baked.contains_key(&model.design) {
            return Err(format!("a game keeps at most {MAX_BAKED} baked models open"));
        }
        self.baked.insert(model.design.clone(), Arc::new(model));
        self.assets_revision += 1;
        Ok(())
    }

    fn request(&mut self, cmd: &str, request: Request) -> Result<u64> {
        self.peer.request(request).map_err(|e| bad(cmd, e.to_string()))
    }

    fn edited(&mut self, cmd: &str, request: Request) -> Result<Value> {
        let id = self.request(cmd, request)?;
        let s = self.peer.session();
        typed(cmd, GameEdited { request: id, seq: s.seq, can_undo: s.can_undo(), can_redo: s.can_redo() })
    }
}

impl Session {
    /// The game open in this window, if any.
    pub fn game(&self) -> Option<&GameWork> {
        self.game.as_deref()
    }

    pub fn game_mut(&mut self) -> Option<&mut GameWork> {
        self.game.as_deref_mut()
    }

    /// Carries the game session's frames: `incoming` from the other windows in, then polls, and
    /// returns the frames to send to them and what happened. Call once per UI frame; with no
    /// game, nothing happens.
    pub fn game_pump(&mut self, incoming: Vec<String>) -> (Vec<String>, Vec<SessionEvent>) {
        let Some(game) = self.game.as_deref_mut() else { return (Vec::new(), Vec::new()) };
        for frame in incoming {
            game.peer.transport_mut().push_incoming(frame);
        }
        let events = game.peer.poll();
        for e in &events {
            if let SessionEvent::Rejected { reason, .. } = e {
                game.last_refusal = Some(reason.clone());
            }
        }
        (game.peer.transport_mut().take_outgoing(), events)
    }
}

const NEW: &str = "game.new";
const OPEN: &str = "game.open";
const FROM_DESIGN: &str = "game.from_design";
const JOIN: &str = "game.join";
const SAVE: &str = "game.save";
const CLOSE: &str = "game.close";
const STATE: &str = "game.state";
const WORKSPACE: &str = "game.workspace";
const OBJECT_ADD: &str = "game.object.add";
const OBJECT_REMOVE: &str = "game.object.remove";
const OBJECT_DUPLICATE: &str = "game.object.duplicate";
const OBJECT_MOVE: &str = "game.object.move";
const COMPONENT_SET: &str = "game.component.set";
const COMPONENT_REMOVE: &str = "game.component.remove";
const EDIT: &str = "game.edit";
const SELECT: &str = "game.select";
const UNDO: &str = "game.undo";
const REDO: &str = "game.redo";
const PLAY: &str = "game.play";
const PAUSE: &str = "game.pause";
const RESUME: &str = "game.resume";
const STOP: &str = "game.stop";
const STEP: &str = "game.step";
const TIME_SCALE: &str = "game.time_scale";
const WINDOW_OPEN: &str = "game.window.open";
const PREFAB_OPEN: &str = "game.prefab.open";
const PREFAB_MAKE: &str = "game.prefab.make";
const SCENE_ACTIVATE: &str = "game.scene.activate";
const FILE_WRITE: &str = "game.file.write";

const NEW_CONTRACT: TypedContract<GameNewParams> = TypedContract::new();
const OPEN_CONTRACT: TypedContract<GameOpenParams> = TypedContract::new();
const FROM_DESIGN_CONTRACT: TypedContract<GameFromDesignParams> = TypedContract::new();
const JOIN_CONTRACT: TypedContract<GameJoinParams> = TypedContract::new();
const SAVE_CONTRACT: TypedContract<GameSaveParams> = TypedContract::new();
const NONE_CONTRACT: TypedContract<NoParams> = TypedContract::new();
const STATE_CONTRACT: TypedContract<GameStateParams> = TypedContract::new();
const WORKSPACE_CONTRACT: TypedContract<GameWorkspaceParams> = TypedContract::new();
const OBJECT_ADD_CONTRACT: TypedContract<GameObjectAddParams> = TypedContract::new();
const OBJECT_CONTRACT: TypedContract<GameObjectParams> = TypedContract::new();
const OBJECT_MOVE_CONTRACT: TypedContract<GameObjectMoveParams> = TypedContract::new();
const COMPONENT_SET_CONTRACT: TypedContract<GameComponentSetParams> = TypedContract::new();
const COMPONENT_REMOVE_CONTRACT: TypedContract<GameComponentRemoveParams> = TypedContract::new();
const EDIT_CONTRACT: TypedContract<GameEditParams> = TypedContract::new();
const SELECT_CONTRACT: TypedContract<GameSelectParams> = TypedContract::new();
const STEP_CONTRACT: TypedContract<GameStepParams> = TypedContract::new();
const TIME_SCALE_CONTRACT: TypedContract<GameTimeScaleParams> = TypedContract::new();
const WINDOW_OPEN_CONTRACT: TypedContract<GameWindowOpenParams> = TypedContract::new();
const PREFAB_OPEN_CONTRACT: TypedContract<GamePrefabOpenParams> = TypedContract::new();
const PREFAB_MAKE_CONTRACT: TypedContract<GamePrefabMakeParams> = TypedContract::new();
const SCENE_CONTRACT: TypedContract<GameSceneParams> = TypedContract::new();
const FILE_WRITE_CONTRACT: TypedContract<GameFileWriteParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new(NEW, "New Game", crate::checked!("game.new", new))
        .icon("play")
        .noundo()
        .contract(&NEW_CONTRACT)
        .output(output_schema_for::<GameOpened>)
        .params(
            "name?: text; template?: \"empty\" (a camera and a light) | \"starter\" (a floor, a block a TypeScript behaviour spins, a ball a Logic Graph \
             turns); session?: id → session, window, host, name, scenes, prefabs, active_scene, objects, files, folder. Starts a game in the Game \
             workspace, hosted by this window; other windows join it by its session id",
        ),
    CommandSpec::new(OPEN, "Open Game", crate::checked!("game.open", open))
        .icon("open")
        .noundo()
        .contract(&OPEN_CONTRACT)
        .output(output_schema_for::<GameOpened>)
        .params(
            "path?: a game folder or its game.json | json?: game.json's text, with files?: {path: text}; session?: id → as game.new. Reads \
             the game, its scripts, Logic Graphs and baked models",
        ),
    CommandSpec::new(FROM_DESIGN, "New Game from Design", crate::checked!("game.from_design", from_design))
        .icon("play")
        .noundo()
        .contract(&FROM_DESIGN_CONTRACT)
        .output(output_schema_for::<GameOpened>)
        .params(
            "name?: text; design?: the design's path in the game (default models/<file name>); session?: id → as game.new. A game whose scene \
             shows this design, with a camera and a light",
        ),
    CommandSpec::new(JOIN, "Join Game Session", crate::checked!("game.join", join))
        .icon("link")
        .noundo()
        .contract(&JOIN_CONTRACT)
        .output(output_schema_for::<GameOpened>)
        .params("session: id; window: \"scene\" | \"object\" | \"game\"; id?: this window's id → as game.new. Follows a session another window hosts"),
    CommandSpec::new(SAVE, "Save Game", crate::checked!("game.save", save))
        .icon("save")
        .noundo()
        .enabled(has_game)
        .contract(&SAVE_CONTRACT)
        .output(output_schema_for::<GameSaved>)
        .params("path?: folder (default: where it was opened) → path, files. Writes game.json and the game's text files"),
    CommandSpec::new(CLOSE, "Close Game", crate::checked!("game.close", close))
        .icon("close")
        .noundo()
        .contract(&NONE_CONTRACT)
        .output(output_schema_for::<GameClosed>)
        .params("→ closed. Leaves the session (another window takes over hosting it) and hides the Game workspace"),
    CommandSpec::new(STATE, "Game State", crate::checked!("game.state", state))
        .icon("info")
        .noundo()
        .contract(&STATE_CONTRACT)
        .output(output_schema_for::<GameStateReply>)
        .params("target?: {scene} | {prefab} → open, session, host, synced, mode, selection, objects: [{id, name, parent, components}], windows, …"),
    CommandSpec::new(WORKSPACE, "Show Game Workspace", crate::checked!("game.workspace", workspace))
        .icon("play")
        .noundo()
        .enabled(has_game)
        .contract(&WORKSPACE_CONTRACT)
        .output(output_schema_for::<GameWorkspaceShown>)
        .params("shown: bool → shown. Shows the Game workspace in place of the design's view, or the design again"),
    CommandSpec::new(OBJECT_ADD, "Add Game Object", crate::checked!("game.object.add", object_add))
        .icon("add")
        .noundo()
        .enabled(has_game)
        .contract(&OBJECT_ADD_CONTRACT)
        .output(output_schema_for::<GameObjectAdded>)
        .params("name?; parent?: id; position?: [x,y,z] m; components?: [component]; target?: {scene}|{prefab}; select?: true (in the window that hosts) → id, name, request"),
    CommandSpec::new(OBJECT_REMOVE, "Remove Game Object", crate::checked!("game.object.remove", object_remove))
        .icon("delete")
        .noundo()
        .enabled(has_game)
        .contract(&OBJECT_CONTRACT)
        .output(output_schema_for::<GameEdited>)
        .params("id; target? → request, seq, can_undo, can_redo. Removes the object and everything under it"),
    CommandSpec::new(OBJECT_DUPLICATE, "Duplicate Game Object", crate::checked!("game.object.duplicate", object_duplicate))
        .icon("copy")
        .noundo()
        .enabled(has_game)
        .contract(&OBJECT_CONTRACT)
        .output(output_schema_for::<GameObjectAdded>)
        .params("id; target? → id, name, request. Copies the object and everything under it"),
    CommandSpec::new(OBJECT_MOVE, "Move Game Object", crate::checked!("game.object.move", object_move))
        .icon("move")
        .noundo()
        .enabled(has_game)
        .contract(&OBJECT_MOVE_CONTRACT)
        .output(output_schema_for::<GameEdited>)
        .params("id; position?: [x,y,z] m; rotation?: [x,y,z,w]; scale?: [x,y,z]; target? → request, seq, can_undo, can_redo"),
    CommandSpec::new(COMPONENT_SET, "Set Game Component", crate::checked!("game.component.set", component_set))
        .icon("edit")
        .noundo()
        .enabled(has_game)
        .contract(&COMPONENT_SET_CONTRACT)
        .output(output_schema_for::<GameEdited>)
        .params("id; component: {type, …}; index?: replaces that component (default: adds it); target? → request, seq, can_undo, can_redo"),
    CommandSpec::new(COMPONENT_REMOVE, "Remove Game Component", crate::checked!("game.component.remove", component_remove))
        .icon("delete")
        .noundo()
        .enabled(has_game)
        .contract(&COMPONENT_REMOVE_CONTRACT)
        .output(output_schema_for::<GameEdited>)
        .params("id; index; target? → request, seq, can_undo, can_redo"),
    CommandSpec::new(EDIT, "Edit Game", crate::checked!("game.edit", edit))
        .icon("edit")
        .noundo()
        .enabled(has_game)
        .contract(&EDIT_CONTRACT)
        .output(output_schema_for::<GameEdited>)
        .params("op: an edit in the session's JSON form ({\"op\": \"set_name\", \"target\": {\"in\": \"scene\", \"name\": …}, …}) → request, seq"),
    CommandSpec::new(SELECT, "Select Game Objects", crate::checked!("game.select", select))
        .icon("select")
        .noundo()
        .enabled(has_game)
        .contract(&SELECT_CONTRACT)
        .output(output_schema_for::<GameEdited>)
        .params("ids: [id] (the last is the one the inspector shows); target? → request, seq. Every window shows the same selection"),
    CommandSpec::new(UNDO, "Undo Game Edit", crate::checked!("game.undo", undo))
        .icon("undo")
        .noundo()
        .enabled(can_undo)
        .contract(&NONE_CONTRACT)
        .output(output_schema_for::<GameEdited>)
        .params("→ request, seq, can_undo, can_redo. Undoes the game's last edit, whichever window made it"),
    CommandSpec::new(REDO, "Redo Game Edit", crate::checked!("game.redo", redo))
        .icon("redo")
        .noundo()
        .enabled(can_redo)
        .contract(&NONE_CONTRACT)
        .output(output_schema_for::<GameEdited>)
        .params("→ request, seq, can_undo, can_redo"),
    CommandSpec::new(PLAY, "Play Game", crate::checked!("game.play", play))
        .icon("play")
        .noundo()
        .enabled(has_game)
        .contract(&NONE_CONTRACT)
        .output(output_schema_for::<GamePlayed>)
        .params("→ mode, time_scale, generation, steps_requested. Every Game View starts the active scene afresh"),
    CommandSpec::new(PAUSE, "Pause Game", crate::checked!("game.pause", pause))
        .icon("pause")
        .noundo()
        .enabled(has_game)
        .contract(&NONE_CONTRACT)
        .output(output_schema_for::<GamePlayed>)
        .params("→ mode, time_scale, generation, steps_requested"),
    CommandSpec::new(RESUME, "Resume Game", crate::checked!("game.resume", resume))
        .icon("play")
        .noundo()
        .enabled(has_game)
        .contract(&NONE_CONTRACT)
        .output(output_schema_for::<GamePlayed>)
        .params("→ mode, time_scale, generation, steps_requested"),
    CommandSpec::new(STOP, "Stop Game", crate::checked!("game.stop", stop))
        .icon("stop")
        .noundo()
        .enabled(has_game)
        .contract(&NONE_CONTRACT)
        .output(output_schema_for::<GamePlayed>)
        .params("→ mode, … Stops play; the scene shows as edited"),
    CommandSpec::new(STEP, "Step Game", crate::checked!("game.step", step))
        .icon("play")
        .noundo()
        .enabled(has_game)
        .contract(&STEP_CONTRACT)
        .output(output_schema_for::<GamePlayed>)
        .params("steps?: 1..10000 (default 1) → mode, …, steps_requested. Runs a paused game that many fixed steps"),
    CommandSpec::new(TIME_SCALE, "Game Time Scale", crate::checked!("game.time_scale", time_scale))
        .icon("play")
        .noundo()
        .enabled(has_game)
        .contract(&TIME_SCALE_CONTRACT)
        .output(output_schema_for::<GamePlayed>)
        .params("scale: 0..64 game seconds per real second → mode, time_scale, …"),
    CommandSpec::new(WINDOW_OPEN, "Open Game Window", crate::checked!("game.window.open", window_open))
        .icon("window")
        .noundo()
        .enabled(has_game)
        .contract(&WINDOW_OPEN_CONTRACT)
        .output(output_schema_for::<GameWindowOpened>)
        .params(
            "window: \"scene\" | \"object\" | \"game\" → window, query, session. Asks the app for a window of the game editor on the same session: \
             a desktop window, or a browser window opened at the query",
        ),
    CommandSpec::new(PREFAB_OPEN, "Open Prefab", crate::checked!("game.prefab.open", prefab_open))
        .icon("open")
        .noundo()
        .enabled(has_game)
        .contract(&PREFAB_OPEN_CONTRACT)
        .output(output_schema_for::<GameEdited>)
        .params("prefab?: name (none: close it) → request, seq. The prefab the GameObject Editor shows"),
    CommandSpec::new(PREFAB_MAKE, "Make Prefab", crate::checked!("game.prefab.make", prefab_make))
        .icon("add")
        .noundo()
        .enabled(has_game)
        .contract(&PREFAB_MAKE_CONTRACT)
        .output(output_schema_for::<GameEdited>)
        .params("id: a scene object; name? → request, seq. A prefab of the object and what is under it"),
    CommandSpec::new(SCENE_ACTIVATE, "Activate Game Scene", crate::checked!("game.scene.activate", scene_activate))
        .icon("open")
        .noundo()
        .enabled(has_game)
        .contract(&SCENE_CONTRACT)
        .output(output_schema_for::<GameEdited>)
        .params("scene: name → request, seq. The scene the Scene Editor shows and Play starts"),
    CommandSpec::new(FILE_WRITE, "Write Game File", crate::checked!("game.file.write", file_write))
        .icon("save")
        .noundo()
        .enabled(has_game)
        .contract(&FILE_WRITE_CONTRACT)
        .output(output_schema_for::<GameFileWritten>)
        .params("path: relative, under scripts/, graphs/, materials/ or shaders/; text → path, bytes. Changes a script or Logic Graph (game.save writes it)"),
];

fn has_game(s: &Session) -> std::result::Result<(), String> {
    if s.game.is_some() { Ok(()) } else { Err("no game is open (New Game or Open Game first)".into()) }
}

fn can_undo(s: &Session) -> std::result::Result<(), String> {
    match s.game() {
        Some(g) if g.session().can_undo() => Ok(()),
        Some(_) => Err("nothing to undo in the game".into()),
        None => has_game(s),
    }
}

fn can_redo(s: &Session) -> std::result::Result<(), String> {
    match s.game() {
        Some(g) if g.session().can_redo() => Ok(()),
        Some(_) => Err("nothing to redo in the game".into()),
        None => has_game(s),
    }
}

fn typed<T: serde::Serialize>(cmd: &str, reply: T) -> Result<Value> {
    serde_json::to_value(reply).map_err(|e| bad(cmd, e.to_string()))
}

fn game_mut<'a>(s: &'a mut Session, cmd: &str) -> Result<&'a mut GameWork> {
    s.game.as_deref_mut().ok_or_else(|| bad(cmd, "no game is open: run game.new or game.open first"))
}

/// A fresh 48-bit id: the clock and a counter through splitmix64, so windows started in the same
/// instant still differ.
pub fn fresh_id() -> u64 {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
    let mut z = nanos ^ COUNTER.fetch_add(0x9e37_79b9_7f4a_7c15, Ordering::Relaxed);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    (z ^ (z >> 31)) & 0xffff_ffff_ffff
}

fn session_id(cmd: &str, asked: Option<String>) -> Result<String> {
    match asked {
        Some(id) if valid_session_id(&id) => Ok(id),
        Some(id) => Err(bad(cmd, format!("{id:?} is not a session id (letters, digits, '-' and '_')"))),
        None => Ok(format!("g{:012x}", fresh_id())),
    }
}

fn role_of(w: GameWindow) -> WindowRole {
    match w {
        GameWindow::Scene => WindowRole::Scene,
        GameWindow::Object => WindowRole::Object,
        GameWindow::Game => WindowRole::Game,
    }
}

fn window_of(r: WindowRole) -> GameWindow {
    match r {
        WindowRole::Scene => GameWindow::Scene,
        WindowRole::Object => GameWindow::Object,
        WindowRole::Game => GameWindow::Game,
    }
}

/// Hosts `game` in this window and shows the Game workspace; any game open before is left.
fn host<'a>(s: &'a mut Session, cmd: &str, game: Game, session: Option<String>, files: BTreeMap<String, String>) -> Result<&'a mut GameWork> {
    game.validate().map_err(|e| bad(cmd, e.to_string()))?;
    let id = session_id(cmd, session)?;
    let peer = Peer::host(&id, WindowId(fresh_id()), WindowRole::Scene, game, QueueTransport::new()).map_err(|e| bad(cmd, e.to_string()))?;
    leave(s);
    let mut work = GameWork::new(peer);
    work.files = files;
    s.game = Some(Box::new(work));
    game_mut(s, cmd)
}

fn leave(s: &mut Session) {
    if let Some(mut old) = s.game.take() {
        old.peer.leave();
    }
}

fn opened(cmd: &str, g: &GameWork) -> Result<Value> {
    let session = g.session();
    let scene = session.game.scene(&session.active_scene);
    typed(
        cmd,
        GameOpened {
            session: g.session_id().to_owned(),
            window: g.window().0,
            host: g.is_host(),
            name: session.game.name.clone(),
            scenes: session.game.scenes.iter().map(|s| s.name.clone()).collect(),
            prefabs: session.game.prefabs.iter().map(|p| p.name.clone()).collect(),
            active_scene: session.active_scene.clone(),
            objects: scene.map_or(0, |s| s.objects.len()),
            files: g.files.len(),
            folder: g.folder.as_ref().map(|f| f.display().to_string()),
        },
    )
}

/// A transform at `eye` whose local −Z looks at `target`, with world +Z up on screen.
pub fn look_at(eye: [f64; 3], target: [f64; 3]) -> Transform {
    let sub = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let cross = |a: [f64; 3], b: [f64; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    let norm = |a: [f64; 3]| {
        let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
        if l > 1e-12 { [a[0] / l, a[1] / l, a[2] / l] } else { [0.0, 0.0, 1.0] }
    };
    // Camera axes in the world: +Z points back (away from the target), +X right, +Y up.
    let z = norm(sub(eye, target));
    let mut x = cross([0.0, 0.0, 1.0], z);
    if x.iter().all(|v| v.abs() < 1e-9) {
        x = [1.0, 0.0, 0.0];
    }
    let x = norm(x);
    let y = cross(z, x);
    // Rotation matrix with columns x, y, z, to a quaternion.
    let (m00, m11, m22) = (x[0], y[1], z[2]);
    let trace = m00 + m11 + m22;
    let q = if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        [(y[2] - z[1]) / s, (z[0] - x[2]) / s, (x[1] - y[0]) / s, 0.25 * s]
    } else if m00 > m11 && m00 > m22 {
        let s = (1.0 + m00 - m11 - m22).sqrt() * 2.0;
        [0.25 * s, (y[0] + x[1]) / s, (z[0] + x[2]) / s, (y[2] - z[1]) / s]
    } else if m11 > m22 {
        let s = (1.0 + m11 - m00 - m22).sqrt() * 2.0;
        [(y[0] + x[1]) / s, 0.25 * s, (z[1] + y[2]) / s, (z[0] - x[2]) / s]
    } else {
        let s = (1.0 + m22 - m00 - m11).sqrt() * 2.0;
        [(z[0] + x[2]) / s, (z[1] + y[2]) / s, 0.25 * s, (x[1] - y[0]) / s]
    };
    Transform { translation: eye, rotation: q, scale: [1.0, 1.0, 1.0] }
}

fn at(p: [f64; 3]) -> Transform {
    Transform::from_translation(p)
}

fn camera_and_light(scene: &mut Scene, eye: [f64; 3], target: [f64; 3]) {
    let id = scene.next_id();
    let mut camera = GameObject::new(id, "Camera").with(Component::Camera(Camera::default()));
    camera.transform = look_at(eye, target);
    scene.objects.push(camera);
    let id = scene.next_id();
    let mut sun =
        GameObject::new(id, "Sun").with(Component::Light(Light { kind: LightKind::Directional, intensity: 3.0, shadows: true, ..Light::default() }));
    sun.transform = look_at([4.0, -3.0, 8.0], [0.0, 0.0, 0.0]);
    scene.objects.push(sun);
}

/// The starter game's TypeScript behaviour: turns its object about Z.
pub const STARTER_SPIN_TS: &str = r#"// Turns the object about its Z axis, `speed` radians per second.
export function onStep(self: Self, dt: number) {
  const speed = (self.props.speed as number | undefined) ?? 1;
  const angle = ((self.state.angle as number | undefined) ?? 0) + speed * dt;
  self.state.angle = angle;
  self.rotation = [0, 0, Math.sin(angle / 2), Math.cos(angle / 2)];
}
"#;

/// The starter game's Logic Graph: every step, turn about X by twice the step's length.
pub const STARTER_ROLL_GRAPH: &str = r#"{
  "format": "solidcraft-logic/1",
  "name": "roll",
  "nodes": [
    { "id": 1, "kind": "event.step", "position": [0, 0] },
    { "id": 2, "kind": "maths.multiply", "position": [220, 80], "values": { "b": { "number": 2.0 } } },
    { "id": 3, "kind": "object.rotate", "position": [440, 0], "values": { "axis": { "vector": [1.0, 0.0, 0.0] } } }
  ],
  "links": [
    { "from": { "node": 1, "pin": "then" }, "to": { "node": 3, "pin": "in" } },
    { "from": { "node": 1, "pin": "dt" }, "to": { "node": 2, "pin": "a" } },
    { "from": { "node": 2, "pin": "result" }, "to": { "node": 3, "pin": "angle" } }
  ],
  "variables": []
}
"#;

fn template(name: String, template: GameTemplate) -> (Game, BTreeMap<String, String>) {
    let mut scene = Scene::new("Main");
    let mut files = BTreeMap::new();
    camera_and_light(&mut scene, [0.0, -9.0, 5.0], [0.0, 0.0, 0.5]);
    if template == GameTemplate::Starter {
        let id = scene.next_id();
        let mut floor = GameObject::new(id, "Floor")
            .with(Component::Collider(Collider { shape: ColliderShape::Box { half_extents: [5.0, 5.0, 0.1] }, ..Collider::default() }))
            .with(Component::RigidBody(RigidBody { kind: BodyKind::Static, ..RigidBody::default() }));
        floor.transform = at([0.0, 0.0, -0.1]);
        scene.objects.push(floor);
        let id = scene.next_id();
        let mut spin = serde_json::Map::new();
        spin.insert("speed".into(), Value::from(1.5));
        let mut block = GameObject::new(id, "Block")
            .with(Component::Collider(Collider { shape: ColliderShape::Box { half_extents: [0.5, 0.5, 0.5] }, ..Collider::default() }))
            .with(Component::Behaviour(Behaviour {
                source: BehaviourSource::Script { language: ScriptLanguage::TypeScript, entry: "scripts/spin.ts".into() },
                properties: spin,
                enabled: true,
            }));
        block.transform = at([-1.5, 0.0, 0.5]);
        scene.objects.push(block);
        let id = scene.next_id();
        let mut ball = GameObject::new(id, "Ball")
            .with(Component::Collider(Collider { shape: ColliderShape::Sphere { radius: 0.5 }, ..Collider::default() }))
            .with(Component::Behaviour(Behaviour {
                source: BehaviourSource::Graph { graph: "roll".into() },
                properties: serde_json::Map::new(),
                enabled: true,
            }));
        ball.transform = at([1.5, 0.0, 0.5]);
        scene.objects.push(ball);
        files.insert("scripts/spin.ts".to_owned(), STARTER_SPIN_TS.to_owned());
        files.insert("graphs/roll.json".to_owned(), STARTER_ROLL_GRAPH.to_owned());
    }
    let brick = Prefab {
        name: "Crate".into(),
        objects: vec![
            GameObject::new(ObjectId(1), "Crate")
                .with(Component::Collider(Collider { shape: ColliderShape::Box { half_extents: [0.4, 0.4, 0.4] }, ..Collider::default() })),
        ],
    };
    let game = Game { name, start_scene: "Main".into(), scenes: vec![scene], prefabs: vec![brick], ..Game::default() };
    (game, files)
}

fn new(s: &mut Session, p: &Value) -> Result<Value> {
    let params = crate::schema::read::<GameNewParams>(NEW, p)?;
    let name = params.name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| "Untitled game".into());
    let (game, files) = template(name, params.template.unwrap_or_default());
    let g = host(s, NEW, game, params.session, files)?;
    opened(NEW, g)
}

/// Whether `path` may name one of the game's text files: relative, `/` between plain names,
/// under a folder the game reads.
fn text_file_path(path: &str) -> bool {
    const FOLDERS: &[&str] = &["graphs/", "materials/", "scripts/", "shaders/"];
    !path.is_empty()
        && path.len() <= 512
        && FOLDERS.iter().any(|f| path.starts_with(f))
        && path.split('/').all(|part| !part.is_empty() && part != "." && part != ".." && !part.contains(['\\', ':', '\0']))
}

fn read_folder(cmd: &str, folder: &Path) -> Result<(Game, BTreeMap<String, String>, Vec<BakedModel>)> {
    let json_path = folder.join("game.json");
    let bytes = std::fs::read(&json_path).map_err(|e| bad(cmd, format!("{}: {e}", json_path.display())))?;
    if bytes.len() > solidcraft_game_core::format::MAX_GAME_JSON_BYTES {
        return Err(bad(cmd, "game.json is too large"));
    }
    let text = String::from_utf8(bytes).map_err(|_| bad(cmd, "game.json is not UTF-8 text"))?;
    let game = Game::from_json(&text).map_err(|e| bad(cmd, e.to_string()))?;
    let mut files = BTreeMap::new();
    walk(folder, folder, 0, &mut files);
    let mut baked = Vec::new();
    if let Ok(entries) = std::fs::read_dir(folder.join("baked")) {
        for entry in entries.flatten().take(MAX_BAKED) {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            if let Ok(text) = std::fs::read_to_string(&path)
                && let Ok(model) = serde_json::from_str::<BakedModel>(&text)
                && model.validate().is_ok()
            {
                baked.push(model);
            }
        }
    }
    Ok((game, files, baked))
}

fn walk(root: &Path, dir: &Path, depth: usize, files: &mut BTreeMap<String, String>) {
    if depth > MAX_DEPTH {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        if files.len() >= MAX_FILES {
            return;
        }
        if path.is_dir() {
            walk(root, &path, depth + 1, files);
            continue;
        }
        let Ok(rel) = path.strip_prefix(root) else { continue };
        let rel = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
        if !text_file_path(&rel) {
            continue;
        }
        let small = std::fs::metadata(&path).is_ok_and(|m| m.len() as usize <= MAX_FILE_BYTES);
        if small && let Ok(text) = std::fs::read_to_string(&path) {
            files.insert(rel, text);
        }
    }
}

fn open(s: &mut Session, p: &Value) -> Result<Value> {
    let params = crate::schema::read::<GameOpenParams>(OPEN, p)?;
    let (game, files, baked, folder) = match (params.path, params.json) {
        (Some(_), Some(_)) => return Err(bad(OPEN, "give path or json, not both")),
        (None, None) => return Err(bad(OPEN, "give path (a game folder or its game.json) or json")),
        (Some(path), None) => {
            let path = PathBuf::from(path);
            if path.extension().and_then(|e| e.to_str()) == Some("scgame") {
                return Err(bad(OPEN, "a .scgame bundle is opened by the window, which unpacks it: pass its game.json as json"));
            }
            let folder = if path.is_dir() { path } else { path.parent().map(Path::to_path_buf).unwrap_or_default() };
            let (game, files, baked) = read_folder(OPEN, &folder)?;
            (game, files, baked, Some(folder))
        }
        (None, Some(json)) => {
            let game = Game::from_json(&json).map_err(|e| bad(OPEN, e.to_string()))?;
            if params.files.len() > MAX_FILES {
                return Err(bad(OPEN, format!("more than {MAX_FILES} files")));
            }
            for (path, text) in &params.files {
                if !text_file_path(path) || text.len() > MAX_FILE_BYTES {
                    return Err(bad(OPEN, format!("{path:?} is not a game text file (scripts/, graphs/, materials/, shaders/; at most 4 MiB)")));
                }
            }
            (game, params.files, Vec::new(), None)
        }
    };
    let g = host(s, OPEN, game, params.session, files)?;
    g.folder = folder;
    for model in baked {
        // A model that fails its checks was already left out by read_folder.
        let _ = g.add_baked(model);
    }
    opened(OPEN, g)
}

fn from_design(s: &mut Session, p: &Value) -> Result<Value> {
    let params = crate::schema::read::<GameFromDesignParams>(FROM_DESIGN, p)?;
    let file = s.path.as_deref().and_then(|p| Path::new(p).file_name()).map(|n| n.to_string_lossy().into_owned());
    let stem = file.as_deref().and_then(|f| Path::new(f).file_stem()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Design".into());
    let design = params.design.unwrap_or_else(|| format!("models/{}", file.clone().unwrap_or_else(|| "design.sc".into())));
    if design.trim().is_empty() || design.len() > 512 {
        return Err(bad(FROM_DESIGN, "design must name the design's path in the game"));
    }
    let name = params.name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| stem.clone());
    let mut scene = Scene::new("Main");
    let id = scene.next_id();
    scene.objects.push(GameObject::new(id, stem).with(Component::CadModel(CadModel { design, ..CadModel::default() })));
    camera_and_light(&mut scene, [0.0, -0.6, 0.35], [0.0, 0.0, 0.0]);
    let game = Game { name, start_scene: "Main".into(), scenes: vec![scene], ..Game::default() };
    let g = host(s, FROM_DESIGN, game, params.session, BTreeMap::new())?;
    g.peer.select(Selection::single(Target::Scene("Main".into()), id)).map_err(|e| bad(FROM_DESIGN, e.to_string()))?;
    opened(FROM_DESIGN, g)
}

fn join(s: &mut Session, p: &Value) -> Result<Value> {
    let params = crate::schema::read::<GameJoinParams>(JOIN, p)?;
    if !valid_session_id(&params.session) {
        return Err(bad(JOIN, format!("{:?} is not a session id", params.session)));
    }
    let me = WindowId(params.id.unwrap_or_else(fresh_id));
    let peer = Peer::join(&params.session, me, role_of(params.window), QueueTransport::new()).map_err(|e| bad(JOIN, e.to_string()))?;
    leave(s);
    s.game = Some(Box::new(GameWork::new(peer)));
    opened(JOIN, game_mut(s, JOIN)?)
}

fn save(s: &mut Session, p: &Value) -> Result<Value> {
    let params = crate::schema::read::<GameSaveParams>(SAVE, p)?;
    let g = game_mut(s, SAVE)?;
    let folder = params.path.map(PathBuf::from).or_else(|| g.folder.clone()).ok_or_else(|| bad(SAVE, "the game has no folder yet: give path"))?;
    std::fs::create_dir_all(&folder).map_err(|e| bad(SAVE, format!("{}: {e}", folder.display())))?;
    let json = g.session().game.to_json().map_err(|e| bad(SAVE, e.to_string()))?;
    std::fs::write(folder.join("game.json"), json).map_err(|e| bad(SAVE, format!("game.json: {e}")))?;
    for (path, text) in &g.files {
        let target = folder.join(path);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| bad(SAVE, format!("{}: {e}", parent.display())))?;
        }
        std::fs::write(&target, text).map_err(|e| bad(SAVE, format!("{path}: {e}")))?;
    }
    let files = g.files.len();
    g.folder = Some(folder.clone());
    typed(SAVE, GameSaved { path: folder.display().to_string(), files })
}

fn close(s: &mut Session, p: &Value) -> Result<Value> {
    crate::schema::read::<NoParams>(CLOSE, p)?;
    let closed = s.game.is_some();
    leave(s);
    typed(CLOSE, GameClosed { closed })
}

fn workspace(s: &mut Session, p: &Value) -> Result<Value> {
    let params = crate::schema::read::<GameWorkspaceParams>(WORKSPACE, p)?;
    let g = game_mut(s, WORKSPACE)?;
    g.shown = params.shown;
    typed(WORKSPACE, GameWorkspaceShown { shown: g.shown })
}

fn mode_name(mode: PlayMode) -> String {
    match mode {
        PlayMode::Editing => "editing",
        PlayMode::Playing => "playing",
        PlayMode::Paused => "paused",
    }
    .to_owned()
}

fn target_of(cmd: &str, g: &GameWork, param: Option<GameTargetParam>) -> Result<Target> {
    match param {
        Some(GameTargetParam { scene: Some(_), prefab: Some(_) }) => Err(bad(cmd, "target names a scene or a prefab, not both")),
        Some(GameTargetParam { prefab: Some(p), .. }) => Ok(Target::Prefab(p)),
        Some(GameTargetParam { scene: Some(sc), .. }) => Ok(Target::Scene(sc)),
        _ => {
            let active = &g.session().active_scene;
            if active.is_empty() { Err(bad(cmd, "the game has no scene")) } else { Ok(Target::Scene(active.clone())) }
        }
    }
}

fn objects<'a>(g: &'a GameWork, target: &Target) -> Option<&'a [GameObject]> {
    let game = &g.session().game;
    match target {
        Target::Scene(name) => game.scene(name).map(|s| s.objects.as_slice()),
        Target::Prefab(name) => game.prefab(name).map(|p| p.objects.as_slice()),
    }
}

fn object<'a>(cmd: &str, g: &'a GameWork, target: &Target, id: u64) -> Result<&'a GameObject> {
    objects(g, target)
        .ok_or_else(|| bad(cmd, format!("{target:?} does not exist")))?
        .iter()
        .find(|o| o.id == ObjectId(id))
        .ok_or_else(|| bad(cmd, format!("no object {id}")))
}

fn next_id(objects: &[GameObject]) -> ObjectId {
    ObjectId(objects.iter().map(|o| o.id.0).max().map_or(1, |m| m.saturating_add(1)))
}

fn object_add(s: &mut Session, p: &Value) -> Result<Value> {
    let params = crate::schema::read::<GameObjectAddParams>(OBJECT_ADD, p)?;
    let g = game_mut(s, OBJECT_ADD)?;
    let target = target_of(OBJECT_ADD, g, params.target)?;
    let list = objects(g, &target).ok_or_else(|| bad(OBJECT_ADD, format!("{target:?} does not exist")))?;
    let id = next_id(list);
    let name = params.name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| "Object".into());
    let mut object = GameObject::new(id, name.clone());
    object.parent = params.parent.map(ObjectId);
    if let Some(p) = params.position {
        if !p.iter().all(|v| v.is_finite()) {
            return Err(bad(OBJECT_ADD, "position must be finite"));
        }
        object.transform = at(p);
    }
    for (i, c) in params.components.into_iter().enumerate() {
        let component: Component = serde_json::from_value(c).map_err(|e| bad(OBJECT_ADD, format!("components[{i}]: {e}")))?;
        object.components.push(component);
    }
    let request = g.request(OBJECT_ADD, Request::Edit { op: EditOp::AddObject { target: target.clone(), object } })?;
    // A joined window's copy has the object only once the host's answer arrives, so only the
    // host selects it at once.
    if params.select.unwrap_or(true) && g.is_host() {
        g.request(OBJECT_ADD, Request::Select { selection: Selection::single(target, id) })?;
    }
    typed(OBJECT_ADD, GameObjectAdded { id: id.0, name, request })
}

fn object_remove(s: &mut Session, p: &Value) -> Result<Value> {
    let params = crate::schema::read::<GameObjectParams>(OBJECT_REMOVE, p)?;
    let g = game_mut(s, OBJECT_REMOVE)?;
    let target = target_of(OBJECT_REMOVE, g, params.target)?;
    object(OBJECT_REMOVE, g, &target, params.id)?;
    g.edited(OBJECT_REMOVE, Request::Edit { op: EditOp::RemoveObject { target, id: ObjectId(params.id) } })
}

/// The object `id` and everything under it, in list order.
fn subtree(list: &[GameObject], id: ObjectId) -> Vec<GameObject> {
    let mut keep = vec![id];
    let mut out = Vec::new();
    // Parents come before children in a scene's list; a second pass catches any that do not.
    for _ in 0..2 {
        for o in list {
            let under = o.id == id || o.parent.is_some_and(|p| keep.contains(&p));
            if under && !keep.contains(&o.id) {
                keep.push(o.id);
            }
        }
    }
    for o in list {
        if keep.contains(&o.id) {
            out.push(o.clone());
        }
    }
    out
}

fn object_duplicate(s: &mut Session, p: &Value) -> Result<Value> {
    let params = crate::schema::read::<GameObjectParams>(OBJECT_DUPLICATE, p)?;
    let g = game_mut(s, OBJECT_DUPLICATE)?;
    let target = target_of(OBJECT_DUPLICATE, g, params.target)?;
    let root = object(OBJECT_DUPLICATE, g, &target, params.id)?.clone();
    let list = objects(g, &target).unwrap_or_default();
    let copies = subtree(list, root.id);
    let mut next = next_id(list).0;
    let mut ids = BTreeMap::new();
    for o in &copies {
        ids.insert(o.id, ObjectId(next));
        next = next.saturating_add(1);
    }
    let mut ops = Vec::new();
    for mut o in copies {
        o.id = ids.get(&o.id).copied().unwrap_or(o.id);
        o.parent = o.parent.map(|p| ids.get(&p).copied().unwrap_or(p));
        if o.id == ids.get(&root.id).copied().unwrap_or(root.id) {
            o.name = format!("{} copy", root.name);
            o.parent = root.parent;
        }
        ops.push(EditOp::AddObject { target: target.clone(), object: o });
    }
    let new_id = ids.get(&root.id).copied().unwrap_or(root.id);
    let name = format!("{} copy", root.name);
    let request = g.request(OBJECT_DUPLICATE, Request::Edit { op: EditOp::Batch { label: "Duplicate".into(), ops } })?;
    if g.is_host() {
        g.request(OBJECT_DUPLICATE, Request::Select { selection: Selection::single(target, new_id) })?;
    }
    typed(OBJECT_DUPLICATE, GameObjectAdded { id: new_id.0, name, request })
}

fn object_move(s: &mut Session, p: &Value) -> Result<Value> {
    let params = crate::schema::read::<GameObjectMoveParams>(OBJECT_MOVE, p)?;
    let g = game_mut(s, OBJECT_MOVE)?;
    let target = target_of(OBJECT_MOVE, g, params.target)?;
    let mut transform = object(OBJECT_MOVE, g, &target, params.id)?.transform;
    if let Some(p) = params.position {
        transform.translation = p;
    }
    if let Some(r) = params.rotation {
        let len = (r.iter().map(|v| v * v).sum::<f64>()).sqrt();
        if !(len.is_finite() && len > 1e-9) {
            return Err(bad(OBJECT_MOVE, "rotation must be a non-zero quaternion"));
        }
        transform.rotation = r.map(|v| v / len);
    }
    if let Some(sc) = params.scale {
        transform.scale = sc;
    }
    if !transform.is_finite() {
        return Err(bad(OBJECT_MOVE, "the transform must be finite"));
    }
    g.edited(OBJECT_MOVE, Request::Edit { op: EditOp::SetTransform { target, id: ObjectId(params.id), transform } })
}

fn component_set(s: &mut Session, p: &Value) -> Result<Value> {
    let params = crate::schema::read::<GameComponentSetParams>(COMPONENT_SET, p)?;
    let g = game_mut(s, COMPONENT_SET)?;
    let target = target_of(COMPONENT_SET, g, params.target)?;
    let count = object(COMPONENT_SET, g, &target, params.id)?.components.len();
    let component: Component = serde_json::from_value(params.component).map_err(|e| bad(COMPONENT_SET, e.to_string()))?;
    let id = ObjectId(params.id);
    let op = match params.index {
        Some(index) if index >= count => return Err(bad(COMPONENT_SET, format!("the object has {count} components; index {index} is past them"))),
        Some(index) => EditOp::SetComponent { target, id, index, component },
        None => EditOp::AddComponent { target, id, index: None, component },
    };
    g.edited(COMPONENT_SET, Request::Edit { op })
}

fn component_remove(s: &mut Session, p: &Value) -> Result<Value> {
    let params = crate::schema::read::<GameComponentRemoveParams>(COMPONENT_REMOVE, p)?;
    let g = game_mut(s, COMPONENT_REMOVE)?;
    let target = target_of(COMPONENT_REMOVE, g, params.target)?;
    object(COMPONENT_REMOVE, g, &target, params.id)?;
    g.edited(COMPONENT_REMOVE, Request::Edit { op: EditOp::RemoveComponent { target, id: ObjectId(params.id), index: params.index } })
}

fn edit(s: &mut Session, p: &Value) -> Result<Value> {
    let params = crate::schema::read::<GameEditParams>(EDIT, p)?;
    let op: EditOp = serde_json::from_value(params.op).map_err(|e| bad(EDIT, e.to_string()))?;
    let g = game_mut(s, EDIT)?;
    g.edited(EDIT, Request::Edit { op })
}

fn select(s: &mut Session, p: &Value) -> Result<Value> {
    let params = crate::schema::read::<GameSelectParams>(SELECT, p)?;
    let g = game_mut(s, SELECT)?;
    let target = target_of(SELECT, g, params.target)?;
    let objects = params.ids.into_iter().map(|id| solidcraft_game_session::ObjectRef { target: target.clone(), id: ObjectId(id) }).collect();
    g.edited(SELECT, Request::Select { selection: Selection { objects } })
}

fn undo(s: &mut Session, p: &Value) -> Result<Value> {
    crate::schema::read::<NoParams>(UNDO, p)?;
    game_mut(s, UNDO)?.edited(UNDO, Request::Undo)
}

fn redo(s: &mut Session, p: &Value) -> Result<Value> {
    crate::schema::read::<NoParams>(REDO, p)?;
    game_mut(s, REDO)?.edited(REDO, Request::Redo)
}

fn played(cmd: &str, g: &mut GameWork, control: Option<PlayControl>) -> Result<Value> {
    if let Some(control) = control {
        g.request(cmd, Request::PlayControl { control })?;
    }
    let play = g.session().play;
    typed(
        cmd,
        GamePlayed { mode: mode_name(play.mode), time_scale: play.time_scale, generation: play.generation, steps_requested: play.steps_requested },
    )
}

fn play(s: &mut Session, p: &Value) -> Result<Value> {
    crate::schema::read::<NoParams>(PLAY, p)?;
    played(PLAY, game_mut(s, PLAY)?, Some(PlayControl::Play))
}

fn pause(s: &mut Session, p: &Value) -> Result<Value> {
    crate::schema::read::<NoParams>(PAUSE, p)?;
    played(PAUSE, game_mut(s, PAUSE)?, Some(PlayControl::Pause))
}

fn resume(s: &mut Session, p: &Value) -> Result<Value> {
    crate::schema::read::<NoParams>(RESUME, p)?;
    played(RESUME, game_mut(s, RESUME)?, Some(PlayControl::Resume))
}

fn stop(s: &mut Session, p: &Value) -> Result<Value> {
    crate::schema::read::<NoParams>(STOP, p)?;
    played(STOP, game_mut(s, STOP)?, Some(PlayControl::Stop))
}

fn step(s: &mut Session, p: &Value) -> Result<Value> {
    let params = crate::schema::read::<GameStepParams>(STEP, p)?;
    let steps = params.steps.unwrap_or(1);
    if !(1..=solidcraft_game_session::MAX_STEPS).contains(&steps) {
        return Err(bad(STEP, format!("steps must be 1 to {}", solidcraft_game_session::MAX_STEPS)));
    }
    played(STEP, game_mut(s, STEP)?, Some(PlayControl::Step { steps }))
}

fn time_scale(s: &mut Session, p: &Value) -> Result<Value> {
    let params = crate::schema::read::<GameTimeScaleParams>(TIME_SCALE, p)?;
    if !(params.scale.is_finite() && (0.0..=solidcraft_game_session::MAX_TIME_SCALE).contains(&params.scale)) {
        return Err(bad(TIME_SCALE, "scale must be 0 to 64"));
    }
    played(TIME_SCALE, game_mut(s, TIME_SCALE)?, Some(PlayControl::SetTimeScale { scale: params.scale }))
}

fn window_open(s: &mut Session, p: &Value) -> Result<Value> {
    let params = crate::schema::read::<GameWindowOpenParams>(WINDOW_OPEN, p)?;
    let g = game_mut(s, WINDOW_OPEN)?;
    let role = role_of(params.window);
    if !g.windows.contains(&role) {
        g.windows.push(role);
    }
    let session = g.session_id().to_owned();
    typed(WINDOW_OPEN, GameWindowOpened { window: params.window, query: Launch::query(role, &session), session })
}

fn prefab_open(s: &mut Session, p: &Value) -> Result<Value> {
    let params = crate::schema::read::<GamePrefabOpenParams>(PREFAB_OPEN, p)?;
    game_mut(s, PREFAB_OPEN)?.edited(PREFAB_OPEN, Request::OpenPrefab { prefab: params.prefab })
}

fn prefab_make(s: &mut Session, p: &Value) -> Result<Value> {
    let params = crate::schema::read::<GamePrefabMakeParams>(PREFAB_MAKE, p)?;
    let g = game_mut(s, PREFAB_MAKE)?;
    let target = target_of(PREFAB_MAKE, g, None)?;
    let root = object(PREFAB_MAKE, g, &target, params.id)?.clone();
    let list = objects(g, &target).unwrap_or_default();
    let base = params.name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| root.name.clone());
    let taken = |n: &str| g.session().game.prefabs.iter().any(|p| p.name == n);
    let mut name = base.clone();
    let mut n = 2;
    while taken(&name) && n < 10_000 {
        name = format!("{base} {n}");
        n += 1;
    }
    let mut objects = subtree(list, root.id);
    for o in &mut objects {
        if o.id == root.id {
            o.parent = None;
            o.transform.translation = [0.0, 0.0, 0.0];
        }
    }
    g.edited(PREFAB_MAKE, Request::Edit { op: EditOp::AddPrefab { prefab: Prefab { name, objects }, index: None } })
}

fn scene_activate(s: &mut Session, p: &Value) -> Result<Value> {
    let params = crate::schema::read::<GameSceneParams>(SCENE_ACTIVATE, p)?;
    game_mut(s, SCENE_ACTIVATE)?.edited(SCENE_ACTIVATE, Request::SetActiveScene { scene: params.scene })
}

fn file_write(s: &mut Session, p: &Value) -> Result<Value> {
    let params = crate::schema::read::<GameFileWriteParams>(FILE_WRITE, p)?;
    if !text_file_path(&params.path) {
        return Err(bad(FILE_WRITE, format!("{:?} is not a game text file path (scripts/, graphs/, materials/ or shaders/)", params.path)));
    }
    if params.text.len() > MAX_FILE_BYTES {
        return Err(bad(FILE_WRITE, "the text is over 4 MiB"));
    }
    let g = game_mut(s, FILE_WRITE)?;
    if !g.files.contains_key(&params.path) && g.files.len() >= MAX_FILES {
        return Err(bad(FILE_WRITE, format!("a game keeps at most {MAX_FILES} files")));
    }
    let bytes = params.text.len();
    g.files.insert(params.path.clone(), params.text);
    g.assets_revision += 1;
    typed(FILE_WRITE, GameFileWritten { path: params.path, bytes })
}

fn state(s: &mut Session, p: &Value) -> Result<Value> {
    let params = crate::schema::read::<GameStateParams>(STATE, p)?;
    let Some(g) = s.game() else {
        return typed(
            STATE,
            GameStateReply {
                open: false,
                session: None,
                window: None,
                host: false,
                synced: false,
                shown: false,
                name: String::new(),
                active_scene: String::new(),
                open_prefab: None,
                selection: Vec::new(),
                mode: mode_name(PlayMode::Editing),
                time_scale: 1.0,
                generation: 0,
                steps_requested: 0,
                can_undo: false,
                can_redo: false,
                windows: Vec::new(),
                objects: Vec::new(),
                files: Vec::new(),
                baked: Vec::new(),
            },
        );
    };
    let session = g.session();
    let target = match params.target {
        Some(t) => Some(target_of(STATE, g, Some(t))?),
        None if session.active_scene.is_empty() => None,
        None => Some(Target::Scene(session.active_scene.clone())),
    };
    let objects = target
        .as_ref()
        .and_then(|t| objects(g, t))
        .unwrap_or_default()
        .iter()
        .map(|o| GameObjectInfo {
            id: o.id.0,
            name: o.name.clone(),
            parent: o.parent.map(|p| p.0),
            active: o.active,
            position: o.transform.translation,
            components: o.components.iter().map(|c| c.kind().to_owned()).collect(),
        })
        .collect();
    typed(
        STATE,
        GameStateReply {
            open: true,
            session: Some(g.session_id().to_owned()),
            window: Some(g.window().0),
            host: g.is_host(),
            synced: g.is_synced(),
            shown: g.shown,
            name: session.game.name.clone(),
            active_scene: session.active_scene.clone(),
            open_prefab: session.open_prefab.clone(),
            selection: session.selection.objects.iter().map(|o| o.id.0).collect(),
            mode: mode_name(session.play.mode),
            time_scale: session.play.time_scale,
            generation: session.play.generation,
            steps_requested: session.play.steps_requested,
            can_undo: session.can_undo(),
            can_redo: session.can_redo(),
            windows: session.windows.iter().map(|(id, w)| GameWindowInfo { id: id.0, window: window_of(w.role) }).collect(),
            objects,
            files: g.files.keys().cloned().collect(),
            baked: g.baked.keys().cloned().collect(),
        },
    )
}

#[cfg(test)]
#[path = "game_tests.rs"]
mod tests;
