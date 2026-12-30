// SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
//
// SPDX-License-Identifier: GPL-3.0-or-later

//! Replay core: turns a [`Module`] into samples.
//!
//! No I/O, no threads, no allocation once built — [`Player::render`] fills a caller-supplied
//! buffer and is safe to call from a realtime audio callback. See `PLAN.md` Phase 4 for why that
//! shape is fixed.
//!
//! Behaviour follows `docs/src/spec/replay-commands.md`. Where that specification deliberately
//! leaves something open, the choice made here is marked `ponytail:` with what it would take to
//! settle it.

use crate::limits::{FLUSH, OUTBOX};
use crate::midi::MidiSink;
use crate::mmd::{Instrument, Module, Note, Sample, SampleData};

/// Paula's PAL clock. Periods are divided into it to get a sampling rate.
pub const PAL_CLOCK: f64 = 3_546_895.0;

/// Voices kept past the song's tracks for notes played live, from a MIDI keyboard, so a live note
/// never takes a voice the song is using. The original has no such thing: this is the editor's.
pub const JAM_VOICES: usize = 8;

/// The length that marks a queued MIDI message as a dump, by number, rather than bytes.
const DUMP: u8 = 0xFF;
/// And one that is a MIDI 2.0 packet: its two words, big-endian.
const PACKET: u8 = 0xFE;

/// Semitones a live note on a MIDI instrument is raised by, on top of MED's own numbering, which
/// sends a note as its number less one (C-3 as key 24). With the editor's C-3 on key 48, this
/// sends the key pressed less an octave: a keyboard's key 48 sends 36. Set by ear, on a keyboard,
/// against two SoundFonts.
pub const JAM_MIDI_LIFT: i16 = 12;

/// The NTSC Paula clock, which the mixing player divides by to get its mixing rate whatever
/// machine it is on (`Player_mix` `0x17B4`–`0x1808`). See [`mixing_clock_ratio`].
const NTSC_CLOCK: f64 = 3_579_545.0;

/// Tick rate for a tempo of zero, which the original never programs a timer with.
const VBLANK_HZ: f64 = 50.0;

/// CIA latches for tempos 1-10, `Player_std` `0x13B6`. The entry sets the length of a tick only:
/// the ticks a line lasts stay the song's own. docs/src/re/29-original-verification.md.
const SPEED_LATCHES: [u16; 10] = [
    2417, 4833, 7250, 9666, 12083, 14500, 16916, 19332, 21436, 24163,
];

/// The latch `Player_mix` ends up with for tempos 1-7: it has no table, and `divu.w` leaves its
/// operand alone when `470000 / tempo` does not fit a word, so the low word of 470000 is used.
const MIX_OVERFLOW_LATCH: u16 = 0x2BF0;

/// PAL CIA timer clock. The players program a CIA timer latch and it counts at this rate.
const CIA_HZ: f64 = 709_379.0;

/// The two tempo divisors, read out of `Player_std`'s data hunk; the initialisation routine
/// replaces both with slightly larger NTSC values when `ExecBase->VBlankFrequency` is not 50.
/// See `docs/src/re/19-tempo-constants.md`.
const CIA_TEMPO_DIVISOR: f64 = 470_000.0;
const BPM_TEMPO_DIVISOR: f64 = 1_773_447.0;

/// The BPM path's rate comes out a factor of four below `CIA_HZ / BPM_TEMPO_DIVISOR`, which is
/// what makes the familiar `tempo * linesPerBeat / 10` come out right.
const BPM_CLOCK_DIVIDER: f64 = 4.0;

/// How much slower and lower than nominal a mixing-mode song plays on a PAL machine: the mixer
/// works out its rate from the NTSC clock and Paula plays the result back at the PAL one. Samples
/// per tick, pitch and echo length are all counted in mixed samples, so all three stretch alike.
/// Applied by mixing at a rate this much above the output's.
fn mixing_clock_ratio(song: &crate::mmd::Song) -> f64 {
    if song.flags2 & 0x80 != 0 {
        NTSC_CLOCK / PAL_CLOCK
    } else {
        1.0
    }
}

/// Paula sums four channels; a module with more tracks would clip without headroom.
const MIX_HEADROOM: f32 = 0.25;

/// Shortest period the hardware players allow, from spec §5.2.
const MIN_PERIOD: u16 = 0x71;

const MAX_VOLUME: u8 = 0x40;

/// 32-entry signed sine, read out of `Player_std` at `0x0814`.
#[rustfmt::skip]
const SINE: [i8; 32] = [
    0, 25, 49, 71, 90, 106, 117, 125, 127, 125, 117, 106, 90, 71, 49, 25,
    0, -25, -49, -71, -90, -106, -117, -125, -127, -125, -117, -106, -90, -71, -49, -25,
];

/// Multi-octave instrument tables, read out of `Player_std` at `0x033B`, `0x0341`, `0x03BC`,
/// `0x03E0` and `0x0404`. See `docs/src/re/08-note-on.md`.
///
/// The first two are indexed by the instrument type's low nibble, capped at 6. They give a bias
/// into the other three, which are 36 entries: six octaves for each of six layouts.
const OCTAVE_BIAS: [i16; 7] = [-18, 0, 6, 12, 18, 24, 30];
const OCTAVE_DIVISOR: [u32; 7] = [30, 31, 7, 3, 15, 63, 127];
#[rustfmt::skip]
const OCTAVE_SHIFT: [u32; 36] = [
    4, 3, 2, 1, 1, 0, 2, 2, 1, 1, 0, 0, 1, 1, 0, 0, 0, 0,
    3, 3, 2, 2, 1, 0, 5, 4, 3, 2, 1, 0, 6, 5, 4, 3, 2, 1,
];
#[rustfmt::skip]
const OCTAVE_NOTE_ADD: [u8; 36] = [
    12, 12, 12, 12, 24, 24, 0, 12, 12, 24, 24, 36, 0, 12, 12, 24, 36, 36,
    0, 12, 12, 24, 24, 24, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12, 12,
];

/// A sample's payload, whatever its width. Positions are in frames, not bytes, so the mixer does
/// not care which one it has.
enum Wave<'a> {
    Eight(&'a [i8]),
    Sixteen(&'a [i16]),
    /// A synthetic instrument's waveform data, which is stored unsigned in the file.
    Raw(&'a [u8]),
}

impl<'a> Wave<'a> {
    fn of(data: &'a SampleData) -> Self {
        match data {
            SampleData::Pcm8(d) => Wave::Eight(d),
            SampleData::MultiOctave { data, .. } => Wave::Eight(data),
            SampleData::Pcm16(d) => Wave::Sixteen(d),
            SampleData::Synth(d) | SampleData::Hybrid(d) => Wave::Raw(d),
        }
    }

    fn len(&self) -> usize {
        match self {
            Wave::Eight(d) => d.len(),
            Wave::Sixteen(d) => d.len(),
            Wave::Raw(d) => d.len(),
        }
    }

    fn at(&self, index: usize) -> f32 {
        match self {
            Wave::Eight(d) => d[index] as f32 / 128.0,
            Wave::Sixteen(d) => d[index] as f32 / 32768.0,
            Wave::Raw(d) => d[index] as i8 as f32 / 128.0,
        }
    }
}

/// A synthetic instrument, addressed by offsets from the instrument structure rather than from
/// this slice, which starts six bytes into it. See `docs/src/re/10-synth.md`.
struct Synth<'a>(&'a [u8]);

impl<'a> Synth<'a> {
    const VOLUME_TABLE: usize = 0x16;
    const WAVE_TABLE: usize = 0x96;
    const WAVE_POINTERS: usize = 0x116;
    const VOLUME_SPEED: usize = 0x12;
    const WAVE_SPEED: usize = 0x13;
    const WAVE_COUNT: usize = 0x14;

    fn byte(&self, offset: usize) -> u8 {
        offset
            .checked_sub(6)
            .and_then(|i| self.0.get(i))
            .copied()
            .unwrap_or(0)
    }

    fn word(&self, offset: usize) -> u16 {
        u16::from_be_bytes([self.byte(offset), self.byte(offset + 1)])
    }

    fn volume_op(&self, index: u8) -> u8 {
        self.byte(Self::VOLUME_TABLE + index as usize)
    }

    fn wave_op(&self, index: u8) -> u8 {
        self.byte(Self::WAVE_TABLE + index as usize)
    }

    /// Frame range of waveform `n`, which is a length word followed by that many words of data.
    fn waveform(&self, n: u8) -> Option<(usize, usize)> {
        if n as usize >= self.word(Self::WAVE_COUNT) as usize {
            return None;
        }
        let at = Self::WAVE_POINTERS + n as usize * 4;
        let offset = u32::from_be_bytes([
            self.byte(at),
            self.byte(at + 1),
            self.byte(at + 2),
            self.byte(at + 3),
        ]) as usize;
        let start = offset.checked_sub(6)? + 2;
        let len = self.word(offset) as usize * 2;
        (start + len <= self.0.len()).then_some((start, len))
    }
}

/// Where one octave of a multi-octave instrument lives, and which period-table entry it uses.
///
/// The multiplier the original reads from a fourth table at `0x03E0` is `(1 << shift) - 1` at
/// every one of its 36 entries, so it is computed here rather than transcribed. That the two
/// tables agree everywhere is the check that this reading is right.
fn octave_slice(note: u8, kind: u8, total_len: usize) -> (usize, usize, u8) {
    let note = note.saturating_sub(1);
    let (octave, semitone) = (note / 12, note % 12);
    let index = (octave.min(5) as i16 + OCTAVE_BIAS[kind.min(6) as usize]).clamp(0, 35) as usize;

    let unit = total_len as u32 / OCTAVE_DIVISOR[kind.min(6) as usize].max(1);
    let shift = OCTAVE_SHIFT[index];
    let start = (unit * ((1 << shift) - 1)) as usize;
    let len = (unit << shift) as usize;
    (start, len, semitone + OCTAVE_NOTE_ADD[index])
}

/// Amiga periods, lifted out of `Player_std`'s data hunk: sixteen tables, one per finetune.
///
/// The player reaches them through a pointer array **centred** on finetune 0, indexed −8…+7 —
/// which is why the table it uses for finetune 0 sits in the middle of the array rather than at
/// its start. Index 0 of a table is C-1, because the note is decremented before the lookup.
/// The top octave repeats, which is the original's own clamping for notes above its range.
/// See `docs/src/re/11-period-tables.md`.
#[rustfmt::skip]
const PERIODS: [[u16; 88]; 16] = [
    // finetune -8
    [
        3628, 3424, 3232, 3051, 2880, 2718, 2565, 2421, 2285, 2157, 2036, 1922,
        1814, 1712, 1616, 1525, 1440, 1359, 1283, 1211, 1143, 1079, 1018, 961,
        907, 856, 808, 762, 720, 678, 640, 604, 570, 538, 508, 480,
        453, 428, 404, 381, 360, 339, 320, 302, 285, 269, 254, 240,
        226, 214, 202, 190, 180, 170, 160, 151, 143, 135, 127, 120,
        226, 214, 202, 190, 180, 170, 160, 151, 143, 135, 127, 120,
        226, 214, 202, 190, 180, 170, 160, 151, 143, 135, 127, 120,
        226, 214, 202, 190,
    ],
    // finetune -7
    [
        3588, 3387, 3197, 3017, 2848, 2688, 2537, 2395, 2260, 2133, 2014, 1901,
        1794, 1693, 1598, 1509, 1424, 1344, 1269, 1197, 1130, 1067, 1007, 950,
        900, 850, 802, 757, 715, 675, 636, 601, 567, 535, 505, 477,
        450, 425, 401, 379, 357, 337, 318, 300, 284, 268, 253, 238,
        225, 212, 200, 189, 179, 169, 159, 150, 142, 134, 126, 119,
        225, 212, 200, 189, 179, 169, 159, 150, 142, 134, 126, 119,
        225, 212, 200, 189, 179, 169, 159, 150, 142, 134, 126, 119,
        225, 212, 200, 189,
    ],
    // finetune -6
    [
        3576, 3375, 3186, 3007, 2838, 2679, 2529, 2387, 2253, 2126, 2007, 1894,
        1788, 1688, 1593, 1504, 1419, 1339, 1264, 1193, 1126, 1063, 1003, 947,
        894, 844, 796, 752, 709, 670, 632, 597, 563, 532, 502, 474,
        447, 422, 398, 376, 355, 335, 316, 298, 282, 266, 251, 237,
        223, 211, 199, 188, 177, 167, 158, 149, 141, 133, 125, 118,
        223, 211, 199, 188, 177, 167, 158, 149, 141, 133, 125, 118,
        223, 211, 199, 188, 177, 167, 158, 149, 141, 133, 125, 118,
        223, 211, 199, 188,
    ],
    // finetune -5
    [
        3548, 3349, 3161, 2984, 2816, 2658, 2509, 2368, 2235, 2110, 1991, 1879,
        1774, 1674, 1580, 1492, 1408, 1329, 1254, 1184, 1118, 1055, 996, 940,
        887, 838, 791, 746, 704, 665, 628, 592, 559, 528, 498, 470,
        444, 419, 395, 373, 352, 332, 314, 296, 280, 264, 249, 235,
        222, 209, 198, 187, 176, 166, 157, 148, 140, 132, 125, 118,
        222, 209, 198, 187, 176, 166, 157, 148, 140, 132, 125, 118,
        222, 209, 198, 187, 176, 166, 157, 148, 140, 132, 125, 118,
        222, 209, 198, 187,
    ],
    // finetune -4
    [
        3524, 3326, 3140, 2963, 2797, 2640, 2492, 2352, 2220, 2095, 1978, 1867,
        1762, 1663, 1570, 1482, 1399, 1320, 1246, 1176, 1110, 1048, 989, 933,
        881, 832, 785, 741, 699, 660, 623, 588, 555, 524, 494, 467,
        441, 416, 392, 370, 350, 330, 312, 294, 278, 262, 247, 233,
        220, 208, 196, 185, 175, 165, 156, 147, 139, 131, 123, 117,
        220, 208, 196, 185, 175, 165, 156, 147, 139, 131, 123, 117,
        220, 208, 196, 185, 175, 165, 156, 147, 139, 131, 123, 117,
        220, 208, 196, 185,
    ],
    // finetune -3
    [
        3500, 3304, 3118, 2943, 2778, 2622, 2475, 2336, 2205, 2081, 1964, 1854,
        1750, 1652, 1559, 1472, 1389, 1311, 1237, 1168, 1102, 1041, 982, 927,
        875, 826, 779, 736, 694, 655, 619, 584, 551, 520, 491, 463,
        437, 413, 390, 368, 347, 328, 309, 292, 276, 260, 245, 232,
        219, 206, 195, 184, 174, 164, 155, 146, 138, 130, 123, 116,
        219, 206, 195, 184, 174, 164, 155, 146, 138, 130, 123, 116,
        219, 206, 195, 184, 174, 164, 155, 146, 138, 130, 123, 116,
        219, 206, 195, 184,
    ],
    // finetune -2
    [
        3472, 3277, 3093, 2920, 2756, 2601, 2455, 2317, 2187, 2064, 1949, 1839,
        1736, 1639, 1547, 1460, 1378, 1301, 1228, 1159, 1094, 1032, 974, 920,
        868, 820, 774, 730, 689, 651, 614, 580, 547, 516, 487, 460,
        434, 410, 387, 365, 345, 325, 307, 290, 274, 258, 244, 230,
        217, 205, 193, 183, 172, 163, 154, 145, 137, 129, 122, 115,
        217, 205, 193, 183, 172, 163, 154, 145, 137, 129, 122, 115,
        217, 205, 193, 183, 172, 163, 154, 145, 137, 129, 122, 115,
        217, 205, 193, 183,
    ],
    // finetune -1
    [
        3448, 3254, 3072, 2899, 2737, 2583, 2438, 2301, 2172, 2050, 1935, 1827,
        1724, 1627, 1536, 1450, 1368, 1292, 1219, 1151, 1086, 1025, 968, 913,
        862, 814, 768, 725, 684, 646, 610, 575, 543, 513, 484, 457,
        431, 407, 384, 363, 342, 323, 305, 288, 272, 256, 242, 228,
        216, 203, 192, 181, 171, 161, 152, 144, 136, 128, 121, 114,
        216, 203, 192, 181, 171, 161, 152, 144, 136, 128, 121, 114,
        216, 203, 192, 181, 171, 161, 152, 144, 136, 128, 121, 114,
        216, 203, 192, 181,
    ],
    // finetune +0
    [
        3424, 3232, 3048, 2880, 2712, 2560, 2416, 2280, 2152, 2032, 1920, 1812,
        1712, 1616, 1524, 1440, 1356, 1280, 1208, 1140, 1076, 1016, 960, 906,
        856, 808, 762, 720, 678, 640, 604, 570, 538, 508, 480, 453,
        428, 404, 381, 360, 339, 320, 302, 285, 269, 254, 240, 226,
        214, 202, 190, 180, 170, 160, 151, 143, 135, 127, 120, 113,
        214, 202, 190, 180, 170, 160, 151, 143, 135, 127, 120, 113,
        214, 202, 190, 180, 170, 160, 151, 143, 135, 127, 120, 113,
        214, 202, 190, 180,
    ],
    // finetune +1
    [
        3400, 3209, 3029, 2859, 2699, 2547, 2404, 2269, 2142, 2022, 1908, 1801,
        1700, 1605, 1515, 1430, 1349, 1274, 1202, 1135, 1071, 1011, 954, 901,
        850, 802, 757, 715, 674, 637, 601, 567, 535, 505, 477, 450,
        425, 401, 379, 357, 337, 318, 300, 284, 268, 253, 239, 225,
        213, 201, 189, 179, 169, 159, 150, 142, 134, 126, 119, 113,
        213, 201, 189, 179, 169, 159, 150, 142, 134, 126, 119, 113,
        213, 201, 189, 179, 169, 159, 150, 142, 134, 126, 119, 113,
        213, 201, 189, 179,
    ],
    // finetune +2
    [
        3376, 3187, 3008, 2839, 2680, 2529, 2387, 2253, 2127, 2007, 1895, 1788,
        1688, 1593, 1504, 1419, 1340, 1265, 1194, 1127, 1063, 1004, 947, 894,
        844, 796, 752, 709, 670, 632, 597, 563, 532, 502, 474, 447,
        422, 398, 376, 355, 335, 316, 298, 282, 266, 251, 237, 224,
        211, 199, 188, 177, 167, 158, 149, 141, 133, 125, 118, 112,
        211, 199, 188, 177, 167, 158, 149, 141, 133, 125, 118, 112,
        211, 199, 188, 177, 167, 158, 149, 141, 133, 125, 118, 112,
        211, 199, 188, 177,
    ],
    // finetune +3
    [
        3352, 3164, 2986, 2819, 2660, 2511, 2370, 2237, 2112, 1993, 1881, 1776,
        1676, 1582, 1493, 1409, 1330, 1256, 1185, 1119, 1056, 997, 941, 888,
        838, 791, 746, 704, 665, 628, 592, 559, 528, 498, 470, 444,
        419, 395, 373, 352, 332, 314, 296, 280, 264, 249, 235, 222,
        209, 198, 187, 176, 166, 157, 148, 140, 132, 125, 118, 111,
        209, 198, 187, 176, 166, 157, 148, 140, 132, 125, 118, 111,
        209, 198, 187, 176, 166, 157, 148, 140, 132, 125, 118, 111,
        209, 198, 187, 176,
    ],
    // finetune +4
    [
        3328, 3141, 2965, 2799, 2641, 2493, 2353, 2221, 2097, 1979, 1868, 1763,
        1664, 1571, 1482, 1399, 1321, 1247, 1177, 1111, 1048, 989, 934, 881,
        832, 785, 741, 699, 660, 623, 588, 555, 524, 495, 467, 441,
        416, 392, 370, 350, 330, 312, 294, 278, 262, 247, 233, 220,
        208, 196, 185, 175, 165, 156, 147, 139, 131, 124, 117, 110,
        208, 196, 185, 175, 165, 156, 147, 139, 131, 124, 117, 110,
        208, 196, 185, 175, 165, 156, 147, 139, 131, 124, 117, 110,
        208, 196, 185, 175,
    ],
    // finetune +5
    [
        3304, 3119, 2944, 2778, 2622, 2475, 2336, 2205, 2081, 1965, 1854, 1750,
        1652, 1559, 1472, 1389, 1311, 1238, 1168, 1103, 1041, 982, 927, 875,
        826, 779, 736, 694, 655, 619, 584, 551, 520, 491, 463, 437,
        413, 390, 368, 347, 328, 309, 292, 276, 260, 245, 232, 219,
        206, 195, 184, 174, 164, 155, 146, 138, 130, 123, 116, 109,
        206, 195, 184, 174, 164, 155, 146, 138, 130, 123, 116, 109,
        206, 195, 184, 174, 164, 155, 146, 138, 130, 123, 116, 109,
        206, 195, 184, 174,
    ],
    // finetune +6
    [
        3280, 3096, 2922, 2758, 2603, 2457, 2319, 2189, 2066, 1950, 1841, 1738,
        1640, 1548, 1461, 1379, 1302, 1229, 1160, 1095, 1033, 975, 920, 869,
        820, 774, 730, 689, 651, 614, 580, 547, 516, 487, 460, 434,
        410, 387, 365, 345, 325, 307, 290, 274, 258, 244, 230, 217,
        205, 193, 183, 172, 163, 154, 145, 137, 129, 122, 115, 109,
        205, 193, 183, 172, 163, 154, 145, 137, 129, 122, 115, 109,
        205, 193, 183, 172, 163, 154, 145, 137, 129, 122, 115, 109,
        205, 193, 183, 172,
    ],
    // finetune +7
    [
        3256, 3073, 2901, 2738, 2584, 2439, 2302, 2173, 2051, 1936, 1827, 1725,
        1628, 1537, 1450, 1369, 1292, 1220, 1151, 1087, 1026, 968, 914, 862,
        814, 768, 725, 684, 646, 610, 575, 543, 513, 484, 457, 431,
        407, 384, 363, 342, 323, 305, 288, 272, 256, 242, 228, 216,
        204, 192, 181, 171, 161, 152, 144, 136, 128, 121, 114, 108,
        204, 192, 181, 171, 161, 152, 144, 136, 128, 121, 114, 108,
        204, 192, 181, 171, 161, 152, 144, 136, 128, 121, 114, 108,
        204, 192, 181, 171,
    ],
];

/// Where the original's pointer lands inside a table: 24 words in, leaving two octaves below it
/// that only a synthetic instrument and the high instrument types reach.
const PERIOD_ORIGIN: usize = 24;

/// The period for a note, at a finetune. `index` is zero-based: the caller has already taken one
/// off a note number, exactly as the original does before its own lookup.
fn period_for(index: u8, finetune: i8) -> u16 {
    period_at(PERIOD_ORIGIN + index as usize, finetune)
}

/// Notes in the mixing player's frequency table, `Player_mix` `0x41E6`: six octaves, against the
/// five of a period table of which only the lowest three are distinct.
const MIX_NOTES: usize = 72;

/// Shortest period a mixing-mode slide can reach: frequencies are held in a word.
const MIX_MIN_PERIOD: u16 = 55;

/// The mixing player's pitch for a zero-based note: a period in [`NTSC_CLOCK`] units, which is
/// what its slides count in (`0x0CDC`), and the factor that brings it back to the table's exact
/// frequency, which is what plays until something slides.
///
/// It does not use the period tables. It builds one of its own (`0x147A`, `0x41D8`): 1046.5 Hz for
/// note 0, `0x7C7DC / 65536` Hz more or less per finetune step, times `0x10F39 / 65536` for every
/// semitone up. A note 0 there is two octaves below the period tables' and nothing wraps, so the
/// same note number is one or two octaves lower in mixing mode for the lower three octaves.
///
/// The multiplication is done in halves, and the product of the low one can overflow its longword
/// (`0x41FE`). Each time it does, one hertz is lost, which leaves everything above the first octave
/// 0.16% flat, as the recordings are. A machine whose `AttnFlags` report an FPU goes by another
/// routine (`0x421A`), which has not been measured.
fn mix_pitch(index: usize, finetune: i8) -> (u16, f64) {
    const SEMITONE: u32 = 0x0001_0F39;
    let mut fixed = 0x0416_8094u32.wrapping_add_signed(finetune.clamp(-8, 7) as i32 * 0x0007_C7DC);
    for _ in 0..index.min(MIX_NOTES - 1) {
        let low = (fixed & 0xFFFF).wrapping_mul(SEMITONE) >> 16;
        fixed = (fixed >> 16).wrapping_mul(SEMITONE).wrapping_add(low);
    }
    let frequency = (fixed >> 16) as f64;
    let period = (NTSC_CLOCK / frequency).floor();
    (period as u16, frequency * period / NTSC_CLOCK)
}

/// The period two octaves lower, as a synthetic instrument sees it: the original backs its table
/// pointer up by `0x30` before indexing, which is what the two octaves below the origin are for.
fn period_for_synth(index: u8, finetune: i8) -> u16 {
    period_at(index as usize, finetune)
}

fn period_at(index: usize, finetune: i8) -> u16 {
    PERIODS[(finetune.clamp(-8, 7) + 8) as usize]
        .get(index)
        .copied()
        .unwrap_or(0)
}

/// A block asked for to come next, and the module it belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Pending {
    source: u8,
    block: u16,
    /// Whether the new block loops; `None` keeps the current setting.
    looping: Option<bool>,
}

/// Where playback has reached. Cheap to copy, so a UI can read it every frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Playhead {
    /// Index into the song order, which is not the block number.
    pub order: usize,
    /// The block being played, or `None` past the end of the song.
    pub block: Option<u16>,
    pub line: usize,
    pub tick: u8,
    /// Ticks the line has.
    pub ticks: u8,
}

