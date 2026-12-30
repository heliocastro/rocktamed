// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! The editor: a module viewer that can be typed into.
//!
//!     cargo run --features gui --bin rocktamed -- song.med
//!     cargo run --features gui,audio,sf2 --bin rocktamed -- song.med
//!     cargo run --features gui,audio,sf2,midi-input --bin rocktamed -- song.med
//!
//! A tracker screen is a large grid of monospace cells redrawn every frame, which is what
//! immediate mode is for. The grid, the block list and the play order between them exercise every
//! part of the parser a human can check by looking; the cursor and the keyboard entry on top of
//! them make it an editor. `Ctrl+S` saves the song as an `.rmed` (`edit/songfile.rs`); the `.med`
//! formats are never written, though `rocktamed::mmd::Module::save` remains for the examples that
//! make songs for the original's player.
//!
//! `F2` shows the instrument window (`edit/instruments.rs`). A MIDI slot's channel is set there,
//! and what it plays through: a SoundFont of its own with `sf2`, a plugin of its own with `vst3`.
//! Songs are saved as `.rmed` only; what the editor once kept beside a `.med` is read
//! (`edit/sidecar.rs`).
//!
//! Built with `midi-input`, the toolbar picks a MIDI input, and a keyboard on it plays the
//! current instrument: key 48, the C under middle C, plays C-3.

use eframe::egui;
use rocktamed::load::Loaded as Song;
use rocktamed::mmd::{Block, Module, Note};
use std::path::Path;

const CELL: f32 = 13.0;

/// Repaint interval while playing. The playhead only moves a line every few hundred frames of
/// audio, but the follow has to look continuous, so the UI asks for 60 Hz rather than waiting for
/// input.
#[cfg(feature = "audio")]
const FRAME: std::time::Duration = std::time::Duration::from_micros(16_667);

/// The highest note MED has a period for (`docs/src/re/11-period-tables.md`).
const TOP_NOTE: u8 = 63;

#[cfg(feature = "audio")]
#[path = "edit/transport.rs"]
mod transport;

#[path = "edit/events.rs"]
mod events;
#[cfg(feature = "audio")]
#[path = "edit/monitor.rs"]
mod monitor;
#[path = "edit/picture.rs"]
mod picture;

#[cfg(all(feature = "sf2", not(feature = "audio")))]
compile_error!("the editor plays SoundFonts through the audio device: build with gui,audio,sf2");

#[cfg(all(feature = "plugins", not(feature = "audio")))]
compile_error!("a plugin plays through the audio device: build with gui,audio,vst3,clap");

#[cfg(all(feature = "midi-input", not(feature = "audio")))]
compile_error!("a MIDI keyboard plays through the audio device: build with gui,audio,midi-input");

#[cfg(feature = "midi-input")]
#[path = "edit/keyboard.rs"]
mod keyboard;

#[cfg(feature = "midi-input")]
#[path = "edit/record.rs"]
mod record;

#[cfg(feature = "midi-output")]
#[path = "edit/midiout.rs"]
mod midiout;

#[cfg(all(feature = "midi-output", target_os = "macos"))]
#[path = "edit/ump_port.rs"]
mod ump_port;

#[path = "edit/settings.rs"]
mod settings;

#[path = "edit/instruments.rs"]
mod instruments;

#[path = "edit/sidecar.rs"]
mod sidecar;

#[path = "edit/songfile.rs"]
mod songfile;

/// The output level the editor plays at unless told otherwise, in dB. The mixer plays at the
/// original's level, which over 76 corpus modules has a median loudness (RMS) of -21 dBFS, where
/// music on a Mac sits around -14 to -9: +6 dB brings it most of the way, and the transport's
/// soft limiter rounds off the peaks that pushes past full scale. Offline renders keep the
/// original's level.
#[cfg(feature = "audio")]
const OUTPUT: i8 = 6;

/// The highest preset the song header can hold: the byte is read sign-extended, so 128 and up
/// need the extension block's long preset.
const HEADER_PRESETS: u16 = 127;

/// The plugins, VST3 and CLAP: the instruments found, one instance loaded per plugin slot, and
/// the window of one of them. Scanning runs in a process of its own and is collected here.
#[cfg(feature = "plugins")]
#[derive(Default)]
struct Plugins {
    found: Vec<rocktamed::plugin::Found>,
    scanning: Option<std::sync::mpsc::Receiver<Vec<rocktamed::plugin::Found>>>,
    /// A slot's plugin to load, and whether a frame showing that has been drawn yet. Loading
    /// blocks for a second or so and has to happen on the main thread (see `poll_plugins`), so it
    /// waits one frame for the status line to say why the window is about to stop. One at a time.
    loading: Option<(usize, sidecar::Which, bool)>,
    /// By slot: each plugin slot plays an instance of its own.
    loaded: std::collections::BTreeMap<usize, Loaded>,
    /// By slot and plugin, what each was and remembered when the song was last saved or the
    /// instance dropped: newer than what `Editor::voices` says of it.
    states: std::collections::BTreeMap<(usize, sidecar::Which), rocktamed::rmed::Plugin>,
    /// By slot, the plugin that would not load, so it is not tried again every frame.
    failed: std::collections::BTreeMap<usize, sidecar::Which>,
    /// The one plugin window open, and the slot whose plugin it shows.
    window: Option<(usize, rocktamed::plugin::Window)>,
}

/// A slot's plugin instance.
#[cfg(feature = "plugins")]
struct Loaded {
    which: sidecar::Which,
    name: String,
    /// The device rate it was loaded at: it has to be loaded again for another.
    rate: u32,
    synth: std::sync::Arc<std::sync::Mutex<rocktamed::plugin::Synth>>,
    /// The plugin itself, for its window, kept apart from the synth so the UI never takes the
    /// lock the audio thread renders under.
    handle: rocktamed::plugin::Handle,
    /// Silences the plugin at its next buffer: see `rocktamed::plugin::Synth::stopper`.
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Its programs and preset files, read when it loads and again on *reread*.
    patches: Vec<rocktamed::plugin::Patch>,
    /// The patch picked here last, into `patches`; the plugin's own window may have moved on.
    patch: Option<usize>,
    /// It did not take the state the song has for it, which is kept until its sound is changed.
    refused: bool,
    /// Its state before the user first had a hand in it since the last save, to tell a change by.
    before: Option<rocktamed::plugin::State>,
}

/// A loaded SoundFont, with its presets listed once rather than every frame.
#[cfg(feature = "sf2")]
struct Font {
    font: std::sync::Arc<rocktamed::sf2::SoundFont>,
    presets: Vec<rocktamed::sf2::Preset>,
}

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // The editor runs itself this way to scan for plugins in a process of its own: see
    // rocktamed::plugin::scan_isolated.
    #[cfg(feature = "plugins")]
    if args.first().is_some_and(|a| rocktamed::plugin::scan(a)) {
        std::process::exit(0);
    }
    // No module on the command line starts a new song.
    let path = args.first().cloned().unwrap_or_default();
    let song = if path.is_empty() {
        match Module::new_song() {
            Ok(module) => Song {
                module,
                extras: Default::default(),
                warnings: Vec::new(),
            },
            Err(e) => {
                eprintln!("no new song: {e}");
                std::process::exit(1);
            }
        }
    } else {
        match read_song(&path) {
            Ok(song) => song,
            Err(e) => {
                eprintln!("{path}: {e}");
                std::process::exit(1);
            }
        }
    };

    eframe::run_native(
        &title(&song.module, &path),
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default().with_inner_size([1100.0, 720.0]),
            ..Default::default()
        },
        Box::new(move |cc| {
            let mut editor = Editor::new(song.module, path);
            editor.adopt(song.extras, song.warnings);
            #[cfg(feature = "midi-input")]
            editor.keyboard.set_wake(cc.egui_ctx.clone());
            #[cfg(not(feature = "midi-input"))]
            let _ = cc;
            editor.restore(settings::path());
            // Up from the start, for other programs to find.
            #[cfg(all(feature = "midi-output", unix))]
            editor.port(midiout::OWN);
            Ok(Box::new(editor))
        }),
    )
}

/// One cell, before and after. Small enough that a whole session's history costs nothing, which
/// is why there is no snapshotting and no coalescing: one keystroke, one undo.
#[derive(Debug, Clone, Copy)]
struct Edit {
    block: usize,
    line: usize,
    track: usize,
    before: Note,
    after: Note,
}

/// Everything an undo can put back that is not a cell or audio: the parts of the module an edit
/// other than typing changes. Cheap next to the samples, which are left out and recorded by slot.
#[derive(Debug, Clone, PartialEq)]
struct Parts {
    song: rocktamed::mmd::Song,
    blocks: Vec<Block>,
    instrument_ext: Vec<rocktamed::mmd::InstrumentExt>,
    instrument_names: Vec<String>,
    name: Option<String>,
    annotation: Option<String>,
    /// What each MIDI slot plays through: the sidecar's, not the module's, but undone with it.
    dests: std::collections::BTreeMap<usize, sidecar::Dest>,
    tones: std::collections::BTreeMap<usize, sidecar::Tone>,
    colors: [Option<Rgb>; 64],
    track_names: std::collections::BTreeMap<usize, String>,
    licence: Option<rocktamed::rmed::Licence>,
}

/// A sample slot, before and after a load.
type SampleChange = (
    usize,
    Option<rocktamed::mmd::Sample>,
    Option<rocktamed::mmd::Sample>,
);

/// One step of the undo history.
#[derive(Debug, Clone)]
enum Change {
    /// A cell typed into: small, and the common case.
    Cell(Edit),
    /// One block, before and after. `key` is as for a module's.
    Block {
        at: usize,
        before: Box<Block>,
        after: Box<Block>,
        key: Option<String>,
    },
    /// Anything else, as the module's parts before and after it. `key` names a text field whose
    /// keystrokes merge into one step, so typing a name is one undo and not one per letter.
    Module {
        before: Box<Parts>,
        after: Box<Parts>,
        sample: Option<Box<SampleChange>>,
        key: Option<String>,
    },
}

/// The four things a tracker line holds, which are also the four places the cursor can sit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Note,
    Instrument,
    Command,
    Data,
}

impl Field {
    const ALL: [Field; 4] = [Field::Note, Field::Instrument, Field::Command, Field::Data];

