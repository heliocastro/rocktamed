// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Reader and writer for RMED, Rocktamed's own song format: `docs/src/spec/rmed-format.md`, whose
//! section numbers the comments here give. A song is a [`Module`], which is what plays, and
//! [`Extras`], which is everything MMD has no place for.
//!
//! A file comes from anyone, so nothing in it is believed before it is checked: a size is only
//! ever a limit, and whatever is wrong is an [`Error`] or a warning, never a panic.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::mmd::{
    loop_frames, Block, Format, Instrument, InstrumentExt, MidiDump, Module, Note, PlaySeq, Sample,
    SampleData, NUM_INSTRUMENTS,
};
use crate::tone::{Tone, TEMPERAMENTS};

pub const SIGNATURE: [u8; 8] = *b"\x89RMED\r\n\x1a";
const MAJOR: u16 = 1;
const MINOR: u16 = 0;

/// The most a file's chunks may unpack to, together (§7.1).
const MAX_CONTENT: usize = 2 << 30;
/// The most tracks a song may have, which is what the editor's mute and solo switches hold, and
/// the most cells all its blocks may come to.
const MAX_TRACKS: usize = 64;
const MAX_CELLS: usize = 1 << 26;
/// The longest the name of a track, a block or a play sequence may be, in characters (§5.3.2).
pub const NAME: usize = 64;
/// The identifier of a licence whose text is in the song (§5.1).
pub const CUSTOM: &str = "Custom";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    NotRmed,
    /// The file is a later major version's.
    Version(u16, u16),
    Truncated,
    /// A MUST of the specification is broken, in the chunk or part named.
    Malformed(String),
    /// A chunk this version does not know, which its writer says cannot be left out.
    Unknown(String),
    /// More than this program can hold.
    TooBig(String),
    /// What was to be written cannot be.
    Unwritable(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotRmed => write!(f, "not an RMED song"),
            Error::Version(major, minor) => {
                write!(f, "needs a program that reads RMED {major}.{minor}")
            }
            Error::Truncated => write!(f, "the file is cut short"),
            Error::Malformed(what) => write!(f, "damaged: {what}"),
            Error::Unknown(what) => write!(f, "needs a newer program: {what}"),
            Error::TooBig(what) => write!(f, "too big: {what}"),
            Error::Unwritable(what) => write!(f, "{what}"),
        }
    }
}

impl std::error::Error for Error {}

type Result<T> = std::result::Result<T, Error>;

fn malformed<T>(what: impl Into<String>) -> Result<T> {
    Err(Error::Malformed(what.into()))
}

/// What the song may be used for, as its author says (§5.1).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Licence {
    /// An SPDX identifier, or [`CUSTOM`].
    pub id: String,
    /// The whole text of a custom licence; empty for any other.
    pub text: String,
    /// Who holds the rights, and whom to credit: `2026 Name`. May be empty.
    pub copyright: String,
}

/// The SPDX identifiers a song may be given: the list of 2026-11-25, without the deprecated ones.
pub fn licences() -> impl Iterator<Item = &'static str> {
    include_str!("spdx.txt")
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
}

impl Licence {
    /// What stops this licence from being written into a song, if anything (§5.1.1, §5.1.3).
    pub fn problem(&self) -> Option<String> {
        if self.id == CUSTOM {
            if self.text.trim().is_empty() {
                return Some("a Custom licence needs its text".into());
            }
        } else if !licences().any(|id| id == self.id) {
            return Some(format!("{:?} is not an SPDX licence identifier", self.id));
        }
        None
    }
}

/// Where a file outside the song is, and how to know it again (§6).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Location {
    pub name: String,
    pub relative: Option<String>,
    pub absolute: Option<String>,
    pub size: Option<u64>,
    pub crc: Option<u32>,
}

impl Location {
    /// The location of the file at `path`, for a song in the folder `song`. `known` is what was
    /// found of the same file before: its CRC stands while the size does, so that a font of a
    /// gigabyte is not read again on every save.
    pub fn of(path: &Path, song: &Path, known: Option<&Location>) -> Location {
        let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        let song = std::path::absolute(song).unwrap_or_else(|_| song.to_path_buf());
        let size = std::fs::metadata(&absolute).ok().map(|m| m.len());
        let crc = match known {
            Some(k) if k.size == size && k.crc.is_some() => k.crc,
            _ => std::fs::read(&absolute).ok().map(|b| crc32(&[&b])),
        };
        Location {
            name: absolute
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            relative: relative(&absolute, &song),
            absolute: Some(absolute.to_string_lossy().into_owned()),
            size,
            crc,
        }
    }

    /// The file this names, for a song in the folder `song`, and whether it is another than the
    /// song was made with (§6.1, §6.2). One found by its name in `folders` is always the same.
    /// `None` when there is none.
    pub fn find(&self, song: &Path, folders: &[PathBuf]) -> Option<(PathBuf, bool)> {
        self.find_at_path(song).or_else(|| {
            // Its last part alone: a song does not choose folders here.
            let name = self
                .name
                .rsplit(['/', '\\'])
                .next()
                .filter(|n| *n != "..")?;
            let (size, crc) = (self.size?, self.crc?);
            let here = folders.iter().map(|f| f.join(name)).find(|p| {
                std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() == size)
                    && std::fs::read(p).is_ok_and(|b| crc32(&[&b]) == crc)
            })?;
            Some((here, false))
        })
    }

    fn find_at_path(&self, song: &Path) -> Option<(PathBuf, bool)> {
        let relative = self.relative.as_ref().map(|r| song.join(r));
        let absolute = self.absolute.as_ref().map(PathBuf::from);
        let path = [relative, absolute]
            .into_iter()
            .flatten()
            .find(|p| p.is_file())?;
        let size = std::fs::metadata(&path).ok().map(|m| m.len());
        let differs = (self.size.is_some() && self.size != size)
            || self
                .crc
                .is_some_and(|crc| std::fs::read(&path).is_ok_and(|b| crc32(&[&b]) != crc));
        // Without the `..` a relative path leaves in the middle.
        let mut plain = PathBuf::new();
        for part in path.components() {
            match part {
                std::path::Component::ParentDir => {
                    plain.pop();
                }
                part => plain.push(part),
            }
        }
        // Not the same file where a folder on the way is a link.
        let path = if plain.is_file() { plain } else { path };
        Some((path, differs))
    }
}

/// `path` as seen from the folder `from`, with `/` between folders; `None` across volumes.
fn relative(path: &Path, from: &Path) -> Option<String> {
    let (path, from): (Vec<_>, Vec<_>) = (path.components().collect(), from.components().collect());
    let same = path.iter().zip(&from).take_while(|(a, b)| a == b).count();
    if same == 0 {
        return None;
    }
    let up = std::iter::repeat_n("..".to_string(), from.len() - same);
    let down = path[same..]
        .iter()
        .map(|c| c.as_os_str().to_string_lossy().into_owned());
    Some(up.chain(down).collect::<Vec<_>>().join("/"))
}

/// A plugin and what it remembers (§5.8).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plugin {
    /// 1 for VST3.
    pub api: u8,
    pub class_id: Option<String>,
    pub name: Option<String>,
    pub vendor: Option<String>,
    pub version: Option<String>,
    pub path: Option<String>,
    pub component: Option<Arc<Vec<u8>>>,
    pub controller: Option<Arc<Vec<u8>>>,
    pub patch: Option<String>,
}

/// How a MIDI instrument is addressed, beyond its channel (§5.6.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Address {
    /// 1 to 16.
    pub group: u8,
    /// Send MIDI 1.0 even to a device that takes 2.0.
    pub midi1: bool,
    /// 14 bits, the MSB in bits 7 to 13.
    pub bank: Option<u16>,
}

impl Default for Address {
    fn default() -> Self {
        Address {
            group: 1,
            midi1: false,
            bank: None,
        }
    }
}

/// What a slot plays that the module does not say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Voice {
    /// A MIDI device, by name and by Product Instance Id.
    Device {
        name: String,
        id: Option<String>,
        address: Address,
    },
    Font {
        location: Location,
        bank: u16,
        program: u8,
        tone: Tone,
    },
    Plugin {
        plugin: Plugin,
        address: Address,
    },
    /// One track of an FM-1 running SLOOP.
    Sloop {
        port: String,
        track: u8,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Take {
    /// None when only the offset is set and nothing is recorded yet.
    pub location: Option<Location>,
    /// How many milliseconds earlier it is mixed in.
    pub offset: i32,
}

/// Everything in a song that a [`Module`] has no place for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Extras {
    /// The format the song was imported from, and its flags as they were (§5.1).
    pub origin: Option<String>,
    pub flags: Option<Vec<u8>>,
    pub licence: Option<Licence>,
    /// By track, from 0.
    pub track_names: BTreeMap<usize, String>,
    pub colors: BTreeMap<usize, [u8; 3]>,
    /// By slot, from 0.
    pub voices: BTreeMap<usize, Voice>,
    pub take: Option<Take>,
    /// Chunks this version does not know and may copy, whole, header and all (§3.4).
    pub kept: Vec<Vec<u8>>,
}

/// A song as read, with what is wrong in it that did not stop it from being read.
#[derive(Debug, Clone)]
pub struct Rmed {
    pub module: Module,
    pub extras: Extras,
    pub warnings: Vec<String>,
}

