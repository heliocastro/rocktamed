<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# 11 — The period tables, and where `a6` points

**Subject:** `Player_std.code`, hunk 1.
**Tools:** `tools/hunk.py`, `tools/disasm.py`.
**Goal:** the note-to-pitch mapping, left unspecified since [08](08-note-on.md) and marked as the
biggest guess in the replay core.

## `a6` points into the overlay's own data hunk

Every entry from [05](05-row-commands.md) onwards has treated `a6` as "player globals supplied by
the main executable", and concluded more than once that a constant was therefore unrecoverable.
That was half wrong.

`Player_std`'s hunk 1 is 6292 bytes, and the largest `a6` offset the code uses is `0x17BA` — 6074,
inside it. [03](03-hunk-layout.md) found a run of **sixteen** relocated pointers in hunk 1 at
`0x1854`, spaced `0xC0` apart, "stored rotated", and could not say what they were.

`0x1854 − 0x17BA = 0x9A`. So **`a6` is hunk 1 plus `0x9A`**, and the pointer array the note-on
indexes by finetune is that run. Following it:

```
$ tools/hunk.py, then read hunk 1 at the relocated pointers
block 0 at 0x1254:  3628 3424 3232 3051 2880 2718 2565 2421 2285 2157 2036 1922
                    1814 1712 1616 1525 1440 1359 1283 1211 1143 1079 1018  961
   pointer ------->   907  856  808  762  720  678  640  604  570  538  508  480
                     453  428  404  381  360  339  320  302  285  269  254  240
                     226  214  202  190  180  170  160  151  143  135  127  120
                     226  214  202  190  180  170  160  151  143  135  127  120
                     ...
```

That is the classic Amiga period table: index 1 is `856`, C-1 in ProTracker terms.

Three things fall out of the layout:

- **The pointer does not point at the start of its block.** It lands 24 words in, and two separate
  sites step back over that: `0x034E` for instrument types 7 and above, and `0x050C` for every
  synthetic instrument ([10](10-synth.md)). The two octaves before the pointer are what a synth
  pitches from, which is why they are there.
- **The top octave repeats.** From the pointer, indices 0–47 descend properly and then the last
  twelve values repeat for the rest of the block. That is the original's own clamping for notes
  above its range, not corruption, and it is reproduced rather than corrected.
- Each block is 96 words, and sixteen of them account for `0xC00` bytes of hunk 1.

## What this replaces

The replay core had a geometric table anchored at a guessed period, marked `ponytail:` since the
day it was written. It now carries all sixteen real ones, selected by finetune.

## The finetune index, and the correct `a6`

The sixteen blocks are selected by `0x09(a5)`, which command `0x15` sets to a signed −8…+7
([05](05-row-commands.md)). The index arithmetic at `0x02EC` is `move.b $9(a5), d2`, two
byte-width `add.b`s, then `ext.w` — which for a finetune of `0xF8` produces −32, four bytes times
−8. **The array is therefore centred, not based at zero**, and the pointer it is reached through,
`0x17BA(a6)`, is entry 0 rather than entry −8.

That fixes `a6` at hunk 1 plus **`0xBA`**, and this entry first said `0x9A`. Reading the array
centred on hunk 1 `0x1874` gives, at index 0 of each table:

| Finetune | −8 | −1 | 0 | +1 | +7 |
|---|---|---|---|---|---|
| Period at C-1 | 907 | 862 | **856** | 850 | 814 |

Those are ProTracker's finetune values exactly. The array occupies `0x1854`–`0x1894`, which is the
final 64 bytes of hunk 1, so index −8 begins it and index +7 ends it with nothing spare.

**Index 0 of a table is C-1, not note 1.** The note is decremented at `0x02A0` before the lookup,
and every path that reaches the lookup passes through it — the one branch that skips the decrement,
taken when `0x0E(a5)` is non-zero, is diverted away at `0x02A6` before reaching it.

Two mistakes that cancelled: reading the array from its start made finetune 0 select the −8 table,
and indexing it with a 1-based note number then shifted the result back by one semitone. For
finetune 0 the two errors produced exactly the right periods, which is why nothing sounded wrong.
They did **not** cancel on the multi-octave path, which indexes with an already zero-based value
and was a semitone sharp throughout.

It also dissolves the conflict recorded in [13](13-track-table.md): with `a6` at `0xBA`,
`0x656(a6)` is hunk 1 `0x0710`, which is the track pointer table itself, with no unexplained zero
entries in front of it.

## Not yet done

- The two tempo constants at `0x04(a6)` and `0x768(a6)` are at hunk 1 `0x9E` and `0x802`, and hold
  `0` and an implausible value in the file — they are written at run time by the editor, so those
  really are unrecoverable, unlike the tables.
