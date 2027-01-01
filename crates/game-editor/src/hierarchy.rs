//! The Hierarchy panel: the scene's objects as a tree. Click selects, a double click renames,
//! dragging a row onto another makes it that row's child (or onto the strip below the tree, a
//! top-level object), the dot at the right turns an object on or off, and a right click opens the
//! row's actions inline. Nothing is changed here: every action is returned as an [`EditorIntent`].
use std::collections::{BTreeMap, BTreeSet};

use egui::{Align2, CornerRadius, FontId, Key, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use solidcraft_game_core::{MAX_DEPTH, ObjectId, Scene};

use crate::intent::{EditorIntent, SelectMode};
use crate::style::{faded, tokens};
use crate::text::t;

/// The longest name a rename may give (hostile paste).
pub const MAX_NAME_LEN: usize = 256;
/// Rows drawn at most (a scene may hold many more objects; the filter finds them).
pub const MAX_ROWS: usize = 5000;

/// What the Hierarchy keeps between frames.
#[derive(Debug, Clone, Default)]
pub struct HierarchyState {
    /// Objects whose children are hidden.
    pub collapsed: BTreeSet<ObjectId>,
    /// Shows only objects whose name contains this (case ignored), as a flat list.
    pub filter: String,
    /// The object being renamed and the name typed so far.
    renaming: Option<(ObjectId, String, bool)>,
    /// The object whose actions are open under its row.
    actions_for: Option<ObjectId>,
    /// The object being dragged to a new parent.
    dragging: Option<ObjectId>,
    /// Where each row was drawn in the last frame.
    rows: Vec<(ObjectId, Rect)>,
}

impl HierarchyState {
    /// The object being dragged, if any.
    pub fn dragging(&self) -> Option<ObjectId> {
        self.dragging
    }

    /// The object being renamed, if any.
    pub fn renaming(&self) -> Option<ObjectId> {
        self.renaming.as_ref().map(|r| r.0)
    }

    /// The object whose actions are open, if any.
    pub fn actions_open_for(&self) -> Option<ObjectId> {
        self.actions_for
    }

    /// Where `id`'s row was drawn in the last frame.
    pub fn row_rect(&self, id: ObjectId) -> Option<Rect> {
        self.rows.iter().find(|r| r.0 == id).map(|r| r.1)
    }

    /// Starts renaming `id` (F2 or a host's menu).
    pub fn start_rename(&mut self, scene: &Scene, id: ObjectId) {
        if let Some(o) = scene.get(id) {
            self.renaming = Some((id, o.name.clone(), true));
            self.actions_for = None;
        }
    }
}

/// The row actions, in the order they are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowAction {
    Rename,
    AddChild,
    Duplicate,
    MakePrefab,
    Focus,
    Delete,
}

impl RowAction {
    const ALL: [RowAction; 6] =
        [RowAction::Rename, RowAction::AddChild, RowAction::Duplicate, RowAction::MakePrefab, RowAction::Focus, RowAction::Delete];

    fn name(self) -> &'static str {
        match self {
            RowAction::Rename => "rename",
            RowAction::AddChild => "add_child",
            RowAction::Duplicate => "duplicate",
            RowAction::MakePrefab => "make_prefab",
            RowAction::Focus => "focus",
            RowAction::Delete => "delete",
        }
    }

    fn label(self) -> &'static str {
        match self {
            RowAction::Rename => t("game_editor.hierarchy.rename"),
            RowAction::AddChild => t("game_editor.hierarchy.add_child"),
            RowAction::Duplicate => t("game_editor.hierarchy.duplicate"),
            RowAction::MakePrefab => t("game_editor.hierarchy.make_prefab"),
            RowAction::Focus => t("game_editor.hierarchy.focus"),
            RowAction::Delete => t("game_editor.hierarchy.delete"),
        }
    }
}

/// The scene's tree, worked out once a frame: children in scene order, and the rows to draw.
struct Tree {
    children: BTreeMap<Option<ObjectId>, Vec<ObjectId>>,
    parent: BTreeMap<ObjectId, Option<ObjectId>>,
}

impl Tree {
    fn of(scene: &Scene) -> Tree {
        let ids: BTreeSet<ObjectId> = scene.objects.iter().map(|o| o.id).collect();
        let mut children: BTreeMap<Option<ObjectId>, Vec<ObjectId>> = BTreeMap::new();
        let mut parent = BTreeMap::new();
        for o in &scene.objects {
            // A parent that is missing (a hostile file) puts the object at the top level.
            let p = o.parent.filter(|p| ids.contains(p) && *p != o.id);
            children.entry(p).or_default().push(o.id);
            parent.insert(o.id, p);
        }
        Tree { children, parent }
    }

