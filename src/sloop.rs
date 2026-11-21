// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! The editor protocol of [SLOOP](https://github.com/isod89/sloop-fm1), a groovebox firmware for
//! the M-VAVE FM-1 (GPL-3.0), spoken over SysEx on the device's USB-MIDI port: framing, values,
//! the requests the editor sends and the replies and pushes it reads. Standard library only; the
//! port is the editor's business.
//!
//! Everything here follows SLOOP's `web/EDITOR_PROTOCOL.md` (taken from published documentation,
//! so marked as such) and was checked against an FM-1 running SLOOP 2.8.5 (protocol 12): the
//! tests parse replies captured from it byte for byte. A frame is `F0 7D 46 4C <cmd> <args> F7`
//! ("FL", from Felucca, which SLOOP grew from). Every request gets one reply with the same
//! command; the device holds one incoming frame, so the editor sends one request at a time.

/// The frame header after `F0`: the non-commercial SysEx id and "FL".
const HEADER: [u8; 3] = [0x7D, 0x46, 0x4C];

/// The commands this editor uses, by SLOOP's numbers.
pub mod cmd {
    pub const INFO: u8 = 1;
    pub const SET: u8 = 3;
    pub const DUMP: u8 = 4;
    pub const DESC: u8 = 5;
    pub const PRESET: u8 = 8;
    pub const NAMES: u8 = 10;
    pub const WATCH: u8 = 22;
    pub const CHANGED: u8 = 23;
    pub const RELOAD: u8 = 24;
    pub const PING: u8 = 25;
    pub const STEP_CHANGED: u8 = 26;
    pub const TRACK: u8 = 27;
    pub const TRACK_MIX: u8 = 28;
    pub const TRACK_PARAM: u8 = 31;
    pub const TRACK_CHANGED: u8 = 32;
    pub const LIVE: u8 = 77;
}

/// A parameter's scope: one of the selected track, or a global.
pub const TRACK_SCOPE: u8 = 0;
pub const GLOBAL_SCOPE: u8 = 1;

/// A request: the frame for `cmd` with `args`, which must be 7-bit.
pub fn frame(cmd: u8, args: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(args.len() + 6);
    out.push(0xF0);
    out.extend_from_slice(&HEADER);
    out.push(cmd & 0x7F);
    out.extend(args.iter().map(|b| b & 0x7F));
    out.push(0xF7);
    out
}

/// A frame from the device: its command and arguments, or none for any other SysEx (or none).
pub fn parse(message: &[u8]) -> Option<(u8, &[u8])> {
    let [0xF0, a, b, c, cmd, args @ .., 0xF7] = message else {
        return None;
    };
    ([*a, *b, *c] == HEADER).then_some((*cmd, args))
}

/// A value as two 7-bit bytes, least significant first, holding value + 8192: -8192..8191.
pub fn v14(value: i32) -> [u8; 2] {
    let raw = (value.clamp(-8192, 8191) + 8192) as u16;
    [(raw & 0x7F) as u8, (raw >> 7) as u8 & 0x7F]
}

/// Reads a reply's arguments in order. Running off the end gives zeros and empty strings, so a
/// short reply from older firmware reads as defaults rather than failing.
pub struct Reader<'a> {
    data: &'a [u8],
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Reader { data }
    }

    pub fn u8(&mut self) -> u8 {
        let (first, rest) = self.data.split_first().unwrap_or((&0, &[]));
        self.data = rest;
        *first
    }

    pub fn v14(&mut self) -> i32 {
        let (lo, hi) = (self.u8() as i32, self.u8() as i32);
        (lo | hi << 7) - 8192
    }

    /// An ASCII string ended by a zero byte.
    pub fn string(&mut self) -> String {
        let end = self
            .data
            .iter()
            .position(|b| *b == 0)
            .unwrap_or(self.data.len());
        let text = String::from_utf8_lossy(&self.data[..end]).into_owned();
        self.data = self.data.get(end + 1..).unwrap_or(&[]);
        text
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }
}

