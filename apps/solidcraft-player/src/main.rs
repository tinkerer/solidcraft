//! `solidcraft-player [GAME] [--scene NAME] [--headless --frames N [--hold BINDING[@FROM..UNTIL]]…]`
//!
//! GAME is a game folder, a `.scgame` zip or a `game.json`. Without one the player plays the game
//! appended to its own executable, else `game.scgame` beside it, else the built-in demo.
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
        None => match embedded_game()? {
            Some(bundle) => bundle,
            None => match beside_player() {
                Some(path) => Bundle::load_path(&path)?,
                None => solidcraft_player::demo::demo_bundle()?,
            },
        },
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
    solidcraft_player::native::run(player, opts.renderer)
}

/// The game carried inside this very executable (`game build --embed` appends it).
#[cfg(not(target_arch = "wasm32"))]
fn embedded_game() -> Result<Option<solidcraft_player::bundle::Bundle>, solidcraft_player::PlayerError> {
    match std::env::current_exe() {
        Ok(exe) => solidcraft_player::bundle::Bundle::embedded_in(&exe),
        Err(_) => Ok(None),
    }
}

/// The game a built native player ships with: `player.json`'s bundle, or `game.scgame`, in the
/// player's folder (`game build --target native` puts them there).
#[cfg(not(target_arch = "wasm32"))]
fn beside_player() -> Option<std::path::PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    if let Ok(text) = std::fs::read_to_string(dir.join("player.json"))
        && let Ok(m) = solidcraft_player::bundle::WebManifest::from_json(&text)
        && let Some(b) = m.bundle
        && !b.contains("..")
        && !b.starts_with('/')
    {
        let p = dir.join(b);
        if p.exists() {
            return Some(p);
        }
    }
    let p = dir.join("game.scgame");
    p.exists().then_some(p)
}
