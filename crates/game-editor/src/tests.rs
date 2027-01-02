//! Tests for every panel: each is drawn headless in an egui context, driven with pointer and key
//! events at the handles it publishes, and checked by the intents it returns.
use egui::{Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Ui, pos2, vec2};
use serde_json::json;
use solidcraft_game_core::{
    Behaviour, BehaviourSource, BodyKind, Camera, Collider, ColliderShape, Component, GameObject, Light, LightKind, ObjectId, Projection, RigidBody,
    Scene, Transform,
};

use crate::*;

/// An egui context driven by hand, one frame per call.
struct Harness {
    ctx: egui::Context,
    events: Vec<Event>,
    time: f64,
    pointer: Pos2,
    size: egui::Vec2,
}

type Draw<'a> = dyn FnMut(&mut Ui) -> Vec<EditorIntent> + 'a;

impl Harness {
    fn new() -> Harness {
        Harness::sized(1000.0, 800.0)
    }

    fn sized(w: f32, h: f32) -> Harness {
        install_english();
        let ctx = egui::Context::default();
        Harness { ctx, events: Vec::new(), time: 0.0, pointer: pos2(1.0, 1.0), size: vec2(w, h) }
    }

    /// One frame; returns the intents of its last pass.
    fn run(&mut self, draw: &mut Draw<'_>) -> Vec<EditorIntent> {
        solidcraft_ui_registry::clear_handles();
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            events: std::mem::take(&mut self.events),
            time: Some(self.time),
            ..RawInput::default()
        };
        self.time += 1.0 / 60.0;
        let mut out = Vec::new();
        let mut full = self.ctx.run_ui(input, |ui| out = draw(ui));
        // No painter here: the textures are not uploaded anywhere.
        full.textures_delta.clear();
        out
    }

    /// A few frames, so layout settles.
    fn settle(&mut self, draw: &mut Draw<'_>) -> Vec<EditorIntent> {
        let mut out = Vec::new();
        for _ in 0..3 {
            out.extend(self.run(draw));
        }
        out
    }

    fn handle(&self, name: &str) -> Pos2 {
        solidcraft_ui_registry::handle_at(name).unwrap_or_else(|| panic!("no handle {name}"))
    }

    fn move_to(&mut self, p: Pos2) {
        self.pointer = p;
        self.events.push(Event::PointerMoved(p));
    }

    fn button(&mut self, button: PointerButton, pressed: bool, modifiers: Modifiers) {
        self.events.push(Event::ModifiersChanged(modifiers));
        self.events.push(Event::PointerButton { pos: self.pointer, button, pressed, modifiers });
    }

    fn click_with(&mut self, p: Pos2, button: PointerButton, modifiers: Modifiers, draw: &mut Draw<'_>) -> Vec<EditorIntent> {
        let mut out = Vec::new();
        self.move_to(p);
        out.extend(self.run(draw));
        self.button(button, true, modifiers);
        out.extend(self.run(draw));
        self.button(button, false, modifiers);
        out.extend(self.run(draw));
        self.events.push(Event::ModifiersChanged(Modifiers::NONE));
        out.extend(self.run(draw));
        out
    }

    fn click(&mut self, name: &str, draw: &mut Draw<'_>) -> Vec<EditorIntent> {
        let p = self.handle(name);
        self.click_with(p, PointerButton::Primary, Modifiers::NONE, draw)
    }

    fn drag_with(&mut self, from: Pos2, to: Pos2, button: PointerButton, draw: &mut Draw<'_>) -> Vec<EditorIntent> {
        let mut out = Vec::new();
        self.move_to(from);
        out.extend(self.run(draw));
        self.button(button, true, Modifiers::NONE);
        out.extend(self.run(draw));
        for i in 1..=8 {
            let p = from + (to - from) * (i as f32 / 8.0);
            self.move_to(p);
            out.extend(self.run(draw));
        }
        self.button(button, false, Modifiers::NONE);
        out.extend(self.run(draw));
        out.extend(self.run(draw));
        out
    }

    fn drag(&mut self, from: Pos2, to: Pos2, draw: &mut Draw<'_>) -> Vec<EditorIntent> {
        self.drag_with(from, to, PointerButton::Primary, draw)
    }

    fn key(&mut self, key: Key, modifiers: Modifiers) {
        self.events.push(Event::ModifiersChanged(modifiers));
        self.events.push(Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers });
        self.events.push(Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers });
        if modifiers != Modifiers::NONE {
            self.events.push(Event::ModifiersChanged(Modifiers::NONE));
        }
    }

    fn type_text(&mut self, text: &str) {
        self.events.push(Event::Text(text.to_owned()));
    }
}

/// The English messages of this crate's pending catalog, installed once per process, so the
/// panels are laid out with their real labels.
fn install_english() {
    static CATALOGS: std::sync::OnceLock<&'static [&'static solidcraft_ui_text::Catalog]> = std::sync::OnceLock::new();
    let catalogs = CATALOGS.get_or_init(|| {
        let en = serde_json::to_string(&catalog()["en"]).unwrap_or_default();
        let en: &'static str = Box::leak(en.into_boxed_str());
        let english: &'static solidcraft_ui_text::Catalog = Box::leak(Box::new(solidcraft_ui_text::Catalog::new("en", "English", en)));
        Box::leak(vec![english].into_boxed_slice())
    });
    solidcraft_ui_text::install(catalogs);
}

#[test]
fn labels_come_from_the_catalog() {
    install_english();
    assert_eq!(crate::text::t("game_editor.hierarchy.add_object"), "Add object");
    assert_eq!(crate::text::field_label("half_extents"), "Half size");
    assert_eq!(crate::text::field_label("my_custom_thing"), "My custom thing");
    assert_eq!(crate::text::component_label("erp_station"), "Erp station");
    assert_eq!(crate::text::choice_label("point"), "Point");
}

// ---------------------------------------------------------------- Hierarchy

fn scene() -> Scene {
    let mut s = Scene::new("Level");
    let add = |s: &mut Scene, id: u64, name: &str, parent: Option<u64>| {
        let mut o = GameObject::new(ObjectId(id), name);
        o.parent = parent.map(ObjectId);
        let _ = s.add(o);
    };
    add(&mut s, 1, "World", None);
    add(&mut s, 2, "Tank", Some(1));
    add(&mut s, 3, "Turret", Some(2));
    add(&mut s, 4, "Barrel", Some(3));
    add(&mut s, 5, "Sun", None);
    add(&mut s, 6, "Camera", None);
    s
}

