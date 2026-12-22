// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Survey the SoundFonts kept to test against: every `.sf2` and `.sf3` in a directory, `assets/`
//! by default, which is excluded locally and never committed (PLAN.md, "Test material").
//!
//!     cargo run --release --features sf2 --example fonts [-- dir]
//!
//! For each font: how long it takes to read, the samples that had to be silenced to read it, and
//! for each preset the keys it sounds on, played as a SoundFont instrument plays them (C-3 is key
//! 48), with its loudest peak. A preset that clips or goes non-finite is flagged, and so is one
//! that sounds on no key — unless the font had a broken sample silenced, which explains it, as
//! Trance.sf2's "Rev.&Norm. Cymbals" plays only `*Crash5`. A flag fails the run.

use std::process::ExitCode;

use rocktamed::replay::Player;
use rocktamed::sf2;

fn main() -> ExitCode {
    let dir = std::env::args().nth(1).unwrap_or_else(|| "assets".into());
    let Ok(entries) = std::fs::read_dir(&dir) else {
        eprintln!("{dir}: no such directory");
        return ExitCode::FAILURE;
    };
    let mut paths: Vec<_> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("sf2") || e.eq_ignore_ascii_case("sf3"))
        })
        .collect();
    paths.sort();
    let mut failed = 0;
    for path in &paths {
        let started = std::time::Instant::now();
        let (font, silenced) = match sf2::load_checked(path) {
            Ok(read) => read,
            Err(e) => {
                println!("FAIL  {}: {e}", path.display());
                failed += 1;
                continue;
            }
        };
        let presets = sf2::presets(&font);
        println!(
            "{}: read in {:.1?}, {} presets{}",
            path.display(),
            started.elapsed(),
            presets.len(),
            if silenced.is_empty() {
                String::new()
            } else {
                format!(", silenced {}", silenced.join(", "))
            }
        );
        for p in &presets {
            let (keys, peak, finite) = sweep(&font, p.bank, p.program);
            let range = match (keys.first(), keys.last()) {
                (Some(a), Some(b)) => format!("keys {a}..={b} ({})", keys.len()),
                _ => "no key".into(),
            };
            let flag = if !finite || peak > 1.0 || (keys.is_empty() && silenced.is_empty()) {
                failed += 1;
                "FLAG"
            } else if keys.is_empty() {
                "MUTE"
            } else {
                "    "
            };
            println!(
                "{flag}  {:03}:{:03} {:<24} {range}, peak {peak:.3}",
                p.bank, p.program, p.name
            );
        }
    }
    if failed == 0 {
        ExitCode::SUCCESS
    } else {
        println!("{failed} flagged");
        ExitCode::FAILURE
    }
}

/// Play every key of a preset for a fifth of a second, as a SoundFont instrument's own synth: the
/// keys that sound, the loudest peak, and whether every sample came out finite.
fn sweep(font: &sf2::SoundFont, bank: u8, program: u8) -> (Vec<u8>, f32, bool) {
    let rate = 44_100;
    let mut synth = sf2::Synth::for_slot(font, rate, 0).expect("a font that read makes a synth");
    synth.set_patch(bank, program);
    let mut module = rocktamed::mmd::Module::new_song().expect("the new-song template parses");
    module.song.instruments[0].volume = 64;
    let mut player = Player::new(module, rate);
    player.set_font_slots(1);
    player.stop();
    let (mut keys, mut loudest, mut finite) = (Vec::new(), 0f32, true);
    let mut out = vec![0.0f32; rate as usize / 5 * 2];
    for key in 0..128u8 {
        synth.reset();
        player.jam_on(key, key as i16 - 23, 1, 127);
        out.fill(0.0);
        rocktamed::midi::render(&mut player, &mut out, &mut [&mut synth]);
        player.jam_off(key);
        let peak = out.iter().fold(0f32, |a, s| a.max(s.abs()));
        finite &= out.iter().all(|s| s.is_finite());
        if peak > 1e-3 {
            keys.push(key);
        }
        loudest = loudest.max(peak);
    }
    (keys, loudest, finite)
}
