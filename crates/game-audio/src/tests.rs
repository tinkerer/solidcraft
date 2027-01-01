use std::sync::Arc;

use game_core::{AudioSource, Camera, Component, Game, GameEvent, GameObject, ObjectId, Prefab, Scene, Transform, World};
use serde_json::json;

use crate::clip::{MAX_CLIP_SECONDS, decode_wav, encode_wav};
use crate::mixer::{LIMIT_KNEE, RAMP_FRAMES};
use crate::synth::SYNTH_RATE;
use crate::*;

// ---- clips ----

#[test]
fn wav_round_trips_at_16_bits() {
    let samples: Vec<f32> = (0..200).map(|i| ((i as f32) / 100.0 - 1.0) * 0.9).collect();
    let bytes = encode_wav(22_050, 2, &samples);
    let clip = decode_wav(&bytes).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!((clip.sample_rate, clip.channels, clip.frames()), (22_050, 2, 100));
    for (a, b) in samples.iter().zip(&clip.samples) {
        assert!((a - b).abs() < 1.0 / 16_000.0, "{a} vs {b}");
    }
}

fn wav(format: u16, channels: u16, rate: u32, bits: u16, data: &[u8]) -> Vec<u8> {
    let mut v = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&format.to_le_bytes());
    v.extend_from_slice(&channels.to_le_bytes());
    v.extend_from_slice(&rate.to_le_bytes());
    v.extend_from_slice(&rate.wrapping_mul(u32::from(bits / 8) * u32::from(channels)).to_le_bytes());
    v.extend_from_slice(&((bits / 8) * channels).to_le_bytes());
    v.extend_from_slice(&bits.to_le_bytes());
    // An unknown chunk between fmt and data is skipped.
    v.extend_from_slice(b"LIST\x03\0\0\0abc\0");
    v.extend_from_slice(b"data");
    v.extend_from_slice(&(data.len() as u32).to_le_bytes());
    v.extend_from_slice(data);
    v
}

#[test]
fn wav_reads_8_24_and_float_samples() {
    let c8 = decode_wav(&wav(1, 1, 8_000, 8, &[128, 255, 0])).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(c8.samples, vec![0.0, 127.0 / 128.0, -1.0]);
    let c24 = decode_wav(&wav(1, 1, 8_000, 24, &[0, 0, 0x40, 0, 0, 0xC0])).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(c24.samples, vec![0.5, -0.5]);
    let mut f = Vec::new();
    for s in [0.25f32, f32::NAN, 7.0] {
        f.extend_from_slice(&s.to_le_bytes());
    }
    let cf = decode_wav(&wav(3, 1, 8_000, 32, &f)).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(cf.samples, vec![0.25, 0.0, 1.0], "NaN is silence and loud samples clamp");
}

