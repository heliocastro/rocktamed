// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! FLAC output, beside the WAV writer.
//!
//! Encoding FLAC is a real codec — rice partitions, LPC order search, stereo decorrelation — and
//! writing one to avoid a dependency would be the wrong trade. `flacenc` (Apache-2.0) is pure
//! Rust, so this costs no C toolchain, and it sits behind the optional `flac` feature so the
//! library and the WAV path stay dependency-free.

use flacenc::component::BitRepr;
use flacenc::error::Verify;

/// Bit depth we encode at. The replay core mixes in `f32`; 16 bits is what the WAV writer emits
/// and what the original hardware could ever have produced.
const BITS: usize = 16;
const CHANNELS: usize = 2;

/// Encode interleaved stereo `f32` samples as a FLAC stream.
///
/// Lossless applies to the 16-bit samples handed to the encoder, not to the `f32` mix: the
/// quantisation happens here, exactly as it does in the WAV writer, and the same clamp applies.
pub fn stereo_16(samples: &[f32], sample_rate: u32) -> Result<Vec<u8>, String> {
    let quantised: Vec<i32> = samples
        .iter()
        .map(|s| (s.clamp(-1.0, 1.0) * i16::MAX as f32) as i32)
        .collect();

    let config = flacenc::config::Encoder::default()
        .into_verified()
        .map_err(|e| format!("encoder configuration rejected: {e:?}"))?;
    let source =
        flacenc::source::MemSource::from_samples(&quantised, CHANNELS, BITS, sample_rate as usize);
    let stream = flacenc::encode_with_fixed_block_size(&config, source, config.block_size)
        .map_err(|e| format!("encode failed: {e:?}"))?;

    let mut sink = flacenc::bitsink::ByteSink::new();
    stream
        .write(&mut sink)
        .map_err(|e| format!("writing the stream failed: {e:?}"))?;
    Ok(sink.as_slice().to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(frames: usize, rate: u32) -> Vec<f32> {
        (0..frames)
            .flat_map(|i| {
                let t = i as f32 / rate as f32;
                let v = (t * 440.0 * std::f32::consts::TAU).sin() * 0.5;
                [v, -v]
            })
            .collect()
    }

    #[test]
    fn writes_a_flac_stream() {
        let rate = 44_100;
        let flac = stereo_16(&tone(8192, rate), rate).expect("encode");
        assert_eq!(&flac[0..4], b"fLaC", "a FLAC stream starts with its magic");

        // The first metadata block must be STREAMINFO: type 0, and the last-block flag clear
        // because frames follow.
        assert_eq!(flac[4] & 0x7F, 0, "the first metadata block is STREAMINFO");
        // STREAMINFO packs the sample rate in 20 bits, then channels in 3 and depth in 5.
        let at = 8 + 10;
        let packed = u32::from_be_bytes([flac[at], flac[at + 1], flac[at + 2], flac[at + 3]]);
        assert_eq!(packed >> 12, rate, "sample rate");
        assert_eq!(((packed >> 9) & 0x7) + 1, CHANNELS as u32, "channels");
        assert_eq!(((packed >> 4) & 0x1F) + 1, BITS as u32, "bits per sample");
    }

    /// The point of using FLAC at all: it is smaller than the WAV it replaces.
    #[test]
    fn is_smaller_than_the_wav() {
        let rate = 44_100;
        let samples = tone(44_100, rate);
        let flac = stereo_16(&samples, rate).expect("encode");
        let wav = crate::wav::stereo_16(&samples, rate);
        assert!(
            flac.len() < wav.len(),
            "flac {} bytes is not smaller than wav {} bytes",
            flac.len(),
            wav.len()
        );
    }

    #[test]
    fn silence_encodes_and_is_tiny() {
        let rate = 22_050;
        let flac = stereo_16(&vec![0.0f32; rate as usize * 2], rate).expect("encode");
        assert_eq!(&flac[0..4], b"fLaC");
        assert!(flac.len() < 4096, "silence took {} bytes", flac.len());
    }
}
