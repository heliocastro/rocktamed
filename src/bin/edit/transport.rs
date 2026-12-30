// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Playback for the editor.
//!
//! The player lives on the audio thread and the UI never touches it. Position comes back through
//! one atomic that the callback stores and the UI loads — wait-free in both directions, which is
//! what `PLAN.md` requires of anything the realtime callback is involved in. Starting playback
//! builds a stream; stopping drops it.
//!
//! Notes played live, from a MIDI keyboard, are the one thing that has to reach a running stream,
//! and they go through [`Live`]: a fixed ring of atomics, one writer and one reader, so neither
//! side waits. While a keyboard is connected the stream stays open with the song stopped
//! ([`Transport::listen`]), because a live note needs something to play it.

use std::sync::atomic::{
    AtomicBool, AtomicI8, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering,
};
use std::sync::Arc;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use rocktamed::limits::{LIVE, TAKE_SAMPLES as TAKE_MAX};
#[cfg(any(feature = "sf2", feature = "plugins"))]
use rocktamed::limits::{PENDING, SLOTS};
use rocktamed::midi::{MidiSink, Voice};
use rocktamed::mmd::Module;
use rocktamed::replay::{Player, Playhead};

/// `u64::MAX` means "not playing", which no real playhead can encode.
const IDLE: u64 = u64::MAX;

/// The MIDI key that plays C-3. Fixed: a keyboard has octave buttons of its own, and tying it to
/// the editor's octave (which a digit typed in the note column changes) moved it out from under
/// the player.
pub const C3_KEY: i16 = 48;

/// Append `data` to `samples` until it holds `cap`, returning whether anything was dropped.
fn extend_capped(samples: &mut Vec<f32>, data: &[f32], cap: usize) -> bool {
    let take = cap.saturating_sub(samples.len()).min(data.len());
    samples.extend_from_slice(&data[..take]);
    take < data.len()
}

/// A block the editor asks a running stream to move to when the block it plays ends. One atomic,
/// written by the UI and taken by the audio callback once per buffer: the latest press wins, so a
/// second pad pressed before the block ends replaces the first and nothing is dropped for want of
/// room.
pub struct NextBlock(AtomicU32);

impl Default for NextBlock {
    fn default() -> Self {
        NextBlock(AtomicU32::new(Self::NONE))
    }
}

impl NextBlock {
    const NONE: u32 = u32::MAX;

    /// A pad was pressed: `block` plays next.
    #[allow(dead_code)] // the pads window (PLAN.md Phase 9 step 3) is its first caller
    pub fn request(&self, block: u16) {
        self.0.store(block.into(), Ordering::Relaxed);
    }

    /// Take the block asked for, if any, emptying the slot. The audio callback's only call.
    pub fn take(&self) -> Option<u16> {
        let at = self.0.swap(Self::NONE, Ordering::Relaxed);
        (at != Self::NONE).then_some(at as u16)
    }
}

/// Notes on their way from the MIDI thread to the audio thread, and what the UI says they play.
pub struct Live {
    ring: [[AtomicU64; 2]; LIVE],
    written: AtomicUsize,
    read: AtomicUsize,
    /// The instrument slot a note plays, 1-based: the editor's current instrument.
    pub slot: AtomicU8,
    /// Semitones added to every key. A SoundFont preset sounds at its own pitch on its root key,
    /// which is anywhere — GeneticFailure's SONAR has it on 72, its "Samples" on 48 — so where a
    /// keyboard sounds right is the user's to set, not ours.
    pub transpose: AtomicI8,
    /// Notes received and the last key, for the toolbar: whether the keyboard gets through at
    /// all is the first thing to know when nothing sounds.
    pub received: AtomicUsize,
    pub last_key: AtomicU8,
}

impl Default for Live {
    fn default() -> Self {
        Live {
            ring: std::array::from_fn(|_| [AtomicU64::new(0), AtomicU64::new(0)]),
            written: AtomicUsize::new(0),
            read: AtomicUsize::new(0),
            slot: AtomicU8::new(1),
            transpose: AtomicI8::new(0),
            received: AtomicUsize::new(0),
            last_key: AtomicU8::new(0),
        }
    }
}

/// A live note as it crosses: on or off, the MIDI key, its velocity, and — fixed when the key
/// went down, so changing instrument does not change a held note — the slot and MED note. The
/// note can fall outside 1-63: what that means is the player's to decide, per instrument.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Key {
    pub on: bool,
    pub key: u8,
    pub velocity: u8,
    pub slot: u8,
    pub note: i16,
    /// The velocity in 16 bits, from a MIDI 2.0 keyboard, a release's too; 0 from any other.
    pub fine: u16,
    /// Anything else the keyboard sent — a controller, pitch bend, a program change, pressure —
    /// for the instrument in `slot` to have. `on`, `key` and the rest mean nothing then.
    pub message: Option<[u8; 3]>,
    /// The same from a MIDI 2.0 keyboard: a message's two words.
    pub packet: Option<[u32; 2]>,
}

impl Key {
    fn pack(self) -> [u64; 2] {
        if let Some([first, second]) = self.packet {
            let head = u64::from_le_bytes([3, 0, 0, self.slot, 0, 0, 0, 0]);
            return [head, (first as u64) << 32 | second as u64];
        }
        if let Some([status, first, second]) = self.message {
            let head = u64::from_le_bytes([2, status, first, self.slot, second, 0, 0, 0]);
            return [head, 0];
        }
        let [low, high] = self.note.to_le_bytes();
        let head = u64::from_le_bytes([
            self.on as u8,
            self.key,
            self.velocity,
            self.slot,
            low,
            high,
            0,
            0,
        ]);
        [head, self.fine as u64]
    }