#[test]
fn hierarchy_draws_the_tree_and_folds() {
    let s = scene();
    let mut state = HierarchyState::default();
    let mut h = Harness::new();
    let mut draw = |ui: &mut Ui| Hierarchy::new(&s, &[]).show(ui, &mut state);
    h.settle(&mut draw);
    let y = |id: u64| h.handle(&format!("game_editor.hierarchy.row.{id}")).y;
    assert!(y(1) < y(2) && y(2) < y(3) && y(3) < y(4) && y(4) < y(5) && y(5) < y(6));
    // Children are indented: the fold arrows step right.
    assert!(h.handle("game_editor.hierarchy.fold.2").x > h.handle("game_editor.hierarchy.fold.1").x);
    h.click("game_editor.hierarchy.fold.2", &mut draw);
    drop(draw);
    assert!(state.collapsed.contains(&ObjectId(2)));
    assert!(state.row_rect(ObjectId(3)).is_none(), "folded children are hidden");
    assert!(state.row_rect(ObjectId(2)).is_some());
}

#[test]
fn hierarchy_click_selects_and_shift_adds() {
    let s = scene();
    let mut state = HierarchyState::default();
    let mut h = Harness::new();
    let mut draw = |ui: &mut Ui| Hierarchy::new(&s, &[]).show(ui, &mut state);
    h.settle(&mut draw);
    let out = h.click("game_editor.hierarchy.row.5", &mut draw);
    assert!(out.contains(&EditorIntent::Select { ids: vec![ObjectId(5)], mode: SelectMode::Replace }), "{out:?}");
    let p = h.handle("game_editor.hierarchy.row.6");
    let out = h.click_with(p, PointerButton::Primary, Modifiers::SHIFT, &mut draw);
    assert!(out.contains(&EditorIntent::Select { ids: vec![ObjectId(6)], mode: SelectMode::Add }), "{out:?}");
}

#[test]
fn hierarchy_drag_reparents_and_refuses_loops() {
    let s = scene();
    let mut state = HierarchyState::default();
    let mut h = Harness::new();
    let mut draw = |ui: &mut Ui| Hierarchy::new(&s, &[]).show(ui, &mut state);
    h.settle(&mut draw);
    // Sun onto Tank: Sun becomes Tank's child.
    let (a, b) = (h.handle("game_editor.hierarchy.row.5"), h.handle("game_editor.hierarchy.row.2"));
    let out = h.drag(a, b, &mut draw);
    assert!(out.contains(&EditorIntent::Reparent { child: ObjectId(5), parent: Some(ObjectId(2)) }), "{out:?}");
    // Tank onto its own grandchild Barrel: refused.
    let (a, b) = (h.handle("game_editor.hierarchy.row.2"), h.handle("game_editor.hierarchy.row.4"));
    let out = h.drag(a, b, &mut draw);
    assert!(!out.iter().any(|i| matches!(i, EditorIntent::Reparent { .. })), "{out:?}");
    // Turret onto the strip below the tree: top level.
    let (a, b) = (h.handle("game_editor.hierarchy.row.3"), h.handle("game_editor.hierarchy.root_zone"));
    let out = h.drag(a, b, &mut draw);
    assert!(out.contains(&EditorIntent::Reparent { child: ObjectId(3), parent: None }), "{out:?}");
    drop(draw);
    assert_eq!(state.dragging(), None);
}

#[test]
fn hierarchy_actions_rename_and_active() {
    let s = scene();
    let sel = [ObjectId(2)];
    let mut state = HierarchyState::default();
    let mut h = Harness::new();
    let mut draw = |ui: &mut Ui| Hierarchy::new(&s, &sel).show(ui, &mut state);
    h.settle(&mut draw);
    // Right click opens the actions inline; Delete asks for the object's removal.
    let p = h.handle("game_editor.hierarchy.row.2");
    h.click_with(p, PointerButton::Secondary, Modifiers::NONE, &mut draw);
    let out = h.click("game_editor.hierarchy.action.delete", &mut draw);
    assert!(out.contains(&EditorIntent::Delete { ids: vec![ObjectId(2)] }), "{out:?}");
    // Add child.
    h.click_with(p, PointerButton::Secondary, Modifiers::NONE, &mut draw);
    let out = h.click("game_editor.hierarchy.action.add_child", &mut draw);
    assert!(out.contains(&EditorIntent::CreateObject { parent: Some(ObjectId(2)) }), "{out:?}");
    // The dot turns the object off.
    let out = h.click("game_editor.hierarchy.active.6", &mut draw);
    assert!(out.contains(&EditorIntent::SetActive { id: ObjectId(6), active: false }), "{out:?}");
    // Double click renames; Enter commits. (A second later, so the clicks above do not make it a
    // triple click.)
    h.time += 1.0;
    let p = h.handle("game_editor.hierarchy.row.6");
    h.move_to(p);
    h.run(&mut draw);
    for _ in 0..2 {
        h.button(PointerButton::Primary, true, Modifiers::NONE);
        h.run(&mut draw);
        h.button(PointerButton::Primary, false, Modifiers::NONE);
        h.run(&mut draw);
    }
    h.run(&mut draw);
    h.key(Key::A, Modifiers::COMMAND);
    h.run(&mut draw);
    h.type_text("Main camera");
    h.run(&mut draw);
    h.key(Key::Enter, Modifiers::NONE);
    let out = h.settle(&mut draw);
    assert!(out.contains(&EditorIntent::Rename { id: ObjectId(6), name: "Main camera".into() }), "{out:?}");
    drop(draw);
    assert_eq!(state.renaming(), None);
}

#[test]
fn hierarchy_survives_hostile_scenes_and_filters() {
    // A loop and a missing parent, as a hostile file could hold.
    let mut s = Scene::new("bad");
    let mut a = GameObject::new(ObjectId(1), "A");
    a.parent = Some(ObjectId(2));
    let mut b = GameObject::new(ObjectId(2), "B");
    b.parent = Some(ObjectId(1));
    let mut c = GameObject::new(ObjectId(3), "Orphan");
    c.parent = Some(ObjectId(99));
    s.objects = vec![a, b, c];
    let mut state = HierarchyState::default();
    let mut h = Harness::new();
    let mut draw = |ui: &mut Ui| Hierarchy::new(&s, &[]).show(ui, &mut state);
    h.settle(&mut draw);
    assert!(solidcraft_ui_registry::handle_at("game_editor.hierarchy.row.3").is_some(), "an orphan shows at the top level");
    drop(draw);
    state.filter = "orph".into();
    let mut draw = |ui: &mut Ui| Hierarchy::new(&s, &[]).show(ui, &mut state);
    h.settle(&mut draw);
    drop(draw);
    assert!(state.row_rect(ObjectId(3)).is_some());
    assert!(state.row_rect(ObjectId(1)).is_none());
}

// ---------------------------------------------------------------- Inspector

