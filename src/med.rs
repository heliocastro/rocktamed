// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Reader for the files MED wrote before it had MMD: `MED2` (MED 1.12), `MED3` (2.00) and `MED4`
//! (2.10 to 3.x).
//!
//! The layouts are from published source, libxmp's `med2_load.c`, `med3_load.c` and `med4_load.c`
//! (MIT), and checked against its test modules, not against MED. Where it leaves a field of `MED4`
//! unnamed, the field is what `MMD0`, which came next, has at that place.

use crate::mmd::{Block, Format, Instrument, Module, Note, PlaySeq, Sample, NUM_INSTRUMENTS};
use crate::protracker::note_of;

const CUT: &str = "the file is cut short";
/// `flags`: the samples are in the file, volumes are hexadecimal, no slide on a line's first tick.
const ATTACHED: u8 = 0x08;
const HEX: u8 = 0x10;
const ST_SLIDE: u8 = 0x20;

type Result<T> = std::result::Result<T, String>;

/// What is left of the file.
#[derive(Clone, Copy)]
struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(len).ok_or(CUT)?;
        self.0 = rest;
        Ok(taken)
    }

    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_be_bytes([self.u8()?, self.u8()?]))
    }

    fn u32(&mut self) -> Result<u32> {
        Ok((self.u16()? as u32) << 16 | self.u16()? as u32)
    }

    /// A value for each bit set in a mask of 32, and zero for the others.
    fn masked<T: Default + Copy>(
        &mut self,
        mut read: impl FnMut(&mut Self) -> Result<T>,
    ) -> Result<[T; 32]> {
        let mask = self.u32()?;
        let mut out = [T::default(); 32];
        for (i, value) in out.iter_mut().enumerate() {
            if mask << i >> 31 != 0 {
                *value = read(self)?;
            }
        }
        Ok(out)
    }
}

/// A block's cells, packed in half-bytes from the high one.
struct Nibbles<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Nibbles<'_> {
    fn take(&mut self, count: usize) -> Result<u32> {
        let mut value = 0;
        for _ in 0..count {
            let byte = *self.bytes.get(self.at / 2).ok_or("a block is cut short")?;
            let nibble = if self.at.is_multiple_of(2) {
                byte >> 4
            } else {
                byte & 0x0F
            };
            self.at += 1;
            value = value << 4 | nibble as u32;
        }
        Ok(value)
    }

    /// `notes` and `commands` have a bit for each line that has any. Such a line has a bit for each
    /// track, in whole half-bytes, and then three half-bytes for each bit set.
    fn block(
        &mut self,
        tracks: usize,
        lines: usize,
        notes: &[u32],
        commands: &[u32],
    ) -> Result<Block> {
        if tracks > 64 {
            return Err(format!("a block of {tracks} tracks"));
        }
        let mut block = Block::new(tracks as u16, lines as u16);
        for line in 0..lines {
            let cells = &mut block.notes[line * tracks..][..tracks];
            for (masks, command) in [(notes, false), (commands, true)] {
                let mask = masks.get(line / 32).copied().unwrap_or(0);
                if mask << (line % 32) >> 31 == 0 {
                    continue;
                }
                let mut set = [false; 64];
                for four in set[..tracks].chunks_mut(4) {
                    let bits = self.take(1)?;
                    for (i, set) in four.iter_mut().enumerate() {
                        *set = bits >> (3 - i) & 1 != 0;
                    }
                }
                for (cell, _) in cells.iter_mut().zip(set).filter(|(_, set)| *set) {
                    let packed = self.take(3)?;
                    if command {
                        (cell.command, cell.data) = ((packed >> 8) as u8, packed as u8);
                    } else {
                        // As in MMD0, whose cell is the same three bytes.
                        let high = (packed >> 7 & 0x10) | (packed >> 5 & 0x20);
                        *cell = Note {
                            note: (packed >> 4) as u8 & 0x3F,
                            instrument: (high | (packed & 0x0F)) as u8,
                            ..*cell
                        };
                    }
                }
            }
        }
        Ok(block)
    }
}

