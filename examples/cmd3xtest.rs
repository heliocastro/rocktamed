// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Make the two modules that check commands `31`–`3F` against the original, and print the bytes
//! this player predicts for each.
//!
//!     cargo run --example cmd3xtest -- DIR
//!
//! Both are a new song with slot 1 a MIDI instrument on channel 1, one held note on line 0 and
//! then `31 40`, `32 41`, `33 42`, `34 43`, `35 44`, `36 45`, `33 46` and `3F 47` on lines 1 to
//! 8. `cmd3x_none.med` carries no `MMDMIDICmd3x`; `cmd3x_kinds.med` sets the first six to each
//! kind in turn, 0 to 5, and `cmd3x_lsb.med` all six to kind 1 with controllers 7 to 12
//! (docs/src/re/28-midi-cmd3x.md).

use rocktamed::midi::{wire, Recorder};
use rocktamed::mmd::{Module, Note};
use rocktamed::replay::Player;

fn main() {
    let dir = std::env::args().nth(1).expect("usage: cmd3xtest DIR");
    for (name, settings) in [
        ("cmd3x_none.med", vec![]),
        (
            "cmd3x_kinds.med",
            vec![
                (0, 74),
                (1, 7),
                (2, 0x0102),
                (3, 0x0102),
                (4, 0x0203),
                (5, 0x0203),
            ],
        ),
        (
            "cmd3x_lsb.med",
            vec![(1, 7), (1, 8), (1, 9), (1, 10), (1, 11), (1, 12)],
        ),
    ] {
        let mut module = Module::new_song().expect("the new-song template parses");
        module.song.instruments[0].midi_channel = 1;
        module.song.instruments[0].volume = 64;
        module.midi_cmd3x = settings;
        let block = &mut module.blocks[0];
        *block.note_mut(0, 0).unwrap() = Note {
            note: 25,
            instrument: 1,
            ..Note::default()
        };
        let commands = [
            (0x31, 0x40),
            (0x32, 0x41),
            (0x33, 0x42),
            (0x34, 0x43),
            (0x35, 0x44),
            (0x36, 0x45),
            (0x33, 0x46),
            (0x3F, 0x47),
        ];
        for (line, (command, data)) in commands.into_iter().enumerate() {
            let cell = block.note_mut(line + 1, 0).unwrap();
            cell.command = command;
            cell.data = data;
        }
        let path = format!("{dir}/{name}");
        std::fs::write(&path, module.save().expect("save")).expect("write");

        let mut player = Player::new(
            Module::parse(&std::fs::read(&path).unwrap()).unwrap(),
            44_100,
        );
        let mut recorder = Recorder::default();
        // Nine lines at 125 BPM, four lines to the beat: 1.08 s. Two seconds is past the last.
        player.render_midi(&mut vec![0.0; 44_100 * 2 * 2], &mut recorder);
        let bytes = wire(recorder.events.iter().map(|(f, m)| (*f, m.as_slice())));
        println!("{path}:");
        println!(
            "  {}",
            bytes
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<Vec<_>>()
                .join(" ")
        );
    }
}
