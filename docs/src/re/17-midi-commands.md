<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# 17 — `Player_midi`'s command set at `0x30`–`0x3F`

**Subject:** `Player_midi.code`, hunk 0, the third wide switch at `0x1552`.
**Tool:** `tools/disasm.py`.
**Goal:** the set [16](16-write-only.md) located but did not read. Real modules reach it: command
bytes `0xB1`, `0xB2` and `0xFD` mask onto `0x31`, `0x32` and `0x3D`.

## Fifteen commands, one routine

The arms for `0x31` through `0x3F` sit four bytes apart at `0x1716`–`0x174E`, and each is two
instructions:

```
1716  7000        moveq   #$0, d0
1718  6036        bra.b   $1750
171A  7004        moveq   #$4, d0
171C  6032        bra.b   $1750
...
174E  7038        moveq   #$38, d0
```

So the command number becomes `(command − 0x31) × 4`, and all fifteen funnel into `0x1750`, which
uses it to index a table at `0x3C6(a6)`:

```
1756  41ee03c6    lea.l   $3c6(a6), a0
175A  d0c0        adda.w  d0, a0
175C  32280002    move.w  $2(a0), d1      ; a value
1760  10280000    move.b  $0(a0), d0      ; a kind
```

Fifteen entries of four bytes — a byte of kind and a word of value, 60 bytes in all. The table is
`a6`-relative and nothing in this overlay writes it, so **what each of the fifteen commands does is
configured per song**, not fixed by the player. That is the shape of OctaMED's user-definable MIDI
messages: the editor names them, the module carries them, and `0x31`–`0x3F` fire them.

## What gets sent

The kind selects how the value becomes a message.

| Kind | Behaviour |
|---|---|
| 0 | Values up to `0x7F` are sent as the controller number directly. Above that, nothing. |
| 1 | Values up to `0x7F` are sent, but a value below `0x20` is first **raised by `0x20`**. |
| 2 | Builds a longer sequence, opening with controller `0x64` — an RPN. |

All of them reach `0x16B0`, which is where the message is actually assembled:

```
16B0  41ee0150    lea.l   $150(a6), a0
16B4  1084        move.b  d4, (a0)        ; the command argument is the controller value
16B6  6b20        bmi.b   $16d8           ; a negative argument sends nothing
16B8  1100        move.b  d0, -(a0)       ; the controller number
16BA  112d0003    move.b  $3(a5), -(a0)   ; this channel's MIDI channel
16BE  001000b0    ori.b   #$b0, (a0)      ; 0xB0: Control Change
16C2  7003        moveq   #$3, d0
16C4  6000 0c84   bra.w   $234a           ; send three bytes
```

`0xB0` is MIDI **Control Change**. So the whole set is: *send a control change on this track's MIDI
channel, with the controller number configured per song and the value taken from the command
argument*. A negative argument suppresses it.

The buffer is built **backwards** from `0x150(a6)` — value, then controller, then status — which is
why `0x3(a5)` holding the MIDI channel gets `ori.b #$b0` applied to it in place.

Also read in passing: the same switch's `0x05` at `0x16C8` masks its argument to seven bits and
stores it per MIDI channel in a table at `0x346(a6)`, without sending anything.

## What this means for a player without MIDI

Nothing is sent, but something must still be right: `0x30`–`0x3F` fall **inside** the six bits the
per-line pass decodes ([05](05-row-commands.md)), and the corpus proves composers store command
bytes that mask into the range. A non-MIDI implementation must therefore treat all sixteen as
no-ops rather than let them reach a neighbouring handler. `midi_commands_are_inert` in
`src/replay.rs` asserts exactly that, across all sixteen command numbers and four argument values.

## Not yet done

- Kind 2's full RPN sequence, and whether kinds above 2 exist.
- `0x234A`, the routine that puts bytes on the wire.
- The rest of the third switch: `0x00`–`0x1F` arms other than the pitch bend in
  [09](09-player-diff.md) and the `0x05` above.
- Where the fifteen-entry table comes from in the module. It is presumably in the extension block,
  which [the format specification](../spec/mmd-format.md) describes but Phase 1 never needed.
