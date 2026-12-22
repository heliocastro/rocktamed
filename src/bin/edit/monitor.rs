// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Monitoring: an audio input — an FM-1's own USB audio, say — heard through the editor's output,
//! with the song, so what a device plays and what the song plays come out of one place.
//!
//! The input and the output are two devices on two clocks, maybe at two rates. The input's
//! thread pushes stereo frames into a [`Ring`] of atomics — one writer, one reader, neither ever
//! waits — and the output's thread reads them through a [`Reader`], which converts the rate as it
//! goes and keeps a small cushion against the two clocks drifting apart: when the input runs
//! ahead, the excess is skipped; when it runs dry, the reader waits for the cushion to fill again.

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

/// Stereo frames between the input's thread and the output's: one writer, one reader.
pub struct Ring {
    samples: Box<[AtomicU32]>,
    written: AtomicUsize,
    read: AtomicUsize,
}

impl Ring {
    /// A ring holding `frames` stereo frames.
    pub fn new(frames: usize) -> Self {
        Ring {
            samples: (0..frames.max(1) * 2).map(|_| AtomicU32::new(0)).collect(),
            written: AtomicUsize::new(0),
            read: AtomicUsize::new(0),
        }
    }

    fn capacity(&self) -> usize {
        self.samples.len() / 2
    }

    /// Frames waiting to be read. The counters are monotonic and wrap only on a `usize` overflow
    /// far beyond one machine's uptime; `wrapping_sub` keeps a wrap from reading as a huge count.
    pub fn frames(&self) -> usize {
        self.written
            .load(Ordering::Acquire)
            .wrapping_sub(self.read.load(Ordering::Acquire))
    }

    /// The input's side: push interleaved samples with `channels` channels as stereo frames,
    /// mono doubled. Frames that do not fit are dropped.
    pub fn push(&self, samples: &[f32], channels: usize) {
        if channels == 0 {
            return;
        }
        let mut at = self.written.load(Ordering::Relaxed);
        let read = self.read.load(Ordering::Acquire);
        for frame in samples.chunks_exact(channels) {
            if at.wrapping_sub(read) >= self.capacity() {
                break;
            }
            let (l, r) = (frame[0], frame[if channels > 1 { 1 } else { 0 }]);
            let i = (at % self.capacity()) * 2;
            self.samples[i].store(l.to_bits(), Ordering::Relaxed);
            self.samples[i + 1].store(r.to_bits(), Ordering::Relaxed);
            at += 1;
        }
        self.written.store(at, Ordering::Release);
    }

    /// The output's side: one frame, if there is one.
    fn pop(&self) -> Option<[f32; 2]> {
        let at = self.read.load(Ordering::Relaxed);
        if at == self.written.load(Ordering::Acquire) {
            return None;
        }
        let i = (at % self.capacity()) * 2;
        let frame = [
            f32::from_bits(self.samples[i].load(Ordering::Relaxed)),
            f32::from_bits(self.samples[i + 1].load(Ordering::Relaxed)),
        ];
        self.read.store(at + 1, Ordering::Release);
        Some(frame)
    }
}

/// The output's side of monitoring: reads the ring at the output's rate, and adds it in.
pub struct Reader {
    /// Input frames per output frame.
    step: f64,
    /// How far between `now` and `next` the output is, 0..1.
    at: f64,
    now: [f32; 2],
    next: [f32; 2],
    /// Frames the ring should hold: reading starts once it does, and an input running ahead is
    /// brought back to it.
    cushion: usize,
    primed: bool,
}

impl Reader {
    pub fn new(input_rate: u32, output_rate: u32) -> Self {
        Reader {
            step: input_rate as f64 / output_rate.max(1) as f64,
            at: 0.0,
            now: [0.0; 2],
            next: [0.0; 2],
            // 20 ms of the input.
            cushion: (input_rate as usize / 50).max(32),
            primed: false,
        }
    }

