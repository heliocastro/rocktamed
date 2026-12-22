// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! The fixed limits the audio path relies on. One place, so a queue or a buffer that cannot grow
//! is sized the same everywhere and what happens past the limit can be audited together. See
//! `PLAN.md`, Phase 4.

/// Instrument slots the editor's mixer holds per kind: one guard, pending queue or voice table
/// entry each.
pub const SLOTS: usize = 64;

/// Frames a plugin or a piece of [`crate::midi::render`] is handed at once.
pub const PIECE: usize = 1024;

/// Frames the replay core renders between flushing its MIDI outboxes.
pub const FLUSH: usize = 1024;

/// Messages one MIDI outbox holds before a flush; past it a message is dropped and counted.
pub const OUTBOX: usize = 256;

/// Events a plugin host's per-piece input and output buffers hold.
pub const EVENTS: usize = 1024;

/// Messages one locked voice's pending queue holds for the next piece.
pub const PENDING: usize = 64;

/// Live notes the editor's key ring holds between two audio callbacks.
pub const LIVE: usize = 256;

/// System exclusive dumps a VST3 synth queues.
pub const DUMPS: usize = 64;

/// Bytes of system exclusive data a VST3 synth queues.
pub const DUMP_BYTES: usize = 64 * 1024;

/// Samples one audio take keeps: 128 MiB of `f32`.
pub const TAKE_SAMPLES: usize = 32 * 1024 * 1024;
