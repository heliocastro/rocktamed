<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# 29 — Verified against the original

**Tools:** `emu/check.sh`, `emu/batch.sh`, `examples/compare --wave`, `tools/disasm.py`.
**Goal:** Phase 3's last item: the same modules, rendered by the original and by this player, and
every difference either fixed or explained.

Offsets are into `Player_mix.code`'s code hunk unless another file is named.

## A better recording

FS-UAE 3.2.35 brings OpenAL Soft 1.24.3 in its bundle, and that has a driver that writes what it is
given to a WAV file. `emu/run.sh` points `ALSOFT_CONF` at a configuration that selects it. The
loopback device, the resampling recorder and the switching of system devices of
[22](22-emulation.md) are gone, and with a boot volume each, several emulators record at once.

Two things about it matter to every number below:

- **It runs 0.16% fast**, 50 Hz where a PAL Amiga has 49.92.
- **Its speed wanders.** After a stutter FS-UAE bends its playback rate by up to 1.5% for a few
  seconds to refill its buffer. A fixed alignment slides off the music there. On an isolated track
  this turned a match of 0.97 into one of 0.01, and I spent some time looking for the fault in the
  player. `compare --wave` follows the speed instead, a quarter of a second at a time.

## Tempo

Eleven click tracks, `emu/checks.tsv`, all within tolerance:

| Song | Expected | Measured |
|---|---:|---:|
| hardware, tempo 6, 6 ticks, 8 lines | 981.1 ms | 980 |
| hardware, tempo 3, 4 ticks, 8 lines | 327.0 | 325 |
| hardware, tempo 9, 2 ticks, 4 lines | 241.4 | 240 |
| hardware, tempo 33 | 963.7 | 965 |
| hardware, tempo 125 | 254.5 | 255 |
| hardware, 146 BPM | 821.9 | 820 |
| mixing, tempo 33 | 969.4 | 970 |
| mixing, tempos 1 and 6 | 766.1 | 765 |
| mixing, tempo 9, 2 lines | 891.5 | 890 |
| mixing, 146 BPM | 829.4 | 830 |

The clicks are found to 5 ms, which is the scatter here.

- **Tempos 1–10 are the latch table** at `Player_std` `0x13B6`: 2417, 4833, 7250, 9666, 12083,
  14500, 16916, 19332, 21436, 24163. They change the tick and leave ticks per line alone.
  [19](19-tempo-constants.md) had read them as ProTracker speeds, and [23](23-timing.md)'s
  calibration of 960 ms was wrong with it: tempo 6 is 981.1 ms.
- **Mixing mode plays 0.9% slow and low.** The rate is worked out from the NTSC clock, 3579545
  (`0x17B4`), and a PAL Paula plays the result back at 3546895. Samples per tick, pitch and echo
  length are all counted in mixed samples, so all three stretch.
- **The BPM constant is derived now.** `0x3A86` counts `rate * 10 / (tempo * linesPerBeat)`
  samples to a tick, in 16.16. That is the `tempo * linesPerBeat / 10` which had been fitted.
- **There is no table in mixing mode.** `0x3AB2` divides 470000 by the tempo with `divu.w`, whose
  quotient does not fit for tempos 1–7. The instruction then leaves its operand alone, and the low
  word, 11248, is the latch for all seven.

## Pitch

The mixing player builds its own table (`0x147A`, `0x41D8`): 72 notes from 1046.5 Hz, a semitone
apart, in whole hertz. Nothing wraps, where the period tables repeat an octave, so notes 1–36 are
two octaves below what this player gave them and 37–48 one.

The multiplication by `0x10F39` is done in halves. The low half's product overflows a longword
whenever that half is over 61857, and the lost carry is one hertz. **Everything above the first
octave is 0.16% flat.** This was the last large difference to be found. It hid because it nearly
cancels the emulator's 0.16% on sustained notes, and showed only when two such tracks sounded
together: each matched alone at 0.96, the pair at 0.28. With the arithmetic reproduced, Day Of
Legend went from 0.66 to 0.97.

A machine whose `AttnFlags` report an FPU uses another routine, `0x421A`. It has not been seen to
run: a recording on an emulated 68040 fits the flat table too, 0.97 against 0.69 for exact pitches.

## Sides

**In mixing mode a negative pan is on the right.** A pan of −16 adds into the first word of each
output pair (`0x21AA`), and the output interrupt gives that buffer to Paula channels 1 and 2
(`0x3C2E`, `0x3C32`), the right-hand ones. Every stereo song recorded comes out that way, while a
hardware-channel song through the same chain has its sides where they belong. The manual says a
negative number is left (`Help/Qc.guide`, "The Mix - Track Panning Window"). This player does what
the original does.

`flags3` bit 1, free panning, changes only the volume tables. The selector (`0x35F8`) tests bit 0
alone, so every stereo song uses its tracks' pans; [27](27-mixer-gain.md) had them hard left and
right without it. Stereo separation (`0x4084`) is applied after the echo and stays out of its feedback.

## What a note does

All read from the code, the same in all four players unless noted, and all missing here until now:

- **An instrument number loads the channel** (`0x0696`), with a note or without: volume, hold,
  decay, finetune from the extension's byte 3, and the sample offset cleared. A note without a number
  changes none of them. Every note used to reload the volume.
- **Hold and decay** (`0x07EC`, `0x0BF4`): a note is let go after so many ticks, then fades by the decay
  each tick, or ends if there is none. The next line keeps it going if it names an instrument
  without a note, or slides to one with `03`.
