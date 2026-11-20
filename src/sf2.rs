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

use std::ops::Range;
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
    load_checked(path).map(|(font, _)| font)
}

/// Read a SoundFont file, and name the samples that had to be silenced to read it.
///
/// RustySynth refuses a whole font when one sample header points outside the font's sample data,
/// where FluidSynth and most players drop that one sample. Trance.sf2 has one: `*Crash5` starts
/// at word 378 707 of 104 050. Such a sample is pointed at the silence the format requires after
/// the last sample instead, so the rest of the font plays.
pub fn load_checked(
    path: impl AsRef<std::path::Path>,
) -> Result<(Arc<SoundFont>, Vec<String>), String> {
    let mut bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let silenced = silence_bad_samples(&mut bytes);
    SoundFont::new(&mut &bytes[..])
        .map(|font| (Arc::new(font), silenced))
        .map_err(|e| e.to_string())
}

/// The body of the first chunk `id` within `range` of a RIFF file, or of the first `LIST` of type
/// `id` (past its type) when `list` is set.
fn chunk(data: &[u8], range: Range<usize>, id: &[u8; 4], list: bool) -> Option<Range<usize>> {
    let mut at = range.start;
    while at + 8 <= range.end {
        let size = u32::from_le_bytes(data[at + 4..at + 8].try_into().ok()?) as usize;
        let body = at + 8..(at + 8).saturating_add(size).min(range.end);
        let found = if list {
            &data[at..at + 4] == b"LIST" && data.get(body.start..body.start + 4) == Some(&id[..])
        } else {
            &data[at..at + 4] == id
        };
        if found {
            return Some(if list { body.start + 4..body.end } else { body });
        }
        at = body.end + (size & 1);
    }
    None
}

/// Point every sample header that reaches outside the sample data, or whose ends are out of
/// order, at silence, and name them. A font too malformed to find its way around in is left as
/// it is, for RustySynth to say what is wrong with it.
fn silence_bad_samples(data: &mut [u8]) -> Vec<String> {
    let mut silenced = Vec::new();
    let Some(words) = (|| {
        let sdta = chunk(data, 12..data.len(), b"sdta", true)?;
        Some(chunk(data, sdta, b"smpl", false)?.len() / 2)
    })() else {
        return silenced;
    };
    let Some(shdr) = chunk(data, 12..data.len(), b"pdta", true)
        .and_then(|pdta| chunk(data, pdta, b"shdr", false))
    else {
        return silenced;
    };
    // The format leaves 46 zero words after every sample, the last one included: silence that
    // is always there to point at.
    if words < 48 {
        return silenced;
    }
    let quiet = [words as u32 - 40, words as u32 - 8];
    let records = shdr.len() / 46;
    // The last record is the terminal "EOS", not a sample.
    for record in 0..records.saturating_sub(1) {
        let at = shdr.start + record * 46;
        let word = |i: usize| {
            u32::from_le_bytes(data[at + 20 + i * 4..at + 24 + i * 4].try_into().unwrap())
        };
        let [start, end, start_loop, end_loop] = [word(0), word(1), word(2), word(3)];
        let past = |w: u32| w as usize >= words;
        if !(past(end) || past(end_loop) || end <= start || end_loop < start_loop) {
            continue;
        }
        for (i, value) in [quiet[0], quiet[1], quiet[0], quiet[1]]
            .into_iter()
            .enumerate()
        {
            data[at + 20 + i * 4..at + 24 + i * 4].copy_from_slice(&value.to_le_bytes());
        }
        let name = &data[at..at + 20];
        let name = &name[..name.iter().position(|b| *b == 0).unwrap_or(20)];
        silenced.push(String::from_utf8_lossy(name).trim().to_string());
    }
    silenced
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
    /// The instrument slot this font plays, when it is one slot's own; none plays the MIDI
    /// stream, every channel of it.
    slot: Option<u8>,
    /// The velocity curve, see [`curve`].
    curve: i8,
}

/// The settings a SoundFont instrument plays with beyond its patch: the controls of Polyphone's
/// plugin that RustySynth can carry out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tone {
    /// Gain in dB, on RustySynth's own level.
    pub gain: i8,
    /// The pitch of A4, in tenths of a hertz: 4400 is 440 Hz. RustySynth's fine tune reaches a
    /// semitone either way, so 415.3 to 466.2 Hz.
    pub pitch: u16,
    /// The velocity curve, -4 to 4: see [`curve`].
    pub curve: i8,
    /// Reverb and chorus sends, 0-127 (controllers 91 and 93); 0 is off.
    pub reverb: u8,
    pub chorus: u8,
}