/// The name of a track, a block or a play sequence as it may be written: one line, no longer than
/// [`NAME`], and none at all for one of white space (§5.3.2).
pub fn short_name(text: &str) -> Option<String> {
    let name: String = text
        .chars()
        .filter(|c| !c.is_control())
        .take(NAME)
        .collect();
    (!name.trim().is_empty()).then_some(name)
}

// -- bytes ---------------------------------------------------------------------------------------

/// CRC-32 of the parts one after another (§3.5).
fn crc32(parts: &[&[u8]]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0u32; 256];
        let mut i = 0;
        while i < 256 {
            let mut c = i as u32;
            let mut k = 0;
            while k < 8 {
                c = (c >> 1) ^ (0xEDB8_8320 & (c & 1).wrapping_neg());
                k += 1;
            }
            table[i] = c;
            i += 1;
        }
        table
    };
    !parts
        .iter()
        .flat_map(|p| p.iter())
        .fold(!0, |c, b| TABLE[(c as u8 ^ b) as usize] ^ (c >> 8))
}

fn delta8(data: &[u8]) -> Vec<u8> {
    let mut last = 0;
    data.iter()
        .map(|&b| b.wrapping_sub(std::mem::replace(&mut last, b)))
        .collect()
}

fn undelta8(data: &mut [u8]) {
    let mut last = 0u8;
    for b in data {
        last = last.wrapping_add(*b);
        *b = last;
    }
}

fn delta16(data: &[u8]) -> Vec<u8> {
    let (words, rest) = data.as_chunks::<2>();
    let mut out = vec![0; data.len()];
    let mut last = 0;
    for (i, w) in words.iter().enumerate() {
        let v = u16::from_le_bytes(*w);
        let [low, high] = v
            .wrapping_sub(std::mem::replace(&mut last, v))
            .to_le_bytes();
        out[i] = low;
        out[words.len() + i] = high;
    }
    out[words.len() * 2..].copy_from_slice(rest);
    out
}

fn undelta16(data: &[u8]) -> Vec<u8> {
    let n = data.len() / 2;
    let mut out = Vec::with_capacity(data.len());
    let mut last = 0u16;
    for i in 0..n {
        last = last.wrapping_add(u16::from_le_bytes([data[i], data[n + i]]));
        out.extend(last.to_le_bytes());
    }
    out.extend(&data[n * 2..]);
    out
}

// -- writing -------------------------------------------------------------------------------------

/// A field list being written (§4.3).
#[derive(Default)]
struct List(Vec<u8>);

impl List {
    fn put(&mut self, tag: u16, value: &[u8]) -> &mut Self {
        self.0.extend(tag.to_le_bytes());
        self.0.extend((value.len() as u32).to_le_bytes());
        self.0.extend(value);
        self
    }

    fn text(&mut self, tag: u16, value: &str) -> &mut Self {
        if !value.is_empty() {
            self.put(tag, value.as_bytes());
        }
        self
    }

    fn some(&mut self, tag: u16, value: &Option<String>) -> &mut Self {
        self.text(tag, value.as_deref().unwrap_or_default())
    }

    fn u8(&mut self, tag: u16, value: u8) -> &mut Self {
        self.put(tag, &[value])
    }

    fn u16(&mut self, tag: u16, value: u16) -> &mut Self {
        self.put(tag, &value.to_le_bytes())
    }

    fn u32(&mut self, tag: u16, value: u32) -> &mut Self {
        self.put(tag, &value.to_le_bytes())
    }

    fn list(&mut self, tag: u16, build: impl FnOnce(&mut List)) -> &mut Self {
        let mut list = List::default();
        build(&mut list);
        self.put(tag, &list.0)
    }

    fn u16s(&mut self, tag: u16, values: &[u16]) -> &mut Self {
        let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
        self.put(tag, &bytes)
    }
}

/// One chunk, compressed when that makes it smaller (§3, §4.1.2).
fn chunk(kind: &[u8; 4], id: u32, flags: u8, filter: u8, content: &[u8]) -> Vec<u8> {
    let filtered = match filter {
        1 => Some(delta8(content)),
        2 => Some(delta16(content)),
        _ => None,
    };
    let packed = miniz_oxide::deflate::compress_to_vec(filtered.as_deref().unwrap_or(content), 6);
    let (codec, filter, stored) = if packed.len() < content.len() {
        (1, filter, &packed[..])
    } else {
        (0, 0, content)
    };
    let mut head = [0u8; 32];
    head[0..4].copy_from_slice(kind);
    head[4..8].copy_from_slice(&id.to_le_bytes());
    head[8] = flags;
    head[9] = codec;
    head[10] = filter;
    head[16..24].copy_from_slice(&(stored.len() as u64).to_le_bytes());
    head[24..32].copy_from_slice(&(content.len() as u64).to_le_bytes());
    let crc = crc32(&[&head, content]);
    head[12..16].copy_from_slice(&crc.to_le_bytes());
    [&head[..], stored].concat()
}

const REQUIRED: u8 = 1;
const COPYABLE: u8 = 2;

/// The `DATA` chunks being gathered while the others are written.
#[derive(Default)]
struct Bulk(Vec<Vec<u8>>);

impl Bulk {
    fn add(&mut self, filter: u8, bytes: &[u8]) -> u32 {
        let id = self.0.len() as u32 + 1;
        self.0.push(chunk(b"DATA", id, REQUIRED, filter, bytes));
        id
    }
}

/// The song as a file.
pub fn write(module: &Module, extras: &Extras) -> Result<Vec<u8>> {
    let mut bulk = Bulk::default();
    let mut chunks = vec![
        info(module, extras)?,
        chunk(b"SONG", 0, REQUIRED, 0, &song(module).0),
        chunk(b"TRAK", 0, REQUIRED, 0, &tracks(module, extras).0),
        chunk(b"SEQS", 0, REQUIRED, 0, &sequences(module).0),
    ];
    if module.blocks.is_empty() {
        return Err(Error::Unwritable("a song needs a block".into()));
    }
    for (i, block) in module.blocks.iter().enumerate() {
        chunks.push(chunk(
            b"PATT",
            i as u32 + 1,
            REQUIRED,
            0,
            &pattern(block)?.0,
        ));
    }

    let mut fonts: Vec<(&Location, u32)> = Vec::new();
    let mut plugins = 0;
    let mut named = Vec::new();
    for slot in 0..NUM_INSTRUMENTS {
        let mut list = List::default();
        let voice = extras.voices.get(&slot);
        let link = match voice {
            Some(Voice::Font { location, .. }) => {
                match fonts.iter().find(|(l, _)| *l == location) {
                    Some((_, id)) => *id,
                    None => {
                        let id = fonts.len() as u32 + 1;
                        fonts.push((location, id));
                        let mut list = List::default();
                        list.list(1, |l| self::location(location, l));
                        named.push(chunk(b"FONT", id, REQUIRED, 0, &list.0));
                        id
                    }
                }
            }
            Some(Voice::Plugin { plugin, .. }) => {
                plugins += 1;
                let list = plugin_list(plugin, &mut bulk)?;
                named.push(chunk(b"PLUG", plugins, REQUIRED, 0, &list.0));
                plugins
            }
            _ => 0,
        };
        if instrument(module, slot, voice, link, &mut bulk, &mut list) {
            chunks.push(chunk(b"INST", slot as u32 + 1, REQUIRED, 0, &list.0));
        }
    }
    named.sort_by_key(|c| c[0..4] != *b"FONT");
    chunks.extend(named);

    let mut midi = List::default();
    for (i, (kind, number)) in module.midi_cmd3x.iter().enumerate().take(15) {
        let [low, high] = number.to_le_bytes();
        midi.put(1, &[0x31 + i as u8, *kind, low, high]);
    }
    for dump in &module.midi_dumps {
        let id = bulk.add(0, &dump.data);
        midi.list(2, |l| {
            l.text(1, &dump.name).u32(2, id);
        });
    }
    if !midi.0.is_empty() {
        chunks.push(chunk(b"MIDI", 0, REQUIRED, 0, &midi.0));
    }
    if let Some(take) = extras.take.as_ref().filter(|t| **t != Take::default()) {
        let mut list = List::default();
        if let Some(l) = &take.location {
            list.list(1, |list| location(l, list));
        }
        list.put(3, &take.offset.to_le_bytes());
        chunks.push(chunk(b"TAKE", 0, 0, 0, &list.0));
    }
    chunks.extend(extras.kept.iter().cloned());
    chunks.append(&mut bulk.0);

    let mut out = SIGNATURE.to_vec();
    out.extend(MAJOR.to_le_bytes());
    out.extend(MINOR.to_le_bytes());
    out.extend(crc32(&[&out]).to_le_bytes());
    let mut end = List::default();
    end.u32(1, chunks.len() as u32);
    for c in &chunks {
        out.extend(c);
    }
    out.extend(chunk(b"END ", 0, REQUIRED, 0, &end.0));
    Ok(out)
}