    /// Step sideways, saturating: running off the end of a track moves to the next one, which the
    /// caller handles by watching for the returned index wrapping.
    fn shift(self, by: isize) -> Option<Field> {
        let at = Field::ALL.iter().position(|f| *f == self)? as isize + by;
        usize::try_from(at)
            .ok()
            .and_then(|at| Field::ALL.get(at).copied())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Cursor {
    line: usize,
    track: usize,
    field: Field,
}

struct Editor {
    module: Module,
    path: String,
    block: usize,
    /// Follow the playhead, rather than staying where the user scrolled to.
    follow: bool,
    cursor: Cursor,
    /// Whether the window of the cursor's MIDI 2.0 events is open.
    events_open: bool,
    /// Octave the piano keys land in, and the instrument a typed note gets.
    octave: u8,
    instrument: u8,
    /// Lines the cursor drops by after a note is entered. Zero means stay put.
    step: usize,
    /// Every cell edit since the module was opened, oldest first, and how many of them are
    /// currently applied. Undo walks the count down, redo walks it back up, and a fresh edit
    /// drops whatever was ahead of it.
    history: Vec<Change>,
    applied: usize,
    /// What `applied` was at the last save, if there has been one that is still reachable.
    saved: Option<usize>,
    /// What the last save said, shown in the toolbar.
    status: String,
    /// Opening another module was asked for once with unsaved edits; the next ask drops them.
    discard: bool,
    /// The window was asked to close with edits not saved: the warning is up until answered.
    quit_ask: bool,
    /// The quit warning was answered with closing: the next close request is let through.
    quitting: bool,
    /// Keys played on the MIDI keyboard go into the block at the cursor, as typed notes do.
    #[cfg(feature = "midi-input")]
    record: bool,
    #[cfg(feature = "midi-input")]
    recording: record::Recording,
    /// A window title waiting for the next frame, which has the context to set it.
    retitle: Option<String>,
    /// What is remembered between runs, and where; no path, as in tests, remembers nothing.
    settings: settings::Settings,
    settings_path: Option<std::path::PathBuf>,
    #[cfg(feature = "audio")]
    transport: transport::Transport,
    /// SoundFonts loaded, by path: each read once however many slots play through it.
    #[cfg(feature = "sf2")]
    fonts: std::collections::HashMap<String, Font>,
    /// MIDI output ports opened, by name: each opened once however many slots play through it.
    #[cfg(feature = "midi-output")]
    ports: std::collections::HashMap<String, midiout::Port>,
    /// Each SoundFont instrument's synth, by slot, with the font and the rate it was made for:
    /// kept across streams, as making one reads the whole font.
    #[cfg(feature = "sf2")]
    #[allow(clippy::type_complexity)]
    synths: std::collections::BTreeMap<
        usize,
        (
            String,
            u32,
            std::sync::Arc<std::sync::Mutex<rocktamed::sf2::Synth>>,
        ),
    >,
    #[cfg(feature = "midi-input")]
    keyboard: keyboard::Keyboard,
    #[cfg(feature = "plugins")]
    plugins: Plugins,
    /// The screen shown, and the instrument window's own state.
    window: instruments::Window,
    /// Tracks muted and soloed, one bit each (track 0 is bit 0). Not saved: they are how the
    /// song is being listened to, not part of it.
    mute: u64,
    solo: u64,
    /// Each track's colour; none for the panel's own background. Kept in the song, or in the
    /// sidecar of a `.med`, as are the names below.
    colors: [Option<Rgb>; 64],
    /// The names of the tracks that have one, by track.
    track_names: std::collections::BTreeMap<usize, String>,
    /// What an `.rmed` holds that nothing here shows, as it was read, to be written back; and its
    /// licence, which is edited in place.
    extras: rocktamed::rmed::Extras,
    /// What each slot's destination was when the song was read or last saved, with everything
    /// the song knows about it. It stands while the destination does.
    voices: songfile::Voices,
    /// What each MIDI slot (0-based) plays through, from the song's sidecar.
    dests: std::collections::BTreeMap<usize, sidecar::Dest>,
    /// How each SoundFont instrument plays beyond its patch, from the sidecar.
    tones: std::collections::BTreeMap<usize, sidecar::Tone>,
    /// How many milliseconds earlier the song's take is mixed in, from the sidecar.
    take_offset: i32,
    /// A take recorded before the song had a file: written beside it on its first save.
    #[cfg(feature = "audio")]
    unsaved_take: Option<(Vec<f32>, u32)>,
    /// The file, its time and the rate the take in the transport was read at.
    #[cfg(feature = "audio")]
    take_key: Option<(std::path::PathBuf, std::time::SystemTime, u32)>,
    /// What is playing is one block, looped, rather than the song.
    block_only: bool,
    /// Where in the play order the song starts: where it was last stopped, or the entry picked
    /// in the sequence strip.
    from: usize,
    /// The order position the sequence strip last scrolled to, so it scrolls once per position
    /// rather than holding the strip still against the user.
    sequence_seen: Option<usize>,
}

impl Editor {
    fn new(module: Module, path: String) -> Self {
        let mut editor = Editor {
            module,
            path,
            block: 0,
            follow: true,
            cursor: Cursor {
                line: 0,
                track: 0,
                field: Field::Note,
            },
            octave: 3,
            instrument: 1,
            step: 1,
            history: Vec::new(),
            applied: 0,
            saved: Some(0),
            status: String::new(),
            discard: false,
            quit_ask: false,
            quitting: false,
            #[cfg(feature = "midi-input")]
            record: false,
            #[cfg(feature = "midi-input")]
            recording: Default::default(),
            retitle: None,
            settings: settings::Settings::default(),
            settings_path: None,
            #[cfg(feature = "audio")]
            transport: transport::Transport::default(),
            #[cfg(feature = "sf2")]
            fonts: std::collections::HashMap::new(),
            #[cfg(feature = "midi-output")]
            ports: std::collections::HashMap::new(),
            #[cfg(feature = "sf2")]
            synths: Default::default(),
            #[cfg(feature = "plugins")]
            plugins: Plugins::default(),
            window: instruments::Window::default(),
            events_open: false,
            mute: 0,
            solo: 0,
            colors: [None; 64],
            track_names: Default::default(),
            extras: Default::default(),
            voices: Default::default(),
            dests: Default::default(),
            tones: Default::default(),
            take_offset: 0,
            #[cfg(feature = "audio")]
            unsaved_take: None,
            #[cfg(feature = "audio")]
            take_key: None,
            block_only: false,
            from: 0,
            sequence_seen: None,
            #[cfg(feature = "midi-input")]
            keyboard: {
                let mut keyboard = keyboard::Keyboard::default();
                keyboard.refresh();
                keyboard
            },
        };
        editor.load_sidecar();
        #[cfg(feature = "audio")]
        editor.transport.set_level(OUTPUT as f32);
        editor
    }

    /// Everything the instrument panel can change that the keyboard would play differently.
    #[cfg(feature = "audio")]
    fn instrument_state(&self) -> InstrumentState {
        (
            self.module.song.instruments.clone(),
            self.module.instrument_ext.clone(),
            self.dests.clone(),
            self.tones.clone(),
        )
    }

    /// Tell the transport what the SoundFont instruments are, and which MIDI channels the
    /// plugin plays: those of the MIDI slots set to it. Read when a stream opens, so this goes
    /// before every start.
    #[cfg(feature = "audio")]
    fn route(&mut self) {
        #[cfg(feature = "sf2")]
        {
            // A MIDI instrument's font plays its channel, as a device would, and two on one channel
            // of one font are one part of it.
            let mut wanted: Vec<(usize, String, u8, u8, Option<u8>)> = Vec::new();
            for (slot, dest) in &self.dests {
                let sidecar::Dest::Font {
                    path,
                    bank,
                    program,
                } = dest
                else {
                    continue;
                };
                let channel = self.module.song.instruments.get(*slot);
                let channel = channel
                    .map(|i| i.midi_channel)
                    .filter(|c| (1..=16).contains(c));
                let taken = |(_, p, .., c): &(usize, String, u8, u8, Option<u8>)| {
                    p == path && *c == channel
                };
                if channel.is_none() || !wanted.iter().any(taken) {
                    wanted.push((*slot, path.clone(), *bank, *program, channel));
                }
            }
            let rate = self.transport.device_rate();
            // A slot keeps its synth while its font and the device's rate stay the same: making
            // one reads the whole font, and this runs before every stream opens.
            self.synths.retain(|slot, (path, at, _)| {
                wanted.iter().any(|(s, p, ..)| s == slot && p == path) && Some(*at) == rate
            });
            let mut slots = 0u64;
            for (slot, path, bank, program, channel) in wanted {
                let Some(rate) = rate else {
                    break;
                };
                if !self.synths.contains_key(&slot) {
                    let Some(font) = self.font(&path).map(|f| std::sync::Arc::clone(&f.font))
                    else {
                        continue;
                    };
                    match rocktamed::sf2::Synth::new(&font, rate) {
                        Ok(synth) => {
                            let synth = std::sync::Arc::new(std::sync::Mutex::new(synth));
                            self.synths.insert(slot, (path, rate, synth));
                        }
                        Err(e) => {
                            self.status = format!("cannot play {path}: {e}");
                            continue;
                        }
                    }
                }
                let tone = self.tones.get(&slot).copied().unwrap_or_default();
                if let Some((_, _, synth)) = self.synths.get(&slot) {
                    if let Ok(mut synth) = synth.lock() {
                        synth.set_hears(match channel {
                            Some(c) => rocktamed::sf2::Hears::Channel(c - 1),
                            None => rocktamed::sf2::Hears::Slot(slot as u8),
                        });
                        synth.set_patch(bank, program);
                        synth.set_tone(tone);
                    }
                    if channel.is_none() {
                        slots |= 1 << slot.min(63);
                    }
                }
            }
            self.transport.fonts = self
                .synths
                .values()
                .map(|(_, _, synth)| std::sync::Arc::clone(synth))
                .collect();
            self.transport.font_slots = slots;
        }
        #[cfg(feature = "midi-output")]
        {
            // One device per port in use, with every channel routed to it and its bank.
            let wanted: Vec<(String, u8, Option<u8>, midiout::Route)> = self
                .dests
                .iter()
                .filter_map(|(slot, dest)| {
                    let (port, bank) = match dest {
                        sidecar::Dest::Device { port, bank } => (port, *bank),
                        _ => return None,
                    };
                    let channel = self.module.song.instruments.get(*slot)?.midi_channel;
                    (1..=16)
                        .contains(&channel)
                        .then(|| (port.clone(), channel - 1, bank, self.midi_route(*slot)))
                })
                .collect();
            let mut devices: Vec<(String, midiout::Device)> = Vec::new();
            for (name, channel, bank, route) in wanted {
                let Some(port) = self.port(&name) else {
                    continue;
                };
                let queue = port.queue();
                let at = match devices.iter().position(|(n, _)| *n == name) {
                    Some(at) => at,
                    None => {
                        devices.push((
                            name,
                            midiout::Device {
                                channels: 0,
                                banks: [None; 16],
                                routes: Default::default(),
                                queue,
                                // Both are the transport's to give when it starts.
                                dumps: std::sync::Arc::from([]),
                                clock: None,
                            },
                        ));
                        devices.len() - 1
                    }
                };
                let device = &mut devices[at].1;
                device.channels |= 1 << channel;
                device.banks[channel as usize] = bank;
                device.routes[channel as usize] = route;
            }
            self.transport.devices = devices.into_iter().map(|(_, d)| d).collect();
        }
        #[cfg(feature = "plugins")]
        {
            // A slot keeps its instance while its plugin and the device's rate stay the same;
            // `poll_plugins` loads what is missing.
            let wanted = self.plugins_wanted();
            let rate = self.transport.device_rate();
            // What goes may come back, by an undo or at another rate.
            self.capture_plugins(|slot, loaded| {
                !wanted.contains(&(slot, loaded.which.clone())) || Some(loaded.rate) != rate
            });
            self.plugins.loaded.retain(|slot, loaded| {
                wanted.contains(&(*slot, loaded.which.clone())) && Some(loaded.rate) == rate
            });
            if let Some((slot, _)) = &self.plugins.window {
                if !self.plugins.loaded.contains_key(slot) {
                    self.plugins.window = None;
                }
            }
            let instruments = &self.module.song.instruments;
            self.transport.plugins = self
                .plugins
                .loaded
                .iter()
                .map(|(slot, loaded)| {
                    let channels = instruments
                        .get(*slot)
                        .map(|i| i.midi_channel)
                        .filter(|c| (1..=16).contains(c))
                        .map_or(0, |c| 1 << (c - 1));
                    (std::sync::Arc::clone(&loaded.synth), channels)
                })
                .collect();
        }
    }

    /// Write a take beside the song, or hold it until the song has a file.
    #[cfg(feature = "audio")]
    fn keep_take(&mut self, (samples, rate): (Vec<f32>, u32)) {
        let seconds = samples.len() as f32 / 2.0 / rate as f32;
        if self.path.is_empty() {
            self.unsaved_take = Some((samples, rate));
            self.status =
                format!("take recorded ({seconds:.1}s): save the song to keep it beside it");
            return;
        }
        let path = rocktamed::take::path(&self.path);
        match std::fs::write(&path, rocktamed::wav::stereo_16(&samples, rate)) {
            Ok(()) => {
                self.status = format!(
                    "take recorded: {} ({seconds:.1}s at {rate} Hz)",
                    path.display()
                )
            }
            Err(e) => self.status = format!("cannot keep the take: {e}"),
        }
    }

    /// Give the transport the song's take to play, if it has one beside it: read again only when it
    /// or the output's rate has changed.
    #[cfg(feature = "audio")]
    fn load_take(&mut self) {
        let path = rocktamed::take::path(&self.path);
        let time = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        let key = time
            .filter(|_| !self.path.is_empty())
            .zip(self.transport.device_rate())
            .map(|(time, rate)| (path, time, rate));
        if key != self.take_key {
            self.transport.take = None;
            if let Some((path, _, rate)) = &key {
                let read = std::fs::read(path).map_err(|e| e.to_string());
                match read.and_then(|bytes| rocktamed::take::load(&bytes, *rate)) {
                    Ok(take) => self.transport.take = Some(take.into()),
                    Err(e) => self.status = format!("cannot play the take: {e}"),
                }
            }
            self.take_key = key;
        }
        self.transport.take_offset = self.take_offset;
    }

    /// The take menu, for the toolbar: the input to record from, arming it, and the offset the
    /// take is mixed in at. The inputs are read again each time it is opened.
    #[cfg(feature = "audio")]
    fn take_menu(&mut self, ui: &mut egui::Ui) {
        let recording = self.transport.is_recording();
        let label = if recording {
            egui::RichText::new("REC take").color(ui.visuals().error_fg_color)
        } else if self.transport.monitor && self.transport.take_armed {
            egui::RichText::new("take armed, monitoring").color(ui.visuals().warn_fg_color)
        } else if self.transport.monitor {
            egui::RichText::new("monitoring")
        } else if self.transport.take_armed {
            egui::RichText::new("take armed").color(ui.visuals().warn_fg_color)
        } else {
            egui::RichText::new("take")
        };
        let mut picked = None;
        let mut armed = self.transport.take_armed;
        let mut monitor = self.transport.monitor;
        let mut offset = self.take_offset;
        ui.menu_button(label, |ui| {
            ui.label("Record an input while the song plays from its start; it is kept beside the song as a take, and rocktamed-render mixes it in.");
            ui.checkbox(&mut armed, "armed: the next play from the start records");
            ui.checkbox(&mut self.transport.take_muted, "mute: play the song without its take");
            ui.checkbox(&mut monitor, "monitor: hear this input with the song")
                .on_hover_text("the input played through the output, playing or not: an FM-1 heard with the song");
            ui.separator();
            ui.label("input");
            let (_, inputs) = transport::devices();
            if ui
                .selectable_label(self.transport.take_input.is_none(), "system default")
                .clicked()
            {
                picked = Some(None);
            }
            for device in inputs {
                let on = self.transport.take_input.as_deref() == Some(device.id.as_str());
                if ui
                    .selectable_label(on, &device.name)
                    .on_hover_text(&device.id)
                    .clicked()
                {
                    picked = Some(Some(device.id));
                }
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.label("offset");
                ui.add(egui::DragValue::new(&mut offset).range(-2000..=2000).suffix(" ms"))
                    .on_hover_text("how much earlier the take is mixed in: a recording lags the song by the way out and back in");
            });
            if !self.path.is_empty() {
                let path = rocktamed::take::path(&self.path);
                match std::fs::metadata(&path) {
                    Ok(meta) => ui.label(format!("take: {} ({} KiB)", path.display(), meta.len() / 1024)),
                    Err(_) => ui.label("no take yet"),
                };
            }
        });
        let input_changed = picked.is_some();
        if let Some(input) = picked {
            self.transport.take_input = input;
            self.settings.take_input = self.transport.take_input.clone();
            self.remember();
        }
        if monitor != self.transport.monitor || (monitor && input_changed) {
            self.transport.monitor = monitor;
            self.settings.monitor = monitor;
            self.remember();
            // The stream takes the input when it opens: open it again.
            if self.transport.is_playing() {
                self.status = "monitoring changes when playback next starts".into();
            } else {
                self.transport.stop();
                self.idle();
            }
        }
        self.transport.take_armed = armed;
        if offset != self.take_offset {
            self.take_offset = offset;
        }
    }

    /// The MIDI input picker, for the toolbar. The list is read again each time it is opened,
    /// since keyboards are plugged in and out.
    #[cfg(feature = "midi-input")]
    fn midi_picker(&mut self, ui: &mut egui::Ui) {
        let current = self.keyboard.connected().unwrap_or("none").to_string();
        let mut picked = None;
        let response = egui::ComboBox::from_id_salt("midi input")
            .selected_text(format!("MIDI in: {current}"))
            .width(200.0)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(self.keyboard.connected().is_none(), "none")
                    .clicked()
                {
                    picked = Some(None);
                }
                for port in self.keyboard.ports() {
                    if ui
                        .selectable_label(current == *port, port.as_str())
                        .clicked()
                    {
                        picked = Some(Some(port.clone()));
                    }
                }
            });
        if response.response.clicked() {
            self.keyboard.refresh();
        }
        if self.keyboard.connected().is_some() {
            use std::sync::atomic::Ordering::Relaxed;
            let live = &self.transport.live;
            let mut transpose = live.transpose.load(Relaxed);
            if ui
                .add(
                    egui::DragValue::new(&mut transpose)
                        .range(-48..=48)
                        .prefix("transpose ")
                        .suffix(" st"),
                )
                .on_hover_text(
                    "Semitones added to every key. A SoundFont preset plays at its own pitch \
                     on its root key, which differs from preset to preset.",
                )
                .changed()
            {
                live.transpose.store(transpose, Relaxed);
            }
            let received = live.received.load(Relaxed);
            ui.label(if received == 0 {
                "no notes yet".to_string()
            } else {
                format!("{received} notes, last key {}", live.last_key.load(Relaxed))
            });
            ui.weak(if self.keyboard.midi2() {
                "MIDI 2.0"
            } else {
                "MIDI 1.0"
            });
            // The count moves without any input to the window, so keep drawing while connected.
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(100));
        }
        match picked {
            Some(Some(port)) => {
                match self.keyboard.connect(
                    &port,
                    std::sync::Arc::clone(&self.transport.live),
                    self.transport.clock(),
                ) {
                    Ok(()) => {
                        self.status = format!("MIDI in: {port}");
                        self.settings.midi_input = Some(port);
                        self.remember();
                    }
                    Err(e) => self.status = format!("cannot open {port}: {e}"),
                }
                self.idle();
            }
            Some(None) => {
                self.keyboard.disconnect();
                self.settings.midi_input = None;
                self.remember();
                self.idle();
            }
            None => {}
        }
    }

    /// With the song not playing, keep a stream open for the keyboard, playing the module as it
    /// is now — or close it when no keyboard is connected. Called whenever either changes.
    #[cfg(feature = "audio")]
    fn idle(&mut self) {
        // First, and while playing too: a SoundFont's settings go to its synth straight away.
        // Returning before this while a song played was why moving a SoundFont's gain did
        // nothing until playback stopped.
        self.route();
        if self.transport.is_playing() {
            return;
        }
        #[cfg(feature = "midi-input")]
        let keyboard = self.keyboard.connected().is_some();
        #[cfg(not(feature = "midi-input"))]
        let keyboard = false;
        // A stream is kept open to listen whenever something should be heard with nothing
        // playing: a keyboard, the instrument window's keys, or the monitored input.
        if keyboard
            || self.window.screen == instruments::Screen::Instruments
            || self.transport.monitor
        {
            if let Err(e) = self.transport.listen(self.module.clone()) {
                self.status = format!("cannot open audio: {e}");
            }
            return;
        }
        self.transport.stop();
    }

    /// The audio output picker, for the toolbar: the system default, then every output there is.
    /// The inputs are listed, not picked — nothing records yet. The list is read again each time
    /// it is opened, since devices come and go.
    #[cfg(feature = "audio")]
    fn output_picker(&mut self, ui: &mut egui::Ui) {
        let label = match &self.transport.output {
            None => "audio: default".to_string(),
            Some(_) if self.transport.missing() => "audio: default (picked one missing)".into(),
            Some(id) => format!("audio: {}", self.settings_name(id)),
        };
        let mut picked = None;
        ui.menu_button(label, |ui| {
            let (outputs, inputs) = transport::devices();
            let default = transport::default_output().unwrap_or_else(|| "none".into());
            if ui
                .selectable_label(
                    self.transport.output.is_none(),
                    format!("system default ({default})"),
                )
                .clicked()
            {
                picked = Some(None);
            }
            ui.separator();
            ui.label("Outputs");
            for device in &outputs {
                let on = self.transport.output.as_deref() == Some(device.id.as_str());
                if ui
                    .selectable_label(on, &device.name)
                    .on_hover_text(&device.id)
                    .clicked()
                {
                    picked = Some(Some(device.clone()));
                }
            }
            ui.separator();
            ui.label("Inputs (listed only: nothing records yet)");
            for device in &inputs {
                ui.add_enabled(false, egui::Label::new(&device.name))
                    .on_disabled_hover_text(&device.id);
            }
        });
        if let Some(device) = picked {
            self.transport.output = device.as_ref().map(|d| d.id.clone());
            self.settings.audio_output = self.transport.output.clone();
            self.settings.audio_output_name = device.map(|d| d.name);
            self.remember();
            // A stream keeps the device it was opened on: reopen it on the new one, at the block
            // it had reached.
            if self.transport.is_playing() {
                self.route();
                let started = if self.block_only {
                    self.transport
                        .play_block(self.module.clone(), self.block as u16)
                } else {
                    let from = self.transport.playhead().map_or(self.from, |h| h.order);
                    self.transport.play(self.module.clone(), from)
                };
                if let Err(e) = started {
                    self.status = format!("cannot play: {e}");
                }
            } else {
                self.transport.stop();
                self.idle();
            }
            // A plugin runs at the rate it was loaded at, and the new device's may differ: routing
            // drops those, and `poll_plugins` loads them again.
            #[cfg(feature = "plugins")]
            self.route();
        }
    }

    /// The name an output was picked by, for the toolbar, or its id when that was not kept.
    #[cfg(feature = "audio")]
    fn settings_name(&self, id: &str) -> String {
        self.settings
            .audio_output_name
            .clone()
            .unwrap_or_else(|| id.to_string())
    }

    /// The SoundFont at `path`, read once and kept. A font that will not load says so on the
    /// status line, and the slots playing it play nothing.
    #[cfg(feature = "sf2")]
    fn font(&mut self, path: &str) -> Option<&Font> {
        if !self.fonts.contains_key(path) {
            match rocktamed::sf2::load_checked(path) {
                Ok((font, silenced)) => {
                    if !silenced.is_empty() {
                        self.status = format!(
                            "{path}: broken sample{} silenced: {}",
                            if silenced.len() == 1 { "" } else { "s" },
                            silenced.join(", ")
                        );
                    }
                    let presets = rocktamed::sf2::presets(&font);
                    self.fonts.insert(path.to_string(), Font { font, presets });
                }
                Err(e) => {
                    self.status = format!("cannot load {path}: {e}");
                    return None;
                }
            }
        }
        self.fonts.get(path)
    }

    /// The group and protocol the song has for the device a slot (0-based) plays through.
    #[cfg(feature = "midi-output")]
    fn midi_route(&self, slot: usize) -> midiout::Route {
        match self.voices.get(&slot) {
            Some((dest, rocktamed::rmed::Voice::Device { address, .. }))
                if self.dests.get(&slot) == Some(dest) =>
            {
                midiout::Route {
                    group: address.group.saturating_sub(1),
                    midi1: address.midi1,
                }
            }
            _ => midiout::Route::default(),
        }
    }

    /// The MIDI output port `name`, opened once and kept. One that will not open says so on the
    /// status line, and the slots playing through it play nothing.
    #[cfg(feature = "midi-output")]
    fn port(&mut self, name: &str) -> Option<&midiout::Port> {
        if !self.ports.contains_key(name) {
            match midiout::Port::open(name) {
                Ok(port) => {
                    self.ports.insert(name.to_string(), port);
                }
                Err(e) => {
                    self.status = format!("cannot open MIDI output {name}: {e}");
                    return None;
                }
            }
        }
        self.ports.get(name)
    }

    /// The preset an instrument slot (0-based) sends, 1-based, 0 for none: the extension block's
    /// long preset where it has one, the header's otherwise — what the player reads.
    fn preset(&self, slot: usize) -> u16 {
        let header = self
            .module
            .song
            .instruments
            .get(slot)
            .map_or(0, |i| i.midi_preset as i8 as i16 as u16);
        self.module
            .instrument_ext
            .get(slot)
            .and_then(|e| e.long_midi_preset)
            .unwrap_or(header)
    }

    /// Set the preset a slot sends, where the player will read it. False when it does not fit:
    /// past 127 with no long preset in the file to hold it.
    fn set_preset(&mut self, slot: usize, preset: u16) -> bool {
        let before = self.parts();
        let fits = self.put_preset(slot, preset);
        self.record(before, None);
        fits
    }

    /// [`Editor::set_preset`] within a change that is one undo with the rest of it.
    fn put_preset(&mut self, slot: usize, preset: u16) -> bool {
        if let Some(long) = self
            .module
            .instrument_ext
            .get_mut(slot)
            .and_then(|e| e.long_midi_preset.as_mut())
        {
            *long = preset;
        } else if preset <= HEADER_PRESETS {
            let Some(instrument) = self.module.song.instruments.get_mut(slot) else {
                return false;
            };
            instrument.midi_preset = preset as u8;
        } else {
            return false;
        }
        true
    }

    /// Enter the note a MIDI key plays at the cursor, with the current instrument, and step down,
    /// as a typed note does — so the block plays back what was heard. That is C-3 on key 48, moved
    /// by the keyboard's transpose, and for a MIDI instrument the octave higher a live note on one
    /// plays. A key the module's notes cannot reach is not entered.
    #[cfg(feature = "midi-input")]
    fn recorded_note(&mut self, key: u8) -> Option<u8> {
        let transpose = self
            .transport
            .live
            .transpose
            .load(std::sync::atomic::Ordering::Relaxed) as i16;
        let midi = self
            .module
            .song
            .instruments
            .get(self.instrument as usize - 1)
            .is_some_and(|i| i.is_midi());
        let lift = if midi {
            rocktamed::replay::JAM_MIDI_LIFT
        } else {
            0
        };
        let note = key as i16 + transpose - transport::C3_KEY + 25 + lift;
        if !(1..=127).contains(&note) {
            self.status = format!("key {key} is outside the notes this module holds");
            return None;
        }
        Some(note as u8)
    }

    /// Enter a key at the cursor, with the velocity of the note-on in `words` where the song and
    /// the instrument can have one.
    #[cfg(feature = "midi-input")]
    fn record_key(&mut self, key: u8, words: Option<[u32; 2]>) {
        let Some(note) = self.recorded_note(key) else {
            return;
        };
        let instrument = self.instrument;
        let (line, track) = (self.cursor.line, self.cursor.track);
        match words.and_then(|words| self.velocity_event(words)) {
            Some(event) => self.change_block(self.block, None, |block| {
                if let Some(cell) = block.note_mut(line, track) {
                    cell.note = note;
                    cell.instrument = instrument;
                    events::drop_events(block, line, track);
                    block.insert_event(rocktamed::mmd::Event {
                        line: line as u32,
                        track: track as u16,
                        ..event
                    });
                }
            }),
            None => {
                self.edit(|cell| {
                    cell.note = note;
                    cell.instrument = instrument;
                });
            }
        }
        self.step_cursor(self.step as isize, 0);
    }

    /// Where the last scan's list is kept, beside the settings: scanning takes a while, and the
    /// installed plugins seldom change.
    #[cfg(feature = "plugins")]
    fn plugin_cache(&self) -> Option<std::path::PathBuf> {
        Some(self.settings_path.as_ref()?.with_file_name("plugin-cache"))
    }

    /// Scan for instruments in a process of its own (see `rocktamed::plugin::scan_isolated`).
    #[cfg(feature = "plugins")]
    fn scan_plugins(&mut self) {
        match std::env::current_exe() {
            Ok(program) => {
                let (send, receive) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let _ = send.send(rocktamed::plugin::scan_isolated(&program));
                });
                self.plugins.scanning = Some(receive);
            }
            Err(e) => self.status = format!("cannot scan: {e}"),
        }
    }

    /// The plugin each plugin slot plays, by slot. A slot from a sidecar older than a plugin per
    /// slot names none, and plays the one picked last.
    #[cfg(feature = "plugins")]
    fn plugins_wanted(&self) -> Vec<(usize, sidecar::Which)> {
        self.dests
            .iter()
            .filter_map(|(slot, dest)| match dest {
                sidecar::Dest::Plugin(which) if !which.path.is_empty() => {
                    Some((*slot, which.clone()))
                }
                sidecar::Dest::Plugin(_) => Some((*slot, self.settings.plugin.clone()?)),
                _ => None,
            })
            .collect()
    }

    /// Give a slot a plugin, as one undo; it loads on a later frame.
    #[cfg(feature = "plugins")]
    fn pick_plugin(&mut self, slot: usize, which: sidecar::Which) {
        self.set_dest(slot, Some(sidecar::Dest::Plugin(which.clone())));
        self.settings.plugin = Some(which);
        self.remember();
    }

    /// Collect what the scanning and loading threads have finished, and keep the plugin's
    /// window alive. Called every frame.
    #[cfg(feature = "plugins")]
    fn poll_plugins(&mut self, ctx: &egui::Context) {
        if let Some(found) = self
            .plugins
            .scanning
            .as_ref()
            .and_then(|r| r.try_recv().ok())
        {
            self.status = format!("{} plugin instruments", found.len());
            if let Some(cache) = self.plugin_cache() {
                let text: String = found.iter().map(|f| f.line() + "\n").collect();
                if let Err(e) = std::fs::create_dir_all(cache.parent().unwrap_or(Path::new(".")))
                    .and_then(|()| std::fs::write(&cache, text))
                {
                    eprintln!("cannot keep the plugin list in {}: {e}", cache.display());
                }
            }
            self.plugins.found = found;
            self.plugins.scanning = None;
        }
        // What the slots want and is not loaded, failed or on its way: the next one to load.
        // An instance no slot wants any more goes, through routing.
        let wanted = self.plugins_wanted();
        let plugins = &mut self.plugins;
        plugins
            .failed
            .retain(|slot, which| wanted.contains(&(*slot, which.clone())));
        if plugins
            .loaded
            .iter()
            .any(|(slot, l)| !wanted.contains(&(*slot, l.which.clone())))
        {
            self.idle();
        }
        let plugins = &mut self.plugins;
        if plugins.loading.is_none() {
            plugins.loading = wanted
                .into_iter()
                .find(|(slot, which)| {
                    plugins.loaded.get(slot).is_none_or(|l| l.which != *which)
                        && plugins.failed.get(slot) != Some(which)
                })
                .map(|(slot, which)| (slot, which, false));
            if let Some((slot, which, _)) = &plugins.loading {
                let path = &which.path;
                self.status = format!("loading {path} for instrument {:02X}…", slot + 1);
            }
        }
        let due = match &mut self.plugins.loading {
            Some((slot, which, drawn)) if *drawn => Some((*slot, which.clone())),
            Some((.., drawn)) => {
                *drawn = true;
                None
            }
            None => None,
        };
        // On the main thread, as both VST3 and CLAP require of everything but processing. It was loaded on a
        // thread of its own at first, and Arturia's ARP 2600 V3 then flooded the main run loop
        // with timers and callbacks until the editor never drew another frame: JUCE plugins take
        // the thread that initialises them for their message thread.
        if let Some((slot, which)) = due {
            self.plugins.loading = None;
            let known = self.known_plugin(slot, &which).cloned();
            let path = &which.path;
            let result = self
                .transport
                .device_rate()
                .ok_or_else(|| "no audio device to load a plugin for".to_string())
                .and_then(|rate| {
                    let class = known.as_ref().and_then(|k| k.class_id.as_deref());
                    let class = class.or(Some(which.id.as_str()).filter(|id| !id.is_empty()));
                    let (handle, synth) = rocktamed::plugin::load(path, class, rate)?;
                    Ok((rate, handle, synth))
                });
            match result {
                Ok((rate, handle, synth)) => {
                    if self
                        .plugins
                        .window
                        .as_ref()
                        .is_some_and(|(s, _)| *s == slot)
                    {
                        self.plugins.window = None;
                    }
                    let name = Path::new(path)
                        .file_stem()
                        .map_or(path.clone(), |n| n.to_string_lossy().into_owned());
                    self.status = format!("{name} plays instrument {:02X}", slot + 1);
                    let patches = handle.patches();
                    let restored = match known.as_ref().and_then(rocktamed::voices::state_of) {
                        Some(state) => handle.restore(&state),
                        None => Ok(()),
                    };
                    if let Err(e) = &restored {
                        self.status = format!(
                            "{name}, instrument {:02X}, did not take its saved sound, which the song keeps: {e}",
                            slot + 1
                        );
                    }
                    let patch = known
                        .and_then(|k| k.patch)
                        .and_then(|name| patches.iter().position(|p| p.name() == name));
                    let loaded = Loaded {
                        stop: synth.stopper(),
                        handle,
                        synth: std::sync::Arc::new(std::sync::Mutex::new(synth)),
                        which,
                        name,
                        rate,
                        patches,
                        patch,
                        refused: restored.is_err(),
                        before: None,
                    };
                    self.plugins.loaded.insert(slot, loaded);
                    self.idle();
                }
                Err(e) => {
                    self.status = format!("cannot load {path}: {e}");
                    self.plugins.failed.insert(slot, which);
                }
            }
        }
        rocktamed::plugin::bury();
        for loaded in self.plugins.loaded.values() {
            loaded.handle.serve();
        }
        if self
            .plugins
            .window
            .as_ref()
            .is_some_and(|(_, w)| !w.serve())
        {
            self.plugins.window = None;
        }
        if self.plugins.scanning.is_some()
            || self.plugins.loading.is_some()
            || self.plugins.window.is_some()
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(30));
        }
    }

    /// Scan, pick and open a slot's plugin.
    #[cfg(feature = "plugins")]
    fn plugin_panel(&mut self, ui: &mut egui::Ui, slot: usize) {
        let wanted = self
            .plugins_wanted()
            .into_iter()
            .find_map(|(s, which)| (s == slot).then_some(which));
        let loaded = self.plugins.loaded.get(&slot).map(|l| l.name.clone());
        ui.horizontal(|ui| {
            if self.plugins.scanning.is_some() {
                ui.spinner();
                ui.label("scanning plugins…");
            } else if self.plugins.found.is_empty() {
                if ui
                    .button("scan plugins")
                    .on_hover_text("find the installed VST3 and CLAP instruments; takes a while")
                    .clicked()
                {
                    self.scan_plugins();
                }
            } else {
                let current = match (loaded, &wanted) {
                    (Some(name), _) => name.clone(),
                    (None, Some(which)) => Path::new(&which.path)
                        .file_stem()
                        .map_or(which.path.clone(), |n| n.to_string_lossy().into_owned()),
                    (None, None) => "pick a plugin".to_string(),
                };
                let mut picked = None;
                egui::ComboBox::from_id_salt(("plugin", slot))
                    .width(180.0)
                    .selected_text(current)
                    .show_ui(ui, |ui| {
                        for info in &self.plugins.found {
                            let clap = rocktamed::plugin::is_clap(&info.path);
                            let which = sidecar::Which {
                                path: info.path.clone(),
                                id: if clap {
                                    info.uid.clone()
                                } else {
                                    String::new()
                                },
                            };
                            let on = wanted.as_ref() == Some(&which);
                            let kind = if clap { "CLAP" } else { "VST3" };
                            let label = format!("{} — {} ({kind})", info.name, info.vendor);
                            if ui.selectable_label(on, label).clicked() {
                                picked = Some(which);
                            }
                        }
                    });
                if let Some(which) = picked.filter(|p| wanted.as_ref() != Some(p)) {
                    self.pick_plugin(slot, which);
                }
                if ui
                    .small_button("rescan")
                    .on_hover_text("scan again, for plugins installed since the list was made")
                    .clicked()
                {
                    self.scan_plugins();
                }
            }
            if self
                .plugins
                .loading
                .as_ref()
                .is_some_and(|(s, ..)| *s == slot)
            {
                ui.spinner();
            }
        });
        if self.plugins.loaded.contains_key(&slot) {
            self.plugin_controls(ui, slot);
        }
    }

    /// A loaded slot's plugin: its window, a stop for its sound, and its patches to browse.
    #[cfg(feature = "plugins")]
    fn plugin_controls(&mut self, ui: &mut egui::Ui, slot: usize) {
        let Some(loaded) = self.plugins.loaded.get(&slot) else {
            return;
        };
        let handle = loaded.handle.clone();
        let stop = std::sync::Arc::clone(&loaded.stop);
        let open = self
            .plugins
            .window
            .as_ref()
            .is_some_and(|(s, _)| *s == slot);
        ui.horizontal(|ui| {
            if open {
                if ui
                    .button("close GUI")
                    .on_hover_text("close the plugin's own window")
                    .clicked()
                {
                    self.plugins.window = None;
                }
            } else if ui
                .button("open GUI")
                .on_hover_text("open the plugin's own window, to shape its sound")
                .clicked()
            {
                // One plugin window at a time: another slot's closes.
                self.plugins.window = None;
                self.about_to_change(slot);
                match handle.open() {
                    Ok(window) => self.plugins.window = Some((slot, window)),
                    Err(e) => self.status = format!("cannot open the plugin's window: {e}"),
                }
            }
            if ui
                .button("stop sound")
                .on_hover_text("every note off and every sound off, on all sixteen channels")
                .clicked()
            {
                stop.store(true, std::sync::atomic::Ordering::Relaxed);
                // With no stream running the plugin is not processing: the switch waits for
                // the next one, which resets it anyway.
                self.status = format!("instrument {:02X} silenced", slot + 1);
            }
        });

        let Some(loaded) = self.plugins.loaded.get(&slot) else {
            return;
        };
        if rocktamed::plugin::is_clap(&loaded.which.path) {
            // CLAP has no list of programs to ask for: its patches are in its window.
            return;
        }
        let count = loaded.patches.len();
        let mut picked = None;
        let mut reread = false;
        ui.horizontal(|ui| {
            ui.label("patch");
            if count == 0 {
                ui.label(
                    egui::RichText::new("it lists no programs and has no preset files").weak(),
                );
            } else {
                let at = loaded.patch;
                if ui
                    .add_enabled(at.is_some_and(|i| i > 0), egui::Button::new("◀"))
                    .on_hover_text("previous patch")
                    .clicked()
                {
                    picked = at.map(|i| i - 1);
                }
                let current = at
                    .and_then(|i| loaded.patches.get(i))
                    .map_or("—", |p| p.name());
                egui::ComboBox::from_id_salt(("plugin patch", slot))
                    .width(220.0)
                    .height(400.0)
                    .selected_text(current)
                    .show_ui(ui, |ui| {
                        for (i, patch) in loaded.patches.iter().enumerate() {
                            let file = matches!(patch, rocktamed::plugin::Patch::File { .. });
                            let label = if file {
                                format!("{} (file)", patch.name())
                            } else {
                                patch.name().to_string()
                            };
                            if ui.selectable_label(at == Some(i), label).clicked() {
                                picked = Some(i);
                            }
                        }
                    });
                if ui
                    .add_enabled(at.is_none_or(|i| i + 1 < count), egui::Button::new("▶"))
                    .on_hover_text("next patch")
                    .clicked()
                {
                    picked = Some(at.map_or(0, |i| i + 1));
                }
                ui.label(egui::RichText::new(format!("{count}")).weak());
            }
            if ui
                .small_button("reread")
                .on_hover_text("ask the plugin for its programs and look for preset files again")
                .clicked()
            {
                reread = true;
            }
        });
        if reread {
            // The audio thread only tries this lock: a buffer meanwhile goes without it.
            let patches = handle.patches();
            if let Some(loaded) = self.plugins.loaded.get_mut(&slot) {
                loaded.patch = None;
                loaded.patches = patches;
            }
        }
        if let Some(index) = picked {
            self.pick_patch(slot, index);
        }
    }

    /// Set a slot's plugin to one of its patches.
    #[cfg(feature = "plugins")]
    fn pick_patch(&mut self, slot: usize, index: usize) {
        self.about_to_change(slot);
        let Some(loaded) = self.plugins.loaded.get_mut(&slot) else {
            return;
        };
        let Some(patch) = loaded.patches.get(index).cloned() else {
            return;
        };
        // The audio thread only tries this lock: a buffer meanwhile goes without the plugin.
        let result = loaded.handle.select(&patch);
        match result {
            Ok(()) => {
                loaded.patch = Some(index);
                self.status = format!("instrument {:02X}: {}", slot + 1, patch.name());
            }
            Err(e) => self.status = format!("cannot set {}: {e}", patch.name()),
        }
    }

    /// The first slot with neither a sample nor a MIDI channel, 0-based.
    fn free_slot(&self) -> Option<usize> {
        (0..rocktamed::mmd::NUM_INSTRUMENTS).find(|&i| {
            !self.dests.contains_key(&i)
                && self.module.samples.get(i).is_none_or(Option::is_none)
                && self
                    .module
                    .song
                    .instruments
                    .get(i)
                    .is_none_or(|s| !s.is_midi())
        })
    }

    /// Make `slot` (0-based) the current instrument, with settings a new one should have: full
    /// volume, no loop, no transpose.
    fn take_slot(&mut self, slot: usize, midi_channel: u8) {
        let instruments = &mut self.module.song.instruments;
        if instruments.len() <= slot {
            instruments.resize(slot + 1, Default::default());
        }
        instruments[slot] = rocktamed::mmd::Instrument {
            loop_len: 1,
            volume: 64,
            midi_channel,
            ..Default::default()
        };
        self.dests.remove(&slot);
        self.tones.remove(&slot);
        self.instrument = slot as u8 + 1;
        #[cfg(feature = "audio")]
        self.idle();
    }

    /// Load a sample file into `slot` (0-based), or the first free slot, as OctaMED's
    /// instrument loader does: any format [`rocktamed::import`] reads, named after the file (or
    /// the name the file gives itself), with its loop if it marks one.
    fn load_sample(&mut self, path: &Path, slot: Option<usize>) {
        let Some(slot) = slot.or_else(|| self.free_slot()) else {
            self.status = "all 63 instrument slots are in use".into();
            return;
        };
        let imported = match std::fs::read(path)
            .map_err(|e| e.to_string())
            .and_then(|bytes| rocktamed::import::read(&bytes))
        {
            Ok(imported) => imported,
            Err(e) => {
                self.status = format!("cannot load {}: {e}", path.display());
                return;
            }
        };
        let before = self.parts();
        let old = self.module.samples.get(slot).cloned().flatten();
        let samples = &mut self.module.samples;
        if samples.len() <= slot {
            samples.resize(slot + 1, None);
        }
        samples[slot] = Some(imported.sample);
        self.take_slot(slot, 0);
        // Loops are counted in words of two frames, whatever the sample's width. A loop the
        // 16-bit fields cannot hold is dropped rather than cut.
        if let Some((start, len)) = imported.looped {
            let words = |frames: usize| u16::try_from(frames / 2).ok();
            if let (Some(start), Some(len)) = (words(start), words(len)) {
                if len > 1 {
                    self.module.song.instruments[slot].loop_start = start;
                    self.module.song.instruments[slot].loop_len = len;
                }
            }
        }
        let name = imported.name.unwrap_or_else(|| {
            path.file_stem()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
        let names = &mut self.module.instrument_names;
        if names.len() <= slot {
            names.resize(slot + 1, String::new());
        }
        names[slot] = name.chars().take(39).collect();
        let new = self.module.samples[slot].clone();
        self.record_sample(before, None, Some((slot, old, new)));
        self.status = format!(
            "{} ({}, {} Hz) is instrument {:02X}",
            path.display(),
            imported.format,
            imported.rate,
            slot + 1
        );
    }

    /// Ask for a sample file, for [`Editor::load_sample`].
    fn pick_sample(&mut self, slot: Option<usize>) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter(
                "Samples",
                &[
                    "wav", "WAV", "aif", "aiff", "AIFF", "aifc", "8svx", "8SVX", "iff", "IFF",
                    "svx", "raw", "RAW",
                ],
            )
            .add_filter("any file (raw 8-bit)", &["*"])
            .pick_file()
        {
            self.load_sample(&path, slot);
        }
    }

    /// A MIDI instrument in the first free slot, on the first channel no other MIDI slot uses,
    /// so what it plays through is its own; on channel 1 when all sixteen are taken.
    fn add_midi(&mut self) {
        let Some(slot) = self.free_slot() else {
            self.status = "all 63 instrument slots are in use".into();
            return;
        };
        let channel = (1..=16u8)
            .find(|c| {
                !self
                    .module
                    .song
                    .instruments
                    .iter()
                    .any(|i| i.midi_channel == *c)
            })
            .unwrap_or(1);
        let before = self.parts();
        self.take_slot(slot, channel);
        self.record(before, None);
        self.status = format!("instrument {:02X} is MIDI channel {channel}", slot + 1);
    }

    /// Start or stop. The song starts at [`Editor::from`]: where it was last stopped, or the
    /// entry picked in the sequence strip. [`Play::Beginning`] starts it from the top, even over
    /// a song already playing; otherwise whatever is playing stops, whichever was asked for.
    #[cfg(feature = "audio")]
    fn toggle(&mut self, play: Play) {
        if self.transport.is_playing() {
            if !self.block_only {
                if let Some(head) = self.transport.playhead() {
                    self.from = head.order;
                }
            }
            self.transport.stop();
            self.block_only = false;
            if play != Play::Beginning {
                self.idle();
                return;
            }
        }
        if play == Play::Beginning {
            self.from = 0;
        }
        self.route();
        self.load_take();
        let started = match play {
            Play::Block => self
                .transport
                .play_block(self.module.clone(), self.block as u16),
            Play::Song | Play::Beginning => self.transport.play(self.module.clone(), self.from),
        };
        match started {
            Ok(()) => {
                self.block_only = play == Play::Block;
                if self.transport.take_armed && !self.transport.is_recording() {
                    self.status = "the take records only a song played from its start: shift-space plays from there".into();
                }
            }
            Err(e) => self.status = format!("cannot play: {e}"),
        }
    }

    /// The song's play order as a strip of block numbers. The entry playing is marked, and kept
    /// in view while following; a click shows that block.
    fn sequence(&mut self, ui: &mut egui::Ui) {
        let order = rocktamed::replay::song_order(&self.module);
        #[cfg(feature = "audio")]
        let at = if self.block_only {
            None
        } else {
            self.transport.playhead().map(|h| h.order)
        };
        #[cfg(not(feature = "audio"))]
        let at: Option<usize> = None;
        let font = egui::FontId::monospace(CELL);
        let mut picked = None;
        ui.horizontal(|ui| {
            ui.label(if self.block_only {
                "sequence (playing one block)"
            } else {
                "sequence"
            });
            egui::ScrollArea::horizontal()
                .id_salt("sequence")
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for (i, &block) in order.iter().enumerate() {
                            let mut text =
                                egui::RichText::new(format!("{block:02}")).font(font.clone());
                            if at == Some(i) {
                                text = text
                                    .strong()
                                    .background_color(ui.visuals().warn_fg_color)
                                    .color(egui::Color32::BLACK);
                            }
                            let name = self
                                .module
                                .blocks
                                .get(block as usize)
                                .map_or("", |b| b.name.as_str());
                            let response =
                                ui.selectable_label(self.from == i, text)
                                    .on_hover_text(format!(
                                "position {i}: block {block:02} {name} — click to play from here"
                            ));
                            if at == Some(i) && self.follow && self.sequence_seen != at {
                                response.scroll_to_me(Some(egui::Align::Center));
                            }
                            if response.clicked() {
                                picked = Some((i, block as usize));
                            }
                        }
                    });
                });
        });
        self.sequence_seen = at;
        if let Some((position, block)) = picked {
            self.from = position;
            if block < self.module.blocks.len() {
                self.block = block;
                self.cursor = Cursor {
                    line: 0,
                    track: 0,
                    field: Field::Note,
                };
                self.follow = false;
            }
        }
    }

    /// The line playing in the block on screen, if that is the block being played.
    #[cfg(feature = "audio")]
    fn playing_line(&self) -> Option<usize> {
        let head = self.transport.playhead()?;
        (head.block == Some(self.block as u16)).then_some(head.line)
    }

    #[cfg(not(feature = "audio"))]
    fn playing_line(&self) -> Option<usize> {
        None
    }

    fn dims(&self) -> Option<(usize, usize)> {
        let block = self.module.blocks.get(self.block)?;
        Some((block.lines as usize, block.tracks as usize))
    }

    /// Move the cursor, clamped to the block. Sideways movement runs from track to track, because
    /// a tracker's columns are one long row of fields, not four columns per track.
    fn step_cursor(&mut self, dline: isize, dfield: isize) {
        let Some((lines, tracks)) = self.dims() else {
            return;
        };
        if dline != 0 {
            let line = self.cursor.line as isize + dline;
            self.cursor.line = line.clamp(0, lines as isize - 1) as usize;
        }
        if dfield != 0 {
            match self.cursor.field.shift(dfield) {
                Some(field) => self.cursor.field = field,
                None if dfield > 0 && self.cursor.track + 1 < tracks => {
                    self.cursor.track += 1;
                    self.cursor.field = Field::Note;
                }
                None if dfield < 0 && self.cursor.track > 0 => {
                    self.cursor.track -= 1;
                    self.cursor.field = Field::Data;
                }
                None => {}
            }
        }
        self.cursor.track = self.cursor.track.min(tracks.saturating_sub(1));
    }

    /// The module differs from the file it would be saved to.
    fn dirty(&self) -> bool {
        self.saved != Some(self.applied)
    }

    /// Add an empty block, as wide as the song, and put it at the end of the play order so it is
    /// reachable. A block nothing plays is a block the user cannot hear.
    fn add_block(&mut self) {
        let before = self.parts();
        let tracks = self.module.song.num_tracks.max(1);
        self.module.blocks.push(Block::new(tracks, 64));
        let at = (self.module.blocks.len() - 1) as u16;
        if let Some(sequence) = self.module.song.sequences.first_mut() {
            sequence.blocks.push(at);
        }
        self.block = at as usize;
        self.cursor = Cursor {
            line: 0,
            track: 0,
            field: Field::Note,
        };
        self.follow = false;
        self.record(before, None);
        self.status = format!("added block {at}");
    }

    /// Change how many lines the current block has. Shortening it drops the cells past the end;
    /// an undo brings them back.
    fn resize_block(&mut self, lines: u16) {
        let before = self.parts();
        let Some(block) = self.module.blocks.get_mut(self.block) else {
            return;
        };
        let lines = lines.clamp(1, 3200);
        if lines == block.lines {
            return;
        }
        block.lines = lines;
        block
            .notes
            .resize(block.tracks as usize * lines as usize, Note::default());
        block.events.retain(|e| e.line < lines as u32);
        self.cursor.line = self.cursor.line.min(lines as usize - 1);
        self.record(before, Some(format!("lines of block {}", self.block)));
    }

    /// Write into the cell under the cursor, recording what it held. Returns false when there is
    /// no such cell.
    fn edit(&mut self, f: impl FnOnce(&mut Note)) -> bool {
        let cursor = self.cursor;
        let at = self.block;
        let Some(block) = self.module.blocks.get_mut(at) else {
            return false;
        };
        let Some(before) = block.note(cursor.line, cursor.track) else {
            return false;
        };
        let mut after = before;
        f(&mut after);
        // A recorded velocity is the note's it was recorded with.
        let (line, track) = (cursor.line as u32, cursor.track as u16);
        let stale = |e: &rocktamed::mmd::Event| {
            (e.line, e.track) == (line, track) && e.is_velocity() && before.note != after.note
        };
        if block.events.iter().any(stale) {
            self.change_block(at, None, |block| {
                if let Some(note) = block.note_mut(cursor.line, cursor.track) {
                    *note = after;
                }
                block.events.retain(|e| !stale(e));
            });
            return true;
        }
        if let Some(note) = block.note_mut(cursor.line, cursor.track) {
            *note = after;
        }
        // Typing what is already there is not an edit, and should not cost an undo.
        if before == after {
            return true;
        }
        self.push(Change::Cell(Edit {
            block: at,
            line: cursor.line,
            track: cursor.track,
            before,
            after,
        }));
        true
    }

    /// Change block `at` as one undo step, merged into the last if that has the same `key`, as
    /// [`Editor::record`] does.
    fn change_block(&mut self, at: usize, key: Option<String>, f: impl FnOnce(&mut Block)) {
        let Some(block) = self.module.blocks.get_mut(at) else {
            return;
        };
        let before = block.clone();
        f(block);
        if *block == before {
            return;
        }
        let new = Box::new(block.clone());
        if key.is_some() && self.applied == self.history.len() && self.saved != Some(self.applied) {
            if let Some(Change::Block {
                at: last_at,
                after,
                key: last,
                ..
            }) = self.history.last_mut()
            {
                if (*last_at, &*last) == (at, &key) {
                    *after = new;
                    return;
                }
            }
        }
        self.push(Change::Block {
            at,
            before: Box::new(before),
            after: new,
            key,
        });
    }

    /// Put a block back to a recorded state, and show it.
    fn restore_block(&mut self, at: usize, to: Block) {
        if let Some(block) = self.module.blocks.get_mut(at) {
            *block = to;
        }
        self.block = at;
        self.follow = false;
    }

    fn push(&mut self, change: Change) {
        self.history.truncate(self.applied);
        // The saved point is now on a branch nothing can walk back to.
        if self.saved > Some(self.applied) {
            self.saved = None;
        }
        self.history.push(change);
        self.applied += 1;
    }

    fn parts(&self) -> Parts {
        Parts {
            song: self.module.song.clone(),
            blocks: self.module.blocks.clone(),
            instrument_ext: self.module.instrument_ext.clone(),
            instrument_names: self.module.instrument_names.clone(),
            name: self.module.name.clone(),
            annotation: self.module.annotation.clone(),
            dests: self.dests.clone(),
            tones: self.tones.clone(),
            colors: self.colors,
            track_names: self.track_names.clone(),
            licence: self.extras.licence.clone(),
        }
    }

    /// Record everything that changed since `before` as one undo step, if anything did. With a
    /// `key`, a step right after one of the same key merges into it — unless it was saved in
    /// between, when the saved point has to stay reachable.
    fn record(&mut self, before: Parts, key: Option<String>) {
        self.record_sample(before, key, None);
    }

    fn record_sample(&mut self, before: Parts, key: Option<String>, sample: Option<SampleChange>) {
        let after = self.parts();
        if after == before && sample.is_none() {
            return;
        }
        let merge = key.is_some()
            && sample.is_none()
            && self.applied == self.history.len()
            && self.saved != Some(self.applied);
        if merge {
            if let Some(Change::Module {
                after: last,
                key: last_key,
                sample: None,
                ..
            }) = self.history.last_mut()
            {
                if *last_key == key {
                    **last = after;
                    return;
                }
            }
        }
        self.push(Change::Module {
            before: Box::new(before),
            after: Box::new(after),
            sample: sample.map(Box::new),
            key,
        });
    }

    /// Put the module's parts back to a recorded state, and a sample slot with them.
    fn restore_parts(
        &mut self,
        parts: &Parts,
        sample: Option<(usize, Option<rocktamed::mmd::Sample>)>,
    ) {
        let parts = parts.clone();
        self.module.song = parts.song;
        self.module.blocks = parts.blocks;
        self.module.instrument_ext = parts.instrument_ext;
        self.module.instrument_names = parts.instrument_names;
        self.module.name = parts.name;
        self.module.annotation = parts.annotation;
        self.dests = parts.dests;
        self.tones = parts.tones;
        self.colors = parts.colors;
        self.track_names = parts.track_names;
        self.extras.licence = parts.licence;
        if let Some((slot, data)) = sample {
            let samples = &mut self.module.samples;
            if samples.len() <= slot {
                samples.resize(slot + 1, None);
            }
            samples[slot] = data;
        }
        self.block = self.block.min(self.module.blocks.len().saturating_sub(1));
        if let Some((lines, tracks)) = self.dims() {
            self.cursor.line = self.cursor.line.min(lines.saturating_sub(1));
            self.cursor.track = self.cursor.track.min(tracks.saturating_sub(1));
        }
        self.follow = false;
        self.retitle = Some(title(&self.module, &self.path));
        #[cfg(feature = "audio")]
        self.idle();
    }

    /// Put one cell back to a recorded value, and show it: an undo the user cannot see happen is
    /// indistinguishable from one that did not happen.
    fn revert(&mut self, edit: Edit, to: Note) {
        if let Some(cell) = self
            .module
            .blocks
            .get_mut(edit.block)
            .and_then(|b| b.note_mut(edit.line, edit.track))
        {
            *cell = to;
        }
        self.block = edit.block;
        self.cursor.line = edit.line;
        self.cursor.track = edit.track;
        self.follow = false;
    }

    fn undo(&mut self) {
        let Some(edit) = self
            .applied
            .checked_sub(1)
            .and_then(|i| self.history.get(i))
        else {
            self.status = "nothing to undo".into();
            return;
        };
        let change = edit.clone();
        self.applied -= 1;
        match change {
            Change::Cell(edit) => self.revert(edit, edit.before),
            Change::Block { at, before, .. } => self.restore_block(at, *before),
            Change::Module { before, sample, .. } => {
                self.restore_parts(&before, sample.map(|s| (s.0, s.1)))
            }
        }
    }

    fn redo(&mut self) {
        let Some(edit) = self.history.get(self.applied) else {
            self.status = "nothing to redo".into();
            return;
        };
        let change = edit.clone();
        self.applied += 1;
        match change {
            Change::Cell(edit) => self.revert(edit, edit.after),
            Change::Block { at, after, .. } => self.restore_block(at, *after),
            Change::Module { after, sample, .. } => {
                self.restore_parts(&after, sample.map(|s| (s.0, s.2)))
            }
        }
    }

    /// Read the settings from `path`, reconnect the MIDI input they name if it is there, and
    /// remember to `path` from now on.
    fn restore(&mut self, path: Option<std::path::PathBuf>) {
        if let Some(path) = &path {
            self.settings = settings::Settings::load(path);
        }
        self.settings_path = path;
        #[cfg(feature = "audio")]
        {
            self.transport
                .set_level(self.settings.output.unwrap_or(OUTPUT) as f32);
            self.transport.output = self.settings.audio_output.clone();
            self.transport.take_input = self.settings.take_input.clone();
            self.transport.monitor = self.settings.monitor;
            self.transport
                .dry
                .store(self.settings.dry, std::sync::atomic::Ordering::Relaxed);
            if self.transport.missing() {
                self.status =
                    "the audio output picked last time is not there: playing on the default".into();
            }
        }
        if !self.path.is_empty() {
            let path = self.path.clone();
            self.settings.opened(&path);
            self.remember();
        }
        #[cfg(feature = "plugins")]
        {
            self.plugins.found = self
                .plugin_cache()
                .and_then(|cache| std::fs::read_to_string(cache).ok())
                .map(|text| {
                    text.lines()
                        .filter_map(rocktamed::plugin::Found::parse)
                        .collect()
                })
                .unwrap_or_default();
        }
        #[cfg(feature = "midi-input")]
        if let Some(name) = self.settings.midi_input.clone() {
            if self.keyboard.ports().contains(&name) {
                match self.keyboard.connect(
                    &name,
                    std::sync::Arc::clone(&self.transport.live),
                    self.transport.clock(),
                ) {
                    Ok(()) => self.status = format!("MIDI in: {name}"),
                    Err(e) => self.status = format!("cannot open {name}: {e}"),
                }
                self.idle();
            }
        }
    }

    fn remember(&self) {
        if let Some(path) = &self.settings_path {
            if let Err(e) = self.settings.store(path) {
                eprintln!("cannot keep settings in {}: {e}", path.display());
            }
        }
    }

    /// Unsaved edits are only dropped on the second ask: false the first time.
    fn may_discard(&mut self, what: &str) -> bool {
        if self.unsaved() && !self.discard {
            self.discard = true;
            self.status = format!("unsaved edits: {what} again to discard them");
            return false;
        }
        self.discard = false;
        true
    }

    /// Edits the file does not have: the module's history, or a plugin's sound.
    fn unsaved(&self) -> bool {
        #[cfg(feature = "plugins")]
        {
            self.dirty() || self.plugins_changed()
        }
        #[cfg(not(feature = "plugins"))]
        {
            self.dirty()
        }
    }

    /// The window was asked to close: with edits not saved, stop it and ask first.
    fn close_requested(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.viewport().close_requested()) || self.quitting {
            return;
        }
        if self.unsaved() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.quit_ask = true;
            self.discard = false;
        }
    }

    /// The warning before closing with unsaved edits, and its three answers.
    fn quit_warning(&mut self, ctx: &egui::Context) {
        if !self.quit_ask {
            return;
        }
        let mut answer = None;
        egui::Modal::new(egui::Id::new("quit with unsaved edits")).show(ctx, |ui| {
            ui.heading("Unsaved edits");
            ui.label("This song has changes that are not saved.");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("save and quit").clicked() {
                    answer = Some(Quit::Save);
                }
                if ui.button("quit without saving").clicked() {
                    answer = Some(Quit::Discard);
                }
                if ui.button("cancel").clicked() {
                    answer = Some(Quit::Cancel);
                }
            });
        });
        if let Some(answer) = answer {
            self.answer_quit(ctx, answer);
        }
    }

    /// Act on the quit warning: save then close, close without saving, or stay.
    fn answer_quit(&mut self, ctx: &egui::Context, answer: Quit) {
        match answer {
            Quit::Save => {
                self.save();
                if !self.unsaved() {
                    self.close(ctx);
                }
            }
            Quit::Discard => self.close(ctx),
            Quit::Cancel => self.quit_ask = false,
        }
    }

    /// Let the window close, past the quit warning.
    fn close(&mut self, ctx: &egui::Context) {
        self.quitting = true;
        self.quit_ask = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Replace the module with the one at `path`, keeping the SoundFont, the MIDI input and the
    /// cursor settings.
    fn open(&mut self, path: &str) {
        if !self.may_discard("open") {
            return;
        }
        let song = match read_song(path) {
            Ok(song) => song,
            Err(e) => {
                self.status = format!("cannot open {path}: {e}");
                return;
            }
        };
        self.replace(song.module, path.to_string());
        self.settings.opened(path);
        self.remember();
        self.status = format!("opened {path}");
        self.adopt(song.extras, song.warnings);
    }

    /// Start a new, empty song. It has no file until it is first saved.
    fn new_song(&mut self) {
        if !self.may_discard("new") {
            return;
        }
        match Module::new_song() {
            Ok(module) => {
                self.replace(module, String::new());
                self.status = "new song".into();
            }
            Err(e) => self.status = format!("no new song: {e}"),
        }
    }

    fn replace(&mut self, module: Module, path: String) {
        #[cfg(feature = "audio")]
        self.transport.stop();
        self.retitle = Some(title(&module, &path));
        self.module = module;
        self.path = path;
        self.block = 0;
        self.from = 0;
        self.block_only = false;
        self.follow = true;
        self.cursor = Cursor {
            line: 0,
            track: 0,
            field: Field::Note,
        };
        self.history.clear();
        self.applied = 0;
        self.saved = Some(0);
        self.extras = Default::default();
        self.voices.clear();
        // Another song's plugins, even where it names the same ones: they have its sounds.
        #[cfg(feature = "plugins")]
        {
            self.plugins.window = None;
            self.plugins.loaded.clear();
            self.plugins.states.clear();
            self.plugins.failed.clear();
            self.plugins.loading = None;
        }
        self.load_sidecar();
        #[cfg(feature = "audio")]
        self.idle();
    }

    /// Read the song's sidecar: what its MIDI slots play through, and its track colours.
    fn load_sidecar(&mut self) {
        let sidecar = if self.path.is_empty() || songfile::is_rmed(&self.path) {
            sidecar::Sidecar::default()
        } else {
            sidecar::Sidecar::load(&self.path)
        };
        self.dests = sidecar.dests;
        self.tones = sidecar.tones;
        self.take_offset = sidecar.take_offset;
        self.colors = [None; 64];
        for (track, color) in sidecar.colors {
            self.colors[track] = Some(TRACK_COLORS[color as usize % TRACK_COLORS.len()].1);
        }
        self.track_names = sidecar.names;
        for (&track, name) in &self.module.track_names {
            if let Some(name) = rocktamed::rmed::short_name(name) {
                self.track_names.entry(track).or_insert(name);
            }
        }
    }

    fn key(&mut self, key: egui::Key, modifiers: egui::Modifiers) {
        use egui::Key;
        if modifiers.command {
            match key {
                Key::S => self.save(),
                Key::Z if modifiers.shift => self.redo(),
                Key::Z => self.undo(),
                Key::Y => self.redo(),
                _ => {}
            }
            // Nothing else takes a shortcut, and a bare letter must not fall through to the
            // piano: Cmd+Z is not a C.
            return;
        }
        match key {
            Key::ArrowUp => return self.step_cursor(-1, 0),
            Key::ArrowDown => return self.step_cursor(1, 0),
            Key::ArrowLeft => return self.step_cursor(0, -1),
            Key::ArrowRight => return self.step_cursor(0, 1),
            Key::PageUp => return self.step_cursor(-16, 0),
            Key::PageDown => return self.step_cursor(16, 0),
            Key::Home => self.cursor.line = 0,
            Key::End => {
                if let Some((lines, _)) = self.dims() {
                    self.cursor.line = lines - 1;
                }
            }
            Key::Tab if modifiers.shift => return self.step_cursor(0, -4),
            Key::Tab => return self.step_cursor(0, 4),
            Key::Backspace | Key::Delete => {
                let field = self.cursor.field;
                let (line, track) = (self.cursor.line, self.cursor.track);
                // A note deleted takes the events beside it along, and events alone go too.
                let beside = |e: &rocktamed::mmd::Event| {
                    (e.line as usize, e.track as usize) == (line, track)
                };
                let block = self.module.blocks.get(self.block);
                if field == Field::Note && block.is_some_and(|b| b.events.iter().any(beside)) {
                    self.change_block(self.block, None, |block| {
                        if let Some(note) = block.note_mut(line, track) {
                            (note.note, note.instrument) = (0, 0);
                        }
                        block.events.retain(|e| !beside(e));
                    });
                    return self.step_cursor(self.step as isize, 0);
                }
                self.edit(|note| match field {
                    // Clearing a note takes its instrument with it: an instrument number with no
                    // note is a thing MED allows but almost never what a delete meant.
                    Field::Note => {
                        note.note = 0;
                        note.instrument = 0;
                    }
                    Field::Instrument => note.instrument = 0,
                    Field::Command => note.command = 0,
                    Field::Data => note.data = 0,
                });
                return self.step_cursor(self.step as isize, 0);
            }
            _ => {}
        }

        if self.cursor.field == Field::Note {
            if let Some(digit) = digit(key) {
                // In the note column the number keys pick the octave, as every tracker does.
                self.octave = digit.min(5);
                return;
            }
            if let Some(semitone) = semitone(key) {
                let Some(note) = note_number(self.octave, semitone) else {
                    return;
                };
                let instrument = self.instrument;
                self.edit(|cell| {
                    cell.note = note;
                    cell.instrument = instrument;
                });
                self.step_cursor(self.step as isize, 0);
            }
            return;
        }

        if let Some(digit) = hex(key) {
            let field = self.cursor.field;
            self.edit(|note| {
                let cell = match field {
                    Field::Instrument => &mut note.instrument,
                    Field::Command => &mut note.command,
                    Field::Data => &mut note.data,
                    Field::Note => return,
                };
                *cell = shift_in(*cell, digit);
            });
            // The instrument last typed is the one new notes get, which is how a tracker behaves.
            if field == Field::Instrument {
                if let Some(note) = self
                    .module
                    .blocks
                    .get(self.block)
                    .and_then(|b| b.note(self.cursor.line, self.cursor.track))
                {
                    self.instrument = note.instrument;
                }
            }
        }
    }
}

