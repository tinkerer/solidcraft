//! Fast lookups over a scene: objects in hierarchy order, by tag and by component kind, and every
//! object's world transform in one pass.
//!
//! [`Scene`]'s own lookups (`get`, `children`) walk the object list, which is fine for one call
//! and slow for a frame's worth. A [`SceneIndex`] is built once (linear time) and answers each
//! lookup in logarithmic time; a [`TransformCache`] holds every object's scene-space transform,
//! each computed once from its parent's. Both are snapshots: build them again after the scene
//! changes ([`crate::World`] refreshes its cache at every step).
use std::collections::BTreeMap;

use crate::{GameObject, ObjectId, Scene, Transform};

/// Lookups over one scene, built by [`Scene::index`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SceneIndex {
    position: BTreeMap<ObjectId, usize>,
    children: BTreeMap<ObjectId, Vec<ObjectId>>,
    roots: Vec<ObjectId>,
    order: Vec<ObjectId>,
    depth: BTreeMap<ObjectId, usize>,
    by_tag: BTreeMap<String, Vec<ObjectId>>,
    by_kind: BTreeMap<String, Vec<ObjectId>>,
}

impl SceneIndex {
    /// Indexes `scene`. A scene that fails [`Scene::validate`] still indexes: an object whose
    /// parent is missing counts as a root, and objects caught in a parent loop come last in
    /// hierarchy order, in list order.
    pub fn new(scene: &Scene) -> SceneIndex {
        let mut position = BTreeMap::new();
        for (i, o) in scene.objects.iter().enumerate() {
            position.entry(o.id).or_insert(i);
        }
        let mut children: BTreeMap<ObjectId, Vec<ObjectId>> = BTreeMap::new();
        let mut roots = Vec::new();
        for (i, o) in scene.objects.iter().enumerate() {
            // A duplicated id is indexed once, at its first position.
            if position.get(&o.id) != Some(&i) {
                continue;
            }
            match o.parent {
                Some(p) if position.contains_key(&p) => children.entry(p).or_default().push(o.id),
                _ => roots.push(o.id),
            }
        }
        // Pre-order walk without recursion: a parent, then its subtree, then its next sibling.
        let mut order = Vec::with_capacity(position.len());
        let mut depth = BTreeMap::new();
        let mut stack: Vec<(ObjectId, usize)> = roots.iter().rev().map(|&r| (r, 0)).collect();
        while let Some((id, d)) = stack.pop() {
            if depth.contains_key(&id) {
                continue;
            }
            depth.insert(id, d);
            order.push(id);
            if let Some(kids) = children.get(&id) {
                stack.extend(kids.iter().rev().map(|&k| (k, d + 1)));
            }
        }
        for (i, o) in scene.objects.iter().enumerate() {
            if position.get(&o.id) == Some(&i) && !depth.contains_key(&o.id) {
                depth.insert(o.id, 0);
                order.push(o.id);
            }
        }
        let mut by_tag: BTreeMap<String, Vec<ObjectId>> = BTreeMap::new();
        let mut by_kind: BTreeMap<String, Vec<ObjectId>> = BTreeMap::new();
        for id in &order {
            let Some(o) = position.get(id).and_then(|&i| scene.objects.get(i)) else { continue };
            for t in &o.tags {
                let list = by_tag.entry(t.clone()).or_default();
                if list.last() != Some(id) {
                    list.push(*id);
                }
            }
            for c in &o.components {
                let list = by_kind.entry(c.kind().to_owned()).or_default();
                if list.last() != Some(id) {
                    list.push(*id);
                }
            }
        }
        SceneIndex { position, children, roots, order, depth, by_tag, by_kind }
    }

    /// Where the object sits in `scene.objects`.
    pub fn position(&self, id: ObjectId) -> Option<usize> {
        self.position.get(&id).copied()
    }

    pub fn contains(&self, id: ObjectId) -> bool {
        self.position.contains_key(&id)
    }

