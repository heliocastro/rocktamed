// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Make a MIDI test module, and print the bytes this player says the original will send for it.
//!
//!     cargo run --example miditest -- in.med out.med [slot] [channel] [preset]
//!
//! The corpus has no MIDI instruments at all, so the modules that check the MIDI stream against
//! the original have to be built. This turns one instrument slot of an existing module into a
//! MIDI instrument — channel and preset set, volume at full — leaving every note where it was, and
//! writes the result. Then it plays the result here and prints what goes on the wire, which is
//! what a capture of the original's serial port is compared against (docs/src/re/24-midi-note-on.md).

use rocktamed::midi::{self, Recorder};
use rocktamed::mmd::Module;
use rocktamed::replay::Player;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |i: usize, default: u8| args.get(i).and_then(|v| v.parse().ok()).unwrap_or(default);
    let (input, output) = match (args.first(), args.get(1)) {
        (Some(i), Some(o)) => (i, o),
        _ => {
            eprintln!("usage: miditest <in.med> <out.med> [slot] [channel] [preset] [seconds]");
            std::process::exit(2);
        }
    };
    let (slot, channel, preset, seconds) = (arg(2, 1), arg(3, 1), arg(4, 1), arg(5, 10));

    let mut module = Module::parse(&std::fs::read(input).expect("read")).expect("parse");
    let instrument = &mut module.song.instruments[slot as usize - 1];
    instrument.midi_channel = channel;
    instrument.midi_preset = preset;
    instrument.volume = 64;
    // An extension entry long enough to carry a long preset overrides the header's, even at 0,
    // and MMD3 files usually have one: set it too, or the preset above is never sent.
    if let Some(long) = module
        .instrument_ext
        .get_mut(slot as usize - 1)
        .and_then(|e| e.long_midi_preset.as_mut())
    {
        *long = preset as u16;
    }
    std::fs::write(output, module.save().expect("save")).expect("write");

    let mut player = Player::new(
        Module::parse(&std::fs::read(output).unwrap()).unwrap(),
        44_100,
    );
    // The original player loops the song, and a capture of it runs for as long as it was left to.
    player.set_looping(true);
    let mut recorder = Recorder::default();
    let mut buffer = vec![0.0f32; 2 * 44_100 * seconds as usize];
    player.render_midi(&mut buffer, &mut recorder);

    let bytes = midi::wire(recorder.events.iter().map(|(f, m)| (*f, m.as_slice())));
    println!(
        "{output}: slot {slot} on channel {channel}, preset {preset}; {} messages, {} bytes on the wire in {seconds}s",
        recorder.events.len(),
        bytes.len()
    );
    for line in bytes.chunks(24) {
        println!(
            "  {}",
            line.iter()
                .map(|b| format!("{b:02x}"))
                .collect::<Vec<_>>()
                .join(" ")
        );
    }
}
