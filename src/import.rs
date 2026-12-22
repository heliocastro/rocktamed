// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Sample files read into instruments: the formats OctaMED SoundStudio loads, less MAUD.
//!
//! OctaMED's ARexx reference (`Help/App.guide`, `IN_SAVE`) names five: raw, IFF 8SVX, MAUD, AIFF
//! and WAVE. MAUD belonged to one Amiga sound card and nothing writes it any more, so it is left
//! out. The format is found from the file's first bytes, not its name, and a file none of the
//! others claims is raw signed 8-bit, as OctaMED takes it.
//!
//! Everything comes out mono — a multichannel file is mixed down — at its own sample rate, which
//! is never converted: OctaMED does not resample on load either. 8-bit sources stay 8-bit;
//! anything wider becomes 16-bit.

use crate::mmd::{Sample, SampleData};

/// A sample file, read.
#[derive(Debug, Clone, PartialEq)]
pub struct Imported {
    pub sample: Sample,
    /// The file's own name for the sound, where it has one (8SVX `NAME`).
    pub name: Option<String>,
    /// Frames per second, as the file declares it.
    pub rate: u32,
    /// Loop start and length in frames, where the file marks one.
    pub looped: Option<(usize, usize)>,
    pub format: &'static str,
}

pub fn read(bytes: &[u8]) -> Result<Imported, String> {
    match (bytes.get(0..4), bytes.get(8..12)) {
        (Some(b"RIFF"), Some(b"WAVE")) => wave(bytes),
        (Some(b"FORM"), Some(b"AIFF")) => aiff(bytes, false),
        (Some(b"FORM"), Some(b"AIFC")) => aiff(bytes, true),
        (Some(b"FORM"), Some(b"8SVX")) => svx(bytes, false),
        (Some(b"FORM"), Some(b"16SV")) => svx(bytes, true),
        _ if bytes.is_empty() => Err("empty file".into()),
        _ => Ok(Imported {
            sample: pcm8(bytes.iter().map(|&b| b as i8).collect()),
            name: None,
            rate: 8363,
            looped: None,
            format: "raw 8-bit",
        }),
    }
}

fn pcm8(data: Vec<i8>) -> Sample {
    Sample {
        raw_type: 0,
        stereo: false,
        right: None,
        data: SampleData::Pcm8(data),
    }
}

/// Chunks of a RIFF (little-endian sizes) or IFF (big-endian) file, from offset 12.
fn chunks(bytes: &[u8], big: bool) -> impl Iterator<Item = (&[u8], &[u8])> {
    let mut at = 12;
    std::iter::from_fn(move || {
        let id = bytes.get(at..at + 4)?;
        let size: [u8; 4] = bytes.get(at + 4..at + 8)?.try_into().ok()?;
        let size = if big {
            u32::from_be_bytes(size)
        } else {
            u32::from_le_bytes(size)
        } as usize;
        let body = at + 8;
        let end = body.saturating_add(size).min(bytes.len());
        // Chunks are word-aligned; an odd size carries a pad byte it does not count.
        at = body.saturating_add(size).saturating_add(size & 1);
        Some((id, &bytes[body..end]))
    })
}

/// Interleaved frames of any width, mixed to mono, as 8-bit if the source was 8-bit and 16-bit
/// otherwise. `get` reads one sample as a value in -1..1 from its bytes.
fn mono(
    data: &[u8],
    channels: usize,
    width: usize,
    eight: bool,
    get: impl Fn(&[u8]) -> f32,
) -> Result<SampleData, String> {
    if channels == 0 || width == 0 {
        return Err("no channels".into());
    }
    let frames = data
        .chunks_exact(channels * width)
        .map(|frame| frame.chunks_exact(width).map(&get).sum::<f32>() / channels as f32);
    Ok(if eight {
        SampleData::Pcm8(
            frames
                .map(|v| (v * 128.0).round().clamp(-128.0, 127.0) as i8)
                .collect(),
        )
    } else {
        SampleData::Pcm16(
            frames
                .map(|v| (v * 32768.0).round().clamp(-32768.0, 32767.0) as i16)
                .collect(),
        )
    })
}

fn sample(data: SampleData) -> Sample {
    match data {
        SampleData::Pcm16(d) => Sample::pcm16(d),
        SampleData::Pcm8(d) => pcm8(d),
        other => Sample {
            raw_type: 0,
            stereo: false,
            right: None,
            data: other,
        },
    }
}

