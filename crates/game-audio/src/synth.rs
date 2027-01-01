//! Procedural sounds made from a few numbers, for CAD games: engine hum, impacts, clicks, glass
//! shattering, cannon booms and plain tones. No sample files: every sound is computed here, the
//! same on every platform (seeded noise, recursive oscillators, `cad_geom::det` for the rest).
//!
//! A procedural sound is written inline as a clip name, `synth:engine?rpm=900&cylinders=6`, or
//! kept in the game's `sounds/` folder as JSON, `{"synth": "impact", "hardness": 0.8}`.
use std::collections::BTreeMap;

use cad_geom::det;

use crate::AudioError;
use crate::clip::Clip;

/// The rate procedural sounds are made at (backends resample).
pub const SYNTH_RATE: u32 = 48_000;
/// The longest procedural sound, in seconds.
pub const MAX_SYNTH_SECONDS: f64 = 20.0;
/// The most parameters one description may hold.
const MAX_PARAMS: usize = 32;

/// The kinds of procedural sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SynthKind {
    /// A combustion engine's hum, made to loop: firing pulses through a resonant body.
    Engine,
    /// Something hitting something: damped modes of a struck body plus a contact click.
    Impact,
    /// A short UI or mechanism click.
    Click,
    /// Glass breaking: many short high pings and crackle.
    Shatter,
    /// A cannon or explosion: a crack, a falling low thump and a rumbling tail.
    Boom,
    /// A steady tone (beeps, music notes).
    Tone,
}

/// One parameter of a kind: its name, default and allowed range.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParamSpec {
    pub name: &'static str,
    pub default: f64,
    pub min: f64,
    pub max: f64,
    pub help: &'static str,
}

const fn p(name: &'static str, default: f64, min: f64, max: f64, help: &'static str) -> ParamSpec {
    ParamSpec { name, default, min, max, help }
}

static COMMON: [ParamSpec; 2] = [p("seed", 1.0, 0.0, 1e9, "noise seed"), p("gain", 0.8, 0.0, 1.0, "peak level")];

const ENGINE: &[ParamSpec] = &[
    p("rpm", 900.0, 100.0, 12_000.0, "crankshaft revolutions per minute"),
    p("cylinders", 4.0, 1.0, 16.0, "cylinders (a four-stroke fires half of them each turn)"),
    p("load", 0.5, 0.0, 1.0, "how hard it works: louder and brighter"),
    p("roughness", 0.3, 0.0, 1.0, "how unevenly the cylinders fire"),
    p("seconds", 1.0, 0.1, 4.0, "loop length (rounded to whole firing cycles)"),
];
const IMPACT: &[ParamSpec] = &[
    p("hardness", 0.5, 0.0, 1.0, "soft (rubber) to hard (steel)"),
    p("size", 0.2, 0.01, 10.0, "the struck object's size in metres: bigger is lower"),
    p("ring", 0.3, 0.0, 1.0, "how long it rings"),
];
const CLICK: &[ParamSpec] = &[p("freq", 2_000.0, 100.0, 12_000.0, "pitch in hertz"), p("seconds", 0.03, 0.005, 0.5, "length")];
const SHATTER: &[ParamSpec] = &[
    p("size", 0.3, 0.02, 5.0, "the pane's size in metres"),
    p("shards", 24.0, 3.0, 80.0, "how many pieces ring out"),
    p("seconds", 0.8, 0.1, 3.0, "length"),
];
const BOOM: &[ParamSpec] = &[
    p("size", 1.0, 0.1, 10.0, "bigger is lower and longer"),
    p("crack", 0.6, 0.0, 1.0, "loudness of the sharp start"),
    p("seconds", 1.5, 0.2, 6.0, "length"),
];
const TONE: &[ParamSpec] = &[
    p("freq", 440.0, 20.0, 12_000.0, "pitch in hertz"),
    p("seconds", 0.25, 0.01, 10.0, "length"),
    p("wave", 0.0, 0.0, 3.0, "0 sine, 1 square, 2 saw, 3 triangle"),
    p("attack", 0.005, 0.0, 2.0, "fade-in seconds"),
    p("release", 0.05, 0.0, 5.0, "fade-out seconds"),
];

impl SynthKind {
    pub const ALL: [SynthKind; 6] = [SynthKind::Engine, SynthKind::Impact, SynthKind::Click, SynthKind::Shatter, SynthKind::Boom, SynthKind::Tone];

