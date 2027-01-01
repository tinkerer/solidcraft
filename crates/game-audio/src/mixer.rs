//! The software mixer: what the native player (and headless runs) hear. It follows the same
//! [`AudioCommand`]s the web backend turns into WebAudio nodes.
//!
//! Each voice reads its clip at `pitch × clip rate / output rate` frames per output frame with
//! linear interpolation, loops or ends, and is panned with the equal-power law. Gain and pitch
//! changes glide over [`RAMP_FRAMES`] so nothing clicks; a stopped voice fades out the same way.
//! The sum goes through a soft limiter, so many loud voices bend rather than clip.
use std::collections::BTreeMap;
use std::sync::Arc;

use crate::clip::Clip;
use crate::spatial::pan_gains;
use crate::{AudioCommand, ClipId, MAX_PITCH, MAX_VOICES, MIN_PITCH, VoiceId, clamp_gain, clamp_pitch};

/// Output frames over which a gain or pitch change glides.
pub const RAMP_FRAMES: u32 = 256;
/// The level above which the limiter starts to bend.
pub const LIMIT_KNEE: f32 = 0.8;

#[derive(Debug, Clone)]
struct Voice {
    id: VoiceId,
    clip: Arc<Clip>,
    /// Read position in clip frames.
    pos: f64,
    looping: bool,
    gain: [f32; 2],
    target: [f32; 2],
    pitch: f64,
    target_pitch: f64,
    ramp_left: u32,
    stopping: bool,
}

/// What the mixer did, for the headless report and tests.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MixerStats {
    pub voices: usize,
    pub started: u64,
    pub finished: u64,
    /// Voices refused or stolen because [`MAX_VOICES`] were playing.
    pub dropped: u64,
    /// Plays of a clip the mixer could not read (not decoded, such as an Ogg file natively).
    pub missing: u64,
    /// The loudest output sample so far (after the limiter) and the loudest before it.
    pub peak: f32,
    pub peak_before_limit: f32,
    pub frames: u64,
}

/// A stereo software mixer at a fixed output rate.
#[derive(Debug, Clone)]
pub struct Mixer {
    rate: u32,
    clips: BTreeMap<ClipId, Arc<Clip>>,
    voices: Vec<Voice>,
    /// Overall loudness, 0..4.
    pub master: f32,
    pub stats: MixerStats,
}

