// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a song needs that the MMD format has no place for, kept beside it in
//! `song.med.instruments`: the SoundFont instruments, what each MIDI instrument plays through,
//! and the track colours. A
//! module saved by Rocktamed stays one OctaMED opens; a song without the file plays as OctaMED
//! would play it.
//!
//! One line per entry, words separated by single spaces, a path last so it may hold spaces:
//!
//! ```text
//! sf2 05 0 12 /Users/me/fonts/Piano.sf2
//! vst3 06
//! color 3 2
//! ```
//!
//! Slots are written as the tracker shows them, 1-based hex; tracks 0-based decimal, as the
//! track heads show them. A line this version does not know is skipped.

use std::collections::BTreeMap;
use std::path::PathBuf;

/// What a slot plays that the module does not say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dest {
    /// A SoundFont instrument: the slot plays this font's patch at `bank` and `program`. It is
    /// not a MIDI instrument, has no channel, and in the module is an empty slot.
    Font { path: String, bank: u8, program: u8 },
    /// A MIDI instrument played by the VST3 plugin loaded in the editor.
    Vst3,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sidecar {
    /// By slot, 0-based.
    pub dests: BTreeMap<usize, Dest>,
    /// By track: an index into the editor's track colours.
    pub colors: BTreeMap<usize, u8>,
}

/// The sidecar of the module at `module`.
pub fn path(module: &str) -> PathBuf {
    PathBuf::from(format!("{module}.instruments"))
}

impl Sidecar {
    pub fn parse(text: &str) -> Self {
        let mut out = Sidecar::default();
        for line in text.lines() {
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
                Some("vst3") => {
                    if let Some(slot) = slot(words.next()) {
                        out.dests.insert(slot, Dest::Vst3);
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

    pub fn format(&self) -> String {
        let mut out = String::new();
        for (slot, dest) in &self.dests {
            match dest {
                Dest::Font {
                    path,
                    bank,
                    program,
                } => out += &format!("sf2 {:02X} {bank} {program} {path}\n", slot + 1),
                Dest::Vst3 => out += &format!("vst3 {:02X}\n", slot + 1),
            }
        }
        for (track, color) in &self.colors {
            out += &format!("color {track} {color}\n");
        }
        out
    }

    /// Read the sidecar of the module at `module`; none, or an unreadable one, is empty.
    pub fn load(module: &str) -> Self {
        std::fs::read_to_string(path(module))
            .map(|text| Self::parse(&text))
            .unwrap_or_default()
    }

    /// Write it beside the module at `module`, or remove a stale one when there is nothing to
    /// keep, so a song with nothing extra has no extra file.
    pub fn store(&self, module: &str) -> std::io::Result<()> {
        let file = path(module);
        if *self == Sidecar::default() {
            return match std::fs::remove_file(&file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        std::fs::write(&file, self.format())
    }
}

/// A path written into the sidecar, made absolute so the song still finds it when opened from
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
    fn a_sidecar_survives_the_file() {
        let mut sidecar = Sidecar::default();
        sidecar.dests.insert(
            4,
            Dest::Font {
                path: "/fonts/Grand Piano.sf2".into(),
                bank: 8,
                program: 12,
            },
        );
        sidecar.dests.insert(62, Dest::Vst3);
        sidecar.colors.insert(3, 2);
        let text = sidecar.format();
        assert_eq!(
            text, "sf2 05 8 12 /fonts/Grand Piano.sf2\nvst3 3F\ncolor 3 2\n",
            "slots as the tracker shows them"
        );
        assert_eq!(Sidecar::parse(&text), sidecar);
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

    #[test]
    fn an_empty_sidecar_leaves_no_file() {
        let module = std::env::temp_dir()
            .join(format!("rocktamed-sidecar-{}.med", std::process::id()))
            .to_string_lossy()
            .into_owned();
        let mut sidecar = Sidecar::default();
        sidecar.colors.insert(0, 1);
        sidecar.store(&module).unwrap();
        assert_eq!(Sidecar::load(&module), sidecar);
        Sidecar::default().store(&module).unwrap();
        assert!(!path(&module).exists());
        Sidecar::default().store(&module).unwrap();
    }
}
