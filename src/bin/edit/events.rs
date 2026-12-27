// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! The window that lists the MIDI 2.0 events (RMED §5.5.4) of the cell at the cursor, to change them
//! one by one, add to them and take them away.

use super::*;
use rocktamed::mmd::Event;

/// How a message's second word is shown.
#[derive(Clone, Copy, PartialEq)]
enum Value {
    /// 0 to 100 %.
    Whole,
    /// -100 to 100 %, with nothing at the middle of the range.
    Centred,
    /// The same, counted from 0 as a signed number.
    Signed,
    /// A velocity in the upper half, 0 to 127; the lower is the attribute's and is left alone.
    Velocity,
    /// The message has none.
    None,
}

/// Every message a block may hold: its opcode, its name, its value, and what a new
/// one has for that.
const KINDS: [(u8, &str, Value, u32); 14] = [
    (0x9, "velocity", Value::Velocity, 0x8000_0000),
    (0x8, "release", Value::Velocity, 0x8000_0000),
    (0xE, "bend", Value::Centred, 0x8000_0000),
    (0x6, "note bend", Value::Centred, 0x8000_0000),
    (0xD, "pressure", Value::Whole, 0),
    (0xA, "note pressure", Value::Whole, 0),
    (0xB, "controller", Value::Whole, 0),
    (0x0, "note controller", Value::Whole, 0),
    (0x1, "assignable note controller", Value::Whole, 0),
    (0x2, "parameter", Value::Whole, 0),
    (0x3, "assignable parameter", Value::Whole, 0),
    (0x4, "parameter, by", Value::Signed, 0),
    (0x5, "assignable parameter, by", Value::Signed, 0),
    (0xF, "note management", Value::None, 0),
];

/// Where in the first word an event's index bytes are, and how far each goes.
fn index_bytes(opcode: u8) -> &'static [(u32, u32)] {
    match opcode {
        0x0 | 0x1 => &[(0, 255)],
        0xB => &[(8, 127)],
        0x2..=0x5 => &[(8, 127), (0, 127)],
        _ => &[],
    }
}

/// A new event of a kind, at the start of its line.
fn new_event(opcode: u8, line: usize, track: usize) -> Event {
    let value = KINDS.iter().find(|k| k.0 == opcode).map_or(0, |k| k.3);
    Event {
        line: line as u32,
        track: track as u16,
        position: 0,
        words: [0x4000_0000 | (opcode as u32) << 20, value],
    }
}

/// The value as it is shown.
fn shown(value: Value, word: u32) -> f64 {
    match value {
        Value::Whole => word as f64 / u32::MAX as f64 * 100.0,
        Value::Centred => (word as f64 - 2f64.powi(31)) / 2f64.powi(31) * 100.0,
        Value::Signed => word as i32 as f64 / 2f64.powi(31) * 100.0,
        Value::Velocity => (word >> 16) as f64 / 65535.0 * 127.0,
        Value::None => 0.0,
    }
}

/// The word that shows as `x`, keeping what of `word` is not the value.
fn taken(value: Value, word: u32, x: f64) -> u32 {
    // A float too large for an integer becomes the largest.
    match value {
        Value::Whole => (x / 100.0 * u32::MAX as f64).round() as u32,
        Value::Centred => ((x / 100.0 + 1.0) * 2f64.powi(31)).round() as u32,
        Value::Signed => (x / 100.0 * 2f64.powi(31)).round() as i32 as u32,
        Value::Velocity => ((x / 127.0 * 65535.0).round() as u32) << 16 | word & 0xFFFF,
        Value::None => word,
    }
}

/// One event's row. `true` when it is to be deleted.
fn row(ui: &mut egui::Ui, event: &mut Event) -> bool {
    let opcode = event.opcode().unwrap_or(0xFF);
    let kind = KINDS.iter().find(|k| k.0 == opcode);
    // A cell's velocity is only one at the very start of its line.
    let mut position = event.position as f64 / 65536.0 * 100.0;
    let at = egui::DragValue::new(&mut position)
        .range(0.0..=65535.0 / 65536.0 * 100.0)
        .speed(0.5)
        .fixed_decimals(1)
        .suffix(" %");
    if ui
        .add_enabled(opcode != 9, at)
        .on_hover_text("how far into the line")
        .changed()
    {
        event.position = (position / 100.0 * 65536.0).round().min(65535.0) as u16;
    }
    ui.label(kind.map_or("unknown message", |k| k.1));
    ui.horizontal(|ui| {
        for &(shift, most) in index_bytes(opcode) {
            let mut index = event.words[0] >> shift & 0xFF;
            if ui
                .add(egui::DragValue::new(&mut index).range(0..=most))
                .on_hover_text("its number")
                .changed()
            {
                event.words[0] = event.words[0] & !(0xFF << shift) | index << shift;
            }
        }
    });
    let value = kind.map_or(Value::None, |k| k.2);
    if opcode == 0xF {
        ui.horizontal(|ui| {
            for (bit, name, hint) in [
                (2, "detach", "controllers no longer reach notes sounding"),
                (1, "reset", "the note's controllers to where they start"),
            ] {
                let mut on = event.words[0] & bit != 0;
                if ui.checkbox(&mut on, name).on_hover_text(hint).changed() {
                    event.words[0] ^= bit;
                }
            }
        });
    } else if value == Value::None {
        ui.label("");
    } else {
        let range = match value {
            Value::Whole => 0.0..=100.0,
            Value::Velocity => 0.0..=127.0,
            _ => -100.0..=100.0,
        };
        let mut x = shown(value, event.words[1]);
        let drag = egui::DragValue::new(&mut x)
            .range(range)
            .speed(0.5)
            .max_decimals(3)
            .suffix(if value == Value::Velocity { "" } else { " %" });
        if ui.add(drag).changed() {
            event.words[1] = taken(value, event.words[1], x);
        }
    }
    ui.button("🗑").on_hover_text("delete this event").clicked()
}

