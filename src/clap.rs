// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! CLAP instruments: the MIDI instruments of a song played by a plugin, through
//! [clack-host](https://github.com/prokopyl/clack).
//!
//! A loaded plugin is in two halves, as CLAP has it: [`Synth`], shaped like [`crate::vst3::Synth`],
//! which the audio thread may have, and [`Plugin`], which stays on the main thread for the
//! plugin's state and window. The synth is handed messages at their sample offset within a piece
//! of at most [`SCRATCH`] frames. What they go as is the plugin's to say: MIDI 2.0 if it takes
//! that, MIDI 1.0 if not, and CLAP's own notes for one that takes neither. The host has no
//! parameters, no timers and no file descriptors.

use std::cell::RefCell;
use std::ffi::CStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::Arc;

use clack_extensions::gui::{
    GuiApiType, GuiConfiguration, GuiSize, HostGui, HostGuiImpl, PluginGui,
};
use clack_extensions::note_ports::{
    HostNotePorts, HostNotePortsImpl, NoteDialect, NoteDialects, NotePortInfoBuffer,
    NotePortRescanFlags, PluginNotePorts,
};
use clack_extensions::state::{HostState, HostStateImpl, PluginState};
use clack_host::events::event_types::{
    Midi2Event, MidiEvent, MidiSysExEvent, NoteChokeEvent, NoteOffEvent, NoteOnEvent,
};
use clack_host::events::Match;
use clack_host::plugin::PluginDescriptor;
use clack_host::prelude::*;

use crate::limits::{DUMPS, EVENTS, PIECE as SCRATCH};
use crate::midi::{MidiSink, Voice};
use crate::plugin::{Dumps, Found, Info, State};
use crate::ump::{as_midi1, Packet, Upgrade};

struct Host;

/// What the plugin asks of the host, which it may from any thread: noted here, and done by
/// [`Plugin::serve`] and [`Plugin::serve_window`] on the main thread.
#[derive(Default)]
struct Shared {
    callback: AtomicBool,
    /// The size asked for its window, packed; 0 for none.
    resize: AtomicU64,
    hide: AtomicBool,
}

impl<'a> SharedHandler<'a> for Shared {
    // Only wanted by a plugin whose latency or ports change, and neither is used here.
    fn request_restart(&self) {}
    // It is always processing.
    fn request_process(&self) {}
    fn request_callback(&self) {
        self.callback.store(true, Relaxed);
    }
}

impl HostGuiImpl for Shared {
    fn resize_hints_changed(&self) {}

    fn request_resize(&self, size: GuiSize) -> Result<(), HostError> {
        self.resize.store(size.pack_to_u64(), Relaxed);
        Ok(())
    }

    fn request_show(&self) -> Result<(), HostError> {
        Ok(())
    }

    fn request_hide(&self) -> Result<(), HostError> {
        self.hide.store(true, Relaxed);
        Ok(())
    }

    fn closed(&self, _: bool) {
        self.hide.store(true, Relaxed);
    }
}

impl HostHandlers for Host {
    type Shared<'a> = Shared;
    type MainThread<'a> = Main;
    type AudioProcessor<'a> = ();

    fn declare_extensions(builder: &mut HostExtensions<Self>, _: &Shared) {
        builder
            .register::<HostNotePorts>()
            .register::<HostState>()
            .register::<HostGui>();
    }
}

struct Main;

impl<'a> MainThreadHandler<'a> for Main {}

impl HostStateImpl for Main {
    /// Whether its sound changed is told by comparing states, as with VST3.
    fn mark_dirty(&self) {}
}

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

/// The folders CLAP plugins are kept in, by the convention `clap/entry.h` publishes.
pub fn folders() -> Vec<PathBuf> {
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let mut found: Vec<PathBuf> = std::env::var_os("CLAP_PATH")
        .map(|paths| std::env::split_paths(&paths).collect())
        .unwrap_or_default();
    let usual = if cfg!(target_os = "macos") {
        [
            Some("/Library/Audio/Plug-Ins/CLAP".into()),
            var("HOME").map(|h| h.join("Library/Audio/Plug-Ins/CLAP")),
        ]
    } else if cfg!(windows) {
        [
            var("CommonProgramFiles").map(|p| p.join("CLAP")),
            var("LOCALAPPDATA").map(|p| p.join(r"Programs\Common\CLAP")),
        ]
    } else {
        [
            Some("/usr/lib/clap".into()),
            var("HOME").map(|h| h.join(".clap")),
        ]
    };
    found.extend(usual.into_iter().flatten());
    found.retain(|f| f.is_absolute());
    found
}

