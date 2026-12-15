//! Sound as whisper wants it: 16 kHz mono f32. seahelm-web decodes what its
//! browser recorded and sends 16-bit PCM WAV; Telegram sends voice notes as
//! Ogg Opus, decoded here with libopus.

/// The sample rate whisper reads.
pub const RATE: u32 = 16_000;

/// The longest clip taken: past this a voice note is cut, not refused, so
/// the start of a long ramble still reaches the agent.
pub const MAX_SECONDS: u32 = 300;

/// A 16-bit PCM WAV file (any rate, any channel count) as 16 kHz mono.
pub fn wav_to_pcm(bytes: &[u8]) -> Result<Vec<f32>, String> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("not a WAV file".into());
    }
    let (mut channels, mut rate, mut bits) = (0u16, 0u32, 0u16);
    let mut at = 12;
    while at + 8 <= bytes.len() {
        let id = &bytes[at..at + 4];
        let len = u32::from_le_bytes([bytes[at + 4], bytes[at + 5], bytes[at + 6], bytes[at + 7]]) as usize;
        let body = at + 8;
        // A recorder that never went back to fill the size in writes 0 or
        // u32::MAX for `data`: take what is there.
        let end = body.saturating_add(len).min(bytes.len());
        match id {
            b"fmt " if end - body >= 16 => {
                let f = &bytes[body..end];
                let format = u16::from_le_bytes([f[0], f[1]]);
                // 1 PCM; 0xFFFE extensible, whose sub-format we take on trust.
                if format != 1 && format != 0xFFFE {
                    return Err(format!("WAV format {format} is not PCM"));
                }
                channels = u16::from_le_bytes([f[2], f[3]]);
                rate = u32::from_le_bytes([f[4], f[5], f[6], f[7]]);
                bits = u16::from_le_bytes([f[14], f[15]]);
            }
            b"data" => {
                if channels == 0 || rate == 0 {
                    return Err("WAV data before its format".into());
                }
                if bits != 16 {
                    return Err(format!("{bits}-bit WAV; 16-bit only"));
                }
                let n = channels as usize;
                let frames = &bytes[body..end];
                let limit = (MAX_SECONDS as usize) * rate as usize;
                let mono: Vec<f32> = frames
                    .chunks_exact(2 * n)
                    .take(limit)
                    .map(|frame| frame.chunks_exact(2).map(|s| i16::from_le_bytes([s[0], s[1]]) as f32 / 32768.0).sum::<f32>() / n as f32)
                    .collect();
                return Ok(resample(&mono, rate, RATE));
            }
            _ => {}
        }
        // Chunks are padded to an even length.
        at = body.saturating_add(len).saturating_add(len & 1);
    }
    Err("WAV file without data".into())
}

/// Linear resampling, averaging over the step when going down so the
/// result does not alias. Speech, not music: this is enough for whisper.
pub fn resample(samples: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || samples.is_empty() {
        return samples.to_vec();
    }
    let step = from as f64 / to as f64;
    let len = ((samples.len() as f64) / step).floor() as usize;
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        let pos = i as f64 * step;
        if step > 1.0 {
            let start = pos.floor() as usize;
            let end = ((pos + step).ceil() as usize).min(samples.len()).max(start + 1);
            let window = &samples[start..end];
            out.push(window.iter().sum::<f32>() / window.len() as f32);
        } else {
            let i0 = pos.floor() as usize;
            let i1 = (i0 + 1).min(samples.len() - 1);
            let t = (pos - i0 as f64) as f32;
            out.push(samples[i0] * (1.0 - t) + samples[i1] * t);
        }
    }
    out
}

/// Root mean square of the loudest half-second: below a whisper's worth,
/// there is nothing to transcribe and whisper would make something up
/// ("谢谢观看", "Thanks for watching").
pub fn loud_enough(samples: &[f32]) -> bool {
    let window = (RATE / 2) as usize;
    samples
        .chunks(window)
        .map(|w| (w.iter().map(|s| s * s).sum::<f32>() / w.len().max(1) as f32).sqrt())
        .fold(0.0f32, f32::max)
        >= 0.004
}