fn wave(bytes: &[u8]) -> Result<Imported, String> {
    let le16 = |b: &[u8], at: usize| b.get(at..at + 2).map(|v| u16::from_le_bytes([v[0], v[1]]));
    let le32 = |b: &[u8], at: usize| {
        b.get(at..at + 4)
            .map(|v| u32::from_le_bytes(v.try_into().unwrap()))
    };
    let mut format = None;
    let mut data = None;
    let mut looped = None;
    for (id, body) in chunks(bytes, false) {
        match id {
            b"fmt " => {
                let mut tag = le16(body, 0).ok_or("short fmt chunk")?;
                // WAVE_FORMAT_EXTENSIBLE: the real format is the first word of the sub-format.
                if tag == 0xFFFE {
                    tag = le16(body, 24).ok_or("short fmt chunk")?;
                }
                let channels = le16(body, 2).ok_or("short fmt chunk")? as usize;
                let rate = le32(body, 4).ok_or("short fmt chunk")?;
                let bits = le16(body, 14).ok_or("short fmt chunk")?;
                format = Some((tag, channels, rate, bits));
            }
            b"data" => data = Some(body),
            // `smpl`: the first loop's start and end, in frames, end inclusive.
            b"smpl" if le32(body, 28).unwrap_or(0) > 0 => {
                if let (Some(start), Some(end)) = (le32(body, 44), le32(body, 48)) {
                    if end >= start {
                        looped = Some((start as usize, (end - start + 1) as usize));
                    }
                }
            }
            _ => {}
        }
    }
    let (tag, channels, rate, bits) = format.ok_or("no fmt chunk")?;
    let data = data.ok_or("no data chunk")?;
    let pcm = match (tag, bits) {
        (1, 8) => mono(data, channels, 1, true, |b| (b[0] as f32 - 128.0) / 128.0),
        (1, 16) => mono(data, channels, 2, false, |b| {
            i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0
        }),
        (1, 24) => mono(data, channels, 3, false, |b| {
            i32::from_le_bytes([0, b[0], b[1], b[2]]) as f32 / 2147483648.0
        }),
        (1, 32) => mono(data, channels, 4, false, |b| {
            i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32 / 2147483648.0
        }),
        (3, 32) => mono(data, channels, 4, false, |b| {
            f32::from_le_bytes([b[0], b[1], b[2], b[3]])
        }),
        (3, 64) => mono(data, channels, 8, false, |b| {
            f64::from_le_bytes(b.try_into().unwrap()) as f32
        }),
        _ => Err(format!(
            "WAV format {tag} at {bits} bits is not PCM this reads"
        )),
    }?;
    Ok(Imported {
        sample: sample(pcm),
        name: None,
        rate,
        looped,
        format: "WAV",
    })
}

/// An IEEE 754 80-bit extended float, as AIFF gives its sample rate.
fn extended(b: &[u8]) -> f64 {
    let exponent = (u16::from_be_bytes([b[0], b[1]]) & 0x7FFF) as i32;
    let mantissa = u64::from_be_bytes(b[2..10].try_into().unwrap());
    if exponent == 0 && mantissa == 0 {
        return 0.0;
    }
    let sign = if b[0] & 0x80 != 0 { -1.0 } else { 1.0 };
    sign * mantissa as f64 * 2f64.powi(exponent - 16383 - 63)
}