impl Default for Tone {
    fn default() -> Self {
        Tone {
            gain: 0,
            pitch: 4400,
            curve: 0,
            reverb: 0,
            chorus: 0,
        }
    }
}

/// A velocity through the curve: 0 is straight, above it softer (velocity to the power of 2^(c/2),
/// so 4 is the square of the square), below it harder. A note stays a note: never below 1.
pub fn curve(velocity: u8, curve: i8) -> u8 {
    if velocity == 0 || curve == 0 {
        return velocity;
    }
    let power = 2f32.powf(curve as f32 / 2.0);
    let v = (velocity.min(127) as f32 / 127.0).powf(power) * 127.0;
    (v.round() as u8).clamp(1, 127)
}

/// The fine tune that puts A4 at `pitch` tenths of a hertz, as a 14-bit RPN 1 value: 8192 is
/// none, and 8192 more or less is a semitone.
pub fn fine_tune(pitch: u16) -> u16 {
    let semitones = 12.0 * (pitch.max(1) as f32 / 4400.0).log2();
    (8192.0 + semitones * 8192.0).round().clamp(0.0, 16383.0) as u16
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
            slot: None,
            curve: 0,
        })
    }

    /// Play with `tone`: gain, tuning, velocity curve, reverb and chorus. On a slot's own synth,
    /// whose notes all come on channel 0.
    pub fn set_tone(&mut self, tone: Tone) {
        // RustySynth's level is 0.5 out of the box: that is 0 dB here.
        self.synth
            .set_master_volume(0.5 * 10f32.powf(tone.gain as f32 / 20.0));
        let fine = fine_tune(tone.pitch);
        for (controller, value) in [
            (101, 0),
            (100, 1),
            (6, (fine >> 7) as i32),
            (38, (fine & 0x7F) as i32),
            // RPN null, so a stray data entry changes nothing.
            (101, 127),
            (100, 127),
            (91, tone.reverb.min(127) as i32),
            (93, tone.chorus.min(127) as i32),
        ] {
            self.synth.process_midi_message(0, 0xB0, controller, value);
        }
        self.curve = tone.curve;
    }

    /// A synth that is instrument `slot`'s own (0-based): it plays that slot's notes only (see
    /// [`crate::replay::Player::set_font_slots`]) and none of the MIDI stream, with the patch at
    /// `bank` and `program`, chosen once here.
    pub fn for_slot(
        font: &Arc<SoundFont>,
        rate: u32,
        slot: u8,
        bank: u8,
        program: u8,
    ) -> Result<Self, String> {
        let mut synth = Self::new(font, rate)?;
        synth.slot = Some(slot);
        synth.synth.process_midi_message(0, 0xB0, 0x00, bank as i32);
        synth
            .synth
            .process_midi_message(0, 0xC0, program as i32 & 0x7F, 0);
        Ok(synth)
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
        let second = if command == 0x90 {
            curve(data(1) as u8, self.curve) as i32
        } else {
            data(1)
        };
        self.synth
            .process_midi_message(channel as i32, command as i32, data(0), second);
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

impl Synth {
    fn keep(&mut self, frame: u64, message: &[u8]) {
        if self.events.len() < EVENTS {
            let mut bytes = [0u8; 3];
            let len = message.len().min(3);
            bytes[..len].copy_from_slice(&message[..len]);
            self.events.push((frame, bytes, len as u8));
        }
    }
}

impl MidiSink for Synth {
    fn event(&mut self, frame: u64, message: &[u8]) {
        if self.slot.is_none() {
            self.keep(frame, message);
        }
    }

    fn slot_event(&mut self, frame: u64, slot: u8, message: &[u8]) {
        if self.slot == Some(slot) {
            self.keep(frame, message);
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

    /// A sample past the end of the data, which RustySynth refuses a whole font for, is pointed
    /// at silence and named, and the font loads.
    #[test]
    fn a_sample_outside_the_data_is_silenced_rather_than_the_font_refused() {
        let mut bytes = font(4);
        let pdta = super::chunk(&bytes, 12..bytes.len(), b"pdta", true).unwrap();
        let shdr = super::chunk(&bytes, pdta, b"shdr", false).unwrap();
        // "Square", the first record: start, end, loop start, loop end.
        for (i, v) in [10_000u32, 10_100, 10_000, 10_100].into_iter().enumerate() {
            let at = shdr.start + 20 + i * 4;
            bytes[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
        assert!(
            SoundFont::new(&mut &bytes[..]).is_err(),
            "as it is, refused"
        );
        assert_eq!(silence_bad_samples(&mut bytes), ["Square"]);
        assert!(SoundFont::new(&mut &bytes[..]).is_ok(), "repaired, read");
        let mut good = font(4);
        assert!(
            silence_bad_samples(&mut good).is_empty(),
            "a sound font is left alone"
        );
        assert_eq!(good, font(4));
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

    #[test]
    fn the_curve_bends_velocity_and_keeps_its_ends() {
        assert_eq!(curve(64, 0), 64, "straight");
        assert_eq!(curve(127, 4), 127, "the top stays");
        assert_eq!(curve(1, 4), 1, "a note stays a note");
        assert_eq!(curve(0, 4), 0, "and a release a release");
        assert!(curve(64, 2) < 64 && curve(64, -2) > 64, "softer and harder");
        assert_eq!(curve(64, 2), 32, "squared: half is a quarter");
    }

    #[test]
    fn the_reference_pitch_is_a_fine_tune() {
        assert_eq!(fine_tune(4400), 8192, "440 Hz is no tuning");
        assert_eq!(fine_tune(4662), 16383, "a semitone up is the top");
        assert_eq!(fine_tune(4153), 0, "a semitone down the bottom");
        assert_eq!(fine_tune(4320), 5590, "432 Hz: 31.8 cents flat");
    }

    /// The reference pitch moves the note: A4 at 466.2 Hz is a semitone up.
    #[test]
    fn the_reference_pitch_moves_the_note() {
        let rate = 44_100;
        let crossings = |pitch: u16| {
            let mut module = song();
            module.song.instruments[0].midi_channel = 0;
            let mut player = Player::new(module, rate);
            player.set_font_slots(1);
            // One held note, so there is a long steady tone to count.
            player.stop();
            player.jam_on(60, 37, 1, 127);
            let mut synth = Synth::for_slot(&loaded(4), rate, 0, 0, 4).unwrap();
            synth.set_tone(Tone {
                pitch,
                ..Tone::default()
            });
            let mut out = vec![0.0f32; 40_000 * 2];
            crate::midi::render(&mut player, &mut out, &mut [&mut synth]);
            let left: Vec<f32> = out.iter().step_by(2).copied().collect();
            left.windows(2)
                .filter(|w| (w[0] < 0.0) != (w[1] < 0.0))
                .count() as f32
        };
        let ratio = crossings(4662) / crossings(4400);
        assert!((ratio - 1.0595).abs() < 0.01, "{ratio}");
    }

    /// Gain is a level: -6 dB is half as loud.
    #[test]
    fn gain_scales_the_output() {
        let rate = 44_100;
        let peak = |gain: i8| {
            let mut module = song();
            module.song.instruments[0].midi_channel = 0;
            let mut player = Player::new(module, rate);
            player.set_font_slots(1);
            let mut synth = Synth::for_slot(&loaded(4), rate, 0, 0, 4).unwrap();
            synth.set_tone(Tone {
                gain,
                ..Tone::default()
            });
            let mut out = vec![0.0f32; 20_000 * 2];
            crate::midi::render(&mut player, &mut out, &mut [&mut synth]);
            out.iter().map(|s| s.abs()).fold(0.0f32, f32::max)
        };
        let ratio = peak(-6) / peak(0);
        assert!((ratio - 0.501).abs() < 0.01, "{ratio}");
    }

    /// A slot's own font plays that slot's notes, and nothing of the MIDI stream or of any other
    /// slot. (A program the font lacks falls back to its first preset, RustySynth's choice.)
    #[test]
    fn a_slot_font_plays_its_slot_only() {
        let rate = 44_100;
        let peak = |slot: u8, font_slot: bool, program: u8| {
            let mut module = song();
            module.song.instruments[0].midi_channel = if font_slot { 0 } else { 3 };
            let mut player = Player::new(module, rate);
            if font_slot {
                player.set_font_slots(1);
            }
            let mut synth = Synth::for_slot(&loaded(4), rate, slot, 0, program).unwrap();
            let mut out = vec![0.0f32; 20_000 * 2];
            crate::midi::render(&mut player, &mut out, &mut [&mut synth]);
            out.iter().map(|s| s.abs()).fold(0.0f32, f32::max)
        };
        assert!(peak(0, true, 4) > 1e-3, "slot 0's font plays slot 0");
        assert_eq!(peak(1, true, 4), 0.0, "slot 1's font does not");
        assert_eq!(peak(0, false, 4), 0.0, "nor the MIDI stream");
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
