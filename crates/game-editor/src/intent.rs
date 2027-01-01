//! What the panels ask for. A panel never changes the scene, the graph or the material itself: it
//! returns [`EditorIntent`]s, and the session (`game-session`) turns each into an undoable edit,
//! a selection change or a play command, in whichever window it came from.
use serde::{Deserialize, Serialize};
use solidcraft_game_core::{Component, ObjectId, Transform};

use crate::game_view::PlayAction;
use crate::graph_model::{GraphLink, PinRef};
use crate::material::{MaterialFields, TextureSlotKind};
use crate::scene_camera::{SceneCameraSettings, ViewPreset};

/// How a selection request combines with the current selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SelectMode {
    /// The given objects become the selection.
    #[default]
    Replace,
    /// The given objects are added (Shift).
    Add,
    /// Each given object is added if it was not selected, removed if it was (Ctrl or Cmd).
    Toggle,
}

/// One request from a panel to the session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "intent", rename_all = "snake_case")]
pub enum EditorIntent {
    // Hierarchy.
    /// Change the selection of scene objects.
    Select {
        ids: Vec<ObjectId>,
        mode: SelectMode,
    },
    /// Move `child` under `parent` (`None`: to the top level). The panel has already refused loops.
    Reparent {
        child: ObjectId,
        parent: Option<ObjectId>,
    },
    Rename {
        id: ObjectId,
        name: String,
    },
    /// Add an empty object under `parent` (`None`: at the top level).
    CreateObject {
        parent: Option<ObjectId>,
    },
    Duplicate {
        id: ObjectId,
    },
    /// Remove objects (and everything under them).
    Delete {
        ids: Vec<ObjectId>,
    },
    SetActive {
        id: ObjectId,
        active: bool,
    },
    /// Frame the object in the Scene Editor's view.
    Focus {
        id: ObjectId,
    },
    /// Save the object and its children as a new prefab.
    MakePrefab {
        id: ObjectId,
    },

    // Inspector.
    SetTransform {
        id: ObjectId,
        transform: Transform,
    },
    SetTags {
        id: ObjectId,
        tags: Vec<String>,
    },
    /// Replace the component at `index` of the object's list.
    SetComponent {
        id: ObjectId,
        index: usize,
        component: Component,
    },
    AddComponent {
        id: ObjectId,
        component: Component,
    },
    RemoveComponent {
        id: ObjectId,
        index: usize,
    },

    // Logic Graph canvas, on the graph named `graph`.
    AddNode {
        graph: String,
        kind: String,
        position: [f32; 2],
    },
    /// Move nodes by `delta` in graph units (one request when the drag ends).
    MoveNodes {
        graph: String,
        nodes: Vec<u32>,
        delta: [f32; 2],
    },
    DeleteNodes {
        graph: String,
        nodes: Vec<u32>,
    },
    /// Link an output pin to an input pin; `replaces` are links the new one takes the place of
    /// (a data input takes one link, a flow output gives one), to remove first.
    Connect {
        graph: String,
        from: PinRef,
        to: PinRef,
        replaces: Vec<GraphLink>,
    },
    Disconnect {
        graph: String,
        link: GraphLink,
    },

    // Material panel.
    /// The whole material after an edit.
    SetMaterial {
        material: MaterialFields,
    },
    /// Ask the host to choose a texture file for a slot (the panel never opens a dialog).
    PickTexture {
        material: String,
        slot: TextureSlotKind,
    },

    // Game View.
    Play {
        action: PlayAction,
    },

    // Scene camera.
    SetSceneCamera {
        settings: SceneCameraSettings,
    },
    ViewPreset {
        preset: ViewPreset,
    },
    /// Frame the selection in the Scene Editor's view.
    FrameSelection,
}
