// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Parse and render a whole directory of modules, and report what broke.
//!
//!     cargo run --release --example survey -- tracks/
//!
//! Rendering in process rather than through the renderer binary keeps a corpus of several hundred
//! modules to a few seconds. Nothing is written out: this answers "does it parse, does it make
//! sound, and which commands does real music actually use", which is what a corpus is for.

use std::collections::BTreeMap;

use rocktamed::mmd::{Module, SampleData};
use rocktamed::replay::Player;

const RATE: u32 = 22_050;
const SECONDS: usize = 4;

#[derive(Default)]
struct Totals {
    files: usize,
    failed: usize,
    silent: Vec<String>,
    formats: BTreeMap<String, usize>,
    instruments: BTreeMap<&'static str, usize>,
    commands: BTreeMap<u8, usize>,
    /// Modules that did not come back out of `save` as the bytes that went in.
    unstable: Vec<String>,
}

fn main() {
    let dir = std::env::args().nth(1).unwrap_or_else(|| "tracks".into());
    let mut paths: Vec<_> = std::fs::read_dir(&dir)
        .expect("directory")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("med")))
        .collect();
    paths.sort();

    let mut totals = Totals::default();
    for path in &paths {
        totals.files += 1;
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let Ok(raw) = std::fs::read(path) else {
            continue;
        };

        let module = match Module::parse(&raw) {
            Ok(module) => module,
            Err(e) => {
                totals.failed += 1;
                println!("PARSE  {name}: {e}");
                continue;
            }
        };

        // Saving an untouched module has to return the file it came from. This is the one check
        // that covers every cell of every block in the corpus at once: a packing bug anywhere
        // shows up as a byte that moved.
        match module.save() {
            Ok(out) if out == raw => {}
            Ok(_) => totals.unstable.push(format!("{name}: bytes moved")),
            Err(e) => totals.unstable.push(format!("{name}: {e}")),
        }

        *totals
            .formats
            .entry(format!("{:?}", module.format))
            .or_default() += 1;
        for sample in &module.samples {
            let kind = match sample.as_ref().map(|s| &s.data) {
                None => "empty",
                Some(SampleData::Pcm8(_)) => "pcm8",
                Some(SampleData::Pcm16(_)) => "pcm16",
                Some(SampleData::MultiOctave { .. }) => "multi-octave",
                Some(SampleData::Synth(_)) => "synth",
                Some(SampleData::Hybrid(_)) => "hybrid",
            };
            *totals.instruments.entry(kind).or_default() += 1;
        }
        for block in &module.blocks {
            for note in &block.notes {
                if note.command != 0 {
                    *totals.commands.entry(note.command).or_default() += 1;
                }
            }
        }

        let mut out = vec![0.0f32; RATE as usize * SECONDS * 2];
        Player::new(module, RATE).render(&mut out);
        if out.iter().all(|s| *s == 0.0) {
            totals.silent.push(name);
        }
    }

    println!(
        "\n{} modules, {} failed to parse",
        totals.files, totals.failed
    );
    println!("formats: {:?}", totals.formats);
    println!("instruments: {:?}", totals.instruments);
    println!("{} silent after {SECONDS}s", totals.silent.len());
    for name in totals.silent.iter().take(20) {
        println!("  silent: {name}");
    }
    let commands: Vec<String> = totals
        .commands
        .iter()
        .map(|(c, n)| format!("{c:02X}:{n}"))
        .collect();
    println!("commands: {}", commands.join(" "));
    println!("{} modules did not survive a save", totals.unstable.len());
    for what in &totals.unstable {
        println!("  save: {what}");
    }
}