fn info(module: &Module, extras: &Extras) -> Result<Vec<u8>> {
    let mut list = List::default();
    list.some(1, &module.name)
        .some(2, &module.annotation)
        .text(3, concat!("Rocktamed ", env!("CARGO_PKG_VERSION")));
    let imported = match module.format {
        Format::Mmd0 => Some("MMD0"),
        Format::Mmd1 => Some("MMD1"),
        Format::Mmd2 => Some("MMD2"),
        Format::Mmd3 => Some("MMD3"),
        Format::Mod => Some("MOD"),
        Format::Med(2) => Some("MED2"),
        Format::Med(3) => Some("MED3"),
        Format::Med(_) => Some("MED4"),
        Format::Rmed => None,
    };
    match imported {
        Some("MOD") => {
            list.text(4, "MOD");
        }
        Some(name) => {
            let song = &module.song;
            let mut flags = vec![song.flags, song.flags2];
            flags.extend(song.flags3.to_le_bytes());
            list.text(4, name).put(5, &flags);
        }
        None => {
            list.some(4, &extras.origin);
            if let Some(flags) = &extras.flags {
                list.put(5, flags);
            }
        }
    }
    if let Some(licence) = &extras.licence {
        if licence.id.is_empty() {
            return Err(Error::Unwritable("a licence needs an identifier".into()));
        }
        list.list(6, |l| {
            l.text(1, &licence.id);
            if licence.id == CUSTOM {
                // Plain text: LF and tab are the only control characters in it (§5.1.3).
                let text: String = licence
                    .text
                    .chars()
                    .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
                    .collect();
                l.text(2, &text);
            }
            l.text(3, &licence.copyright);
        });
    }
    Ok(chunk(b"INFO", 0, COPYABLE, 0, &list.0))
}

fn song(module: &Module) -> List {
    let s = &module.song;
    let echo = match s.mix_echo_type {
        kind @ (1 | 2) if s.mix_echo_len != 0 => kind,
        _ => 0,
    };
    let mut list = List::default();
    list.u8(1, s.flags2 >> 7)
        .u16(2, s.default_tempo)
        .u8(3, s.flags2 >> 5 & 1)
        .u8(4, (s.flags2 & 0x1F) + 1)
        .u8(5, s.tempo2.max(1))
        .u8(6, s.play_transpose as u8)
        .u8(7, s.master_volume)
        .u8(8, s.flags & 1)
        .u8(9, s.flags >> 4 & 1)
        .u8(10, s.flags >> 5 & 1)
        .u16(16, s.mix_channels)
        .u16(17, s.mix_volume)
        .u8(18, s.flags3 as u8 & 1)
        .u8(19, s.flags3 as u8 >> 1 & 1)
        .u8(20, echo)
        .u8(21, s.mix_echo_depth)
        .u16(22, s.mix_echo_len)
        .u8(23, s.mix_stereo_sep.clamp(-4, 4) as u8);
    list
}

fn tracks(module: &Module, extras: &Extras) -> List {
    let song = &module.song;
    let mut list = List::default();
    list.u16(1, song.num_tracks.max(1));
    for track in 0..MAX_TRACKS {
        let mut entry = List::default();
        if track < song.num_tracks as usize {
            if let Some(&volume) = song.track_volumes.get(track).filter(|v| **v != 64) {
                entry.u8(2, volume);
            }
            if let Some(&pan) = song.track_pans.get(track).filter(|p| **p != 0) {
                entry.u8(3, pan.clamp(-16, 16) as u8);
            }
        }
        if let Some(color) = extras.colors.get(&track) {
            entry.put(4, color);
        }
        if let Some(name) = extras.track_names.get(&track).and_then(|n| short_name(n)) {
            entry.text(5, &name);
        }
        if !entry.0.is_empty() {
            list.list(2, |l| {
                l.u16(1, track as u16).0.extend(&entry.0);
            });
        }
    }
    list
}

fn sequences(module: &Module) -> List {
    let mut list = List::default();
    for seq in &module.song.sequences {
        list.list(1, |l| {
            l.text(1, &short_name(&seq.name).unwrap_or_default())
                .u16s(2, &seq.blocks);
        });
    }
    if !module.song.sections.is_empty() {
        list.u16s(2, &module.song.sections);
    }
    list
}

/// Cells of `size` bytes by track, then byte, then line (§5.5.2).
fn planar(tracks: usize, lines: usize, size: usize, byte: impl Fn(usize, usize) -> u8) -> Vec<u8> {
    let mut out = Vec::with_capacity(tracks * lines * size);
    for track in 0..tracks {
        for b in 0..size {
            out.extend((0..lines).map(|line| byte(line * tracks + track, b)));
        }
    }
    out
}

fn pattern(block: &Block) -> Result<List> {
    // A block the module's table has no pointer for has no size at all.
    let (tracks, lines) = (block.tracks.max(1) as usize, block.lines.max(1) as usize);
    if tracks > MAX_TRACKS {
        return Err(Error::TooBig(format!("a block of {tracks} tracks")));
    }
    let mut list = List::default();
    list.text(1, &short_name(&block.name).unwrap_or_default())
        .u16(2, tracks as u16)
        .u32(3, lines as u32);
    if block.notes.iter().any(|n| !n.is_empty()) {
        let cells = planar(tracks, lines, 4, |at, b| {
            let n = block.notes.get(at).copied().unwrap_or_default();
            [n.note, n.instrument, n.command, n.data][b]
        });
        list.put(4, &cells);
    }
    for page in &block.pages {
        let cells = planar(tracks, lines, 2, |at, b| {
            let (command, data) = page.get(at).copied().unwrap_or_default();
            [command, data][b]
        });
        list.put(5, &cells);
    }
    let events: Vec<u8> = block
        .events
        .iter()
        .filter(|e| (e.line as usize) < lines && (e.track as usize) < tracks)
        .flat_map(|e| {
            let place = e.line as u64 | (e.track as u64) << 32 | (e.position as u64) << 48;
            let words = e.words[0] as u64 | (e.words[1] as u64) << 32;
            [place.to_le_bytes(), words.to_le_bytes()]
        })
        .flatten()
        .collect();
    if !events.is_empty() {
        list.put(6, &events);
    }
    Ok(list)
}

/// Fill `list` with the slot's settings; false when there is nothing to say about it.
fn instrument(
    module: &Module,
    slot: usize,
    voice: Option<&Voice>,
    link: u32,
    bulk: &mut Bulk,
    list: &mut List,
) -> bool {
    let header = module
        .song
        .instruments
        .get(slot)
        .copied()
        .unwrap_or(Instrument {
            volume: 64,
            ..Instrument::default()
        });
    let ext = module.instrument_ext.get(slot).copied().unwrap_or_default();
    let name = module.instrument_names.get(slot).map_or("", |n| n.as_str());
    let sample = module.samples.get(slot).and_then(Option::as_ref);
    let midi = header.is_midi();
    let kind = match (voice, sample.map(|s| &s.data)) {
        (Some(Voice::Device { .. }), _) => 4,
        (Some(Voice::Font { .. }), _) => 5,
        (Some(Voice::Plugin { .. }), _) => 6,
        (Some(Voice::Sloop { .. }), _) => 7,
        (None, _) if midi => 4,
        (None, None) => 0,
        (None, Some(SampleData::Synth(_))) => 2,
        (None, Some(SampleData::Hybrid(_))) => 3,
        (None, Some(_)) => 1,
    };
    if !name.is_empty() {
        list.text(1, name);
    }
    list.u8(2, kind);
    let bare = list.0.len();
    if header.volume != 64 {
        list.u8(3, header.volume);
    }
    for (tag, value) in [
        (4, header.transpose as u8),
        (5, ext.finetune.clamp(-8, 7) as u8),
        (6, ext.hold),
        (7, ext.decay),
    ] {
        if value != 0 {
            list.u8(tag, value);
        }
    }
    if let Some(sample) = sample {
        audio(sample, kind, bulk, list);
        let mixing = module.song.flags2 & 0x80 != 0;
        let (start, len, ping_pong) = loop_frames(mixing, module.instrument_ext.get(slot), &header);
        if len != 0 {
            list.u8(20, if ping_pong { 2 } else { 1 })
                .u32(21, start as u32)
                .u32(22, len as u32);
        }
    }
    if midi {
        list.u8(32, header.midi_channel.min(16));
        let preset = ext
            .long_midi_preset
            .unwrap_or(header.midi_preset as i8 as i16 as u16);
        if preset != 0 {
            list.u16(35, preset);
        }
        if ext.suppress_midi_off == Some(true) {
            list.u8(37, 1);
        }
        if ext.flags.is_some_and(|f| f & InstrumentExt::HUNDREDS != 0) {
            list.u8(40, 1);
        }
    }
    let address = |list: &mut List, a: &Address| {
        if a.group != 1 {
            list.u8(33, a.group);
        }
        if a.midi1 {
            list.u8(34, 1);
        }
        if let Some(bank) = a.bank {
            list.u16(36, bank);
        }
    };
    match voice {
        Some(Voice::Device {
            name,
            id,
            address: a,
        }) => {
            address(list, a);
            list.list(38, |l| {
                l.text(1, name).some(2, id);
            });
        }
        Some(Voice::Plugin { address: a, .. }) => {
            address(list, a);
            list.u32(64, link);
        }
        Some(Voice::Sloop { port, track }) => {
            list.list(38, |l| {
                l.text(1, port);
            })
            .u8(39, *track);
        }
        Some(Voice::Font {
            bank,
            program,
            tone,
            ..
        }) => {
            list.u32(48, link).u16(49, *bank).u8(50, *program);
            if midi {
                list.u8(52, 1);
            }
            if *tone != Tone::default() {
                list.list(51, |l| tone_list(tone, l));
            }
        }
        None => {}
    }
    kind != 0 || !name.is_empty() || list.0.len() > bare
}

