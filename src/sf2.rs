// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! SoundFont playback, with [OxiSynth](https://github.com/PolyMeilex/oxisynth), a pure-Rust port
//! of FluidSynth: `.sf2`, and `.sf3` with its samples in Ogg Vorbis.
//!
//! [`Synth`] is a [`MidiSink`] that also knows how to render. It is given a piece's messages, then
//! renders the font in pieces cut at each message's frame and adds that onto the player's own
//! mix, so a note starts where the player sent it, whatever the buffer size — to OxiSynth's
//! 64-frame block, as in FluidSynth: up to 1.5 ms late at 44.1 kHz. It plays
//! the MIDI stream, all of it or one channel ([`Synth::for_channel`]), or one instrument slot's own
//! notes ([`Synth::for_slot`]).
//!
//! MED sends programs but no bank select, so every program lands in bank 0 — except on MIDI
//! channel 10, the drum kit (bank 128) as in General MIDI. [`Synth::set_bank`] picks another bank
//! for a channel; the choice is ours, not the module's.

use std::ops::Range;
use std::sync::Arc;

use oxisynth::{MidiEvent, SoundFontId, SynthDescriptor, Tuning};

use crate::midi::{MidiSink, Voice};
use crate::replay::Player;

use crate::limits::EVENTS;

/// OxiSynth's gain at 0 dB. Its own default is 0.2; 0.25 makes a font as loud as it was through
/// RustySynth, which this replaced: the geometric mean over the twelve sounding presets of the
/// two test fonts in `assets/`, whose ratios ran from 0.65 to 2.1 — the two synths read a
/// font's attenuation and filters differently, so no one figure matches every preset.
const UNITY: f32 = 0.25;

/// A SoundFont read once: the file, with any broken sample silenced, and its presets. Every
/// [`Synth`] reads its own copy of the font from these bytes, as OxiSynth wants one per synth.
pub struct SoundFont {
    bytes: Vec<u8>,
    presets: Vec<Preset>,
}

/// Read a SoundFont file, `.sf2` or `.sf3`.
pub fn load(path: impl AsRef<std::path::Path>) -> Result<Arc<SoundFont>, String> {
    load_checked(path).map(|(font, _)| font)
}

/// Read a SoundFont file, and name the samples that had to be silenced to read it.
///
/// A sample header pointing outside the font's sample data — Trance.sf2's `*Crash5` starts at
/// word 378 707 of 104 050 — is pointed at the silence the format requires after the last sample,
/// so the rest of the font plays. The font is read through once here, so a file that will not
/// play is refused when it is opened, not when it is first played.
pub fn load_checked(
    path: impl AsRef<std::path::Path>,
) -> Result<(Arc<SoundFont>, Vec<String>), String> {
    read(std::fs::read(path).map_err(|e| e.to_string())?)
}

/// [`load_checked`], from the file's bytes.
pub fn read(mut bytes: Vec<u8>) -> Result<(Arc<SoundFont>, Vec<String>), String> {
    let silenced = silence_bad_samples(&mut bytes);
    // The library asserts where a file is not what it expects, and a song can name any file as
    // its font.
    std::panic::catch_unwind(|| oxisynth::SoundFont::load(&mut std::io::Cursor::new(&bytes)))
        .map_err(|_| "not a SoundFont, or a damaged one".to_string())?
        .map_err(|e| format!("{e:?}"))?;
    let presets = read_presets(&bytes);
    Ok((Arc::new(SoundFont { bytes, presets }), silenced))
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
/// it is, for the synthesizer to say what is wrong with it.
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
    font.presets.clone()
}