/// Take away the events beside one cell.
pub(super) fn drop_events(block: &mut Block, line: usize, track: usize) {
    block
        .events
        .retain(|e| (e.line as usize, e.track as usize) != (line, track));
}

impl Editor {
    /// The window, while it is open. It follows the cursor.
    pub(super) fn events_window(&mut self, ctx: &egui::Context) {
        let mut open = self.events_open;
        if !open {
            return;
        }
        let (line, track) = (self.cursor.line, self.cursor.track);
        let Some(block) = self.module.blocks.get(self.block) else {
            return;
        };
        let note = block.note(line, track).unwrap_or_default();
        let here = |e: &Event| (e.line as usize, e.track as usize) == (line, track);
        let mut events: Vec<Event> = block.events.iter().copied().filter(here).collect();
        let before = events.clone();
        let mut dropped = None;
        egui::Window::new("MIDI 2.0 events")
            .open(&mut open)
            .resizable(false)
            .pivot(egui::Align2::RIGHT_BOTTOM)
            .default_pos(ctx.content_rect().right_bottom() - egui::vec2(24.0, 24.0))
            .show(ctx, |ui| {
                ui.label(format!(
                    "Block {:02}, line {line:02}, track {track:02}",
                    self.block
                ));
                if events.is_empty() {
                    ui.weak("none beside this cell");
                }
                egui::Grid::new("events of a cell")
                    .num_columns(5)
                    .show(ui, |ui| {
                        for (i, event) in events.iter_mut().enumerate() {
                            ui.push_id(i, |ui| ui.label(format!("{}", i + 1)));
                            if row(ui, event) {
                                dropped = Some(i);
                            }
                            ui.end_row();
                        }
                    });
                ui.menu_button("add", |ui| {
                    for (opcode, name, ..) in KINDS {
                        // One velocity to a note, and none without.
                        let fits =
                            opcode != 9 || note.note != 0 && !events.iter().any(Event::is_velocity);
                        if ui.add_enabled(fits, egui::Button::new(name)).clicked() {
                            events.push(new_event(opcode, line, track));
                            ui.close();
                        }
                    }
                });
                ui.weak("Heard on MIDI and plugin instruments only.");
            });
        self.events_open = open;
        if let Some(i) = dropped {
            events.remove(i);
        }
        if events == before {
            return;
        }
        // A value being dragged or typed is one undo; adding and deleting are one each.
        let key = (events.len() == before.len()).then(|| {
            format!(
                "events {} {line} {track} {}",
                self.block,
                changed(&before, &events)
            )
        });
        self.change_block(self.block, key, |b| {
            drop_events(b, line, track);
            for event in events {
                b.insert_event(event);
            }
        });
    }
}

/// Which of the events changed.
fn changed(before: &[Event], after: &[Event]) -> usize {
    before.iter().zip(after).take_while(|(a, b)| a == b).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_shown_and_taken_back() {
        for (value, word, x) in [
            (Value::Whole, 0, 0.0),
            (Value::Whole, u32::MAX, 100.0),
            (Value::Centred, 0x8000_0000, 0.0),
            (Value::Centred, 0, -100.0),
            (Value::Centred, 0xC000_0000, 50.0),
            (Value::Signed, 0xC000_0000, -50.0),
            (Value::Velocity, 0xFFFF_1234, 127.0),
        ] {
            assert_eq!(shown(value, word), x);
            assert_eq!(taken(value, word, x), word);
        }
        assert_eq!(taken(Value::Centred, 0, 100.0), u32::MAX);
        assert_eq!(taken(Value::Signed, 0, 100.0), i32::MAX as u32);
    }

    /// Every kind offered is one the format allows, and the window has a name for each of those.
    #[test]
    fn the_kinds_are_the_formats() {
        let mut opcodes: Vec<u8> = KINDS.iter().map(|k| k.0).collect();
        opcodes.sort();
        assert_eq!(
            opcodes,
            [0, 1, 2, 3, 4, 5, 6, 8, 9, 0xA, 0xB, 0xD, 0xE, 0xF]
        );
        for (opcode, ..) in KINDS {
            assert_eq!(new_event(opcode, 0, 0).opcode(), Some(opcode));
        }
    }
}
