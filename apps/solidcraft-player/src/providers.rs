//! The behaviour and physics crates, plugged into the player: Logic Graphs (`game-logic`),
//! TypeScript (`game-script`) and physics (`game-physics`). Each is a [`SystemProvider`] that
//! reads what it needs from the bundle (kept files `graphs/*.json` and `scripts/*.ts`, baked
//! models) and makes its system only when the game uses it.
//!
//! Step order (see [`crate::player::default_providers`]): the player's Rust behaviours, then
//! TypeScript, then physics (it acts on the requests the scripts just sent), then Logic Graphs
//! (they read the step's collisions).
use game_core::{BehaviourSource, CadModel, Component, ScriptLanguage, System};
use game_logic::{LogicSystem, graph_name};
use game_physics::{PhysicsSettings, PhysicsSystem};
use game_script::{BehaviourRegistry, ScriptSystem};

use crate::PlayerError;
use crate::bundle::Bundle;
use crate::systems::SystemProvider;

/// The seed of the behaviour crates' random numbers, so a replay with the same inputs is the
/// same game.
pub const BEHAVIOUR_SEED: u64 = 0x5eed_1061c;

/// Whether any object or prefab of the game has a behaviour this test accepts.
fn uses(bundle: &Bundle, wanted: impl Fn(&BehaviourSource) -> bool) -> bool {
    let objects = bundle.game.scenes.iter().flat_map(|s| s.objects.iter()).chain(bundle.game.prefabs.iter().flat_map(|p| p.objects.iter()));
    objects.flat_map(|o| o.components.iter()).any(|c| matches!(c, Component::Behaviour(b) if wanted(&b.source)))
}

/// The bundle's kept files under `folder` with `extension`, as text (files that are not UTF-8
/// are skipped with a warning).
fn texts<'a>(bundle: &'a Bundle, folder: &'a str, extension: &'a str) -> impl Iterator<Item = (&'a str, &'a str)> + 'a {
    bundle.files.iter().filter(move |(p, _)| p.starts_with(folder) && p.ends_with(extension)).filter_map(|(p, bytes)| {
        match std::str::from_utf8(bytes) {
            Ok(t) => Some((p.as_str(), t)),
            Err(_) => {
                log::warn!("{p} is not UTF-8 text; skipped");
                None
            }
        }
    })
}

/// Logic Graphs: every `graphs/*.json` of the bundle, compiled once.
#[derive(Debug, Clone, Copy, Default)]
pub struct LogicProvider;

fn is_graph(source: &BehaviourSource) -> bool {
    matches!(source, BehaviourSource::Graph { .. })
}

impl SystemProvider for LogicProvider {
    fn name(&self) -> &str {
        "logic-graphs"
    }

    fn systems(&self, bundle: &Bundle) -> Result<Vec<Box<dyn System>>, PlayerError> {
        if !uses(bundle, is_graph) {
            return Ok(Vec::new());
        }
        let mut system = LogicSystem::new(BEHAVIOUR_SEED);
        let mut loaded = 0usize;
        for (path, text) in texts(bundle, "graphs/", ".json") {
            let name = graph_name(path).to_owned();
            match system.add_graph_json(&name, text) {
                Ok(()) => loaded += 1,
                // A broken graph is reported and left out; the objects using it do nothing.
                Err(errors) => {
                    for e in errors.iter().take(8) {
                        log::warn!("{path}: {e}");
                    }
                }
            }
        }
        log::info!("{loaded} Logic Graph(s) loaded");
        Ok(vec![Box::new(system)])
    }

    fn handles(&self, source: &BehaviourSource) -> bool {
        is_graph(source)
    }
}

/// TypeScript behaviours: every `scripts/*.ts` of the bundle, on the embedded QuickJS runtime.
/// Rust behaviour components are left to the player's own registry.
#[derive(Debug, Clone, Copy, Default)]
pub struct ScriptProvider;

fn is_typescript(source: &BehaviourSource) -> bool {
    matches!(source, BehaviourSource::Script { language: ScriptLanguage::TypeScript, .. })
}

impl SystemProvider for ScriptProvider {
    fn name(&self) -> &str {
        "typescript"
    }

    fn systems(&self, bundle: &Bundle) -> Result<Vec<Box<dyn System>>, PlayerError> {
        if !uses(bundle, is_typescript) {
            return Ok(Vec::new());
        }
        let mut system = ScriptSystem::with_limits(BehaviourRegistry::new(), game_script::step_limits(), BEHAVIOUR_SEED).typescript_only();
        for (path, text) in texts(bundle, "scripts/", ".ts") {
            system.add_script(path, text);
        }
        #[cfg(target_arch = "wasm32")]
        system.set_clock(crate::web::now_ms);
        Ok(vec![Box::new(system)])
    }

    fn handles(&self, source: &BehaviourSource) -> bool {
        is_typescript(source)
    }
}

/// Rigid-body physics: a `PhysicsSystem` when any object or prefab of the game has a rigid body,
/// fed every baked model the game's CAD components name (for `from_cad` colliders, CAD masses
/// and kept joints). A game without rigid bodies (a kinematic one, such as Foundry Front) runs
/// without it, and none of its colliders costs anything.
#[derive(Debug, Clone, Copy, Default)]
pub struct PhysicsProvider;

/// Whether the game has any rigid body, in a scene or a prefab.
pub fn uses_physics(bundle: &Bundle) -> bool {
    let objects = bundle.game.scenes.iter().flat_map(|s| s.objects.iter()).chain(bundle.game.prefabs.iter().flat_map(|p| p.objects.iter()));
    objects.flat_map(|o| o.components.iter()).any(|c| matches!(c, Component::RigidBody(_)))
}

impl SystemProvider for PhysicsProvider {
    fn name(&self) -> &str {
        "physics"
    }

    fn systems(&self, bundle: &Bundle) -> Result<Vec<Box<dyn System>>, PlayerError> {
        if !uses_physics(bundle) {
            return Ok(Vec::new());
        }
        let mut system = PhysicsSystem::new(PhysicsSettings::default());
        // Each design once, under the path the components use (a bundle may key it by stem).
        let objects = bundle.game.scenes.iter().flat_map(|s| s.objects.iter()).chain(bundle.game.prefabs.iter().flat_map(|p| p.objects.iter()));
        let mut designs: Vec<&str> = objects
            .flat_map(|o| o.components.iter())
            .filter_map(|c| if let Component::CadModel(CadModel { design, .. }) = c { Some(design.as_str()) } else { None })
            .collect();
        designs.sort_unstable();
        designs.dedup();
        let mut fed = 0usize;
        for design in designs {
            let Some(model) = bundle.model_for(design) else { continue };
            let mut model = model.clone();
            model.design = design.to_owned();
            match system.add_model(model) {
                Ok(()) => fed += 1,
                // A model the bundle checked and physics refuses: its colliders are left out
                // (physics warns when an object needs it), the game goes on.
                Err(e) => log::warn!("physics: {design}: {e}"),
            }
        }
        // Contact materials: each game material's friction and bounce (from its CAD material,
        // unless the file sets its own), for colliders that set neither.
        let mut warnings = Vec::new();
        for (id, m) in crate::materials::definitions(bundle, &mut warnings) {
            let p = m.physical();
            if let Err(e) = system.add_contact_material(&id, p.dynamic_friction, p.restitution) {
                log::warn!("physics: material {id}: {e}");
            }
        }
        log::info!("physics on, with {fed} baked design(s)");
        Ok(vec![Box::new(system)])
    }
}