    pub fn name(self) -> &'static str {
        match self {
            SynthKind::Engine => "engine",
            SynthKind::Impact => "impact",
            SynthKind::Click => "click",
            SynthKind::Shatter => "shatter",
            SynthKind::Boom => "boom",
            SynthKind::Tone => "tone",
        }
    }

    pub fn from_name(name: &str) -> Option<SynthKind> {
        SynthKind::ALL.into_iter().find(|k| k.name() == name)
    }

    /// The kind's own parameters (every kind also takes `seed` and `gain`).
    pub fn params(self) -> &'static [ParamSpec] {
        match self {
            SynthKind::Engine => ENGINE,
            SynthKind::Impact => IMPACT,
            SynthKind::Click => CLICK,
            SynthKind::Shatter => SHATTER,
            SynthKind::Boom => BOOM,
            SynthKind::Tone => TONE,
        }
    }

    fn spec(self, name: &str) -> Option<&'static ParamSpec> {
        self.params().iter().chain(COMMON.iter()).find(|s| s.name == name)
    }
}

/// A procedural sound: a kind and its parameter values (each within its range).
#[derive(Debug, Clone, PartialEq)]
pub struct SynthSpec {
    pub kind: SynthKind,
    pub params: BTreeMap<String, f64>,
}

impl SynthSpec {
    /// A kind with every parameter at its default.
    pub fn new(kind: SynthKind) -> SynthSpec {
        SynthSpec { kind, params: BTreeMap::new() }
    }

    /// Sets a parameter: unknown names and non-finite values are refused, the rest clamped.
    pub fn set(&mut self, name: &str, value: f64) -> Result<(), AudioError> {
        let spec = self.kind.spec(name).ok_or_else(|| {
            let known: Vec<&str> = self.kind.params().iter().chain(COMMON.iter()).map(|s| s.name).collect();
            AudioError::BadClip(format!("synth {}: no parameter {name:?} (it has {})", self.kind.name(), known.join(", ")))
        })?;
        if !value.is_finite() {
            return Err(AudioError::BadClip(format!("synth {}: {name} is not a finite number", self.kind.name())));
        }
        if self.params.len() >= MAX_PARAMS && !self.params.contains_key(name) {
            return Err(AudioError::BadClip("too many synth parameters".into()));
        }
        self.params.insert(name.to_owned(), value.clamp(spec.min, spec.max));
        Ok(())
    }

    /// A parameter's value, or its default.
    pub fn get(&self, name: &str) -> f64 {
        self.params.get(name).copied().or_else(|| self.kind.spec(name).map(|s| s.default)).unwrap_or(0.0)
    }

    /// Reads `synth:<kind>?name=value&...` (the `synth:` prefix optional).
    pub fn parse_uri(text: &str) -> Result<SynthSpec, AudioError> {
        let text = text.strip_prefix("synth:").unwrap_or(text);
        if text.len() > 1024 {
            return Err(AudioError::BadClip("synth description longer than 1024 characters".into()));
        }
        let (kind, query) = text.split_once('?').unwrap_or((text, ""));
        let kind = SynthKind::from_name(kind.trim()).ok_or_else(|| unknown_kind(kind))?;
        let mut spec = SynthSpec::new(kind);
        for pair in query.split('&').filter(|s| !s.is_empty()) {
            let (k, v) = pair.split_once('=').ok_or_else(|| AudioError::BadClip(format!("synth: {pair:?} is not name=value")))?;
            let v: f64 = v.trim().parse().map_err(|_| AudioError::BadClip(format!("synth: {k}={v:?} is not a number")))?;
            spec.set(k.trim(), v)?;
        }
        Ok(spec)
    }

    /// Reads `{"synth": "<kind>", "<name>": value, ...}`.
    pub fn from_json(value: &serde_json::Value) -> Result<SynthSpec, AudioError> {
        let obj = value.as_object().ok_or_else(|| AudioError::BadClip("a synth description is a JSON object".into()))?;
        let kind =
            obj.get("synth").and_then(|k| k.as_str()).ok_or_else(|| AudioError::BadClip("a synth description needs \"synth\": kind".into()))?;
        let kind = SynthKind::from_name(kind).ok_or_else(|| unknown_kind(kind))?;
        let mut spec = SynthSpec::new(kind);
        for (k, v) in obj.iter().filter(|(k, _)| k.as_str() != "synth" && !k.starts_with('_')) {
            let v = v.as_f64().ok_or_else(|| AudioError::BadClip(format!("synth {}: {k} is not a number", kind.name())))?;
            spec.set(k, v)?;
        }
        Ok(spec)
    }