    /// The object, looked up in the scene this index was built from.
    pub fn get<'s>(&self, scene: &'s Scene, id: ObjectId) -> Option<&'s GameObject> {
        self.position(id).and_then(|i| scene.objects.get(i)).filter(|o| o.id == id)
    }

    /// Direct children, in list order.
    pub fn children(&self, id: ObjectId) -> &[ObjectId] {
        self.children.get(&id).map_or(&[], Vec::as_slice)
    }

    /// Objects with no parent (or whose parent is missing), in list order.
    pub fn roots(&self) -> &[ObjectId] {
        &self.roots
    }

    /// Every object, parents before children, siblings in list order (what a hierarchy panel shows).
    pub fn hierarchy_order(&self) -> &[ObjectId] {
        &self.order
    }

    /// How many parents the object has (0 for a root).
    pub fn depth(&self, id: ObjectId) -> Option<usize> {
        self.depth.get(&id).copied()
    }

    /// The object and everything under it, in hierarchy order.
    pub fn subtree(&self, id: ObjectId) -> Vec<ObjectId> {
        if !self.contains(id) {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut stack = vec![id];
        while let Some(at) = stack.pop() {
            if out.len() > self.order.len() {
                break;
            }
            out.push(at);
            stack.extend(self.children(at).iter().rev());
        }
        out
    }

    /// Objects carrying `tag`, in hierarchy order.
    pub fn with_tag(&self, tag: &str) -> &[ObjectId] {
        self.by_tag.get(tag).map_or(&[], Vec::as_slice)
    }

    /// Objects carrying a component of `kind` (`"camera"`, a custom kind), in hierarchy order.
    pub fn with_component(&self, kind: &str) -> &[ObjectId] {
        self.by_kind.get(kind).map_or(&[], Vec::as_slice)
    }

    /// Every tag in the scene, sorted.
    pub fn tags(&self) -> impl Iterator<Item = &str> {
        self.by_tag.keys().map(String::as_str)
    }

    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }
}

/// Every object's transform in scene space, built by [`Scene::world_transforms`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TransformCache {
    world: BTreeMap<ObjectId, Transform>,
}

impl TransformCache {
    /// Computes every world transform in one pass over the hierarchy (each object once).
    pub fn new(scene: &Scene) -> TransformCache {
        TransformCache::from_index(scene, &SceneIndex::new(scene))
    }

    /// The same, reusing an index already built for `scene`.
    pub fn from_index(scene: &Scene, index: &SceneIndex) -> TransformCache {
        let mut world: BTreeMap<ObjectId, Transform> = BTreeMap::new();
        for &id in index.hierarchy_order() {
            let Some(o) = index.get(scene, id) else { continue };
            let t = match o.parent.and_then(|p| world.get(&p)) {
                Some(parent) => parent.mul(&o.transform),
                None => o.transform,
            };
            world.insert(id, t);
        }
        TransformCache { world }
    }

    /// The object's scene-space transform.
    pub fn get(&self, id: ObjectId) -> Option<Transform> {
        self.world.get(&id).copied()
    }

    /// The object's position in scene space.
    pub fn position(&self, id: ObjectId) -> Option<[f64; 3]> {
        self.world.get(&id).map(|t| t.translation)
    }

    pub fn iter(&self) -> impl Iterator<Item = (ObjectId, &Transform)> {
        self.world.iter().map(|(id, t)| (*id, t))
    }

    pub fn len(&self) -> usize {
        self.world.len()
    }

    pub fn is_empty(&self) -> bool {
        self.world.is_empty()
    }
}

impl Scene {
    /// Builds the lookups in [`SceneIndex`].
    pub fn index(&self) -> SceneIndex {
        SceneIndex::new(self)
    }

    /// Every object's scene-space transform, each computed once.
    pub fn world_transforms(&self) -> TransformCache {
        TransformCache::new(self)
    }

    /// Object ids, parents before children, siblings in list order.
    pub fn hierarchy_order(&self) -> Vec<ObjectId> {
        SceneIndex::new(self).order
    }

    /// Objects carrying `tag`, in list order.
    pub fn with_tag<'a>(&'a self, tag: &'a str) -> impl Iterator<Item = &'a GameObject> + 'a {
        self.objects.iter().filter(move |o| o.has_tag(tag))
    }

    /// Objects carrying a component of `kind`, in list order.
    pub fn with_component<'a>(&'a self, kind: &'a str) -> impl Iterator<Item = &'a GameObject> + 'a {
        self.objects.iter().filter(move |o| o.component(kind).is_some())
    }

    /// The object and everything under it, in hierarchy order (empty if it is not in the scene).
    pub fn descendants(&self, id: ObjectId) -> Vec<ObjectId> {
        SceneIndex::new(self).subtree(id)
    }
}
