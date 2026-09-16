<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# 05 — The per-line command handlers of `Player_std`

**Subject:** `Player_std.code`, hunk 0, the 14 live arms of the switch at `0x0B06`.
**Tool:** `tools/disasm.py` (see [04](04-disassembly.md)), reading by hand from there.
**Goal:** turn "these command numbers have a handler" into "this is what each one does".

Addresses are offsets into hunk 0 and match the listing from
`uv run tools/disasm.py ../Soundstudio/Player_std.code`.

## Which switch is per-line, and how that got settled

[04](04-disassembly.md) left this inferred from shape. It is now settled from content.

The dispatcher at `0x0B00` is called from one place, `0x0AE6`, inside a loop that walks every track
of a line, and its result is folded into per-channel state:

```
0AD6  2a59        movea.l (a1)+, a5        ; a5 = next channel state block
0AD8  1013        move.b  (a3), d0         ; d0 = command number
0ADC  7800        moveq   #$0, d4
0ADE  182b0001    move.b  $1(a3), d4       ; d4 = command argument
0AE2  0240003f    andi.w  #$3f, d0         ; six bits: 0x00-0x3F
0AE6  6118        bsr.b   $b00
0AE8  812d000f    or.b    d0, $f(a5)       ; accumulate the handler's return value
```

The second dispatcher, at `0x0EF0`, sits in a structurally identical loop at `0x0DD6` — but it
masks the command to **five** bits (`andi.w #$1f, d0`) and runs only when that accumulated flag is
clear:

```
0DE4  4a2d000f    tst.b   $f(a5)
0DE8  6e06        bgt.b   $df0
0DEA  6604        bne.b   $df0
0DEC  6100 0102   bsr.w   $ef0
```

So the two are ordered, not parallel, and the first can suppress the second. Combined with what the
handlers below actually do — set the tick rate, jump the song position, break the line, open a block
loop — **the switch at `0x0B06` is the per-line pass** and the one at `0x0EF6` is the per-tick pass.
That is now an argument from behaviour, not from table width.

## Calling convention

| Register | Meaning |
|---|---|
| `d0` | command number, masked to `0x3F`; **return value** on exit |
| `d4` | command argument byte, zero-extended |
| `d7` | track number |
| `a5` | per-channel state block |
| `a6` | player globals (a large fixed block; offsets `0x004`–`0x76E` seen) |
| `a4` | song-wide settings |
| `a2` | current playing position |

The return value is a flag, not data: `0` from the default arm and from most handlers, `1` from
every handler that defers the note. The caller ORs it into `0x0F(a5)`, and a non-zero value there
suppresses the per-tick pass for that channel. **`1` means "this line's note is not to be triggered
now".**

## The handlers

