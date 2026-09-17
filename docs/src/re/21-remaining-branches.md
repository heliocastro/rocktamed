<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# 21 — The last unread branches

**Subject:** the branches earlier entries left open, and the three cross-player divergences
[09](09-player-diff.md) reported without reading.
**Tool:** `tools/disasm.py`, `tools/diffplayers.py`.
**Goal:** finish Phase 2's disassembly targets.

## `0x770(a6)` selects a deferred output mode

Three sites test it, and none of the four overlays ever writes it, so it is set by the editor:

| Site | Ordinary path | With `0x770(a6)` set |
|---|---|---|
| `0x0442` | note-on writes Paula's registers | `0x0498` |
| `0x06DA` | the synthetic waveform select writes `AUDxLEN`/`AUDxLC` | `0x0836` |
| `0x12B4` | DMA start writes `DMACON` | `0x12E0` |

The alternate note-on path shows the shape:

```
0498  206d0022    movea.l $22(a5), a0        ; a per-channel object, not Paula
049C  3828001c    move.w  $1c(a0), d4        ; an interrupt mask
04A0  33c400dff09a  move.w d4, $dff09a.l     ; INTENA
04A6  896e0010    or.w    d4, $10(a6)        ; remember which channels are pending
04AA  50e8001f    st.b    $1f(a0)
```

and `0x12E0` is the other half: it walks the channel pointer table, and for every bit set in
`0x10(a6)` follows `0x22(a1)` and calls `0x13DE` with the custom-chip base in `a0`. `0x13DE` then
writes `INTREQ`, toggles a flag at `0x1E(a1)`, picks one of **two** sample pointers at `0x10(a1)`
and `0x14(a1)`, and hands it to the channel's register base at `0x18(a1)`.

So `0x770(a6)` switches the player from poking Paula directly to **queuing work for an interrupt
handler over a pair of alternating buffers**. That is the shape of a streaming or software-driven
mode, and it explains why `0x22(a5)` exists alongside `0x18(a5)`: one is the double-buffer
descriptor, the other the registers themselves.

The handler that consumes the queue is not in this overlay.

## `0x2FF(a4)` has exactly three live bits

Counting every bit operation on the song flags byte across `Player_std`: `btst #0` once, `btst #4`
once, `btst #5` six times, plus the `bset`/`bclr` pair on bit 0 from the audio-filter commands.
**No other bit is ever tested.** So the specification's three — filter, hexadecimal volumes, and
slide-suppression on tick 0 — are not a partial list; they are all of them, as far as replay is
concerned.

## The three divergences, read

[09](09-player-diff.md) reported these from the diff tool without reading them. Two are not
behavioural differences at all.

**Tick `0x04`, vibrato.** `Player_8` differs from `Player_std` in one instruction: it reads the
sine table with absolute addressing where `Player_std` uses `lea` and an index. Same arithmetic,
same result. `Player_mix` is identical up to the sine lookup and then continues into the
`0x369E99` frequency conversion, because its pitch field is a frequency
([09](09-player-diff.md)) — a real difference of representation, not of intent.

**Line `0x03`, portamento target.** The bodies match; `Player_std` guards the track against a
literal 4, `Player_mix` against its configured voice count, and `Player_8` does not guard at all
because every track it accepts has a voice ([13](13-track-table.md)).

**Line `0x08`.** This one *is* behavioural. `Player_std` and `Player_mix` split the argument into
two nibbles, high into `0x07(a5)` and low into `0x06(a5)`, differing only in instruction order.
`Player_8` keeps the low nibble and **discards the high one entirely**:

```
Player_std      Player_8
move.b d4, d0   andi.b #$f, d4
lsr.b  #$4, d4  move.b d4, $6(a5)
andi.b #$f, d0  moveq  #$0, d0
move.b d4, $7(a5)
move.b d0, $6(a5)
```

So whatever `0x07(a5)` does, the 5–8 channel player does not do it.

## Not yet done

- The interrupt handler behind `0x770(a6)`, which is outside the overlays.
- What `0x07(a5)` is for, which would explain what `Player_8` gives up.
