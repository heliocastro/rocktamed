<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# 15 — Echo, and what `0x2F` controls

**Subject:** `Player_mix.code`, hunk 0, `0x3EA0`–`0x3F90`, and the two arms of command `0x2F`.
**Tool:** `tools/disasm.py`.
**Goal:** the last unread piece of the mixer named in [12](12-player-mix.md) and
[14](14-mixing-loop.md).

## The echo is a feedback delay

Four instructions carry the whole effect:

```
3F36  3011        move.w  (a1), d0       ; a sample from the delay buffer
3F38  ec60        asr.w   d6, d0         ; attenuate by a shift
3F3A  d150        add.w   d0, (a0)       ; add it into the output
3F3C  32d8        move.w  (a0)+, (a1)+   ; write the mixed output back into the buffer
```

- The delayed signal is attenuated by an **arithmetic right shift**, not a multiply — `d6` is the
  shift count. Depth is therefore quantised to halvings: 1/2, 1/4, … 1/64, and nothing between.
- The **mixed** output is written back, so it is a feedback delay: each repeat decays by the same
  shift again.
- `d6` comes from `0x3B42`, which is exactly where command `0x2F`'s `0xEx` arm stores its value.

The surrounding code walks the buffer in two runs, wrapping at its end, and writes the rolling
offset back to `0x1002328` at `0x3F90`. A flag at `0x3B40` switches the whole thing off, and a mode
byte at `0x3B41` selects a second path at `0x3F9C` when it equals 2.

## `0x2F`, decoded

| Argument | Meaning | Accepted | Stored |
|---|---|---|---|
| `0xEx` | Echo depth, as the shift count `7 − x` | shift `1…6`, so `x` in `1…6` | `0x219(a4)` and the global `0x3B42` |
| `0xDx` | Stereo separation, `x` as a signed nibble | `−4…+4` | `0x21C(a4)` |

Note the inversion: a **larger** argument is a **smaller** shift and therefore a **louder** echo.
`0xE6` is the loudest depth and `0xE1` the quietest; `0xE0` and `0xE7` both fall outside `1…6` and
are ignored, which is the same reject-don't-clamp convention as `0x0C`, `0x15` and `0x2E`.

Separation is read at `0x3EAE` and gates a path at `0x4084`, behind bit 0 of `0x213(a0)`.

## Why the echo is not implemented

The buffer is described by four longwords the mixer only ever reads:

| Address | Meaning |
|---|---|
| `0x1002320` | buffer base |
| `0x1002324` | buffer length — **the delay time** |
| `0x1002328` | rolling write offset |
| `0x10022CC` | output buffer length |

Those resolve into `Player_mix`'s hunk 1 at `0x2320`, `0x2324`, `0x2328` and `0x22CC`, and every
one of them is **zero in the file**. The editor allocates the buffer and sets its length at run
time, so the delay time is not recoverable from the overlay — the same situation as the two tempo
constants and the volume tables ([14](14-mixing-loop.md)).

The tempo constants were written off the same way and turned out to be a base-offset mistake
([19](19-tempo-constants.md)). These four were re-checked at the corrected `a6` base and really
are zero.

The attenuation law is known exactly and the delay time not at all, and a delay effect is entirely
delay time. So the replay core **decodes and exposes both `0x2F` settings and applies neither**,
rather than inventing a delay length. `Player::echo_shift` returns the shift a module asked for;
`Player::separation` returns the separation.

## The length, found in the host

OctaMEDPlayer has its own copy of the mixer, identical to the overlay's here, with the four
longwords `0x30` lower (`0x40022F0`–`0x40022F8` and `0x400229C`). It fills them at `0xB5FE`, called
from `0xB860` when the song header's `mix_echotype` (`+536`, `0x218(a4)`) is 1 or 2. The length is
`mix_echolen` (`+538`) times the mixing rate at `0x240` (`3579545` over the output period, set at
`0xB7B2`) over 1000, by `UDivMod32`. So **the echo is `mix_echolen` milliseconds**. The buffer is
twice that many bytes, twice again in stereo (`flags3` bit 0). The overlay's `0x3AD2` then takes
the kind from `mix_echotype` into `0x3B41` (2 is the cross echo) and the depth from
`mix_echodepth` (`+537`) into `0x3B42`. That byte is the shift itself, since `0x2F Ex` stores
`7 − x` into both (`0x41AA`).

