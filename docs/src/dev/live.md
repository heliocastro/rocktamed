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
pads work whatever the tracker is doing, and it is to be **its own binary `rocktamed-live`** — for
live playing, not editing. **Esc** and **Space** always stop all audio.

This page is the design before any of it is built: the interaction as settled on 2026-12-30, three
layout ideas drawn for choosing, and the implementation steps. The RMED format is **not** touched:
pads and their groups live in the editor's settings for now.

## What a pad is

Every pad in the grid holds one of three things:

| Pad kind | What it holds | What a press does |
|---|---|---|
| **Block** | a block of the module, by number | plays that block, now or after the one playing |
| **Sample** | an instrument slot and a note (a kick, a stab, a vocal) | plays and mixes at once, any time; gated while held, or one-shot when the pad says so |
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
  boundary — and can be hit while a block loops or another sample ends. By default it is
  **gated**: it sounds while the pad is held and stops on release; a pad can instead be set to
  **one-shot**, which plays to its end regardless of release. Holding a sample pad does nothing
  else (it does not loop it). A note pad works the same way through the instrument it names.
- **Esc** or **Space** stops **all** audio at once (the Live block and samples), wherever the focus
  is. Neither key can be bound to a pad.
- Only one block plays at a time: pads do not layer blocks. A switch changes the block, its
  position and the line, and leaves tempo, echo, instruments' state and held notes alone.
- Defaults kept for now: a **long press** fills its ring for 400 ms; up to eight sample/note
  voices sound together (`limits::JAM_VOICES`), a new hit stealing the oldest.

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

## DJ A/B — two decks

For a real live jam across two modules, Rocktamed Live loads two at once:

- Each **deck** (A and B) holds its own module, its own pads, its own groups and its own key and
  MIDI-pad bindings, so the same keys mean different pads on A and on B.
- **One deck is active at a time**: only the active deck's pads and keys respond, and only it
  sounds. Activating a deck is one click on its tab (or a reserved key to be chosen) and it takes
  over the pads on screen.
- An **inactive** deck can be loaded, replaced by another module or removed. The **active** deck
  cannot: loading over it or removing it is refused until the other deck is made active — a module
  cannot disappear under a performance that is playing it.
- A deck holds the module only; what plays (the looping block, the samples sounding) belongs to
  the active deck's player. Switching decks stops the outgoing deck's sound — it is the one safe
  moment, since two decks never mix (to settle before building).
- Esc and Space stop all audio, whichever deck is active.

## The four ideas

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

### Idea D — DJ A/B, two decks

![Idea D: deck A active and deck B inactive with its own pads](pads/idea-d-decks-ab.png)

Two modules loaded at once as **deck A** and **deck B**, each with its own pads and its own key
and MIDI-pad assignments. One deck is **active** at a time (A, framed in the top bar); the other
is inactive and its pads are not live. The inactive deck can be loaded, removed or replaced;
the **active deck cannot be removed or loaded over** — switch to the other deck first. Switching
deck makes the other's pads and keys live. See *DJ A/B — two decks* above.

## Settled on 2026-12-30

1. **Own binary `rocktamed-live`**, for live playing, not editing. (The tracker's transport is not
   part of it, so there is no mixing with the tracker to decide; the shared audio output adapter
   moves into the library.)
2. **Sample pads gated by default**, with a per-pad option for **one-shot** (plays to its end on
   release).
3. **Long press on a sample pad does nothing** — only block pads loop, and sample pads do not
   respond to a hold beyond their gate.
4. **Defaults kept**: 400 ms long press for now, and the existing eight live voices
   (`limits::JAM_VOICES`), a new hit stealing the oldest.

Still open, to settle before the step that needs them:

- **Switching decks**: whether it stops the outgoing deck's sound (proposed above) or lets held
  notes ring out.
- **Where pads are remembered**: per module path in Live's settings file (proposed), so a deck
  opened again gets its pads and keys back.
- Whether a pad can be dragged from one deck to the other.

## Implementation steps

Each shippable and tested on its own:

1. **Move the audio output adapter to the library** so both `rocktamed` and `rocktamed-live`
   share it: the cpal stream, sample-format conversion and device pick out of the editor binary's
   `transport.rs`, behind the `audio` feature; the editor's own behaviour unchanged.
2. **The pad model and its settings.** `rocktamed::live`: decks (A and B), pad grid, pad kind
   (block, sample, note), per-pad gate/one-shot, block number or slot and note, group reference,
   key and MIDI-pad bindings; groups with name and palette index; parse and format for Live's
   settings file, keyed by module path, unknown lines skipped; a pad naming a missing block is
   reported, not fatal; the active deck refuses to load over or remove. No audio yet.
3. **The Live player.** An independent `Player` per deck in the callback: block pads use
   `play_block`/`next_block`, sample and note pads sound at once (gate and one-shot), long press
   does nothing on samples, stop-all silences everything, one deck sounds at a time, none of it
   allocates. Tested by rendering: tap A then B gives the samples of the order A, B; a sample pad
   hit lands on its frame and its gate releases; one-shot outlives its release; stop-all
   silences; the callback allocates nothing.
4. **The Live screen**, in its own `rocktamed-live` binary: deck tabs, the pad grid (ideas A and
   B), states (PLAY / NEXT / LOOP / HIT, the hold ring), the pad inspector and the groups/colour
   editor, the active deck's rule on load/remove. Snapshot pictures beside the editor's.
5. **Inputs.** Computer keys per deck with Esc and Space reserved, pointer and touch release,
   MIDI pad learn on a virtual port, and switching decks.
6. **Later, not yet:** pads saved in an RMED chunk (non-required, copyable), controller light
   feedback, and loading a module by drag and drop or a full-screen touchscreen mode.

## Why not now

Nothing here touches the RMED format or the replay core's semantics. The pad painting and the
three ideas are a mockup only: `examples/padmock.rs`, behind the `snapshot` feature, draws them
and is not built into the editor.