/// The colours a track can be given: the eight muted ones the instrument window's boxes use too,
/// then sixteen hues bright, deep and pale, and eight greyed. Laid over the panel at [`TINT`], the
/// notes on them, drawn in the theme's strong text colour, keep their contrast in the dark theme and
/// the light one alike (checked in the tests, against WCAG's 4.5:1 for body text).
const TRACK_COLORS: [(&str, [u8; 3]); 64] = [
    ("slate", [92, 112, 150]),
    ("sage", [104, 140, 110]),
    ("ochre", [166, 140, 82]),
    ("clay", [168, 104, 92]),
    ("plum", [134, 104, 146]),
    ("teal", [82, 136, 142]),
    ("olive", [132, 136, 84]),
    ("rose", [164, 112, 128]),
    ("bright red", [232, 48, 48]),
    ("bright vermilion", [232, 117, 48]),
    ("bright orange", [232, 186, 48]),
    ("bright amber", [209, 232, 48]),
    ("bright yellow", [140, 232, 48]),
    ("bright lime", [71, 232, 48]),
    ("bright leaf", [48, 232, 94]),
    ("bright green", [48, 232, 163]),
    ("bright jade", [48, 232, 232]),
    ("bright cyan", [48, 163, 232]),
    ("bright azure", [48, 94, 232]),
    ("bright blue", [71, 48, 232]),
    ("bright indigo", [140, 48, 232]),
    ("bright violet", [209, 48, 232]),
    ("bright magenta", [232, 48, 186]),
    ("bright crimson", [232, 48, 117]),
    ("deep red", [125, 18, 18]),
    ("deep vermilion", [125, 58, 18]),
    ("deep orange", [125, 98, 18]),
    ("deep amber", [112, 125, 18]),
    ("deep yellow", [71, 125, 18]),
    ("deep lime", [31, 125, 18]),
    ("deep leaf", [18, 125, 45]),
    ("deep green", [18, 125, 85]),
    ("deep jade", [18, 125, 125]),
    ("deep cyan", [18, 85, 125]),
    ("deep azure", [18, 45, 125]),
    ("deep blue", [31, 18, 125]),
    ("deep indigo", [71, 18, 125]),
    ("deep violet", [112, 18, 125]),
    ("deep magenta", [125, 18, 98]),
    ("deep crimson", [125, 18, 58]),
    ("pale red", [240, 168, 168]),
    ("pale vermilion", [240, 195, 168]),
    ("pale orange", [240, 222, 168]),
    ("pale amber", [231, 240, 168]),
    ("pale yellow", [204, 240, 168]),
    ("pale lime", [177, 240, 168]),
    ("pale leaf", [168, 240, 186]),
    ("pale green", [168, 240, 213]),
    ("pale jade", [168, 240, 240]),
    ("pale cyan", [168, 213, 240]),
    ("pale azure", [168, 186, 240]),
    ("pale blue", [177, 168, 240]),
    ("pale indigo", [204, 168, 240]),
    ("pale violet", [231, 168, 240]),
    ("pale magenta", [240, 168, 222]),
    ("pale crimson", [240, 168, 195]),
    ("grey red", [179, 137, 137]),
    ("grey orange", [179, 169, 137]),
    ("grey yellow", [158, 179, 137]),
    ("grey leaf", [137, 179, 147]),
    ("grey jade", [137, 179, 179]),
    ("grey azure", [137, 147, 179]),
    ("grey indigo", [158, 137, 179]),
    ("grey magenta", [179, 137, 169]),
];