fn aiff(bytes: &[u8], compressed: bool) -> Result<Imported, String> {
    let mut common = None;
    let mut sound = None;
    for (id, body) in chunks(bytes, true) {
        match id {
            b"COMM" if body.len() >= 18 => {
                let channels = i16::from_be_bytes([body[0], body[1]]).max(0) as usize;
                let bits = i16::from_be_bytes([body[6], body[7]]).max(0) as usize;
                let rate = extended(&body[8..18]).round() as u32;
                let kind = if compressed {
                    body.get(18..22).unwrap_or(b"NONE")
                } else {
                    b"NONE"
                };
                common = Some((channels, bits, rate, <[u8; 4]>::try_from(kind).unwrap()));
            }
            b"SSND" if body.len() >= 8 => {
                let offset = u32::from_be_bytes(body[0..4].try_into().unwrap()) as usize;
                sound = Some(body.get(8 + offset..).unwrap_or_default());
            }
            _ => {}
        }
    }
    let (channels, bits, rate, kind) = common.ok_or("no COMM chunk")?;
    let data = sound.ok_or("no SSND chunk")?;
    let width = bits.div_ceil(8);
    let little = match &kind {
        b"NONE" | b"twos" => false,
        b"sowt" => true,
        other => {
            return Err(format!(
                "AIFC compression {:?} is not one this reads",
                String::from_utf8_lossy(other)
            ))
        }
    };
    let pcm = mono(data, channels, width, width == 1, |b| {
        // Signed, most significant byte first (or last, for `sowt`), widened to 32 bits.
        let mut v = [0u8; 4];
        for (i, slot) in v.iter_mut().enumerate().take(b.len()) {
            *slot = if little { b[b.len() - 1 - i] } else { b[i] };
        }
        i32::from_be_bytes(v) as f32 / 2147483648.0
    })?;
    Ok(Imported {
        sample: sample(pcm),
        name: None,
        rate,
        looped: None,
        format: if compressed { "AIFC" } else { "AIFF" },
    })
}