    fn unpack([head, tail]: [u64; 2]) -> Self {
        let [tag, key, velocity, slot, low, high, ..] = head.to_le_bytes();
        if tag == 3 {
            return Key {
                slot,
                packet: Some([(tail >> 32) as u32, tail as u32]),
                ..Key::default()
            };
        }
        if tag == 2 {
            return Key {
                slot,
                message: Some([key, velocity, low]),
                ..Key::default()
            };
        }
        Key {
            on: tag != 0,
            key,
            velocity,
            slot,
            note: i16::from_le_bytes([low, high]),
            fine: tail as u16,
            ..Key::default()
        }
    }
}

impl Live {
    /// A key went down.
    pub fn note_on(&self, key: u8, velocity: u8) {
        self.note_on_fine(key, velocity, 0);
    }

    /// A key of a MIDI 2.0 keyboard went down, its velocity in 7 bits and in 16.
    pub fn note_on_fine(&self, key: u8, velocity: u8, fine: u16) {
        self.received.fetch_add(1, Ordering::Relaxed);
        self.last_key.store(key, Ordering::Relaxed);
        let note = key as i16 + self.transpose.load(Ordering::Relaxed) as i16 - C3_KEY + 25;
        self.push(Key {
            on: true,
            key,
            velocity,
            slot: self.slot.load(Ordering::Relaxed),
            note,
            fine,
            ..Key::default()
        });
    }

    /// Any message of a MIDI 2.0 keyboard but a note, for the current instrument.
    #[cfg_attr(not(feature = "midi-input"), allow(dead_code))]
    pub fn packet(&self, words: [u32; 2]) {
        self.push(Key {
            slot: self.slot.load(Ordering::Relaxed),
            packet: Some(words),
            ..Key::default()
        });
    }

    /// Any other channel message from the keyboard, for the current instrument.
    #[cfg_attr(not(feature = "midi-input"), allow(dead_code))]
    pub fn message(&self, message: [u8; 3]) {
        self.push(Key {
            slot: self.slot.load(Ordering::Relaxed),
            message: Some(message),
            ..Key::default()
        });
    }

    pub fn note_off(&self, key: u8) {
        self.note_off_fine(key, 0);
    }

    /// A key of a MIDI 2.0 keyboard was let go, at this velocity.
    pub fn note_off_fine(&self, key: u8, fine: u16) {
        self.push(Key {
            key,
            fine,
            ..Key::default()
        });
    }

    /// One writer only — the MIDI input thread for [`Transport::live`], the UI for
    /// [`Transport::screen`]. A full ring drops the note rather than wait.
    fn push(&self, key: Key) {
        let at = self.written.load(Ordering::Relaxed);
        if at - self.read.load(Ordering::Acquire) >= LIVE {
            return;
        }
        for (cell, half) in self.ring[at % LIVE].iter().zip(key.pack()) {
            cell.store(half, Ordering::Relaxed);
        }
        self.written.store(at + 1, Ordering::Release);
    }

    /// One reader only: the audio callback.
    pub fn pop(&self) -> Option<Key> {
        let at = self.read.load(Ordering::Relaxed);
        if at == self.written.load(Ordering::Acquire) {
            return None;
        }
        let key = Key::unpack(
            self.ring[at % LIVE]
                .each_ref()
                .map(|c| c.load(Ordering::Relaxed)),
        );
        self.read.store(at + 1, Ordering::Release);
        Some(key)
    }
}

#[derive(Default)]
pub struct Transport {
    stream: Option<cpal::Stream>,
    /// The open stream plays the song, rather than only listening for live notes.
    song: bool,
    head: Arc<AtomicU64>,
    pub live: Arc<Live>,
    /// Notes from the on-screen keyboard. A ring of their own, because a ring takes one writer
    /// and the UI is not the MIDI thread.
    pub screen: Arc<Live>,
    /// Where each live voice is in its sample, `slot << 32 | frame`, or `u64::MAX` for none:
    /// stored once per callback, loaded by the instrument window to draw it.
    voices: Arc<[AtomicU64; rocktamed::replay::JAM_VOICES]>,
    /// Song tracks silenced by mute and solo, one bit each, read by every callback so a change
    /// is heard while the song plays.
    pub silenced: Arc<AtomicU64>,
    /// The song's echo left out, read by every callback like `silenced`.
    pub dry: Arc<AtomicBool>,
    /// The block a pad pressed, for the running stream to take at its next buffer.
    next: Arc<NextBlock>,
    /// The output level, as the bits of an `f32` gain: read by every callback, so turning it is
    /// heard at once. See [`Transport::set_level`].
    level: Arc<AtomicU32>,
    /// The SoundFont instruments' synths, kept by the editor across streams so a font is not
    /// read again each time one opens, and the slots they play, one bit each. Read when a stream
    /// opens.
    #[cfg(feature = "sf2")]
    pub fonts: Vec<Arc<std::sync::Mutex<rocktamed::sf2::Synth>>>,
    #[cfg(feature = "sf2")]
    pub font_slots: u64,
    /// The plugin slots' instances, kept loaded by the editor across streams (loading one
    /// takes seconds), each with the MIDI channels it plays, one bit each. Read when a stream
    /// opens.
    #[cfg(feature = "plugins")]
    pub plugins: Vec<(Arc<std::sync::Mutex<rocktamed::plugin::Synth>>, u16)>,
    /// The MIDI devices the MIDI instruments play through, one per port in use, with the
    /// channels routed to each.
    #[cfg(feature = "midi-output")]
    pub devices: Vec<crate::midiout::Device>,
    /// The output picked, as cpal's device id (`coreaudio:…`, `alsa:…`); none follows the
    /// system's default, read again each time a stream opens.
    pub output: Option<String>,
    /// The input a take is recorded from, by the same kind of id (none: the system's default),
    /// and whether the next song played from its start records one.
    pub take_input: Option<String>,
    pub take_armed: bool,
    /// The song's take, stereo at the output's rate, and how many milliseconds earlier to play it.
    /// Heard with a song played from its start, unless muted or being recorded again.
    pub take: Option<Arc<[f32]>>,
    pub take_offset: i32,
    pub take_muted: bool,
    /// The input stream while it records, and what it has: the samples as the device gives them,
    /// its channels and its rate.
    input: Option<Recording>,
    /// A take the last stop finished, stereo, with its rate: the editor's to write.
    pub recorded: Option<(Vec<f32>, u32)>,
    /// Hear the take's input through the output, with the song, while a stream is open; and the
    /// input stream that feeds it.
    pub monitor: bool,
    monitoring: Option<cpal::Stream>,
}

