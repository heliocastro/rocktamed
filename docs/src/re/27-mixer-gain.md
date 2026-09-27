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
| **Tables with the word wrap, centre at half** | **×1.38** | **0.34–1.60** | **0.02%** |

With the centre at half, **the three modes agree**: mono modules come out at ×0.75 of ours, stereo
at ×0.78, free pan at ×0.71. Before it, free pan sat at ×0.49 on its own. The channel count no
longer predicts the residual either. What is left is a constant — the emulator's output stage —
and a spread of ×1.38 that no header field explains, which is where the song-to-song variation in
how many voices sound at once, and envelope correlation's weakness on repetitive music
([23](23-timing.md)), put a floor under this method.

## What is left

**16-bit samples do not use the tables.** The routines at `0x3710`–`0x377C` set a *shift* instead:
the byte at `0x377E` indexed by volume — `6, 5, 5, 4, 4, 4, 4, 3, 3, 3…`, a coarse logarithmic
volume — plus a word the host supplies at `0x0100233A`. That host word is very likely where
OctaMEDPlayer's own shift ends up: `0xB548`–`0xB5EA` derives one from the channel count and `voladj`
and stores it at `0x24A`, and nothing in the host reads it back. This player still scales 16-bit
samples linearly, like 8-bit ones. 1628 of the corpus instruments are 16-bit, so this is the next
gain question worth reading.

The table choice in `0x36A4` rounds `(16 ∓ pan) × vol` down to a multiple of 32 before dividing,
which this player does not reproduce; it moves a voice by at most one volume step.
