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

The table is reached as `0x656(a6)`, which the code walks with `movea.l (a1)+, a5` per track in
nine places, so entry *n* is **track *n*'s channel state**. Four tracks get a 114-byte block. What
the other sixty targets are is a separate question, and the obvious answer turns out to be wrong —
see below.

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

## The tempting reading, and why it fails

The obvious story is that the sixty small blocks are cut-down channels for tracks with no Paula
voice: sixteen bytes is all a voiceless track can be written to, and the per-line handlers agree.
Of the fourteen in `Player_std`, exactly two reach past `0x10` —

| Handler | Offsets it touches | Guarded? |
|---|---|---|
| `0x03` | `0x08`, `0x0D`, `0x28`, `0x56`, `0x5A` | `cmp.w #$4, d7` |
| `0x0E` | `0x0C`, `0x3B` | `cmp.w #$4, d7` |

— and both check the track number before doing it. The other twelve touch only `0x01`, `0x05`,
`0x06`, `0x07`, `0x08`, `0x09`, `0x0A`, `0x0C` and `0x0D`: **every one of them below `0x10`**.
`Player_mix` guards the same handler against its configured voice count rather than a literal 4;
`Player_8` does not guard at all, because every track it accepts has a voice. That is a real
pattern, and `tools/diffplayers.py --selfcheck` asserts it.

**But the per-tick pass does not guard, and it writes `0x26(a5)`.** Every pitch command does. If
entry *n* of this table were a 16-byte stub for a voiceless track, the first slide on track 4 would
write eleven bytes past the end of it.

And the loop that reaches those tracks is not bounded by a voice count. `0x758(a6)` is the bound,
and `0x0E7A` loads it straight from a block descriptor — `0x0E70` then uses it as the stride when
addressing notes, `line * 4 * tracks + 8`, which is the block's own geometry. So `0x758(a6)` is the
**block's track count**, up to 64, not the number of voices.

So the two facts do not fit together: the pointers are per track, the small targets are too small to
be channels, and the code writes deep into them without checking. Something about the reading is
wrong, and this entry does not know which part. The likeliest candidate is that entries 4–63 are
placeholders the editor overwrites with real channel blocks before play — the editor drives
`Player_mix` as well, which needs a full block per track — but **nothing in this overlay writes
`0x656(a6)`**, so that is inference.

## Not yet done

- The contradiction above. It needs whatever fills the table, which is in the packed executable.
- What the sixty 16-byte blocks are, if they are not channel state. Sixty of them exist; which four fields of a channel a silent track still
  needs is not established.
