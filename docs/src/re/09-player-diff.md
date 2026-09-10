<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# 09 — Diffing the four players, handler by handler

**Subject:** the wide command switches of all four overlays.
**Tool:** `tools/diffplayers.py` (this repository).
**Goal:** entries [05](05-row-commands.md) through [08](08-note-on.md) describe `Player_std` alone.
Before any of that can become normative, the other three players have to agree — or the
disagreements have to be named.

## Method

Each command's handler is walked from its jump-table entry to its first unconditional exit, and the
text is normalised before comparison:

- **Jump targets and pc-relative operands become `@`.** They encode where the code sits, not what it
  does. `$2FF(a4)` is deliberately *not* normalised — a register offset is state layout, and a
  difference there is a real difference worth seeing.
- A second pass additionally erases `a6` offsets. When two handlers match only under that pass they
  are reported as `layout`: same instructions, different address for the player's globals.

Two traps, both hit:

- **`btst` starts with a `b`.** Selecting branches by mnemonic prefix also caught `btst`, `bset`,
  `bclr` and `bchg`, which normalised the `$2FF(a4)` flag test into `@(a4)` and hid exactly the
  differences being looked for. Branches are selected by capstone's `CS_GRP_JUMP` instead.
- **`Player_midi` has a *third* wide switch.** Classifying switches by "has `0x0B` → per-line, else
  per-tick" silently merged it into the per-tick results and produced a screenful of phantom
  differences at commands `0x31`–`0x3F`. The per-line switch is still identified by `0x0B`, but only
  the first remaining switch becomes `tick`; anything further is reported separately.

## Result

```
$ uv run tools/diffplayers.py ../Soundstudio
```

Of the commands `Player_std` implements, **most are byte-identical in the other three**, and most of
the rest differ only in where the globals live. The genuine differences:

| Pass | Cmd | `Player_8` | `Player_mix` | `Player_midi` |
|---|---|---|---|---|
| line | `0x03` | differs | differs | same |
| line | `0x08` | differs | differs | same |
| line | `0x0B` | same | differs | same |
| line | `0x0C` | differs | same | same |
| line | `0x0E` | **absent** | differs | same |
| line | `0x1C` | **absent** | differs | layout |
| line | `0x20`, `0x2E`, `0x2F` | absent | **only here** | absent |
| tick | `0x01`, `0x02`, `0x03`, `0x11`, `0x12` | same | differs | same |
| tick | `0x04` | differs | differs | same |
| tick | `0x0C` | **absent** | same | same |
| tick | `0x10` | **absent** | same | **only here** |
| tick | `0x20`, `0x21`, `0x22` | absent | **only here** | absent |

### `Player_midi` is `Player_std` with a different output stage — now proven

Every command the two share is identical once `a6` offsets are allowed to move, with a single
exception. [03](03-hunk-layout.md) inferred a shared core from matching hunk sizes and called it
unproven; it is proven now, at instruction level, and asserted by the self-check:

```
ok Player_midi matches Player_std on 34 shared commands
```

The exception is the per-tick `0x10`, a bare `rts` in `Player_std` and `Player_mix` — one of the two
dead arms from [06](06-tick-commands.md) — which `Player_midi` actually implements.

`Player_midi`'s third switch is its MIDI command set. Per-tick `0x01` there builds a pitch-bend
message: a 14-bit value clamped to `0x3FFF`, `ori.b #$e0` for the status byte, split into two
seven-bit halves into a three-byte buffer at `0x14E(a6)`.

### `Player_mix` slides in the period domain over a frequency

The five pitch commands differ for one reason, visible in `0x01`:

```
move.l  #$369e99, d1        ; 3579545 -- the NTSC Paula clock
move.l  d1, d0
tst.w   $26(a5)
beq.b   @
divu.w  $26(a5), d0         ; clock / value  ->  period
sub.w   d4, d0              ; slide the period, exactly as Player_std does
beq.b   @
divu.w  d0, d1              ; clock / period ->  back again
move.w  d1, $26(a5)
```

So `0x26(a5)` holds a **frequency** in `Player_mix` where it holds an Amiga period in the hardware
players, and every pitch slide round-trips through the clock constant to keep the period-domain
arithmetic. The musical result is the same; the stored quantity is not. A specification cannot call
`0x26(a5)` "the period".

The clock baked in is **NTSC** (3579545), not PAL. Why a software mixer uses it at all, and whether
`Player_std`'s `0x04(a6)` clock constant is the PAL one, is not established.

### `Player_8` routes volume somewhere else

Per-line `0x0C` in `Player_8` has no bit-7 instrument-default-volume path at all, and instead of
writing the channel volume at `0x02(a5)` it writes through a pointer:

```
movea.l $18(a5), a0
movea.l $8(a0), a0
move.b  d4, (a0)
```

`0x18(a5)` is the Paula register block in `Player_std` ([07](07-note-trigger.md)); in `Player_8` it
is something with a pointer at offset 8. The two players do not share that field's meaning, so the
channel state map in [06](06-tick-commands.md) is `Player_std`'s alone until each field is
re-established per player.

## What this means for the specification

- The ~30 commands marked `same` or `layout` across all four players can be specified once.
- Pitch must be specified as an abstract quantity with a documented mapping, not as an Amiga period.
- `0x0E`, `0x1C`, `0x0C` and the `0x20`+ range are player-specific and must be marked as such.
- Channel state offsets stay out of any specification: they are `Player_std`'s.

## Not yet done

- The `Player_8` and `Player_mix` differences at line `0x03`, `0x08` and tick `0x04` are reported by
  the tool but were not read; only `0x0C` and the pitch family were.
- `Player_mix`'s `0x20`–`0x22`, `0x2E`, `0x2F` and `Player_midi`'s third switch are unread beyond
  the one pitch-bend example.
- The 16-entry sub-command switches from [04](04-disassembly.md) are excluded from this comparison.
- Whether `Player_midi`'s third switch really extends to `0x3F`, or whether the bound rule
  over-reads it, is still open from [04](04-disassembly.md).