/// An audio device as the picker lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    pub name: String,
}

/// Every output and input device of every audio system cpal was built with: on macOS the
/// CoreAudio devices Audio MIDI Setup shows, aggregate and multi-output ones included; on Linux
/// ALSA's. Devices whose id or name cannot be read are left out.
pub fn devices() -> (Vec<Device>, Vec<Device>) {
    let (mut outputs, mut inputs) = (Vec::new(), Vec::new());
    for host in cpal::available_hosts()
        .into_iter()
        .filter_map(|id| cpal::host_from_id(id).ok())
    {
        let list = |devices: Option<Vec<cpal::Device>>| {
            devices
                .unwrap_or_default()
                .into_iter()
                .filter_map(|d| {
                    Some(Device {
                        id: d.id().ok()?.to_string(),
                        name: d.description().ok()?.name().to_string(),
                    })
                })
                .collect::<Vec<_>>()
        };
        outputs.extend(list(host.output_devices().ok().map(Iterator::collect)));
        inputs.extend(list(host.input_devices().ok().map(Iterator::collect)));
    }
    (outputs, inputs)
}

/// The system's default output, by name, for the picker to say what "default" means now.
pub fn default_output() -> Option<String> {
    let device = cpal::default_host().default_output_device()?;
    Some(device.description().ok()?.name().to_string())
}

impl Transport {
    /// The output device to open: the one picked, or the system default when none was or the
    /// one picked is gone (unplugged, say), which `missing` reports.
    fn device(&self) -> Option<cpal::Device> {
        self.picked()
            .or_else(|| cpal::default_host().default_output_device())
    }

    fn picked(&self) -> Option<cpal::Device> {
        let id: cpal::DeviceId = self.output.as_ref()?.parse().ok()?;
        cpal::host_from_id(id.host()).ok()?.device_by_id(&id)
    }

    /// The output picked is not there, so the default plays instead.
    pub fn missing(&self) -> bool {
        self.output.is_some() && self.picked().is_none()
    }

    /// The output device's rate, which a plugin or a SoundFont synth has to be made at.
    pub fn device_rate(&self) -> Option<u32> {
        Some(self.device()?.default_output_config().ok()?.sample_rate())
    }

    pub fn is_playing(&self) -> bool {
        self.stream.is_some() && self.song
    }

    /// Set the output level, in dB. The editor plays louder than the original by default (see
    /// `OUTPUT` in the editor): the mixer's level is the Amiga's, about 10 dB under what a Mac
    /// plays music at.
    pub fn set_level(&self, db: f32) {
        self.level
            .store(10f32.powf(db / 20.0).to_bits(), Ordering::Relaxed);
    }

    /// A stream is open, playing the song or listening.
    pub fn is_open(&self) -> bool {
        self.stream.is_some()
    }

    /// The frames the live voices playing `slot` (1-based) have reached in its sample.
    pub fn sounding(&self, slot: u8) -> Vec<usize> {
        self.voices
            .iter()
            .map(|v| v.load(Ordering::Relaxed))
            .filter(|v| *v != u64::MAX && (v >> 32) as u8 == slot)
            .map(|v| (v & 0xFFFF_FFFF) as usize)
            .collect()
    }

