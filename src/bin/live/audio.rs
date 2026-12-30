// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! The audio output of Rocktamed Live: one cpal stream to the default device, the engine on its
//! callback, and a lock-free ring for the window's pad presses.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use rocktamed::live::{self, Command, Config, Engine, Pad, PADS, SETUPS};
use rocktamed::mmd::Module;

/// Commands the window may queue before the audio thread takes them: more than enough for fingers.
const RING: usize = 64;

/// Pad commands from the window to the audio callback: one writer, one reader, no waiting.
pub struct Ring {
    cells: [AtomicU32; RING],
    written: AtomicUsize,
    read: AtomicUsize,
}

impl Ring {
    pub fn new() -> Arc<Ring> {
        Arc::new(Ring {
            cells: std::array::from_fn(|_| AtomicU32::new(0)),
            written: AtomicUsize::new(0),
            read: AtomicUsize::new(0),
        })
    }

    /// A full ring drops the press rather than wait for the audio thread.
    pub fn push(&self, cmd: Command) {
        let at = self.written.load(Ordering::Relaxed);
        if at - self.read.load(Ordering::Acquire) >= RING {
            return;
        }
        self.cells[at % RING].store(cmd.pack(), Ordering::Relaxed);
        self.written.store(at + 1, Ordering::Release);
    }

    fn pop(&self) -> Option<Command> {
        let at = self.read.load(Ordering::Relaxed);
        if at == self.written.load(Ordering::Acquire) {
            return None;
        }
        let cmd = Command::unpack(self.cells[at % RING].load(Ordering::Relaxed));
        self.read.store(at + 1, Ordering::Release);
        cmd
    }
}

/// What the callback says is playing, read by the window each frame.
#[derive(Default)]
pub struct Meters {
    /// Block pad playing, plus one; zero for none.
    pub playing: AtomicU32,
    /// Block pad queued, plus one; zero for none.
    pub queued: AtomicU32,
    pub looping: AtomicBool,
    /// Bit `pad` set while one of its sample voices sounds.
    pub hits: AtomicU32,
    pub running_a: AtomicU32,
    pub running_b: AtomicU32,
    /// The configuration generation the engine has taken, for the window to drop old copies.
    pub config_gen: AtomicU64,
}

/// A running stream: the ring to send presses through and the meters to read.
pub struct Playing {
    pub ring: Arc<Ring>,
    pub meters: Arc<Meters>,
    /// A new pad configuration, built by the window, for the callback to take when it gets the
    /// lock without waiting.
    inbox: Arc<std::sync::Mutex<Option<Arc<Config>>>>,
    /// The master tempo in BPM, read by the callback each buffer; 0 leaves the module's own.
    tempo: Arc<AtomicU32>,
    _stream: cpal::Stream,
}

impl Playing {
    /// Hand the running engine a new pad configuration: takes effect on the next buffer without
    /// stopping what plays.
    pub fn send_config(&self, config: Arc<Config>) {
        let mut slot = self.inbox.lock().unwrap_or_else(|e| e.into_inner());
        *slot = Some(config);
    }

    /// Set the master tempo in BPM: takes effect on the next buffer, without stopping what plays.
    pub fn set_bpm(&self, bpm: u16) {
        self.tempo.store(u32::from(bpm), Ordering::Relaxed);
    }
}

/// Open the default output and set the engine playing on it.
pub fn start(
    modules: [Option<Module>; SETUPS],
    pads: &[Pad; PADS],
    samples: &[(String, Vec<f32>)],
    bpm: Option<u16>,
) -> Result<Playing, String> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or("no audio output device")?;
    let config = device
        .default_output_config()
        .map_err(|e| format!("no output configuration: {e}"))?;
    let rate = config.sample_rate();
    let channels = config.channels() as usize;
    let pads_config = live::build_config(&modules, pads, samples, 0);
    let mut engine = Engine::with_config(rate, modules, pads_config);
    if let Some(bpm) = bpm {
        engine.set_bpm(bpm);
    }
    let tempo = Arc::new(AtomicU32::new(bpm.map(u32::from).unwrap_or(0)));
    let callback_tempo = Arc::clone(&tempo);
    let mut applied_bpm = bpm.map(u32::from).unwrap_or(0);
    let ring = Ring::new();
    let callback_ring = Arc::clone(&ring);
    let meters = Arc::new(Meters::default());
    let callback_meters = Arc::clone(&meters);
    let inbox: Arc<std::sync::Mutex<Option<Arc<Config>>>> = Arc::new(std::sync::Mutex::new(None));
    let callback_inbox = Arc::clone(&inbox);
    let mut scratch = vec![0.0f32; 8192 * 2];

    let stream = device
        .build_output_stream(
            config.into(),
            move |out: &mut [f32], _: &cpal::OutputCallbackInfo| {
                let wanted = callback_tempo.load(Ordering::Relaxed);
                if wanted != applied_bpm {
                    if wanted != 0 {
                        engine.set_bpm(wanted.min(u16::MAX as u32) as u16);
                    }
                    applied_bpm = wanted;
                }
                if let Ok(mut slot) = callback_inbox.try_lock() {
                    if let Some(config) = slot.take() {
                        engine.adopt(config);
                    }
                }
                while let Some(cmd) = callback_ring.pop() {
                    engine.apply(cmd);
                }
                let frames = out.len() / channels;
                let mut done = 0;
                while done < frames {
                    let run = (frames - done).min(scratch.len() / 2);
                    let stereo = &mut scratch[..run * 2];
                    engine.render(stereo);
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
                let store = |cell: &AtomicU32, value: u32| cell.store(value, Ordering::Relaxed);
                store(
                    &callback_meters.playing,
                    engine.playing().map_or(0, |p| p as u32 + 1),
                );
                store(
                    &callback_meters.queued,
                    engine.queued().map_or(0, |p| p as u32 + 1),
                );
                callback_meters
                    .looping
                    .store(engine.looping(), Ordering::Relaxed);
                store(&callback_meters.hits, engine.hits() as u32);
                store(
                    &callback_meters.running_a,
                    engine.running(0).min(u32::MAX as usize) as u32,
                );
                store(
                    &callback_meters.running_b,
                    engine.running(1).min(u32::MAX as usize) as u32,
                );
                callback_meters
                    .config_gen
                    .store(engine.generation(), Ordering::Relaxed);
            },
            |e| eprintln!("live stream error: {e}"),
            None,
        )
        .map_err(|e| format!("cannot open the audio output: {e}"))?;
    stream
        .play()
        .map_err(|e| format!("cannot start the audio output: {e}"))?;
    Ok(Playing {
        ring,
        meters,
        inbox,
        tempo,
        _stream: stream,
    })
}
