//! The initial world as checked construction data. Runtime handles and Rapier's private
//! acceleration structures are process-local. The cooked shapes retain their mesh sharing.
use super::{Prepared, WorldBuilder};
use crate::{Collider, Fit, MAX_COLLIDERS, Mesh, Scene, World, shape_worker};
use serde::{Deserialize, Serialize};

const LIMIT: usize = 64 << 20;
type Pair = (Option<usize>, Option<usize>);

#[derive(Serialize, Deserialize)]
pub struct WorldRecipe {
    unit: f64,
    model: Vec<u8>,
    colliders: Vec<Vec<Collider>>,
    ground: Vec<Collider>,
    floor: bool,
    meshes: Vec<[u8; 32]>,
    shapes: Vec<(usize, Fit, Vec<u8>)>,
    ignored: Vec<Pair>,
    notes: Vec<String>,
}

/// Incremental restoration so a large collection of terrain shapes never monopolizes the UI.
pub struct WorldRestore {
    scene: Scene,
    prepared: Option<Prepared>,
    records: std::vec::IntoIter<(usize, Fit, Vec<u8>)>,
    #[cfg(target_arch = "wasm32")]
    meshes: Vec<[u8; 32]>,
    ignored: Vec<Pair>,
    builder: Option<WorldBuilder>,
    total: usize,
    done: usize,
}

impl WorldRecipe {
    pub fn capture(scene: &Scene, prepared: &Prepared, meshes: &[[u8; 32]]) -> Option<Self> {
        if prepared.next != prepared.wanted.len() || meshes.len() != scene.meshes.len() {
            return None;
        }
        let mut size = 0usize;
        let mut shapes = Vec::new();
        for &(index, fit) in &prepared.wanted {
            let shape = prepared.shapes.made.get(&(index, fit))?.as_ref();
            let bytes = if let Some(shape) = shape.filter(|s| s.as_trimesh().is_some()) {
                shape_worker::cooked::encode_ground_limited(shape, LIMIT)?
            } else {
                shape_worker::encode_convex(shape).ok()?
            };
            size = size.checked_add(bytes.len())?;
            if size > LIMIT {
                return None;
            }
            shapes.push((index, fit, bytes));
        }
        Some(Self {
            model: serde_json::to_vec(&scene.model).ok()?,
            colliders: scene.colliders.clone(),
            ground: scene.ground.clone(),
            floor: scene.floor,
            meshes: meshes.to_vec(),
            unit: prepared.unit,
            shapes,
            notes: prepared.shapes.notes.clone(),
            ignored: Vec::new(),
        })
    }

    pub fn encode(mut self, world: &World) -> Option<Vec<u8>> {
        self.ignored = world.ignored().to_vec();
        let bytes = postcard::to_allocvec(&self).ok()?;
        (bytes.len() < LIMIT - 64).then_some(bytes)
    }

    /// Restore into a private scene, publishing it only after all records have been admitted.
    pub fn open(bytes: &[u8], template: &Scene, surfaces: usize) -> Option<WorldRestore> {
        if bytes.len() > LIMIT {
            return None;
        }
        let (recipe, trailing) = postcard::take_from_bytes::<Self>(bytes).ok()?;
        if !trailing.is_empty()
            || recipe.meshes.len() > MAX_COLLIDERS
            || recipe.shapes.len() > MAX_COLLIDERS
            || !(1.0..=1000.0).contains(&recipe.unit)
            || recipe.model != serde_json::to_vec(&template.model).ok()?
            || recipe.ignored.iter().any(|(a, b)| a == b || a.iter().chain(b).any(|&i| i >= template.model.bodies.len()))
        {
            return None;
        }
        let scene = Scene {
            model: template.model.clone(),
            options: template.options,
            floor: recipe.floor,
            ground: recipe.ground,
            colliders: recipe.colliders,
            meshes: vec![Mesh::default(); recipe.meshes.len()],
        };
        scene.validate().ok()?;
        if scene.ground.iter().chain(scene.colliders.iter().flatten()).any(|c| c.source >= surfaces) {
            return None;
        }
        let mut prepared = Prepared::new(&scene);
        prepared.unit = recipe.unit;
        if prepared.wanted.len() != recipe.shapes.len() {
            return None;
        }
        if !recipe.shapes.iter().map(|(i, fit, _)| (*i, *fit)).eq(prepared.wanted.iter().copied()) {
            return None;
        }
        prepared.shapes.notes = recipe.notes;
        let total = recipe.shapes.len() + scene.ground.len() + scene.colliders.iter().map(Vec::len).sum::<usize>() + 1;
        Some(WorldRestore {
            scene,
            prepared: Some(prepared),
            records: recipe.shapes.into_iter(),
            #[cfg(target_arch = "wasm32")]
            meshes: recipe.meshes,
            ignored: recipe.ignored,
            builder: None,
            total,
            done: 0,
        })
    }
}

impl WorldRestore {
    pub fn progress(&self) -> (usize, usize) {
        (self.done, self.total)
    }
    /// Restore one shape or placement. An invalid record asks the caller to rebuild from CAD.
    pub fn advance(&mut self) -> Result<Option<World>, String> {
        self.done += 1;
        if let Some((index, fit, bytes)) = self.records.next() {
            let prepared = self.prepared.as_mut().ok_or("missing prepared world")?;
            #[cfg(target_arch = "wasm32")]
            let cached = cached_shape(self.meshes.get(index).ok_or("missing mesh")?, fit, prepared.unit, self.scene.options.pieces);
            #[cfg(not(target_arch = "wasm32"))]
            let cached = None;
            let shape = if let Some(shape) = cached {
                Some(shape)
            } else if bytes.starts_with(shape_worker::cooked::GROUND_TAG) {
                if fit != Fit::Exact {
                    return Err("unexpected triangle mesh".into());
                }
                Some(shape_worker::cooked::restore_shape_limited(&bytes, LIMIT).ok_or("invalid baked triangle mesh")?)
            } else {
                shape_worker::decode(&bytes)?
            };
            prepared.shapes.made.insert((index, fit), shape);
            return Ok(None);
        }
        if let Some(mut prepared) = self.prepared.take() {
            prepared.next = prepared.wanted.len();
            self.builder = Some(WorldBuilder::new(&self.scene, prepared).map_err(|e| e.to_string())?);
        }
        if self.builder.as_mut().is_some_and(|b| b.place_next(&self.scene)) {
            return Ok(None);
        }
        let builder = self.builder.take().ok_or("missing world builder")?;
        Ok(Some(builder.finish_with_overlaps(&self.scene, Some(&self.ignored))))
    }
    pub fn floor(&self) -> bool {
        self.scene.floor
    }
}

#[cfg(target_arch = "wasm32")]
fn cached_shape(digest: &[u8; 32], fit: Fit, unit: f64, pieces: u32) -> Option<shape_worker::browser::Cooked> {
    let mut recipe = [0u8; 45];
    recipe[..32].copy_from_slice(digest);
    recipe[32..40].copy_from_slice(&unit.to_le_bytes());
    if fit == Fit::Exact {
        return shape_worker::browser::cooked(13, &recipe[..40]);
    }
    recipe[40..44].copy_from_slice(&pieces.to_le_bytes());
    recipe[44] = u8::from(fit == Fit::Pieces);
    shape_worker::browser::cooked(14, &recipe)
}
