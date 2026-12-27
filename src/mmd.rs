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

use std::collections::BTreeMap;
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
    /// Read from an RMED song ([`crate::rmed`]): there is no MMD image behind it.
    Rmed,
    /// Converted from a MOD ([`crate::protracker`]), without an image either.
    Mod,
    /// Converted from MED's own files before MMD, `MED2` to `MED4` ([`crate::med`]): this is the
    /// number, and there is no image.
    Med(u8),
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
        !matches!(self, Format::Mmd0 | Format::Mmd1)
    }

    fn note_bytes(self) -> usize {
        match self {
            Format::Mmd0 => 3,
            _ => 4,
        }
    }

    /// Bytes of block header before the cells: `MMD0` stores two counts as bytes, later formats
    /// store them as words and follow them with a pointer to the block's name and page tables.
    fn block_header(self) -> usize {
        match self {
            Format::Mmd0 => 2,
            _ => 8,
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
    /// Something grew past what the format has room to count: an `MMD0` play sequence is 256
    /// entries of one byte each, and a block header counts its tracks in a byte.
    TooBig { what: &'static str },
    /// A changed structure of a kind the writer cannot produce.
    Unsupported { what: &'static str },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::BadMagic(m) => write!(f, "not an MMD module: magic {m:02x?}"),
            Error::Truncated { what, offset } => {
                write!(f, "{what} at offset {offset:#x} runs past end of file")
            }
            Error::TooBig { what } => write!(f, "too many {what} for this module's format"),
            Error::Unsupported { what } => write!(f, "cannot write {what}"),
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

/// One MIDI dump: bytes sent as they are, usually a SysEx message.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MidiDump {
    pub name: String,
    pub data: Vec<u8>,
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
    /// The eight bytes [`Instrument::parse`] reads, in the same order.
    fn encode(self) -> [u8; 8] {
        let [ls0, ls1] = self.loop_start.to_be_bytes();
        let [ll0, ll1] = self.loop_len.to_be_bytes();
        [
            ls0,
            ls1,
            ll0,
            ll1,
            self.midi_channel,
            self.midi_preset,
            self.volume,
            self.transpose as u8,
        ]
    }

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

/// The parts of an instrument's `InstrExt` entry, from the extension block, that change what the
/// player sends. The entry's size varies between files — the extension block records it — and a
/// field only exists if the entry is long enough to hold it, which is what the `Option`s carry.
///
/// `Player_midi` reads these at initialisation (`0x1CAA`–`0x1CD0`, docs/src/re/24-midi-note-on.md)
/// and they override the song header: an entry long enough to carry `long_midi_preset` replaces the
/// header's preset byte **even when it is zero**.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InstrumentExt {
    /// Byte 2: never release this instrument's MIDI notes. Present when the entry is over 2 bytes.
    pub suppress_midi_off: Option<bool>,
    /// Bytes 0 and 1: ticks a note is held for (0 for ever), and how fast it fades after that.
    pub hold: u8,
    pub decay: u8,
    /// Byte 3, −8…+7: the finetune a channel takes on with this instrument.
    pub finetune: i8,
    /// Byte 5, `instr_flags`: bit 0 looped, bit 3 looped back and forth. Present when the entry is
    /// over 5 bytes.
    pub flags: Option<u8>,
    /// Bytes 6–7. Present when the entry is over 8 bytes.
    pub long_midi_preset: Option<u16>,
    /// Bytes 10–17: loop start and length in frames, which the header holds in words of two and
    /// up to 65535 of them. Present when the entry is 18 bytes or more.
    pub long_loop: Option<(u32, u32)>,
}

impl InstrumentExt {
    /// `instr_flags` bit 0: the instrument loops.
    pub const LOOP: u8 = 0x01;
    /// `instr_flags` bit 1: long presets are sent in hundreds.
    pub const HUNDREDS: u8 = 0x02;
    /// `instr_flags` bit 3: the loop turns round at each end rather than starting again.
    pub const PING_PONG: u8 = 0x08;

    /// The loop as the extension has it, in frames, unless the header has been edited since and no
    /// longer says the same. No loop is a length of one word there and may be none here.
    pub fn loop_for(&self, header: &Instrument) -> Option<(u32, u32)> {
        self.long_loop.filter(|&(start, len)| {
            let words = ((start >> 1) as u16, (len >> 1) as u16);
            words == (header.loop_start, header.loop_len) || (words.1 <= 1 && header.loop_len <= 1)
        })
    }
}

/// An instrument's loop: start and length in frames, a length of zero for none, and whether it
/// turns round. The hardware players read the header alone, where a length of one word means
/// no loop; the mixer reads the extension where the file has one (`0x1146`, `0x1172`).
pub fn loop_frames(
    mixing: bool,
    ext: Option<&InstrumentExt>,
    header: &Instrument,
) -> (usize, usize, bool) {
    // A loop word is two frames whatever the sample's width: `Player_mix` doubles it (`0x11DC`)
    // and compares it with a frame index.
    let words = |looped: bool| {
        if looped {
            (header.loop_start as usize * 2, header.loop_len as usize * 2)
        } else {
            (0, 0)
        }
    };
    let flags = ext.and_then(|e| e.flags);
    let ((start, len), ping_pong) = match (mixing, ext, flags) {
        (true, Some(ext), Some(flags)) => {
            let ping_pong = flags & InstrumentExt::PING_PONG != 0;
            match ext.loop_for(header) {
                Some((start, len)) if flags & InstrumentExt::LOOP != 0 && len > 2 => {
                    ((start as usize, len as usize), ping_pong)
                }
                Some(_) => ((0, 0), false),
                None if ext.long_loop.is_none() => (
                    words(flags & InstrumentExt::LOOP != 0 && header.loop_len > 1),
                    ping_pong,
                ),
                // Edited since the file was read: the header is what the editor writes.
                None => (words(header.loop_len > 1), ping_pong),
            }
        }
        _ => (words(header.loop_len > 1), false),
    };
    (start, len, ping_pong)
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

#[derive(Debug, Clone, Default, PartialEq)]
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
    /// `MMD2`/`MMD3` only, the mixer's settings: `flags3` (+528; bit 0 stereo, bit 1 free pan),
    /// `voladj` (+532, the mix volume in percent) and `channels` (+534, how many voices the mixer
    /// divides its output between). Zero where the format has none.
    pub flags3: u32,
    pub mix_volume: u16,
    pub mix_channels: u16,
    /// `MMD2song` +536–540: the mixer's echo — 0 off, 1 normal, 2 cross — its depth, as the right
    /// shift each repeat is attenuated by, its length in milliseconds, and the stereo separation.
    /// docs/src/re/15-echo.md.
    pub mix_echo_type: u8,
    pub mix_echo_depth: u8,
    pub mix_echo_len: u16,
    pub mix_stereo_sep: i8,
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
/// A MIDI 2.0 message in a block (RMED §5.5.4): a packet's two words, with the group, the channel
/// and the note left 0 for the player to fill in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Event {
    pub line: u32,
    pub track: u16,
    /// How far into the line, in 65536ths of it.
    pub position: u16,
    pub words: [u32; 2],
}

impl Event {
    /// The message's opcode, or `None` for a packet that is no MIDI 2.0 channel voice message.
    pub fn opcode(&self) -> Option<u8> {
        (self.words[0] >> 28 == 4).then_some((self.words[0] >> 20) as u8 & 0x0F)
    }

    /// Whether it gives the note of its cell a velocity.
    pub fn is_velocity(&self) -> bool {
        self.opcode() == Some(9) && self.position == 0
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Block {
    pub name: String,
    pub tracks: u16,
    pub lines: u16,
    pub notes: Vec<Note>,
    /// Command pages past the first: a command and its argument for every cell, laid out as
    /// `notes` is. They are read and played, and left as they are in the file by a save.
    pub pages: Vec<Vec<(u8, u8)>>,
    /// MIDI 2.0 events, in order of line and then position. RMED has them; MMD has no place for them.
    pub events: Vec<Event>,
    /// Where this block's structure starts in [`Module::image`]. `None` for a block that was
    /// made in the editor and has never been written, which [`Module::save`] appends.
    pub(crate) source: Option<usize>,
}

impl Block {
    /// The events of one line, in the order they are sent, by their place in `events`.
    pub fn events_of(&self, line: usize) -> std::ops::Range<usize> {
        let from = self.events.partition_point(|e| (e.line as usize) < line);
        let to = self.events.partition_point(|e| e.line as usize <= line);
        from..to
    }

    /// Put an event where it belongs: after those at the same time.
    pub fn insert_event(&mut self, event: Event) {
        let at = (event.line, event.position);
        let to = self.events.partition_point(|e| (e.line, e.position) <= at);
        self.events.insert(to, event);
    }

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
#[derive(Debug, Clone, PartialEq, Eq)]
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sample {
    /// The raw `type` word from the instrument header, kept for Phase 2 cross-checking.
    pub raw_type: i16,
    pub stereo: bool,
    /// The left half of a stereo sample, or the whole of a mono one.
    pub data: SampleData,
    /// A stereo sample's right half, which follows the left in the file. The header's length is
    /// one half's.
    pub right: Option<SampleData>,
}

impl Sample {
    // Bits of the `type` word, for the non-negative (sampled) case.
    const T_16BIT: i16 = 0x10;
    const T_STEREO: i16 = 0x20;

    /// A mono 16-bit sample, as an imported WAV becomes.
    pub fn pcm16(data: Vec<i16>) -> Self {
        Sample {
            raw_type: Self::T_16BIT,
            stereo: false,
            right: None,
            data: SampleData::Pcm16(data),
        }
    }

    /// The instrument structure as it goes in the file: length in bytes, type, then the data,
    /// big-endian. Only plain 8- and 16-bit samples can be written, being the only ones the editor
    /// can make; the rest are kept where they are in the file, never rewritten.
    fn encode(&self) -> Option<Vec<u8>> {
        let half = |data: &SampleData| -> Option<Vec<u8>> {
            match data {
                SampleData::Pcm8(d) => Some(d.iter().map(|&b| b as u8).collect()),
                SampleData::Pcm16(d) => Some(d.iter().flat_map(|v| v.to_be_bytes()).collect()),
                _ => None,
            }
        };
        let body = half(&self.data)?;
        let mut out = (body.len() as u32).to_be_bytes().to_vec();
        out.extend(self.raw_type.to_be_bytes());
        out.extend(body);
        if let Some(right) = &self.right {
            out.extend(half(right)?);
        }
        Some(out)
    }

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

    /// One from its header on, by itself.
    pub(crate) fn whole(data: &[u8]) -> Option<Self> {
        Self::parse(&Cursor { data }, 0).ok()
    }

    fn parse(c: &Cursor, at: usize) -> Result<Self> {
        const W: &str = "instrument header";
        let length = c.u32(W, at)? as usize;
        let raw_type = c.u16(W, at + 4)? as i16;
        let body = at + 6;

        let data = match raw_type {
            -1 => SampleData::Synth(Self::synth_body(c, at, length)?),
            -2 => SampleData::Hybrid(Self::synth_body(c, at, length)?),
            _ => Self::pcm(c, raw_type, body, length)?,
        };
        let stereo = raw_type > 0 && raw_type & Self::T_STEREO != 0;
        // A right half missing from the file leaves the left one to play on both sides.
        let right = stereo
            .then(|| Self::pcm(c, raw_type, body + length, length).ok())
            .flatten();

        Ok(Sample {
            raw_type,
            stereo,
            data,
            right,
        })
    }

    fn pcm(c: &Cursor, raw_type: i16, at: usize, length: usize) -> Result<SampleData> {
        const W: &str = "sample data";
        if raw_type & Self::T_16BIT != 0 {
            let raw = c.bytes(W, at, length & !1)?;
            return Ok(SampleData::Pcm16(
                raw.as_chunks::<2>()
                    .0
                    .iter()
                    .map(|p| i16::from_be_bytes(*p))
                    .collect(),
            ));
        }
        let pcm: Vec<i8> = c.bytes(W, at, length)?.iter().map(|&b| b as i8).collect();
        // A positive type that is not a flag bit is an octave count.
        let octaves = (raw_type & 0x0F) as u8;
        Ok(if octaves > 0 {
            SampleData::MultiOctave { octaves, data: pcm }
        } else {
            SampleData::Pcm8(pcm)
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
    /// Parallel to `song.instruments`, from the extension block; empty when there is none.
    pub instrument_ext: Vec<InstrumentExt>,
    pub name: Option<String>,
    /// Parallel to `song.instruments`, from the extension block's `InstrInfo` table: 40 bytes of
    /// name per slot. Empty when the file has none; a slot past its end has no name.
    pub instrument_names: Vec<String>,
    /// What commands `31`–`3F` send on a MIDI track, from the extension block's `MMDMIDICmd3x`
    /// (+64): a kind and a controller or parameter number for each, in command order. Empty
    /// when the file has none. See docs/src/re/28-midi-cmd3x.md.
    pub midi_cmd3x: Vec<(u8, u16)>,
    /// The MIDI dumps (SysEx) command `10` sends, from the extension block's `MMDDumpData`
    /// (+52). Read only: nothing in the editor makes them.
    pub midi_dumps: Vec<MidiDump>,
    /// The names of the tracks that have one, by track, from the extension block's `trackinfo`
    /// (+68, `MMD2` and up). Read only. See docs/src/re/30-effect-groups.md.
    pub track_names: BTreeMap<usize, String>,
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
            instrument_ext: Vec::new(),
            instrument_names: Vec::new(),
            midi_cmd3x: Vec::new(),
            midi_dumps: Vec::new(),
            track_names: BTreeMap::new(),
            image: Vec::new(),
        }
    }

    /// A new, empty song: `MMD2`, one block of four tracks by 64 lines, played once, at 125 BPM
    /// with four lines to the beat and six ticks to the line, no instruments.
    ///
    /// It is a file like any other — built here, then parsed — so that everything the editor
    /// does to it afterwards is the patching [`Module::save`] already does to a module read from
    /// disk. `MMD2` rather than `MMD0` because it holds full-range commands and numbered play
    /// sequences; OctaMED SoundStudio reads it.
    pub fn new_song() -> Result<Self> {
        const TRACKS: usize = 4;
        const LINES: usize = 64;
        let song = 52;
        let block = song + SONG_STRUCT_LEN;
        let blocktab = block + 8 + TRACKS * LINES * 4;
        let playseq = blocktab + 4;
        let pseqtab = playseq + 44;
        let sections = pseqtab + 4;
        let trackvols = sections + 2;
        let trackpans = trackvols + TRACKS;
        // A sample table of empty slots. OctaMEDPlayer will not load a module without one: with
        // no table and a count of zero it returns at once, which is how the first songs this
        // made were refused (docs/src/re/28-midi-cmd3x.md).
        let samples = trackpans + TRACKS;
        let end = samples + NUM_INSTRUMENTS * 4;

        let mut f = vec![0u8; end];
        let put16 =
            |f: &mut Vec<u8>, at: usize, v: u16| f[at..at + 2].copy_from_slice(&v.to_be_bytes());
        let put32 =
            |f: &mut Vec<u8>, at: usize, v: u32| f[at..at + 4].copy_from_slice(&v.to_be_bytes());
        f[0..4].copy_from_slice(b"MMD2");
        put32(&mut f, 4, end as u32);
        put32(&mut f, 8, song as u32);
        put32(&mut f, 16, blocktab as u32);
        put32(&mut f, 24, samples as u32);

        // Every slot at full volume, so a sample loaded into one is heard.
        for i in 0..NUM_INSTRUMENTS {
            f[song + i * 8 + 3] = 1; // loop length one word: no loop
            f[song + i * 8 + 6] = 64;
        }
        put16(&mut f, song + 504, 1); // blocks
        put16(&mut f, song + 506, 1); // sections
        put32(&mut f, song + 508, pseqtab as u32);
        put32(&mut f, song + 512, sections as u32);
        put32(&mut f, song + 516, trackvols as u32);
        put16(&mut f, song + 520, TRACKS as u16);
        put16(&mut f, song + 522, 1); // play sequences
        put32(&mut f, song + 524, trackpans as u32);
        put16(&mut f, song + 532, 100); // voladj
        put16(&mut f, song + 534, TRACKS as u16); // mix channels
        let tail = song + 764;
        put16(&mut f, tail, 125); // tempo, in BPM
        f[tail + 4] = 0x20 | 3; // flags2: BPM mode, four lines to the beat
        f[tail + 5] = 6; // ticks per line
        f[tail + 22] = 64; // master volume
        f[tail + 23] = NUM_INSTRUMENTS as u8; // sample slots, all empty

        put16(&mut f, block, TRACKS as u16);
        put16(&mut f, block + 2, LINES as u16 - 1);
        put32(&mut f, blocktab, block as u32);
        put16(&mut f, playseq + 40, 1);
        put32(&mut f, pseqtab, playseq as u32);
        f[trackvols..trackvols + TRACKS].fill(64);

        Module::parse(&f)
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
        let instrument_ext = Self::parse_instrument_ext(&c, expdata_at)?;
        let instrument_names = Self::parse_instrument_names(&c, expdata_at)?;
        let midi_cmd3x = Self::parse_cmd3x(&c, expdata_at)?;
        let midi_dumps = Self::parse_dumps(&c, expdata_at)?;
        let track_names = match expdata_at {
            Some(at) if format.has_sections() => {
                Self::parse_track_names(&c, at, song.num_tracks as usize)
            }
            _ => BTreeMap::new(),
        };

        Ok(Module {
            format,
            song,
            blocks,
            samples,
            name,
            annotation,
            instrument_ext,
            instrument_names,
            midi_cmd3x,
            midi_dumps,
            track_names,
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
            song.flags3 = c.u32(W, at + 528)?;
            song.mix_volume = c.u16(W, at + 532)?;
            song.mix_channels = c.u16(W, at + 534)?;
            song.mix_echo_type = c.u8(W, at + 536)?;
            song.mix_echo_depth = c.u8(W, at + 537)?;
            song.mix_echo_len = c.u16(W, at + 538)?;
            song.mix_stereo_sep = c.i8(W, at + 540)?;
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
        block.source = Some(at);
        if format != Format::Mmd0 {
            if let Some(info) = c.ptr(W, at + 4)? {
                block.pages = Self::parse_pages(c, info, cells).unwrap_or_default();
            }
        }
        Ok(block)
    }

    /// `MMD1BlockInfo` +12, the page table: a count, a spare word, and a pointer to each page's two
    /// bytes a cell (`Player_mix` `0x0BD4`, `0x0B7A`).
    fn parse_pages(c: &Cursor, info: usize, cells: usize) -> Result<Vec<Vec<(u8, u8)>>> {
        const W: &str = "command pages";
        let Some(table) = c.ptr(W, info + 12)? else {
            return Ok(Vec::new());
        };
        (0..c.u16(W, table)? as usize)
            .map(|page| {
                let Some(at) = c.ptr(W, table + 4 + page * 4)? else {
                    return Ok(Vec::new());
                };
                let raw = c.bytes(W, at, cells * 2)?;
                Ok(raw
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|p| (p[0], p[1]))
                    .collect())
            })
            .collect()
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

    /// The module as a file: the image it was parsed from, with everything that changed written
    /// back into it.
    ///
    /// Nothing is rebuilt that did not change. A cell is rewritten only when it differs from the
    /// bytes already there, and a structure that outgrew its place — a block that gained lines,
    /// a block table that gained an entry, a play sequence that got longer — is appended to the
    /// end of the file and the pointer to it patched, rather than the file being laid out afresh.
    ///
    /// That is what keeps everything this reader does not model — instrument extensions, the
    /// palette, the block page tables, the editor state OctaMED left in the header — exactly as
    /// it was: none of it is ever regenerated, and the appended copies do not move it. The cost
    /// is that the file grows by whatever was replaced; nothing here compacts it.
    ///
    // ponytail: append-and-repoint. A laying-out writer only pays off if file size starts to
    // matter, and it would have to model every structure to avoid dropping one.
    ///
    /// Names — song, blocks, play sequences, instruments — and the annotation are written too. Those are read, not written. Samples are written only when new or replaced,
    /// and only plain 8- and 16-bit ones.
    pub fn save(&self) -> Result<Vec<u8>> {
        if matches!(self.format, Format::Rmed | Format::Mod | Format::Med(_)) {
            return Err(Error::Unsupported {
                what: "a song that did not come from a .med as one",
            });
        }
        if self.image.is_empty() {
            // A module made in memory has no image to patch, and building one from nothing is
            // the laying-out writer this deliberately is not.
            return Ok(Vec::new());
        }
        let mut out = Image {
            bytes: self.image.clone(),
        };
        let song = out.u32(8)? as usize;

        self.save_instruments(&mut out, song)?;
        self.save_samples(&mut out, song)?;
        self.save_blocks(&mut out, song)?;
        self.save_order(&mut out, song)?;
        self.save_block_names(&mut out)?;
        self.save_sequence_names(&mut out, song)?;
        self.save_name(&mut out)?;
        self.save_annotation(&mut out)?;
        self.save_instrument_names(&mut out)?;
        self.save_cmd3x(&mut out)?;

        // The length field is only touched when the file actually grew: a module whose header
        // carried a wrong or zero length keeps carrying it, because correcting it would be a
        // change nobody asked for.
        if out.bytes.len() != self.image.len() {
            let len = out.bytes.len() as u32;
            out.put_u32(4, len)?;
        }
        Ok(out.bytes)
    }

    /// Write the instrument settings back. They are a fixed table of 63 eight-byte entries at the
    /// start of the song header, so nothing ever moves: an entry is rewritten in place, and only
    /// when it differs from what the file already holds.
    fn save_instruments(&self, out: &mut Image, song: usize) -> Result<()> {
        for (i, instrument) in self
            .song
            .instruments
            .iter()
            .take(NUM_INSTRUMENTS)
            .enumerate()
        {
            let at = song + i * 8;
            let bytes = instrument.encode();
            let old = out.bytes.get(at..at + 8).ok_or(Error::Truncated {
                what: "instrument settings",
                offset: at,
            })?;
            if old != bytes {
                out.bytes[at..at + 8].copy_from_slice(&bytes);
            }
        }
        self.save_instrument_ext(out)
    }

    /// Write back the one extension field the player reads and the editor changes: the long MIDI
    /// preset, which overrides the header's (see [`InstrumentExt`]). Entries the file does not
    /// have, or that are too short to carry one, stay as they are — adding them would mean
    /// growing a table other fields point into.
    fn save_instrument_ext(&self, out: &mut Image) -> Result<()> {
        let expdata = out.u32(32)? as usize;
        if expdata == 0 || self.instrument_ext.is_empty() {
            return Ok(());
        }
        let table = out.u32(expdata + 4)? as usize;
        let size = out.u16(expdata + 10)? as usize;
        if table == 0 || size <= 8 {
            return Ok(());
        }
        for (i, ext) in self.instrument_ext.iter().enumerate() {
            if let Some(preset) = ext.long_midi_preset {
                let at = table + i * size + 6;
                if out.u16(at)? != preset {
                    out.put_u16(at, preset)?;
                }
            }
            // A loop edited in the header is out of step with the extension's, which is the one
            // the mixing player reads. So is a slot that was emptied, and that is left as it is.
            let sampled = self.samples.get(i).is_some_and(Option::is_some);
            if let Some(header) = self.song.instruments.get(i).filter(|_| sampled) {
                if ext.long_loop.is_some() && ext.loop_for(header).is_none() {
                    let at = table + i * size;
                    out.put_u32(at + 10, header.loop_start as u32 * 2)?;
                    out.put_u32(at + 14, header.loop_len as u32 * 2)?;
                    let flags = ext.flags.unwrap_or(0) & !InstrumentExt::LOOP;
                    let looped = (header.loop_len > 1) as u8 * InstrumentExt::LOOP;
                    out.bytes[at + 5] = flags | looped;
                }
            }
        }
        Ok(())
    }

    /// Write back the samples that differ from the file's: each appended whole, and its slot in
    /// the sample table repointed. The table is appended afresh when it is too short for a new
    /// slot, or missing, which a new song's is.
    fn save_samples(&self, out: &mut Image, song: usize) -> Result<()> {
        let table = out.u32(24)? as usize;
        let count = out.u8(song + 787)? as usize;
        let was = Self::parse_samples(
            &Cursor { data: &out.bytes },
            (table != 0).then_some(table),
            count as u8,
        )?;
        let mut pointers: Vec<u32> = (0..count)
            .map(|i| {
                if table == 0 {
                    Ok(0)
                } else {
                    out.u32(table + i * 4)
                }
            })
            .collect::<Result<_>>()?;
        let used = self
            .samples
            .iter()
            .rposition(Option::is_some)
            .map_or(0, |i| i + 1)
            .min(NUM_INSTRUMENTS);
        let mut grown = false;
        // A slot emptied in the editor loses its pointer; the sample's bytes stay where they are,
        // unreferenced, as everything this writer replaces does.
        for (i, pointer) in pointers.iter_mut().enumerate() {
            let had = was.get(i).is_some_and(Option::is_some);
            if *pointer != 0 && had && self.samples.get(i).is_some_and(Option::is_none) {
                *pointer = 0;
                if table != 0 {
                    out.put_u32(table + i * 4, 0)?;
                }
            }
        }
        for (i, sample) in self.samples.iter().enumerate().take(used) {
            let Some(sample) = sample else {
                continue;
            };
            if was.get(i).and_then(Option::as_ref) == Some(sample) {
                continue;
            }
            let bytes = sample.encode().ok_or(Error::Unsupported {
                what: "a sample other than plain 8- or 16-bit PCM",
            })?;
            let at = out.append(&bytes) as u32;
            if i >= pointers.len() {
                pointers.resize(i + 1, 0);
                grown = true;
            }
            if grown || table == 0 {
                pointers[i] = at;
            } else {
                out.put_u32(table + i * 4, at)?;
            }
        }
        if grown || (table == 0 && pointers.iter().any(|p| *p != 0)) {
            let at = out.append(
                &pointers
                    .iter()
                    .flat_map(|p| p.to_be_bytes())
                    .collect::<Vec<_>>(),
            );
            out.put_u32(24, at as u32)?;
            out.put_u8(song + 787, pointers.len() as u8)?;
        }
        Ok(())
    }

    /// Write the song name back if it changed: appended, and pointed at from the extension
    /// block, which is appended too when the file has none.
    /// `MMD0exp` +20 `iinfo`, +24 `i_ext_entries`, +26 `i_ext_entrsz`: an `InstrInfo` per slot,
    /// whose first 40 bytes are the name.
    fn parse_instrument_names(c: &Cursor, at: Option<usize>) -> Result<Vec<String>> {
        let Some(at) = at else {
            return Ok(Vec::new());
        };
        const W: &str = "instrument info";
        let Some(table) = c.ptr(W, at + 20)? else {
            return Ok(Vec::new());
        };
        let count = c.u16(W, at + 24)? as usize;
        let size = c.u16(W, at + 26)? as usize;
        (0..count)
            .map(|i| c.latin1("instrument name", table + i * size, size.min(40)))
            .collect()
    }

    /// `MMD0exp` +68: a pointer for each track to a list of tags, a type and a value each, up to a
    /// type of 0. Type 1 points at the name and 2 is its length. Nothing here is played, so a list
    /// that leads out of the file is a track without a name rather than a file refused.
    fn parse_track_names(c: &Cursor, at: usize, tracks: usize) -> BTreeMap<usize, String> {
        const W: &str = "track info";
        let name = |table: usize, track: usize| -> Result<Option<String>> {
            let Some(mut tag) = c.ptr(W, table + track * 4)? else {
                return Ok(None);
            };
            let (mut text, mut len) = (0, 0);
            loop {
                // The top three bits say how to treat a tag, not which it is.
                match c.u32(W, tag)? & 0x1FFF_FFFF {
                    0 => break,
                    1 => text = c.u32(W, tag + 4)? as usize,
                    2 => len = c.u32(W, tag + 4)? as usize,
                    _ => {}
                }
                tag += 8;
            }
            if text == 0 {
                return Ok(None);
            }
            c.latin1(W, text, len).map(Some)
        };
        let Ok(Some(table)) = c.ptr(W, at + 68) else {
            return BTreeMap::new();
        };
        (0..tracks)
            .filter_map(|track| Some((track, name(table, track).ok()??)))
            .filter(|(_, name)| !name.is_empty())
            .collect()
    }

    /// `MMDMIDICmd3x`: +0 version, +2 how many settings, +4 a pointer to a byte of kind each,
    /// +8 a pointer to a word of controller or parameter number each.
    fn parse_cmd3x(c: &Cursor, at: Option<usize>) -> Result<Vec<(u8, u16)>> {
        let Some(at) = at else {
            return Ok(Vec::new());
        };
        const W: &str = "MIDI command 3x settings";
        let Some(cmd) = c.ptr(W, at + 64)? else {
            return Ok(Vec::new());
        };
        let count = c.u16(W, cmd + 2)? as usize;
        let (Some(kinds), Some(numbers)) = (c.ptr(W, cmd + 4)?, c.ptr(W, cmd + 8)?) else {
            return Ok(Vec::new());
        };
        (0..count)
            .map(|i| Ok((c.u8(W, kinds + i)?, c.u16(W, numbers + i * 2)?)))
            .collect()
    }

    /// `MMDDumpData`: +0 how many, +8 a pointer each to an `MMDDump` of +0 length, +4 data, +8
    /// the length of what follows, a 20-byte name when there is room for it.
    fn parse_dumps(c: &Cursor, at: Option<usize>) -> Result<Vec<MidiDump>> {
        let Some(at) = at else {
            return Ok(Vec::new());
        };
        const W: &str = "MIDI dumps";
        let Some(table) = c.ptr(W, at + 52)? else {
            return Ok(Vec::new());
        };
        let count = c.u16(W, table)? as usize;
        (0..count)
            .map(|i| {
                let Some(dump) = c.ptr(W, table + 8 + i * 4)? else {
                    return Ok(MidiDump::default());
                };
                let len = c.u32(W, dump)? as usize;
                let data = match c.ptr(W, dump + 4)? {
                    Some(p) => c.bytes(W, p, len)?.to_vec(),
                    None => Vec::new(),
                };
                let ext = c.u16(W, dump + 8)? as usize;
                let name = if ext >= 20 {
                    c.latin1("MIDI dump name", dump + 10, 20)?
                } else {
                    String::new()
                };
                Ok(MidiDump { name, data })
            })
            .collect()
    }

    /// Write the `MMDMIDICmd3x` settings back if they changed: all three parts appended.
    fn save_cmd3x(&self, out: &mut Image) -> Result<()> {
        let at = out.u32(32)? as usize;
        let old = Self::parse_cmd3x(&Cursor { data: &out.bytes }, (at != 0).then_some(at))?;
        if old == self.midi_cmd3x {
            return Ok(());
        }
        let expdata = Self::expdata(out)?;
        if self.midi_cmd3x.is_empty() {
            return out.put_u32(expdata + 64, 0);
        }
        let count = u16::try_from(self.midi_cmd3x.len()).map_err(|_| Error::TooBig {
            what: "MIDI command 3x settings",
        })?;
        let kinds: Vec<u8> = self.midi_cmd3x.iter().map(|(k, _)| *k).collect();
        let numbers: Vec<u8> = self
            .midi_cmd3x
            .iter()
            .flat_map(|(_, n)| n.to_be_bytes())
            .collect();
        let kinds = out.append(&kinds) as u32;
        let numbers = out.append(&numbers) as u32;
        let mut header = vec![0u8, 0];
        header.extend(count.to_be_bytes());
        header.extend(kinds.to_be_bytes());
        header.extend(numbers.to_be_bytes());
        let cmd = out.append(&header);
        out.put_u32(expdata + 64, cmd as u32)
    }

    /// The extension block, appended empty if the file has none: `MMD0exp` is 84 bytes, rounded
    /// up here.
    fn expdata(out: &mut Image) -> Result<usize> {
        let at = out.u32(32)? as usize;
        if at != 0 {
            return Ok(at);
        }
        let at = out.append(&[0; 88]);
        out.put_u32(32, at as u32)?;
        Ok(at)
    }

    /// Write the instrument names back if any changed: the whole `InstrInfo` table appended, each
    /// entry keeping whatever the old one carried past its name.
    fn save_instrument_names(&self, out: &mut Image) -> Result<()> {
        let at = out.u32(32)? as usize;
        let old =
            Self::parse_instrument_names(&Cursor { data: &out.bytes }, (at != 0).then_some(at))?;
        let trim = |names: &[String]| {
            names.len() - names.iter().rev().take_while(|n| n.is_empty()).count()
        };
        let wanted = &self.instrument_names[..trim(&self.instrument_names)];
        if wanted == &old[..trim(&old)] {
            return Ok(());
        }
        let expdata = Self::expdata(out)?;
        let (table, count, size) = if at == 0 {
            (0, 0, 0)
        } else {
            (
                out.u32(expdata + 20)? as usize,
                out.u16(expdata + 24)? as usize,
                out.u16(expdata + 26)? as usize,
            )
        };
        let stride = size.max(40);
        let entries = count.max(wanted.len());
        let mut bytes = vec![0u8; entries * stride];
        if table != 0 {
            for i in 0..count {
                let from = table + i * size;
                if let Some(old) = out.bytes.get(from..from + size) {
                    bytes[i * stride..i * stride + size].copy_from_slice(old);
                }
            }
        }
        for i in 0..entries {
            let name = wanted.get(i).map_or("", String::as_str);
            let field = &mut bytes[i * stride..i * stride + 40];
            field.fill(0);
            for (slot, c) in field.iter_mut().zip(name.chars().take(39)) {
                *slot = latin1_bytes(&c.to_string())[0];
            }
        }
        let table = out.append(&bytes);
        out.put_u32(expdata + 20, table as u32)?;
        out.put_u16(
            expdata + 24,
            u16::try_from(entries).map_err(|_| Error::TooBig {
                what: "instrument names",
            })?,
        )?;
        out.put_u16(expdata + 26, stride as u16)?;
        Ok(())
    }

    /// The song name, `MMD0exp` +44 (pointer) and +48 (length, the NUL included).
    fn save_name(&self, out: &mut Image) -> Result<()> {
        let at = out.u32(32)? as usize;
        let current = if at == 0 {
            None
        } else {
            Self::parse_expdata(&Cursor { data: &out.bytes }, Some(at))?.0
        };
        Self::save_text(out, 44, current.as_deref(), self.name.as_deref())
    }

    /// The annotation, `MMD0exp` +12 and +16, as the song name.
    fn save_annotation(&self, out: &mut Image) -> Result<()> {
        let at = out.u32(32)? as usize;
        let current = if at == 0 {
            None
        } else {
            Self::parse_expdata(&Cursor { data: &out.bytes }, Some(at))?.1
        };
        Self::save_text(out, 12, current.as_deref(), self.annotation.as_deref())
    }

    /// A string the extension block points at, from `field` (pointer) and `field + 4` (length):
    /// appended with its NUL when it changed, or both cleared when it went empty.
    fn save_text(
        out: &mut Image,
        field: usize,
        current: Option<&str>,
        wanted: Option<&str>,
    ) -> Result<()> {
        let wanted = wanted.filter(|t| !t.is_empty());
        if current.filter(|t| !t.is_empty()) == wanted {
            return Ok(());
        }
        let expdata = Self::expdata(out)?;
        let (at, len) = match wanted {
            Some(text) => {
                let mut bytes = latin1_bytes(text);
                bytes.push(0);
                (out.append(&bytes) as u32, bytes.len() as u32)
            }
            None => (0, 0),
        };
        out.put_u32(expdata + field, at)?;
        out.put_u32(expdata + field + 4, len)
    }

    /// Block names, in `MMD1BlockInfo` (+4 pointer, +8 length), reached from the block header's
    /// +4. A block with no info gets an empty one appended. `MMD0` blocks have nowhere to keep a
    /// name, so naming one is refused rather than dropped.
    fn save_block_names(&self, out: &mut Image) -> Result<()> {
        let table = out.u32(16)? as usize;
        for (b, block) in self.blocks.iter().enumerate() {
            let at = out.u32(table + b * 4)? as usize;
            if self.format == Format::Mmd0 {
                if !block.name.is_empty() {
                    return Err(Error::Unsupported {
                        what: "a block name in an MMD0 module",
                    });
                }
                continue;
            }
            let mut info = out.u32(at + 4)? as usize;
            let current = if info == 0 {
                String::new()
            } else {
                let c = Cursor { data: &out.bytes };
                match c.ptr("block info", info + 4)? {
                    Some(p) => {
                        c.latin1("block name", p, c.u32("block info", info + 8)? as usize)?
                    }
                    None => String::new(),
                }
            };
            if current == block.name {
                continue;
            }
            if info == 0 {
                // MMD1BlockInfo: five pointers and lengths, and four reserved longs.
                info = out.append(&[0; 36]);
                out.put_u32(at + 4, info as u32)?;
            }
            let (name, len) = if block.name.is_empty() {
                (0, 0)
            } else {
                let mut bytes = latin1_bytes(&block.name);
                bytes.push(0);
                (out.append(&bytes) as u32, bytes.len() as u32)
            };
            out.put_u32(info + 4, name)?;
            out.put_u32(info + 8, len)?;
        }
        Ok(())
    }

    /// Play sequence names: the first 32 bytes of each `MMD2` `PlaySeq`, patched in place. `MMD0`
    /// and `MMD1` have one unnamed sequence, so naming it is refused.
    fn save_sequence_names(&self, out: &mut Image, song: usize) -> Result<()> {
        if !self.format.has_sections() {
            if self.song.sequences.iter().any(|s| !s.name.is_empty()) {
                return Err(Error::Unsupported {
                    what: "a play sequence name in an MMD0 or MMD1 module",
                });
            }
            return Ok(());
        }
        let table = out.u32(song + 508)? as usize;
        for (i, sequence) in self.song.sequences.iter().enumerate() {
            let at = out.u32(table + i * 4)? as usize;
            if at == 0 {
                continue;
            }
            let mut field = [0u8; 32];
            for (slot, b) in field
                .iter_mut()
                .zip(latin1_bytes(&sequence.name).into_iter().take(31))
            {
                *slot = b;
            }
            let old = Cursor { data: &out.bytes }.latin1("play sequence", at, 32)?;
            if old != sequence.name {
                out.at(at, 32)?.copy_from_slice(&field);
            }
        }
        Ok(())
    }

    /// Write the blocks back, appending the ones that no longer fit where they were.
    fn save_blocks(&self, out: &mut Image, song: usize) -> Result<()> {
        let stride = self.format.note_bytes();
        let header = self.format.block_header();
        let table = out.u32(16)? as usize;
        let was = out.u16(song + 504)? as usize;

        let mut pointers: Vec<u32> = (0..was)
            .map(|i| out.u32(table + i * 4))
            .collect::<Result<_>>()?;
        pointers.resize(self.blocks.len(), 0);
        let mut moved = was != self.blocks.len();

        for (b, block) in self.blocks.iter().enumerate() {
            // A block keeps its place only if it is still the shape the file says it is.
            let fits = match block.source {
                Some(at) => self.block_dims(out, at)? == (block.tracks, block.lines),
                None => false,
            };
            if fits {
                let at = block.source.expect("checked above") + header;
                self.patch_cells(out, b, block, at, stride)?;
                continue;
            }
            // The name and page tables live outside the block and do not move, so an appended
            // block keeps pointing at the ones it had.
            let info = match block.source {
                Some(at) if header == 8 => out.u32(at + 4)?,
                _ => 0,
            };
            pointers[b] = self.append_block(out, b, block, info)? as u32;
            moved = true;
        }

        if moved {
            let at = out.append(
                &pointers
                    .iter()
                    .flat_map(|p| p.to_be_bytes())
                    .collect::<Vec<_>>(),
            );
            out.put_u32(16, at as u32)?;
            out.put_u16(
                song + 504,
                u16::try_from(self.blocks.len()).map_err(|_| Error::TooBig { what: "blocks" })?,
            )?;
        }
        Ok(())
    }

    /// The tracks and lines the file currently records for the block at `at`.
    fn block_dims(&self, out: &Image, at: usize) -> Result<(u16, u16)> {
        Ok(match self.format {
            Format::Mmd0 => (out.u8(at)? as u16, out.u8(at + 1)? as u16 + 1),
            _ => (out.u16(at)?, out.u16(at + 2)? + 1),
        })
    }

    /// Rewrite the cells that differ, leaving the rest of the image alone.
    fn patch_cells(
        &self,
        out: &mut Image,
        b: usize,
        block: &Block,
        body: usize,
        stride: usize,
    ) -> Result<()> {
        for (i, note) in block.notes.iter().enumerate() {
            let at = body + i * stride;
            let old = out.bytes.get(at..at + stride).ok_or(Error::Truncated {
                what: "block notes",
                offset: at,
            })?;
            if decode_note(old) == *note {
                continue;
            }
            let new = Self::cell(*note, stride, b, i, block.tracks)?;
            out.bytes[at..at + stride].copy_from_slice(&new);
        }
        Ok(())
    }

    fn cell(note: Note, stride: usize, b: usize, i: usize, tracks: u16) -> Result<Vec<u8>> {
        let tracks = tracks.max(1) as usize;
        encode_note(note, stride).ok_or(Error::Unwritable {
            block: b,
            line: i / tracks,
            track: i % tracks,
        })
    }

    /// Put a whole block at the end of the file and return where it landed.
    fn append_block(&self, out: &mut Image, b: usize, block: &Block, info: u32) -> Result<usize> {
        let stride = self.format.note_bytes();
        let lines = block.lines.saturating_sub(1);
        let mut bytes = match self.format {
            Format::Mmd0 => {
                let tracks = u8::try_from(block.tracks).map_err(|_| Error::TooBig {
                    what: "tracks in an MMD0 block",
                })?;
                let lines = u8::try_from(lines).map_err(|_| Error::TooBig {
                    what: "lines in an MMD0 block",
                })?;
                vec![tracks, lines]
            }
            _ => {
                let mut v = Vec::new();
                v.extend(block.tracks.to_be_bytes());
                v.extend(lines.to_be_bytes());
                v.extend(info.to_be_bytes());
                v
            }
        };
        // `notes` is what the editor holds; the file's size is what the header says, so a block
        // whose vector disagrees is written out at its declared size.
        let cells = block.tracks as usize * block.lines as usize;
        for i in 0..cells {
            let note = block.notes.get(i).copied().unwrap_or_default();
            bytes.extend(Self::cell(note, stride, b, i, block.tracks)?);
        }
        Ok(out.append(&bytes))
    }

    /// Write the play order back. `MMD0`/`MMD1` keep it in a fixed array inside the song header,
    /// which never needs to move; `MMD2`/`MMD3` reach it through two levels of pointer, and a
    /// sequence that got longer is appended like a block.
    fn save_order(&self, out: &mut Image, song: usize) -> Result<()> {
        if !self.format.has_sections() {
            let blocks = &self.sequence_zero();
            let len = u16::try_from(blocks.len())
                .ok()
                .filter(|n| *n <= 256)
                .ok_or(Error::TooBig {
                    what: "entries in an MMD0 play sequence",
                })?;
            for (i, b) in blocks.iter().enumerate() {
                let b = u8::try_from(*b).map_err(|_| Error::TooBig {
                    what: "a block number above 255 in an MMD0 play sequence",
                })?;
                out.put_u8(song + 508 + i, b)?;
            }
            return out.put_u16(song + 506, len);
        }

        let table = out.u32(song + 508)? as usize;
        let was = out.u16(song + 522)? as usize;
        let mut pointers: Vec<u32> = (0..was)
            .map(|i| out.u32(table + i * 4))
            .collect::<Result<_>>()?;
        pointers.resize(self.song.sequences.len(), 0);
        let mut moved = was != self.song.sequences.len();

        for (i, sequence) in self.song.sequences.iter().enumerate() {
            let same = match pointers.get(i) {
                Some(&p) if p != 0 => out.u16(p as usize + 40)? as usize == sequence.blocks.len(),
                _ => false,
            };
            if same {
                let at = pointers[i] as usize + 42;
                for (k, b) in sequence.blocks.iter().enumerate() {
                    out.put_u16(at + k * 2, *b)?;
                }
                continue;
            }
            // Only the length moves the structure; the name comes back out of the old one.
            let mut bytes = vec![0u8; 42];
            if let Some(&p) = pointers.get(i).filter(|p| **p != 0) {
                let old = out
                    .bytes
                    .get(p as usize..p as usize + 40)
                    .ok_or(Error::Truncated {
                        what: "play sequence",
                        offset: p as usize,
                    })?;
                bytes[..40].copy_from_slice(old);
            }
            let len = u16::try_from(sequence.blocks.len()).map_err(|_| Error::TooBig {
                what: "entries in a play sequence",
            })?;
            bytes[40..42].copy_from_slice(&len.to_be_bytes());
            bytes.extend(sequence.blocks.iter().flat_map(|b| b.to_be_bytes()));
            pointers[i] = out.append(&bytes) as u32;
            moved = true;
        }

        if moved {
            let at = out.append(
                &pointers
                    .iter()
                    .flat_map(|p| p.to_be_bytes())
                    .collect::<Vec<_>>(),
            );
            out.put_u32(song + 508, at as u32)?;
            out.put_u16(
                song + 522,
                u16::try_from(self.song.sequences.len()).map_err(|_| Error::TooBig {
                    what: "play sequences",
                })?,
            )?;
        }
        Ok(())
    }

    /// `MMD0`/`MMD1` have exactly one play sequence, whatever the model holds.
    fn sequence_zero(&self) -> Vec<u16> {
        self.song
            .sequences
            .first()
            .map(|s| s.blocks.clone())
            .unwrap_or_default()
    }

    /// `MMD0exp` +4 `exp_smp`, +8 `s_ext_entries`, +10 `s_ext_entrsz`: one entry per instrument, of
    /// a size the file declares.
    fn parse_instrument_ext(c: &Cursor, at: Option<usize>) -> Result<Vec<InstrumentExt>> {
        let Some(at) = at else {
            return Ok(Vec::new());
        };
        const W: &str = "instrument extension";
        let Some(table) = c.ptr(W, at + 4)? else {
            return Ok(Vec::new());
        };
        let count = c.u16(W, at + 8)? as usize;
        let size = c.u16(W, at + 10)? as usize;
        (0..count)
            .map(|i| {
                let e = table + i * size;
                Ok(InstrumentExt {
                    suppress_midi_off: (size > 2)
                        .then(|| c.u8(W, e + 2))
                        .transpose()?
                        .map(|b| b != 0),
                    hold: if size > 0 { c.u8(W, e)? } else { 0 },
                    decay: if size > 1 { c.u8(W, e + 1)? } else { 0 },
                    finetune: if size > 3 { c.i8(W, e + 3)? } else { 0 },
                    flags: (size > 5).then(|| c.u8(W, e + 5)).transpose()?,
                    long_midi_preset: (size > 8).then(|| c.u16(W, e + 6)).transpose()?,
                    long_loop: (size >= 18)
                        .then(|| Ok((c.u32(W, e + 10)?, c.u32(W, e + 14)?)))
                        .transpose()?,
                })
            })
            .collect()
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

/// The file being written: bounds-checked big-endian writes, and an append that keeps every
/// appended structure at an even offset because Amiga pointers are word-aligned.
struct Image {
    bytes: Vec<u8>,
}

impl Image {
    fn at(&mut self, at: usize, len: usize) -> Result<&mut [u8]> {
        let end = at + len;
        self.bytes.get_mut(at..end).ok_or(Error::Truncated {
            what: "written field",
            offset: at,
        })
    }

    fn u8(&self, at: usize) -> Result<u8> {
        Cursor { data: &self.bytes }.u8("read back", at)
    }

    fn u16(&self, at: usize) -> Result<u16> {
        Cursor { data: &self.bytes }.u16("read back", at)
    }

    fn u32(&self, at: usize) -> Result<u32> {
        Cursor { data: &self.bytes }.u32("read back", at)
    }

    fn put_u8(&mut self, at: usize, v: u8) -> Result<()> {
        self.at(at, 1)?[0] = v;
        Ok(())
    }

    fn put_u16(&mut self, at: usize, v: u16) -> Result<()> {
        self.at(at, 2)?.copy_from_slice(&v.to_be_bytes());
        Ok(())
    }

    fn put_u32(&mut self, at: usize, v: u32) -> Result<()> {
        self.at(at, 4)?.copy_from_slice(&v.to_be_bytes());
        Ok(())
    }

    fn append(&mut self, bytes: &[u8]) -> usize {
        if !self.bytes.len().is_multiple_of(2) {
            self.bytes.push(0);
        }
        let at = self.bytes.len();
        self.bytes.extend_from_slice(bytes);
        at
    }
}

/// A string as the Amiga's Latin-1, a character it has no byte for as `?`.
fn latin1_bytes(text: &str) -> Vec<u8> {
    text.chars()
        .map(|c| u8::try_from(c as u32).unwrap_or(b'?'))
        .collect()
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
        let stride = module.format.note_bytes();
        let body = module.blocks[0].source.unwrap() + module.format.block_header();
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

#[cfg(test)]
mod writer_tests {
    use super::tests::synthetic_mmd0;
    use super::*;

    fn reparse(module: &Module) -> Module {
        Module::parse(&module.save().expect("saves")).expect("reads back")
    }

    /// A block that gains lines cannot stay where it was, so it is appended and the block table
    /// repointed. Everything else in the file has to survive that.
    #[test]
    fn a_block_can_grow() {
        let mut module = Module::parse(&synthetic_mmd0()).unwrap();
        let before = module.blocks[0].note(0, 0).unwrap();
        module.blocks[0].lines = 8;
        module.blocks[0].notes.resize(8 * 2, Note::default());
        module.blocks[0].note_mut(7, 1).unwrap().note = 30;

        let out = reparse(&module);
        assert_eq!(out.blocks[0].lines, 8);
        assert_eq!(out.blocks[0].note(7, 1).unwrap().note, 30);
        assert_eq!(
            out.blocks[0].note(0, 0).unwrap(),
            before,
            "the old cells came along"
        );
        assert_eq!(out.song.default_tempo, module.song.default_tempo);
        assert_eq!(out.samples.len(), module.samples.len());
    }

    #[test]
    fn a_new_block_can_be_added_and_played() {
        let mut module = Module::parse(&synthetic_mmd0()).unwrap();
        let mut block = Block::new(2, 4);
        block.note_mut(1, 1).unwrap().note = 25;
        module.blocks.push(block);
        module.song.sequences[0].blocks.push(1);

        let out = reparse(&module);
        assert_eq!(out.blocks.len(), 2);
        assert_eq!(out.blocks[1].lines, 4);
        assert_eq!(out.blocks[1].note(1, 1).unwrap().note, 25);
        assert_eq!(
            out.song.sequences[0].blocks,
            vec![0, 1],
            "and it is in the order"
        );
    }

    /// Appended structures have to land on even offsets: Amiga pointers are word addresses, and
    /// the replay reads words straight out of them.
    #[test]
    fn appended_structures_are_word_aligned() {
        let mut image = Image { bytes: vec![0; 5] };
        assert_eq!(image.append(&[1, 2]), 6, "padded past the odd length");
        assert_eq!(image.append(&[3, 4]), 8);
    }

    /// Growing a file rewrites the length in its header; not growing it leaves the header alone,
    /// even when the length there was wrong to begin with.
    #[test]
    fn the_length_field_follows_the_file() {
        let raw = synthetic_mmd0();
        let mut module = Module::parse(&raw).unwrap();
        assert_eq!(&module.save().unwrap()[4..8], &raw[4..8]);

        module.blocks.push(Block::new(1, 1));
        let out = module.save().unwrap();
        assert_eq!(
            u32::from_be_bytes(out[4..8].try_into().unwrap()),
            out.len() as u32
        );
    }

    #[test]
    fn an_mmd0_play_sequence_cannot_name_a_block_above_255() {
        let mut module = Module::parse(&synthetic_mmd0()).unwrap();
        module.song.sequences[0].blocks.push(300);
        assert!(matches!(module.save(), Err(Error::TooBig { .. })));
    }

    /// An `MMD0` block counts its tracks in a single byte.
    #[test]
    fn an_mmd0_block_cannot_have_more_than_255_tracks() {
        let mut module = Module::parse(&synthetic_mmd0()).unwrap();
        module.blocks.push(Block::new(300, 1));
        assert!(matches!(module.save(), Err(Error::TooBig { .. })));
    }
}

#[cfg(test)]
mod instrument_tests {
    use super::tests::synthetic_mmd0;
    use super::*;

    #[test]
    fn an_instrument_encodes_to_what_it_was_read_from() {
        let raw = synthetic_mmd0();
        let c = Cursor { data: &raw };
        let song = u32::from_be_bytes(raw[8..12].try_into().unwrap()) as usize;
        let parsed = Instrument::parse(&c, song).unwrap();
        assert_eq!(&parsed.encode()[..], &raw[song..song + 8]);
        assert_eq!(parsed.transpose, -2, "the sign survives the byte");
    }

    /// The settings a MIDI instrument needs are exactly the ones Phase 6 has to be able to write.
    #[test]
    fn instrument_settings_are_saved() {
        let mut module = Module::parse(&synthetic_mmd0()).unwrap();
        module.song.instruments[3] = Instrument {
            loop_start: 0x1234,
            loop_len: 0x0042,
            midi_channel: 3,
            midi_preset: 12,
            volume: 50,
            transpose: -7,
        };
        let out = Module::parse(&module.save().unwrap()).unwrap();
        assert_eq!(out.song.instruments[3], module.song.instruments[3]);
        assert!(out.song.instruments[3].is_midi());
        assert_eq!(
            out.song.instruments[0], module.song.instruments[0],
            "the rest untouched"
        );
    }

    /// A synthetic module with an extension block of two 18-byte instrument entries, long enough
    /// for the long MIDI preset, which starts at `preset`.
    fn with_instrument_ext(preset: u16) -> Vec<u8> {
        let mut raw = synthetic_mmd0();
        while !raw.len().is_multiple_of(4) {
            raw.push(0);
        }
        let expdata = raw.len();
        let table = expdata + 64;
        raw.resize(table + 2 * 18, 0);
        raw[32..36].copy_from_slice(&(expdata as u32).to_be_bytes());
        raw[expdata + 4..expdata + 8].copy_from_slice(&(table as u32).to_be_bytes());
        raw[expdata + 8..expdata + 10].copy_from_slice(&2u16.to_be_bytes());
        raw[expdata + 10..expdata + 12].copy_from_slice(&18u16.to_be_bytes());
        raw[table + 6..table + 8].copy_from_slice(&preset.to_be_bytes());
        raw
    }

    /// Three tracks: one named, one with only an effect group, one whose list leads out of the file.
    #[test]
    fn a_track_name_is_read_from_its_tags() {
        let mut raw = vec![0u8; 100];
        let table = raw.len() as u32;
        let lists = table + 12;
        raw[68..72].copy_from_slice(&table.to_be_bytes());
        let name = lists + 24 + 16;
        let pointers = [lists, lists + 24, 0x00FF_FFFF];
        let named = [0x8000_0001, name, 2, 5, 0, 0];
        let grouped = [3u32, 2, 0, 0];
        for word in [&pointers[..], &named, &grouped].concat() {
            raw.extend(word.to_be_bytes());
        }
        raw.extend(b"B\xE4ss\0rest");
        let names = Module::parse_track_names(&Cursor { data: &raw }, 0, 3);
        assert_eq!(names, BTreeMap::from([(0, "B\u{e4}ss".to_string())]));
        assert!(Module::parse_track_names(&Cursor { data: &raw[..60] }, 0, 3).is_empty());
    }

    #[test]
    fn a_long_midi_preset_is_saved() {
        let mut module = Module::parse(&with_instrument_ext(7)).unwrap();
        assert_eq!(module.instrument_ext[0].long_midi_preset, Some(7));
        module.instrument_ext[0].long_midi_preset = Some(300);
        let saved = module.save().unwrap();
        let out = Module::parse(&saved).unwrap();
        assert_eq!(out.instrument_ext[0].long_midi_preset, Some(300));
        assert_eq!(out.instrument_ext[1].long_midi_preset, Some(0));
        assert_eq!(saved.len(), module.image.len(), "patched in place");
    }

    /// The mixing player reads the extension's loop, so an edit to the header's has to reach it.
    #[test]
    fn an_edited_loop_is_saved_in_the_extension_too() {
        let mut module = Module::parse(&with_instrument_ext(0)).unwrap();
        let slot = &mut module.song.instruments[0];
        (slot.loop_start, slot.loop_len) = (3, 5);
        assert_eq!(module.instrument_ext[0].loop_for(slot), None);
        let out = Module::parse(&module.save().unwrap()).unwrap();
        let ext = out.instrument_ext[0];
        assert_eq!(ext.long_loop, Some((6, 10)));
        assert_eq!(ext.flags, Some(InstrumentExt::LOOP));
        assert_eq!(ext.loop_for(&out.song.instruments[0]), Some((6, 10)));

        // A header's "no loop" is one word long and the extension's none: not an edit.
        let mut raw = with_instrument_ext(0);
        let song = u32::from_be_bytes(raw[8..12].try_into().unwrap()) as usize;
        raw[song + 2..song + 4].copy_from_slice(&1u16.to_be_bytes());
        let module = Module::parse(&raw).unwrap();
        assert_eq!(module.song.instruments[0].loop_len, 1);
        assert_eq!(module.save().unwrap(), module.image);
    }
}

#[cfg(test)]
mod new_song_tests {
    use super::tests::synthetic_mmd0;
    use super::*;

    fn reparse(module: &Module) -> Module {
        Module::parse(&module.save().expect("saves")).expect("reads back")
    }

    #[test]
    fn a_new_song_is_an_empty_mmd2_that_plays() {
        let song = Module::new_song().expect("the new-song template parses");
        assert_eq!(song.format, Format::Mmd2);
        assert_eq!(song.blocks.len(), 1);
        assert_eq!((song.blocks[0].tracks, song.blocks[0].lines), (4, 64));
        assert_eq!(song.song.sequences[0].blocks, vec![0]);
        assert_eq!(song.song.sections, vec![0]);
        assert_eq!(song.song.num_tracks, 4);
        assert_eq!(song.song.default_tempo, 125);
        assert!(song.samples.iter().all(Option::is_none));
        assert_eq!(
            song.samples.len(),
            NUM_INSTRUMENTS,
            "a table of empty slots"
        );
        assert_eq!(
            song.save().unwrap(),
            song.image,
            "untouched, it saves as itself"
        );
    }

    #[test]
    fn a_song_name_is_saved_even_with_no_extension_block() {
        let mut song = Module::new_song().expect("the new-song template parses");
        song.name = Some("Première".into());
        let out = reparse(&song);
        assert_eq!(out.name.as_deref(), Some("Première"), "Latin-1 survives");
        let mut renamed = out.clone();
        renamed.name = Some("second".into());
        assert_eq!(reparse(&renamed).name.as_deref(), Some("second"));
        renamed.name = None;
        assert_eq!(reparse(&renamed).name, None);
    }

    #[test]
    fn a_new_sample_is_saved_into_the_sample_table() {
        let mut song = Module::new_song().expect("the new-song template parses");
        song.samples[2] = Some(Sample::pcm16(vec![0, 1000, -1000, i16::MAX]));
        let out = reparse(&song);
        assert_eq!(out.samples.len(), NUM_INSTRUMENTS);
        assert_eq!(out.samples[2], song.samples[2]);
        assert!(out.samples[0].is_none());
        assert_eq!(
            out.save().unwrap(),
            out.image,
            "and once saved, it stays put"
        );
    }

    #[test]
    fn a_sample_added_to_a_module_keeps_the_ones_it_had() {
        let mut module = Module::parse(&synthetic_mmd0()).unwrap();
        let first = module.samples[0].clone();
        module.samples.push(Some(Sample::pcm16(vec![7; 8])));
        let out = reparse(&module);
        assert_eq!(out.samples[0], first);
        assert_eq!(out.samples[1], module.samples[1]);
    }

    #[test]
    fn a_removed_sample_is_saved_as_an_empty_slot() {
        let mut module = Module::parse(&synthetic_mmd0()).unwrap();
        assert!(module.samples[0].is_some());
        module.samples[0] = None;
        assert!(reparse(&module).samples[0].is_none());
    }

    #[test]
    fn instrument_names_are_saved_and_read_back() {
        let mut song = Module::new_song().expect("the new-song template parses");
        song.instrument_names = vec!["kick".into(), String::new(), "Große Trommel".into()];
        let out = reparse(&song);
        assert_eq!(&out.instrument_names[..3], &song.instrument_names[..]);
        let mut renamed = out.clone();
        renamed.instrument_names[1] = "snare".into();
        let again = reparse(&renamed);
        assert_eq!(
            again.instrument_names[..3],
            ["kick", "snare", "Große Trommel"]
        );
        assert_eq!(
            again.save().unwrap(),
            again.image,
            "unchanged, it stays put"
        );
    }

    #[test]
    fn a_long_name_is_cut_to_what_the_field_holds() {
        let mut song = Module::new_song().expect("the new-song template parses");
        song.instrument_names = vec!["x".repeat(60)];
        assert_eq!(reparse(&song).instrument_names[0], "x".repeat(39));
    }

    #[test]
    fn block_and_sequence_names_and_the_annotation_are_saved() {
        let mut song = Module::new_song().expect("the new-song template parses");
        song.blocks[0].name = "intro".into();
        song.song.sequences[0].name = "main".into();
        song.annotation = Some("line one\nline two".into());
        let out = reparse(&song);
        assert_eq!(out.blocks[0].name, "intro");
        assert_eq!(out.song.sequences[0].name, "main");
        assert_eq!(out.annotation.as_deref(), Some("line one\nline two"));
        assert_eq!(out.save().unwrap(), out.image, "unchanged, it stays put");

        let mut renamed = out.clone();
        renamed.blocks[0].name = "verse".into();
        renamed.song.sequences[0].name = "a much longer sequence name than fits".into();
        renamed.annotation = None;
        let again = reparse(&renamed);
        assert_eq!(again.blocks[0].name, "verse");
        assert_eq!(
            again.song.sequences[0].name,
            "a much longer sequence name tha"
        );
        assert_eq!(again.annotation, None);
    }

    #[test]
    fn a_block_name_in_mmd0_is_refused() {
        let mut module = Module::parse(&synthetic_mmd0()).unwrap();
        module.blocks[0].name = "x".into();
        assert!(matches!(module.save(), Err(Error::Unsupported { .. })));
    }

    #[test]
    fn midi_command_3x_settings_are_saved_and_read_back() {
        let mut song = Module::new_song().expect("the new-song template parses");
        song.midi_cmd3x = vec![(0, 7), (1, 7), (2, 0x0102), (5, 0x3FFF)];
        let out = reparse(&song);
        assert_eq!(out.midi_cmd3x, song.midi_cmd3x);
        assert_eq!(out.save().unwrap(), out.image);
    }
}
