// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Whether a VST3 plugin's sound survives being saved: parameters are moved, the state is given to
//! a second instance, and both play the same notes. A third, untouched, shows the difference it made.
//!
//!     cargo run --release --features vst3,rmed --example statetest -- "/Library/Audio/Plug-Ins/VST3/Synth.vst3"

use rocktamed::midi::{MidiSink, Voice};
use rocktamed::mmd::Module;
use rocktamed::rmed::{self, Extras, Plugin, Voice as Song};
use rocktamed::vst3::{patches, State, Synth};

const RATE: u32 = 48_000;

/// Let the plugins' main thread work happen, as the editor's window does: a JUCE plugin reads its
/// parameters and its state there.
fn main_loop(seconds: f64) {
    #[cfg(target_os = "macos")]
    {
        #[link(name = "CoreFoundation", kind = "framework")]
        extern "C" {
            static kCFRunLoopDefaultMode: *const std::ffi::c_void;
            fn CFRunLoopRunInMode(mode: *const std::ffi::c_void, seconds: f64, once: u8) -> i32;
        }
        let end = std::time::Instant::now() + std::time::Duration::from_secs_f64(seconds);
        while std::time::Instant::now() < end {
            // SAFETY: called on the main thread with the system's own mode constant.
            unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.02, 0) };
        }
    }
    #[cfg(not(target_os = "macos"))]
    std::thread::sleep(std::time::Duration::from_secs_f64(seconds));
}

/// Play `seconds` of nothing, a piece at a time, with the main loop served between.
fn settle(synth: &mut Synth, seconds: u32) {
    for _ in 0..seconds * 20 {
        synth.play(&mut vec![0.0; RATE as usize / 20 * 2]);
        main_loop(0.02);
    }
}

/// Two seconds of a chord, after the plugin has had one to settle in.
fn play(synth: &mut Synth) -> Vec<f32> {
    settle(synth, 3);
    let start = synth.frame();
    for note in [48, 60, 67] {
        synth.event(start, &[0x90, note, 100]);
    }
    let mut out = vec![0.0; RATE as usize * 4];
    synth.play(&mut out);
    out
}

fn rms(samples: impl Iterator<Item = f32>) -> f32 {
    let (sum, n) = samples.fold((0.0, 0), |(s, n), v| (s + v * v, n + 1));
    (sum / n.max(1) as f32).sqrt()
}

/// The value of every parameter a song could automate.
fn values(synth: &Synth) -> Vec<(u32, String, f64)> {
    let plugin = synth.plugin();
    let all = plugin.lock().unwrap().get_parameters().unwrap_or_default();
    all.into_iter()
        .filter(|p| p.can_automate && !p.is_read_only && !p.is_bypass)
        .map(|p| (p.id, p.name, p.value))
        .collect()
}

fn main() {
    let path = std::env::args().nth(1).expect("a plugin's path");
    let mut first = Synth::load(&path, RATE).unwrap();
    let plugin = first.plugin();
    let info = plugin.lock().unwrap().info().clone();
    let list = patches(&plugin.lock().unwrap());
    settle(&mut first, 3);
    let before = values(&first);
    println!(
        "{} — {}, {}: {} patches, {} parameters",
        info.name,
        info.vendor,
        info.uid,
        list.len(),
        before.len()
    );
    let moved: Vec<_> = before
        .iter()
        .filter(|(_, name, _)| {
            let name = name.to_lowercase();
            ["cutoff", "resonance", "decay", "tune", "pitch"]
                .iter()
                .any(|w| name.contains(w))
        })
        .take(12)
        .collect();
    for (id, name, value) in &moved {
        let to = if *value < 0.5 { 0.8 } else { 0.2 };
        let set = plugin.lock().unwrap().set_parameter(*id, to);
        println!("  {name}: {value:.3} to {to} {set:?}");
    }
    let a = play(&mut first);
    let state = State::of(&plugin.lock().unwrap()).unwrap();
    // Through a song, as the editor keeps it.
    let mut extras = Extras::default();
    let kept = Plugin {
        api: 1,
        class_id: Some(info.uid.clone()),
        component: Some(state.component.clone().into()),
        controller: state.controller.clone().map(Into::into),
        ..Plugin::default()
    };
    let address = Default::default();
    extras.voices.insert(
        0,
        Song::Plugin {
            plugin: kept,
            address,
        },
    );
    let mut module = Module::new_song().unwrap();
    module.song.instruments[0].midi_channel = 1;
    let song = rmed::write(&module, &extras).unwrap();
    let Some(Song::Plugin { plugin: back, .. }) =
        rmed::read(&song).unwrap().extras.voices.remove(&0)
    else {
        panic!("the song lost its plugin");
    };
    let restored = State {
        component: back.component.unwrap_or_default().to_vec(),
        controller: back.controller.map(|c| c.to_vec()),
    };
    assert_eq!(restored, state);
    let set = values(&first);

    let mut fresh = Synth::load(&path, RATE).unwrap();
    let c = play(&mut fresh);
    let mut second = Synth::load_class(&path, back.class_id.as_deref(), RATE).unwrap();
    assert!(Synth::load_class(&path, Some(&"0".repeat(32)), RATE).is_err());
    if std::env::args().nth(2).is_some() {
        settle(&mut second, 3);
    }
    restored
        .restore(&mut second.plugin().lock().unwrap())
        .unwrap();
    let b = play(&mut second);
    let again = State::of(&second.plugin().lock().unwrap()).unwrap();
    // How alike instances set by hand are, at the same moment and at others: an oscillator that
    // runs freely is elsewhere in its wave when a note comes sooner or later.
    let by_hand: Vec<_> = [0, 1, 7, 13]
        .into_iter()
        .map(|later| {
            let mut twin = Synth::load(&path, RATE).unwrap();
            settle(&mut twin, 3);
            twin.play(&mut vec![0.0; later * 1009 * 2]);
            for (id, _, value) in &moved {
                let to = if *value < 0.5 { 0.8 } else { 0.2 };
                let _ = twin.plugin().lock().unwrap().set_parameter(*id, to);
            }
            (later * 1009, play(&mut twin))
        })
        .collect();
    let unlike = |other: &[(u32, String, f64)]| {
        let pairs = set.iter().zip(other);
        pairs.filter(|(x, y)| (x.2 - y.2).abs() > 0.005).count()
    };
    println!(
        "state: {} bytes and {:?}; saved again: {}",
        state.component.len(),
        state.controller.as_ref().map(Vec::len),
        if again == state {
            "the same"
        } else {
            "other bytes"
        }
    );
    println!(
        "parameters that differ: restored {}, fresh {}",
        unlike(&values(&second)),
        unlike(&values(&fresh))
    );
    let level = |s: &[f32]| rms(s.iter().copied());
    let off = |other: &[f32]| rms(a.iter().zip(other).map(|(x, y)| x - y));
    println!(
        "level: saved {:.4}, restored {:.4} (off by {:.4}), fresh {:.4} (off by {:.4})",
        level(&a),
        level(&b),
        off(&b),
        level(&c),
        off(&c)
    );
    for (later, other) in &by_hand {
        println!(
            "level: set by hand {later} frames later {:.4} (off by {:.4})",
            level(other),
            off(other)
        );
    }
    // The plugins' own threads can outlive them.
    use std::io::Write;
    std::io::stdout().flush().ok();
    std::process::exit(0);
}