| Cmd | At | What it does |
|---|---|---|
| `0x03` | `0x0D64` | Tracks 0–3 only. Takes note `0x0D(a5)`, minus 1, plus song transpose `0x2FE(a4)` and instrument transpose `0x08(a5)`, indexes the word table at `0x56(a5)`, and stores the result in `0x28(a5)` — a *second* pitch field, distinct from the `0x26(a5)` that `0x0F`/`0xFD` writes. A non-zero argument is stored separately at `0x5A(a5)`. Sets a target and a rate: portamento. |
| `0x08` | `0x0D08` | Splits the argument: high nibble to `0x07(a5)`, low nibble to `0x06(a5)`. `0x06(a5)` is the field the note-delay path below consumes. |
| `0x09` | `0x0C8C` | `d4 & 0x1F`, and **0 becomes 0x20**; stored at `0x301(a4)`. Ticks per line, range 1–32. |
| `0x0B` | `0x0D26` | Bounds-checks the argument against the song length — against `0x1FA(a4)` for older songs, or against `0x28` of the current play sequence when `0x03(a2) >= 0x32` — then sets position `0x2E(a2)` and raises the advance flag `0x756(a6)`. Out-of-range values are ignored, not clamped. Position jump. |
| `0x0C` | `0x0C4C` | Set volume, with three separate behaviours. Argument with bit 7 set: masked to `0x7F`, and written to the **instrument's** default volume at `0x06(a4, instrument * 8)`. Otherwise, unless bit 4 of `0x2FF(a4)` is set, the argument is read as **decimal**: `(d4 >> 4) * 10 + (d4 & 0x0F)`. Either way anything above `0x40` is discarded and the channel volume at `0x02(a5)` is left alone. |
| `0x0E` | `0x0C38` | Tracks 0–3 only. Sets bit 0 of `0x0C(a5)` and stores the argument at `0x3B(a5)`. Absent from `Player_8`. `0x3B(a5)` is the synthetic instrument's waveform-sequence wait counter ([10](10-synth.md)), so this stalls a synth waveform program. |
| `0x0F` | `0x0B8A` | Argument `0` raises `0x756(a6)`; `0x01`–`0xF0` set the tempo (below); `0xF2`, `0xF4`, `0xF5` take the note-delay path and return `1`; `0xFD` recomputes the current pitch `0x26(a5)` through the same table lookup command `0x03` uses and returns `1`; `0xFE` stops the song outright — it clears `0x28(a2)`, calls `0x022E`, then **discards its own return address with `adda.w #8, a7`** and jumps to `0x0996`; `0xFF` calls `0x01EA` for the track. Everything from `0xF1` to `0xFF` not listed falls through to a plain return. |
| `0x15` | `0x0CAC` | Stores the argument at `0x09(a5)` **only** when it is `<= 0x07` or `>= 0xF8`: a signed −8…+7 range, everything else ignored. Finetune. |
| `0x16` | `0x0CC0` | Argument `0` records the current line `0x2C(a2)` as the loop start in `0x760(a6)`. Otherwise, if a counter is already running at `0x762(a6)` it is decremented and the loop ends when it reaches zero; if not, the argument becomes the count at `0x763(a6)`. Looping sets the next line `0x75E(a6)` to loop start + 1. Block loop. |
| `0x19` | `0x0D1C` | Stores the argument in the high byte of the word at `0x0A(a5)` (`lsl.w #8`) — the argument times 256. [08](08-note-on.md) shows the note-on adding exactly that field to the sample start: **sample start offset**. |
| `0x1C` | `0x0CEC` | Arguments up to `0x80` are sign-extended and stored at `0x8E2(a6)` indexed by **instrument number** (`0x01(a5)`), two bytes per entry — not per channel. `Player_std` never reads it back: `0x8E2` appears exactly once in the code hunk, at the `lea` that writes it. `Player_midi` does. **MIDI program change** — see the addendum. |
| `0x1D` | `0x0D54` | Sets `0x756(a6)` to `0x1FF` and the next line `0x75E(a6)` to the argument + 1. Line break, with a distinct flag value from `0x0B`'s. |
| `0x1E` | `0x0C9C` | Sets `0x764(a6)` to the argument + 1, **only if it is currently zero** — so the delay cannot be re-armed by its own repeats. Line delay. |
| `0x1F` | `0x0BB4` | Copies `0x06(a5)` to `0x05(a5)`, and if that value is zero writes `0xFF` there instead. Returns `1`, suppressing the note. The same three instructions are the target of `0x0F` `0xF2`/`0xF4`/`0xF5`. Note delay. |
| default | `0x0B9E` | `moveq #0, d0` and return. |

## Setting the tempo

`0x0F` with an argument of `0x01`–`0xF0` calls `0x1376`, which stores the tempo at `0x2FC(a0)` and,
unless bit 5 of `0x300(a0)` is set, programs a CIA timer with a 16-bit latch written low byte first
to `0x1A(a6)` and high byte to `0x1E(a6)`:

- tempo `1`–`10`: a **lookup table** of ten words at `0x13B6` — 2417, 4833, 7250, 9666, 12083,
  14500, 16916, 19332, 21436, 24163. Near-multiples of 2416.5, but not exactly: entry 9 is 21436
  where the pattern predicts 21748. The deviation is in the file, not a transcription error.
- tempo `11`–`0xF0`: `0x04(a6) / tempo`, a plain division of a stored clock constant.

That table is also the cause of one of the "undecodable" addresses reported in
[04](04-disassembly.md): `0x13BA` is table data that recursive descent correctly refuses to decode.

Bit 5 of `0x300(a4)` selects a second path at `0x13CA`, which is the **BPM scale**:

```
13CA  12280300    move.b  $300(a0), d1
13CE  0241001f    andi.w  #$1f, d1
13D2  5201        addq.b  #$1, d1        ; d1 = (flags2 & 0x1F) + 1
13D4  c0c1        mulu.w  d1, d0         ; d0 = tempo * that
13D6  222e0768    move.l  $768(a6), d1
13DA  82c0        divu.w  d0, d1         ; latch = constant / (tempo * ticks)
```

The tempo is a beats-per-minute figure here rather than a tick rate. The low five bits plus one are
**not** the ticks per line: `0x301(a4)` is never written on this path, and a search of the whole
code hunk finds it written from exactly one place — command `0x09`'s handler at `0x0C94`. Ticks per
line therefore comes from the song header in both scales, and the flags byte's low bits are lines
per beat.

