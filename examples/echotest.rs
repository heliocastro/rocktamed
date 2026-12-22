// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Make the modules that check the mixer's echo against the original.
//!
//!     cargo run --example echotest -- DIR
//!
//! Each is a new song in mixing mode, mono, four channels, with one short hit on line 0 of a
//! 64-line block — a single burst of square wave, 20 ms, then silence until the song loops,
//! 7.68 s later. `echo_off.med` has no echo; `echo_on.med` a normal echo of 200 ms at depth 1,
//! which by docs/src/re/15-echo.md repeats the hit every 200 ms at half the level each time.

use rocktamed::mmd::{Module, Note, Sample, SampleData};

fn main() {
    let dir = std::env::args().nth(1).expect("usage: echotest DIR");
    for (name, echo) in [("echo_off.med", 0u8), ("echo_on.med", 1)] {
        let mut module = Module::new_song().expect("the new-song template parses");
        // A 20 ms burst at C-3's rate, about 16.6 kHz: 330 frames of a square wave.
        let burst: Vec<i8> = (0..330)
            .map(|i| if (i / 20) % 2 == 0 { 100 } else { -100 })
            .collect();
        module.samples[0] = Some(Sample {
            raw_type: 0,
            stereo: false,
            right: None,
            data: SampleData::Pcm8(burst),
        });
        *module.blocks[0].note_mut(0, 0).unwrap() = Note {
            note: 25,
            instrument: 1,
            ..Note::default()
        };
        let mut bytes = module.save().expect("save");
        // The song header fields the writer does not model, set by hand.
        let song = u32::from_be_bytes(bytes[8..12].try_into().unwrap()) as usize;
        bytes[song + 768] |= 0x80; // flags2: mixing mode
        bytes[song + 528..song + 532].copy_from_slice(&0u32.to_be_bytes()); // flags3: mono
        bytes[song + 532..song + 534].copy_from_slice(&100u16.to_be_bytes()); // voladj
        bytes[song + 534..song + 536].copy_from_slice(&4u16.to_be_bytes()); // channels
        bytes[song + 536] = echo; // mix_echotype
        bytes[song + 537] = 1; // mix_echodepth: shift 1, half
        bytes[song + 538..song + 540].copy_from_slice(&200u16.to_be_bytes()); // mix_echolen, ms
        let path = format!("{dir}/{name}");
        std::fs::write(&path, &bytes).expect("write");
        let back = Module::parse(&bytes).expect("reads back");
        println!(
            "{path}: echo type {} depth {} {} ms",
            back.song.mix_echo_type, back.song.mix_echo_depth, back.song.mix_echo_len
        );
    }
}
