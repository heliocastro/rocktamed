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

- **The pointer does not point at the start of its block.** It lands 24 words in, and `0x034E`'s
  `suba.w #$30, a1` — 48 bytes, 24 words — is the note-on stepping *back* to the block start for
  instrument types 7 and above. The two octaves before the pointer exist for exactly that.
- **The top octave repeats.** From the pointer, indices 0–47 descend properly and then the last
  twelve values repeat for the rest of the block. That is the original's own clamping for notes
  above its range, not corruption, and it is reproduced rather than corrected.
- Each block is 96 words, and sixteen of them account for `0xC00` bytes of hunk 1.

## What this replaces

The replay core had a geometric table anchored at a guessed period, marked `ponytail:` since the
day it was written. It now carries the real one. Every note in every render was slightly wrong
before this.

## The finetune index is not resolved

The sixteen blocks are selected by `0x09(a5)`, which command `0x15` sets, and `0x15` accepts
`0x00`–`0x07` and `0xF8`–`0xFF` — a signed −8…+7 ([05](05-row-commands.md)).

Blocks 0 to 7 are exactly ProTracker's finetunes 0 to +7 at C-1: `856, 850, 844, 838, 832, 826,
820, 814`. Blocks 8 to 15 continue *downwards* — `808, 802, 796, 791, 785, 779, 774, 768` — where
ProTracker's negative finetunes would go *up*, to `907, 900, …`. Block 8 is block 0 transposed a
semitone, not block 0 detuned flat.

And the index arithmetic does not obviously reach them. `0x02EC` does `move.b $9(a5), d2`, two
byte-width `add.b`s, then `ext.w`: for a finetune of `0xFF` that yields −4, indexing *below* the
array, where hunk 1 has no relocation at all.

So either negative finetune reads unrelocated data in the shipped player, or `0x09(a5)` holds
something other than the raw command argument by the time the note-on runs. **Not resolved**, and
the replay core therefore uses block 0 only — which costs nothing today, since none of the 22 test
modules uses command `0x15`.

## Not yet done

- The finetune index, above.
- The two tempo constants at `0x04(a6)` and `0x768(a6)` are at hunk 1 `0x9E` and `0x802`, and hold
  `0` and an implausible value in the file — they are written at run time by the editor, so those
  really are unrecoverable, unlike the tables.
- The 64-entry pointer run at hunk 1 `0x0710`, also from [03](03-hunk-layout.md), is still
  unidentified. In `a6` terms it is `0x676`.
