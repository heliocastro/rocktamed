// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Recording a MIDI keyboard into a block.
//!
//! With the song stopped, or playing without *follow*, a key is entered at the cursor as a typed
//! note is. While the song plays and the editor follows it, keys go on the line being played, and
//! what else the keyboard says goes beside them as MIDI 2.0 events (RMED §5.5.4), at the time it
//! was said. A keyboard that speaks MIDI 1.0 is recorded the same way, its values scaled up.

use rocktamed::mmd::{Block, Event};
use rocktamed::replay::Playhead;
use rocktamed::ump::Packet;

use super::{songfile, Editor};

/// A line, in the 65536ths of it an event's position counts.
const LINE: i64 = 0x1_0000;

/// A key down while recording a playing song.
#[derive(Debug, Clone, Copy)]
pub(super) struct Held {
    key: u8,
    track: usize,
    block: usize,
    /// When it went down, and how far its note was moved to be on a line, from the block's start.
    played: i64,
    moved: i64,
}

/// What recording a playing song keeps from one message to the next.
#[derive(Debug, Default)]
pub(super) struct Recording {
    held: Vec<Held>,
    /// Counts the times all keys were up, so that what was played between two of them is one undo.
    phrase: usize,
}

impl Editor {
    /// Record what the keyboard sent, each message with where the song was when it came.
    pub(super) fn record_heard(&mut self, heard: Vec<(Packet, Option<Playhead>)>) {
        for (packet, head) in heard {
            let at = head.filter(|_| self.follow && self.transport.is_playing());
            self.record_packet(&packet, at);
        }
    }

    fn record_packet(&mut self, packet: &Packet, at: Option<Playhead>) {
        let words = packet.pair();
        let [_, status, key, _] = words[0].to_be_bytes();
        let place = at.and_then(|head| {
            let line = head.line as i64 * LINE;
            let tick = head.tick as i64 * LINE / head.ticks.max(1) as i64;
            Some((head.block? as usize, line + tick))
        });
        let Some((block, at)) = place else {
            self.recording.held.clear();
            if status & 0xF0 == 0x90 {
                self.record_key(key, Some(words));
            }
            return;
        };
        if status & 0xF0 == 0x90 {
            self.record_playing_key(key, words, block, at);
        } else {
            self.record_event(words, block, at);
        }
    }

    /// Whether the song can hold MIDI 2.0 events for the current instrument: an `.rmed`, and an
    /// instrument that is sent MIDI.
    fn keeps_events(&self) -> bool {
        let slot = self.instrument as usize - 1;
        let instrument = self.module.song.instruments.get(slot);
        (self.path.is_empty() || songfile::is_rmed(&self.path))
            && instrument.is_some_and(|i| i.is_midi())
    }

    /// The event that gives a recorded note the velocity it was heard at: the key's, times the
    /// instrument's volume, whose place it takes.
    pub(super) fn velocity_event(&self, words: [u32; 2]) -> Option<Event> {
        if !self.keeps_events() {
            return None;
        }
        let instrument = self
            .module
            .song
            .instruments
            .get(self.instrument as usize - 1)?;
        let velocity = (words[1] >> 16) * instrument.volume.min(64) as u32 / 64;
        Some(Event {
            words: [
                words[0] & 0xF0F0_00FF,
                velocity.max(1) << 16 | words[1] & 0xFFFF,
            ],
            ..Event::default()
        })
    }

    /// A key while the song plays: its note goes on the nearest line of the block being played, on
    /// the cursor's track, or the next to its right that holds no key.
    fn record_playing_key(&mut self, key: u8, words: [u32; 2], block: usize, at: i64) {
        let Some(note) = self.recorded_note(key) else {
            return;
        };
        let Some((lines, tracks)) = self
            .module
            .blocks
            .get(block)
            .map(|b| (b.lines as i64, b.tracks as usize))
        else {
            return;
        };
        let recording = &mut self.recording;
        recording.held.retain(|h| h.key != key);
        if recording.held.is_empty() {
            recording.phrase += 1;
        }
        let track = (self.cursor.track..tracks)
            .find(|t| recording.held.iter().all(|h| h.track != *t))
            .unwrap_or(self.cursor.track);
        let line = ((at + LINE / 2) / LINE).min(lines - 1);
        recording.held.retain(|h| h.track != track);
        recording.held.push(Held {
            key,
            track,
            block,
            played: at,
            moved: line * LINE - at,
        });
        let velocity = self.velocity_event(words);
        let instrument = self.instrument;
        self.change_block(block, self.phrase(), |b| {
            if let Some(cell) = b.note_mut(line as usize, track) {
                cell.note = note;
                cell.instrument = instrument;
                drop_events(b, line as usize, track);
                if let Some(event) = velocity {
                    b.insert_event(Event {
                        line: line as u32,
                        track: track as u16,
                        ..event
                    });
                }
            }
        });
    }