/// A sample's bytes into a `DATA` chunk of its own, and what they are (§5.6.1).
fn audio(sample: &Sample, kind: u8, bulk: &mut Bulk, list: &mut List) {
    let bytes = |data: &SampleData| -> Vec<u8> {
        match data {
            SampleData::Pcm8(d) | SampleData::MultiOctave { data: d, .. } => {
                d.iter().map(|&v| v as u8).collect()
            }
            SampleData::Pcm16(d) => d.iter().flat_map(|v| v.to_le_bytes()).collect(),
            SampleData::Synth(d) | SampleData::Hybrid(d) => d.clone(),
        }
    };
    let mut data = bytes(&sample.data);
    let (format, octaves) = match &sample.data {
        SampleData::Pcm8(_) => (1, 0),
        SampleData::MultiOctave { octaves, .. } => (1, *octaves),
        SampleData::Pcm16(_) => (2, 0),
        // A slot of another kind that also has a synthetic payload does not play it, and has
        // nowhere to say which of the two it is.
        _ if !matches!(kind, 2 | 3) => return,
        _ => {
            list.u32(16, bulk.add(0, &data));
            return;
        }
    };
    // A right half of another length plays nowhere, and the left then plays on both sides.
    let right = sample
        .right
        .as_ref()
        .map(bytes)
        .filter(|r| r.len() == data.len());
    let channels = 1 + right.is_some() as u8;
    data.extend(right.unwrap_or_default());
    list.u32(16, bulk.add(format, &data));
    for (tag, value, default) in [(17, format, 1), (18, channels, 1), (19, octaves, 0)] {
        if value != default {
            list.u8(tag, value);
        }
    }
}

fn tone_list(t: &Tone, list: &mut List) {
    list.u8(1, t.gain as u8)
        .u16(2, t.pitch)
        .u8(3, t.curve as u8)
        .u8(4, t.temper as u8)
        .u8(5, t.temperament)
        .u8(6, t.tonality)
        .u8(7, t.reverb as u8)
        .put(
            8,
            &[
                t.reverb_level,
                t.reverb_size,
                t.reverb_width,
                t.reverb_damping,
            ],
        )
        .u8(9, t.chorus as u8)
        .put(10, &[t.chorus_level, t.chorus_depth, t.chorus_frequency]);
}

fn location(l: &Location, list: &mut List) {
    list.text(1, &l.name)
        .some(2, &l.relative)
        .some(3, &l.absolute);
    if let Some(size) = l.size {
        list.put(4, &size.to_le_bytes());
    }
    if let Some(crc) = l.crc {
        list.u32(5, crc);
    }
}

fn plugin_list(p: &Plugin, bulk: &mut Bulk) -> Result<List> {
    if p.class_id.is_none() && (p.component.is_some() || p.controller.is_some()) {
        return Err(Error::Unwritable(
            "a plugin's state without its class ID".into(),
        ));
    }
    let mut list = List::default();
    list.u8(1, p.api)
        .some(2, &p.class_id)
        .some(3, &p.name)
        .some(4, &p.vendor)
        .some(5, &p.version)
        .some(6, &p.path);
    for (tag, state) in [(7, &p.component), (8, &p.controller)] {
        if let Some(state) = state {
            list.u32(tag, bulk.add(0, state));
        }
    }
    list.some(9, &p.patch);
    Ok(list)
}

// -- reading -------------------------------------------------------------------------------------

/// A field list being read: every field by tag, in the order they came (§4.3).
struct Fields<'a> {
    what: String,
    fields: HashMap<u16, Vec<&'a [u8]>>,
}

impl<'a> Fields<'a> {
    /// `known` are the tags the caller understands, `repeats` those that may come again.
    fn new(what: &str, mut data: &'a [u8], known: &[u16], repeats: &[u16]) -> Result<Self> {
        let mut fields: HashMap<u16, Vec<&[u8]>> = HashMap::new();
        while !data.is_empty() {
            let Some((head, rest)) = data.split_first_chunk::<6>() else {
                return malformed(format!("{what}: a field is cut short"));
            };
            let raw = u16::from_le_bytes([head[0], head[1]]);
            let len = u32::from_le_bytes([head[2], head[3], head[4], head[5]]) as usize;
            let Some((value, rest)) = rest.split_at_checked(len) else {
                return malformed(format!("{what}: field {} runs past the end", raw & 0x7FFF));
            };
            data = rest;
            let tag = raw & 0x7FFF;
            if !known.contains(&tag) {
                if raw & 0x8000 != 0 {
                    return Err(Error::Unknown(format!("{what}, field {tag}")));
                }
                continue;
            }
            let values = fields.entry(tag).or_default();
            if !values.is_empty() && !repeats.contains(&tag) {
                return malformed(format!("{what}: field {tag} twice"));
            }
            values.push(value);
        }
        Ok(Fields {
            what: what.into(),
            fields,
        })
    }

    fn get(&self, tag: u16) -> Option<&'a [u8]> {
        self.all(tag).first().copied()
    }

    fn all(&self, tag: u16) -> &[&'a [u8]] {
        self.fields.get(&tag).map_or(&[], Vec::as_slice)
    }

    fn fixed<const N: usize>(&self, tag: u16) -> Result<Option<[u8; N]>> {
        match self.get(tag) {
            None => Ok(None),
            Some(v) => match v.first_chunk::<N>() {
                Some(v) => Ok(Some(*v)),
                None => malformed(format!("{}: field {tag} is too short", self.what)),
            },
        }
    }

    fn u8(&self, tag: u16) -> Result<Option<u8>> {
        Ok(self.fixed::<1>(tag)?.map(|b| b[0]))
    }

    fn bool(&self, tag: u16) -> Result<Option<bool>> {
        Ok(self.u8(tag)?.map(|v| v != 0))
    }

    fn u16(&self, tag: u16) -> Result<Option<u16>> {
        Ok(self.fixed(tag)?.map(u16::from_le_bytes))
    }

    fn u32(&self, tag: u16) -> Result<Option<u32>> {
        Ok(self.fixed(tag)?.map(u32::from_le_bytes))
    }

    /// A field the specification says is always there.
    fn always<T>(&self, tag: u16, value: Option<T>) -> Result<T> {
        value.map_or_else(
            || malformed(format!("{}: field {tag} is missing", self.what)),
            Ok,
        )
    }

    fn text(&self, tag: u16) -> Result<Option<String>> {
        match self.get(tag) {
            None => Ok(None),
            Some(v) => match std::str::from_utf8(v) {
                Ok(v) => Ok(Some(v.to_string())),
                Err(_) => malformed(format!("{}: field {tag} is not text", self.what)),
            },
        }
    }

    fn u16s(&self, tag: u16) -> Vec<u16> {
        self.get(tag)
            .unwrap_or_default()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_le_bytes(*b))
            .collect()
    }
}

type Id = ([u8; 4], u32);

/// The chunks of a file, unpacked and checked, and those to be kept as they are.
struct Chunks {
    content: BTreeMap<Id, Vec<u8>>,
    kept: Vec<Vec<u8>>,
    warnings: Vec<String>,
}

const KNOWN: [&[u8; 4]; 12] = [
    b"INFO", b"SONG", b"TRAK", b"SEQS", b"PATT", b"INST", b"FONT", b"PLUG", b"MIDI", b"TAKE",
    b"DATA", b"END ",
];

/// Whether these bytes start as an RMED song does.
pub fn is_rmed(data: &[u8]) -> bool {
    data.starts_with(&SIGNATURE)
}

fn chunks(data: &[u8]) -> Result<Chunks> {
    if !is_rmed(data) {
        return Err(Error::NotRmed);
    }
    let head = data.first_chunk::<16>().ok_or(Error::Truncated)?;
    let half = |at: usize| u16::from_le_bytes([head[at], head[at + 1]]);
    if crc32(&[&head[..12]]).to_le_bytes() != head[12..] {
        return malformed("the file header");
    }
    if half(8) != MAJOR {
        return Err(Error::Version(half(8), half(10)));
    }

    let mut out = Chunks {
        content: BTreeMap::new(),
        kept: Vec::new(),
        warnings: Vec::new(),
    };
    let mut rest = &data[16..];
    let mut room = MAX_CONTENT;
    let mut count = 0u32;
    let mut seen = std::collections::BTreeSet::new();
    loop {
        let (head, after) = rest.split_first_chunk::<32>().ok_or(Error::Truncated)?;
        let word = |at: usize| u64::from_le_bytes(head[at..at + 8].try_into().expect("8 bytes"));
        let kind: [u8; 4] = head[0..4].try_into().expect("4 bytes");
        let id = u32::from_le_bytes(head[4..8].try_into().expect("4 bytes"));
        let name = format!("{} {id}", kind.escape_ascii());
        let stored = usize::try_from(word(16))
            .ok()
            .and_then(|n| after.split_at_checked(n));
        let (stored, next) = stored.ok_or(Error::Truncated)?;
        let whole = &rest[..32 + stored.len()];
        rest = next;
        if !seen.insert((kind, id)) {
            return malformed(format!("{name} is there twice"));
        }

        let [flags, codec, filter] = [head[8], head[9], head[10]];
        let required = flags & REQUIRED != 0;
        let known = KNOWN.contains(&&kind);
        let readable = flags & !3 == 0 && codec <= 1 && filter <= 2;
        let mut keep = |out: &mut Chunks| {
            if required {
                return Err(Error::Unknown(name.clone()));
            }
            if flags & COPYABLE != 0 {
                out.kept.push(whole.to_vec());
            }
            // One of a known type, written in a way that is not, is missed even if it is kept.
            if known || flags & COPYABLE == 0 {
                out.warnings
                    .push(format!("{name} is of a later version, and left out"));
            }
            count += 1;
            Ok(())
        };
        if !readable {
            // Nothing in it can be checked, not even the checksum.
            keep(&mut out)?;
            continue;
        }

        let size = usize::try_from(word(24)).unwrap_or(usize::MAX);
        if size > room {
            return Err(Error::TooBig(name));
        }
        let content = unpack(stored, codec, filter, size).filter(|content| {
            room -= content.len();
            let mut bare = *head;
            bare[12..16].fill(0);
            crc32(&[&bare, content]).to_le_bytes() == head[12..16]
        });
        match content {
            Some(content) if kind == *b"END " => {
                let end = Fields::new("END", &content, &[1], &[])?;
                if end.always(1, end.u32(1)?)? != count {
                    return malformed("chunks are missing");
                }
                return Ok(out);
            }
            Some(_) if !known => {
                keep(&mut out)?;
                continue;
            }
            Some(content) => {
                out.content.insert((kind, id), content);
            }
            None if kind == *b"DATA" || !required => {
                out.warnings
                    .push(format!("{name} is damaged, and left out"));
            }
            None => return malformed(name),
        }
        count += 1;
    }
}

