//! Surface-local history of normal contact loads over the fixed solver steps.
use std::collections::BTreeMap;

use rapier3d::prelude::{ColliderHandle, PhysicsWorld, Vector};

const CELL_MM: f64 = 10.0;
pub const PATCH_AREA_MM2: f64 = CELL_MM * CELL_MM;
const MAX_PATCHES: usize = 2048;

#[derive(Default)]
pub(crate) struct ContactMap {
    patches: BTreeMap<(u32, [i64; 3]), Patch>,
    pub(crate) truncated: bool,
}

struct Patch {
    collider: ColliderHandle,
    source: usize,
    local: Vector,
    step_time: f64,
    current: f64,
    peak: f64,
    peak_time: f64,
}

pub struct ContactLoad {
    pub source: usize,
    pub local_mm: [f64; 3],
    pub world_mm: [f64; 3],
    pub current_n: f64,
    pub peak_n: f64,
    pub peak_time: f64,
}

impl ContactMap {
    pub(crate) fn record(&mut self, world: &PhysicsWorld, unit: f64, dt: f64, time: f64) {
        for pair in world.contact_pairs().filter(|p| p.has_any_active_contact()) {
            for m in pair.solver_manifolds() {
                for p in &m.points {
                    let force = f64::from(p.data.impulse) * unit / (1000.0 * dt);
                    if !force.is_finite() || force <= 0.0 {
                        continue;
                    }
                    for (handle, local, subshape) in
                        [(pair.collider1, p.local_p1, m.subshape_pos1()), (pair.collider2, p.local_p2, m.subshape_pos2())]
                    {
                        let Some(collider) = world.colliders.get(handle) else { continue };
                        // Zero is the optional artificial floor, which has no design surface.
                        let Some(source) = collider.user_data.checked_sub(1).and_then(|id| usize::try_from(id).ok()) else { continue };
                        let local = subshape.map_or(local, |pose| *pose * local);
                        if !local.is_finite() {
                            continue;
                        }
                        let cell = local.to_array().map(|v| (f64::from(v) * unit / CELL_MM).floor() as i64);
                        let key = (handle.into_raw_parts().0, cell);
                        if self.patches.len() >= MAX_PATCHES && !self.patches.contains_key(&key) {
                            self.truncated = true;
                            continue;
                        }
                        let patch = self.patches.entry(key).or_insert(Patch {
                            collider: handle,
                            source,
                            local,
                            step_time: time,
                            current: 0.0,
                            peak: 0.0,
                            peak_time: time,
                        });
                        if patch.step_time != time {
                            patch.step_time = time;
                            patch.current = 0.0;
                        }
                        patch.current += force;
                        if patch.current > patch.peak {
                            patch.peak = patch.current;
                            patch.peak_time = time;
                            patch.local = local;
                        }
                    }
                }
            }
        }
    }

    pub(crate) fn loads(&self, world: &PhysicsWorld, unit: f64, time: f64) -> Vec<ContactLoad> {
        let mm = |p: Vector| p.to_array().map(|v| f64::from(v) * unit);
        self.patches
            .values()
            .filter_map(|patch| {
                let collider = world.colliders.get(patch.collider)?;
                Some(ContactLoad {
                    source: patch.source,
                    local_mm: mm(patch.local),
                    world_mm: mm(*collider.position() * patch.local),
                    current_n: if patch.step_time == time { patch.current } else { 0.0 },
                    peak_n: patch.peak,
                    peak_time: patch.peak_time,
                })
            })
            .collect()
    }
}
