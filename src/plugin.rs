// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Plugins of either kind, VST3 or CLAP, as one: what the editor and the renderer need of a plugin
//! whichever interface it has. A plugin's path says which that is.
//!
//! A loaded plugin is in two halves. The [`Synth`] sounds, and goes to the audio thread; the
//! [`Handle`] stays on the main thread, for the plugin's window and its state.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use crate::limits::{DUMPS, DUMP_BYTES};
use crate::midi::{MidiSink, Voice};

/// An installed instrument, as a scan reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub name: String,
    pub vendor: String,
    pub path: String,
    /// Its class ID, or for CLAP the plugin's. Empty in a list kept from before scans reported it.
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

/// Whether the plugin at `path` is a CLAP one; the others are VST3.
pub fn is_clap(path: &str) -> bool {
    Path::new(path)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("clap"))
}

/// The interfaces this build hosts, by the argument that has a program list its plugins.
const SCANS: &[&str] = &[
    #[cfg(feature = "vst3")]
    "--scan-vst3",
    #[cfg(feature = "clap")]
    "--scan-clap",
];

/// Scan for instruments in processes of their own, one for each interface: `program` run with
/// `--scan-vst3` or `--scan-clap`, which is expected to call [`scan`] and exit.
///
/// Scanning loads and unloads every plugin, and a plugin that leaves something behind when it
/// is unloaded takes down whatever process it was loaded in. Arturia's Wurli V2 does: it leaves a
/// run-loop callback that fires after the plugin is gone, and crashed the editor twice. Only the
/// scanning process dies now, and whatever it listed before dying is kept.
pub fn scan_isolated(program: &Path) -> Vec<Found> {
    let children: Vec<_> = SCANS
        .iter()
        .filter_map(|scan| {
            std::process::Command::new(program)
                .arg(scan)
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .spawn()
                .ok()
        })
        .collect();
    let mut found: Vec<Found> = children
        .into_iter()
        .filter_map(|child| child.wait_with_output().ok())
        .flat_map(|output| {
            let text = String::from_utf8_lossy(&output.stdout).into_owned();
            text.lines().filter_map(Found::parse).collect::<Vec<_>>()
        })
        .collect();
    found.sort_by_key(|f| (f.name.to_lowercase(), is_clap(&f.path)));
    found
}

/// Print what `argument` asks for, when it asks for a scan: a [`Found::line`] for each instrument.
/// `false` when it does not.
pub fn scan(argument: &str) -> bool {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    // Flushed a line at a time, so what was found survives a plugin crashing the scan.
    let mut say = |found: Found| {
        let _ = writeln!(out, "{}", found.line());
        let _ = out.flush();
    };
    match argument {
        #[cfg(feature = "vst3")]
        "--scan-vst3" => crate::vst3::instruments().into_iter().for_each(&mut say),
        #[cfg(feature = "clap")]
        "--scan-clap" => crate::clap::instruments(&mut say),
        _ => return false,
    }
    true
}

/// What a plugin remembers: the bytes it wrote, and nothing else.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    pub component: Vec<u8>,
    /// What a VST3 plugin's controller wrote. None for one that is one object, or whose controller
    /// keeps nothing, and for a CLAP plugin.
    pub controller: Option<Vec<u8>>,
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

/// What a plugin says it is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Info {
    pub name: String,
    pub vendor: String,
    pub version: String,
    /// Its class ID, or for CLAP the plugin's.
    pub uid: String,
}

/// Load the plugin at `path` and start it processing at `rate`, on the main thread. With a
/// `class`, only the plugin that has that class ID, or declares that it replaces the one that had:
/// another would be given a state that means nothing to it.
pub fn load(path: &str, class: Option<&str>, rate: u32) -> Result<(Handle, Synth), String> {
    if is_clap(path) {
        #[cfg(feature = "clap")]
        return crate::clap::load(path, class, rate).map(|(plugin, synth)| {
            let handle = std::rc::Rc::new(std::cell::RefCell::new(plugin));
            (Handle::Clap(handle), Synth::Clap(Box::new(synth)))
        });
        #[cfg(not(feature = "clap"))]
        return Err("a CLAP plugin: rebuild with --features clap".into());
    }
    #[cfg(feature = "vst3")]
    return crate::vst3::Synth::load_class(path, class, rate)
        .map(|synth| (Handle::Vst3(synth.plugin()), Synth::Vst3(Box::new(synth))));
    #[cfg(not(feature = "vst3"))]
    {
        let _ = (class, rate);
        Err("a VST3 plugin: rebuild with --features vst3".into())
    }
}