/// The presets from the font's `phdr` chunk: 38 bytes each, a 20-byte name, then the program and
/// the bank, the last record being the terminal "EOP". OxiSynth keeps its list to itself.
fn read_presets(data: &[u8]) -> Vec<Preset> {
    let Some(phdr) = chunk(data, 12..data.len(), b"pdta", true)
        .and_then(|pdta| chunk(data, pdta, b"phdr", false))
    else {
        return Vec::new();
    };
    let records = phdr.len() / 38;
    let mut list: Vec<Preset> = (0..records.saturating_sub(1))
        .map(|record| {
            let at = phdr.start + record * 38;
            let name = &data[at..at + 20];
            let name = &name[..name.iter().position(|b| *b == 0).unwrap_or(20)];
            let word = |i: usize| u16::from_le_bytes([data[at + i], data[at + i + 1]]);
            Preset {
                name: String::from_utf8_lossy(name).trim().to_string(),
                program: word(20).min(127) as u8,
                bank: word(22).min(255) as u8,
            }
        })
        .collect();
    list.sort_by_key(|p| (p.bank, p.program));
    list
}

/// The smallest SoundFont there is: one preset, "Square", program `program` in bank 0, playing
/// one looped square wave over the whole keyboard. For tests, here and in the editor's, which
/// cannot count on the fonts in `assets/` being there.
#[doc(hidden)]
pub fn tiny_font(program: u16) -> Vec<u8> {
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

pub use crate::tone::{curve, tuning, Tone, TEMPERAMENTS};

/// What of a song a [`Synth`] plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hears {
    /// The MIDI stream, every channel of it.
    Stream,
    /// The MIDI stream's messages on this channel, 0-15.
    Channel(u8),
    /// The notes of this instrument slot (0-based), which are no part of the stream.
    Slot(u8),
}

impl Hears {
    /// Whether a message of the MIDI stream is for it.
    pub fn event(self, message: &[u8]) -> bool {
        match self {
            Hears::Stream => true,
            Hears::Channel(channel) => crate::midi::on(1 << (channel & 0x0F), message),
            Hears::Slot(_) => false,
        }
    }

    /// Whether a note of `slot` is.
    pub fn slot(self, slot: u8) -> bool {
        self == Hears::Slot(slot)
    }

    /// The channel its patch and tone are set on: a slot's notes come on the first.
    fn channel(self) -> u8 {
        match self {
            Hears::Channel(channel) => channel & 0x0F,
            _ => 0,
        }
    }
}

pub struct Synth {
    synth: oxisynth::Synth,
    font: SoundFontId,
    events: Vec<(u64, [u8; 3], u8)>,
    /// Bank to select before a program change, per channel; `None` leaves the synthesizer's.
    banks: [Option<u8>; 16],
    /// Frames rendered so far: where the next buffer starts, in the player's frame count.
    frame: u64,
    hears: Hears,
    /// The bank and program picked for it, and the tone: put back when it starts again, as a
    /// song's own messages may have moved them.
    patch: Option<(u8, u8)>,
    tone: Option<Tone>,
    /// The velocity curve, see [`curve`].
    curve: i8,
}

impl Synth {
    pub fn new(font: &SoundFont, rate: u32) -> Result<Self, String> {
        let mut synth = oxisynth::Synth::new(SynthDescriptor {
            sample_rate: rate as f32,
            gain: UNITY,
            ..SynthDescriptor::default()
        })
        .map_err(|e| format!("{e:?}"))?;
        let loaded = oxisynth::SoundFont::load(&mut std::io::Cursor::new(&font.bytes))
            .map_err(|e| format!("{e:?}"))?;
        let font = synth.add_font(loaded, true);
        Ok(Synth {
            synth,
            font,
            events: Vec::with_capacity(EVENTS),
            banks: [None; 16],
            frame: 0,
            hears: Hears::Stream,
            patch: None,
            tone: None,
            curve: 0,
        })
    }

    /// A synth that is instrument `slot`'s own (0-based): it plays that slot's notes only (see
    /// [`crate::replay::Player::set_font_slots`]) and none of the MIDI stream, on channel 0.
    pub fn for_slot(font: &SoundFont, rate: u32, slot: u8) -> Result<Self, String> {
        let mut synth = Self::new(font, rate)?;
        synth.hears = Hears::Slot(slot);
        Ok(synth)
    }

    /// A synth that is what a MIDI instrument plays through: it takes the stream's messages on
    /// `channel` (0-15), as a device there would.
    pub fn for_channel(font: &SoundFont, rate: u32, channel: u8) -> Result<Self, String> {
        let mut synth = Self::new(font, rate)?;
        synth.hears = Hears::Channel(channel & 0x0F);
        Ok(synth)
    }