    /// Where playback is, for another thread to ask.
    #[cfg(feature = "midi-input")]
    pub fn clock(&self) -> impl Fn() -> Option<Playhead> + Clone + Send + 'static {
        let head = Arc::clone(&self.head);
        move || unpack(head.load(Ordering::Relaxed))
    }

    pub fn playhead(&self) -> Option<Playhead> {
        unpack(self.head.load(Ordering::Relaxed))
    }

    /// A take is being recorded.
    pub fn is_recording(&self) -> bool {
        self.input.is_some()
    }

    /// The input a take records from: the one picked, or the system's default input.
    fn input_device(&self) -> Option<cpal::Device> {
        let picked = self.take_input.as_ref().and_then(|id| {
            let id: cpal::DeviceId = id.parse().ok()?;
            cpal::host_from_id(id.host()).ok()?.device_by_id(&id)
        });
        picked.or_else(|| cpal::default_host().default_input_device())
    }

    /// Open the input for monitoring: its stream, the ring it fills, and its rate.
    fn open_monitor(
        &self,
    ) -> Result<(cpal::Stream, Arc<crate::monitor::Ring>, u32), Box<dyn std::error::Error>> {
        let device = self.input_device().ok_or("no audio input device")?;
        let config = device.default_input_config()?;
        let (channels, rate) = (config.channels() as usize, config.sample_rate());
        // Half a second of room: far more than the reader's 20 ms cushion ever lets it hold.
        let ring = Arc::new(crate::monitor::Ring::new(rate as usize / 2));
        let filling = Arc::clone(&ring);
        let stream = device.build_input_stream(
            config.into(),
            move |data: &[f32], _| filling.push(data, channels),
            |e| eprintln!("monitor input error: {e}"),
            None,
        )?;
        stream.play()?;
        Ok((stream, ring, rate))
    }

    /// Start recording a take, beside a song stream about to start.
    fn record(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        let device = self.input_device().ok_or("no audio input device")?;
        let config = device.default_input_config()?;
        let (channels, rate) = (config.channels(), config.sample_rate());
        let samples = Arc::new(std::sync::Mutex::new(Vec::<f32>::new()));
        let capped = Arc::new(AtomicBool::new(false));
        let filling = Arc::clone(&samples);
        let full = Arc::clone(&capped);
        let stream = device.build_input_stream(
            config.into(),
            move |data: &[f32], _| {
                // The editor takes the lock only once the stream is gone, so this one never
                // waits. The buffer stops at TAKE_MAX: a take that long is already too long.
                if let Ok(mut samples) = filling.try_lock() {
                    if extend_capped(&mut samples, data, TAKE_MAX) {
                        full.store(true, Ordering::Relaxed);
                    }
                }
            },
            |e| eprintln!("input stream error: {e}"),
            None,
        )?;
        stream.play()?;
        self.input = Some(Recording {
            _stream: stream,
            samples,
            capped,
            channels,
            rate,
        });
        Ok(())
    }

    pub fn stop(&mut self) {
        self.monitoring = None;
        if let Some(recording) = self.input.take() {
            let rate = recording.rate;
            let channels = recording.channels as usize;
            drop(recording._stream);
            if recording.capped.load(Ordering::Relaxed) {
                eprintln!("take reached its 128 MiB cap; the rest of the recording was dropped");
            }
            let samples =
                std::mem::take(&mut *recording.samples.lock().unwrap_or_else(|e| e.into_inner()));
            if !samples.is_empty() {
                self.recorded = Some((rocktamed::take::stereo(&samples, channels), rate));
            }
        }
        // A device keeps sounding what the player no longer plays.
        #[cfg(feature = "midi-output")]
        if self.stream.is_some() {
            for device in &self.devices {
                device.silence();
            }
        }
        self.stream = None;
        for voice in self.voices.iter() {
            voice.store(u64::MAX, Ordering::Relaxed);
        }
        self.head.store(IDLE, Ordering::Relaxed);
        self.next.take();
    }

    /// The block a pad pressed: the running stream moves to it when the block playing ends. The
    /// latest press wins; the player ignores it unless a block is being played.
    #[allow(dead_code)] // the pads window (PLAN.md Phase 9 step 3) is its first caller
    pub fn next_block(&self, block: u16) {
        self.next.request(block);
    }

    /// Play the song from `from`, a position in its order.
    pub fn play(&mut self, module: Module, from: usize) -> Result<(), Box<dyn std::error::Error>> {
        self.start(module, true, None, from)
    }

    /// Play one block, looped, instead of the song.
    pub fn play_block(
        &mut self,
        module: Module,
        block: u16,
    ) -> Result<(), Box<dyn std::error::Error>> {
        self.start(module, true, Some(block), 0)
    }

    /// Open the stream with the song stopped, to play live notes only.
    pub fn listen(&mut self, module: Module) -> Result<(), Box<dyn std::error::Error>> {
        self.start(module, false, None, 0)
    }

    fn start(
        &mut self,
        module: Module,
        song: bool,
        block: Option<u16>,
        from: usize,
    ) -> Result<(), Box<dyn std::error::Error>> {
        self.stop();
        let device = self.device().ok_or("no audio output device")?;
        let config = device.default_output_config()?;
        let channels = config.channels() as usize;
        let rate = config.sample_rate();
        #[cfg(feature = "midi-output")]
        let dumps: Arc<[Arc<[u8]>]> = {
            let dumps = module.midi_dumps.iter();
            dumps.map(|d| Arc::from(&d.data[..])).collect()
        };
        let from_the_start = song && block.is_none() && from == 0;
        let take = self
            .take
            .clone()
            .filter(|_| from_the_start && !self.take_muted && !self.take_armed);
        let take_shift = self.take_offset as i64 * rate as i64 / 1000;
        let mut player = Player::new(module, rate);
        match block {
            Some(block) => player.play_block(block),
            None => player.start_at(from),
        }
        if !song {
            player.stop();
        }
        let live = Arc::clone(&self.live);
        let screen = Arc::clone(&self.screen);
        let voices = Arc::clone(&self.voices);
        let silenced = Arc::clone(&self.silenced);
        let dry = Arc::clone(&self.dry);
        let level = Arc::clone(&self.level);
        // Monitoring: the input's own stream fills a ring the output reads, converting the
        // rate. Opened before the output, so the cushion is filling when it starts. An input that
        // will not open is said and left out; the song plays without it.
        let mut monitor = None;
        if self.monitor {
            match self.open_monitor() {
                Ok((stream, ring, rate)) => {
                    self.monitoring = Some(stream);
                    monitor = Some((
                        ring,
                        crate::monitor::Reader::new(rate, config.sample_rate()),
                    ));
                }
                Err(e) => eprintln!("cannot monitor the input: {e}"),
            }
        }
        #[cfg(feature = "plugins")]
        let plugins: Vec<_> = self
            .plugins
            .iter()
            .map(|(plugin, channels)| {
                // The old stream is gone, so nothing else holds the lock.
                if let Ok(mut synth) = plugin.lock() {
                    synth.reset();
                    synth.set_channels(*channels);
                }
                Arc::clone(plugin)
            })
            .collect();
        #[cfg(feature = "sf2")]
        let fonts = self.fonts.clone();
        #[cfg(feature = "sf2")]
        let hears: Vec<rocktamed::sf2::Hears> = fonts
            .iter()
            .map(|font| {
                // The old stream is gone, so nothing else holds the lock.
                let mut synth = font.lock().unwrap_or_else(|e| e.into_inner());
                synth.reset();
                synth.hears()
            })
            .collect();
        #[cfg(feature = "sf2")]
        player.set_font_slots(self.font_slots);
        #[cfg(feature = "midi-output")]
        let mut devices = self.devices.clone();
        #[cfg(feature = "midi-output")]
        for device in &mut devices {
            device.dumps = Arc::clone(&dumps);
        }
        #[cfg(feature = "plugins")]
        let mut plugin_pending: Vec<Pending> = (0..plugins.len()).map(|_| Pending::new()).collect();
        #[cfg(feature = "sf2")]
        let mut font_pending: Vec<Pending> = (0..fonts.len()).map(|_| Pending::new()).collect();
        let head = Arc::clone(&self.head);
        let next = Arc::clone(&self.next);
        let mut scratch = vec![0.0f32; 8192 * 2];

        let stream = device.build_output_stream(
            config.into(),
            move |out: &mut [f32], _info: &cpal::OutputCallbackInfo| {
                // When this buffer is heard, by the output's own reckoning.
                #[cfg(feature = "midi-output")]
                let clock = {
                    let time = _info.timestamp();
                    crate::midiout::Clock {
                        frame: player.frames_rendered(),
                        at: std::time::Instant::now()
                            + time.playback.saturating_duration_since(time.callback),
                        rate,
                    }
                };
                player.set_silenced(silenced.load(Ordering::Relaxed));
                player.set_echo(!dry.load(Ordering::Relaxed));
                if let Some(block) = next.take() {
                    player.next_block(block);
                }
                while let Some(key) = live.pop().or_else(|| screen.pop()) {
                    if let Some(message) = key.message {
                        player.jam_message(key.slot, message);
                    } else if let Some(words) = key.packet {
                        player.jam_packet(key.slot, words);
                    } else if key.on {
                        player.jam_on_fine(key.key, key.note, key.slot, key.velocity, key.fine);
                    } else {
                        player.jam_off_fine(key.key, key.fine);
                    }
                }
                let frames = out.len() / channels;
                let mut done = 0;
                while done < frames {
                    let run = (frames - done).min(scratch.len() / 2);
                    let stereo = &mut scratch[..run * 2];
                    // A plugin's lock is the UI's only while it opens a stream or the plugin's
                    // window; a buffer in that moment plays without it, and its messages wait in
                    // the slot's pending queue for the next piece. On the stack, one per slot.
                    #[cfg(feature = "plugins")]
                    let mut plugged: [Option<
                        std::sync::MutexGuard<rocktamed::plugin::Synth>,
                    >; SLOTS] =
                        std::array::from_fn(|i| plugins.get(i).and_then(|p| p.try_lock().ok()));
                    #[cfg(feature = "plugins")]
                    let mut instances = plugged.each_mut().map(|g| g.as_deref_mut());
                    #[cfg(feature = "plugins")]
                    for (i, pending) in plugin_pending.iter_mut().enumerate() {
                        if let Some(Some(synth)) = instances.get_mut(i) {
                            pending.flush(|frame, bytes| synth.event(frame, bytes));
                        }
                    }
                    // Each font's lock is the UI's only while it changes the font's settings;
                    // on the stack, at most one per slot, so nothing is allocated here.
                    #[cfg(feature = "sf2")]
                    let mut held: [Option<
                        std::sync::MutexGuard<rocktamed::sf2::Synth>,
                    >; SLOTS] =
                        std::array::from_fn(|i| fonts.get(i).and_then(|f| f.try_lock().ok()));
                    #[cfg(feature = "sf2")]
                    let mut synths = held.each_mut().map(|g| g.as_deref_mut());
                    #[cfg(feature = "sf2")]
                    for (i, pending) in font_pending.iter_mut().enumerate() {
                        if let Some(Some(synth)) = synths.get_mut(i) {
                            pending.flush(|frame, bytes| synth.keep(frame, bytes));
                        }
                    }
                    let mut rig = Rig {
                        #[cfg(feature = "midi-output")]
                        devices: &mut devices,
                        #[cfg(feature = "sf2")]
                        fonts: &mut synths,
                        #[cfg(feature = "sf2")]
                        font_hears: &hears,
                        #[cfg(feature = "sf2")]
                        font_pending: &mut font_pending,
                        #[cfg(feature = "plugins")]
                        plugins: &mut instances,
                        #[cfg(feature = "plugins")]
                        plugin_pending: &mut plugin_pending,
                        _rig: std::marker::PhantomData,
                    };
                    // What was played live just now goes out at once, and the song's own when its
                    // audio is heard.
                    #[cfg(feature = "midi-output")]
                    rig.devices.iter_mut().for_each(|d| d.clock = None);
                    player.flush(&mut rig);
                    #[cfg(feature = "midi-output")]
                    rig.devices.iter_mut().for_each(|d| d.clock = Some(clock));
                    let at = player.frames_rendered() as i64 + take_shift;
                    rocktamed::midi::render(&mut player, stereo, &mut [&mut rig]);
                    if let Some(take) = take.as_ref().filter(|_| !player.is_stopped()) {
                        rocktamed::take::mix_at(stereo, take, at);
                    }
                    if let Some((ring, reader)) = &mut monitor {
                        reader.add(ring, stereo, 1.0);
                    }
                    let gain = f32::from_bits(level.load(Ordering::Relaxed));
                    for sample in stereo.iter_mut() {
                        *sample = limit(*sample * gain);
                    }
                    let block = &mut out[done * channels..(done + run) * channels];
                    for (frame, pair) in block.chunks_mut(channels).zip(stereo.as_chunks::<2>().0) {
                        match frame {
                            [mono] => *mono = (pair[0] + pair[1]) * 0.5,
                            [left, right, rest @ ..] => {
                                *left = pair[0];
                                *right = pair[1];
                                rest.fill(0.0);
                            }
                            [] => {}
                        }
                    }
                    done += run;
                }
                for (voice, at) in voices.iter().zip(player.jam_positions()) {
                    voice.store(
                        at.map_or(u64::MAX, |(slot, frame)| {
                            (slot as u64) << 32 | frame.min(u32::MAX as usize) as u64
                        }),
                        Ordering::Relaxed,
                    );
                }
                // One store per callback: the UI wants where playback is, not every tick it passed.
                head.store(
                    if player.is_stopped() {
                        IDLE
                    } else {
                        pack(player.playhead())
                    },
                    Ordering::Relaxed,
                );
            },
            |e| eprintln!("stream error: {e}"),
            None,
        )?;

        // A take records only a song played from its start, so it and the render share time
        // zero; started just before the output, so the two begin together.
        if from_the_start && self.take_armed {
            self.record()?;
        }
        stream.play()?;
        self.stream = Some(stream);
        self.song = song;
        Ok(())
    }
}