fn object() -> GameObject {
    GameObject::new(ObjectId(7), "Tank")
        .at(Transform::from_translation([1.0, 2.0, 3.0]))
        .with(Component::Light(Light::default()))
        .with(Component::Collider(Collider::default()))
        .with(Component::Camera(Camera::default()))
        .with(Component::RigidBody(RigidBody::default()))
        .with(Component::Custom { kind: "erp_station".into(), data: json!({"throughput": 2.5, "name": "Press"}) })
        .with(Component::Behaviour(Behaviour {
            source: BehaviourSource::Graph { graph: "spin".into() },
            properties: serde_json::Map::from_iter([("speed".to_owned(), json!(1.5))]),
            enabled: true,
        }))
}

fn inspect(
    h: &mut Harness,
    o: &GameObject,
    state: &mut InspectorState,
    action: impl FnOnce(&mut Harness, &mut Draw<'_>) -> Vec<EditorIntent>,
) -> Vec<EditorIntent> {
    let config = InspectorConfig::default();
    let mut draw = |ui: &mut Ui| {
        let mut out = Vec::new();
        egui::ScrollArea::vertical().show(ui, |ui| out = Inspector::new(Some(o), &config).show(ui, state));
        out
    };
    h.settle(&mut draw);
    action(h, &mut draw)
}

fn set_component(out: &[EditorIntent], index: usize) -> Component {
    out.iter()
        .find_map(|i| match i {
            EditorIntent::SetComponent { index: n, component, .. } if *n == index => Some(component.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no SetComponent for {index}: {out:?}"))
}

#[test]
fn inspector_edits_the_transform() {
    let o = object();
    let mut state = InspectorState::default();
    let mut h = Harness::sized(1000.0, 3000.0);
    let out = inspect(&mut h, &o, &mut state, |h, draw| {
        let p = h.handle("game_editor.inspector.position.0");
        h.drag(p, p + vec2(50.0, 0.0), draw)
    });
    let t = out.iter().rev().find_map(|i| match i {
        EditorIntent::SetTransform { id, transform } if *id == ObjectId(7) => Some(*transform),
        _ => None,
    });
    let t = t.unwrap_or_else(|| panic!("{out:?}"));
    assert!(t.translation[0] > 1.0 && t.translation[1] == 2.0 && t.translation[2] == 3.0, "{t:?}");
}

#[test]
fn euler_angles_round_trip() {
    for angles in [[0.0, 0.0, 0.0], [30.0, 0.0, 0.0], [0.0, 45.0, 0.0], [0.0, 0.0, -120.0], [10.0, 20.0, 30.0], [-170.0, 80.0, 179.0]] {
        let q = inspector::quat_from_euler(angles);
        let n = (q.iter().map(|v| v * v).sum::<f64>()).sqrt();
        assert!((n - 1.0).abs() < 1e-12, "unit quaternion");
        let back = inspector::euler_from_quat(q);
        for i in 0..3 {
            assert!((back[i] - angles[i]).abs() < 1e-6, "{angles:?} -> {back:?}");
        }
    }
    // Matches game-core's axis-angle for a single axis.
    let q = inspector::quat_from_euler([0.0, 0.0, 90.0]);
    let r = Transform::from_axis_angle([0.0, 0.0, 1.0], std::f64::consts::FRAC_PI_2).rotation;
    for i in 0..4 {
        assert!((q[i] - r[i]).abs() < 1e-12);
    }
    assert_eq!(inspector::euler_from_quat([f64::NAN, 0.0, 0.0, 0.0]), [0.0, 0.0, 0.0]);
}

#[test]
fn inspector_choices_switch_variants() {
    let o = object();
    let mut h = Harness::sized(1000.0, 3000.0);
    // A light's kind.
    let out = inspect(&mut h, &o, &mut InspectorState::default(), |h, d| h.click("game_editor.inspector.choice.kind.point", d));
    assert!(matches!(set_component(&out, 0), Component::Light(Light { kind: LightKind::Point, .. })));
    // A collider's shape, with the variant's fields.
    let out = inspect(&mut h, &o, &mut InspectorState::default(), |h, d| h.click("game_editor.inspector.choice.shape.box", d));
    match set_component(&out, 1) {
        Component::Collider(Collider { shape: ColliderShape::Box { half_extents }, .. }) => assert_eq!(half_extents, [0.5; 3]),
        other => panic!("{other:?}"),
    }
    // A camera's projection (an externally tagged variant).
    let out = inspect(&mut h, &o, &mut InspectorState::default(), |h, d| h.click("game_editor.inspector.choice.projection.orthographic", d));
    match set_component(&out, 2) {
        Component::Camera(c) => assert_eq!(c.projection, Projection::Orthographic { half_height: 5.0 }),
        other => panic!("{other:?}"),
    }
    // A behaviour from a graph to a script keeps its properties.
    let out = inspect(&mut h, &o, &mut InspectorState::default(), |h, d| h.click("game_editor.inspector.choice.source.script", d));
    match set_component(&out, 5) {
        Component::Behaviour(b) => {
            assert!(matches!(b.source, BehaviourSource::Script { .. }), "{b:?}");
            assert_eq!(b.properties.get("speed"), Some(&json!(1.5)));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn inspector_sets_and_clears_options() {
    let mut o = object();
    let mut h = Harness::sized(1000.0, 3000.0);
    let out = inspect(&mut h, &o, &mut InspectorState::default(), |h, d| h.click("game_editor.inspector.set.mass", d));
    let Component::RigidBody(rb) = set_component(&out, 3) else { panic!("{out:?}") };
    assert_eq!(rb.mass, Some(0.0));
    o.components[3] = Component::RigidBody(RigidBody { mass: Some(12.0), kind: BodyKind::Static, ..RigidBody::default() });
    let out = inspect(&mut h, &o, &mut InspectorState::default(), |h, d| h.click("game_editor.inspector.clear.mass", d));
    let Component::RigidBody(rb) = set_component(&out, 3) else { panic!("{out:?}") };
    assert_eq!(rb.mass, None);
    assert_eq!(rb.kind, BodyKind::Static);
}

#[test]
fn inspector_edits_custom_components_as_json() {
    let o = object();
    let mut h = Harness::sized(1000.0, 3000.0);
    // A number field of a custom component drags.
    let out = inspect(&mut h, &o, &mut InspectorState::default(), |h, d| {
        let p = h.handle("game_editor.inspector.number.throughput");
        h.drag(p, p + vec2(40.0, 0.0), d)
    });
    let Component::Custom { kind, data } = set_component(&out, 4) else { panic!("{out:?}") };
    assert_eq!(kind, "erp_station");
    assert!(data["throughput"].as_f64().is_some_and(|v| v > 2.5), "{data}");
    // A field is added to its free-form data, and one removed.
    let out = inspect(&mut h, &o, &mut InspectorState::default(), |h, d| {
        let p = h.handle("game_editor.inspector.new_field.data");
        h.click_with(p, PointerButton::Primary, Modifiers::NONE, d);
        h.type_text("capacity");
        h.run(d);
        h.click("game_editor.inspector.add_field.data.number", d)
    });
    let Component::Custom { data, .. } = set_component(&out, 4) else { panic!("{out:?}") };
    assert_eq!(data["capacity"], json!(0.0));
    let out = inspect(&mut h, &o, &mut InspectorState::default(), |h, d| h.click("game_editor.inspector.remove_field.name", d));
    let Component::Custom { data, .. } = set_component(&out, 4) else { panic!("{out:?}") };
    assert!(data.get("name").is_none() && data.get("throughput").is_some(), "{data}");
}

#[test]
fn inspector_adds_and_removes_components() {
    let o = object();
    let mut h = Harness::sized(1000.0, 3000.0);
    let mut state = InspectorState::default();
    let out = inspect(&mut h, &o, &mut state, |h, d| {
        h.click("game_editor.inspector.add_component", d);
        h.click("game_editor.inspector.add.audio_source", d)
    });
    assert!(out.iter().any(|i| matches!(i, EditorIntent::AddComponent { id: ObjectId(7), component: Component::AudioSource(_) })), "{out:?}");
    assert!(!state.adding);
    let out = inspect(&mut h, &o, &mut state, |h, d| h.click("game_editor.inspector.remove_component.1", d));
    assert!(out.contains(&EditorIntent::RemoveComponent { id: ObjectId(7), index: 1 }), "{out:?}");
}

#[test]
fn inspector_renames_and_tags() {
    let o = object();
    let mut h = Harness::sized(1000.0, 3000.0);
    let out = inspect(&mut h, &o, &mut InspectorState::default(), |h, d| {
        let p = h.handle("game_editor.inspector.tags");
        h.click_with(p, PointerButton::Primary, Modifiers::NONE, d);
        h.type_text("enemy, armoured ,");
        h.run(d);
        h.key(Key::Enter, Modifiers::NONE);
        h.settle(d)
    });
    assert!(out.contains(&EditorIntent::SetTags { id: ObjectId(7), tags: vec!["enemy".into(), "armoured".into()] }), "{out:?}");
}

#[test]
fn inspector_draws_every_template_and_hostile_custom_data() {
    let mut deep = json!(1.0);
    for _ in 0..200 {
        deep = json!({ "x": deep });
    }
    let mut o = GameObject::new(ObjectId(1), "Everything");
    for t in inspector::builtin_templates() {
        o.components.push(t.component);
    }
    o.components.push(Component::Custom {
        kind: "hostile".into(),
        data: json!({"deep": deep, "long": vec![json!("s"); 5000], "n": null, "nan_like": 1e308}),
    });
    let mut h = Harness::sized(1000.0, 3000.0);
    let out = inspect(&mut h, &o, &mut InspectorState::default(), |h, d| h.settle(d));
    assert!(out.is_empty(), "drawing alone asks for nothing: {out:?}");
    // Several selected, or none: a message, no fields.
    let config = InspectorConfig::default();
    let mut state = InspectorState::default();
    let mut draw = |ui: &mut Ui| Inspector::new(None, &config).selected_count(3).show(ui, &mut state);
    assert!(h.settle(&mut draw).is_empty());
}

// ---------------------------------------------------------------- Logic Graph canvas

fn library() -> NodeLibrary {
    // The shape `game_logic::library_json()` has.
    let json = json!({
        "format": "solidcraft-logic-library/1",
        "pin_types": ["exec", "bool", "number", "vector", "text", "object", "any"],
        "conversions": [["number", "vector"], ["bool", "number"], ["number", "text"]],
        "nodes": [
            {"kind": "event.step", "title": "Every step", "category": "events", "help": "", "text_key": "logic.node.event.step", "pure": false, "event": true,
             "inputs": [], "outputs": [{"name": "then", "label": "", "type": "exec", "default": "none", "required": false, "constant": false, "self_default": false},
                                       {"name": "dt", "label": "Step", "type": "number", "default": "none", "required": false, "constant": false, "self_default": false}]},
            {"kind": "maths.multiply", "title": "Multiply", "category": "maths", "help": "", "text_key": "", "pure": true, "event": false,
             "inputs": [{"name": "a", "label": "A", "type": "number"}, {"name": "b", "label": "B", "type": "number"}],
             "outputs": [{"name": "result", "label": "Result", "type": "number"}]},
            {"kind": "object.rotate", "title": "Turn", "category": "objects", "help": "", "text_key": "", "pure": false, "event": false,
             "inputs": [{"name": "in", "label": "", "type": "exec"}, {"name": "axis", "label": "Axis", "type": "vector"}, {"name": "angle", "label": "Angle", "type": "number"},
                        {"name": "space", "label": "Space", "type": "text", "constant": true}],
             "outputs": [{"name": "then", "label": "", "type": "exec"}]},
            {"kind": "object.self", "title": "This object", "category": "objects", "help": "", "text_key": "", "pure": true, "event": false,
             "inputs": [], "outputs": [{"name": "object", "label": "Object", "type": "object"}]}
        ]
    });
    NodeLibrary::from_logic_json(&json).unwrap_or_else(|e| panic!("{e}"))
}

fn graph() -> GraphDoc {
    let json = json!({
        "format": "solidcraft-logic/1", "name": "spinner", "variables": [],
        "nodes": [
            {"id": 1, "kind": "event.step", "position": [0.0, 0.0], "values": {}, "comment": ""},
            {"id": 2, "kind": "maths.multiply", "position": [0.0, 160.0], "values": {}},
            {"id": 3, "kind": "object.rotate", "position": [320.0, 0.0], "values": {}},
            {"id": 4, "kind": "object.self", "position": [0.0, 320.0]}
        ],
        "links": [{"from": {"node": 1, "pin": "then"}, "to": {"node": 3, "pin": "in"}},
                  {"from": {"node": 1, "pin": "dt"}, "to": {"node": 3, "pin": "angle"}}]
    });
    GraphDoc::from_logic_json(&json).unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn library_link_rules() {
    let lib = library();
    assert_eq!(lib.nodes.len(), 4);
    assert_eq!(lib.categories(), vec!["events", "maths", "objects"]);
    assert!(lib.can_link("exec", "exec"));
    assert!(!lib.can_link("exec", "number") && !lib.can_link("number", "exec"));
    assert!(lib.can_link("number", "number") && lib.can_link("number", "vector") && lib.can_link("object", "any") && lib.can_link("any", "text"));
    assert!(!lib.can_link("vector", "number") && !lib.can_link("object", "number"));
    assert_eq!(lib.get("event.step").map(|n| n.outputs[0].role), Some(ColorRole::Flow));
    assert!(NodeLibrary::from_logic_json(&json!({"nodes": 3})).is_err());
    assert!(NodeLibrary::from_logic_json(&json!({"nodes": [{"title": "no kind"}]})).is_err());
    let g = graph();
    assert_eq!((g.name.as_str(), g.nodes.len(), g.links.len()), ("spinner", 4, 2));
    assert!(GraphDoc::from_logic_json(&json!({"nodes": [{"kind": "x"}]})).is_err(), "a node needs an id");
    let hostile = GraphDoc::from_logic_json(&json!({"nodes": [{"id": 1, "position": [1e300, "x"]}], "links": [{"from": 3}]})).unwrap_or_default();
    assert_eq!(hostile.nodes[0].position, [1e6, 0.0]);
    assert!(hostile.links.is_empty());
}

fn canvas_draw<'a>(lib: &'a NodeLibrary, g: &'a GraphDoc, state: &'a mut GraphCanvasState) -> impl FnMut(&mut Ui) -> Vec<EditorIntent> + 'a {
    move |ui: &mut Ui| GraphCanvas::new(lib, g).show(ui, state)
}

fn canvas_state() -> GraphCanvasState {
    let mut s = GraphCanvasState::default();
    s.show_minimap = true;
    s
}

#[test]
fn canvas_links_pins_by_type() {
    let (lib, g) = (library(), graph());
    let mut state = canvas_state();
    let mut h = Harness::new();
    let mut draw = canvas_draw(&lib, &g, &mut state);
    h.settle(&mut draw);
    // Multiply's result into Turn's angle: replaces the link already there (a data input takes one).
    let out = h.drag(h.handle("game_editor.graph.pin.2.out.result"), h.handle("game_editor.graph.pin.3.in.angle"), &mut draw);
    let expected = EditorIntent::Connect {
        graph: "spinner".into(),
        from: PinRef::new(2, "result"),
        to: PinRef::new(3, "angle"),
        replaces: vec![GraphLink { from: PinRef::new(1, "dt"), to: PinRef::new(3, "angle") }],
    };
    assert!(out.contains(&expected), "{out:?}");
    // From an input to an output works too; a number into a vector is a conversion.
    let out = h.drag(h.handle("game_editor.graph.pin.3.in.axis"), h.handle("game_editor.graph.pin.2.out.result"), &mut draw);
    assert!(out.iter().any(|i| matches!(i, EditorIntent::Connect { to, .. } if *to == PinRef::new(3, "axis"))), "{out:?}");
    // An object into a number is refused.
    let out = h.drag(h.handle("game_editor.graph.pin.4.out.object"), h.handle("game_editor.graph.pin.2.in.a"), &mut draw);
    assert!(!out.iter().any(|i| matches!(i, EditorIntent::Connect { .. })), "{out:?}");
    // Flow into data is refused.
    let out = h.drag(h.handle("game_editor.graph.pin.3.out.then"), h.handle("game_editor.graph.pin.2.in.b"), &mut draw);
    assert!(out.is_empty(), "{out:?}");
    // A constant pin takes no links: it publishes no handle.
    assert!(solidcraft_ui_registry::handle_at("game_editor.graph.pin.3.in.space").is_none());
}

#[test]
fn canvas_picks_up_and_drops_links() {
    let (lib, g) = (library(), graph());
    let mut state = canvas_state();
    let mut h = Harness::new();
    let mut draw = canvas_draw(&lib, &g, &mut state);
    h.settle(&mut draw);
    // Dragging a linked input onto empty canvas removes its link.
    let from = h.handle("game_editor.graph.pin.3.in.angle");
    let out = h.drag(from, from + vec2(0.0, 300.0), &mut draw);
    assert!(
        out.contains(&EditorIntent::Disconnect {
            graph: "spinner".into(),
            link: GraphLink { from: PinRef::new(1, "dt"), to: PinRef::new(3, "angle") }
        }),
        "{out:?}"
    );
    // A right click on a pin removes its links.
    let p = h.handle("game_editor.graph.pin.1.out.then");
    let out = h.click_with(p, PointerButton::Secondary, Modifiers::NONE, &mut draw);
    assert!(out.iter().any(|i| matches!(i, EditorIntent::Disconnect { link, .. } if link.from == PinRef::new(1, "then"))), "{out:?}");
}

#[test]
fn canvas_moves_selects_and_deletes_nodes() {
    let (lib, g) = (library(), graph());
    let mut state = canvas_state();
    let mut h = Harness::new();
    let mut draw = canvas_draw(&lib, &g, &mut state);
    h.settle(&mut draw);
    let p = h.handle("game_editor.graph.node.2");
    let out = h.drag(p, p + vec2(80.0, 40.0), &mut draw);
    drop(draw);
    let zoom = state.zoom;
    let moved = out.iter().find_map(|i| match i {
        EditorIntent::MoveNodes { nodes, delta, .. } => Some((nodes.clone(), *delta)),
        _ => None,
    });
    let (nodes, delta) = moved.unwrap_or_else(|| panic!("{out:?}"));
    assert_eq!(nodes, vec![2]);
    assert!((delta[0] - 80.0 / zoom).abs() < 1.0 && (delta[1] - 40.0 / zoom).abs() < 1.0, "{delta:?} at zoom {zoom}");
    // A box around nodes 1 and 2 (left column) selects them; Delete removes them.
    let r1 = solidcraft_ui_registry::rect_of("game_editor.graph.node.1").unwrap_or(Rect::NOTHING);
    let canvas = solidcraft_ui_registry::rect_of("game_editor.graph.canvas").unwrap_or(Rect::NOTHING);
    let mut draw = canvas_draw(&lib, &g, &mut state);
    let start = pos2(canvas.left() + 2.0, canvas.top() + 2.0);
    let end = pos2(r1.right() - 5.0, r1.bottom() + 5.0);
    h.drag(start, end, &mut draw);
    drop(draw);
    assert!(state.selected.contains(&1), "{:?}", state.selected);
    assert!(!state.selected.contains(&3), "{:?}", state.selected);
    let mut draw = canvas_draw(&lib, &g, &mut state);
    h.move_to(canvas.center());
    h.key(Key::Delete, Modifiers::NONE);
    let out = h.run(&mut draw);
    assert!(out.iter().any(|i| matches!(i, EditorIntent::DeleteNodes { nodes, .. } if nodes.contains(&1))), "{out:?}");
    // A click on empty canvas clears the selection.
    h.click_with(pos2(canvas.left() + 5.0, canvas.bottom() - 5.0), PointerButton::Primary, Modifiers::NONE, &mut draw);
    drop(draw);
    assert!(state.selected.is_empty());
}

#[test]
fn canvas_zoom_pan_and_minimap() {
    let (lib, g) = (library(), graph());
    let mut state = canvas_state();
    let mut h = Harness::new();
    let mut draw = canvas_draw(&lib, &g, &mut state);
    h.settle(&mut draw);
    drop(draw);
    // Zooming keeps the point under the pointer.
    let at = pos2(300.0, 200.0);
    let before = state.to_graph(at);
    state.zoom_about(at, 1.7);
    let after = state.to_graph(at);
    assert!((before[0] - after[0]).abs() < 1e-3 && (before[1] - after[1]).abs() < 1e-3);
    state.zoom_about(at, 1e9);
    assert_eq!(state.zoom, graph_canvas::MAX_ZOOM);
    state.zoom_about(at, f32::NAN);
    assert_eq!(state.zoom, graph_canvas::MAX_ZOOM);
    // The wheel zooms.
    state.zoom_about(at, 0.5);
    let zoom = state.zoom;
    let mut draw = canvas_draw(&lib, &g, &mut state);
    h.move_to(pos2(400.0, 300.0));
    h.events.push(Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.0, 120.0),
        modifiers: Modifiers::NONE,
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
    });
    // Smooth scrolling spreads the wheel over frames.
    for _ in 0..60 {
        h.run(&mut draw);
    }
    drop(draw);
    assert!(state.zoom > zoom, "{} > {zoom}", state.zoom);
    // A middle drag pans.
    let pan = state.pan;
    let mut draw = canvas_draw(&lib, &g, &mut state);
    h.drag_with(pos2(500.0, 500.0), pos2(560.0, 470.0), PointerButton::Middle, &mut draw);
    drop(draw);
    assert!((state.pan - pan - vec2(60.0, -30.0)).length() < 8.0, "{:?} → {:?}", pan, state.pan);
    // A click in the minimap moves the view there.
    let pan = state.pan;
    let mut draw = canvas_draw(&lib, &g, &mut state);
    let map = solidcraft_ui_registry::rect_of("game_editor.graph.minimap").unwrap_or(Rect::NOTHING);
    assert!(map.is_positive());
    h.click_with(map.left_top() + vec2(4.0, 4.0), PointerButton::Primary, Modifiers::NONE, &mut draw);
    drop(draw);
    assert_ne!(state.pan, pan);
}

#[test]
fn palette_adds_nodes_and_hostile_graphs_draw() {
    let lib = library();
    let g = graph();
    let mut state = canvas_state();
    let mut search = String::from("mult");
    let mut h = Harness::new();
    let mut draw = |ui: &mut Ui| {
        let mut out = Vec::new();
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width(200.0);
                out.extend(node_palette(ui, &lib, &g.name, &state, &mut search));
            });
            out.extend(GraphCanvas::new(&lib, &g).show(ui, &mut state));
        });
        out
    };
    h.settle(&mut draw);
    let out = h.click("game_editor.graph.palette.maths.multiply", &mut draw);
    assert!(out.iter().any(|i| matches!(i, EditorIntent::AddNode { kind, graph, .. } if kind == "maths.multiply" && graph == "spinner")), "{out:?}");
    drop(draw);
    // Unknown kinds, links to missing nodes and pins, and a node far away draw without trouble.
    let hostile = GraphDoc {
        name: "bad".into(),
        nodes: vec![
            GraphNode { id: 1, kind: "no.such".into(), position: [0.0, 0.0], comment: String::new() },
            GraphNode { id: 2, kind: "maths.multiply".into(), position: [1e6, -1e6], comment: String::new() },
        ],
        links: vec![
            GraphLink { from: PinRef::new(9, "x"), to: PinRef::new(2, "a") },
            GraphLink { from: PinRef::new(2, "nope"), to: PinRef::new(1, "in") },
        ],
    };
    let problems = [Problem { node: 2, pin: Some("a".into()) }];
    let mut state = canvas_state();
    let mut draw = |ui: &mut Ui| GraphCanvas::new(&lib, &hostile).problems(&problems).show(ui, &mut state);
    h.settle(&mut draw);
    let c = h.handle("game_editor.graph.canvas");
    h.drag(c, c + vec2(30.0, 30.0), &mut draw);
}

