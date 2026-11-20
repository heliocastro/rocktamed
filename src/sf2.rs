// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! SoundFont playback: the MIDI instruments of a song played by
//! [RustySynth](https://github.com/sinshu/rustysynth) instead of by whatever is on the other end
//! of a cable.
//!
//! [`Synth`] is a [`MidiSink`] that also knows how to render. [`Synth::render`] runs the player
//! for a buffer, collects the messages it sent, then renders the SoundFont in pieces cut at each
//! message's frame and adds that onto the player's own mix. A note therefore starts on the frame
//! the player sent it, whatever the buffer size.
//!
//! MED sends programs but no bank select, so every program lands in bank 0 — except on MIDI
//! channel 10, which RustySynth, like General MIDI, treats as the drum kit (bank 128).
//! [`Synth::set_bank`] picks another bank for a channel; the choice is ours, not the module's, so
//! it is not saved in it.

use std::sync::Arc;

pub use rustysynth::SoundFont;
use rustysynth::{Synthesizer, SynthesizerSettings};

use crate::midi::{MidiSink, Voice};
use crate::replay::Player;

/// Frames rendered per pass. A buffer longer than this is done in several.
const SCRATCH: usize = 4096;
/// Messages kept between the player's pass and the synthesizer's. A tick sends a few per track at
/// most; messages past this in one pass are dropped rather than allocated for on the audio thread.
const EVENTS: usize = 1024;

/// Read a SoundFont file.
pub fn load(path: impl AsRef<std::path::Path>) -> Result<Arc<SoundFont>, String> {
    let mut file = std::io::BufReader::new(std::fs::File::open(path).map_err(|e| e.to_string())?);
    SoundFont::new(&mut file)
        .map(Arc::new)
        .map_err(|e| format!("{e:?}"))
}

/// One preset of a SoundFont, as a picker lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preset {
    pub bank: u8,
    /// The program number, 0-127, as it goes in a program change.
    pub program: u8,
    pub name: String,
}

/// Every preset in the font, ordered by bank and program.
pub fn presets(font: &SoundFont) -> Vec<Preset> {
    let mut list: Vec<_> = font
        .get_presets()
        .iter()
        .map(|p| Preset {
            bank: p.get_bank_number().clamp(0, 255) as u8,
            program: p.get_patch_number().clamp(0, 127) as u8,
            name: p.get_name().trim().to_string(),
        })
        .collect();
    list.sort_by_key(|p| (p.bank, p.program));
    list
}

pub struct Synth {
    synth: Synthesizer,
    events: Vec<(u64, [u8; 3], u8)>,
    /// Bank to select before a program change, per channel; `None` leaves the synthesizer's.
    banks: [Option<u8>; 16],
    left: Vec<f32>,
    right: Vec<f32>,
    /// Frames rendered so far: where the next buffer starts, in the player's frame count.
    frame: u64,
    /// The MIDI channels this font plays, one bit each; the others' messages are not for it.
    channels: u16,
}

impl Synth {
    pub fn new(font: &Arc<SoundFont>, rate: u32) -> Result<Self, String> {
        let settings = SynthesizerSettings::new(rate as i32);
        Ok(Synth {
            synth: Synthesizer::new(font, &settings).map_err(|e| format!("{e:?}"))?,
            events: Vec::with_capacity(EVENTS),
            banks: [None; 16],
            left: vec![0.0; SCRATCH],
            right: vec![0.0; SCRATCH],
            frame: 0,
            channels: 0xFFFF,
        })
    }

    /// Play only `channels`, one bit per MIDI channel (bit 0 is channel 1): what an instrument
    /// slot plays through this font is what arrives on its channel.
    pub fn set_channels(&mut self, channels: u16) {
        self.channels = channels;
    }

    /// Play `channel`'s (0-15) programs from `bank` rather than bank 0.
    pub fn set_bank(&mut self, channel: u8, bank: Option<u8>) {
        if let Some(slot) = self.banks.get_mut(channel as usize) {
            *slot = bank;
        }
    }

    /// Render the player and the SoundFont together into `out`, interleaved stereo.
    pub fn render(&mut self, player: &mut Player, out: &mut [f32]) {
        crate::midi::render(player, out, &mut [self]);
    }

