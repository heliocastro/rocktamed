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

**The expectation was wrong as well.** Tempo 6 is a CIA latch of 14500, and eight lines take
981.1 ms ([29](29-original-verification.md)). The 977 ms below was nearer the truth than the 960
it was judged by.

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

`--expect <ms> --within <fraction>` turns the period measurement into a check that exits non-zero
outside its tolerance, and `emu/check.sh` runs the two calibration click tracks of this entry from
[`emu/checks.tsv`](../../../emu/checks.tsv) — the expected periods and tolerances are committed
there — recording each through `emu/run.sh` and writing a report to `--out/report.tsv`:

```
emu/check.sh --dist /path/to/Soundstudio --modules tracks
```

The click-track modules (`calibration_vblank.med`, `calibration_tempo.med`) come from the corpus
module with `examples/clicktrack` setting the block length; they are test material and stay out of
the repository. A change to the player or to the capture chain has to keep those checks inside
their tolerances, which is what makes a replay fix a regression-checked one rather than a
measurement taken once.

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

**Since settled**, by comparing waveforms rather than envelopes: 0.96 for this module
([29](29-original-verification.md)).

Timing is not the whole of playback, and `octamed_test.med` does not come out the same. The
comparison says:

```
aligned on the first sound: best correlation 0.054 at -0.830s
median level ratio 1.54x over 20 seconds where both sound
ours falls silent after 20s while the recording keeps playing
```

Three separate things are in that, and only the last of them is a defect in the replay:

- **Ours stops at the end of the song; the original loops.** OctaMEDPlayer plays the song round
  again, our renderer fills the rest of its thirty seconds with silence, and ten seconds of
  silence against ten seconds of music is most of what dragged the correlation to 0.05.
- **A constant level difference of about 1.5x.** That was measured through a loopback whose
  sliders were at whatever they were, and is not evidence ([22](22-emulation.md) has the fix).
  At unity gain it is **1.63x**, steady across the whole recording — and even that is a property of
  FS-UAE's Paula mix, not of OctaMED's replay, so it is not something to tune this player
  towards.
- **Correlation of 0.28 over the nineteen seconds where both are playing**, with per-window values
  between 0.0 and 0.6 and best-lag estimates that jump by half a second between windows. This
  module puts a note on every other line of one track for its whole length, so the envelope
  repeats every 200 ms and the correlation surface has a row of near-equal peaks: the lag estimate
  aliases between them. Envelope correlation is a weak instrument on a module this repetitive, and
  the honest reading is that it neither confirms nor contradicts.

With `rocktamed-render --loop` the comparison covers the whole recording instead of half of it,
and the structure lines up across the loop point as well as inside it: both recordings dip at
13–19 s and again at 33–39 s, at unity gain, at a steady 1.63x. The envelope correlation stays at
0.26, for the aliasing reason above.

An earlier version of this entry said the original had dynamics where ours was flat, and that
something must be sounding here that stops there. **That was wrong**, and it was wrong because the
comparison printed three brightness characters per second instead of numbers. The levels above
track each other in shape — both sit near their peak, both dip in the same place at 13–19 s — and
differ by that constant factor. The tool prints numbers now.

## What the chase did turn up

Reading `Help/PCKS.guide` to work out what this module's commands should do found a real bug, one
that has nothing to do with the recording:

> `0F` Level `$00`: Jump to the next playing sequence entry.

This player treated `0F00` as **stop the song**, which is `0FFE`. [05](05-row-commands.md) had it
right from the binary — argument zero raises a flag at `0x756(a6)`, it does not take the
song-stopping path that `0xFE` does — and the implementation did not follow.

Across the corpus, 121 of the 679 modules carry a `0F00` somewhere, 703 cells in all, and **25 of
them stopped inside the first four seconds**. With `0F00` advancing to the next sequence entry,
one does, and that one is a genuinely short test module. `examples/survey` counts modules whose
player has stopped inside the rendered window now, which is the check that would have caught this
without an emulator at all.
