<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# 19 — The tempo constants, recovered

**Subject:** `Player_std.code`, the initialisation routine at `0x1930`–`0x19A4` and hunk 1.
**Tool:** `tools/disasm.py`, `tools/hunk.py`.
**Goal:** correct three entries that gave up on these constants too early.

## What was claimed, and why it was wrong

[11](11-period-tables.md) reported both tempo divisors as "written at run time by the editor, so
those really are unrecoverable", and [15](15-echo.md) said the same of the echo buffer. That was a
mistake of arithmetic, not of method: the addresses were read at `a6 = hunk 1 + 0x9A`, the base
[11](11-period-tables.md) itself later corrected to **`0xBA`**. Both longwords were sitting in the
file the whole time, thirty-two bytes from where they were looked for.

| | `0x004(a6)` | `0x768(a6)` |
|---|---|---|
| In the file (PAL) | **470000** | **1773447** |
| Written by the init on NTSC | 474326 | 1789260 |

`1773447` is exactly half the PAL Paula clock, `3546895`.

## The NTSC override

The init routine picks between them from the machine, not from the module:

```
1978  2c780004    movea.l $4.w, a6           ; ExecBase
198C  0c2e00320212  cmpi.b #$32, $212(a6)    ; VBlankFrequency == 50?
1992  6710        beq.b   $19a4              ; PAL: leave the file's values alone
1994  297c00073cd6 0004  move.l #$73cd6, $4(a4)
199C  297c001b4f4c 0768  move.l #$1b4f4c, $768(a4)
```

`0x212` is `ExecBase->VBlankFrequency`, and `a4` through this routine is the player's own globals —
the same block `a6` addresses during replay. So a PAL machine uses the file's constants and an
NTSC machine gets the pair above, about 0.9% larger, which is the ratio between the two Paula
clocks.

## The arithmetic

A CIA timer latch is `divisor / tempo`, and the CIA counts it down at 709379 Hz on PAL. So:

```
ticks per second = 709379 * tempo / 470000  =  1.5093 * tempo
```

Tempo 33 gives **49.8 Hz**, which is the "tempo 33 is vblank rate" that every MED document repeats
and that this project had been unable to derive. The replay core was using `tempo` Hz directly,
so every module with a tempo above 10 — the overwhelming majority — has been playing **a third too
slow** until now.

The BPM path divides by the other constant:

```
ticks per second = clock * tempo * linesPerBeat / 1773447
```

Taking `clock` as 709379 gives four times too fast against real modules. Taking it as `709379 / 4`
reproduces them, and `709379 / 4 / 1773447` is `0.09999…` — which is exactly the `tempo *
linesPerBeat / 10` that had been fitted by ear. The fit was right; **where the factor of four comes
from is not established**, and it is marked as measured rather than derived in the source.

The ten-entry table for tempos 1–10 needs no constant at all: `709379 / 2417` is 293.5 Hz, and at
the usual six ticks a line that is 48.9 lines per second — ProTracker speed 1. Entry 10 gives 4.9
lines per second, speed 10. **Wrong, see [29](29-original-verification.md)**: the table sets the
tick, not the ticks per line, and only looks like a speed at six ticks a line. The replay core's existing treatment, `ticks_per_line = tempo` at the
vblank rate, produces the same line rate and is left alone.

## Not yet done

- The factor of four in the BPM path. **Since confirmed by measurement against the original**
  under emulation — the rate comes out 0.7% from this formula; see
  [23](23-timing.md). **And since derived**, from `Player_mix`: [29](29-original-verification.md).
- The echo buffer length, which [15](15-echo.md) also looked for at the wrong base. Its four
  longwords are genuinely zero at `0xBA` as well, so that one stands.
