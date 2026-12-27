// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Reader for MOD songs: ProTracker's and NoiseTracker's, their relatives with more channels, and
//! the fifteen-instrument ones of the first Soundtrackers.
//!
//! The layout and the effects are from their published descriptions, not from anything of
//! OctaMED's. A MOD becomes an ordinary module, each effect the MED command that does the same, so
//! the player needs to know nothing about it.

use crate::mmd::{
    Block, Format, Instrument, InstrumentExt, Module, PlaySeq, Sample, SampleData, NUM_INSTRUMENTS,
};

const LINES: usize = 64;
/// The period of note 1, C-1.
const C1: f64 = 856.0;

/// Channels, and whether a pattern is two of four channels side by side, from the four letters at
/// 1080.
fn channels(magic: &[u8; 4]) -> Option<(usize, bool)> {
    let digit = |b: u8| b.is_ascii_digit().then(|| (b - b'0') as usize);
    let count = match magic {
        b"M.K." | b"M!K!" | b"M&K!" | b"N.T." | b"FLT4" => 4,
        b"FLT8" => return Some((8, true)),
        b"CD81" | b"OKTA" | b"OCTA" => 8,
        [n, b'C', b'H', b'N'] => digit(*n)?,
        [a, b, b'C', b'H' | b'N'] => digit(*a)? * 10 + digit(*b)?,
        _ => return None,
    };
    (1..=64).contains(&count).then_some((count, false))
}

struct Header {
    samples: usize,
    channels: usize,
    paired: bool,
    /// Where the length of the song is, with the restart byte and the order after it.
    order: usize,
    patterns: usize,
}

/// `None` when these bytes are not a MOD.
fn header(data: &[u8]) -> Option<Header> {
    if let Some((channels, paired)) = data
        .get(1080..1084)
        .and_then(|m| self::channels(m.try_into().ok()?))
    {
        return Some(Header {
            samples: 31,
            channels,
            paired,
            order: 950,
            patterns: 1084,
        });
    }
    // The first Soundtrackers wrote no letters, so everything that can be checked is: a sample's
    // volume and finetune, the order, and that the file is as long as it says.
    data.get(..600)?;
    if !data[..20].iter().all(|b| *b == 0 || (32..127).contains(b))
        || !(1..=128).contains(&data[470])
    {
        return None;
    }
    let mut length = 0;
    for s in data[20..470].as_chunks::<30>().0 {
        if s[24] != 0 || s[25] > 64 {
            return None;
        }
        length += u16::from_be_bytes([s[22], s[23]]) as usize * 2;
    }
    let last = *data[472..600].iter().max()? as usize;
    let end = 600 + (last + 1) * LINES * 16 + length;
    (last < 64 && length > 0 && data.len().abs_diff(end) <= 256).then_some(Header {
        samples: 15,
        channels: 4,
        paired: false,
        order: 470,
        patterns: 600,
    })
}

fn text(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
    let text: String = bytes[..end].iter().map(|&b| b as char).collect();
    text.trim_end().to_string()
}

/// The note a period is nearest to, counted from C-1.
pub(crate) fn note_of(period: u16) -> i32 {
    1 + (12.0 * (C1 / period as f64).log2()).round() as i32
}

/// The MED command and argument for an effect, `None` for one that does nothing there.
fn command(effect: u8, arg: u8) -> Option<(u8, u8)> {
    let (high, low) = (arg >> 4, arg & 0x0F);
    Some(match effect {
        0x0 if arg == 0 => return None,
        // Arpeggio, slides, portamento, and those with a volume slide are the same numbers.
        0x0..=0x3 | 0x5..=0x7 => (effect, arg),
        0x4 => (0x14, arg),
        // 0 to 255 across, to -16 to 16.
        0x8 => (0x2E, ((arg as i32 * 32 + 127) / 255 - 16) as i8 as u8),
        0x9 => (0x19, arg),
        0xA => (0x0D, arg),
        0xB => (0x0B, arg),
        0xC => (0x0C, arg.min(64)),
        // The line is written in decimal.
        0xD => match high * 10 + low {
            line if (line as usize) < LINES => (0x1D, line),
            _ => (0x1D, 0),
        },
        0xE => match high {
            0x0 => (0x0F, if low & 1 == 0 { 0xF9 } else { 0xF8 }),
            0x1 => (0x11, low),
            0x2 => (0x12, low),
            0x5 => (0x15, if low < 8 { low } else { low | 0xF0 }),
            0x6 => (0x16, low),
            0x8 => (0x2E, ((low as i32 * 32 + 7) / 15 - 16) as i8 as u8),
            // Nothing to retrigger or wait for, where MED's would drop the note.
            0x9 | 0xD if low == 0 => return None,
            0x9 => (0x1F, low),
            0xA => (0x1A, low),
            0xB => (0x1B, low),
            0xC => (0x18, low),
            0xD => (0x1F, low << 4),
            0xE => (0x1E, low),
            // Glissando, waveforms and the inverted loop have no command.
            _ => return None,
        },
        _ if arg == 0 => return None,
        _ if arg < 0x20 => (0x09, arg),
        // From 0xF1 a tempo would be one of MED's own.
        _ => (0x0F, arg.min(0xF0)),
    })
}

