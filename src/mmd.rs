// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Reader for MED / OctaMED module files (`MMD0`, `MMD1`, `MMD2`, `MMD3`).
//!
//! Everything is big-endian, and every "pointer" in the on-disk structures is a byte offset from
//! the start of the file. A zero offset means "absent".
//!
//! Field layouts come from the published MMD documentation, not from disassembly of the shipped
//! replay code; see `docs/02-mmd-format.md`. Phase 2 revalidates every field the replay actually
//! reads.

use std::fmt;

/// Number of instrument slots in the song header. Fixed by the format.
pub const NUM_INSTRUMENTS: usize = 63;

const SONG_STRUCT_LEN: usize = 788;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    /// Packed 3-byte notes, single play sequence of byte-sized block numbers.
    Mmd0,
    /// 4-byte notes, otherwise as `Mmd0`.
    Mmd1,
    /// Multiple named play sequences, sections, per-track volume and panning.
    Mmd2,
    /// As `Mmd2`; tempo is interpreted differently by the replay.
    Mmd3,
}

impl Format {
    fn from_magic(m: &[u8]) -> Option<Self> {
        match m {
            b"MMD0" => Some(Format::Mmd0),
            b"MMD1" => Some(Format::Mmd1),
            b"MMD2" => Some(Format::Mmd2),
            b"MMD3" => Some(Format::Mmd3),
            _ => None,
        }
    }

    /// `MMD2`/`MMD3` replaced the fixed 256-byte play sequence with pointer tables.
    fn has_sections(self) -> bool {
        matches!(self, Format::Mmd2 | Format::Mmd3)
    }

    fn note_bytes(self) -> usize {
        match self {
            Format::Mmd0 => 3,
            _ => 4,
        }
    }
}

#[derive(Debug)]
pub enum Error {
    /// The first four bytes were not one of the known magics.
    BadMagic([u8; 4]),
    /// A structure claimed to live outside the file.
    Truncated { what: &'static str, offset: usize },
    /// A cell holds something the module's own format has no room for: an `MMD0` command above
    /// `0x0F`, say. Saving would have to change the format, which is not this function's job.
    Unwritable {
        block: usize,
        line: usize,
        track: usize,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::BadMagic(m) => write!(f, "not an MMD module: magic {m:02x?}"),
            Error::Truncated { what, offset } => {
                write!(f, "{what} at offset {offset:#x} runs past end of file")
            }
            Error::Unwritable { block, line, track } => write!(
                f,
                "block {block} line {line} track {track} does not fit this module's format"
            ),
        }
    }
}

impl std::error::Error for Error {}

type Result<T> = std::result::Result<T, Error>;

/// Bounds-checked big-endian reads over the whole file image.
struct Cursor<'a> {
    data: &'a [u8],
}

