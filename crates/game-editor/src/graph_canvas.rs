//! The Logic Graph canvas: a grid that pans (middle or right drag) and zooms (wheel, pinch) about
//! the pointer, nodes drawn from their [`NodeDesc`] with typed, coloured pins, links dragged from
//! pin to pin (checked with [`NodeLibrary::can_link`]), box selection, a minimap that moves the
//! view, and problem highlights. It edits nothing: moves, links and deletions come back as
//! [`EditorIntent`]s, one per finished gesture.
//!
//! Pan and zoom are the canvas's own 2D view, not a 3D camera; hosts that give every canvas the
//! same navigation (ui-egui's `navigation::handle`) can drive [`GraphCanvasState::pan`] and
//! [`GraphCanvasState::zoom_about`] themselves and turn [`GraphCanvas::own_navigation`] off.
use std::collections::BTreeSet;

use egui::epaint::CubicBezierShape;
use egui::{Align2, Color32, CornerRadius, FontId, Key, PointerButton, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use serde::{Deserialize, Serialize};

use crate::graph_model::{ColorRole, GraphDoc, GraphLink, GraphNode, NodeDesc, NodeLibrary, PinRef};
use crate::intent::EditorIntent;
use crate::style::{faded, tokens};
use crate::text::{fill, t};

/// Node width, header height, pin row height and bottom padding, in graph units.
pub const NODE_WIDTH: f32 = 180.0;
pub const HEADER: f32 = 26.0;
pub const ROW: f32 = 22.0;
pub const PADDING: f32 = 8.0;
/// Grid spacing in graph units (a major line every fifth).
pub const GRID: f32 = 20.0;
/// How far from a pin's centre (screen pixels) still grabs it.
pub const PIN_GRAB: f32 = 9.0;
pub const MIN_ZOOM: f32 = 0.2;
pub const MAX_ZOOM: f32 = 3.0;
/// The minimap's size in screen pixels.
pub const MINIMAP: Vec2 = vec2(168.0, 112.0);

/// A node (or one of its pins) the host wants marked: a compile error, a runtime error.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Problem {
    pub node: u32,
    pub pin: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
enum Drag {
    #[default]
    None,
    /// Moving the selected nodes by `delta` graph units so far.
    Nodes {
        ids: Vec<u32>,
        delta: Vec2,
    },
    /// A new link from `from` (an output when `output`, else an input), and the link it was
    /// picked up from, if it was dragged off an input.
    Link {
        from: PinRef,
        output: bool,
        ty: String,
        detached: Option<GraphLink>,
    },
    /// A selection box from `start` (screen).
    Box {
        start: Pos2,
        additive: bool,
    },
    Pan,
    Minimap,
}

/// What the canvas keeps between frames: the view, the selection and the gesture under way.
#[derive(Debug, Clone)]
pub struct GraphCanvasState {
    /// Where graph (0, 0) is drawn, relative to the canvas's top-left corner, in screen pixels.
    pub pan: Vec2,
    pub zoom: f32,
    pub selected: BTreeSet<u32>,
    pub show_minimap: bool,
    drag: Drag,
    /// The canvas rect last frame.
    rect: Rect,
    /// The first frame fits the graph in view.
    framed: bool,
}

impl Default for GraphCanvasState {
    fn default() -> Self {
        GraphCanvasState {
            pan: vec2(40.0, 40.0),
            zoom: 1.0,
            selected: BTreeSet::new(),
            show_minimap: true,
            drag: Drag::None,
            rect: Rect::NOTHING,
            framed: false,
        }
    }
}

impl GraphCanvasState {
    /// A graph point on screen.
    pub fn to_screen(&self, p: [f32; 2]) -> Pos2 {
        self.rect.min + self.pan + vec2(p[0], p[1]) * self.zoom
    }

    /// A screen point in graph units.
    pub fn to_graph(&self, p: Pos2) -> [f32; 2] {
        let g = (p - self.rect.min - self.pan) / self.zoom.max(MIN_ZOOM);
        [g.x, g.y]
    }

    /// The graph point at the middle of the view: where the palette puts new nodes.
    pub fn view_center(&self) -> [f32; 2] {
        if self.rect.is_positive() { self.to_graph(self.rect.center()) } else { [0.0, 0.0] }
    }

    /// Zooms by `factor` keeping the graph point under `at` (screen) where it is.
    pub fn zoom_about(&mut self, at: Pos2, factor: f32) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        let g = self.to_graph(at);
        self.zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        self.pan = at - self.rect.min - vec2(g[0], g[1]) * self.zoom;
    }

    /// Fits every node in view.
    pub fn frame_all(&mut self, doc: &GraphDoc, library: &NodeLibrary) {
        let Some(bounds) = graph_bounds(doc, library) else { return };
        if !self.rect.is_positive() {
            return;
        }
        let margin = 40.0;
        let avail = (self.rect.size() - Vec2::splat(2.0 * margin)).max(Vec2::splat(1.0));
        self.zoom = (avail.x / bounds.width().max(1.0)).min(avail.y / bounds.height().max(1.0)).clamp(MIN_ZOOM, 1.0);
        self.pan = self.rect.size() / 2.0 - bounds.center().to_vec2() * self.zoom;
    }

    /// A gesture is under way.
    pub fn is_dragging(&self) -> bool {
        self.drag != Drag::None
    }
}