// ---------------------------------------------------------------- Material panel

struct CountingPreview(usize);

impl MaterialPreview for CountingPreview {
    fn paint(&mut self, _ui: &mut Ui, rect: Rect, _m: &MaterialFields) -> bool {
        assert!(rect.is_positive());
        self.0 += 1;
        true
    }
}

#[test]
fn material_panel_edits_fields_and_textures() {
    let m = MaterialFields { id: "steel".into(), name: "Steel".into(), ..MaterialFields::default() };
    let mut state = MaterialPanelState::default();
    let mut h = Harness::sized(900.0, 1400.0);
    let mut draw = |ui: &mut Ui| MaterialPanel::new(&m).show(ui, &mut state);
    h.settle(&mut draw);
    let p = h.handle("game_editor.material.metallic");
    let out = h.drag(p, p + vec2(40.0, 0.0), &mut draw);
    let edited = out.iter().rev().find_map(|i| match i {
        EditorIntent::SetMaterial { material } => Some(material.clone()),
        _ => None,
    });
    let edited = edited.unwrap_or_else(|| panic!("{out:?}"));
    assert!(edited.metallic > 0.0 && edited.metallic <= 1.0 && edited.id == "steel");
    let out = h.click("game_editor.material.browse.normal", &mut draw);
    assert!(out.contains(&EditorIntent::PickTexture { material: "steel".into(), slot: TextureSlotKind::Normal }), "{out:?}");
    let out = h.click("game_editor.material.alpha.blend", &mut draw);
    assert!(out.iter().any(|i| matches!(i, EditorIntent::SetMaterial { material } if material.alpha_mode == AlphaMode::Blend)), "{out:?}");
    // Typing a texture path fills the slot.
    let p = h.handle("game_editor.material.texture.base_color");
    h.click_with(p, PointerButton::Primary, Modifiers::NONE, &mut draw);
    h.type_text("textures/steel.png");
    h.run(&mut draw);
    h.key(Key::Enter, Modifiers::NONE);
    let out = h.settle(&mut draw);
    let edited = out.iter().find_map(|i| match i {
        EditorIntent::SetMaterial { material } => Some(material.clone()),
        _ => None,
    });
    let slot = edited.as_ref().and_then(|m| m.slot(TextureSlotKind::BaseColor).cloned());
    assert_eq!(slot.map(|s| s.path), Some("textures/steel.png".to_owned()), "{out:?}");
    drop(draw);

    // With a texture, the slot offers UV projections.
    let mut textured = m.clone();
    textured.textures.push(TextureSlot {
        kind: TextureSlotKind::BaseColor,
        path: "a.png".into(),
        projection: UvProjection::FaceParameters,
        scale: [1.0, 1.0],
        offset: [0.0, 0.0],
    });
    let mut preview = CountingPreview(0);
    let mut draw = |ui: &mut Ui| MaterialPanel::new(&textured).preview(&mut preview).show(ui, &mut state);
    h.settle(&mut draw);
    let out = h.click("game_editor.material.uv.base_color.cylindrical", &mut draw);
    assert!(
        out.iter().any(|i| matches!(i, EditorIntent::SetMaterial { material } if material.textures[0].projection == UvProjection::Cylindrical)),
        "{out:?}"
    );
    let out = h.click("game_editor.material.clear.base_color", &mut draw);
    assert!(out.iter().any(|i| matches!(i, EditorIntent::SetMaterial { material } if material.textures.is_empty())), "{out:?}");
    drop(draw);
    assert!(preview.0 > 0, "the host's preview drew the swatch");
}

