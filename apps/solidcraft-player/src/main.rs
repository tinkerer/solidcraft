//! `solidcraft-player [GAME] [--scene NAME] [--headless --frames N [--hold BINDING[@FROM..UNTIL]]…]`
//!
//! GAME is a game folder, a `.scgame` zip or a `game.json`; without one the built-in demo plays.
//! In a browser the page runs the player (see `web.rs`); `main` only starts it.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

#[cfg(target_arch = "wasm32")]
fn main() {
    solidcraft_player::logger::init();
    solidcraft_player::web::start();
}

#[cfg(not(target_arch = "wasm32"))]
use std::io::Write as _;

#[cfg(not(target_arch = "wasm32"))]
fn main() -> std::process::ExitCode {
    solidcraft_player::logger::init();
    match native_main(std::env::args().skip(1).collect()) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            // A closed pipe must not panic (Cargo.toml's `print_stderr`).
            let _ = writeln!(std::io::stderr(), "solidcraft-player: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn native_main(args: Vec<String>) -> Result<(), solidcraft_player::PlayerError> {
    use solidcraft_player::PlayerError;
    use solidcraft_player::bundle::Bundle;

    let opts = solidcraft_player::headless::Options::parse(&args)?;
    if opts.help {
        let _ = writeln!(std::io::stdout(), "{}", solidcraft_player::headless::USAGE);
        return Ok(());
    }
    if let Some(dir) = &opts.export_demo {
        return solidcraft_player::demo::export(std::path::Path::new(dir));
    }
    let bundle = match &opts.game {
        Some(path) => Bundle::load_path(std::path::Path::new(path))?,
        None => solidcraft_player::demo::demo_bundle()?,
    };
    if opts.headless {
        let record = opts.audio_wav.is_some();
        let (report, wav) = solidcraft_player::headless::run_with_audio(bundle, opts.scene.as_deref(), opts.frames, &opts.holds, record)?;
        if let (Some(path), Some(wav)) = (&opts.audio_wav, wav) {
            std::fs::write(path, wav).map_err(|e| PlayerError::Read { path: path.clone(), message: e.to_string() })?;
        }
        let text = serde_json::to_string_pretty(&report).map_err(|e| PlayerError::Usage(e.to_string()))?;
        let _ = writeln!(std::io::stdout(), "{text}");
        return Ok(());
    }
    let player = solidcraft_player::player::Player::new(bundle, opts.scene.as_deref(), &solidcraft_player::player::default_providers())?;
    solidcraft_player::native::run(player)
}