/// A node's size in graph units.
pub fn node_size(desc: Option<&NodeDesc>) -> Vec2 {
    let rows = desc.map_or(0, |d| d.inputs.len().max(d.outputs.len())).max(1);
    vec2(NODE_WIDTH, HEADER + ROW * rows as f32 + PADDING)
}

/// A pin's centre in graph units.
fn pin_pos(node: &GraphNode, index: usize, output: bool) -> [f32; 2] {
    let x = if output { node.position[0] + NODE_WIDTH } else { node.position[0] };
    [x, node.position[1] + HEADER + ROW * (index as f32 + 0.5)]
}

/// The rectangle every node covers, in graph units.
fn graph_bounds(doc: &GraphDoc, library: &NodeLibrary) -> Option<Rect> {
    doc.nodes.iter().map(|n| Rect::from_min_size(pos2(n.position[0], n.position[1]), node_size(library.get(&n.kind)))).reduce(|a, b| a.union(b))
}

/// What is under a screen point.
#[derive(Debug, Clone, PartialEq)]
enum Hit {
    Pin { pin: PinRef, output: bool, ty: String },
    Node(u32),
    Minimap,
    Empty,
}

/// The canvas for one graph.
pub struct GraphCanvas<'a> {
    library: &'a NodeLibrary,
    doc: &'a GraphDoc,
    problems: &'a [Problem],
    own_navigation: bool,
}

impl<'a> GraphCanvas<'a> {
    pub fn new(library: &'a NodeLibrary, doc: &'a GraphDoc) -> Self {
        GraphCanvas { library, doc, problems: &[], own_navigation: true }
    }

    /// Nodes and pins to mark as having problems.
    pub fn problems(mut self, problems: &'a [Problem]) -> Self {
        self.problems = problems;
        self
    }

    /// Whether the canvas pans and zooms from the wheel and drags itself (on by default).
    pub fn own_navigation(mut self, on: bool) -> Self {
        self.own_navigation = on;
        self
    }

    fn minimap_rect(&self, state: &GraphCanvasState) -> Option<Rect> {
        let size = MINIMAP.min(state.rect.size() * 0.4);
        (state.show_minimap && size.x > 40.0 && size.y > 30.0).then(|| Rect::from_min_size(state.rect.max - size - Vec2::splat(8.0), size))
    }