    fn children(&self, id: Option<ObjectId>) -> &[ObjectId] {
        self.children.get(&id).map_or(&[], Vec::as_slice)
    }

    /// Whether `node` is `ancestor` or lies under it.
    fn is_within(&self, node: ObjectId, ancestor: ObjectId) -> bool {
        let mut at = Some(node);
        for _ in 0..=MAX_DEPTH {
            match at {
                Some(a) if a == ancestor => return true,
                Some(a) => at = self.parent.get(&a).copied().flatten(),
                None => return false,
            }
        }
        // A chain deeper than any scene may hold: treat as inside, so no drop makes it worse.
        true
    }

    /// The rows in drawing order with their depth, skipping collapsed subtrees; bounded and safe
    /// against loops.
    fn rows(&self, collapsed: &BTreeSet<ObjectId>) -> Vec<(ObjectId, usize)> {
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        let mut stack: Vec<(ObjectId, usize)> = self.children(None).iter().rev().map(|id| (*id, 0)).collect();
        while let Some((id, depth)) = stack.pop() {
            if out.len() >= MAX_ROWS || !seen.insert(id) {
                continue;
            }
            out.push((id, depth));
            if depth < MAX_DEPTH && !collapsed.contains(&id) {
                stack.extend(self.children(Some(id)).iter().rev().map(|c| (*c, depth + 1)));
            }
        }
        out
    }
}

/// The Hierarchy panel for one scene.
pub struct Hierarchy<'a> {
    scene: &'a Scene,
    selection: &'a [ObjectId],
}

impl<'a> Hierarchy<'a> {
    pub fn new(scene: &'a Scene, selection: &'a [ObjectId]) -> Self {
        Hierarchy { scene, selection }
    }