impl<'a> Cursor<'a> {
    fn bytes(&self, what: &'static str, at: usize, len: usize) -> Result<&'a [u8]> {
        self.data
            .get(at..at + len)
            .ok_or(Error::Truncated { what, offset: at })
    }

    fn u8(&self, what: &'static str, at: usize) -> Result<u8> {
        Ok(self.bytes(what, at, 1)?[0])
    }

    fn i8(&self, what: &'static str, at: usize) -> Result<i8> {
        Ok(self.u8(what, at)? as i8)
    }

    fn u16(&self, what: &'static str, at: usize) -> Result<u16> {
        let b = self.bytes(what, at, 2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }

    fn u32(&self, what: &'static str, at: usize) -> Result<u32> {
        let b = self.bytes(what, at, 4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    /// A file offset stored in the module. Zero means "not present".
    fn ptr(&self, what: &'static str, at: usize) -> Result<Option<usize>> {
        Ok(match self.u32(what, at)? {
            0 => None,
            v => Some(v as usize),
        })
    }

    /// NUL-terminated string of at most `max` bytes, decoded as Latin-1 (the Amiga's charset).
    fn latin1(&self, what: &'static str, at: usize, max: usize) -> Result<String> {
        let avail = self.data.len().saturating_sub(at).min(max);
        let raw = self.bytes(what, at, avail)?;
        let end = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
        Ok(raw[..end].iter().map(|&c| c as char).collect())
    }
}

/// Per-instrument playback settings, from the 8-byte `MMD0sample` entries in the song header.
///
/// These describe how the *instrument slot* behaves. The audio data lives in a separate
/// [`Sample`] reached through the sample pointer table.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Instrument {
    /// Loop start, in words (multiply by two for bytes) — Paula addressed samples in words.
    pub loop_start: u16,
    /// Loop length in words. A length of one word means "no loop".
    pub loop_len: u16,
    /// MIDI channel, 1-16, or 0 for a sampled instrument.
    pub midi_channel: u8,
    pub midi_preset: u8,
    /// Default volume, 0-64.
    pub volume: u8,
    /// Transpose in semitones applied to every note using this instrument.
    pub transpose: i8,
}

impl Instrument {
    fn parse(c: &Cursor, at: usize) -> Result<Self> {
        const W: &str = "instrument settings";
        Ok(Instrument {
            loop_start: c.u16(W, at)?,
            loop_len: c.u16(W, at + 2)?,
            midi_channel: c.u8(W, at + 4)?,
            midi_preset: c.u8(W, at + 5)?,
            volume: c.u8(W, at + 6)?,
            transpose: c.i8(W, at + 7)?,
        })
    }

    pub fn is_midi(self) -> bool {
        self.midi_channel != 0
    }
}

/// One play sequence: an ordered list of block numbers.
///
/// `MMD0`/`MMD1` have exactly one, unnamed. `MMD2`/`MMD3` have any number of named ones, which the
/// section table then orders.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlaySeq {
    pub name: String,
    pub blocks: Vec<u16>,
}

#[derive(Debug, Clone, Default)]
pub struct Song {
    pub instruments: Vec<Instrument>,
    pub sequences: Vec<PlaySeq>,
    /// `MMD2`/`MMD3` only: indices into `sequences`, in playing order.
    pub sections: Vec<u16>,
    /// Ticks per line for `MMD0`/`MMD1`; see `docs/02-mmd-format.md` for the `MMD3` reading.
    pub default_tempo: u16,
    /// Secondary tempo: how many ticks each line lasts.
    pub tempo2: u8,
    pub play_transpose: i8,
    pub flags: u8,
    pub flags2: u8,
    pub track_volumes: Vec<u8>,
    /// `MMD2`/`MMD3` only. Signed, negative is left.
    pub track_pans: Vec<i8>,
    pub master_volume: u8,
    pub num_tracks: u16,
}

/// One cell of a block: what the editor shows as a single line of a single track.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Note {
    /// 0 = no note, otherwise a note number.
    pub note: u8,
    /// 0 = keep the current instrument, otherwise a 1-based instrument slot.
    pub instrument: u8,
    pub command: u8,
    pub data: u8,
}

impl Note {
    pub fn is_empty(self) -> bool {
        self == Note::default()
    }
}

/// A pattern. `notes` is row-major: line 0's tracks first, then line 1's.
#[derive(Debug, Clone, Default)]
pub struct Block {
    pub name: String,
    pub tracks: u16,
    pub lines: u16,
    pub notes: Vec<Note>,
    /// Where this block's cells were read from, as an offset into [`Module::image`] and the
    /// number of bytes each cell occupies there. `None` for a block that did not come from a
    /// file, which is what [`Module::save`] skips.
    pub(crate) source: Option<(usize, usize)>,
}

impl Block {
    /// An empty block of the given size, not backed by any file.
    pub fn new(tracks: u16, lines: u16) -> Block {
        Block {
            tracks,
            lines,
            notes: vec![Note::default(); tracks as usize * lines as usize],
            ..Block::default()
        }
    }

    pub fn note(&self, line: usize, track: usize) -> Option<Note> {
        Some(*self.notes.get(self.index(line, track)?)?)
    }

    /// The same cell, to write into. The editor needs this; nothing else does.
    pub fn note_mut(&mut self, line: usize, track: usize) -> Option<&mut Note> {
        let at = self.index(line, track)?;
        self.notes.get_mut(at)
    }

    fn index(&self, line: usize, track: usize) -> Option<usize> {
        if track >= self.tracks as usize || line >= self.lines as usize {
            return None;
        }
        Some(line * self.tracks as usize + track)
    }
}

/// Audio payload of an instrument slot.
///
/// Synthetic and hybrid instruments are kept as raw bytes for now: they need the synth interpreter,
/// which is Phase 2 work, and decoding them here would be guessing.
// ponytail: raw passthrough for synth/hybrid/multi-octave; decode once Phase 2 pins the semantics.
#[derive(Debug, Clone)]
pub enum SampleData {
    /// Signed 8-bit PCM.
    Pcm8(Vec<i8>),
    /// Signed 16-bit PCM.
    Pcm16(Vec<i16>),
    /// Several octaves of 8-bit PCM concatenated, `octaves` of them.
    MultiOctave { octaves: u8, data: Vec<i8> },
    /// `type == -1`: a synthetic instrument (waveform and volume tables).
    Synth(Vec<u8>),
    /// `type == -2`: a sampled attack followed by a synthetic body.
    Hybrid(Vec<u8>),
}

#[derive(Debug, Clone)]
pub struct Sample {
    /// The raw `type` word from the instrument header, kept for Phase 2 cross-checking.
    pub raw_type: i16,
    pub stereo: bool,
    pub data: SampleData,
}

impl Sample {
    // Bits of the `type` word, for the non-negative (sampled) case.
    const T_16BIT: i16 = 0x10;
    const T_STEREO: i16 = 0x20;