    /// What it plays.
    pub fn hears(&self) -> Hears {
        self.hears
    }

    /// Play something else, with the patch and tone it has.
    pub fn set_hears(&mut self, hears: Hears) {
        if self.hears != hears {
            self.hears = hears;
            self.quiet();
            self.restore();
        }
    }

    /// Play the patch at `bank` and `program`, on a slot's or a channel's own synth. The one it
    /// already has is not set again, so a program the song sent since stays.
    pub fn set_patch(&mut self, bank: u8, program: u8) {
        if self.patch != Some((bank, program)) {
            self.patch = Some((bank, program));
            self.program(program);
        }
    }

    /// Select `program` from the bank of the patch. One the font does not have changes nothing.
    fn program(&mut self, program: u8) {
        let bank = self.patch.map_or(0, |(bank, _)| bank);
        let channel = self.hears.channel();
        let _ = self
            .synth
            .select_program(channel, self.font, bank as u32, program & 0x7F);
    }

    fn restore(&mut self) {
        if let Some((_, program)) = self.patch {
            self.program(program);
        }
        if let Some(tone) = self.tone {
            self.set_tone(tone);
        }
    }

    /// Play with `tone`: gain, tuning and temperament, velocity curve, reverb and chorus. On a
    /// slot's or a channel's own synth, whose notes all come on one channel. The reverb and chorus are the synth's,
    /// so a slot's own synth has its own.
    pub fn set_tone(&mut self, tone: Tone) {
        self.tone = Some(tone);
        let channel = self.hears.channel();
        self.synth
            .set_gain(UNITY * 10f32.powf(tone.gain as f32 / 20.0));
        let _ = self
            .synth
            .set_tuning(channel, Some(Tuning::new_key_tuning(tuning(&tone))));
        self.curve = tone.curve;
        let percent = |v: u8| v.min(100) as f32 / 100.0;
        self.synth.set_reverb_params(&oxisynth::ReverbParams {
            roomsize: percent(tone.reverb_size),
            damp: percent(tone.reverb_damping),
            width: tone.reverb_width.min(100) as f32,
            level: percent(tone.reverb_level),
        });
        // FluidSynth's chorus: level 0-10, its default 2 the top here — 4 was three times the dry
        // level on Activate.sf2 — depth in ms, speed 0.29-5 Hz.
        let mut chorus = self.synth.chorus_params();
        chorus.level = percent(tone.chorus_level) * 2.0;
        chorus.depth = percent(tone.chorus_depth) * 20.0;
        chorus.speed = 0.3 + percent(tone.chorus_frequency) * 4.7;
        self.synth.set_chorus_params(&chorus);
        for (ctrl, on) in [(91, tone.reverb), (93, tone.chorus)] {
            let _ = self.synth.send_event(MidiEvent::ControlChange {
                channel,
                ctrl,
                value: if on { 127 } else { 0 },
            });
        }
    }

    /// Silence it before a new player starts on it, and count frames from zero again.
    pub fn reset(&mut self) {
        self.frame = 0;
        self.quiet();
        self.restore();
    }

    fn quiet(&mut self) {
        self.events.clear();
        for channel in 0..16 {
            let _ = self.synth.send_event(MidiEvent::AllSoundOff { channel });
            // Its bends and controllers too, or the last song's would bend this one.
            let _ = self.synth.send_event(MidiEvent::ControlChange {
                channel,
                ctrl: 121,
                value: 0,
            });
        }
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
        self.synth.write_cb(out.len() / 2, 2, |at, l, r| {
            out[at] += l;
            out[at + 1] += r;
        });
    }