/// A chunk's content, or `None` if it does not come to exactly `size` bytes. Grows its output as
/// it goes: `size` is only where it stops.
fn unpack(stored: &[u8], codec: u8, filter: u8, size: usize) -> Option<Vec<u8>> {
    let mut content = match codec {
        0 if stored.len() == size => stored.to_vec(),
        1 => miniz_oxide::inflate::decompress_to_vec_with_limit(stored, size).ok()?,
        _ => return None,
    };
    if content.len() != size {
        return None;
    }
    match filter {
        1 => undelta8(&mut content),
        2 => content = undelta16(&content),
        _ => {}
    }
    Some(content)
}

/// Read a song.
pub fn read(data: &[u8]) -> Result<Rmed> {
    let mut file = chunks(data)?;
    let mut warnings = std::mem::take(&mut file.warnings);
    let mut module = Module::empty(Format::Rmed);
    let mut extras = Extras {
        kept: std::mem::take(&mut file.kept),
        ..Extras::default()
    };
    let one = |kind: &[u8; 4]| file.content.get(&(*kind, 0)).map(Vec::as_slice);
    let must = |kind: &[u8; 4]| {
        one(kind).map_or_else(
            || malformed(format!("there is no {}", kind.escape_ascii())),
            Ok,
        )
    };

    if let Some(info) = one(b"INFO") {
        if let Err(e) = read_info(info, &mut module, &mut extras, &mut warnings) {
            warnings.push(e.to_string());
        }
    }
    read_song(must(b"SONG")?, &mut module)?;
    read_tracks(must(b"TRAK")?, &mut module, &mut extras)?;
    read_sequences(must(b"SEQS")?, &mut module)?;

    let mut cells = 0;
    for (&(kind, id), content) in &file.content {
        if kind != *b"PATT" {
            continue;
        }
        if id as usize != module.blocks.len() + 1 {
            return malformed(format!("block {} is missing", module.blocks.len()));
        }
        module.blocks.push(read_pattern(id, content, &mut cells)?);
    }
    if module.blocks.is_empty() {
        return malformed("there are no blocks");
    }

    module.song.instruments = vec![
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
    let mut plugins = Vec::new();
    for (&(kind, id), content) in &file.content {
        if kind != *b"INST" {
            continue;
        }
        let Some(slot) = (id as usize)
            .checked_sub(1)
            .filter(|s| *s < NUM_INSTRUMENTS)
        else {
            warnings.push(format!(
                "instrument {id} is past the last slot, and left out"
            ));
            continue;
        };
        let mut reader = Slot {
            file: &file,
            module: &mut module,
            warnings: &mut warnings,
            plugins: &mut plugins,
        };
        if let Some(voice) = reader.read(slot, content)? {
            extras.voices.insert(slot, voice);
        }
    }

    if let Some(midi) = one(b"MIDI") {
        read_midi(midi, &file, &mut module, &mut warnings)?;
    }
    if let Some(take) = one(b"TAKE") {
        match read_take(take) {
            Ok(take) => extras.take = Some(take),
            Err(e) => warnings.push(e.to_string()),
        }
    }
    Ok(Rmed {
        module,
        extras,
        warnings,
    })
}

fn read_info(
    data: &[u8],
    module: &mut Module,
    extras: &mut Extras,
    warnings: &mut Vec<String>,
) -> Result<()> {
    let f = Fields::new("INFO", data, &[1, 2, 3, 4, 5, 6], &[])?;
    module.name = f.text(1)?;
    module.annotation = f.text(2)?;
    extras.origin = f.text(4)?;
    extras.flags = f.get(5).map(<[u8]>::to_vec);
    if let Some(licence) = f.get(6) {
        let f = Fields::new("the licence", licence, &[1, 2, 3], &[])?;
        let id = f.always(1, f.text(1)?)?;
        let licence = Licence {
            // Compared without regard to case, and then spelled as the list has it (§5.1.2).
            id: licences()
                .chain([CUSTOM])
                .find(|known| known.eq_ignore_ascii_case(&id))
                .map_or(id, str::to_string),
            text: f.text(2)?.unwrap_or_default(),
            copyright: f.text(3)?.unwrap_or_default(),
        };
        if let Some(problem) = licence.problem() {
            warnings.push(format!("the licence: {problem}"));
        }
        extras.licence = Some(licence);
    }
    Ok(())
}

fn read_song(data: &[u8], module: &mut Module) -> Result<()> {
    const TAGS: [u16; 18] = [
        1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 16, 17, 18, 19, 20, 21, 22, 23,
    ];
    let f = Fields::new("SONG", data, &TAGS, &[])?;
    let on = |tag: u16, default: bool| Ok::<bool, Error>(f.bool(tag)?.unwrap_or(default));
    let s = &mut module.song;
    s.default_tempo = f.always(2, f.u16(2)?)?;
    let mixer = f.always(1, f.bool(1)?)?;
    let bpm = f.always(3, f.bool(3)?)?;
    let lines = f.u8(4)?.unwrap_or(4).clamp(1, 32) - 1;
    s.flags2 = (mixer as u8) << 7 | (bpm as u8) << 5 | lines;
    s.tempo2 = f.u8(5)?.unwrap_or(6).max(1);
    s.play_transpose = f.u8(6)?.unwrap_or(0) as i8;
    s.master_volume = f.u8(7)?.unwrap_or(64).min(64);
    s.flags = on(8, false)? as u8 | (on(9, false)? as u8) << 4 | (on(10, false)? as u8) << 5;
    s.mix_channels = f.u16(16)?.unwrap_or(4);
    s.mix_volume = f.u16(17)?.unwrap_or(100);
    s.flags3 = on(18, true)? as u32 | (on(19, true)? as u32) << 1;
    s.mix_echo_type = f.u8(20)?.filter(|v| *v <= 2).unwrap_or(0);
    s.mix_echo_depth = f.u8(21)?.unwrap_or(2).clamp(1, 6);
    s.mix_echo_len = f.u16(22)?.unwrap_or(150);
    s.mix_stereo_sep = (f.u8(23)?.unwrap_or(0) as i8).clamp(-4, 4);
    Ok(())
}

fn read_tracks(data: &[u8], module: &mut Module, extras: &mut Extras) -> Result<()> {
    let f = Fields::new("TRAK", data, &[1, 2], &[2])?;
    let count = f.always(1, f.u16(1)?)? as usize;
    if count == 0 {
        return malformed("TRAK: no tracks");
    }
    if count > MAX_TRACKS {
        return Err(Error::TooBig(format!("{count} tracks")));
    }
    module.song.num_tracks = count as u16;
    module.song.track_volumes = vec![64; count];
    module.song.track_pans = vec![0; count];
    for track in f.all(2) {
        let f = Fields::new("a track", track, &[1, 2, 3, 4, 5], &[])?;
        let track = f.always(1, f.u16(1)?)? as usize;
        if track >= MAX_TRACKS {
            continue;
        }
        if track < count {
            module.song.track_volumes[track] = f.u8(2)?.unwrap_or(64).min(64);
            module.song.track_pans[track] = (f.u8(3)?.unwrap_or(0) as i8).clamp(-16, 16);
        }
        if let Some(color) = f.fixed::<3>(4)? {
            extras.colors.insert(track, color);
        }
        if let Some(name) = f.text(5)?.and_then(|n| short_name(&n)) {
            extras.track_names.insert(track, name);
        }
    }
    Ok(())
}

fn read_sequences(data: &[u8], module: &mut Module) -> Result<()> {
    let f = Fields::new("SEQS", data, &[1, 2], &[1])?;
    for seq in f.all(1) {
        let f = Fields::new("a play sequence", seq, &[1, 2], &[])?;
        module.song.sequences.push(PlaySeq {
            name: f.text(1)?.and_then(|n| short_name(&n)).unwrap_or_default(),
            blocks: f.u16s(2),
        });
    }
    module.song.sections = f.u16s(2);
    Ok(())
}

fn read_pattern(id: u32, data: &[u8], cells: &mut usize) -> Result<Block> {
    let what = format!("block {}", id - 1);
    let f = Fields::new(&what, data, &[1, 2, 3, 4, 5, 6], &[5])?;
    let tracks = f.always(2, f.u16(2)?)? as usize;
    let lines = f.always(3, f.u32(3)?)? as usize;
    if tracks == 0 || lines == 0 {
        return malformed(format!("{what} has no size"));
    }
    if tracks > MAX_TRACKS || lines > u16::MAX as usize {
        return Err(Error::TooBig(format!(
            "{what}, {tracks} tracks by {lines} lines"
        )));
    }
    let count = tracks * lines;
    *cells += count;
    if *cells > MAX_CELLS {
        return Err(Error::TooBig("the blocks".into()));
    }
    let mut block = Block::new(tracks as u16, lines as u16);
    block.name = f.text(1)?.and_then(|n| short_name(&n)).unwrap_or_default();
    let at = |cell: usize, size: usize, byte: usize| {
        ((cell % tracks) * size + byte) * lines + cell / tracks
    };
    if let Some(raw) = f.get(4) {
        if raw.len() != count * 4 {
            return malformed(format!("{what}: its cells"));
        }
        for (cell, note) in block.notes.iter_mut().enumerate() {
            *note = Note {
                note: raw[at(cell, 4, 0)],
                instrument: raw[at(cell, 4, 1)],
                command: raw[at(cell, 4, 2)],
                data: raw[at(cell, 4, 3)],
            };
        }
    }
    for raw in f.all(5) {
        if raw.len() != count * 2 {
            return malformed(format!("{what}: a command page"));
        }
        block.pages.push(
            (0..count)
                .map(|cell| (raw[at(cell, 2, 0)], raw[at(cell, 2, 1)]))
                .collect(),
        );
    }
    block.events = f
        .get(6)
        .unwrap_or_default()
        .as_chunks::<16>()
        .0
        .iter()
        .map(|raw| {
            let word = |at: usize| u32::from_le_bytes(std::array::from_fn(|i| raw[at + i]));
            crate::mmd::Event {
                line: word(0),
                track: word(4) as u16,
                position: (word(4) >> 16) as u16,
                words: [word(8), word(12)],
            }
        })
        .collect();
    // In order already, or the file is wrong and this is the order it should have had.
    block.events.sort_by_key(|e| (e.line, e.position));
    Ok(block)
}

/// What reading an instrument needs around it.
struct Slot<'a> {
    file: &'a Chunks,
    module: &'a mut Module,
    warnings: &'a mut Vec<String>,
    /// The `PLUG` chunks taken so far: no two slots share one.
    plugins: &'a mut Vec<u32>,
}

