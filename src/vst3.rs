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

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use vst3_host::audio::AudioBuffers;
use vst3_host::midi::MidiEvent;
pub use vst3_host::{Plugin, PluginInfo, PluginWindow};

use crate::midi::{MidiSink, Voice};
use crate::replay::Player;

use crate::limits::{DUMPS, DUMP_BYTES, EVENTS, PIECE as SCRATCH};

/// An installed instrument, as a scan reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub name: String,
    pub vendor: String,
    pub path: String,
    /// Its class ID, empty in a list kept from before scans reported it.
    pub uid: String,
}

impl Found {
    /// One line of a scan's output: name, vendor, path and class ID, tab-separated.
    pub fn line(&self) -> String {
        format!(
            "{}\t{}\t{}\t{}",
            self.name, self.vendor, self.path, self.uid
        )
    }

    pub fn parse(line: &str) -> Option<Self> {
        let mut parts = line.splitn(4, '\t');
        let (name, vendor, path) = (parts.next()?, parts.next()?, parts.next()?);
        Some(Found {
            name: name.into(),
            vendor: vendor.into(),
            path: path.into(),
            uid: parts.next().unwrap_or_default().into(),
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

/// What a plugin remembers: the bytes its two halves wrote, and nothing else.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    pub component: Vec<u8>,
    /// None for a plugin that is one object, or whose controller keeps nothing.
    pub controller: Option<Vec<u8>>,
}

/// How vst3-host 0.9 hands a state over: this, a version, the two lengths (the second all ones for
/// no controller state), and the two states. A song has only the states.
const ENVELOPE: &[u8; 20] = b"VST3HOST_STATE\0\0\x01\0\0\0";

impl State {
    fn unwrap(bytes: &[u8]) -> Option<Self> {
        let (sizes, states) = bytes.strip_prefix(ENVELOPE)?.split_at_checked(8)?;
        let size = |at: usize| u32::from_le_bytes([0, 1, 2, 3].map(|i| sizes[at + i]));
        let (component, controller) = states.split_at_checked(size(0) as usize)?;
        let controller = match size(4) {
            u32::MAX if controller.is_empty() => None,
            n if n as usize == controller.len() => Some(controller.to_vec()),
            _ => return None,
        };
        Some(State {
            component: component.to_vec(),
            controller,
        })
    }

    fn wrap(&self) -> Result<Vec<u8>, String> {
        let size = |n: usize| {
            u32::try_from(n)
                .ok()
                .filter(|n| *n != u32::MAX)
                .ok_or("the state is too large")
        };
        let controller = self.controller.as_deref();
        let mut out = ENVELOPE.to_vec();
        out.extend(size(self.component.len())?.to_le_bytes());
        out.extend(
            controller
                .map_or(Ok(u32::MAX), |c| size(c.len()))?
                .to_le_bytes(),
        );
        out.extend(&self.component);
        out.extend(controller.unwrap_or_default());
        Ok(out)
    }

    /// What `plugin` remembers now. On the main thread.
    pub fn of(plugin: &Plugin) -> Result<Self, String> {
        let bytes = plugin.save_state().map_err(|e| e.to_string())?;
        Self::unwrap(&bytes).ok_or_else(|| "its state came in a form not known here".into())
    }

    /// Give it back to a plugin of the same class, as a project does. On the main thread.
    pub fn restore(&self, plugin: &mut Plugin) -> Result<(), String> {
        plugin.load_state(&self.wrap()?).map_err(|e| e.to_string())
    }
}

/// A sound a plugin can be set to: one of the programs it lists itself (VST3's `IUnitInfo`), or a
/// `.vstpreset` file installed for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Patch {
    Program { unit: i32, index: i32, name: String },
    File { path: PathBuf, name: String },
}

impl Patch {
    pub fn name(&self) -> &str {
        match self {
            Patch::Program { name, .. } | Patch::File { name, .. } => name,
        }
    }
}

/// Every patch of `plugin`: its own programs first, in its order, then its preset files, by
/// name. Named after their unit when more than one unit has programs. On the main thread.
pub fn patches(plugin: &Plugin) -> Vec<Patch> {
    let units: Vec<_> = plugin
        .get_units()
        .unwrap_or_default()
        .into_iter()
        .filter(|u| !u.programs.is_empty())
        .collect();
    let mut out = Vec::new();
    for unit in &units {
        for (index, program) in unit.programs.iter().enumerate() {
            let name = if units.len() > 1 {
                format!("{} / {program}", unit.name)
            } else {
                program.clone()
            };
            out.push(Patch::Program {
                unit: unit.id,
                index: index as i32,
                name,
            });
        }
    }
    let info = plugin.info();
    for dir in preset_dirs(&info.vendor, &info.name) {
        for path in preset_files(&dir) {
            let name = path
                .strip_prefix(&dir)
                .unwrap_or(&path)
                .with_extension("")
                .to_string_lossy()
                .into_owned();
            out.push(Patch::File { path, name });
        }
    }
    out
}

/// Set `plugin` to `patch`. On the main thread.
pub fn select(plugin: &mut Plugin, patch: &Patch) -> Result<(), String> {
    match patch {
        Patch::Program { unit, index, .. } => plugin.select_program(*unit, *index),
        Patch::File { path, .. } => plugin.load_vstpreset(path),
    }
    .map_err(|e| e.to_string())
}

/// Where a plugin's `.vstpreset` files are installed, user's first, per Steinberg's published
/// VST3 documentation ("Preset Locations"), not checked against every host: a folder per
/// vendor, then per plugin. On macOS the user's folder was seen holding Steinberg's plugins so.
pub fn preset_dirs(vendor: &str, name: &str) -> Vec<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut roots = Vec::new();
    if cfg!(target_os = "macos") {
        roots.extend(home.map(|h| h.join("Library/Audio/Presets")));
        roots.push(PathBuf::from("/Library/Audio/Presets"));
    } else if cfg!(windows) {
        roots.extend(
            std::env::var_os("USERPROFILE")
                .map(|h| PathBuf::from(h).join("Documents/VST3 Presets")),
        );
        roots
            .extend(std::env::var_os("PROGRAMDATA").map(|d| PathBuf::from(d).join("VST3 Presets")));
    } else {
        roots.extend(home.map(|h| h.join(".vst3/presets")));
        roots.push(PathBuf::from("/usr/share/vst3/presets"));
        roots.push(PathBuf::from("/usr/local/share/vst3/presets"));
    }
    roots
        .into_iter()
        .map(|root| root.join(vendor).join(name))
        .collect()
}

/// The `.vstpreset` files under `dir`, sorted, a few folders deep at most: presets are filed by
/// category, and a deeper tree is not a preset folder.
pub fn preset_files(dir: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: u8, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if depth < 4 {
                    walk(&path, depth + 1, out);
                }
            } else if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("vstpreset"))
            {
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, 0, &mut out);
    out.sort();
    out
}