- **Loops** (`0x3944`, mixing only) come from the extension where it has them, to the frame, and
  may turn round at each end (`0x1ACE`).
- **Loop words are two frames in 16-bit samples as well.** All 128 looped 16-bit samples in the corpus end
  inside the sample that way.
- **`2000`** (`0x0AD0`) plays the note backwards. **`0FFD`** changes the pitch without starting the
  note. **`08`** sets hold and decay.
- **Command pages** (`0x0BD4`): every page's commands run, in order, on the line and on each tick.
- **Stereo samples** hold `length` bytes for each side, not for both.

## The songs

`emu/batch.sh`, the same 25 modules as [26](26-batch.md). The number is the correlation of the
waveforms, in windows of a quarter of a second: the median, and what the worst tenth stays under.
The last column is the median again with this player's ticks cut to whole samples as the original's
are, which was done in a copy to measure it (see below).

| Module | Median | Worst tenth | Median, whole-sample ticks |
|---|---:|---:|---:|
| -3 Degrees | 0.988 | 0.930 | 0.988 |
| Aliens | 0.997 | 0.892 | 0.997 |
| Back Into Time | 0.962 | 0.919 | 0.964 |
| Calculated Risk [Asarhad Rmx] | 0.773 | 0.542 | 0.790 |
| Concept Of M | 0.885 | 0.769 | 0.965 |
| Day Of Legend | 0.965 | 0.937 | 0.965 |
| Dreamers | 0.995 | 0.982 | 0.995 |
| Errrratttta | 0.807 | 0.204 | 0.803 |
| Fokin Dead | 0.970 | 0.917 | 0.972 |
| Go Insane [Speed Garage - Funky Mix] | 0.998 | 0.980 | 0.999 |
| Highway Of Doubts | 0.998 | 0.990 | 0.998 |
| Inner Feelings | 0.955 | 0.914 | 0.956 |
| Less Than Minimum | 0.991 | 0.981 | 0.991 |
| Mad Frenchman | 0.891 | 0.733 | 0.973 |
| Miles Apart | 0.770 | 0.571 | 0.984 |
| New World Disorder | 0.889 | 0.706 | 0.889 |
| Ongoing Hardtrance | 0.971 | 0.942 | 0.979 |
| Psychedelic-Hardcore-Trance | 0.918 | 0.818 | 0.991 |
| Rough | 0.846 | 0.590 | 0.954 |
| Slide Up | 0.620 | 0.413 | 0.855 |
| Strange | 0.976 | 0.913 | 0.976 |
| Terra Hauz | 0.928 | 0.796 | 0.956 |
| This Is Not Cuthype | 0.963 | 0.917 | 0.964 |
| Universe1 | 0.849 | 0.567 | 0.924 |
| Welcome Into My World | 0.952 | 0.766 | 0.982 |

With the ticks cut, 21 of the 25 are at 0.92 or better. The other four are taken up below. The first
comparison, before any of this, had Aliens at 0.26 and Dreamers at 0.14.

Six more were chosen for what the 25 hardly use, and one of them needed a faster machine:

| Module | For | Median |
|---|---|---:|
| '22'22'22' | reverse play | 0.97 |
| Nightmare | reverse play | 0.99 |
| Fire Dance | command pages | 0.995 |
| For The Unknown Cause | stereo samples | 0.98 |
| Wings In The Wind | hold and decay | 0.99 |
| Galaxy 12 | hold and decay, 34 tracks | 0.25 on an A1200, 0.95 on a 68040 |

An emulated A1200 cannot mix 34 tracks in time and falls behind the beat. The batch records with
`--fast` for that reason.

Music repeats, and a comparison can lock on a bar away from the right one: Highway Of Doubts came
out at 0.44 that way, on a recording that is 0.998 in its own place. `compare --wave` follows up to
four different starting points and keeps the best.

MIDI was captured again as in [25](25-midi-capture.md), since velocity is made from the volume a note
finds. The module there gives the same 131 bytes, and a variant of it with holds, and with notes
that name no instrument, the same 158.

## What still differs, and why

- **Notes above the mixing rate.** A hi-hat at note 66 asks for 45 kHz from a mixer running at 15.
  What is heard is aliasing, which depends on the fraction of a sample each note starts at, so the
  level agrees and the waveform cannot. Two of the lowest scores, Errrratttta and Calculated Risk,
  come down to such tracks, checked by recording them alone.
- **The 8-bit output.** Without 14-bit sound the player keeps the high byte only (`0x3C5A`). An
  echo's tail never reaches zero, because `asr` rounds down and stops at −1, so it leaves the
  lowest bit toggling. This player renders neither.
- **Whole samples per tick.** Outside BPM mode the mixer cuts a tick to whole samples (`0x3AC8`),
  up to 0.95% short at the default 15000 Hz. The error depends on a rate the user chooses, so it is
  not reproduced. It accounts for most of what the songs outside BPM mode lose, as the last column
  of the table shows, and the drift it predicts is the drift measured: 0.238% against 0.247% for
  Miles Apart, 0.316% against 0.315% for Terra Hauz.

## Mistakes made on the way

- I blamed 8-bit rounding, then the emulated processor, for the low scores of full mixes. Rendering
  ours in 8 bits changed nothing, and nor did a faster 68040. Recording growing sets of tracks is what
  found the pitch table.

## Not yet done

- Slide Up and New World Disorder are the lowest scores without a full explanation. Their
  suspect tracks match when recorded alone (0.96 and 0.998).
- The FPU's pitch table. The cross echo has since been recorded on its own: [15](15-echo.md).