    fn mix(&mut self, out: &mut [f32]) {
        let n = out.len() / 2;
        if n == 0 {
            return;
        }
        let (left, right) = (&mut self.left[..n], &mut self.right[..n]);
        self.synth.render(left, right);
        for (pair, (l, r)) in out
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(left.iter().zip(right.iter()))
        {
            pair[0] += l;
            pair[1] += r;
        }
    }

    fn send(&mut self, message: &[u8]) {
        let [status, rest @ ..] = message else {
            return;
        };
        if *status >= 0xF0 {
            return;
        }
        let channel = status & 0x0F;
        let command = status & 0xF0;
        if command == 0xC0 {
            if let Some(bank) = self.banks[channel as usize] {
                self.synth
                    .process_midi_message(channel as i32, 0xB0, 0x00, bank as i32);
            }
        }
        let data = |i: usize| rest.get(i).copied().unwrap_or(0) as i32;
        self.synth
            .process_midi_message(channel as i32, command as i32, data(0), data(1));
    }
}

impl Voice for Synth {
    fn play(&mut self, piece: &mut [f32]) {
        for piece in piece.chunks_mut(SCRATCH * 2) {
            let frames = piece.len() / 2;
            let start = self.frame;
            let mut done = 0;
            let mut events = std::mem::take(&mut self.events);
            for (frame, bytes, len) in events.drain(..) {
                let at = (frame.saturating_sub(start) as usize).min(frames);
                self.mix(&mut piece[done * 2..at * 2]);
                done = done.max(at);
                self.send(&bytes[..len as usize]);
            }
            self.events = events;
            self.mix(&mut piece[done * 2..]);
            self.frame += frames as u64;
        }
    }
}