/// An Ogg Opus file — a Telegram voice note — as 16 kHz mono.
#[cfg(feature = "voice")]
pub fn ogg_opus_to_pcm(bytes: &[u8]) -> Result<Vec<f32>, String> {
    use std::io::Cursor;

    let mut reader = ogg::PacketReader::new(Cursor::new(bytes));
    let head = reader.read_packet().map_err(|e| e.to_string())?.ok_or("empty Ogg file")?;
    // RFC 7845 §5.1: "OpusHead", version, channel count, pre-skip (LE u16).
    if head.data.len() < 19 || &head.data[0..8] != b"OpusHead" {
        return Err("not an Ogg Opus file".into());
    }
    let channels = head.data[9];
    let pre_skip = u16::from_le_bytes([head.data[10], head.data[11]]) as usize;
    let layout = match channels {
        1 => opus::Channels::Mono,
        2 => opus::Channels::Stereo,
        n => return Err(format!("{n}-channel Opus")),
    };
    let n = channels as usize;
    let mut decoder = opus::Decoder::new(48_000, layout).map_err(|e| e.to_string())?;
    // 120 ms is the longest an Opus packet may be.
    let mut buf = vec![0f32; 5760 * n];
    let mut mono: Vec<f32> = Vec::new();
    let limit = MAX_SECONDS as usize * 48_000;
    let mut tags_seen = false;
    while let Some(packet) = reader.read_packet().map_err(|e| e.to_string())? {
        if !tags_seen {
            // The second packet is OpusTags.
            tags_seen = true;
            if packet.data.starts_with(b"OpusTags") {
                continue;
            }
        }
        let got = decoder.decode_float(&packet.data, &mut buf, false).map_err(|e| e.to_string())?;
        mono.extend(buf[..got * n].chunks_exact(n).map(|f| f.iter().sum::<f32>() / n as f32));
        if mono.len() >= limit + pre_skip {
            break;
        }
    }
    let mono = mono.get(pre_skip.min(mono.len())..).unwrap_or_default();
    Ok(resample(&mono[..mono.len().min(limit)], 48_000, RATE))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 16-bit PCM WAV of `frames` (each one sample per channel).
    pub fn wav(rate: u32, channels: u16, frames: &[i16]) -> Vec<u8> {
        let data: Vec<u8> = frames.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&(rate * channels as u32 * 2).to_le_bytes());
        out.extend_from_slice(&(channels * 2).to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&data);
        out
    }

    #[test]
    fn a_16k_mono_wav_reads_as_is() {
        let pcm = wav_to_pcm(&wav(16_000, 1, &[0, 16384, -32768, 32767])).unwrap();
        assert_eq!(pcm.len(), 4);
        assert_eq!(pcm[1], 0.5);
        assert_eq!(pcm[2], -1.0);
    }

    #[test]
    fn stereo_is_averaged_and_48k_comes_down_to_16k() {
        let frames: Vec<i16> = (0..4800).flat_map(|_| [16384i16, 0]).collect();
        let pcm = wav_to_pcm(&wav(48_000, 2, &frames)).unwrap();
        assert_eq!(pcm.len(), 1600);
        assert!(pcm.iter().all(|s| (s - 0.25).abs() < 1e-6));
    }

    #[test]
    fn a_data_size_left_unfilled_reads_to_the_end() {
        let mut w = wav(16_000, 1, &[1000; 10]);
        let at = w.len() - 20 - 4;
        w[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(wav_to_pcm(&w).unwrap().len(), 10);
    }

    #[test]
    fn what_is_not_16_bit_pcm_wav_is_refused() {
        assert!(wav_to_pcm(b"OggS....").is_err());
        let mut w = wav(16_000, 1, &[0; 4]);
        w[34] = 24; // bits per sample
        assert!(wav_to_pcm(&w).is_err());
        let mut w = wav(16_000, 1, &[0; 4]);
        w[20] = 3; // IEEE float
        assert!(wav_to_pcm(&w).is_err());
    }

    #[test]
    fn upsampling_interpolates() {
        let up = resample(&[0.0, 1.0], 8_000, 16_000);
        assert_eq!(up, vec![0.0, 0.5, 1.0, 1.0]);
    }

    #[test]
    fn silence_is_not_loud_enough() {
        assert!(!loud_enough(&vec![0.0; 32_000]));
        assert!(!loud_enough(&vec![0.001; 32_000]));
        let mut speech = vec![0.0; 32_000];
        speech[10_000..14_000].iter_mut().enumerate().for_each(|(i, s)| *s = if i % 2 == 0 { 0.1 } else { -0.1 });
        assert!(loud_enough(&speech));
    }
}