/// What `INFO` says about the device.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Info {
    pub version: String,
    pub engines: Vec<String>,
    /// Track parameters and globals.
    pub params: u8,
    pub globals: u8,
    pub steps: u8,
    /// The first of the engine's eight own parameters, `P_E0`.
    pub engine_params: u8,
    pub tracks: u8,
    /// The protocol version, 0 when the firmware is too old to say.
    pub protocol: u8,
}

impl Info {
    pub fn read(args: &[u8]) -> Self {
        let mut r = Reader::new(args);
        let version = r.string();
        let count = r.u8();
        let (params, globals, steps, engine_params) = (r.u8(), r.u8(), r.u8(), r.u8());
        let engines = (0..count).map(|_| r.string()).collect();
        Info {
            version,
            engines,
            params,
            globals,
            steps,
            engine_params,
            tracks: r.u8(),
            protocol: r.u8(),
        }
    }
}

/// The display format of a parameter (`firmware/src/core.h`).
pub mod fmt {
    pub const INT: u8 = 0;
    pub const PCT: u8 = 1;
    pub const BIPCT: u8 = 2;
    pub const TIME: u8 = 3;
    pub const LFOHZ: u8 = 4;
    pub const CUTOFF: u8 = 5;
    pub const DB: u8 = 6;
    pub const SEMI: u8 = 7;
    pub const ENUM: u8 = 8;
    pub const BPM: u8 = 9;
    pub const NOTE: u8 = 10;
    pub const ONOFF: u8 = 11;
    pub const OCT: u8 = 12;
    pub const STEPS: u8 = 13;
    pub const SWING: u8 = 14;
    pub const FILT: u8 = 15;
}

/// What `DESC` says about one parameter.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Desc {
    pub scope: u8,
    pub id: u8,
    pub fmt: u8,
    pub min: i32,
    pub max: i32,
    pub default: i32,
    pub label: String,
    pub unit: String,
    /// An enumeration's value names, one per value from `min`.
    pub names: Vec<String>,
}

impl Desc {
    pub fn read(args: &[u8]) -> Self {
        let mut r = Reader::new(args);
        let (scope, id, fmt) = (r.u8(), r.u8(), r.u8());
        let (min, max, default) = (r.v14(), r.v14(), r.v14());
        let (label, unit) = (r.string(), r.string());
        let mut names = Vec::new();
        if fmt == fmt::ENUM {
            while !r.is_empty() && names.len() < 64 {
                names.push(r.string());
            }
        }
        Desc {
            scope,
            id,
            fmt,
            min,
            max,
            default,
            label,
            unit,
            names,
        }
    }

    /// A value as the device would show it, more or less: the protocol asks only for the value
    /// and the unit, not the device's exact formatting.
    pub fn show(&self, value: i32) -> String {
        let percent = |v: i32, top: i32| (v * 100 + top.max(1) / 2) / top.max(1);
        let text = match self.fmt {
            fmt::ENUM => {
                let at = (value - self.min).max(0) as usize;
                return self
                    .names
                    .get(at)
                    .cloned()
                    .unwrap_or_else(|| value.to_string());
            }
            fmt::ONOFF => {
                return if value != 0 {
                    "ON".into()
                } else {
                    "OFF".into()
                }
            }
            fmt::PCT => format!("{}%", percent(value, self.max)),
            fmt::BIPCT => format!("{:+}%", percent(value, self.max)),
            fmt::SEMI => format!("{value:+} st"),
            fmt::OCT => format!("{value:+} oct"),
            fmt::BPM => format!("{value} BPM"),
            fmt::SWING => format!("{}%", 50 + value / 4),
            fmt::NOTE => {
                const NAMES: [&str; 12] = [
                    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
                ];
                NAMES[value.rem_euclid(12) as usize].to_string()
            }
            fmt::FILT => match value {
                0 => "OFF".into(),
                v if v < 0 => format!("LP {}%", percent(-v, 64)),
                v => format!("HP {}%", percent(v, 63)),
            },
            _ => value.to_string(),
        };
        if self.unit.is_empty() {
            text
        } else {
            format!("{text} {}", self.unit)
        }
    }
}

