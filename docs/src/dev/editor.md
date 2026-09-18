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

## Saving

`Ctrl+S`, or the button. The file is written through a temporary that is renamed over the target,
so an interrupted write cannot leave half a module behind, and the first save of a session copies
the file it is about to overwrite to `<name>.med.bak`.

What is written is *the file that was opened, with the edited cells patched into it*. `Module::save`
is not a serialiser: it walks the blocks, compares each cell against the bytes already in the
image, and rewrites only the ones that differ. Everything this reader does not model — instrument
extensions, the palette, the block command pages, the editor state OctaMED left in the header —
stays exactly as it was, because none of it is ever rebuilt. A module saved without edits comes
back byte for byte, which is checked over the whole corpus by `cargo run --example survey`.

The cost of that is what it cannot do: nothing whose size is recorded elsewhere can change. Block
dimensions, the instrument list, the play sequence and every name are fixed, and a module built in
memory rather than read from a file (`Module::empty`) saves as nothing at all. Adding a block is
the day a real writer has to exist.

One refusal is deliberate. `MMD0` gives a command four bits, and a command above `0x0F` typed into
an `MMD0` module cannot be stored; saving fails naming the block, line and track rather than
truncating it, since a silently narrowed command is a changed song.

## What is not here

Undo. It wants the same thing a real writer does — a module the editor can rebuild — and until
then `.bak` plus "save is explicit" is the whole safety net.

Editing while playing changes the module on screen, not the one being played: the transport hands
the player its own clone when playback starts. Stopping and starting again picks up the edits.
