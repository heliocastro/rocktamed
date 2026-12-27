// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Rocktamed — a reimplementation of OctaMED SoundStudio.
//!
//! See `PLAN.md` for the strategy and `docs/` for the reverse-engineering record.

#[cfg(feature = "clap")]
pub mod clap;
#[cfg(feature = "flac")]
pub mod flac;
pub mod import;
pub mod limits;
pub mod load;
pub mod med;
pub mod midi;
pub mod mmd;
#[cfg(feature = "plugins")]
pub mod plugin;
pub mod powerpacker;
pub mod protracker;
pub mod replay;
#[cfg(feature = "rmed")]
pub mod rmed;
#[cfg(feature = "sf2")]
pub mod sf2;
pub mod sloop;
pub mod take;
pub mod tone;
pub mod ump;
#[cfg(feature = "rmed")]
pub mod voices;
#[cfg(feature = "vst3")]
pub mod vst3;
pub mod wav;