impl MidiSink for Synth {
    fn event(&mut self, frame: u64, message: &[u8]) {
        if self.events.len() < EVENTS && crate::midi::on(self.channels, message) {
            let mut bytes = [0u8; 3];
            let len = message.len().min(3);
            bytes[..len].copy_from_slice(&message[..len]);
            self.events.push((frame, bytes, len as u8));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mmd::{Module, Note};

    fn chunk(id: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = id.to_vec();
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(body);
        if body.len() % 2 == 1 {
            out.push(0);
        }
        out
    }

    fn list(kind: &[u8; 4], chunks: &[Vec<u8>]) -> Vec<u8> {
        let mut body = kind.to_vec();
        for c in chunks {
            body.extend_from_slice(c);
        }
        chunk(b"LIST", &body)
    }

    fn name(s: &str) -> Vec<u8> {
        let mut out = s.as_bytes().to_vec();
        out.resize(20, 0);
        out
    }

    fn words(values: &[u16]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    /// The smallest SoundFont there is: one preset, program `program` in bank 0, playing one
    /// looped square wave over the whole keyboard.
    fn font(program: u16) -> Vec<u8> {
        let wave: Vec<i16> = (0..100)
            .map(|i| if i < 50 { 8000 } else { -8000 })
            .collect();
        let mut smpl: Vec<u8> = wave.iter().flat_map(|v| v.to_le_bytes()).collect();
        smpl.extend_from_slice(&[0; 92]); // the 46 zero samples the format asks for after each

        let mut phdr = name("Square");
        phdr.extend(words(&[program, 0, 0]));
        phdr.extend_from_slice(&[0; 12]);
        phdr.extend(name("EOP"));
        phdr.extend(words(&[0, 0, 1]));
        phdr.extend_from_slice(&[0; 12]);

        let mut inst = name("Square");
        inst.extend(words(&[0]));
        inst.extend(name("EOI"));
        inst.extend(words(&[1]));

        let mut shdr = name("Square");
        for v in [0u32, 100, 0, 100, 44_100] {
            shdr.extend_from_slice(&v.to_le_bytes());
        }
        shdr.extend_from_slice(&[60, 0]);
        shdr.extend(words(&[0, 1]));
        shdr.extend(name("EOS"));
        shdr.extend_from_slice(&[0; 26]);

        let body = [
            b"sfbk".to_vec(),
            list(
                b"INFO",
                &[chunk(b"ifil", &words(&[2, 1])), chunk(b"INAM", b"test\0\0")],
            ),
            list(b"sdta", &[chunk(b"smpl", &smpl)]),
            list(
                b"pdta",
                &[
                    chunk(b"phdr", &phdr),
                    chunk(b"pbag", &words(&[0, 0, 1, 0])),
                    chunk(b"pmod", &[0; 10]),
                    // instrument 0, then the terminal record
                    chunk(b"pgen", &words(&[41, 0, 0, 0])),
                    chunk(b"inst", &inst),
                    chunk(b"ibag", &words(&[0, 0, 2, 0])),
                    chunk(b"imod", &[0; 10]),
                    // loop continuously, sample 0, then the terminal record
                    chunk(b"igen", &words(&[54, 1, 53, 0, 0, 0])),
                    chunk(b"shdr", &shdr),
                ],
            ),
        ]
        .concat();
        chunk(b"RIFF", &body)
    }

    fn loaded(program: u16) -> Arc<SoundFont> {
        Arc::new(SoundFont::new(&mut &font(program)[..]).expect("the test font parses"))
    }

    #[test]
    fn the_presets_are_listed_with_bank_and_program() {
        assert_eq!(
            presets(&loaded(4)),
            vec![Preset {
                bank: 0,
                program: 4,
                name: "Square".into()
            }]
        );
    }

    /// A MIDI instrument on channel 3, preset 5, and one note, on line 1 so it is not sent at
    /// frame 0 where any render would start sounding.
    fn song() -> Module {
        let mut module = crate::replay::tests::midi_module();
        module.blocks[0].notes[0] = Note::default();
        module
    }

    /// A font kept to other channels hears nothing of this one; two fonts on two channels play
    /// together, each its own.
    #[test]
    fn a_font_plays_only_its_channels() {
        let rate = 44_100;
        let play = |channels: &[u16]| {
            let mut player = Player::new(song(), rate);
            let mut synths: Vec<Synth> = channels
                .iter()
                .map(|c| {
                    let mut s = Synth::new(&loaded(4), rate).unwrap();
                    s.set_channels(*c);
                    s
                })
                .collect();
            let mut voices: Vec<&mut dyn Voice> =
                synths.iter_mut().map(|s| s as &mut dyn Voice).collect();
            let mut out = vec![0.0f32; 20_000 * 2];
            crate::midi::render(&mut player, &mut out, &mut voices);
            out.iter().map(|s| s.abs()).fold(0.0f32, f32::max)
        };
        // song() plays on MIDI channel 3: bit 2.
        let alone = play(&[1 << 2]);
        assert!(alone > 1e-3, "its own channel sounds");
        assert_eq!(play(&[!(1 << 2)]), 0.0, "every other channel: silence");
        assert!(
            (play(&[1 << 2, 1 << 5]) - alone).abs() < 1e-6,
            "a second font on another channel adds nothing to this one"
        );
    }

    /// The note sounds from the frame the player sent it, and not before, however the buffer is
    /// cut.
    #[test]
    fn a_note_starts_on_the_frame_it_was_sent() {
        let rate = 44_100;
        let render = |chunk: usize| {
            let mut player = Player::new(song(), rate);
            let mut synth = Synth::new(&loaded(4), rate).unwrap();
            let mut out = vec![0.0f32; 20_000 * 2];
            for piece in out.chunks_mut(chunk * 2) {
                synth.render(&mut player, piece);
            }
            out
        };
        let whole = render(20_000);
        let first = whole
            .iter()
            .position(|s| s.abs() > 1e-4)
            .expect("the note sounds")
            / 2;
        let mut player = Player::new(song(), rate);
        let mut recorder = crate::midi::Recorder::default();
        player.render_midi(&mut vec![0.0; 20_000 * 2], &mut recorder);
        let sent = recorder
            .events
            .iter()
            .find(|(_, m)| m[0] & 0xF0 == 0x90)
            .expect("a note-on")
            .0 as usize;
        assert!(sent > 0, "the note is on line 1, not at the start");
        assert!(
            (sent..sent + 64).contains(&first),
            "sent at {sent}, sounds at {first}"
        );
        assert_eq!(render(333), whole, "the buffer size changes nothing");
    }
}
