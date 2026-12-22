// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Compare a recording of the original against a render of ours, and measure a click track.
//!
//!     cargo run --example compare -- amiga.wav ours.wav
//!     cargo run --example compare -- --period amiga.wav [lines-in-block]
//!
//! `--period` is the calibration: played at a ProTracker speed a click track's block takes a
//! known number of milliseconds, so a capture chain that reports something else is not measuring
//! the Amiga (see `docs/src/re/23-timing.md`). Everything else here is worthless until that one
//! agrees.

use rocktamed::wav;

/// Envelope resolution. A line is tens of milliseconds, so five milliseconds per point is fine
/// and keeps the correlation below a second of work.
const ENVELOPE_HZ: usize = 200;

fn usage() -> ! {
    eprintln!(
        "usage: compare <a.wav> <b.wav> | compare --period <a.wav> [lines] [--expect ms] [--within fraction]"
    );
    std::process::exit(2);
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--period") {
        if args.len() < 2 {
            usage();
        }
        let (path, mut lines, mut expect, mut within) = (&args[1], None, None, None);
        let mut i = 2;
        while i < args.len() {
            match args[i].as_str() {
                "--expect" if i + 1 < args.len() => {
                    expect = args[i + 1].parse::<f32>().ok();
                    i += 2;
                }
                "--within" if i + 1 < args.len() => {
                    within = args[i + 1].parse::<f32>().ok();
                    i += 2;
                }
                other => {
                    if lines.is_some() {
                        usage();
                    }
                    lines = other.parse().ok();
                    i += 1;
                }
            }
        }
        let measured = period(path, lines);
        if let Some(expected) = expect {
            let tolerance = within.unwrap_or(0.03);
            let Some(measured) = measured else {
                eprintln!("{path}: no click track: nothing to measure");
                std::process::exit(1);
            };
            if within_tolerance(expected, tolerance, measured) {
                println!(
                    "  ok: {measured:.1} ms is within {:.1}% of {expected:.1} ms",
                    tolerance * 100.0
                );
            } else {
                let off = (measured - expected).abs() / expected.abs() * 100.0;
                eprintln!(
                    "  FAIL: {measured:.1} ms is {off:.1}% from {expected:.1} ms (allowed {:.1}%)",
                    tolerance * 100.0
                );
                std::process::exit(1);
            }
        }
        return;
    }
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [a, b] => compare(a, b),
        _ => usage(),
    }
}

/// Whether `measured` is within `tolerance` (a fraction of `expected`) of `expected`.
fn within_tolerance(expected: f32, tolerance: f32, measured: f32) -> bool {
    (measured - expected).abs() <= expected.abs() * tolerance
}

fn load(path: &str) -> (Vec<f32>, usize) {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let (samples, rate, channels) = wav::read_16(&bytes).unwrap_or_else(|e| panic!("{path}: {e}"));
    let mono = match channels {
        2 => samples
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| (p[0] + p[1]) / 2.0)
            .collect(),
        _ => samples,
    };
    (mono, rate as usize)
}

/// Peak amplitude per envelope step. Peaks rather than RMS: an onset is a peak, and what these
/// recordings are compared on is where the notes land.
fn envelope(samples: &[f32], rate: usize) -> Vec<f32> {
    let step = (rate / ENVELOPE_HZ).max(1);
    samples
        .chunks(step)
        .map(|c| c.iter().fold(0.0f32, |m, s| m.max(s.abs())))
        .collect()
}

/// Where the sound starts, as an envelope index. A capture opens with the emulator booting, and
/// comparing that against a render that starts on the first note is comparing nothing.
fn onset(envelope: &[f32]) -> usize {
    let peak = envelope.iter().fold(0.0f32, |m, v| m.max(*v));
    envelope
        .iter()
        .position(|v| *v > peak * 0.25)
        .unwrap_or_default()
}

fn normalise(envelope: &[f32]) -> Vec<f32> {
    let n = envelope.len() as f32;
    let mean = envelope.iter().sum::<f32>() / n;
    let deviation = (envelope.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / n).sqrt();
    // A signal that never moves carries nothing to correlate, and dividing its rounding error by
    // its rounding error produces noise that correlates with anything.
    if deviation < 1e-6 {
        return vec![0.0; envelope.len()];
    }
    envelope.iter().map(|v| (v - mean) / deviation).collect()
}