    fn hit(&self, state: &GraphCanvasState, p: Pos2) -> Hit {
        if self.minimap_rect(state).is_some_and(|r| r.contains(p)) {
            return Hit::Minimap;
        }
        let grab = PIN_GRAB.max(PIN_GRAB * state.zoom);
        for node in self.doc.nodes.iter().rev() {
            let Some(desc) = self.library.get(&node.kind) else { continue };
            for (output, pins) in [(true, &desc.outputs), (false, &desc.inputs)] {
                for (i, pin) in pins.iter().enumerate() {
                    if pin.constant {
                        continue;
                    }
                    if state.to_screen(pin_pos(node, i, output)).distance(p) <= grab {
                        return Hit::Pin { pin: PinRef::new(node.id, &pin.name), output, ty: pin.ty.clone() };
                    }
                }
            }
        }
        for node in self.doc.nodes.iter().rev() {
            let size = node_size(self.library.get(&node.kind)) * state.zoom;
            if Rect::from_min_size(state.to_screen(node.position), size).contains(p) {
                return Hit::Node(node.id);
            }
        }
        Hit::Empty
    }

    /// The type of a pin of a placed node.
    fn pin_type(&self, pin: &PinRef, output: bool) -> Option<&str> {
        let node = self.doc.node(pin.node)?;
        let desc = self.library.get(&node.kind)?;
        let p = if output { desc.output(&pin.pin) } else { desc.input(&pin.pin) }?;
        Some(p.ty.as_str())
    }

    /// The links a new link `from → to` replaces: the input's link if it is a data pin, the
    /// output's if it is a flow pin.
    fn replaced(&self, from: &PinRef, to: &PinRef, ty: &str) -> Vec<GraphLink> {
        let flow = ty == self.library.flow_type;
        self.doc.links.iter().filter(|l| if flow { &l.from == from } else { &l.to == to }).cloned().collect()
    }

    /// The Connect for a drop of a link dragged from `a` on `b`, if the two may be linked.
    fn connect(&self, a: (&PinRef, bool), b: (&PinRef, bool)) -> Option<(PinRef, PinRef, Vec<GraphLink>)> {
        if a.1 == b.1 || a.0.node == b.0.node {
            return None;
        }
        let (from, to) = if a.1 { (a.0, b.0) } else { (b.0, a.0) };
        let (ft, tt) = (self.pin_type(from, true)?, self.pin_type(to, false)?);
        if !self.library.can_link(ft, tt) {
            return None;
        }
        let link = GraphLink { from: from.clone(), to: to.clone() };
        if self.doc.links.contains(&link) {
            return None;
        }
        Some((from.clone(), to.clone(), self.replaced(from, to, ft)))
    }

    fn role_color(role: ColorRole) -> Color32 {
        let tk = tokens();
        match role {
            ColorRole::Flow => tk.text,
            ColorRole::Bool => tk.axis_x,
            ColorRole::Number => tk.accent,
            ColorRole::Vector => tk.axis_y,
            ColorRole::Text => tk.warning,
            ColorRole::Object => tk.sketch_accent,
            ColorRole::Any => tk.text_dim,
            ColorRole::Other => tk.render_accent,
        }
    }

    fn pin_role(&self, pin: &PinRef, output: bool) -> ColorRole {
        self.doc
            .node(pin.node)
            .and_then(|n| self.library.get(&n.kind))
            .and_then(|d| if output { d.output(&pin.pin) } else { d.input(&pin.pin) })
            .map_or(ColorRole::Any, |p| p.role)
    }

    fn link_shape(a: Pos2, b: Pos2, zoom: f32, color: Color32) -> CubicBezierShape {
        let bend = ((b.x - a.x).abs() * 0.5).max(40.0 * zoom);
        CubicBezierShape::from_points_stroke(
            [a, a + vec2(bend, 0.0), b - vec2(bend, 0.0), b],
            false,
            Color32::TRANSPARENT,
            Stroke::new((2.0 * zoom).clamp(1.0, 4.0), color),
        )
    }

