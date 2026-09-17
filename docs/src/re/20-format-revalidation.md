<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# 20 — Revalidating the format against the binaries

**Subject:** every structure offset `Player_std` and `Player_mix` dereference.
**Tool:** `tools/disasm.py`.
**Goal:** the part of Phase 2's remit that was never started — "revalidates every field Phase 1
took from documentation rather than from code".

Phase 1 read [the format specification](../spec/mmd-format.md) out of published MED documentation
and marked the whole thing provisional. The replay code dereferences those same structures, so
every offset it uses is a field confirmed. This entry enumerates them.

## `a2` is the file header, and "editor state" is nothing of the sort

Through the replay routines `a2` holds the module's 52-byte file header, and the version test that
[05](05-row-commands.md) recorded as `cmpi.b #$32, $3(a2)` is a comparison against the fourth byte
of the magic — `'2'` — so `MMD2` and `MMD3` take one path and `MMD0`/`MMD1` the other.

| `a2` offset | Spec field | How the replay uses it |
|---|---|---|
| 3 | `id[3]` | the version digit, selecting structure layout |
| 4 | `modlen` | |
| 8 | `song` | dereferenced to reach the song structure — this is what `a4` becomes |
| 12 | `psecnum` | current section |
| 14 | `pseq` | current play sequence |
| 16 | `blockarr` | the block table |
| 24 | `smplarr` | the instrument table, dereferenced at note-on ([08](08-note-on.md)) |
| 32 | `expdata` | |
| 40 | `pstate` | cleared by `0x0F` argument `0xFE`, the immediate stop |
| 42 | `pblock` | the block being played |
| 44 | `pline` | the line being played |
| 46 | `pseqnum` | **written by command `0x0B`**, the position jump |
| 50 | `counter` | **the tick within the line** — the `d3` every per-tick handler tests |

Thirteen of the header's fields, confirmed. The specification calls offsets 40–51 "editor state",
which is what the documentation says, and it is wrong in an interesting way: **they are the
player's live position registers.** `pblock`, `pline`, `pseqnum` and `counter` are where playback
actually is, and commands write them. A module on disk carries the position the editor was stopped
at, which is why they look like editor state — but the replay reads and writes them as it goes.

Offset 51 is also read, as `0x33(a2)`, and the specification does not name it.

## The song structure

`a4` is the song structure reached through `a2 + 8`. Every offset the replay uses lands on a
documented field:

| `a4` offset | Spec field | Use |
|---|---|---|
| 504 | `numblocks` | bounds-checking a block number |
| 506 | `songlen` / `numsections` | the `MMD0`/`MMD1` bound for command `0x0B` |
| 508 | `playseq` / `playseqtable` | dereferenced for the `MMD2`/`MMD3` bound |
| 512 | `sectiontable` | |
| **524** | **`trackpans`** | the array command `0x2E` writes ([12](12-player-mix.md)) |
| **531** | `flags3`, low byte | bit 0 gates the stereo separation path |
| **537** | **`mix_echodepth`** | where command `0x2F`'s `0xEx` arm stores its shift ([15](15-echo.md)) |
| **540** | **`mix_stereosep`** | where `0x2F`'s `0xDx` arm stores its value |
| 766 | `playtransp` | added to every note at note-on |
| 767 | `flags` | bit 0 filter, bit 4 hex volumes, bit 5 no slide on tick 0 |
| 768 | `flags2` | bit 5 selects the BPM tempo scale, low bits lines per beat |
| 769 | `tempo2` | ticks per line |

The four in bold are the useful ones. `trackpans`, `mix_echodepth` and `mix_stereosep` were marked
*behavioural* and left unspecified by Phase 1; they are now pinned exactly, and with them the
observation that **a module's stored pan array and command `0x2E` are the same storage** — the
command writes the header field, so a pan set in the editor and a pan set by a command are
indistinguishable by the time the mixer reads them.

## Instruments

| Offset | Spec field | Use |
|---|---|---|
| 0 | `length` | the sample body's length |
| 4 | `type` | negative selects synthetic or hybrid; the low nibble selects a multi-octave layout; bit 5 is read per track ([08](08-note-on.md)) |
| 6 | — | the body begins |
| `0x16`, `0x96`, `0x116` | `SynthInstr` tables | confirmed in [10](10-synth.md) from three independent sites |

## What is still unconfirmed

The replay never touches these, so the disassembly cannot confirm them and Phase 2 should stop
claiming it will:

- the block structures — the replay reads notes through a stride computed from the block header
  ([13](13-track-table.md)), which confirms the geometry but not the field names;
- `numtracks`, `numpseqs`, `trackvols`, `voladj`, `channels`, `mix_echotype`, `mix_echolen`;
- the whole extension block, the instrument name and the annotation;
- everything in the file header outside the thirteen fields above.

They are documentation-derived and remain so. That is a smaller gap than it sounds: what the replay
does not read cannot affect replay, and this is a replay project.
