<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# 18 — The MIDI pass, and how a byte reaches the wire

**Subject:** `Player_midi.code`, hunk 0: the caller of the third switch, its `0x00`–`0x1F` arms, and
`0x234A`.
**Tool:** `tools/disasm.py`.
**Goal:** finish what [17](17-midi-commands.md) started.

## `0x0F(a5)` is a three-way selector, not a flag

[05](05-row-commands.md) established that the per-line pass accumulates a return value into
`0x0F(a5)` and that a non-zero value suppresses the per-tick pass. In `Player_midi` the same byte
does more:

```
0F04  4a2d000f    tst.b   $f(a5)
0F08  6e0c        bgt.b   $f16        ; positive: skip the channel entirely
0F0A  6706        beq.b   $f12        ; zero:     the ordinary per-tick pass
0F0C  6100063e    bsr.w   $154c       ; negative: the MIDI pass
```

So the third switch is not an extra command range bolted on — it is a **parallel per-tick pass**,
chosen per channel by the sign of that byte. `Player_std`'s equivalent at `0x0DE4` tests `bgt` then
`bne` and skips either way, because it has no second pass to go to.

The consequence for a reimplementation is larger than an extra sixteen commands: **the same command
number means different things depending on whether the channel is playing a MIDI instrument.**
Command `0x0A` is a volume slide in the ordinary pass and Polyphonic Key Pressure in the MIDI one;
`0x0E` is the Paula-only flag command and MIDI pan; `0x04` is vibrato and MIDI modulation.

## The `0x00`–`0x1F` arms

| Cmd | At | Message |
|---|---|---|
| `0x02` | `0x1622` | Pitch bend: subtracts `argument << 3` from the channel's stored bend at `0x3A6(a6)`, floored at zero; an argument of 0 sets the centre value `0x2000` |
| `0x03`, `0x13` | `0x164C` | Pitch bend, absolute: `(argument + 0x80) << 6` |
| `0x04` | `0x16A6` | Control Change **1** — modulation |
| `0x0A` | `0x1680` | **Polyphonic Key Pressure** (`0xA0`), with the note from `0x04(a5)` |
| `0x0D` | `0x1666` | **Channel Pressure** (`0xD0`), two bytes |
| `0x0E` | `0x16AA` | Control Change **10** — pan |
| `0x17` | `0x16A2` | Control Change **7** — volume |
| `0x31`–`0x3F` | `0x1716`+ | Control Change, controller per song — [17](17-midi-commands.md) |

Controllers 1, 7 and 10 are modulation, volume and pan in the MIDI standard, and the player reaches
them by loading exactly those numbers into `d0` before the shared Control Change sender at
`0x16B0`. Nothing about that is inferred; the constants are `moveq #$1`, `moveq #$7`, `moveq #$a`.

Command `0x10` at `0x170A` is not MIDI at all: it reaches `0x2218`, which calls `Forbid()` through
`ExecBase` and appends a word to a sixteen-entry queue at `0x134` of the player globals. A deferred
message queue, not a wire message.

## `0x234A` — onto the wire

Every sender above ends with a byte count in `d0` and a buffer in `a0`, and jumps here:

```
234E  4a2e0148    tst.b   $148(a6)         ; MIDI output enabled at all?
2354  2a780004    movea.l $4.w, a5         ; ExecBase
2362  522d0126    addq.b  #$1, $126(a5)    ; IDNestCnt++ -- Disable()
2358  47f900dff09a  lea.l $dff09a.l, a3    ; INTENA
235E  36bc4000    move.w  #$4000, (a3)     ; clear the master interrupt enable
236A  322bff7e    move.w  -$82(a3), d1     ; 0xDFF018, SERDATR
236E  0801000d    btst.b  #$d, d1          ; TBE: is the transmitter idle?
2374  377c80010002  move.w #$8001, $2(a3)  ; INTENA |= SETCLR|TBE -- kick it
237E  1218        move.b  (a0)+, d1
2380  6a10        bpl.b   $2392            ; a data byte always goes in
2382  b23c00ef    cmp.b   #$ef, d1         ; a status byte in 0x80..0xEF?
2388  b22e010b    cmp.b   $10b(a6), d1     ; same as the last one?
238C  670a        beq.b   $2398            ; then drop it
238E  1d41010b    move.b  d1, $10b(a6)     ; otherwise remember it
2392  12c1        move.b  d1, (a1)+        ; append to the ring
2394  526a0008    addq.w  #$1, $8(a2)      ; and count it
2398  b3ca        cmpa.l  a2, a1
239C  43ee0000    lea.l   $0(a6), a1       ; wrap
```

Three things worth having:

- **MIDI goes out of the Amiga's serial port**, Paula's UART — `0xDFF018` is `SERDATR` and the
  transmit interrupt is armed through `INTENA` at `0xDFF09A`. Not a MIDI library, not a driver.
- **Running status is compressed.** A status byte between `0x80` and `0xEF` that repeats the last
  one sent is dropped, which is legal MIDI and halves the traffic for a stream of note-ons on one
  channel. Status bytes from `0xF0` up are never suppressed, correctly — system messages reset
  running status.
- **The queue update runs with interrupts off**, by bumping `ExecBase->IDNestCnt` and clearing the
  master enable directly rather than calling `Disable()`.

## What routes a channel to the MIDI pass

`0x0FBE` runs once per track per tick, before either dispatch loop, and it is the only thing that
writes the selector:

```
0FBE  4a2d0004    tst.b   $4(a5)
0FC2  6600 0054   bne.w   $1018       ; a MIDI note is held -> MIDI
0FC6  be7c0004    cmp.w   #$4, d7
0FCA  6c00 004c   bge.w   $1018       ; or no Paula voice for this track -> MIDI
0FCE  ...                             ; otherwise the Paula path
1012  422d000f    clr.b   $f(a5)      ; ... which ends by clearing the selector
1018  50ed000f    st.b    $f(a5)      ; the MIDI path sets it to 0xFF
```

So a channel takes the MIDI pass when **either** `0x04(a5)` is non-zero — the MIDI note it is
currently holding — **or** the track index is 4 or above, where Paula has no voice to offer. The
ordinary path clears the selector on its way out.

That makes `0x0F(a5)` two things at once. The per-line pass ORs its handlers' return values into it
([05](05-row-commands.md)) to defer a note, and this routine overwrites it each tick to choose a
pass. A positive value can therefore only come from the per-line pass and `0xFF` only from here,
which is why the three-way test works.

It also settles the channel fields either side of it: `0x03(a5)` is the MIDI channel, written at
`0x0556` as the instrument's channel number less one, and `0x04(a5)` is the MIDI note being held —
which is why `0x0A`, Polyphonic Key Pressure, reads its note from there.

## Not yet done

- The ring buffer's size and where it is allocated; `0x100(a6)` holds its descriptor.
- The serial interrupt handler that drains it.
- Kind 2's RPN sequence from [17](17-midi-commands.md).
- The `0x0522`-equivalent branches out of `Player_midi`'s own note-on.