#[test]
fn hostile_wav_files_are_refused_not_crashed_on() {
    let good = wav(1, 1, 8_000, 16, &[0, 0, 1, 0]);
    let mut cases: Vec<Vec<u8>> = vec![
        Vec::new(),
        b"RIFF".to_vec(),
        b"RIFF\0\0\0\0WAVE".to_vec(),
        wav(1, 6, 8_000, 16, &[0; 12]),
        wav(1, 1, 1, 16, &[0; 4]),
        wav(1, 1, u32::MAX, 16, &[0; 4]),
        wav(2, 1, 8_000, 16, &[0; 4]),
        wav(1, 1, 8_000, 12, &[0; 4]),
        wav(1, 0, 8_000, 16, &[0; 4]),
    ];
    // Every truncation of a good file.
    cases.extend((0..good.len()).map(|n| good[..n].to_vec()));
    // A data chunk claiming 4 GB.
    let mut huge = good.clone();
    let at = huge.len() - 8;
    huge[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    cases.push(huge);
    // Seeded noise after a valid header.
    let mut x = 0x1234_5678_9abc_def0u64;
    for _ in 0..300 {
        let mut b = good[..12].to_vec();
        for _ in 0..(x % 96) {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            b.push(x as u8);
        }
        cases.push(b);
    }
    for c in &cases {
        if let Ok(clip) = decode_wav(c) {
            assert!(clip.samples.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
            assert!(clip.channels == 1 || clip.channels == 2);
        }
    }
    assert!(decode_wav(&good).is_ok());
    // Too long: ten minutes and a bit at 4 kHz.
    let long = vec![0u8; (MAX_CLIP_SECONDS as usize * 4_000 + 10) * 2];
    assert!(decode_wav(&wav(1, 1, 4_000, 16, &long)).is_err());
}

// ---- procedural sounds ----

#[test]
fn every_synth_kind_makes_a_finite_sound_at_its_gain() {
    for kind in SynthKind::ALL {
        let mut spec = SynthSpec::new(kind);
        spec.set("gain", 0.5).unwrap_or_else(|e| panic!("{e}"));
        let clip = spec.render();
        assert_eq!(clip.sample_rate, SYNTH_RATE);
        assert!(clip.frames() > 100, "{kind:?} is {} frames", clip.frames());
        assert!(clip.samples.iter().all(|s| s.is_finite()), "{kind:?}");
        assert!((clip.peak() - 0.5).abs() < 1e-4, "{kind:?} peaks at {}", clip.peak());
        // Deterministic: the same description makes the same sound.
        assert_eq!(spec.render(), clip, "{kind:?}");
    }
}

#[test]
fn one_shots_end_at_silence_and_the_engine_loops_on_whole_firing_cycles() {
    for kind in [SynthKind::Impact, SynthKind::Click, SynthKind::Shatter, SynthKind::Boom, SynthKind::Tone] {
        let c = SynthSpec::new(kind).render();
        assert!(c.samples.last().is_some_and(|s| s.abs() < 1e-3), "{kind:?} ends at {:?}", c.samples.last());
    }
    let e = SynthSpec::parse_uri("synth:engine?rpm=1200&cylinders=6&seconds=1").unwrap_or_else(|e| panic!("{e}"));
    let c = e.render();
    // 1200 rpm, 6 cylinders: 60 firings a second, so one second is 60 whole cycles.
    assert_eq!(c.frames(), SYNTH_RATE as usize);
    // The loop seam is no bigger a jump than the clip's usual sample-to-sample steps.
    let steps: Vec<f32> = c.samples.windows(2).map(|w| (w[1] - w[0]).abs()).collect();
    let biggest = steps.iter().fold(0.0f32, |m, s| m.max(*s));
    let seam = (c.samples[0] - c.samples[c.samples.len() - 1]).abs();
    assert!(seam <= biggest, "seam {seam} vs biggest step {biggest}");
}

#[test]
fn bigger_impacts_ring_lower() {
    let zero_crossings = |size: f64| {
        let mut s = SynthSpec::new(SynthKind::Impact);
        s.set("size", size).ok();
        s.set("ring", 1.0).ok();
        let c = s.render();
        let n = c.frames().min(4_800);
        c.samples[..n].windows(2).filter(|w| (w[0] < 0.0) != (w[1] < 0.0)).count()
    };
    assert!(zero_crossings(1.0) < zero_crossings(0.1));
}

#[test]
fn synth_descriptions_refuse_hostile_values() {
    for bad in [
        "synth:",
        "synth:warp_drive",
        "synth:engine?rpm=fast",
        "synth:engine?rpm=NaN",
        "synth:engine?rpm=inf",
        "synth:engine?horsepower=3",
        "synth:engine?rpm",
        &format!("synth:tone?{}", "a=1&".repeat(400)),
    ] {
        assert!(SynthSpec::parse_uri(bad).is_err(), "{bad}");
    }
    for bad in [json!(null), json!([]), json!({"synth": 3}), json!({"synth": "impact", "size": "big"}), json!({"synth": "impact", "mass": 1})] {
        assert!(SynthSpec::from_json(&bad).is_err(), "{bad}");
    }
    // Out-of-range values are clamped, so even extremes render quickly and finitely.
    let s = SynthSpec::parse_uri("synth:engine?rpm=1e300&cylinders=-5&seconds=1e9").unwrap_or_else(|e| panic!("{e}"));
    assert_eq!((s.get("rpm"), s.get("cylinders"), s.get("seconds")), (12_000.0, 1.0, 4.0));
    assert!(s.render().samples.iter().all(|v| v.is_finite()));
    let t = SynthSpec::from_json(&json!({"synth": "tone", "freq": 1e-9, "seconds": 1e9, "_note": "ignored"})).unwrap_or_else(|e| panic!("{e}"));
    assert!(t.render().duration() <= 10.0 + 1e-6);
}

// ---- spatial maths ----

#[test]
fn distance_gain_falls_from_one_to_zero() {
    assert_eq!(distance_gain(0.0, 1.0, 50.0), 1.0);
    assert_eq!(distance_gain(1.0, 1.0, 50.0), 1.0);
    assert_eq!(distance_gain(50.0, 1.0, 50.0), 0.0);
    assert!((distance_gain(2.0, 1.0, 1e9) - 0.5).abs() < 1e-6, "inverse distance");
    let mut last = 1.0;
    for i in 1..500 {
        let g = distance_gain(f64::from(i) * 0.1, 1.0, 50.0);
        assert!(g <= last && g >= 0.0);
        last = g;
    }
    for (d, min, max) in [(f64::NAN, 1.0, 2.0), (1.0, f64::NAN, f64::NAN), (3.0, -1.0, -5.0), (f64::INFINITY, 1.0, 2.0), (0.5, 0.0, 0.0)] {
        let g = distance_gain(d, min, max);
        assert!(g.is_finite() && (0.0..=1.0).contains(&g), "{d} {min} {max} -> {g}");
    }
}

#[test]
fn pan_follows_the_cameras_right_hand() {
    let ear = Listener::default();
    let (g, pan) = spatialize(&ear, [10.0, 0.0, 0.0], 1.0, 100.0);
    assert!((pan - 1.0).abs() < 1e-9 && g > 0.0 && g < 1.0);
    assert!((spatialize(&ear, [-10.0, 0.0, 0.0], 1.0, 100.0).1 + 1.0).abs() < 1e-9);
    assert!(spatialize(&ear, [0.0, 10.0, 0.0], 1.0, 100.0).1.abs() < 1e-9, "straight ahead is centred");
    // A camera turned half a turn about Z has its right on -X.
    let turned = Listener::from_camera(&Transform::from_axis_angle([0.0, 0.0, 1.0], std::f64::consts::PI));
    assert!((spatialize(&turned, [10.0, 0.0, 0.0], 1.0, 100.0).1 + 1.0).abs() < 1e-9);
    let bad = Listener::from_camera(&Transform { translation: [f64::NAN; 3], rotation: [f64::NAN; 4], scale: [1.0; 3] });
    let (g, pan) = spatialize(&bad, [1.0, 2.0, 3.0], 1.0, 10.0);
    assert!(g.is_finite() && pan.is_finite());
}

#[test]
fn pan_law_keeps_power_constant() {
    for i in -10..=10 {
        let (l, r) = pan_gains(i as f32 / 10.0);
        assert!((l * l + r * r - 1.0).abs() < 1e-5);
    }
    assert!(pan_gains(-1.0).1.abs() < 1e-6);
    let (l, r) = pan_gains(f32::NAN);
    assert!((l - r).abs() < 1e-6);
}

// ---- mixer ----

fn dc(level: f32, frames: usize, rate: u32) -> Arc<Clip> {
    Arc::new(Clip::mono(rate, vec![level; frames]))
}

fn play(voice: u64, gain: f32, pan: f32, pitch: f32, looping: bool) -> AudioCommand {
    AudioCommand::Play { voice: VoiceId(voice), clip: ClipId(0), gain, pan, pitch, looping }
}

#[test]
fn a_centred_voice_plays_at_its_level_and_ends_on_time() {
    let mut m = Mixer::new(48_000);
    m.add_clip(ClipId(0), dc(0.5, 1_000, 48_000));
    m.apply(&play(1, 1.0, 0.0, 1.0, false));
    let mut out = vec![0.0; 2 * 1_200];
    m.render(&mut out);
    assert!((out[0] - 0.5).abs() < 1e-5 && (out[1] - 0.5).abs() < 1e-5, "{} {}", out[0], out[1]);
    assert!((out[2 * 999] - 0.5).abs() < 1e-5);
    assert_eq!(out[2 * 1_000], 0.0, "the clip ended after 1000 frames");
    assert_eq!((m.voice_count(), m.stats.finished), (0, 1));
}

#[test]
fn pitch_and_rate_change_how_fast_a_clip_is_read() {
    // A 24 kHz clip on a 48 kHz mixer at pitch 2 is read frame for frame: 1000 frames last 1000.
    let mut m = Mixer::new(48_000);
    m.add_clip(ClipId(0), dc(0.5, 1_000, 24_000));
    m.apply(&play(1, 1.0, 0.0, 2.0, false));
    let mut out = vec![0.0; 2 * 1_100];
    m.render(&mut out);
    assert!(out[2 * 998] > 0.4 && out[2 * 1_001] == 0.0);
    // A ramp from 0 to 1 at pitch 0.5 is read with linear interpolation halfway between frames.
    let mut m = Mixer::new(8_000);
    m.add_clip(ClipId(0), Arc::new(Clip::mono(8_000, vec![0.0, 0.2, 0.4, 0.6])));
    m.apply(&play(1, 1.0, 0.0, 0.5, false));
    let mut out = vec![0.0; 2 * 4];
    m.render(&mut out);
    let left: Vec<f32> = out.chunks(2).map(|c| (c[0] * 100.0).round() / 100.0).collect();
    assert_eq!(left, vec![0.0, 0.1, 0.2, 0.3]);
}

#[test]
fn panned_voices_split_power_and_loops_wrap() {
    let mut m = Mixer::new(8_000);
    m.add_clip(ClipId(0), dc(0.5, 10, 8_000));
    m.apply(&play(1, 1.0, 1.0, 1.0, true));
    let mut out = vec![0.0; 2 * 100];
    m.render(&mut out);
    assert!(out[0].abs() < 1e-6 && (out[1] - 0.5 * std::f32::consts::SQRT_2).abs() < 1e-5, "hard right");
    assert!((out[2 * 99 + 1] - out[1]).abs() < 1e-5, "still looping after ten passes");
    assert_eq!(m.voice_count(), 1);
}

#[test]
fn stop_and_updates_glide_instead_of_clicking() {
    let mut m = Mixer::new(48_000);
    m.add_clip(ClipId(0), dc(0.5, 48_000, 48_000));
    m.apply(&play(1, 1.0, 0.0, 1.0, true));
    let mut out = vec![0.0; 2 * 16];
    m.render(&mut out);
    m.apply(&AudioCommand::Stop { voice: VoiceId(1) });
    let mut out = vec![0.0; 2 * (RAMP_FRAMES as usize + 16)];
    m.render(&mut out);
    let steps: Vec<f32> = out.chunks(2).map(|c| c[0]).collect::<Vec<_>>().windows(2).map(|w| (w[1] - w[0]).abs()).collect();
    assert!(steps.iter().all(|s| *s < 0.01), "no step bigger than 1%");
    assert_eq!(out[out.len() - 2], 0.0);
    assert_eq!(m.voice_count(), 0);
}

#[test]
fn the_limiter_bends_loud_sums_below_one() {
    assert_eq!(soft_limit(0.5), 0.5);
    assert_eq!(soft_limit(-LIMIT_KNEE), -LIMIT_KNEE);
    let mut last = 0.0;
    for i in 0..1000 {
        let y = soft_limit(i as f32 * 0.05);
        assert!(y >= last && y < 1.0);
        last = y;
    }
    assert_eq!(soft_limit(f32::NAN), 0.0);
    let mut m = Mixer::new(8_000);
    m.add_clip(ClipId(0), dc(1.0, 100, 8_000));
    for v in 0..40 {
        m.apply(&play(v, 4.0, 0.0, 1.0, false));
    }
    let mut out = vec![0.0; 200];
    m.render(&mut out);
    assert!(m.stats.peak_before_limit > 100.0 && m.stats.peak < 1.0);
}

#[test]
fn the_mixer_survives_hostile_commands() {
    let mut m = Mixer::new(0);
    assert_eq!(m.rate(), 8_000);
    m.add_clip(ClipId(0), dc(0.5, 50, 8_000));
    m.add_clip(ClipId(1), Arc::new(Clip::mono(8_000, Vec::new())));
    for (i, (g, p, s)) in
        [(f32::NAN, f32::NAN, f32::NAN), (f32::INFINITY, -f32::INFINITY, 0.0), (-1.0, 9.0, -3.0), (1e30, 0.0, 1e30)].into_iter().enumerate()
    {
        m.apply(&play(i as u64, g, p, s, i % 2 == 0));
        m.apply(&AudioCommand::Update { voice: VoiceId(i as u64), gain: g, pan: p, pitch: s });
    }
    m.apply(&AudioCommand::Play { voice: VoiceId(99), clip: ClipId(1), gain: 1.0, pan: 0.0, pitch: 1.0, looping: true });
    m.apply(&AudioCommand::Play { voice: VoiceId(98), clip: ClipId(7), gain: 1.0, pan: 0.0, pitch: 1.0, looping: true });
    m.apply(&AudioCommand::Stop { voice: VoiceId(12345) });
    m.apply(&AudioCommand::Master { volume: f32::NAN });
    let mut out = vec![0.0; 2 * 500 + 1];
    m.render(&mut out);
    assert!(out.iter().all(|s| s.is_finite() && s.abs() < 1.0));
    assert_eq!(m.stats.missing, 2, "the empty clip was never added, and clip 7 does not exist");
    // More voices than allowed: the oldest one-shots give way.
    let mut m = Mixer::new(8_000);
    m.add_clip(ClipId(0), dc(0.1, 8_000, 8_000));
    for v in 0..(MAX_VOICES as u64 + 10) {
        m.apply(&play(v, 1.0, 0.0, 1.0, false));
    }
    assert_eq!(m.voice_count(), MAX_VOICES);
    assert_eq!(m.stats.dropped, 10);
}

// ---- director ----

const ENGINE: &str = "synth:engine?rpm=800";

fn source(clip: &str, looping: bool, start: bool, spatial: bool) -> Component {
    Component::AudioSource(AudioSource { clip: clip.into(), looping, play_on_start: start, spatial, ..AudioSource::default() })
}

fn game() -> Game {
    let mut scene = Scene::new("main");
    scene.add(GameObject::new(ObjectId(1), "Camera").with(Component::Camera(Camera::default()))).ok();
    scene.add(GameObject::new(ObjectId(2), "Tank").with(source(ENGINE, true, true, true)).at(Transform::from_translation([10.0, 0.0, 0.0]))).ok();
    scene.add(GameObject::new(ObjectId(3), "Bell").with(source("bell.wav", false, false, false))).ok();
    let shell = Prefab { name: "Shell".into(), objects: vec![GameObject::new(ObjectId(1), "Shell").with(source("synth:boom", false, true, true))] };
    Game { name: "T".into(), start_scene: "main".into(), scenes: vec![scene], prefabs: vec![shell], ..Game::default() }
}

fn bell() -> Vec<u8> {
    encode_wav(8_000, 1, &vec![0.25; 4_000])
}

fn director() -> AudioDirector {
    let b = bell();
    let files: Vec<(&str, &[u8])> = vec![("sounds/bell.wav", &b), ("models/x.sc", b"nope"), ("sounds/tune.ogg", b"OggS....")];
    AudioDirector::new(files)
}

fn msg(name: &str, from: Option<u64>, data: serde_json::Value) -> GameEvent {
    GameEvent::Message { name: name.into(), from: from.map(ObjectId), data }
}

fn plays(cmds: &[AudioCommand]) -> Vec<(VoiceId, ClipId, bool)> {
    cmds.iter()
        .filter_map(|c| match c {
            AudioCommand::Play { voice, clip, looping, .. } => Some((*voice, *clip, *looping)),
            _ => None,
        })
        .collect()
}

#[test]
fn sources_play_on_start_panned_from_the_camera() {
    let world = World::new(game(), None).unwrap_or_else(|e| panic!("{e}"));
    let mut d = director();
    let cmds = d.update(&world, &[], 0.016);
    let p = plays(&cmds);
    assert_eq!(p.len(), 1, "{cmds:?}");
    assert!(p[0].2, "the engine loops");
    let AudioCommand::Play { gain, pan, .. } = cmds[0] else { panic!() };
    // 10 m to the camera's right: quieter than full, all the way right.
    assert!(gain > 0.0 && gain < 0.2 && (pan - 1.0).abs() < 1e-6, "{gain} {pan}");
    assert!(matches!(d.clip(p[0].1), Some(ClipData::Pcm(_))));
    // Nothing changes: nothing to send.
    assert!(d.update(&world, &[], 0.016).is_empty());
}

#[test]
fn behaviour_requests_play_stop_and_set_params() {
    let mut world = World::new(game(), None).unwrap_or_else(|e| panic!("{e}"));
    let mut d = director();
    d.update(&world, &[], 0.016);
    // The bell plays its own source; a one-shot from a clip name layers on the same object.
    let ev = vec![
        msg(MESSAGE_PLAY, Some(3), json!(null)),
        msg(MESSAGE_PLAY, Some(3), json!({"clip": "synth:click", "volume": 0.5, "pitch": 2})),
        msg(MESSAGE_SET, None, json!({"object": 2, "param": "rpm", "value": 1600})),
    ];
    let cmds = d.update(&world, &ev, 0.016);
    assert_eq!(plays(&cmds).len(), 2, "{cmds:?}");
    assert!(
        cmds.iter().any(|c| matches!(c, AudioCommand::Update { pitch, .. } if (*pitch - 2.0).abs() < 1e-6)),
        "rpm 1600 on an 800 rpm engine is an octave up: {cmds:?}"
    );
    assert_eq!(d.voice_count(), 3);
    // Restarting the looping engine on its channel replaces it.
    let cmds = d.update(&world, &[msg(MESSAGE_PLAY, Some(2), json!({}))], 0.016);
    assert!(matches!(cmds.first(), Some(AudioCommand::Stop { .. })), "{cmds:?}");
    assert_eq!(d.voice_count(), 3);
    // Stop by object.
    let cmds = d.update(&world, &[msg(MESSAGE_STOP, None, json!({"object": 2}))], 0.016);
    assert_eq!(cmds.iter().filter(|c| matches!(c, AudioCommand::Stop { .. })).count(), 1);
    // A one-shot at a point, and the one-shots end on their own.
    d.update(&world, &[msg(MESSAGE_PLAY, None, json!({"clip": "synth:impact", "at": [0, 5, 0]}))], 0.016);
    for _ in 0..20 {
        d.update(&world, &[], 0.5);
    }
    assert_eq!(d.voice_count(), 0);
    // Master volume and stop-all go straight to the backend.
    let cmds = d.update(&world, &[msg(MESSAGE_MASTER, None, json!({"volume": 0.3})), msg(MESSAGE_STOP_ALL, None, json!(null))], 0.016);
    assert!(matches!(cmds.as_slice(), [AudioCommand::Master { .. }, AudioCommand::StopAll]));
    world.step(&mut [], 1.0 / 60.0).ok();
    assert!(d.problems.is_empty(), "{:?}", d.problems);
}

#[test]
fn spawned_sources_start_and_despawned_loops_stop() {
    let mut world = World::new(game(), None).unwrap_or_else(|e| panic!("{e}"));
    let mut d = director();
    let ev = world.drain_events();
    d.update(&world, &ev, 0.016);
    let id = world.spawn("Shell", Transform::from_translation([0.0, 3.0, 0.0]), None).unwrap_or_else(|e| panic!("{e}"));
    let ev = world.drain_events();
    let cmds = d.update(&world, &ev, 0.016);
    assert_eq!(plays(&cmds).len(), 1, "the shell's boom: {cmds:?}");
    // The looping engine stops when the tank goes; the boom plays out.
    world.despawn(ObjectId(2));
    world.despawn(id);
    world.step(&mut [], 1.0 / 60.0).ok();
    let ev = world.drain_events();
    let cmds = d.update(&world, &ev, 0.016);
    assert_eq!(cmds.iter().filter(|c| matches!(c, AudioCommand::Stop { .. })).count(), 1, "{cmds:?}");
    assert_eq!(d.voice_count(), 1);
}

#[test]
fn moving_sources_follow_the_listener() {
    let mut world = World::new(game(), None).unwrap_or_else(|e| panic!("{e}"));
    let mut d = director();
    d.update(&world, &[], 0.016);
    if let Some(o) = world.scene.get_mut(ObjectId(2)) {
        o.transform.translation = [-2.0, 0.0, 0.0];
    }
    world.refresh_transforms();
    let cmds = d.update(&world, &[], 0.016);
    match cmds.as_slice() {
        [AudioCommand::Update { gain, pan, .. }] => assert!(*pan < -0.99 && *gain > 0.3, "{gain} {pan}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn hostile_requests_are_refused_and_noted() {
    let world = World::new(game(), None).unwrap_or_else(|e| panic!("{e}"));
    let mut d = director();
    d.update(&world, &[], 0.016);
    let bad = vec![
        msg(MESSAGE_PLAY, None, json!({"clip": "nothing.wav"})),
        msg(MESSAGE_PLAY, Some(1), json!(null)),
        msg(MESSAGE_PLAY, Some(999), json!({"clip": "synth:click"})),
        msg(MESSAGE_PLAY, Some(3), json!({"volume": "loud"})),
        msg(MESSAGE_PLAY, Some(3), json!({"at": [1, 2]})),
        msg(MESSAGE_PLAY, Some(3), json!({"at": [1, 2, "x"]})),
        msg(MESSAGE_PLAY, Some(3), json!({"loop": 1})),
        msg(MESSAGE_PLAY, Some(3), json!({"clip": "synth:engine?rpm=NaN"})),
        msg(MESSAGE_PLAY, Some(3), json!({"clip": "x".repeat(5000)})),
        msg(MESSAGE_PLAY, Some(3), json!({"channel": "c".repeat(500)})),
        msg(MESSAGE_PLAY, Some(3), json!(42)),
        msg(MESSAGE_SET, Some(2), json!({"param": "rpm", "value": "fast"})),
        msg(MESSAGE_SET, Some(2), json!({"param": "warp", "value": 1})),
        msg(MESSAGE_SET, Some(2), json!({"value": 1})),
        msg(MESSAGE_MASTER, None, json!({"volume": null})),
        msg("audio.explode", None, json!({})),
    ];
    let cmds = d.update(&world, &bad, 0.016);
    assert!(plays(&cmds).is_empty(), "{cmds:?}");
    assert_eq!(d.stats.refused as usize, bad.len(), "{:?}", d.problems);
    // Extreme but well-formed values are clamped.
    let cmds = d.update(&world, &[msg(MESSAGE_PLAY, Some(3), json!({"volume": 1e30, "pitch": -5}))], 0.016);
    match cmds.as_slice() {
        [AudioCommand::Play { gain, pitch, .. }] => assert!(*gain <= MAX_GAIN && *pitch >= MIN_PITCH),
        other => panic!("{other:?}"),
    }
    // An encoded file is handed to backends that can decode it.
    let cmds = d.update(&world, &[msg(MESSAGE_PLAY, Some(3), json!({"clip": "tune.ogg"}))], 0.016);
    let p = plays(&cmds);
    assert!(matches!(d.clip(p[0].1), Some(ClipData::Encoded(_))));
    // A flood of one-shots keeps at most MAX_VOICES.
    let flood: Vec<GameEvent> = (0..500).map(|_| msg(MESSAGE_PLAY, Some(3), json!(null))).collect();
    d.update(&world, &flood, 0.016);
    assert!(d.voice_count() <= MAX_VOICES);
    assert!(d.problems.len() <= director::MAX_PROBLEMS);
}

#[test]
fn director_and_mixer_together_make_sound() {
    let world = World::new(game(), None).unwrap_or_else(|e| panic!("{e}"));
    let mut d = director();
    let mut m = Mixer::new(48_000);
    let cmds = d.update(&world, &[msg(MESSAGE_PLAY, Some(3), json!(null))], 0.016);
    for c in &cmds {
        if let AudioCommand::Play { clip, .. } = c
            && !m.has_clip(*clip)
            && let Some(ClipData::Pcm(p)) = d.clip(*clip)
        {
            m.add_clip(*clip, p.clone());
        }
        m.apply(c);
    }
    let mut out = vec![0.0; 2 * 4_800];
    m.render(&mut out);
    assert_eq!(m.stats.started, 2);
    assert!(m.stats.peak > 0.2, "{:?}", m.stats);
}