/// Every `.clap` under `dir`, sorted, vendors' folders included.
fn files(dir: &Path, depth: u8, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        if path.extension().is_some_and(|e| e == "clap") {
            out.push(path);
        } else if depth < 4 && path.is_dir() {
            files(&path, depth + 1, out);
        }
    }
}

/// Hand every installed CLAP instrument to `found`. Loads each file, in this process: see
/// [`crate::plugin::scan_isolated`].
pub fn instruments(found: &mut dyn FnMut(Found)) {
    let mut paths = Vec::new();
    for folder in folders() {
        files(&folder, 0, &mut paths);
    }
    for path in paths {
        // SAFETY: loading a plugin library runs its code; that is what a scan is.
        let Ok(entry) = (unsafe { PluginEntry::load(&path) }) else {
            continue;
        };
        let Some(factory) = entry.get_plugin_factory() else {
            continue;
        };
        for descriptor in factory.plugin_descriptors().filter(|d| is_instrument(d)) {
            let info = info(descriptor);
            // A tab or a line's end in a name would spoil the list.
            let plain = |s: &str| s.replace(char::is_control, " ");
            found(Found {
                name: plain(&info.name),
                vendor: plain(&info.vendor),
                path: path.to_string_lossy().into_owned(),
                uid: info.uid,
            });
        }
    }
}

fn is_instrument(descriptor: &PluginDescriptor) -> bool {
    descriptor.features().any(|f| f == c"instrument")
}

fn info(descriptor: &PluginDescriptor) -> Info {
    let text = |t: Option<&CStr>| t.map_or(String::new(), |t| t.to_string_lossy().into_owned());
    Info {
        name: text(descriptor.name()),
        vendor: text(descriptor.vendor()),
        version: text(descriptor.version()),
        uid: text(descriptor.id()),
    }
}

/// Load a plugin of the `.clap` file at `path` and start it processing at `rate`: the one with
/// this `id`, or the first instrument there, or failing that the first plugin. On the main thread.
pub fn load(
    path: impl AsRef<Path>,
    id: Option<&str>,
    rate: u32,
) -> Result<(Plugin, Synth), String> {
    // SAFETY: loading a plugin library runs its code; that is what was asked for.
    let entry = unsafe { PluginEntry::load(path.as_ref()) }.map_err(|e| e.to_string())?;
    let factory = entry.get_plugin_factory().ok_or("no plugin factory")?;
    let descriptor = match id {
        Some(id) => factory
            .plugin_descriptors()
            .find(|d| d.id().is_some_and(|i| i.to_bytes() == id.as_bytes()))
            .ok_or_else(|| format!("the file holds no plugin {id}"))?,
        None => factory
            .plugin_descriptors()
            .find(|d| is_instrument(d))
            .or(factory.plugin_descriptors().next())
            .ok_or("the file holds no plugin")?,
    };
    let info = info(descriptor);
    let id = descriptor
        .id()
        .ok_or("the plugin has no identifier")?
        .to_owned();
    let host = HostInfo::new("Rocktamed", "Helio Castro", "", env!("CARGO_PKG_VERSION"))
        .map_err(|e| e.to_string())?;
    let mut instance =
        PluginInstance::<Host>::new(|_| Shared::default(), |_| Main, &entry, &id, &host)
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
    let synth = Synth {
        processor,
        stop: Arc::new(AtomicBool::new(false)),
        in_ports: AudioPorts::with_capacity(2, 1),
        out_ports: AudioPorts::with_capacity(2, 1),
        silence: [vec![0.0; SCRATCH], vec![0.0; SCRATCH]],
        audio: [vec![0.0; SCRATCH], vec![0.0; SCRATCH]],
        input: EventBuffer::with_capacity(EVENTS + DUMPS),
        sent: EventBuffer::with_capacity(EVENTS),
        events: Vec::with_capacity(EVENTS),
        dumps: Dumps::new(),
        dialect,
        upgrade: Upgrade::default(),
        channels: 0xFFFF,
        frame: 0,
        steady: 0,
    };
    let plugin = Plugin {
        instance: Some(instance),
        info,
        window: None,
    };
    Ok((plugin, synth))
}

thread_local! {
    /// Instances whose plugin is done with here while the audio thread still has its other half.
    /// clack leaks one dropped like that, as it may only be destroyed on the main thread.
    static LEAVING: RefCell<Vec<PluginInstance<Host>>> = const { RefCell::new(Vec::new()) };
}