/// The blocks a song plays, in order.
///
/// `MMD2` and `MMD3` order named play sequences with a section table, and a section may name any
/// sequence and may repeat one; `MMD0` and `MMD1` have a single unnamed sequence and no table.
/// Taking the first sequence and stopping is wrong for both a song whose sections repeat and a
/// song whose first section is not sequence zero.
pub fn song_order(module: &Module) -> Vec<u16> {
    if !module.song.sections.is_empty() {
        let order: Vec<u16> = module
            .song
            .sections
            .iter()
            .filter_map(|s| module.song.sequences.get(*s as usize))
            .flat_map(|s| s.blocks.iter().copied())
            .collect();
        if !order.is_empty() {
            return order;
        }
    }
    module
        .song
        .sequences
        .first()
        .map(|s| s.blocks.clone())
        .unwrap_or_default()
}

/// The song's starting tempo in beats per minute, as [`Player`] plays it: in BPM mode the
/// header's tempo is the number of beats a minute; in the CIA modes it follows from the ticks a
/// second and four lines to a beat.
pub fn bpm(module: &crate::mmd::Module) -> f32 {
    let song = &module.song;
    let tempo = song.default_tempo;
    if song.flags2 & 0x20 != 0 {
        return tempo as f32;
    }
    let ticks_per_line = song.tempo2.max(1) as f64;
    let ticks_per_second = if tempo == 0 {
        VBLANK_HZ
    } else if song.flags2 & 0x80 != 0 && tempo <= 7 {
        CIA_HZ / MIX_OVERFLOW_LATCH as f64
    } else if song.flags2 & 0x80 == 0 && tempo <= 10 {
        CIA_HZ / SPEED_LATCHES[tempo as usize - 1] as f64
    } else {
        CIA_HZ * tempo as f64 / CIA_TEMPO_DIVISOR
    };
    (ticks_per_second / (ticks_per_line * 4.0) * 60.0) as f32
}

/// One track's playing state.
///
/// Field names follow the specification's vocabulary, not `Player_std`'s offsets: spec §1.2 keeps
/// the layout implementation-defined precisely because the four players disagree about it.
#[derive(Debug, Clone, Default)]
struct Channel {
    note: u8,
    instrument: usize,
    /// The MIDI note this track is holding, `0x04(a5)` in `Player_midi`: zero for none, and bit
    /// 7 set for a note that must not be released (an instrument with note-off suppressed, or one
    /// whose velocity came out as zero).
    midi_held: u8,
    /// The MIDI channel, 0–15, of the note in `midi_held` — `0x03(a5)`.
    midi_channel: u8,
    /// The key of the last MIDI note this track started, held or not: what a MIDI 2.0 event about
    /// one note is about.
    midi_key: Option<u8>,
    /// The SoundFont note this track holds: its slot and key. See [`Player::set_font_slots`].
    font_held: Option<(u8, u8)>,
    /// Pitch as an Amiga period. Spec §1.4 requires a declared representation; this is ours.
    period: u16,
    volume: u8,
    /// Sample position in frames, and the step per output frame.
    pos: f64,
    step: f64,
    playing: bool,
    /// Bounds of the slice this note plays, and its loop, all in bytes.
    start: usize,
    end: usize,
    loop_start: usize,
    loop_len: usize,

    // Per-line state that outlives the line.
    finetune: i8,
    porta_target: u16,
    porta_tune: f64,
    porta_speed: u8,
    sample_offset: usize,

    /// Ticks notes are held for, and how fast they fade after, from the instrument or command
    /// `0x08`: `0x06(a5)` and `0x07(a5)`.
    hold: u8,
    decay: u8,
    /// Ticks left before this note is let go, `0x05(a5)`, or `None` when nothing is counting.
    hold_left: Option<u16>,
    /// The fade in progress, `0x5D(a5)`, and the one waiting for the hold to end, `0x5C(a5)`.
    fade: u8,
    fade_next: u8,

    /// Command `0x20` with no argument, mixing mode only: play the sample from its end.
    reversed: bool,
    /// Which way the voice is moving now, and whether its loop turns round at each end.
    backwards: bool,
    ping_pong: bool,

    // Oscillators.
    vib_pos: u8,
    vib_speed: u8,
    vib_depth: u8,
    vib_shift: u8,
    trem_pos: u8,
    trem_speed: u8,
    trem_depth: u8,

    /// Mixing mode only: what `period` is off the note's exact frequency by, until a slide. See
    /// [`mix_pitch`]. Zero stands for one, so a default channel needs no special case.
    tune: f64,

    // One-tick offsets, cleared after every commit. Spec §5.11.
    pitch_offset: i16,
    trem_volume: Option<u8>,

    /// Set by a per-line handler that defers the note. Spec §2.2.
    ///
    /// The original keeps a signed byte here and uses its sign three ways — positive suppresses
    /// the channel, zero runs the per-tick pass, negative runs the MIDI pass (spec §2.5).
    // ponytail: a bool, because this core has no MIDI output and treats negative as positive,
    // which is what the specification requires of it. Widen if MIDI output is ever added.
    deferred: bool,
    /// Stereo position, -16 hard left to +16 hard right. See docs/src/re/12-player-mix.md.
    pan: i8,

    // Synthetic instrument state: two programs, each with a program counter, a speed counter and
    // a wait counter. See docs/src/re/10-synth.md.
    synth: bool,
    synth_volume: u8,
    volume_slide: i8,
    volume_pc: u8,
    volume_wait: u8,
    volume_count: u8,
    volume_speed: u8,
    wave_pc: u8,
    wave_wait: u8,
    wave_count: u8,
    wave_speed: u8,
    /// A waveform playing as the volume envelope (`0x44(a5)`), as an index into the instrument's
    /// data; where it starts again, if it loops (`0x5E`); and how far through its 128 steps it
    /// is (`0x62`). Volume program commands 4, 5 and 6 set and clear it.
    envelope: Option<usize>,
    envelope_restart: Option<usize>,
    envelope_step: u8,
}

impl Channel {
    /// Start counting the instrument's hold, or nothing if it has none.
    fn start_hold(&mut self) {
        self.hold_left = (self.hold != 0).then_some(self.hold as u16);
    }

    /// Slide by `delta`, stopping at `floor`.
    fn slide_period(&mut self, delta: i16, floor: u16) {
        let p = (self.period as i32 + delta as i32).max(floor as i32);
        self.tune = 0.0;
        self.period = p.clamp(0, u16::MAX as i32) as u16;
    }

    fn tuning(&self) -> f64 {
        if self.tune == 0.0 {
            1.0
        } else {
            self.tune
        }
    }

    fn slide_volume(&mut self, delta: i16) {
        self.volume = (self.volume as i16 + delta).clamp(0, MAX_VOLUME as i16) as u8;
    }
}

/// What a per-line command asked the sequencer to do next.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Advance {
    #[default]
    Continue,
    /// Spec §4.6: next position, resume at this line.
    Break(u16),
    /// Not portable (spec §7.1), but nothing plays without it.
    Jump(u16),
    /// Spec §4.4: back to the recorded loop start, on this line only.
    Loop,
    Stop,
}

/// A packet's two words as an [`Outbox`] keeps them.
fn pair([first, second]: [u32; 2]) -> [u8; 8] {
    ((first as u64) << 32 | second as u64).to_be_bytes()
}

/// A fixed-capacity FIFO of messages, for the audio thread to fill without allocating.
struct Outbox<T: Copy + Default> {
    items: [T; OUTBOX],
    len: usize,
    dropped: u64,
}

impl<T: Copy + Default> Outbox<T> {
    fn new() -> Self {
        Outbox {
            items: [T::default(); OUTBOX],
            len: 0,
            dropped: 0,
        }
    }

    fn push(&mut self, item: T) {
        if self.len < OUTBOX {
            self.items[self.len] = item;
            self.len += 1;
        } else {
            self.dropped += 1;
        }
    }

    /// Move everything `other` holds to the back of this one, leaving `other` empty.
    fn append(&mut self, other: &mut Self) {
        for &item in other.items.iter().take(other.len) {
            self.push(item);
        }
        other.len = 0;
    }

    #[cfg(test)]
    fn clear(&mut self) {
        self.len = 0;
    }
}

impl<T: Copy + Default> std::ops::Index<usize> for Outbox<T> {
    type Output = T;

    fn index(&self, i: usize) -> &T {
        &self.items[i]
    }
}

pub struct Player {
    /// Song tracks that play nothing, one bit per track: the editor's mute and solo. The tracks
    /// still run, so a track let back in picks up mid-note, in time.
    silenced: u64,
    module: Module,
    sample_rate: f64,
    channels: Vec<Channel>,
    /// How many of `channels` belong to the song; the rest are [`JAM_VOICES`].
    song_tracks: usize,
    /// The MIDI key each live voice is holding, `None` for a free one, and the voice to take next.
    jam_keys: [Option<u8>; JAM_VOICES],
    jam_next: usize,
    /// Block numbers in playing order.
    order: Vec<u16>,
    /// A second module, played by blocks whose source is 1: swapped in place at a block end so
    /// the audio thread never allocates. See [`Player::set_second_module`].
    alternate: Option<Module>,
    /// Which module is playing: 0 the one given to [`Player::new`], 1 the second module.
    source: u8,
    /// The block asked for to come next, and the module it comes from; taken when the current
    /// block ends.
    pending: Option<Pending>,
    /// Playing one block looped ([`Player::play_block`]): the order is one entry that a block
    /// change replaces in place, so nothing on the audio thread allocates.
    block_mode: bool,

    position: usize,
    line: usize,
    tick: u8,
    ticks_per_line: u8,
    tempo: u16,

    /// Frames remaining in the current tick, carried across `render` calls so a buffer boundary
    /// never has to fall on a tick boundary.
    frames_left: f64,
    frames_per_tick: f64,

    /// Echo attenuation as a right shift, 1 (loudest) to 6, or `None` when unset. Set by command
    /// `0x2F` with an `0xEx` argument; until then the song header's depth applies.
    echo_shift: Option<u8>,
    /// The mixer's echo, when the song asks for one: see [`Echo`].
    echo: Option<Echo>,
    /// The listener's switch for that echo: see [`Player::set_echo`].
    echo_on: bool,
    /// Stereo separation, −4…+4, from the song and command `0x2F`.
    /// The original stores it in the song header's `mix_stereosep`, and the echo depth beside it
    /// in `mix_echodepth`, so a module can arrive with both already set.
    separation: i8,
    advance: Advance,
    line_delay: u8,
    loop_line: usize,
    loop_count: u8,
    stopped: bool,
    /// Go round again at the end of the song rather than stopping, as OctaMEDPlayer does.
    looping: bool,

    /// The program each instrument sends when it plays, `0xC16(a6)`: its MIDI preset, 1-based,
    /// zero for none, and overwritten by command `0x1C`.
    presets: Vec<u16>,
    /// Each instrument's MIDI channel byte as `Player_midi` holds it after initialisation: the
    /// header's channel with bit 7 (no release) and bit 6 (programs in hundreds) set from the
    /// instrument's extension entry (`0x1CAA`, `0x1CC8`).
    midi_bytes: Vec<u8>,
    /// The last program sent on each MIDI channel, so an unchanged one is not sent again.
    programs: [u16; 16],
    /// Per MIDI channel: the pitch bend the slide commands move (`0x3A6(a6)`), and the controller
    /// number command `00` sends on (`0x346(a6)`), which `05` selects. Nothing in the overlay
    /// initialises either, so both start from cleared memory — which the serial capture confirms
    /// for the controller: the original's first `00` went out as `B0 00`.
    bends: [u16; 16],
    controllers: [u8; 16],
    /// The MIDI 2.0 events of the line playing: their block, their places in it, and how many of
    /// them have been sent.
    line_events: (usize, std::ops::Range<usize>, usize),
    /// The tick being heard and the ticks of its line, which `tick` and `line` are already past.
    heard: (u32, u32),
    /// MIDI messages made during the current flush, handed to the sink at its end.
    midi_out: Outbox<(u64, [u8; 8], u8)>,
    /// Slots played by a SoundFont of their own, one bit each (slot 0 is bit 0), and the notes
    /// made for them during the current flush: frame, slot, message.
    font_slots: u64,
    font_out: Outbox<(u64, u8, [u8; 3])>,
    /// Note-ons made during the current tick. `Player_midi` queues them at `0x158(a6)` and sends
    /// them only after every track has been triggered (`0x1440`), so a tick's releases and program
    /// changes all reach the wire before any of its notes.
    midi_queue: Outbox<(u64, [u8; 8], u8)>,
    /// Output frames rendered so far, and the frame the tick being run belongs to.
    frames_done: u64,
    now: u64,
    /// A mixing-mode module's volume tables; `None` for a Paula module.
    mix_volume: Option<MixVolume>,
    /// How a mixing-mode module places its voices; `None` for a Paula module.
    mix_pan: Option<MixPan>,
}

/// Where a mixing-mode module puts its voices, from the song header's `flags3`. `Player_mix` has
/// a separate inner loop for each case (docs/src/re/14-mixing-loop.md).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MixPan {
    /// `flags3` bit 0 clear: every voice at full level on both sides.
    Mono,
    /// Bit 0 set: each track's own pan, linearly from half level on both sides at centre to
    /// full level on one side at either end. `0x36A4` picks the tables as `(16 ∓ pan) * vol / 32`
    /// and the centre routine `0x36FC` as `vol / 2`. The voice selector at `0x35F8` tests nothing
    /// but this bit: bit 1, free panning, only changes what the volume tables divide by.
    Panned,
}

impl MixPan {
    fn of(song: &crate::mmd::Song) -> Option<Self> {
        if song.flags2 & 0x80 == 0 || song.mix_channels == 0 {
            return None;
        }
        Some(if song.flags3 & 0x01 != 0 {
            MixPan::Panned
        } else {
            MixPan::Mono
        })
    }

    /// The volume of a voice at `volume` (1–64) and `pan` in each word of the mixer's output pair,
    /// as the volume that word's table stands for; zero is a word the voice does not write.
    ///
    /// The first word is the right-hand one. A pan of −16 writes it (`0x21AA`), and the output
    /// interrupt plays it on Paula channels 1 and 2 (`0x3C2E`, `0x3C32`), as the recordings hear.
    fn sides(self, volume: u8, pan: i8) -> (u8, u8) {
        let index = volume.clamp(1, 64) as i32 - 1;
        // `0x36A4`: table ((16 ∓ pan) * index) / 32, rounded down.
        let side = |weight: i32| ((weight * index) >> 5) as u8 + 1;
        match (self, pan.clamp(-16, 16) as i32) {
            (MixPan::Mono, _) => (volume, volume),
            (MixPan::Panned, -16) => (volume, 0),
            (MixPan::Panned, 16) => (0, volume),
            (MixPan::Panned, pan) => (side(16 - pan), side(16 + pan)),
        }
    }
}

/// The mixer's echo, a feedback delay on the mixed output (`Player_mix` `0x3ECC`).
///
/// OctaMEDPlayer allocates it when a mixing-mode song's `mix_echotype` is 1 or 2, as
/// `mix_echolen` milliseconds at the mixing rate (its `0xB5FE`). Each output frame then gets the
/// buffered frame from that long ago added in, shifted right by the depth, and the sum written
/// back to the buffer, so every repeat is attenuated by the same shift again. Type 2 crosses the
/// sides: left takes the delayed right and right the delayed left. docs/src/re/15-echo.md.
#[derive(Debug, Clone)]
struct Echo {
    buffer: Vec<f32>,
    at: usize,
    cross: bool,
}

impl Echo {
    fn of(song: &crate::mmd::Song, rate: f64) -> Option<Self> {
        let mixing = song.flags2 & 0x80 != 0 && song.mix_channels != 0;
        if !mixing || !matches!(song.mix_echo_type, 1 | 2) || song.mix_echo_len == 0 {
            return None;
        }
        let frames = ((song.mix_echo_len as f64 * rate / 1000.0) as usize).max(1);
        Some(Echo {
            buffer: vec![0.0; frames * 2],
            at: 0,
            cross: song.mix_echo_type == 2,
        })
    }

    /// Run `out` through the echo. Unless `heard`, `out` is left dry while the buffer still fills, so
    /// the echo comes back as if it had never been off.
    fn apply(&mut self, out: &mut [f32], shift: u8, heard: bool) {
        // `asr.w d6`: a right shift. The mixer masks nothing, but the depth is only ever 1 to 6.
        let gain = 1.0 / (1u32 << shift.min(15)) as f32;
        for pair in out.as_chunks_mut::<2>().0 {
            let delayed = &mut self.buffer[self.at * 2..self.at * 2 + 2];
            let (from_left, from_right) = if self.cross {
                (delayed[1], delayed[0])
            } else {
                (delayed[0], delayed[1])
            };
            let wet = [pair[0] + from_left * gain, pair[1] + from_right * gain];
            delayed.copy_from_slice(&wet);
            if heard {
                *pair = wet;
            }
            self.at = (self.at + 1) % (self.buffer.len() / 2);
        }
    }
}

/// Stereo separation, after the echo and outside its feedback (`Player_mix` `0x4084`): each side
/// has the other taken away, which widens the image, or for a negative setting added, which
/// narrows it — shifted right by five less the size of the setting.
fn separate(out: &mut [f32], separation: i8) {
    if separation == 0 {
        return;
    }
    let amount = -(separation.signum() as f32) * 0.5f32.powi(5 - separation.abs() as i32);
    for pair in out.as_chunks_mut::<2>().0 {
        let [left, right] = *pair;
        *pair = [left + right * amount, right + left * amount];
    }
}

/// How loud a mixing-mode voice goes into the mix, as OctaMEDPlayer builds its volume tables at
/// `0xB482`. Table `v` (0–63) scales a sample by
///
/// ```text
/// (sample << 8) * ((v + 1) * voladj) / (channels * 6400)
/// ```
///
/// with `channels` halved for a stereo mix — `flags3` bit 0 without bit 1 — because each side then
/// carries half the voices. So at full volume and `voladj` 100 a voice is `1 / channels` of full
/// scale, and the mix is normalised by the number of voices it divides between.
///
/// The middle factor is multiplied with `muls.w`, which takes only the **low word** of
/// `(v + 1) * voladj`. Past 32767 it wraps, so a high `voladj` makes the loudest volumes quieter,
/// and eventually phase-inverted, instead of louder. That is not a guess at the effect: across 25
/// recordings of the original the level grows much less than linearly with `voladj` and never
/// clips (docs/src/re/27-mixer-gain.md), and this is the arithmetic that does it.
#[derive(Debug, Clone, Copy)]
struct MixVolume {
    voladj: i32,
    divisor: f32,
    /// The base shift for 16-bit samples, which do not use the tables (see [`MixVolume::shift16`]).
    shift: u8,
}

/// OctaMEDPlayer's base shift for 16-bit samples (`0xB548`–`0xB5EA`), which it stores at `0x24A` of
/// its globals — the word `Player_mix` reads as `0x0100233A` in its own address space. It is the
/// power-of-two version of the tables' division: `ceil(log2(channels))`, one less for a stereo mix,
/// one to three less for a `voladj` of 200, 400 and 800, and one more for each of 100, 50, 25, 13, 7,
/// 4 and 2 that `voladj` falls below.
fn base_shift(song: &crate::mmd::Song) -> u8 {
    let channels = song.mix_channels;
    let mut shift: u8 = match channels {
        0 | 1 => 0,
        2 => 1,
        3..=4 => 2,
        5..=8 => 3,
        9..=16 => 4,
        17..=32 => 5,
        _ => 6,
    };
    if song.flags3 & 0x01 != 0 && song.flags3 & 0x02 == 0 && shift > 0 {
        shift -= 1;
    }
    let voladj = song.mix_volume;
    for limit in [200, 400, 800] {
        if shift == 0 || voladj < limit {
            break;
        }
        shift -= 1;
    }
    for limit in [100, 50, 25, 13, 7, 4, 2] {
        if voladj >= limit {
            break;
        }
        shift += 1;
    }
    shift
}

/// `Player_mix`'s volume-to-shift table at `0x377E`, indexed by a volume less one (`0x35EE`): `6 -
/// floor(log2(volume))`, so a 16-bit sample's volume moves in 6 dB steps rather than linearly.
const SHIFT_BY_VOLUME: [u8; 66] = [
    6, 5, 5, 4, 4, 4, 4, 3, 3, 3, 3, 3, 3, 3, 3, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0,
    0, 0,
];

impl MixVolume {
    fn of(song: &crate::mmd::Song) -> Option<Self> {
        if song.flags2 & 0x80 == 0 || song.mix_channels == 0 {
            return None;
        }
        let mut channels = song.mix_channels as i32;
        if song.flags3 & 0x01 != 0 && song.flags3 & 0x02 == 0 && channels > 1 {
            channels /= 2;
        }
        Some(MixVolume {
            voladj: song.mix_volume as i32,
            divisor: (channels * 6400) as f32,
            shift: base_shift(song),
        })
    }

    /// The gain for a 16-bit sample on one side, given the volume that side plays at. The
    /// mixer shifts the sample right by the host's base shift plus `SHIFT_BY_VOLUME[index]`
    /// (`0x3710`–`0x377C`) — `asr`, so a power of two, into the same buffer the 8-bit tables add
    /// into.
    fn shift16(self, volume: u8, extra: u8) -> f32 {
        if volume == 0 {
            return 0.0;
        }
        let shift = self.shift + SHIFT_BY_VOLUME[volume as usize - 1] + extra;
        (0.5f32).powi(shift as i32)
    }

    /// The gain for a channel volume of 0–64. Volume `n` is table `n - 1`; zero is silence.
    fn gain(self, volume: u8) -> f32 {
        if volume == 0 {
            return 0.0;
        }
        let factor = (volume.min(64) as i32 * self.voladj) as i16;
        factor as f32 / self.divisor
    }
}

/// A sink for callers that do not want MIDI. The events are still made — the player does not
/// know who is listening — and dropped here.
struct Discard;

impl MidiSink for Discard {
    fn event(&mut self, _: u64, _: &[u8]) {}
}

impl Player {
    pub fn new(module: Module, sample_rate: u32) -> Self {
        let order = song_order(&module);
        let tracks = module.song.num_tracks.max(4) as usize;
        // MMD2 and MMD3 carry a stereo position per track; older formats centre everything.
        let pans = module.song.track_pans.clone();
        let tempo = module.song.default_tempo;
        let ticks = module.song.tempo2.max(1);
        let sample_rate = sample_rate as f64 * mixing_clock_ratio(&module.song);

        let mut player = Player {
            module,
            sample_rate,
            channels: (0..tracks + JAM_VOICES)
                .map(|t| Channel {
                    pan: if t < tracks {
                        pans.get(t).copied().unwrap_or(0).clamp(-16, 16)
                    } else {
                        0
                    },
                    ..Channel::default()
                })
                .collect(),
            song_tracks: tracks,
            jam_keys: [None; JAM_VOICES],
            jam_next: 0,
            order,
            alternate: None,
            source: 0,
            pending: None,
            block_mode: false,
            position: 0,
            line: 0,
            tick: 0,
            ticks_per_line: ticks,
            tempo,
            frames_left: 0.0,
            frames_per_tick: 0.0,
            // Both settings have a home in the MMD2/MMD3 song header, so a module can arrive
            // with them set; command 0x2F writes the same storage.
            echo_shift: None,
            echo: None,
            echo_on: true,
            separation: 0,
            advance: Advance::Continue,
            line_delay: 0,
            loop_line: 0,
            loop_count: 0,
            stopped: false,
            looping: false,
            presets: Vec::new(),
            midi_bytes: Vec::new(),
            programs: [0; 16],
            bends: [0; 16],
            controllers: [0; 16],
            line_events: (0, 0..0, 0),
            heard: (0, 1),
            midi_out: Outbox::new(),
            midi_queue: Outbox::new(),
            frames_done: 0,
            now: 0,
            mix_volume: None,
            mix_pan: None,
            silenced: 0,
            font_slots: 0,
            font_out: Outbox::new(),
        };
        player.mix_volume = MixVolume::of(&player.module.song);
        player.mix_pan = MixPan::of(&player.module.song);
        player.echo = Echo::of(&player.module.song, player.sample_rate);
        player.separation = player.module.song.mix_stereo_sep.clamp(-4, 4);
        // The preset table as `0x1CB6` fills it: the header byte, sign-extended by `ext.w`, and
        // replaced outright by the extension entry's long preset wherever the entry is long
        // enough to have one — zero included. Ignoring that sent a program change the original
        // never sends, the first thing the serial capture showed (docs/src/re/25-midi-capture.md).
        let ext = |i: usize| {
            player
                .module
                .instrument_ext
                .get(i)
                .copied()
                .unwrap_or_default()
        };
        player.presets = (0..player.module.song.instruments.len())
            .map(|i| {
                let header = player.module.song.instruments[i].midi_preset as i8 as i16 as u16;
                ext(i).long_midi_preset.unwrap_or(header)
            })
            .collect();
        player.midi_bytes = (0..player.module.song.instruments.len())
            .map(|i| {
                let mut byte = player.module.song.instruments[i].midi_channel;
                if ext(i).suppress_midi_off == Some(true) {
                    byte |= 0x80;
                }
                if ext(i).flags.is_some_and(|f| f & 0x02 != 0) {
                    byte |= 0x40;
                }
                byte
            })
            .collect();
        player.set_tempo(tempo);
        player
    }

    /// Output frames rendered so far: the count every MIDI message's frame is in.
    pub fn frames_rendered(&self) -> u64 {
        self.frames_done
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped
    }

    /// Play the song round again when it ends, rather than stopping.
    ///
    /// The original player loops, so a recording of it keeps going where a render that stops
    /// falls silent — and comparing music against silence is comparing nothing
    /// (docs/src/re/23-timing.md). `0FFE` still stops: that one is the song asking to.
    pub fn set_looping(&mut self, looping: bool) {
        self.looping = looping;
    }

    /// Hear the song's own echo, as the original plays it, or leave it out. On unless told
    /// otherwise; a song without an echo sounds the same either way.
    pub fn set_echo(&mut self, on: bool) {
        self.echo_on = on;
    }

