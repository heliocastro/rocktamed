// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a song needs that the MMD format has no place for, as the editor kept it beside a `.med` in
//! `song.med.instruments` before it saved every song as an `.rmed`: the SoundFont instruments, what
//! each MIDI instrument plays through, and the track colours. Read only.
//!
//! One line per entry, words separated by single spaces, a path last so it may hold spaces:
//!
//! ```text
//! sf2 05 0 12 /Users/me/fonts/Piano.sf2
//! tone 05 -6 4400 2 1 4 2 1 30 60 0 0 0 20 40 0
//! vst3 06 /Library/Audio/Plug-Ins/VST3/Synth.vst3
//! midi 07 - IAC Driver Bus 1
//! color 3 2
//! track 3 Bass
//! ```
//!
//! Slots are as the tracker shows them, 1-based hex; tracks 0-based decimal, as the
//! track heads show them. A line this version does not know is skipped.

use std::collections::BTreeMap;
use std::path::PathBuf;

/// An installed plugin. Its path says whether it is a VST3 or a CLAP one.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Which {
    pub path: String,
    /// The one meant of those a CLAP file holds. Empty for the first, and for a VST3 plugin.
    pub id: String,
}

impl Which {
    pub fn at(path: impl Into<String>) -> Self {
        Which {
            path: path.into(),
            id: String::new(),
        }
    }

    /// Its interface, as an `.rmed` has it: 1 for VST3, 2 for CLAP.
    pub fn api(&self) -> u8 {
        let extension = std::path::Path::new(&self.path).extension();
        1 + extension.is_some_and(|e| e.eq_ignore_ascii_case("clap")) as u8
    }
}

/// What a slot plays that the module does not say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dest {
    /// The slot plays this font's patch at `bank` and `program`. On a slot without a MIDI channel
    /// it is a SoundFont instrument, in the module an empty slot; on a MIDI instrument the font is
    /// what plays its channel, as a device would.
    Font { path: String, bank: u8, program: u8 },
    /// A MIDI instrument played by an instance of a VST3 or CLAP plugin, its own: two slots
    /// never share one. Without a path for a sidecar from before slots had a plugin each, written
    /// as a bare `vst3 <slot>`; such a slot plays the plugin the editor last picked.
    Plugin(Which),
    /// A MIDI instrument played by a device on a MIDI output port, by the port's name, with the
    /// bank selected before each program change when there is one: MED sends none.
    Device { port: String, bank: Option<u8> },
    /// A MIDI instrument played by one of the four tracks of an FM-1 running SLOOP, on the port
    /// by its name: track 0..2 a synth part, 3 the drums. Its channel is the one SLOOP gives
    /// that track; its sound is the device's, edited from the instrument window.
    Sloop { port: String, track: u8 },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sidecar {
    /// By slot, 0-based.
    pub dests: BTreeMap<usize, Dest>,
    /// By track: an index into the editor's track colours.
    pub colors: BTreeMap<usize, u8>,
    /// By track: its name.
    pub names: BTreeMap<usize, String>,
    /// By slot: how a SoundFont instrument plays beyond its patch, where it is not the default.
    pub tones: BTreeMap<usize, Tone>,
    /// How many milliseconds earlier the take (`song.med.take.wav`) is mixed in: a recording
    /// lags the song by the way out and back in. A `take <ms>` line.
    pub take_offset: i32,
}

pub use rocktamed::tone::Tone;

/// The tone a `tone` line's fifteen numbers give, each kept to its range: gain, A4 in tenths of a
/// hertz, curve, temperament on, temperament, tonality, reverb on, its level, size, width and
/// damping, chorus on, its level, depth and frequency.
fn tone(n: [i32; 15]) -> Tone {
    let percent = |v: i32| v.clamp(0, 100) as u8;
    Tone {
        gain: n[0].clamp(-40, 12) as i8,
        pitch: n[1].clamp(4000, 4800) as u16,
        curve: n[2].clamp(-4, 4) as i8,
        temper: n[3] != 0,
        temperament: n[4].clamp(0, rocktamed::tone::TEMPERAMENTS.len() as i32 - 1) as u8,
        tonality: n[5].clamp(0, 11) as u8,
        reverb: n[6] != 0,
        reverb_level: percent(n[7]),
        reverb_size: percent(n[8]),
        reverb_width: percent(n[9]),
        reverb_damping: percent(n[10]),
        chorus: n[11] != 0,
        chorus_level: percent(n[12]),
        chorus_depth: percent(n[13]),
        chorus_frequency: percent(n[14]),
    }
}

/// The sidecar of the module at `module`.
pub fn path(module: &str) -> PathBuf {
    PathBuf::from(format!("{module}.instruments"))
}