/// IFF 8SVX, and 16SV, its 16-bit variant: `VHDR` then `BODY`, signed, big-endian. A sound with
/// several octaves keeps only its first, the one the rest are made from.
fn svx(bytes: &[u8], sixteen: bool) -> Result<Imported, String> {
    let mut header = None;
    let mut body = None;
    let mut name = None;
    for (id, chunk) in chunks(bytes, true) {
        match id {
            b"VHDR" if chunk.len() >= 16 => {
                let word = |at: usize| u32::from_be_bytes(chunk[at..at + 4].try_into().unwrap());
                header = Some((
                    word(0) as usize,
                    word(4) as usize,
                    u16::from_be_bytes([chunk[12], chunk[13]]) as u32,
                    chunk[15],
                ));
            }
            b"NAME" => {
                let text: String = chunk
                    .iter()
                    .take_while(|&&c| c != 0)
                    .map(|&c| c as char)
                    .collect();
                name = Some(text.trim().to_string()).filter(|n| !n.is_empty());
            }
            b"BODY" => body = Some(chunk),
            _ => {}
        }
    }
    let (one_shot, repeat, rate, compression) = header.ok_or("no VHDR chunk")?;
    if compression != 0 {
        return Err("compressed 8SVX (Fibonacci delta) is not supported".into());
    }
    let body = body.ok_or("no BODY chunk")?;
    let width = if sixteen { 2 } else { 1 };
    let frames = (body.len() / width).min(if one_shot + repeat > 0 {
        one_shot + repeat
    } else {
        usize::MAX
    });
    let body = &body[..frames * width];
    let pcm = if sixteen {
        SampleData::Pcm16(
            body.as_chunks::<2>()
                .0
                .iter()
                .map(|p| i16::from_be_bytes(*p))
                .collect(),
        )
    } else {
        SampleData::Pcm8(body.iter().map(|&b| b as i8).collect())
    };
    Ok(Imported {
        sample: sample(pcm),
        name,
        rate,
        looped: (repeat > 0).then_some((one_shot, repeat)),
        format: if sixteen { "IFF 16SV" } else { "IFF 8SVX" },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn riff(kind: &[u8; 4], chunks: &[(&[u8; 4], Vec<u8>)], big: bool) -> Vec<u8> {
        let mut body = kind.to_vec();
        for (id, data) in chunks {
            body.extend_from_slice(*id);
            let len = data.len() as u32;
            body.extend(if big {
                len.to_be_bytes()
            } else {
                len.to_le_bytes()
            });
            body.extend(data);
            if data.len() % 2 == 1 {
                body.push(0);
            }
        }
        let len = body.len() as u32;
        let mut out = if big {
            b"FORM".to_vec()
        } else {
            b"RIFF".to_vec()
        };
        out.extend(if big {
            len.to_be_bytes()
        } else {
            len.to_le_bytes()
        });
        out.extend(body);
        out
    }

    fn fmt(tag: u16, channels: u16, rate: u32, bits: u16) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend(tag.to_le_bytes());
        v.extend(channels.to_le_bytes());
        v.extend(rate.to_le_bytes());
        v.extend((rate * channels as u32 * bits as u32 / 8).to_le_bytes());
        v.extend((channels * bits / 8).to_le_bytes());
        v.extend(bits.to_le_bytes());
        v
    }

    fn pcm16(s: &Sample) -> &[i16] {
        match &s.data {
            SampleData::Pcm16(d) => d,
            other => panic!("expected 16-bit, got {other:?}"),
        }
    }

    #[test]
    fn a_stereo_24_bit_wav_is_mixed_to_16_bit_mono() {
        // Two frames: (0.5, -0.5) and (0.25, 0.25), as 24-bit.
        let s24 = |v: f32| {
            let i = (v * 8388608.0) as i32;
            i.to_le_bytes()[..3].to_vec()
        };
        let data = [s24(0.5), s24(-0.5), s24(0.25), s24(0.25)].concat();
        let file = riff(
            b"WAVE",
            &[(b"fmt ", fmt(1, 2, 48_000, 24)), (b"data", data)],
            false,
        );
        let got = read(&file).unwrap();
        assert_eq!(got.rate, 48_000);
        assert_eq!(pcm16(&got.sample), [0, 8192]);
    }

    #[test]
    fn an_8_bit_wav_stays_8_bit_and_its_loop_is_read() {
        let mut smpl = vec![0u8; 60];
        smpl[28..32].copy_from_slice(&1u32.to_le_bytes());
        smpl[44..48].copy_from_slice(&2u32.to_le_bytes());
        smpl[48..52].copy_from_slice(&5u32.to_le_bytes());
        let file = riff(
            b"WAVE",
            &[
                (b"fmt ", fmt(1, 1, 22_050, 8)),
                (b"data", vec![128, 255, 0, 128, 192, 64]),
                (b"smpl", smpl),
            ],
            false,
        );
        let got = read(&file).unwrap();
        assert_eq!(
            got.sample.data,
            SampleData::Pcm8(vec![0, 127, -128, 0, 64, -64])
        );
        assert_eq!(got.looped, Some((2, 4)));
    }

    #[test]
    fn a_float_wav_reads() {
        let data = [0.5f32, -1.0]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let file = riff(
            b"WAVE",
            &[(b"fmt ", fmt(3, 1, 44_100, 32)), (b"data", data)],
            false,
        );
        assert_eq!(pcm16(&read(&file).unwrap().sample), [16384, -32768]);
    }

    #[test]
    fn an_aiff_reads_with_its_extended_rate() {
        let mut comm = Vec::new();
        comm.extend(1i16.to_be_bytes());
        comm.extend(2u32.to_be_bytes());
        comm.extend(16i16.to_be_bytes());
        // 44100 as an 80-bit extended float.
        comm.extend([0x40, 0x0E, 0xAC, 0x44, 0, 0, 0, 0, 0, 0]);
        let mut ssnd = vec![0u8; 8];
        ssnd.extend(1000i16.to_be_bytes());
        ssnd.extend((-1000i16).to_be_bytes());
        let file = riff(b"AIFF", &[(b"COMM", comm), (b"SSND", ssnd)], true);
        let got = read(&file).unwrap();
        assert_eq!(got.rate, 44_100);
        assert_eq!(pcm16(&got.sample), [1000, -1000]);
    }

    #[test]
    fn an_8svx_reads_with_its_name_and_loop() {
        let mut vhdr = vec![0u8; 20];
        vhdr[0..4].copy_from_slice(&2u32.to_be_bytes());
        vhdr[4..8].copy_from_slice(&3u32.to_be_bytes());
        vhdr[12..14].copy_from_slice(&8363u16.to_be_bytes());
        vhdr[14] = 1;
        let file = riff(
            b"8SVX",
            &[
                (b"VHDR", vhdr),
                (b"NAME", b"bass\0".to_vec()),
                (b"BODY", vec![1, 2, 3, 4, 5, 6, 7]),
            ],
            true,
        );
        let got = read(&file).unwrap();
        assert_eq!(got.name.as_deref(), Some("bass"));
        assert_eq!(got.rate, 8363);
        assert_eq!(got.looped, Some((2, 3)));
        assert_eq!(
            got.sample.data,
            SampleData::Pcm8(vec![1, 2, 3, 4, 5]),
            "the first octave only"
        );
    }

    #[test]
    fn anything_else_is_raw_8_bit() {
        let got = read(&[0x00, 0x7F, 0x80]).unwrap();
        assert_eq!(got.format, "raw 8-bit");
        assert_eq!(got.sample.data, SampleData::Pcm8(vec![0, 127, -128]));
    }
}