    /// Silence song tracks, one bit per track (track 0 is bit 0); zero lets them all play. A MIDI
    /// note on a silenced track is not sent, and one it holds is released.
    pub fn set_silenced(&mut self, tracks: u64) {
        let newly = tracks & !self.silenced;
        self.silenced = tracks;
        for track in (0..self.song_tracks.min(64)).filter(|t| newly >> t & 1 != 0) {
            self.midi_release(track);
        }
    }

    fn is_silenced(&self, track: usize) -> bool {
        track < self.song_tracks.min(64) && self.silenced >> track & 1 != 0
    }

    /// Start the song at `position` in its order, from that block's first line; past the end is
    /// the beginning. Commands met earlier in the order (a tempo change, say) are not replayed.
    pub fn start_at(&mut self, position: usize) {
        self.position = if position < self.order.len() {
            position
        } else {
            0
        };
        self.line = 0;
        self.block_mode = false;
        self.pending = None;
    }

    /// Play `slots` (one bit each, slot 0 is bit 0) through SoundFonts of their own rather than
    /// as samples or MIDI: a note on one becomes a note for [`MidiSink::slot_event`], tagged
    /// with its slot, and never enters the MIDI stream. MED has no such instrument; it is the
    /// editor's, and in the module the slot is empty.
    ///
    /// The key is the MED note, transposes included, plus 23: C-3 is key 48, the key a keyboard
    /// plays C-3 with. Velocity is made as for a MIDI note, from the volume.
    pub fn set_font_slots(&mut self, slots: u64) {
        self.font_slots = slots;
    }

    fn is_font(&self, slot: usize) -> bool {
        slot < 64 && self.font_slots >> slot & 1 != 0
    }

    /// A SoundFont note on `track`, for `slot`.
    fn font_note_on(&mut self, track: usize, slot: usize, note: i16) {
        if self.is_silenced(track) {
            return;
        }
        let key = (note + 23).clamp(0, 127) as u8;
        let velocity = self.velocity(track);
        if velocity == 0 {
            return;
        }
        self.font_out
            .push((self.now, slot as u8, [0x90, key, velocity]));
        self.channels[track].font_held = Some((slot as u8, key));
    }

    /// The MIDI velocity of a note on `track`: its volume times the track's scale,
    /// `0x70(a5)` = track volume times master volume over 16 (`0x1BD6`), then >> 7, less one,
    /// floored at zero. Full volume everywhere gives 64 * 256 >> 7 = 128, less one: 127.
    fn velocity(&self, track: usize) -> u8 {
        ((self.channels[track].volume as u32 * self.volume_scale(track)) >> 7).saturating_sub(1)
            as u8
    }

    /// `0x70(a5)`: a track's volume times the master's, so that 256 leaves a note as it is.
    fn volume_scale(&self, track: usize) -> u32 {
        let song = &self.module.song;
        let track_volume = song.track_volumes.get(track).copied().unwrap_or(64) as u32;
        (track_volume * song.master_volume as u32) >> 4
    }

    /// Set the tempo to `bpm` beats a minute, converted to the value the module's mode uses:
    /// the BPM itself when the song is in BPM mode, the CIA tempo with four lines to a beat
    /// otherwise, or the nearest fixed tempo in the speed-table and mixing-overflow ranges.
    pub fn set_bpm(&mut self, bpm: u16) {
        let bpm = bpm.max(1) as f64;
        let flags2 = self.module.song.flags2;
        let tempo = if flags2 & 0x20 != 0 {
            bpm.round().clamp(1.0, u16::MAX as f64) as u16
        } else {
            let ticks_per_line = self.module.song.tempo2.max(1) as f64;
            let ticks_per_second = bpm / 60.0 * ticks_per_line * 4.0;
            let raw = ticks_per_second * CIA_TEMPO_DIVISOR / CIA_HZ;
            if flags2 & 0x80 != 0 {
                if raw <= 7.5 {
                    7
                } else {
                    raw.round().clamp(8.0, u16::MAX as f64) as u16
                }
            } else if raw <= 10.5 {
                let mut best = 1u16;
                let mut closest = f64::INFINITY;
                for t in 1..=10u16 {
                    let rate = CIA_HZ / SPEED_LATCHES[t as usize - 1] as f64;
                    let diff = (rate - ticks_per_second).abs();
                    if diff < closest {
                        closest = diff;
                        best = t;
                    }
                }
                best
            } else {
                raw.round().clamp(1.0, u16::MAX as f64) as u16
            }
        };
        self.set_tempo(tempo);
    }

    /// Play one block over and over instead of the song's order, from its first line.
    pub fn play_block(&mut self, block: u16) {
        self.order = vec![block];
        self.position = 0;
        self.line = 0;
        self.looping = true;
        self.block_mode = true;
        self.pending = None;
    }

    /// Ask for `block` to play next: when the block now playing ends, on the sample its last
    /// tick ends on, the player moves to it from its first line. A later request replaces one
    /// not yet taken. Ignored unless a block is being played ([`Player::play_block`]).
    ///
    /// Only the block, its position and the line change: the tempo, the echo, the channels and
    /// their held notes go on, as an order moving on leaves them. Nothing is allocated, so this
    /// may be called from the audio thread.
    pub fn next_block(&mut self, block: u16) {
        if self.block_mode {
            self.pending = Some(Pending {
                source: self.source,
                block,
                looping: None,
            });
        }
    }

    /// Give the player a second module, played by blocks from source 1. It is kept beside the
    /// first and swapped in place when a queued block names it; called before playback, where
    /// allocating is fine.
    pub fn set_second_module(&mut self, module: Module) {
        self.alternate = Some(module);
    }

    /// Which module is loaded now: 0 the one given to [`Player::new`], 1 the second module.
    pub fn source(&self) -> u8 {
        self.source
    }

    /// Whether the block now playing loops at its end.
    pub fn block_looping(&self) -> bool {
        self.looping
    }

    /// Play `block` from module `source` at once, from its first line: `looping` true for a pad
    /// held to loop, false for a tap that plays it once. Swaps the second module in when `source`
    /// names it; the song's voices stop there, since their samples belong to the old module, and
    /// the tempo, the echo and the channels' settings stay. Allocates nothing.
    pub fn play_block_from(&mut self, source: u8, block: u16, looping: bool) {
        self.select_source(source);
        if self.order.is_empty() {
            return;
        }
        // One block only: the song's own order is dropped for the loop, so a tap that does not
        // loop stops at the block's end instead of running into the next sequence entry.
        self.order[0] = block;
        self.order.truncate(1);
        self.position = 0;
        self.line = 0;
        self.tick = 0;
        self.advance = Advance::Continue;
        self.line_delay = 0;
        self.loop_line = 0;
        self.loop_count = 0;
        self.frames_left = 0.0;
        self.stopped = false;
        self.looping = looping;
        self.block_mode = true;
        self.pending = None;
        self.line_events = (0, 0..0, 0);
    }

    /// Ask for `block` from module `source` to play when the block now playing ends, on the
    /// exact sample, with `looping` as its loop setting. A later request replaces one not yet
    /// taken. Ignored unless a block is being played; allocates nothing.
    pub fn queue_block_from(&mut self, source: u8, block: u16, looping: bool) {
        if self.block_mode {
            self.pending = Some(Pending {
                source,
                block,
                looping: Some(looping),
            });
        }
    }

    /// Make `source` the loaded module, swapping the second module in place when needed. The
    /// song's voices stop, as their samples belong to the module that went; tempo, echo and the
    /// channels' settings stay.
    fn select_source(&mut self, source: u8) {
        if source == self.source || source > 1 || self.alternate.is_none() {
            return;
        }
        let mut other = self.alternate.take().expect("checked above");
        std::mem::swap(&mut self.module, &mut other);
        self.alternate = Some(other);
        self.source = source;
        let tracks = (self.module.song.num_tracks.max(4) as usize).min(self.channels.len());
        self.song_tracks = tracks;
        self.mix_volume = MixVolume::of(&self.module.song);
        self.mix_pan = MixPan::of(&self.module.song);
        for channel in &mut self.channels {
            channel.playing = false;
            channel.hold_left = None;
            channel.midi_held = 0;
            channel.font_held = None;
        }
        self.jam_keys = [None; JAM_VOICES];
    }

    /// Past the last entry of the order: the block asked for next, or round again, or stop.
    fn off_the_end(&mut self) {
        if self.block_mode {
            if let Some(next) = self.pending.take() {
                if !self.order.is_empty() {
                    self.select_source(next.source);
                    if !self.order.is_empty() {
                        self.order[0] = next.block;
                        self.order.truncate(1);
                        self.position = 0;
                        self.line = 0;
                        if let Some(looping) = next.looping {
                            self.looping = looping;
                        }
                        return;
                    }
                }
            }
        }
        if self.looping && !self.order.is_empty() {
            self.position = 0;
        } else {
            self.stop();
        }
    }

    /// Stop the song. Player_midi releases every held MIDI note on the way out (`0x0254`, which
    /// runs the per-track release at `0x01EA` over all 64 tracks).
    ///
    /// The song's voices fall silent with it. The live voices keep going: a stopped player still
    /// renders, and plays whatever [`Player::jam_on`] gives it — which is how the editor plays a
    /// MIDI keyboard with no song running.
    pub fn stop(&mut self) {
        self.stopped = true;
        self.pending = None;
        self.line_events = (0, 0..0, 0);
        self.midi_out.append(&mut self.midi_queue);
        for track in 0..self.channels.len() {
            self.midi_release(track);
        }
        self.jam_keys = [None; JAM_VOICES];
        for channel in &mut self.channels[..self.song_tracks] {
            channel.playing = false;
        }
    }

    /// Play `note` (a MED note number, 1 is C-1) on instrument `slot` (1-based) now, for the
    /// MIDI key `key`, until [`Player::jam_off`] for the same key. `velocity` (1-127) scales the
    /// instrument's volume, and for a MIDI instrument that is the velocity sent, through the same
    /// arithmetic as a note in the song.
    ///
    /// The note may be outside MED's range. A sampled instrument plays the nearest note it has,
    /// so the bottom of a keyboard is its lowest note rather than silence. A MIDI instrument plays
    /// it an octave up (see [`JAM_MIDI_LIFT`]), and drops only a key past MIDI's 0-127.
    pub fn jam_on(&mut self, key: u8, note: i16, slot: u8, velocity: u8) {
        self.jam_on_fine(key, note, slot, velocity, 0);
    }

    /// [`Player::jam_on`] from a MIDI 2.0 keyboard: `fine` is the velocity in 16 bits, 0 when
    /// there is none. A MIDI instrument sends it on, scaled as the 7-bit one is; the others play
    /// the 7-bit one.
    pub fn jam_on_fine(&mut self, key: u8, note: i16, slot: u8, velocity: u8, fine: u16) {
        if slot == 0 {
            return;
        }
        let slot = slot as usize - 1;
        let instrument = self.instrument(slot).unwrap_or_default();
        let transposes = instrument.transpose as i16 + self.module.song.play_transpose as i16;
        if instrument.is_midi() && !(1..=128).contains(&(note + JAM_MIDI_LIFT + transposes)) {
            return;
        }
        self.jam_off(key);
        let index = self.jam_next;
        self.jam_next = (index + 1) % JAM_VOICES;
        let voice = self.song_tracks + index;
        self.now = self.frames_done;
        self.midi_release(voice);
        self.channels[voice] = Channel::default();
        self.jam_keys[index] = Some(key);

        let volume =
            (instrument.volume.min(MAX_VOLUME) as u16 * velocity.min(127) as u16 / 127) as u8;
        if self.is_font(slot) {
            self.channels[voice].instrument = slot;
            self.channels[voice].volume = volume;
            self.font_note_on(voice, slot, note + transposes);
            return;
        }
        if instrument.is_midi() {
            self.channels[voice].instrument = slot;
            self.channels[voice].volume = volume;
            self.midi_note_on(voice, slot, instrument, note + JAM_MIDI_LIFT + transposes);
            let sent = self.midi_queue.len;
            if fine != 0 && sent != 0 {
                let (_, bytes, _) = self.midi_queue.items[sent - 1];
                let scale =
                    instrument.volume.min(MAX_VOLUME) as u64 * self.volume_scale(voice) as u64;
                let fine = (fine as u64 * scale / (64 * 256)).clamp(1, 0xFFFF) as u32;
                let first = u32::from_be_bytes([0x40, bytes[0], bytes[1], 0]);
                Self::say_finer(&mut self.midi_queue, [first, fine << 16]);
            }
            // Straight out, rather than at the end of a tick that a stopped song never ends.
            self.midi_out.append(&mut self.midi_queue);
            return;
        }
        // Past either end, the nearest note there is: trigger clamps the transposed note to the
        // period table, and a note of 0 would be no note at all.
        self.select_instrument(voice, slot);
        self.trigger(
            voice,
            Note {
                note: note.clamp(1, 127) as u8,
                instrument: slot as u8 + 1,
                ..Note::default()
            },
        );
        let (rate, clock) = (self.sample_rate, self.clock());
        let channel = &mut self.channels[voice];
        channel.volume = volume;
        // The step now, not at the next tick's commit: a live note should not wait a tick.
        channel.step = clock / channel.period.max(1) as f64 / rate * channel.tuning();
    }

    /// Send a message from outside the song — a controller, pitch bend, a program change or
    /// pressure from a keyboard — to instrument `slot` (1-based), on its MIDI channel whatever
    /// channel it came in on, as a live note is. A sampled instrument has nowhere to take one.
    ///
    /// A program change stays: it becomes the instrument's preset for as long as the player
    /// lives, so the instrument's next note does not send its own preset over it.
    pub fn jam_message(&mut self, slot: u8, message: [u8; 3]) {
        if slot == 0 {
            return;
        }
        let slot = slot as usize - 1;
        let instrument = self.instrument(slot).unwrap_or_default();
        if !instrument.is_midi() {
            return;
        }
        let raw = self
            .midi_bytes
            .get(slot)
            .copied()
            .unwrap_or(instrument.midi_channel);
        let channel = (raw & 0x1F).saturating_sub(1) & 0x0F;
        let [status, first, second] = message;
        let kind = status & 0xF0;
        match kind {
            0xC0 => {
                let preset = first as u16 + 1;
                self.programs[channel as usize] = preset;
                if let Some(p) = self.presets.get_mut(slot) {
                    *p = preset;
                }
            }
            0xE0 => self.bends[channel as usize] = first as u16 | (second as u16) << 7,
            _ => {}
        }
        self.now = self.frames_done;
        let len = if matches!(kind, 0xC0 | 0xD0) { 2 } else { 3 };
        self.send_midi(&[kind | channel, first, second][..len]);
    }