fn text(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
    let text: String = bytes[..end].iter().map(|&b| b as char).collect();
    text.trim_end().to_string()
}

/// A song with empty slots, four tracks and nothing to play.
fn empty(version: u8) -> Module {
    let mut module = Module::empty(Format::Med(version));
    module.song.instruments = vec![
        Instrument {
            loop_len: 1,
            ..Instrument::default()
        };
        NUM_INSTRUMENTS
    ];
    module.instrument_names = vec![String::new(); NUM_INSTRUMENTS];
    module.samples = vec![None; NUM_INSTRUMENTS];
    module.song.num_tracks = 4;
    module.song.track_volumes = vec![64; 4];
    module.song.master_volume = 64;
    module.song.tempo2 = 6;
    module
}

fn order(module: &mut Module, blocks: &[u8]) {
    module.song.sequences = vec![PlaySeq {
        name: String::new(),
        blocks: blocks.iter().map(|b| *b as u16).collect(),
    }];
}

/// A loop in bytes, as the words a slot has it in.
fn set_loop(slot: &mut Instrument, start: u16, len: u16) {
    (slot.loop_start, slot.loop_len) = (start / 2, (len / 2).max(1));
}

/// Room for a block's tracks.
fn widen(module: &mut Module, tracks: usize) {
    let song = &mut module.song;
    song.num_tracks = song.num_tracks.max(tracks as u16);
    let tracks = song.track_volumes.len().max(tracks);
    song.track_volumes.resize(tracks, 64);
}

/// Say that the samples are not here, if the song uses any.
fn missing(module: &Module, warnings: &mut Vec<String>) {
    let names = module.instrument_names.iter().filter(|n| !n.is_empty());
    let names: Vec<&str> = names.map(String::as_str).collect();
    if !names.is_empty() {
        warnings.push(format!(
            "the song is without its samples, which were files of their own: {}",
            names.join(", ")
        ));
    }
}

/// Read a song that starts with `MED` and `version`, with what could not be kept.
pub fn read(data: &[u8], version: u8) -> Result<(Module, Vec<String>)> {
    let mut from = Bytes(data);
    from.take(4)?;
    let mut warnings = Vec::new();
    let module = match version {
        2 => med2(from, &mut warnings),
        3 => med3(from, &mut warnings),
        4 => med4(from, &mut warnings),
        _ => Err(format!("a MED module of an unknown kind (MED{version})")),
    }?;
    Ok((module, warnings))
}

/// The first of every table is for an instrument 0, which cannot be used.
fn med2(mut from: Bytes, warnings: &mut Vec<String>) -> Result<Module> {
    let mut module = empty(2);
    from.take(40)?;
    for name in &mut module.instrument_names[..31] {
        *name = text(from.take(40)?);
    }
    let volumes = from.take(32)?;
    let mut words = || (0..32).map(|_| from.u16()).collect::<Result<Vec<_>>>();
    let (starts, lengths) = (words()?, words()?);
    for (i, slot) in module.song.instruments[..31].iter_mut().enumerate() {
        slot.volume = volumes[i + 1].min(64);
        set_loop(slot, starts[i + 1], lengths[i + 1]);
    }
    let blocks = from.u16()?;
    let played = from.take(100)?;
    let length = from.u16()? as usize;
    order(&mut module, played.get(..length).ok_or(CUT)?);
    module.song.default_tempo = from.u16()?;
    let _flags = from.u16()?;
    let sliding = from.u16()?;
    module.song.flags = HEX | if sliding == 6 { 0 } else { ST_SLIDE };
    // Which lines the pointer jumps on, and the palette.
    from.take(4 + 16)?;
    let mut low = false;
    for _ in 0..blocks {
        from.take(4)?;
        let mut block = Block::new(4, 64);
        for cell in &mut block.notes {
            let (period, high, data) = (from.u16()?, from.u8()?, from.u8()?);
            if period != 0 {
                let note = note_of(period);
                low |= note < 1;
                cell.note = note.clamp(1, 63) as u8;
            }
            cell.instrument = high >> 4;
            (cell.command, cell.data) = match high & 0x0F {
                command @ (0..=4 | 0xC | 0xD | 0xF) => (command, data),
                0xE => (0x0D, data),
                _ => (0, 0),
            };
        }
        module.blocks.push(block);
    }
    if low {
        warnings.push("some notes are below C-1, and play at C-1".into());
    }
    missing(&module, warnings);
    Ok(module)
}