impl Slot<'_> {
    fn data(&mut self, what: &str, id: Option<u32>) -> Option<Vec<u8>> {
        let found = self.file.content.get(&(*b"DATA", id?)).cloned();
        if found.is_none() {
            self.warnings
                .push(format!("{what} is missing from the file"));
        }
        found
    }

    fn read(&mut self, slot: usize, data: &[u8]) -> Result<Option<Voice>> {
        const TAGS: [u16; 29] = [
            1, 2, 3, 4, 5, 6, 7, 16, 17, 18, 19, 20, 21, 22, 32, 33, 34, 35, 36, 37, 38, 39, 40,
            48, 49, 50, 51, 52, 64,
        ];
        let what = format!("instrument {:02X}", slot + 1);
        let f = Fields::new(&what, data, &TAGS, &[])?;
        let kind = f.always(2, f.u8(2)?)?;
        self.module.instrument_names[slot] = f.text(1)?.unwrap_or_default();
        let header = &mut self.module.song.instruments[slot];
        let ext = &mut self.module.instrument_ext[slot];
        header.volume = f.u8(3)?.unwrap_or(64).min(64);
        header.transpose = f.u8(4)?.unwrap_or(0) as i8;
        ext.finetune = (f.u8(5)?.unwrap_or(0) as i8).clamp(-8, 7);
        ext.hold = f.u8(6)?.unwrap_or(0);
        ext.decay = f.u8(7)?.unwrap_or(0);

        let looped = f.u8(20)?.unwrap_or(0).min(2);
        let (start, len) = (f.u32(21)?.unwrap_or(0), f.u32(22)?.unwrap_or(0));
        let mut flags = 0;
        if looped != 0 && len != 0 {
            // Both forms: the header's words are what the hardware players read.
            (header.loop_start, header.loop_len) = ((start >> 1) as u16, (len >> 1) as u16);
            ext.long_loop = Some((start, len));
            flags |= InstrumentExt::LOOP;
            if looped == 2 {
                flags |= InstrumentExt::PING_PONG;
            }
        }
        if matches!(kind, 4 | 6 | 7) || kind == 5 && f.bool(52)?.unwrap_or(false) {
            header.midi_channel = f.u8(32)?.unwrap_or(1).clamp(1, 16);
            let preset = f.u16(35)?.unwrap_or(0);
            header.midi_preset = u8::try_from(preset).ok().filter(|p| *p < 128).unwrap_or(0);
            ext.long_midi_preset = Some(preset);
            ext.suppress_midi_off = Some(f.bool(37)?.unwrap_or(false));
            if f.bool(40)?.unwrap_or(false) {
                flags |= InstrumentExt::HUNDREDS;
            }
        }
        ext.flags = Some(flags);
        self.module.samples[slot] = self.audio(&what, kind, &f)?;
        self.voice(&what, kind, &f)
    }

    fn audio(&mut self, what: &str, kind: u8, f: &Fields) -> Result<Option<Sample>> {
        if matches!(kind, 1..=3) {
            f.always(16, f.u32(16)?)?;
        }
        let Some(data) = self.data(&format!("{what}'s sample"), f.u32(16)?) else {
            return Ok(None);
        };
        let whole = |raw_type, data| Sample {
            raw_type,
            stereo: false,
            data,
            right: None,
        };
        match kind {
            2 => return Ok(Some(whole(-1, SampleData::Synth(data)))),
            3 => return Ok(Some(whole(-2, SampleData::Hybrid(data)))),
            _ => {}
        }
        let sixteen = f.u8(17)?.unwrap_or(1) >= 2;
        let stereo = f.u8(18)?.unwrap_or(1) >= 2;
        let octaves = f.u8(19)?.unwrap_or(0).min(15);
        let part = |bytes: &[u8]| {
            if sixteen {
                let words = bytes.as_chunks::<2>().0;
                SampleData::Pcm16(words.iter().map(|w| i16::from_le_bytes(*w)).collect())
            } else {
                let data = bytes.iter().map(|&b| b as i8).collect();
                match octaves {
                    0 => SampleData::Pcm8(data),
                    octaves => SampleData::MultiOctave { octaves, data },
                }
            }
        };
        let half = if stereo { data.len() / 2 } else { data.len() };
        let octaves = if sixteen { 0 } else { octaves };
        Ok(Some(Sample {
            raw_type: octaves as i16 | (sixteen as i16) << 4 | (stereo as i16) << 5,
            stereo,
            data: part(&data[..half]),
            right: stereo.then(|| part(&data[half..half * 2])),
        }))
    }

    fn voice(&mut self, what: &str, kind: u8, f: &Fields) -> Result<Option<Voice>> {
        let address = Address {
            group: f.u8(33)?.unwrap_or(1).clamp(1, 16),
            midi1: f.u8(34)? == Some(1),
            bank: f.u16(36)?.map(|b| b.min(0x3FFF)),
        };
        let device = match f.get(38) {
            Some(d) => {
                let d = Fields::new(&format!("{what}'s device"), d, &[1, 2], &[])?;
                Some((d.text(1)?.unwrap_or_default(), d.text(2)?))
            }
            None => None,
        };
        Ok(match kind {
            0..=3 => None,
            4 => match device {
                Some((name, id)) => Some(Voice::Device { name, id, address }),
                None if address != Address::default() => Some(Voice::Device {
                    name: String::new(),
                    id: None,
                    address,
                }),
                None => None,
            },
            5 => {
                let id = f.always(48, f.u32(48)?)?;
                match self.file.content.get(&(*b"FONT", id)) {
                    Some(font) => Some(Voice::Font {
                        location: {
                            let f = Fields::new(&format!("{what}'s SoundFont"), font, &[1], &[])?;
                            read_location(f.always(1, f.get(1))?)?
                        },
                        bank: f.u16(49)?.unwrap_or(0).min(128),
                        program: f.u8(50)?.unwrap_or(0).min(127),
                        tone: f.get(51).map_or(Ok(Tone::default()), read_tone)?,
                    }),
                    None => return malformed(format!("{what}: there is no FONT {id}")),
                }
            }
            6 => {
                let id = f.always(64, f.u32(64)?)?;
                if self.plugins.contains(&id) {
                    return malformed(format!("{what}: PLUG {id} is another's"));
                }
                self.plugins.push(id);
                match self.file.content.get(&(*b"PLUG", id)) {
                    Some(plugin) => Some(Voice::Plugin {
                        plugin: self.plugin(what, plugin)?,
                        address,
                    }),
                    None => return malformed(format!("{what}: there is no PLUG {id}")),
                }
            }
            7 => device
                .map(|(port, _)| {
                    Ok::<_, Error>(Voice::Sloop {
                        port,
                        track: f.u8(39)?.unwrap_or(0).min(3),
                    })
                })
                .transpose()?,
            _ => {
                self.warnings.push(format!(
                    "{what} is of kind {kind}, which this version does not know: it is silent, and saving loses it"
                ));
                None
            }
        })
    }

    fn plugin(&mut self, what: &str, data: &[u8]) -> Result<Plugin> {
        let f = Fields::new(what, data, &[1, 2, 3, 4, 5, 6, 7, 8, 9], &[])?;
        let state = format!("{what}'s plugin state");
        Ok(Plugin {
            api: f.always(1, f.u8(1)?)?,
            class_id: f.text(2)?,
            name: f.text(3)?,
            vendor: f.text(4)?,
            version: f.text(5)?,
            path: f.text(6)?,
            component: self.data(&state, f.u32(7)?).map(Arc::new),
            controller: self.data(&state, f.u32(8)?).map(Arc::new),
            patch: f.text(9)?,
        })
    }
}

