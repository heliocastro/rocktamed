<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# 27 — The mixer's gain

[26](26-batch.md) found the original's loudness relative to ours spread over a factor of ten across
25 mixing-mode modules, following two song-header fields this player ignored. [14](14-mixing-loop.md)
had set the gain aside because `Player_mix` only *uses* its volume tables; it does not build them.
The host does, so this entry reads the host: OctaMEDPlayer's own code, which `emu/run.sh` already
unpacks, disassembles cleanly with `tools/disasm.py`, and reads `voladj` (`+0x214`) and `channels`
(`+0x216`) of the song header in exactly one place.

**Subject:** `OctaMEDPlayer`, hunk 0, `0xB482`–`0xB5EA`.
**Check:** every step re-rendered against the 25 recordings from [26](26-batch.md), which cost no
emulator time at all.

## The tables

```
B4DE  342c0216    move.w  $216(a4), d2       ; channels
B502  4a00        tst.b   d0                 ; flags3 bit 0: stereo
B506  4a01        tst.b   d1                 ; flags3 bit 1: free pan
B50A  b47c0001    cmp.w   #$1, d2
B510  e24a        lsr.w   #$1, d2            ; stereo, not free: half the channels per side
B512  c4fc1900    mulu.w  #$1900, d2         ; times 6400
B520  7800        moveq   #$0, d4            ; for each of 64 tables ...
B522  3a03        move.w  d3, d5
B524  5245        addq.w  #$1, d5
B526  caec0214    mulu.w  $214(a4), d5       ;   (v + 1) * voladj
B52A  1004        move.b  d4, d0             ; ... for each of 256 sample values
B52C  e148        lsl.w   #$8, d0            ;   the sample as a signed byte, << 8
B52E  c1c5        muls.w  d5, d0             ;   times the LOW WORD of (v + 1) * voladj
B530  2202        move.l  d2, d1
B532  4ea9ff6a    jsr     -$96(a1)           ;   utility.library SDivMod32: / (channels * 6400)
B536  30c0        move.w  d0, (a0)+
```

So table `v` holds `(sample << 8) × (v + 1) × voladj / (channels × 6400)`. At full volume with
`voladj` 100 that is `sample << 8 / channels`: **a voice is one channel's share of full scale, and
the mix is normalised by the number of voices it divides between**, per side in stereo. This player
had summed every voice against one fixed quarter of full scale whatever the channel count, which is
why a 23-channel module came out several times louder than a 4-channel one where the original keeps
them level.

`muls.w` takes only the **low word** of `(v + 1) × voladj`. Past 32767 it wraps: at `voladj` 800,
volume 41 and up turn into a smaller multiplier, and full volume into a negative one. A high
`voladj` therefore does not make the loudest notes louder. This matters: a model that multiplied
by `voladj` straight made one module clip 12.5% of its samples, while the original, recorded
playing the same module, peaks at 27677 and never clips.

## The panning

**Two corrections, from [29](29-original-verification.md).** Every stereo song follows its tracks'
pans, with free panning or without. And the first word, called left below, plays on the right.

The tables do not pan; the mixer does, with a separate inner loop per case
([14](14-mixing-loop.md)), chosen by `flags3`:

- **Mono**, bit 0 clear: every voice at full level on both sides.
- **Stereo**, bit 0 without bit 1: each voice on one side, which is why the tables halve the
  channel count in this mode.
- **Free pan**, both bits: each track's own pan from the song header, placed by `Player_mix`'s
  routines at `0x36A4`–`0x370E`:

  ```
  36A6  7410        moveq   #$10, d2
  36A8  9401        sub.b   d1, d2           ; 16 - pan
  36AC  c4c0        mulu.w  d0, d2           ; times volume
  36AE  0242ffe0    andi.w  #$ffe0, d2       ; down to a multiple of 32 ...
  36B2  e94a        lsl.w   #$4, d2          ; ... and times 16: table (16 - pan) * vol / 32
  36BC  2142002c    move.l  d2, $2c(a0)      ; the left side's table
  36C0  06010010    addi.b  #$10, d1         ; 16 + pan for the right
  ...
  36FC  08800000    bclr.b  #$0, d0          ; centre: volume with bit 0 cleared ...
  3700  e148        lsl.w   #$8, d0          ; ... times 256 bytes: table vol / 2
  ```

  **Centre is half volume on each side**, and a pan runs linearly from there to full volume on one
  side. [14](14-mixing-loop.md) said the centre routine writes one value to both sides, which is
  true — but the value is half. An earlier version of this player read that as full level on both
  sides.

