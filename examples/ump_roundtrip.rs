// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Send every module of a folder's MIDI stream to MIDI 2.0 and back, and check that it means what
//! it meant (`rocktamed::ump`).
//!
//!     cargo run --release --example ump_roundtrip -- tracks [seconds]
//!
//! The corpus has no MIDI instruments, so each module's slots are turned into MIDI instruments
//! as `miditest` turns one: slot `n` on channel `n` mod 16 + 1 with preset `n`, volume at full.
//! Its MIDI dumps go in too, one after the other. Every message the player sends goes through
//! `ump::from_midi1` and `ump::to_midi1`; what comes back has to be the same bytes, or for a
//! velocity-zero note-on — which is how `Player_midi` releases a note — the note-off it means.
//! Exits 1 on anything else.

use rocktamed::midi::Recorder;
use rocktamed::mmd::Module;
use rocktamed::replay::Player;
use rocktamed::ump;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(dir) = args.first() else {
        eprintln!("usage: ump_roundtrip <folder> [seconds]");
        std::process::exit(2);
    };
    let seconds: usize = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(30);
    let mut paths: Vec<_> = std::fs::read_dir(dir)
        .expect("read the folder")
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("med")))
        .collect();
    paths.sort();

    let (mut modules, mut messages, mut packets, mut released, mut wrong) = (0, 0, 0, 0, 0);
    // By status, high nibble; system messages each by their own byte.
    let mut kinds = std::collections::BTreeMap::<u8, usize>::new();
    for path in &paths {
        let Ok(mut module) = std::fs::read(path)
            .map_err(|e| e.to_string())
            .and_then(|raw| Module::parse(&raw).map_err(|e| e.to_string()))
        else {
            continue;
        };
        for (slot, instrument) in module.song.instruments.iter_mut().enumerate() {
            instrument.midi_channel = slot as u8 % 16 + 1;
            instrument.midi_preset = slot as u8 + 1;
            instrument.volume = 64;
        }
        for (slot, ext) in module.instrument_ext.iter_mut().enumerate() {
            if let Some(long) = ext.long_midi_preset.as_mut() {
                *long = slot as u16 + 1;
            }
        }
        let dumps: Vec<Vec<u8>> = module.midi_dumps.iter().map(|d| d.data.clone()).collect();

        let mut player = Player::new(module, 44_100);
        let mut recorder = Recorder::default();
        let mut buffer = vec![0.0f32; 2 * 44_100 * seconds];
        player.render_midi(&mut buffer, &mut recorder);
        modules += 1;

        let sent = recorder.events.iter().map(|(_, m)| m.clone()).chain(dumps);
        for message in sent {
            messages += 1;
            if let Some(&status) = message.first() {
                let kind = if status >= 0xF0 {
                    status
                } else {
                    status & 0xF0
                };
                *kinds.entry(kind).or_default() += 1;
            }
            let mut back = Vec::new();
            let mut ended = 0;
            ump::from_midi1(0, &message, |packet| {
                packets += 1;
                ended += ump::to_midi1(&packet, &mut back) as usize;
            });
            if back != message && ump::same_meaning(&message, &back) {
                released += 1;
            } else if back != message || ended != 1 {
                wrong += 1;
                if wrong <= 10 {
                    println!(
                        "{}: sent {message:02x?}, back {back:02x?}",
                        path.file_name().unwrap_or_default().to_string_lossy()
                    );
                }
            }
        }
    }
    println!(
        "{modules} modules, {messages} messages, {packets} packets: {released} velocity-zero \
         note-ons came back as note-offs, {wrong} came back wrong"
    );
    let kinds: Vec<String> = kinds.iter().map(|(k, n)| format!("{k:02X} ×{n}")).collect();
    println!("by status: {}", kinds.join(", "));
    if wrong > 0 {
        std::process::exit(1);
    }
}