fn med3(mut from: Bytes, warnings: &mut Vec<String>) -> Result<Module> {
    let mut module = empty(3);
    for i in 0..32 {
        let len = from.0.iter().take(40).position(|b| *b == 0);
        let name = text(from.take(len.map_or(40, |n| n + 1))?);
        if i > 0 {
            module.instrument_names[i - 1] = name;
        }
    }
    let volumes = from.masked(Bytes::u8)?;
    let starts = from.masked(Bytes::u16)?;
    let lengths = from.masked(Bytes::u16)?;
    let blocks = from.u16()?;
    let length = from.u16()? as usize;
    order(&mut module, from.take(length)?);
    module.song.default_tempo = from.u16()?;
    module.song.play_transpose = from.u8()? as i8;
    let flags = from.u8()?;
    let sliding = from.u16()?;
    // Volumes are always in decimal here.
    module.song.flags = (flags & !(HEX | ST_SLIDE)) | if sliding == 6 { 0 } else { ST_SLIDE };
    from.take(4 + 16)?;
    let channels = from.masked(Bytes::u8)?;
    let programs = from.masked(Bytes::u8)?;
    for (i, slot) in module.song.instruments[..31].iter_mut().enumerate() {
        slot.volume = volumes[i + 1].min(64);
        slot.midi_channel = channels[i + 1];
        slot.midi_preset = programs[i + 1];
        set_loop(slot, starts[i + 1], lengths[i + 1]);
    }
    let mut dropped = false;
    for _ in 0..blocks {
        let tracks = from.u8()? as usize;
        let same = from.u8()?;
        let size = from.u16()? as usize;
        // For the lines from 0 and from 32: none, all, or a mask.
        let mut mask = |all: u8, none: u8| match same {
            _ if same & none != 0 => Ok(0),
            _ if same & all != 0 => Ok(!0),
            _ => from.u32(),
        };
        let notes = [mask(0x01, 0x10)?, mask(0x02, 0x20)?];
        let commands = [mask(0x04, 0x40)?, mask(0x08, 0x80)?];
        let bytes = from.take(size)?;
        let mut block = Nibbles { bytes, at: 0 }.block(tracks, 64, &notes, &commands)?;
        for cell in &mut block.notes {
            if !matches!(cell.command, 0..=4 | 0xC | 0xD | 0xF) {
                (cell.command, cell.data) = (0, 0);
                dropped = true;
            }
        }
        widen(&mut module, tracks);
        module.blocks.push(block);
    }
    if dropped {
        warnings.push("commands that MED 2.00 is not known to have were left out".into());
    }
    if flags & ATTACHED == 0 {
        missing(&module, warnings);
    } else {
        let mask = (from.u32()? as u64) << 32;
        samples(&mut from, mask, &mut module, warnings);
    }
    Ok(module)
}