/// A take being recorded.
struct Recording {
    _stream: cpal::Stream,
    samples: Arc<std::sync::Mutex<Vec<f32>>>,
    capped: Arc<AtomicBool>,
    channels: u16,
    rate: u32,
}

/// Messages one slot's voice could not take because the UI held its lock, kept for the next piece
/// instead of being lost. Fixed capacity ([`PENDING`]), so the audio thread never allocates and a
/// burst past the cap drops and counts rather than growing. Only channel messages fit; a dump
/// arriving while the lock is held is dropped.
#[cfg(any(feature = "sf2", feature = "plugins"))]
struct Pending {
    queue: [(u64, [u8; 3], u8); PENDING],
    len: usize,
    dropped: u64,
}

#[cfg(any(feature = "sf2", feature = "plugins"))]
impl Pending {
    fn new() -> Self {
        Pending {
            queue: [(0, [0; 3], 0); PENDING],
            len: 0,
            dropped: 0,
        }
    }

    fn push(&mut self, frame: u64, message: &[u8]) {
        if message.len() > 3 || self.len == PENDING {
            self.dropped += 1;
            return;
        }
        let mut bytes = [0u8; 3];
        bytes[..message.len()].copy_from_slice(message);
        self.queue[self.len] = (frame, bytes, message.len() as u8);
        self.len += 1;
    }