    /// A synthetic instrument's `length` covers only its fixed part — the two 128-byte sequence
    /// tables, ending exactly where the waveform pointer array begins. The pointers and the
    /// waveform data follow it, outside the declared length, so the extent has to be worked out
    /// from the pointers themselves.
    fn synth_body(c: &Cursor, at: usize, length: usize) -> Result<Vec<u8>> {
        const W: &str = "synthetic instrument";
        const WFORMS: usize = 0x14;
        const WF_ARRAY: usize = 0x116;

        let wforms = c.u16(W, at + WFORMS)? as usize;
        let mut end = (WF_ARRAY - 6) + wforms * 4;
        for k in 0..wforms {
            // Each entry is an offset from the start of the instrument structure.
            let offset = c.u32(W, at + WF_ARRAY + k * 4)? as usize;
            let Some(start) = offset.checked_sub(6) else {
                continue;
            };
            let words = c.u16(W, at + offset)? as usize;
            end = end.max(start + 2 + words * 2);
        }
        // A slot that points into sample data reads as a synthetic instrument with nonsense
        // sizes; the bounds check below is what rejects it.
        Ok(c.bytes(W, at + 6, end.max(length))?.to_vec())
    }

    fn parse(c: &Cursor, at: usize) -> Result<Self> {
        const W: &str = "instrument header";
        let length = c.u32(W, at)? as usize;
        let raw_type = c.u16(W, at + 4)? as i16;
        let body = at + 6;

        let data = match raw_type {
            -1 => SampleData::Synth(Self::synth_body(c, at, length)?),
            -2 => SampleData::Hybrid(Self::synth_body(c, at, length)?),
            t if t & Self::T_16BIT != 0 => {
                let raw = c.bytes(W, body, length & !1)?;
                SampleData::Pcm16(
                    raw.as_chunks::<2>()
                        .0
                        .iter()
                        .map(|p| i16::from_be_bytes(*p))
                        .collect(),
                )
            }
            t => {
                let pcm: Vec<i8> = c.bytes(W, body, length)?.iter().map(|&b| b as i8).collect();
                // A positive type that is not a flag bit is an octave count.
                let octaves = (t & 0x0F) as u8;
                if octaves > 0 {
                    SampleData::MultiOctave { octaves, data: pcm }
                } else {
                    SampleData::Pcm8(pcm)
                }
            }
        };

        Ok(Sample {
            raw_type,
            stereo: raw_type > 0 && raw_type & Self::T_STEREO != 0,
            data,
        })
    }
}

#[derive(Debug, Clone)]
pub struct Module {
    pub format: Format,
    pub song: Song,
    pub blocks: Vec<Block>,
    /// Parallel to `song.instruments`; `None` for an empty slot or a MIDI-only instrument.
    pub samples: Vec<Option<Sample>>,
    pub name: Option<String>,
    pub annotation: Option<String>,
    /// The file exactly as it was read. Saving patches this rather than rebuilding it; see
    /// [`Module::save`].
    image: Vec<u8>,
}

impl Module {
    /// A module held only in memory: no file behind it, so [`Module::save`] has nothing to patch
    /// and leaves it alone. The editor uses this for a module that was never opened.
    pub fn empty(format: Format) -> Self {
        Module {
            format,
            song: Song::default(),
            blocks: Vec::new(),
            samples: Vec::new(),
            name: None,
            annotation: None,
            image: Vec::new(),
        }
    }

