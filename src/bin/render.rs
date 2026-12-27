// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Render a module to a file. No audio device.
//!
//!     cargo run --bin rocktamed-render -- song.med out.wav [seconds] [--loop]
//!     cargo run --features flac --bin rocktamed-render -- song.med out.flac [seconds]
//!     cargo run --bin rocktamed-render -- song.med out.mid [seconds]
//!     cargo run --features sf2 --bin rocktamed-render -- song.med out.wav [seconds] --sf2 font.sf2
//!     cargo run --features vst3 --bin rocktamed-render -- song.med out.wav [seconds] --vst3 synth.vst3
//!     cargo run --features clap --bin rocktamed-render -- song.med out.wav [seconds] --clap synth.clap
//!
//! The output format follows the extension. WAV needs nothing but the standard library; FLAC is
//! behind the optional `flac` feature. `--loop` plays the song round again at its end, as the
//! original player does, which is what a render compared against a recording of it wants. A take
//! recorded in the editor beside the song (`song.med.take.wav`) is mixed in unless `--no-take`. `--sf2`
//! plays the song's MIDI instruments with a SoundFont, `--vst3` with a VST3 instrument plugin and `--clap` with a CLAP one. Without any of
//! them, an `.rmed` plays through the fonts and plugins it names.

use std::process::ExitCode;

use rocktamed::{midi, replay::Player, wav};

const RATE: u32 = 44_100;

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let looping = args.iter().any(|a| a == "--loop");
    let no_take = args.iter().any(|a| a == "--no-take");
    args.retain(|a| a != "--loop" && a != "--no-take");
    let mut option = |name: &str| match args.iter().position(|a| a == name) {
        Some(at) if at + 1 < args.len() => {
            let path = args.remove(at + 1);
            args.remove(at);
            Ok(Some(path))
        }
        Some(_) => Err(format!("{name} wants a file")),
        None => Ok(None),
    };
    let (font, plugin, clap) = match (option("--sf2"), option("--vst3"), option("--clap")) {
        (Ok(font), Ok(plugin), Ok(clap)) => (font, plugin, clap),
        (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let [input, output, rest @ ..] = args.as_slice() else {
        eprintln!(
            "usage: rocktamed-render <module> <out.wav|out.flac|out.mid> [seconds] [--loop] [--no-take] [--sf2 font.sf2 | --vst3 synth.vst3 | --clap synth.clap]"
        );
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
    let song = match rocktamed::load::song(&data) {
        Ok(song) => song,
        Err(e) => {
            eprintln!("{input}: {e}");
            return ExitCode::FAILURE;
        }
    };

    for warning in &song.warnings {
        eprintln!("{input}: {warning}");
    }
    #[cfg(feature = "rmed")]
    let offset = song.extras.take.as_ref().map(|t| t.offset);
    #[cfg(not(feature = "rmed"))]
    let offset = None;
    let take = (!no_take).then_some(offset);

    // What the song says its instruments play through, unless told of something else.
    #[cfg(feature = "rmed")]
    let mut own = {
        let named = font.is_some() || plugin.is_some() || clap.is_some();
        let midi = output.to_ascii_lowercase().ends_with(".mid");
        let extras = if named || midi {
            Default::default()
        } else {
            song.extras
        };
        let here = rocktamed::voices::folder(input);
        let own = rocktamed::voices::load(&extras, &song.module, &here, RATE);
        for warning in &own.warnings {
            eprintln!("{input}: {warning}");
        }
        own
    };

    let mut player = Player::new(song.module, RATE);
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
    } else if let Some(plugin) = &clap {
        match with_clap(plugin, &mut player, &mut samples) {
            Ok(()) => encode(output, &with_take(input, take, samples)),
            Err(e) => Err(format!("{plugin}: {e}")),
        }
    } else if let Some(plugin) = &plugin {
        match with_plugin(plugin, &mut player, &mut samples) {
            Ok(()) => encode(output, &with_take(input, take, samples)),
            Err(e) => Err(format!("{plugin}: {e}")),
        }
    } else if let Some(font) = &font {
        match with_font(font, &mut player, &mut samples) {
            Ok(()) => encode(output, &with_take(input, take, samples)),
            Err(e) => Err(format!("{font}: {e}")),
        }
    } else {
        #[cfg(feature = "rmed")]
        let own = {
            player.set_font_slots(own.font_slots);
            let mut own: Vec<_> = own.voices.iter_mut().map(|v| &mut **v as _).collect();
            if !own.is_empty() {
                midi::render(&mut player, &mut samples, &mut own);
            }
            !own.is_empty()
        };
        #[cfg(not(feature = "rmed"))]
        let own = false;
        if !own {
            player.render(&mut samples);
        }
        encode(output, &with_take(input, take, samples))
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

#[cfg(feature = "sf2")]
fn with_font(path: &str, player: &mut Player, out: &mut [f32]) -> Result<(), String> {
    let font = rocktamed::sf2::load(path)?;
    rocktamed::sf2::Synth::new(&font, RATE)?.render(player, out);
    Ok(())
}

#[cfg(not(feature = "sf2"))]
fn with_font(_: &str, _: &mut Player, _: &mut [f32]) -> Result<(), String> {
    Err("built without SoundFont support: rebuild with --features sf2".into())
}

#[cfg(feature = "vst3")]
fn with_plugin(path: &str, player: &mut Player, out: &mut [f32]) -> Result<(), String> {
    rocktamed::vst3::Synth::load(path, RATE)?.render(player, out);
    Ok(())
}

#[cfg(not(feature = "vst3"))]
fn with_plugin(_: &str, _: &mut Player, _: &mut [f32]) -> Result<(), String> {
    Err("built without VST3 support: rebuild with --features vst3".into())
}

#[cfg(feature = "clap")]
fn with_clap(path: &str, player: &mut Player, out: &mut [f32]) -> Result<(), String> {
    // The plugin outlives its synth.
    let (_plugin, mut synth) = rocktamed::clap::load(path, None, RATE)?;
    midi::render(player, out, &mut [&mut synth]);
    Ok(())
}

#[cfg(not(feature = "clap"))]
fn with_clap(_: &str, _: &mut Player, _: &mut [f32]) -> Result<(), String> {
    Err("built without CLAP support: rebuild with --features clap".into())
}

/// The render with the song's take mixed in, when it has one beside it (`song.med.take.wav`) and
/// `--no-take` was not given, at the offset an `.rmed` holds or a sidecar keeps: a `take <ms>`
/// line.
fn with_take(input: &str, take: Option<Option<i32>>, mut samples: Vec<f32>) -> Vec<f32> {
    let path = rocktamed::take::path(input);
    let Some(offset) = take.filter(|_| path.exists()) else {
        return samples;
    };
    let kept = || {
        let text = std::fs::read_to_string(format!("{input}.instruments")).ok()?;
        text.lines()
            .find_map(|l| l.strip_prefix("take ")?.trim().parse::<i32>().ok())
    };
    let offset = offset.or_else(kept).unwrap_or(0);
    match std::fs::read(&path)
        .map_err(|e| e.to_string())
        .and_then(|bytes| rocktamed::take::load(&bytes, RATE))
    {
        Ok(take) => {
            rocktamed::take::mix(&mut samples, &take, RATE, offset);
            eprintln!(
                "mixed in {} ({:.1}s, offset {offset} ms)",
                path.display(),
                take.len() as f32 / 2.0 / RATE as f32
            );
        }
        Err(e) => eprintln!("{}: {e}; rendered without it", path.display()),
    }
    samples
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
