//! Contracts and result types for the commands in `cmd/game.rs`: the game being edited next to
//! the design (GameEngine.md), shared by the Scene Editor, GameObject Editor and Game View windows.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Which window of the game editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GameWindow {
    /// The Scene Editor: hierarchy, inspector, gizmos, the scene camera.
    Scene,
    /// The GameObject Editor: a prefab's components, behaviours, materials and Logic Graphs.
    Object,
    /// The Game View: plays the game.
    Game,
}

/// What a new game starts with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GameTemplate {
    /// One scene with a camera and a light.
    #[default]
    Empty,
    /// A small playable scene: a floor, a block that spins by a TypeScript behaviour, a ball
    /// that bounces by a Logic Graph, a camera and a light.
    Starter,
}

/// Where objects live: a scene (default: the active scene) or a prefab.
#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct GameTargetParam {
    /// A scene by name.
    #[serde(default)]
    pub scene: Option<String>,
    /// A prefab by name (the GameObject Editor's objects).
    #[serde(default)]
    pub prefab: Option<String>,
}

/// Start a new game in the editor, hosted by this window.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct GameNewParams {
    /// The game's name. Default: "Untitled game".
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub template: Option<GameTemplate>,
    /// The session id other windows join by (letters, digits, `-`, `_`). Default: a new one.
    #[serde(default)]
    pub session: Option<String>,
}

/// Open a game: a folder holding `game.json`, a `game.json` file, or its text.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct GameOpenParams {
    /// A game folder or its `game.json` (desktop).
    #[serde(default)]
    pub path: Option<String>,
    /// The text of `game.json`, where there is no folder to read (the browser, a `.scgame` the
    /// window has unpacked).
    #[serde(default)]
    pub json: Option<String>,
    /// The game's text files (scripts, Logic Graphs, materials) by path in its folder, with
    /// `json`.
    #[serde(default)]
    pub files: BTreeMap<String, String>,
    #[serde(default)]
    pub session: Option<String>,
}

/// Start a game whose scene shows the open design.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct GameFromDesignParams {
    /// The game's name. Default: the design's.
    #[serde(default)]
    pub name: Option<String>,
    /// The design's path as the game names it (`models/tank.sc`). Default: `models/<file name>`.
    #[serde(default)]
    pub design: Option<String>,
    #[serde(default)]
    pub session: Option<String>,
}

/// Join a session another window hosts, as one of its windows.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct GameJoinParams {
    pub session: String,
    pub window: GameWindow,
    /// This window's id in the session. Default: a new one.
    #[serde(default)]
    pub id: Option<u64>,
}

/// Save the game's `game.json` and text files.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct GameSaveParams {
    /// The folder to save into. Default: the folder it was opened from.
    #[serde(default)]
    pub path: Option<String>,
}

/// Add an object.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct GameObjectAddParams {
    /// Default: "Object".
    #[serde(default)]
    pub name: Option<String>,
    /// The object to add it under.
    #[serde(default)]
    pub parent: Option<u64>,
    /// Where it sits in its parent's frame, metres.
    #[serde(default)]
    pub position: Option<[f64; 3]>,
    /// Its components, in the game.json form (`{"type": "light", …}`).
    #[serde(default)]
    pub components: Vec<serde_json::Value>,
    #[serde(default)]
    pub target: Option<GameTargetParam>,
    /// Select the new object. Default: true.
    #[serde(default)]
    pub select: Option<bool>,
}

/// An object by id.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct GameObjectParams {
    pub id: u64,
    #[serde(default)]
    pub target: Option<GameTargetParam>,
}

/// Change an object's transform; the parts left out stay.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct GameObjectMoveParams {
    pub id: u64,
    /// Metres, in the parent's frame.
    #[serde(default)]
    pub position: Option<[f64; 3]>,
    /// A unit quaternion `[x, y, z, w]`.
    #[serde(default)]
    pub rotation: Option<[f64; 4]>,
    #[serde(default)]
    pub scale: Option<[f64; 3]>,
    #[serde(default)]
    pub target: Option<GameTargetParam>,
}

/// Set (or, with no index, add) a component of an object.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct GameComponentSetParams {
    pub id: u64,
    /// The component in the game.json form (`{"type": "rigid_body", "mass": 2}`).
    pub component: serde_json::Value,
    /// Which of the object's components it replaces. Default: it is added at the end.
    #[serde(default)]
    pub index: Option<usize>,
    #[serde(default)]
    pub target: Option<GameTargetParam>,
}

/// Remove a component.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct GameComponentRemoveParams {
    pub id: u64,
    pub index: usize,
    #[serde(default)]
    pub target: Option<GameTargetParam>,
}

/// Any edit the session knows, in its JSON form (`{"op": "set_name", …}`).
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct GameEditParams {
    pub op: serde_json::Value,
}

/// Select objects.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct GameSelectParams {
    /// In pick order; the last is the one the inspector shows. Empty: select nothing.
    #[serde(default)]
    pub ids: Vec<u64>,
    #[serde(default)]
    pub target: Option<GameTargetParam>,
}

