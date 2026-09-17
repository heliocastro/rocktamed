// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! The editor, so far: a module viewer.
//!
//!     cargo run --features gui --bin rocktamed-edit -- song.med
//!
//! A tracker screen is a large grid of monospace cells redrawn every frame, which is what
//! immediate mode is for. Nothing here edits anything yet; this is the pattern grid, the block
//! list and the instrument list, which between them exercise every part of the parser a human can
//! check by looking.

use eframe::egui;
use rocktamed::mmd::{Block, Module, Note};

const CELL: f32 = 13.0;

fn main() -> eframe::Result {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("usage: rocktamed-edit <module>");
        std::process::exit(1);
    };
    let module = match std::fs::read(&path)
        .map_err(|e| e.to_string())
        .and_then(|raw| Module::parse(&raw).map_err(|e| e.to_string()))
    {
        Ok(module) => module,
        Err(e) => {
            eprintln!("{path}: {e}");
            std::process::exit(1);
        }
    };

    let title = module.name.clone().unwrap_or_else(|| path.clone());
    eframe::run_native(
        &format!("rocktamed — {title}"),
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default().with_inner_size([1100.0, 720.0]),
            ..Default::default()
        },
        Box::new(|_| Ok(Box::new(Editor::new(module, path)))),
    )
}

struct Editor {
    module: Module,
    path: String,
    block: usize,
    /// Which entry of the song order is selected, when the user picks from it.
    highlight_line: Option<usize>,
}

impl Editor {
    fn new(module: Module, path: String) -> Self {
        Editor {
            module,
            path,
            block: 0,
            highlight_line: None,
        }
    }
}

/// A note as a tracker shows it: `C-3 01 0C40`, or dashes where a field is empty.
fn cells(note: Note) -> [String; 3] {
    const NAMES: [&str; 12] = [
        "C-", "C#", "D-", "D#", "E-", "F-", "F#", "G-", "G#", "A-", "A#", "B-",
    ];
    let pitch = if note.note == 0 {
        "---".to_string()
    } else {
        let n = note.note as usize - 1;
        format!("{}{}", NAMES[n % 12], n / 12 + 1)
    };
    let instrument = if note.instrument == 0 {
        "--".into()
    } else {
        format!("{:02X}", note.instrument)
    };
    let command = if note.command == 0 && note.data == 0 {
        "----".into()
    } else {
        format!("{:02X}{:02X}", note.command, note.data)
    };
    [pitch, instrument, command]
}

fn grid(ui: &mut egui::Ui, block: &Block, highlight: Option<usize>) {
    let font = egui::FontId::monospace(CELL);
    egui::ScrollArea::both().show(ui, |ui| {
        egui::Grid::new("pattern")
            .spacing([10.0, 1.0])
            .striped(true)
            .show(ui, |ui| {
                ui.label(egui::RichText::new("ln").font(font.clone()).weak());
                for track in 0..block.tracks {
                    ui.label(
                        egui::RichText::new(format!("track {track}"))
                            .font(font.clone())
                            .weak(),
                    );
                }
                ui.end_row();

                for line in 0..block.lines as usize {
                    let selected = highlight == Some(line);
                    let mut number = egui::RichText::new(format!("{line:02X}")).font(font.clone());
                    // Trackers mark every fourth line; it is the only way to read timing at a glance.
                    if line % 4 == 0 {
                        number = number.strong();
                    }
                    if selected {
                        number = number.background_color(ui.visuals().selection.bg_fill);
                    }
                    ui.label(number);

                    for track in 0..block.tracks as usize {
                        let note = block.note(line, track).unwrap_or_default();
                        let [pitch, instrument, command] = cells(note);
                        let text = format!("{pitch} {instrument} {command}");
                        let mut rich = egui::RichText::new(text).font(font.clone());
                        if note.note == 0 && note.command == 0 && note.data == 0 {
                            rich = rich.weak();
                        }
                        if selected {
                            rich = rich.background_color(ui.visuals().selection.bg_fill);
                        }
                        ui.label(rich);
                    }
                    ui.end_row();
                }
            });
    });
}