    /// Parse a whole module image.
    pub fn parse(data: &[u8]) -> Result<Self> {
        let c = Cursor { data };
        let magic = c.bytes("magic", 0, 4)?;
        let format = Format::from_magic(magic)
            .ok_or_else(|| Error::BadMagic(magic.try_into().expect("4 bytes")))?;

        // MMDx header. Only the fields we need; the rest is editor state.
        let song_at = c.u32("song pointer", 8)? as usize;
        let blockarr_at = c.ptr("block table pointer", 16)?;
        let smplarr_at = c.ptr("sample table pointer", 24)?;
        let expdata_at = c.ptr("expdata pointer", 32)?;

        let (song, num_blocks, num_samples) = Self::parse_song(&c, format, song_at)?;
        let blocks = Self::parse_blocks(&c, format, blockarr_at, num_blocks)?;
        let samples = Self::parse_samples(&c, smplarr_at, num_samples)?;
        let (name, annotation) = Self::parse_expdata(&c, expdata_at)?;

        Ok(Module {
            format,
            song,
            blocks,
            samples,
            name,
            annotation,
            image: data.to_vec(),
        })
    }

    /// Returns the song plus the two counts stored in it that the caller needs.
    fn parse_song(c: &Cursor, format: Format, at: usize) -> Result<(Song, u16, u8)> {
        const W: &str = "song header";
        // Guard the whole fixed-size struct once so the field reads below cannot straddle the end.
        c.bytes(W, at, SONG_STRUCT_LEN)?;

        let instruments = (0..NUM_INSTRUMENTS)
            .map(|i| Instrument::parse(c, at + i * 8))
            .collect::<Result<Vec<_>>>()?;

        let num_blocks = c.u16(W, at + 504)?;

        // Both layouts differ only in their middle: the last 24 bytes (tempo, transpose, flags,
        // track volumes, master volume, sample count) sit at the same place in each.
        let tail = at + 764;
        let mut song = Song {
            instruments,
            default_tempo: c.u16(W, tail)?,
            play_transpose: c.i8(W, tail + 2)?,
            flags: c.u8(W, tail + 3)?,
            flags2: c.u8(W, tail + 4)?,
            tempo2: c.u8(W, tail + 5)?,
            master_volume: c.u8(W, tail + 22)?,
            ..Song::default()
        };
        let num_samples = c.u8(W, tail + 23)?;

        if format.has_sections() {
            // MMD2song: pointer tables instead of the inline sequence.
            let num_sections = c.u16(W, at + 506)?;
            let playseqtable = c.ptr(W, at + 508)?;
            let sectiontable = c.ptr(W, at + 512)?;
            let trackvols = c.ptr(W, at + 516)?;
            song.num_tracks = c.u16(W, at + 520)?;
            let num_pseqs = c.u16(W, at + 522)?;
            let trackpans = c.ptr(W, at + 524)?;

            if let Some(t) = playseqtable {
                for i in 0..num_pseqs as usize {
                    match c.ptr("play sequence pointer", t + i * 4)? {
                        Some(p) => song.sequences.push(Self::parse_playseq(c, p)?),
                        None => song.sequences.push(PlaySeq::default()),
                    }
                }
            }
            if let Some(t) = sectiontable {
                for i in 0..num_sections as usize {
                    song.sections.push(c.u16("section table", t + i * 2)?);
                }
            }
            if let Some(t) = trackvols {
                song.track_volumes = c
                    .bytes("track volumes", t, song.num_tracks as usize)?
                    .to_vec();
            }
            if let Some(t) = trackpans {
                song.track_pans = c
                    .bytes("track panning", t, song.num_tracks as usize)?
                    .iter()
                    .map(|&b| b as i8)
                    .collect();
            }
        } else {
            // MMD0song: songlen entries of a fixed 256-byte array, and 16 track volumes.
            let song_len = c.u16(W, at + 506)? as usize;
            song.sequences.push(PlaySeq {
                name: String::new(),
                blocks: c
                    .bytes("play sequence", at + 508, song_len.min(256))?
                    .iter()
                    .map(|&b| b as u16)
                    .collect(),
            });
            song.track_volumes = c.bytes("track volumes", tail + 6, 16)?.to_vec();
            song.num_tracks = 16;
        }

        Ok((song, num_blocks, num_samples))
    }

    /// `MMD2`/`MMD3` `PlaySeq`: 32-byte name, 8 reserved bytes, u16 length, then u16 block numbers.
    fn parse_playseq(c: &Cursor, at: usize) -> Result<PlaySeq> {
        const W: &str = "play sequence";
        let name = c.latin1(W, at, 32)?;
        let len = c.u16(W, at + 40)? as usize;
        let blocks = (0..len)
            .map(|i| c.u16(W, at + 42 + i * 2))
            .collect::<Result<Vec<_>>>()?;
        Ok(PlaySeq { name, blocks })
    }

