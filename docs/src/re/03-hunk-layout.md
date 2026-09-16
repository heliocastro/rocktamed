<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# 03 — Hunk and relocation layout of the replay overlays

**Subject:** `Player_std.code`, `Player_8.code`, `Player_mix.code`, `Player_midi.code`.
**Tool:** `tools/hunk.py` (this repository, stdlib Python, run with `uv run --no-project`).
**Goal:** produce the segment map and the relocation tables, so that the disassembly in the next
entry can resolve absolute addresses instead of printing raw longwords.

This closes the second item left open in [01 — Recon](01-recon.md).

## Reading the container

An AmigaOS `loadseg()` executable is a sequence of longword-counted blocks:

```
HUNK_HEADER (0x3F3)
  resident library name list, zero-terminated   (empty in all four files)
  table size, first hunk, last hunk
  one size longword per hunk
then, per hunk:
  HUNK_CODE (0x3E9) | HUNK_DATA (0x3EA) | HUNK_BSS (0x3EB)
  HUNK_RELOC32 (0x3EC), optional
  HUNK_END (0x3F2)
```

Two details cost time if missed, and both were hit here:

- The **top two bits of a size entry are memory attributes**, not size — `0x40000640` is 0x640
  longwords in *chip* RAM, not a 1 GB hunk. `0x40000000` = `MEMF_CHIP`, `0x80000000` = `MEMF_FAST`.
- **Block type longwords repeat those same flags.** The first parser here masked the size table but
  not the block type, and died on `0x400003EB` — a chip-RAM `HUNK_BSS` — at offset 14132 of
  `Player_std.code`. Mask both with `0x3FFFFFFF`.

`HUNK_RELOC32` is a list of runs, each `count`, `target hunk`, then `count` offsets into the current
hunk. At load time the target hunk's base address is added to the longword at each offset. The
parser is deliberately narrow: only the five block types these files actually contain are decoded,
and anything else raises. Enumerating what is present gives `CODE` ×4, `DATA` ×8, `BSS` ×6,
`RELOC32` ×8, `END` ×18 — no `HUNK_SYMBOL`, no `HUNK_DEBUG`. **The overlays ship stripped: there
are no symbol names to recover.**

## Segment map

```
$ uv run --no-project tools/hunk.py ../Soundstudio/Player_std.code
```

| File | # | Kind | Size | RAM | Relocs |
|---|---|---|---|---|---|
| `Player_std.code` | 0 | CODE | 7112 | any | 44 → 0,1,2,3,4 |
| | 1 | DATA | 6292 | any | 99 → 0,1,2 |
| | 2 | BSS | 144 | any | — |
| | 3 | BSS | 6400 | **chip** | — |
| | 4 | DATA | 8 | **chip** | — |
| `Player_8.code` | 0 | CODE | 6492 | any | 44 → 0,1,2,3,4 |
| | 1 | DATA | 5036 | any | 51 → 0,1,2,3 |
| | 2 | BSS | 108 | any | — |
| | 3 | BSS | 11204 | **chip** | — |
| | 4 | DATA | 4 | **chip** | — |
| `Player_mix.code` | 0 | CODE | 16988 | any | 169 → 0,1,2 |
| | 1 | DATA | 9024 | any | 68 → 1 |
| | 2 | DATA | 8 | **chip** | — |
| `Player_midi.code` | 0 | CODE | 9432 | any | 55 → 0,1,2,3,4 |
| | 1 | DATA | 7112 | any | 106 → 0,1,2 |
| | 2 | BSS | 144 | any | — |
| | 3 | BSS | 6400 | **chip** | — |
| | 4 | DATA | 8 | **chip** | — |

Facts this establishes, without any disassembly:

- **`Player_std` and `Player_midi` are the same player with a different output stage.** Their
  hunks 2, 3 and 4 are byte-for-byte the same sizes (144 / 6400 / 8), and `Player_midi` carries
  2320 more bytes of code and 820 more of data. The shared-core hypothesis from
  [01 — Recon](01-recon.md) now has structural evidence, though not yet proof at instruction level.
- **Chip RAM is requested only where Paula can see it.** `Player_std` and `Player_midi` ask for a
  6400-byte chip BSS, `Player_8` for 11204, and `Player_mix` for **none at all** beyond an 8-byte
  chip data hunk. A software mixer writes one output buffer; the hardware players need per-channel
  DMA buffers. The 8-byte chip `HUNK_DATA` present in three of the four is the classic zero-word
  silence buffer a Paula channel is pointed at when idle — plausible, and **unverified**.
- Every file's hunk 0 is `HUNK_CODE` and is the entry point; all four start with
  `jmp <abs>.l` (`4EF9`), relocated against hunk 0 itself — reloc offset `0x0002` in each.

## Pointer tables found by relocation alone

Relocation offsets that run consecutively four bytes apart are arrays of pointers. Grouping them
locates the dispatch tables before a single instruction is decoded:

| File | Location | Entries | Points into | Note |
|---|---|---|---|---|
| `Player_mix.code` | hunk 0 + `0x37BE` | **70** | hunk 0 (code) | Table of code addresses inside the code hunk. Entries repeat pairwise (`36A2 36A2`, `1D26 1D26`) and pattern in groups of six. Prime suspect for the mixing-routine selector. |
| `Player_std.code` | hunk 1 + `0x0710` | 64 | hunk 1 (data) | First four entries stride 0x72, the remaining sixty stride 0x10. **The track pointer table; see [13](13-track-table.md).** |
| `Player_midi.code` | hunk 1 + `0x0A44` | 64 | hunk 1 | Identical shape to `Player_std`, at a different offset. |
| `Player_mix.code` | hunk 1 + `0x1DCE` | 64 | hunk 1 | Uniform stride 0x72. |
| `Player_8.code` | hunk 1 + `0x05FA` | 8 | hunk 1 | Uniform stride 0x72; **eight** entries where the others have sixty-four. |
| `Player_std`, `Player_8`, `Player_midi` | hunk 1, one table each | 16 | hunk 1 | Uniform stride 0xC0 (192 bytes), and the array is stored rotated: entry 0 points at slot 8. |

The 0xC0-stride table of 16 is the strongest lead — 16 fixed-size structures of 192 bytes, present
in all three hardware players and absent from the mixer. The rotation is a fact of the file, not an
artefact of sorting; what it means is not established. **It is the period tables, one per finetune;
see [11](11-period-tables.md).**

**None of this is specification material yet.** Sizes and offsets are facts; every reading of what a
table *is* stays in this log until the disassembly confirms it.

## Reproducing

```
uv run --no-project tools/hunk.py ../Soundstudio/Player_mix.code --relocs
uv run --no-project tools/hunk.py --selfcheck ../Soundstudio
```

The self-check asserts, for all four files, that each hunk's declared size matches the block that
follows it, that every relocation offset lies inside its hunk and names an existing target hunk,
that hunk 0 is code, and that relocating against zero bases is a no-op.

## Not yet done

- No instruction has been decoded. `capstone` `CS_ARCH_M68K` comes next.
- ~~The claim that `Player_std` and `Player_midi` share a core is inferred from hunk sizes only.~~
  Proven in [09](09-player-diff.md): all 34 shared command handlers are identical.
- ~~The 8-byte chip `HUNK_DATA` is *assumed* to be the Paula silence buffer.~~ Confirmed in
  [08](08-note-on.md): hunk 0 relocates it into the loop pointer of every non-looping instrument.
- The meaning of every pointer table above is unproven.
