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

## Not yet done

- The delay length, which needs the packed editor.
- The second echo path at `0x3F9C`, taken when the mode byte is 2.
- What separation actually does at `0x4084`.