impl Mixer {
    /// A mixer writing `rate` frames a second (clamped to 8000..=192000).
    pub fn new(rate: u32) -> Mixer {
        Mixer { rate: rate.clamp(8_000, 192_000), clips: BTreeMap::new(), voices: Vec::new(), master: 1.0, stats: MixerStats::default() }
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// Makes a decoded clip playable under `id` (the director's id for it).
    pub fn add_clip(&mut self, id: ClipId, clip: Arc<Clip>) {
        if clip.frames() > 0 && clip.sample_rate > 0 {
            self.clips.insert(id, clip);
        }
    }

    pub fn has_clip(&self, id: ClipId) -> bool {
        self.clips.contains_key(&id)
    }

    pub fn voice_count(&self) -> usize {
        self.voices.len()
    }

    /// Carries out one command.
    pub fn apply(&mut self, cmd: &AudioCommand) {
        match cmd {
            AudioCommand::Play { voice, clip, gain, pan, pitch, looping } => {
                let Some(c) = self.clips.get(clip).cloned() else {
                    self.stats.missing += 1;
                    return;
                };
                self.voices.retain(|v| v.id != *voice);
                if self.voices.len() >= MAX_VOICES {
                    // Steal the voice that started first among those not looping, else refuse.
                    match self.voices.iter().position(|v| !v.looping) {
                        Some(i) => {
                            self.voices.remove(i);
                            self.stats.dropped += 1;
                        }
                        None => {
                            self.stats.dropped += 1;
                            return;
                        }
                    }
                }
                let target = stereo(*gain, *pan);
                let pitch = f64::from(clamp_pitch(*pitch));
                // A new voice starts at its level: its clip begins at zero or at a designed attack.
                self.voices.push(Voice {
                    id: *voice,
                    clip: c,
                    pos: 0.0,
                    looping: *looping,
                    gain: target,
                    target,
                    pitch,
                    target_pitch: pitch,
                    ramp_left: 0,
                    stopping: false,
                });
                self.stats.started += 1;
            }
            AudioCommand::Update { voice, gain, pan, pitch } => {
                if let Some(v) = self.voices.iter_mut().find(|v| v.id == *voice && !v.stopping) {
                    v.target = stereo(*gain, *pan);
                    v.target_pitch = f64::from(clamp_pitch(*pitch));
                    v.ramp_left = RAMP_FRAMES;
                }
            }
            AudioCommand::Stop { voice } => {
                if let Some(v) = self.voices.iter_mut().find(|v| v.id == *voice) {
                    v.stopping = true;
                    v.target = [0.0, 0.0];
                    v.ramp_left = RAMP_FRAMES;
                }
            }
            AudioCommand::StopAll => {
                for v in &mut self.voices {
                    v.stopping = true;
                    v.target = [0.0, 0.0];
                    v.ramp_left = RAMP_FRAMES;
                }
            }
            AudioCommand::Master { volume } => self.master = clamp_gain(*volume),
        }
        self.stats.voices = self.voices.len();
    }

    /// Mixes into `out`, interleaved stereo (left, right, left, ...); an odd last sample is zeroed.
    pub fn render(&mut self, out: &mut [f32]) {
        out.fill(0.0);
        let frames = out.len() / 2;
        let out_rate = f64::from(self.rate);
        let mut finished = 0u64;
        for v in &mut self.voices {
            let clip_frames = v.clip.frames();
            let base_step = f64::from(v.clip.sample_rate) / out_rate;
            for f in 0..frames {
                if v.ramp_left > 0 {
                    let k = 1.0 / v.ramp_left as f32;
                    v.gain[0] += (v.target[0] - v.gain[0]) * k;
                    v.gain[1] += (v.target[1] - v.gain[1]) * k;
                    v.pitch += (v.target_pitch - v.pitch) * f64::from(k);
                    v.ramp_left -= 1;
                }
                if v.stopping && v.ramp_left == 0 {
                    v.pos = f64::INFINITY;
                    break;
                }
                if v.pos >= clip_frames as f64 {
                    if v.looping && clip_frames > 0 {
                        v.pos %= clip_frames as f64;
                    } else {
                        break;
                    }
                }
                let i = v.pos as usize;
                let frac = (v.pos - i as f64) as f32;
                let next = if i + 1 < clip_frames {
                    i + 1
                } else if v.looping {
                    0
                } else {
                    i
                };
                let (l0, r0) = v.clip.frame(i);
                let (l1, r1) = v.clip.frame(next);
                let l = l0 + (l1 - l0) * frac;
                let r = r0 + (r1 - r0) * frac;
                if let Some(o) = out.get_mut(2 * f) {
                    *o += l * v.gain[0];
                }
                if let Some(o) = out.get_mut(2 * f + 1) {
                    *o += r * v.gain[1];
                }
                v.pos += base_step * v.pitch.clamp(f64::from(MIN_PITCH), f64::from(MAX_PITCH));
            }
        }
        let before = self.voices.len();
        self.voices.retain(|v| v.pos.is_finite() && (v.looping || v.pos < v.clip.frames() as f64));
        finished += (before - self.voices.len()) as u64;
        self.stats.finished += finished;
        self.stats.voices = self.voices.len();
        self.stats.frames += frames as u64;
        let master = self.master;
        for s in out.iter_mut() {
            let x = *s * master;
            self.stats.peak_before_limit = self.stats.peak_before_limit.max(x.abs());
            *s = soft_limit(x);
            self.stats.peak = self.stats.peak.max(s.abs());
        }
    }
}

fn stereo(gain: f32, pan: f32) -> [f32; 2] {
    let g = clamp_gain(gain);
    let (l, r) = pan_gains(pan);
    // Equal-power gains are 0.707 at the centre; scale so a centred mono clip plays at its level.
    [g * l * std::f32::consts::SQRT_2, g * r * std::f32::consts::SQRT_2]
}

/// Unchanged up to [`LIMIT_KNEE`], then bending smoothly towards 1 (never past it).
pub fn soft_limit(x: f32) -> f32 {
    if !x.is_finite() {
        return 0.0;
    }
    let a = x.abs();
    if a <= LIMIT_KNEE {
        return x;
    }
    let room = 1.0 - LIMIT_KNEE;
    let t = (a - LIMIT_KNEE) / room;
    (LIMIT_KNEE + room * t / (1.0 + t)).copysign(x)
}