    fn send(&mut self, message: &[u8]) {
        let [status, rest @ ..] = message else {
            return;
        };
        if *status >= 0xF0 {
            return;
        }
        let channel = status & 0x0F;
        let data = |i: usize| rest.get(i).copied().unwrap_or(0) & 0x7F;
        let event = match status & 0xF0 {
            0x80 => MidiEvent::NoteOff {
                channel,
                key: data(0),
            },
            0x90 if data(1) == 0 => MidiEvent::NoteOff {
                channel,
                key: data(0),
            },
            0x90 => MidiEvent::NoteOn {
                channel,
                key: data(0),
                vel: curve(data(1), self.curve),
            },
            0xA0 => MidiEvent::PolyphonicKeyPressure {
                channel,
                key: data(0),
                value: data(1),
            },
            0xB0 => MidiEvent::ControlChange {
                channel,
                ctrl: data(0),
                value: data(1),
            },
            0xC0 if self.hears != Hears::Stream => return self.program(data(0)),
            0xC0 => {
                if let Some(bank) = self.banks[channel as usize] {
                    let _ = self.synth.send_event(MidiEvent::ControlChange {
                        channel,
                        ctrl: 0,
                        value: bank & 0x7F,
                    });
                }
                MidiEvent::ProgramChange {
                    channel,
                    program_id: data(0),
                }
            }
            0xD0 => MidiEvent::ChannelPressure {
                channel,
                value: data(0),
            },
            _ => MidiEvent::PitchBend {
                channel,
                value: data(0) as u16 | (data(1) as u16) << 7,
            },
        };
        let _ = self.synth.send_event(event);
    }
}