/// A colour as a song has it: red, green, blue.
type Rgb = [u8; 3];

/// How much of a track's colour goes over the panel behind it.
const TINT: f32 = 0.35;

/// A track colour laid over `under` at [`TINT`].
fn tint(under: egui::Color32, [r, g, b]: Rgb) -> egui::Color32 {
    let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * TINT).round() as u8;
    egui::Color32::from_rgb(mix(under.r(), r), mix(under.g(), g), mix(under.b(), b))
}

/// Everything the instrument window can change that the keyboard would play differently.
#[cfg(feature = "audio")]
type InstrumentState = (
    Vec<rocktamed::mmd::Instrument>,
    Vec<rocktamed::mmd::InstrumentExt>,
    std::collections::BTreeMap<usize, sidecar::Dest>,
    std::collections::BTreeMap<usize, sidecar::Tone>,
);

/// What a start asks for.
#[cfg(feature = "audio")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Play {
    /// The song, from where it stopped or the entry picked.
    Song,
    /// The song from its first entry.
    Beginning,
    /// The block on screen, looped.
    Block,
}

/// What the quit warning was answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Quit {
    Save,
    Discard,
    Cancel,
}

/// The tracks that play nothing: the muted ones, and when any track is soloed, every track that
/// is not.
fn silenced(mute: u64, solo: u64) -> u64 {
    mute | if solo != 0 { !solo } else { 0 }
}

