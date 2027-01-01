//! Decoded sound: [`Clip`] (32-bit float samples, mono or stereo) and the WAV reader and writer.
//!
//! A WAV file is hostile input: chunk sizes are checked against the bytes present, the chunk walk
//! is bounded, and a clip longer than [`MAX_CLIP_SECONDS`] is refused.
use crate::AudioError;

/// The longest clip a game may hold, in seconds.
pub const MAX_CLIP_SECONDS: u32 = 600;
/// The lowest and highest sample rates a clip may have.
pub const MIN_SAMPLE_RATE: u32 = 4_000;
pub const MAX_SAMPLE_RATE: u32 = 192_000;
/// The most chunks read before giving up on finding `fmt ` and `data`.
const MAX_CHUNKS: usize = 64;

/// A decoded sound: interleaved samples in -1..1.
#[derive(Debug, Clone, PartialEq)]
pub struct Clip {
    pub sample_rate: u32,
    /// 1 (mono) or 2 (stereo, left first).
    pub channels: u16,
    pub samples: Vec<f32>,
}

impl Clip {
    /// A mono clip; non-finite samples become 0 and the rest are clamped to -1..1.
    pub fn mono(sample_rate: u32, samples: Vec<f32>) -> Clip {
        let samples = samples.into_iter().map(|s| if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 }).collect();
        Clip { sample_rate, channels: 1, samples }
    }

    /// Sample frames (one sample per channel each).
    pub fn frames(&self) -> usize {
        self.samples.len() / usize::from(self.channels.max(1))
    }

    /// Seconds at the clip's own rate.
    pub fn duration(&self) -> f64 {
        if self.sample_rate == 0 { 0.0 } else { self.frames() as f64 / f64::from(self.sample_rate) }
    }

    /// The largest absolute sample.
    pub fn peak(&self) -> f32 {
        self.samples.iter().fold(0.0f32, |m, s| m.max(s.abs()))
    }

    /// One frame as (left, right); a mono clip gives the same sample twice. Out of range: silence.
    pub fn frame(&self, i: usize) -> (f32, f32) {
        if self.channels == 2 {
            let l = self.samples.get(2 * i).copied().unwrap_or(0.0);
            let r = self.samples.get(2 * i + 1).copied().unwrap_or(0.0);
            (l, r)
        } else {
            let s = self.samples.get(i).copied().unwrap_or(0.0);
            (s, s)
        }
    }
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*b.get(at)?, *b.get(at + 1)?]))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes([*b.get(at)?, *b.get(at + 1)?, *b.get(at + 2)?, *b.get(at + 3)?]))
}

/// Reads a RIFF WAVE file: PCM of 8, 16, 24 or 32 bits, or 32-bit float, mono or stereo.
pub fn decode_wav(bytes: &[u8]) -> Result<Clip, AudioError> {
    let bad = |why: &str| AudioError::BadClip(format!("WAV: {why}"));
    if bytes.len() < 12 || bytes.get(0..4) != Some(b"RIFF") || bytes.get(8..12) != Some(b"WAVE") {
        return Err(bad("not a RIFF WAVE file"));
    }
    let mut at = 12usize;
    let mut fmt: Option<(u16, u16, u32, u16)> = None;
    let mut data: Option<&[u8]> = None;
    for _ in 0..MAX_CHUNKS {
        let (Some(id), Some(size)) = (bytes.get(at..at + 4), u32_at(bytes, at + 4)) else { break };
        let start = at + 8;
        let size = size as usize;
        // A truncated last chunk (common for streamed recordings) is read as far as it goes.
        let end = start.saturating_add(size).min(bytes.len());
        let body = bytes.get(start..end).ok_or_else(|| bad("a chunk starts past the end"))?;
        match id {
            b"fmt " => {
                let mut format = u16_at(body, 0).ok_or_else(|| bad("short fmt chunk"))?;
                let channels = u16_at(body, 2).ok_or_else(|| bad("short fmt chunk"))?;
                let rate = u32_at(body, 4).ok_or_else(|| bad("short fmt chunk"))?;
                let bits = u16_at(body, 14).ok_or_else(|| bad("short fmt chunk"))?;
                if format == 0xFFFE {
                    // WAVE_FORMAT_EXTENSIBLE: the real format is the sub-format GUID's first two bytes.
                    format = u16_at(body, 24).ok_or_else(|| bad("short extensible fmt chunk"))?;
                }
                fmt = Some((format, channels, rate, bits));
            }
            b"data" => data = Some(body),
            _ => {}
        }
        if fmt.is_some() && data.is_some() {
            break;
        }
        // Chunks are padded to an even size.
        at = start.saturating_add(size).saturating_add(size & 1);
    }
    let (format, channels, rate, bits) = fmt.ok_or_else(|| bad("no fmt chunk"))?;
    let data = data.ok_or_else(|| bad("no data chunk"))?;
    if !(1..=2).contains(&channels) {
        return Err(bad(&format!("{channels} channels (only mono and stereo are read)")));
    }
    if !(MIN_SAMPLE_RATE..=MAX_SAMPLE_RATE).contains(&rate) {
        return Err(bad(&format!("sample rate {rate} Hz is outside {MIN_SAMPLE_RATE}..={MAX_SAMPLE_RATE}")));
    }
    let width = match (format, bits) {
        (1, 8) => 1,
        (1, 16) => 2,
        (1, 24) => 3,
        (1, 32) | (3, 32) => 4,
        _ => return Err(bad(&format!("format {format} with {bits} bits is not read (PCM 8/16/24/32 or float 32)"))),
    };
    let count = data.len() / width;
    let most = (MAX_CLIP_SECONDS as usize) * (rate as usize) * usize::from(channels);
    if count > most {
        return Err(bad(&format!("longer than {MAX_CLIP_SECONDS} seconds")));
    }
    let samples: Vec<f32> = data
        .chunks_exact(width)
        .map(|c| {
            let s = match (format, width, c) {
                (1, 1, [a]) => (f32::from(*a) - 128.0) / 128.0,
                (1, 2, [a, b]) => f32::from(i16::from_le_bytes([*a, *b])) / 32768.0,
                (1, 3, [a, b, d]) => (i32::from_le_bytes([0, *a, *b, *d]) >> 8) as f32 / 8_388_608.0,
                (1, 4, [a, b, d, e]) => i32::from_le_bytes([*a, *b, *d, *e]) as f32 / 2_147_483_648.0,
                (3, 4, [a, b, d, e]) => f32::from_le_bytes([*a, *b, *d, *e]),
                _ => 0.0,
            };
            if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 }
        })
        .collect();
    // A stereo file with an odd sample count loses its half frame.
    let frames = samples.len() / usize::from(channels);
    let mut samples = samples;
    samples.truncate(frames * usize::from(channels));
    Ok(Clip { sample_rate: rate, channels, samples })
}

/// Writes interleaved samples as a 16-bit PCM WAV file (headless runs save what they mixed).
pub fn encode_wav(sample_rate: u32, channels: u16, samples: &[f32]) -> Vec<u8> {
    let channels = channels.clamp(1, 2);
    let data_len = u32::try_from(samples.len().saturating_mul(2)).unwrap_or(u32::MAX - 64) & !1;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36u32.saturating_add(data_len)).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate.saturating_mul(u32::from(channels) * 2)).to_le_bytes());
    out.extend_from_slice(&(channels * 2).to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in samples.iter().take(data_len as usize / 2) {
        let v = if s.is_finite() { s.clamp(-1.0, 1.0) } else { 0.0 };
        out.extend_from_slice(&((v * 32767.0).round() as i16).to_le_bytes());
    }
    out
}
