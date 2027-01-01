//! Sound in the browser: the director's [`AudioCommand`]s as WebAudio nodes. Each voice is an
//! `AudioBufferSourceNode` (clip, loop, playback rate for pitch) into a `GainNode` and a
//! `StereoPannerNode` (the same equal-power law as the native mixer), into a master gain.
//!
//! Browsers start an `AudioContext` suspended until the page gets a click or key press;
//! [`WebAudio::resume`] is called from those events. Compressed clips (Ogg, MP3, ...) are decoded
//! by the browser; a play that arrives while its clip decodes starts when it is ready (if that
//! is within a second), so only the native mixer needs WAV or procedural sounds.
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use game_audio::{AudioCommand, AudioDirector, ClipData, ClipId, VoiceId};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

/// Seconds over which gain, pan and pitch glide (the native mixer's ramp is about as long).
const GLIDE: f64 = 0.015;
/// The most plays waiting for their clip to decode.
const MAX_WAITING: usize = 32;

struct WebVoice {
    source: web_sys::AudioBufferSourceNode,
    gain: web_sys::GainNode,
    pan: web_sys::StereoPannerNode,
    /// When a one-shot will have ended (context seconds), for pruning.
    ends: Option<f64>,
}

/// A clip being decoded by the browser: `None` until ready, then the buffer (or a failure).
type Decoding = Rc<RefCell<BTreeMap<ClipId, Option<Result<web_sys::AudioBuffer, String>>>>>;

pub struct WebAudio {
    ctx: web_sys::AudioContext,
    master: web_sys::GainNode,
    buffers: BTreeMap<ClipId, web_sys::AudioBuffer>,
    decoding: Decoding,
    waiting: Vec<(AudioCommand, f64)>,
    voices: BTreeMap<VoiceId, WebVoice>,
}

fn js(e: JsValue) -> String {
    e.as_string().unwrap_or_else(|| format!("{e:?}"))
}

/// Centred mono is heard at its own level on both channels in the native mixer; WebAudio's
/// panner gives 0.707, so gains are scaled to match.
fn web_gain(g: f32) -> f32 {
    game_audio::clamp_gain(g) * std::f32::consts::SQRT_2
}

impl WebAudio {
    pub fn new() -> Result<WebAudio, String> {
        let ctx = web_sys::AudioContext::new().map_err(js)?;
        let master = ctx.create_gain().map_err(js)?;
        master.connect_with_audio_node(&ctx.destination()).map_err(js)?;
        Ok(WebAudio { ctx, master, buffers: BTreeMap::new(), decoding: Rc::default(), waiting: Vec::new(), voices: BTreeMap::new() })
    }

    /// Starts (or restarts) the context: call from a user gesture.
    pub fn resume(&self) {
        if self.ctx.state() != web_sys::AudioContextState::Running {
            let _ = self.ctx.resume();
        }
    }

    /// `running`, `suspended` or `closed`, for the page and tests.
    pub fn state(&self) -> String {
        format!("{:?}", self.ctx.state()).to_lowercase()
    }

    pub fn voice_count(&self) -> usize {
        self.voices.len()
    }

    /// The decoded buffer of a clip, making it the first time (PCM now, encoded asynchronously).
    fn buffer(&mut self, director: &mut AudioDirector, clip: ClipId) -> Option<web_sys::AudioBuffer> {
        if let Some(b) = self.buffers.get(&clip) {
            return Some(b.clone());
        }
        match director.clip(clip)?.clone() {
            ClipData::Pcm(pcm) => {
                let frames = u32::try_from(pcm.frames()).ok()?.max(1);
                let b = self.ctx.create_buffer(u32::from(pcm.channels), frames, pcm.sample_rate as f32).ok()?;
                for ch in 0..usize::from(pcm.channels) {
                    let samples: Vec<f32> = pcm.samples.iter().skip(ch).step_by(usize::from(pcm.channels)).copied().collect();
                    let _ = b.copy_to_channel(&samples, ch as i32);
                }
                self.buffers.insert(clip, b.clone());
                Some(b)
            }
            ClipData::Encoded(bytes) => {
                let done = self.decoding.borrow_mut().remove(&clip);
                match done {
                    Some(Some(Ok(b))) => {
                        director.set_clip_duration(clip, b.duration());
                        self.buffers.insert(clip, b.clone());
                        Some(b)
                    }
                    Some(Some(Err(e))) => {
                        web_sys::console::warn_1(&JsValue::from_str(&format!("a sound could not be decoded: {e}")));
                        self.decoding.borrow_mut().insert(clip, Some(Err(e)));
                        None
                    }
                    Some(None) => {
                        self.decoding.borrow_mut().insert(clip, None);
                        None
                    }
                    None => {
                        self.decode(clip, bytes.clone());
                        None
                    }
                }
            }
        }
    }