/// System exclusive messages — a song's MIDI dumps — waiting for the plugin, kept in storage
/// made once so that queueing one allocates nothing on the audio thread.
struct Dumps {
    /// Frame, then where its bytes start and how many there are in `bytes`.
    at: Vec<(u64, usize, usize)>,
    bytes: Vec<u8>,
}

// The dump queue's capacity is [`DUMPS`] entries and [`DUMP_BYTES`] bytes, both in `limits`.

impl Dumps {
    fn new() -> Self {
        Dumps {
            at: Vec::with_capacity(DUMPS),
            bytes: Vec::with_capacity(DUMP_BYTES),
        }
    }

    /// Queue `message` whole, `F0` to `F7`: Osirus took a Virus parameter change so and ignored
    /// it without them. False when it does not fit.
    fn push(&mut self, frame: u64, message: &[u8]) -> bool {
        if self.at.len() == DUMPS || self.bytes.len() + message.len() > DUMP_BYTES {
            return false;
        }
        self.at.push((frame, self.bytes.len(), message.len()));
        self.bytes.extend_from_slice(message);
        true
    }

    /// Hand every waiting dump to `send`, in order, and empty the queue.
    fn drain(&mut self, mut send: impl FnMut(u64, &[u8])) {
        for &(frame, start, len) in &self.at {
            send(frame, &self.bytes[start..start + len]);
        }
        self.at.clear();
        self.bytes.clear();
    }
}

/// Every note off and every sound off, on all sixteen channels, at `frame`, in place of what was
/// waiting: `events` keeps its capacity, so this allocates nothing on the audio thread.
fn silence(events: &mut Vec<(u64, [u8; 3], u8)>, frame: u64) {
    events.clear();
    for channel in 0..16u8 {
        events.push((frame, [0xB0 | channel, 123, 0], 3));
        events.push((frame, [0xB0 | channel, 120, 0], 3));
    }
}