/// Read a song of any format, told apart by what is in the file.
fn read_song(path: &str) -> Result<Song, String> {
    std::fs::read(path)
        .map_err(|e| e.to_string())
        .and_then(|raw| rocktamed::load::song(&raw))
}

/// The window title: the loaded file's name, then the song's own name when it has one.
fn title(module: &Module, path: &str) -> String {
    let file = Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned());
    match (
        file,
        module.name.as_deref().filter(|n| !n.trim().is_empty()),
    ) {
        (Some(file), Some(name)) => format!("rocktamed — {file} ({name})"),
        (Some(file), None) => format!("rocktamed — {file}"),
        (None, Some(name)) => format!("rocktamed — {name}"),
        (None, None) => "rocktamed".to_string(),
    }
}

/// Write a file without being able to lose the old one: the first save of a session keeps the
/// original beside it as `.bak`, and the new bytes land in a temporary file that is renamed over
/// the target, so an interrupted write cannot leave a half-written module behind.
fn write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let side = |suffix: &str| {
        let mut name = path.as_os_str().to_os_string();
        name.push(suffix);
        std::path::PathBuf::from(name)
    };
    let backup = side(".bak");
    if !backup.exists() && path.exists() {
        std::fs::copy(path, &backup).map_err(|e| format!("backup: {e}"))?;
    }
    let temporary = side(".new");
    std::fs::write(&temporary, bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&temporary, path).map_err(|e| e.to_string())
}

/// A hex digit typed into a two-digit field: the old low nibble becomes the high one.
///
/// Typing `0` then `C` gives `0x0C`, which is the only way a two-digit field can be filled with
/// one keystroke per digit and no cursor of its own.
fn shift_in(current: u8, digit: u8) -> u8 {
    current << 4 | digit
}

/// A single character a key stands for, or nothing for the keys that spell a word.
fn letter(key: egui::Key) -> Option<u8> {
    match key.name().as_bytes() {
        [c] => Some(*c),
        _ => None,
    }
}

/// `0`–`9` as a number, for the octave.
fn digit(key: egui::Key) -> Option<u8> {
    letter(key).filter(u8::is_ascii_digit).map(|c| c - b'0')
}

/// `0`–`9` and `A`–`F` as a nibble.
fn hex(key: egui::Key) -> Option<u8> {
    if let Some(d) = digit(key) {
        return Some(d);
    }
    letter(key)
        .filter(|c| (b'A'..=b'F').contains(c))
        .map(|c| c - b'A' + 10)
}

/// The piano keys a tracker puts under the fingers: `ZSXDCVGBHNJM` is a chromatic octave and
/// `QWERTYU` the white notes of the one above.
///
/// The upper row's black notes are the number keys on a real tracker, and they are left out here
/// because the number keys pick the octave instead, which is worth more than five extra notes.
fn semitone(key: egui::Key) -> Option<u8> {
    let c = letter(key)? as char;
    if let Some(at) = "ZSXDCVGBHNJM".find(c) {
        return Some(at as u8);
    }
    let at = "QWERTYU".find(c)?;
    Some(12 + [0u8, 2, 4, 5, 7, 9, 11][at])
}

/// Note numbers are 1-based and octave 1 starts at 1, matching the period tables.
fn note_number(octave: u8, semitone: u8) -> Option<u8> {
    let note = (octave as u16).checked_sub(1)? * 12 + semitone as u16 + 1;
    (note <= TOP_NOTE as u16).then_some(note as u8)
}

/// A note as a tracker shows it: `C-3`, `01`, `0C`, `40`, or dashes where a field is empty.
fn cells(note: Note) -> [String; 4] {
    const NAMES: [&str; 12] = [
        "C-", "C#", "D-", "D#", "E-", "F-", "F#", "G-", "G#", "A-", "A#", "B-",
    ];
    let pitch = if note.note == 0 {
        "---".to_string()
    } else {
        let n = note.note as usize - 1;
        format!("{}{}", NAMES[n % 12], n / 12 + 1)
    };
    let instrument = if note.instrument == 0 {
        "--".into()
    } else {
        format!("{:02X}", note.instrument)
    };
    let (command, data) = if note.command == 0 && note.data == 0 {
        ("--".into(), "--".into())
    } else {
        (
            format!("{:02X}", note.command),
            format!("{:02X}", note.data),
        )
    };
    [pitch, instrument, command, data]
}

/// Draw the pattern.
///
/// Only the rows the viewport can show are built: a 128-line block on sixteen tracks is two
/// thousand cells, and formatting all of them every frame does not hold 60 fps. `show_rows` keeps
/// the per-frame cost proportional to the window rather than to the block.
/// A track's colour as a swatch, which opens the palette to pick another from: [`TRACK_COLORS`],
/// eight to a row, under the panel's own background, which every track starts with.
fn color_picker(ui: &mut egui::Ui, slot: &mut Option<Rgb>) {
    let swatch = |ui: &egui::Ui, color: Option<Rgb>, size: egui::Vec2| {
        let fill = color.map_or(ui.visuals().panel_fill, |[r, g, b]| {
            egui::Color32::from_rgb(r, g, b)
        });
        egui::Button::new("")
            .fill(fill)
            .stroke(egui::Stroke::new(1.0, ui.visuals().weak_text_color()))
            .min_size(size)
    };
    let current = swatch(ui, *slot, egui::vec2(16.0, 12.0));
    egui::containers::menu::MenuButton::from_button(current)
        .ui(ui, |ui| {
            let fill = ui.visuals().panel_fill;
            let default = egui::Button::new("default")
                .fill(fill)
                .min_size(egui::vec2(188.0, 16.0));
            if ui.add(default).clicked() {
                *slot = None;
                ui.close();
            }
            egui::Grid::new("track colors")
                .spacing([4.0, 4.0])
                .min_col_width(20.0)
                .show(ui, |ui| {
                    for (i, (name, color)) in TRACK_COLORS.iter().enumerate() {
                        let button = swatch(ui, Some(*color), egui::vec2(20.0, 16.0));
                        if ui.add(button).on_hover_text(*name).clicked() {
                            *slot = Some(*color);
                            ui.close();
                        }
                        if i % 8 == 7 {
                            ui.end_row();
                        }
                    }
                });
        })
        .0
        .on_hover_text("this track's colour");
}

/// A track's name, to type over. One without a name shows its number instead, which is never kept.
fn name_field(
    ui: &mut egui::Ui,
    track: usize,
    width: f32,
    names: &mut std::collections::BTreeMap<usize, String>,
) -> egui::Response {
    let mut name = names.get(&track).cloned().unwrap_or_default();
    let field = egui::TextEdit::singleline(&mut name)
        .id_salt(("track name", track))
        .hint_text(format!("Track #{track}"))
        .char_limit(rocktamed::rmed::NAME)
        .background_color(egui::Color32::TRANSPARENT)
        .desired_width(width);
    let response = ui.add(field);
    if response.changed() {
        name.retain(|c| !c.is_control());
        if name.is_empty() {
            names.remove(&track);
        } else {
            names.insert(track, name);
        }
    }
    if response.has_focus() {
        return response;
    }
    // A name longer than its track is wide can be read here.
    match names.get(&track) {
        Some(name) => response.on_hover_text(name),
        None => response.on_hover_text("this track's name"),
    }
}

/// The events beside a cell, in words, for the tracker to show; `None` when there are none.
fn describe(events: &[rocktamed::mmd::Event], track: usize) -> Option<String> {
    let mut kinds: Vec<(String, usize)> = Vec::new();
    for event in events.iter().filter(|e| e.track as usize == track) {
        let [_, _, high, low] = event.words[0].to_be_bytes();
        let kind = match event.opcode() {
            Some(0x0 | 0x1) => format!("note controller {low}"),
            Some(0x2 | 0x4) => format!("parameter {high}:{low}"),
            Some(0x3 | 0x5) => format!("assignable parameter {high}:{low}"),
            Some(0x6) => "note bend".into(),
            Some(0x8) => "release".into(),
            Some(0x9) => format!(
                "velocity {:.1}",
                (event.words[1] >> 16) as f32 / 65535.0 * 127.0
            ),
            Some(0xA) => "note pressure".into(),
            Some(0xB) => format!("controller {high}"),
            Some(0xD) => "pressure".into(),
            Some(0xE) => "bend".into(),
            Some(0xF) => "note management".into(),
            _ => "unknown message".into(),
        };
        match kinds.iter_mut().find(|(k, _)| *k == kind) {
            Some((_, count)) => *count += 1,
            None => kinds.push((kind, 1)),
        }
    }
    let words = kinds.into_iter().map(|(kind, count)| match count {
        1 => kind,
        _ => format!("{kind} ×{count}"),
    });
    let words: Vec<String> = words.collect();
    (!words.is_empty()).then(|| format!("MIDI 2.0: {}", words.join(", ")))
}

/// The block as a grid of cells, under a row of track heads with a mute and a solo switch each.
/// The heads stay put while the lines scroll under them, and move sideways with them: both rows
/// are laid out in columns of the same fixed width. Gives the cell clicked, and whether it was the
/// dot of its events.
fn grid(
    ui: &mut egui::Ui,
    block: &Block,
    playing: Option<usize>,
    follow: bool,
    cursor: Cursor,
    (mute, solo): &mut (u64, u64),
    (colors, names): (
        &mut [Option<Rgb>; 64],
        &mut std::collections::BTreeMap<usize, String>,
    ),
) -> Option<(Cursor, bool)> {
    let font = egui::FontId::monospace(CELL);
    let row_height = ui.text_style_height(&egui::TextStyle::Monospace) + 1.0;
    let rows = block.lines as usize;
    let mut clicked = None;
    // A line number is two characters; a cell is nine (`C-3 01 0C 40`) with three gaps of four.
    let char_width = ui.ctx().fonts_mut(|f| f.glyph_width(&font, '0'));
    let number_width = char_width * 2.0;
    let track_width = (char_width * 9.0 + 12.0).max(124.0);
    let panel = ui.visuals().panel_fill;
    // As the frame began: a colour picked in this frame shows from the next.
    let shown = *colors;
    let color_of = |track: usize| shown.get(track).copied().flatten().map(|c| tint(panel, c));
    // A track's colour is painted behind its cells once they are laid out, into a place kept for
    // it before them, so the text stays on top.
    let paint = |ui: &egui::Ui, at: egui::layers::ShapeIdx, rect: egui::Rect, color| {
        if let Some(color) = color {
            ui.painter().set(
                at,
                egui::Shape::rect_filled(rect.expand2(egui::vec2(4.0, 0.5)), 0.0, color),
            );
        }
    };
    let tracks = block.tracks as usize;

    egui::ScrollArea::horizontal()
        .id_salt("tracks")
        .show(ui, |ui| {
            ui.vertical(|ui| {
                egui::Grid::new("track heads")
                    .spacing([10.0, 1.0])
                    .show(ui, |ui| {
                        ui.allocate_exact_size(egui::vec2(number_width, 1.0), egui::Sense::hover());
                        for (track, slot) in colors.iter_mut().enumerate().take(tracks) {
                            let bit = 1u64 << track;
                            let at = ui.painter().add(egui::Shape::Noop);
                            let color = color_of(track);
                            let rect = ui
                                .horizontal(|ui| {
                                    ui.set_min_width(track_width);
                                    ui.spacing_mut().item_spacing.x = 4.0;
                                    ui.label(
                                        egui::RichText::new(format!("{track:02}"))
                                            .font(font.clone()),
                                    );
                                    let muted = *mute & bit != 0;
                                    let mut m = egui::RichText::new("M").font(font.clone());
                                    if muted {
                                        m = m.color(egui::Color32::from_rgb(230, 80, 80)).strong();
                                    }
                                    if ui
                                        .selectable_label(muted, m)
                                        .on_hover_text("mute: this track plays nothing")
                                        .clicked()
                                    {
                                        *mute ^= bit;
                                    }
                                    let soloed = *solo & bit != 0;
                                    let mut s = egui::RichText::new("S").font(font.clone());
                                    if soloed {
                                        s = s.color(egui::Color32::from_rgb(230, 200, 60)).strong();
                                    }
                                    if ui
                                        .selectable_label(soloed, s)
                                        .on_hover_text("solo: only soloed tracks play")
                                        .clicked()
                                    {
                                        *solo ^= bit;
                                    }
                                    color_picker(ui, slot);
                                })
                                .response
                                .rect;
                            paint(ui, at, rect, color);
                        }
                        ui.end_row();
                        ui.allocate_exact_size(egui::vec2(number_width, 1.0), egui::Sense::hover());
                        for track in 0..tracks {
                            let at = ui.painter().add(egui::Shape::Noop);
                            let rect = name_field(ui, track, track_width, names).rect;
                            paint(ui, at, rect, color_of(track));
                        }
                        ui.end_row();
                    });
                let quiet = silenced(*mute, *solo);

                let mut area = egui::ScrollArea::vertical().id_salt("lines");
                if follow {
                    if let Some(line) = playing {
                        // Keep the playing line a third of the way down rather than pinned to an
                        // edge, so what is coming next is visible.
                        let offset =
                            (line as f32 * row_height - ui.available_height() / 3.0).max(0.0);
                        area = area.vertical_scroll_offset(offset);
                    }
                }

                area.show_rows(ui, row_height, rows, |ui, range| {
                    egui::Grid::new("pattern")
                        .spacing([10.0, 1.0])
                        .striped(true)
                        .show(ui, |ui| {
                            for line in range {
                                let selected = playing == Some(line);
                                let mut number =
                                    egui::RichText::new(format!("{line:02X}")).font(font.clone());
                                // Trackers mark every fourth line; it is the only way to read
                                // timing at a glance.
                                if line % 4 == 0 {
                                    number = number.strong();
                                }
                                if selected {
                                    number =
                                        number.background_color(ui.visuals().selection.bg_fill);
                                }
                                ui.horizontal(|ui| {
                                    ui.set_min_width(number_width);
                                    ui.label(number);
                                });

                                let events = &block.events[block.events_of(line)];
                                for track in 0..tracks {
                                    let note = block.note(line, track).unwrap_or_default();
                                    let fields = cells(note);
                                    let silent = track < 64 && quiet >> track & 1 != 0;
                                    let at = ui.painter().add(egui::Shape::Noop);
                                    let rect = ui
                                        .horizontal(|ui| {
                                            ui.set_min_width(track_width);
                                            ui.spacing_mut().item_spacing.x = 4.0;
                                            for (field, text) in Field::ALL.iter().zip(fields) {
                                                let here = cursor.line == line
                                                    && cursor.track == track
                                                    && cursor.field == *field;
                                                let mut rich =
                                                    egui::RichText::new(text).font(font.clone());
                                                // The theme's plain text is too dim for a tint:
                                                // a coloured track's notes take the strong one.
                                                if color_of(track).is_some() {
                                                    rich = rich
                                                        .color(ui.visuals().strong_text_color());
                                                }
                                                if note.is_empty() || silent {
                                                    rich = rich.weak();
                                                }
                                                if here {
                                                    rich = rich
                                                        .background_color(
                                                            ui.visuals().warn_fg_color,
                                                        )
                                                        .color(egui::Color32::BLACK);
                                                } else if selected {
                                                    rich = rich.background_color(
                                                        ui.visuals().selection.bg_fill,
                                                    );
                                                }
                                                if ui
                                                    .add(
                                                        egui::Label::new(rich)
                                                            .sense(egui::Sense::click()),
                                                    )
                                                    .clicked()
                                                {
                                                    let field = *field;
                                                    let at = Cursor { line, track, field };
                                                    clicked = Some((at, false));
                                                }
                                            }
                                        })
                                        .response
                                        .rect;
                                    paint(ui, at, rect, color_of(track));
                                    if let Some(text) = describe(events, track) {
                                        let mark = egui::Rect::from_center_size(
                                            rect.right_center() - egui::vec2(3.0, 0.0),
                                            egui::vec2(8.0, row_height),
                                        );
                                        ui.painter().circle_filled(
                                            mark.center(),
                                            2.5,
                                            ui.visuals().hyperlink_color,
                                        );
                                        let id = ui.id().with(("events", line, track));
                                        let field = Field::Note;
                                        if ui
                                            .interact(mark, id, egui::Sense::click())
                                            .on_hover_text(text)
                                            .clicked()
                                        {
                                            clicked = Some((Cursor { line, track, field }, true));
                                        }
                                    }
                                }
                                ui.end_row();
                            }
                        });
                });
            });
        });
    clicked
}

impl eframe::App for Editor {
    fn ui(&mut self, root: &mut egui::Ui, _: &mut eframe::Frame) {
        self.draw(root);
    }
}

