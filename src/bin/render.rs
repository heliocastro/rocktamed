// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Render a module to a file. No audio device.
//!
//!     cargo run --bin rocktamed-render -- song.med out.wav [seconds] [--loop]
//!     cargo run --features flac --bin rocktamed-render -- song.med out.flac [seconds]
//!     cargo run --bin rocktamed-render -- song.med out.mid [seconds]
//!
//! The output format follows the extension. WAV needs nothing but the standard library; FLAC is
//! behind the optional `flac` feature. `--loop` plays the song round again at its end, as the
//! original player does, which is what a render compared against a recording of it wants.

use std::process::ExitCode;

use rocktamed::{midi, mmd::Module, replay::Player, wav};

const RATE: u32 = 44_100;

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let looping = args.iter().any(|a| a == "--loop");
    args.retain(|a| a != "--loop");
    let [input, output, rest @ ..] = args.as_slice() else {
        eprintln!("usage: rocktamed-render <module> <out.wav|out.flac|out.mid> [seconds] [--loop]");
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
    player.set_looping(looping);
    let mut samples = vec![0.0f32; (RATE as f32 * seconds) as usize * 2];
    let encoded = if output.to_ascii_lowercase().ends_with(".mid") {
        let mut recorder = midi::Recorder::default();
        player.render_midi(&mut samples, &mut recorder);
        if recorder.events.is_empty() {
            eprintln!("{input}: no MIDI instruments play in the first {seconds}s");
        }
        Ok(midi::smf(
            &recorder.events,
            RATE,
            (samples.len() / 2) as u64,
        ))
    } else {
        player.render(&mut samples);
        encode(output, &samples)
    };
    let encoded = match encoded {
        Ok(bytes) => bytes,
        Err(e) => {
            eprintln!("{output}: {e}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(e) = std::fs::write(output, &encoded) {
        eprintln!("{output}: {e}");
        return ExitCode::FAILURE;
    }
    println!(
        "wrote {output}: {seconds}s at {RATE} Hz, {} bytes",
        encoded.len()
    );
    ExitCode::SUCCESS
}

/// Pick the format from the file extension.
fn encode(output: &str, samples: &[f32]) -> Result<Vec<u8>, String> {
    let extension = output.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match extension.as_str() {
        "wav" => Ok(wav::stereo_16(samples, RATE)),
        #[cfg(feature = "flac")]
        "flac" => rocktamed::flac::stereo_16(samples, RATE),
        #[cfg(not(feature = "flac"))]
        "flac" => Err("built without FLAC support: rebuild with --features flac".into()),
        other => Err(format!(
            "unknown output format {other:?}; use .wav, .flac or .mid"
        )),
    }
}
