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

/// Repaint interval while playing. The playhead only moves a line every few hundred frames of
/// audio, but the follow has to look continuous, so the UI asks for 60 Hz rather than waiting for
/// input.
const FRAME: std::time::Duration = std::time::Duration::from_micros(16_667);

#[cfg(feature = "audio")]
#[path = "edit/transport.rs"]
mod transport;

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
    /// Follow the playhead, rather than staying where the user scrolled to.
    follow: bool,
    #[cfg(feature = "audio")]
    transport: transport::Transport,
}

impl Editor {
    fn new(module: Module, path: String) -> Self {
        Editor {
            module,
            path,
            block: 0,
            follow: true,
            #[cfg(feature = "audio")]
            transport: transport::Transport::default(),
        }
    }

    /// The line playing in the block on screen, if that is the block being played.
    #[cfg(feature = "audio")]
    fn playing_line(&self) -> Option<usize> {
        let head = self.transport.playhead()?;
        (head.block == Some(self.block as u16)).then_some(head.line)
    }

    #[cfg(not(feature = "audio"))]
    fn playing_line(&self) -> Option<usize> {
        None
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

/// Draw the pattern.
///
/// Only the rows the viewport can show are built: a 128-line block on sixteen tracks is two
/// thousand cells, and formatting all of them every frame does not hold 60 fps. `show_rows` keeps
/// the per-frame cost proportional to the window rather than to the block.
fn grid(ui: &mut egui::Ui, block: &Block, playing: Option<usize>, follow: bool) {
    let font = egui::FontId::monospace(CELL);
    let row_height = ui.text_style_height(&egui::TextStyle::Monospace) + 1.0;
    let rows = block.lines as usize;

    let mut area = egui::ScrollArea::both();
    if follow {
        if let Some(line) = playing {
            // Keep the playing line a third of the way down rather than pinned to an edge, so
            // what is coming next is visible.
            let offset = (line as f32 * row_height - ui.available_height() / 3.0).max(0.0);
            area = area.vertical_scroll_offset(offset);
        }
    }

    area.show_rows(ui, row_height, rows, |ui, range| {
        egui::Grid::new("pattern")
            .spacing([10.0, 1.0])
            .striped(true)
            .show(ui, |ui| {
                for line in range {
                    let selected = playing == Some(line);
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
                        let mut rich =
                            egui::RichText::new(format!("{pitch} {instrument} {command}"))
                                .font(font.clone());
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
                                // Picking a block by hand means the user wants to look at it,
                                // not to be dragged back to whatever is playing.
                                self.follow = false;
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

        #[cfg(feature = "audio")]
        {
            if let Some(head) = self.transport.playhead() {
                if self.follow {
                    if let Some(block) = head.block {
                        self.block = block as usize;
                    }
                }
                // Only ask for frames while something is moving.
                root.ctx().request_repaint_after(FRAME);
                let _ = head;
            }
        }

        egui::Panel::top("transport").show(root, |ui| {
            ui.horizontal(|ui| {
                #[cfg(feature = "audio")]
                {
                    let playing = self.transport.is_playing();
                    if ui
                        .button(if playing { "■ stop" } else { "▶ play" })
                        .clicked()
                    {
                        if playing {
                            self.transport.stop();
                        } else if let Err(e) = self.transport.play(self.module.clone()) {
                            eprintln!("cannot play: {e}");
                        }
                    }
                    ui.checkbox(&mut self.follow, "follow");
                    if let Some(head) = self.transport.playhead() {
                        ui.label(format!(
                            "order {:02} block {:?} line {:02X} tick {}",
                            head.order, head.block, head.line, head.tick
                        ));
                    }
                }
                #[cfg(not(feature = "audio"))]
                ui.label("built without audio: rebuild with --features gui,audio to play");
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
                ui.separator();
                // Measured, not assumed: the number is here so the 60 fps target is checkable.
                let dt = ui.ctx().input(|i| i.stable_dt);
                ui.label(format!("{:.1} fps", 1.0 / dt.max(1e-6)));
            });
            ui.separator();
            let playing = self.playing_line();
            grid(ui, block, playing, self.follow && playing.is_some());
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