impl Editor {
    /// F12 asks for a picture of the window as this frame draws it, whatever has the keyboard; it
    /// comes back as an event a frame or so later, and is written then.
    fn take_picture(&mut self, ctx: &egui::Context) {
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F12)) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
        }
        let taken = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(std::sync::Arc::clone(image)),
                _ => None,
            })
        });
        let Some(image) = taken else { return };
        let song = Path::new(&self.path)
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .or_else(|| self.module.name.clone())
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| "untitled".into());
        self.status = match picture::dir()
            .ok_or_else(|| "no home folder".to_string())
            .and_then(|dir| picture::save(&dir, &song, &image))
        {
            Ok(path) => format!("picture: {}", path.display()),
            Err(e) => format!("cannot keep the picture: {e}"),
        };
    }

    /// The whole window, apart from eframe, so a test can draw it into a picture.
    fn draw(&mut self, root: &mut egui::Ui) {
        self.take_picture(root.ctx());
        self.close_requested(root.ctx());
        self.quit_warning(root.ctx());
        // Take the keys before any widget claims them: the grid is the focus of this window, and
        // nothing else in it wants a bare keypress.
        let typing = root.ctx().egui_wants_keyboard_input();
        // Space starts and stops the song, ⇧-space starts it from the top, and ⇧⌘-space plays the
        // block (⌘-space alone is Spotlight's on a Mac). Taken before any widget sees it, or a
        // button keeping focus after a click would press itself as well.
        #[cfg(feature = "audio")]
        if !typing {
            use egui::{Key, Modifiers};
            let play = root.ctx().input_mut(|i| {
                // Most specific first: a bare-space match ignores an extra ⌥ or ⇧.
                if i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Space) {
                    Some(Play::Block)
                } else if i.consume_key(Modifiers::SHIFT, Key::Space) {
                    Some(Play::Beginning)
                } else if i.consume_key(Modifiers::NONE, Key::Space) {
                    Some(Play::Song)
                } else {
                    None
                }
            });
            if let Some(play) = play {
                self.toggle(play);
            }
        }
        let keys: Vec<_> = root.ctx().input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Key {
                        key,
                        pressed,
                        repeat: false,
                        modifiers,
                        ..
                    } => Some((*key, *pressed, *modifiers)),
                    _ => None,
                })
                .collect()
        });
        for (key, pressed, modifiers) in keys {
            match key {
                egui::Key::F1 if pressed => self.show(instruments::Screen::Tracker),
                egui::Key::F2 if pressed => self.show(instruments::Screen::Instruments),
                // On the instrument window the piano rows play rather than enter notes, and a
                // name being typed keeps its letters.
                _ if self.window.screen == instruments::Screen::Instruments => {
                    if modifiers.command {
                        if pressed {
                            self.key(key, modifiers);
                        }
                    } else if !typing || !pressed {
                        self.piano_key(key, pressed);
                    }
                }
                _ if pressed => self.key(key, modifiers),
                _ => {}
            }
        }
        #[cfg(feature = "midi-input")]
        {
            let heard = self.keyboard.heard();
            if self.record {
                self.record_heard(heard);
            }
        }
        #[cfg(feature = "plugins")]
        self.poll_plugins(root.ctx());
        if let Some(title) = self.retitle.take() {
            root.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Title(title));
        }
        // What a key on the MIDI keyboard plays, read by its thread when the key goes down.
        #[cfg(feature = "audio")]
        {
            use std::sync::atomic::Ordering::Relaxed;
            if let Some(take) = self.transport.recorded.take() {
                self.keep_take(take);
            }
            let live = &self.transport.live;
            live.slot.store(self.instrument, Relaxed);
            self.transport
                .silenced
                .store(silenced(self.mute, self.solo), Relaxed);
        }

        let mut add = false;
        let tracker = self.window.screen == instruments::Screen::Tracker;
        if tracker {
            egui::Panel::left("song")
                .default_size(260.0)
                .show(root, |ui| {
                    ui.heading("Song");
                    let mut name = self.module.name.clone().unwrap_or_default();
                    let edited = ui
                        .add(
                            egui::TextEdit::singleline(&mut name)
                                .hint_text("song name")
                                .desired_width(f32::INFINITY),
                        )
                        .changed();
                    if edited {
                        let before = self.parts();
                        self.module.name = (!name.is_empty()).then_some(name);
                        self.record(before, Some("song name".into()));
                        self.retitle = Some(title(&self.module, &self.path));
                    }
                    let song = &self.module.song;
                    ui.label(format!("{:?}", self.module.format));
                    ui.label(if self.path.is_empty() {
                        "not saved yet"
                    } else {
                        &self.path
                    });
                    ui.label(format!(
                        "tempo {} / {} ticks",
                        song.default_tempo, song.tempo2
                    ));
                    ui.label(format!(
                        "{} tracks, master volume {}",
                        song.num_tracks, song.master_volume
                    ));
                    ui.label(format!(
                        "{} blocks, {} sequences, {} sections",
                        self.module.blocks.len(),
                        song.sequences.len(),
                        song.sections.len()
                    ));

                    ui.collapsing("Play sequences", |ui| {
                        for i in 0..self.module.song.sequences.len() {
                            let mut name = self.module.song.sequences[i].name.clone();
                            let changed = ui
                                .add(
                                    egui::TextEdit::singleline(&mut name)
                                        .hint_text(format!("Sequence #{i}"))
                                        .char_limit(rocktamed::rmed::NAME)
                                        .desired_width(f32::INFINITY),
                                )
                                .changed();
                            if changed {
                                let before = self.parts();
                                self.module.song.sequences[i].name = name;
                                self.record(before, Some(format!("sequence name {i}")));
                            }
                        }
                    });
                    ui.collapsing("Annotation", |ui| {
                        let mut text = self.module.annotation.clone().unwrap_or_default();
                        let changed = ui
                            .add(
                                egui::TextEdit::multiline(&mut text)
                                    .hint_text("notes about the song")
                                    .desired_rows(4)
                                    .desired_width(f32::INFINITY),
                            )
                            .changed();
                        if changed {
                            let before = self.parts();
                            self.module.annotation = (!text.is_empty()).then_some(text);
                            self.record(before, Some("annotation".into()));
                        }
                    });

                    self.licence(ui);

                    ui.separator();
                    ui.heading("Blocks");
                    egui::ScrollArea::vertical()
                        .max_height(220.0)
                        .id_salt("blocks")
                        .show(ui, |ui| {
                            for (i, block) in self.module.blocks.iter().enumerate() {
                                let label = if block.name.is_empty() {
                                    format!("{i:02} — {}x{}", block.tracks, block.lines)
                                } else {
                                    format!("{i:02} — {}", block.name)
                                };
                                if ui.selectable_label(self.block == i, label).clicked() {
                                    self.block = i;
                                    self.cursor = Cursor {
                                        line: 0,
                                        track: 0,
                                        field: Field::Note,
                                    };
                                    // Picking a block by hand means the user wants to look at it,
                                    // not to be dragged back to whatever is playing.
                                    self.follow = false;
                                }
                            }
                        });

                    add = ui.button("add block").clicked();
                });
        }

        if add {
            self.add_block();
        }

        #[cfg(feature = "audio")]
        {
            if let Some(head) = self.transport.playhead() {
                if self.follow {
                    if let Some(block) = head.block {
                        self.block = block as usize;
                    }
                }
                // Only ask for frames while something is moving.
                root.ctx().request_repaint_after(FRAME);
                let _ = head;
            }
        }

        egui::Panel::top("transport").show(root, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (screen, name, key) in [
                    (instruments::Screen::Tracker, "tracker", "F1"),
                    (instruments::Screen::Instruments, "instruments", "F2"),
                ] {
                    if ui
                        .selectable_label(self.window.screen == screen, name)
                        .on_hover_text(key)
                        .clicked()
                    {
                        self.show(screen);
                    }
                }
                ui.separator();
                #[cfg(feature = "audio")]
                {
                    let playing = self.transport.is_playing();
                    if ui
                        .button(if playing { "■ stop" } else { "▶ play" })
                        .on_hover_text(
                            "the song, from where it stopped or the entry picked in the \
                             sequence (space; shift-space from the beginning)",
                        )
                        .clicked()
                    {
                        self.toggle(Play::Song);
                    }
                    if !playing
                        && ui
                            .button("▶ block")
                            .on_hover_text("the block on screen, over and over (⇧⌘-space)")
                            .clicked()
                    {
                        self.toggle(Play::Block);
                    }
                    ui.checkbox(&mut self.follow, "follow");
                    let mut echo = !self.settings.dry;
                    if ui
                        .toggle_value(&mut echo, "echo")
                        .on_hover_text(
                            "the echo a mixing-mode song asks for in its header, as the original \
                             plays it; off plays every song without. The song is not changed.",
                        )
                        .changed()
                    {
                        self.settings.dry = !echo;
                        self.remember();
                        self.transport
                            .dry
                            .store(!echo, std::sync::atomic::Ordering::Relaxed);
                    }
                    self.output_picker(ui);
                    self.take_menu(ui);
                    let mut db = self.settings.output.unwrap_or(OUTPUT);
                    if ui
                        .add(
                            egui::DragValue::new(&mut db)
                                .range(-24..=24)
                                .prefix("level ")
                                .suffix(" dB"),
                        )
                        .on_hover_text(
                            "how loud the editor plays: the original's level is 0 dB, about \
                             10 dB under what a Mac plays music at; peaks past full scale are \
                             rounded off. Renders keep the original's level.",
                        )
                        .changed()
                    {
                        self.settings.output = (db != OUTPUT).then_some(db);
                        self.remember();
                        self.transport.set_level(db as f32);
                    }
                    #[cfg(feature = "midi-input")]
                    {
                        self.midi_picker(ui);
                        ui.checkbox(&mut self.record, "rec")
                            .on_hover_text("enter the keys played into the block at the cursor");
                    }
                    if let Some(head) = self.transport.playhead() {
                        ui.label(format!(
                            "order {:02} block {:?} line {:02X} tick {}",
                            head.order, head.block, head.line, head.tick
                        ));
                    }
                }
                #[cfg(not(feature = "audio"))]
                ui.label("built without audio: rebuild with --features gui,audio to play");

                ui.separator();
                ui.label(format!("octave {}", self.octave));
                ui.label(format!("instrument {:02X}", self.instrument));
                ui.add(
                    egui::DragValue::new(&mut self.step)
                        .range(0..=16)
                        .prefix("step "),
                );
                if ui.button("new").clicked() {
                    self.new_song();
                }
                if ui.button("open…").clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter(
                            "Songs",
                            &[
                                "rmed", "med", "mmd0", "mmd1", "mmd2", "mmd3", "mod", "RMED",
                                "MED", "MOD",
                            ],
                        )
                        .add_filter("any file", &["*"])
                        .pick_file()
                    {
                        self.open(&path.to_string_lossy());
                    }
                }
                let mut recent = None;
                // Greyed out as a plain button: a disabled group is laid out in the space left on
                // the row, and where that is too narrow it opens a gap in the toolbar.
                if self.settings.recent.is_empty() {
                    ui.add_enabled(false, egui::Button::new("recent"));
                } else {
                    ui.menu_button("recent", |ui| {
                        for path in &self.settings.recent {
                            let name = Path::new(path)
                                .file_name()
                                .map_or(path.clone(), |n| n.to_string_lossy().into_owned());
                            if ui.button(name).on_hover_text(path).clicked() {
                                recent = Some(path.clone());
                                ui.close();
                            }
                        }
                    });
                }
                if let Some(path) = recent {
                    self.open(&path);
                }
                if ui.button("save").clicked() {
                    self.save();
                }
                if ui.button("save as…").clicked() {
                    self.save_as();
                }
                if ui
                    .add_enabled(self.applied > 0, egui::Button::new("undo"))
                    .clicked()
                {
                    self.undo();
                }
                if ui
                    .add_enabled(self.applied < self.history.len(), egui::Button::new("redo"))
                    .clicked()
                {
                    self.redo();
                }
                if self.dirty() {
                    ui.label(egui::RichText::new("edited").color(ui.visuals().warn_fg_color));
                }
                if !self.status.is_empty() {
                    ui.separator();
                    ui.label(&self.status);
                }
            });
        });

        if !tracker {
            egui::Panel::left("instrument slots")
                .default_size(260.0)
                .show(root, |ui| self.instrument_list(ui));
            egui::Panel::bottom("keyboard").show(root, |ui| self.virtual_keyboard(ui));
            egui::CentralPanel::default_margins().show(root, |ui| {
                #[cfg(feature = "audio")]
                let before = self.instrument_state();
                self.instrument_window(ui);
                // The keyboard plays a copy of the module; give it the new settings — once the
                // mouse is let go, so dragging a slider or a loop end does not reopen the stream
                // on every frame of the drag.
                #[cfg(feature = "audio")]
                {
                    if self.instrument_state() != before {
                        self.window.restart = true;
                        // Heard while dragging, not only once the mouse is let go: a synth that
                        // exists takes its new gain, patch and tone through its lock now.
                        self.route();
                    }
                    let held = ui.ctx().input(|i| i.pointer.any_down());
                    if self.window.restart && !held {
                        self.window.restart = false;
                        self.idle();
                    }
                }
            });
            return;
        }

        egui::Panel::top("sequence").show(root, |ui| self.sequence(ui));

        let mut resize = None;
        let mut rename = None;
        let mut marks = (self.mute, self.solo);
        let mut colors = self.colors;
        let mut names = self.track_names.clone();
        egui::CentralPanel::default_margins().show(root, |ui| {
            let Some(block) = self.module.blocks.get(self.block) else {
                ui.label("this module has no blocks");
                return;
            };
            let (tracks, mut lines) = (block.tracks, block.lines);
            let mut name = block.name.clone();
            ui.horizontal(|ui| {
                ui.heading(format!("Block {:02}", self.block));
                if ui
                    .add(
                        egui::TextEdit::singleline(&mut name)
                            .hint_text(format!("Block #{}", self.block))
                            .char_limit(rocktamed::rmed::NAME)
                            .desired_width(160.0),
                    )
                    .changed()
                {
                    name.retain(|c| !c.is_control());
                    rename = Some(name.clone());
                }
                ui.label(format!("{tracks} tracks ×"));
                if ui
                    .add(
                        egui::DragValue::new(&mut lines)
                            .range(1..=3200)
                            .suffix(" lines"),
                    )
                    .changed()
                {
                    resize = Some(lines);
                }
                if ui
                    .add_enabled(marks != (0, 0), egui::Button::new("reset M/S"))
                    .on_hover_text("unmute and unsolo every track")
                    .clicked()
                {
                    marks = (0, 0);
                }
                ui.toggle_value(&mut self.events_open, "events")
                    .on_hover_text("the MIDI 2.0 events of the cell at the cursor");
            });
            ui.separator();
            let playing = self.playing_line();
            let cursor = self.cursor;
            let clicked = grid(
                ui,
                block,
                playing,
                self.follow && playing.is_some(),
                cursor,
                &mut marks,
                (&mut colors, &mut names),
            );
            if let Some((cursor, events)) = clicked {
                self.cursor = cursor;
                self.events_open |= events;
            }
        });
        self.events_window(root.ctx());
        (self.mute, self.solo) = marks;
        if (&colors, &names) != (&self.colors, &self.track_names) {
            let before = self.parts();
            let named = (0..64).find(|t| names.get(t) != self.track_names.get(t));
            (self.colors, self.track_names) = (colors, names);
            self.record(before, named.map(|t| format!("track name {t}")));
        }
        if let Some(lines) = resize {
            self.resize_block(lines);
        }
        if let Some(name) = rename {
            let before = self.parts();
            if let Some(block) = self.module.blocks.get_mut(self.block) {
                block.name = name;
            }
            self.record(before, Some(format!("block name {}", self.block)));
        }
    }
}

#[cfg(feature = "sf2")]
fn label(p: &rocktamed::sf2::Preset) -> String {
    format!("{:03}:{:03} {}", p.bank, p.program, p.name)
}

