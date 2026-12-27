<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# 30 — Track info and effect groups

**Subject:** the last words of `MMD0exp`, from +68; `OctaMEDPlayer`, hunk 0; `tracks/`.
**Tool:** `tools/disasm.py`, and a script that walks the lists in every song.
**Goal:** say what Aliens, Bumble and Cry keep where our specification had reserved words, and whether
the original plays it.

## What is there

At +68 is a pointer to a table of one pointer per track, at +72 one to a table of one pointer per
group, and at +76 a list. What the tables point at are lists too: pairs of longwords, a tag and its
value, up to a tag of 0.

Of the 679 songs, 34 have the pointer at +72 and three of them the one at +68 as well. In Bumble:

| At | Holds |
|---|---|
| +76 | `(1, 5)` |
| tracks 0, 1, 4, 5, 6, 7 | `(3, 1)`, `(3, 2)`, `(3, 3)`, `(3, 3)`, `(3, 4)`, `(3, 2)` |
| group 1 | `(0x80000005, → "Echo + fREQ")`, `(6, 12)`, `(1, 2)`, `(2, 0x180)` |
| group 4 | `(0x80000005, → "Freq 2")`, `(6, 7)`, `(1, 2)`, `(2, 0x180)`, `(3, 5)` |

- **+76 counts the groups**: 5 in Bumble, 3 in Cry and 2 in Aliens, one more than the highest number
  their tracks name. The other 31 have an empty list there.
- **Group 0 is the song's own echo.** 33 songs have one, and in all 33 its tags 1 to 4 are the
  header's `mix_echotype`, `mix_echolen`, `mix_echodepth` and `mix_stereosep`. A tag that is left out
  is one whose header field is 0, 300, 2 and 0.
- **A group's tag 5 is its name and 6 the name's length**, its zero included.

The names of the tags, and that a track's 1 and 2 are its name and the name's length, are from
published source, OpenMPT's `soundlib/Load_med.cpp`: no song here names a track, so those two are
**not checked against a file**. It also gives the top three bits of a tag: the value is a pointer, a
reader must know the tag, a reader must warn.

## The player does not read it

`OctaMEDPlayer` turns the file's offsets into addresses at `0x34A4`, walking the extension block
with one call of `0x3472` for each pointer. The last is at `0x34D0`, for `mmdcmd3x` at +64. The two at
+68 and +72 stay offsets, which nothing could follow. Every other use of the block it loads from the
module's `0x20` reads a field below them.

It has one echo, set up at `0xB84C` from the song header ([15](15-echo.md)). So the groups were for a
later SoundStudio, and a song with them plays here, as in the original's player, with the header's echo
over everything.