    /// Draws the canvas filling `ui`'s available space and returns this frame's intents.
    pub fn show(self, ui: &mut Ui, state: &mut GraphCanvasState) -> Vec<EditorIntent> {
        let mut out = Vec::new();
        let size = ui.available_size().max(vec2(120.0, 90.0));
        let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
        state.rect = rect;
        solidcraft_ui_registry::publish_target("game_editor.graph.canvas", rect);
        if !state.framed {
            state.framed = true;
            state.frame_all(self.doc, self.library);
        }
        state.selected.retain(|id| self.doc.node(*id).is_some());
        let graph = self.doc.name.clone();
        let (pointer, hover, modifiers) = ui.input(|i| (i.pointer.interact_pos(), i.pointer.hover_pos(), i.modifiers));

        // Navigation: wheel and pinch zoom about the pointer.
        if self.own_navigation
            && let Some(h) = hover.filter(|h| rect.contains(*h))
        {
            let (scroll, pinch) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
            let mut factor = pinch;
            if scroll != 0.0 && !modifiers.command {
                factor *= (1.0 + scroll * 0.0015).clamp(0.5, 2.0);
            }
            if (factor - 1.0).abs() > 1e-4 {
                state.zoom_about(h, factor);
            }
        }

        // Gestures.
        if resp.drag_started() {
            let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(rect.center());
            let pan_button = resp.dragged_by(PointerButton::Middle) || resp.dragged_by(PointerButton::Secondary);
            state.drag = if pan_button && self.own_navigation {
                Drag::Pan
            } else if !resp.dragged_by(PointerButton::Primary) {
                Drag::None
            } else {
                match self.hit(state, origin) {
                    Hit::Pin { pin, output: true, ty } => Drag::Link { from: pin, output: true, ty, detached: None },
                    Hit::Pin { pin, output: false, ty } => {
                        // Dragging off a linked input picks its link up from the other end.
                        match self.doc.links.iter().find(|l| l.to == pin) {
                            Some(l) => {
                                let ty = self.pin_type(&l.from, true).unwrap_or(&ty).to_owned();
                                Drag::Link { from: l.from.clone(), output: true, ty, detached: Some(l.clone()) }
                            }
                            None => Drag::Link { from: pin, output: false, ty, detached: None },
                        }
                    }
                    Hit::Node(id) => {
                        if !state.selected.contains(&id) {
                            if !modifiers.shift {
                                state.selected.clear();
                            }
                            state.selected.insert(id);
                        }
                        Drag::Nodes { ids: state.selected.iter().copied().collect(), delta: Vec2::ZERO }
                    }
                    Hit::Minimap => Drag::Minimap,
                    Hit::Empty => Drag::Box { start: origin, additive: modifiers.shift },
                }
            };
        }
        if resp.dragged() {
            let d = resp.drag_delta();
            match &mut state.drag {
                Drag::Nodes { delta, .. } => *delta += d / state.zoom.max(MIN_ZOOM),
                Drag::Pan => state.pan += d,
                _ => {}
            }
            if state.drag == Drag::Minimap
                && let Some(p) = pointer
            {
                self.minimap_move(state, p);
            }
        }
        if resp.drag_stopped() {
            match std::mem::take(&mut state.drag) {
                Drag::Nodes { ids, delta } => {
                    if delta.length() > 0.0 && !ids.is_empty() {
                        out.push(EditorIntent::MoveNodes { graph: graph.clone(), nodes: ids, delta: [delta.x, delta.y] });
                    }
                }
                Drag::Link { from, output, detached, .. } => {
                    let target = pointer.map(|p| self.hit(state, p));
                    let made = match &target {
                        Some(Hit::Pin { pin, output: o, .. }) => self.connect((&from, output), (pin, *o)),
                        _ => None,
                    };
                    match (made, detached) {
                        (Some((f, to, mut replaces)), detached) => {
                            if let Some(d) = detached
                                && !replaces.contains(&d)
                                && d.to != to
                            {
                                replaces.push(d);
                            }
                            out.push(EditorIntent::Connect { graph: graph.clone(), from: f, to, replaces });
                        }
                        (None, Some(d)) => {
                            let back_on_same = matches!(&target, Some(Hit::Pin { pin, output: false, .. }) if *pin == d.to);
                            if !back_on_same {
                                out.push(EditorIntent::Disconnect { graph: graph.clone(), link: d });
                            }
                        }
                        (None, None) => {}
                    }
                }
                Drag::Box { start, additive } => {
                    if let Some(end) = pointer {
                        let area = Rect::from_two_pos(start, end);
                        if !additive {
                            state.selected.clear();
                        }
                        for n in &self.doc.nodes {
                            let r = Rect::from_min_size(state.to_screen(n.position), node_size(self.library.get(&n.kind)) * state.zoom);
                            if area.intersects(r) {
                                state.selected.insert(n.id);
                            }
                        }
                    }
                }
                Drag::Pan | Drag::Minimap | Drag::None => {}
            }
        }
        if resp.clicked()
            && let Some(p) = pointer
        {
            match self.hit(state, p) {
                Hit::Node(id) => {
                    if modifiers.shift || modifiers.command {
                        if !state.selected.remove(&id) {
                            state.selected.insert(id);
                        }
                    } else {
                        state.selected = BTreeSet::from([id]);
                    }
                }
                Hit::Minimap => self.minimap_move(state, p),
                Hit::Pin { .. } => {}
                Hit::Empty => {
                    if modifiers.alt {
                        if let Some(link) = self.link_near(state, p) {
                            out.push(EditorIntent::Disconnect { graph: graph.clone(), link });
                        }
                    } else if !modifiers.shift {
                        state.selected.clear();
                    }
                }
            }
        }
        if resp.secondary_clicked()
            && let Some(p) = pointer
            && let Hit::Pin { pin, output, .. } = self.hit(state, p)
        {
            // A right click on a pin removes its links.
            for l in self.doc.links.iter().filter(|l| if output { l.from == pin } else { l.to == pin }) {
                out.push(EditorIntent::Disconnect { graph: graph.clone(), link: l.clone() });
            }
        }

        // Keys while the pointer is over the canvas and no field has focus.
        let typing = ui.memory(|m| m.focused().is_some());
        if hover.is_some_and(|h| rect.contains(h)) && !typing {
            let (delete, frame, all) = ui.input(|i| {
                (
                    i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace),
                    i.key_pressed(Key::F) && !i.modifiers.command,
                    i.key_pressed(Key::A) && i.modifiers.command,
                )
            });
            if delete && !state.selected.is_empty() {
                out.push(EditorIntent::DeleteNodes { graph: graph.clone(), nodes: state.selected.iter().copied().collect() });
            }
            if frame {
                state.frame_all(self.doc, self.library);
            }
            if all {
                state.selected = self.doc.nodes.iter().map(|n| n.id).collect();
            }
        }