    /// Hand what was kept to the voice, in order, and empty the queue.
    fn flush(&mut self, mut send: impl FnMut(u64, &[u8])) {
        for (frame, bytes, len) in self.queue.iter().take(self.len) {
            send(*frame, &bytes[..*len as usize]);
        }
        self.len = 0;
    }
}

/// Everything the MIDI instruments play through, for one buffer: the SoundFonts and the plugins,
/// borrowed so the audio thread allocates nothing to put them together.
struct Rig<'a, 'b> {
    #[cfg(feature = "midi-output")]
    devices: &'a mut [crate::midiout::Device],
    #[cfg(feature = "sf2")]
    fonts: &'a mut [Option<&'b mut rocktamed::sf2::Synth>],
    /// What each font plays, for when it is locked and cannot be asked.
    #[cfg(feature = "sf2")]
    font_hears: &'a [rocktamed::sf2::Hears],
    #[cfg(feature = "sf2")]
    font_pending: &'a mut [Pending],
    #[cfg(feature = "plugins")]
    plugins: &'a mut [Option<&'b mut rocktamed::plugin::Synth>],
    #[cfg(feature = "plugins")]
    plugin_pending: &'a mut [Pending],
    _rig: std::marker::PhantomData<(&'a mut (), &'b ())>,
}

impl Rig<'_, '_> {
    /// A message for every plugin, whole to those that are free.
    fn plugin_packet(&mut self, _frame: u64, _packet: &rocktamed::ump::Packet) {
        #[cfg(feature = "plugins")]
        for (i, plugin) in self.plugins.iter_mut().enumerate() {
            match plugin {
                Some(plugin) => plugin.packet(_frame, _packet),
                None => {
                    if let Some(pending) = self.plugin_pending.get_mut(i) {
                        rocktamed::ump::as_midi1(_packet, |m| pending.push(_frame, m));
                    }
                }
            }
        }
    }

    fn plugin_event(&mut self, _frame: u64, _message: &[u8]) {
        #[cfg(feature = "plugins")]
        for (i, plugin) in self.plugins.iter_mut().enumerate() {
            match plugin {
                Some(plugin) => plugin.event(_frame, _message),
                None => {
                    if let Some(pending) = self.plugin_pending.get_mut(i) {
                        pending.push(_frame, _message);
                    }
                }
            }
        }
    }
}

