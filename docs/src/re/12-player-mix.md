<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# 12 — `Player_mix`'s own commands, and its mixer selector

**Subject:** `Player_mix.code`, hunk 0.
**Tool:** `tools/disasm.py`.
**Goal:** the commands only the software mixer implements. A corpus of 679 modules puts `0x2E`
ahead of several commands the replay core already has, so these are not exotic.

## Why these matter

Counted across the corpus, the commands no other player implements are used:

| Command | Uses | Compare |
|---|---|---|
| `0x2E` | **62549** | more than `0x14` (17364) or `0x18` (10205), both of which are implemented |
| `0x20` | 4653 | |
| `0x22` | 800 | |
| `0x2F` | 674 | |
| `0x21` | 253 | |

674 of the 679 modules are `MMD3`, which SoundStudio writes for the mixer whenever a song needs
more than four channels, so "mixer-only" does not mean rare.

## `0x2E` — stereo position

```
416E  be7af9ce    cmp.w   $3b3e(pc), d7      ; track must be below a count
4174  b83c00f0    cmp.b   #$f0, d4
4178  6d12        blt.b   $418c              ; signed: reject below -16
417A  b83c0010    cmp.b   #$10, d4
417E  6e0c        bgt.b   $418c              ; reject above +16
4180  222c020c    move.l  $20c(a4), d1
4188  11847000    move.b  d4, (a0, d7.w)     ; per *track*, not per channel
```

So the argument is a **signed −16…+16**, stored in a per-track byte array at `0x20C(a4)`, and an
out-of-range argument is **ignored rather than clamped** — the same convention as `0x0C` and `0x15`
in [05](05-row-commands.md).

The corpus agrees precisely. The per-track pan fields in the `MMD2`/`MMD3` song header take exactly
the values `−16…+16` and nothing outside, 527 of the 679 modules set at least one of them, and the
two extremes dominate: 920 tracks at `−16` and 882 at `+16` against 2792 centred.

`0x20C(a4)` is referenced twice in the whole code hunk — this write, and a read at `0x3606` in the
mixer selector below. It is consumed, unlike `0x1C`'s table in
[05](05-row-commands.md#the-0x19-contradiction-resolved--by-finding-an-error-in-this-document).

## `0x21` and `0x22` — proportional pitch slide

```
0D08  302d0026    move.w  $26(a5), d0
0D0E  c0c4        mulu.w  d4, d0
0D10  eb88        lsl.l   #$5, d0
0D12  4840        swap    d0                 ; d0 = value * argument * 32 >> 16
0D14  d240        add.w   d0, d1             ; 0x22 subtracts instead
```

The step is **a fraction of the current value**, not a constant, so the slide is even in pitch
rather than in period. That only works because `0x26(a5)` holds a frequency in `Player_mix` and a
period in the hardware players ([09](09-player-diff.md)) — a proportional step on a period would
slide the wrong way and at the wrong rate.

`0x21` clamps at `0xFF` on overflow, `0x22` at `1`.

The replay core implements both. It stores a period where `Player_mix` stores a frequency, so the
fraction is computed the same way and the **sign is flipped**: a proportional step that raises the
pitch subtracts from a period and adds to a frequency.

## `0x2F` — two sub-commands

High nibble `0xE`: `7 − low`, accepted only in `1…6`, stored at `0x219(a4)` and a global. High
nibble `0xD`: a signed four-bit value, accepted only in `−4…+4`, stored at `0x21C(a4)`. Both are
mixer-wide settings rather than per-channel. **What they control is not established**; their
position and ranges suit echo depth and stereo separation, which is a guess and is recorded as one.

## `0x20` — nudge the play position

Per-line at `0x0AD0`: an argument of zero sets bit 6 of `0x0C(a5)`.

Per-tick at `0x0F76`, on tick 0 only, it sign-extends the argument and reaches `0x414C`:

```
4152  206d0014    movea.l $14(a5), a0      ; the voice
4156  22280008    move.l  $8(a0), d1       ; current play position
415A  e140        asl.w   #$8, d0
415C  48c0        ext.l   d0               ; argument * 256, signed
415E  d280        add.l   d0, d1
4160  6b0a        bmi.b   $416c            ; refuse to go before the start
4162  b2a8001c    cmp.l   $1c(a0), d1      ; or past the end
4166  6404        bcc.b   $416c
4168  21410008    move.l  d1, $8(a0)
```

So it moves the voice's play position by `argument × 256`, forwards or backwards, and does nothing
at all if the result would leave the sample.

**Not implemented.** `0x8(a0)` is the mixer's own position, and whether its unit is a byte offset
or a fixed-point fraction depends on the inner loops, which are unread. A factor of 65536 either
way is the difference between a useful nudge and nonsense, so the command waits rather than being
guessed at — despite 4653 uses in the corpus.

## The mixer selector

`0x3606` is inside the routine that chooses which inner loop a voice uses, and it settles what
[03](03-hunk-layout.md) found and [04](04-disassembly.md) could only suspect: the 70-entry
code-pointer table at `0x37BE` is **the mixing-routine table**.

The selector reads this track's pan byte and picks a descriptor block by case:

| Pan | Block |
|---|---|
| `0xF0` (−16) | `0x3806` — hard left |
| `0x10` (+16) | `0x381E` — hard right |
| `0` | `0x3836` — centre |
| anything else | `0x37EE` — panned |

with further blocks at `0x37BE`, `0x37D6` and `0x384E` chosen by a negative voice index, a global
at `0x3B40`, and bit 2 of `0x38(a0)`. Each block is `0x18` bytes: a routine address at `(a1)`, and
two more at `+8` and `+0x10` that are written to `0x18(a0)` and `0x48(a0)` — **swapped** when bit 3
of `0x38(a0)` is set, which is a stereo swap, with another variant under bit 4.

So the mixer has a specialised inner loop per panning case rather than one general one.

## Not yet done

- **The inner loops themselves.** Interpolation, volume scaling, clipping and echo all live behind
  that table, and none of it is read. This entry stops at the selector.
- The gain law. A pan of `+4` has a descriptor but nothing here says what amplitude the two sides
  get, so the replay core uses a linear law and says so.
- `0x2F`'s two settings, `0x20`'s two destinations, and the flags in `0x38(a0)`.
- Commands `0x17`, `0x23`, `0x25`, `0x2C` and `0x2D` appear in the corpus and are in no player's
  table read so far.