fn read_location(data: &[u8]) -> Result<Location> {
    let f = Fields::new("a location", data, &[1, 2, 3, 4, 5], &[])?;
    Ok(Location {
        name: f.always(1, f.text(1)?)?,
        relative: f.text(2)?,
        absolute: f.text(3)?,
        size: f.fixed(4)?.map(u64::from_le_bytes),
        crc: f.u32(5)?,
    })
}

fn read_tone(data: &[u8]) -> Result<Tone> {
    let f = Fields::new("a tone", data, &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10], &[])?;
    let d = Tone::default();
    let reverb = f.fixed::<4>(8)?.map(|v| v.map(|v| v.min(100)));
    let chorus = f.fixed::<3>(10)?.map(|v| v.map(|v| v.min(100)));
    let [reverb_level, reverb_size, reverb_width, reverb_damping] = reverb.unwrap_or([
        d.reverb_level,
        d.reverb_size,
        d.reverb_width,
        d.reverb_damping,
    ]);
    let [chorus_level, chorus_depth, chorus_frequency] =
        chorus.unwrap_or([d.chorus_level, d.chorus_depth, d.chorus_frequency]);
    Ok(Tone {
        gain: f.u8(1)?.map_or(d.gain, |v| (v as i8).clamp(-40, 12)),
        pitch: f.u16(2)?.unwrap_or(d.pitch).clamp(4000, 4800),
        curve: f.u8(3)?.map_or(d.curve, |v| (v as i8).clamp(-4, 4)),
        temper: f.bool(4)?.unwrap_or(d.temper),
        temperament: f
            .u8(5)?
            .unwrap_or(d.temperament)
            .min(TEMPERAMENTS.len() as u8 - 1),
        tonality: f.u8(6)?.unwrap_or(d.tonality).min(11),
        reverb: f.bool(7)?.unwrap_or(d.reverb),
        reverb_level,
        reverb_size,
        reverb_width,
        reverb_damping,
        chorus: f.bool(9)?.unwrap_or(d.chorus),
        chorus_level,
        chorus_depth,
        chorus_frequency,
    })
}

fn read_midi(
    data: &[u8],
    file: &Chunks,
    module: &mut Module,
    warnings: &mut Vec<String>,
) -> Result<()> {
    let f = Fields::new("MIDI", data, &[1, 2], &[1, 2])?;
    for entry in f.all(1) {
        let Some(&[command, kind, low, high]) = entry.first_chunk::<4>() else {
            return malformed("MIDI: a controller assignment");
        };
        if let Some(at) = (command as usize).checked_sub(0x31).filter(|at| *at < 15) {
            if module.midi_cmd3x.len() <= at {
                module.midi_cmd3x.resize(at + 1, (0, 0));
            }
            module.midi_cmd3x[at] = (kind, u16::from_le_bytes([low, high]));
        }
    }
    for (i, dump) in f.all(2).iter().enumerate() {
        let f = Fields::new("a dump", dump, &[1, 2, 3], &[])?;
        let id = f.always(2, f.u32(2)?)?;
        let content = file.content.get(&(*b"DATA", id));
        let seven = f.u8(3)?.unwrap_or(0) == 0;
        if content.is_none() || !seven {
            warnings.push(format!("MIDI dump {i} cannot be sent, and saving loses it"));
        }
        // Its place is kept either way: command 10 counts them.
        module.midi_dumps.push(MidiDump {
            name: f.text(1)?.unwrap_or_default(),
            data: content.filter(|_| seven).cloned().unwrap_or_default(),
        });
    }
    Ok(())
}

