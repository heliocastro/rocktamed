// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Render a module to a WAV file. No audio device, no dependencies.
//!
//!     cargo run --bin rocktamed-render -- song.med out.wav [seconds]

use std::process::ExitCode;

use rocktamed::{mmd::Module, replay::Player, wav};

const RATE: u32 = 44_100;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [input, output, rest @ ..] = args.as_slice() else {
        eprintln!("usage: rocktamed-render <module> <out.wav> [seconds]");
        return ExitCode::FAILURE;
    };
    let seconds: f32 = rest.first().and_then(|s| s.parse().ok()).unwrap_or(30.0);

    let data = match std::fs::read(input) {
        Ok(data) => data,
        Err(e) => {
            eprintln!("{input}: {e}");
            return ExitCode::FAILURE;
        }
    };
    let module = match Module::parse(&data) {
        Ok(module) => module,
        Err(e) => {
            eprintln!("{input}: {e}");
            return ExitCode::FAILURE;
        }
    };

    let mut player = Player::new(module, RATE);
    let mut samples = vec![0.0f32; (RATE as f32 * seconds) as usize * 2];
    player.render(&mut samples);

    if let Err(e) = std::fs::write(output, wav::stereo_16(&samples, RATE)) {
        eprintln!("{output}: {e}");
        return ExitCode::FAILURE;
    }
    println!("wrote {output}: {seconds}s at {RATE} Hz");
    ExitCode::SUCCESS
}