fn kind(sample: &rocktamed::mmd::Sample) -> &'static str {
    use rocktamed::mmd::SampleData::*;
    match sample.data {
        Pcm8(_) => "8-bit",
        Pcm16(_) => "16-bit",
        MultiOctave { .. } => "multi-octave",
        Synth(_) => "synth",
        Hybrid(_) => "hybrid",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn module(blocks: Vec<Block>) -> Module {
        let mut module = Module::empty(rocktamed::mmd::Format::Mmd1);
        module.blocks = blocks;
        module
    }

    fn editor() -> Editor {
        Editor::new(module(vec![Block::new(4, 16)]), "test".into())
    }

    fn cell(editor: &Editor, line: usize, track: usize) -> Note {
        editor.module.blocks[editor.block]
            .note(line, track)
            .unwrap()
    }

    #[cfg(feature = "plugins")]
    #[test]
    fn each_plugin_slot_wants_its_own_plugin() {
        let mut editor = editor();
        let vst3 = |path: &str| sidecar::Dest::Plugin(sidecar::Which::at(path));
        editor.dests.insert(1, vst3("/a.vst3"));
        editor.dests.insert(2, vst3("/a.vst3"));
        editor.dests.insert(3, vst3(""));
        assert_eq!(
            editor.plugins_wanted(),
            [1, 2].map(|slot| (slot, sidecar::Which::at("/a.vst3"))),
            "two slots, two instances; a slot naming none, with none picked, plays nothing"
        );
        editor.settings.plugin = Some(sidecar::Which::at("/b.vst3"));
        assert_eq!(
            editor.plugins_wanted().last(),
            Some(&(3, sidecar::Which::at("/b.vst3"))),
            "an old sidecar's bare slot plays the plugin picked last"
        );
    }

    #[test]
    fn title_names_the_loaded_file() {
        let mut song = module(vec![]);
        song.name = Some("unnamed".into());
        assert_eq!(
            title(&song, "/songs/tune.med"),
            "rocktamed — tune.med (unnamed)"
        );
        song.name = None;
        assert_eq!(title(&song, "/songs/tune.med"), "rocktamed — tune.med");
        assert_eq!(title(&song, ""), "rocktamed");
    }

    #[test]
    fn empty_fields_show_as_dashes() {
        let [pitch, instrument, command, data] = cells(Note::default());
        assert_eq!(
            (
                pitch.as_str(),
                instrument.as_str(),
                command.as_str(),
                data.as_str()
            ),
            ("---", "--", "--", "--")
        );
    }

    /// Note 1 is C-1, and an octave later is C-2: the same numbering the period tables use, where
    /// index 0 of a table is C-1 (docs/src/re/11-period-tables.md).
    #[test]
    fn note_names_start_at_c1() {
        let name = |note| {
            cells(Note {
                note,
                ..Note::default()
            })[0]
                .clone()
        };
        assert_eq!(name(1), "C-1");
        assert_eq!(name(2), "C#1");
        assert_eq!(name(12), "B-1");
        assert_eq!(name(13), "C-2");
        assert_eq!(name(63), "D-6", "the top of the range MED allows");
    }

    #[test]
    fn a_command_shows_even_without_a_note() {
        let [pitch, _, command, data] = cells(Note {
            command: 0x0C,
            data: 0x40,
            ..Note::default()
        });
        assert_eq!(
            (pitch.as_str(), command.as_str(), data.as_str()),
            ("---", "0C", "40")
        );
    }

    #[test]
    fn an_instrument_is_two_hex_digits() {
        let [_, instrument, _, _] = cells(Note {
            instrument: 0x2F,
            ..Note::default()
        });
        assert_eq!(instrument, "2F");
    }

    /// The piano rows have to agree with the note names the grid prints, or what is typed is not
    /// what is shown.
    #[test]
    fn piano_keys_are_a_chromatic_scale() {
        use egui::Key;
        let names: Vec<String> = [
            Key::Z,
            Key::S,
            Key::X,
            Key::D,
            Key::C,
            Key::V,
            Key::G,
            Key::B,
            Key::H,
            Key::N,
            Key::J,
            Key::M,
            Key::Q,
        ]
        .iter()
        .map(|k| {
            let semitone = semitone(*k).unwrap();
            let note = note_number(3, semitone).unwrap();
            cells(Note {
                note,
                ..Note::default()
            })[0]
                .clone()
        })
        .collect();
        assert_eq!(
            names,
            [
                "C-3", "C#3", "D-3", "D#3", "E-3", "F-3", "F#3", "G-3", "G#3", "A-3", "A#3", "B-3",
                "C-4"
            ]
        );
    }

    #[test]
    fn a_note_above_the_period_tables_is_refused() {
        assert_eq!(note_number(6, 2), Some(63), "D-6 is the last one");
        assert_eq!(note_number(6, 3), None);
        assert_eq!(note_number(0, 0), None, "there is no octave 0");
    }

    #[test]
    fn two_digits_fill_a_field() {
        assert_eq!(shift_in(shift_in(0, 0), 0xC), 0x0C);
        assert_eq!(
            shift_in(shift_in(0x0C, 4), 0),
            0x40,
            "and a third pushes the first out"
        );
    }

    /// Opening a file that is not a module changes nothing but the status line.
    #[test]
    fn a_failed_open_keeps_the_module() {
        let mut editor = editor();
        editor.open("/nonexistent/song.med");
        assert_eq!(editor.path, "test");
        assert_eq!(editor.module.blocks.len(), 1);
        assert!(editor.status.starts_with("cannot open"));
    }

    /// A new instrument takes the first free slot and becomes the current one; a loaded WAV is
    /// mixed to mono and saved with the song.
    #[test]
    fn new_instruments_take_free_slots_and_a_sample_is_saved() {
        let mut editor = Editor::new(
            Module::new_song().expect("the new-song template parses"),
            String::new(),
        );
        editor.add_midi();
        assert_eq!(editor.instrument, 1);
        assert!(editor.module.song.instruments[0].is_midi());

        let wav = std::env::temp_dir().join(format!("rocktamed-test-{}.wav", std::process::id()));
        // Stereo, left and right apart: the mono mix is their mean.
        std::fs::write(
            &wav,
            rocktamed::wav::stereo_16(&[0.5, -0.5, 0.25, 0.75], 44_100),
        )
        .unwrap();
        editor.load_sample(&wav, None);
        std::fs::remove_file(&wav).ok();
        assert_eq!(
            editor.instrument, 2,
            "slot 1 is taken by the MIDI instrument"
        );
        assert!(
            editor.module.instrument_names[1].starts_with("rocktamed-test-"),
            "named after the file"
        );
        assert!(editor.dirty());

        let saved = Module::parse(&editor.module.save().unwrap()).unwrap();
        match &saved.samples[1]
            .as_ref()
            .expect("the sample was saved")
            .data
        {
            rocktamed::mmd::SampleData::Pcm16(d) => {
                assert_eq!(d.len(), 2);
                assert!(d[0].abs() <= 1 && (d[1] - 16383).abs() <= 1, "{d:?}");
            }
            other => panic!("expected 16-bit PCM, got {other:?}"),
        }
        assert!(saved.song.instruments[0].is_midi());
        assert_eq!(saved.song.instruments[1].volume, 64);
        assert_eq!(saved.instrument_names[1], editor.module.instrument_names[1]);
    }

    #[test]
    fn a_new_song_named_saves_its_name() {
        let mut editor = editor();
        editor.new_song();
        assert!(editor.path.is_empty());
        editor.module.name = Some("tune".into());
        let saved = Module::parse(&editor.module.save().unwrap()).unwrap();
        assert_eq!(saved.name.as_deref(), Some("tune"));
    }

    /// A key recorded from the keyboard is the note it plays, at the cursor, and it steps on.
    #[cfg(feature = "midi-input")]
    #[test]
    fn a_recorded_key_is_entered_at_the_cursor() {
        let mut editor = editor();
        editor.instrument = 3;
        editor.record_key(48, None);
        assert_eq!(cell(&editor, 0, 0).note, 25, "key 48 is C-3");
        assert_eq!(cell(&editor, 0, 0).instrument, 3);
        assert_eq!(editor.cursor.line, 1);
        editor
            .transport
            .live
            .transpose
            .store(12, std::sync::atomic::Ordering::Relaxed);
        editor.record_key(48, None);
        assert_eq!(cell(&editor, 1, 0).note, 37, "transposed an octave: C-4");
        editor.undo();
        assert!(
            cell(&editor, 1, 0).is_empty(),
            "and it undoes like a typed note"
        );
    }

    /// On a MIDI instrument the note recorded is the one that plays back the key heard.
    #[cfg(feature = "midi-input")]
    #[test]
    fn a_key_recorded_on_a_midi_instrument_plays_back_as_heard() {
        let mut editor = editor();
        editor
            .module
            .song
            .instruments
            .resize(63, Default::default());
        editor.module.song.instruments[0].midi_channel = 1;
        editor.instrument = 1;
        editor.record_key(60, None);
        assert_eq!(
            cell(&editor, 0, 0).note,
            49,
            "sent as key 48, as live middle C is"
        );
    }

    /// Instrument edits and loaded samples undo, and redo.
    #[test]
    fn instrument_edits_and_samples_undo() {
        let mut editor = Editor::new(
            Module::new_song().expect("the new-song template parses"),
            String::new(),
        );
        editor.add_midi();
        assert!(editor.module.song.instruments[0].is_midi());
        editor.undo();
        assert!(!editor.module.song.instruments[0].is_midi());
        assert!(!editor.dirty());
        editor.redo();
        assert!(editor.module.song.instruments[0].is_midi());

        let wav = std::env::temp_dir().join(format!("rocktamed-undo-{}.wav", std::process::id()));
        std::fs::write(&wav, rocktamed::wav::stereo_16(&[0.5, 0.5], 44_100)).unwrap();
        editor.load_sample(&wav, Some(0));
        std::fs::remove_file(&wav).ok();
        assert!(editor.module.samples[0].is_some());
        assert!(
            !editor.module.song.instruments[0].is_midi(),
            "a sample replaces MIDI"
        );
        editor.undo();
        assert!(editor.module.samples[0].is_none(), "the sample goes");
        assert!(
            editor.module.song.instruments[0].is_midi(),
            "and the MIDI slot is back"
        );
        editor.redo();
        assert!(editor.module.samples[0].is_some());
    }

    /// Removing an instrument empties its slot in one undo, and the save drops its sample.
    #[test]
    fn a_removed_instrument_undoes_and_saves_empty() {
        let mut editor = Editor::new(
            Module::new_song().expect("the new-song template parses"),
            String::new(),
        );
        editor.module.samples[0] = Some(rocktamed::mmd::Sample::pcm16(vec![1, 2, 3, 4]));
        editor.module.song.instruments[0].volume = 40;
        editor.module.instrument_names = vec!["kick".into()];
        let image = editor.module.save().unwrap();
        editor.module = Module::parse(&image).unwrap();

        editor.remove_instrument(0);
        assert!(editor.module.samples[0].is_none());
        assert_eq!(editor.module.song.instruments[0].volume, 0);
        assert_eq!(editor.module.instrument_names[0], "");
        let saved = Module::parse(&editor.module.save().unwrap()).unwrap();
        assert!(saved.samples[0].is_none());

        editor.undo();
        assert!(editor.module.samples[0].is_some());
        assert_eq!(editor.module.song.instruments[0].volume, 40);
        assert_eq!(editor.module.instrument_names[0], "kick");
        assert_eq!(
            editor.module.save().unwrap(),
            image,
            "undone, it saves as it was"
        );
    }

    /// A sample cut and undone saves byte for byte as it was.
    #[test]
    fn a_cut_sample_undoes_byte_for_byte() {
        let mut editor = Editor::new(
            Module::new_song().expect("the new-song template parses"),
            String::new(),
        );
        editor.module.samples[0] = Some(rocktamed::mmd::Sample::pcm16(vec![1, 2, 3, 4]));
        let image = editor.module.save().unwrap();
        editor.module = Module::parse(&image).unwrap();
        editor.window.selection = Some((1, 3));
        editor.cut(0, false);
        assert_eq!(
            editor.module.samples[0].as_ref().unwrap().data,
            rocktamed::mmd::SampleData::Pcm16(vec![1, 4])
        );
        editor.paste(0);
        assert_eq!(
            editor.module.samples[0].as_ref().unwrap().data,
            rocktamed::mmd::SampleData::Pcm16(vec![1, 2, 3, 4])
        );
        editor.undo();
        editor.undo();
        assert_eq!(editor.module.save().unwrap(), image);
    }

    /// WCAG's contrast ratio between two colours.
    fn contrast(a: egui::Color32, b: egui::Color32) -> f32 {
        let luminance = |c: egui::Color32| {
            let lin = |v: u8| {
                let v = v as f32 / 255.0;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
        };
        let (x, y) = (luminance(a), luminance(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    /// Every track colour keeps the notes over it readable, in both themes: they are drawn in the
    /// theme's strong text colour there. The cursor's black on its highlight is not affected.
    #[test]
    fn track_colours_keep_the_text_readable() {
        for visuals in [egui::Visuals::dark(), egui::Visuals::light()] {
            for (name, color) in TRACK_COLORS {
                let under = tint(visuals.panel_fill, color);
                let ratio = contrast(visuals.strong_text_color(), under);
                assert!(
                    ratio >= 4.5,
                    "{} in the {} theme: {ratio:.2}",
                    name,
                    if visuals.dark_mode { "dark" } else { "light" },
                );
            }
        }
    }

    /// No two of the palette's colours look the same once laid over the panel.
    #[test]
    fn track_colours_differ_from_each_other() {
        for visuals in [egui::Visuals::dark(), egui::Visuals::light()] {
            let tints: std::collections::HashSet<_> = TRACK_COLORS
                .iter()
                .map(|c| tint(visuals.panel_fill, c.1))
                .collect();
            assert_eq!(tints.len(), 64);
            assert!(!tints.contains(&visuals.panel_fill), "nor like none");
        }
    }

    /// Mute silences a track; solo silences every track that is not soloed; both reset.
    #[test]
    fn mute_and_solo_pick_the_tracks_that_play() {
        assert_eq!(silenced(0, 0), 0, "nothing marked: everything plays");
        assert_eq!(silenced(0b0100, 0), 0b0100);
        assert_eq!(
            silenced(0, 0b0011) & 0b1111,
            0b1100,
            "soloed tracks play, no others"
        );
        assert_eq!(
            silenced(0b0001, 0b0011) & 0b1111,
            0b1101,
            "a muted track stays muted when soloed"
        );
    }

    /// New MIDI instruments take channels of their own; what one plays through undoes like any
    /// edit, and is saved with the song, as are its track colours, and read back on opening it.
    #[test]
    fn a_midi_instrument_keeps_its_channel_and_destination() {
        let path = std::env::temp_dir()
            .join(format!("rocktamed-dest-{}.rmed", std::process::id()))
            .to_string_lossy()
            .into_owned();
        let mut editor = Editor::new(
            Module::new_song().expect("the new-song template parses"),
            path.clone(),
        );
        editor.add_midi();
        editor.add_midi();
        let channels: Vec<u8> = editor.module.song.instruments[..2]
            .iter()
            .map(|i| i.midi_channel)
            .collect();
        assert_eq!(channels, [1, 2], "each on a channel of its own");

        let dest = sidecar::Dest::Plugin(sidecar::Which {
            path: "/Plug-Ins/Synths.clap".into(),
            id: "org.example.second".into(),
        });
        editor.set_dest(1, Some(dest.clone()));
        editor.undo();
        assert!(editor.dests.is_empty(), "undone");
        editor.redo();
        assert_eq!(editor.dests.get(&1), Some(&dest));
        editor.colors[2] = Some(TRACK_COLORS[1].1);
        editor.track_names.insert(2, "Lead".into());

        editor.save();
        assert!(!editor.dirty(), "{}", editor.status);
        let song = read_song(&path).unwrap();
        let mut opened = Editor::new(song.module, path.clone());
        opened.adopt(song.extras, song.warnings);
        std::fs::remove_file(&path).ok();
        std::fs::remove_file(format!("{path}.bak")).ok();
        assert_eq!(opened.dests.get(&1), Some(&dest));
        assert_eq!(opened.colors[2], Some(TRACK_COLORS[1].1));
        assert_eq!(opened.track_names[&2], "Lead");
        assert!(opened.module.song.instruments[1].is_midi());
    }

    /// A SoundFont in the song is an output for its MIDI instruments: one put on it keeps its
    /// channel, takes a patch the font has, and is played by the font on that channel.
    #[cfg(feature = "sf2")]
    #[test]
    fn a_midi_instrument_plays_through_a_font_of_the_song() {
        let dir = std::env::temp_dir().join(format!("rocktamed-midifont-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let font = dir.join("tiny.sf2").to_string_lossy().into_owned();
        std::fs::write(&font, rocktamed::sf2::tiny_font(4)).unwrap();
        let song = dir.join("song.rmed").to_string_lossy().into_owned();
        let mut editor = Editor::new(
            Module::new_song().expect("the new-song template parses"),
            song.clone(),
        );
        assert!(editor.song_fonts().is_empty());
        editor.use_font(0, font.clone(), true);
        assert_eq!(editor.song_fonts(), std::slice::from_ref(&font));

        editor.take_slot(1, 3);
        editor.use_font(1, font.clone(), false);
        editor.take_slot(2, 3);
        editor.use_font(2, font.clone(), false);
        assert_eq!(
            editor.song_fonts().len(),
            1,
            "one output, however many use it"
        );
        assert_eq!(editor.module.song.instruments[1].midi_channel, 3);
        assert_eq!(editor.preset(1), 5, "the patch is the preset sent");
        editor.undo();
        assert_eq!(
            (editor.preset(2), editor.dests.get(&2)),
            (0, None),
            "one undo"
        );
        editor.redo();

        if editor.transport.device_rate().is_some() {
            editor.route();
            assert_eq!(editor.transport.font_slots, 1, "the slot of its own only");
            assert_eq!(editor.transport.fonts.len(), 2, "one part for channel 3");
        }
        editor.save();
        let read = read_song(&song).unwrap();
        let mut opened = Editor::new(read.module, song.clone());
        opened.adopt(read.extras, read.warnings);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(opened.module.song.instruments[1].midi_channel, 3);
        assert_eq!(opened.dests.get(&1), editor.dests.get(&1));
        assert_eq!(opened.dests.get(&1), opened.dests.get(&2));
    }

    /// A SoundFont instrument is a slot of its own kind: no sample, no MIDI channel, taken so new
    /// instruments go elsewhere, saved with the song, and emptied by remove.
    #[test]
    fn a_soundfont_instrument_is_its_own_slot() {
        let path = std::env::temp_dir()
            .join(format!("rocktamed-font-{}.rmed", std::process::id()))
            .to_string_lossy()
            .into_owned();
        let mut editor = Editor::new(
            Module::new_song().expect("the new-song template parses"),
            path.clone(),
        );
        let font = sidecar::Dest::Font {
            path: "/fonts/a.sf2".into(),
            bank: 0,
            program: 3,
        };
        let before = editor.parts();
        editor.take_slot(0, 0);
        editor.dests.insert(0, font.clone());
        editor.record(before, None);
        assert!(!editor.module.song.instruments[0].is_midi(), "no channel");
        assert!(editor.module.samples[0].is_none(), "no sample");
        assert_eq!(editor.free_slot(), Some(1), "but the slot is taken");
        editor.add_midi();
        assert_eq!(
            editor.module.song.instruments[1].midi_channel, 1,
            "and it takes no channel from MIDI"
        );

        editor.save();
        let song = read_song(&path).unwrap();
        let mut opened = Editor::new(song.module, path.clone());
        opened.adopt(song.extras, song.warnings);
        assert_eq!(opened.dests.get(&0), Some(&font), "read back");
        editor.remove_instrument(0);
        assert!(editor.dests.is_empty(), "remove empties it");
        editor.undo();
        assert_eq!(editor.dests.get(&0), Some(&font), "and undo brings it back");
        std::fs::remove_file(&path).ok();
        std::fs::remove_file(format!("{path}.bak")).ok();
    }

    /// MIDI instruments on one device share it: one port opened, one device carrying both their
    /// channels, each with its own bank. Through a virtual port, which stands for the device.
    #[cfg(all(feature = "midi-output", unix))]
    #[test]
    fn midi_instruments_on_one_device_share_it() {
        use midir::os::unix::VirtualInput;
        let name = format!("rocktamed-route-{}", std::process::id());
        let input = midir::MidiInput::new("rocktamed-test").unwrap();
        let _listening = input.create_virtual(&name, |_, _, _| {}, ()).unwrap();
        let mut editor = Editor::new(
            Module::new_song().expect("the new-song template parses"),
            String::new(),
        );
        editor.add_midi();
        editor.add_midi();
        editor.module.song.instruments[1].midi_channel = 5;
        for (slot, bank) in [(0, None), (1, Some(9))] {
            editor.set_dest(
                slot,
                Some(sidecar::Dest::Device {
                    port: name.clone(),
                    bank,
                }),
            );
        }
        // The system takes a moment to list a new port.
        for _ in 0..50 {
            editor.ports.clear();
            editor.route();
            if !editor.transport.devices.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let devices = &editor.transport.devices;
        assert_eq!(devices.len(), 1, "one port, one device");
        assert_eq!(devices[0].channels, 1 << 0 | 1 << 4, "channels 1 and 5");
        assert_eq!(devices[0].banks[0], None);
        assert_eq!(devices[0].banks[4], Some(9));
        assert_eq!(editor.ports.len(), 1, "opened once");
    }

    /// Typing a name is one undo, not one per letter.
    #[test]
    fn a_name_typed_letter_by_letter_is_one_undo() {
        let mut editor = editor();
        for name in ["a", "ab", "abc"] {
            let before = editor.parts();
            editor.module.name = Some(name.into());
            editor.record(before, Some("song name".into()));
        }
        assert_eq!(editor.applied, 1);
        editor.undo();
        assert_eq!(editor.module.name, None);
    }

    /// Shortening a block and undoing it brings back the cells it dropped.
    #[test]
    fn undoing_a_shortened_block_brings_its_cells_back() {
        let mut editor = editor();
        editor.module.blocks[0].note_mut(12, 0).unwrap().note = 30;
        editor.resize_block(8);
        assert_eq!(editor.module.blocks[0].lines, 8);
        editor.undo();
        assert_eq!(editor.module.blocks[0].lines, 16);
        assert_eq!(editor.module.blocks[0].note(12, 0).unwrap().note, 30);
    }

    /// Unsaved edits are only dropped on the second ask.
    #[test]
    fn opening_over_unsaved_edits_asks_first() {
        let mut editor = editor();
        editor.key(egui::Key::Z, egui::Modifiers::NONE);
        editor.open("/nonexistent/song.med");
        assert!(editor.status.starts_with("unsaved edits"));
        editor.open("/nonexistent/song.med");
        assert!(
            editor.status.starts_with("cannot open"),
            "the second ask goes ahead"
        );
    }

    /// Run one egui frame with no input, and return the viewport commands it sent.
    fn frame(
        ctx: &egui::Context,
        mut what: impl FnMut(&egui::Context),
    ) -> Vec<egui::ViewportCommand> {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| what(ui.ctx()));
        output.textures_delta.clear();
        output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|v| v.commands.clone())
            .unwrap_or_default()
    }

    /// Ask the viewport to close, as the window's close button does, and return what it sent back.
    fn request_close(editor: &mut Editor) -> Vec<egui::ViewportCommand> {
        let ctx = egui::Context::default();
        let mut raw = egui::RawInput::default();
        raw.viewports.insert(
            egui::ViewportId::ROOT,
            egui::ViewportInfo {
                events: vec![egui::ViewportEvent::Close],
                ..Default::default()
            },
        );
        let mut output = ctx.run_ui(raw, |ui| editor.close_requested(ui.ctx()));
        output.textures_delta.clear();
        output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|v| v.commands.clone())
            .unwrap_or_default()
    }

    /// Closing with edits not saved stops the window and puts the warning up; a clean song closes
    /// straight away.
    #[test]
    fn closing_with_unsaved_edits_asks_first() {
        let mut editor = editor();
        assert!(!editor.unsaved());
        let commands = request_close(&mut editor);
        assert!(
            !commands.contains(&egui::ViewportCommand::CancelClose),
            "a clean song closes: {commands:?}"
        );
        assert!(!editor.quit_ask);

        editor.key(egui::Key::Z, egui::Modifiers::NONE);
        assert!(editor.unsaved());
        let commands = request_close(&mut editor);
        assert!(commands.contains(&egui::ViewportCommand::CancelClose));
        assert!(editor.quit_ask);
        assert!(!editor.quitting);
    }

    /// The quit warning's answers: cancel stays, save writes then closes, quit without saving
    /// closes, and once closed the next close request is let through.
    #[test]
    fn the_quit_warning_answers() {
        let ctx = egui::Context::default();

        let mut editor = editor();
        editor.key(egui::Key::Z, egui::Modifiers::NONE);
        let commands = frame(&ctx, |ctx| editor.answer_quit(ctx, Quit::Cancel));
        assert!(
            !commands.contains(&egui::ViewportCommand::Close),
            "cancel stays: {commands:?}"
        );
        assert!(!editor.quit_ask && !editor.quitting);

        let path = std::env::temp_dir()
            .join(format!("rocktamed-quit-{}.rmed", std::process::id()))
            .to_string_lossy()
            .into_owned();
        std::fs::remove_file(&path).ok();
        editor.path = path.clone();
        let commands = frame(&ctx, |ctx| editor.answer_quit(ctx, Quit::Save));
        assert!(commands.contains(&egui::ViewportCommand::Close));
        assert!(Path::new(&path).is_file(), "saved: {}", editor.status);
        assert!(!editor.unsaved());
        assert!(editor.quitting && !editor.quit_ask);
        std::fs::remove_file(&path).ok();

        let mut discarding = self::editor();
        discarding.key(egui::Key::Z, egui::Modifiers::NONE);
        let commands = frame(&ctx, |ctx| discarding.answer_quit(ctx, Quit::Discard));
        assert!(commands.contains(&egui::ViewportCommand::Close));
        assert!(discarding.quitting && !discarding.quit_ask);
        let commands = request_close(&mut discarding);
        assert!(
            !commands.contains(&egui::ViewportCommand::CancelClose),
            "let through to close: {commands:?}"
        );
    }

    #[test]
    fn typing_a_note_writes_the_current_instrument_and_steps_down() {
        let mut editor = editor();
        editor.instrument = 0x0A;
        editor.key(egui::Key::Z, egui::Modifiers::NONE);
        assert_eq!(cell(&editor, 0, 0).note, note_number(3, 0).unwrap());
        assert_eq!(cell(&editor, 0, 0).instrument, 0x0A);
        assert_eq!(editor.cursor.line, 1, "the edit step moved the cursor on");
        assert!(editor.dirty());
    }

    /// In the note column a number is an octave; anywhere else it is a hex digit.
    #[test]
    fn numbers_mean_different_things_per_column() {
        let mut editor = editor();
        editor.key(egui::Key::Num4, egui::Modifiers::NONE);
        assert_eq!(editor.octave, 4);
        assert!(!editor.dirty(), "picking an octave is not an edit");

        editor.cursor.field = Field::Command;
        editor.key(egui::Key::Num0, egui::Modifiers::NONE);
        editor.key(egui::Key::C, egui::Modifiers::NONE);
        assert_eq!(cell(&editor, 0, 0).command, 0x0C);
    }

    #[test]
    fn the_cursor_runs_from_track_to_track_and_stops_at_the_edges() {
        let mut editor = editor();
        for _ in 0..4 {
            editor.step_cursor(0, 1);
        }
        assert_eq!(
            (editor.cursor.track, editor.cursor.field),
            (1, Field::Note),
            "off the end of one track is the start of the next"
        );
        for _ in 0..100 {
            editor.step_cursor(0, -1);
        }
        assert_eq!((editor.cursor.track, editor.cursor.field), (0, Field::Note));
        editor.step_cursor(1000, 0);
        assert_eq!(editor.cursor.line, 15, "clamped to the block");
    }

    /// Deleting a note takes the instrument with it: an instrument with no note is legal MED but
    /// never what a delete meant.
    #[test]
    fn delete_clears_the_field_under_the_cursor() {
        let mut editor = editor();
        editor.step = 0;
        *editor.module.blocks[0].note_mut(0, 0).unwrap() = Note {
            note: 20,
            instrument: 3,
            command: 0x0C,
            data: 0x40,
        };
        editor.key(egui::Key::Delete, egui::Modifiers::NONE);
        assert_eq!(
            cell(&editor, 0, 0),
            Note {
                note: 0,
                instrument: 0,
                command: 0x0C,
                data: 0x40
            }
        );
        editor.cursor.field = Field::Data;
        editor.key(egui::Key::Backspace, egui::Modifiers::NONE);
        assert_eq!(cell(&editor, 0, 0).data, 0);
    }

    /// A shortcut must not reach the piano: `Cmd+Z` is not a C.
    #[test]
    fn a_modified_letter_is_not_a_note() {
        let mut editor = editor();
        editor.key(egui::Key::Z, egui::Modifiers::COMMAND);
        assert_eq!(cell(&editor, 0, 0), Note::default());
        assert!(!editor.dirty());
    }

    /// The first save keeps the file it overwrote; later ones do not clobber that copy.
    #[test]
    fn saving_keeps_a_backup_of_the_original() {
        let dir = std::env::temp_dir().join(format!("rocktamed-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("song.med");
        std::fs::write(&path, b"original").unwrap();

        write_file(&path, b"first").unwrap();
        write_file(&path, b"second").unwrap();

        assert_eq!(std::fs::read(&path).unwrap(), b"second");
        assert_eq!(
            std::fs::read(dir.join("song.med.bak")).unwrap(),
            b"original",
            "the backup is of the file that was opened, not of the last save"
        );
        assert!(
            !dir.join("song.med.new").exists(),
            "the temporary is renamed away"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn undo_puts_the_cell_back_and_redo_puts_it_forward() {
        let mut editor = editor();
        editor.step = 0;
        editor.key(egui::Key::Z, egui::Modifiers::NONE);
        let typed = cell(&editor, 0, 0);
        assert_ne!(typed, Note::default());

        editor.key(egui::Key::Z, egui::Modifiers::COMMAND);
        assert_eq!(cell(&editor, 0, 0), Note::default());
        assert!(!editor.dirty(), "back to the file it was opened as");

        editor.key(
            egui::Key::Z,
            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
        );
        assert_eq!(cell(&editor, 0, 0), typed);
        assert!(editor.dirty());
    }

    /// Two digits into one field are two edits, because one keystroke is one undo.
    #[test]
    fn undo_walks_back_one_keystroke_at_a_time() {
        let mut editor = editor();
        editor.cursor.field = Field::Command;
        editor.key(egui::Key::Num0, egui::Modifiers::NONE);
        editor.key(egui::Key::C, egui::Modifiers::NONE);
        assert_eq!(cell(&editor, 0, 0).command, 0x0C);
        editor.key(egui::Key::Z, egui::Modifiers::COMMAND);
        assert_eq!(
            cell(&editor, 0, 0).command,
            0x00,
            "the C is gone, the 0 is not"
        );
        editor.key(egui::Key::Z, egui::Modifiers::COMMAND);
        assert_eq!(editor.applied, 0);
        editor.key(egui::Key::Z, egui::Modifiers::COMMAND);
        assert_eq!(editor.applied, 0, "undoing past the start does nothing");
    }

    /// Typing after an undo drops what was ahead: the redo tail is a branch nothing returns to.
    #[test]
    fn an_edit_after_an_undo_discards_the_redo_tail() {
        let mut editor = editor();
        editor.step = 0;
        editor.key(egui::Key::Z, egui::Modifiers::NONE);
        editor.key(egui::Key::X, egui::Modifiers::NONE);
        editor.key(egui::Key::Z, egui::Modifiers::COMMAND);
        editor.key(egui::Key::C, egui::Modifiers::NONE);

        assert_eq!(editor.history.len(), 2);
        assert_eq!(editor.applied, 2);
        let after_c = cell(&editor, 0, 0);
        editor.key(egui::Key::Y, egui::Modifiers::COMMAND);
        assert_eq!(cell(&editor, 0, 0), after_c, "there is nothing to redo");
    }

    /// Undoing past the last save is an edit again, even though the cell is back where it was:
    /// the file on disk holds the other version.
    #[test]
    fn undoing_past_a_save_makes_the_module_dirty() {
        let mut editor = editor();
        editor.step = 0;
        editor.key(egui::Key::Z, egui::Modifiers::NONE);
        editor.saved = Some(editor.applied); // stand in for a successful save
        assert!(!editor.dirty());
        editor.key(egui::Key::Z, egui::Modifiers::COMMAND);
        assert!(editor.dirty());
        editor.key(egui::Key::Y, egui::Modifiers::COMMAND);
        assert!(!editor.dirty(), "redo returns to the saved version");
    }

    /// A save that is undone away and then typed over can never be reached again, so the marker
    /// has to go rather than match a different edit with the same count.
    #[test]
    fn a_saved_point_on_a_discarded_branch_is_forgotten() {
        let mut editor = editor();
        editor.step = 0;
        editor.key(egui::Key::Z, egui::Modifiers::NONE);
        editor.key(egui::Key::X, egui::Modifiers::NONE);
        editor.saved = Some(2);
        editor.key(egui::Key::Z, egui::Modifiers::COMMAND);
        editor.key(egui::Key::C, egui::Modifiers::NONE);
        assert_eq!(editor.applied, 2);
        assert_eq!(editor.saved, None);
        assert!(
            editor.dirty(),
            "two edits again, but not the two that were saved"
        );
    }

    #[test]
    fn a_new_block_lands_in_the_play_order_and_is_selected() {
        let mut editor = editor();
        editor.module.song.num_tracks = 4;
        editor.module.song.sequences.push(Default::default());
        editor.add_block();

        assert_eq!(editor.module.blocks.len(), 2);
        assert_eq!(editor.block, 1, "and the editor is looking at it");
        assert_eq!(
            editor.module.song.sequences[0].blocks,
            vec![1],
            "a block nothing plays cannot be heard"
        );
        assert!(editor.dirty());
        editor.undo();
        assert_eq!(editor.module.blocks.len(), 1, "and it undoes");
        assert!(!editor.dirty());
        editor.redo();
        assert_eq!(editor.module.blocks.len(), 2);
    }

    #[test]
    fn shortening_a_block_drops_the_cells_past_the_end() {
        let mut editor = editor();
        editor.cursor.line = 12;
        editor.module.blocks[0].note_mut(12, 0).unwrap().note = 30;
        editor.resize_block(8);

        let block = &editor.module.blocks[0];
        assert_eq!(block.lines, 8);
        assert_eq!(block.notes.len(), 8 * 4);
        assert_eq!(
            editor.cursor.line, 7,
            "the cursor came back inside the block"
        );

        editor.resize_block(16);
        assert_eq!(editor.module.blocks[0].notes.len(), 16 * 4);
        assert_eq!(
            editor.module.blocks[0].note(12, 0).unwrap(),
            Note::default(),
            "growing it back does not bring the music back"
        );
    }

    /// A module with no blocks must not panic when keys arrive.
    #[test]
    fn typing_into_a_module_with_no_blocks_does_nothing() {
        let mut editor = Editor::new(module(Vec::new()), "empty".into());
        editor.key(egui::Key::Z, egui::Modifiers::NONE);
        editor.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        assert!(!editor.dirty());
    }
}

/// Pictures of the editor's panels, compared against the ones kept in `tests/snapshots`: a change
/// of layout shows up as a failing test with a `.diff.png` beside the picture, rather than on
/// someone's screen. Rendered with wgpu by egui_kittest, behind the `snapshot` feature:
///
///     cargo test --features snapshot --bin rocktamed snapshot
///
/// `UPDATE_SNAPSHOTS=1` in front writes new pictures where the old ones no longer match.
#[cfg(all(test, feature = "snapshot"))]
mod snapshot {
    use super::*;

    /// The SoundFont instrument's panel, every box switched on so all of it is drawn, playing the
    /// library's tiny test font. The font is written under `target/`, by a path relative to the
    /// crate, so the path the panel shows is the same on every machine.
    #[test]
    fn the_soundfont_panel() {
        let path = "target/snapshot-tiny.sf2";
        std::fs::write(path, rocktamed::sf2::tiny_font(4)).unwrap();
        let mut editor = Editor::new(
            Module::new_song().expect("the new-song template parses"),
            String::new(),
        );
        editor.take_slot(0, 0);
        editor.module.instrument_names = vec!["Square".into()];
        editor.dests.insert(
            0,
            sidecar::Dest::Font {
                path: path.into(),
                bank: 0,
                program: 4,
            },
        );
        editor.tones.insert(
            0,
            sidecar::Tone {
                temper: true,
                temperament: 4,
                tonality: 2,
                reverb: true,
                chorus: true,
                curve: 2,
                ..sidecar::Tone::default()
            },
        );
        editor.instrument = 1;
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(780.0, 790.0))
            .wgpu()
            .build_ui_state(
                |ui, editor: &mut Editor| editor.instrument_window(ui),
                editor,
            );
        harness.run();
        harness.snapshot("soundfont_panel");
    }

    /// A MIDI instrument played by a SoundFont of the song's: the font in the output list, its
    /// channel, and the font's own panel.
    #[test]
    fn the_midi_soundfont_panel() {
        let path = "target/snapshot-tiny.sf2";
        std::fs::write(path, rocktamed::sf2::tiny_font(4)).unwrap();
        let mut editor = Editor::new(
            Module::new_song().expect("the new-song template parses"),
            String::new(),
        );
        editor.add_midi();
        editor.module.instrument_names = vec!["Piano".into()];
        editor.use_font(0, path.into(), false);
        editor.instrument = 1;
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(780.0, 860.0))
            .wgpu()
            .build_ui_state(
                |ui, editor: &mut Editor| editor.instrument_window(ui),
                editor,
            );
        harness.run();
        // As for the device's.
        harness.snapshot(if cfg!(feature = "plugins") {
            "midi_soundfont_panel_plugins"
        } else {
            "midi_soundfont_panel"
        });
    }

    /// A MIDI instrument played by a device: the port, the bank select, the preset. The port is
    /// one no machine has, so the picture shows the same warning everywhere.
    #[test]
    fn the_midi_device_panel() {
        let mut editor = Editor::new(
            Module::new_song().expect("the new-song template parses"),
            String::new(),
        );
        editor.add_midi();
        editor.module.song.instruments[0].midi_preset = 5;
        editor.module.instrument_names = vec!["Strings".into()];
        editor.dests.insert(
            0,
            sidecar::Dest::Device {
                port: "rocktamed: no such port".into(),
                bank: Some(3),
            },
        );
        editor.instrument = 1;
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(780.0, 360.0))
            .wgpu()
            .build_ui_state(
                |ui, editor: &mut Editor| editor.instrument_window(ui),
                editor,
            );
        harness.run();
        // The VST3 choice is greyed out in a build without it, so each build has its picture.
        harness.snapshot(if cfg!(feature = "plugins") {
            "midi_device_panel_plugins"
        } else {
            "midi_device_panel"
        });
    }
}

/// Pictures of the whole window, with modules from `tracks/` (not in the repository), drawn into
/// `target/screens/` to be looked at or published; not compared, and not run unless asked for:
///
///     cargo test --release --features snapshot --bin rocktamed screens -- --ignored
#[cfg(all(test, feature = "snapshot"))]
mod screens {
    use super::*;
    use egui_kittest::kittest::Queryable;

    /// A track's name is typed over its number: one undo, no notes entered by the same keys, and
    /// the number again once it is emptied.
    #[test]
    fn a_track_name_is_typed_in_its_head() {
        let editor = Editor::new(Module::new_song().unwrap(), String::new());
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1400.0, 860.0))
            .wgpu()
            .build_ui_state(|ui, editor: &mut Editor| editor.draw(ui), editor);
        harness.run_steps(4);
        let fields = |harness: &egui_kittest::Harness<Editor>| {
            let heads = harness.get_all_by_role(egui::accesskit::Role::TextInput);
            let mut at: Vec<egui::Rect> = heads.map(|f| f.rect()).collect();
            // The song's and the block's names are the others; the tracks' are lowest.
            at.sort_by(|a, b| {
                b.top()
                    .total_cmp(&a.top())
                    .then(a.left().total_cmp(&b.left()))
            });
            at[..4].to_vec()
        };
        let second = fields(&harness)[1].center();
        harness.hover_at(second);
        harness.run_steps(2);
        harness.drag_at(second);
        harness.drop_at(second);
        harness.run_steps(2);
        for letter in ["B", "a", "s", "s"] {
            harness.event(egui::Event::Text(letter.into()));
            harness.run_steps(2);
        }
        let editor = harness.state_mut();
        assert_eq!(editor.track_names.get(&1).map(String::as_str), Some("Bass"));
        assert!(editor.dirty());
        assert!(editor.module.blocks[0].notes.iter().all(|n| n.is_empty()));
        editor.undo();
        assert!(editor.track_names.is_empty(), "typing a name is one step");
        assert!(!editor.dirty());
    }

    /// A cell with MIDI 2.0 events beside it has a dot, which says what they are.
    #[test]
    fn a_cells_events_are_marked() {
        let mut editor = Editor::new(Module::new_song().unwrap(), String::new());
        let block = &mut editor.module.blocks[0];
        *block.note_mut(2, 1).unwrap() = Note {
            note: 25,
            instrument: 1,
            ..Note::default()
        };
        for (position, words) in [
            (0, [0x4090_0000, 0x8000_0000]),
            (0x4000, [0x4060_0000, 1]),
            (0x8000, [0x4060_0000, 2]),
        ] {
            block.insert_event(rocktamed::mmd::Event {
                line: 2,
                track: 1,
                position,
                words,
            });
        }
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1100.0, 400.0))
            .wgpu()
            .build_ui_state(|ui, editor: &mut Editor| editor.draw(ui), editor);
        harness.run_steps(4);
        let note = harness.get_by_label("C-3").rect();
        let text = "MIDI 2.0: velocity 63.5, note bend ×2";
        assert!(harness.query_by_label(text).is_none());
        // Along the cell to its right-hand end, where the dot is.
        let found = (90..140).step_by(3).any(|dx| {
            harness.hover_at(egui::pos2(note.left() + dx as f32, note.center().y));
            harness.run_steps(40);
            harness.query_by_label(text).is_some()
        });
        std::fs::create_dir_all("target/screens").unwrap();
        let image = harness.render().unwrap();
        image.save("target/screens/events.png").unwrap();
        assert!(found, "the dot says what is there");

        // A click on it opens the list, where each is changed, deleted and added to.
        let dot = egui::pos2(note.left() + 200.0, note.center().y);
        let dot = (90..140)
            .map(|dx| egui::pos2(note.left() + dx as f32, dot.y))
            .find(|at| {
                harness.drag_at(*at);
                harness.drop_at(*at);
                harness.run_steps(3);
                harness.state().events_open
            });
        assert!(dot.is_some(), "the dot opens the list");
        harness.run_steps(4);
        assert_eq!(harness.state().cursor.line, 2);
        assert_eq!(harness.get_all_by_label("note bend").count(), 2);
        let image = harness.render().unwrap();
        image.save("target/screens/event_list.png").unwrap();
        harness.get_all_by_label("🗑").nth(1).unwrap().click();
        harness.run_steps(4);
        let words = |h: &egui_kittest::Harness<Editor>| {
            let events = &h.state().module.blocks[0].events;
            events.iter().map(|e| e.words[1]).collect::<Vec<_>>()
        };
        assert_eq!(words(&harness), [0x8000_0000, 2]);
        harness.get_by_label("add").click();
        harness.run_steps(4);
        harness.get_by_label("release").click();
        harness.run_steps(4);
        assert_eq!(words(&harness), [0x8000_0000, 0x8000_0000, 2]);
        harness.state_mut().undo();
        harness.state_mut().undo();
        assert_eq!(words(&harness), [0x8000_0000, 1, 2], "one undo each");
    }

    /// The swatch opens the palette, a colour in it is taken, and *default* takes it away again.
    #[test]
    fn a_track_colour_is_picked_and_reset() {
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(260.0, 280.0))
            .wgpu()
            .build_ui_state(|ui, slot: &mut Option<Rgb>| color_picker(ui, slot), None);
        let swatches = |harness: &egui_kittest::Harness<Option<Rgb>>| {
            harness
                .get_all_by_role(egui::accesskit::Role::Button)
                .map(|b| b.rect().center())
                .collect::<Vec<_>>()
        };
        let click = |harness: &mut egui_kittest::Harness<Option<Rgb>>, at: egui::Pos2| {
            harness.hover_at(at);
            harness.run_steps(2);
            harness.drag_at(at);
            harness.drop_at(at);
            harness.run_steps(4);
        };
        let track = swatches(&harness)[0];
        click(&mut harness, track);
        // The track's own swatch, *default*, and the 64.
        let open = swatches(&harness);
        assert_eq!(open.len(), 66);
        std::fs::create_dir_all("target/screens").unwrap();
        let image = harness.render().unwrap();
        image.save("target/screens/track_colors.png").unwrap();
        click(&mut harness, open[2 + 63]);
        assert_eq!(*harness.state(), Some(TRACK_COLORS[63].1));
        click(&mut harness, track);
        harness.get_by_label("default").click();
        harness.run_steps(4);
        assert_eq!(*harness.state(), None);
    }

    /// The toolbar wraps into rows with nothing between them, whatever the window's width.
    #[test]
    fn the_toolbar_wraps_without_a_gap() {
        toolbar_wraps(&[]);
    }

    #[test]
    fn the_toolbar_wraps_without_a_gap_with_recent_songs() {
        toolbar_wraps(&["/songs/tune.med"]);
    }

    fn toolbar_wraps(recent: &[&str]) {
        let mut editor = Editor::new(
            Module::new_song().expect("the new-song template parses"),
            String::new(),
        );
        editor.settings.recent = recent.iter().map(|path| path.to_string()).collect();
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(800.0, 720.0))
            .build_ui_state(|ui, editor: &mut Editor| editor.draw(ui), editor);
        for width in (800..1700).step_by(10) {
            harness.set_size(egui::vec2(width as f32, 720.0));
            harness.run_steps(3);
            let mut rows: Vec<f32> = ["tracker", "recent", "save", "redo", "sequence"]
                .iter()
                .map(|name| harness.get_by_label(name).rect().center().y)
                .collect();
            rows.sort_by(f32::total_cmp);
            let gap = rows.windows(2).map(|w| w[1] - w[0]).fold(0.0, f32::max);
            assert!(gap < 60.0, "{gap} points between rows at {width} wide");
        }
    }

    fn shot(track: &str, block: usize, screen: instruments::Screen, out: &str) {
        // Relative, so the song panel shows the same path on every machine.
        let path = format!("tracks/{track}");
        let module = read_song(&path)
            .unwrap_or_else(|e| panic!("{path}: {e}"))
            .module;
        let mut editor = Editor::new(module, path);
        editor.instrument = 1;
        editor.block = block;
        editor.colors[1] = Some(TRACK_COLORS[8].1);
        editor.track_names.insert(1, "Bass".into());
        editor.colors[3] = Some(TRACK_COLORS[15].1);
        editor.show(screen);
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(1400.0, 860.0))
            .wgpu()
            .build_ui_state(|ui, editor: &mut Editor| editor.draw(ui), editor);
        // A fixed number of frames: the grid asks to be drawn again while it follows the cursor.
        harness.run_steps(4);
        std::fs::create_dir_all("target/screens").unwrap();
        harness
            .render()
            .unwrap()
            .save(format!("target/screens/{out}.png"))
            .unwrap();
    }

    #[test]
    #[ignore]
    fn screens() {
        use instruments::Screen::{Instruments, Tracker};
        shot("303 Dream (Final Rmx).med", 8, Tracker, "tracker_303");
        shot("Acid Machine.med", 3, Tracker, "tracker_acid");
        shot("Afterlife.med", 4, Tracker, "tracker_afterlife");
        shot(
            "303 Dream (Final Rmx).med",
            0,
            Instruments,
            "instruments_303",
        );
        shot("Afterlife.med", 0, Instruments, "instruments_afterlife");
    }
}
