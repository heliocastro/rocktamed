// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Playback for the editor.
//!
//! The player lives on the audio thread and the UI never touches it. Position comes back through
//! one atomic that the callback stores and the UI loads — wait-free in both directions, which is
//! what `PLAN.md` requires of anything the realtime callback is involved in. Starting playback
//! builds a stream; stopping drops it. That is the whole control protocol, and it needs no queue.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use rocktamed::mmd::Module;
use rocktamed::replay::{Player, Playhead};

/// `u64::MAX` means "not playing", which no real playhead can encode.
const IDLE: u64 = u64::MAX;

#[derive(Default)]
pub struct Transport {
    stream: Option<cpal::Stream>,
    head: Arc<AtomicU64>,
    /// The SoundFont the MIDI instruments play through, if one is loaded, and the bank each MIDI
    /// channel takes its programs from. Read when playback starts.
    #[cfg(feature = "sf2")]
    pub font: Option<Arc<rocktamed::sf2::SoundFont>>,
    #[cfg(feature = "sf2")]
    pub banks: [Option<u8>; 16],
}

impl Transport {
    pub fn is_playing(&self) -> bool {
        self.stream.is_some()
    }

    pub fn playhead(&self) -> Option<Playhead> {
        unpack(self.head.load(Ordering::Relaxed))
    }

    pub fn stop(&mut self) {
        self.stream = None;
        self.head.store(IDLE, Ordering::Relaxed);
    }

    pub fn play(&mut self, module: Module) -> Result<(), Box<dyn std::error::Error>> {
        self.stop();
        let device = cpal::default_host()
            .default_output_device()
            .ok_or("no default output device")?;
        let config = device.default_output_config()?;
        let channels = config.channels() as usize;
        let mut player = Player::new(module, config.sample_rate());
        #[cfg(feature = "sf2")]
        let mut synth = match &self.font {
            Some(font) => {
                let mut synth = rocktamed::sf2::Synth::new(font, config.sample_rate())?;
                for (channel, bank) in self.banks.iter().enumerate() {
                    synth.set_bank(channel as u8, *bank);
                }
                Some(synth)
            }
            None => None,
        };
        let head = Arc::clone(&self.head);
        let mut scratch = vec![0.0f32; 8192 * 2];

        let stream = device.build_output_stream(
            config.into(),
            move |out: &mut [f32], _| {
                let frames = out.len() / channels;
                let mut done = 0;
                while done < frames {
                    let run = (frames - done).min(scratch.len() / 2);
                    let stereo = &mut scratch[..run * 2];
                    #[cfg(feature = "sf2")]
                    match &mut synth {
                        Some(synth) => synth.render(&mut player, stereo),
                        None => player.render(stereo),
                    }
                    #[cfg(not(feature = "sf2"))]
                    player.render(stereo);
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

        stream.play()?;
        self.stream = Some(stream);
        Ok(())
    }
}

/// Squeeze a playhead into one atomic, so the UI reads a whole position rather than parts of two.
fn pack(head: Playhead) -> u64 {
    let block = head.block.map_or(0xFFFF, u64::from);
    (head.order as u64 & 0xFFFF) << 48
        | block << 32
        | (head.line as u64 & 0xFFFF) << 16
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
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_playhead_survives_the_round_trip() {
        let head = Playhead {
            order: 41,
            block: Some(23),
            line: 0x7F,
            tick: 5,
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
        };
        assert_eq!(unpack(pack(head)), Some(head));
    }

    /// The idle value has to be unreachable, or stopping would look like playing position zero.
    #[test]
    fn idle_is_not_a_position() {
        let extremes = Playhead {
            order: 0xFFFF,
            block: Some(0xFFFE),
            line: 0xFFFF,
            tick: 0xFF,
        };
        assert_ne!(pack(extremes), IDLE);
        assert_eq!(unpack(IDLE), None);
    }
}
