// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! CLAP instruments: the MIDI instruments of a song played by a plugin, through
//! [clack-host](https://github.com/prokopyl/clack).
//!
//! [`Synth`] is shaped like [`crate::vst3::Synth`]: a [`MidiSink`] that also renders. It runs the
//! player for a buffer, then feeds the plugin the messages it sent in blocks of at most
//! [`SCRATCH`] frames, each at its sample offset within its block, and adds the plugin's output to
//! the mix. The host has no GUI, no parameters and no state: a plugin that wants those gets
//! nothing, which an instrument that only plays notes does not notice.

use std::path::Path;

use clack_host::events::event_types::MidiEvent;
use clack_host::prelude::*;

use crate::midi::MidiSink;
use crate::replay::Player;

/// The most frames the plugin is given at once. A longer buffer goes in several pieces.
const SCRATCH: usize = 1024;
/// Messages kept between the player's pass and the plugin's; more in one piece are dropped
/// rather than allocated for on the audio thread.
const EVENTS: usize = 1024;

struct Host;

struct Shared;

impl<'a> SharedHandler<'a> for Shared {
    fn request_restart(&self) {}
    fn request_process(&self) {}
    fn request_callback(&self) {}
}

impl HostHandlers for Host {
    type Shared<'a> = Shared;
    type MainThread<'a> = ();
    type AudioProcessor<'a> = ();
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
    events: Vec<(u64, [u8; 3])>,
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
        let mut instance = PluginInstance::<Host>::new(|_| Shared, |_| (), &entry, &id, &info)
            .map_err(|e| e.to_string())?;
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
            events: Vec::with_capacity(EVENTS),
            steady: 0,
        })
    }

    /// Silence the plugin before a new player starts on it: every note off, every sound off, on
    /// all sixteen channels, sent with the next piece.
    pub fn reset(&mut self) {
        self.events.clear();
        for channel in 0..16u8 {
            self.events.push((0, [0xB0 | channel, 123, 0]));
            self.events.push((0, [0xB0 | channel, 120, 0]));
        }
    }

    /// Render the player and the plugin together into `out`, interleaved stereo.
    pub fn render(&mut self, player: &mut Player, out: &mut [f32]) {
        for piece in out.chunks_mut(SCRATCH * 2) {
            let start = player.frames_rendered();
            player.render_midi(piece, self);
            let frames = piece.len() / 2;
            self.input.clear();
            for (frame, bytes) in self.events.drain(..) {
                let at = frame.saturating_sub(start).min(frames as u64 - 1);
                self.input.push(&MidiEvent::new(at as u32, 0, bytes));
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
            let mut sent = EventBuffer::new();
            let Ok(started) = self.processor.as_started_mut() else {
                continue;
            };
            let processed = started.process(
                &input_audio,
                &mut output_audio,
                &InputEvents::from_buffer(&self.input),
                &mut OutputEvents::from_buffer(&mut sent),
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

// SAFETY: the instance is never touched after `load`, only held and dropped with the synth; the
// audio processor, the one part used on another thread, is `Send`. CLAP wants the drop on the
// main thread, and the callers drop on whichever thread owns the synth last.
// ponytail: upgrade by deactivating on the main thread through a handle if a plugin objects.
unsafe impl Send for Synth {}

impl MidiSink for Synth {
    fn event(&mut self, frame: u64, message: &[u8]) {
        if self.events.len() < EVENTS {
            let mut bytes = [0u8; 3];
            let len = message.len().min(3);
            bytes[..len].copy_from_slice(&message[..len]);
            self.events.push((frame, bytes));
        }
    }
}
