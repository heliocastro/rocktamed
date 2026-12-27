// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! A take: audio recorded from an input while the song played — an FM-1's own USB audio, or
//! whatever is plugged into the interface — kept beside the song and mixed into its render, so
//! what a device played is in the song's file as well as in the room.
//!
//! The editor records it in time with playback and writes it as 16-bit stereo WAV,
//! `song.med.take.wav`. A recording lags the song a little — MIDI out, the device, the input —
//! so the sidecar keeps an offset in milliseconds to line it up, positive to pull it earlier.

use std::path::PathBuf;

/// The take of the module at `module`.
pub fn path(module: &str) -> PathBuf {
    PathBuf::from(format!("{module}.take.wav"))
}

/// Interleaved samples with `channels` channels as stereo: mono doubled, the first two of more.
pub fn stereo(samples: &[f32], channels: usize) -> Vec<f32> {
    match channels {
        0 => Vec::new(),
        1 => samples.iter().flat_map(|s| [*s, *s]).collect(),
        2 => samples.to_vec(),
        n => samples
            .chunks_exact(n)
            .flat_map(|frame| [frame[0], frame[1]])
            .collect(),
    }
}

/// Stereo samples from one rate to another, linearly: enough for a take, which is mixed under a
/// song rather than listened to alone; a rate already right is returned as it is.
pub fn resample(samples: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || from == 0 || samples.len() < 4 {
        return samples.to_vec();
    }
    let frames = samples.len() / 2;
    let out_frames = (frames as u64 * to as u64 / from as u64) as usize;
    let step = from as f64 / to as f64;
    let mut out = Vec::with_capacity(out_frames * 2);
    for i in 0..out_frames {
        let at = i as f64 * step;
        let a = (at as usize).min(frames - 1);
        let b = (a + 1).min(frames - 1);
        let t = (at - a as f64) as f32;
        for c in 0..2 {
            let (x, y) = (samples[a * 2 + c], samples[b * 2 + c]);
            out.push(x + (y - x) * t);
        }
    }
    out
}

/// Read a take, stereo at `rate`.
pub fn load(bytes: &[u8], rate: u32) -> Result<Vec<f32>, String> {
    let (samples, from, channels) = crate::wav::read_16(bytes)?;
    Ok(resample(&stereo(&samples, channels as usize), from, rate))
}

/// Add a take into a render, both stereo at `rate`, `offset_ms` earlier (negative: later).
pub fn mix(out: &mut [f32], take: &[f32], rate: u32, offset_ms: i32) {
    mix_at(out, take, offset_ms as i64 * rate as i64 / 1000);
}

/// Add a take into a piece of a song that starts `frame` frames into the take, which may be before
/// its start or past its end.
pub fn mix_at(out: &mut [f32], take: &[f32], frame: i64) {
    let shift = frame * 2;
    for (i, sample) in out.iter_mut().enumerate() {
        let at = i as i64 + shift;
        if let Some(t) = usize::try_from(at).ok().and_then(|at| take.get(at)) {
            *sample += t;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_channel_count_comes_out_stereo() {
        assert_eq!(stereo(&[0.5, -0.5], 1), [0.5, 0.5, -0.5, -0.5]);
        assert_eq!(stereo(&[1.0, 2.0, 3.0, 4.0], 2), [1.0, 2.0, 3.0, 4.0]);
        assert_eq!(
            stereo(&[1.0, 2.0, 9.0, 3.0, 4.0, 9.0], 3),
            [1.0, 2.0, 3.0, 4.0]
        );
    }

    #[test]
    fn a_take_at_another_rate_keeps_its_length_in_time() {
        let second_at_48k = vec![0.25f32; 48_000 * 2];
        let at_44k = resample(&second_at_48k, 48_000, 44_100);
        assert_eq!(at_44k.len(), 44_100 * 2, "one second either way");
        assert!(at_44k.iter().all(|s| (*s - 0.25).abs() < 1e-6));
        // A ramp stays a ramp, halfway values between the old frames.
        let ramp = [0.0, 0.0, 1.0, 1.0, 2.0, 2.0, 3.0, 3.0];
        assert_eq!(resample(&ramp, 2, 4)[..6], [0.0, 0.0, 0.5, 0.5, 1.0, 1.0]);
    }

    #[test]
    fn the_offset_moves_the_take_against_the_song() {
        let take = vec![1.0f32; 4];
        let mut out = vec![0.0f32; 8];
        // 1000 Hz, so a millisecond is a frame: 1 ms earlier.
        mix(&mut out, &take, 1000, 1);
        assert_eq!(out, [1.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        let mut out = vec![0.0f32; 8];
        mix(&mut out, &take, 1000, -1);
        assert_eq!(out, [0.0, 0.0, 1.0, 1.0, 1.0, 1.0, 0.0, 0.0], "1 ms later");
    }

    /// Mixed a piece at a time, as the editor plays it, a take is what it is mixed whole.
    #[test]
    fn a_take_in_pieces_is_the_take() {
        let take: Vec<f32> = (0..40).map(|i| i as f32).collect();
        for ms in [-3, 0, 4] {
            let mut whole = vec![0.0; 60];
            mix(&mut whole, &take, 1000, ms);
            let mut pieces = vec![0.0; 60];
            for (i, piece) in pieces.chunks_mut(14).enumerate() {
                mix_at(piece, &take, i as i64 * 7 + ms as i64);
            }
            assert_eq!(pieces, whole, "{ms}");
        }
    }

    #[test]
    fn a_take_survives_the_file() {
        let take: Vec<f32> = (0..200).map(|i| (i as f32 / 200.0) - 0.5).collect();
        let bytes = crate::wav::stereo_16(&take, 44_100);
        let back = load(&bytes, 44_100).unwrap();
        assert_eq!(back.len(), take.len());
        assert!(back
            .iter()
            .zip(&take)
            .all(|(a, b)| (a - b).abs() < 1.0 / 16_000.0));
    }
}
