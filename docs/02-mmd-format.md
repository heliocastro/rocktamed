<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# 02 — The MMD module format

**Phase:** 1.
**Tools:** `cargo` (build, test, `fmt`), `cargo clippy` (lint) — all open source.
**Source of truth:** the published MMD structure documentation. **Not** derived from the shipped
binaries. Phase 2 revalidates every field the replay code actually reads; until then, treat the
offsets here as a hypothesis that happens to parse real files.

Implementation: `src/mmd.rs`.

## Shape of a file

Everything is big-endian m68k. Every "pointer" stored in the file is a **byte offset from the start
of the file**, and `0` means absent. A module is therefore a small fixed header plus a graph of
offsets — which is why the reader is one bounds-checked cursor over the whole image rather than a
sequential stream.

```
MMDx header (52 bytes)
 ├─ +8   song      ──▶ song header (788 bytes, fixed size in every version)
 ├─ +16  blockarr  ──▶ u32[numblocks]  ──▶ block  (patterns)
 ├─ +24  smplarr   ──▶ u32[numsamples] ──▶ instrument header + audio data
 └─ +32  expdata   ──▶ extension block (song name, annotation, per-sample extras)
```

The remaining header fields are saved editor state — cursor position, current block, playing line.
The reader ignores them.

## Four versions, two layouts

| Magic | Notes | Sequences | Tracks |
|---|---|---|---|
| `MMD0` | 3 bytes, bit-packed | one, inline `playseq[256]` of byte block numbers | 16 |
| `MMD1` | 4 bytes, plain | as `MMD0` | 16 |
| `MMD2` | 4 bytes, plain | many, named, via pointer tables; plus a section table | any |
| `MMD3` | 4 bytes, plain | as `MMD2` | any |

`MMD2` and `MMD3` share a byte-identical song header. They differ only in how the replay reads
`deftempo`, which makes it a Phase 2 question, not a parsing one — so the reader keeps the raw value
and the format tag and decides nothing.

### The song header is 788 bytes in both layouts

`MMD0song` and `MMD2song` are the same size and diverge only in the middle. The last 24 bytes —
tempo, transpose, flags, track volumes, master volume, sample count — are at identical offsets in
both, so the reader parses that tail once and branches only for the middle:

| Offset | `MMD0song` / `MMD1` | `MMD2song` / `MMD3` |
|---|---|---|
| 0 | `sample[63]`, 8 bytes each | same |
| 504 | `numblocks` u16 | same |
| 506 | `songlen` u16 | `numsections` u16 |
| 508 | `playseq[256]` | `playseqtable` ptr |
| 512 | ” | `sectiontable` ptr |
| 516 | ” | `trackvols` ptr |
| 520 | ” | `numtracks` u16 |
| 522 | ” | `numpseqs` u16 |
| 524 | ” | `trackpans` ptr |
| 528–763 | ” | echo/stereo mixing fields, then padding |
| **764** | `deftempo` u16 | same |
| 766 | `playtransp` i8 | same |
| 767 | `flags` u8 | same |
| 768 | `flags2` u8 | same |
| 769 | `tempo2` u8 | same |
| 770 | `trkvol[16]` | padding |
| 786 | `mastervol` u8 | same |
| 787 | `numsamples` u8 | same |

That `764` is the one number this phase got wrong on the first pass — the tail was placed at 767,
which put `numsamples` three bytes past the end of the struct and produced a nonsense sample count.
The synthetic-module test caught it immediately, which is the argument for building the fixtures by
hand rather than only testing against real files: a hand-built file has known correct answers.

### Note packing

`MMD1` and later spend four plain bytes per cell: note, instrument, command, data. `MMD0` squeezes
the same information into three, because the instrument number needs six bits and the command
only four:

```
byte 0:  i5 i4 n5 n4 n3 n2 n1 n0     note in the low 6 bits, instrument bits 5 and 4 on top
byte 1:  i3 i2 i1 i0 c3 c2 c1 c0     instrument low nibble, command low nibble
byte 2:  data
```

Consequence worth stating because it constrains Phase 2: an `MMD0` file cannot express a command
above `0x0F`. Any effect OctaMED added beyond that number exists only in `MMD1` and later.

## Instrument slots vs. audio data

The 63 eight-byte entries in the song header are *slot settings* — loop start and length (in words,
as Paula addressed samples in words), MIDI channel and preset, default volume, transpose. The audio
lives elsewhere, behind `smplarr`. A slot with a non-zero MIDI channel plays through MIDI and has no
audio at all.

The instrument header is `u32 length`, `i16 type`, then the payload. `type` is a small enum smeared
across a sign and some flag bits:

| `type` | Meaning | Reader |
|---|---|---|
| `0` | 8-bit signed PCM | decoded |
| `1`–`6` | multi-octave 8-bit sample, that many octaves concatenated | kept raw, octave count retained |
| `& 0x10` | 16-bit signed PCM | decoded |
| `& 0x20` | stereo | flagged |
| `-1` | synthetic instrument (waveform + volume tables) | kept raw |
| `-2` | hybrid: sampled attack, synthetic body | kept raw |

Synth and hybrid instruments are stored as raw bytes on purpose. Decoding them requires knowing how
the synth interpreter steps its tables, and that is exactly the kind of behaviour this project is
supposed to recover from disassembly instead of guessing at. The raw `type` word is kept on every
sample for the same reason — it is the cross-check when Phase 2 reads the replay's dispatch on it.

## What this phase deliberately does not do

- No interpretation of `flags`/`flags2` (8-channel mode, slide behaviour, hex volumes). They are
  replay behaviour.
- No decoding of the per-sample extension arrays in `expdata` beyond the song name and annotation.
- No validation that block numbers in a play sequence exist. A tracker has to survive files that
  the original tolerated; what the original tolerated is a Phase 2 observation.