    /// Release the live note played for MIDI key `key`, if one is sounding.
    /// Each live voice's slot (1-based) and the frame it has reached in that slot's sample, or
    /// `None` for a voice not playing a sample — for an editor to show where a key is sounding.
    pub fn jam_positions(&self) -> impl Iterator<Item = Option<(u8, usize)>> + '_ {
        self.channels[self.song_tracks..].iter().map(|c| {
            (c.playing && !c.synth && c.midi_held == 0).then(|| {
                (
                    c.instrument as u8 + 1,
                    (c.pos as usize).saturating_sub(c.start),
                )
            })
        })
    }

    pub fn jam_off(&mut self, key: u8) {
        self.jam_off_fine(key, 0);
    }

    /// [`Player::jam_off`] with the 16-bit velocity a MIDI 2.0 keyboard let the key go at, 0 when
    /// there is none.
    pub fn jam_off_fine(&mut self, key: u8, release: u16) {
        let Some(index) = self.jam_keys.iter().position(|k| *k == Some(key)) else {
            return;
        };
        self.jam_keys[index] = None;
        let voice = self.song_tracks + index;
        self.now = self.frames_done;
        let sent = self.midi_out.len;
        self.midi_release(voice);
        if release != 0 && self.midi_out.len > sent {
            let (_, bytes, _) = self.midi_out.items[sent];
            let first = u32::from_be_bytes([0x40, 0x80 | bytes[0] & 0x0F, bytes[1], 0]);
            Self::say_finer(&mut self.midi_out, [first, (release as u32) << 16]);
        }
        self.channels[voice].playing = false;
    }

    /// Anything a MIDI 2.0 keyboard sends but notes, for instrument `slot` (1-based), as
    /// [`Player::jam_message`] does for MIDI 1.0: on the instrument's channel, and for a message
    /// about one key, on the note that key plays. Without such a note it is dropped.
    pub fn jam_packet(&mut self, slot: u8, words: [u32; 2]) {
        let Some(slot) = (slot as usize).checked_sub(1) else {
            return;
        };
        let key = (words[0] >> 8) as u8;
        let index = self.jam_keys.iter().position(|k| *k == Some(key));
        let note = index
            .map(|index| &self.channels[self.song_tracks + index])
            .filter(|voice| voice.midi_held != 0 && voice.midi_held & 0x80 == 0)
            .map(|voice| (voice.midi_held, voice.midi_channel));
        self.now = self.frames_done;
        self.place_packet(slot, words, note);
    }

    /// Send a MIDI 2.0 message to instrument `slot` (0-based), on its channel, or for a message
    /// about one note, to `note`: a key and the channel it went out on.
    fn place_packet(&mut self, slot: usize, words: [u32; 2], note: Option<(u8, u8)>) {
        let instrument = self.instrument(slot).unwrap_or_default();
        if !instrument.is_midi() {
            return;
        }
        let [_, status, mut key, last] = words[0].to_be_bytes();
        let raw = self.midi_bytes.get(slot).copied();
        let raw = raw.unwrap_or(instrument.midi_channel);
        let mut channel = (raw & 0x1F).saturating_sub(1) & 0x0F;
        match status & 0xF0 {
            // Per-note controllers, bend and management, and poly pressure.
            0x00 | 0x10 | 0x60 | 0xF0 | 0xA0 => {
                let Some(note) = note else {
                    return;
                };
                (key, channel) = note;
            }
            0xC0 => {
                let preset = (words[1] >> 24) as u16 + 1;
                self.programs[channel as usize] = preset;
                if let Some(p) = self.presets.get_mut(slot) {
                    *p = preset;
                }
            }
            0xE0 => self.bends[channel as usize] = (words[1] >> 18) as u16,
            0x20..=0x50 | 0xB0 | 0xD0 => {}
            _ => return,
        }
        let first = u32::from_be_bytes([0x40, status & 0xF0 | channel, key, last]);
        self.send_packet([first, words[1]]);
    }

    fn send_midi(&mut self, message: &[u8]) {
        let mut bytes = [0u8; 8];
        let len = message.len().min(3);
        bytes[..len].copy_from_slice(&message[..len]);
        self.midi_out.push((self.now, bytes, len as u8));
    }

    /// The packet that says in MIDI 2.0 what the last message of `out` does, in its place.
    fn say_finer(out: &mut Outbox<(u64, [u8; 8], u8)>, words: [u32; 2]) {
        if let Some((_, bytes, len)) = out.items[..out.len].last_mut() {
            *bytes = pair(words);
            *len = PACKET;
        }
    }

    /// Release the MIDI note a track holds, as a note-on with velocity zero — which is what
    /// `0x01EA` and `0x02CC` both send; there is no `0x8n` anywhere in the player.
    fn midi_release(&mut self, track: usize) {
        if let Some((slot, key)) = self.channels[track].font_held.take() {
            self.font_out.push((self.now, slot, [0x80, key, 0]));
        }
        let channel = &mut self.channels[track];
        let held = std::mem::take(&mut channel.midi_held);
        if held != 0 && held & 0x80 == 0 {
            let status = 0x90 | channel.midi_channel;
            self.send_midi(&[status, held, 0]);
        }
    }

    /// `0x0532`: a note on an instrument with a MIDI channel.
    fn midi_note_on(&mut self, track: usize, slot: usize, instrument: Instrument, note: i16) {
        if self.is_silenced(track) {
            return;
        }
        // The note is the MED note plus both transposes, less one (`0x028C`, `0x02CC`). The byte
        // arithmetic there never checks the range; the mask keeps a status byte out of a data
        // byte for a module that transposes past the top.
        let key = ((note - 1) as u8) & 0x7F;

        let velocity = self.velocity(track);

        let raw = self
            .midi_bytes
            .get(slot)
            .copied()
            .unwrap_or(instrument.midi_channel);
        let channel = (raw & 0x1F).saturating_sub(1) & 0x0F;
        // Bit 7 of the channel byte is "suppress note-off": the note is sent and never released.
        let mut held = if raw & 0x80 != 0 { 0 } else { key };

        // A program change first, sent only when this instrument's preset is set and differs
        // from the last one sent on the channel (`0x0560`).
        let preset = self.presets.get(slot).copied().unwrap_or(0);
        if preset != 0 && self.programs[channel as usize] != preset {
            self.programs[channel as usize] = preset;
            let program = preset.wrapping_sub(1);
            if raw & 0x40 != 0 && program >= 100 {
                // Bit 6: presets past 99 go as a hundreds byte and a remainder (`0x05C2`), for
                // devices that number their banks that way.
                let hundreds = 0x63 + (program / 100) as u8;
                self.send_midi(&[0xC0 | channel, hundreds, (program % 100) as u8]);
            } else {
                self.send_midi(&[0xC0 | channel, program as u8 & 0x7F]);
            }
        }

        // An event's velocity goes in place of the instrument's volume, scaled as that is.
        let given = self.given_velocity(track).map(|[first, second]| {
            let full = (second >> 16).max(1) * self.volume_scale(track) / 256;
            (first as u8, full.min(0xFFFF), second & 0xFFFF)
        });
        if let Some((kind, velocity @ 1.., attribute)) = given {
            let first = u32::from_be_bytes([0x40, 0x90 | channel, key, kind]);
            let words = [first, velocity << 16 | attribute];
            self.midi_queue.push((self.now, pair(words), PACKET));
        } else if velocity == 0 || given.is_some() {
            // `st.b $4(a5)`: marked as held so nothing tries to release it, and nothing sent.
            held = 0xFF;
        } else {
            self.midi_queue
                .push((self.now, [0x90 | channel, key, velocity, 0, 0, 0, 0, 0], 3));
        }
        let ch = &mut self.channels[track];
        ch.midi_held = held;
        ch.midi_channel = channel;
        ch.midi_key = Some(key);
    }

    /// Where playback has reached.
    pub fn playhead(&self) -> Playhead {
        Playhead {
            order: self.position,
            block: self.order.get(self.position).copied(),
            line: self.line,
            tick: self.tick,
            ticks: self.ticks_per_line,
        }
    }

    /// Echo attenuation, as the right shift the original mixer applies to the delayed signal.
    /// `None` until a module sets it. The delay length itself is allocated by the editor and is
    /// Applied by the mixer's echo, when the song has one (`docs/src/re/15-echo.md`).
    pub fn echo_shift(&self) -> Option<u8> {
        self.echo_shift
    }

    /// Stereo separation, −4…+4, or 0 when unset.
    pub fn separation(&self) -> i8 {
        self.separation
    }

    fn is_mixing(&self) -> bool {
        self.module.song.flags2 & 0x80 != 0
    }

    /// The clock a channel's period divides.
    fn clock(&self) -> f64 {
        if self.is_mixing() {
            NTSC_CLOCK
        } else {
            PAL_CLOCK
        }
    }

    /// The period and tuning of a one-based note number for a sample.
    fn pitch(&self, note: i16, finetune: i8) -> (u16, f64) {
        if self.is_mixing() {
            mix_pitch(note.max(1) as usize - 1, finetune)
        } else {
            (period_for(note.clamp(1, 63) as u8 - 1, finetune), 0.0)
        }
    }

    /// Spec §6: the mapping from tempo to real time is implementation-defined, and must be
    /// monotonic.
    fn set_tempo(&mut self, tempo: u16) {
        self.tempo = tempo;
        let flags2 = self.module.song.flags2;
        let ticks_per_second = if flags2 & 0x20 != 0 {
            // BPM mode: latch = constant / (tempo * ((flags2 & 0x1F) + 1)), and the low bits are
            // lines per beat, not ticks per line -- the players never touch the ticks-per-line
            // byte here. The mixer counts rate * 10 / (tempo * lines per beat) samples (`0x3A86`).
            let lines_per_beat = ((flags2 & 0x1F) + 1) as f64;
            CIA_HZ / BPM_CLOCK_DIVIDER * tempo as f64 * lines_per_beat / BPM_TEMPO_DIVISOR
        } else if tempo == 0 {
            VBLANK_HZ
        } else if flags2 & 0x80 != 0 && tempo <= 7 {
            CIA_HZ / MIX_OVERFLOW_LATCH as f64
        } else if flags2 & 0x80 == 0 && tempo <= 10 {
            CIA_HZ / SPEED_LATCHES[tempo as usize - 1] as f64
        } else {
            // latch = divisor / tempo, and the CIA counts the latch down at CIA_HZ.
            CIA_HZ * tempo as f64 / CIA_TEMPO_DIVISOR
        };
        self.frames_per_tick = self.sample_rate / ticks_per_second.max(1.0);
    }

    fn block(&self) -> Option<&crate::mmd::Block> {
        let index = *self.order.get(self.position)? as usize;
        self.module.blocks.get(index)
    }

    fn instrument(&self, slot: usize) -> Option<Instrument> {
        self.module.song.instruments.get(slot).copied()
    }

    fn sample(&self, slot: usize) -> Option<&Sample> {
        self.module.samples.get(slot)?.as_ref()
    }

    fn wave(&self, slot: usize) -> Option<Wave<'_>> {
        Some(Wave::of(&self.sample(slot)?.data))
    }

    // -- sequencing ------------------------------------------------------------------------

    fn start_line(&mut self) {
        self.advance = Advance::Continue;
        let Some(block) = self.block() else {
            // No block to play: stopped, silently — no MIDI releases, as before `stop` existed.
            self.stopped = true;
            for channel in &mut self.channels[..self.song_tracks] {
                channel.playing = false;
            }
            return;
        };
        let (lines, tracks) = (block.lines as usize, block.tracks as usize);
        if self.line >= lines {
            self.next_position();
            return;
        }

        // Three passes, as the original makes them (`0x0674`, `0x0820`, `0x06E4`): every track takes
        // on its instrument, then every page of commands runs, then the notes start.
        let tracks = tracks.min(self.song_tracks);
        for track in 0..tracks {
            self.channels[track].deferred = false;
            match self.cell(track, 0) {
                Some(note) if note.instrument != 0 => {
                    self.select_instrument(track, note.instrument as usize - 1)
                }
                _ => {}
            }
        }
        for page in 0..self.pages() {
            for track in 0..tracks {
                if let Some(note) = self.cell(track, page) {
                    self.line_command(track, note);
                }
            }
        }
        for track in 0..tracks {
            let Some(note) = self.cell(track, 0) else {
                continue;
            };
            if !self.channels[track].deferred && note.note != 0 {
                self.channels[track].start_hold();
                self.trigger(track, note);
            }
        }
        self.extend_holds(tracks);
    }

    /// Pages of commands the current block has: its own, and any extra ones.
    fn pages(&self) -> usize {
        1 + self.block().map_or(0, |b| b.pages.len())
    }

    /// The current line's cell on a track, with the command of one of the block's pages.
    fn cell(&self, track: usize, page: usize) -> Option<Note> {
        let block = self.block()?;
        let note = block.note(self.line, track)?;
        let Some(extra) = page.checked_sub(1) else {
            return Some(note);
        };
        let (command, data) = block
            .pages
            .get(extra)?
            .get(self.line * block.tracks as usize + track)
            .copied()?;
        Some(Note {
            command: command & 0x3F,
            data,
            ..note
        })
    }

    /// What naming an instrument does, with a note or without one (`Player_mix` `0x0696`): the
    /// channel takes on its volume, hold, decay and finetune, and forgets any sample offset or
    /// reversal. A note that names none keeps all of them as they are.
    fn select_instrument(&mut self, track: usize, slot: usize) {
        let volume = self.instrument(slot).unwrap_or_default().volume;
        let ext = self
            .module
            .instrument_ext
            .get(slot)
            .copied()
            .unwrap_or_default();
        let channel = &mut self.channels[track];
        channel.instrument = slot;
        channel.volume = volume.min(MAX_VOLUME);
        channel.hold = ext.hold;
        channel.decay = ext.decay;
        channel.finetune = ext.finetune.clamp(-8, 7);
        channel.sample_offset = 0;
        channel.reversed = false;
    }

    /// Where the song goes after this line, as far as the line's own commands have settled it.
    fn next_line(&self) -> Option<(usize, usize)> {
        let wrap = |position: usize| {
            if position < self.order.len() {
                position
            } else {
                0
            }
        };
        Some(match self.advance {
            Advance::Stop => return None,
            Advance::Break(line) => (wrap(self.position + 1), line as usize),
            Advance::Jump(position) => (wrap(position as usize), 0),
            Advance::Loop => (self.position, self.loop_line),
            Advance::Continue => {
                if self.line + 1 < self.block()?.lines as usize {
                    (self.position, self.line + 1)
                } else {
                    (wrap(self.position + 1), 0)
                }
            }
        })
    }

    /// A held note runs on through a next line that names an instrument without a note, or that
    /// slides to one with command `0x03` (`0x07EC`).
    fn extend_holds(&mut self, tracks: usize) {
        let Some((position, line)) = self.next_line() else {
            return;
        };
        for track in 0..tracks {
            if self.channels[track].hold_left.is_none() {
                continue;
            }
            let next = self
                .order
                .get(position)
                .and_then(|&block| self.module.blocks.get(block as usize))
                .and_then(|block| block.note(line, track))
                .unwrap_or_default();
            let runs_on = if next.note == 0 {
                next.instrument != 0
            } else {
                next.command == 0x03
            };
            if runs_on {
                let ticks = self.ticks_per_line as u16;
                let held = &mut self.channels[track].hold_left;
                *held = held.map(|left| left.saturating_add(ticks));
            }
        }
    }

    /// Count a track's hold down by a tick and fade it once it has run out (`0x0BF4`). With no
    /// decay the note simply ends; a synthetic instrument jumps its volume program instead.
    fn run_hold(&mut self, track: usize) {
        let channel = &mut self.channels[track];
        let expired = channel.hold_left == Some(0);
        channel.hold_left = channel.hold_left.and_then(|left| left.checked_sub(1));
        if expired {
            if channel.midi_held != 0 || channel.font_held.is_some() {
                self.midi_release(track);
                return;
            }
            if channel.synth {
                channel.volume_pc = channel.fade_next;
                channel.volume_wait = 0;
            } else {
                channel.fade = channel.fade_next;
                if channel.fade == 0 {
                    channel.playing = false;
                }
            }
        }
        if channel.fade != 0 {
            channel.volume = channel.volume.saturating_sub(channel.fade);
            if channel.volume == 0 {
                channel.fade = 0;
            }
        }
    }

    fn next_position(&mut self) {
        self.position += 1;
        self.line = 0;
        if self.position >= self.order.len() {
            self.off_the_end();
        }
    }

    fn end_of_line(&mut self) {
        if self.line_delay > 0 {
            self.line_delay -= 1;
            return; // repeat the same line
        }
        match self.advance {
            Advance::Stop => {
                self.stop();
                return;
            }
            Advance::Break(line) => {
                self.position += 1;
                self.line = line as usize;
                if self.position >= self.order.len() {
                    self.off_the_end();
                }
                return;
            }
            Advance::Jump(position) => {
                self.position = position as usize;
                self.line = 0;
                if self.position >= self.order.len() {
                    self.off_the_end();
                }
                return;
            }
            Advance::Loop => {
                self.line = self.loop_line;
                return;
            }
            Advance::Continue => {}
        }
        self.line += 1;
        let lines = self.block().map(|b| b.lines as usize).unwrap_or(0);
        if self.line >= lines {
            self.next_position();
        }
    }

    // -- commands --------------------------------------------------------------------------

    /// Spec §4.
    fn line_command(&mut self, track: usize, note: Note) {
        let arg = note.data;
        match note.command {
            // §4.1 set ticks per line: 0 means 32.
            0x09 => {
                let ticks = arg & 0x1F;
                self.ticks_per_line = if ticks == 0 { 32 } else { ticks };
            }
            // §4.2 tempo and note-timing family.
            0x0F => match arg {
                // Not a stop: "jump to the next playing sequence entry" (Help/PCKS.guide,
                // node c_no), which is what raising 0x756(a6) asks the player to do
                // (docs/src/re/05-row-commands.md). Treating it as a stop ended 121 of the 679
                // corpus modules early.
                0x00 => self.advance = Advance::Break(0),
                0x01..=0xF0 => self.set_tempo(arg as u16),
                0xF2 | 0xF4 | 0xF5 => {
                    self.channels[track].start_hold();
                    self.channels[track].deferred = true;
                }
                // Change the pitch and nothing else: the voice goes on where it is.
                0xFD => {
                    if note.note != 0 {
                        let (period, tune) = self.note_pitch(track, note);
                        self.channels[track].period = period;
                        self.channels[track].tune = tune;
                    }
                    self.channels[track].deferred = true;
                }
                0xFE => {
                    self.advance = Advance::Stop;
                    self.stop();
                }
                0xFF => {
                    self.channels[track].playing = false;
                    self.midi_release(track);
                }
                _ => {}
            },
            // §4.3 finetune, only inside the two valid ranges.
            0x15 if arg <= 0x07 || arg >= 0xF8 => self.channels[track].finetune = arg as i8,
            // §4.4 block loop.
            // §4.4 block loop. The jump belongs to the line carrying the command, not to every
            // line while a counter happens to be running.
            0x16 => {
                if arg == 0 {
                    self.loop_line = self.line;
                } else if self.loop_count > 0 {
                    self.loop_count -= 1;
                    if self.loop_count > 0 {
                        self.advance = Advance::Loop;
                    }
                } else {
                    self.loop_count = arg;
                    self.advance = Advance::Loop;
                }
            }
            // §4.5 sample start offset, in units of 256 bytes, applied at the next note-on.
            0x19 => self.channels[track].sample_offset = arg as usize * 256,
            // §4.9: 0x1C is a MIDI program change for the track's current instrument. Player_midi
            // stores it in the instrument's preset word, `ext.w`'d, if it is at most 0x80
            // (`0x0E0C`), and the next note-on sends it.
            0x1C if arg <= 0x80 => {
                let slot = self.channels[track].instrument;
                if let Some(preset) = self.presets.get_mut(slot) {
                    *preset = arg as i8 as i16 as u16;
                }
            }
            0x1C => {}
            0x1D => self.advance = Advance::Break(arg as u16),
            // §4.7 line delay, only if none pending.
            0x1E if self.line_delay == 0 => self.line_delay = arg,
            // §4.8 note delay: the tick side (§5.8) decides when it fires.
            0x1F => {
                self.channels[track].start_hold();
                self.channels[track].deferred = true;
            }
            // A portamento target instead of a note, and a rate that stays until it is given again.
            0x03 => {
                if note.note != 0 {
                    let (period, tune) = self.note_pitch(track, note);
                    self.channels[track].porta_target = period;
                    self.channels[track].porta_tune = tune;
                }
                if arg != 0 {
                    self.channels[track].porta_speed = arg;
                }
                self.channels[track].deferred = true;
            }
            // Hold in the low digit and decay in the high one.
            0x08 => {
                self.channels[track].hold = arg & 0x0F;
                self.channels[track].decay = arg >> 4;
            }
            // Player_mix only (`0x0AD0`): with no argument, play the note backwards.
            0x20 if arg == 0 => self.channels[track].reversed = true,
            // Not portable (spec §7.1) but nothing plays without it.
            0x0B => self.advance = Advance::Jump(arg as u16),
            // Player_mix only: two unrelated mixer settings sharing one command.
            0x2F => match arg & 0xF0 {
                // 0xEx: echo depth, as the right shift the mixer attenuates by.
                0xE0 => {
                    let shift = 7u8.wrapping_sub(arg & 0x0F);
                    if (1..=6).contains(&shift) {
                        self.echo_shift = Some(shift);
                    }
                }
                // 0xDx: stereo separation, a signed four-bit value.
                0xD0 => {
                    let nibble = arg & 0x0F;
                    let value = if nibble & 0x08 != 0 {
                        nibble as i8 - 16
                    } else {
                        nibble as i8
                    };
                    if (-4..=4).contains(&value) {
                        self.separation = value;
                    }
                }
                _ => {}
            },
            // Player_mix only: set this track's stereo position. Out of range is ignored.
            0x2E => {
                let pan = arg as i8;
                if (-16..=16).contains(&pan) {
                    self.channels[track].pan = pan;
                }
            }
            // Spec §7.2: described but not normative, because Player_8 diverges.
            0x0C => {
                if arg & 0x80 != 0 {
                    // Bit 7 sets the instrument's default volume as well (`0x09B8`).
                    let value = arg & 0x7F;
                    let slot = self.channels[track].instrument;
                    if value <= MAX_VOLUME {
                        if let Some(i) = self.module.song.instruments.get_mut(slot) {
                            i.volume = value;
                        }
                        self.channels[track].volume = value;
                    }
                } else {
                    let hex = self.module.song.flags & 0x10 != 0;
                    let value = if hex {
                        arg
                    } else {
                        (arg >> 4) * 10 + (arg & 0x0F)
                    };
                    // Out of range is discarded, not clamped.
                    if value <= MAX_VOLUME {
                        self.channels[track].volume = value;
                    }
                }
            }
            _ => {}
        }
    }

    /// Spec §5. Runs on every tick, including tick 0.
    /// The MIDI pass, `Player_midi`'s third switch at `0x1552`: the same command numbers as the
    /// per-tick pass, meaning MIDI messages, on the channel the track's held note was sent on.
    fn midi_tick_command(&mut self, track: usize, note: Note) {
        let arg = note.data;
        let tick0 = self.tick == 0;
        let ch = self.channels[track].midi_channel;
        let chi = ch as usize;
        // `0x16AC`: a control change on tick 0, and nothing for an argument with bit 7 set.
        let control = |player: &mut Self, controller: u8, value: u8| {
            if tick0 && value & 0x80 == 0 {
                player.send_midi(&[0xB0 | ch, controller, value]);
            }
        };
        // `0x15F8`: store the bend and send it as two seven-bit halves, low first.
        let bend = |player: &mut Self, value: u16| {
            player.bends[chi] = value;
            player.send_midi(&[0xE0 | ch, (value & 0x7F) as u8, ((value >> 7) & 0x7F) as u8]);
        };
        match note.command {
            // `0x16F4`: the argument, on whichever controller `05` last chose for the channel.
            0x00 if arg != 0 => {
                let controller = self.controllers[chi];
                control(self, controller, arg & 0x7F);
            }
            // `0x15D6`, `0x1622`: slide the bend by the argument times eight, every tick, up to
            // 0x3FFF or down to zero. An argument of zero centres it instead, on tick 0 only.
            0x01 | 0x02 if arg == 0 => {
                if tick0 {
                    bend(self, 0x2000);
                }
            }
            0x01 => {
                let value = (self.bends[chi] + ((arg as u16) << 3)).min(0x3FFF);
                bend(self, value);
            }
            0x02 => {
                let value = self.bends[chi].saturating_sub((arg as u16) << 3);
                bend(self, value);
            }
            // `0x164C`: an absolute bend, the argument offset by 0x80, on tick 0.
            0x03 | 0x13 if tick0 => bend(self, (arg.wrapping_add(0x80) as u16) << 6),
            0x04 => control(self, 1, arg),
            // `0x16C8`: choose the controller `00` sends on.
            0x05 => self.controllers[chi] = arg & 0x7F,
            // `0x1680`: polyphonic key pressure on the held note, if it is a real one.
            0x0A if tick0 => {
                let held = self.channels[track].midi_held;
                if (1..0x80).contains(&held) {
                    self.send_midi(&[0xA0 | ch, held, arg & 0x7F]);
                }
            }
            // `0x1666`: channel pressure.
            0x0D if tick0 && arg & 0x80 == 0 => self.send_midi(&[0xD0 | ch, arg]),
            0x0E => control(self, 10, arg),
            0x17 => control(self, 7, arg),
            // `0x16DA`: the hold pedal, on and off. Anything else in the 0F family is the
            // ordinary per-tick handling (`0x130A`), which is where a retrigger lives.
            0x0F if arg == 0xFA => control(self, 0x40, 0x7F),
            0x0F if arg == 0xFB => control(self, 0x40, 0),
            0x0F | 0x1F => self.tick_command(track, note),
            // `0x170A`: queue MIDI dump number `arg` (`0x2218`), which the transmit interrupt
            // sends whole (`0x22E2`); a number past the module's dumps sends nothing.
            0x10 if tick0 => {
                if (arg as usize) < self.module.midi_dumps.len() {
                    let [high, low] = (arg as u16).to_be_bytes();
                    self.midi_out
                        .push((self.now, [high, low, 0, 0, 0, 0, 0, 0], DUMP));
                }
            }
            0x31..=0x3F if tick0 => self.midi_cmd3x(ch, note.command - 0x31, arg),
            _ => {}
        }
    }

    /// `0x1750`: command `31`–`3F` sends a control change on the controller the song's
    /// `MMDMIDICmd3x` gives it, with the argument as the value — nothing for a controller past
    /// `0x7F` or an argument with bit 7 set, and controller 0 when the song has no setting.
    ///
    /// The overlay also has RPN, NRPN and 14-bit-LSB kinds, but OctaMEDPlayer loads only the
    /// numbers and leaves every kind at zero: the original, captured, sends a kind-1 controller
    /// 7 as 7 and a kind-2 RPN not at all (docs/src/re/28-midi-cmd3x.md). This follows the
    /// capture.
    fn midi_cmd3x(&mut self, ch: u8, index: u8, arg: u8) {
        let number = self
            .module
            .midi_cmd3x
            .get(index as usize)
            .map_or(0, |(_, number)| *number);
        if number <= 0x7F && arg & 0x80 == 0 {
            self.send_midi(&[0xB0 | ch, number as u8, arg]);
        }
    }

    fn tick_command(&mut self, track: usize, note: Note) {
        let arg = note.data;
        let (high, low) = (arg >> 4, arg & 0x0F);
        // §5.1: bit 5 of the song flags suppresses sliding on tick 0.
        let sliding = self.tick != 0 || self.module.song.flags & 0x20 == 0;
        let tick0 = self.tick == 0;
        // Neither player limits a fine slide; the mixing player limits none, bar its word.
        let (floor, fine_floor) = if self.is_mixing() {
            (MIX_MIN_PERIOD, MIX_MIN_PERIOD)
        } else {
            (MIN_PERIOD, 0)
        };

        match note.command {
            0x00 if arg != 0 => {
                let semitones = match self.tick % 3 {
                    0 => high,
                    1 => low,
                    _ => 0,
                };
                let (note, finetune) = (self.channels[track].note, self.channels[track].finetune);
                let (base, _) = self.pitch(note as i16, finetune);
                let (up, _) = self.pitch(note as i16 + semitones as i16, finetune);
                self.channels[track].pitch_offset = base as i16 - up as i16;
            }
            0x01 if sliding => self.channels[track].slide_period(-(arg as i16), floor),
            0x02 if sliding => self.channels[track].slide_period(arg as i16, 0),
            0x03 if sliding => self.portamento(track),
            0x05 if sliding => {
                self.volume_slide(track, arg);
                self.portamento(track);
            }
            0x06 if sliding => {
                self.volume_slide(track, arg);
                self.vibrato(track, arg, 6, tick0);
            }
            0x07 => self.tremolo(track, arg, tick0),
            0x0A | 0x0D if sliding => self.volume_slide(track, arg),
            // §5.7: only these arguments do anything on a tick.
            0x0F => {
                let fire = match arg {
                    0xF1 | 0xF2 => self.tick == 3,
                    0xF3 => self.tick != 0 && self.tick.is_multiple_of(2),
                    0xF4 => self.tick == self.ticks_per_line / 3,
                    0xF5 => self.tick == 2 * (self.ticks_per_line / 3),
                    _ => false,
                };
                if fire {
                    self.retrigger(track, note);
                }
            }
            // §5.2: the fine slides have no limit, deliberately.
            0x11 if tick0 => self.channels[track].slide_period(-(arg as i16), fine_floor),
            0x12 if tick0 => self.channels[track].slide_period(arg as i16, 0),
            0x13 if self.tick < 3 => self.channels[track].pitch_offset = -(arg as i16),
            0x14 => self.vibrato(track, arg, 6, tick0),
            0x18 if self.tick == arg => self.channels[track].volume = 0,
            // Player_mix only: a slide by a fraction of the current pitch rather than a fixed
            // step. It works on a frequency there and on a period here, so the sign is flipped to
            // keep the direction -- see docs/src/re/12-player-mix.md.
            0x21 | 0x22 => {
                let step = ((self.channels[track].period as u32 * arg as u32 * 32) >> 16) as i16;
                let step = if note.command == 0x21 { -step } else { step };
                self.channels[track].slide_period(step, floor);
            }
            // Player_mix only: nudge the play position by whole samples, refusing to leave the
            // sample. The unit is settled by the mixer's inner loop -- see re/14.
            0x20 if tick0 => {
                let channel = &mut self.channels[track];
                let target = channel.pos + (arg as i8 as f64) * 256.0;
                if target >= channel.start as f64 && target < channel.end as f64 {
                    channel.pos = target;
                }
            }
            0x1A if tick0 => self.channels[track].slide_volume(arg as i16),
            0x1B if tick0 => self.channels[track].slide_volume(-(arg as i16)),
            // §5.8 note delay and retrigger.
            0x1F => {
                let fire = if high != 0 {
                    self.tick == high
                } else {
                    low != 0 && self.tick.is_multiple_of(low)
                };
                if fire {
                    self.retrigger(track, note);
                }
            }
            _ => {}
        }
    }

    /// Spec §5.3.
    fn portamento(&mut self, track: usize) {
        let channel = &mut self.channels[track];
        let (target, speed) = (channel.porta_target, channel.porta_speed as i16);
        if target == 0 {
            return;
        }
        let reached = if channel.period > target {
            channel.slide_period(-speed, 0);
            channel.period <= target
        } else {
            channel.slide_period(speed, 0);
            channel.period >= target
        };
        if reached {
            channel.period = target;
            channel.tune = channel.porta_tune;
            channel.porta_target = 0;
        }
    }

    /// Spec §5.6.
    fn volume_slide(&mut self, track: usize, arg: u8) {
        let high = arg >> 4;
        let delta = if high == 0 {
            -(arg as i16)
        } else {
            high as i16
        };
        self.channels[track].slide_volume(delta);
    }

    /// Spec §5.5. `shift` scales the depth; it is what separates `0x04` from `0x14`.
    fn vibrato(&mut self, track: usize, arg: u8, shift: u8, tick0: bool) {
        let channel = &mut self.channels[track];
        if tick0 {
            if arg & 0x0F != 0 {
                channel.vib_depth = arg & 0x0F;
            }
            if arg & 0xF0 != 0 {
                channel.vib_speed = (arg >> 3) & 0x3E;
            }
            channel.vib_shift = shift;
        }
        let index = (channel.vib_pos >> 2) & 0x1F;
        let value = SINE[index as usize] as i32 * channel.vib_depth as i32;
        channel.pitch_offset = -((value >> channel.vib_shift.max(1)) as i16);
        channel.vib_pos = channel.vib_pos.wrapping_add(channel.vib_speed);
    }

    /// Spec §5.5. Produces a finished volume, not an offset.
    fn tremolo(&mut self, track: usize, arg: u8, tick0: bool) {
        let channel = &mut self.channels[track];
        if tick0 {
            if arg & 0x0F != 0 {
                channel.trem_depth = arg & 0x0F;
            }
            if arg & 0xF0 != 0 {
                channel.trem_speed = (arg >> 2) & 0x3E;
            }
        }
        let index = (channel.trem_pos >> 3) & 0x1F;
        let value = (SINE[index as usize] as i32 * channel.trem_depth as i32) >> 7;
        channel.trem_volume = Some((channel.volume as i32 + value).clamp(0, 64) as u8);
        channel.trem_pos = channel.trem_pos.wrapping_add(channel.trem_speed);
    }

    // -- note on ---------------------------------------------------------------------------

    /// The pitch of a line's note on a track, transposed by its instrument and the song.
    fn note_pitch(&self, track: usize, note: Note) -> (u16, f64) {
        let channel = &self.channels[track];
        let instrument = self.instrument(channel.instrument).unwrap_or_default();
        let transposed =
            note.note as i16 + instrument.transpose as i16 + self.module.song.play_transpose as i16;
        self.pitch(transposed, channel.finetune)
    }

    /// Start the line's note again part-way through it, as commands `0x0F` and `0x1F` do. Its hold
    /// then ends that many ticks later (`0x1002`).
    fn retrigger(&mut self, track: usize, note: Note) {
        if note.note != 0 {
            let channel = &mut self.channels[track];
            match &mut channel.hold_left {
                Some(left) => *left += self.tick as u16,
                None => channel.start_hold(),
            }
        }
        self.trigger(track, note);
    }

    /// Start a note with the instrument, volume and finetune the channel already has.
    fn trigger(&mut self, track: usize, note: Note) {
        if note.note == 0 {
            return;
        }
        let slot = self.channels[track].instrument;
        let instrument = self.instrument(slot).unwrap_or_default();
        // An instrument with nothing to play — no sample, no MIDI channel — ignores the note
        // outright: both players return before touching the channel (`Player_std` 0x025C,
        // `Player_midi` 0x0288, each a plain `rts`). Whatever was sounding keeps sounding, and a
        // held MIDI note is not released. Found by the MIDI capture, where the release it would
        // have sent was missing (docs/src/re/25-midi-capture.md).
        let font = self.is_font(slot);
        if self.sample(slot).is_none() && !instrument.is_midi() && !font {
            return;
        }
        let transposed =
            note.note as i16 + instrument.transpose as i16 + self.module.song.play_transpose as i16;

        // Player_midi releases whatever MIDI note the track holds before it looks at what the
        // new note is (`0x02CC`), so a Paula note after a MIDI one ends it too.
        self.midi_release(track);
        if font {
            self.channels[track].playing = false;
            self.font_note_on(track, slot, transposed);
            return;
        }
        if instrument.is_midi() {
            self.channels[track].playing = false;
            self.midi_note_on(track, slot, instrument, transposed);
            return;
        }
        let finetune = self.channels[track].finetune;
        let (period, tune) = self.pitch(transposed, finetune);

        // A synthetic instrument pitches two octaves lower, and a hybrid plays its first
        // waveform as an ordinary one-shot sample while its programs run.
        let hybrid = matches!(self.sample(slot).map(|s| s.raw_type), Some(-2));
        // A multi-octave instrument is one buffer sliced by powers of two, and the octave also
        // picks a different entry in the period table.
        let mixing = self.is_mixing();
        let top = if mixing { MIX_NOTES as i16 } else { 63 };
        let note = transposed.clamp(1, top) as u8;
        let wave = self.wave(slot);
        let total = wave.as_ref().map(Wave::len).unwrap_or(0);
        let (start, len, period) = match self.sample(slot).map(|s| (&s.data, s.raw_type)) {
            // The mixer's note-on (`0x3904`) knows neither: every sample is one octave to it, and a
            // synthetic instrument reads the same table a sampled one does (`0x02DC`).
            Some((SampleData::MultiOctave { .. }, kind)) if !mixing => {
                let (start, len, index) = octave_slice(note, (kind & 0x0F) as u8, total);
                (start, len, period_for(index, finetune))
            }
            Some((SampleData::Synth(_), _)) if !mixing => {
                (0, total, period_for_synth(note.saturating_sub(1), finetune))
            }
            Some((SampleData::Hybrid(d), _)) => {
                // Its attack is waveform 0, played through the ordinary period table.
                match Synth(d).waveform(0) {
                    Some((start, len)) => (start, len, period),
                    None => (0, total, period),
                }
            }
            _ => (0, total, period),
        };

        let (synthetic, volume_speed, wave_speed) = match self.sample(slot).map(|s| &s.data) {
            Some(SampleData::Synth(d) | SampleData::Hybrid(d)) => {
                let synth = Synth(d);
                (
                    true,
                    synth.byte(Synth::VOLUME_SPEED).max(1),
                    synth.byte(Synth::WAVE_SPEED).max(1),
                )
            }
            _ => (false, 1, 1),
        };

        let (loop_start, loop_len, ping_pong) = self.loop_of(slot, &instrument);
        let channel = &mut self.channels[track];
        channel.note = note;
        channel.period = period;
        channel.tune = tune;
        channel.fade = 0;
        channel.fade_next = channel.decay;
        channel.start = start;
        channel.end = (start + len).min(total);
        // Loop bounds are relative to the slice.
        channel.loop_start = start + loop_start;
        channel.loop_len = loop_len;
        channel.ping_pong = ping_pong;
        if channel.loop_start + channel.loop_len > channel.end {
            channel.loop_len = 0;
        }
        // An offset past what there is to play is dropped: past the loop, if there is one.
        let limit = if channel.loop_len != 0 {
            channel.loop_start + channel.loop_len - start
        } else {
            len
        };
        let offset = if channel.sample_offset < limit {
            channel.sample_offset
        } else {
            0
        };
        channel.backwards = mixing && channel.reversed && !synthetic && len > 0;
        channel.pos = if channel.backwards {
            (channel.end - 1).saturating_sub(offset) as f64
        } else {
            (start + offset) as f64
        };
        channel.playing = period != 0 && len > 0;
        channel.porta_target = 0;

        channel.synth = synthetic;
        if synthetic {
            // A hybrid keeps the sample it was just given; a pure synth has nothing until its
            // waveform program picks something.
            channel.playing = hybrid && channel.end > channel.start;
            channel.synth_volume = MAX_VOLUME;
            channel.volume_slide = 0;
            channel.volume_pc = 0;
            channel.volume_wait = 0;
            channel.wave_pc = 0;
            channel.wave_wait = 0;
            channel.volume_count = 1;
            channel.wave_count = 1;
            // Note-on clears 0x32-0x52 of the channel (Player_std 0x0522), the envelope with it.
            channel.envelope = None;
            channel.volume_speed = volume_speed;
            channel.wave_speed = wave_speed;
        }
    }

    fn loop_of(&self, slot: usize, header: &Instrument) -> (usize, usize, bool) {
        let ext = self.module.instrument_ext.get(slot);
        crate::mmd::loop_frames(self.is_mixing(), ext, header)
    }

    /// Run both of a synthetic instrument's programs for one tick.
    fn run_synth(&mut self, track: usize) {
        // Split the borrow: the synth data lives in the module, the state in the channel.
        let Player {
            module, channels, ..
        } = self;
        let slot = channels[track].instrument;
        let Some(SampleData::Synth(ref data) | SampleData::Hybrid(ref data)) = module
            .samples
            .get(slot)
            .and_then(|s| s.as_ref())
            .map(|s| &s.data)
        else {
            return;
        };
        let synth = Synth(data);

        let channel = &mut channels[track];
        if channel.volume_count > 1 {
            channel.volume_count -= 1;
        } else {
            channel.volume_count = channel.volume_speed.max(1);
            // The per-tick volume slide runs before the program does, and the envelope after
            // the slide.
            if channel.volume_slide != 0 {
                let v = channel.synth_volume as i16 + channel.volume_slide as i16;
                channel.synth_volume = v.clamp(0, MAX_VOLUME as i16) as u8;
            }
            Self::step_envelope(channel, &synth);
            Self::step_volume(channel, &synth);
        }

        if channel.wave_count > 1 {
            channel.wave_count -= 1;
        } else {
            channel.wave_count = channel.wave_speed.max(1);
            if let Some((start, len)) = Self::step_wave(channel, &synth) {
                channel.start = start;
                channel.end = start + len;
                channel.loop_start = start;
                channel.loop_len = len;
                channel.pos = start as f64;
                channel.playing = true;
            }
        }

        // Synth volume scales the channel volume, through the same one-tick slot tremolo uses.
        let scaled = (channel.volume as u16 * channel.synth_volume as u16) >> 6;
        channel.trem_volume = Some(scaled.min(MAX_VOLUME as u16) as u8);
    }

    /// `Player_std` `0x0588`: one step of a volume envelope. The waveform's byte, offset by
    /// `0x80` and shifted down two, becomes the volume, so a sample of -128 is silence and 127
    /// is 63. After 128 steps it goes back to where it restarts, which for a one-shot envelope is
    /// nowhere: it stops, and the volume stays where it ended.
    fn step_envelope(channel: &mut Channel, synth: &Synth) {
        let Some(at) = channel.envelope else {
            return;
        };
        let byte = synth.0.get(at).copied().unwrap_or(0);
        channel.synth_volume = byte.wrapping_add(0x80) >> 2;
        channel.envelope_step = channel.envelope_step.wrapping_add(1);
        channel.envelope = if channel.envelope_step & 0x80 != 0 {
            channel.envelope_step = 0;
            channel.envelope_restart
        } else {
            Some(at + 1)
        };
    }

    /// The volume program. Returns when it waits, ends, or sets a volume.
    ///
    /// An instruction either advances past its argument and keeps running, or stops for this tick.
    /// The two ways of stopping differ: the "end" instructions step the counter *back* onto
    /// themselves and hold for ever, while the others stop having advanced, and resume next tick.
    fn step_volume(channel: &mut Channel, synth: &Synth) {
        for _ in 0..128 {
            if channel.volume_wait > 0 {
                channel.volume_wait -= 1;
                return;
            }
            channel.volume_pc = channel.volume_pc.wrapping_add(1);
            let index = channel.volume_pc.wrapping_sub(1);
            let op = synth.volume_op(index);
            let arg = synth.volume_op(index.wrapping_add(1));
            if op < 0x80 {
                channel.synth_volume = op.min(MAX_VOLUME);
                return;
            }
            match op & 0x0F {
                0x0 => channel.volume_speed = arg.max(1),
                0x1 => {
                    channel.volume_wait = arg;
                    channel.volume_pc = channel.volume_pc.wrapping_add(1);
                    return;
                }
                0x2 => channel.volume_slide = -(arg as i8),
                0x3 => channel.volume_slide = arg as i8,
                // `0x063A`, `0x0650`: waveform `arg` becomes the volume envelope, played once
                // (4) or looped (5), from its first byte.
                0x4 | 0x5 => {
                    let start = synth.waveform(arg).map(|(start, _)| start);
                    channel.envelope = start;
                    channel.envelope_restart = if op & 0x0F == 0x5 { start } else { None };
                    channel.envelope_step = 0;
                }
                // `0x065C`: stop the envelope. It takes no argument.
                0x6 => {
                    channel.envelope = None;
                    continue;
                }
                // ponytail: 0xA sets the waveform program's wait; consumed so the program keeps
                // running. None of the 94 synthetic instruments to hand uses it.
                0xA => {}
                0xE => {
                    channel.volume_pc = arg;
                    continue;
                }
                // End: step back onto this instruction and hold.
                _ => {
                    channel.volume_pc = channel.volume_pc.wrapping_sub(1);
                    return;
                }
            }
            channel.volume_pc = channel.volume_pc.wrapping_add(1); // skip the argument
        }
    }

    /// The waveform program. Returns the frame range of a waveform when it selects one.
    fn step_wave(channel: &mut Channel, synth: &Synth) -> Option<(usize, usize)> {
        for _ in 0..128 {
            if channel.wave_wait > 0 {
                channel.wave_wait -= 1;
                return None;
            }
            channel.wave_pc = channel.wave_pc.wrapping_add(1);
            let index = channel.wave_pc.wrapping_sub(1);
            let op = synth.wave_op(index);
            let arg = synth.wave_op(index.wrapping_add(1));
            if op < 0x80 {
                return synth.waveform(op);
            }
            match op & 0x0F {
                0x0 => channel.wave_speed = arg.max(1),
                0x1 => {
                    channel.wave_wait = arg;
                    channel.wave_pc = channel.wave_pc.wrapping_add(1);
                    return None;
                }
                // ponytail: 0x2-0x5 and 0x7 drive a pitch modulation and a spare waveform pointer
                // whose consumers are not traced. Consumed so the program keeps running.
                0x2 | 0x3 | 0x4 | 0x5 | 0x7 | 0xA => {}
                0x6 => continue,
                // Stop for this tick, but resume at the next instruction rather than holding.
                0x8 | 0x9 => return None,
                // A loop marker: record the position, then run on to the next waveform.
                0xC => {
                    while synth.wave_op(channel.wave_pc) >= 0x80 {
                        channel.wave_pc = channel.wave_pc.wrapping_add(1);
                    }
                    continue;
                }
                0xD => continue,
                0xE => {
                    channel.wave_pc = arg;
                    continue;
                }
                // End: step back onto this instruction and hold.
                _ => {
                    channel.wave_pc = channel.wave_pc.wrapping_sub(1);
                    return None;
                }
            }
            channel.wave_pc = channel.wave_pc.wrapping_add(1); // skip the argument
        }
        None
    }

    // -- rendering -------------------------------------------------------------------------

    /// Advance one tick of the sequencer.
    fn do_tick(&mut self) {
        if self.stopped {
            // Only the live voices are left, and their synth programs still run.
            for track in self.song_tracks..self.channels.len() {
                if self.channels[track].synth {
                    self.run_synth(track);
                }
            }
            self.commit();
            return;
        }
        if self.tick == 0 {
            self.line_events = self.block().map_or((0, 0..0, 0), |block| {
                let range = block.events_of(self.line);
                (self.order[self.position] as usize, range, 0)
            });
            self.start_line();
        }
        let tracks = self
            .block()
            .map(|b| b.tracks as usize)
            .unwrap_or(0)
            .min(self.song_tracks);
        for track in 0..tracks {
            self.run_hold(track);
        }
        for (page, track) in (0..self.pages()).flat_map(|p| (0..tracks).map(move |t| (p, t))) {
            // A deferred note is not triggered here: only 0x0F and 0x1F fire it, on their tick.
            if let Some(note) = self.cell(track, page) {
                // `0x0FBE`: a track holding a MIDI note takes the MIDI pass instead, where the
                // same command numbers mean MIDI messages (docs/src/re/18-midi-pass.md).
                // Player_midi also sends tracks 4 and up there, having no Paula voice for them;
                // this player gives those voices to the mixer instead, so only the held note
                // decides.
                if self.channels[track].midi_held != 0 {
                    self.midi_tick_command(track, note);
                } else {
                    self.tick_command(track, note);
                }
            }
        }
        for track in 0..self.channels.len() {
            if self.channels[track].synth {
                self.run_synth(track);
            }
        }
        self.commit();

        self.heard = (self.tick as u32, (self.ticks_per_line as u32).max(1));
        self.tick += 1;
        if self.tick >= self.ticks_per_line {
            self.tick = 0;
            self.end_of_line();
        }
    }

    /// Apply the one-tick offsets and recompute each channel's step. Spec §5.11.
    fn commit(&mut self) {
        let rate = self.sample_rate;
        let clock = self.clock();
        for channel in &mut self.channels {
            let period = (channel.period as i32 + channel.pitch_offset as i32).max(1);
            channel.step = clock / period as f64 / rate * channel.tuning();
            channel.pitch_offset = 0;
            channel.trem_volume = None;
        }
    }

    /// Fill `out` with interleaved stereo frames. Allocates nothing and never blocks.
    pub fn render(&mut self, out: &mut [f32]) {
        self.render_midi(out, &mut Discard);
    }

    /// As [`Player::render`], and hand the MIDI messages made along the way to `sink`, each
    /// stamped with the output frame it belongs to (see [`crate::midi`]).
    ///
    /// Rendered in pieces of [`FLUSH`] frames so the fixed outboxes are emptied regularly: a long
    /// call delivers everything instead of overflowing one box, and the audio is identical to a
    /// single call because the tick remainder is carried across pieces (see the module's tests).
    pub fn render_midi(&mut self, out: &mut [f32], sink: &mut dyn MidiSink) {
        for piece in out.chunks_mut(FLUSH * 2) {
            self.render_frames(piece);
            self.frames_done += (piece.len() / 2) as u64;
            self.flush(sink);
        }
    }

    /// Hand everything the outboxes hold to `sink` and empty them: rendering does, and a caller can
    /// before it, to have live notes ahead of the song's. A dump's bytes stay in the
    /// module and only its frame and number travel through the box.
    pub fn flush(&mut self, sink: &mut dyn MidiSink) {
        for &(frame, bytes, len) in &self.midi_out.items[..self.midi_out.len] {
            if len == DUMP {
                let index = u16::from_be_bytes([bytes[0], bytes[1]]) as usize;
                if let Some(dump) = self.module.midi_dumps.get(index) {
                    sink.event(frame, &dump.data);
                }
            } else if len == PACKET {
                let [a, b] = [0, 4].map(|at| [0, 1, 2, 3].map(|i| bytes[at + i]));
                let words = [u32::from_be_bytes(a), u32::from_be_bytes(b)];
                sink.packet(frame, &crate::ump::Packet::voice(words));
            } else {
                sink.event(frame, &bytes[..len as usize]);
            }
        }
        self.midi_out.len = 0;
        for &(frame, slot, bytes) in &self.font_out.items[..self.font_out.len] {
            sink.slot_event(frame, slot, &bytes);
        }
        self.font_out.len = 0;
    }

    /// MIDI messages the fixed outboxes dropped before they could be handed to a sink: zero unless
    /// one flush produced more than [`OUTBOX`] of them, which a piece of [`FLUSH`] frames cannot.
    pub fn midi_dropped(&self) -> u64 {
        self.midi_out.dropped + self.midi_queue.dropped + self.font_out.dropped
    }

    fn render_frames(&mut self, out: &mut [f32]) {
        out.fill(0.0);
        // A stopped song keeps ticking and mixing: its own voices were silenced by `stop`, and
        // the live ones may still be playing.
        let mut frame = 0;
        let frames = out.len() / 2;
        while frame < frames {
            if self.frames_left <= 0.0 {
                self.now = self.frames_done + frame as u64;
                self.do_tick();
                self.midi_out.append(&mut self.midi_queue);
                self.frames_left += self.frames_per_tick;
            }
            let mut run = (self.frames_left.ceil() as usize)
                .min(frames - frame)
                .max(1);
            // An event is sent on its own frame, which may be inside a tick: mix up to it.
            while let Some(due) = self.event_due() {
                let wait = due - (self.frames_per_tick - self.frames_left);
                if wait > 0.0 {
                    run = run.min(wait.ceil() as usize);
                    break;
                }
                self.now = self.frames_done + frame as u64;
                self.send_event();
            }
            self.mix(&mut out[frame * 2..(frame + run) * 2]);
            if let Some(echo) = &mut self.echo {
                let shift = self.echo_shift.unwrap_or(self.module.song.mix_echo_depth);
                echo.apply(&mut out[frame * 2..(frame + run) * 2], shift, self.echo_on);
            }
            if self.mix_pan == Some(MixPan::Panned) {
                separate(&mut out[frame * 2..(frame + run) * 2], self.separation);
            }
            self.frames_left -= run as f64;
            frame += run;
        }
    }

    /// The next MIDI 2.0 event of the line, if there is one left.
    fn next_event(&self) -> Option<crate::mmd::Event> {
        let (block, range, sent) = &self.line_events;
        let at = range.start + sent;
        let events = &self.module.blocks.get(*block)?.events;
        range.contains(&at).then(|| events.get(at).copied())?
    }

    /// How many frames into the tick being heard the next event is; `None` if it is not in it.
    fn event_due(&self) -> Option<f64> {
        let event = self.next_event()?;
        let (tick, ticks) = self.heard;
        let at = event.position as f64 * ticks as f64 / 65536.0 - tick as f64;
        (at < 1.0).then_some(at * self.frames_per_tick)
    }

    /// Send the next event to the instrument its track plays (RMED §5.5.4).
    fn send_event(&mut self) {
        let Some(event) = self.next_event() else {
            return;
        };
        self.line_events.2 += 1;
        let track = event.track as usize;
        // A note-on is the cell's note's, which has had it; a program is the instrument's.
        let Some(opcode) = event.opcode().filter(|o| !matches!(o, 0x7 | 0x9 | 0xC)) else {
            return;
        };
        if track >= self.song_tracks || self.is_silenced(track) {
            return;
        }
        let channel = &mut self.channels[track];
        let slot = channel.instrument;
        if opcode == 0x8 {
            let held = std::mem::take(&mut channel.midi_held);
            if held == 0 || held & 0x80 != 0 {
                channel.midi_held = held;
                return;
            }
            let status = 0x80 | channel.midi_channel;
            let attribute = event.words[0] as u8;
            let first = u32::from_be_bytes([0x40, status, held, attribute]);
            self.send_packet([first, event.words[1]]);
            return;
        }
        let note = channel.midi_key.map(|key| (key, channel.midi_channel));
        if !self.is_font(slot) {
            self.place_packet(slot, event.words, note);
        }
    }

    /// The velocity the block's events give the note of a song track's cell on this line, as the
    /// words of a note-on.
    fn given_velocity(&self, track: usize) -> Option<[u32; 2]> {
        let (block, range, _) = &self.line_events;
        let events = self.module.blocks.get(*block)?.events.get(range.clone())?;
        events
            .iter()
            .rfind(|e| e.track as usize == track && track < self.song_tracks && e.is_velocity())
            .map(|e| e.words)
    }

    fn send_packet(&mut self, words: [u32; 2]) {
        self.midi_out.push((self.now, pair(words), PACKET));
    }

    fn mix(&mut self, out: &mut [f32]) {
        for track in 0..self.channels.len() {
            let channel = &self.channels[track];
            if !channel.playing || channel.step == 0.0 {
                continue;
            }
            let slot = channel.instrument;
            let Some(data) = self.wave(slot) else {
                continue;
            };
            let end = channel.end.min(data.len());
            if end <= channel.start {
                continue;
            }
            // The right half of a stereo sample. The mixer plays each half on its own side, and the
            // left alone in mono; the hardware players give each track the half of its side.
            let right = self
                .sample(slot)
                .and_then(|s| s.right.as_ref())
                .map(Wave::of)
                .filter(|right| right.len() >= data.len());
            // In the mixer the first half goes with the first word, which is the right-hand side.
            let (left_wave, right_wave) = match (&right, self.mix_pan) {
                (Some(right), Some(MixPan::Panned)) => (right, &data),
                (Some(right), None) if matches!(track % 4, 1 | 2) => (right, right),
                _ => (&data, &data),
            };

            let level = channel.trem_volume.unwrap_or(channel.volume);
            let level = ((level as u32 * self.volume_scale(track)) >> 8).min(64) as u8;
            let (gain_left, gain_right) = match (self.mix_volume, self.mix_pan) {
                _ if self.is_silenced(track) || level == 0 => (0.0, 0.0),
                (Some(tables), Some(mode)) => {
                    let (right_volume, left) = mode.sides(level, channel.pan);
                    // A 16-bit sample is not scaled through the tables: each side is a shift.
                    if matches!(data, Wave::Sixteen(_)) {
                        // The centre routine shifts by one more rather than halving the volume.
                        if mode == MixPan::Panned && channel.pan == 0 && right.is_none() {
                            let centre = tables.shift16(level, 1);
                            (centre, centre)
                        } else {
                            (tables.shift16(left, 0), tables.shift16(right_volume, 0))
                        }
                    } else {
                        (tables.gain(left), tables.gain(right_volume))
                    }
                }
                // Amiga panning: channels 0 and 3 left, 1 and 2 right, with a little crossfeed.
                _ => {
                    let volume = level as f32 / MAX_VOLUME as f32 * MIX_HEADROOM;
                    match track % 4 {
                        0 | 3 => (volume * 0.75, volume * 0.25),
                        _ => (volume * 0.25, volume * 0.75),
                    }
                }
            };

            // What the voice moves between: its loop, or the sample. A loop that starts at or past
            // the end is no loop: a hybrid instrument's slice can be shorter than the loop its
            // instrument header declares.
            let looped = channel.loop_len != 0 && channel.loop_start < end;
            let (low, high) = if looped {
                let high = (channel.loop_start + channel.loop_len).min(end);
                (channel.loop_start as f64, high as f64)
            } else {
                (channel.start as f64, end as f64)
            };
            let (mut pos, step) = (channel.pos, channel.step);
            let (mut backwards, ping_pong) = (channel.backwards, channel.ping_pong);
            let mut playing = true;

            for pair in out.as_chunks_mut::<2>().0 {
                let past = if backwards { pos < low } else { pos >= high };
                if past {
                    if !looped {
                        playing = false;
                        break;
                    }
                    pos = match (ping_pong, backwards) {
                        (true, false) => 2.0 * high - pos,
                        (true, true) => 2.0 * low - pos,
                        (false, false) => pos - (high - low),
                        (false, true) => pos + (high - low),
                    };
                    backwards ^= ping_pong;
                    // A step longer than the loop lands outside it again.
                    if !(low..high).contains(&pos) {
                        pos = if backwards { high - 1.0 } else { low };
                    }
                }
                let index = pos as usize;
                pair[0] += left_wave.at(index) * gain_left;
                pair[1] += right_wave.at(index) * gain_right;
                if backwards {
                    pos -= step;
                } else {
                    pos += step;
                }
            }
            let channel = &mut self.channels[track];
            channel.pos = pos;
            channel.backwards = backwards;
            channel.playing = playing;
        }
    }
}