    /// Anything but a key going down while the song plays: beside the note it is about, or for a
    /// message about the whole channel, the last one played.
    fn record_event(&mut self, words: [u32; 2], block: usize, at: i64) {
        let opcode = (words[0] >> 20) as u8 & 0x0F;
        let key = (words[0] >> 8) as u8 & 0x7F;
        let of_note = matches!(opcode, 0x0 | 0x1 | 0x6 | 0x8 | 0xA | 0xF);
        let held = self.recording.held.iter().rev();
        let held = held.copied().find(|h| !of_note || h.key == key);
        if opcode == 0x8 {
            self.recording.held.retain(|h| h.key != key);
        }
        // The program is the instrument's, and there is no message 7.
        if matches!(opcode, 0x7 | 0xC) || of_note && held.is_none() || !self.keeps_events() {
            return;
        }
        let Some(lines) = self.module.blocks.get(block).map(|b| b.lines as i64) else {
            return;
        };
        let mut time = at;
        if let Some(held) = held {
            // As far from its note as it was played, and never before it.
            time += held.moved;
            if held.block == block && at >= held.played {
                time = time.max(held.played + held.moved + (opcode == 0x8) as i64);
            }
        }
        let time = time.clamp(0, lines * LINE - 1);
        let mask = if of_note { 0xF0F0_00FF } else { 0xF0F0_FFFF };
        let event = Event {
            line: (time / LINE) as u32,
            track: held.map_or(self.cursor.track, |h| h.track) as u16,
            position: (time % LINE) as u16,
            words: [words[0] & mask, words[1]],
        };
        self.change_block(block, self.phrase(), |b| {
            // The song's position comes a buffer at a time: of one thing said twice at one time,
            // only the last can be heard.
            let same = |e: &Event| {
                Event {
                    words: event.words,
                    ..*e
                } == event
                    && e.words[0] == event.words[0]
            };
            match b.events.iter_mut().find(|e| same(e)) {
                Some(there) => *there = event,
                None => b.insert_event(event),
            }
        });
    }

    fn phrase(&self) -> Option<String> {
        Some(format!("recording {}", self.recording.phrase))
    }
}

/// Take away the events beside one cell.
pub(super) fn drop_events(block: &mut Block, line: usize, track: usize) {
    block
        .events
        .retain(|e| (e.line as usize, e.track as usize) != (line, track));
}

#[cfg(test)]
mod tests {
    use super::*;
    use rocktamed::mmd::Module;

    fn editor() -> Editor {
        let mut editor = Editor::new(Module::new_song().unwrap(), String::new());
        editor.add_midi();
        editor.instrument = 1;
        editor
    }

    fn at(line: usize, tick: u8) -> Option<Playhead> {
        Some(Playhead {
            order: 0,
            block: Some(0),
            line,
            tick,
            ticks: 8,
        })
    }

    fn hear(editor: &mut Editor, words: [u32; 2], at: Option<Playhead>) {
        editor.record_packet(&Packet::voice(words), at);
    }

