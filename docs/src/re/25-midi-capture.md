<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# 25 — The original's MIDI, byte for byte

[24](24-midi-note-on.md) decoded `Player_midi`'s note-on from the disassembly. This entry checks the
result against the original, not against the reading of it: OctaMEDPlayer plays a module with a MIDI
instrument under FS-UAE, the Amiga's serial port is recorded on the host, and every byte is compared
with what this player predicts.

**Result: all 372 bytes the original sent are identical to ours, across the song's loop point.**
Getting there took three fixes, each found by the first byte that differed.

## The capture

FS-UAE can put Paula's UART on a TCP socket, and it is the listening end:

```
emu/run.sh --dist /path/to/Soundstudio --modules mods --module midi1.med --midi out.bin
```

`run.sh` passes `--serial_port=tcp://127.0.0.1:21573` and connects a reader once the emulator is up.
Two things to know about what arrives:

- **AROS writes its boot log to the same port first**, at 115200 baud — "`ROM Location: 00f80000`"
  and so on, in plain text. The emulator log then shows the player reprogramming the UART to MIDI
  speed (`SERIAL: period=114, baud=31400`, from a program in RAM), and the MIDI starts with the
  first status byte after the last line of text.
- **macOS's `nc` has to be run with `-d`.** Without it, it reads stdin, sees EOF on `/dev/null`,
  and hangs up at once: FS-UAE logs "connection accepted" and "disconnect" together, and the
  capture is empty.

The corpus has no MIDI instruments, so the module is built: `examples/miditest` takes
`octamed_test.med`, makes slot 1 a MIDI instrument (channel 1, preset 5, full volume) and prints
the bytes this player predicts for it, with the song looping as the original player loops it.

## What differed, in order

**1. A program change the original never sent.** Ours opened with `C0 04`; the original went
straight to `90 20 7F`. The initialisation at `0x1CBE` explains it: when an instrument's `InstrExt`
entry is longer than eight bytes, its word at +6, `long_midi_preset`, *replaces* the header's
preset — and it does so even when it is zero. This module's entries are 18 bytes and all zero. The
parser now reads the three `InstrExt` fields `Player_midi` uses: the long preset, the
suppress-release flag at +2, and the flags byte at +5, whose bit 1 selects the hundreds encoding.

**2. Running status that ran too far.** The original sent `90 20 7F 90 20 00 20 7F`: the release on
the second line repeats the status byte, and the note after it in the same tick does not. The
player clears its record of the last status at the start of every tick (`0x099E`), so running
status lasts one tick. `midi::wire` now resets at every frame, which is what one tick's messages
share.

**3. A release that should not have happened.** Line 63 of the first block has a note on slot 5,
which holds neither a sample nor a MIDI channel, with command `00 0F`. We released the held MIDI
note there and treated the command as an arpeggio. The original sent `B0 00 0F` instead — a control
change on controller 0 — and no release. Both players return from the trigger before touching the
channel when the instrument has nothing to play (`Player_std` `0x025C`, `Player_midi` `0x0288`, each
a plain `rts`). The track keeps its MIDI note, so it stays in the MIDI pass, where `00` means "send
the argument on the channel's controller".

That third one is not only a MIDI fix. On a Paula track the same early return means **a note on an
empty slot leaves the voice that is already sounding alone**, where this player cut it. 42 of the
679 corpus modules have such notes, 2925 of them.

## The MIDI pass

Finding the `B0 00 0F` meant reading the pass [18](18-midi-pass.md) only partly decoded. The table
at `0x1556`, with each arm's behaviour:

| Cmd | Arm | Sends |
|---|---|---|
| `00` | `0x16F4` | control change on the channel's selected controller, value = argument — tick 0 |
| `05` | `0x16C8` | nothing; selects that controller (`0x346(a6)`, per channel) |
| `01` | `0x15D6` | pitch bend up by `argument << 3`, every tick, capped at `0x3FFF` |
| `02` | `0x1622` | pitch bend down by `argument << 3`, every tick, floored at zero |
| `01`/`02` `00` | `0x1640` | pitch bend centred at `0x2000` — tick 0 |
| `03`, `13` | `0x164C` | pitch bend, absolute, `(argument + 0x80) << 6` — tick 0 |
| `04`, `0E`, `17` | `0x16A6`… | control change 1, 10, 7 — tick 0 |
| `0A` | `0x1680` | polyphonic key pressure on the held note — tick 0 |
| `0D` | `0x1666` | channel pressure — tick 0 |
| `0F` `FA`/`FB` | `0x16DA` | control change 64, hold pedal, `7F` / `00` — tick 0 |
| `0F` other, `1F` | `0x130A`, `0x12A2` | the ordinary per-tick handling: retriggers and delays |
| `10` | `0x170A` | a deferred message queue — not implemented |
| `31`–`3F` | `0x1716`… | controllers configured per song — not implemented |

Every control change above skips an argument with bit 7 set. A bend goes out as `En`, low seven bits,
high seven bits. Neither the bend table at `0x3A6(a6)` nor the controller table at `0x346(a6)` is
initialised by the overlay, so both start from cleared memory; the capture confirms that for the
controller, whose first `00` went out as `B0 00`.

## What this does and does not cover

It covers what the module exercises: note-on, release, running status, the loop point, and one
MIDI-pass control change. It does not cover program changes being sent (this module's long presets
are zero), the hundreds encoding, bends, pressure, the hold pedal, or `0x10` and `0x31`–`0x3F`. Each
of those needs a module that uses it, built the same way — and now there is a way to check them.
