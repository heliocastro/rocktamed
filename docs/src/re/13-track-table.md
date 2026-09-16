<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# 13 — The track pointer table, and the size of a channel

**Subject:** `Player_std.code`, hunk 1, the 64-entry relocation run at `0x0710`.
**Tool:** `tools/hunk.py`.
**Goal:** close the last of [03](03-hunk-layout.md)'s three unidentified pointer runs.

## What it is

Sixty-four relocated longwords at hunk 1 `0x0710`, and the targets fall into two groups:

| Entries | Stride | Targets |
|---|---|---|
| 0–3 | `0x72` (114) | `0x0188`, `0x01FA`, `0x026C`, `0x02DE` |
| 4–63 | `0x10` (16) | `0x0350`, `0x0360`, … `0x0700` |

The three regions tile hunk 1 exactly:

```
0x0188 .. 0x0350   four blocks of 114 bytes
0x0350 .. 0x0710   sixty blocks of 16 bytes
0x0710 .. 0x0810   the pointer table itself
```

`0x0188 + 4 × 0x72 = 0x0350`, and `0x0350 + 60 × 0x10 = 0x0710`. Nothing is left over and nothing
overlaps.

So this is a **track-indexed table of channel state**, sized for 64 tracks, in which only the first
four get a real channel block. `Player_std` drives four Paula voices; a song may have up to 64
tracks, and the other sixty need somewhere harmless to be written. They get a 16-byte stub.

## The channel state block is 114 bytes

That is worth stating on its own. [06](06-tick-commands.md) and [07](07-note-trigger.md) mapped
channel fields by following the code, and the highest offset either found was the volume scale at
`0x70`, a word — which needs the block to be at least `0x72`. The stride here **is** `0x72`, from
the other direction entirely: the layout of the file rather than the reach of the code.

The two agree exactly, which means the channel map in [06](06-tick-commands.md) is not merely
partial but *complete to the end of the block* — there is no room after `0x70` for a field nothing
has touched.

## Where `a6` points, revisited — and an unresolved conflict

[11](11-period-tables.md) fixed `a6` at hunk 1 plus `0x9A`, from the period-table pointer array
landing exactly on `0x17BA(a6)`. That reading is well anchored: entry 0 of that array is the
ProTracker finetune-0 table, C-1 at period 856, and entry 7 is finetune +7 at 814.

This table does not fit it. The code walks tracks with `lea $656(a6), a1` followed by
`movea.l (a1)+, a5` in nine separate places, which makes `0x656(a6)` the base of a track pointer
array — but with `a6 = hunk 1 + 0x9A` that is hunk 1 `0x06F0`, and `0x06F0`–`0x070C` hold **eight
zero longwords with no relocations**. The pre-filled table starts eight entries later, at
`0x676(a6)`.

Shifting `a6` by `0x20` to make `0x656(a6)` land on this table would put `0x17BA(a6)` in the middle
of the period-table array instead of at its start — and would make finetune 0 select the table
whose C-1 is 808 rather than 856, which contradicts every published Amiga period table.

Both cannot be right, and this entry does not resolve it. The likeliest reading is that the eight
leading entries are filled in by the editor at load time and the sixty-four pre-filled ones are a
default the editor may or may not use, but that is **inference, not evidence**: nothing in this
overlay writes `0x656(a6)`.

## Not yet done

- The conflict above. It would be settled by finding whatever writes the first eight entries, which
  is in the packed main executable.
- The 16-byte stub layout. Sixty of them exist; which four fields of a channel a silent track still
  needs is not established.
