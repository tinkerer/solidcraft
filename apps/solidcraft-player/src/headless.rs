//! Running a game with no window: fixed steps as fast as they go, input from a script of held
//! bindings, and a JSON report of where it ended. CI and the build pipeline use it to check a
//! built game loads and plays (`solidcraft-player --headless --frames 600 my-game.scgame`).
use std::collections::BTreeMap;

use serde::Serialize;

use crate::PlayerError;
use crate::audio::{AudioReport, OfflineAudio};
use crate::bundle::Bundle;
use crate::player::{Player, default_providers};

/// The most frames one headless run takes (an hour at 60 Hz).
pub const MAX_FRAMES: u64 = 216_000;

/// A binding held from one frame to another (both counted from 0; `until` is exclusive).
#[derive(Debug, Clone, PartialEq)]
pub struct Hold {
    pub binding: String,
    pub from: u64,
    pub until: u64,
}

impl Hold {
    /// `key:Space` (held throughout) or `key:Space@10..20`.
    pub fn parse(s: &str) -> Result<Hold, PlayerError> {
        let (binding, range) = match s.split_once('@') {
            Some((b, r)) => (b, Some(r)),
            None => (s, None),
        };
        if binding.is_empty() || binding.len() > 64 {
            return Err(PlayerError::Usage(format!("--hold {s:?}: no binding")));
        }
        let (from, until) = match range {
            None => (0, u64::MAX),
            Some(r) => {
                let (a, b) = r.split_once("..").ok_or_else(|| PlayerError::Usage(format!("--hold {s:?}: expected FROM..UNTIL")))?;
                let n = |x: &str| x.parse::<u64>().map_err(|_| PlayerError::Usage(format!("--hold {s:?}: {x:?} is not a frame number")));
                (n(a)?, n(b)?)
            }
        };
        Ok(Hold { binding: binding.to_owned(), from, until })
    }
}

/// Where an object ended up.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ObjectReport {
    pub name: String,
    pub translation: [f64; 3],
    pub rotation: [f64; 4],
}

/// The result of a headless run.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Report {
    pub game: String,
    pub source: String,
    pub scene: String,
    pub frames: u64,
    pub steps: u64,
    /// Game seconds simulated.
    pub time: f64,
    pub objects: usize,
    pub systems: Vec<String>,
    /// Baked parts the last frame drew.
    pub draws: usize,
    pub missing_models: Vec<String>,
    pub unhandled_behaviours: Vec<String>,
    pub events: BTreeMap<String, u64>,
    /// What the HUD shows at the end (see [`crate::hud`]).
    pub hud: String,
    /// The last behaviour errors (Logic Graph, TypeScript, Rust), newest last.
    pub errors: Vec<String>,
    /// The first objects of the scene (at most 32), in scene order.
    pub final_objects: Vec<ObjectReport>,
    /// What the game played, mixed offline.
    pub audio: AudioReport,
    /// The text of the game's published HUD panel at the end (see [`crate::hud::of_world`]), if it
    /// has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hud_panel: Option<String>,
}

/// Plays `frames` frames of one fixed step each.
pub fn run(bundle: Bundle, scene: Option<&str>, frames: u64, holds: &[Hold]) -> Result<Report, PlayerError> {
    run_with_audio(bundle, scene, frames, holds, false).map(|(r, _)| r)
}