#[cfg(feature = "sf2")]
impl Rig<'_, '_> {
    /// Keep a message for the fonts that are locked and would play it.
    fn font_wait(
        &mut self,
        frame: u64,
        message: &[u8],
        hears: impl Fn(rocktamed::sf2::Hears) -> bool,
    ) {
        for (i, pending) in self.font_pending.iter_mut().enumerate() {
            let locked = matches!(self.fonts.get(i), Some(None));
            if locked && self.font_hears.get(i).is_some_and(|h| hears(*h)) {
                pending.push(frame, message);
            }
        }
    }

    /// A message of the MIDI stream, for the fonts MIDI instruments play through.
    fn font_event(&mut self, frame: u64, message: &[u8]) {
        for font in self.fonts.iter_mut().flatten() {
            font.event(frame, message);
        }
        self.font_wait(frame, message, |h| h.event(message));
    }
}

impl MidiSink for Rig<'_, '_> {
    fn event(&mut self, _frame: u64, _message: &[u8]) {
        #[cfg(feature = "midi-output")]
        for device in self.devices.iter_mut() {
            device.event(_frame, _message);
        }
        #[cfg(feature = "sf2")]
        self.font_event(_frame, _message);
        self.plugin_event(_frame, _message);
    }

    /// Whole to the devices and the plugins, which know what each takes; a SoundFont is played in
    /// MIDI 1.0.
    fn packet(&mut self, frame: u64, packet: &rocktamed::ump::Packet) {
        #[cfg(feature = "midi-output")]
        for device in self.devices.iter_mut() {
            device.packet(frame, packet);
        }
        #[cfg(feature = "sf2")]
        rocktamed::ump::as_midi1(packet, |message| self.font_event(frame, message));
        self.plugin_packet(frame, packet);
    }

    fn slot_event(&mut self, _frame: u64, _slot: u8, _message: &[u8]) {
        #[cfg(feature = "sf2")]
        {
            for font in self.fonts.iter_mut().flatten() {
                font.slot_event(_frame, _slot, _message);
            }
            self.font_wait(_frame, _message, |h| h.slot(_slot));
        }
    }
}

impl Voice for Rig<'_, '_> {
    fn play(&mut self, _piece: &mut [f32]) {
        #[cfg(feature = "sf2")]
        for font in self.fonts.iter_mut().flatten() {
            font.play(_piece);
        }
        #[cfg(feature = "plugins")]
        for plugin in self.plugins.iter_mut().flatten() {
            plugin.play(_piece);
        }
    }
}

/// Where the limiter starts to bend: below it a sample passes untouched.
const KNEE: f32 = 0.8;

/// A soft limiter, sample by sample: straight up to [`KNEE`], then bent smoothly towards full
/// scale and never past it, so a level raised for a quiet song rounds off a loud one's peaks
/// rather than clipping them. No look-ahead, so no latency; what it costs is a little distortion
/// on the peaks it bends.
fn limit(x: f32) -> f32 {
    let a = x.abs();
    if a <= KNEE {
        return x;
    }
    let room = 1.0 - KNEE;
    (KNEE + room * ((a - KNEE) / room).tanh()).copysign(x)
}

/// Squeeze a playhead into one atomic, so the UI reads a whole position rather than parts of two.
fn pack(head: Playhead) -> u64 {
    let block = head.block.map_or(0xFFFF, u64::from);
    (head.order as u64 & 0xFFFF) << 48
        | block << 32
        | (head.line as u64 & 0xFFFF) << 16
        | (head.ticks as u64) << 8
        | head.tick as u64
}