/// Destroy every plugin on its way out that the audio thread has let go of. On the main thread.
pub fn bury() {
    // Taken out first: destroying a plugin runs its code.
    let mut leaving = LEAVING.take();
    leaving.retain_mut(|i| i.try_deactivate() == Err(PluginInstanceError::StillActivatedPlugin));
    LEAVING.with_borrow_mut(|l| l.append(&mut leaving));
}

/// A loaded plugin's half on the main thread: its state and its window.
pub struct Plugin {
    /// Always there, until the plugin is dropped.
    instance: Option<PluginInstance<Host>>,
    info: Info,
    window: Option<window::Window>,
}

impl Drop for Plugin {
    fn drop(&mut self) {
        self.close();
        LEAVING.with_borrow_mut(|l| l.extend(self.instance.take()));
        bury();
    }
}

impl Plugin {
    pub fn info(&self) -> &Info {
        &self.info
    }

    fn handle(&mut self) -> Result<PluginMainThreadHandle<'_>, String> {
        let instance = self.instance.as_mut().ok_or("the plugin is gone")?;
        Ok(instance.plugin_handle())
    }

    /// What it remembers now.
    pub fn state(&mut self) -> Result<State, String> {
        let plugin = self.handle()?;
        let state = plugin
            .get_extension::<PluginState>()
            .ok_or("it keeps no state")?;
        let mut component = Vec::new();
        state
            .save(&plugin, &mut component)
            .map_err(|e| e.to_string())?;
        Ok(State {
            component,
            controller: None,
        })
    }

    pub fn restore(&mut self, state: &State) -> Result<(), String> {
        let plugin = self.handle()?;
        let extension = plugin
            .get_extension::<PluginState>()
            .ok_or("it keeps no state")?;
        extension
            .load(&plugin, &mut state.component.as_slice())
            .map_err(|e| e.to_string())
    }

    /// Give it the time on the main thread it asked for.
    pub fn serve(&mut self) {
        let Some(instance) = &mut self.instance else {
            return;
        };
        if instance.access_shared_handler(|s| s.callback.swap(false, Relaxed)) {
            instance.call_on_main_thread_callback();
        }
    }

    /// Open its window: one of ours with the plugin's view inside, or the plugin's own where only
    /// that can be had.
    pub fn open(&mut self) -> Result<(), String> {
        self.close();
        let title = format!("{} - CLAP", self.info.name);
        let plugin = self.handle()?;
        let gui = plugin
            .get_extension::<PluginGui>()
            .ok_or("it has no window")?;
        let api_type = GuiApiType::default_for_current_platform().ok_or("no windows here")?;
        let way = |is_floating| GuiConfiguration {
            api_type,
            is_floating,
        };
        let floating = !(window::EMBEDS && gui.is_api_supported(&plugin, way(false)));
        if floating && !gui.is_api_supported(&plugin, way(true)) {
            return Err("it has no window that can be shown on this system".into());
        }
        gui.create(&plugin, way(floating))
            .map_err(|e| e.to_string())?;
        let size = gui.get_size(&plugin).unwrap_or(GuiSize {
            width: 800,
            height: 600,
        });
        let shown = (|| {
            let window = if floating {
                if let Ok(title) = std::ffi::CString::new(title) {
                    gui.suggest_title(&plugin, &title);
                }
                window::Window::default()
            } else {
                let window = window::Window::new(&title, size)?;
                // SAFETY: the window is kept in `self.window`, and `close` destroys the plugin's
                // view before it. On an error here the view is destroyed below, and the window
                // is still in `shown`'s way out.
                unsafe { gui.set_parent(&plugin, window.parent()) }
                    .map_err(|e| (e.to_string(), Some(window.clone())))?;
                window
            };
            // Some have nothing to show an embedded view with, and it is there anyway.
            match gui.show(&plugin) {
                Err(e) if floating => Err((e.to_string(), None)),
                _ => Ok(window),
            }
        })();
        match shown {
            Ok(window) => {
                window.show();
                self.window = Some(window);
                Ok(())
            }
            Err((e, window)) => {
                gui.destroy(&plugin);
                drop(window);
                Err(e)
            }
        }
    }

    /// Give the window the size the plugin asked for. `false` once the window is closed.
    pub fn serve_window(&mut self) -> bool {
        self.serve();
        let (Some(window), Some(instance)) = (&self.window, &self.instance) else {
            return false;
        };
        let size = instance.access_shared_handler(|s| s.resize.swap(0, Relaxed));
        if size != 0 {
            window.resize(GuiSize::unpack_from_u64(size));
        }
        !window.closed() && !instance.access_shared_handler(|s| s.hide.load(Relaxed))
    }

    /// Close its window, if it is open.
    pub fn close(&mut self) {
        let Some(window) = self.window.take() else {
            return;
        };
        if let Ok(plugin) = self.handle() {
            if let Some(gui) = plugin.get_extension::<PluginGui>() {
                let _ = gui.hide(&plugin);
                gui.destroy(&plugin);
            }
        }
        window.close();
        if let Some(instance) = &self.instance {
            instance.access_shared_handler(|s| {
                s.hide.store(false, Relaxed);
                s.resize.store(0, Relaxed);
            });
        }
    }
}