/// Normalised cross-correlation of two equal-length signals at one lag, over their overlap.
fn correlate(a: &[f32], b: &[f32], lag: isize) -> f32 {
    let n = a.len().min(b.len());
    let (from_a, from_b) = if lag >= 0 {
        (lag as usize, 0)
    } else {
        (0, (-lag) as usize)
    };
    let overlap = n.saturating_sub(from_a.max(from_b));
    if overlap == 0 {
        return 0.0;
    }
    let sum: f32 = (0..overlap).map(|i| a[from_a + i] * b[from_b + i]).sum();
    sum / overlap as f32
}

fn compare(left: &str, right: &str) {
    let (a, ra) = load(left);
    let (b, rb) = load(right);
    let (ea, eb) = (envelope(&a, ra), envelope(&b, rb));
    let (oa, ob) = (onset(&ea), onset(&eb));
    let hz = ENVELOPE_HZ as f32;
    println!(
        "{left}: {:.2}s at {ra} Hz, first sound {:.2}s",
        a.len() as f32 / ra as f32,
        oa as f32 / hz
    );
    println!(
        "{right}: {:.2}s at {rb} Hz, first sound {:.2}s",
        b.len() as f32 / rb as f32,
        ob as f32 / hz
    );

    let (za, zb) = (normalise(&ea[oa..]), normalise(&eb[ob..]));
    let window = ENVELOPE_HZ as isize; // a second either way
    let (lag, best) = (-window..=window)
        .map(|lag| (lag, correlate(&za, &zb, lag)))
        .fold((0, f32::MIN), |acc, x| if x.1 > acc.1 { x } else { acc });
    println!(
        "aligned on the first sound: best correlation {best:.3} at {:+.3}s (at zero lag {:.3})",
        lag as f32 / hz,
        correlate(&za, &zb, 0)
    );
    println!("{}", verdict(best));

    // Levels per second, as numbers. An earlier version of this printed three brightness
    // characters, and reading "flat" off it led to a conclusion the numbers did not support: the
    // two levels track each other in shape and differ by a constant factor.
    let rms = |samples: &[f32], rate: usize, from: usize| -> Vec<f32> {
        samples[(from * rate / ENVELOPE_HZ).min(samples.len())..]
            .chunks(rate)
            .map(|s| (s.iter().map(|v| v * v).sum::<f32>() / s.len() as f32).sqrt())
            .collect()
    };
    let (la, lb) = (rms(&a, ra, oa), rms(&b, rb, ob));
    println!("\nlevel per second (rms):");
    println!("  {left}");
    println!(
        "   {}",
        la.iter()
            .map(|v| format!("{v:.3}"))
            .collect::<Vec<_>>()
            .join(" ")
    );
    println!("  {right}");
    println!(
        "   {}",
        lb.iter()
            .map(|v| format!("{v:.3}"))
            .collect::<Vec<_>>()
            .join(" ")
    );
    let mut ratios: Vec<f32> = la
        .iter()
        .zip(&lb)
        .filter(|(x, y)| **x > 0.005 && **y > 0.005)
        .map(|(x, y)| x / y)
        .collect();
    if !ratios.is_empty() {
        ratios.sort_by(|x, y| x.partial_cmp(y).expect("no NaN"));
        println!(
            "  median level ratio {:.2}x over {} seconds where both sound",
            ratios[ratios.len() / 2],
            ratios.len()
        );
    }
    // Either side falling silent while the other still sounds is worth saying out loud: it is
    // a song that stopped, or a capture that broke, and either one makes the correlation above
    // meaningless from that second on.
    //
    // Three seconds of it, not one: music has quiet seconds, and a single one near zero is a
    // rest, not a stop.
    const RUN: usize = 3;
    for (name, own, other) in [(left, &la, &lb), (right, &lb, &la)] {
        let n = own.len().min(other.len());
        let gap = (1..n.saturating_sub(RUN - 1))
            .find(|&i| (i..i + RUN).all(|k| own[k] <= 0.005 && other[k] > 0.005));
        if let Some(second) = gap {
            println!("  {name} falls silent at {second}s while the other still sounds");
        }
    }
}

fn verdict(correlation: f32) -> &'static str {
    match correlation {
        c if c > 0.8 => "the same performance",
        c if c > 0.5 => "the same music, not the same sound",
        c if c > 0.2 => "related, but something differs",
        _ => "not the same thing",
    }
}