The two paths then read plainly. The normal echo at `0x3F0A` does, per side,
`out += buffer >> shift; buffer = out`. The cross echo at `0x3F9C` does the same with the sides
swapped: the left output takes the delayed right, and the right the delayed left. The mono path
at `0x402A` is the normal one with one word per frame. Separation at `0x4084` runs after the
echo, in stereo only. For a positive `mix_stereosep` each side has the other, shifted right by
`5 − sep`, subtracted, which widens the image. For a negative one it is added, shifted by
`sep + 5`, which narrows it.

**Built, held back, then checked.** An echo implemented to this reading was first compared
against the 25 recordings of the original from [26](26-batch.md). The eleven songs with echo on
did not agree: correlation fell where the echo is strongest (Whiter Than Snow, depth 1 at
321 ms, from 0.35 to 0.14), and those songs' levels moved away from the constant the others
share. Autocorrelation at each song's echo length was no help, because the lengths are set to the
beat and the music correlates there anyway. So the echo was held back until a controlled test.

`examples/echotest` builds two mono mixing-mode songs, each with one 20 ms hit and then 7.7 s of
silence. `echo_on.med` has a normal echo of 200 ms at depth 1; `echo_off.med` has none. Both were
recorded from OctaMEDPlayer ([22](22-emulation.md)). The loudness after the hit, relative to it:

| After the hit | Original, echo on | This player | Original, echo off |
|---|---|---|---|
| +200 ms | 0.51 | 0.50 | 0 |
| +400 ms | 0.27 | 0.25 | 0 |
| +600 ms | 0.15 | 0.12 | 0 |
| +800 ms | 0.08 | 0.06 | 0 |

The original halves every 200 ms, exactly as the code reads. Its slightly higher figures sit on
the recording's noise floor of 0.01 to 0.02 of the hit. So the echo was right all along, and the
batch comparison was what misled: a strong echo smears a song, and the correlation and median
level ratio that [26](26-batch.md) uses are not robust to it. The echo is applied now, and
the stereo separation since [29](29-original-verification.md).

## The cross echo, recorded

Two songs of the corpus were cut down to one hit: every note and command page cleared, one note put
back on track 0 of the first block, and the header, with its echo, left alone. Both were recorded
with `emu/run.sh --fast`, and each repeat was measured by fitting the hit's own first 150 ms to each
side, so 1 is the hit.

*Whiter Than Snow* has a cross echo of 321 ms at depth 1. Its sample 1 was cut to 1200 bytes, which
ends before the first repeat, and the note put on line 24. Track 0 plays on the right:

| | Original, left | Original, right | At | This player, left | This player, right | At |
|---|---:|---:|---:|---:|---:|---:|
| hit | 0.23 | 1.00 | 0 ms | 0 | 1.00 | 0 ms |
| first repeat | 0.50 | 0.12 | 325 | 0.50 | 0 | 324 |
| second | 0.06 | 0.25 | 649 | 0 | 0.25 | 648 |
| third | 0.13 | 0.03 | 973 | 0.13 | 0 | 972 |

The repeats change sides and halve each time, as the code at `0x3F9C` reads. The quieter side is
always 0.23 of the louder, in the hit too, before there is any echo: that is the recording chain
mixing its sides, not the player.

*Evolution '99* has a normal echo of 465 ms at depth 3. Its first repeat is 0.10 at 475 ms and its
second 0.02 at 948, against 0.125 at 469 and 0.015 at 939 here. With `mix_echotype` cleared the
original repeats nothing. The time of the first repeat moved by 5 ms between recordings, which is
the emulator's wandering speed; by the third the two are 3 ms apart.