/// What `DUMP` says: the selected track's engine, preset and parameters, and the globals.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Dump {
    pub engine: u8,
    pub preset: u8,
    pub params: Vec<i32>,
    pub globals: Vec<i32>,
}

impl Dump {
    pub fn read(args: &[u8], info: &Info) -> Self {
        let mut r = Reader::new(args);
        let (engine, preset) = (r.u8(), r.u8());
        let params = (0..info.params).map(|_| r.v14()).collect();
        let globals = (0..info.globals).map(|_| r.v14()).collect();
        Dump {
            engine,
            preset,
            params,
            globals,
        }
    }
}

/// One track, as `TRACK` reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Track {
    /// The engine, or the engine count for the drum track, which has none.
    pub engine: u8,
    pub preset: u8,
    pub level: i32,
    pub mute: bool,
    pub armed: bool,
}

/// What `TRACK` says: the selected track, each track, and the solo mask.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Tracks {
    pub selected: u8,
    pub tracks: Vec<Track>,
    pub solo: u8,
}

impl Tracks {
    pub fn read(args: &[u8]) -> Self {
        let mut r = Reader::new(args);
        let selected = r.u8();
        let count = r.u8();
        let tracks = (0..count)
            .map(|_| Track {
                engine: r.u8(),
                preset: r.u8(),
                level: r.v14(),
                mute: r.u8() != 0,
                armed: r.u8() != 0,
            })
            .collect();
        Tracks {
            selected,
            tracks,
            solo: r.u8(),
        }
    }
}

/// The LIVE page's state, as `LIVE` answers every op with it: the parts this editor shows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Live {
    pub playing: bool,
    pub song_mode: bool,
    pub fill: bool,
    pub fill_next_bar: bool,
    pub rec_armed: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    pub bpm: i32,
    /// The section playing and the one asked for, 1..4 = A..D, 0 for none.
    pub section: u8,
    pub asked: u8,
    pub mutes: u8,
    pub solos: u8,
    pub selected: u8,
    pub cpu: u8,
    /// Sections that hold a loop, one bit each.
    pub stored: u8,
    /// Each track's step, pattern length and meter (8 log2 |peak|: 48 is -54 dB, 128 +6 dB).
    pub steps: [u8; 4],
    pub lengths: [u8; 4],
    pub meters: [u8; 4],
    /// The master level from the page, plus one; 0 when the knob has it.
    pub master: u8,
}

impl Live {
    /// The state after a `LIVE` reply's op byte. Laid out as captured from SLOOP 2.8.5: flags,
    /// flags 2, BPM, section, asked, the chain's count and entry, mutes, solos, REC tracks,
    /// selected, punch-in effect, CPU, the song's entry, entries, bar and bars, sections stored,
    /// then step, length and meter per track, the master, the throws, and the drum sounds.
    pub fn read(state: &[u8]) -> Self {
        let mut r = Reader::new(state);
        let (flags, flags2) = (r.u8(), r.u8());
        let bpm = r.v14();
        let (section, asked) = (r.u8(), r.u8());
        let _chain = (r.u8(), r.u8());
        let (mutes, solos, _rec, selected, _fx, cpu) =
            (r.u8(), r.u8(), r.u8(), r.u8(), r.u8(), r.u8());
        let _song = (r.u8(), r.u8(), r.u8(), r.u8());
        let stored = r.u8();
        let mut live = Live {
            playing: flags & 1 != 0,
            song_mode: flags & 4 != 0,
            fill: flags & 16 != 0,
            fill_next_bar: flags & 32 != 0,
            rec_armed: flags2 & 1 != 0,
            can_undo: flags2 & 2 != 0,
            can_redo: flags2 & 4 != 0,
            bpm,
            section,
            asked,
            mutes,
            solos,
            selected,
            cpu,
            stored,
            ..Live::default()
        };
        for t in 0..4 {
            live.steps[t] = r.u8();
            live.lengths[t] = r.u8();
            live.meters[t] = r.u8();
        }
        live.master = r.u8();
        live
    }
}