fn unpack(packed: u64) -> Option<Playhead> {
    if packed == IDLE {
        return None;
    }
    let block = ((packed >> 32) & 0xFFFF) as u16;
    Some(Playhead {
        order: ((packed >> 48) & 0xFFFF) as usize,
        block: (block != 0xFFFF).then_some(block),
        line: ((packed >> 16) & 0xFFFF) as usize,
        tick: (packed & 0xFF) as u8,
        ticks: (packed >> 8 & 0xFF) as u8,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A locked slot keeps its messages in order and hands them over when the lock is free again;
    /// past the fixed cap they are counted, not stored.
    #[cfg(any(feature = "sf2", feature = "plugins"))]
    #[test]
    fn a_locked_slot_keeps_its_messages_for_the_next_piece() {
        let mut pending = Pending::new();
        pending.push(10, &[0x90, 60, 100]);
        pending.push(20, &[0x80, 60, 0]);
        let mut heard = Vec::new();
        pending.flush(|frame, bytes| heard.push((frame, bytes.to_vec())));
        assert_eq!(
            heard,
            vec![(10, vec![0x90, 60, 100]), (20, vec![0x80, 60, 0])]
        );
        assert_eq!(pending.len, 0, "flushing empties the queue");
        for _ in 0..PENDING + 4 {
            pending.push(30, &[0x90, 61, 1]);
        }
        assert_eq!(pending.len, PENDING);
        assert_eq!(pending.dropped, 4);
        pending.push(40, &[0xF0, 0x7E, 0x7F, 0x09, 0xF7]);
        assert_eq!(pending.dropped, 5, "a dump does not fit a pending slot");
    }

    #[test]
    fn a_take_stops_at_its_cap_and_says_so() {
        let mut samples = vec![0.5f32; 8];
        assert!(
            !extend_capped(&mut samples, &[1.0; 2], 10),
            "fills it exactly"
        );
        assert_eq!(samples.len(), 10);
        assert_eq!(samples[8..], [1.0, 1.0]);
        assert!(
            extend_capped(&mut samples, &[2.0; 4], 10),
            "anything past the cap is dropped"
        );
        assert_eq!(samples.len(), 10);
        assert!(samples.iter().all(|s| *s != 2.0));
    }

    #[test]
    fn a_live_note_survives_the_ring() {
        let live = Live::default();
        live.slot.store(7, Ordering::Relaxed);
        live.note_on(50, 100);
        live.slot.store(9, Ordering::Relaxed);
        live.note_off(50);
        assert_eq!(
            live.pop(),
            Some(Key {
                on: true,
                key: 50,
                velocity: 100,
                slot: 7,
                note: 27,
                ..Key::default()
            }),
            "D under middle C is D-3, on the slot current when it went down"
        );
        assert_eq!(live.pop().map(|k| (k.on, k.key)), Some((false, 50)));
        assert_eq!(live.pop(), None);
    }

    #[test]
    fn a_controller_crosses_the_ring_with_the_slot_it_was_meant_for() {
        let live = Live::default();
        live.slot.store(4, Ordering::Relaxed);
        live.message([0xE3, 0x00, 0x60]);
        let key = live.pop().unwrap();
        assert_eq!((key.message, key.slot), (Some([0xE3, 0x00, 0x60]), 4));
    }

    #[test]
    fn what_a_midi_2_keyboard_sends_crosses_the_ring_whole() {
        let live = Live::default();
        live.slot.store(4, Ordering::Relaxed);
        live.note_on_fine(60, 9, 0x1234);
        live.packet([0x4060_3C00, 0x9000_1234]);
        live.note_off_fine(60, 0xFFFF);
        let on = live.pop().unwrap();
        assert_eq!((on.on, on.velocity, on.fine), (true, 9, 0x1234));
        let bend = live.pop().unwrap();
        assert_eq!(
            (bend.packet, bend.slot),
            (Some([0x4060_3C00, 0x9000_1234]), 4)
        );
        let off = live.pop().unwrap();
        assert_eq!((off.on, off.key, off.fine), (false, 60, 0xFFFF));
    }

    /// A full ring drops notes instead of overwriting ones not yet read, and keeps working.
    #[test]
    fn a_full_ring_drops_rather_than_overwrites() {
        let live = Live::default();
        for _ in 0..LIVE + 10 {
            live.note_on(60, 1);
        }
        let mut n = 0;
        while live.pop().is_some() {
            n += 1;
        }
        assert_eq!(n, LIVE);
        live.note_off(60);
        assert_eq!(live.pop().map(|k| k.on), Some(false));
    }

    #[test]
    fn transpose_moves_every_key() {
        let live = Live::default();
        live.transpose.store(24, Ordering::Relaxed);
        live.note_on(48, 100);
        assert_eq!(
            live.pop().map(|k| (k.key, k.note)),
            Some((48, 49)),
            "C-3 up two octaves"
        );
    }

    /// A key under C-1 still crosses, as a note below 1: for a MIDI instrument it is a key like
    /// any other, and a sampled one plays its lowest note.
    #[test]
    fn a_key_below_note_one_still_crosses() {
        let live = Live::default();
        live.note_on(12, 100);
        assert_eq!(live.pop().map(|k| k.note), Some(-11));
    }

    #[test]
    fn a_playhead_survives_the_round_trip() {
        let head = Playhead {
            order: 41,
            block: Some(23),
            line: 0x7F,
            tick: 5,
            ticks: 6,
        };
        assert_eq!(unpack(pack(head)), Some(head));
    }

    #[test]
    fn the_end_of_a_song_packs_as_no_block() {
        let head = Playhead {
            order: 9,
            block: None,
            line: 0,
            tick: 0,
            ticks: 0,
        };
        assert_eq!(unpack(pack(head)), Some(head));
    }

    /// The idle value has to be unreachable, or stopping would look like playing position zero.
    #[test]
    fn the_limiter_passes_quiet_samples_and_never_reaches_full_scale() {
        assert_eq!(limit(0.5), 0.5);
        assert_eq!(limit(-0.8), -0.8, "the knee itself is untouched");
        assert!(limit(0.9) < 0.9 && limit(0.9) > 0.85, "bent a little");
        assert!(
            limit(10.0) <= 1.0 && limit(10.0) > 0.99,
            "and held under full scale"
        );
        assert_eq!(limit(-2.0), -limit(2.0), "both ways alike");
        // Smooth at the knee: no step in slope.
        let slope = (limit(KNEE + 1e-3) - limit(KNEE)) / 1e-3;
        assert!((slope - 1.0).abs() < 0.01, "{slope}");
    }

    /// A pad press crosses to the audio callback through one atomic: the latest press wins and
    /// taking it empties the slot.
    #[test]
    fn the_last_pad_pressed_reaches_the_audio_thread() {
        let next = NextBlock::default();
        assert_eq!(next.take(), None);
        next.request(2);
        next.request(7);
        assert_eq!(next.take(), Some(7), "the later press replaces the earlier");
        assert_eq!(next.take(), None, "and is taken once");
    }

    #[test]
    fn idle_is_not_a_position() {
        let extremes = Playhead {
            order: 0xFFFF,
            block: Some(0xFFFE),
            line: 0xFFFF,
            tick: 0xFF,
            ticks: 0xFF,
        };
        assert_ne!(pack(extremes), IDLE);
        assert_eq!(unpack(IDLE), None);
    }
}
