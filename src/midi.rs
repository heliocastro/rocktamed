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
/// is live: an implementation must not allocate, lock or do I/O in `event`, and a sink used there
/// must itself be `Send`. The trait does not require it, because a CLAP plugin's instance is bound
/// to the thread that made it and cannot honestly implement `Send`.
pub trait MidiSink {
    /// One complete message — status byte and all, never running status — at `frame`, counted in
    /// output frames from the start of playback.
    fn event(&mut self, frame: u64, message: &[u8]);

    /// A message a MIDI 2.0 keyboard sent, whole, for a sink that takes MIDI 2.0. Any other is
    /// given the MIDI 1.0 messages that say the same, which is the default. The song's own stream
    /// never comes this way: it is MIDI 1.0.
    fn packet(&mut self, frame: u64, packet: &crate::ump::Packet) {
        crate::ump::as_midi1(packet, |message| self.event(frame, message));
    }

    /// A note for instrument `slot` (0-based), which plays through a SoundFont of its own rather
    /// than MIDI (see [`crate::replay::Player::set_font_slots`]). Not part of the MIDI stream:
    /// a sink that is a cable ignores it, which is the default.
    fn slot_event(&mut self, _frame: u64, _slot: u8, _message: &[u8]) {}
}

/// A sink that sounds: it is handed a piece's messages through [`MidiSink::event`], and then
/// [`Voice::play`] adds what they play to that piece. A SoundFont and a plugin are both one, and
/// several play one song together through [`render`].
pub trait Voice: MidiSink {
    /// Add this piece's sound to `piece`, interleaved stereo, at most [`PIECE`] frames.
    fn play(&mut self, piece: &mut [f32]);
}

/// Frames per piece in [`render`]: the most a plugin is handed at once.
pub const PIECE: usize = crate::limits::PIECE;

/// A message's sample offset within a piece: `frame` counted from `start`, over `frames` frames,
/// clamped to the piece. An empty piece has no frame to land on and gets zero.
#[cfg_attr(not(any(feature = "clap", feature = "vst3")), allow(dead_code))]
pub(crate) fn offset(frame: u64, start: u64, frames: usize) -> u32 {
    frame
        .saturating_sub(start)
        .min(frames.saturating_sub(1) as u64) as u32
}

/// Whether a message is for one of `channels`, one bit per MIDI channel (bit 0 is channel 1).
/// Messages that are for no channel in particular — system messages, dumps — are for all.
pub fn on(channels: u16, message: &[u8]) -> bool {
    match message.first() {
        Some(&status) if (0x80..0xF0).contains(&status) => channels >> (status & 0x0F) & 1 != 0,
        _ => true,
    }
}

/// Render the player and `voices` together into `out`, interleaved stereo: each piece the player
/// renders, every voice is given its messages and adds its sound.
pub fn render(player: &mut crate::replay::Player, out: &mut [f32], voices: &mut [&mut dyn Voice]) {
    struct Fan<'a, 'b>(&'a mut [&'b mut dyn Voice]);
    impl MidiSink for Fan<'_, '_> {
        fn event(&mut self, frame: u64, message: &[u8]) {
            for voice in self.0.iter_mut() {
                voice.event(frame, message);
            }
        }
        fn packet(&mut self, frame: u64, packet: &crate::ump::Packet) {
            for voice in self.0.iter_mut() {
                voice.packet(frame, packet);
            }
        }
        fn slot_event(&mut self, frame: u64, slot: u8, message: &[u8]) {
            for voice in self.0.iter_mut() {
                voice.slot_event(frame, slot, message);
            }
        }
    }
    for piece in out.chunks_mut(PIECE * 2) {
        player.render_midi(piece, &mut Fan(voices));
        for voice in voices.iter_mut() {
            voice.play(piece);
        }
    }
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

/// Ticks per quarter note in the files [`smf`] writes. With the tempo it sets (half a second per
/// quarter) one tick is one millisecond, which is finer than any player tick (20 ms at 50 Hz).
const DIVISION: u16 = 500;