        self.paint(ui, state, rect, pointer);
        solidcraft_ui_registry::publish_count("game_editor.graph.zoom", f64::from(state.zoom));
        solidcraft_ui_registry::publish_count("game_editor.graph.selected", state.selected.len() as f64);
        out
    }

    /// The link whose curve passes within a few pixels of `p`.
    fn link_near(&self, state: &GraphCanvasState, p: Pos2) -> Option<GraphLink> {
        self.doc
            .links
            .iter()
            .find(|l| {
                let (Some(a), Some(b)) = (self.pin_screen(state, &l.from, true), self.pin_screen(state, &l.to, false)) else { return false };
                let shape = Self::link_shape(a, b, state.zoom, Color32::TRANSPARENT);
                (0..=24).any(|i| shape.sample(i as f32 / 24.0).distance(p) < 6.0)
            })
            .cloned()
    }

    fn pin_screen(&self, state: &GraphCanvasState, pin: &PinRef, output: bool) -> Option<Pos2> {
        let node = self.doc.node(pin.node)?;
        let desc = self.library.get(&node.kind)?;
        let list = if output { &desc.outputs } else { &desc.inputs };
        let i = list.iter().position(|p| p.name == pin.pin)?;
        Some(state.to_screen(pin_pos(node, i, output)))
    }

    /// The minimap's frame: every node and the view, with the scale and offset that fit it.
    fn minimap_frame(&self, state: &GraphCanvasState, map: Rect) -> (Rect, f32, Vec2) {
        let view = Rect::from_two_pos(state.to_graph(state.rect.min).into(), state.to_graph(state.rect.max).into());
        let world = graph_bounds(self.doc, self.library).map_or(view, |b| b.union(view)).expand(40.0);
        let scale = (map.width() / world.width().max(1.0)).min(map.height() / world.height().max(1.0));
        let offset = map.center().to_vec2() - world.center().to_vec2() * scale;
        (world, scale, offset)
    }

    /// Centres the view on the graph point under `p` in the minimap.
    fn minimap_move(&self, state: &mut GraphCanvasState, p: Pos2) {
        let Some(map) = self.minimap_rect(state) else { return };
        let (_, scale, offset) = self.minimap_frame(state, map);
        if scale <= 0.0 {
            return;
        }
        let g = (p.to_vec2() - offset) / scale;
        state.pan = state.rect.size() / 2.0 - g * state.zoom;
    }

    fn paint(&self, ui: &mut Ui, state: &GraphCanvasState, rect: Rect, pointer: Option<Pos2>) {
        let tk = tokens();
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, CornerRadius::ZERO, tk.viewport_bottom);

        // Grid.
        let step = GRID * state.zoom;
        if step >= 6.0 {
            let origin = rect.min + state.pan;
            let first = |o: f32, lo: f32| ((lo - o) / step).floor() as i64;
            let (x0, y0) = (first(origin.x, rect.left()), first(origin.y, rect.top()));
            let (nx, ny) = ((rect.width() / step) as i64 + 2, (rect.height() / step) as i64 + 2);
            for i in x0..x0 + nx.min(2000) {
                let x = origin.x + i as f32 * step;
                let c = if i % 5 == 0 { tk.grid_major } else { tk.grid };
                painter.line_segment([pos2(x, rect.top()), pos2(x, rect.bottom())], Stroke::new(1.0, c));
            }
            for j in y0..y0 + ny.min(2000) {
                let y = origin.y + j as f32 * step;
                let c = if j % 5 == 0 { tk.grid_major } else { tk.grid };
                painter.line_segment([pos2(rect.left(), y), pos2(rect.right(), y)], Stroke::new(1.0, c));
            }
        }

        // Links.
        let problem_nodes: BTreeSet<u32> = self.problems.iter().map(|p| p.node).collect();
        for l in &self.doc.links {
            let (Some(a), Some(b)) = (self.pin_screen(state, &l.from, true), self.pin_screen(state, &l.to, false)) else { continue };
            let dragging_away = matches!(&state.drag, Drag::Link { detached: Some(d), .. } if d == l);
            let color = Self::role_color(self.pin_role(&l.from, true));
            painter.add(Self::link_shape(a, b, state.zoom, if dragging_away { faded(color, 0.25) } else { color }));
        }

        // Nodes.
        let moving: (BTreeSet<u32>, Vec2) = match &state.drag {
            Drag::Nodes { ids, delta } => (ids.iter().copied().collect(), *delta),
            _ => (BTreeSet::new(), Vec2::ZERO),
        };
        let font = FontId::proportional((tk.font_small * state.zoom).clamp(6.0, 40.0));
        let title_font = FontId::proportional((tk.font_body * state.zoom).clamp(6.0, 48.0));
        let radius = CornerRadius::same((f32::from(tk.radius_md) * state.zoom).clamp(1.0, 24.0) as u8);
        for node in &self.doc.nodes {
            let desc = self.library.get(&node.kind);
            let mut shown = node.clone();
            if moving.0.contains(&node.id) {
                shown.position = [node.position[0] + moving.1.x, node.position[1] + moving.1.y];
            }
            let r = Rect::from_min_size(state.to_screen(shown.position), node_size(desc) * state.zoom);
            if !r.intersects(rect) {
                continue;
            }
            let header = Rect::from_min_size(r.min, vec2(r.width(), HEADER * state.zoom));
            solidcraft_ui_registry::publish_target(&format!("game_editor.graph.node.{}", node.id), header);
            painter.rect_filled(r, radius, tk.panel);
            let header_fill = if desc.is_some_and(|d| d.event) { tk.accent_soft } else { tk.panel_header };
            painter.rect_filled(header, radius, header_fill);
            let (outline, width) = if problem_nodes.contains(&node.id) || desc.is_none() {
                (tk.error, 2.0)
            } else if state.selected.contains(&node.id) {
                (tk.accent, 2.0)
            } else {
                (tk.border, 1.0)
            };
            painter.rect_stroke(r, radius, Stroke::new(width, outline), StrokeKind::Outside);
            let title = match desc {
                Some(d) => d.title.clone(),
                None => fill(t("game_editor.graph.unknown_node"), &[("kind", &node.kind)]),
            };
            painter.with_clip_rect(header.intersect(rect)).text(
                header.left_center() + vec2(8.0 * state.zoom, 0.0),
                Align2::LEFT_CENTER,
                title,
                title_font.clone(),
                tk.text,
            );
            let Some(desc) = desc else { continue };
            for (output, pins) in [(false, &desc.inputs), (true, &desc.outputs)] {
                for (i, pin) in pins.iter().enumerate() {
                    let c = state.to_screen(pin_pos(&shown, i, output));
                    let color = Self::role_color(pin.role);
                    let pr = PinRef::new(node.id, &pin.name);
                    let linked = self.doc.links.iter().any(|l| if output { l.from == pr } else { l.to == pr });
                    let marked = self.problems.iter().any(|p| p.node == node.id && p.pin.as_deref() == Some(pin.name.as_str()));
                    let size = (5.0 * state.zoom).clamp(2.0, 12.0);
                    if !pin.constant {
                        if pin.role == ColorRole::Flow {
                            let pts = vec![c + vec2(-size, -size), c + vec2(size, 0.0), c + vec2(-size, size)];
                            if linked {
                                painter.add(Shape::convex_polygon(pts, color, Stroke::NONE));
                            } else {
                                painter.add(Shape::closed_line(pts, Stroke::new(1.5, color)));
                            }
                        } else if linked {
                            painter.circle_filled(c, size, color);
                        } else {
                            painter.circle_stroke(c, size, Stroke::new(1.5, color));
                        }
                        if marked {
                            painter.circle_stroke(c, size + 3.0, Stroke::new(1.5, tk.error));
                        }
                        let dir = if output { "out" } else { "in" };
                        solidcraft_ui_registry::publish_target(
                            &format!("game_editor.graph.pin.{}.{dir}.{}", node.id, pin.name),
                            Rect::from_center_size(c, Vec2::splat(2.0 * size)),
                        );
                    }
                    if state.zoom >= 0.45 && !pin.label.is_empty() {
                        let (anchor, at) = if output {
                            (Align2::RIGHT_CENTER, c - vec2(10.0 * state.zoom, 0.0))
                        } else {
                            (Align2::LEFT_CENTER, c + vec2(10.0 * state.zoom, 0.0))
                        };
                        let ink = if pin.constant { tk.text_dim } else { tk.text };
                        painter.text(at, anchor, &pin.label, font.clone(), ink);
                    }
                }
            }
        }

        // The link being dragged, coloured by whether the pin under the pointer takes it.
        if let (Drag::Link { from, output, ty, .. }, Some(p)) = (&state.drag, pointer)
            && let Some(a) = self.pin_screen(state, from, *output)
        {
            let ok = match self.hit(state, p) {
                Hit::Pin { pin, output: o, .. } => Some(self.connect((from, *output), (&pin, o)).is_some()),
                _ => None,
            };
            let color = match ok {
                Some(false) => tk.error,
                _ => Self::role_color(crate::graph_model::ColorRole::for_type(ty)),
            };
            let (s, e) = if *output { (a, p) } else { (p, a) };
            painter.add(Self::link_shape(s, e, state.zoom, color));
        }

        // Selection box.
        if let (Drag::Box { start, .. }, Some(p)) = (&state.drag, pointer) {
            let b = Rect::from_two_pos(*start, p);
            painter.rect_filled(b, CornerRadius::ZERO, faded(tk.rubber_band, 0.25));
            painter.rect_stroke(b, CornerRadius::ZERO, Stroke::new(1.0, tk.rubber_band), StrokeKind::Inside);
        }

        // Minimap.
        if let Some(map) = self.minimap_rect(state) {
            solidcraft_ui_registry::publish_target("game_editor.graph.minimap", map);
            painter.rect_filled(map, CornerRadius::same(tk.radius_sm), faded(tk.panel, 0.9));
            painter.rect_stroke(map, CornerRadius::same(tk.radius_sm), Stroke::new(1.0, tk.border), StrokeKind::Inside);
            let (_, scale, offset) = self.minimap_frame(state, map);
            let to_map = |g: Pos2| pos2(g.x * scale + offset.x, g.y * scale + offset.y);
            let mp = painter.with_clip_rect(map);
            for n in &self.doc.nodes {
                let r = Rect::from_min_size(pos2(n.position[0], n.position[1]), node_size(self.library.get(&n.kind)));
                let color = if state.selected.contains(&n.id) { tk.accent } else { tk.text_dim };
                mp.rect_filled(Rect::from_two_pos(to_map(r.min), to_map(r.max)), CornerRadius::ZERO, color);
            }
            let view = Rect::from_two_pos(state.to_graph(rect.min).into(), state.to_graph(rect.max).into());
            mp.rect_stroke(
                Rect::from_two_pos(to_map(view.min), to_map(view.max)),
                CornerRadius::ZERO,
                Stroke::new(1.0, tk.accent),
                StrokeKind::Inside,
            );
        }
    }
}

