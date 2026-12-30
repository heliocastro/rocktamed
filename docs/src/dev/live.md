<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# Rocktamed Live — the pad player

**Rocktamed Live** (`rocktamed-live`) is the pad player of [Phase 9 of the plan](../../../PLAN.md):
an independent player that opens a module of its own and plays it from a grid of pads, for
arranging a song live on a touchscreen, with the mouse, from the computer keyboard, or from a grid
controller such as a Novation Launchpad X.

It is its own player, not the tracker's transport: it has its own `Player` and its own module, so
pads work whatever the tracker is doing. **Esc** and **Space** always stop all audio, both Live
and anything the tracker is playing.

This page is the design before any of it is built: the interaction as settled on 2026-12-30, three
layout ideas drawn for choosing, and the implementation steps. The RMED format is **not** touched:
pads and their groups live in the editor's settings for now.

## What a pad is

Every pad in the grid holds one of three things:

| Pad kind | What it holds | What a press does |
|---|---|---|
| **Block** | a block of the module, by number | plays that block, now or after the one playing |
| **Sample** | an instrument slot and a note (a kick, a stab, a vocal) | plays and mixes at once, any time |
| **Note** | an instrument slot and a note as a MIDI note | sends the note at once (a sample, SoundFont or MIDI device) |

A pad shows its number (`P05`), its assignment (block name and number, or sample/note name),
its group colour, and its key or MIDI pad binding (`Q`, `note 40`). An empty pad shows only its
number.

## How a press behaves

- **Tap a block pad.** If no block is playing, it starts at once from its first line. If a block
  is playing, the press does not cut it: the pad becomes **NEXT** and the player moves to it when
  the current block ends, on the exact sample its last line's last tick ends. The latest pad
  pressed before the end is the one that plays next.
- **Hold a block pad** (long press, about 400 ms). A ring fills around the pad while the press is
  held; when it completes the block is **looping**, and the pad keeps a loop mark while it loops.
  Pressing the pad of the block already playing changes nothing: it loops from its first line
  anyway.
- **A sample pad** plays immediately and mixes into what is heard — no waiting for a block
  boundary — and can be hit while a block loops or another sample ends. A note pad works the same
  way through the instrument it names.
- **Esc** or **Space** stops **all** audio at once (the Live block, samples and the tracker's
  song), wherever the focus is. Neither key can be bound to a pad.
- Only one block plays at a time: pads do not layer blocks. A switch changes the block, its
  position and the line, and leaves tempo, echo, instruments' state and held notes alone.

The block half is what `Player::play_block` and `Player::next_block` already do (Phase 9 steps 1
and 2); a block switch is the same no-allocation of an order entry with length one, requested
through a latest-wins atomic. Sample and note pads are voices started at once: a one-shot or
gate across the pad's press and release, mixed by a small sampler in the callback, with no
allocation either.

## Groups and colours

Pads are coloured by **group**. A group has a **name** and a **colour** from the editor's track
palette (the 64 muted, bright, deep, pale and greyed colours the track heads already use), and a
pad takes its group's colour unless it has one of its own. Groups are the user's: a list of them
is shown beside the grid and in the pad editor, each with its swatch, its pad count and *rename*,
and a colour strip edits the picked group's colour. *+ new group* adds one.

## Inputs

- **Pointer and touch**: pads are large enough for a finger in the 4×4 idea, and respond on press
  and release so hold and release are known.
- **Computer keyboard**: each pad can be bound to a key; Esc and Space are reserved (stop all).
- **MIDI pad grids**: a Launchpad X (or anything sending MIDI notes) is bound in a *learn* step —
  press *learn pad…*, then press a pad on the controller. The grid can mirror the controller's
  8×8 layout (idea B) so the two agree. On a controller whose pads are lights, the grid sends each
  pad's colour and state back out when that is built (out of scope for the first steps).

## The three ideas

Drawn by `cargo run --features snapshot --example padmock` into `docs/src/dev/pads/`.

### Idea A — 4×4 touch pads

![Idea A: 4x4 touch pads with an inspector and groups on the right](pads/idea-a-touch-4x4.png)

