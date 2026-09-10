<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# 07 — Note triggering, the `0x0F` argument family, and Paula

**Subject:** `Player_std.code`, hunk 0, `0x11E2` and the routines around it — `0x1218`–`0x1278`,
`0x127A`, `0x1292`, `0x12AE`.
**Tool:** `tools/disasm.py` (see [04](04-disassembly.md)), read by hand.
**Goal:** the routine both `0x1F` and `0x0F` jump to, and with it the rest of the `0x0F` command,
the remaining Paula register offsets, and the audio-filter control.

Continues [06](06-tick-commands.md).

## The trigger at `0x11E2`

```
11E2  7200        moveq   #$0, d1
11E4  122d000d    move.b  $d(a5), d1
11E8  672c        beq.b   $1216            ; no note on this line: nothing to trigger
11EA  102d0005    move.b  $5(a5), d0
11EE  6b04        bmi.b   $11f4
11F0  d003        add.b   d3, d0           ; armed: advance by the current tick
11F2  6008        bra.b   $11fc
11F4  102d0006    move.b  $6(a5), d0       ; unarmed: reload from the delay field
11F8  6602        bne.b   $11fc
11FA  50c0        st.b    d0               ; a zero reload becomes 0xFF
11FC  1b400005    move.b  d0, $5(a5)
1200  48e71250    movem.l d3/d6/a1/a3, -(a7)
1204  7600        moveq   #$0, d3
1206  162d0001    move.b  $1(a5), d3       ; instrument number
120A  266d0010    movea.l $10(a5), a3      ; instrument block
120E  6100f034    bsr.w   $244             ; the actual note-on
1212  4cdf0a48    movem.l (a7)+, d3/d6/a1/a3
```

Two things this settles:

- **`0x0D(a5)` being zero means "no note", and it is checked here, not by the callers.** Every
  retrigger path can therefore fire unconditionally and be filtered at one place.
- **`0x05(a5)` and `0x06(a5)` are a running counter and its reload**, and `0xFF` is the "not armed"
  value — the same `0xFF`-as-sentinel convention the tremolo volume uses in
  [06](06-tick-commands.md). The per-line `0x1F` at `0x0BB4` primes `0x05` from `0x06` with exactly
  this substitution, which is why the two agree.

The trigger saves `d3/d6/a1/a3` around the call, so `0x0244` clobbers them. `0x0244` is the real
note-on and is **not read yet**; it takes the instrument number in `d3` and an instrument block
pointer in `a3` from `0x10(a5)`.

## The rest of the `0x0F` command

[05](05-row-commands.md) covered `0x0F` on the line pass and [06](06-tick-commands.md) its `0xF1`,
`0xF2` and the start of `0xF3`. The tail completes the family:

| Argument | At | When it triggers |
|---|---|---|
| `0xF1`, `0xF2` | `0x11B6`, `0x11C4` | tick 3 exactly |
| `0xF3` | `0x11D8` | every **even** tick after tick 0 — `d3 != 0 && (d3 & 1) == 0` |
| `0xF4` | `0x1218` | tick `== ticksPerLine / 3`, integer division of `0x301(a4)` |
| `0xF5` | `0x122E` | tick `== 2 * (ticksPerLine / 3)`, the doubling applied after the division |
| `0xF7` | `0x1246` | never — an explicit `rts`, a reserved argument rather than a missing one |
| `0xF8` | `0x126A` | not a trigger: audio filter **off** |
| `0xF9` | `0x125A` | not a trigger: audio filter **on** |

`0xF4` and `0xF5` divide first and double after, so at 6 ticks per line they fire at ticks 2 and 4,
but at 8 ticks per line they fire at 2 and 4 as well — not 2 and 5. The rounding is in the file.

## The audio filter is real hardware

