// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! How a SoundFont instrument plays beyond its patch — gain, tuning and temperament, velocity
//! curve, reverb and chorus — and the arithmetic for it. Plain data, built without `sf2`, so an
//! editor can keep and save it whether or not it can play it; [`crate::sf2`] carries it out.

/// The temperaments offered, each as twelve offsets in cents from equal temperament, C first,
/// for a scale on C. From the published tables (Barbour, *Tuning and Temperament*, 1951, and the
/// usual derivations), not from anything of OctaMED's.
pub const TEMPERAMENTS: [(&str, [f32; 12]); 7] = [
    ("Equal", [0.0; 12]),
    (
        "Pythagorean",
        [
            0.0, 13.7, 3.9, -5.9, 7.8, -2.0, 11.7, 2.0, 15.6, 5.9, -3.9, 9.8,
        ],
    ),
    (
        "Just intonation",
        [
            0.0, 11.7, 3.9, 15.6, -13.7, -2.0, -9.8, 2.0, 13.7, -15.6, 17.6, -11.7,
        ],
    ),
    (
        "Meantone (1/4 comma)",
        [
            0.0, -24.0, -6.8, 10.3, -13.7, 3.4, -20.5, -3.4, -27.4, -10.3, 6.8, -17.1,
        ],
    ),
    (
        "Werckmeister III",
        [
            0.0, -9.8, -7.8, -5.9, -9.8, -2.0, -11.7, -3.9, -7.8, -11.7, -3.9, -7.8,
        ],
    ),
    (
        "Kirnberger III",
        [
            0.0, -9.8, -6.8, -5.9, -13.7, -2.0, -9.8, -3.4, -7.8, -10.3, -3.9, -11.7,
        ],
    ),
    (
        "Vallotti",
        [
            0.0, -5.9, -3.9, -2.0, -7.8, 2.0, -7.8, -2.0, -3.9, -5.9, 0.0, -9.8,
        ],
    ),
];

/// How a SoundFont instrument plays beyond its patch: the controls of Polyphone's plugin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tone {
    /// Gain in dB.
    pub gain: i8,
    /// The pitch of A4, in tenths of a hertz: 4400 is 440 Hz.
    pub pitch: u16,
    /// The velocity curve, -4 to 4: see [`curve`].
    pub curve: i8,
    /// A temperament from [`TEMPERAMENTS`], applied when `temper` is set, on `tonality`
    /// (0 is C, 2 is D).
    pub temper: bool,
    pub temperament: u8,
    pub tonality: u8,
    /// Reverb: on, and level, room size, width and damping, 0-100.
    pub reverb: bool,
    pub reverb_level: u8,
    pub reverb_size: u8,
    pub reverb_width: u8,
    pub reverb_damping: u8,
    /// Chorus: on, and level, depth and frequency, 0-100.
    pub chorus: bool,
    pub chorus_level: u8,
    pub chorus_depth: u8,
    pub chorus_frequency: u8,
}

impl Default for Tone {
    /// Off, with Polyphone's settings ready for when it is turned on.
    fn default() -> Self {
        Tone {
            gain: 0,
            pitch: 4400,
            curve: 0,
            temper: false,
            temperament: 0,
            tonality: 0,
            reverb: false,
            reverb_level: 30,
            reverb_size: 60,
            reverb_width: 0,
            reverb_damping: 0,
            chorus: false,
            chorus_level: 20,
            chorus_depth: 40,
            chorus_frequency: 0,
        }
    }
}

/// A velocity through the curve: 0 is straight, above it softer (velocity to the power of 2^(c/2),
/// so 4 is the square of the square), below it harder. A note stays a note: never below 1.
pub fn curve(velocity: u8, curve: i8) -> u8 {
    if velocity == 0 || curve == 0 {
        return velocity;
    }
    let power = 2f32.powf(curve as f32 / 2.0);
    let v = (velocity.min(127) as f32 / 127.0).powf(power) * 127.0;
    (v.round() as u8).clamp(1, 127)
}

/// The pitch of every key, in cents from key 0, for `tone`: equal temperament moved so A4 sounds
/// at the reference pitch, and the temperament on top, turned to the tonality.
pub fn tuning(tone: &Tone) -> [f64; 128] {
    let reference = 1200.0 * (tone.pitch.max(1) as f64 / 4400.0).log2();
    let offsets = TEMPERAMENTS
        .get(tone.temperament as usize)
        .map_or([0.0; 12], |t| t.1);
    std::array::from_fn(|key| {
        let class = (key + 12 - tone.tonality as usize % 12) % 12;
        let temper = if tone.temper {
            offsets[class] as f64
        } else {
            0.0
        };
        key as f64 * 100.0 + reference + temper
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_curve_bends_velocity_and_keeps_its_ends() {
        assert_eq!(curve(64, 0), 64, "straight");
        assert_eq!(curve(127, 4), 127, "the top stays");
        assert_eq!(curve(1, 4), 1, "a note stays a note");
        assert_eq!(curve(0, 4), 0, "and a release a release");
        assert!(curve(64, 2) < 64 && curve(64, -2) > 64, "softer and harder");
        assert_eq!(curve(64, 2), 32, "squared: half is a quarter");
    }

    #[test]
    fn the_tuning_puts_a4_at_the_reference_and_turns_the_temperament_to_the_tonality() {
        let near = |a: f64, b: f64| (a - b).abs() < 0.05;
        let equal = tuning(&Tone::default());
        assert!(near(equal[69], 6900.0), "A4 is key 69, 440 Hz");
        let up = tuning(&Tone {
            pitch: 4662,
            ..Tone::default()
        });
        assert!(
            (up[69] - 6900.0 - 100.0).abs() < 0.5,
            "466.2 Hz, rounded: a semitone up"
        );
        let low = tuning(&Tone {
            pitch: 4320,
            ..Tone::default()
        });
        assert!(near(low[69] - 6900.0, -31.8), "432 Hz: 31.8 cents flat");
        let werckmeister_on_d = tuning(&Tone {
            temper: true,
            temperament: 4,
            tonality: 2,
            ..Tone::default()
        });
        assert!(
            near(werckmeister_on_d[62], 6200.0),
            "D is the tonic: untouched"
        );
        assert!(near(werckmeister_on_d[64], 6400.0 - 7.8), "E plays C's D");
        let off = tuning(&Tone {
            temperament: 4,
            ..Tone::default()
        });
        assert_eq!(off, equal, "a temperament not turned on is not heard");
    }
}
