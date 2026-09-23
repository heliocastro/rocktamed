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

use rocktamed::mmd::{Block, Module, SampleData};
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
    /// Modules that did not survive having a block appended.
    ungrown: Vec<String>,
    /// Modules whose player had already stopped within the rendered window.
    stopped: Vec<String>,
}

/// Append a block, save, read back, and check that nothing that was there before moved.
fn grows(module: &Module) -> Result<(), String> {
    let mut grown = module.clone();
    let mut block = Block::new(4, 8);
    block.note_mut(3, 2).unwrap().note = 25;
    grown.blocks.push(block);
    let added = grown.blocks.len() - 1;
    if let Some(sequence) = grown.song.sequences.first_mut() {
        sequence.blocks.push(added as u16);
    }

    let bytes = grown.save().map_err(|e| e.to_string())?;
    let out = Module::parse(&bytes).map_err(|e| e.to_string())?;
    if out.blocks.len() != grown.blocks.len() {
        return Err(format!(
            "{} blocks came back, not {}",
            out.blocks.len(),
            grown.blocks.len()
        ));
    }
    if out.blocks[added].note(3, 2).map(|n| n.note) != Some(25) {
        return Err("the appended block did not come back".into());
    }
    for (i, (was, now)) in module.blocks.iter().zip(&out.blocks).enumerate() {
        if was.notes != now.notes || was.lines != now.lines || was.tracks != now.tracks {
            return Err(format!("block {i} changed"));
        }
    }
    if out.song.default_tempo != module.song.default_tempo
        || out.samples.len() != module.samples.len()
        || out.name != module.name
    {
        return Err("the song header did not survive".into());
    }
    Ok(())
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

        // And the structural half of the writer: growing the file must not disturb what was
        // already in it. Every module in the corpus gets a block appended and read back.
        if let Err(e) = grows(&module) {
            totals.ungrown.push(format!("{name}: {e}"));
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
        let mut player = Player::new(module, RATE);
        player.render(&mut out);
        if out.iter().all(|s| *s == 0.0) {
            totals.silent.push(name.clone());
        }
        // A song that has stopped this early is nearly always a command being mishandled rather
        // than a song that is really four seconds long: treating 0F00 as a stop rather than as
        // "next sequence entry" put 121 modules in here.
        if player.is_stopped() {
            totals.stopped.push(name);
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
    println!("{} stopped within {SECONDS}s", totals.stopped.len());
    for name in totals.stopped.iter().take(10) {
        println!("  stopped: {name}");
    }
    println!(
        "{} modules did not survive gaining a block",
        totals.ungrown.len()
    );
    for what in &totals.ungrown {
        println!("  grow: {what}");
    }
}