/// As [`run`], also returning the sound it mixed as a WAV file when `record` is set.
pub fn run_with_audio(
    bundle: Bundle,
    scene: Option<&str>,
    frames: u64,
    holds: &[Hold],
    record: bool,
) -> Result<(Report, Option<Vec<u8>>), PlayerError> {
    if frames > MAX_FRAMES {
        return Err(PlayerError::Usage(format!("--frames {frames}: at most {MAX_FRAMES}")));
    }
    let mut player = Player::new(bundle, scene, &default_providers())?;
    // A 720p view, so games that pick with the pointer behave as in a window.
    player.world.input.viewport = [1280.0, 720.0];
    player.start()?;
    let mut audio = OfflineAudio::new(record);
    let mut steps = 0u64;
    for f in 0..frames {
        for h in holds {
            if f == h.from {
                player.world.input.press(&h.binding);
            }
            if f == h.until {
                player.world.input.release(&h.binding);
            }
        }
        player.step_once()?;
        steps += 1;
        let dt = player.world.scene.settings.fixed_dt;
        let sounds = player.audio_commands(dt);
        audio.frame(&player.audio, &sounds, dt);
        // Build the frame as a window would, so a game that breaks drawing fails here too.
        let _ = player.frame_scene();
    }
    let frame = player.frame_scene();
    let final_objects = player
        .world
        .scene
        .objects
        .iter()
        .take(32)
        .map(|o| ObjectReport { name: o.name.clone(), translation: o.transform.translation, rotation: o.transform.rotation })
        .collect();
    let report = Report {
        game: player.bundle().game.name.clone(),
        source: player.bundle().source.clone(),
        scene: player.world.scene.name.clone(),
        frames,
        steps,
        time: player.world.time,
        objects: player.world.scene.objects.len(),
        systems: player.system_names(),
        draws: frame.draws.len(),
        missing_models: frame.missing_models,
        unhandled_behaviours: player.unhandled.clone(),
        events: player.event_counts.clone(),
        hud: player.hud.slots.values().cloned().collect::<Vec<_>>().join("\n"),
        errors: player.hud.log.iter().filter(|(e, _)| *e).map(|(_, t)| t.clone()).collect(),
        final_objects,
        hud_panel: crate::hud::of_world(&player.world).map(|h| h.text),
        audio: audio.report(&player.audio),
    };
    Ok((report, audio.wav()))
}

pub const USAGE: &str = "\
usage: solidcraft-player [GAME] [--scene NAME] [--renderer pbr|flat] [--headless] [--frames N] [--hold BINDING[@FROM..UNTIL]]...
                         [--audio-wav FILE]

  GAME          a game folder, a .scgame bundle or a game.json (default: player.json or
                game.scgame next to the player, else the built-in demo)
  --renderer R  pbr (the game renderer, the default) or flat (the simple fallback)
  --scene NAME  start in this scene instead of the game's start scene
  --headless    no window: step the game and print a JSON report
  --frames N    fixed steps a headless run takes (default 60)
  --hold B      hold input binding B (key:W, mouse:left, pad:south) in a headless run,
                throughout or from frame FROM until frame UNTIL (key:Space@10..20)
  --audio-wav FILE   save what a headless run played as a WAV file
  --export-demo DIR  write the built-in demo as a game folder (with a web player.json) and exit";

/// The command line.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Options {
    pub game: Option<String>,
    pub scene: Option<String>,
    pub headless: bool,
    pub frames: u64,
    pub holds: Vec<Hold>,
    pub help: bool,
    /// Write the demo game folder here and exit.
    pub export_demo: Option<String>,
    /// Save a headless run's sound here.
    pub audio_wav: Option<String>,
    pub renderer: crate::renderer::RendererChoice,
}

impl Options {
    pub fn parse(args: &[String]) -> Result<Options, PlayerError> {
        let mut o = Options { frames: 60, ..Options::default() };
        let mut it = args.iter();
        let mut frames_given = false;
        while let Some(a) = it.next() {
            let mut value = |flag: &str| it.next().cloned().ok_or_else(|| PlayerError::Usage(format!("{flag} needs a value\n{USAGE}")));
            match a.as_str() {
                "-h" | "--help" => o.help = true,
                "--headless" => o.headless = true,
                "--scene" => o.scene = Some(value("--scene")?),
                "--frames" => {
                    let v = value("--frames")?;
                    o.frames = v.parse().map_err(|_| PlayerError::Usage(format!("--frames {v:?} is not a whole number")))?;
                    frames_given = true;
                }
                "--hold" => o.holds.push(Hold::parse(&value("--hold")?)?),
                "--export-demo" => o.export_demo = Some(value("--export-demo")?),
                "--audio-wav" => o.audio_wav = Some(value("--audio-wav")?),
                "--renderer" => {
                    let v = value("--renderer")?;
                    o.renderer =
                        crate::renderer::RendererChoice::parse(&v).ok_or_else(|| PlayerError::Usage(format!("--renderer {v:?}: pbr or flat")))?;
                }
                flag if flag.starts_with("--") => return Err(PlayerError::Usage(format!("unknown option {flag}\n{USAGE}"))),
                game => {
                    if o.game.is_some() {
                        return Err(PlayerError::Usage(format!("one game at a time\n{USAGE}")));
                    }
                    o.game = Some(game.to_owned());
                }
            }
        }
        if (frames_given || !o.holds.is_empty() || o.audio_wav.is_some()) && !o.headless {
            return Err(PlayerError::Usage(format!("--frames, --hold and --audio-wav are for --headless runs\n{USAGE}")));
        }
        Ok(o)
    }
}
