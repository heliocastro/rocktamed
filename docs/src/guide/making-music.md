<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# Making music

This page is the tracker: entering notes and commands, shaping blocks, playing and recording a
song. Instruments have their own page: [Instruments](instruments.md).

## The tracker screen

- **Left panel** — the song's name, its licence and copyright, and the play sequences and
  annotation. Every track has a head above its column with **M** and **S** (mute and solo), a
  colour swatch and its name to type over.
- **Centre** — the block being edited: one row per line, one column per track, each cell four
  fields: note, instrument, command, data.
- **Order strip** — the song's play order above the block, one entry per block.
- **Toolbar** — *new*, *open…*, *recent* and *save as…*; *play* / *block*; *audio*; and the MIDI
  and take controls described in [Playing and rendering](playing-and-rendering.md).

The cursor sits in one field of one cell. Moving sideways goes from field to field and then from
track to track, not four columns per track; clicking a field puts the cursor there.

| Key | What it does |
| --- | --- |
| arrows | move by a line or a field |
| `Tab` / `Shift+Tab` | next or previous track |
| `PageUp` / `PageDown` | sixteen lines |
| `Home` / `End` | first or last line of the block |
| `Backspace` / `Delete` | clear the field, then step |
| `Ctrl+Z` / `Ctrl+Shift+Z` | undo, redo (`Ctrl+Y` also redoes) |
| `Ctrl+S` | save |
| `F12` | keep a picture of the window, into `Pictures/rocktamed/` |

## Entering notes

In the **note** column the letter keys are a piano: `Z S X D C V G B H N J M` is one chromatic
octave and `Q W E R T Y U` the white notes of the one above. The number keys pick the octave, and
the current octave is shown in the window. Notes above `D-6` are refused rather than clamped: that
is the last note the player can sound.

A typed note carries the **current instrument**, the slot picked in the instrument window (or
typed into a cell), and the cursor then drops by the edit step. Typing an instrument number in the
instrument column also makes it the current instrument.

In the **instrument**, **command** and **data** columns a hex digit shifts into the low nibble and
pushes what was there into the high one: `0` then `C` gives `0C`. The cursor stays put; only a
note or a delete steps. Commands are OctaMED's `0x00`–`0x1F`, with the data argument in hex; the
replay command set is [the reference](../spec/replay-commands.md) for what each one does.

Deleting a note clears its instrument too. An instrument number with no note is legal MED — the
player keeps it for the next note on that track — but it is never what pressing delete on a note
meant.

## Blocks and the play order

A new song has one block of 64 lines. Beside the block's number and name:

- the **line count** resizes the block;
- **add block** makes an empty block as wide as the song, 64 lines long, and puts it at the end of
  the play order — a block nothing plays is a block you cannot hear.

A block's **name** is typed beside its number, up to 64 characters. An unnamed one shows as
*Block #n*.

The **order strip** shows the blocks a song plays, in order. A click on an entry shows that block
and remembers it: playback starts there next time unless started over. Shortening a block drops
the cells past its new end, and an undo brings them back.

What is not here yet: editing the play order directly, and adding or removing sequences and
sections. Adding a block appends it, and the song plays the sections and sequences the module
already has.

## Playing

- **▶ play** (or `Space`) starts the song at the place it last stopped; **Shift-space** starts
  from the first entry even while a song is playing; **⇧⌘-space** (`Shift+Ctrl+space` off a Mac)
  starts the song's *block* from the top.
- **▶ block** plays the block on screen round and round.
- **follow** keeps the playing line in view, and the order strip marks the entry playing.

None of the shortcuts is taken while a text field is being typed into.

**M** and **S** in each track's head mute and solo tracks while playing: a silenced track keeps
running silently, so letting it back in picks up mid-note and in time. They are heard at once, are
not saved, and leave the music alone. On a MIDI track a silenced note is not sent. *reset M/S*
clears them all.

Edits made while playing change the song on screen, not the copy being played: stop and start
again to hear them.

## Undo

One keystroke is one undo, and undoing moves the cursor to the cell it changed. Typing after an
undo drops whatever was ahead in the history.

Every edit is undoable: cells, added and resized blocks, instruments and their settings, names, the
annotation, the licence, loaded samples, track colours and track names. A text field merges its
keystrokes into one step. A save marks a point the history stops merging at.

## Recording from a keyboard

With a MIDI input picked (built with `midi-input`), the keys play the current instrument and can
be recorded into the song. **rec** records each key that goes down at the cursor, with the current
instrument, and steps the cursor down like a typed note. The note entered is the one that plays
back what was heard: key 48 (the C under middle C) is C-3, moved by *transpose*, and an octave
higher on a MIDI instrument.

While the song plays with **follow** on, keys go into the block being played, at the line nearest
to when they were pressed, and a chord goes across tracks: each key takes the next free track to
the right. With follow off, they go in at the cursor.

On a MIDI instrument of an `.rmed` song the key's velocity is recorded too, and while the song
plays so are the release and any bend, controller or pressure, each at its time in the line, as
MIDI 2.0 events. A cell with events beside it shows a dot at its right-hand end; clicking the dot,
or *events* beside the block's size, opens a window listing the cell's events, where they can be
added, valued or deleted.

## A short walkthrough

1. Start `rocktamed` with no file: a new four-track song appears.
2. In the instrument window (`F2`), add an instrument: *+ sample…* for a WAV or AIFF, or
   *+ SoundFont…* for a font's patch ([Instruments](instruments.md)).
3. Back on the tracker (`F1`), pick the slot and type a few notes on track 1. `Z`, `S`, `X`, `D`
   are C, C#, D, D# in the current octave.
4. Press `Space` to hear it; adjust volume or instrument with commands such as `0C` (set volume) in
   the command column.
5. **add block** for a second block, enter notes there, and let the order strip play them.
6. Type a name in the block's name field and the song's name at the top of the left panel.
7. `Ctrl+S`, and choose where the `.rmed` goes.
8. `rocktamed-render song.rmed song.wav 30` writes the song out as audio — see
   [Playing and rendering](playing-and-rendering.md).