fn med4(mut from: Bytes, warnings: &mut Vec<String>) -> Result<Module> {
    let mut module = empty(4);
    // A bit for each byte of the mask that is there, and in it one for each instrument from 1.
    let there = from.u8()?;
    let mut mask = 0u64;
    for byte in 0..8 {
        if there << byte & 0x80 != 0 {
            mask |= (from.u8()? as u64) << (56 - byte * 8);
        }
    }
    for i in (0..64).filter(|i| mask << i >> 63 != 0) {
        let absent = from.u8()?;
        let len = from.u8()? as usize;
        let name = text(from.take(len)?);
        // What is left out has the value most have. The order is that of an MMD0 slot.
        let start = if absent & 0x01 == 0 { from.u16()? } else { 0 };
        let len = if absent & 0x02 == 0 { from.u16()? } else { 0 };
        let midi_channel = if absent & 0x04 == 0 { from.u8()? } else { 0 };
        let midi_preset = if absent & 0x08 == 0 { from.u8()? } else { 0 };
        let volume = if absent & 0x30 == 0 { from.u8()? } else { 64 };
        let transpose = if absent & 0x40 == 0 { from.u8()? } else { 0 };
        if let Some(slot) = module.song.instruments.get_mut(i) {
            *slot = Instrument {
                loop_start: start,
                loop_len: len.max(1),
                midi_channel,
                midi_preset,
                volume: volume.min(64),
                transpose: transpose as i8,
            };
            module.instrument_names[i] = name;
        }
    }
    let blocks = from.u16()?;
    let length = from.u16()? as usize;
    order(&mut module, from.take(length)?);
    let song = &mut module.song;
    song.default_tempo = from.u16()?;
    song.play_transpose = from.u8()? as i8;
    let flags = from.u8()?;
    song.flags = flags;
    song.flags2 = from.u8()?;
    song.tempo2 = from.u8()?;
    from.take(4 + 16)?;
    song.track_volumes = from.take(16)?.to_vec();
    song.master_volume = from.u8()?;
    for _ in 0..blocks {
        let size = from.u8()? as usize;
        let mut head = Bytes(from.take(size)?);
        let tracks = head.u8()? as usize;
        let lines = head.u8()? as usize + 1;
        let packed = head.u16()? as usize;
        // Half a byte for every 32 lines: all or none have a note, all or none a command.
        let same = head.take(lines.div_ceil(64))?;
        let (mut notes, mut commands) = (Vec::new(), Vec::new());
        for part in 0..lines.div_ceil(32) {
            let same = same[part / 2] << (part % 2 * 4);
            for (masks, all, none) in [(&mut notes, 0x80, 0x40), (&mut commands, 0x20, 0x10)] {
                masks.push(match same {
                    _ if same & all != 0 => !0,
                    _ if same & none != 0 => 0,
                    _ => head.u32()?,
                });
            }
        }
        let bytes = from.take(packed)?;
        let block = Nibbles { bytes, at: 0 }.block(tracks, lines, &notes, &commands)?;
        widen(&mut module, tracks);
        module.blocks.push(block);
    }
    if flags & ATTACHED == 0 {
        missing(&module, warnings);
    } else {
        // The bit of instrument 0 is set too, and nothing is there for it.
        let mask = ((from.u32()? as u64) << 32 | from.u32()? as u64) & !(1 << 63);
        samples(&mut from, mask, &mut module, warnings);
    }
    let mut version = 2;
    while let (Ok(id), Ok(size)) = (from.take(4), from.u32()) {
        let Ok(chunk) = from.take(size as usize) else {
            break;
        };
        match id {
            b"MEDV" => version = chunk.get(2).copied().unwrap_or(version),
            b"ANNO" => module.annotation = Some(text(chunk)).filter(|t| !t.is_empty()),
            b"HLDC" if chunk.iter().any(|b| *b != 0) => {
                warnings.push("the instruments' hold and decay were left out".into());
            }
            _ => {}
        }
    }
    // Before 3.00 there was no such setting, and what is there is something else.
    if version < 3 {
        module.song.flags2 = 0;
        module.song.tempo2 = if flags & ST_SLIDE == 0 { 6 } else { 5 };
    }
    Ok(module)
}

/// The samples whose bits are set in `mask`, from instrument 0. A damaged one is left out.
fn samples(from: &mut Bytes, mask: u64, module: &mut Module, warnings: &mut Vec<String>) {
    for i in (0..64).filter(|i| mask << i >> 63 != 0) {
        let whole = from.0;
        let body = (|| {
            let len = from.u32()? as usize;
            let kind = from.u16()? as i16;
            from.take(len).map(|body| (kind, body))
        })();
        let read = match body {
            Ok((_, [])) => continue,
            Ok((kind @ (-1 | -2), body)) => synth(body, kind),
            Ok((_, body)) => Sample::whole(&whole[..6 + body.len()]),
            Err(_) => None,
        };
        if read.is_none() {
            warnings.push(format!("instrument {i:02X} is damaged and was left out"));
        }
        if i > 0 {
            module.samples[i - 1] = read;
        }
    }
}