Big pads for a touchscreen: blocks in the top two rows (Intro, Verse, Chorus, Break), samples
(kick, snare, clap, hat, riser) and note pads (bass, lead) below. The right panel is the pad
editor — kind (Block / Sample / Note), assignment, group, key and MIDI pad bindings — over the
named groups with their pad counts and the colour strip. Running block: **Chorus A** is looping
(ring badge), **Verse** is playing, **Chorus B** is queued (NEXT). Sample pads show a waveform,
note pads a little keyboard.

### Idea B — 8×8 Launchpad mirror

![Idea B: 8x8 Launchpad-shaped grid with group buttons down the right](pads/idea-b-launchpad-8x8.png)

The same pads as an 8×8 grid shaped like a Launchpad X, with a column of round group buttons on
the right as on the hardware. Rows of blocks, then samples, then notes, then empty pads. The
sidebar is compact: the picked pad's state, group chips, colour strip, its key, and the MIDI-pads
*learn* box that names the connected controller.

### Idea C — press states and the group editor

![Idea C: tap, queue, hold-to-loop and sample pads side by side](pads/idea-c-press-states.png)

Four pads enlarged to show what each gesture does: a tap starts a block at once; a tap while a
block plays queues it (NEXT); a long press fills the ring around the pad and leaves a loop mark;
a sample pad plays and mixes at once. On the right, the groups and colours editor: named group
rows, the selected group's colour strip, its hex value, and a note that it is saved with the
editor for now and `.rmed` is not touched yet.

## Questions to settle before building

1. **Where Live lives**: a screen of the editor (`F3`) with its own player, or a second binary
   `rocktamed-live` with the window to itself (better for a touchscreen set, and it then needs
   the audio transport moved out of the editor binary into the library). The mockups fit either.
2. **Mixing with the tracker**: whether Live's player and the tracker transport can sound
   together (both mixed in one callback with headroom) or Live takes over the output while it
   plays. Esc/Space stop both either way.
3. **Sample pad release**: gate (plays while held) or one-shot (plays to its end) — or per pad?
   Note pads are gated by the key; samples on the Amiga are usually one-shot, but pads are
   usually gated.
4. **Long press**: the threshold (400 ms proposed) and whether a long press on a *sample* pad
   does anything different (loop the sample? nothing?).
5. **Voice limit** for sample/note pads: how many sound together, and what a new hit steals
   (`limits::JAM_VOICES` already gives the editor eight live voices).

## Implementation steps

Each shippable and tested on its own:

1. **The pad model and its settings.** `rocktamed::live`: pad grid (16 or 64), pad kind, block
   number or slot and note, group reference, bindings; groups with name and palette index; parse
   and format for the settings file, unknown lines skipped; tests for round trip and bounds
   (a pad naming a missing block is reported, not fatal). No audio yet.
2. **The Live player.** An independent `Player` in the audio callback for Live: block pads use
   `play_block`/`next_block`; sample and note pads start at once and mix; stop-all silences Live
   and the tracker; allocation-free. Tested by rendering: tap A then B gives the samples of the
   order A, B; a sample pad hit lands on its frame; stop-all silences; the callback still
   allocates nothing.
3. **The Live screen.** The grid (idea A's 4×4 and idea B's 8×8 mode), pad painting (colour,
   name, number, PLAY / NEXT / LOOP / HIT states, long-press ring), tap/hold handling, the pad
   inspector and the groups/colour editor. Snapshot pictures beside the existing ones.
4. **Inputs.** Computer keyboard bindings with Esc and Space reserved, pointer and touch release;
   MIDI pad learn (note in, mapping to a pad) tested on a virtual port.
5. **Later, not now:** an RMED chunk (`[PADS]`, non-required, copyable) once pads in the song are
   wanted; controller light feedback; tablet/touchscreen full-screen mode if Live is its own
   binary.

## Why not now

Nothing here touches the RMED format or the replay core's semantics. The pad painting and the
three ideas are a mockup only: `examples/padmock.rs`, behind the `snapshot` feature, draws them
and is not built into the editor.