    fn parse_blocks(
        c: &Cursor,
        format: Format,
        table: Option<usize>,
        count: u16,
    ) -> Result<Vec<Block>> {
        let Some(table) = table else {
            return Ok(Vec::new());
        };
        (0..count as usize)
            .map(|i| match c.ptr("block pointer", table + i * 4)? {
                Some(p) => Self::parse_block(c, format, p),
                None => Ok(Block::default()),
            })
            .collect()
    }

    fn parse_block(c: &Cursor, format: Format, at: usize) -> Result<Block> {
        const W: &str = "block";
        // MMD0 stores the two counts as bytes, later formats as words, and the stored line count is
        // one less than the real one in both.
        let (tracks, lines, body, mut block) = match format {
            Format::Mmd0 => (
                c.u8(W, at)? as u16,
                c.u8(W, at + 1)? as u16 + 1,
                at + 2,
                Block::default(),
            ),
            _ => {
                let info = c.ptr(W, at + 4)?;
                let mut b = Block::default();
                if let Some(info) = info {
                    // MMD1BlockInfo: the block name is a pointer at +4, its length at +8.
                    if let Some(np) = c.ptr("block info", info + 4)? {
                        let nl = c.u32("block info", info + 8)? as usize;
                        b.name = c.latin1("block name", np, nl)?;
                    }
                }
                (c.u16(W, at)?, c.u16(W, at + 2)? + 1, at + 8, b)
            }
        };

        let stride = format.note_bytes();
        let cells = tracks as usize * lines as usize;
        let raw = c.bytes("block notes", body, cells * stride)?;

        block.tracks = tracks;
        block.lines = lines;
        block.notes = raw.chunks_exact(stride).map(decode_note).collect();
        block.source = Some((body, stride));
        Ok(block)
    }

    /// Instrument slots are bounds-checked individually: a slot whose header or body does not fit
    /// inside the file becomes absent, exactly as a null pointer does, rather than failing the
    /// whole module. Real modules in the wild carry slots that point outside themselves, and a
    /// reader that refuses the file over one bad slot cannot play the other sixty.
    fn parse_samples(c: &Cursor, table: Option<usize>, count: u8) -> Result<Vec<Option<Sample>>> {
        let Some(table) = table else {
            return Ok(Vec::new());
        };
        (0..count as usize)
            .map(|i| match c.ptr("sample pointer", table + i * 4)? {
                Some(p) => Ok(Sample::parse(c, p).ok()),
                None => Ok(None),
            })
            .collect()
    }

    /// The module as a file, with the edited cells patched into the image it was parsed from.
    ///
    /// This is not a *writer*: it cannot build a module that was not read from a file, and it
    /// cannot change anything whose size is stored somewhere else — block dimensions, the
    /// instrument list, the play sequence, names. What it can do is change notes without
    /// disturbing a single byte it does not own, which keeps everything this reader does not
    /// model — instrument extensions, the palette, the editor's own state — exactly as OctaMED
    /// left it.
    ///
    // ponytail: patch-in-place; a real serialiser is needed the day the editor can add a block.
    /// A cell is only rewritten when it differs from what is already in the image, so a module
    /// saved without edits is byte-for-byte the file that was opened.
    pub fn save(&self) -> Result<Vec<u8>> {
        let mut out = self.image.clone();
        for (b, block) in self.blocks.iter().enumerate() {
            let Some((body, stride)) = block.source else {
                continue;
            };
            for (i, note) in block.notes.iter().enumerate() {
                let at = body + i * stride;
                let old = out.get(at..at + stride).ok_or(Error::Truncated {
                    what: "block notes",
                    offset: at,
                })?;
                if decode_note(old) == *note {
                    continue;
                }
                let new = encode_note(*note, stride).ok_or(Error::Unwritable {
                    block: b,
                    line: i / block.tracks.max(1) as usize,
                    track: i % block.tracks.max(1) as usize,
                })?;
                out[at..at + stride].copy_from_slice(&new);
            }
        }
        Ok(out)
    }

