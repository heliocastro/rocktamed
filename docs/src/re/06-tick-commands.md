<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# 06 — The per-tick command handlers of `Player_std`

**Subject:** `Player_std.code`, hunk 0, the 21 live arms of the switch at `0x0EF6`, and the routine
at `0x1174` they all feed.
**Tool:** `tools/disasm.py` (see [04](04-disassembly.md)), read by hand.
**Goal:** the second half of the command set, and — because these handlers are the ones that
actually touch the hardware — the layout of the per-channel state block.

Continues [05](05-row-commands.md), which covered the per-line pass and established the ordering
between the two.

## Calling convention

Same as the per-line pass, with one addition and one narrowing:

| Register | Meaning |
|---|---|
| `d0` | command number, masked to `0x1F` — five bits here, six in the per-line pass |
| `d3` | **tick number within the line**, loaded from `0x32(a2)` at `0x0D9A` |
| `d4` | command argument byte |
| `a5` | per-channel state block |
| `a4` | song-wide settings |

Nothing returns a value. The handlers write to the channel state; a separate pass commits it.

## One flag governs tick-zero behaviour

Almost every sliding command opens with the same three instructions:

```
0F3A  4a03            tst.b   d3
0F3C  6608            bne.b   $f46            ; any tick but the first: always slide
0F3E  082c000502ff    btst.b  #$5, $2ff(a4)
0F44  6614            bne.b   $f5a            ; first tick: slide only if the flag is clear
```

**Bit 5 of `0x2FF(a4)` suppresses sliding on tick 0.** The volume-slide arm at `0x10B8` tests the
same bit with the opposite branch and reaches the same conclusion, so the polarity is confirmed from
two independent sites rather than assumed from one.

## The handlers

Grouped by what they do rather than by number, because several share code.

### Pitch

| Cmd | At | Behaviour |
|---|---|---|
| `0x01` | `0x0F3A` | Period `0x26(a5)` **minus** the argument, floored at `0x71`. Slide up. The floor is the only clamp on any pitch slide here. |
| `0x02` | `0x0F66` | Period plus the argument. No ceiling. Slide down. |
| `0x11` | `0x0F5C` | Tick 0 **only**, period minus the argument, **no floor**. Fine slide up. |
| `0x12` | `0x0F78` | Tick 0 only, period plus the argument. Fine slide down. |
| `0x03` | `0x10F0` | Tone portamento. Steps `0x26(a5)` towards the target `0x28(a5)` by `0x5A(a5)` — both set by the per-line `0x03` — and on arrival stores the target exactly and **clears `0x28(a5)`**, disarming itself. A zero target does nothing. |
| `0x00` | `0x0F82` | Arpeggio. `d3 mod 3` selects the offset: remainder 0 takes the argument's **high** nibble, remainder 1 the low nibble, remainder 2 zero. Note number `(a5) - 1` plus song transpose `0x2FE(a4)` plus instrument transpose `0x08(a5)` indexes the period table at `0x56(a5)`; the *difference* between the base period and the offset period is stored in `0x6E(a5)`. A zero argument does nothing. |

### Vibrato and tremolo

Both read the same 32-byte signed sine table at `0x0814` — `0, 25, 49, 71, 90, 106, 117, 125, 127,
125, …` and its negative half — and both split the argument into speed and depth on tick 0 only.
They differ in every scaling factor, which is worth stating precisely because the asymmetry looks
like a bug and is not:

| | Vibrato (`0x04`, `0x14`, and `0x06`) | Tremolo (`0x07`) |
|---|---|---|
| position field | `0x66(a5)` | `0x67(a5)` |
| index | `position >> 2`, masked `0x1F` | `position >> 3`, masked `0x1F` |
| speed | `(arg & 0xF0) >> 3`, masked `0x3E`, into `0x2B(a5)` | `(arg & 0xF0) >> 2`, masked `0x3E`, into `0x6A(a5)` |
| depth | `arg & 0x0F`, into `0x2C(a5)` | `arg & 0x0F`, into `0x68(a5)` |
| scaling | `(sine * depth) >> 0x2A(a5)`, arithmetic | `(sine * depth) >> 7`, arithmetic |
| output | `0x6C(a5)`, a period offset | `0x6B(a5)`, a finished volume |

`0x04` and `0x14` are the **same handler** reached through different front doors: `0x04` at `0x0FD0`
sets the shift `0x2A(a5)` to 5, `0x14` at `0x0FC8` sets it to 6, and both fall into the shared body.
One is half the depth of the other. `0x06` at `0x1026` is vibrato plus a volume slide: it calls the
volume-slide core and then jumps into the vibrato body.

Tremolo adds its result to the channel volume `0x02(a5)` and clamps to `0…0x40` before storing, so
`0x6B(a5)` holds a ready-to-use volume, not an offset.

`0x13` at `0x112A` writes the **negated** argument straight into the vibrato output `0x6C(a5)`, but
only while `d3 < 3` — a fixed downward pitch offset for the first three ticks of the line.

### Volume

The core at `0x1090`: if the argument's high nibble is zero, subtract the whole argument from
`0x02(a5)` and floor at 0; otherwise add the high nibble and ceiling at `0x40`. Down therefore uses
all eight bits and up only four — harmless, since a value reaching the down path has a zero high
nibble anyway.

| Cmd | At | Behaviour |
|---|---|---|
| `0x0A`, `0x0D` | `0x10B8` | The core, subject to the tick-0 flag. Two command numbers, one handler, no difference between them. |
| `0x05` | `0x10C6` | Volume slide, then a jump into the portamento body at `0x10FC`. |
| `0x1A` | `0x10D8` | Tick 0 only: add the argument, ceiling `0x40`. Fine volume up. |
| `0x1B` | `0x10E4` | Tick 0 only: subtract the argument, floor 0. Fine volume down. |
| `0x18` | `0x1144` | When `d3` equals the argument exactly, clear `0x02(a5)`. Note cut — and it is an equality test, so a cut tick beyond the line's tick count never fires. |

