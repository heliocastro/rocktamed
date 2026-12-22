// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
// SPDX-License-Identifier: GPL-3.0-or-later
//! Turn a module into a click track: one note on line 0 of one block, nothing else.
//!
//! Played on the Amiga this makes the line rate unambiguous — the recording repeats exactly once
//! per block, so line duration is the repeat period divided by the block's length.
//!
//!     cargo run --example clicktrack -- in.med out.med [lines] [instrument] [tempo] [flags2] [ticks]
//!
//! `tempo`, `flags2` and `ticks` (per line) replace the song's own: `33 0 6` is the calibration,
//! and `flags2` 128 on a mixing-mode song measures the mixing player's tempo.
use rocktamed::mmd::{Module, Note};

fn main() {
    let mut a = std::env::args().skip(1);
    let (input, output) = (a.next().expect("input"), a.next().expect("output"));
    let lines: u16 = a.next().map_or(64, |v| v.parse().unwrap());
    let mut module = Module::parse(&std::fs::read(&input).unwrap()).unwrap();
    module.blocks[0].lines = lines;
    let cells = module.blocks[0].tracks as usize * lines as usize;
    module.blocks[0].notes.resize(cells, Note::default());
    // A one-shot instrument makes a crisp click; the looping one in slot 2 sustains and blurs
    // the very onsets this is built to measure.
    let instrument: u8 = a.next().map_or(4, |v| v.parse().unwrap());
    let mut keep = module.blocks[0].note(0, 0).unwrap_or_default();
    keep.instrument = instrument;
    keep.command = 0;
    keep.data = 0;
    for block in &mut module.blocks {
        for line in 0..block.lines as usize {
            for track in 0..block.tracks as usize {
                if let Some(cell) = block.note_mut(line, track) {
                    *cell = Note::default();
                }
            }
        }
    }
    *module.blocks[0].note_mut(0, 0).unwrap() = keep;
    if let Some(sequence) = module.song.sequences.first_mut() {
        sequence.blocks = vec![0];
    }
    println!(
        "block 0 is {} lines, one note on line 0, order [0]",
        module.blocks[0].lines
    );
    let mut bytes = module.save().unwrap();
    // The song header's tempo fields are not modelled by the writer, so they are set by hand.
    let song = u32::from_be_bytes(bytes[8..12].try_into().unwrap()) as usize;
    if let Some(tempo) = a.next() {
        let tempo: u16 = tempo.parse().unwrap();
        bytes[song + 764..song + 766].copy_from_slice(&tempo.to_be_bytes());
    }
    if let Some(flags2) = a.next() {
        bytes[song + 768] = flags2.parse().unwrap();
    }
    if let Some(ticks) = a.next() {
        bytes[song + 769] = ticks.parse().unwrap();
    }
    std::fs::write(&output, bytes).unwrap();
}