This player had given every mixing-mode voice Paula's fixed left-right-right-left placement at
three quarters and a quarter, ignoring both the mode and the pans the module carries.

## Against the recordings

Each change was rendered against the same 25 recordings of the original. The number is the spread
of the level ratio between the original and ours; 1.0 would mean a constant gain difference, which
the emulator's own output stage accounts for.

| | Spread | Range | Worst clipping |
| --- | ---: | ---: | ---: |
| Before: fixed headroom, Paula panning | ×1.75 | 0.25–2.66 | — |
| Tables, `voladj` linear | ×1.58 | 0.34–1.70 | |
| … and the pan modes, centre at full | ×1.50 | 0.27–1.11 | 12.5% |
| … `voladj` ignored instead | ×1.64 | 0.50–3.32 | |
| Tables with the word wrap, centre at full | ×1.45 | 0.32–1.11 | 0.02% |
| Tables with the word wrap, centre at half | ×1.38 | 0.34–1.60 | 0.02% |
| **… and 16-bit samples by their shift law** | **×1.27** | | **0.02%** |

With the centre at half, **the three modes agree**: mono modules come out at ×0.75 of ours, stereo
at ×0.78, free pan at ×0.71. Before it, free pan sat at ×0.49 on its own. The channel count no
longer predicts the residual either. What is left is a constant — the emulator's output stage —
and a spread of ×1.38 that no header field explains, which is where the song-to-song variation in
how many voices sound at once, and envelope correlation's weakness on repetitive music
([23](23-timing.md)), put a floor under this method.

## 16-bit samples

16-bit samples do not go through the tables. The routines at `0x3710`–`0x377C` give each side a
*shift*, and the inner loop at `0x1D88` applies it to every sample:

```
1D8C  32361800    move.w  (a6, d1.l), d1     ; the 16-bit sample
1D90  e661        asr.w   d3, d1             ; shifted right by the voice's shift
1D92  d35a        add.w   d1, (a2)+          ; into the same buffer the 8-bit tables add into
```

The shift is two numbers added together:

- `0x377E` indexed by volume — `6 − floor(log2(v + 1))`, so `6, 5, 5, 4, 4, 4, 4, 3…` down to `0`
  at 63. **16-bit volume moves in 6 dB steps.** The same pan law as the 8-bit case picks the index,
  `((16 ∓ pan) × vol) >> 5`, and the centre routine adds one: half, again.
- A base the host supplies, which `Player_mix` reads at `0x0100233A`. In OctaMEDPlayer's own copy of
  the mixer that address is `0x0400230A`, and OctaMEDPlayer's globals start at `0x040020C0` — so it
  is `0x24A` of them, **the shift computed at `0xB548`–`0xB5EA` that nothing in the host read back**.
  Its consumer was the mixer all along. The rule is the power-of-two version of the tables' division:
  `ceil(log2(channels))`, one less for a stereo mix, one to three less for `voladj` of 200, 400 and
  800 (never below zero), and one more for each of 100, 50, 25, 13, 7, 4 and 2 it falls below.

Against the recordings, the six modules that play 16-bit samples went from a spread of ×1.58 to
**×1.09**, and now sit at the same constant as the rest: Highway Of Doubts moved from 1.60 to 0.69,
Versailles Waltz from 0.34 to 0.69. The 19 modules that use only 8-bit samples are untouched, as
they should be. Across all 25, the spread is now **×1.27**, from ×1.75 at the start of this entry.

## What is left

The rounding in `0x36A4` and the volume less one that every routine works from (`0x35EE`) are
reproduced since [29](29-original-verification.md).

What remains of the ×1.27 is not predicted by any header field. How many voices sound at once
varies from song to song, and envelope correlation is weak on repetitive music
([23](23-timing.md)); together they are about the floor this method can reach.
