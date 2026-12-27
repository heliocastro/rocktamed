// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! CLAP instruments: the MIDI instruments of a song played by a plugin, through
//! [clack-host](https://github.com/prokopyl/clack).
//!
//! [`Synth`] is shaped like [`crate::vst3::Synth`]: a [`MidiSink`] that also renders. It runs the
//! player for a buffer, then feeds the plugin the messages it sent in blocks of at most
//! [`SCRATCH`] frames, each at its sample offset within its block, and adds the plugin's output to
//! the mix. What the messages go as is the plugin's to say: MIDI 2.0 if it takes that, MIDI 1.0 if
//! not, and CLAP's own notes for one that takes neither. The host has no GUI, no parameters and no state: a plugin that wants those gets
//! nothing, which an instrument that only plays notes does not notice.

use std::path::Path;

use clack_extensions::note_ports::{
    HostNotePorts, HostNotePortsImpl, NoteDialect, NoteDialects, NotePortInfoBuffer,
    NotePortRescanFlags, PluginNotePorts,
};
use clack_host::events::event_types::{
    Midi2Event, MidiEvent, NoteChokeEvent, NoteOffEvent, NoteOnEvent,
};
use clack_host::events::Match;
use clack_host::prelude::*;

use crate::midi::MidiSink;
use crate::replay::Player;
use crate::ump::{as_midi1, Packet, Upgrade};

use crate::limits::{EVENTS, PIECE as SCRATCH};

struct Host;

struct Shared;

impl<'a> SharedHandler<'a> for Shared {
    fn request_restart(&self) {}
    fn request_process(&self) {}
    fn request_callback(&self) {}
}

impl HostHandlers for Host {
    type Shared<'a> = Shared;
    type MainThread<'a> = Main;
    type AudioProcessor<'a> = ();

    fn declare_extensions(builder: &mut HostExtensions<Self>, _: &Shared) {
        builder.register::<HostNotePorts>();
    }
}

struct Main;

impl<'a> MainThreadHandler<'a> for Main {}

impl HostNotePortsImpl for Main {
    fn supported_dialects(&self) -> NoteDialects {
        NoteDialects::MIDI2 | NoteDialects::MIDI | NoteDialects::CLAP
    }

    /// Ports are asked for once, when the plugin is loaded.
    fn rescan(&self, _: NotePortRescanFlags) {}
}

/// The best form of note a plugin's first input takes. One that says nothing of its ports is sent
/// MIDI 1.0.
fn dialect(plugin: &mut PluginInstance<Host>) -> NoteDialect {
    let plugin = plugin.plugin_handle();
    let mut buffer = NotePortInfoBuffer::new();
    let taken = plugin
        .get_extension::<PluginNotePorts>()
        .and_then(|ports| ports.get(&plugin, 0, true, &mut buffer))
        .map_or(NoteDialects::MIDI, |port| port.supported_dialects);
    best(taken)
}

fn best(taken: NoteDialects) -> NoteDialect {
    [NoteDialect::Midi2, NoteDialect::Midi, NoteDialect::Clap]
        .into_iter()
        .find(|d| taken.supports(*d))
        .unwrap_or(NoteDialect::Midi)
}

/// A MIDI 1.0 message as CLAP's own note event, for a plugin that takes no MIDI. Of the rest only
/// all notes off and all sound off have one.
fn push_note(input: &mut EventBuffer, at: u32, [status, key, value]: [u8; 3]) {
    let channel = (status & 0x0F) as u16;
    let one = Pckn::new(0u16, channel, key as u16, Match::All);
    let all = Pckn::new(0u16, channel, Match::All, Match::All);
    let velocity = value as f64 / 127.0;
    match (status & 0xF0, key) {
        (0x90, _) if value > 0 => input.push(&NoteOnEvent::new(at, one, velocity)),
        (0x80 | 0x90, _) => input.push(&NoteOffEvent::new(at, one, velocity)),
        (0xB0, 123) => input.push(&NoteOffEvent::new(at, all, 0.0)),
        (0xB0, 120) => input.push(&NoteChokeEvent::new(at, all)),
        _ => {}
    }
}