/// The messages as a Standard MIDI File, format 0: one track, every channel in it.
///
/// `rate` is the output rate the frames were counted at, `end` the frame the render stopped at.
/// A note still held at `end` — the render ran out before the song did — is released there, so
/// the file never leaves a note hanging on whatever plays it.
pub fn smf(events: &[(u64, Vec<u8>)], rate: u32, end: u64) -> Vec<u8> {
    let tick = |frame: u64| (frame as u128 * 1000 / rate.max(1) as u128) as u32;
    let mut track = Vec::new();
    // Tempo: 500 000 µs per quarter.
    track.extend_from_slice(&[0x00, 0xFF, 0x51, 0x03, 0x07, 0xA1, 0x20]);
    let mut held = [[false; 128]; 16];
    let mut last = 0;
    let mut put = |track: &mut Vec<u8>, frame: u64, message: &[u8]| {
        let now = tick(frame);
        variable(track, now - last);
        last = now;
        track.extend_from_slice(message);
    };
    for (frame, message) in events {
        // SysEx is stored as F0 and a length, then the rest; anything else longer than a channel
        // message (a raw dump) goes as an escape, F7 and a length, then the bytes.
        if message.len() > 3 || message.first() == Some(&0xF0) {
            let (lead, body) = match message.split_first() {
                Some((0xF0, rest)) => (0xF0, rest),
                _ => (0xF7, &message[..]),
            };
            let mut event = vec![lead];
            variable(&mut event, body.len() as u32);
            event.extend_from_slice(body);
            put(&mut track, *frame, &event);
            continue;
        }
        if let [status, key, velocity] = message[..] {
            let channel = (status & 0x0F) as usize;
            match status & 0xF0 {
                0x90 => held[channel][key as usize & 0x7F] = velocity != 0,
                0x80 => held[channel][key as usize & 0x7F] = false,
                _ => {}
            }
        }
        put(&mut track, *frame, message);
    }
    for (channel, keys) in held.iter().enumerate() {
        for (key, _) in keys.iter().enumerate().filter(|(_, on)| **on) {
            put(&mut track, end, &[0x90 | channel as u8, key as u8, 0]);
        }
    }
    put(&mut track, end, &[0xFF, 0x2F, 0x00]);

    let mut out = b"MThd\0\0\0\x06\0\0\0\x01".to_vec();
    out.extend_from_slice(&DIVISION.to_be_bytes());
    out.extend_from_slice(b"MTrk");
    out.extend_from_slice(&(track.len() as u32).to_be_bytes());
    out.extend_from_slice(&track);
    out
}

/// A delta time as a MIDI variable-length quantity: seven bits a byte, high bit set on all but
/// the last.
fn variable(out: &mut Vec<u8>, value: u32) {
    let mut groups = [0u8; 5];
    let mut n = 0;
    let mut rest = value;
    loop {
        groups[n] = (rest & 0x7F) as u8;
        n += 1;
        rest >>= 7;
        if rest == 0 {
            break;
        }
    }
    for i in (0..n).rev() {
        out.push(groups[i] | if i > 0 { 0x80 } else { 0 });
    }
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

    #[test]
    fn a_message_offset_clamps_to_its_piece_and_never_underflows() {
        assert_eq!(offset(0, 100, 10), 0, "before the piece starts");
        assert_eq!(offset(105, 100, 10), 5, "inside it");
        assert_eq!(offset(500, 100, 10), 9, "past its end: the last frame");
        assert_eq!(offset(7, 0, 0), 0, "an empty piece has no frame");
    }

    #[test]
    fn variable_length_quantities_match_the_spec_examples() {
        for (value, bytes) in [
            (0, vec![0x00]),
            (0x7F, vec![0x7F]),
            (0x80, vec![0x81, 0x00]),
            (0x2000, vec![0xC0, 0x00]),
            (0x0FFF_FFFF, vec![0xFF, 0xFF, 0xFF, 0x7F]),
        ] {
            let mut out = Vec::new();
            variable(&mut out, value);
            assert_eq!(out, bytes, "{value:#x}");
        }
    }

    /// One note held past the end of the render: the file carries it, and a release at the end.
    #[test]
    fn a_file_has_its_notes_and_releases_what_is_still_held() {
        let events = vec![(0, vec![0xC1, 5]), (44_100, vec![0x91, 60, 100])];
        let file = smf(&events, 44_100, 88_200);
        assert_eq!(&file[..14], b"MThd\0\0\0\x06\0\0\0\x01\x01\xF4");
        assert_eq!(&file[14..18], b"MTrk");
        let len = u32::from_be_bytes(file[18..22].try_into().unwrap()) as usize;
        assert_eq!(file.len(), 22 + len);
        assert_eq!(
            &file[22..],
            &[
                0x00, 0xFF, 0x51, 0x03, 0x07, 0xA1, 0x20, // tempo
                0x00, 0xC1, 5, // program change at 0
                0x87, 0x68, 0x91, 60, 100, // one second later: 1000 ticks
                0x87, 0x68, 0x91, 60, 0, // released at the end, one more second on
                0x00, 0xFF, 0x2F, 0x00, // end of track
            ][..]
        );
    }

    #[test]
    fn a_sysex_dump_is_stored_with_its_length() {
        let events = vec![(0, vec![0xF0, 0x7E, 0x7F, 0x09, 0x01, 0xF7])];
        let file = smf(&events, 1000, 0);
        assert_eq!(
            &file[22 + 7..22 + 7 + 8],
            &[0x00, 0xF0, 0x05, 0x7E, 0x7F, 0x09, 0x01, 0xF7]
        );
    }
}