fn read_take(data: &[u8]) -> Result<Take> {
    let f = Fields::new("TAKE", data, &[1, 3], &[])?;
    Ok(Take {
        location: f.get(1).map(read_location).transpose()?,
        offset: f.fixed(3)?.map_or(0, i32::from_le_bytes),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A song file of these chunks, and `END ` counting them.
    fn file(chunks: &[Vec<u8>]) -> Vec<u8> {
        let mut out = SIGNATURE.to_vec();
        out.extend([1, 0, 0, 0]);
        out.extend(crc32(&[&out]).to_le_bytes());
        out.extend(chunks.concat());
        let mut end = List::default();
        end.u32(1, chunks.len() as u32);
        out.extend(chunk(b"END ", 0, REQUIRED, 0, &end.0));
        out
    }

    /// The least a song can have.
    fn least() -> Vec<Vec<u8>> {
        let mut lists: [List; 4] = Default::default();
        lists[0].u8(1, 1).u16(2, 125).u8(3, 1);
        lists[1].u16(1, 1);
        lists[2].list(1, |l| {
            l.u16s(2, &[0]);
        });
        lists[3].u16(2, 1).u32(3, 1);
        [(b"SONG", 0), (b"TRAK", 0), (b"SEQS", 0), (b"PATT", 1)]
            .iter()
            .zip(&lists)
            .map(|((kind, id), l)| chunk(kind, *id, REQUIRED, 0, &l.0))
            .collect()
    }

    /// The example of the specification, §10, read from the page itself.
    #[test]
    fn the_specifications_smallest_song_is_read() {
        let page = include_str!("../docs/src/spec/rmed-format.md");
        let dump = page.split("## 10. ").nth(1).unwrap();
        let dump = dump.split("```").nth(1).unwrap();
        let bytes: Vec<u8> = dump
            .lines()
            .filter_map(|l| l.split_once("  "))
            .flat_map(|(_, hex)| hex.split(' '))
            .map(|b| u8::from_str_radix(b, 16).unwrap())
            .collect();
        let song = read(&bytes).unwrap();
        assert!(song.warnings.is_empty());
        assert_eq!(song.module.song.default_tempo, 125);
        assert_eq!(song.module.song.flags2, 0x80 | 0x20 | 3);
        assert_eq!(song.module.blocks, [Block::new(1, 1)]);
        assert_eq!(crate::replay::song_order(&song.module), [0]);
    }

    #[test]
    fn the_checksum_and_filters_are_the_published_ones() {
        assert_eq!(
            crc32(&[b"1234", b"56789"]),
            0xCBF4_3926,
            "the usual check value"
        );
        assert_eq!(delta16(&[1, 0, 3, 1, 9]), [1, 2, 0, 1, 9]);
        for len in 0..9u8 {
            let data: Vec<u8> = (0..len).map(|i| i.wrapping_mul(97) ^ 0x5A).collect();
            let mut eight = delta8(&data);
            undelta8(&mut eight);
            assert_eq!(eight, data);
            assert_eq!(undelta16(&delta16(&data)), data);
        }
    }

    /// Everything a song can hold comes back as it went.
    #[test]
    fn a_song_comes_back_whole() {
        let mut module = Module::new_song().unwrap();
        module.name = Some("Näme".into());
        module.annotation = Some("two\nlines".into());
        module.song.sections = vec![0, 0];
        module.song.instruments[0].loop_start = 1;
        module.song.instruments[0].loop_len = 2;
        module.song.instruments[0].volume = 50;
        module.song.instruments[4].midi_channel = 16;
        module.instrument_names = vec!["first".into()];
        let mut stereo = Sample::pcm16(vec![1, -2, 300, -400, 5, 6]);
        stereo.raw_type |= 0x20;
        stereo.stereo = true;
        stereo.right = Some(SampleData::Pcm16(vec![9, 8, 7, 6, 5, 4]));
        module.samples = vec![Some(stereo)];
        module.midi_cmd3x = (0..15).map(|i| (i as u8 % 6, 1000 + i)).collect();
        module.midi_dumps = vec![MidiDump {
            name: "init".into(),
            data: vec![0xF0, 0x7E, 0xF7],
        }];
        let block = &mut module.blocks[0];
        block.name = "intro".into();
        *block.note_mut(63, 3).unwrap() = Note {
            note: 1,
            instrument: 2,
            command: 3,
            data: 4,
        };
        block.pages = vec![(0..256).map(|i| (i as u8, !i as u8)).collect()];
        block.events = vec![crate::mmd::Event {
            line: 63,
            track: 3,
            position: 0x0102,
            words: [0x4060_0000, 0x0304_0506],
        }];

        let place = Location {
            name: "a.sf2".into(),
            relative: Some("../a.sf2".into()),
            absolute: Some("/fonts/a.sf2".into()),
            size: Some(1 << 33),
            crc: Some(7),
        };
        let font = |program| Voice::Font {
            location: place.clone(),
            bank: 128,
            program,
            tone: Tone {
                gain: -40,
                curve: -4,
                chorus: true,
                ..Tone::default()
            },
        };
        let address = Address {
            group: 16,
            midi1: true,
            bank: Some(0x3FFF),
        };
        let extras = Extras {
            origin: Some("MMD2".into()),
            flags: Some(vec![0, 0x23, 0, 0, 0, 0]),
            licence: Some(Licence {
                id: CUSTOM.into(),
                text: "Play it.\n\tLoud.".into(),
                copyright: "2026 Someone".into(),
            }),
            track_names: [(0, "Bass".to_string()), (3, "é".repeat(64))].into(),
            colors: [(1, [0, 0, 0])].into(),
            voices: [
                (
                    4,
                    Voice::Device {
                        name: "Synth".into(),
                        id: Some("SN 1".into()),
                        address,
                    },
                ),
                (5, font(1)),
                (6, font(2)),
            ]
            .into(),
            take: Some(Take {
                location: Some(place.clone()),
                offset: -20,
            }),
            kept: Vec::new(),
        };
        let bytes = write(&module, &extras).unwrap();
        let fonts = bytes.windows(4).filter(|w| w == b"FONT").count();
        assert_eq!(fonts, 1, "two slots share one font");
        let song = read(&bytes).unwrap();
        assert!(song.warnings.is_empty(), "{:?}", song.warnings);
        assert_eq!(song.extras, extras);
        let back = song.module;
        assert_eq!(
            (back.name, back.annotation),
            (module.name, module.annotation)
        );
        assert_eq!(back.song.sections, module.song.sections);
        assert_eq!(back.song.sequences, module.song.sequences);
        assert_eq!(back.midi_cmd3x, module.midi_cmd3x);
        assert_eq!(back.midi_dumps, module.midi_dumps);
        assert_eq!(back.samples[0], module.samples[0]);
        assert_eq!(back.song.instruments[..8], module.song.instruments[..8]);
        assert_eq!(back.instrument_names[0], "first");
        assert_eq!(
            (&back.blocks[0].name, &back.blocks[0].notes),
            (&module.blocks[0].name, &module.blocks[0].notes)
        );
        assert_eq!(back.blocks[0].pages, module.blocks[0].pages);
        assert_eq!(back.blocks[0].events, module.blocks[0].events);
    }

    /// A MIDI instrument played by a SoundFont keeps its channel; a SoundFont slot has none.
    #[test]
    fn a_soundfont_on_a_channel_keeps_it() {
        let mut module = Module::new_song().unwrap();
        module.song.instruments[1].midi_channel = 3;
        module
            .instrument_ext
            .resize(NUM_INSTRUMENTS, Default::default());
        module.instrument_ext[1].hold = 20;
        let font = Voice::Font {
            location: Location {
                name: "a.sf2".into(),
                ..Location::default()
            },
            bank: 0,
            program: 1,
            tone: Tone::default(),
        };
        let extras = Extras {
            voices: [(1, font.clone()), (2, font)].into(),
            ..Extras::default()
        };
        let back = read(&write(&module, &extras).unwrap()).unwrap();
        assert_eq!(back.extras.voices, extras.voices);
        assert_eq!(back.module.song.instruments[1].midi_channel, 3);
        assert_eq!(back.module.instrument_ext[1].hold, 20);
        assert_eq!(back.module.song.instruments[2].midi_channel, 0);
    }

    /// §3.4: what a later version adds is refused, kept or dropped as its flags say.
    #[test]
    fn unknown_chunks_are_treated_as_they_ask() {
        let with = |flags| {
            let mut chunks = least();
            chunks.push(chunk(b"NEWS", 1, flags, 0, b"later"));
            read(&file(&chunks))
        };
        assert_eq!(with(REQUIRED).unwrap_err(), Error::Unknown("NEWS 1".into()));
        let kept = with(COPYABLE).unwrap();
        assert!(kept.warnings.is_empty());
        let again = read(&write(&kept.module, &kept.extras).unwrap()).unwrap();
        assert_eq!(
            again.extras.kept,
            [chunk(b"NEWS", 1, COPYABLE, 0, b"later")]
        );
        let mut chunks = least();
        let mut bad = chunk(b"NEWS", 1, COPYABLE, 0, b"later");
        bad[0] ^= 1;
        chunks.push(bad);
        let damaged = read(&file(&chunks)).unwrap();
        assert!(
            damaged.extras.kept.is_empty(),
            "its checksum is checked too"
        );
        assert_eq!(damaged.warnings.len(), 1);
        let dropped = with(0).unwrap();
        assert!(dropped.extras.kept.is_empty());
        assert_eq!(dropped.warnings.len(), 1);
    }

    #[test]
    fn unknown_fields_are_skipped_unless_they_say_otherwise() {
        let with = |tag| {
            let mut chunks = least();
            let mut list = List::default();
            list.u16(1, 2).u8(tag, 9);
            chunks[1] = chunk(b"TRAK", 0, REQUIRED, 0, &list.0);
            read(&file(&chunks))
        };
        assert_eq!(with(99).unwrap().module.song.num_tracks, 2);
        assert!(matches!(with(99 | 0x8000), Err(Error::Unknown(_))));
        assert!(matches!(with(1), Err(Error::Malformed(_))), "a field twice");
    }

    /// Sizes are not believed: none of these may allocate what it claims, or go round in circles.
    #[test]
    fn a_hostile_file_is_refused() {
        assert_eq!(read(b"RIFF").unwrap_err(), Error::NotRmed);
        let whole = file(&least());
        for len in 0..whole.len() {
            assert!(read(&whole[..len]).is_err(), "cut at {len}");
        }
        let mut later = whole.clone();
        later[8] = 2;
        let crc = crc32(&[&later[..12]]).to_le_bytes();
        later[12..16].copy_from_slice(&crc);
        assert_eq!(read(&later).unwrap_err(), Error::Version(2, 0));

        for (at, claim) in [(16, u64::MAX), (24, u64::MAX), (24, 1 << 30)] {
            let mut bad = whole.clone();
            bad[16 + at..][..8].copy_from_slice(&claim.to_le_bytes());
            assert!(read(&bad).is_err(), "{claim} at {at}");
        }
        // A few bytes asking for four thousand million cells.
        let mut list = List::default();
        list.u16(2, u16::MAX).u32(3, u16::MAX as u32);
        let mut chunks = least();
        chunks[3] = chunk(b"PATT", 1, REQUIRED, 0, &list.0);
        assert!(matches!(read(&file(&chunks)), Err(Error::TooBig(_))));
        chunks[3] = chunk(b"PATT", 2, REQUIRED, 0, &list.0);
        assert!(matches!(read(&file(&chunks)), Err(Error::Malformed(_))));
        let mut twice = least();
        twice.push(twice[0].clone());
        assert!(matches!(read(&file(&twice)), Err(Error::Malformed(_))));
    }

    /// Damage in a sample costs that sample, and nothing else.
    #[test]
    fn a_damaged_sample_is_left_out() {
        let mut module = Module::new_song().unwrap();
        module.samples = vec![Some(Sample::pcm16((0..500).collect()))];
        let mut bytes = write(&module, &Extras::default()).unwrap();
        let at = bytes.windows(4).position(|w| w == b"DATA").unwrap();
        bytes[at + 12] ^= 1;
        let song = read(&bytes).unwrap();
        assert!(song.module.samples[0].is_none());
        assert_eq!(song.warnings.len(), 2, "{:?}", song.warnings);
    }

    #[test]
    fn a_licence_is_an_spdx_one_or_has_its_text() {
        let licence = |id: &str, text: &str| Licence {
            id: id.into(),
            text: text.into(),
            copyright: String::new(),
        };
        for id in ["CC0-1.0", "CC-BY-4.0", "GPL-3.0-or-later"] {
            assert_eq!(licence(id, "").problem(), None);
        }
        assert!(licence("GPL-3.0", "").problem().is_some(), "deprecated");
        assert!(licence("Mine", "text").problem().is_some());
        assert!(licence(CUSTOM, " \n").problem().is_some());
        assert_eq!(licence(CUSTOM, "text").problem(), None);

        let module = Module::new_song().unwrap();
        let round = |licence| {
            let extras = Extras {
                licence: Some(licence),
                ..Extras::default()
            };
            read(&write(&module, &extras).unwrap()).unwrap()
        };
        let song = round(licence("cc0-1.0", ""));
        assert_eq!(song.extras.licence.unwrap().id, "CC0-1.0");
        let song = round(licence("New-1.0", ""));
        assert_eq!(song.extras.licence.unwrap().id, "New-1.0", "kept as it is");
        assert_eq!(song.warnings.len(), 1);
    }

    #[test]
    fn names_are_one_short_line() {
        let mut module = Module::new_song().unwrap();
        module.blocks[0].name = "Verse\n".to_string() + &"é".repeat(80);
        module.song.sequences[0].name = " \t".into();
        let file = write(&module, &Extras::default()).unwrap();
        let back = read(&file).unwrap().module;
        assert_eq!(back.blocks[0].name, "Verse".to_string() + &"é".repeat(59));
        assert_eq!(back.song.sequences[0].name, "");

        assert_eq!(short_name("Bass\n\t1").as_deref(), Some("Bass1"));
        assert_eq!(short_name(&"é".repeat(80)).unwrap().chars().count(), 64);
        assert_eq!(short_name("  "), None);
    }

    #[test]
    fn paths_are_kept_as_seen_from_the_song() {
        let from = |path: &str, song: &str| relative(Path::new(path), Path::new(song));
        assert_eq!(from("/a/b/f.sf2", "/a/b").as_deref(), Some("f.sf2"));
        assert_eq!(
            from("/a/f/f.sf2", "/a/b/c").as_deref(),
            Some("../../f/f.sf2")
        );
    }
}
