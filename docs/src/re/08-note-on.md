<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# 08 — The note-on at `0x0244`

**Subject:** `Player_std.code`, hunk 0, `0x0244`–`0x0496`.
**Tool:** `tools/disasm.py` (see [04](04-disassembly.md)), read by hand.
**Goal:** the routine [07](07-note-trigger.md) stopped at — instrument lookup, period selection,
sample pointers, loop setup.

## Entry

Called from `0x120E` with `d1` = note, `d3` = instrument number, `d7` = track, `a3` = instrument
block, `a5` = channel state. A null `a3` returns immediately.

```
024A  0fc4        bset.b  d7, d4           ; d4 = this channel's DMA bit
024C  206a0018    movea.l $18(a2), a0      ; instrument pointer table
0250  d643        add.w   d3, d3
0252  d643        add.w   d3, d3           ; d3 = instrument * 4
0254  3c03        move.w  d3, d6
0256  dc46        add.w   d6, d6           ; d6 = instrument * 8
0258  2a303000    move.l  (a0, d3.w), d5   ; d5 = instrument data, 0 = nothing to play
0260  d22c02fe    add.b   $2fe(a4), d1     ; + song transpose
0264  d22b0007    add.b   $7(a3), d1       ; + instrument transpose
```

So instruments are addressed two ways at once: a longword pointer table at `0x18(a2)` indexed by
`instrument * 4`, and a parallel table of longword **pairs** at `0x9A0(a6)` indexed by
`instrument * 8`. The second holds the sample's start and end, and is read later.

## Stopping the channel first

Tracks 0–3 only, and skipped entirely when `0x0E(a5)` is non-zero:

```
028A  33c400dff096    move.w  d4, $dff096.l    ; DMACON with bit 15 clear: stop this channel
0290  202d0022        move.l  $22(a5), d0
0298  50e80020        st.b    $20(a0)
029C  42ad002e        clr.l   $2e(a5)
```

There is an escape above it: if `0x55(a5)` is positive **and** the word at `0x04` of the instrument
data is `0xFFFF`, the stop is skipped entirely — an instrument that asks not to be cut off.

`0x2E(a5)` — the field whose non-zero value makes the commit routine in [06](06-tick-commands.md)
call `0x0554` — is cleared here as a longword, so it is armed by note-on and by nothing else seen
so far.

## Note clamping

```
02D2  4a01        tst.b   d1
02D4  6a06        bpl.b   $2dc
02D6  0601000c    addi.b  #$c, d1          ; while negative, add an octave
02DA  60f6        bra.b   $2d2
02DC  b23c003e    cmp.b   #$3e, d1
02E0  6f04        ble.b   $2e6
02E2  0401000c    subi.b  #$c, d1          ; above 0x3E, drop one octave -- once
```

Transposing below zero loops until the note is in range; transposing above `0x3E` subtracts a single
octave and does not re-test. **The two directions are not symmetric**, and a note far enough above
range stays above it.

## Period selection

```
02E6  7806        moveq   #$6, d4          ; sample data starts 6 bytes into the instrument
02E8  43ee17ba    lea.l   $17ba(a6), a1
02EC  142d0009    move.b  $9(a5), d2       ; finetune
02F4  4882        ext.w   d2
02F6  22712000    movea.l (a1, d2.w), a1   ; finetune selects a whole period table
02FA  30280004    move.w  $4(a0), d0       ; instrument type word
```

`0x17BA(a6)` is an array of pointers to period tables, one per finetune value, indexed by
`finetune * 4` — finetune is a **table swap**, not an arithmetic adjustment. The chosen table is
stored in `0x56(a5)`, which is what the per-line `0x03` and the per-tick arpeggio in
[05](05-row-commands.md) and [06](06-tick-commands.md) read.

Bit 5 of the instrument type word adds the longword at `(a0)` to the data offset, but only for
tracks whose number modulo 4 is 1 or 2 — the two middle channels of a four-channel set.

The low nibble of the type word then selects the layout:

- **0**: plain sample. Period is `table[note * 2]`, sample start is the instrument data plus 6.
- **7 and above**: the period table pointer is backed up by `0x30` bytes and the plain path is
  reused.
- **1–6**: a multi-octave layout at `0x0354`. The note is divided by 12 to get an octave, capped at
  5, and five byte tables indexed by type or by octave supply the corrections:

| Table | Length | Indexed by | Values |
|---|---|---|---|
| `0x033B` | 7 | type, capped at 6 | `−18, 0, 6, 12, 18, 24, 30` — a bias into the three below |
| `0x0341` | 7 | type, capped at 6 | `30, 31, 7, 3, 15, 63, 127` — divides the sample length into units |
| `0x03BC` | **36** | `min(octave, 5) + bias` | a left shift applied to the slice length and the loop bounds |
| `0x03E0` | **36** | the same | a multiplier on the slice offset |
| `0x0404` | **36** | the same | added to the note within its octave to pick a period-table entry |

