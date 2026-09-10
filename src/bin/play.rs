// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Play a module through the default audio device.
//!
//!     cargo run --features audio --bin rocktamed-play -- song.med
//!
//! The whole adapter is `Player::render` called from cpal's callback: the core already renders
//! into a caller-supplied buffer at the device's own rate, so there is nothing to convert and
//! nothing to lock.

use std::process::ExitCode;
use std::sync::mpsc;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use rocktamed::{mmd::Module, replay::Player};

fn main() -> ExitCode {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("usage: rocktamed-play <module>");
        return ExitCode::FAILURE;
    };
    match play(&path) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{path}: {e}");
            ExitCode::FAILURE
        }
    }
}

fn play(path: &str) -> Result<(), Box<dyn std::error::Error>> {
    let module = Module::parse(&std::fs::read(path)?)?;

    let device = cpal::default_host()
        .default_output_device()
        .ok_or("no default output device")?;
    let config = device.default_output_config()?;
    let rate = config.sample_rate();
    let channels = config.channels() as usize;
    if channels != 2 {
        return Err(format!("need a stereo device, this one has {channels} channels").into());
    }

    let mut player = Player::new(module, rate);
    // The callback owns the player; it tells the main thread when the song is over.
    let (done, finished) = mpsc::channel();

    let stream = device.build_output_stream(
        config.into(),
        move |out: &mut [f32], _| {
            player.render(out);
            if player.is_stopped() {
                let _ = done.send(());
            }
        },
        |e| eprintln!("stream error: {e}"),
        None,
    )?;

    stream.play()?;
    println!("playing at {rate} Hz -- ctrl-c to stop");
    finished.recv()?;
    Ok(())
}