#[test]
fn material_sanitizing_and_shading() {
    let mut m = MaterialFields { metallic: f32::NAN, roughness: 7.0, base_color: [2.0, -1.0, f32::INFINITY, 0.5], ..MaterialFields::default() };
    m.physical.density = f64::NAN;
    m.physical.restitution = 3.0;
    let s = m.sanitized();
    assert_eq!((s.metallic, s.roughness, s.base_color), (0.0, 1.0, [1.0, 0.0, 0.0, 0.5]));
    assert_eq!((s.physical.density, s.physical.restitution), (0.0, 1.0));
    // A lit point is brighter than one facing away; a smooth metal's highlight takes its colour.
    let red_metal = MaterialFields { base_color: [1.0, 0.1, 0.1, 1.0], metallic: 1.0, roughness: 0.2, ..MaterialFields::default() };
    let lit = material::shade(&red_metal, [-0.3, 0.4, 0.866]);
    let dark = material::shade(&red_metal, [0.6, -0.6, 0.53]);
    assert!(lit[0] > dark[0]);
    assert!(lit[0] > lit[1], "{lit:?}");
    let plastic = material::shade(&MaterialFields::default(), [0.0, 0.0, 1.0]);
    assert!(plastic.iter().all(|c| c.is_finite() && (0.0..=1.0).contains(c)));
    // The CPU swatch draws without a host preview.
    let mut state = MaterialPanelState::default();
    let mut h = Harness::new();
    let mut draw = |ui: &mut Ui| MaterialPanel::new(&s).show(ui, &mut state);
    assert!(h.settle(&mut draw).is_empty());
}