    /// Draws the panel into `ui` and returns what the person asked for this frame.
    pub fn show(self, ui: &mut Ui, state: &mut HierarchyState) -> Vec<EditorIntent> {
        let mut out = Vec::new();
        let tk = tokens();
        let tree = Tree::of(self.scene);
        let panel_top = ui.cursor().min;

        // Drop state that refers to objects that are gone.
        if state.renaming.as_ref().is_some_and(|r| self.scene.get(r.0).is_none()) {
            state.renaming = None;
        }
        if state.actions_for.is_some_and(|id| self.scene.get(id).is_none()) {
            state.actions_for = None;
        }
        if state.dragging.is_some_and(|id| self.scene.get(id).is_none()) {
            state.dragging = None;
        }

        // The panel's width, fixed before anything is laid out, so a long label cannot widen it.
        let width = ui.available_width().max(60.0);
        ui.horizontal(|ui| {
            ui.set_max_width(width);
            let add = ui.button(t("game_editor.hierarchy.add_object"));
            solidcraft_ui_registry::publish_target("game_editor.hierarchy.add_object", add.rect);
            if add.clicked() {
                out.push(EditorIntent::CreateObject { parent: None });
            }
            let filter = ui.add(
                egui::TextEdit::singleline(&mut state.filter)
                    .hint_text(t("game_editor.hierarchy.filter"))
                    .desired_width(ui.available_width().max(40.0)),
            );
            solidcraft_ui_registry::publish_target("game_editor.hierarchy.filter", filter.rect);
        });
        if state.filter.len() > MAX_NAME_LEN {
            state.filter.truncate(floor_char_boundary(&state.filter, MAX_NAME_LEN));
        }

        let rows: Vec<(ObjectId, usize)> = if state.filter.trim().is_empty() {
            tree.rows(&state.collapsed)
        } else {
            let needle = state.filter.trim().to_lowercase();
            self.scene.objects.iter().filter(|o| o.name.to_lowercase().contains(&needle)).take(MAX_ROWS).map(|o| (o.id, 0)).collect()
        };

        let pointer = ui.input(|i| i.pointer.interact_pos());
        let released = ui.input(|i| i.pointer.any_released());
        let modifiers = ui.input(|i| i.modifiers);
        let row_h = tk.control_height.max(18.0);
        let indent = tk.space_16;
        let mut drawn = Vec::with_capacity(rows.len());

        // Which row a drop would land on, from last frame's rects (the pointer is over one now).
        let drop_target = state.dragging.and_then(|dragged| {
            let p = pointer?;
            let (target, _) = state.rows.iter().find(|(_, r)| r.contains(p))?;
            (!tree.is_within(*target, dragged) && tree.parent.get(&dragged).copied().flatten() != Some(*target)).then_some(*target)
        });

        if rows.is_empty() {
            ui.label(egui::RichText::new(t("game_editor.hierarchy.empty")).color(tk.text_dim));
        }

        for (id, depth) in rows {
            let Some(object) = self.scene.get(id) else { continue };
            let selected = self.selection.contains(&id);
            let (rect, row) = ui.allocate_exact_size(vec2(width, row_h), Sense::click_and_drag());
            drawn.push((id, rect));
            solidcraft_ui_registry::publish_target(&format!("game_editor.hierarchy.row.{}", id.0), rect);

            let x0 = rect.left() + tk.space_4 + indent * depth as f32;
            let has_children = !tree.children(Some(id)).is_empty();
            let fold_rect = Rect::from_center_size(pos2(x0 + indent * 0.5, rect.center().y), Vec2::splat(row_h * 0.8));
            let eye_rect = Rect::from_center_size(pos2(rect.right() - row_h * 0.6, rect.center().y), Vec2::splat(row_h * 0.8));
            let fold = has_children && state.filter.trim().is_empty();
            let fold_resp = fold.then(|| ui.interact(fold_rect, ui.scope_id().with(("fold", id.0)), Sense::click()));
            let eye_resp = ui.interact(eye_rect, ui.scope_id().with(("active", id.0)), Sense::click());
            solidcraft_ui_registry::publish_target(&format!("game_editor.hierarchy.active.{}", id.0), eye_rect);
            if fold {
                solidcraft_ui_registry::publish_target(&format!("game_editor.hierarchy.fold.{}", id.0), fold_rect);
            }

            // Background: selection, drop target, hover.
            let painter = ui.painter();
            let radius = CornerRadius::same(tk.radius_sm);
            if selected {
                painter.rect_filled(rect, radius, tk.accent_soft);
            } else if row.hovered() && state.dragging.is_none() {
                painter.rect_filled(rect, radius, tk.hover);
            }
            if drop_target == Some(id) {
                painter.rect_stroke(rect, radius, Stroke::new(1.5, tk.accent), StrokeKind::Inside);
            }
            if state.dragging == Some(id) {
                painter.rect_stroke(rect, radius, Stroke::new(1.0, faded(tk.accent, 0.6)), StrokeKind::Inside);
            }

            // Fold arrow.
            if fold {
                let collapsed = state.collapsed.contains(&id);
                let c = fold_rect.center();
                let s = row_h * 0.18;
                let points = if collapsed {
                    vec![pos2(c.x - s * 0.6, c.y - s), pos2(c.x + s, c.y), pos2(c.x - s * 0.6, c.y + s)]
                } else {
                    vec![pos2(c.x - s, c.y - s * 0.6), pos2(c.x + s, c.y - s * 0.6), pos2(c.x, c.y + s)]
                };
                painter.add(egui::Shape::convex_polygon(points, tk.text_dim, Stroke::NONE));
            }

            // Active dot.
            let dot_r = row_h * 0.16;
            if object.active {
                painter.circle_filled(eye_rect.center(), dot_r, tk.text_dim);
            } else {
                painter.circle_stroke(eye_rect.center(), dot_r, Stroke::new(1.0, faded(tk.text_dim, 0.6)));
            }

            // Name, or the rename field.
            let text_x = x0 + indent + tk.space_2;
            let renaming_this = state.renaming.as_ref().is_some_and(|r| r.0 == id);
            if renaming_this {
                let field_rect = Rect::from_min_max(pos2(text_x, rect.top() + 1.0), pos2(eye_rect.left() - tk.space_4, rect.bottom() - 1.0));
                if let Some((_, buffer, first)) = state.renaming.as_mut() {
                    let resp = ui.put(field_rect, egui::TextEdit::singleline(buffer).id(ui.scope_id().with(("rename", id.0))));
                    solidcraft_ui_registry::publish_target("game_editor.hierarchy.rename_field", field_rect);
                    if *first {
                        resp.request_focus();
                        *first = false;
                    }
                    let escape = ui.input(|i| i.key_pressed(Key::Escape));
                    if escape {
                        state.renaming = None;
                    } else if resp.lost_focus() {
                        let name = buffer.trim();
                        let name = &name[..floor_char_boundary(name, MAX_NAME_LEN)];
                        if !name.is_empty() && name != object.name {
                            out.push(EditorIntent::Rename { id, name: name.to_owned() });
                        }
                        state.renaming = None;
                    }
                }
            } else {
                let mut color = if object.active { tk.text } else { tk.text_dim };
                if object.prefab.is_some() {
                    color = tk.accent;
                }
                let galley_rect = Rect::from_min_max(pos2(text_x, rect.top()), pos2(eye_rect.left() - tk.space_4, rect.bottom()));
                let painter = ui.painter().with_clip_rect(galley_rect.intersect(ui.clip_rect()));
                painter.text(pos2(text_x, rect.center().y), Align2::LEFT_CENTER, &object.name, FontId::proportional(tk.font_body), color);
            }

            // Interaction.
            if let Some(f) = &fold_resp
                && f.clicked()
            {
                if !state.collapsed.remove(&id) {
                    state.collapsed.insert(id);
                }
            } else if eye_resp.clicked() {
                out.push(EditorIntent::SetActive { id, active: !object.active });
            } else if row.double_clicked() {
                state.start_rename(self.scene, id);
            } else if row.clicked() {
                let mode = if modifiers.command || modifiers.ctrl {
                    SelectMode::Toggle
                } else if modifiers.shift {
                    SelectMode::Add
                } else {
                    SelectMode::Replace
                };
                out.push(EditorIntent::Select { ids: vec![id], mode });
            } else if row.secondary_clicked() {
                state.actions_for = if state.actions_for == Some(id) { None } else { Some(id) };
                if !selected {
                    out.push(EditorIntent::Select { ids: vec![id], mode: SelectMode::Replace });
                }
            }
            if row.drag_started() && state.renaming.is_none() {
                state.dragging = Some(id);
                state.actions_for = None;
            }

            // The actions, inline under the row.
            if state.actions_for == Some(id) {
                ui.horizontal_wrapped(|ui| {
                    ui.set_max_width(width);
                    ui.add_space(x0 - rect.left() + indent);
                    for action in RowAction::ALL {
                        let b = ui.small_button(action.label());
                        solidcraft_ui_registry::publish_target(&format!("game_editor.hierarchy.action.{}", action.name()), b.rect);
                        if b.clicked() {
                            state.actions_for = None;
                            match action {
                                RowAction::Rename => state.start_rename(self.scene, id),
                                RowAction::AddChild => out.push(EditorIntent::CreateObject { parent: Some(id) }),
                                RowAction::Duplicate => out.push(EditorIntent::Duplicate { id }),
                                RowAction::MakePrefab => out.push(EditorIntent::MakePrefab { id }),
                                RowAction::Focus => out.push(EditorIntent::Focus { id }),
                                RowAction::Delete => out.push(EditorIntent::Delete { ids: vec![id] }),
                            }
                        }
                    }
                });
            }
        }

        // The strip that makes a dragged object top-level.
        let (zone, _) = ui.allocate_exact_size(vec2(width, row_h * 1.5), Sense::hover());
        solidcraft_ui_registry::publish_target("game_editor.hierarchy.root_zone", zone);
        if let Some(dragged) = state.dragging {
            let over = pointer.is_some_and(|p| zone.contains(p));
            let is_root = tree.parent.get(&dragged).copied().flatten().is_none();
            let color = if over && !is_root { tk.accent } else { faded(tk.text_dim, 0.6) };
            ui.painter().rect_stroke(zone.shrink(2.0), CornerRadius::same(tk.radius_sm), Stroke::new(1.0, color), StrokeKind::Inside);
            ui.painter().text(
                zone.center(),
                Align2::CENTER_CENTER,
                t("game_editor.hierarchy.drop_to_root"),
                FontId::proportional(tk.font_small),
                color,
            );
            if released {
                if let Some(target) = drop_target {
                    out.push(EditorIntent::Reparent { child: dragged, parent: Some(target) });
                } else if over && !is_root {
                    out.push(EditorIntent::Reparent { child: dragged, parent: None });
                }
                state.dragging = None;
            }
        } else if released {
            state.dragging = None;
        }

        // Keyboard, while the pointer is over the panel and no field has focus.
        let panel = Rect::from_min_max(panel_top, pos2(ui.max_rect().right(), zone.bottom()));
        let over_panel = pointer.is_some_and(|p| panel.contains(p)) || ui.input(|i| i.pointer.hover_pos()).is_some_and(|p| panel.contains(p));
        let typing = ui.memory(|m| m.focused().is_some());
        if over_panel && !typing {
            let (delete, f2, escape) =
                ui.input(|i| (i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace), i.key_pressed(Key::F2), i.key_pressed(Key::Escape)));
            if delete && !self.selection.is_empty() {
                out.push(EditorIntent::Delete { ids: self.selection.to_vec() });
            }
            if f2 && let [only] = self.selection {
                state.start_rename(self.scene, *only);
            }
            if escape {
                state.actions_for = None;
                state.dragging = None;
            }
        }
        state.rows = drawn;
        out
    }
}

/// The largest index at most `max` that starts a character of `s`.
pub(crate) fn floor_char_boundary(s: &str, max: usize) -> usize {
    if max >= s.len() {
        return s.len();
    }
    let mut at = max;
    while at > 0 && !s.is_char_boundary(at) {
        at -= 1;
    }
    at
}
