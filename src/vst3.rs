// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! VST3 instruments: the MIDI instruments of a song played by a plugin, through
//! [vst3-host](https://github.com/HelgeSverre/rust-vst3-host), which keeps VST3's COM behind a
//! safe API.
//!
//! [`Synth`] is shaped like [`crate::sf2::Synth`]: a [`MidiSink`] that also renders. It runs the
//! player for a buffer, then feeds the plugin the messages it sent in blocks of the plugin's size,
//! each message at its sample offset within its block, and adds the plugin's output to the mix.
//!
//! The plugin sits behind a mutex because its editor window, on the UI thread, needs it as well.
//! The audio thread only ever tries the lock. A buffer in which the UI holds it goes out without
//! the plugin, and its messages wait for the next one rather than being lost, so a note-off is
//! late at worst, never missing.

use std::path::Path;
use std::sync::{Arc, Mutex};

use vst3_host::audio::AudioBuffers;
use vst3_host::midi::MidiEvent;
pub use vst3_host::{Plugin, PluginInfo, PluginWindow};

use crate::midi::{MidiSink, Voice};
use crate::replay::Player;

/// The most frames the plugin is given at once. A longer buffer goes in several pieces.
const SCRATCH: usize = 1024;
/// Messages kept between the player's pass and the plugin's; more in one piece are dropped
/// rather than allocated for on the audio thread.
const EVENTS: usize = 1024;

/// An installed instrument, as a scan reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub name: String,
    pub vendor: String,
    pub path: String,
}

impl Found {
    /// One line of a scan's output: name, vendor and path, tab-separated.
    pub fn line(&self) -> String {
        format!("{}\t{}\t{}", self.name, self.vendor, self.path)
    }

    pub fn parse(line: &str) -> Option<Self> {
        let mut parts = line.splitn(3, '\t');
        let (name, vendor, path) = (parts.next()?, parts.next()?, parts.next()?);
        Some(Found {
            name: name.into(),
            vendor: vendor.into(),
            path: path.into(),
        })
    }
}

/// Scan for instruments in a process of its own: `program` run with `--scan-vst3`, which is
/// expected to print [`Found::line`]s and exit.
///
/// Scanning loads and unloads every plugin, and a plugin that leaves something behind when it
/// is unloaded takes down whatever process it was loaded in. Arturia's Wurli V2 does: it leaves a
/// run-loop callback that fires after the plugin is gone, and crashed the editor twice. Only the
/// scanning process dies now, and whatever it listed before dying is kept.
pub fn scan_isolated(program: &Path) -> Vec<Found> {
    let Ok(output) = std::process::Command::new(program)
        .arg("--scan-vst3")
        .stderr(std::process::Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(Found::parse)
        .collect()
}

/// The installed VST3 plugins that are instruments. Slow: every plugin is loaded to be read, in
/// this process — see [`scan_isolated`] for why the editor does not call this itself.
pub fn instruments() -> Vec<PluginInfo> {
    let mut found: Vec<_> = vst3_host::simple::discover_plugins()
        .unwrap_or_default()
        .into_iter()
        .filter(|p| p.category.contains("Instrument"))
        .collect();
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found
}

pub struct Synth {
    plugin: Arc<Mutex<Plugin>>,
    buffers: AudioBuffers,
    events: Vec<(u64, [u8; 3], u8)>,
    /// Frames played since [`Synth::reset`]: where the next piece starts in the player's count.
    frame: u64,
    /// The MIDI channels this plugin plays, one bit each.
    channels: u16,
}

impl Synth {
    /// Load the plugin at `path` and start it processing at `rate`.
    pub fn load(path: impl AsRef<Path>, rate: u32) -> Result<Self, String> {
        let mut plugin = vst3_host::simple::load_plugin_with_settings(path, rate as f64, SCRATCH)
            .map_err(|e| e.to_string())?;
        plugin.start_processing().map_err(|e| e.to_string())?;
        Ok(Synth {
            plugin: Arc::new(Mutex::new(plugin)),
            buffers: AudioBuffers::new(0, 2, SCRATCH, rate as f64),
            events: Vec::with_capacity(EVENTS),
            frame: 0,
            channels: 0xFFFF,
        })
    }

    /// Play only `channels`, one bit per MIDI channel (bit 0 is channel 1).
    pub fn set_channels(&mut self, channels: u16) {
        self.channels = channels;
    }

    /// Silence the plugin before a new player starts on it: every note off, every sound off, on
    /// all sixteen channels, sent with the next piece.
    pub fn reset(&mut self) {
        self.events.clear();
        self.frame = 0;
        for channel in 0..16u8 {
            self.events.push((0, [0xB0 | channel, 123, 0], 3));
            self.events.push((0, [0xB0 | channel, 120, 0], 3));
        }
    }

    /// The plugin, for its editor window.
    pub fn plugin(&self) -> Arc<Mutex<Plugin>> {
        Arc::clone(&self.plugin)
    }

    /// Render the player and the plugin together into `out`, interleaved stereo.
    pub fn render(&mut self, player: &mut Player, out: &mut [f32]) {
        crate::midi::render(player, out, &mut [self]);
    }
}

impl Voice for Synth {
    fn play(&mut self, piece: &mut [f32]) {
        for piece in piece.chunks_mut(SCRATCH * 2) {
            let start = self.frame;
            let frames = piece.len() / 2;
            self.frame += frames as u64;
            let Ok(mut plugin) = self.plugin.try_lock() else {
                continue;
            };
            for (frame, bytes, len) in self.events.drain(..) {
                if let Some(event) = MidiEvent::from_midi_bytes(&bytes[..len as usize]) {
                    // A message held over from a piece the UI had the plugin for goes in at the
                    // start of this one.
                    let offset = frame.saturating_sub(start).min(frames as u64 - 1);
                    let _ = plugin.send_midi_event_at(event, offset as i32);
                }
            }
            // The plugin takes its frame count from the buffers' length; within the capacity
            // they were made with, this allocates nothing.
            for channel in &mut self.buffers.outputs {
                channel.resize(frames, 0.0);
            }
            if plugin.process_audio(&mut self.buffers).is_err() {
                continue;
            }
            let (left, right) = (&self.buffers.outputs[0], &self.buffers.outputs[1]);
            for ((pair, l), r) in piece
                .as_chunks_mut::<2>()
                .0
                .iter_mut()
                .zip(left.iter())
                .zip(right.iter())
            {
                pair[0] += l;
                pair[1] += r;
            }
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

    #[test]
    fn a_scan_line_survives_the_round_trip() {
        let found = Found {
            name: "Mini V3".into(),
            vendor: "Arturia".into(),
            path: "/Library/Audio/Plug-Ins/VST3/Mini V3.vst3".into(),
        };
        assert_eq!(Found::parse(&found.line()), Some(found));
        assert_eq!(Found::parse("not a line"), None);
    }
}