/// A message on its way to the plugin.
#[derive(Clone, Copy)]
enum Message {
    Bytes([u8; 3]),
    Packet([u32; 2]),
}

pub struct Synth {
    // Kept alive for as long as the plugin runs: the instance borrows the library.
    _entry: PluginEntry,
    _instance: PluginInstance<Host>,
    processor: PluginAudioProcessor<Host>,
    in_ports: AudioPorts,
    out_ports: AudioPorts,
    silence: [Vec<f32>; 2],
    audio: [Vec<f32>; 2],
    input: EventBuffer,
    sent: EventBuffer,
    events: Vec<(u64, Message)>,
    dialect: NoteDialect,
    upgrade: Upgrade,
    steady: u64,
}

impl Synth {
    /// Load the first plugin of the `.clap` file at `path` and start it processing at `rate`.
    pub fn load(path: impl AsRef<Path>, rate: u32) -> Result<Self, String> {
        // SAFETY: loading a plugin library runs its code; that is what was asked for.
        let entry = unsafe { PluginEntry::load(path.as_ref()) }.map_err(|e| e.to_string())?;
        let factory = entry.get_plugin_factory().ok_or("no plugin factory")?;
        let id = factory
            .plugin_descriptors()
            .next()
            .and_then(|d| d.id())
            .ok_or("the file holds no plugin")?
            .to_owned();
        let info = HostInfo::new("Rocktamed", "Helio Castro", "", env!("CARGO_PKG_VERSION"))
            .map_err(|e| e.to_string())?;
        let mut instance = PluginInstance::<Host>::new(|_| Shared, |_| Main, &entry, &id, &info)
            .map_err(|e| e.to_string())?;
        let dialect = dialect(&mut instance);
        let config = PluginAudioConfiguration {
            sample_rate: rate as f64,
            min_frames_count: 1,
            max_frames_count: SCRATCH as u32,
        };
        let mut processor: PluginAudioProcessor<Host> = instance
            .activate(|_, _| (), config)
            .map_err(|e| e.to_string())?
            .into();
        processor.start_processing().map_err(|e| e.to_string())?;
        Ok(Synth {
            _entry: entry,
            _instance: instance,
            processor,
            in_ports: AudioPorts::with_capacity(2, 1),
            out_ports: AudioPorts::with_capacity(2, 1),
            silence: [vec![0.0; SCRATCH], vec![0.0; SCRATCH]],
            audio: [vec![0.0; SCRATCH], vec![0.0; SCRATCH]],
            input: EventBuffer::with_capacity(EVENTS),
            sent: EventBuffer::with_capacity(EVENTS),
            events: Vec::with_capacity(EVENTS),
            dialect,
            upgrade: Upgrade::default(),
            steady: 0,
        })
    }

    /// Silence the plugin before a new player starts on it: every note off, every sound off, on
    /// all sixteen channels, sent with the next piece.
    pub fn reset(&mut self) {
        self.events.clear();
        self.upgrade = Upgrade::default();
        for channel in 0..16u8 {
            self.event(0, &[0xB0 | channel, 123, 0]);
            self.event(0, &[0xB0 | channel, 120, 0]);
        }
    }

    fn push(&mut self, frame: u64, message: Message) {
        if self.events.len() < EVENTS {
            self.events.push((frame, message));
        }
    }