/// The node palette: a search field and the library's kinds by category. A click adds the kind at
/// the middle of the canvas's view.
pub fn node_palette(ui: &mut Ui, library: &NodeLibrary, graph: &str, canvas: &GraphCanvasState, search: &mut String) -> Vec<EditorIntent> {
    let mut out = Vec::new();
    let tk = tokens();
    let r = ui.add(egui::TextEdit::singleline(search).hint_text(t("game_editor.graph.search")).desired_width(ui.available_width()));
    solidcraft_ui_registry::publish_target("game_editor.graph.search", r.rect);
    if search.len() > 128 {
        search.truncate(crate::hierarchy::floor_char_boundary(search, 128));
    }
    let needle = search.trim().to_lowercase();
    let matches = |n: &NodeDesc| needle.is_empty() || n.title.to_lowercase().contains(&needle) || n.kind.to_lowercase().contains(&needle);
    let mut any = false;
    for category in library.categories() {
        let nodes: Vec<&NodeDesc> = library.nodes.iter().filter(|n| n.category == category && matches(n)).collect();
        if nodes.is_empty() {
            continue;
        }
        any = true;
        let title = crate::text::t_or(&format!("game_editor.graph.category.{category}"), &crate::text::humanize(category));
        egui::CollapsingHeader::new(title).id_salt(("palette", category)).default_open(!needle.is_empty()).show(ui, |ui| {
            for n in nodes {
                let b = ui.selectable_label(false, &n.title);
                solidcraft_ui_registry::publish_target(&format!("game_editor.graph.palette.{}", n.kind), b.rect);
                if b.clicked() {
                    let c = canvas.view_center();
                    out.push(EditorIntent::AddNode {
                        graph: graph.to_owned(),
                        kind: n.kind.clone(),
                        position: [c[0] - NODE_WIDTH / 2.0, c[1] - HEADER],
                    });
                }
            }
        });
    }
    if !any {
        ui.label(egui::RichText::new(t("game_editor.graph.no_match")).color(tk.text_dim));
    }
    out
}
