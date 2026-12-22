<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# Replay command set

**Status:** partial. Every clause here is derived from disassembly of the shipped replay overlays
and has been checked against all four of them; a command that the four do not agree on is listed in
[§7](#7-commands-that-are-not-portable) and is **not** specified. Nothing here is derived from
published documentation. Provenance, and the reasoning behind each clause:
[RE log 05](../re/05-row-commands.md), [06](../re/06-tick-commands.md),
[07](../re/07-note-trigger.md), [09](../re/09-player-diff.md).

**Not specified here:** the note-on itself, instrument layout, and the mapping from a note to a
pitch value. Those are `Player_std` facts only ([08](../re/08-note-on.md)) and are not yet portable.

## 1. Conventions

1.1. A **line** is one row of a block. A **tick** is one subdivision of a line; a line lasts
`ticksPerLine` ticks, numbered from 0.

1.2. Each track has a **channel**: the state a command reads and writes. Channel state layout is
implementation-defined; this document names fields by meaning, never by offset.

1.3. Every channel has a **pitch value** and a **volume**. Volume is an integer `0…0x40`.

1.4. The pitch value's representation is implementation-defined. The shipped players do not agree on
it — the hardware players store an Amiga period, `Player_mix` stores a frequency and converts — so a
conforming implementation MUST define a representation in which the arithmetic of §5.2 and §5.3 is
carried out, and MUST apply that arithmetic in that representation consistently.

1.5. `argument` is the command's single byte operand. `high` is `argument >> 4`, `low` is
`argument & 0x0F`.

1.6. Command numbers are given in hexadecimal. The per-line pass decodes six bits (`0x00`–`0x3F`);
the per-tick pass decodes five (`0x00`–`0x1F`). A command number outside a pass's range MUST NOT be
dispatched by that pass. Stored command bytes **do** exceed those ranges in real modules and MUST
be masked rather than rejected; the masked value is the command
([RE log 16](../re/16-write-only.md)).

## 2. Dispatch model

2.1. A player MUST make two passes over the tracks of a line, in this order: the **per-line pass**
(§4) once when the line is entered, then the **per-tick pass** (§5) once per tick.

2.2. A per-line handler either **defers the note** or does not. Deferring is a property of the
handler, stated per command in §4.

2.3. If any per-line handler on a channel defers the note, then for that channel and that line the
player MUST NOT run the per-tick pass, and MUST NOT trigger the note at tick 0.

2.5. The accumulated value is a **three-way selector**, not a flag: positive suppresses the channel
for that line, zero selects the per-tick pass of §5, and negative selects a **parallel MIDI pass**
in which the same command numbers carry different meanings ([RE log 18](../re/18-midi-pass.md)).
A player with MIDI output sets it negative once per tick, before dispatch, for any channel holding
a MIDI note or belonging to a track with no hardware voice.
An implementation without MIDI output MUST treat a negative value as it treats a positive one.
Because the two passes overlap, a command number alone does not determine behaviour: `0x0A` is a
volume slide in §5 and Polyphonic Key Pressure in the MIDI pass, `0x0E` and `0x04` likewise.

2.4. A command with no handler in a pass MUST be a no-op in that pass. Implementations MUST NOT
treat an unhandled command as an error. Command numbers `0x23`, `0x25`, `0x2C` and `0x2D` occur in
real modules and no shipped player implements any of them
([RE log 16](../re/16-write-only.md)).

2.6. **Song order.** `MMD2` and `MMD3` order their play sequences with a section table; each entry
names a sequence, entries MAY repeat a sequence, and the song is the concatenation of the sequences
named, in table order. `MMD0` and `MMD1` carry a single unnamed sequence and no table. An
implementation MUST honour the table where one is present: taking the first sequence and stopping
plays the wrong song for any module whose sections repeat or whose first section is not sequence
zero.

## 3. Song flags

3.1. Two bits of the song settings byte are behavioural and MUST be honoured:

| Bit | Meaning |
|---|---|
| 0 | Audio filter state. Set by command `0x0F` arguments `0xF8` and `0xF9` (§5.7). |
| 4 | Volume arguments are hexadecimal. When clear, they are decimal (§7.2). |
| 5 | Sliding on tick 0 is suppressed (§5.1). |

3.2. There are no other behavioural bits: no other bit of that byte is tested anywhere in the
shipped replay code ([RE log 21](../re/21-remaining-branches.md)).

## 4. Per-line commands

4.1. **`0x09` — set ticks per line.** `ticksPerLine` MUST be set to `argument & 0x1F`, except that a
resulting value of 0 MUST be replaced by 32. Does not defer the note.

4.2. **`0x0F` — tempo and note-timing family.** The argument selects the behaviour:

| Argument | Behaviour |
|---|---|
| `0x00` | The song MUST go on to the start of the next entry of the play sequence after this line. |
| `0x01`–`0xF0` | Sets the tempo (§6). |
| `0xF2`, `0xF4`, `0xF5` | Arms the note delay of §4.8 and **defers the note**. |
| `0xFD` | Recomputes the channel's pitch value from the current note and **defers the note**. |
| `0xFE` | The song MUST stop immediately, without completing the line. |
| `0xFF` | The channel's note MUST be stopped. |
| any other | No-op. |

Arguments `0xF1`, `0xF3`, `0xF7`, `0xF8` and `0xF9` have no per-line effect; they are per-tick
commands and are specified in §5.7.

4.3. **`0x15` — set finetune.** If `argument <= 0x07` or `argument >= 0xF8`, the channel's finetune
MUST be set to the argument interpreted as a signed value in `−8…+7`. Any other argument MUST be
ignored and MUST leave the existing finetune unchanged. Finetune selects a whole pitch table rather
than adjusting a pitch arithmetically (§8.1).

4.4. **`0x16` — block loop.** An argument of 0 MUST record the current line as the loop start. A
non-zero argument MUST, if a loop counter is already running, decrement it and end the loop when it
reaches zero; otherwise it MUST set the loop counter to the argument. While the loop is running, the
next line MUST be the recorded loop start.

4.5. **`0x19` — sample start offset.** The argument multiplied by 256 is a byte offset into the
sample, applied at the next note-on on that channel. If the offset would start at or past the end
of the sample it MUST be discarded, leaving the note to start at the beginning.

4.9. **`0x1C` — MIDI program change.** The argument is stored **per instrument**, two bytes per
entry, and selects a MIDI program for the channel that instrument is played on. An implementation
without MIDI output MUST store or ignore it and MUST NOT let it affect sample playback: the three
non-MIDI players write the value and never read it back
([RE log 05](../re/05-row-commands.md)).

4.6. **`0x1D` — line break.** Playback MUST advance to the next song position and resume at the line
given by the argument.

4.7. **`0x1E` — line delay.** The current line MUST be repeated `argument` further times. This
command MUST take effect only if no line delay is currently pending, so a delay cannot re-arm itself
from its own repeats.

4.8. **`0x1F` — note delay.** Arms the channel's retrigger counter and **defers the note**. The tick
at which the note is triggered is specified in §5.8.

## 5. Per-tick commands

5.1. Commands marked *slide* in this section MUST NOT act on tick 0 when bit 5 of the song flags
(§3.1) is set. On every other tick they act unconditionally. Commands not marked *slide* are
unaffected by that bit.

5.2. **Pitch slides.**

| Cmd | Ticks | Effect |
|---|---|---|
| `0x01` | *slide* | Pitch MUST move up by `argument`, and MUST NOT pass the highest representable pitch. |
| `0x02` | *slide* | Pitch MUST move down by `argument`. No limit is imposed. |
| `0x11` | tick 0 only | Pitch MUST move up by `argument`. **No limit is imposed**, unlike `0x01`. |
| `0x12` | tick 0 only | Pitch MUST move down by `argument`. |

The asymmetry in `0x11` is intentional in the original and MUST be reproduced.

5.3. **`0x03` — tone portamento.** *Slide.* The pitch MUST move towards the target set by the
per-line `0x03` at the rate that command supplied. On reaching or passing the target the pitch MUST
be set exactly to the target and the target MUST be cleared, so the command stops acting until it is
set again.

5.4. **`0x00` — arpeggio.** The note offset in semitones MUST be selected by `tick mod 3`: remainder
0 selects `high`, remainder 1 selects `low`, remainder 2 selects 0. An argument of 0 MUST be a no-op.
The resulting pitch difference applies for that tick only (§5.11).

5.5. **Vibrato and tremolo.** Both MUST use a 32-entry signed sine table, sampled at a position
advanced by a *speed* each tick, scaled by a *depth*. On tick 0 only, a non-zero `low` sets the
depth and a non-zero `high` sets the speed; a zero nibble MUST leave the corresponding value
unchanged.

| Cmd | Effect |
|---|---|
| `0x14` | Vibrato. Produces a pitch offset applied for one tick (§5.11). |
| `0x07` | Tremolo. Produces a **volume**, added to the channel volume and clamped to `0…0x40`, used for one tick in place of the channel volume. |
| `0x06` | Vibrato as `0x14`, and a volume slide as §5.6, both in the same tick. |

The scaling factors of vibrato and tremolo differ from one another. Their exact values are
`Player_std`'s and are recorded in [RE log 06](../re/06-tick-commands.md); this document does not
make them normative.

5.6. **Volume slides.** *Slide,* for `0x0A` and `0x0D`, which MUST behave identically. If `high` is
zero, the volume MUST be reduced by `argument` and floored at 0; otherwise it MUST be increased by
`high` and capped at `0x40`.

| Cmd | Ticks | Effect |
|---|---|---|
| `0x0A`, `0x0D` | *slide* | As above. |
| `0x1A` | tick 0 only | Volume increased by `argument`, capped at `0x40`. |
| `0x1B` | tick 0 only | Volume reduced by `argument`, floored at 0. |
| `0x05` | *slide* | A volume slide as `0x0A`, and a tone portamento as §5.3, in the same tick. |

5.7. **`0x0F` — per-tick arm of the timing family.** The argument selects a tick at which the note
MUST be retriggered:

| Argument | Retriggers at |
|---|---|
| `0xF1`, `0xF2` | tick 3 |
| `0xF3` | every even tick after tick 0 |
| `0xF4` | tick `ticksPerLine / 3`, integer division |
| `0xF5` | tick `2 * (ticksPerLine / 3)` — the division is performed first and the result doubled |
| `0xF7` | never; reserved |
| `0xF8` | Not a retrigger: the audio filter MUST be switched **off** and bit 0 of the song flags cleared. |
| `0xF9` | Not a retrigger: the audio filter MUST be switched **on** and bit 0 of the song flags set. |

5.8. **`0x1F` — note delay and retrigger.** If `high` is non-zero, the note MUST be triggered at
tick `high` and at no other tick. Otherwise, if `low` is non-zero, the note MUST be triggered on
every tick where `tick mod low == 0`. If both nibbles are zero the command is a no-op.

5.9. **`0x18` — note cut.** When the current tick is **equal** to `argument`, the channel volume MUST
be set to 0. The comparison is equality, so an argument at or beyond `ticksPerLine` never fires.

5.10. **`0x13`.** For ticks 0, 1 and 2 only, a pitch offset equal to the negated argument MUST be
applied for that tick. On later ticks the command is a no-op.

5.11. **Per-tick offsets.** The pitch offsets produced by §5.4, §5.5 and §5.10, and the volume
produced by tremolo in §5.5, apply to exactly one tick. An implementation MUST clear them after
committing a tick's pitch and volume, so a command that stops running stops affecting the channel
immediately.

## 6. Tempo

6.1. Command `0x0F` with an argument of `0x01`–`0xF0` sets the tempo. The shipped players program a
CIA timer, taking tempo values 1–10 from a fixed ten-entry table and computing every higher value as
`clock / tempo`.

6.2. The timer counts at 709379 Hz on a PAL machine, and a tick is one latch of it. For values above
10 the latch is `470000 / tempo`. For 1–10 it is, in order: 2417, 4833, 7250, 9666, 12083, 14500,
16916, 19332, 21436, 24163. The table runs the other way from the formula: from 1 to 10 a higher
value is a **longer** tick. Ticks per line are not affected.

6.2.1. A song in mixing mode has no table. Its latch is `470000 / tempo` for values of 8 and above, and
11248 for 1–7. On a PAL machine its ticks, its pitches and its echo are all longer than nominal by
3579545 / 3546895 ([RE log 29](../re/29-original-verification.md)).

6.3. When bit 5 of the song's second flags byte is set, the **BPM scale** applies instead: the
tempo is a beats-per-minute figure, and the low five bits of that byte plus one are the number of
**lines per beat**. The tick rate MUST be proportional to `tempo * linesPerBeat`, and MUST NOT
depend on the ticks per line — the shipped players do not touch the ticks-per-line byte in this
mode. The rate is `tempo * linesPerBeat / 10` ticks per second
([RE log 29](../re/29-original-verification.md)).

6.4. Ticks per line is set by command `0x09` (§4.1) and otherwise comes from the song header, in
**both** tempo scales.

## 6a. Instruments, holds and pages

6a.1. A line that names an instrument MUST load the channel's volume, hold, decay and finetune from
it and clear the sample offset, whether or not it has a note. A line that names none MUST leave
them as they are. Every track does this before any command of the line runs, and notes start after
all of them ([RE log 29](../re/29-original-verification.md)).

6a.2. A note with a hold MUST be let go that many ticks after it starts. From then its volume falls
by the decay every tick, or it stops if the decay is 0. The count is extended by the ticks per line
when the next line names an instrument without a note, or has a note with command `0x03`.

6a.3. Where a block has command pages, the commands of each MUST run after those of the block
itself, in page order, both on the line and on every tick.

## 7. Commands that are not portable

7.0. **Commands `0x30`–`0x3F` are MIDI Control Change messages** and belong to the MIDI pass
(§2.5), which is `Player_midi`'s alone.
The controller number for each is configured per song; the command argument is the controller
value, and a negative argument sends nothing
([RE log 17](../re/17-midi-commands.md)). They lie inside the six bits the per-line pass decodes
(§1.6), and real modules store command bytes that mask into the range, so an implementation without
MIDI output MUST treat all sixteen as no-ops and MUST NOT allow them to reach another handler.

7.1. The following are implemented differently, or not at all, by the four shipped players
([RE log 09](../re/09-player-diff.md)). They are **not specified**. An implementation MAY provide
them and MUST NOT rely on them being present.

| Pass | Command | Situation |
|---|---|---|
| line | `0x08` | `Player_8` keeps only the low nibble and discards the high one ([RE log 21](../re/21-remaining-branches.md)). |
| line | `0x03` | The handlers agree; the players differ only in how they bound the track ([RE log 21](../re/21-remaining-branches.md)). |
| line | `0x0B` | Differs in `Player_mix`. |
| line | `0x0C` | Differs in `Player_8`, which also lacks its instrument-volume form. |
| line | `0x0E` | Absent from `Player_8`, different in `Player_mix`, and in the other two it writes a field no player reads ([RE log 16](../re/16-write-only.md)). |
| line | `0x1C` | Absent from `Player_8`, different in `Player_mix`; specified in §4.9 for the two that agree. Only `Player_midi` acts on it. |
| line | `0x2E` | `Player_mix` only: stereo position, signed −16…+16 per **track**, out of range ignored ([RE log 12](../re/12-player-mix.md)). |
| line | `0x2F` | `Player_mix` only: `0xEx` sets echo depth as a right shift of `7 − x`, `0xDx` sets stereo separation as a signed nibble, both rejecting out-of-range values ([RE log 15](../re/15-echo.md)). |
| line | `0x20` | `Player_mix` only: with an argument of `0x00`, plays the note backwards from the end of its sample ([RE log 29](../re/29-original-verification.md)). |
| tick | `0x04` | The arithmetic agrees everywhere; `Player_8` differs only in addressing and `Player_mix` in its pitch representation ([RE log 21](../re/21-remaining-branches.md)). `0x14` remains the portable form. |
| tick | `0x0C` | Absent from `Player_8`. Dead in every player that has it. |
| tick | `0x10` | `Player_midi` only. Dead in `Player_std` and `Player_mix`. |
| tick | `0x21`, `0x22` | `Player_mix` only: pitch slide by a fraction of the current value, up and down ([RE log 12](../re/12-player-mix.md)). |
| tick | `0x20` | `Player_mix` only: on tick 0, moves the play position by `argument × 256` **samples**, doing nothing if that would leave the sample ([RE log 14](../re/14-mixing-loop.md)). |

7.2. **`0x0C`, set volume**, is described here for reference and is not normative because
`Player_8` diverges. In the other three players: an argument with bit 7 set is masked to `0x7F` and
sets the **instrument's** default volume; otherwise, when bit 4 of the song flags is clear, the
argument is read as decimal — `high * 10 + low`. A resulting value above `0x40` is **discarded**,
leaving the volume unchanged, rather than being clamped.

## 8. Unspecified

8.1. Note-on: sample pointers. The note-to-pitch mapping is
sixteen tables of Amiga periods, one per finetune value, indexed by note number less one and
selected by a finetune of −8…+7 ([RE log 11](../re/11-period-tables.md)).

8.2. The per-line `0x03` — how the portamento target and rate are derived.

8.3. The 16-entry sub-command switches present in three of the four players.

8.4. `Player_midi`'s MIDI command set.

8.5. Channel state layout, in full. It differs between players and is deliberately absent from this
document.
