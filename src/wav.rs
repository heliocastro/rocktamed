// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Minimal WAV writing and reading, so the replay core can be rendered and checked without an
//! audio device — and so a recording of the original can be read back and compared against it.
//!
//! 16-bit PCM, interleaved stereo. That is all this needs; a dependency would be larger than the
//! format.

/// Wrap interleaved stereo `f32` samples in a canonical 44-byte WAV header.
pub fn stereo_16(samples: &[f32], sample_rate: u32) -> Vec<u8> {
    let data_len = samples.len() as u32 * 2;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    let byte_rate = sample_rate * 4;

    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&2u16.to_le_bytes()); // channels
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&4u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        let v = (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// Read a 16-bit PCM WAV back: the interleaved samples and the sample rate.
///
/// Only what the comparison in `examples/compare.rs` needs — the files it reads are written by
/// [`stereo_16`] or by `ffmpeg` with `-c:a pcm_s16le`. Chunks are walked rather than assumed,
/// because a recorder is free to put `LIST` or anything else before `data`.
pub fn read_16(bytes: &[u8]) -> Result<(Vec<f32>, u32, u16), String> {
    let tag = |at: usize| bytes.get(at..at + 4).ok_or("truncated".to_string());
    let u32_at = |at: usize| -> Result<u32, String> {
        Ok(u32::from_le_bytes(
            bytes
                .get(at..at + 4)
                .ok_or("truncated")?
                .try_into()
                .expect("4 bytes"),
        ))
    };
    let u16_at = |at: usize| -> Result<u16, String> {
        Ok(u16::from_le_bytes(
            bytes
                .get(at..at + 2)
                .ok_or("truncated")?
                .try_into()
                .expect("2 bytes"),
        ))
    };

    if tag(0)? != b"RIFF" || tag(8)? != b"WAVE" {
        return Err("not a WAV file".into());
    }

    let (mut channels, mut rate, mut bits) = (0u16, 0u32, 0u16);
    let mut at = 12;
    while at + 8 <= bytes.len() {
        let id = tag(at)?;
        let size = u32_at(at + 4)? as usize;
        let body = at + 8;
        match id {
            b"fmt " => {
                channels = u16_at(body + 2)?;
                rate = u32_at(body + 4)?;
                bits = u16_at(body + 14)?;
            }
            b"data" => {
                if bits != 16 {
                    return Err(format!("{bits}-bit samples; this reads 16-bit only"));
                }
                let end = (body + size).min(bytes.len());
                let samples = bytes[body..end]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|p| i16::from_le_bytes(*p) as f32 / 32768.0)
                    .collect();
                return Ok((samples, rate, channels));
            }
            _ => {}
        }
        // Chunks are word-aligned, and an odd size carries a pad byte that is not counted.
        at = body + size + (size & 1);
    }
    Err("no data chunk".into())
}

#[cfg(test)]
mod read_tests {
    use super::*;

    #[test]
    fn what_is_written_reads_back() {
        let samples: Vec<f32> = (0..200).map(|i| (i as f32 / 200.0) * 2.0 - 1.0).collect();
        let (back, rate, channels) = read_16(&stereo_16(&samples, 44_100)).expect("reads");
        assert_eq!((rate, channels), (44_100, 2));
        assert_eq!(back.len(), samples.len());
        for (a, b) in samples.iter().zip(&back) {
            assert!((a - b).abs() < 1e-3, "{a} != {b}");
        }
    }

    /// A recorder may put other chunks before `data`; walking them is the whole point of the
    /// chunk loop, and an odd-sized one carries a pad byte that its size does not count.
    #[test]
    fn chunks_before_the_data_are_skipped() {
        let mut file = stereo_16(&[0.5, -0.5], 48_000);
        let mut with_list = file[..12].to_vec();
        with_list.extend_from_slice(b"LIST");
        with_list.extend_from_slice(&3u32.to_le_bytes());
        with_list.extend_from_slice(b"abc\0");
        with_list.extend_from_slice(&file[12..]);
        let riff = (with_list.len() - 8) as u32;
        with_list[4..8].copy_from_slice(&riff.to_le_bytes());

        let (samples, rate, _) = read_16(&with_list).expect("reads past the LIST chunk");
        assert_eq!(rate, 48_000);
        assert_eq!(samples.len(), 2);
        assert!((samples[0] - 0.5).abs() < 1e-3);

        file[0] = b'X';
        assert!(
            read_16(&file).is_err(),
            "and a file that is not RIFF is refused"
        );
    }
}
