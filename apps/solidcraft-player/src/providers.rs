//! The behaviour crates, plugged into the player: Logic Graphs (`game-logic`) and TypeScript
//! (`game-script`). Each is a [`SystemProvider`] that reads its sources from the bundle's kept
//! files (`graphs/*.json`, `scripts/*.ts`) and makes its system only when the game uses it.
//!
//! Step order (see [`crate::player::default_providers`]): the player's Rust behaviours, then
//! TypeScript, then physics when it is linked in, then Logic Graphs (they read the step's
//! collisions).
use game_core::{BehaviourSource, Component, ScriptLanguage, System};
use game_logic::{LogicSystem, graph_name};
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