/// The window a plugin's view goes into.
#[cfg(target_os = "macos")]
mod window {
    use clack_extensions::gui::{GuiApiType, GuiSize};
    use objc2::{rc::Retained, MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{NSApplication, NSBackingStoreType, NSView, NSWindow, NSWindowStyleMask};
    use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

    pub const EMBEDS: bool = true;

    /// Empty for a plugin with a window of its own.
    #[derive(Clone, Default)]
    pub struct Window(Option<(Retained<NSWindow>, Retained<NSView>)>);

    fn rect(size: GuiSize) -> NSRect {
        let size = NSSize::new(size.width as f64, size.height as f64);
        NSRect::new(NSPoint::new(0.0, 0.0), size)
    }

    impl Window {
        pub fn new(title: &str, size: GuiSize) -> Result<Self, (String, Option<Self>)> {
            let main = MainThreadMarker::new()
                .ok_or_else(|| ("not on the main thread".to_string(), None))?;
            let style = NSWindowStyleMask::Titled
                | NSWindowStyleMask::Closable
                | NSWindowStyleMask::Miniaturizable;
            // SAFETY: a plain window, made on the main thread.
            let window = unsafe {
                NSWindow::initWithContentRect_styleMask_backing_defer(
                    NSWindow::alloc(main),
                    rect(size),
                    style,
                    NSBackingStoreType::Buffered,
                    false,
                )
            };
            // SAFETY: closing it must not release it, as `Retained` does.
            unsafe { window.setReleasedWhenClosed(false) };
            window.setTitle(&NSString::from_str(title));
            let view = NSView::initWithFrame(NSView::alloc(main), rect(size));
            if let Some(content) = window.contentView() {
                content.addSubview(&view);
            }
            Ok(Window(Some((window, view))))
        }

        pub fn parent(&self) -> clack_extensions::gui::Window<'static, '_> {
            let view = self
                .0
                .as_ref()
                .map_or(std::ptr::null(), |(_, view)| Retained::as_ptr(view));
            clack_extensions::gui::Window::from_generic_ptr(GuiApiType::COCOA, view as *mut _)
        }

        pub fn show(&self) {
            if let Some((window, _)) = &self.0 {
                window.center();
                window.makeKeyAndOrderFront(None);
            }
        }

        pub fn resize(&self, size: GuiSize) {
            if let Some((window, view)) = &self.0 {
                view.setFrame(rect(size));
                window.setContentSize(rect(size).size);
            }
        }

        /// Whether the user closed it. A minimised window is not to be seen either, nor is any of
        /// a hidden program's.
        pub fn closed(&self) -> bool {
            let hidden = |main| NSApplication::sharedApplication(main).isHidden();
            self.0.as_ref().is_some_and(|(window, _)| {
                !window.isVisible()
                    && !window.isMiniaturized()
                    && !MainThreadMarker::new().is_some_and(hidden)
            })
        }

        pub fn close(&self) {
            if let Some((window, _)) = &self.0 {
                window.close();
            }
        }
    }
}

/// Elsewhere only plugins with a window of their own can show it.
#[cfg(not(target_os = "macos"))]
mod window {
    use clack_extensions::gui::{GuiApiType, GuiSize};

    pub const EMBEDS: bool = false;

    #[derive(Clone, Default)]
    pub struct Window;

    impl Window {
        pub fn new(_: &str, _: GuiSize) -> Result<Self, (String, Option<Self>)> {
            Err(("no window to put it in".into(), None))
        }

        pub fn parent(&self) -> clack_extensions::gui::Window<'static, '_> {
            clack_extensions::gui::Window::from_generic_ptr(GuiApiType::X11, std::ptr::null_mut())
        }

        pub fn show(&self) {}
        pub fn resize(&self, _: GuiSize) {}
        pub fn close(&self) {}

