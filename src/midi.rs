// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! MIDI out: the stream `Player_midi` sends for instruments the module does not carry.
//!
//! An instrument slot with a MIDI channel set is a voice on the other end of a cable, and the
//! player's job is only to send it messages (docs/src/re/18-midi-pass.md). This module is the
//! cable: the player hands each complete message to a [`MidiSink`], stamped with the output frame
//! it belongs to, and what is on the other end — a recorder, a file, a SoundFont, a plugin — is
//! the sink's business. PLAN.md, Phase 6, has the rest.

/// Where MIDI messages go.
///
/// Called from inside [`crate::replay::Player::render`], so on the audio thread when the player
/// is live: an implementation must not allocate, lock or do I/O in `event`.
pub trait MidiSink: Send {
    /// One complete message — status byte and all, never running status — at `frame`, counted in
    /// output frames from the start of playback.
    fn event(&mut self, frame: u64, message: &[u8]);
}

/// A sink that keeps everything, for tests, for comparison against the original and for writing
/// files. Not for the audio thread: it allocates.
#[derive(Debug, Default, Clone)]
pub struct Recorder {
    pub events: Vec<(u64, Vec<u8>)>,
}

impl MidiSink for Recorder {
    fn event(&mut self, frame: u64, message: &[u8]) {
        self.events.push((frame, message.to_vec()));
    }
}

/// The messages as bytes on the wire, the way `Player_midi` puts them there: a channel status
/// byte that repeats the previous one is dropped (running status), and anything from `0xF0` up is
/// always sent (the transmit routine at `0x234A`, docs/src/re/18-midi-pass.md).
///
/// Running status lasts one tick. The player clears its record of the last status at the start of
/// every tick (`0x099E`), so the first message of each tick carries its status byte even when it
/// repeats the last one sent. The messages of one tick are the ones sharing a frame.
///
/// This is what a capture of the original's serial port has to be compared against.
pub fn wire<'a>(messages: impl IntoIterator<Item = (u64, &'a [u8])>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut last = 0u8;
    let mut tick = None;
    for (frame, message) in messages {
        if tick != Some(frame) {
            tick = Some(frame);
            last = 0;
        }
        for &byte in message {
            if (0x80..=0xEF).contains(&byte) {
                if byte == last {
                    continue;
                }
                last = byte;
            }
            out.push(byte);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_repeated_status_byte_is_dropped_on_the_wire() {
        let notes: [(u64, &[u8]); 3] = [
            (0, &[0x92, 60, 100]),
            (0, &[0x92, 64, 100]),
            (0, &[0x93, 67, 100]),
        ];
        assert_eq!(
            wire(notes),
            vec![0x92, 60, 100, 64, 100, 0x93, 67, 100],
            "the second note on channel 3 rides the first one's status"
        );
    }

    /// A program change between two note-ons on the same channel breaks the run, so the second
    /// note-on has to carry its status again.
    #[test]
    fn a_different_status_between_breaks_the_run() {
        let messages: [(u64, &[u8]); 3] =
            [(0, &[0x90, 60, 1]), (0, &[0xC0, 4]), (0, &[0x90, 62, 1])];
        assert_eq!(wire(messages), vec![0x90, 60, 1, 0xC0, 4, 0x90, 62, 1]);
    }

    /// The pattern captured from the original: a note, then on the next line a release and a new
    /// note. The release starts a new tick, so it repeats the status; the note after it in the same
    /// tick does not.
    #[test]
    fn running_status_starts_again_every_tick() {
        let messages: [(u64, &[u8]); 3] = [
            (0, &[0x90, 0x20, 0x7F]),
            (500, &[0x90, 0x20, 0]),
            (500, &[0x90, 0x20, 0x7F]),
        ];
        assert_eq!(
            wire(messages),
            vec![0x90, 0x20, 0x7F, 0x90, 0x20, 0x00, 0x20, 0x7F]
        );
    }
}
