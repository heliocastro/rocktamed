// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Play a module through the default audio device.
//!
//!     cargo run --features audio --bin rocktamed-play -- song.med [--no-echo]
//!
//! `--no-echo` leaves out the echo a mixing-mode song asks for.
//!
//! The replay core renders interleaved stereo `f32` at whatever rate it is given, so this adapter
//! only has to bridge three things the device chooses and the core does not: the sample format,
//! the channel count, and the buffer size.

use std::process::ExitCode;
use std::sync::mpsc;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SizedSample};
use rocktamed::replay::Player;

/// Frames of stereo scratch the callback renders into. A callback asking for more than this is
/// served in several passes, which is safe because the core carries its tick remainder across
/// calls — the same property `buffer_size_does_not_change_the_output` tests.
const SCRATCH_FRAMES: usize = 8192;

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let echo = !args.iter().any(|a| a == "--no-echo");
    args.retain(|a| a != "--no-echo");
    let [path] = args.as_slice() else {
        eprintln!("usage: rocktamed-play <module> [--no-echo]");
        return ExitCode::FAILURE;
    };
    match play(path, echo) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{path}: {e}");
            ExitCode::FAILURE
        }
    }
}

fn play(path: &str, echo: bool) -> Result<(), Box<dyn std::error::Error>> {
    let song = rocktamed::load::song(&std::fs::read(path)?)?;
    for warning in &song.warnings {
        eprintln!("{path}: {warning}");
    }
    let module = song.module;

    let device = cpal::default_host()
        .default_output_device()
        .ok_or("no default output device")?;
    let config = device.default_output_config()?;
    let rate = config.sample_rate();
    let channels = config.channels();
    if let Ok(description) = device.description() {
        println!("device: {}", description.name());
    }
    println!(
        "{} Hz, {channels} channel(s), {:?} -- ctrl-c to stop",
        rate,
        config.sample_format()
    );

    let mut player = Player::new(module, rate);
    player.set_echo(echo);
    // Every format cpal can hand us, rather than only the one this machine happens to use.
    match config.sample_format() {
        cpal::SampleFormat::F32 => stream::<f32>(&device, config, player, channels),
        cpal::SampleFormat::I16 => stream::<i16>(&device, config, player, channels),
        cpal::SampleFormat::U16 => stream::<u16>(&device, config, player, channels),
        other => Err(format!("unsupported sample format {other:?}").into()),
    }
}

/// Lay interleaved stereo out across however many channels the device has.
///
/// One channel gets the two sides summed; two or more get the pair, and anything past the pair
/// stays silent — this is a stereo player, and guessing at a surround layout would be worse.
fn spread<T: SizedSample + FromSample<f32>>(stereo: &[f32], block: &mut [T], channels: usize) {
    for (frame, pair) in block.chunks_mut(channels).zip(stereo.as_chunks::<2>().0) {
        match frame {
            [mono] => *mono = T::from_sample((pair[0] + pair[1]) * 0.5),
            [left, right, rest @ ..] => {
                *left = T::from_sample(pair[0]);
                *right = T::from_sample(pair[1]);
                rest.fill(T::from_sample(0.0f32));
            }
            [] => {}
        }
    }
}

fn stream<T>(
    device: &cpal::Device,
    config: cpal::SupportedStreamConfig,
    mut player: Player,
    channels: u16,
) -> Result<(), Box<dyn std::error::Error>>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = channels as usize;
    // Allocated here, never in the callback.
    let mut scratch = vec![0.0f32; SCRATCH_FRAMES * 2];
    let (finished, wait) = mpsc::channel();

    let stream = device.build_output_stream::<T, _, _>(
        config.into(),
        move |out: &mut [T], _| {
            let frames = out.len() / channels;
            let mut done = 0;
            while done < frames {
                let run = (frames - done).min(SCRATCH_FRAMES);
                let stereo = &mut scratch[..run * 2];
                player.render(stereo);
                let block = &mut out[done * channels..(done + run) * channels];
                spread(stereo, block, channels);
                done += run;
            }
            if player.is_stopped() {
                let _ = finished.send(());
            }
        },
        |e| eprintln!("stream error: {e}"),
        None,
    )?;

    stream.play()?;
    wait.recv()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spread_sums_into_a_mono_device() {
        let stereo = [1.0f32, -1.0, 0.5, 0.5];
        let mut out = [0.0f32; 2];
        spread(&stereo, &mut out, 1);
        assert_eq!(
            out,
            [0.0, 0.5],
            "a mono device hears both sides, not just the left"
        );
    }

    #[test]
    fn spread_fills_a_stereo_device() {
        let stereo = [0.25f32, -0.25, 1.0, -1.0];
        let mut out = [0.0f32; 4];
        spread(&stereo, &mut out, 2);
        assert_eq!(out, [0.25, -0.25, 1.0, -1.0]);
    }

    /// The machine this was written on has a four-channel interface, which the previous version of
    /// this adapter refused outright.
    #[test]
    fn spread_silences_the_channels_past_the_pair() {
        let stereo = [0.5f32, -0.5];
        let mut out = [9.0f32; 4];
        spread(&stereo, &mut out, 4);
        assert_eq!(out, [0.5, -0.5, 0.0, 0.0]);
    }

    #[test]
    fn spread_converts_to_the_device_format() {
        let stereo = [1.0f32, -1.0];
        let mut out = [0i16; 2];
        spread(&stereo, &mut out, 2);
        assert_eq!(out, [i16::MAX, i16::MIN]);
    }
}