    /// Render the player and the plugin together into `out`, interleaved stereo.
    pub fn render(&mut self, player: &mut Player, out: &mut [f32]) {
        for piece in out.chunks_mut(SCRATCH * 2) {
            let start = player.frames_rendered();
            player.render_midi(piece, self);
            let frames = piece.len() / 2;
            if frames == 0 {
                continue;
            }
            self.input.clear();
            for (frame, message) in self.events.drain(..) {
                let at = crate::midi::offset(frame, start, frames);
                match message {
                    Message::Packet([a, b]) => {
                        self.input.push(&Midi2Event::new(at, 0, [a, b, 0, 0]))
                    }
                    Message::Bytes(bytes) if self.dialect == NoteDialect::Clap => {
                        push_note(&mut self.input, at, bytes)
                    }
                    Message::Bytes(bytes) => self.input.push(&MidiEvent::new(at, 0, bytes)),
                }
            }
            let [l, r] = &mut self.audio;
            let (l, r) = (&mut l[..frames], &mut r[..frames]);
            let [sl, sr] = &mut self.silence;
            let input_audio = self.in_ports.with_input_buffers([AudioPortBuffer {
                latency: 0,
                channels: AudioPortBufferType::f32_input_only(
                    [&mut sl[..frames], &mut sr[..frames]]
                        .into_iter()
                        .map(InputChannel::constant),
                ),
            }]);
            let mut output_audio = self.out_ports.with_output_buffers([AudioPortBuffer {
                latency: 0,
                channels: AudioPortBufferType::f32_output_only([&mut *l, &mut *r].into_iter()),
            }]);
            let Ok(started) = self.processor.as_started_mut() else {
                continue;
            };
            self.sent.clear();
            let processed = started.process(
                &input_audio,
                &mut output_audio,
                &InputEvents::from_buffer(&self.input),
                &mut OutputEvents::from_buffer(&mut self.sent),
                Some(self.steady),
                None,
            );
            self.steady += frames as u64;
            if processed.is_err() {
                continue;
            }
            for ((pair, l), r) in piece.as_chunks_mut::<2>().0.iter_mut().zip(&*l).zip(&*r) {
                pair[0] += l;
                pair[1] += r;
            }
        }
    }
}

impl MidiSink for Synth {
    fn event(&mut self, frame: u64, message: &[u8]) {
        // Channel messages: a dump does not fit, and part of one is no message.
        if !(0x80..0xF0).contains(&message.first().copied().unwrap_or(0)) {
            return;
        }
        if self.dialect == NoteDialect::Midi2 {
            let mut upgrade = std::mem::take(&mut self.upgrade);
            upgrade.send(0, message, |p| self.push(frame, Message::Packet(p.pair())));
            self.upgrade = upgrade;
            return;
        }
        let mut bytes = [0u8; 3];
        let len = message.len().min(3);
        bytes[..len].copy_from_slice(&message[..len]);
        self.push(frame, Message::Bytes(bytes));
    }

    fn packet(&mut self, frame: u64, packet: &Packet) {
        if self.dialect == NoteDialect::Midi2 {
            self.push(frame, Message::Packet(packet.pair()));
        } else {
            as_midi1(packet, |message| self.event(frame, message));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_form_a_plugin_takes_is_the_one_it_gets() {
        let all = NoteDialects::all();
        assert_eq!(best(all), NoteDialect::Midi2);
        assert_eq!(best(all - NoteDialects::MIDI2), NoteDialect::Midi);
        assert_eq!(best(NoteDialects::CLAP), NoteDialect::Clap);
        assert_eq!(best(NoteDialects::empty()), NoteDialect::Midi);
    }

    #[test]
    fn a_plugin_without_midi_gets_notes() {
        let mut input = EventBuffer::with_capacity(8);
        for bytes in [[0x92, 60, 127], [0x92, 60, 0], [0xB2, 7, 1], [0xB2, 120, 0]] {
            push_note(&mut input, 5, bytes);
        }
        assert_eq!(input.len(), 3, "a controller has no note event");
        let on = input[0].as_event::<NoteOnEvent>().unwrap();
        assert_eq!((on.velocity(), on.header().time()), (1.0, 5));
        assert_eq!(on.pckn(), Pckn::new(0u16, 2u16, 60u16, Match::All));
        assert!(input[1].as_event::<NoteOffEvent>().is_some());
        assert!(input[2].as_event::<NoteChokeEvent>().is_some());
    }
}