/// Step a paused game.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct GameStepParams {
    /// Fixed steps, 1 to 10000. Default: 1.
    #[serde(default)]
    pub steps: Option<u32>,
}

/// How fast the game runs.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct GameTimeScaleParams {
    /// Game seconds per real second, 0 to 64.
    pub scale: f64,
}

/// Open one of the game editor's windows.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct GameWindowOpenParams {
    pub window: GameWindow,
}

/// Show a prefab in the GameObject Editor.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct GamePrefabOpenParams {
    /// Null or left out: close it.
    #[serde(default)]
    pub prefab: Option<String>,
}

/// Make a prefab of an object and what is under it.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct GamePrefabMakeParams {
    pub id: u64,
    /// Default: the object's name.
    #[serde(default)]
    pub name: Option<String>,
}

/// The scene the Scene Editor shows and Play starts.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct GameSceneParams {
    pub scene: String,
}

/// Write one of the game's text files (a script, a Logic Graph).
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct GameFileWriteParams {
    /// Relative to the game's folder, `/` between names (`scripts/spin.ts`).
    pub path: String,
    pub text: String,
}

/// Show or hide the Game workspace.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct GameWorkspaceParams {
    pub shown: bool,
}

// ---- results ----

/// The game that is open.
#[derive(Debug, Serialize, JsonSchema)]
pub struct GameOpened {
    pub session: String,
    /// This window's id in the session.
    pub window: u64,
    /// Whether this window hosts the session (a joined window follows the host).
    pub host: bool,
    pub name: String,
    pub scenes: Vec<String>,
    pub prefabs: Vec<String>,
    pub active_scene: String,
    pub objects: usize,
    pub files: usize,
    /// The folder it was opened from or saved to.
    pub folder: Option<String>,
}

/// An object that was added.
#[derive(Debug, Serialize, JsonSchema)]
pub struct GameObjectAdded {
    pub id: u64,
    pub name: String,
    /// The request's number in this window (0 once the host applied it).
    pub request: u64,
}

/// An edit that was applied (host) or sent to the host (a joined window).
#[derive(Debug, Serialize, JsonSchema)]
pub struct GameEdited {
    pub request: u64,
    /// The host's change count after it.
    pub seq: u64,
    pub can_undo: bool,
    pub can_redo: bool,
}

/// Play's state after a play command.
#[derive(Debug, Serialize, JsonSchema)]
pub struct GamePlayed {
    /// "editing", "playing" or "paused".
    pub mode: String,
    pub time_scale: f64,
    /// Counts Play presses.
    pub generation: u64,
    pub steps_requested: u64,
}

/// A window that was asked for.
#[derive(Debug, Serialize, JsonSchema)]
pub struct GameWindowOpened {
    pub window: GameWindow,
    /// The query that opens it in a browser (`?window=game&session=…`).
    pub query: String,
    pub session: String,
}

/// Where the game was saved.
#[derive(Debug, Serialize, JsonSchema)]
pub struct GameSaved {
    pub path: String,
    pub files: usize,
}

/// One object, as `game.state` lists it.
#[derive(Debug, Serialize, JsonSchema)]
pub struct GameObjectInfo {
    pub id: u64,
    pub name: String,
    pub parent: Option<u64>,
    pub active: bool,
    pub position: [f64; 3],
    /// Its components' kinds, in order.
    pub components: Vec<String>,
}

/// A window taking part in the session.
#[derive(Debug, Serialize, JsonSchema)]
pub struct GameWindowInfo {
    pub id: u64,
    pub window: GameWindow,
}

/// The game being edited.
#[derive(Debug, Serialize, JsonSchema)]
pub struct GameStateReply {
    pub open: bool,
    pub session: Option<String>,
    pub window: Option<u64>,
    pub host: bool,
    /// A joined window has the host's copy.
    pub synced: bool,
    pub shown: bool,
    pub name: String,
    pub active_scene: String,
    pub open_prefab: Option<String>,
    pub selection: Vec<u64>,
    /// "editing", "playing" or "paused".
    pub mode: String,
    pub time_scale: f64,
    pub generation: u64,
    pub steps_requested: u64,
    pub can_undo: bool,
    pub can_redo: bool,
    pub windows: Vec<GameWindowInfo>,
    /// The active scene's objects (or the open prefab's, with `prefab`).
    pub objects: Vec<GameObjectInfo>,
    pub files: Vec<String>,
    pub baked: Vec<String>,
}

/// `game.state`'s options.
#[derive(Debug, Default, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct GameStateParams {
    /// List this scene's or prefab's objects instead of the active scene's.
    #[serde(default)]
    pub target: Option<GameTargetParam>,
}

/// Whether a game was closed.
#[derive(Debug, Serialize, JsonSchema)]
pub struct GameClosed {
    pub closed: bool,
}

/// The Game workspace's visibility.
#[derive(Debug, Serialize, JsonSchema)]
pub struct GameWorkspaceShown {
    pub shown: bool,
}

/// A file that was written.
#[derive(Debug, Serialize, JsonSchema)]
pub struct GameFileWritten {
    pub path: String,
    pub bytes: usize,
}