    /// Stopped, a key goes in at the cursor with its velocity, half of it for half the volume; in
    /// a .med, or on a sampled instrument, without.
    #[test]
    fn a_key_entered_keeps_its_velocity_where_the_song_can() {
        let on = [0x4090_3C00, 0x8000_0000];
        let mut e = editor();
        e.module.song.instruments[0].volume = 32;
        hear(&mut e, on, None);
        let block = &e.module.blocks[0];
        assert_ne!(block.note(0, 0).unwrap().note, 0);
        assert_eq!(block.events.len(), 1);
        assert_eq!(block.events[0].words, [0x4090_0000, 0x4000_0000]);
        assert_eq!(e.cursor.line, 1);
        e.undo();
        assert_eq!(e.module.blocks[0].events, []);
        assert!(
            e.module.blocks[0].note(0, 0).unwrap().is_empty(),
            "one undo"
        );

        for (path, slot) in [("song.med", 1), ("", 2)] {
            let mut e = editor();
            e.path = path.into();
            e.instrument = slot;
            hear(&mut e, on, None);
            assert_ne!(e.module.blocks[0].note(0, 0).unwrap().note, 0);
            assert_eq!(e.module.blocks[0].events, [], "{path} {slot}");
        }
    }

    /// Playing, a chord goes across tracks on the nearest line, and what is said of each note goes
    /// with it, as long after it as it was played. All of it is one undo.
    #[test]
    fn a_chord_played_along_keeps_its_bends_and_releases() {
        let mut e = editor();
        hear(&mut e, [0x4090_3C00, 0x8000_0000], at(3, 6)); // nearest line 4, a quarter later
        hear(&mut e, [0x4090_4000, 0x9000_0000], at(4, 0));
        hear(&mut e, [0x4060_4000, 0xA000_0000], at(4, 2)); // a bend of the second
        hear(&mut e, [0x4060_4000, 0xB000_0000], at(4, 2)); // and again at once
        hear(&mut e, [0x40E0_0000, 0xC000_0000], at(4, 3)); // the channel's bend: the last's
        hear(&mut e, [0x40C0_0000, 0x0100_0000], at(4, 3)); // a program: not kept
        hear(&mut e, [0x4060_3E00, 0xA000_0000], at(4, 3)); // a key not down
        hear(&mut e, [0x4080_3C00, 0x1234_0000], at(4, 4));
        let block = &e.module.blocks[0];
        for track in [0, 1] {
            assert_ne!(block.note(4, track).unwrap().note, 0, "track {track}");
        }
        let got: Vec<_> = block
            .events
            .iter()
            .map(|e| {
                (
                    e.line,
                    e.track,
                    e.position,
                    e.words[0] >> 20 & 0xF,
                    e.words[1],
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                (4, 0, 0, 0x9, 0x8000_0000),
                (4, 1, 0, 0x9, 0x9000_0000),
                (4, 1, 0x4000, 0x6, 0xB000_0000),
                (4, 1, 0x6000, 0xE, 0xC000_0000),
                (4, 0, 0xC000, 0x8, 0x1234_0000),
            ]
        );
        assert!(block.events.iter().all(|e| e.words[0] & 0x0F0F_FF00 == 0));
        assert_eq!(
            crate::describe(&block.events[block.events_of(4)], 1).unwrap(),
            "MIDI 2.0: velocity 71.4, note bend, bend"
        );
        e.undo();
        assert!(e.module.blocks[0].notes.iter().all(|n| n.is_empty()));
        assert_eq!(e.module.blocks[0].events, []);
        e.redo();
        assert_eq!(e.module.blocks[0].events.len(), 5);
    }

    /// A note's events go with it: deleted together, its velocity gone when another is typed, and
    /// those past the end when the block is cut short.
    #[test]
    fn events_go_with_their_cells() {
        let mut e = editor();
        e.step = 0;
        let play = |e: &mut Editor| {
            hear(e, [0x4090_3C00, 0x8000_0000], at(40, 0));
            hear(e, [0x4080_3C00, 0x8000_0000], at(40, 4));
            assert_eq!(e.module.blocks[0].events.len(), 2);
        };
        play(&mut e);
        e.cursor.line = 40;
        e.key(eframe::egui::Key::Z, eframe::egui::Modifiers::NONE);
        assert_eq!(e.module.blocks[0].events.len(), 1, "the release stays");
        e.undo();
        assert_eq!(e.module.blocks[0].events.len(), 2);
        e.key(eframe::egui::Key::Delete, eframe::egui::Modifiers::NONE);
        assert_eq!(e.module.blocks[0].events, []);
        assert!(e.module.blocks[0].note(40, 0).unwrap().is_empty());
        e.undo();
        e.resize_block(32);
        assert_eq!(e.module.blocks[0].events, []);
        e.undo();
        assert_eq!(e.module.blocks[0].events.len(), 2);
    }
}