/// Destroy the plugins that were dropped while the audio thread still had their other half, once it
/// has let go. Called every frame, on the main thread.
pub fn bury() {
    #[cfg(feature = "clap")]
    crate::clap::bury();
}

/// A loaded plugin's half on the main thread.
#[derive(Clone)]
pub enum Handle {
    #[cfg(feature = "vst3")]
    Vst3(Arc<std::sync::Mutex<crate::vst3::Plugin>>),
    #[cfg(feature = "clap")]
    Clap(std::rc::Rc<std::cell::RefCell<crate::clap::Plugin>>),
}

impl Handle {
    pub fn info(&self) -> Info {
        match self {
            #[cfg(feature = "vst3")]
            Handle::Vst3(plugin) => plugin.lock().map_or_else(
                |_| Info::default(),
                |plugin| {
                    let info = plugin.info();
                    Info {
                        name: info.name.clone(),
                        vendor: info.vendor.clone(),
                        version: info.version.clone(),
                        uid: info.uid.to_uppercase(),
                    }
                },
            ),
            #[cfg(feature = "clap")]
            Handle::Clap(plugin) => plugin.borrow().info().clone(),
        }
    }

    /// What the plugin remembers now.
    pub fn state(&self) -> Result<State, String> {
        match self {
            #[cfg(feature = "vst3")]
            Handle::Vst3(plugin) => State::of(&*plugin.lock().map_err(|e| e.to_string())?),
            #[cfg(feature = "clap")]
            Handle::Clap(plugin) => plugin.borrow_mut().state(),
        }
    }

    /// Give a state back to a plugin of the same class.
    pub fn restore(&self, state: &State) -> Result<(), String> {
        match self {
            #[cfg(feature = "vst3")]
            Handle::Vst3(plugin) => state.restore(&mut *plugin.lock().map_err(|e| e.to_string())?),
            #[cfg(feature = "clap")]
            Handle::Clap(plugin) => plugin.borrow_mut().restore(state),
        }
    }

    /// Its programs and preset files; none are known of a CLAP plugin.
    pub fn patches(&self) -> Vec<Patch> {
        match self {
            #[cfg(feature = "vst3")]
            Handle::Vst3(plugin) => plugin
                .lock()
                .map(|p| crate::vst3::patches(&p))
                .unwrap_or_default(),
            #[cfg(feature = "clap")]
            Handle::Clap(_) => Vec::new(),
        }
    }

    pub fn select(&self, patch: &Patch) -> Result<(), String> {
        match self {
            #[cfg(feature = "vst3")]
            Handle::Vst3(plugin) => {
                let mut plugin = plugin.lock().map_err(|e| e.to_string())?;
                crate::vst3::select(&mut plugin, patch)
            }
            #[cfg(feature = "clap")]
            Handle::Clap(_) => Err(format!("{}: not a patch of this plugin", patch.name())),
        }
    }

    /// Give the plugin the time on the main thread it asked for. Called every frame.
    pub fn serve(&self) {
        match self {
            #[cfg(feature = "vst3")]
            Handle::Vst3(_) => {}
            #[cfg(feature = "clap")]
            Handle::Clap(plugin) => plugin.borrow_mut().serve(),
        }
    }

    /// Open the plugin's own window.
    pub fn open(&self) -> Result<Window, String> {
        match self {
            #[cfg(feature = "vst3")]
            Handle::Vst3(plugin) => {
                let mut window = crate::vst3::PluginWindow::new(Arc::clone(plugin));
                window.open().map_err(|e| e.to_string())?;
                Ok(Window::Vst3(Box::new(window)))
            }
            #[cfg(feature = "clap")]
            Handle::Clap(plugin) => {
                plugin.borrow_mut().open()?;
                Ok(Window::Clap(std::rc::Rc::clone(plugin)))
            }
        }
    }
}

/// A plugin's own window, closed when this is dropped.
pub enum Window {
    #[cfg(feature = "vst3")]
    Vst3(Box<crate::vst3::PluginWindow>),
    #[cfg(feature = "clap")]
    Clap(std::rc::Rc<std::cell::RefCell<crate::clap::Plugin>>),
}