/// The requests this editor sends.
pub mod request {
    use super::{cmd, frame, v14};

    pub fn info() -> Vec<u8> {
        frame(cmd::INFO, &[])
    }
    pub fn dump() -> Vec<u8> {
        frame(cmd::DUMP, &[])
    }
    pub fn desc(scope: u8, id: u8) -> Vec<u8> {
        frame(cmd::DESC, &[scope, id])
    }
    pub fn set(scope: u8, id: u8, value: i32) -> Vec<u8> {
        let [lo, hi] = v14(value);
        frame(cmd::SET, &[scope, id, lo, hi])
    }
    pub fn preset(engine: u8, preset: u8) -> Vec<u8> {
        frame(cmd::PRESET, &[engine, preset])
    }
    pub fn names(engine: u8) -> Vec<u8> {
        frame(cmd::NAMES, &[engine])
    }
    /// Start (3: with the other tracks' level, pan and mute too) or stop the pushes.
    pub fn watch(on: u8) -> Vec<u8> {
        frame(cmd::WATCH, &[on])
    }
    pub fn ping() -> Vec<u8> {
        frame(cmd::PING, &[])
    }
    pub fn tracks() -> Vec<u8> {
        frame(cmd::TRACK, &[])
    }
    pub fn select(track: u8) -> Vec<u8> {
        frame(cmd::TRACK, &[track])
    }
    pub fn mix(track: u8, level: i32, mute: bool) -> Vec<u8> {
        let [lo, hi] = v14(level);
        frame(cmd::TRACK_MIX, &[track, lo, hi, mute as u8])
    }
    /// Read a parameter of any track, without changing the selection.
    pub fn track_param_get(track: u8, id: u8) -> Vec<u8> {
        frame(cmd::TRACK_PARAM, &[track, id])
    }
    pub fn track_param(track: u8, id: u8, value: i32) -> Vec<u8> {
        let [lo, hi] = v14(value);
        frame(cmd::TRACK_PARAM, &[track, id, lo, hi])
    }
    /// A LIVE op with its arguments; op 0 asks for the state only.
    pub fn live(op: u8, args: &[u8]) -> Vec<u8> {
        let mut all = vec![op];
        all.extend_from_slice(args);
        frame(cmd::LIVE, &all)
    }
}