/// Read a MOD, with what could not be kept; `None` when it is not one.
pub fn read(data: &[u8]) -> Option<(Module, Vec<String>)> {
    let head = header(data)?;
    let mut warnings = Vec::new();
    let mut module = Module::empty(Format::Mod);
    module.name = Some(text(&data[..20])).filter(|n| !n.is_empty());

    let length = (data[head.order] as usize).clamp(1, 128);
    let order = &data[head.order + 2..head.order + 130];
    let halves = 1 + head.paired as usize;
    let blocks: Vec<u16> = order.iter().map(|&b| b as u16 / halves as u16).collect();
    // The whole table counts, not only the part that plays: the samples follow the last of them.
    let count = *blocks.iter().max()? as usize + 1;

    let width = head.channels / halves;
    let size = LINES * width * 4;
    let mut low = false;
    for p in 0..count {
        let mut block = Block::new(head.channels as u16, LINES as u16);
        for (i, cell) in block.notes.iter_mut().enumerate() {
            let (line, track) = (i / head.channels, i % head.channels);
            let half = track / width;
            let at =
                head.patterns + (p * halves + half) * size + (line * width + track % width) * 4;
            // A pattern cut off by the end of the file is empty from there.
            let Some(&[a, b, c, d]) = data.get(at..at + 4).and_then(|c| c.first_chunk::<4>())
            else {
                continue;
            };
            let period = u16::from_be_bytes([a & 0x0F, b]);
            if period != 0 {
                let n = note_of(period);
                low |= n < 1;
                cell.note = n.clamp(1, 63) as u8;
            }
            cell.instrument = ((a & 0xF0) | c >> 4).min(NUM_INSTRUMENTS as u8);
            (cell.command, cell.data) = command(c & 0x0F, d).unwrap_or_default();
        }
        module.blocks.push(block);
    }
    if low {
        warnings.push("some notes are below C-1, and play at C-1".into());
    }

    let song = &mut module.song;
    song.sequences.push(PlaySeq {
        name: String::new(),
        blocks: blocks[..length].to_vec(),
    });
    song.num_tracks = head.channels as u16;
    song.track_volumes = vec![64; head.channels];
    song.track_pans = vec![0; head.channels];
    song.master_volume = 64;
    // 125 beats a minute, four lines to the beat, six ticks to the line: fifty ticks a second.
    song.default_tempo = 125;
    song.flags2 = 0x20 | 3;
    song.tempo2 = 6;
    // Volumes in hexadecimal, and no slide on the first tick.
    song.flags = 0x10 | 0x20;
    (song.mix_channels, song.mix_volume, song.flags3) = (4, 100, 3);

    let mut at = head.patterns + count * halves * size;
    song.instruments = vec![
        Instrument {
            loop_len: 1,
            volume: 64,
            ..Instrument::default()
        };
        NUM_INSTRUMENTS
    ];
    module.instrument_ext = vec![InstrumentExt::default(); NUM_INSTRUMENTS];
    module.instrument_names = vec![String::new(); NUM_INSTRUMENTS];
    module.samples = vec![None; NUM_INSTRUMENTS];
    let mut cut = false;
    for (slot, s) in data[20..]
        .as_chunks::<30>()
        .0
        .iter()
        .take(head.samples)
        .enumerate()
    {
        let word = |at: usize| u16::from_be_bytes([s[at], s[at + 1]]);
        module.instrument_names[slot] = text(&s[..22]);
        let bytes = word(22) as usize * 2;
        // The fifteen-instrument ones count the loop's start in bytes, not in words.
        let start = word(26) / if head.samples == 15 { 2 } else { 1 };
        module.song.instruments[slot] = Instrument {
            loop_start: start,
            loop_len: word(28).max(1),
            volume: s[25].min(64),
            ..Instrument::default()
        };
        // The low nibble, signed.
        module.instrument_ext[slot].finetune = (s[24] << 4) as i8 >> 4;
        // One word is what an empty slot has.
        if bytes > 2 {
            let from = at.min(data.len());
            let pcm = &data[from..(at + bytes).min(data.len())];
            cut |= pcm.len() < bytes;
            if !pcm.is_empty() {
                module.samples[slot] = Some(Sample {
                    raw_type: 0,
                    stereo: false,
                    data: SampleData::Pcm8(pcm.iter().map(|&b| b as i8).collect()),
                    right: None,
                });
                // Some songs' loops run a little past the sample, and the player drops those.
                let words = (pcm.len() / 2) as u16;
                let header = &mut module.song.instruments[slot];
                if header.loop_len > 1 && header.loop_start < words {
                    header.loop_len = header.loop_len.min(words - header.loop_start);
                }
            }
        }
        at += bytes;
    }
    if cut {
        warnings.push("the file is cut short: some samples are missing or incomplete".into());
    }
    Some((module, warnings))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mmd::Note;
    use crate::replay::Player;

    /// A MOD of one pattern: `cells` as (line, track, period, sample, effect, argument), and one
    /// looped square wave of 32 bytes.
    fn song(magic: &[u8; 4], tracks: usize, cells: &[(usize, usize, u16, u8, u8, u8)]) -> Vec<u8> {
        let mut f = vec![0u8; 1084 + LINES * tracks * 4];
        f[..4].copy_from_slice(b"test");
        f[20..26].copy_from_slice(b"square");
        f[42..44].copy_from_slice(&16u16.to_be_bytes());
        f[44] = 0x0F;
        f[45] = 48;
        f[48..50].copy_from_slice(&16u16.to_be_bytes());
        f[950] = 1;
        f[1080..1084].copy_from_slice(magic);
        for &(line, track, period, sample, effect, arg) in cells {
            let at = 1084 + (line * tracks + track) * 4;
            let [high, low] = period.to_be_bytes();
            f[at..at + 4].copy_from_slice(&[sample & 0xF0 | high, low, sample << 4 | effect, arg]);
        }
        f.extend([0x7F; 16]);
        f.extend([0x81; 16]);
        f
    }

    #[test]
    fn a_mod_is_read_whole() {
        let cells = [(0, 0, 428, 1, 0xC, 0x20), (3, 5, 113, 17, 0xF, 0x7D)];
        let (module, warnings) = read(&song(b"6CHN", 6, &cells)).expect("a MOD");
        assert!(warnings.is_empty());
        assert_eq!(module.name.as_deref(), Some("test"));
        assert_eq!(module.instrument_names[0], "square");
        assert_eq!(module.song.num_tracks, 6);
        assert_eq!(module.song.instruments[0].volume, 48);
        assert_eq!(module.instrument_ext[0].finetune, -1);
        assert_eq!(
            module.blocks[0].note(0, 0),
            Some(Note {
                note: 13,
                instrument: 1,
                command: 0x0C,
                data: 0x20
            }),
            "period 428 is C-2"
        );
        assert_eq!(
            module.blocks[0].note(3, 5),
            Some(Note {
                note: 36,
                instrument: 17,
                command: 0x0F,
                data: 0x7D
            }),
            "period 113 is B-3, and the sample's high bits come from the first byte"
        );
        let Some(Sample {
            data: SampleData::Pcm8(pcm),
            ..
        }) = &module.samples[0]
        else {
            panic!("no sample");
        };
        assert_eq!((pcm.len(), pcm[0], pcm[31]), (32, 127, -127));
    }

    /// Fifty ticks a second and six to a line, until the song changes them.
    #[test]
    fn a_mod_keeps_its_time() {
        let lines = |cells: &[(usize, usize, u16, u8, u8, u8)]| {
            let (module, _) = read(&song(b"M.K.", 4, cells)).unwrap();
            let mut player = Player::new(module, 48_000);
            // Just short of a second; the playhead is already on the tick that comes next.
            player.render(&mut vec![0.0; 2 * 46_560]);
            player.playhead().line
        };
        assert_eq!(lines(&[]), 8, "125 bpm: 8.33 lines a second");
        assert_eq!(lines(&[(0, 0, 0, 0, 0xF, 3)]), 16, "speed 3 is twice that");
        assert_eq!(
            lines(&[(0, 0, 0, 0, 0xF, 0xFA)]),
            15,
            "240 bpm, the most MED has"
        );
    }

    #[test]
    fn a_mod_is_heard_at_its_pitch() {
        let (module, _) = read(&song(b"M.K.", 4, &[(0, 0, 428, 1, 0, 0)])).unwrap();
        let mut player = Player::new(module, 48_000);
        let mut out = vec![0.0; 2 * 4_800];
        player.render(&mut out);
        let left: Vec<f32> = out.iter().step_by(2).copied().collect();
        let rises = left
            .windows(2)
            .filter(|w| w[0] <= 0.0 && w[1] > 0.0)
            .count();
        // Paula's clock over the period of C-2, over the 32 bytes of the wave: 259 Hz.
        assert!(
            (24..=28).contains(&rises),
            "{rises} periods in a tenth of a second"
        );
    }

    #[test]
    fn effects_become_commands() {
        assert_eq!(command(0x0, 0), None);
        assert_eq!(command(0x4, 0x82), Some((0x14, 0x82)));
        assert_eq!(
            command(0xC, 0x7F),
            Some((0x0C, 64)),
            "over the top is the top"
        );
        assert_eq!(command(0xD, 0x32), Some((0x1D, 32)), "a decimal line");
        assert_eq!(command(0xE, 0x5F), Some((0x15, 0xFF)), "finetune -1");
        assert_eq!(command(0xE, 0xD3), Some((0x1F, 0x30)));
        assert_eq!(command(0xE, 0xD0), None, "MED's would drop the note");
        assert_eq!(command(0x8, 0x00), Some((0x2E, -16i8 as u8)));
        assert_eq!(command(0x8, 0x80), Some((0x2E, 0)));
        assert_eq!(command(0x8, 0xFF), Some((0x2E, 16)));
        assert_eq!(command(0xF, 0x1F), Some((0x09, 0x1F)));
        assert_eq!(command(0xF, 0x00), None);
    }

    #[test]
    fn eight_channels_can_be_two_patterns_of_four() {
        // The second pattern's first track is the fifth channel.
        let mut f = song(b"FLT8", 8, &[]);
        f[1084 + LINES * 16..][..4].copy_from_slice(&[0x01, 0xAC, 0x10, 0]);
        let (module, _) = read(&f).unwrap();
        assert_eq!(module.blocks.len(), 1);
        assert_eq!(module.blocks[0].note(0, 4).unwrap().note, 13);
    }

    #[test]
    fn a_soundtracker_song_of_fifteen_is_known_by_its_shape() {
        let new = song(b"M.K.", 4, &[(0, 0, 428, 1, 0, 0)]);
        let mut old = [&new[..470], &new[950..1080], &new[1084..]].concat();
        old[44] = 0;
        let (module, _) = read(&old).expect("a MOD of fifteen instruments");
        assert_eq!(module.blocks[0].note(0, 0).unwrap().note, 13);
        assert!(module.samples[0].is_some());
        old[45] = 65;
        assert!(read(&old).is_none(), "a volume no sample has");
    }

    #[test]
    fn what_is_cut_short_or_is_not_a_mod_does_no_harm() {
        let whole = song(b"M.K.", 4, &[(0, 0, 428, 1, 0, 0)]);
        for len in 0..whole.len() {
            if let Some((_, warnings)) = read(&whole[..len]) {
                assert!(!warnings.is_empty(), "cut at {len} without a word");
            }
        }
        assert!(read(&[0; 4096]).is_none());
        assert!(read(b"RIFF").is_none());
    }
}