    /// Makes the sound.
    pub fn render(&self) -> Clip {
        let samples = match self.kind {
            SynthKind::Engine => engine(self),
            SynthKind::Impact => impact(self),
            SynthKind::Click => click(self),
            SynthKind::Shatter => shatter(self),
            SynthKind::Boom => boom(self),
            SynthKind::Tone => tone(self),
        };
        let mut clip = Clip::mono(SYNTH_RATE, samples);
        normalize(&mut clip.samples, self.get("gain") as f32);
        clip
    }
}

fn unknown_kind(kind: &str) -> AudioError {
    let known: Vec<&str> = SynthKind::ALL.iter().map(|k| k.name()).collect();
    AudioError::BadClip(format!("no synth kind {:?} (there are {})", kind.chars().take(40).collect::<String>(), known.join(", ")))
}

/// Scales so the peak is `gain`, with 2 ms fades at the ends of one-shots handled by the makers.
fn normalize(samples: &mut [f32], gain: f32) {
    let peak = samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    if peak > 1e-9 {
        let k = gain / peak;
        for s in samples.iter_mut() {
            *s *= k;
        }
    }
}

/// White noise from xorshift64*, in -1..1.
struct Noise(u64);

impl Noise {
    fn new(seed: f64) -> Noise {
        Noise((seed as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn next(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        let v = self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11;
        (v as f64 / (1u64 << 53) as f64) * 2.0 - 1.0
    }

    /// 0..1.
    fn unit(&mut self) -> f64 {
        0.5 * (self.next() + 1.0)
    }
}

/// A sine oscillator by complex rotation: one multiply per sample, renormalised now and then.
struct Osc {
    re: f64,
    im: f64,
    cr: f64,
    ci: f64,
    n: u32,
}

impl Osc {
    fn new(freq: f64, phase: f64) -> Osc {
        let w = std::f64::consts::TAU * freq / f64::from(SYNTH_RATE);
        let (ci, cr) = det::sin_cos(w);
        let (im, re) = det::sin_cos(phase);
        Osc { re, im, cr, ci, n: 0 }
    }

    /// The current sine value, then advance.
    fn next(&mut self) -> f64 {
        let out = self.im;
        let re = self.re * self.cr - self.im * self.ci;
        self.im = self.re * self.ci + self.im * self.cr;
        self.re = re;
        self.n += 1;
        if self.n >= 1024 {
            self.n = 0;
            let m = (self.re * self.re + self.im * self.im).sqrt();
            if m > 1e-12 {
                self.re /= m;
                self.im /= m;
            }
        }
        out
    }
}

/// A one-pole low-pass coefficient for a cutoff in hertz.
fn lowpass_k(cutoff: f64) -> f64 {
    1.0 - det::exp(-std::f64::consts::TAU * cutoff / f64::from(SYNTH_RATE))
}

/// Per-sample multiplier for an exponential decay to 1/1000 in `t60` seconds.
fn decay_k(t60: f64) -> f64 {
    det::exp(-6.907_755 / (t60.max(1e-4) * f64::from(SYNTH_RATE)))
}

fn len(seconds: f64) -> usize {
    (seconds.clamp(0.001, MAX_SYNTH_SECONDS) * f64::from(SYNTH_RATE)).round() as usize
}

/// Short linear fades so a one-shot starts and ends at zero.
fn fade_ends(s: &mut [f32], attack: usize, release: usize) {
    for (i, v) in s.iter_mut().take(attack).enumerate() {
        *v *= i as f32 / attack as f32;
    }
    for (i, v) in s.iter_mut().rev().take(release).enumerate() {
        *v *= i as f32 / release as f32;
    }
}

fn engine(spec: &SynthSpec) -> Vec<f32> {
    let rpm = spec.get("rpm");
    let cylinders = spec.get("cylinders").round();
    let load = spec.get("load");
    let rough = spec.get("roughness");
    // A four-stroke engine fires every cylinder once per two turns.
    let fire_hz = rpm / 60.0 * cylinders / 2.0;
    // Whole firing cycles in the loop, so it repeats without a seam.
    let pulses = (fire_hz * spec.get("seconds")).round().max(1.0);
    let n = len(pulses / fire_hz).max(1);
    let period = n as f64 / pulses;
    let mut noise = Noise::new(spec.get("seed"));
    let mut out = vec![0.0f64; n];
    // Each firing: a thud through the block's body resonance plus a burst of exhaust noise. It is
    // added with wrap-around so the tail of the last pulse lands at the loop's start.
    let body_hz = (fire_hz * 2.5).clamp(60.0, 900.0);
    let tail = (period * 3.0).min(n as f64) as usize;
    let k_body = decay_k(0.04 + 0.06 * (1.0 - load));
    let k_noise = decay_k(0.015 + 0.02 * load);
    let lp = lowpass_k(500.0 + 3_500.0 * load);
    for pulse in 0..pulses as usize {
        let jitter = 1.0 + rough * 0.5 * noise.next();
        let start = (pulse as f64 * period + rough * 0.08 * period * noise.next()).round() as isize;
        let mut osc = Osc::new(body_hz * (1.0 + 0.03 * rough * noise.next()), 0.0);
        let (mut env_b, mut env_n, mut filt) = (jitter, jitter * (0.3 + 0.7 * load), 0.0);
        for j in 0..tail {
            filt += lp * (noise.next() - filt);
            let v = osc.next() * env_b + filt * env_n;
            env_b *= k_body;
            env_n *= k_noise;
            let at = (start + j as isize).rem_euclid(n as isize) as usize;
            if let Some(o) = out.get_mut(at) {
                *o += v;
            }
        }
    }
    // A steady low hum at the firing rate under the pulses.
    let mut hum = Osc::new(fire_hz, 0.0);
    let mut hum2 = Osc::new(fire_hz * 0.5, 0.0);
    for o in out.iter_mut() {
        *o += 0.25 * hum.next() + 0.15 * hum2.next();
    }
    out.into_iter().map(|v| v as f32).collect()
}

/// Bending modes of a free bar relative to its first (inharmonic: a struck body, not a string).
const MODES: [f64; 4] = [1.0, 2.756, 5.404, 8.933];

fn impact(spec: &SynthSpec) -> Vec<f32> {
    let hard = spec.get("hardness");
    let size = spec.get("size");
    let ring = spec.get("ring");
    let base = (120.0 / size.max(0.01) * (0.4 + 1.6 * hard)).clamp(40.0, 5_000.0);
    let t60 = 0.04 + ring * (0.3 + 1.5 * hard);
    let n = len(t60 + 0.02);
    let mut noise = Noise::new(spec.get("seed"));
    let mut out = vec![0.0f64; n];
    for (i, ratio) in MODES.iter().enumerate() {
        let f = base * ratio * (1.0 + 0.01 * noise.next());
        if f > f64::from(SYNTH_RATE) * 0.45 {
            continue;
        }
        let mut osc = Osc::new(f, 0.0);
        // Higher modes die faster, and soft bodies damp them more.
        let k = decay_k(t60 / (1.0 + i as f64 * (1.5 - hard)));
        let mut env = 1.0 / (1.0 + i as f64 * (1.2 - hard));
        for o in out.iter_mut() {
            *o += osc.next() * env;
            env *= k;
        }
    }
    // The contact itself: a burst of noise, shorter and brighter for hard bodies.
    let click_len = len(0.002 + 0.012 * (1.0 - hard)).min(n);
    let lp = lowpass_k(800.0 + 9_000.0 * hard);
    let mut filt = 0.0;
    for (j, o) in out.iter_mut().take(click_len).enumerate() {
        filt += lp * (noise.next() - filt);
        *o += 1.5 * filt * (1.0 - j as f64 / click_len as f64);
    }
    let mut s: Vec<f32> = out.into_iter().map(|v| v as f32).collect();
    fade_ends(&mut s, 0, len(0.005));
    s
}

fn click(spec: &SynthSpec) -> Vec<f32> {
    let n = len(spec.get("seconds"));
    let mut osc = Osc::new(spec.get("freq"), 0.0);
    let mut noise = Noise::new(spec.get("seed"));
    let k = decay_k(spec.get("seconds") * 0.6);
    let mut env = 1.0;
    let mut s: Vec<f32> = (0..n)
        .map(|_| {
            let v = (osc.next() * 0.7 + noise.next() * 0.3) * env;
            env *= k;
            v as f32
        })
        .collect();
    fade_ends(&mut s, 8, len(0.002));
    s
}

fn shatter(spec: &SynthSpec) -> Vec<f32> {
    let size = spec.get("size");
    let shards = spec.get("shards").round() as usize;
    let seconds = spec.get("seconds");
    let n = len(seconds);
    let mut noise = Noise::new(spec.get("seed"));
    let mut out = vec![0.0f64; n];
    // The break: a bright noise crack.
    let crack = len(0.03).min(n);
    let lp = lowpass_k(9_000.0);
    let mut filt = 0.0;
    for (j, o) in out.iter_mut().take(crack).enumerate() {
        filt += lp * (noise.next() - filt);
        *o += 1.2 * filt * (1.0 - j as f64 / crack as f64);
    }
    // Shards: each a short high ping, starting soon after the crack, quieter as they go.
    let low = (1_500.0 / size.sqrt().max(0.1)).clamp(1_200.0, 6_000.0);
    for _ in 0..shards {
        let start_t = seconds * 0.6 * noise.unit() * noise.unit();
        let start = len(start_t).min(n);
        let amp = (0.25 + 0.75 * noise.unit()) * (1.0 - start_t / seconds).max(0.0);
        let f1 = (low * (1.0 + 3.0 * noise.unit())).min(f64::from(SYNTH_RATE) * 0.45);
        let f2 = (f1 * (1.5 + noise.unit())).min(f64::from(SYNTH_RATE) * 0.45);
        let (mut a, mut b) = (Osc::new(f1, noise.unit() * 6.0), Osc::new(f2, noise.unit() * 6.0));
        let t60 = 0.03 + 0.15 * noise.unit();
        let k = decay_k(t60);
        let mut env = amp;
        for o in out.iter_mut().skip(start).take(len(t60)) {
            *o += (a.next() + 0.5 * b.next()) * env;
            env *= k;
        }
    }
    let mut s: Vec<f32> = out.into_iter().map(|v| v as f32).collect();
    fade_ends(&mut s, 0, len(0.02));
    s
}

fn boom(spec: &SynthSpec) -> Vec<f32> {
    let size = spec.get("size");
    let seconds = spec.get("seconds");
    let n = len(seconds);
    let mut noise = Noise::new(spec.get("seed"));
    let mut out = vec![0.0f64; n];
    // The thump: a sine falling from f_hi to f_lo, phase summed sample by sample.
    let f_hi = (160.0 / size.sqrt()).clamp(40.0, 400.0);
    let f_lo = f_hi * 0.3;
    let k_fall = decay_k(0.25 * size.sqrt());
    let k_amp = decay_k(0.5 + 0.4 * size.sqrt());
    let (mut f, mut env, mut phase) = (f_hi, 1.0, 0.0f64);
    for o in out.iter_mut() {
        *o += det::sin(phase) * env;
        phase = (phase + std::f64::consts::TAU * f / f64::from(SYNTH_RATE)) % std::f64::consts::TAU;
        f = f_lo + (f - f_lo) * k_fall;
        env *= k_amp;
    }
    // The rumble: low-passed noise that rises fast and dies over the whole sound.
    let lp = lowpass_k((400.0 / size).clamp(60.0, 2_000.0));
    let k_rumble = decay_k(seconds * 0.9);
    let (mut filt, mut env) = (0.0, 0.9);
    for o in out.iter_mut() {
        filt += lp * (noise.next() - filt);
        *o += filt * env * 3.0;
        env *= k_rumble;
    }
    // The crack: a few milliseconds of bright noise.
    let crack = len(0.006).min(n);
    let amp = spec.get("crack") * 1.5;
    for (j, o) in out.iter_mut().take(crack).enumerate() {
        *o += noise.next() * amp * (1.0 - j as f64 / crack as f64);
    }
    let mut s: Vec<f32> = out.into_iter().map(|v| v as f32).collect();
    fade_ends(&mut s, 0, len(0.05));
    s
}

fn tone(spec: &SynthSpec) -> Vec<f32> {
    let freq = spec.get("freq");
    let n = len(spec.get("seconds"));
    let wave = spec.get("wave").round() as u8;
    let step = freq / f64::from(SYNTH_RATE);
    let mut phase = 0.0f64;
    let mut osc = Osc::new(freq, 0.0);
    let mut s: Vec<f32> = (0..n)
        .map(|_| {
            let sine = osc.next();
            let v = match wave {
                1 => {
                    if phase < 0.5 {
                        0.6
                    } else {
                        -0.6
                    }
                }
                2 => 0.6 * (2.0 * phase - 1.0),
                3 => 4.0 * (phase - 0.5).abs() - 1.0,
                _ => sine,
            };
            phase = (phase + step) % 1.0;
            v as f32
        })
        .collect();
    fade_ends(&mut s, len(spec.get("attack")).max(8), len(spec.get("release")).max(8));
    s
}
