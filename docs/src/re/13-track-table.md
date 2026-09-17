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

## What a stub has to hold

A stub is sixteen bytes, so a track without a voice can only be written at channel offsets
`0x00`–`0x0F`. Checking that against the code: of the fourteen per-line handlers in `Player_std`,
exactly two reach past `0x10` —

| Handler | Offsets it touches | Guarded? |
|---|---|---|
| `0x03` | `0x08`, `0x0D`, `0x28`, `0x56`, `0x5A` | `cmp.w #$4, d7` |
| `0x0E` | `0x0C`, `0x3B` | `cmp.w #$4, d7` |

— and both check the track number before doing it. The other twelve touch only `0x01`, `0x05`,
`0x06`, `0x07`, `0x08`, `0x09`, `0x0A`, `0x0C` and `0x0D`: **every one of them below `0x10`**.

So the stub is not an arbitrary size. It is exactly the part of a channel that a command may write
on a track with no voice, and the guards exist to keep everything else away from it. The size comes
from the file's layout and the guard placement from the code, and they agree.

`Player_mix` guards the same handler against its configured voice count rather than a literal 4,
which is the same rule with the hardware's number of voices replaced by the mixer's.
`Player_8` does not guard at all: every track it accepts has a voice.

`tools/diffplayers.py --selfcheck` asserts this — that in `Player_std` and `Player_mix`, every
per-line handler reaching past a stub checks the track first, and that at least two handlers do
reach past one.

## Not yet done

- **The per-tick pass does not check.** Its handlers touch `0x26(a5)` with no track guard at all,
  which under the reading above would write past a stub. Either the tick loop is already bounded to
  voices by `0x758(a6)`, or the stub story is incomplete. Not resolved.
- Which of the low fields a stub actually uses, as opposed to may be written. Sixty of them exist; which four fields of a channel a silent track still
  needs is not established.
