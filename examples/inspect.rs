// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a module says about itself, and how fast this player walks it.
//!
//!     cargo run --example inspect -- song.med [block]
//!
//! The line rate is what a recording of the original is compared against: see
//! `docs/src/re/23-timing.md`.

use rocktamed::mmd::Module;
use rocktamed::replay::Player;

const RATE: u32 = 44_100;
/// One millisecond of audio per step, so the measured line duration is good to a millisecond.
const STEP_MS: usize = 1;

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().expect("usage: inspect <module> [block]");
    let block: Option<usize> = args.next().map(|v| v.parse().expect("block number"));
    let module = Module::parse(&std::fs::read(&path).expect("read")).expect("parse");

    let song = &module.song;
    println!(
        "{:?}: tempo {} ticks/line {} flags {:#04x} flags2 {:#04x} ({} lines per beat, bpm mode {})",
        module.format,
        song.default_tempo,
        song.tempo2,
        song.flags,
        song.flags2,
        (song.flags2 & 0x1F) + 1,
        if song.flags2 & 0x20 != 0 { "on" } else { "off" }
    );
    println!(
        "{} blocks, order {:?}",
        module.blocks.len(),
        song.sequences
            .first()
            .map(|s| s.blocks.clone())
            .unwrap_or_default()
    );

    if let Some(which) = block {
        let b = &module.blocks[which];
        println!("block {which}: {} tracks x {} lines", b.tracks, b.lines);
        for line in 0..b.lines as usize {
            let cells: Vec<String> = (0..b.tracks as usize)
                .map(|t| {
                    let n = b.note(line, t).unwrap_or_default();
                    if n.is_empty() {
                        "--- -- ----".into()
                    } else {
                        format!(
                            "{:03} {:02X} {:02X}{:02X}",
                            n.note, n.instrument, n.command, n.data
                        )
                    }
                })
                .collect();
            println!("{line:02} {}", cells.join(" | "));
        }
        return;
    }

    // Walk the player in millisecond steps and time the line changes.
    let mut player = Player::new(module, RATE);
    let mut buffer = vec![0.0f32; 2 * (RATE as usize / 1000) * STEP_MS];
    let mut last = player.playhead();
    let mut changes: Vec<usize> = Vec::new();
    for ms in 0..12_000 {
        player.render(&mut buffer);
        let head = player.playhead();
        if (head.line, head.block) != (last.line, last.block) {
            changes.push(ms);
            last = head;
        }
    }
    let mut gaps: Vec<usize> = changes.windows(2).map(|w| w[1] - w[0]).collect();
    gaps.sort_unstable();
    match gaps.get(gaps.len() / 2) {
        Some(&median) => println!(
            "{} line changes in 12 s: {median} ms per line, {:.2} lines/s",
            changes.len(),
            1000.0 / median as f64
        ),
        None => println!("the player did not move in 12 s"),
    }
}