/// The repeat period of a click track, which is one block.
fn period(path: &str, lines: Option<usize>) -> Option<f32> {
    let (samples, rate) = load(path);
    let e = envelope(&samples, rate);
    // Skip the boot: the emulator is silent until the player starts.
    let start = onset(&e);
    let hits = clicks(&e[start..]);
    if hits.len() < 3 {
        println!("{path}: only {} clicks; nothing to measure", hits.len());
        return None;
    }
    let mut gaps: Vec<f32> = hits
        .windows(2)
        .map(|w| (w[1] - w[0]) as f32 * 1000.0 / ENVELOPE_HZ as f32)
        .collect();
    gaps.sort_by(|a, b| a.partial_cmp(b).expect("no NaN"));
    let median = gaps[gaps.len() / 2];
    print!("{path}: {} clicks, block {median:.1} ms", hits.len());
    match lines {
        Some(lines) if lines > 0 => println!(
            ", {:.2} ms per line over {lines} lines",
            median / lines as f32
        ),
        _ => println!(),
    }
    Some(median)
}

/// Envelope indices where a click starts: a rise past a quarter of the peak, after the signal has
/// fallen well below it. Anything cleverer is a beat tracker, and a click track does not need one.
fn clicks(envelope: &[f32]) -> Vec<usize> {
    let peak = envelope.iter().fold(0.0f32, |m, v| m.max(*v));
    let (high, low) = (peak * 0.35, peak * 0.1);
    let mut armed = true;
    let mut out = Vec::new();
    for (i, v) in envelope.iter().enumerate() {
        if *v > high && armed {
            out.push(i);
            armed = false;
        } else if *v < low {
            armed = true;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A signal is perfectly correlated with itself, and anti-correlated with its own negative.
    #[test]
    fn correlation_is_one_against_itself() {
        let signal: Vec<f32> = (0..400).map(|i| (i as f32 / 7.0).sin()).collect();
        let z = normalise(&signal);
        assert!((correlate(&z, &z, 0) - 1.0).abs() < 1e-3);
        let flipped: Vec<f32> = z.iter().map(|v| -v).collect();
        assert!(correlate(&z, &flipped, 0) < -0.9);
    }

    /// The lag search has to find a delay, which is the whole job when one recording starts late.
    #[test]
    fn a_shifted_copy_is_found_at_its_lag() {
        let signal: Vec<f32> = (0..600).map(|i| (i as f32 / 11.0).sin()).collect();
        let shifted: Vec<f32> = signal[25..].to_vec();
        let (a, b) = (normalise(&signal), normalise(&shifted));
        let (lag, best) = (-100..=100)
            .map(|lag| (lag, correlate(&a, &b, lag)))
            .fold((0, f32::MIN), |acc, x| if x.1 > acc.1 { x } else { acc });
        assert_eq!(lag, 25);
        assert!(best > 0.95, "correlation at the right lag was {best}");
    }

    /// The click finder counts pulses, not samples above a threshold: one click is one click
    /// however long it rings.
    #[test]
    fn clicks_are_counted_once_each() {
        let mut envelope = vec![0.0f32; 1000];
        for start in (0..1000).step_by(100) {
            for k in 0..12 {
                envelope[start + k] = 1.0 - k as f32 / 12.0;
            }
        }
        let hits = clicks(&envelope);
        assert_eq!(hits.len(), 10);
        assert!(hits.windows(2).all(|w| w[1] - w[0] == 100));
    }

    #[test]
    fn the_first_sound_is_where_the_silence_ends() {
        let mut envelope = vec![0.0f32; 100];
        envelope[40] = 0.2;
        envelope[41] = 1.0;
        assert_eq!(
            onset(&envelope),
            41,
            "a quarter of the peak is the threshold"
        );
    }

    #[test]
    fn a_period_check_holds_a_tolerance_both_ways() {
        assert!(within_tolerance(960.0, 0.03, 977.0), "+1.8% is within 3%");
        assert!(within_tolerance(960.0, 0.03, 940.0), "and downwards too");
        assert!(!within_tolerance(960.0, 0.03, 1050.0), "+9% is not");
    }

    #[test]
    fn a_flat_signal_does_not_divide_by_zero() {
        let flat = vec![0.3f32; 50];
        let z = normalise(&flat);
        assert!(z.iter().all(|v| v.abs() < 1e-3));
        assert_eq!(correlate(&z, &z, 200), 0.0, "no overlap is no correlation");
    }
}