// ---------------------------------------------------------------- Game View and scene camera

#[test]
fn game_view_toolbar_follows_the_play_state() {
    let mut state = GameViewToolbarState::default();
    let mut h = Harness::new();
    let play = |a: PlayAction| EditorIntent::Play { action: a };
    for (s, handle, expected) in [
        (PlayState::Stopped, "play", play(PlayAction::Play)),
        (PlayState::Playing, "pause", play(PlayAction::Pause)),
        (PlayState::Paused, "resume", play(PlayAction::Resume)),
        (PlayState::Paused, "step", play(PlayAction::Step { steps: 1 })),
        (PlayState::Playing, "stop", play(PlayAction::Stop)),
        (PlayState::Playing, "preset.0.5", play(PlayAction::SetTimeScale { scale: 0.5 })),
    ] {
        let status = PlayStatus { state: s, stats: FrameStats { fps: 60.0, objects: 12, ..FrameStats::default() }, ..PlayStatus::default() };
        let mut draw = |ui: &mut Ui| GameViewToolbar::new(&status).show(ui, &mut state);
        h.settle(&mut draw);
        let out = h.click(&format!("game_editor.game_view.{handle}"), &mut draw);
        assert!(out.contains(&expected), "{s:?} {handle}: {out:?}");
    }
    // Step and Stop do nothing while stopped.
    let status = PlayStatus::default();
    let mut draw = |ui: &mut Ui| GameViewToolbar::new(&status).show(ui, &mut state);
    h.settle(&mut draw);
    assert!(h.click("game_editor.game_view.step", &mut draw).is_empty());
    assert!(h.click("game_editor.game_view.stop", &mut draw).is_empty());
    // The time scale drags within its range.
    let status = PlayStatus { state: PlayState::Playing, time_scale: 15.9, ..PlayStatus::default() };
    let mut draw = |ui: &mut Ui| GameViewToolbar::new(&status).show(ui, &mut state);
    h.settle(&mut draw);
    let p = h.handle("game_editor.game_view.time_scale");
    let out = h.drag(p, p + vec2(300.0, 0.0), &mut draw);
    assert!(
        out.iter().all(|i| matches!(i, EditorIntent::Play { action: PlayAction::SetTimeScale { scale } } if *scale <= game_view::MAX_TIME_SCALE)),
        "{out:?}"
    );
}