    /// `MMD0exp`: the extension block that carries the song name and the annotation text.
    fn parse_expdata(c: &Cursor, at: Option<usize>) -> Result<(Option<String>, Option<String>)> {
        let Some(at) = at else {
            return Ok((None, None));
        };
        const W: &str = "expdata";
        let annotation = match c.ptr(W, at + 12)? {
            Some(p) => Some(c.latin1("annotation", p, c.u32(W, at + 16)? as usize)?),
            None => None,
        };
        let name = match c.ptr(W, at + 44)? {
            Some(p) => Some(c.latin1("song name", p, c.u32(W, at + 48)? as usize)?),
            None => None,
        };
        Ok((name, annotation))
    }
}

/// Repack one cell, or `None` when the format cannot hold it.
///
/// The inverse of [`decode_note`]. `MMD0`'s four-bit command is the only field narrow enough to
/// refuse anything a user can type; the rest of the range is unreachable from the editor, but the
/// check costs nothing and a silently truncated command is a changed song.
fn encode_note(note: Note, stride: usize) -> Option<Vec<u8>> {
    if note.instrument > 0x3F {
        return None;
    }
    if stride == 3 {
        if note.note > 0x3F || note.command > 0x0F {
            return None;
        }
        Some(vec![
            note.note | (note.instrument & 0x10) << 3 | (note.instrument & 0x20) << 1,
            (note.instrument & 0x0F) << 4 | note.command,
            note.data,
        ])
    } else {
        if note.note > 0x7F {
            return None;
        }
        Some(vec![note.note, note.instrument, note.command, note.data])
    }
}

/// Unpack one cell.
///
/// `MMD1` and later store the four fields in four plain bytes. `MMD0` squeezes note, a six-bit
/// instrument number and a four-bit command into three bytes: the instrument's top two bits are
/// stolen from the note byte, and its low four bits share a byte with the command.
fn decode_note(raw: &[u8]) -> Note {
    if raw.len() == 3 {
        Note {
            note: raw[0] & 0x3F,
            instrument: ((raw[0] & 0x80) >> 3) | ((raw[0] & 0x40) >> 1) | (raw[1] >> 4),
            command: raw[1] & 0x0F,
            data: raw[2],
        }
    } else {
        Note {
            note: raw[0] & 0x7F,
            instrument: raw[1] & 0x3F,
            command: raw[2],
            data: raw[3],
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Smallest believable MMD0: one 2-line, 2-track block, one 8-bit sample, one sequence entry.
    pub(crate) fn synthetic_mmd0() -> Vec<u8> {
        let song_at = 52usize;
        let block_at = song_at + SONG_STRUCT_LEN;
        let blocktab_at = block_at + 2 + 2 * 2 * 3;
        let sample_at = blocktab_at + 4;
        let smpltab_at = sample_at + 6 + 4;

        let mut f = vec![0u8; smpltab_at + 4];
        f[0..4].copy_from_slice(b"MMD0");
        f[8..12].copy_from_slice(&(song_at as u32).to_be_bytes());
        f[16..20].copy_from_slice(&(blocktab_at as u32).to_be_bytes());
        f[24..28].copy_from_slice(&(smpltab_at as u32).to_be_bytes());

        // Instrument slot 1: loop 4..8 words, volume 40, transpose -2.
        f[song_at..song_at + 8].copy_from_slice(&[0, 4, 0, 4, 0, 0, 40, 0xFE]);
        f[song_at + 504..song_at + 506].copy_from_slice(&1u16.to_be_bytes()); // numblocks
        f[song_at + 506..song_at + 508].copy_from_slice(&1u16.to_be_bytes()); // songlen
        f[song_at + 508] = 0; // playseq[0] = block 0
        let tail = song_at + 764;
        f[tail..tail + 2].copy_from_slice(&33u16.to_be_bytes()); // deftempo
        f[tail + 2] = 0xFF; // playtransp = -1
        f[tail + 5] = 6; // tempo2
        f[tail + 6] = 64; // trkvol[0]
        f[tail + 22] = 64; // mastervol
        f[tail + 23] = 1; // numsamples

        // Block 0: 2 tracks, 2 lines (stored as lines-1).
        f[block_at] = 2;
        f[block_at + 1] = 1;
        // line 0 track 0: note 0x25, instrument 0x21, command 0x0C, data 0x40.
        // instrument 0x21 = 0b100001 -> bit5 into note byte 0x40, bits0-3 (0x1) into b1 high nibble.
        f[block_at + 2..block_at + 5].copy_from_slice(&[0x40 | 0x25, 0x10 | 0x0C, 0x40]);
        // line 1 track 1: note 1, instrument 63, command 0x0F, data 0x33.
        f[block_at + 11..block_at + 14].copy_from_slice(&[0x80 | 0x40 | 0x01, 0xF0 | 0x0F, 0x33]);

        f[blocktab_at..blocktab_at + 4].copy_from_slice(&(block_at as u32).to_be_bytes());

        // Sample 0: four bytes of 8-bit PCM.
        f[sample_at..sample_at + 4].copy_from_slice(&4u32.to_be_bytes());
        f[sample_at + 6..sample_at + 10].copy_from_slice(&[0x00, 0x7F, 0x80, 0xFF]);
        f[smpltab_at..smpltab_at + 4].copy_from_slice(&(sample_at as u32).to_be_bytes());
        f
    }

    #[test]
    fn parses_mmd0() {
        let m = Module::parse(&synthetic_mmd0()).expect("parse");
        assert_eq!(m.format, Format::Mmd0);
        assert_eq!(m.song.default_tempo, 33);
        assert_eq!(m.song.tempo2, 6);
        assert_eq!(m.song.play_transpose, -1);
        assert_eq!(m.song.master_volume, 64);
        assert_eq!(m.song.sequences[0].blocks, vec![0]);
        assert_eq!(m.song.instruments[0].volume, 40);
        assert_eq!(m.song.instruments[0].transpose, -2);
        assert_eq!(m.song.instruments[0].loop_len, 4);

        let b = &m.blocks[0];
        assert_eq!((b.tracks, b.lines), (2, 2));
        assert_eq!(
            b.note(0, 0).unwrap(),
            Note {
                note: 0x25,
                instrument: 0x21,
                command: 0x0C,
                data: 0x40
            }
        );
        assert!(b.note(0, 1).unwrap().is_empty());
        assert_eq!(
            b.note(1, 1).unwrap(),
            Note {
                note: 1,
                instrument: 63,
                command: 0x0F,
                data: 0x33
            }
        );
        assert!(
            b.note(0, 2).is_none(),
            "track index past the block must not wrap"
        );

        match &m.samples[0].as_ref().expect("sample 0").data {
            SampleData::Pcm8(p) => assert_eq!(p, &[0, 127, -128, -1]),
            other => panic!("expected 8-bit PCM, got {other:?}"),
        }
    }

    #[test]
    fn mmd0_note_packing_roundtrips_all_instruments() {
        // The six-bit instrument number is split across two bytes; check every value survives.
        for instr in 0u8..64 {
            let b0 = ((instr & 0x20) << 1) | ((instr & 0x10) << 3) | 0x0C;
            let raw = [b0, (instr & 0x0F) << 4, 0];
            assert_eq!(decode_note(&raw).instrument, instr, "instrument {instr}");
            assert_eq!(decode_note(&raw).note, 0x0C);
        }
    }

    /// Same song, MMD1 encoding: word-sized block counts, 4-byte notes, a named block.
    fn synthetic_mmd1() -> Vec<u8> {
        let song_at = 52usize;
        let block_at = song_at + SONG_STRUCT_LEN;
        let info_at = block_at + 8 + 2 * 2 * 4;
        let name_at = info_at + 24;
        let blocktab_at = name_at + 8;

        let mut f = vec![0u8; blocktab_at + 4];
        f[0..4].copy_from_slice(b"MMD1");
        f[8..12].copy_from_slice(&(song_at as u32).to_be_bytes());
        f[16..20].copy_from_slice(&(blocktab_at as u32).to_be_bytes());

        f[song_at + 504..song_at + 506].copy_from_slice(&1u16.to_be_bytes());
        f[song_at + 506..song_at + 508].copy_from_slice(&1u16.to_be_bytes());
        let tail = song_at + 764;
        f[tail..tail + 2].copy_from_slice(&33u16.to_be_bytes());
        f[tail + 5] = 6;

        f[block_at..block_at + 2].copy_from_slice(&2u16.to_be_bytes()); // tracks
        f[block_at + 2..block_at + 4].copy_from_slice(&1u16.to_be_bytes()); // lines - 1
        f[block_at + 4..block_at + 8].copy_from_slice(&(info_at as u32).to_be_bytes());
        // line 1, track 0: full-range note and instrument, which MMD0 could not encode.
        f[block_at + 16..block_at + 20].copy_from_slice(&[0x7F, 0x3F, 0x1E, 0xAB]);

        f[info_at + 4..info_at + 8].copy_from_slice(&(name_at as u32).to_be_bytes());
        f[info_at + 8..info_at + 12].copy_from_slice(&8u32.to_be_bytes());
        f[name_at..name_at + 6].copy_from_slice(b"intro\0");
        f[blocktab_at..blocktab_at + 4].copy_from_slice(&(block_at as u32).to_be_bytes());
        f
    }

    #[test]
    fn parses_mmd1() {
        let m = Module::parse(&synthetic_mmd1()).expect("parse");
        assert_eq!(m.format, Format::Mmd1);
        let b = &m.blocks[0];
        assert_eq!(b.name, "intro");
        assert_eq!((b.tracks, b.lines), (2, 2));
        assert_eq!(
            b.note(1, 0).unwrap(),
            Note {
                note: 0x7F,
                instrument: 0x3F,
                command: 0x1E,
                data: 0xAB
            },
            "MMD1 commands go past the 4 bits MMD0 had"
        );
        assert!(b.note(1, 1).unwrap().is_empty());
    }

    #[test]
    fn rejects_foreign_and_truncated_files() {
        assert!(matches!(
            Module::parse(b"MOD.not an mmd").unwrap_err(),
            Error::BadMagic(_)
        ));
        let mut f = synthetic_mmd0();
        f.truncate(200);
        assert!(matches!(
            Module::parse(&f).unwrap_err(),
            Error::Truncated { .. }
        ));
    }
}

#[cfg(test)]
mod block_tests {
    use super::*;

    #[test]
    fn note_mut_writes_the_cell_note_reads() {
        let mut block = Block::new(3, 4);
        block.note_mut(2, 1).unwrap().note = 40;
        assert_eq!(block.note(2, 1).unwrap().note, 40);
        assert!(
            block.notes[2 * 3 + 1].note == 40,
            "row-major, line then track"
        );
    }

    #[test]
    fn a_cell_outside_the_block_is_none() {
        let mut block = Block::new(2, 2);
        assert!(block.note(0, 2).is_none(), "past the last track");
        assert!(block.note(2, 0).is_none(), "past the last line");
        assert!(block.note_mut(2, 2).is_none());
    }
}

#[cfg(test)]
mod save_tests {
    use super::tests::synthetic_mmd0;
    use super::*;

    #[test]
    fn saving_an_untouched_module_returns_the_file_it_came_from() {
        let raw = synthetic_mmd0();
        let module = Module::parse(&raw).unwrap();
        assert_eq!(module.save().unwrap(), raw, "no edit, no byte moved");
    }

    #[test]
    fn an_edit_changes_only_that_cell() {
        let raw = synthetic_mmd0();
        let mut module = Module::parse(&raw).unwrap();
        module.blocks[0].note_mut(1, 1).unwrap().note = 0x20;
        let out = module.save().unwrap();

        let changed: Vec<usize> = (0..raw.len()).filter(|&i| raw[i] != out[i]).collect();
        let (body, stride) = module.blocks[0].source.unwrap();
        let line = 1;
        let cell = body + (line * module.blocks[0].tracks as usize + 1) * stride;
        assert!(
            changed.iter().all(|i| (cell..cell + stride).contains(i)),
            "bytes outside the edited cell moved: {changed:?}"
        );
        assert_eq!(
            Module::parse(&out).unwrap().blocks[0]
                .note(1, 1)
                .unwrap()
                .note,
            0x20
        );
    }

    /// Every cell the reader can produce has to survive a trip back out, or a module saved once
    /// is not the module that was opened.
    #[test]
    fn decoding_and_encoding_are_inverses() {
        for stride in [3, 4] {
            let top: u64 = 1 << (8 * stride);
            let mut checked = 0;
            for raw in (0..top).step_by(if stride == 3 { 997 } else { 65_537 }) {
                let bytes = &raw.to_be_bytes()[8 - stride..];
                let note = decode_note(bytes);
                // Bits the reader masks away are not the reader's to give back; compare through
                // another decode rather than against the original bytes.
                let out = encode_note(note, stride).expect("a decoded cell always fits");
                assert_eq!(decode_note(&out), note, "stride {stride} raw {raw:#x}");
                checked += 1;
            }
            assert!(checked > 1000);
        }
    }

    #[test]
    fn a_command_mmd0_cannot_hold_is_refused_rather_than_truncated() {
        let mut module = Module::parse(&synthetic_mmd0()).unwrap();
        module.blocks[0].note_mut(0, 1).unwrap().command = 0x1F;
        let Err(Error::Unwritable { block, line, track }) = module.save() else {
            panic!("MMD0 has four command bits; 0x1F does not fit");
        };
        assert_eq!((block, line, track), (0, 0, 1));
    }

    #[test]
    fn a_module_with_no_file_behind_it_saves_as_nothing() {
        let mut module = Module::empty(Format::Mmd1);
        module.blocks.push(Block::new(2, 2));
        assert!(module.save().unwrap().is_empty());
    }
}
