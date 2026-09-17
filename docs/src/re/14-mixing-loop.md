<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# 14 — Inside `Player_mix`'s mixing loop

**Subject:** `Player_mix.code`, hunk 0, the routines behind the table at `0x37BE`.
**Tool:** `tools/disasm.py`.
**Goal:** Phase 2's third target. [12](12-player-mix.md) reached the selector; this goes through it.

## The descriptor blocks

The seven blocks the selector chooses between are six longwords each:

| Block | At | Entry | Alt | Left | | Right | |
|---|---|---|---|---|---|---|---|
| voice unused | `0x37BE` | `36A2` | `36A2` | `1D26` | `1D26` | `1D38` | `1D38` |
| mono | `0x37D6` | `36D8` | `3710` | `1E5A` | `1D76` | `1ECE` | `1DE8` |
| panned | `0x37EE` | `36A4` | `3736` | `20F8` | `2862` | `23CA` | `2AC6` |
| hard left | `0x3806` | `36D8` | `3710` | `218E` | `26F0` | `2460` | `2954` |
| hard right | `0x381E` | `36EA` | `376C` | `220A` | `276A` | `24DC` | `29CE` |
| centre | `0x3836` | `36FC` | `3722` | `228A` | `27E8` | `255C` | `2A4C` |
| flagged | `0x384E` | `36A4` | `3736` | `2306` | `269C` | `25D8` | `2900` |

The two per side are chosen by bit 4 of `0x38(a0)`, and the sides are swapped by bit 3. So the
mixer carries a hand-written inner loop **per panning case, per side, per format** rather than one
general routine with parameters.

## The inner loop

The centre-left routine at `0x228A`, unrolled two samples at a time:

```
228A  2c55        movea.l (a5), a6           ; sample data
228C  206d002c    movea.l $2c(a5), a0        ; this voice's volume table
229A  7200        moveq   #$0, d1
229C  12362800    move.b  (a6, d2.l), d1     ; fetch at the integer position
22A0  d241        add.w   d1, d1
22A2  32301000    move.w  (a0, d1.w), d1     ; scale through the table
22A6  d35a        add.w   d1, (a2)+          ; accumulate into the output
22A8  d35a        add.w   d1, (a2)+
22AA  d846        add.w   d6, d4             ; fractional position += fractional step
22AC  d585        addx.l  d5, d2             ; integer position += integer step + carry
```

Four things, none of them guessable from the outside:

- **There is no interpolation.** The nearest sample is taken, full stop. A reimplementation that
  interpolates is not reproducing this mixer, it is improving on it — a legitimate choice, but a
  choice, and one worth making deliberately.
- **Volume is a lookup table, not a multiply.** `0x36FC` computes `volume << 8` and adds it to a
  base pointer to select a **256-entry table of signed words**, stored per voice at `0x2C(a0)`.
  Every sample value is an index into it. On a 68000 that beats a `mulu` per sample.
- **The position is split across two registers**: `d2` holds the integer sample index as a
  longword, `d4` a fractional accumulator, `d6` the fractional step and `d5` the integer step. The
  carry out of `add.w d6, d4` is folded into the position by `addx.l`, which is the whole of the
  resampler.
- **Centre writes the same value to both interleaved slots.** The stereo cases differ by having a
  different table per side, not by scaling at mix time.

## What this settles about command `0x20`

[12](12-player-mix.md) read `0x20` as adding `argument × 256` to `0x8(a0)` and refused to implement
it, because the unit was unknown and a factor of 65536 either way separates a nudge from nonsense.

`0x8(a0)` is the register the loop uses as `d2`: `0x35D6` clears it when a note starts and
`0x35CE` writes the sample end to `0x1C(a0)` beside it. It is a **plain integer sample index**, so
`0x20` moves the play position by `argument × 256` **samples**. The replay core now implements it.

## Not yet done

- The volume tables themselves live at an address the editor supplies, so their contents — and
  therefore the exact gain curve, linear or otherwise — are not in this overlay.
- The pan byte table at `0x377E` is `6, 5, 5, 4, 4, 4, 4, 3, 3, 3, …`, read by `0x3710` and
  `0x3722` and combined with an editor-supplied word into `0x34(a0)`; `0x3736` blends with
  `0x10 − value` for intermediate pans. The shape is a gain law, but which exact one is not
  established, so the replay core keeps its linear stand-in.
- Echo is read in [15](15-echo.md); its delay length is not in the overlay either.
- Twenty or so of the twenty-six routines behind the table; the rest are assumed to differ only in
  side and format, which is inference.