impl Window {
    /// Keep it alive for a frame. `false` once the user has closed it.
    pub fn serve(&self) -> bool {
        match self {
            #[cfg(feature = "vst3")]
            Window::Vst3(window) => {
                let _ = window.service_platform_events();
                !window.closed_by_user()
            }
            #[cfg(feature = "clap")]
            Window::Clap(plugin) => plugin.borrow_mut().serve_window(),
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        match self {
            // It closes itself.
            #[cfg(feature = "vst3")]
            Window::Vst3(_) => {}
            #[cfg(feature = "clap")]
            Window::Clap(plugin) => plugin.borrow_mut().close(),
        }
    }
}

/// A loaded plugin's half that sounds.
pub enum Synth {
    #[cfg(feature = "vst3")]
    Vst3(Box<crate::vst3::Synth>),
    #[cfg(feature = "clap")]
    Clap(Box<crate::clap::Synth>),
}

/// Run `$run` on whichever synth it is.
macro_rules! each {
    ($synth:expr, $s:ident => $run:expr) => {
        match $synth {
            #[cfg(feature = "vst3")]
            Synth::Vst3($s) => $run,
            #[cfg(feature = "clap")]
            Synth::Clap($s) => $run,
        }
    };
}

impl Synth {
    /// Play only `channels`, one bit per MIDI channel (bit 0 is channel 1).
    pub fn set_channels(&mut self, channels: u16) {
        each!(self, s => s.set_channels(channels))
    }

    /// Silence the plugin before a new player starts on it.
    pub fn reset(&mut self) {
        each!(self, s => s.reset())
    }

    /// A switch the UI sets to silence the plugin while it plays, without taking the lock the
    /// audio thread renders under: the next piece starts with every note and sound off.
    pub fn stopper(&self) -> Arc<AtomicBool> {
        each!(self, s => s.stopper())
    }
}

impl MidiSink for Synth {
    fn event(&mut self, frame: u64, message: &[u8]) {
        each!(self, s => s.event(frame, message))
    }

    fn packet(&mut self, frame: u64, packet: &crate::ump::Packet) {
        each!(self, s => s.packet(frame, packet))
    }
}

impl Voice for Synth {
    fn play(&mut self, piece: &mut [f32]) {
        each!(self, s => s.play(piece))
    }
}

/// System exclusive messages — a song's MIDI dumps — waiting for a plugin, kept in storage
/// made once so that queueing one allocates nothing on the audio thread.
pub(crate) struct Dumps {
    /// Frame, then where its bytes start and how many there are in `bytes`.
    at: Vec<(u64, usize, usize)>,
    bytes: Vec<u8>,
}

// The dump queue's capacity is [`DUMPS`] entries and [`DUMP_BYTES`] bytes, both in `limits`.

impl Dumps {
    pub fn new() -> Self {
        Dumps {
            at: Vec::with_capacity(DUMPS),
            bytes: Vec::with_capacity(DUMP_BYTES),
        }
    }

    /// Queue `message` whole, `F0` to `F7`: Osirus took a Virus parameter change so and ignored
    /// it without them. False when it does not fit.
    pub fn push(&mut self, frame: u64, message: &[u8]) -> bool {
        if self.at.len() == DUMPS || self.bytes.len() + message.len() > DUMP_BYTES {
            return false;
        }
        self.at.push((frame, self.bytes.len(), message.len()));
        self.bytes.extend_from_slice(message);
        true
    }

    /// Every waiting dump, in order.
    pub fn iter(&self) -> impl Iterator<Item = (u64, &[u8])> {
        let bytes = &self.bytes;
        self.at
            .iter()
            .map(move |&(frame, start, len)| (frame, &bytes[start..start + len]))
    }

    /// Empty the queue.
    pub fn clear(&mut self) {
        self.at.clear();
        self.bytes.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dumps_wait_whole_and_in_order_until_cleared() {
        let mut dumps = Dumps::new();
        assert!(dumps.push(3, &[0xF0, 0x7E, 0x7F, 0x09, 0x01, 0xF7]));
        assert!(dumps.push(9, &[0xF0, 0x41, 0xF7]));
        let sent: Vec<_> = dumps.iter().map(|(f, b)| (f, b.to_vec())).collect();
        assert_eq!(
            sent,
            [
                (3, vec![0xF0, 0x7E, 0x7F, 0x09, 0x01, 0xF7]),
                (9, vec![0xF0, 0x41, 0xF7]),
            ]
        );
        dumps.clear();
        assert_eq!(dumps.iter().count(), 0);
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

    #[test]
    fn a_path_says_which_kind_it_is() {
        assert!(is_clap("/Library/Audio/Plug-Ins/CLAP/Synth.clap"));
        assert!(!is_clap("/Library/Audio/Plug-Ins/VST3/Synth.vst3"));
        assert!(load("/nowhere/Synth.clap", None, 48_000).is_err());
    }
}