pub struct Synth {
    plugin: Arc<Mutex<Plugin>>,
    /// Set by the UI to silence the plugin at its next piece; see [`Synth::stopper`].
    stop: Arc<AtomicBool>,
    buffers: AudioBuffers,
    events: Vec<(u64, [u8; 3], u8)>,
    dumps: Dumps,
    /// Frames played since [`Synth::reset`]: where the next piece starts in the player's count.
    frame: u64,
    /// The MIDI channels this plugin plays, one bit each.
    channels: u16,
}

impl Synth {
    /// Load the plugin at `path` and start it processing at `rate`.
    pub fn load(path: impl AsRef<Path>, rate: u32) -> Result<Self, String> {
        Self::load_class(path, None, rate)
    }

    /// The same, and only if the plugin there has this class ID, or declares that it replaces the
    /// one that had: another would be given a state that means nothing to it.
    pub fn load_class(
        path: impl AsRef<Path>,
        class: Option<&str>,
        rate: u32,
    ) -> Result<Self, String> {
        let mut host = vst3_host::Vst3Host::builder()
            .sample_rate(rate as f64)
            .block_size(SCRATCH)
            .input_channels(2)
            .output_channels(2)
            .build()
            .map_err(|e| e.to_string())?;
        let mut plugin = match class {
            Some(class) => host.load_plugin_class(path, class),
            None => host.load_plugin(path),
        }
        .map_err(|e| e.to_string())?;
        plugin.start_processing().map_err(|e| e.to_string())?;
        Ok(Synth {
            plugin: Arc::new(Mutex::new(plugin)),
            stop: Arc::new(AtomicBool::new(false)),
            buffers: AudioBuffers::new(0, 2, SCRATCH, rate as f64),
            events: Vec::with_capacity(EVENTS),
            dumps: Dumps::new(),
            frame: 0,
            channels: 0xFFFF,
        })
    }

    /// Play only `channels`, one bit per MIDI channel (bit 0 is channel 1).
    pub fn set_channels(&mut self, channels: u16) {
        self.channels = channels;
    }

    /// Frames played since it was loaded or [`Synth::reset`].
    pub fn frame(&self) -> u64 {
        self.frame
    }

    /// Silence the plugin before a new player starts on it: every note off, every sound off, on
    /// all sixteen channels, sent with the next piece.
    pub fn reset(&mut self) {
        self.frame = 0;
        self.dumps.drain(|_, _| {});
        silence(&mut self.events, 0);
    }

