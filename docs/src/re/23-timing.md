<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# 23 — Timing, measured against the original

With OctaMEDPlayer running under emulation ([22](22-emulation.md)) the first thing worth asking is
the one this project has been guessing at since [19](19-tempo-constants.md): how fast does the
original actually play?

## Measuring a line

A song is a bad ruler. `examples/clicktrack` turns one into a good one: it empties every block,
leaves a single note on line 0 of block 0, sets the play order to that block alone, and resizes it
to a chosen length. The recording then repeats exactly once per block, so

```
line duration = repeat period / lines in the block
```

with nothing to interpret. The note uses a one-shot instrument — the looping one in this module's
slot 2 sustains and blurs the very onsets the measurement is built on, which cost several
inconclusive takes before it was changed.

Three block lengths agree, which is what says the method is sound rather than the numbers being a
coincidence of one length:

| Block | Period | Per line |
| --- | --- | --- |
| 8 lines | 633.5 ms | 79.19 ms |
| 16 lines | 1283.5 ms | 80.22 ms |
| 32 lines | 2579.0 ms | 80.59 ms |

## The recording was lying by a fifth

Those numbers are all 25% too fast, and so was every measurement taken before them.

The check that caught it: set the module to tempo 6 with BPM mode off, which is a ProTracker speed
— six ticks per line at the PAL vertical blank, 50 Hz exactly, no formula involved. Eight lines
must take `8 * 6 / 50` = **960 ms**. The recording said 767.8 ms.

That is not the emulator. A ten-second sine played straight into BlackHole from the host and
recorded back came out **7.96 seconds long with its pitch unchanged** — 439.45 Hz where 440 went
in. Unchanged pitch with a shorter duration means samples were dropped, not time stretched:
`ffmpeg`'s avfoundation capture was quietly losing about a fifth of its frames.

```
ffmpeg -use_wallclock_as_timestamps 1 -f avfoundation -i ":<device>" \
       -af "aresample=async=1:first_pts=0" ...
```

With the wall clock driving the timestamps and `aresample` filling the gaps, the same ten-second
tone comes back as 9.943 s. `emu/run.sh` records that way now, and **the vblank click track then
measures 977 ms against the 960 ms it must be, +1.8%** — which is the accuracy everything below
should be read with.

The lesson is worth more than the numbers: a capture chain is an instrument, and an instrument
that has not been calibrated against something known is not evidence. The ProTracker-speed click
track is that known thing, and it is cheap to re-run whenever the chain changes.

Both halves of this are now a tool rather than a pile of scratch scripts:

```
cargo run --example compare -- --period recording.wav 8    # calibration, and any click track
cargo run --example compare -- amiga.wav ours.wav          # alignment and correlation
```

It reports the vblank click track at 985 ms against the 960 it must be, and the tempo-146 one at
105.0 ms per line against the 102.7 our formula predicts — the same answers this entry was written
from, within the 3% the click detection is good for.

## What the original does

With the recorder fixed, `octamed_test.med`'s own settings — tempo 146, six ticks per line,
`flags2 = 0x23`, so BPM mode with four lines per beat:

| | Ticks per second |
| --- | --- |
| Measured from the original | **57.97** |
| `tempo * linesPerBeat / 10` | **58.40** |

**0.7% apart.** The BPM tempo path is right.

That settles the open question from [19](19-tempo-constants.md). The factor of four in
`CIA / 4 * tempo * linesPerBeat / 1773447` was fitted by ear against real modules and never
derived from the code, and this log has carried it as a known guess ever since. It is a guess no
longer: the original agrees with it to within the measurement.

Two other things fell out of the same click tracks, both confirming what the parser already did:

- **Lines per beat is `(flags2 & 0x1F) + 1`.** Setting the low bits to 0, 3 and 7 gave tick rates
  in the ratio 1 : 4.1 : 8.3, against the 1 : 4 : 8 those values predict.
- **Ticks per line is the song header's `tempo2`, and it does not touch the tick rate.** At 3, 6
  and 12 ticks per line the line duration scaled with it exactly, while the tick rate stayed at
  75.8, 75.8 and 74.1 in the uncalibrated units of the time — flat, as it should be.

## What does not agree yet

Timing is not the whole of playback, and `octamed_test.med` does not sound the same.

Against the original's recording, our render's envelope correlates at **0.06** — nothing. The
per-second levels say why: the original's playback has dynamics, with loud and quiet stretches,
while ours sits at one level from start to finish. A spectrogram of the same passage shows the
same thing from the other side: the original has clear note onsets over a quiet background, ours
has the onsets buried under a continuous broadband bed.

So something keeps sounding in our replay that stops in the original. The module is a simple one —
`MMD1`, four 8-bit instruments, and only two commands in the whole song, `0C` once and `0F` six
times — and the `0F`s are all `0FFF`, which `Help/PCKS.guide` documents as *stop the note on this
track*. The handler for it is in the replay and the mixer does gate a stopped channel, so the next
step is to find out which voice is still running and why, not to guess.

That is the next entry's work. What this one establishes is that the timing is right and that the
harness can tell the difference — which is exactly what an unverified replay needed.