#[cfg(test)]
mod alloc_probe {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    thread_local! {
        static WATCHING: Cell<bool> = const { Cell::new(false) };
        static ALLOCS: Cell<usize> = const { Cell::new(0) };
    }

    /// Counts allocations on the thread whose closure is being watched; every other thread and
    /// every other moment passes straight through to the system allocator.
    pub struct Probe;

    unsafe impl GlobalAlloc for Probe {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            WATCHING.with(|watching| {
                if watching.get() {
                    ALLOCS.with(|count| count.set(count.get() + 1));
                }
            });
            unsafe { System.alloc(layout) }
        }

        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            unsafe { System.dealloc(ptr, layout) }
        }

        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            WATCHING.with(|watching| {
                if watching.get() {
                    ALLOCS.with(|count| count.set(count.get() + 1));
                }
            });
            unsafe { System.realloc(ptr, layout, new_size) }
        }
    }

    #[global_allocator]
    static ALLOCATOR: Probe = Probe;

    /// Run `f` and return its result with how many allocations it made on this thread.
    pub fn count<R>(f: impl FnOnce() -> R) -> (R, usize) {
        ALLOCS.with(|count| count.set(0));
        WATCHING.with(|watching| watching.set(true));
        let result = f();
        WATCHING.with(|watching| watching.set(false));
        (result, ALLOCS.with(|count| count.get()))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::mmd::tests::synthetic_mmd0;
    use crate::mmd::InstrumentExt;

    fn player(rate: u32) -> Player {
        Player::new(Module::parse(&synthetic_mmd0()).expect("parse"), rate)
    }

    /// The parsed fixture's notes point at instrument slots that carry no sample. Point line 0 at
    /// slot 1 and give it something long enough to hear.
    fn audible(rate: u32) -> Player {
        let mut module = Module::parse(&synthetic_mmd0()).expect("parse");
        module.blocks[0].notes[0] = Note {
            note: 25,
            instrument: 1,
            command: 0,
            data: 0,
        };
        if let Some(Some(sample)) = module.samples.get_mut(0) {
            if let crate::mmd::SampleData::Pcm8(ref mut data) = sample.data {
                *data = (0..256).map(|i| (i as i8).wrapping_mul(3)).collect();
            }
        }
        Player::new(module, rate)
    }

    /// A silenced track is quiet; silencing another one leaves it playing.
    #[test]
    fn a_silenced_track_is_quiet() {
        let first = |silenced| {
            let mut p = audible(44_100);
            p.set_silenced(silenced);
            let mut out = vec![0.0f32; 1024];
            p.render(&mut out);
            out.iter().any(|s| *s != 0.0)
        };
        assert!(!first(1), "track 0, the only one with a note, silenced");
        assert!(first(0b10), "track 1 silenced: track 0 plays");
        assert!(first(0));
    }

    /// Starting part-way into the order plays from that entry's block.
    #[test]
    fn a_song_starts_where_it_is_asked_to() {
        let mut p = audible(44_100);
        p.order = vec![0, 0, 0];
        p.start_at(2);
        assert_eq!(p.playhead().order, 2);
        p.start_at(7);
        assert_eq!(p.playhead().order, 0, "past the end is the beginning");
    }

    /// A slot played by a SoundFont sends its notes tagged with the slot, keyed so C-3 is 48,
    /// each released by the next, and nothing of it goes into the MIDI stream.
    #[test]
    fn a_soundfont_slot_sends_its_notes_by_slot_and_not_as_midi() {
        #[derive(Default)]
        struct Tap {
            midi: Vec<Vec<u8>>,
            font: Vec<(u8, [u8; 3])>,
        }
        impl MidiSink for Tap {
            fn event(&mut self, _: u64, message: &[u8]) {
                self.midi.push(message.to_vec());
            }
            fn slot_event(&mut self, _: u64, slot: u8, message: &[u8]) {
                self.font.push((slot, message.try_into().unwrap()));
            }
        }
        let mut module = midi_module();
        module.song.instruments[0].midi_channel = 0;
        module.samples[0] = None;
        let mut p = Player::new(module.clone(), 44_100);
        p.set_font_slots(1);
        let mut tap = Tap::default();
        let mut out = vec![0.0f32; 2 * 44_100];
        p.render_midi(&mut out, &mut tap);
        assert!(tap.midi.is_empty(), "no MIDI: {:?}", tap.midi);
        assert_eq!(
            tap.font[..3],
            [
                (0, [0x90, 48, 127]),
                (0, [0x80, 48, 0]),
                (0, [0x90, 51, 127])
            ],
            "C-3 on, off when D#-3 comes, D#-3 on"
        );
        assert!(out.iter().all(|s| *s == 0.0), "and no sample plays");

        // Without the bit the slot is empty, and its notes are ignored, as in the original.
        let mut p = Player::new(module, 44_100);
        let mut tap = Tap::default();
        p.render_midi(&mut out, &mut tap);
        assert!(tap.font.is_empty() && tap.midi.is_empty());

        // Live, key 48 plays key 48.
        let mut p = Player::new(midi_module(), 44_100);
        p.module.song.instruments[0].midi_channel = 0;
        p.set_font_slots(1);
        p.stop();
        p.jam_on(48, 25, 1, 127);
        p.jam_off(48);
        let mut tap = Tap::default();
        p.render_midi(&mut out[..64], &mut tap);
        assert_eq!(tap.font, [(0, [0x90, 48, 127]), (0, [0x80, 48, 0])]);
    }

    /// Playing a block plays that block, round and round, and nothing else.
    #[test]
    fn playing_a_block_loops_it() {
        let mut p = audible(44_100);
        let lines = p.module.blocks[0].lines as usize;
        p.play_block(0);
        let mut out = vec![0.0f32; 2 * 1024];
        for _ in 0..lines * 8 {
            p.render(&mut out);
        }
        assert!(!p.is_stopped());
        assert_eq!(p.playhead().block, Some(0));
    }

    /// A module whose two blocks sound differently: block 0 has its note on line 0 and sets the
    /// tempo on its last line; block 1 the note a fourth higher and no tempo command.
    fn two_blocks() -> Module {
        let mut module = Module::parse(&synthetic_mmd0()).expect("parse");
        module.blocks[0].notes[0] = Note {
            note: 25,
            instrument: 1,
            command: 0,
            data: 0,
        };
        if let Some(Some(sample)) = module.samples.get_mut(0) {
            if let crate::mmd::SampleData::Pcm8(ref mut data) = sample.data {
                *data = (0..256).map(|i| (i as i8).wrapping_mul(3)).collect();
            }
        }
        let mut second = module.blocks[0].clone();
        second.name = "second".into();
        second.notes[0].note = 37;
        second.notes[3] = Note::default();
        module.blocks.push(second);
        module
    }

    /// Render `p` one frame at a time until its playhead is on `block`, and a little past it.
    fn render_until_block(p: &mut Player, block: u16) -> Vec<f32> {
        let mut out = Vec::new();
        let mut frames = 0;
        while p.playhead().block != Some(block) {
            assert!(frames < 1_000_000, "never reached block {block}");
            let at = out.len();
            out.resize(at + 2, 0.0);
            p.render(&mut out[at..]);
            frames += 1;
        }
        let at = out.len();
        out.resize(at + 2 * 4096, 0.0);
        p.render(&mut out[at..]);
        out
    }

    /// A block asked for next plays when the one before it ends, on the exact sample, with the
    /// tempo the first one set carried over: the samples are a song whose order is those blocks.
    #[test]
    fn the_next_block_plays_when_the_current_one_ends() {
        let mut pads = Player::new(two_blocks(), 44_100);
        pads.play_block(0);
        pads.next_block(1);
        let heard = render_until_block(&mut pads, 1);
        assert_eq!(pads.playhead().block, Some(1));

        let mut song = Player::new(two_blocks(), 44_100);
        song.order = vec![0, 1];
        let mut expected = vec![0.0f32; heard.len()];
        song.render(&mut expected);
        assert_eq!(heard, expected, "A then B must sound as the order A, B");

        let mut looped = Player::new(two_blocks(), 44_100);
        looped.play_block(0);
        let mut without = vec![0.0f32; heard.len()];
        looped.render(&mut without);
        assert_ne!(
            heard, without,
            "the switch must be heard, or the test is blind"
        );
    }

    /// The last pad pressed before the block ends is the one that plays; pressing the pad of the
    /// block already playing and then another moves to the other.
    #[test]
    fn the_last_block_pressed_before_the_end_wins() {
        let mut p = Player::new(two_blocks(), 44_100);
        p.play_block(0);
        p.next_block(0);
        p.next_block(1);
        let mut out = vec![0.0f32; 2 * 65_536];
        p.render(&mut out);
        assert_eq!(p.playhead().block, Some(1));
    }

    /// A block asked for is ignored while the song plays its own order.
    #[test]
    fn a_next_block_is_ignored_while_a_song_order_plays() {
        let mut p = Player::new(two_blocks(), 44_100);
        p.order = vec![0];
        p.set_looping(true);
        p.next_block(1);
        let mut out = vec![0.0f32; 2 * 65_536];
        p.render(&mut out);
        assert!(!p.is_stopped());
        assert_eq!(p.playhead().block, Some(0));
    }

    /// Adjusting the BPM changes the tick rate: in BPM mode directly, and in the older CIA mode
    /// through the divisor, so doubling the BPM halves the frames a tick takes.
    #[test]
    fn set_bpm_changes_the_tick_rate() {
        let mut p = Player::new(
            Module::new_song().expect("the new-song template parses"),
            44_100,
        );
        let slow = p.frames_per_tick;
        p.set_bpm(250);
        assert!((p.frames_per_tick - slow / 2.0).abs() < 1e-6, "BPM mode");
        let mut old = Player::new(Module::parse(&synthetic_mmd0()).expect("parse"), 44_100);
        let before = old.frames_per_tick;
        old.set_bpm(250);
        let ratio = before / old.frames_per_tick;
        assert!(
            (ratio - 250.0 / f64::from(bpm(&Module::parse(&synthetic_mmd0()).unwrap()))).abs()
                < 0.05,
            "{ratio}"
        );
    }

    /// The starting tempo of a song in beats per minute: the header's number in BPM mode, and
    /// derived from the CIA latch in the older modes.
    #[test]
    fn bpm_reads_the_headers_tempo() {
        let song = Module::new_song().expect("the new-song template parses");
        assert_eq!(bpm(&song), 125.0);
        let old = Module::parse(&synthetic_mmd0()).expect("parse");
        let old_bpm = bpm(&old);
        assert!((124.0..=125.0).contains(&old_bpm), "{old_bpm}");
    }

    /// A block played from the live trigger keeps its order to that one block: a tap that does
    /// not loop stops at the end of the block and never runs into the song's sequence.
    #[test]
    fn play_block_from_drops_the_song_order_and_stops_at_the_block_end() {
        let mut p = audible(44_100);
        p.order = vec![0, 0, 0];
        p.play_block_from(0, 0, false);
        assert_eq!(
            p.order,
            [0],
            "the song's order is not kept for a block loop"
        );
        let mut out = vec![0.0f32; 2 * 44_100];
        p.render(&mut out);
        assert!(p.is_stopped(), "a tap plays its block once and stops");
    }

    /// A block queued from the second module is swapped in at the block end, looping when asked,
    /// and nothing on the way allocates.
    #[test]
    fn a_second_module_plays_a_queued_block() {
        let a = two_blocks();
        let b = two_blocks();
        let mut p = Player::new(a, 44_100);
        p.set_second_module(b);
        p.play_block_from(0, 0, false);
        assert_eq!(p.source(), 0);
        let mut out = vec![0.0f32; 2];
        let (_, allocations) = alloc_probe::count(|| {
            p.queue_block_from(1, 0, true);
            let mut frames = 0;
            while p.source() == 0 {
                assert!(frames < 200_000, "never switched to the second module");
                p.render(&mut out);
                frames += 1;
            }
        });
        assert_eq!(allocations, 0, "the switch allocated {allocations} times");
        assert_eq!(p.source(), 1);
        assert_eq!(p.playhead().block, Some(0));
        assert!(p.block_looping());
        assert!(!p.is_stopped());
    }

    /// Asking for a block and moving to it allocate nothing: the request is one field and the
    /// move replaces the single order entry in place.
    #[test]
    fn a_block_switch_allocates_nothing() {
        let mut p = Player::new(two_blocks(), 44_100);
        p.play_block(0);
        let mut warm = vec![0.0f32; 2 * 64];
        p.render(&mut warm);
        let mut out = vec![0.0f32; 2 * 88_200];
        let (_, allocations) = alloc_probe::count(|| {
            p.next_block(1);
            p.render(&mut out);
        });
        assert_eq!(allocations, 0, "the switch allocated {allocations} times");
        assert_eq!(p.playhead().block, Some(1));
    }

    #[test]
    fn renders_audio() {
        let mut p = audible(44_100);
        let mut out = vec![0.0f32; 4096];
        p.render(&mut out);
        assert!(out.iter().any(|s| *s != 0.0), "rendered pure silence");
    }

    /// The buffer size belongs to the audio callback, not to us: a tick that straddles a buffer
    /// boundary must be carried, so the same audio comes out whatever the chunking.
    /// The core's render path allocates nothing: the audio callback's promise, checked rather than
    /// only stated. A counting allocator watches this thread only.
    #[test]
    fn a_render_allocates_nothing() {
        let mut player = audible(44_100);
        player.set_looping(true);
        let mut out = vec![0.0f32; 2 * 4096];
        // Warm up once so any lazily built state (echo buffers, tables) is made outside the count.
        player.render(&mut out);
        let (_, allocations) = alloc_probe::count(|| player.render(&mut out));
        assert_eq!(allocations, 0, "render allocated {allocations} times");
    }

    #[test]
    fn buffer_size_does_not_change_the_output() {
        let frames = 8192;
        let mut whole = vec![0.0f32; frames * 2];
        audible(44_100).render(&mut whole);

        for chunk in [1, 7, 64, 333] {
            let mut piecewise = vec![0.0f32; frames * 2];
            let mut p = audible(44_100);
            for part in piecewise.chunks_mut(chunk * 2) {
                p.render(part);
            }
            assert_eq!(
                whole, piecewise,
                "output changed with a buffer of {chunk} frames"
            );
        }
    }

    #[test]
    fn ticks_per_line_of_zero_means_thirty_two() {
        let mut p = player(44_100);
        p.line_command(
            0,
            Note {
                command: 0x09,
                data: 0x00,
                ..Note::default()
            },
        );
        assert_eq!(p.ticks_per_line, 32);
        p.line_command(
            0,
            Note {
                command: 0x09,
                data: 0x25,
                ..Note::default()
            },
        );
        assert_eq!(p.ticks_per_line, 5, "the argument is masked to five bits");
    }

    /// Spec §7.2: a volume above 0x40 is discarded, not clamped.
    #[test]
    fn out_of_range_volume_is_discarded() {
        let mut p = player(44_100);
        p.channels[0].volume = 20;
        p.line_command(
            0,
            Note {
                command: 0x0C,
                data: 0x77,
                ..Note::default()
            },
        );
        assert_eq!(p.channels[0].volume, 20, "0x77 is 77 decimal, out of range");
        p.line_command(
            0,
            Note {
                command: 0x0C,
                data: 0x40,
                ..Note::default()
            },
        );
        assert_eq!(p.channels[0].volume, 40, "0x40 is 40 decimal, in range");
    }

    /// Spec §5.9: the note cut compares for equality.
    #[test]
    fn note_cut_fires_only_on_its_own_tick() {
        let mut p = player(44_100);
        p.channels[0].volume = 64;
        let cut = Note {
            command: 0x18,
            data: 3,
            ..Note::default()
        };
        for tick in [0, 1, 2] {
            p.tick = tick;
            p.tick_command(0, cut);
            assert_eq!(p.channels[0].volume, 64);
        }
        p.tick = 3;
        p.tick_command(0, cut);
        assert_eq!(p.channels[0].volume, 0);
    }

    /// The original carries a multiplier table alongside the shift table; every one of its 36
    /// entries is `(1 << shift) - 1`, which is why this implementation computes it. If that ever
    /// stops holding, the reading in RE log 08 is wrong.
    #[test]
    fn octave_slices_tile_the_sample() {
        const MULT: [u32; 36] = [
            15, 7, 3, 1, 1, 0, 3, 3, 1, 1, 0, 0, 1, 1, 0, 0, 0, 0, 7, 7, 3, 3, 1, 0, 31, 15, 7, 3,
            1, 0, 63, 31, 15, 7, 3, 1,
        ];
        for (index, shift) in OCTAVE_SHIFT.iter().enumerate() {
            assert_eq!(MULT[index], (1 << shift) - 1, "entry {index}");
        }
    }

    /// Each octave must land inside the sample, and the highest octave first: the shortest slice
    /// sits at offset zero.
    #[test]
    fn octave_slices_stay_inside_the_sample() {
        let total = 62_000;
        for kind in 1..=6u8 {
            let mut previous = usize::MAX;
            for octave in 0..6u8 {
                let (start, len, _) = octave_slice(octave * 12 + 1, kind, total);
                assert!(
                    start + len <= total,
                    "kind {kind} octave {octave} runs past the end"
                );
                assert!(
                    len <= previous,
                    "kind {kind}: octave {octave} is longer than the one above"
                );
                previous = len;
            }
        }
    }

    #[test]
    fn sample_width_does_not_change_level() {
        let eight = [i8::MAX, 0, i8::MIN, 0];
        let sixteen = [i16::MAX, 0, i16::MIN, 0];
        // Full scale reads the same either way, so switching width does not change loudness.
        for index in 0..4 {
            let (a, b) = (
                Wave::Eight(&eight).at(index),
                Wave::Sixteen(&sixteen).at(index),
            );
            assert!((a - b).abs() < 0.01, "frame {index}: {a} vs {b}");
        }
    }

    /// The volume program of the one real synthetic instrument to hand is `40 F2 02 FF`:
    /// set volume 64, slide down by 2 a tick, end. Decoded with the command table from RE log 10.
    #[test]
    fn synth_volume_program_decays() {
        let mut body = vec![0u8; 0x110];
        body[Synth::VOLUME_TABLE - 6..][..4].copy_from_slice(&[0x40, 0xF2, 0x02, 0xFF]);
        let synth = Synth(&body);

        let mut channel = Channel {
            volume_speed: 1,
            volume_count: 1,
            ..Channel::default()
        };
        let mut seen = vec![];
        for _ in 0..6 {
            if channel.volume_slide != 0 {
                let v = channel.synth_volume as i16 + channel.volume_slide as i16;
                channel.synth_volume = v.clamp(0, MAX_VOLUME as i16) as u8;
            }
            Player::step_volume(&mut channel, &synth);
            seen.push(channel.synth_volume);
        }
        // Volume, then the slide is armed, then it decays two a tick and the program holds.
        assert_eq!(seen, vec![64, 64, 62, 60, 58, 56], "got {seen:?}");
    }

    /// An impulse through a 10 ms echo at depth 1 comes back after 441 frames at half, and
    /// again at a quarter: a feedback delay.
    #[test]
    fn the_echo_repeats_an_impulse_halving_each_time() {
        let song = crate::mmd::Song {
            flags2: 0x80,
            mix_channels: 4,
            mix_echo_type: 1,
            mix_echo_len: 10,
            ..Default::default()
        };
        let mut echo = Echo::of(&song, 44_100.0).expect("echo on");
        let mut out = vec![0.0f32; 2 * 1000];
        out[0] = 1.0;
        out[1] = 0.5;
        echo.apply(&mut out, 1, true);
        assert_eq!((out[882], out[883]), (0.5, 0.25), "one delay later, half");
        assert_eq!((out[1764], out[1765]), (0.25, 0.125), "two, a quarter");
        assert_eq!(out[2..882].iter().filter(|s| **s != 0.0).count(), 0);
    }

    /// Switched off, the echo is not heard, and switched on again it repeats what was played
    /// meanwhile.
    #[test]
    fn an_echo_switched_off_leaves_the_mix_dry() {
        let song = crate::mmd::Song {
            flags2: 0x80,
            mix_channels: 4,
            mix_echo_type: 1,
            mix_echo_len: 10,
            ..Default::default()
        };
        let mut echo = Echo::of(&song, 44_100.0).unwrap();
        let mut out = vec![0.0f32; 2 * 600];
        out[0] = 1.0;
        let dry = out.clone();
        echo.apply(&mut out, 1, false);
        assert_eq!(out, dry);
        let mut next = vec![0.0f32; 2 * 600];
        echo.apply(&mut next, 1, true);
        assert_eq!(next[2 * (882 - 600)], 0.25, "the second repeat");
    }

    #[test]
    fn a_cross_echo_swaps_the_sides() {
        let song = crate::mmd::Song {
            flags2: 0x80,
            mix_channels: 4,
            mix_echo_type: 2,
            mix_echo_len: 10,
            ..Default::default()
        };
        let mut echo = Echo::of(&song, 44_100.0).unwrap();
        let mut out = vec![0.0f32; 2 * 1000];
        out[0] = 1.0;
        echo.apply(&mut out, 1, true);
        assert_eq!(
            (out[882], out[883]),
            (0.0, 0.5),
            "the left repeats on the right"
        );
        assert_eq!((out[1764], out[1765]), (0.25, 0.0), "and back");
    }

    #[test]
    fn no_echo_outside_mixing_mode_or_when_off() {
        let on = crate::mmd::Song {
            flags2: 0x80,
            mix_channels: 4,
            mix_echo_type: 1,
            mix_echo_len: 10,
            ..Default::default()
        };
        assert!(Echo::of(&on, 44_100.0).is_some());
        assert!(Echo::of(
            &crate::mmd::Song {
                flags2: 0,
                ..on.clone()
            },
            44_100.0
        )
        .is_none());
        assert!(Echo::of(
            &crate::mmd::Song {
                mix_echo_type: 0,
                ..on.clone()
            },
            44_100.0
        )
        .is_none());
        assert!(Echo::of(
            &crate::mmd::Song {
                mix_echo_len: 0,
                ..on
            },
            44_100.0
        )
        .is_none());
    }

    /// A synthetic instrument whose volume program is `program`, with one waveform of 128 bytes
    /// counting 0, 1, 2 … as signed bytes from -128.
    fn envelope_body(program: &[u8]) -> Vec<u8> {
        let mut body = vec![0u8; 0x300];
        body[Synth::VOLUME_TABLE - 6..][..program.len()].copy_from_slice(program);
        body[Synth::WAVE_COUNT - 6..][..2].copy_from_slice(&1u16.to_be_bytes());
        body[Synth::WAVE_POINTERS - 6..][..4].copy_from_slice(&0x120u32.to_be_bytes());
        body[0x120 - 6..][..2].copy_from_slice(&64u16.to_be_bytes());
        for i in 0..128 {
            body[0x120 - 6 + 2 + i] = (i as u8).wrapping_add(0x80); // -128, -127, …
        }
        body
    }

    fn run_envelope(body: &[u8], ticks: usize) -> Vec<u8> {
        let synth = Synth(body);
        let mut channel = Channel {
            volume_speed: 1,
            volume_count: 1,
            ..Channel::default()
        };
        (0..ticks)
            .map(|_| {
                Player::step_envelope(&mut channel, &synth);
                Player::step_volume(&mut channel, &synth);
                channel.synth_volume
            })
            .collect()
    }

    /// `84 00`: waveform 0 as a one-shot envelope. Its bytes climb from -128, so the volume
    /// climbs from 0 by a step every four ticks, and after 128 steps it stops where it got to.
    #[test]
    fn a_one_shot_envelope_plays_the_waveform_as_volume_then_holds() {
        let seen = run_envelope(&envelope_body(&[0x84, 0x00, 0xFF]), 140);
        assert_eq!(seen[1..9], [0, 0, 0, 0, 1, 1, 1, 1], "the first steps");
        assert_eq!(
            seen[128], 31,
            "the last byte, 127 - 128, is (-1 + 128) >> 2"
        );
        assert!(seen[129..].iter().all(|v| *v == 31), "then it holds");
    }

    /// `85 00` loops the envelope, and `86` stops it.
    #[test]
    fn a_looped_envelope_starts_again_and_86_stops_it() {
        let looped = run_envelope(&envelope_body(&[0x85, 0x00, 0xFF]), 140);
        assert_eq!(looped[129], 0, "back to the first byte after 128 steps");
        // Set, then wait eight ticks, then stop: the volume stays where the envelope left it.
        let stopped = run_envelope(&envelope_body(&[0x85, 0x00, 0xF1, 0x08, 0xF6, 0xFF]), 20);
        assert!(
            stopped[12..].iter().all(|v| *v == stopped[11]),
            "{stopped:?}"
        );
    }

    /// A waveform is a length word followed by that many words of data, at an offset counted from
    /// the start of the instrument structure -- six bytes before this slice begins.
    #[test]
    fn synth_waveform_resolves_from_a_structure_offset() {
        let mut body = vec![0u8; 0x200];
        body[Synth::WAVE_COUNT - 6..][..2].copy_from_slice(&1u16.to_be_bytes());
        body[Synth::WAVE_POINTERS - 6..][..4].copy_from_slice(&0x11Au32.to_be_bytes());
        body[0x11A - 6..][..2].copy_from_slice(&4u16.to_be_bytes()); // 4 words = 8 bytes
        let synth = Synth(&body);

        assert_eq!(synth.waveform(0), Some((0x11A - 6 + 2, 8)));
        assert_eq!(synth.waveform(1), None, "there is only one waveform");
    }

    /// The tables are the classic Amiga ones, and the pointer array is centred on finetune 0.
    #[test]
    fn period_table_matches_the_original() {
        // Index 0 is C-1, and the finetunes are ProTracker's to the number.
        assert_eq!(period_for(0, 0), 856);
        assert_eq!(period_for(0, 1), 850);
        assert_eq!(period_for(0, 7), 814);
        assert_eq!(period_for(0, -1), 862);
        assert_eq!(period_for(0, -8), 907);
        assert_eq!(period_for(12, 0), 428, "an octave up halves the period");
        assert_eq!(
            period_for(64, 0),
            0,
            "out of range is silence, not a wrapped index"
        );

        // Indices are into the whole block now, so the origin has to be added.
        let centre = &PERIODS[8];
        assert_eq!(centre[PERIOD_ORIGIN], 856, "the origin is C-1");
        assert_eq!(
            centre[PERIOD_ORIGIN + 24..][..12],
            centre[PERIOD_ORIGIN + 36..][..12],
            "the top octave repeats"
        );
        // Two octaves sit below the origin, for synthetic instruments to reach.
        assert_eq!(period_for_synth(0, 0), 3424, "two octaves below C-1");
        assert_eq!(period_for_synth(PERIOD_ORIGIN as u8, 0), period_for(0, 0));
        // Finetune detunes monotonically across the whole range.
        for ft in -8..7i8 {
            assert!(
                period_for(0, ft) > period_for(0, ft + 1),
                "finetune {ft} is not monotonic"
            );
        }
    }

    /// Panning runs -16 to +16 and is centred when a module carries none.
    #[test]
    fn pan_positions_the_channel() {
        let mut p = player(44_100);
        assert_eq!(p.channels[0].pan, 0, "MMD0 has no per-track pans");

        p.line_command(
            0,
            Note {
                command: 0x2E,
                data: 0xF0,
                ..Note::default()
            },
        );
        assert_eq!(p.channels[0].pan, -16, "0xF0 is -16, hard left");
        p.line_command(
            0,
            Note {
                command: 0x2E,
                data: 0x10,
                ..Note::default()
            },
        );
        assert_eq!(p.channels[0].pan, 16);
        p.line_command(
            0,
            Note {
                command: 0x2E,
                data: 0x40,
                ..Note::default()
            },
        );
        assert_eq!(
            p.channels[0].pan, 16,
            "out of range is ignored, not clamped"
        );
    }

    /// The waveform program of the real instrument is `00 F2 7F FF`: select waveform 0, then an
    /// instruction with an argument, then end. The argument must be stepped over rather than
    /// read as a second waveform number, and the end must hold instead of running on into the
    /// zeros that follow.
    #[test]
    fn synth_waveform_program_selects_once_then_holds() {
        let mut body = vec![0u8; 0x200];
        body[Synth::WAVE_COUNT - 6..][..2].copy_from_slice(&1u16.to_be_bytes());
        body[Synth::WAVE_POINTERS - 6..][..4].copy_from_slice(&0x11Au32.to_be_bytes());
        body[0x11A - 6..][..2].copy_from_slice(&4u16.to_be_bytes());
        body[Synth::WAVE_TABLE - 6..][..4].copy_from_slice(&[0x00, 0xF2, 0x7F, 0xFF]);
        let synth = Synth(&body);

        let mut channel = Channel {
            wave_speed: 1,
            wave_count: 1,
            ..Channel::default()
        };
        assert_eq!(
            Player::step_wave(&mut channel, &synth),
            Some((0x11A - 6 + 2, 8))
        );
        for tick in 0..8 {
            assert_eq!(
                Player::step_wave(&mut channel, &synth),
                None,
                "tick {tick} reselected"
            );
        }
    }

    /// A proportional slide moves by a fraction of the current pitch, so the same argument moves
    /// a low note further than a high one -- and up must raise the pitch even though this core
    /// stores periods, where up means a smaller number.
    #[test]
    fn proportional_slide_scales_with_pitch() {
        let mut p = player(44_100);
        let up = Note {
            command: 0x21,
            data: 0x40,
            ..Note::default()
        };

        p.channels[0].period = 856;
        p.tick_command(0, up);
        let low = 856 - p.channels[0].period as i32;

        p.channels[0].period = 428;
        p.tick_command(0, up);
        let high = 428 - p.channels[0].period as i32;

        assert!(
            low > 0 && high > 0,
            "0x21 must raise the pitch: {low}, {high}"
        );
        assert!(low > high, "a low note must move further: {low} vs {high}");

        p.channels[0].period = 856;
        p.tick_command(
            0,
            Note {
                command: 0x22,
                data: 0x40,
                ..Note::default()
            },
        );
        assert!(p.channels[0].period > 856, "0x22 must lower the pitch");
    }

    /// 0x2F carries two unrelated settings in one command, each with its own accepted range.
    #[test]
    fn mixer_settings_decode_and_reject() {
        let mut p = player(44_100);
        assert_eq!(p.echo_shift(), None);

        // 0xEx: the shift is 7 - low, accepted only in 1..=6.
        p.line_command(
            0,
            Note {
                command: 0x2F,
                data: 0xE1,
                ..Note::default()
            },
        );
        assert_eq!(p.echo_shift(), Some(6), "0xE1 is the quietest echo");
        p.line_command(
            0,
            Note {
                command: 0x2F,
                data: 0xE6,
                ..Note::default()
            },
        );
        assert_eq!(p.echo_shift(), Some(1), "0xE6 is the loudest");
        p.line_command(
            0,
            Note {
                command: 0x2F,
                data: 0xE7,
                ..Note::default()
            },
        );
        assert_eq!(p.echo_shift(), Some(1), "7 - 7 is 0, out of range, ignored");
        p.line_command(
            0,
            Note {
                command: 0x2F,
                data: 0xE0,
                ..Note::default()
            },
        );
        assert_eq!(p.echo_shift(), Some(1), "7 - 0 is 7, out of range, ignored");

        // 0xDx: a signed nibble, accepted only in -4..=4.
        p.line_command(
            0,
            Note {
                command: 0x2F,
                data: 0xD3,
                ..Note::default()
            },
        );
        assert_eq!(p.separation(), 3);
        p.line_command(
            0,
            Note {
                command: 0x2F,
                data: 0xDC,
                ..Note::default()
            },
        );
        assert_eq!(p.separation(), -4, "0xC as a signed nibble is -4");
        p.line_command(
            0,
            Note {
                command: 0x2F,
                data: 0xD5,
                ..Note::default()
            },
        );
        assert_eq!(p.separation(), -4, "+5 is out of range, ignored");

        // Any other high nibble does nothing at all.
        p.line_command(
            0,
            Note {
                command: 0x2F,
                data: 0x40,
                ..Note::default()
            },
        );
        assert_eq!((p.echo_shift(), p.separation()), (Some(1), -4));
    }

    /// A hybrid instrument starts on its first waveform as an ordinary sample, where a pure
    /// synthetic instrument is silent until its waveform program chooses one.
    #[test]
    fn hybrid_starts_on_its_first_waveform() {
        fn synth_body() -> Vec<u8> {
            let mut body = vec![0u8; 0x200];
            body[Synth::WAVE_COUNT - 6..][..2].copy_from_slice(&1u16.to_be_bytes());
            body[Synth::WAVE_POINTERS - 6..][..4].copy_from_slice(&0x11Au32.to_be_bytes());
            body[0x11A - 6..][..2].copy_from_slice(&4u16.to_be_bytes());
            body[Synth::VOLUME_SPEED - 6] = 1;
            body[Synth::WAVE_SPEED - 6] = 1;
            body
        }
        fn play(kind: i16) -> Player {
            let mut module = Module::parse(&synthetic_mmd0()).expect("parse");
            module.samples[0] = Some(crate::mmd::Sample {
                raw_type: kind,
                stereo: false,
                right: None,
                data: if kind == -2 {
                    SampleData::Hybrid(synth_body())
                } else {
                    SampleData::Synth(synth_body())
                },
            });
            module.blocks[0].notes[0] = Note {
                note: 25,
                instrument: 1,
                command: 0,
                data: 0,
            };
            let mut p = Player::new(module, 44_100);
            p.do_tick();
            p
        }

        let hybrid = play(-2);
        assert!(
            hybrid.channels[0].playing,
            "a hybrid plays its attack straight away"
        );
        assert_eq!(hybrid.channels[0].end - hybrid.channels[0].start, 8);

        let synth = play(-1);
        assert!(
            synth.channels[0].synth,
            "the synth programs are armed either way"
        );
        // A synth pitches from the bottom of the block, two octaves below a sample's origin.
        let (note, ft) = (synth.channels[0].note, synth.channels[0].finetune);
        assert_eq!(
            synth.channels[0].period,
            period_for_synth(note - 1, ft),
            "note {note} finetune {ft}: sample period would be {}",
            period_for(note - 1, ft)
        );
        assert!(
            synth.channels[0].period > period_for(note - 1, ft) * 3,
            "two octaves below is four times the period"
        );
    }

    /// Commands 0x30-0x3F are Player_midi's MIDI Control Change set. They arrive in real modules,
    /// they fall inside the six bits the per-line pass decodes, and a player without MIDI output
    /// must leave everything alone rather than land on a neighbouring handler.
    #[test]
    fn midi_commands_are_inert() {
        for command in 0x30..=0x3Fu8 {
            let mut p = audible(44_100);
            p.do_tick();
            let before = (
                p.channels[0].volume,
                p.channels[0].period,
                p.channels[0].pan,
                p.channels[0].instrument,
                p.ticks_per_line,
                p.tempo,
                p.line,
                p.position,
                p.stopped,
            );
            for data in [0x00, 0x40, 0x7F, 0xFF] {
                let note = Note {
                    command,
                    data,
                    ..Note::default()
                };
                p.line_command(0, note);
                p.tick_command(0, note);
            }
            let after = (
                p.channels[0].volume,
                p.channels[0].period,
                p.channels[0].pan,
                p.channels[0].instrument,
                p.ticks_per_line,
                p.tempo,
                p.line,
                p.position,
                p.stopped,
            );
            assert_eq!(
                before, after,
                "command {command:#04x} changed the player state"
            );
        }
    }

    /// The two tempo scales come from divisors in the player's own data hunk, and the familiar
    /// "tempo 33 is about 50 Hz" falls out of the first one.
    #[test]
    fn tempo_matches_the_original_divisors() {
        let mut p = player(44_100);
        p.set_tempo(33);
        let rate = p.sample_rate / p.frames_per_tick;
        assert!(
            (rate - 49.8).abs() < 0.1,
            "tempo 33 should be about 50 Hz, got {rate}"
        );

        // Doubling the tempo doubles the tick rate.
        p.set_tempo(66);
        assert!((p.sample_rate / p.frames_per_tick - 99.6).abs() < 0.2);

        // A ProTracker speed takes its latch from the table and leaves the ticks per line alone.
        let ticks = p.ticks_per_line;
        p.set_tempo(3);
        assert_eq!(p.ticks_per_line, ticks);
        assert!((p.sample_rate / p.frames_per_tick - 709_379.0 / 7250.0).abs() < 0.001);
    }

    /// Block periods recorded from the original under emulation (docs/src/re/29), as real time
    /// on a PAL machine: name, flags2, tempo, ticks per block, milliseconds. The recordings are
    /// good to about 0.2%; the mixer also rounds a tick down to whole samples, up to 0.4%.
    #[test]
    fn block_periods_match_the_recorded_original() {
        for (name, flags2, tempo, ticks, recorded) in [
            ("tempo 3, 4 ticks a line", 0x00, 3, 32.0, 327.2),
            ("tempo 9, 2 ticks a line", 0x00, 9, 8.0, 241.9),
            ("tempo 6", 0x00, 6, 48.0, 981.5),
            ("tempo 33", 0x00, 33, 48.0, 964.2),
            ("BPM 146", 0x23, 146, 48.0, 822.2),
            ("mixing, tempo 1", 0x80, 1, 48.0, 766.3),
            ("mixing, tempo 6", 0x80, 6, 48.0, 766.2),
            ("mixing, tempo 9", 0x80, 9, 12.0, 891.5),
            ("mixing, tempo 33", 0x80, 33, 48.0, 969.1),
            ("mixing, BPM 146", 0xA3, 146, 48.0, 829.3),
        ] {
            let mut module = Module::new_song().expect("the new-song template parses");
            module.song.flags2 = flags2;
            module.song.default_tempo = tempo;
            let p = Player::new(module, 48_000);
            let ms = p.frames_per_tick * ticks / 48.0;
            assert!(
                (ms / recorded - 1.0).abs() < 0.006,
                "{name}: {ms:.1} ms, the original takes {recorded}"
            );
        }
    }

    /// The mixing player has a frequency table of its own: 1046.5 Hz for note 1, doubling every
    /// octave with no wrap, played back slower by the ratio of the two Paula clocks. Recorded from
    /// the original in docs/src/re/29.
    #[test]
    fn mixing_mode_has_its_own_pitch_table() {
        let hertz = |flags2: u8, note: i16| {
            let mut module = Module::new_song().expect("the new-song template parses");
            module.song.flags2 = flags2;
            let mut p = Player::new(module, 48_000);
            let (period, tune) = p.pitch(note, 0);
            p.channels[0].period = period;
            p.channels[0].tune = tune;
            p.commit();
            p.channels[0].step * 48_000.0
        };
        let slow = PAL_CLOCK / NTSC_CLOCK;
        for (note, expected) in [(1, 1046.0), (13, 2090.0), (25, 4179.0), (61, 33432.0)] {
            let got = hertz(0x80, note);
            assert!((got - expected * slow).abs() < 0.01, "note {note}: {got}");
        }
        // The period tables start two octaves up and repeat their third octave.
        assert!((hertz(0, 1) / hertz(0x80, 1) - 4.0).abs() < 0.03);
        assert!((hertz(0, 40) / hertz(0x80, 40) - 2.0).abs() < 0.03);
        assert!((hertz(0, 56) / hertz(0x80, 56) - 1.0).abs() < 0.03);
    }

    /// `0F00` moves to the next entry of the play sequence. It is not `0FFE`, which stops the
    /// song — an earlier version of this player treated them alike, which ended 121 of the 679
    /// corpus modules at their first `0F00`.
    #[test]
    fn command_0f00_advances_instead_of_stopping() {
        let mut module = Module::parse(&synthetic_mmd0()).expect("parse");
        // Two entries in the order, so there is somewhere to advance to.
        module.song.sequences[0].blocks = vec![0, 0];
        module.blocks[0].notes[0] = Note {
            command: 0x0F,
            data: 0x00,
            ..Note::default()
        };
        let mut player = Player::new(module, 44_100);
        // A line of the fixture lasts about 120 ms; one line is all this needs, and a second
        // one would meet the same command again on the next entry.
        let mut buffer = vec![0.0f32; 2 * 44_100 * 13 / 100];
        player.render(&mut buffer);
        assert_eq!(
            player.playhead().order,
            1,
            "it moved on to the second entry"
        );
        assert!(!player.is_stopped(), "and the song did not stop");
    }

    /// A looping player goes round again where a plain one stops, and `0FFE` stops either.
    #[test]
    fn looping_goes_round_again_at_the_end_of_the_song() {
        let module = Module::parse(&synthetic_mmd0()).expect("parse");
        // The fixture is one 2-line block at about 120 ms a line; two seconds is several songs.
        let mut buffer = vec![0.0f32; 2 * 44_100 * 2];

        let mut plain = Player::new(module.clone(), 44_100);
        plain.render(&mut buffer);
        assert!(plain.is_stopped());

        let mut looping = Player::new(module.clone(), 44_100);
        looping.set_looping(true);
        looping.render(&mut buffer);
        assert!(!looping.is_stopped(), "still playing after several passes");
        assert_eq!(
            looping.playhead().order,
            0,
            "one entry, so it is always the first"
        );

        let mut stop = module;
        stop.blocks[0].notes[0] = Note {
            command: 0x0F,
            data: 0xFE,
            ..Note::default()
        };
        let mut asked = Player::new(stop, 44_100);
        asked.set_looping(true);
        asked.render(&mut buffer);
        assert!(
            asked.is_stopped(),
            "0FFE is the song asking to stop, and looping obeys it"
        );
    }

    /// A module whose instrument 1 is a MIDI instrument: channel 3, preset 5, and two notes on
    /// track 0, a line apart.
    pub(crate) fn midi_module() -> Module {
        let mut module = Module::parse(&synthetic_mmd0()).expect("parse");
        module.song.instruments[0].midi_channel = 3;
        module.song.instruments[0].midi_preset = 5;
        module.song.instruments[0].transpose = 0;
        module.song.instruments[0].volume = 64;
        module.song.play_transpose = 0;
        module.song.master_volume = 64;
        module.song.track_volumes = vec![64; 16];
        let tracks = module.blocks[0].tracks as usize;
        module.blocks[0]
            .notes
            .iter_mut()
            .for_each(|n| *n = Note::default());
        module.blocks[0].notes[0] = Note {
            note: 25,
            instrument: 1,
            ..Note::default()
        };
        module.blocks[0].notes[tracks] = Note {
            note: 28,
            instrument: 1,
            ..Note::default()
        };
        module
    }

    /// A live note plays on a stopped player, straight away, and stops when released.
    #[test]
    fn a_live_note_plays_with_the_song_stopped_until_released() {
        let mut p = audible(44_100);
        p.module.song.instruments[0].loop_start = 0;
        p.module.song.instruments[0].loop_len = 128; // the whole sample, looped
        p.stop();
        let mut out = vec![0.0f32; 2 * 4096];
        p.render(&mut out);
        assert!(out.iter().all(|s| *s == 0.0), "stopped means silent");

        p.jam_on(60, 25, 1, 127);
        p.render(&mut out);
        let first = out.iter().position(|s| *s != 0.0).expect("the note sounds") / 2;
        assert!(first < 16, "and at once, not a tick later: frame {first}");
        p.render(&mut out);
        assert!(out.iter().any(|s| *s != 0.0), "a looped note holds");

        p.jam_off(60);
        p.render(&mut out);
        assert!(out.iter().all(|s| *s == 0.0), "released");
    }

    /// A live voice reports its slot and how far into the sample it is, and nothing once released.
    #[test]
    fn a_live_voice_reports_where_it_is_in_its_sample() {
        let mut p = audible(44_100);
        p.module.song.instruments[0].loop_len = 128;
        p.stop();
        assert!(p.jam_positions().all(|v| v.is_none()));
        p.jam_on(60, 25, 1, 127);
        let mut out = vec![0.0f32; 2 * 64];
        p.render(&mut out);
        let (slot, frame) = p
            .jam_positions()
            .flatten()
            .next()
            .expect("one voice sounds");
        assert_eq!(slot, 1);
        assert!(frame > 0, "it has moved on: {frame}");
        p.jam_off(60);
        assert!(p.jam_positions().all(|v| v.is_none()));
    }

    /// The bottom of a keyboard is a sampled instrument's lowest note, not silence.
    #[test]
    fn a_live_note_below_c1_plays_the_lowest_note() {
        let mut p = audible(44_100);
        p.stop();
        let mut out = vec![0.0f32; 2 * 256];
        p.jam_on(12, -11, 1, 127);
        p.render(&mut out);
        assert!(out.iter().any(|s| *s != 0.0));
        assert_eq!(p.channels[p.song_tracks].note, 1);
    }

    /// A live note on a MIDI instrument goes out as a note-on, its velocity made from the
    /// instrument's volume scaled by the key's velocity, and the release as `9n kk 00`.
    #[test]
    fn a_live_note_on_a_midi_instrument_is_sent() {
        let mut p = Player::new(midi_module(), 44_100);
        p.stop();
        let mut recorder = crate::midi::Recorder::default();
        let mut out = vec![0.0f32; 2 * 512];
        p.render_midi(&mut out, &mut recorder);
        recorder.events.clear();

        p.jam_on(60, 37, 1, 64); // middle C: C-4
        p.render_midi(&mut out, &mut recorder);
        p.jam_off(60);
        p.render_midi(&mut out, &mut recorder);
        let sent: Vec<_> = recorder.events.into_iter().map(|(_, m)| m).collect();
        // Volume 64 at velocity 64 is 32; times the full scale of 256, >> 7, less one: 63.
        assert_eq!(
            sent,
            vec![vec![0xC2, 4], vec![0x92, 48, 63], vec![0x92, 48, 0]],
            "middle C sends 48"
        );
    }

    /// The packets a song sends, with their frames; MIDI 1.0 messages as they are, in one word.
    #[derive(Default)]
    struct Sent(Vec<(u64, [u32; 2])>);

    impl MidiSink for Sent {
        fn event(&mut self, frame: u64, m: &[u8]) {
            let at = |i| m.get(i).copied().unwrap_or(0);
            self.0
                .push((frame, [u32::from_be_bytes([0, at(0), at(1), at(2)]), 0]));
        }
        fn packet(&mut self, frame: u64, packet: &crate::ump::Packet) {
            self.0.push((frame, packet.pair()));
        }
    }

    fn event(line: u32, position: u16, words: [u32; 2]) -> crate::mmd::Event {
        crate::mmd::Event {
            line,
            track: 0,
            position,
            words,
        }
    }

    /// A block's MIDI 2.0 events: the cell's velocity in 16 bits under the master volume, a bend of
    /// that note half a line in, a release, a bend in the release, and none that is not allowed.
    #[test]
    fn a_blocks_midi_2_events_play_in_place() {
        let mut module = midi_module();
        module.song.master_volume = 32; // half
        module.blocks[0].events = vec![
            event(0, 0, [0x4090_0000, 0x8000_0000]),
            event(0, 0, [0x40C0_0000, 0x0100_0000]), // a program: not allowed
            event(0, 0x8000, [0x4060_0000, 0x9000_1234]),
            event(0, 0xC000, [0x4080_0000, 0x4321_0000]),
            event(0, 0xE000, [0x4060_0000, 0x7000_0000]),
            event(0, 0xF000, [0x40B0_4A00, 5]),
            event(9999, 0, [0x40B0_4A00, 5]),
        ];
        let mut player = Player::new(module, 48_000);
        let line = (player.frames_per_tick * player.ticks_per_line as f64) as u64;
        let mut render = |piece: usize| {
            let mut sent = Sent::default();
            let mut left = line as usize - 2;
            while left > 0 {
                let run = piece.min(left);
                player.render_midi(&mut vec![0.0; 2 * run], &mut sent);
                left -= run;
            }
            sent.0
        };
        let sent = render(64);
        let words: Vec<_> = sent.iter().map(|(_, w)| *w).collect();
        assert_eq!(
            words,
            [
                [0x00C2_0400, 0],
                [0x4092_1800, 0x4000_0000],
                [0x4062_1800, 0x9000_1234],
                [0x4082_1800, 0x4321_0000],
                [0x4062_1800, 0x7000_0000],
                [0x40B2_4A00, 5],
            ],
            "{words:08X?}"
        );
        for ((frame, _), part) in sent[2..].iter().zip([0.5, 0.75, 0.875, 0.9375]) {
            let due = line as f64 * part;
            assert!((*frame as f64 - due).abs() <= 1.5, "{frame} for {due}");
        }
    }

    /// A muted track's events stay quiet, and so do those on a sampled instrument.
    #[test]
    fn events_need_a_midi_track_that_is_heard() {
        for (muted, midi) in [(1, 3), (0, 0)] {
            let mut module = midi_module();
            module.song.instruments[0].midi_channel = midi;
            module.blocks[0].events = vec![
                event(0, 0, [0x4090_0000, 0x8000_0000]),
                event(0, 0x8000, [0x40B0_4A00, 5]),
            ];
            let mut player = Player::new(module, 48_000);
            player.set_silenced(muted);
            let mut sent = Sent::default();
            player.render_midi(&mut vec![0.0; 2 * 4000], &mut sent);
            assert!(sent.0.is_empty(), "{:08X?}", sent.0);
        }
    }

    /// A MIDI 2.0 keyboard's note goes out with its 16-bit velocity, scaled by the volume, and
    /// what it says of one key goes to the note that key plays.
    #[test]
    fn a_midi_2_keyboards_messages_go_out_whole() {
        #[derive(Default)]
        struct Packets(Vec<[u32; 2]>);
        impl MidiSink for Packets {
            fn event(&mut self, _: u64, _: &[u8]) {}
            fn packet(&mut self, _: u64, packet: &crate::ump::Packet) {
                self.0.push(packet.pair());
            }
        }
        let mut p = Player::new(midi_module(), 44_100);
        p.stop();
        let mut out = vec![0.0f32; 2 * 512];
        p.jam_on_fine(60, 37, 1, 9, 0x1234); // the instrument is at full volume
        p.jam_packet(1, [0x4060_3C00, 0x9000_1234]); // that key's bend
        p.jam_packet(1, [0x4060_3D00, 0x9000_1234]); // a key not down
        p.jam_packet(1, [0x40E0_0000, 0x8000_0001]);
        p.jam_off_fine(60, 0x4321);
        let mut got = Packets::default();
        p.render_midi(&mut out, &mut got);
        assert_eq!(
            got.0,
            [
                [0x4092_3000, 0x1234_0000],
                [0x4062_3000, 0x9000_1234],
                [0x40E2_0000, 0x8000_0001],
                [0x4082_3000, 0x4321_0000],
            ],
            "{:08X?}",
            got.0
        );
    }

    /// The MIDI module with line 1 of track 0 holding only a command, on the note line 0 left
    /// held, and lines 2 and 3 the same.
    fn with_commands(commands: [(u8, u8); 3]) -> Module {
        let mut module = midi_module();
        let tracks = module.blocks[0].tracks as usize;
        module.blocks[0].lines = 4;
        module.blocks[0].notes.resize(tracks * 4, Note::default());
        for (line, (command, data)) in commands.into_iter().enumerate() {
            module.blocks[0].notes[(line + 1) * tracks] = Note {
                command,
                data,
                ..Note::default()
            };
        }
        module
    }

    /// With no `MMDMIDICmd3x` in the module every entry reads as zero: controller 0.
    #[test]
    fn command_3x_without_settings_is_controller_zero() {
        let sent = midi_of(with_commands([(0x31, 0x40), (0x3F, 0x80), (0, 0)]), 1.0);
        assert!(sent.contains(&vec![0xB2, 0x00, 0x40]), "{sent:02X?}");
        assert!(
            !sent.iter().any(|m| m[..] == [0xB2, 0x00, 0x80]),
            "an argument with bit 7 set sends nothing"
        );
    }

    /// What the original sends for the captured module: controller numbers from the song, the
    /// kinds ignored, an RPN's parameter number (past 0x7F) sending nothing.
    #[test]
    fn command_3x_sends_the_songs_controller_and_ignores_the_kind() {
        let mut module = with_commands([(0x31, 0x10), (0x32, 0x11), (0x33, 0x12)]);
        module.midi_cmd3x = vec![(0, 74), (1, 7), (2, 0x0102)];
        let sent: Vec<_> = midi_of(module, 1.0)
            .into_iter()
            .filter(|m| m[0] == 0xB2)
            .collect();
        assert_eq!(sent[..2], [vec![0xB2, 74, 0x10], vec![0xB2, 7, 0x11]]);
        assert!(
            !sent.iter().any(|m| m[2] == 0x12),
            "a number past 0x7F sends nothing: {sent:02X?}"
        );
    }

    #[test]
    fn command_10_sends_a_dump_whole() {
        let mut module = with_commands([(0x10, 1), (0x10, 7), (0, 0)]);
        module.midi_dumps = vec![
            crate::mmd::MidiDump::default(),
            crate::mmd::MidiDump {
                name: "reset".into(),
                data: vec![0xF0, 0x7E, 0x7F, 0x09, 0x01, 0xF7],
            },
        ];
        let sent = midi_of(module, 1.0);
        assert!(sent.contains(&vec![0xF0, 0x7E, 0x7F, 0x09, 0x01, 0xF7]));
        assert_eq!(
            sent.iter().filter(|m| m[0] == 0xF0).count(),
            1,
            "dump 7 does not exist, and sends nothing"
        );
    }

    /// A keyboard's controllers, bends and programs reach the instrument on its own channel, and
    /// a program chosen there is not undone by the instrument's next note.
    #[test]
    fn a_keyboards_messages_go_to_the_instrument_and_a_program_stays() {
        let mut p = Player::new(midi_module(), 44_100);
        p.stop();
        let mut recorder = crate::midi::Recorder::default();
        let mut out = vec![0.0f32; 2 * 512];
        p.render_midi(&mut out, &mut recorder);
        recorder.events.clear();

        p.jam_message(1, [0xB0, 1, 64]); // modulation, sent on channel 1
        p.jam_message(1, [0xE5, 0, 0x50]); // a bend, on channel 6
        p.jam_message(1, [0xC0, 9, 0]); // program 10
        p.jam_on(60, 37, 1, 127);
        p.render_midi(&mut out, &mut recorder);
        let sent: Vec<_> = recorder.events.into_iter().map(|(_, m)| m).collect();
        assert_eq!(
            sent,
            vec![
                vec![0xB2, 1, 64],
                vec![0xE2, 0, 0x50],
                vec![0xC2, 9],
                vec![0x92, 48, 127],
            ],
            "all on the instrument's channel 3, and no program change back to its preset"
        );
    }

    fn midi_of(module: Module, seconds: f32) -> Vec<Vec<u8>> {
        let mut player = Player::new(module, 44_100);
        let mut recorder = crate::midi::Recorder::default();
        let mut buffer = vec![0.0f32; (2.0 * 44_100.0 * seconds) as usize];
        player.render_midi(&mut buffer, &mut recorder);
        recorder.events.into_iter().map(|(_, m)| m).collect()
    }

    /// A long render flushes in pieces so its messages fit the fixed outboxes, and drops none.
    #[test]
    fn a_long_midi_render_flushes_in_pieces_and_drops_nothing() {
        let mut module = midi_module();
        let tracks = module.blocks[0].tracks as usize;
        const LINES: usize = 128;
        module.blocks[0].lines = LINES as u16;
        module.blocks[0].notes = vec![Note::default(); tracks * LINES];
        for line in 0..LINES {
            for track in 0..tracks {
                module.blocks[0].notes[line * tracks + track] = Note {
                    note: 25 + ((line + track) % 12) as u8,
                    instrument: 1,
                    ..Note::default()
                };
            }
        }
        let mut player = Player::new(module, 44_100);
        let mut out = vec![0.0f32; 2 * 44_100 * 12];
        let mut recorder = crate::midi::Recorder::default();
        player.render_midi(&mut out, &mut recorder);
        assert!(
            recorder.events.len() > OUTBOX,
            "more than one flush's worth: {}",
            recorder.events.len()
        );
        assert_eq!(player.midi_dropped(), 0);
    }

    /// Past the fixed capacity an outbox drops and counts rather than growing a heap buffer.
    #[test]
    fn an_outbox_past_its_capacity_counts_what_it_drops() {
        let mut outbox = Outbox::<(u64, [u8; 3], u8)>::new();
        for i in 0..OUTBOX {
            outbox.push((i as u64, [0x90, 60, 1], 3));
        }
        outbox.push((1, [0x90, 60, 0], 3));
        assert_eq!(outbox.len, OUTBOX);
        assert_eq!(outbox.dropped, 1);
        assert_eq!(outbox[OUTBOX - 1].0, (OUTBOX - 1) as u64);
    }

    /// The sequence `Player_midi` sends for two notes on one track (docs/src/re/18-midi-pass.md,
    /// `0x0532`): the program once, the first note, the first note released as a velocity-zero
    /// note-on, the second note — and the second released when the song stops.
    #[test]
    fn a_midi_instrument_sends_what_player_midi_sends() {
        // Channel 3 is status nibble 2. Note 25 less one is key 24. Volume 64 everywhere is 127.
        let sent = midi_of(midi_module(), 0.3);
        assert_eq!(
            sent,
            vec![
                vec![0xC2, 4],
                vec![0x92, 24, 127],
                vec![0x92, 24, 0],
                vec![0x92, 27, 127],
                vec![0x92, 27, 0],
            ]
        );
    }

    /// Two MIDI notes on the same line: both releases before either note, because the note-ons
    /// wait in `0x158(a6)` until every track has been triggered (`0x1440`).
    #[test]
    fn a_ticks_note_ons_follow_all_its_releases() {
        let mut module = midi_module();
        // Put a second note on track 1 on both lines, same instrument.
        module.blocks[0].notes[1] = Note {
            note: 30,
            instrument: 1,
            ..Note::default()
        };
        let tracks = module.blocks[0].tracks as usize;
        module.blocks[0].notes[tracks + 1] = Note {
            note: 32,
            instrument: 1,
            ..Note::default()
        };
        let sent = midi_of(module, 0.13 * 2.0);
        // Line 1: releases of 24 and 29, then the new notes 27 and 31.
        let line1: Vec<_> = sent.iter().skip(3).take(4).cloned().collect();
        assert_eq!(
            line1,
            vec![
                vec![0x92, 24, 0],
                vec![0x92, 29, 0],
                vec![0x92, 27, 127],
                vec![0x92, 31, 127],
            ],
            "{sent:?}"
        );
    }

    /// A note on an instrument with nothing to play is ignored outright: the MIDI note the track
    /// holds is not released, and the track stays in the MIDI pass. The capture of the original
    /// showed exactly this — `00 0F` on such a line went out as `B0 00 0F`.
    #[test]
    fn a_note_on_an_empty_slot_is_ignored() {
        let mut module = midi_module();
        let tracks = module.blocks[0].tracks as usize;
        // Line 1: a note on slot 5, which has neither sample nor MIDI channel, with `00 0F`.
        module.blocks[0].notes[tracks] = Note {
            note: 16,
            instrument: 5,
            command: 0x00,
            data: 0x0F,
        };
        let sent = midi_of(module, 0.13 * 1.5);
        assert_eq!(
            sent,
            vec![vec![0xC2, 4], vec![0x92, 24, 127], vec![0xB2, 0x00, 0x0F]],
            "no release, and the command went to the MIDI pass"
        );
    }

    /// `05` chooses the controller `00` sends on; the fixed controllers need no choosing.
    #[test]
    fn the_midi_pass_sends_control_changes() {
        let mut module = midi_module();
        let tracks = module.blocks[0].tracks as usize;
        module.blocks[0].notes[tracks] = Note {
            command: 0x05,
            data: 74,
            ..Note::default()
        };
        let mut player = Player::new(module, 44_100);
        let mut recorder = crate::midi::Recorder::default();
        let mut buffer = vec![0.0f32; 2 * 44_100 * 13 / 100 * 3 / 2];
        player.render_midi(&mut buffer, &mut recorder);
        // A 00 after the 05, then CC7, CC10 and CC1 by their own commands.
        for (command, data) in [(0x00, 0x20), (0x17, 100), (0x0E, 64), (0x04, 9)] {
            let mut p = Player::new(midi_module(), 44_100);
            p.controllers[2] = 74;
            let track = 0;
            p.channels[track].midi_held = 24;
            p.channels[track].midi_channel = 2;
            p.midi_tick_command(
                track,
                Note {
                    command,
                    data,
                    ..Note::default()
                },
            );
            let expected = match command {
                0x00 => vec![0xB2, 74, 0x20],
                0x17 => vec![0xB2, 7, 100],
                0x0E => vec![0xB2, 10, 64],
                _ => vec![0xB2, 1, 9],
            };
            let (_, bytes, len) = p.midi_out[0];
            assert_eq!(
                bytes[..len as usize].to_vec(),
                expected,
                "command {command:02X}"
            );
        }
        assert_eq!(player.controllers[2], 74, "05 set channel 3's controller");
    }

    /// Bends slide by the argument times eight per tick, clamp at both ends, and an argument of
    /// zero centres them.
    #[test]
    fn the_midi_pass_bends() {
        let mut p = Player::new(midi_module(), 44_100);
        p.channels[0].midi_held = 24;
        p.channels[0].midi_channel = 2;
        let send = |p: &mut Player, command: u8, data: u8| {
            p.midi_out.clear();
            p.midi_tick_command(
                0,
                Note {
                    command,
                    data,
                    ..Note::default()
                },
            );
            p.bends[2]
        };
        assert_eq!(send(&mut p, 0x01, 0), 0x2000, "centred on tick 0");
        assert_eq!(send(&mut p, 0x01, 0x10), 0x2080);
        assert_eq!(send(&mut p, 0x02, 0xFF), 0x2080 - 0x7F8);
        p.bends[2] = 0x3FF0;
        assert_eq!(send(&mut p, 0x01, 0xFF), 0x3FFF, "clamped at the top");
        p.bends[2] = 0x0010;
        assert_eq!(send(&mut p, 0x02, 0xFF), 0, "and at the bottom");
        // Sent as seven-bit halves, low first.
        send(&mut p, 0x03, 0x00);
        let (_, bytes, _) = p.midi_out[0];
        assert_eq!(
            bytes[..3],
            [0xE2, 0x00, 0x40],
            "03 00 is the centre, 0x80 << 6"
        );
    }

    /// An extension entry long enough to carry a long preset replaces the header's preset, even
    /// with zero — which is why the original sent no program change for the captured module.
    #[test]
    fn a_long_preset_overrides_the_header_even_when_zero() {
        let mut module = midi_module();
        module.instrument_ext = vec![crate::mmd::InstrumentExt {
            long_midi_preset: Some(0),
            ..Default::default()
        }];
        let sent = midi_of(module.clone(), 0.13);
        assert!(
            sent.iter().all(|m| m[0] & 0xF0 != 0xC0),
            "no program: {sent:?}"
        );

        module.instrument_ext[0].long_midi_preset = Some(20);
        let sent = midi_of(module.clone(), 0.13);
        assert_eq!(sent[0], vec![0xC2, 19]);

        // And the extension's suppress flag sets bit 7 of the channel byte.
        module.instrument_ext[0].suppress_midi_off = Some(true);
        let sent = midi_of(module, 0.3);
        assert!(
            sent.iter().all(|m| m.len() < 3 || m[2] != 0),
            "no releases: {sent:?}"
        );
    }

    fn mix_song(channels: u16, voladj: u16, flags3: u32) -> crate::mmd::Song {
        crate::mmd::Song {
            flags2: 0x80,
            mix_channels: channels,
            mix_volume: voladj,
            flags3,
            ..Default::default()
        }
    }

    /// A mixing-mode song whose first line plays a ten-frame sample, holding 1 to 10, on track 0.
    fn mixing_player(ext: InstrumentExt, change: impl FnOnce(&mut Module)) -> Player {
        let mut module = Module::new_song().expect("the new-song template parses");
        module.song.flags2 = 0x80;
        module.song.mix_channels = 1;
        module.song.mix_volume = 100;
        module.song.instruments[0].volume = 40;
        module.samples[0] = Some(crate::mmd::Sample {
            raw_type: 0,
            stereo: false,
            right: None,
            data: SampleData::Pcm8((1..=10).collect()),
        });
        module.instrument_ext = vec![ext];
        module.blocks[0].notes[0] = Note {
            note: 49,
            instrument: 1,
            ..Note::default()
        };
        change(&mut module);
        let mut player = Player::new(module, 48_000);
        player.start_line();
        player
    }

    /// The sample values a voice passes over, a frame at a time.
    fn walk(player: &mut Player, frames: usize) -> Vec<i32> {
        player.channels[0].step = 1.0;
        let mut out = vec![0.0f32; frames * 2];
        player.mix(&mut out);
        let one = out
            .iter()
            .fold(f32::MAX, |m, v| if *v > 0.0 { m.min(*v) } else { m });
        out.as_chunks::<2>()
            .0
            .iter()
            .map(|pair| (pair[0] / one).round() as i32)
            .collect()
    }

    /// `0x0696`: an instrument number loads the channel, with a note or without; a note that has
    /// none leaves the volume where it was.
    #[test]
    fn an_instrument_number_loads_the_channel() {
        let ext = InstrumentExt {
            hold: 3,
            decay: 2,
            finetune: -4,
            ..Default::default()
        };
        let mut p = mixing_player(ext, |_| {});
        let c = &p.channels[0];
        assert_eq!((c.volume, c.hold, c.decay, c.finetune), (40, 3, 2, -4));

        let tracks = p.module.blocks[0].tracks as usize;
        p.channels[0].volume = 7;
        p.module.blocks[0].notes[tracks].note = 50;
        p.line = 1;
        p.start_line();
        assert_eq!(p.channels[0].volume, 7, "no number, no volume");
        p.module.blocks[0].notes[2 * tracks].instrument = 1;
        p.line = 2;
        p.start_line();
        assert_eq!(p.channels[0].volume, 40, "a number alone is enough");
    }

    /// `0x0BF4`: a held note fades once its ticks are up, or ends if it has no decay.
    #[test]
    fn a_held_note_fades_or_ends() {
        let held = |decay| {
            let ext = InstrumentExt {
                hold: 2,
                decay,
                ..Default::default()
            };
            let mut p = mixing_player(ext, |_| {});
            let after: Vec<(u8, bool)> = (0..5)
                .map(|_| {
                    p.run_hold(0);
                    (p.channels[0].volume, p.channels[0].playing)
                })
                .collect();
            after
        };
        assert_eq!(
            held(15),
            [(40, true), (40, true), (25, true), (10, true), (0, true)]
        );
        assert_eq!(held(0)[1..3], [(40, true), (40, false)]);
    }

    /// `0x07EC`: the hold runs on through a line that names an instrument without a note.
    #[test]
    fn a_hold_runs_on_through_an_instrument_number() {
        let ext = InstrumentExt {
            hold: 2,
            ..Default::default()
        };
        let p = mixing_player(ext, |m| {
            let tracks = m.blocks[0].tracks as usize;
            m.blocks[0].notes[tracks].instrument = 1;
        });
        assert_eq!(p.channels[0].hold_left, Some(2 + p.ticks_per_line as u16));
    }

    /// `0x1ACE`: a ping-pong loop turns round at each end; a plain one starts again.
    #[test]
    fn loops_repeat_or_turn_round() {
        let looped = |flags| InstrumentExt {
            flags: Some(flags),
            long_loop: Some((4, 4)),
            ..Default::default()
        };
        let set = |m: &mut Module| {
            m.song.instruments[0].loop_start = 2;
            m.song.instruments[0].loop_len = 2;
        };
        let mut p = mixing_player(looped(InstrumentExt::LOOP), set);
        assert_eq!(walk(&mut p, 12), [1, 2, 3, 4, 5, 6, 7, 8, 5, 6, 7, 8]);
        let both = InstrumentExt::LOOP | InstrumentExt::PING_PONG;
        let mut p = mixing_player(looped(both), set);
        assert_eq!(p.loop_of(0, &p.module.song.instruments[0]), (4, 4, true));
        let heard = walk(&mut p, 14);
        assert_eq!(heard[..8], [1, 2, 3, 4, 5, 6, 7, 8]);
        assert!(heard[8..].iter().all(|v| (5..=9).contains(v)), "{heard:?}");
        assert!(heard[9] > heard[10], "it comes back down: {heard:?}");
    }

    /// `0x0AD0`: `2000` plays the sample from its end.
    #[test]
    fn command_2000_plays_backwards() {
        let mut p = mixing_player(InstrumentExt::default(), |m| {
            m.blocks[0].notes[0].command = 0x20;
        });
        assert_eq!(walk(&mut p, 12), [10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0, 0]);
    }

    /// `0x0BD4`: a block's further command pages run after its own commands.
    #[test]
    fn command_pages_run_after_the_first() {
        let p = mixing_player(InstrumentExt::default(), |m| {
            m.blocks[0].notes[0].command = 0x0C;
            m.blocks[0].notes[0].data = 0x10;
            let cells = m.blocks[0].notes.len();
            let mut page = vec![(0, 0); cells];
            page[0] = (0x0C, 0x20);
            m.blocks[0].pages = vec![page];
        });
        assert_eq!(p.channels[0].volume, 20, "0C20 is decimal, and comes last");
    }

    /// A stereo sample's first half plays with the mixer's first word, which is on the right.
    #[test]
    fn a_stereo_sample_plays_a_half_on_each_side() {
        let mut p = mixing_player(InstrumentExt::default(), |m| {
            m.song.flags3 = 1;
            m.song.mix_channels = 2;
            let sample = m.samples[0].as_mut().unwrap();
            sample.stereo = true;
            sample.right = Some(SampleData::Pcm8(vec![0; 10]));
        });
        p.channels[0].step = 1.0;
        let mut out = vec![0.0f32; 8];
        p.mix(&mut out);
        assert!(out
            .as_chunks::<2>()
            .0
            .iter()
            .all(|s| s[0] == 0.0 && s[1] > 0.0));
    }

    /// At full volume and `voladj` 100 a voice is one channel's share of full scale, and a stereo
    /// mix gives each side half the voices.
    #[test]
    fn a_mix_is_normalised_by_its_channel_count() {
        let mono = MixVolume::of(&mix_song(8, 100, 0)).unwrap();
        assert!((mono.gain(64) - 1.0 / 8.0).abs() < 1e-6);
        let stereo = MixVolume::of(&mix_song(8, 100, 0x01)).unwrap();
        assert!(
            (stereo.gain(64) - 1.0 / 4.0).abs() < 1e-6,
            "halved per side"
        );
        let free = MixVolume::of(&mix_song(8, 100, 0x03)).unwrap();
        assert!(
            (free.gain(64) - 1.0 / 8.0).abs() < 1e-6,
            "free pan is not halved"
        );
        assert_eq!(mono.gain(0), 0.0);
        assert!(
            MixVolume::of(&crate::mmd::Song::default()).is_none(),
            "a Paula module has none"
        );
    }

    /// `muls.w` takes the low word of `(v + 1) * voladj`, so past 32767 a louder setting gets
    /// quieter and then inverts. At `voladj` 800 that happens above volume 40.
    #[test]
    fn a_high_voladj_wraps_in_the_table_arithmetic() {
        let tables = MixVolume::of(&mix_song(7, 800, 0)).unwrap();
        let at = |v: u8| (tables.gain(v) * 7.0 * 6400.0).round();
        assert_eq!(at(40), 32000.0, "40 * 800 still fits a word");
        assert_eq!(at(41), (41 * 800) as i16 as f32, "and 41 * 800 does not");
        assert!(at(64) < 0.0, "64 * 800 = 51200 is negative as a word");
        assert!(
            tables.gain(64).abs() < tables.gain(40),
            "so full volume is quieter than 40"
        );
    }

    /// The base shift OctaMEDPlayer derives for 16-bit samples (`0xB548`): ceil(log2(channels)),
    /// less one in stereo, adjusted by `voladj` in powers of two and never below zero.
    #[test]
    fn the_16_bit_base_shift_follows_channels_and_voladj() {
        let shift = |channels, voladj, flags3| base_shift(&mix_song(channels, voladj, flags3));
        assert_eq!(shift(1, 100, 0), 0);
        assert_eq!(shift(2, 100, 0), 1);
        assert_eq!(shift(4, 100, 0), 2);
        assert_eq!(shift(8, 100, 0), 3);
        assert_eq!(shift(9, 100, 0), 4);
        assert_eq!(shift(32, 100, 0), 5);
        assert_eq!(shift(33, 100, 0), 6);
        assert_eq!(shift(8, 100, 0x01), 2, "stereo: half the voices per side");
        assert_eq!(shift(8, 100, 0x03), 3, "free pan is not halved");
        assert_eq!(shift(8, 400, 0), 1, "voladj 400 takes two off");
        assert_eq!(shift(4, 800, 0), 0, "and never below zero");
        assert_eq!(shift(8, 50, 0), 4, "under 100 adds one ...");
        assert_eq!(shift(8, 49, 0), 5, "... under 50 another");
    }

    /// `0x377E`: 16-bit volume moves in 6 dB steps.
    #[test]
    fn a_16_bit_voice_halves_per_volume_octave() {
        let tables = MixVolume::of(&mix_song(1, 100, 0)).unwrap();
        assert_eq!(
            tables.shift16(64, 0),
            1.0,
            "full volume, one channel: unscaled"
        );
        assert_eq!(
            tables.shift16(63, 0),
            0.5,
            "63 is already the next step down"
        );
        assert_eq!(tables.shift16(32, 0), 0.5);
        assert_eq!(tables.shift16(31, 0), 0.25);
        assert_eq!(tables.shift16(64, 1), 0.5, "the centre routine adds one");
        assert_eq!(SHIFT_BY_VOLUME[0], 6);
    }

    #[test]
    fn separation_widens_or_narrows() {
        let apply = |separation| {
            let mut out = [1.0, 0.0];
            separate(&mut out, separation);
            out
        };
        assert_eq!(apply(0), [1.0, 0.0]);
        assert_eq!(apply(4), [1.0, -0.5], "0x4092: five less four");
        assert_eq!(apply(-4), [1.0, 0.5]);
        assert_eq!(apply(-1), [1.0, 0.0625]);
    }

    #[test]
    fn mix_modes_place_voices() {
        assert_eq!(MixPan::of(&mix_song(8, 100, 0)), Some(MixPan::Mono));
        assert_eq!(MixPan::of(&mix_song(8, 100, 2)), Some(MixPan::Mono));
        // With or without free panning, a stereo mix follows the track's pan (0x35F8).
        assert_eq!(MixPan::of(&mix_song(8, 100, 1)), Some(MixPan::Panned));
        assert_eq!(MixPan::of(&mix_song(8, 100, 3)), Some(MixPan::Panned));
        assert_eq!(MixPan::Mono.sides(64, -16), (64, 64), "mono ignores pan");
        assert_eq!(
            MixPan::Panned.sides(64, 0),
            (32, 32),
            "centre is half on both sides, 0x36FC"
        );
        assert_eq!(MixPan::Panned.sides(64, -16), (64, 0));
        assert_eq!(MixPan::Panned.sides(64, 8), (16, 48));
    }

    /// The program is sent when it changes, not with every note.
    #[test]
    fn an_unchanged_program_is_not_sent_again() {
        let sent = midi_of(midi_module(), 0.3);
        assert_eq!(sent.iter().filter(|m| m[0] & 0xF0 == 0xC0).count(), 1);
    }

    /// Velocity follows channel volume through the track and master scale.
    #[test]
    fn velocity_is_volume_scaled_by_track_and_master() {
        let mut module = midi_module();
        module.song.master_volume = 32; // scale 64 * 32 / 16 = 128
        let sent = midi_of(module, 0.13);
        // 64 * 128 >> 7 = 64, less one.
        assert_eq!(sent[1], vec![0x92, 24, 63]);
    }

    /// Bit 7 of the channel byte suppresses the release: the note goes out and never comes back.
    #[test]
    fn a_suppressed_note_off_is_never_sent() {
        let mut module = midi_module();
        module.song.instruments[0].midi_channel = 0x80 | 3;
        let sent = midi_of(module, 0.3);
        assert!(
            sent.iter().all(|m| m.len() < 3 || m[2] != 0),
            "no velocity-zero releases: {sent:?}"
        );
    }

    /// `0x1C` replaces the instrument's program before the next note sends it.
    #[test]
    fn command_1c_changes_the_program() {
        let mut module = midi_module();
        module.blocks[0].notes[0].command = 0x1C;
        module.blocks[0].notes[0].data = 10;
        let sent = midi_of(module, 0.13);
        assert_eq!(sent[0], vec![0xC2, 9]);
    }

    /// A module with no MIDI instruments makes no MIDI at all: the corpus is unaffected.
    #[test]
    fn a_module_without_midi_instruments_sends_nothing() {
        let module = Module::parse(&synthetic_mmd0()).expect("parse");
        assert!(midi_of(module, 1.0).is_empty());
    }

    /// Each message is stamped with the output frame of the tick that made it, so a note one line
    /// later is one line's worth of frames later.
    #[test]
    fn events_carry_their_output_frame() {
        let mut player = Player::new(midi_module(), 44_100);
        let mut recorder = crate::midi::Recorder::default();
        // In small pieces, to prove the stamps do not depend on how the caller chunks buffers.
        for _ in 0..30 {
            let mut buffer = vec![0.0f32; 2 * 441];
            player.render_midi(&mut buffer, &mut recorder);
        }
        let ons: Vec<u64> = recorder
            .events
            .iter()
            .filter(|(_, m)| m[0] & 0xF0 == 0x90 && m[2] != 0)
            .map(|(f, _)| *f)
            .collect();
        assert_eq!(ons[0], 0);
        let line = (ons[1] - ons[0]) as f64;
        let expected = player.frames_per_tick * player.ticks_per_line as f64;
        assert!(
            (line - expected).abs() <= 1.0,
            "{line} frames between notes, {expected} per line"
        );
    }

    /// `0FFE` is the one that stops.
    #[test]
    fn command_0ffe_stops_the_song() {
        let mut module = Module::parse(&synthetic_mmd0()).expect("parse");
        module.song.sequences[0].blocks = vec![0, 0];
        module.blocks[0].notes[0] = Note {
            command: 0x0F,
            data: 0xFE,
            ..Note::default()
        };
        let mut player = Player::new(module, 44_100);
        let mut buffer = vec![0.0f32; 2 * 44_100 / 4];
        player.render(&mut buffer);
        assert!(player.is_stopped());
    }

    /// MMD2 and MMD3 order their play sequences with a section table, and a section may name any
    /// sequence and may repeat one. Eight modules in the corpus play a different song under the
    /// two readings, and one of them starts at sequence 6.
    #[test]
    fn sections_order_the_song() {
        use crate::mmd::PlaySeq;
        let mut module = Module::parse(&synthetic_mmd0()).expect("parse");
        module.song.sequences = vec![
            PlaySeq {
                name: String::new(),
                blocks: vec![0],
            },
            PlaySeq {
                name: String::new(),
                blocks: vec![1, 2],
            },
        ];

        // No section table: the first sequence, as MMD0 and MMD1 have it.
        module.song.sections = vec![];
        assert_eq!(song_order(&module), vec![0]);

        // A section table names sequences, in its own order, and may repeat one.
        module.song.sections = vec![1, 0, 1];
        assert_eq!(song_order(&module), vec![1, 2, 0, 1, 2]);

        // A section naming a sequence that is not there contributes nothing.
        module.song.sections = vec![9];
        assert_eq!(
            song_order(&module),
            vec![0],
            "falls back rather than playing silence"
        );
    }

    /// A block loop jumps from the line that carries the command, and does it a bounded number
    /// of times. The previous implementation jumped from *every* line while the counter was
    /// running, which turned one loop into a stuck song.
    #[test]
    fn block_loop_repeats_a_bounded_number_of_times() {
        let mut p = player(44_100);
        p.line = 4;
        p.line_command(
            0,
            Note {
                command: 0x16,
                data: 0x00,
                ..Note::default()
            },
        );
        assert_eq!(p.loop_line, 4);
        assert_eq!(p.advance, Advance::Continue, "the loop start does not jump");

        // Two repeats from line 8, then the song carries on.
        p.line = 8;
        let close = Note {
            command: 0x16,
            data: 0x02,
            ..Note::default()
        };
        for pass in 0..2 {
            p.advance = Advance::Continue;
            p.line_command(0, close);
            assert_eq!(p.advance, Advance::Loop, "pass {pass} should jump back");
        }
        p.advance = Advance::Continue;
        p.line_command(0, close);
        assert_eq!(p.advance, Advance::Continue, "the third pass falls through");
        assert_eq!(p.loop_count, 0);
    }

    /// A UI reads the playhead every frame, so it has to mean something at every tick, not only
    /// on a line boundary.
    #[test]
    fn playhead_follows_playback() {
        let mut p = audible(44_100);
        let start = p.playhead();
        assert_eq!((start.order, start.line, start.tick), (0, 0, 0));
        assert!(start.block.is_some(), "the block, not the order index");

        p.do_tick();
        assert_eq!(p.playhead().tick, 1, "the tick advances inside a line");

        // Run out the line and the line number moves on.
        for _ in 0..p.ticks_per_line {
            p.do_tick();
        }
        let later = p.playhead();
        assert!(
            later.line > 0 || later.order > 0,
            "playback did not advance: {later:?}"
        );
    }

    #[test]
    fn wav_header_is_well_formed() {
        let mut out = vec![0.0f32; 512];
        audible(22_050).render(&mut out);
        let wav = crate::wav::stereo_16(&out, 22_050);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(wav.len(), 44 + out.len() * 2);
    }
}