Neither `0x768(a6)` nor the `0x04(a6)` used by the CIA path is ever **written** in this overlay.
Both are supplied by the main executable, which is packed ([01](01-recon.md)), so **the two tempo
constants are not recoverable from the replay overlays at all.** A rate of
`tempo * linesPerBeat / 10` reproduces the beats per minute the tempo claims, and that is a fit,
not a reading.

### The song tail offsets, cross-checked

The `a4` offsets used across [05](05-row-commands.md) and [06](06-tick-commands.md) land inside the
788-byte song structure, and they line up exactly with the layout
[the format specification](../spec/mmd-format.md) took from published documentation:

| `a4` offset | Song-structure offset | Field |
|---|---|---|
| `0x2FE` | 766 | `playtransp` — added to every note at note-on ([08](08-note-on.md)) |
| `0x2FF` | 767 | `flags` — bit 0 filter, bit 4 hex volumes, bit 5 no slide on tick 0 |
| `0x300` | 768 | `flags2` — bit 5 selects the BPM scale, low bits lines per beat |
| `0x301` | 769 | `tempo2` — ticks per line |

That is four fields of Phase 1 confirmed against the binaries rather than against documentation, and
it is the first such confirmation.

Three real `MMD3` modules agree: all three carry `(flags2 & 0x1F) + 1 = 8`, and the one with bit 5
set has a tempo of 132 where the two with it clear have 43 and 44.

## Not yet done

- **Nothing here is specification material yet.** The offsets are facts about `Player_std`; the
  channel state block, the player globals and the song settings block have not been laid out, so a
  spec would have nowhere to put them.
- The per-tick switch at `0x0EF6` — 21 live arms — has not been read. The pitch fields `0x26(a5)`
  and `0x28(a5)`, and the delay fields `0x05`–`0x07(a5)`, are written here and consumed there.
- The subroutines `0x022E`, `0x01EA` and `0x0996` are named only by what calls them.
- The three other players have not been diffed against these handlers; `Player_8` is known to lack
  `0x0E` and `0x1C`, and `Player_mix` to add `0x20`, `0x2E` and `0x2F`.
- The second tempo path at `0x13CA` is unread.

## Addendum: checked against real modules

Three real `MMD3` modules ([09](09-player-diff.md) lists the players; these are songs) exercise
`0x0C` 4333 times between them. Every argument is consistent with the decimal reading in the table
above:

- no argument has a low nibble above 9, which a hexadecimal encoding would produce freely;
- the largest is `0x60`, which is 60 decimal and inside the `0…0x40` range only under the decimal
  reading;
- none decodes above `0x40` under that reading, so the discard path is never taken.

4333 samples is not proof, but a hexadecimal encoding would have shown an `A`–`F` nibble long
before that count.

### The `0x19` contradiction, resolved — by finding an error in this document

Twenty-two real modules use `0x19` **3703 times** and `0x1C` **not once**, while an earlier version
of the table above said `0x19` wrote a per-instrument table nothing ever read. That was recorded
here as an open contradiction between the binaries and the music. It was neither: **the two rows
had been transcribed the wrong way round.**

Read straight out of the dispatch table at `0x0B0A`:

```
entry 0x19: word 0x0212 -> 0x0D1C   e14c 3b44 000a   lsl.w #8,d4 ; move.w d4,$a(a5)
entry 0x1C: word 0x01E2 -> 0x0CEC   b83c 0080 ...    cmp.b #$80,d4 ; lea $8e2(a6),a0
```

`0x19` is the sample start offset and `0x1C` is the per-instrument table, which is what the
published MED documentation says and what the music implies. An intermediate "fix" that swapped the
two in the replay core is reverted.

Two checks that would have caught it, now performed:

- **Every byte of the code hunk is accounted for.** The 6.6% recursive descent does not reach is
  470 bytes in twelve gaps, and each one is a table this log already identifies — the octave tables,
  the four jump tables, the vibrato sine, the tempo table. There is **no undecoded code** in
  `Player_std`, so "a reader might be in the part we cannot see" was never a live possibility.
- **`Player_midi` reads the table.** Its own copy at `0x0C16(a6)` is referenced twice: the `0x1C`
  handler writes it, and `0x0568` reads it, compares against a per-channel cache at `0x0356(a6)` so
  it only sends on change, and emits `move.b #$c0, -(a0)` — `0xC0` is the MIDI **Program Change**
  status byte, OR'd with the channel. The other three players write the value and never use it.

The lesson is in the method: the contradiction was real and pointed at a real error, but the error
was in the notes, not in the binary. Re-reading the primary source settled in minutes what a day of
reasoning from the transcription could not.