    /// Add the input into `out`, interleaved stereo at the output's rate, times `gain`.
    pub fn add(&mut self, ring: &Ring, out: &mut [f32], gain: f32) {
        if !self.primed {
            if ring.frames() < self.cushion {
                return;
            }
            self.primed = true;
        }
        // Ahead by more than twice the cushion: the input's clock is the faster; skip back to it.
        while ring.frames() > self.cushion * 3 {
            ring.pop();
        }
        for pair in out.as_chunks_mut::<2>().0 {
            self.at += self.step;
            while self.at >= 1.0 {
                self.now = self.next;
                match ring.pop() {
                    Some(frame) => self.next = frame,
                    None => {
                        // Run dry: wait for the cushion again rather than click on every frame.
                        self.primed = false;
                        return;
                    }
                }
                self.at -= 1.0;
            }
            let t = self.at as f32;
            for (c, sample) in pair.iter_mut().enumerate() {
                *sample += (self.now[c] + (self.next[c] - self.now[c]) * t) * gain;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ring_counters_survive_a_wrap() {
        let ring = Ring::new(4);
        // `written` three past `read`, across the top of the counter.
        ring.read.store(usize::MAX - 1, Ordering::Relaxed);
        ring.written.store(1, Ordering::Relaxed);
        assert_eq!(ring.frames(), 3);
        ring.push(&[0.25; 4], 2);
        assert_eq!(ring.frames(), 4, "one frame of room: only one fits");
        ring.push(&[0.75; 4], 2);
        assert_eq!(ring.frames(), 4, "a full ring drops rather than overwrites");
    }

    #[test]
    fn the_ring_takes_mono_or_stereo_and_drops_what_does_not_fit() {
        let ring = Ring::new(4);
        ring.push(&[0.5, -0.5], 1);
        assert_eq!(ring.frames(), 2, "mono, two frames");
        assert_eq!(ring.pop(), Some([0.5, 0.5]), "doubled");
        ring.push(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0], 2);
        assert_eq!(ring.frames(), 4, "full: the last frame dropped");
        assert_eq!(ring.pop(), Some([-0.5, -0.5]));
        assert_eq!(ring.pop(), Some([1.0, 2.0]));
    }

    #[test]
    fn the_reader_waits_for_its_cushion_then_plays_the_input() {
        let ring = Ring::new(48_000);
        let mut reader = Reader::new(1000, 1000);
        let mut out = vec![0.0f32; 20];
        ring.push(&[0.25; 20], 2);
        reader.add(&ring, &mut out, 1.0);
        assert!(
            out.iter().all(|s| *s == 0.0),
            "under the 32-frame cushion: silence"
        );
        ring.push(&[0.25; 200], 2);
        reader.add(&ring, &mut out, 1.0);
        assert!(
            out[4..].iter().all(|s| (*s - 0.25).abs() < 1e-6),
            "then the input"
        );
    }

    #[test]
    fn the_reader_converts_the_rate() {
        // As it happens: the input a buffer at a time at 48 kHz, the output a buffer at a time
        // at 44.1 kHz, 10 ms each, for a second.
        let ring = Ring::new(48_000);
        let mut reader = Reader::new(48_000, 44_100);
        let mut heard = Vec::new();
        for _ in 0..100 {
            ring.push(&[0.1f32; 480 * 2], 2);
            let mut out = [0.0f32; 441 * 2];
            reader.add(&ring, &mut out, 1.0);
            heard.extend_from_slice(&out);
        }
        // Silent while the 20 ms cushion fills, then the input throughout, never running dry.
        let first = heard.iter().position(|s| *s != 0.0).unwrap() / 2;
        assert!(first <= 441 * 2, "heard from frame {first}");
        assert!(heard[(first + 1) * 2..]
            .iter()
            .all(|s| (*s - 0.1).abs() < 1e-6));
        assert!(
            ring.frames() <= 3 * 960,
            "the cushion holds: {} frames",
            ring.frames()
        );
    }

    #[test]
    fn an_input_running_ahead_is_brought_back_to_the_cushion() {
        let ring = Ring::new(48_000);
        let mut reader = Reader::new(1000, 1000);
        ring.push(&vec![0.0f32; 1000 * 2], 2);
        reader.add(&ring, &mut [0.0f32; 2], 1.0);
        assert!(ring.frames() <= 3 * 32, "{} frames waiting", ring.frames());
    }
}