The last three are 36 entries, not 8: **six octaves for each of six layouts**, which is what the
bias selects between. Reading them as 8 would have made every type above 1 index out of bounds.

The arithmetic, with `unit = totalLength / divisor[type]`:

```
offset = unit * multiplier[index]
length = unit << shift[index]
```

**`multiplier[index]` is `(1 << shift[index]) - 1` at all 36 entries.** So each octave starts
exactly where the next one up ends, the octaves tile the buffer, and the shortest slice — the
highest octave — sits at offset zero. Two tables agreeing everywhere is the check that this reading
is right, and `octave_slices_tile_the_sample` in `src/replay.rs` asserts it.

An octave of a multi-octave instrument is therefore a **power-of-two slice** of one buffer, not a
separate sample.

## Sample pointers and the loop

```
0428  d480        add.l   d0, d2           ; d2 = sample start + offset
042C  b684        cmp.l   d4, d3
042E  6204        bhi.b   $434
0430  7600        moveq   #$0, d3          ; an end of 2 or less means no loop
0436  382d000a    move.w  $a(a5), d4       ; the per-line 0x1C value
043A  d084        add.l   d4, d0
043C  b280        cmp.l   d0, d1
043E  6202        bhi.b   $442
0440  9084        sub.l   d4, d0           ; backed off if it would pass the end
```

**This is what the per-line `0x1C` command from [05](05-row-commands.md) actually does**: its
argument, shifted left by 8, is a byte offset into the sample, applied here and silently withdrawn
if it would start past the sample's end.

Then the loop, which turns on bit 0 of a per-instrument flag byte at `0x8A3(a6)`:

```
0448  226d0018    movea.l $18(a5), a1
044C  22c0        move.l  d0, (a1)+        ; AUDxLC = start
0458  08300000    btst.b  #$0, (a0, d4.w)  ; per-instrument loop flag
045E  6616        bne.b   $476
0460  2b7c0400... move.l  #$4000000, $1c(a5)
0468  3b7c0001    move.w  #$1, $20(a5)
046E  9280        sub.l   d0, d1
0470  e289        lsr.l   #$1, d1
0472  32c1        move.w  d1, (a1)+        ; AUDxLEN = (end - start) / 2
```

### The silence buffer, now proven

`0x04000000` is not a literal. Offset `0x0462` is in hunk 0's `HUNK_RELOC32` list with **target hunk
4**, and hunk 4 is the 8-byte chip `HUNK_DATA` whose contents are `0000000000000000`:

```
$ uv run --no-project tools/hunk.py ../Soundstudio/Player_std.code
  4  HUNK_DATA          8 bytes  memf=chip relocs=0
```

[03](03-hunk-layout.md) guessed this was "the classic zero-word silence buffer a Paula channel is
pointed at when idle" and marked it unverified. It is now verified, and the mechanism is more
specific than the guess: a **non-looping** instrument gets its loop registers pointed at that buffer
with a length of one word, so when the one-shot finishes, Paula loops on silence instead of on the
sample.

A looping instrument instead gets `0x1C(a5) = d2` and `0x20(a5) = (loopEnd - loopStart) / 2`, with
`AUDxLEN` set to the distance from the current start to the loop end.

Finally `0x26(a5)` receives the period, and a non-zero `0x55(a5)` diverts to `0x0522`.

## Channel state, added since [07](07-note-trigger.md)

| Offset | Size | Meaning |
|---|---|---|
| `0x0A` | word | sample start offset in bytes, written by the per-line `0x1C` as argument × 256 |
| `0x0E` | byte | non-zero suppresses the channel stop and diverts to `0x04D6` |
| `0x22` | long | pointer used when stopping the channel; `0x20` of it is set to `0xFF` |
| `0x55` | byte | positive value plus an instrument word of `0xFFFF` prevents the note being cut |
| `0x56` | long | period table for the current finetune, chosen at note-on |

## Not yet done

- `0x0522`, reached when `0x55(a5)` is non-zero, and `0x04D6`, reached when `0x0E(a5)` is non-zero.
  Both are branches out of the ordinary path and neither is read.
- The instrument type word at `0x04` of the instrument data is decoded as a bitfield here (bit 5,
  low nibble) but its full definition is unknown, and `0xFFFF` is clearly a special value.
- `0x0554` remains unread; `0x2E(a5)` is now known to be cleared at note-on and nowhere else seen.
- The alternate path at `0x0498`, taken when `0x770(a6)` is non-zero, writes `0xDFF09A` (`INTENA`).