    fn decode(&self, clip: ClipId, bytes: std::sync::Arc<[u8]>) {
        let array = js_sys::Uint8Array::from(&bytes[..]);
        let decoding = Rc::clone(&self.decoding);
        decoding.borrow_mut().insert(clip, None);
        let promise = self.ctx.decode_audio_data(&array.buffer());
        wasm_bindgen_futures::spawn_local(async move {
            let result = match promise {
                Ok(p) => JsFuture::from(p)
                    .await
                    .map_err(js)
                    .and_then(|b| b.dyn_into::<web_sys::AudioBuffer>().map_err(|_| "not an AudioBuffer".to_owned())),
                Err(e) => Err(js(e)),
            };
            decoding.borrow_mut().insert(clip, Some(result));
        });
    }

    /// Carries out a frame's commands.
    pub fn apply(&mut self, director: &mut AudioDirector, cmds: Vec<AudioCommand>) {
        let now = self.ctx.current_time();
        // Plays whose clips have finished decoding since the last frame.
        let waiting = std::mem::take(&mut self.waiting);
        for (cmd, asked) in waiting {
            if now - asked < 1.0 {
                self.run(director, cmd, now, Some(asked));
            }
        }
        for cmd in cmds {
            self.run(director, cmd, now, None);
        }
        // Forget one-shots that have ended.
        let ended: Vec<VoiceId> = self.voices.iter().filter(|(_, v)| v.ends.is_some_and(|e| now > e + 0.5)).map(|(k, _)| *k).collect();
        for k in ended {
            if let Some(v) = self.voices.remove(&k) {
                let _ = v.pan.disconnect();
            }
        }
    }

    fn run(&mut self, director: &mut AudioDirector, cmd: AudioCommand, now: f64, retry: Option<f64>) {
        match cmd {
            AudioCommand::Play { voice, clip, gain, pan, pitch, looping } => {
                let Some(buffer) = self.buffer(director, clip) else {
                    if matches!(director.clip(clip), Some(ClipData::Encoded(_))) && self.waiting.len() < MAX_WAITING {
                        self.waiting.push((cmd, retry.unwrap_or(now)));
                    }
                    return;
                };
                if let Err(e) = self.start(voice, &buffer, gain, pan, pitch, looping, now) {
                    web_sys::console::warn_1(&JsValue::from_str(&format!("playing a sound: {e}")));
                }
            }
            AudioCommand::Update { voice, gain, pan, pitch } => {
                if let Some(v) = self.voices.get(&voice) {
                    let _ = v.gain.gain().set_target_at_time(web_gain(gain), now, GLIDE);
                    let _ = v.pan.pan().set_target_at_time(pan.clamp(-1.0, 1.0), now, GLIDE);
                    let _ = v.source.playback_rate().set_target_at_time(game_audio::clamp_pitch(pitch), now, GLIDE);
                }
            }
            AudioCommand::Stop { voice } => {
                self.waiting.retain(|(c, _)| !matches!(c, AudioCommand::Play { voice: v, .. } if *v == voice));
                if let Some(v) = self.voices.remove(&voice) {
                    fade_out(&v, now);
                }
            }
            AudioCommand::StopAll => {
                self.waiting.clear();
                for (_, v) in std::mem::take(&mut self.voices) {
                    fade_out(&v, now);
                }
            }
            AudioCommand::Master { volume } => {
                let _ = self.master.gain().set_target_at_time(game_audio::clamp_gain(volume), now, GLIDE);
            }
        }
    }

    fn start(
        &mut self,
        voice: VoiceId,
        buffer: &web_sys::AudioBuffer,
        gain: f32,
        pan: f32,
        pitch: f32,
        looping: bool,
        now: f64,
    ) -> Result<(), String> {
        let source = self.ctx.create_buffer_source().map_err(js)?;
        source.set_buffer(Some(buffer));
        source.set_loop(looping);
        let pitch = game_audio::clamp_pitch(pitch);
        source.playback_rate().set_value(pitch);
        let g = self.ctx.create_gain().map_err(js)?;
        g.gain().set_value(web_gain(gain));
        let p = self.ctx.create_stereo_panner().map_err(js)?;
        p.pan().set_value(if pan.is_finite() { pan.clamp(-1.0, 1.0) } else { 0.0 });
        source.connect_with_audio_node(&g).map_err(js)?;
        g.connect_with_audio_node(&p).map_err(js)?;
        p.connect_with_audio_node(&self.master).map_err(js)?;
        let scheduled: &web_sys::AudioScheduledSourceNode = source.as_ref();
        scheduled.start().map_err(js)?;
        let ends = (!looping).then(|| now + buffer.duration() / f64::from(pitch));
        if let Some(old) = self.voices.insert(voice, WebVoice { source, gain: g, pan: p, ends }) {
            fade_out(&old, now);
        }
        Ok(())
    }
}

fn fade_out(v: &WebVoice, now: f64) {
    let _ = v.gain.gain().set_target_at_time(0.0, now, GLIDE);
    let scheduled: &web_sys::AudioScheduledSourceNode = v.source.as_ref();
    let _ = scheduled.stop_with_when(now + GLIDE * 6.0);
}
