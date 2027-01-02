//! The game editor's egui panels: hierarchy, inspector, Logic Graph canvas, material panel, Game
//! View toolbar and Scene camera settings.
//!
//! Each panel is a widget drawn into a [`egui::Ui`] the host gives it (ui-egui's Game workspace
//! and windows wrap them in its own containers). A panel reads the session's data and returns
//! [`EditorIntent`]s; it never changes the scene, a graph or a material itself, so the session
//! (`game-session`) can make every edit undoable and share it with the other windows.
//!
//! Colours and sizes come from the theme's tokens, labels from the message catalogs, and every
//! control publishes a named handle to the widget registry (`game_editor.*`) for tests, scenarios
//! and the control channel.
//!
//! Part of SolidCraft's game engine: see GameEngine.md and docs/game-engine/wiki/editor.md.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

mod fields;
pub mod game_view;
pub mod graph_canvas;
pub mod graph_model;
pub mod hierarchy;
pub mod inspector;
mod intent;
pub mod json_edit;
pub mod material;
pub mod scene_camera;
pub mod script;
mod style;
mod text;

pub use game_view::{FrameStats, GameViewToolbar, GameViewToolbarState, PlayAction, PlayState, PlayStatus};
pub use graph_canvas::{GraphCanvas, GraphCanvasState, Problem, node_palette};
pub use graph_model::{ColorRole, GraphDoc, GraphLink, GraphNode, ModelError, NodeDesc, NodeLibrary, PinDesc, PinRef};
pub use hierarchy::{Hierarchy, HierarchyState};
pub use inspector::{ComponentTemplate, Inspector, InspectorConfig, InspectorState};
pub use intent::{EditorIntent, SelectMode};
pub use json_edit::FieldHint;
pub use material::{
    AlphaMode, MaterialFields, MaterialPanel, MaterialPanelState, MaterialPreview, PhysicalFields, TextureSlot, TextureSlotKind, UvProjection,
};
pub use scene_camera::{CameraProjection, NavigationMode, SceneCameraPanel, SceneCameraSettings, SnapSettings, ViewPreset};
pub use script::{MAX_SCRIPT_LEN, ScriptEditor, ScriptEditorState, api_lines};

#[cfg(test)]
mod tests;
