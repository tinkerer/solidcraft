//! Sound in the native and headless player: the director's [`AudioCommand`]s go to the software
//! [`Mixer`], which a sound device pulls from (the `native-audio` feature, through cpal) or a
//! headless run renders offline (and may save as a WAV file). The web player sends the same
//! commands to WebAudio instead (`web_audio.rs`).
use std::sync::{Arc, Mutex, MutexGuard};

use game_audio::{AudioCommand, AudioDirector, ClipData, Mixer, MixerStats};
use serde::Serialize;

/// The rate the headless mixer runs at.
pub const HEADLESS_RATE: u32 = 48_000;
/// The longest mix a headless run keeps for `--audio-wav` (ten minutes of stereo).
pub const MAX_RECORDED_SECONDS: usize = 600;

/// The mixer, shared with a sound device's thread.
#[derive(Clone)]
pub struct MixerBackend {
    mixer: Arc<Mutex<Mixer>>,
}

fn lock(m: &Mutex<Mixer>) -> MutexGuard<'_, Mixer> {
    // A panic on the device thread must not silence the game for good.
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl MixerBackend {
    pub fn new(rate: u32) -> MixerBackend {
        MixerBackend { mixer: Arc::new(Mutex::new(Mixer::new(rate))) }
    }

    /// Carries out a frame's commands, giving the mixer each clip the first time it plays.
    /// Encoded clips (Ogg, MP3) are not decoded natively: those plays are counted as missing.
    pub fn apply(&self, director: &AudioDirector, cmds: &[AudioCommand]) {
        if cmds.is_empty() {
            return;
        }
        let mut m = lock(&self.mixer);
        for c in cmds {
            if let AudioCommand::Play { clip, .. } = c
                && !m.has_clip(*clip)
                && let Some(ClipData::Pcm(pcm)) = director.clip(*clip)
            {
                m.add_clip(*clip, pcm.clone());
            }
            m.apply(c);
        }
    }

    /// Mixes into an interleaved stereo buffer.
    pub fn render(&self, out: &mut [f32]) {
        lock(&self.mixer).render(out);
    }

    pub fn stats(&self) -> MixerStats {
        lock(&self.mixer).stats
    }

    pub fn rate(&self) -> u32 {
        lock(&self.mixer).rate()
    }
}

/// What a headless run heard.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct AudioReport {
    /// Sounds started, stopped and changed by the director.
    pub plays: u64,
    pub stops: u64,
    pub sets: u64,
    /// Requests refused (bad data, unknown clips); the first few are in `problems`.
    pub refused: u64,
    pub problems: Vec<String>,
    /// Voices the mixer started and finished, and the loudest sample it wrote (0..1).
    pub voices_started: u64,
    pub voices_finished: u64,
    pub voices_dropped: u64,
    pub clips_missing: u64,
    pub peak: f32,
    /// Seconds of sound mixed.
    pub seconds: f64,
}

/// A headless run's ears: the director's commands mixed offline, frame by frame.
pub struct OfflineAudio {
    backend: MixerBackend,
    /// What was mixed, when the run keeps it (`--audio-wav`).
    pub recording: Option<Vec<f32>>,
    buf: Vec<f32>,
    /// Fractional output frames carried between game frames.
    carry: f64,
}

impl OfflineAudio {
    pub fn new(record: bool) -> OfflineAudio {
        OfflineAudio { backend: MixerBackend::new(HEADLESS_RATE), recording: record.then(Vec::new), buf: Vec::new(), carry: 0.0 }
    }

    /// One frame of `seconds`: apply the commands and mix that much sound.
    pub fn frame(&mut self, director: &AudioDirector, cmds: &[AudioCommand], seconds: f64) {
        self.backend.apply(director, cmds);
        let want = seconds.clamp(0.0, 1.0) * f64::from(HEADLESS_RATE) + self.carry;
        let frames = want.floor();
        self.carry = want - frames;
        self.buf.resize(frames as usize * 2, 0.0);
        self.backend.render(&mut self.buf);
        if let Some(r) = &mut self.recording
            && r.len() < MAX_RECORDED_SECONDS * HEADLESS_RATE as usize * 2
        {
            r.extend_from_slice(&self.buf);
        }
    }