/// Where a track parameter belongs on the Sound page, after SLOOP's own pages and the web
/// editor's: by id, as protocol 12 numbers them (71 parameters, the engine's from 63). Another
/// count gets everything under one heading, rather than a wrong one.
pub fn group(info: &Info, id: u8) -> &'static str {
    if id >= info.engine_params {
        return "Engine";
    }
    if info.params != 71 {
        return "Parameters";
    }
    match id {
        0..=8 => "Envelope",
        9..=16 | 60..=62 => "LFO",
        17..=24 => "Arpeggiator",
        25..=28 | 49 | 51 | 52 => "Key",
        29..=32 => "Pattern",
        33..=36 | 39 | 40 | 50 => "Mix",
        37 | 38 | 41..=44 => "Voice",
        45..=48 => "Slicer",
        53..=57 => "Insert",
        58 | 59 => "Filter",
        _ => "Parameters",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        text.split_whitespace()
            .map(|h| u8::from_str_radix(h, 16).unwrap())
            .collect()
    }

    /// `INFO` from an FM-1 running SLOOP 2.8.5.
    const INFO: &str = "F0 7D 46 4C 01 46 45 4C 55 43 43 41 20 53 4C 4F 4F 50 20 32 2E 38 2E 35 00 \
        0C 47 32 40 3F 41 4E 41 4C 4F 47 00 44 49 47 49 54 41 4C 00 50 48 41 53 45 00 4C 4F 46 49 00 \
        53 41 4D 50 4C 45 00 56 4F 49 43 45 00 54 52 49 4F 00 57 48 45 45 4C 00 47 52 41 49 4E 00 \
        46 4D 36 00 50 48 59 53 00 4E 4F 49 53 45 00 04 0C F7";

    fn info() -> Info {
        let message = hex(INFO);
        let (cmd, args) = parse(&message).unwrap();
        assert_eq!(cmd, cmd::INFO);
        Info::read(args)
    }

    #[test]
    fn info_reads_as_the_device_sent_it() {
        let info = info();
        assert_eq!(info.version, "FELUCCA SLOOP 2.8.5");
        assert_eq!(
            (info.params, info.globals, info.steps, info.engine_params),
            (71, 50, 64, 63)
        );
        assert_eq!(info.engines.len(), 12);
        assert_eq!(info.engines[0], "ANALOG");
        assert_eq!(info.engines[9], "FM6");
        assert_eq!((info.tracks, info.protocol), (4, 12));
    }

    #[test]
    fn a_request_is_framed_and_a_reply_from_elsewhere_is_not_one() {
        assert_eq!(request::info(), hex("F0 7D 46 4C 01 F7"));
        assert_eq!(
            request::set(1, 0, 120),
            hex("F0 7D 46 4C 03 01 00 78 40 F7"),
            "BPM 120: 120 + 8192 = 0x2078, low seven bits first"
        );
        assert_eq!(
            parse(&hex("F0 43 00 09 F7")),
            None,
            "a DX7 frame is not SLOOP's"
        );
        assert_eq!(parse(&[0x90, 60, 100]), None);
    }

    #[test]
    fn v14_round_trips_and_clamps() {
        for value in [-8192, -64, -1, 0, 1, 63, 127, 240, 8191] {
            let [lo, hi] = v14(value);
            assert_eq!(Reader::new(&[lo, hi]).v14(), value);
        }
        assert_eq!(v14(9000), v14(8191));
    }

    #[test]
    fn tracks_read_as_the_device_sent_them() {
        let message = hex(
            "F0 7D 46 4C 1B 01 04 09 04 00 40 00 00 05 06 6C 40 00 00 00 02 6C 40 00 00 \
             0C 00 7F 40 00 00 00 F7",
        );
        let tracks = Tracks::read(parse(&message).unwrap().1);
        assert_eq!(tracks.selected, 1);
        assert_eq!(tracks.tracks.len(), 4);
        assert_eq!(
            (tracks.tracks[0].engine, tracks.tracks[0].preset),
            (9, 4),
            "FM6"
        );
        assert_eq!(
            (tracks.tracks[1].engine, tracks.tracks[1].level),
            (5, 108),
            "VOICE"
        );
        assert_eq!(
            tracks.tracks[3].engine, 12,
            "the drum track: the engine count"
        );
        assert_eq!(tracks.solo, 0);
    }

    #[test]
    fn a_description_reads_and_shows_values() {
        let level = Desc::read(
            parse(&hex(
                "F0 7D 46 4C 05 00 00 06 00 40 7F 40 68 40 4C 56 4C 00 00 F7",
            ))
            .unwrap()
            .1,
        );
        assert_eq!(
            (
                level.fmt,
                level.min,
                level.max,
                level.default,
                level.label.as_str()
            ),
            (fmt::DB, 0, 127, 104, "LVL")
        );
        let bpm = Desc::read(
            parse(&hex(
                "F0 7D 46 4C 05 01 00 09 28 40 70 41 5A 40 42 50 4D 00 00 F7",
            ))
            .unwrap()
            .1,
        );
        assert_eq!((bpm.min, bpm.max, bpm.default), (40, 240, 90));
        assert_eq!(bpm.show(120), "120 BPM");
        let wave = Desc {
            fmt: fmt::ENUM,
            min: 0,
            max: 4,
            names: ["SIN", "TRI", "SAW", "SQR", "S&H"]
                .map(String::from)
                .to_vec(),
            ..Desc::default()
        };
        assert_eq!(wave.show(2), "SAW");
        let filt = Desc {
            fmt: fmt::FILT,
            ..Desc::default()
        };
        assert_eq!(
            (filt.show(0), filt.show(-64), filt.show(63)),
            ("OFF".into(), "LP 100%".into(), "HP 100%".into())
        );
    }

    #[test]
    fn a_dump_reads_the_selected_track_and_the_globals() {
        let message = hex(
            "F0 7D 46 4C 04 05 06 6C 40 50 40 5A 40 76 40 5A 40 00 40 00 40 00 40 6D 3F 3C 40 00 40 \
             00 40 00 40 00 40 00 40 00 40 00 40 00 40 02 40 01 40 40 40 00 40 7F 40 00 40 00 40 05 40 \
             00 40 00 40 00 40 10 40 02 40 00 40 40 40 00 40 3C 40 0F 40 46 40 00 40 00 40 00 40 00 40 \
             00 40 00 40 00 40 28 40 00 40 01 40 01 40 7F 40 00 40 0B 40 00 40 00 40 00 40 40 40 60 40 \
             60 40 7F 40 00 40 00 40 00 40 00 40 00 40 14 40 64 40 6E 40 00 40 32 40 1E 40 3C 40 0A 40 \
             7B 40 09 40 00 40 00 40 01 40 41 40 46 40 55 40 5D 40 3C 40 28 40 3C 40 00 40 00 40 00 40 \
             00 40 01 40 00 40 00 40 00 40 00 40 00 40 00 40 00 40 0A 40 7F 40 10 40 00 40 00 40 08 40 \
             01 40 00 40 00 40 01 40 02 40 03 40 00 40 00 40 40 40 00 40 28 40 02 40 00 40 00 40 02 40 \
             00 40 00 40 06 40 01 40 00 40 F7",
        );
        let dump = Dump::read(parse(&message).unwrap().1, &info());
        assert_eq!((dump.engine, dump.preset), (5, 6), "VOICE, its preset 6");
        assert_eq!(dump.params.len(), 71);
        assert_eq!(dump.globals.len(), 50);
        assert_eq!(dump.params[0], 108, "LVL, as TRACK reported it");
        assert_eq!(
            dump.params[8], -19,
            "TRIM, negative: 0x6D | 0x3F << 7, less 8192"
        );
        assert_eq!(dump.globals[0], 123, "BPM, as LIVE reported it");
        assert_eq!(
            dump.globals[33..36],
            [1, 2, 3],
            "CH1..CH3: the tracks' MIDI channels"
        );
        assert_eq!(dump.globals[24], 10, "CH4: the drums on channel 10");
    }

    #[test]
    fn the_live_state_reads_as_the_device_sent_it() {
        let message = hex(
            "F0 7D 46 4C 4D 00 00 00 7B 40 00 00 00 00 00 00 00 01 00 0E 00 04 00 04 00 00 01 00 \
             02 10 70 02 10 76 02 20 75 00 00 48 48 48 48 48 48 48 48 48 48 48 48 48 48 48 48 F7",
        );
        let (_, args) = parse(&message).unwrap();
        assert_eq!(args[0], 0, "the op answered");
        let live = Live::read(&args[1..]);
        assert!(!live.playing);
        assert_eq!(live.bpm, 123);
        assert_eq!((live.selected, live.cpu), (1, 14));
        assert_eq!(live.lengths, [1, 16, 16, 32]);
        assert_eq!(live.meters[1..], [0x70, 0x76, 0x75]);
    }

    #[test]
    fn parameters_fall_into_the_device_pages() {
        let info = info();
        assert_eq!(group(&info, 0), "Envelope");
        assert_eq!(group(&info, 10), "LFO");
        assert_eq!(group(&info, 39), "Mix");
        assert_eq!(group(&info, 63), "Engine");
        let older = Info {
            params: 61,
            engine_params: 53,
            ..info
        };
        assert_eq!(
            group(&older, 10),
            "Parameters",
            "another count: no guessing"
        );
    }
}
