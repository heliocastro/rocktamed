// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Every song given is written as RMED, read back and rendered, and must give the same samples
//! and the same MIDI as before; then the file is damaged in many ways, and must never crash the
//! reader.
//!
//! ```text
//! cargo run --release --features rmed --example rmedtest -- tracks/*.med
//! ```

use std::sync::atomic::{AtomicUsize, Ordering};

use rocktamed::{load, midi::Recorder, mmd::Module, replay::Player, rmed};

const RATE: u32 = 11_025;
const SECONDS: usize = 40;

/// The song's first seconds from the start, and its last blocks, as samples and MIDI.
fn rendered(module: &Module) -> (Vec<f32>, String) {
    let order = rocktamed::replay::song_order(module).len();
    let (mut samples, mut midi) = (Vec::new(), String::new());
    for from in [0, order / 2, order * 9 / 10] {
        let mut player = Player::new(module.clone(), RATE);
        player.start_at(from);
        let mut out = vec![0.0; RATE as usize * 2 * SECONDS / 3];
        let mut recorder = Recorder::default();
        player.render_midi(&mut out, &mut recorder);
        samples.extend(out);
        midi += &format!("{:?}", recorder.events);
    }
    (samples, midi)
}

fn check(path: &str) -> Result<(usize, usize), String> {
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    let song = load::song(&data)?;
    let file = rmed::write(&song.module, &song.extras).map_err(|e| e.to_string())?;
    let read = rmed::read(&file).map_err(|e| format!("reading back: {e}"))?;
    if !read.warnings.is_empty() {
        return Err(read.warnings.join("; "));
    }
    let (before, after) = (rendered(&song.module), rendered(&read.module));
    if let Some(at) = (0..before.0.len()).find(|&i| before.0[i] != after.0[i]) {
        return Err(format!("sample {at} differs"));
    }
    if before.1 != after.1 {
        return Err("the MIDI differs".into());
    }
    let again = rmed::write(&read.module, &read.extras).map_err(|e| e.to_string())?;
    let second = rmed::read(&again).map_err(|e| e.to_string())?;
    if again != rmed::write(&second.module, &second.extras).map_err(|e| e.to_string())? {
        return Err("a second save is another file".into());
    }

    // A linear congruential step is enough to pick bytes with.
    let mut seed = data.len() as u32;
    let mut next = || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) as usize
    };
    for round in 0..12 {
        let mut bad = file.clone();
        if round % 3 == 0 {
            bad.truncate(next() % file.len());
        } else {
            // Mostly in the first part, where the settings are.
            let room = if round % 2 == 0 {
                bad.len()
            } else {
                bad.len().min(4096)
            };
            let at = next() % room;
            bad[at] ^= 1 << (next() % 8);
        }
        if let Ok(read) = rmed::read(&bad) {
            // A bit the decompressor never looks at changes nothing in the song.
            let same = rmed::write(&read.module, &read.extras).ok().as_ref() == Some(&again);
            if read.warnings.is_empty() && !same {
                return Err(format!("damage went unnoticed, round {round}"));
            }
        }
    }
    Ok((data.len(), file.len()))
}

fn main() {
    let paths: Vec<String> = std::env::args().skip(1).collect();
    let (next, failed) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let (before, after) = (AtomicUsize::new(0), AtomicUsize::new(0));
    std::thread::scope(|s| {
        for _ in 0..6 {
            s.spawn(|| {
                while let Some(path) = paths.get(next.fetch_add(1, Ordering::Relaxed)) {
                    match check(path) {
                        Ok((was, is)) => {
                            before.fetch_add(was, Ordering::Relaxed);
                            after.fetch_add(is, Ordering::Relaxed);
                        }
                        Err(e) => {
                            failed.fetch_add(1, Ordering::Relaxed);
                            println!("{path}: {e}");
                        }
                    }
                }
            });
        }
    });
    let failed = failed.into_inner();
    println!(
        "{} songs, {failed} failed; {:.1} MB as {:.1} MB",
        paths.len(),
        before.into_inner() as f64 / 1e6,
        after.into_inner() as f64 / 1e6
    );
    if failed != 0 {
        std::process::exit(1);
    }
}
