<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# 28 — Commands `31`–`3F` and `10` on a MIDI track

**Subject:** `Player_midi.code`, the arms [17](17-midi-commands.md) read up to the table at
`0x3C6(a6)`, and the one [18](18-midi-pass.md) called a deferred queue.
**Tool:** `tools/disasm.py`, read by hand; FS-UAE and OctaMEDPlayer for the check.
**Goal:** implement the two parts of the MIDI pass still sending nothing.

## `31`–`3F`: the kinds

[17](17-midi-commands.md) stopped at `0x1750`, where each of the fifteen commands becomes an index
into fifteen four-byte entries at `0x3C6(a6)`: a byte of kind and a word of number. The rest of
the routine is the kinds. It starts with `tst.b d3; bne $1918`, an `rts`, so everything here is
**tick 0 only**. `d4` is the command argument.

| Kind | Code | Sends |
|---|---|---|
| 0 | `0x1764` | a control change, controller = the number, if the number is at most `0x7F` |
| 1 | `0x1774` | the same, with a number below `0x20` first raised by `0x20`: the LSB of a 14-bit pair |
| 2 | `0x1790` | an RPN: `Bn 64 lsb 65 msb 06 arg` |
| 3 | `0x17F2` | an RPN, data entry LSB: `Bn 64 lsb 65 msb 26 arg` |
| 4 | `0x1854` | an NRPN: `Bn 62 lsb 63 msb 06 arg` |
| 5 | `0x18B6` | an NRPN, data entry LSB: `Bn 62 lsb 63 msb 26 arg` |
| other | | nothing |

Kinds 0 and 1 end at the shared sender `0x16B0`, which drops an argument with bit 7 set. Kinds 2 to
5 build their own buffer at `0x14E(a6)` and never look at the argument's sign, so a data entry goes
out as it is.

The RPN and NRPN kinds keep state per MIDI channel. `0x376(a6)` holds a word per channel, the last
parameter number plus one (so zero is none). Bit 0 of `0x396(a6)` says whether it was an NRPN.
Kinds 2 and 3 clear that bit with `bclr` and kinds 4 and 5 set it with `bset`, testing it as they
go. When the bit was already right and the stored word matches, only the three bytes `Bn 06 arg`
(or `26`) are sent. Otherwise the parameter number goes out first and the word is updated. The
buffer holds one status byte, so the seven bytes of a full RPN are one message on the wire.

## What fills `0x3C6`

Nothing in the overlay writes the table, so the host program fills it from the song. The MMD format
has the structure for it: `MMD0exp` +64, `mmdcmd3x`, an `MMDMIDICmd3x` of a version byte, a pad
byte, a word count, and pointers to a byte of kind and a word of number for each setting. The six
kinds above are that structure's controller types, in the same order. None of the 705 corpus
modules with an extension block carries one, so without it the table is zeros: every command is
kind 0, controller 0.

## `10`: a MIDI dump

`0x170A` passes the argument, tick 0 only, to `0x2218`. That routine calls `Forbid()` and appends
the argument as a word to a sixteen-entry ring at `0x114(a5)`, whose write pointer is `0x134` and
count `0x13C`. If no dump is being sent (`0x10A`), it starts one at `0x22E2`. That takes a word off
the ring and follows the module pointer at `0x152(a5)` through `+0x20`, the header's extension
block, and `+0x34` of that, `MMD0exp` +52, `dumps`. It checks the word against the dump count
and loads `dumps[word]`'s length and data pointer into `0x110` and `0x10C`. The serial transmit
interrupt then sends it byte by byte. So **`10xx` sends MIDI dump `xx` whole**, and a number past
the module's dumps sends nothing.

The player sends the dump's bytes as one message on the tick. The original interleaves them with
whatever else the interrupt is sending; that ordering is not modelled.

## Checked against the original, and what it changed

`examples/cmd3xtest` builds three songs with a MIDI instrument holding a note, then `31 40` to
`36 45`, `33 46` and `3F 47` on the following lines. `cmd3x_none.med` has no `MMDMIDICmd3x`.
`cmd3x_kinds.med` sets the first six commands to kinds 0 to 5, with controller 74, controller 7,
and RPN and NRPN parameters `0x0102` and `0x0203`. `cmd3x_lsb.med` sets all six to kind 1 with
controllers 7 to 12. Each was played by OctaMEDPlayer under FS-UAE and its serial port captured
([25](25-midi-capture.md)).

**First, the songs did not load.** OctaMEDPlayer returned at once, before sending anything. The
songs were `Module::new_song`'s, and against a real `MMD2` they differed in three ways: no sample
table and a sample count of 0, no extension block, and 0 where OctaMED writes `FFFF` at header
+48. One variant per difference settled it: only the variants with a sample table played. So the
player will not load a module without one, and `new_song` now writes a table of 63 empty slots.
Every song the editor started before that fix would have been refused too.

**Without settings the table is zero, as read.** `cmd3x_none.med`:

```
90 18 7f b0 00 40 b0 00 41 b0 00 42 b0 00 43 b0 00 44 b0 00 45 b0 00 46 b0 00 47
```

That is controller 0 for every command, byte for byte what this player predicted.

**With settings the kinds are ignored.** `cmd3x_kinds.med`:

```
original:          90 18 7f b0 4a 40 b0 07 41 b0 00 47
predicted (kinds): 90 18 7f b0 4a 40 b0 27 41 b0 64 02 65 02 06 42 … b0 00 47
```

The kind-0 controller 74 went out as `4a`. The kind-1 controller 7 went out as `07`, not the
`27` kind 1 would make of it. The four RPN and NRPN settings sent nothing at all, which is what
kind 0 does with a number past `0x7F`. `cmd3x_lsb.med` repeats it: controllers 11, 12 and 9 went
out as `0b`, `0c` and `09`. So OctaMEDPlayer copies the numbers from `MMDMIDICmd3x` into the
table and leaves every kind at zero, and the overlay's kind code never runs under it. The player
here follows the capture: a plain control change on the song's controller for each command.
Whether OctaMED's editor fills in the kinds is not known, because it cannot be driven
unattended. The kinds are recorded above for that case.

All three predictions now match the captures byte for byte.

`10` was not captured, since that would need a writer for dumps. It rests on the reading above.