impl Voice for Synth {
    fn play(&mut self, piece: &mut [f32]) {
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

impl Synth {
    /// Take a message known to be for it, whatever way it came.
    pub fn keep(&mut self, frame: u64, message: &[u8]) {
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
        if self.hears.event(message) {
            self.keep(frame, message);
        }
    }

    fn slot_event(&mut self, frame: u64, slot: u8, message: &[u8]) {
        if self.hears.slot(slot) {
            self.keep(frame, message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mmd::{Module, Note};

    fn loaded(program: u16) -> Arc<SoundFont> {
        read(tiny_font(program)).expect("the test font parses").0
    }

    fn slot_synth(program: u8, slot: u8) -> Synth {
        let mut synth = Synth::for_slot(&loaded(4), 44_100, slot).unwrap();
        synth.set_patch(0, program);
        synth
    }

    /// A sample past the end of the data is pointed at silence and named, and the font loads.
    #[test]
    fn a_sample_outside_the_data_is_silenced_rather_than_the_font_refused() {
        let mut bytes = tiny_font(4);
        let pdta = super::chunk(&bytes, 12..bytes.len(), b"pdta", true).unwrap();
        let shdr = super::chunk(&bytes, pdta, b"shdr", false).unwrap();
        // "Square", the first record: start, end, loop start, loop end.
        for (i, v) in [10_000u32, 10_100, 10_000, 10_100].into_iter().enumerate() {
            let at = shdr.start + 20 + i * 4;
            bytes[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
        let (repaired, silenced) = read(bytes).expect("repaired, read");
        assert_eq!(silenced, ["Square"]);
        assert_eq!(repaired.presets.len(), 1);
        let mut good = tiny_font(4);
        assert!(
            silence_bad_samples(&mut good).is_empty(),
            "a sound font is left alone"
        );
        assert_eq!(good, tiny_font(4));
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
            let mut synth = slot_synth(4, 0);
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

    /// The temperament is heard: E under Werckmeister III on C is 9.8 cents flat, and on E as the
    /// tonality it is untouched.
    #[test]
    fn the_temperament_moves_the_note() {
        let rate = 44_100;
        let crossings = |tone: Tone| {
            let mut module = song();
            module.song.instruments[0].midi_channel = 0;
            let mut player = Player::new(module, rate);
            player.set_font_slots(1);
            player.stop();
            // Key 64, E4.
            player.jam_on(64, 41, 1, 127);
            let mut synth = slot_synth(4, 0);
            synth.set_tone(tone);
            let mut out = vec![0.0f32; 88_200 * 2];
            crate::midi::render(&mut player, &mut out, &mut [&mut synth]);
            let left: Vec<f32> = out.iter().step_by(2).copied().collect();
            left.windows(2)
                .filter(|w| (w[0] < 0.0) != (w[1] < 0.0))
                .count() as f32
        };
        let equal = crossings(Tone::default());
        let werckmeister = Tone {
            temper: true,
            temperament: 4,
            ..Tone::default()
        };
        let ratio = crossings(werckmeister) / equal;
        let expected = 2f32.powf(-9.8 / 1200.0);
        assert!((ratio - expected).abs() < 0.001, "{ratio} for {expected}");
        let on_e = crossings(Tone {
            tonality: 4,
            ..werckmeister
        }) / equal;
        assert!((on_e - 1.0).abs() < 0.001, "{on_e}");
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
            let mut synth = slot_synth(4, 0);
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
    /// slot.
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
            let mut synth = slot_synth(program, slot);
            let mut out = vec![0.0f32; 20_000 * 2];
            crate::midi::render(&mut player, &mut out, &mut [&mut synth]);
            out.iter().map(|s| s.abs()).fold(0.0f32, f32::max)
        };
        assert!(peak(0, true, 4) > 1e-3, "slot 0's font plays slot 0");
        // Not quite zero: OxiSynth's reverb and chorus leave a residue around 1e-6.
        assert!(peak(1, true, 4) < 1e-5, "slot 1's font does not");
        assert!(peak(0, false, 4) < 1e-5, "nor the MIDI stream");
    }

    /// A MIDI instrument's font plays its channel, at the keys and with the patch it has: a program
    /// the font has not leaves that, and starting again undoes what the song's messages did.
    #[test]
    fn a_channel_font_plays_its_channel_only() {
        let rate = 44_100;
        let start = |channel: u8| {
            let mut synth = Synth::for_channel(&loaded(4), rate, channel).unwrap();
            synth.set_tone(Tone::default());
            synth.set_patch(0, 4);
            synth
        };
        let play = |synth: &mut Synth, module: Module| {
            let mut player = Player::new(module, rate);
            let mut out = vec![0.0f32; 20_000 * 2];
            crate::midi::render(&mut player, &mut out, &mut [synth]);
            out
        };
        let peak = |out: &[f32]| out.iter().map(|s| s.abs()).fold(0.0f32, f32::max);
        // The module's instrument is on channel 3.
        let first = play(&mut start(2), song());
        assert!(peak(&first) > 1e-3, "channel 3's font plays it");
        assert!(peak(&play(&mut start(3), song())) < 1e-5, "4's does not");

        let mut other = song();
        other.song.instruments[0].midi_preset = 100;
        if let Some(ext) = other.instrument_ext.get_mut(0) {
            ext.long_midi_preset = None;
        }
        let mut synth = start(2);
        assert!(peak(&play(&mut synth, other)) > 1e-3, "no program 99");

        // Moved to another channel, the patch and tone go with it.
        let mut moved = start(9);
        moved.set_hears(Hears::Channel(2));
        assert!(peak(&play(&mut moved, song())) > 1e-3);

        let crossings = |synth: &mut Synth| {
            synth.reset();
            synth.event(0, &[0x92, 60, 127]);
            let mut out = vec![0.0f32; 512 * 2];
            let mut all = Vec::new();
            for _ in 0..40 {
                out.fill(0.0);
                synth.play(&mut out);
                all.extend(out.iter().step_by(2).copied());
            }
            all.windows(2)
                .filter(|w| (w[0] < 0.0) != (w[1] < 0.0))
                .count()
        };
        let mut synth = start(2);
        let straight = crossings(&mut synth);
        synth.event(0, &[0xE2, 0, 0]);
        synth.play(&mut [0.0; 128]);
        assert_eq!(crossings(&mut synth), straight, "the bend is gone");
    }

    /// The note sounds from the frame the player sent it, or up to 64 frames later — OxiSynth, as
    /// FluidSynth, takes events at the start of its next 64-frame block — and never before,
    /// however the buffer is cut.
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
            (sent..=sent + 64).contains(&first),
            "sent at {sent}, sounds at {first}"
        );
        assert_eq!(render(333), whole, "the buffer size changes nothing");
    }

    #[test]
    fn a_file_that_is_no_font_is_an_error() {
        assert!(read(b"not really a font".to_vec()).is_err());
        assert!(read(Vec::new()).is_err());
    }
}
