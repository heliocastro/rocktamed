<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# The editor

```
cargo run --features gui,audio --bin rocktamed-edit -- song.med
```

Built with `gui` alone the editor opens and edits; playback needs `audio` as well, and the toolbar
says so when it is missing.

## The cursor

A tracker line is four fields — note, instrument, command, data — and the cursor sits in one of
them. Sideways movement runs from field to field and then from track to track, because the screen
is one long row of fields rather than four columns per track. Clicking a field puts the cursor
there.

| Key | What it does |
| --- | --- |
| arrows | move by a line or a field |
| `Tab` / `Shift+Tab` | next or previous track |
| `PageUp` / `PageDown` | sixteen lines |
| `Home` / `End` | first or last line of the block |
| `Backspace` / `Delete` | clear the field, then step |

Deleting a note clears its instrument too. An instrument number with no note is legal MED — the
replay keeps it for the next note on that track — but it is never what pressing delete on a note
meant.

## Typing

In the **note** column the letter keys are a piano: `Z S X D C V G B H N J M` is a chromatic
octave and `Q W E R T Y U` the white notes of the one above. The number keys pick the octave, which
is why the upper row's black notes — the number keys on a real tracker — are missing here; an
octave switch is worth more than five notes. A typed note carries the current instrument, and the
cursor then drops by the edit step.

Notes above `D-6` are refused rather than clamped: that is the last note the period tables have an
entry for (see [11 — The period tables](../re/11-period-tables.md)), so anything higher would be a
note the replay cannot sound.

In the **instrument**, **command** and **data** columns a hex digit shifts into the low nibble and
pushes what was there into the high one, so `0` then `C` gives `0C`. The cursor stays put; only a
note or a delete steps. Typing an instrument number also makes it the one new notes get, and so
does clicking an instrument in the list.

## What is not here

Saving. It needs an MMD *writer* and Phase 1 only reads, so the toolbar carries a dot once the
module in memory differs from the file it came from, and that is the whole of it. There is no undo
either; both wait on the writer, since an editor that can lose work is worse than one that cannot
save it yet.

Editing while playing changes the module on screen, not the one being played: the transport hands
the player its own clone when playback starts. Stopping and starting again picks up the edits.