impl Sidecar {
    pub fn parse(text: &str) -> Self {
        let mut out = Sidecar::default();
        for line in text.lines() {
            // Five at most, so a path, last, keeps its spaces.
            let mut words = line.splitn(5, ' ');
            let slot = |w: Option<&str>| {
                usize::from_str_radix(w?, 16)
                    .ok()
                    .filter(|s| (1..=63).contains(s))
                    .map(|s| s - 1)
            };
            match words.next() {
                Some("sf2") => {
                    let (Some(slot), Some(Ok(bank)), Some(Ok(program)), Some(path)) = (
                        slot(words.next()),
                        words.next().map(str::parse),
                        words.next().map(str::parse::<u8>),
                        words.next(),
                    ) else {
                        continue;
                    };
                    out.dests.insert(
                        slot,
                        Dest::Font {
                            path: path.into(),
                            bank,
                            program: program & 0x7F,
                        },
                    );
                }
                Some("tone") => {
                    let Some(slot) = slot(words.next()) else {
                        continue;
                    };
                    let numbers: Vec<i32> = words
                        .flat_map(|w| w.split(' '))
                        .filter_map(|w| w.parse().ok())
                        .collect();
                    if let Ok(numbers) = <[i32; 15]>::try_from(numbers) {
                        out.tones.insert(slot, tone(numbers));
                    }
                }
                Some("midi") => {
                    let (Some(slot), Some(bank)) = (slot(words.next()), words.next()) else {
                        continue;
                    };
                    // The rest of the line, spaces and all: port names have them.
                    let port = words.collect::<Vec<_>>().join(" ");
                    if port.is_empty() {
                        continue;
                    }
                    let bank = match bank {
                        "-" => None,
                        b => match b.parse::<u8>() {
                            Ok(b) => Some(b & 0x7F),
                            Err(_) => continue,
                        },
                    };
                    out.dests.insert(slot, Dest::Device { port, bank });
                }
                Some("sloop") => {
                    let (Some(slot), Some(Ok(track))) =
                        (slot(words.next()), words.next().map(str::parse::<u8>))
                    else {
                        continue;
                    };
                    let port = words.collect::<Vec<_>>().join(" ");
                    if port.is_empty() || track > 3 {
                        continue;
                    }
                    out.dests.insert(slot, Dest::Sloop { port, track });
                }
                Some("vst3") => {
                    if let Some(slot) = slot(words.next()) {
                        let path = words.collect::<Vec<_>>().join(" ");
                        out.dests.insert(slot, Dest::Plugin(Which::at(path)));
                    }
                }
                Some("take") => {
                    if let Some(Ok(ms)) = words.next().map(str::parse::<i32>) {
                        out.take_offset = ms.clamp(-2000, 2000);
                    }
                }
                Some("track") => {
                    if let Some(Ok(track)) = words.next().map(str::parse::<usize>) {
                        let name = words.collect::<Vec<_>>().join(" ");
                        if let Some(name) = rocktamed::rmed::short_name(&name) {
                            if track < 64 {
                                out.names.insert(track, name);
                            }
                        }
                    }
                }
                Some("color") => {
                    if let (Some(Ok(track)), Some(Ok(color))) =
                        (words.next().map(str::parse), words.next().map(str::parse))
                    {
                        if track < 64 {
                            out.colors.insert(track, color);
                        }
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// Read the sidecar of the module at `module`; none, or an unreadable one, is empty.
    pub fn load(module: &str) -> Self {
        std::fs::read_to_string(path(module))
            .map(|text| Self::parse(&text))
            .unwrap_or_default()
    }
}

/// A font's path as a song keeps it, made absolute so the song still finds it when opened from
/// elsewhere.
#[cfg(feature = "sf2")]
pub fn absolute(path: &std::path::Path) -> String {
    std::path::absolute(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_line_is_read() {
        let mut sidecar = Sidecar::default();
        sidecar.dests.insert(
            4,
            Dest::Font {
                path: "/fonts/Grand Piano.sf2".into(),
                bank: 8,
                program: 12,
            },
        );
        sidecar
            .dests
            .insert(62, Dest::Plugin(Which::at("/Plug-Ins/Mini V3.vst3")));
        sidecar.dests.insert(61, Dest::Plugin(Which::default()));
        sidecar.dests.insert(
            9,
            Dest::Sloop {
                port: "Melodee FM-1".into(),
                track: 2,
            },
        );
        sidecar.dests.insert(
            6,
            Dest::Device {
                port: "IAC Driver Bus 1".into(),
                bank: None,
            },
        );
        sidecar.dests.insert(
            7,
            Dest::Device {
                port: "Synth".into(),
                bank: Some(3),
            },
        );
        sidecar.colors.insert(3, 2);
        sidecar.names.insert(3, "Bass, low end".into());
        sidecar.take_offset = 12;
        sidecar.tones.insert(
            4,
            Tone {
                gain: -6,
                pitch: 4320,
                curve: 2,
                temper: true,
                temperament: 4,
                tonality: 2,
                reverb: true,
                ..Tone::default()
            },
        );
        let text = "sf2 05 8 12 /fonts/Grand Piano.sf2\nmidi 07 - IAC Driver Bus 1\nmidi 08 3 Synth\nsloop 0A 2 Melodee FM-1\nvst3 3E\nvst3 3F /Plug-Ins/Mini V3.vst3\ntone 05 -6 4320 2 1 4 2 1 30 60 0 0 0 20 40 0\ncolor 3 2\ntrack 3 Bass, low end\ntake 12\n";
        // Slots as the tracker shows them.
        assert_eq!(Sidecar::parse(text), sidecar);
    }

    #[test]
    fn lines_it_does_not_know_are_skipped() {
        let sidecar = Sidecar::parse(
            "sf2 00 0 0 /x.sf2\nsf2 40 0 0 /x.sf2\nsf2 05 0 /old.sf2\nmidi 01 port\ncolor 99 1\n",
        );
        assert_eq!(
            sidecar,
            Sidecar::default(),
            "slot 0, slot 64, no program, a future kind, track 99"
        );
    }
}