/// A synthetic instrument, laid out as MMD has it: there both tables are always 128 bytes, and here
/// as long as they say. Its own header, `MSH` and a zero, is in the place of MMD's length.
fn synth(body: &[u8], kind: i16) -> Option<Sample> {
    const TABLE: usize = 128;
    let mut from = Bytes(body);
    let head = from.take(22).ok()?;
    let word = |at: usize| u16::from_be_bytes([head[at], head[at + 1]]) as usize;
    let (volumes, waves, forms) = (word(14), word(16), word(20));
    if !head.starts_with(b"MSH\0") || volumes > TABLE || waves > TABLE || forms > 64 {
        return None;
    }
    let mut out = head.to_vec();
    for len in [volumes, waves] {
        let end = out.len() + TABLE;
        out.extend(from.take(len).ok()?);
        out.resize(end, 0);
    }
    let first = out.len() + forms * 4;
    let mut data: Vec<u8> = Vec::new();
    for form in 0..forms {
        let wave = body.get(from.u32().ok()? as usize..)?;
        let mut size = Bytes(wave);
        // A hybrid's first is a sample, with a header of its own.
        let len = match (kind, form) {
            (-2, 0) => 6 + size.u32().ok()? as usize,
            _ => 2 + size.u16().ok()? as usize * 2,
        };
        out.extend(((first + data.len()) as u32).to_be_bytes());
        data.extend(wave.get(..len)?);
    }
    out.extend(data);
    let len = out.len() as u32 - 6;
    out[..4].copy_from_slice(&len.to_be_bytes());
    out[4..6].copy_from_slice(&kind.to_be_bytes());
    Sample::whole(&out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mmd::SampleData;

    fn note(note: u8, instrument: u8, command: u8, data: u8) -> Note {
        Note {
            note,
            instrument,
            command,
            data,
        }
    }

    #[test]
    fn a_med2_song_is_read_and_says_what_it_is_without() {
        let mut f = b"MED\x02".to_vec();
        f.resize(4 + 32 * 40, 0);
        f[44..48].copy_from_slice(b"bass");
        f.extend([64; 32]);
        f.extend([0; 64]);
        f.extend([0; 64]);
        f[1284 + 32 + 2 + 1] = 100; // instrument 1 loops from byte 100
        f[1284 + 96 + 2 + 1] = 50;
        f.extend([0, 1]);
        f.extend([0; 100]);
        f.extend([0, 2, 0, 33, 0, 0, 0, 6]);
        f.extend([0; 20]);
        f.extend([0; 4]);
        let cells = f.len();
        f.resize(cells + 64 * 16, 0);
        f[cells..cells + 4].copy_from_slice(&[0x01, 0xAC, 0x1E, 0x03]);
        let (module, warnings) = read(&f, 2).unwrap();
        assert!(warnings[0].ends_with("files of their own: bass"));
        assert_eq!(module.blocks[0].note(0, 0), Some(note(13, 1, 0x0D, 3)));
        assert_eq!(module.song.sequences[0].blocks, [0, 0]);
        let slot = module.song.instruments[0];
        assert_eq!((slot.loop_start, slot.loop_len), (50, 25));
        assert_eq!((module.song.default_tempo, module.song.flags), (33, HEX));
    }

    #[test]
    fn a_med3_module_is_read_with_its_sample() {
        let mut f = b"MED\x03\0lead\0".to_vec();
        f.extend([0; 30]);
        f.extend([0x40, 0, 0, 0, 48]); // volumes: instrument 1's
        f.extend([0; 8]);
        f.extend([0, 1, 0, 1, 0]); // one block, played once
        f.extend([0, 33, 0xFF, ATTACHED, 0, 5]);
        f.extend([0; 20]);
        f.extend([0; 8]);
        // Notes on the first line, commands on the last, both masks for the other halves empty.
        f.extend([4, 0x20 | 0x40, 0, 5, 0x80, 0, 0, 0, 0, 0, 0, 1]);
        f.extend([0x80, 0xD1, 0x4C, 0x32, 0x00]);
        f.extend([0x40, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0x7F, 0x81]);
        let (module, warnings) = read(&f, 3).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(module.instrument_names[0], "lead");
        assert_eq!(module.song.instruments[0].volume, 48);
        assert_eq!(module.song.play_transpose, -1);
        assert_eq!(module.song.flags, ATTACHED | ST_SLIDE);
        let block = &module.blocks[0];
        assert_eq!(block.note(0, 0), Some(note(13, 1, 0, 0)));
        assert_eq!(block.note(63, 1), Some(note(0, 0, 0xC, 0x32)));
        let sample = module.samples[0].as_ref().unwrap();
        assert_eq!(sample.data, SampleData::Pcm8(vec![127, -127]));
    }

    /// Two instruments, the second a synthetic one, and a block of 33 lines and 5 tracks.
    fn med4() -> Vec<u8> {
        let mut f = b"MED\x04\x80\xC0".to_vec();
        f.extend(b"\x6F\x01a");
        f.extend(b"\x00\x01b\0\x01\0\x02\x03\x04\x20\xF4");
        f.extend([0, 1, 0, 1, 0]);
        f.extend([0, 33, 0, ATTACHED, 0, 8]);
        f.extend([0; 20]);
        f.extend([64; 17]);
        // Every note there is on line 32, on track 4 and in instrument 33.
        f.extend([9, 5, 32, 0, 3, 0x51, 0x80, 0, 0, 0]);
        f.extend([0x08, 0x4D, 0x10]);
        f.extend([0xE0, 0, 0, 0, 0, 0, 0, 0]);
        f.extend([0, 0, 0, 2, 0, 0, 1, 2]);
        let mut synth = b"MSH\0\xFF\xFF\0\0\0\0\0\0\0\0\0\x02\0\x01\x05\x06\0\x01".to_vec();
        synth.extend([0x40, 0xFF, 0xFE]);
        synth.extend([0, 0, 0, 29, 0, 1, 0x11, 0x22]);
        f.extend((synth.len() as u32).to_be_bytes());
        f.extend([0xFF, 0xFF]);
        f.extend(synth);
        f.extend(b"MEDV\0\0\0\x04\0\0\x03\0ANNO\0\0\0\x03hi\0");
        f
    }

    #[test]
    fn a_med4_module_is_read_whole() {
        let (module, warnings) = read(&med4(), 4).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        let block = &module.blocks[0];
        assert_eq!((block.tracks, block.lines), (5, 33));
        assert_eq!(block.note(32, 4), Some(note(13, 33, 0, 0)));
        let used = block.notes.iter().filter(|n| !n.is_empty());
        assert_eq!(used.count(), 1);
        let slots = &module.song.instruments;
        assert_eq!((slots[0].volume, slots[0].loop_len), (64, 1));
        assert_eq!((slots[1].loop_start, slots[1].loop_len), (1, 2));
        assert_eq!((slots[1].midi_channel, slots[1].midi_preset), (3, 4));
        assert_eq!((slots[1].volume, slots[1].transpose), (32, -12));
        assert_eq!(module.song.tempo2, 8, "from version 3.00 on");
        assert_eq!(module.annotation.as_deref(), Some("hi"));
        let Some(SampleData::Synth(body)) = module.samples[1].as_ref().map(|s| &s.data) else {
            panic!("no synthetic instrument");
        };
        // As MMD has it, six bytes in: tables of 128 bytes, then where the waveform is.
        assert_eq!(body[16..20], [0x40, 0xFF, 0, 0]);
        assert_eq!(body[16 + 128], 0xFE);
        assert_eq!(body[272..], [0, 0, 1, 0x1A, 0, 1, 0x11, 0x22]);
    }

    /// Cut anywhere, or with any byte spoilt, a file is read or refused, never a panic.
    #[test]
    fn a_damaged_file_does_no_harm() {
        let whole = med4();
        for i in 0..whole.len() {
            let _ = read(&whole[..i], 4);
            for bits in [0xFF, 0x80, 0x01] {
                let mut bad = whole.clone();
                bad[i] ^= bits;
                for version in 2..=4 {
                    let _ = read(&bad, version);
                }
            }
        }
    }
}
