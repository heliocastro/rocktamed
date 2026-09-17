<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# 16 — What the players do not do

**Subject:** all four overlays, checked against the 679-module corpus.
**Tools:** `tools/diffplayers.py`, `examples/survey.rs`.
**Goal:** the opposite question to every entry so far — not what a command does, but which commands
do nothing, and which the music uses that no player implements at all.

## Coverage: the command set is essentially complete

The corpus uses about 1.7 million commands. Cross-referencing every command number against the
handler tables of all four players:

| Situation | Command numbers | Uses |
|---|---|---|
| A handler in some player | `0x01`–`0x22`, `0x2E`, `0x2F`, `0x3E` | ~1.7 million |
| **No handler anywhere** | `0x23`, `0x25`, `0x2C`, `0x2D` | **35** |

Thirty-five uses out of 1.7 million have no implementation in any shipped player. Whatever those
four commands were, the replay does not act on them, and a reimplementation that ignores them is
not missing anything the original does.

## Commands above `0x3F` are masked, deliberately

The corpus also contains command bytes that cannot be commands: `0x40`, `0x60`, `0xA0`, `0xB1`,
`0xB2`, `0xC0`, `0xCA`, `0xCC`, `0xE0`, `0xFD`. The per-line pass masks the command to six bits and
the per-tick pass to five ([05](05-row-commands.md)), and every one of those bytes masks onto a
command that **does** have a handler:

| Byte | Masks to | Implemented by |
|---|---|---|
| `0x40`, `0xC0` | `0x00` | all four |
| `0x60`, `0xA0`, `0xE0` | `0x20` | `Player_mix` |
| `0xCA` | `0x0A` | all four |
| `0xCC` | `0x0C` | all four |
| `0xB1` | `0x31` | `Player_midi` |
| `0xB2` | `0x32` | `Player_midi` |
| `0xFD` | `0x3D` | `Player_midi` |

So the high bits are not corruption and the mask is not a safety net: it is how the format stores
something else in the same byte. Note where the masked values land — `0x31`, `0x32`, `0x3D` and
`0x3E` are all in `Player_midi`'s third switch, which places the **MIDI command set at
`0x30`–`0x3F`**.

## Three commands that write to nothing

`0x3B(a5)` and `0x39(a5)` are the reload values for the two wait counters a synthetic instrument's
programs use — `0x3D(a5)` for the waveform program and `0x3C(a5)` for the volume program
([10](10-synth.md)). Four sites write them:

| Site | Writer |
|---|---|
| volume program `0xA` | `0x3B(a5)` — and clears the waveform program's counter |
| waveform program `0xA` | `0x39(a5)` — and clears the volume program's counter |
| per-line `0x0E` | `0x3B(a5)`, plus bit 0 of `0x0C(a5)` |
| note-on | `0x39(a5)` from `0x5C(a5)` |

**Nothing reads either of them.** Not in `Player_std`, not in `Player_mix`, not in `Player_midi`;
`Player_8` does not touch them at all. Only the *counters* are read, and only the clears have an
effect — so the cross-program `0xA` commands stall the other program without being able to say for
how long, and the per-line `0x0E` stores a value that is discarded.

That is the same shape as `0x1C`'s per-instrument table in
[05](05-row-commands.md#the-0x19-contradiction-resolved--by-finding-an-error-in-this-document),
which `Player_std` writes and only `Player_midi` reads — except here *no* player reads. The values
are presumably for the editor's display, which is outside these files.

`tools/diffplayers.py --selfcheck` asserts it: across all four overlays, neither field ever appears
anywhere but as the destination of a move. A future reading that claims one of them matters will
break a test.

## Not yet done

- What `0x23`, `0x25`, `0x2C` and `0x2D` were meant to be. Thirty-five uses is enough to say
  composers typed them and not enough to infer intent.
- What the high bits of a command byte carry, given the mask is deliberate.
- `Player_midi`'s `0x30`–`0x3F` set beyond the one pitch-bend example in [09](09-player-diff.md).