    /// A switch the UI sets to silence the plugin while it plays, without taking the lock the
    /// audio thread renders under: the next piece starts with every note and sound off.
    pub fn stopper(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.stop)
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
        if self.stop.swap(false, Ordering::Relaxed) {
            silence(&mut self.events, self.frame);
        }
        for piece in piece.chunks_mut(SCRATCH * 2) {
            let start = self.frame;
            let frames = piece.len() / 2;
            if frames == 0 {
                continue;
            }
            self.frame += frames as u64;
            let Ok(mut plugin) = self.plugin.try_lock() else {
                continue;
            };
            // Dumps before the notes of the same piece: a dump sets a sound up for what follows.
            self.dumps.drain(|frame, bytes| {
                let offset = crate::midi::offset(frame, start, frames) as i32;
                // ponytail: vst3-host takes a dump as an owned Vec, so each one allocates here,
                // on the audio thread. Dumps are rare; a pool of buffers handed back by the
                // plugin would need vst3-host to give them back.
                let _ = plugin.send_sysex_at(bytes.to_vec(), offset);
            });
            for (frame, bytes, len) in self.events.drain(..) {
                if let Some(event) = MidiEvent::from_midi_bytes(&bytes[..len as usize]) {
                    // A message held over from a piece the UI had the plugin for goes in at the
                    // start of this one.
                    let offset = crate::midi::offset(frame, start, frames) as i32;
                    let _ = plugin.send_midi_event_at(event, offset);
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
        // A MIDI dump goes to the plugin whole, whichever channels it plays, as down a cable.
        if message.first() == Some(&0xF0) {
            self.dumps.push(frame, message);
            return;
        }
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
    fn dumps_wait_whole_and_in_order_until_drained() {
        let mut dumps = Dumps::new();
        assert!(dumps.push(3, &[0xF0, 0x7E, 0x7F, 0x09, 0x01, 0xF7]));
        assert!(dumps.push(9, &[0xF0, 0x41, 0xF7]));
        let mut sent = Vec::new();
        dumps.drain(|frame, bytes| sent.push((frame, bytes.to_vec())));
        assert_eq!(
            sent,
            [
                (3, vec![0xF0, 0x7E, 0x7F, 0x09, 0x01, 0xF7]),
                (9, vec![0xF0, 0x41, 0xF7]),
            ]
        );
        let mut again = 0;
        dumps.drain(|_, _| again += 1);
        assert_eq!(again, 0, "drained");
    }

    #[test]
    fn dumps_that_do_not_fit_are_dropped_without_growing() {
        let mut dumps = Dumps::new();
        assert!(!dumps.push(0, &vec![0xF0; DUMP_BYTES + 1]), "too long");
        for frame in 0..DUMPS as u64 {
            assert!(dumps.push(frame, &[0xF0, 0xF7]));
        }
        assert!(!dumps.push(0, &[0xF0, 0xF7]), "too many");
        assert_eq!(dumps.at.capacity(), DUMPS);
        assert_eq!(dumps.bytes.capacity(), DUMP_BYTES);
    }

    #[test]
    fn silencing_replaces_what_waits_with_every_note_and_sound_off() {
        let mut events = Vec::with_capacity(EVENTS);
        events.push((5, [0x90, 60, 100], 3));
        silence(&mut events, 7);
        assert_eq!(events.len(), 32, "two messages on each of sixteen channels");
        assert!(
            events.iter().all(|(frame, ..)| *frame == 7),
            "at the frame given"
        );
        assert_eq!(events[0].1, [0xB0, 123, 0], "all notes off");
        assert_eq!(events[31].1, [0xBF, 120, 0], "all sound off, channel 16");
    }

    #[test]
    fn preset_files_are_found_by_category_and_sorted() {
        let dir = std::env::temp_dir().join(format!("rocktamed-presets-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Bass/Deep")).unwrap();
        for file in [
            "Pad.vstpreset",
            "Bass/Sub.VSTPRESET",
            "Bass/Deep/Low.vstpreset",
            "notes.txt",
        ] {
            std::fs::write(dir.join(file), b"").unwrap();
        }
        let found = preset_files(&dir);
        std::fs::remove_dir_all(&dir).ok();
        let found: Vec<_> = found
            .iter()
            .map(|p| p.strip_prefix(&dir).unwrap())
            .collect();
        assert_eq!(
            found,
            [
                Path::new("Bass/Deep/Low.vstpreset"),
                Path::new("Bass/Sub.VSTPRESET"),
                Path::new("Pad.vstpreset"),
            ]
        );
    }

    #[test]
    fn a_state_comes_out_of_its_envelope_and_goes_back() {
        for controller in [None, Some(vec![]), Some(vec![9, 8])] {
            let state = State {
                component: vec![1, 2, 3],
                controller,
            };
            let bytes = state.wrap().unwrap();
            assert_eq!(State::unwrap(&bytes), Some(state));
            for cut in 0..bytes.len() {
                assert_eq!(State::unwrap(&bytes[..cut]), None, "cut at {cut}");
            }
        }
        assert_eq!(
            State::unwrap(b"VST3HOST_STATE\0\0\x02\0\0\0\0\0\0\0\0\0\0\0"),
            None
        );
    }

    #[test]
    fn preset_folders_are_by_vendor_then_plugin() {
        let dirs = preset_dirs("Arturia", "Mini V3");
        assert!(!dirs.is_empty());
        assert!(dirs.iter().all(|d| d.ends_with("Arturia/Mini V3")));
    }

    #[test]
    fn a_scan_line_survives_the_round_trip() {
        let found = Found {
            name: "Mini V3".into(),
            vendor: "Arturia".into(),
            path: "/Library/Audio/Plug-Ins/VST3/Mini V3.vst3".into(),
            uid: "0123456789ABCDEF0123456789ABCDEF".into(),
        };
        let old = "Mini V3\tArturia\t/Library/Audio/Plug-Ins/VST3/Mini V3.vst3";
        assert_eq!(Found::parse(old).unwrap().path, found.path);
        assert_eq!(Found::parse(old).unwrap().uid, "");
        assert_eq!(Found::parse(&found.line()), Some(found));
        assert_eq!(Found::parse("not a line"), None);
    }
}