    pub fn report(&self, director: &AudioDirector) -> AudioReport {
        let m = self.backend.stats();
        AudioReport {
            plays: director.stats.plays,
            stops: director.stats.stops,
            sets: director.stats.sets,
            refused: director.stats.refused,
            problems: director.problems.iter().take(8).cloned().collect(),
            voices_started: m.started,
            voices_finished: m.finished,
            voices_dropped: m.dropped,
            clips_missing: m.missing,
            peak: m.peak,
            seconds: m.frames as f64 / f64::from(HEADLESS_RATE),
        }
    }

    /// The recording as a 16-bit stereo WAV file.
    pub fn wav(&self) -> Option<Vec<u8>> {
        self.recording.as_ref().map(|r| game_audio::encode_wav(HEADLESS_RATE, 2, r))
    }
}

/// A sound device playing the mixer (native window). Without the `native-audio` feature, or
/// when no device opens, the game runs silent.
pub struct DeviceAudio {
    pub backend: MixerBackend,
    #[cfg(all(feature = "native-audio", not(target_arch = "wasm32")))]
    _stream: Option<cpal::Stream>,
}

impl DeviceAudio {
    #[cfg(all(feature = "native-audio", not(target_arch = "wasm32")))]
    pub fn open() -> DeviceAudio {
        match device::open() {
            Ok((backend, stream)) => DeviceAudio { backend, _stream: Some(stream) },
            Err(e) => {
                log::warn!("no sound: {e}");
                DeviceAudio { backend: MixerBackend::new(HEADLESS_RATE), _stream: None }
            }
        }
    }

    #[cfg(not(all(feature = "native-audio", not(target_arch = "wasm32"))))]
    pub fn open() -> DeviceAudio {
        log::info!("this player was built without the native-audio feature: the game runs silent");
        DeviceAudio { backend: MixerBackend::new(HEADLESS_RATE) }
    }

    /// Carries out a frame's commands. Without a device the mixer is not pulled, so nothing
    /// builds up: voices wait where they are.
    pub fn apply(&self, director: &AudioDirector, cmds: &[AudioCommand]) {
        self.backend.apply(director, cmds);
    }
}

#[cfg(all(feature = "native-audio", not(target_arch = "wasm32")))]
mod device {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

    use super::MixerBackend;

    /// Opens the default output device and starts pulling the mixer.
    pub(super) fn open() -> Result<(MixerBackend, cpal::Stream), String> {
        let host = cpal::default_host();
        let device = host.default_output_device().ok_or("no default output device")?;
        let config = device.default_output_config().map_err(|e| e.to_string())?;
        if config.sample_format() != cpal::SampleFormat::F32 {
            return Err(format!("the device wants {:?} samples; only 32-bit float is driven", config.sample_format()));
        }
        let config: cpal::StreamConfig = config.into();
        let channels = usize::from(config.channels.max(1));
        let backend = MixerBackend::new(config.sample_rate.0);
        let pulled = backend.clone();
        let mut stereo: Vec<f32> = Vec::new();
        let stream = device
            .build_output_stream(
                &config,
                move |data: &mut [f32], _| {
                    let frames = data.len() / channels;
                    stereo.resize(frames * 2, 0.0);
                    pulled.render(&mut stereo);
                    for (f, out) in data.chunks_mut(channels).enumerate() {
                        let l = stereo.get(2 * f).copied().unwrap_or(0.0);
                        let r = stereo.get(2 * f + 1).copied().unwrap_or(0.0);
                        match out {
                            [m] => *m = 0.5 * (l + r),
                            [a, b, rest @ ..] => {
                                *a = l;
                                *b = r;
                                rest.fill(0.0);
                            }
                            [] => {}
                        }
                    }
                },
                |e| log::warn!("sound device: {e}"),
                None,
            )
            .map_err(|e| e.to_string())?;
        stream.play().map_err(|e| e.to_string())?;
        Ok((backend, stream))
    }
}
