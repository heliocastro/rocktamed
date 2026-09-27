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
- **Free pan**, both bits: each track's own pan from the song header. The centre routine writes one
  value to both sides; in between is a blend through the byte table at `0x377E`, whose law is not
  yet read, so this player blends linearly.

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
| … and the three pan modes | ×1.50 | 0.27–1.11 | 12.5% |
| … `voladj` ignored instead | ×1.64 | 0.50–3.32 | |
| **Tables with the word wrap, and the pan modes** | **×1.45** | **0.32–1.11** | **0.02%** |

The channel count no longer predicts the residual (slope −0.23, R² 0.08), and mono and stereo modules
now agree with each other: ×0.75 and ×0.78 of ours, the constant the emulator accounts for.

## What is left

**Free-pan modules are about 0.65× the level of the others**, ×0.49 against ×0.76, and that is the
largest remaining difference. Near-centre modules in free-pan mode are as far off as widely panned
ones, so it is not just the blend in between: either the centre is not full on both sides in this
mode, or the pan law attenuates everything. The table at `0x377E` — `6, 5, 5, 4, 4, 4, 4, 3, 3, 3…`,
which reads like a list of shift counts — is where the answer is, and reading it is the next step.

A shift OctaMEDPlayer derives from the channel count and `voladj` (`0xB548`–`0xB5EA`, stored at
`0x24A`) is written and never read by this binary through the same base, and does not predict the
residual (R² 0.09). Its consumer is not found.