```
126A  08f9000100bfe001    bset.b  #$1, $bfe001.l     ; 0xF8: filter off
1272  08ac000002ff        bclr.b  #$0, $2ff(a4)
125A  08b9000100bfe001    bclr.b  #$1, $bfe001.l     ; 0xF9: filter on
1262  08ec000002ff        bset.b  #$0, $2ff(a4)
```

`0xBFE001` is CIA-A port A; bit 1 drives the Amiga's low-pass filter, and it is **active low** —
clearing the bit switches the filter on. The player mirrors the state into bit 0 of the song
settings at `0x2FF(a4)`, so that byte carries at least two independent flags: bit 0 the filter, bit
5 the tick-0 slide suppression from [06](06-tick-commands.md).

## The Paula register block, completed

Three separate routines write through `0x18(a5)`, and between them they fix the whole layout:

| Offset | Register | Written by |
|---|---|---|
| `0x00` | `AUDxLC`, loop start pointer | `0x12A2`, from `0x1C(a5)` |
| `0x04` | `AUDxLEN`, loop length in words | `0x12A6`, from `0x20(a5)` |
| `0x06` | `AUDxPER`, period | `0x1196`, from the commit routine |
| `0x08` | `AUDxVOL`, volume | `0x11B0`, from the commit routine |

## Starting DMA, with raster-timed delays

`0x12AE` starts the channels named by the mask in `0x0E(a6)`:

```
12BE  08c0000f    bset.b  #$f, d0            ; DMACON SET/CLR
12C2  7250        moveq   #$50, d1
12C4  d241        add.w   d1, d1             ; 160
12C6  61b2        bsr.b   $127a              ; wait
12C8  33c000dff096  move.w d0, $dff096.l     ; DMACON
12CE  7250        moveq   #$50, d1
12D0  61a8        bsr.b   $127a              ; wait again
12D2  43ee0656    lea.l   $656(a6), a1
12D6  61ba        bsr.b   $1292              ; then set the loop registers, four times
```

The wait at `0x127A` polls `0xDFF007` — the low byte of `VHPOSR` — and counts `d1 + 1` changes:

```
127C  103900dff007    move.b  $dff007.l, d0
1282  b03900dff007    cmp.b   $dff007.l, d0
1288  67f8            beq.b   $1282
128A  51c9fff0        dbra    d1, $127c
```

So the sequence is: wait 161 raster steps, enable DMA, wait 81, then point each started channel at
its loop. That is the standard one-shot-then-loop handoff, and **the delays are counted in raster
position, not in ticks or cycles** — a reimplementation has to reproduce the *effect* (one buffer
plays once before the loop takes over), not the timing.

`0x1292` skips a channel whose `0x1C(a5)` is zero, so an instrument with no loop simply never gets
its loop registers rewritten.

There is a second path: `0x12AE` first tests `0x770(a6)` and diverts to `0x12E0` when it is
non-zero, reading a different mask from `0x10(a6)`. Not read.

## Channel state, added since [06](06-tick-commands.md)

| Offset | Size | Meaning |
|---|---|---|
| `0x05` | byte | retrigger counter; `0xFF` means not armed |
| `0x06` | byte | retrigger reload; zero reloads as `0xFF` |
| `0x10` | long | pointer to the instrument block, passed to `0x0244` |
| `0x1C` | long | loop start pointer, written to `AUDxLC`; zero means no loop |
| `0x20` | word | loop length in words, written to `AUDxLEN` |

## Not yet done

- **`0x0244`, the note-on itself, is unread.** It is now the single biggest gap: instrument
  selection, sample pointer, period table and loop setup all live behind it, and it is what fills
  the remaining hole between `0x20` and `0x26` in the channel block.
- The alternate DMA path at `0x12E0`, and the meaning of `0x770(a6)` that selects it.
- `0x0554`, still unread, still called from the commit path.
- Bits of `0x2FF(a4)` other than 0 and 5.
- Whether the other three players share `0x11E2`'s contract; `Player_midi` in particular cannot be
  writing `AUDxPER`.
