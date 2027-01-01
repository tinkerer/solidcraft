//! Plays a Foundry Front match headless, the AI on both sides, and prints the ERP report.
//!
//!     cargo run -p solidcraft-game-foundry --example skirmish_report -- [game.json] [seed] [minutes]
//!
//! Defaults: games/foundry-front/game.json, seed 42, 6 minutes, scene "demo" (autoplay).
#![allow(clippy::print_stderr)]

use solidcraft_game_core::{Game, System, World};
use solidcraft_game_foundry::FoundrySystem;
use solidcraft_game_foundry::report::match_report;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let path = args.get(1).cloned().unwrap_or_else(|| "games/foundry-front/game.json".into());
    let seed: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(42);
    let minutes: u64 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(6).clamp(1, 120);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("{path}: {e}");
            std::process::exit(1);
        }
    };
    let game = match Game::from_json(&text) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("{path}: {e}");
            std::process::exit(1);
        }
    };
    let mut world = match World::with_seed(game, Some("demo"), seed) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    world.input.viewport = [1600.0, 900.0];
    let mut sys = FoundrySystem::new();
    let dt = world.scene.settings.fixed_dt;
    let steps = ((minutes * 60) as f64 / dt).round() as u64;
    let mut done = steps;
    for i in 0..steps {
        if let Err(e) = world.step(&mut [&mut sys as &mut dyn System], dt) {
            eprintln!("step {i}: {e}");
            std::process::exit(1);
        }
        world.input.begin_frame();
        if sys.front().is_some_and(|f| f.winner.is_some()) {
            done = i + 1;
            break;
        }
    }
    match sys.front() {
        Some(ff) => println!("{}", match_report(ff, seed, done, 60)),
        None => eprintln!("the game has no foundry_front behaviour"),
    }
}