impl eframe::App for Editor {
    fn ui(&mut self, root: &mut egui::Ui, _: &mut eframe::Frame) {
        egui::Panel::left("song")
            .default_size(260.0)
            .show(root, |ui| {
                let song = &self.module.song;
                ui.heading("Song");
                ui.label(format!("{:?}", self.module.format));
                ui.label(&self.path);
                if let Some(name) = &self.module.name {
                    ui.label(format!("name: {name}"));
                }
                ui.label(format!(
                    "tempo {} / {} ticks",
                    song.default_tempo, song.tempo2
                ));
                ui.label(format!(
                    "{} tracks, master volume {}",
                    song.num_tracks, song.master_volume
                ));
                ui.label(format!(
                    "{} blocks, {} sequences, {} sections",
                    self.module.blocks.len(),
                    song.sequences.len(),
                    song.sections.len()
                ));

                ui.separator();
                ui.heading("Blocks");
                egui::ScrollArea::vertical()
                    .max_height(220.0)
                    .show(ui, |ui| {
                        for (i, block) in self.module.blocks.iter().enumerate() {
                            let label = if block.name.is_empty() {
                                format!("{i:02} — {}x{}", block.tracks, block.lines)
                            } else {
                                format!("{i:02} — {}", block.name)
                            };
                            if ui.selectable_label(self.block == i, label).clicked() {
                                self.block = i;
                                self.highlight_line = None;
                            }
                        }
                    });

                ui.separator();
                ui.heading("Instruments");
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for (i, sample) in self.module.samples.iter().enumerate() {
                        let Some(sample) = sample else { continue };
                        let settings = song.instruments.get(i).copied().unwrap_or_default();
                        ui.label(
                            egui::RichText::new(format!(
                                "{:02X} {:<12} vol {:>2} {}",
                                i + 1,
                                kind(sample),
                                settings.volume,
                                if settings.is_midi() { "midi" } else { "" }
                            ))
                            .font(egui::FontId::monospace(CELL - 1.0)),
                        );
                    }
                });
            });

        egui::CentralPanel::default_margins().show(root, |ui| {
            let Some(block) = self.module.blocks.get(self.block) else {
                ui.label("this module has no blocks");
                return;
            };
            ui.horizontal(|ui| {
                ui.heading(format!("Block {:02}", self.block));
                ui.label(format!("{} tracks × {} lines", block.tracks, block.lines));
            });
            ui.separator();
            grid(ui, block, self.highlight_line);
        });
    }
}

fn kind(sample: &rocktamed::mmd::Sample) -> &'static str {
    use rocktamed::mmd::SampleData::*;
    match sample.data {
        Pcm8(_) => "8-bit",
        Pcm16(_) => "16-bit",
        MultiOctave { .. } => "multi-octave",
        Synth(_) => "synth",
        Hybrid(_) => "hybrid",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_fields_show_as_dashes() {
        let [pitch, instrument, command] = cells(Note::default());
        assert_eq!(
            (pitch.as_str(), instrument.as_str(), command.as_str()),
            ("---", "--", "----")
        );
    }

    /// Note 1 is C-1, and an octave later is C-2: the same numbering the period tables use, where
    /// index 0 of a table is C-1 (docs/src/re/11-period-tables.md).
    #[test]
    fn note_names_start_at_c1() {
        let name = |note| {
            cells(Note {
                note,
                ..Note::default()
            })[0]
                .clone()
        };
        assert_eq!(name(1), "C-1");
        assert_eq!(name(2), "C#1");
        assert_eq!(name(12), "B-1");
        assert_eq!(name(13), "C-2");
        assert_eq!(name(63), "D-6", "the top of the range MED allows");
    }

    #[test]
    fn a_command_shows_even_without_a_note() {
        let [pitch, _, command] = cells(Note {
            command: 0x0C,
            data: 0x40,
            ..Note::default()
        });
        assert_eq!((pitch.as_str(), command.as_str()), ("---", "0C40"));
    }

    #[test]
    fn an_instrument_is_two_hex_digits() {
        let [_, instrument, _] = cells(Note {
            instrument: 0x2F,
            ..Note::default()
        });
        assert_eq!(instrument, "2F");
    }
}
