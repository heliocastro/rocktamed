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

## Where `a6` points, revisited — and resolved

This table does not fit `a6 = hunk 1 + 0x9A`, the value [11](11-period-tables.md) first gave: the
code walks tracks with `lea $656(a6), a1` in nine separate places, and at `0x9A` that base is hunk
1 `0x06F0`, where eight zero longwords sit in front of the pre-filled table.

The period tables settled it in the other direction. Their pointer array is **centred** on finetune
0 and indexed −8…+7, so `0x17BA(a6)` is its middle rather than its start, which puts `a6` at hunk 1
plus **`0xBA`**. At that base `0x656(a6)` is hunk 1 `0x0710` — this table, exactly, with nothing
unexplained in front of it.

Both structures now agree on one base, and the eight zero longwords before the table are simply
data belonging to something else.

## Not yet done

- The 16-byte stub layout. Sixty of them exist; which four fields of a channel a silent track still
  needs is not established.