### Retriggering

| Cmd | At | Behaviour |
|---|---|---|
| `0x1F` | `0x114E` | High nibble non-zero: do nothing before that tick, trigger the note at exactly that tick. Otherwise low nibble non-zero: trigger whenever `d3 mod low == 0`. Note delay and retrigger, the tick-side counterpart of the per-line `0x1F`. |
| `0x0F` | `0x11B6` | Only the `0xF1`, `0xF2`, `0xF3` arguments do anything: `0xF1` and `0xF2` trigger at tick 3, `0xF3` computes from `d3`. The "play the note more than once in a line" family. |

### Two commands that do nothing

`0x0C` at `0x1138` returns on any tick but the first, and on tick 0 executes
`move.b $2(a5), d1` — loading a register the caller never reads — and returns. `0x10` at `0x1142`
is a bare `rts`. Both occupy a non-default table slot while being **indistinguishable from the
default arm**. `Player_8` omits exactly these two from its own tick table, which corroborates that
they are dead rather than subtly different.

## The commit routine, and what it reveals

Every handler above only mutates state. The loop at `0x0E08` then calls `0x1174` once per channel,
and that routine is where the hardware is written:

```
1174  3a2d0026    move.w  $26(a5), d5      ; base period
1186  da6d006c    add.w   $6c(a5), d5      ; + vibrato
118A  9a6d006e    sub.w   $6e(a5), d5      ; - arpeggio
118E  42ad006c    clr.l   $6c(a5)          ; clears BOTH offsets in one longword
1192  206d0018    movea.l $18(a5), a0      ; a0 = this channel's Paula registers
1196  31450006    move.w  d5, $6(a0)       ; AUDxPER
119C  102d006b    move.b  $6b(a5), d0      ; tremolo volume, 0xFF when unused
11A0  6a04        bpl.b   $11a6
11A2  102d0002    move.b  $2(a5), d0       ; otherwise the plain channel volume
11A6  50ed006b    st.b    $6b(a5)          ; re-arm the "unused" marker
11AA  c0ed0070    mulu.w  $70(a5), d0      ; scale
11AE  e048        lsr.w   #$8, d0
11B0  31400008    move.w  d0, $8(a0)       ; AUDxVOL
```

Three things fall out of this that no handler states on its own:

- **Vibrato adds and arpeggio subtracts**, and both offsets are consumed and cleared every tick by
  a single `clr.l` — which is only correct because `0x6C` and `0x6E` are adjacent and in that order.
- **`0x6B(a5)` uses `0xFF` as its "no tremolo this tick" marker**, is consumed once, and is
  immediately re-armed. A tremolo value of `0xFF` is unrepresentable, which is why the clamp to
  `0x40` matters.
- Offsets `6` and `8` from `0x18(a5)` are `AUDxPER` and `AUDxVOL`, so **`0x18(a5)` is a pointer to
  the channel's Paula register block**.

## Channel state, as far as it is established

Every offset below is read or written by code quoted in this entry or in [05](05-row-commands.md).
This is a partial map of one player's state block, not a specification.

| Offset | Size | Meaning |
|---|---|---|
| `0x00` | byte | current note number |
| `0x01` | byte | instrument number |
| `0x02` | byte | channel volume, `0…0x40` |
| `0x05`–`0x07` | bytes | note-delay and retrigger counters, written by the per-line `0x08` and `0x1F` |
| `0x08` | byte | instrument transpose |
| `0x09` | byte | finetune, signed |
| `0x0A` | word | set by the per-line `0x1C`, argument in the high byte |
| `0x0C` | byte | flag bits; bit 0 set by the per-line `0x0E` |
| `0x0D` | byte | note number used by the per-line `0x03` and `0x0F`/`0xFD` |
| `0x0F` | byte | "note suppressed" flag; gate between the two passes |
| `0x18` | long | pointer to the channel's Paula registers |
| `0x26` | word | current period |
| `0x28` | word | portamento target period, cleared on arrival |
| `0x2A` | byte | vibrato depth shift, 5 or 6 |
| `0x2B` | byte | vibrato speed |
| `0x2C` | word | vibrato depth |
| `0x2E` | long | non-zero triggers the call to `0x0554` before the commit |
| `0x3B` | byte | argument of the per-line `0x0E` |
| `0x56` | long | pointer to this instrument's period table |
| `0x5A` | byte | portamento speed |
| `0x66` | byte | vibrato position |
| `0x67` | byte | tremolo position |
| `0x68` | word | tremolo depth |
| `0x6A` | byte | tremolo speed |
| `0x6B` | byte | tremolo volume, `0xFF` when unused |
| `0x6C` | word | vibrato period offset, cleared every tick |
| `0x6E` | word | arpeggio period offset, cleared every tick |
| `0x70` | word | volume scale, applied as `volume * scale >> 8` |

## Not yet done

- The trigger routine at `0x11E2`, which `0x1F` and `0x0F` jump to, has not been read. It is where
  note-on lives, and therefore where the instrument, sample pointer and loop are set up.
- `0x0554`, called from the commit path when `0x2E(a5)` is non-zero, is unread. The name of that
  field is unknown; the synth-instrument path is the obvious guess and is **not evidence**.
- `0x0F` argument `0xF3` continues past `0x11D8` and was not followed.
- The gap between `0x2E` and `0x3B`, and everything between `0x3B` and `0x56`, is unaccounted for.
- The equivalent handlers in the other three players have not been diffed.
- Still nothing in `spec/`: this is one player's state block, unverified against the others.