#[test]
fn scene_camera_panel_and_snapping() {
    let settings = SceneCameraSettings::default();
    let mut h = Harness::new();
    let mut draw = |ui: &mut Ui| SceneCameraPanel::new(&settings).show(ui);
    h.settle(&mut draw);
    let out = h.click("game_editor.camera.projection.orthographic", &mut draw);
    assert!(
        out.iter().any(|i| matches!(i, EditorIntent::SetSceneCamera { settings } if settings.projection == CameraProjection::Orthographic)),
        "{out:?}"
    );
    let out = h.click("game_editor.camera.navigation.fly", &mut draw);
    assert!(out.iter().any(|i| matches!(i, EditorIntent::SetSceneCamera { settings } if settings.navigation == NavigationMode::Fly)), "{out:?}");
    let out = h.click("game_editor.camera.snap", &mut draw);
    assert!(out.iter().any(|i| matches!(i, EditorIntent::SetSceneCamera { settings } if settings.snap.enabled)), "{out:?}");
    let out = h.click("game_editor.camera.view.top", &mut draw);
    assert!(out.contains(&EditorIntent::ViewPreset { preset: ViewPreset::Top }), "{out:?}");
    let out = h.click("game_editor.camera.frame_selection", &mut draw);
    assert!(out.contains(&EditorIntent::FrameSelection), "{out:?}");

    let snap = SnapSettings { enabled: true, translate: 0.5, rotate_deg: 15.0, scale: 0.25 };
    assert_eq!(snap.snap_translation([0.26, -0.74, f64::NAN]), [0.5, -0.5, 0.0]);
    assert_eq!(snap.snap_angle_deg(22.0), 15.0);
    assert_eq!(snap.snap_scale([0.1, 1.1, -0.05]), [0.25, 1.0, -0.25]);
    assert_eq!(SnapSettings { enabled: false, ..snap }.snap_translation([0.26, 0.0, 0.0]), [0.26, 0.0, 0.0]);
    let wild = SceneCameraSettings { fov_deg: f64::NAN, far: -1.0, grid_size: 0.0, ..SceneCameraSettings::default() }.sanitized();
    assert_eq!(wild.fov_deg, 60.0);
    assert!(wild.far > wild.near && wild.grid_size > 0.0);
    for p in ViewPreset::ALL {
        let d = p.look_direction();
        assert!(((d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() - 1.0).abs() < 1e-9);
    }
}

// ---------------------------------------------------------------- Intents and text

#[test]
fn intents_round_trip_through_json() {
    let intents = vec![
        EditorIntent::Select { ids: vec![ObjectId(1)], mode: SelectMode::Toggle },
        EditorIntent::Reparent { child: ObjectId(2), parent: None },
        EditorIntent::SetTransform { id: ObjectId(3), transform: Transform::from_translation([1.0, 2.0, 3.0]) },
        EditorIntent::SetComponent { id: ObjectId(3), index: 0, component: Component::Light(Light::default()) },
        EditorIntent::Connect { graph: "g".into(), from: PinRef::new(1, "a"), to: PinRef::new(2, "b"), replaces: vec![] },
        EditorIntent::SetMaterial { material: MaterialFields::default() },
        EditorIntent::PickTexture { material: "m".into(), slot: TextureSlotKind::Emissive },
        EditorIntent::Play { action: PlayAction::Step { steps: 3 } },
        EditorIntent::SetSceneCamera { settings: SceneCameraSettings::default() },
        EditorIntent::ViewPreset { preset: ViewPreset::Iso },
        EditorIntent::FrameSelection,
    ];
    for i in intents {
        let text = serde_json::to_string(&i).unwrap_or_default();
        let back: EditorIntent = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{text}: {e}"));
        assert_eq!(back, i);
        assert!(text.starts_with("{\"intent\":"), "{text}");
    }
}

/// The pending catalog file, parsed.
fn catalog() -> serde_json::Value {
    // The panels' own file, and the scene cameras' (their rig templates' fields and labels).
    let mut out = serde_json::json!({});
    for file in ["game-editor-panels.json", "game-scene-cameras.json"] {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/locales/pending").join(file);
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let v: serde_json::Value = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{e}"));
        for (lang, messages) in v.as_object().cloned().unwrap_or_default() {
            let entry = out.as_object_mut().map(|o| o.entry(lang).or_insert_with(|| serde_json::json!({})));
            if let (Some(serde_json::Value::Object(to)), serde_json::Value::Object(from)) = (entry, messages) {
                to.extend(from);
            }
        }
    }
    out
}

/// Every message id this crate reads: the literal `t("…")` calls in its sources, and the field,
/// choice and component ids of the built-in components.
fn used_ids() -> std::collections::BTreeSet<String> {
    let mut ids = std::collections::BTreeSet::new();
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for entry in std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("{e}")).flatten() {
        if entry.path().file_name().is_some_and(|n| n == "tests.rs") {
            continue;
        }
        let text = std::fs::read_to_string(entry.path()).unwrap_or_default();
        let mut pieces = text.split("t(\"game_editor.");
        let mut before = pieces.next().unwrap_or_default();
        for part in pieces {
            // `t(` itself, not the end of another name (`handle_at(`).
            let own = !before.ends_with(|c: char| c.is_alphanumeric() || c == '_');
            if own && let Some(end) = part.find('"') {
                ids.insert(format!("game_editor.{}", &part[..end]));
            }
            before = part;
        }
    }
    fn keys(v: &serde_json::Value, out: &mut std::collections::BTreeSet<String>) {
        match v {
            serde_json::Value::Object(m) => {
                for (k, v) in m {
                    // Tags and externally tagged variant names are choices, not fields.
                    if !matches!(k.as_str(), "type" | "shape" | "source" | "perspective" | "orthographic") {
                        out.insert(format!("game_editor.field.{k}"));
                    }
                    keys(v, out);
                }
            }
            serde_json::Value::Array(a) => a.iter().for_each(|v| keys(v, out)),
            _ => {}
        }
    }
    for t in inspector::builtin_templates() {
        ids.insert(format!("game_editor.component.{}", t.name));
        let v = serde_json::to_value(&t.component).unwrap_or_default();
        let v = match v {
            serde_json::Value::Object(mut m) if t.name == "custom" => {
                m.remove("kind");
                serde_json::Value::Object(m)
            }
            v => v,
        };
        keys(&v, &mut ids);
    }
    for h in json_edit::builtin_hints() {
        ids.insert(format!("game_editor.field.{}", h.key));
        for c in h.choices {
            let name = match &c {
                serde_json::Value::String(s) => s.clone(),
                serde_json::Value::Object(m) => {
                    m.get(&h.key).and_then(|v| v.as_str()).map(str::to_owned).or_else(|| m.keys().next().cloned()).unwrap_or_default()
                }
                _ => String::new(),
            };
            ids.insert(format!("game_editor.choice.{name}"));
            keys(&c, &mut ids);
        }
    }
    for k in TextureSlotKind::ALL {
        ids.insert(format!("game_editor.choice.{}", k.name()));
    }
    for p in UvProjection::ALL {
        ids.insert(format!("game_editor.choice.{}", p.name()));
    }
    for p in ViewPreset::ALL {
        ids.insert(format!("game_editor.choice.{}", p.name()));
    }
    for name in ["opaque", "mask", "blend", "orbit", "fly", "perspective", "orthographic"] {
        ids.insert(format!("game_editor.choice.{name}"));
    }
    ids
}