        pub fn closed(&self) -> bool {
            false
        }
    }
}

/// A message on its way to the plugin.
#[derive(Clone, Copy)]
enum Message {
    Bytes([u8; 3]),
    Packet([u32; 2]),
}

/// A loaded plugin's half that sounds. It may go to the audio thread.
pub struct Synth {
    processor: PluginAudioProcessor<Host>,
    /// Set by the UI to silence the plugin at its next piece.
    stop: Arc<AtomicBool>,
    in_ports: AudioPorts,
    out_ports: AudioPorts,
    silence: [Vec<f32>; 2],
    audio: [Vec<f32>; 2],
    input: EventBuffer,
    sent: EventBuffer,
    events: Vec<(u64, Message)>,
    dumps: Dumps,
    dialect: NoteDialect,
    upgrade: Upgrade,
    /// The MIDI channels this plugin plays, one bit each.
    channels: u16,
    /// Frames played since [`Synth::reset`]: where the next piece starts in the player's count.
    frame: u64,
    /// Frames played since it was loaded, which CLAP wants never to go back.
    steady: u64,
}

impl Synth {
    /// Play only `channels`, one bit per MIDI channel (bit 0 is channel 1).
    pub fn set_channels(&mut self, channels: u16) {
        self.channels = channels;
    }

    pub fn stopper(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.stop)
    }

    /// Silence the plugin before a new player starts on it: every note off, every sound off, on
    /// all sixteen channels, sent with the next piece.
    pub fn reset(&mut self) {
        self.frame = 0;
        self.upgrade = Upgrade::default();
        self.dumps.clear();
        self.quiet();
    }

    fn quiet(&mut self) {
        self.events.clear();
        for channel in 0..16u8 {
            self.message(self.frame, &[0xB0 | channel, 123, 0]);
            self.message(self.frame, &[0xB0 | channel, 120, 0]);
        }
    }

    fn push(&mut self, frame: u64, message: Message) {
        if self.events.len() < EVENTS {
            self.events.push((frame, message));
        }
    }

    /// A channel message, in the form the plugin takes.
    fn message(&mut self, frame: u64, message: &[u8]) {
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
}

impl Voice for Synth {
    fn play(&mut self, piece: &mut [f32]) {
        if self.stop.swap(false, Relaxed) {
            self.quiet();
        }
        for piece in piece.chunks_mut(SCRATCH * 2) {
            let start = self.frame;
            let frames = piece.len() / 2;
            if frames == 0 {
                continue;
            }
            self.frame += frames as u64;
            self.input.clear();
            // CLAP wants its events in order of time. Dumps go before the notes of the same
            // moment: a dump sets a sound up for what follows.
            let mut dumps = self.dumps.iter().peekable();
            let mut dumps_until = |input: &mut EventBuffer, until: u32| {
                while let Some((frame, bytes)) =
                    dumps.next_if(|(f, _)| crate::midi::offset(*f, start, frames) <= until)
                {
                    let at = crate::midi::offset(frame, start, frames);
                    // SAFETY: the bytes stay where they are until `dumps` is cleared, which is
                    // after the plugin has read them.
                    input.push(&unsafe { MidiSysExEvent::new(at, 0, bytes) });
                }
            };
            for (frame, message) in self.events.drain(..) {
                let at = crate::midi::offset(frame, start, frames);
                dumps_until(&mut self.input, at);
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
            dumps_until(&mut self.input, u32::MAX);
            drop(dumps);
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
            self.sent.clear();
            let processed = self.processor.as_started_mut().map(|started| {
                started.process(
                    &input_audio,
                    &mut output_audio,
                    &InputEvents::from_buffer(&self.input),
                    &mut OutputEvents::from_buffer(&mut self.sent),
                    Some(self.steady),
                    None,
                )
            });
            // Before the dumps its events point into.
            self.input.clear();
            self.dumps.clear();
            self.steady += frames as u64;
            if !matches!(processed, Ok(Ok(_))) {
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
        match message.first() {
            // A MIDI dump goes to the plugin whole, whichever channels it plays, as down a cable.
            Some(0xF0) => {
                self.dumps.push(frame, message);
            }
            Some(0x80..0xF0) if crate::midi::on(self.channels, message) => {
                self.message(frame, message)
            }
            _ => {}
        }
    }

    fn packet(&mut self, frame: u64, packet: &Packet) {
        if self.dialect != NoteDialect::Midi2 {
            as_midi1(packet, |message| self.event(frame, message));
        } else if self.channels >> (packet.pair()[0] >> 16 & 0x0F) & 1 != 0 {
            self.push(frame, Message::Packet(packet.pair()));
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