#[test]
fn every_message_is_in_the_catalog_in_every_required_language() {
    let catalog = catalog();
    let ids = used_ids();
    assert!(ids.len() > 60, "{ids:?}");
    let en = catalog["en"].as_object().cloned().unwrap_or_default();
    for id in &ids {
        assert!(en.contains_key(id), "{id} is not in the English catalog");
    }
    for lang in ["ar", "de", "he", "ja", "ko", "vi", "zh"] {
        let l = catalog[lang].as_object().cloned().unwrap_or_default();
        for id in en.keys() {
            assert!(l.contains_key(id), "{id} is not translated into {lang}");
        }
        for id in l.keys() {
            assert!(en.contains_key(id), "{lang} has {id}, which English lacks");
        }
    }
    // Placeholders match in every language.
    for (id, text) in &en {
        let names = |s: &str| {
            let mut v: Vec<String> = s.split('{').skip(1).filter_map(|p| p.split_once('}').map(|(n, _)| n.to_owned())).collect();
            v.sort();
            v
        };
        let want = names(text.as_str().unwrap_or_default());
        for lang in ["ar", "de", "he", "ja", "ko", "vi", "zh"] {
            let got = names(catalog[lang][id].as_str().unwrap_or_default());
            assert_eq!(got, want, "{lang} {id}");
        }
    }
}
