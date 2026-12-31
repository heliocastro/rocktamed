<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# Rocktamed Live — the pad player

**Rocktamed Live** (`rocktamed-live`) is the pad player of [Phase 9 of the plan](../../../PLAN.md):
an independent player that opens modules of its own and plays them from a grid of pads, for
arranging a song live on a touchscreen, with the mouse, from the computer keyboard, or from a grid
controller such as a Novation Launchpad X.

It is its own binary, for live playing and not editing: its own `Player` and modules, its own
settings. **Esc** and **Space** always stop all audio.

This page is the design before any of it is built: the interaction settled on 2026-12-30, four
layout ideas drawn for choosing, and the implementation steps. The RMED format is **not** touched:
pads, setups and samples live in Live's settings for now.

## The main grid and its sources

The **main pad grid** is the performance layout, the pads that are played. Each pad holds one of
three things, and comes from one of three **sources**:

| Pad kind | What it holds | What a press does |
|---|---|---|
| **Block** | a block of a module, by number | plays that block, now or after the one playing |
| **Sample** | an instrument slot and a note (a kick, a stab, a vocal) | plays and mixes at once, any time; gated while held, or one-shot when the pad says so |
| **Note** | an instrument slot and a note as a MIDI note | sends the note at once (a sample, SoundFont or MIDI device) |

| Source | Where it comes from |
|---|---|
| **Setup A** | a module loaded in setup slot A, open on the right of the window |
| **Setup B** | a module loaded in setup slot B, open on the right beside A |
| **Live samples** | individual sample files loaded into Live only — they are in no module |

The two **setups A and B** open to the right, each with its own module (an `.rmed` or any song
Rocktamed reads) and its blocks, samples and instruments laid out as pads to drag from. Dragging a
pad from setup A, setup B or the live-samples list into a slot of the main grid **assigns it
there**: the main grid keeps a reference to its source (shown as a small `A`, `B` or `S` tag) and
what the pad plays, so one performance grid mixes assets from two modules and from the samples
loaded into Live. A pad dragged out keeps its colour and takes the binding of the slot it lands in.

A setup can be **unloaded**, and another module loaded into its slot, only when **none of its pads
is running** — no block or sample/note from it is sounding. While one is running, *unload* and
*load…* are greyed with the reason and the card says how many pads of it are running; stop them (or
let them end) and it can be unloaded. This is what lets the two slots be turned over while a jam
goes on: pads from a setup that is no longer needed are unloaded to make room for the next module.
Pads in the main grid that came from an unloaded setup stay where they are, greyed and silent, until
a setup is loaded into that slot again (to settle: or they are dropped instead).

**Live samples** are the second addition: a **sample pool** scanned from folders the user picks,
kept locally between runs like a collection library. *+ folder…* adds a folder to scan (recursively,
for WAV, AIFF/AIFC, IFF 8SVX/16SV by extension), *rescan* looks again, and a search field filters
the list by name or path. Each entry is a row to drag into a main pad; a missing file is shown as
such and its pad stays silent. A single sample file can also be added this way; either way samples
live in Live's settings, never in a module.

## Live samples and the two setups together

A performance can therefore hold: block pads from module A looping and queueing each other, a
sample pad from module B hit over them, and live-only sample pads (an airhorn, a vocal, a riser)
anywhere in the grid, all in one main grid. Blocks from two different modules still obey the
one-block-at-a-time rule: when a block pad from the other setup is queued, the block playing ends
and the other setup's takes over on the exact sample (two players, one per setup).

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

## Groups and colours

Pads are coloured by **group**. A group has a **name** and a **colour** from the editor's track
palette (the 64 muted, bright, deep, pale and greyed colours the track heads already use), and a
pad takes its group's colour unless it has one of its own. Groups are the user's: a list of them
is shown beside the grid and in the pad editor, each with its swatch, its pad count and *rename*,
and a colour strip edits the picked group's colour. *+ new group* adds one.

## Inputs

- **Pointer and touch**: pads are large enough for a finger in the 4×4 idea, and respond on press
  and release so hold and release are known. Pads are dragged from a setup or the live-samples
  list into the main grid.
- **Computer keyboard**: each main-grid pad can be bound to a key; Esc and Space are reserved
  (stop all).
- **MIDI pad grids**: a Launchpad X (or anything sending MIDI notes) is bound in a *learn* step —
  press *learn pad…*, then press a pad on the controller. The grid can mirror the controller's
  8×8 layout (idea B) so the two agree. Controller lights are later.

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

### Idea D — setups A and B dragged into the main grid, with live samples

![Idea D: main grid mixing sources, setup cards A and B, and live samples on the right](pads/idea-d-setups-mix.png)

The main grid mixes assets: a pad's `A`, `B` or `S` tag says which source it came from — blocks
and samples of module A (**Chorus A** looping, **Chorus B** NEXT), a `Clap` from setup B being hit,
and live-only samples (**Hat 909**, **Airhorn**, **Riser**). On the right:

- **Setup A — Lorelie.rmed**, idle: its pads to drag from, *unload* and *load…* enabled;
- **Setup B — Abba Forever.rmed**, 1 running: its `Clap` looping, *unload* and *load…* greyed
  with *drag out, then unload*;
- **Live samples — not in any module**: `+ sample…`, eight live-only samples as pads to drag, kept
  in Live's settings and not in the song.

A pad is being dragged from setup B (outlined pad `Clap`, the ghost over slot P11, *drop here* in
orange). The main grid is 16 pads; the larger 8×8 form of idea B is the other layout.

## Implemented so far — first approach (2026-12-30)

The initial idea D is built: `rocktamed-live` (binary, `gui,audio`) over `rocktamed::live`
(model, settings, pool, engine).

- **Main grid** 4×4 with source tags (`A`/`B`/`S`), default 16-key map (Esc/Space stop all),
  group colours, PLAY / NEXT / LOOP / HIT marks and the hold ring.
- **Setups A and B** open on the right: *load…* opens any song Rocktamed reads, source pads (blocks
  and sample instruments) drag into the grid, *unload* and *load…* refuse while any pad of that
  setup is running or queued.
- **Sample pool** card with *+ folder…*, *rescan*, search, selection and drag; folders and entries
  kept in Live's settings (`rocktamed/live` beside the editor's settings file). Each sample remembers
  the **key** it plays at (25 = C-3, natural), adjustable in the pool or the pad inspector and kept
  with the sample for the next load.
- **Pads**: tap starts or queues a block (NEXT), a long press (400 ms) loops it (LOOP); sample,
  note and live-sample pads sound at once, gated while held by default with a per-pad *one-shot*
  toggle in the inspector; hold on a sample does nothing more; Esc/Space stop all.
- **Clear all** beside Stop all empties every pad except the one left playing on loop; a **BPM**
  control in the top bar starts with the tempo of the first module loaded and is adjustable: drag
  it up or down, or use ↑/↓ (±1) and ←/→ (±5); the running engine takes the new tempo on its next
  buffer without stopping.
- **Not yet** (still open above or in the next steps): MIDI pad learn; the group editor (rename,
  recolour, add a group, a pad's own colour) — the six starter groups can be assigned only;
  editing a pad's key; full Amiga-period pitch and MIDI-instrument pads (the sampler plays PCM at
  `2^((note-25)/12)` around C-3 and leaves MIDI slots silent); pads left in the grid by an
  unloaded setup stay greyed and silent; changing any pad assignment or loading a setup reopens
  the audio stream; the audio output adapter lives in the Live binary and is not yet shared with
  the editor.

## Settled on 2026-12-30

1. **Own binary `rocktamed-live`**, for live playing, not editing. (The tracker's transport is not
   part of it; the shared audio output adapter moves into the library.)
2. **Sample pads gated by default**, with a per-pad option for **one-shot** (plays to its end on
   release).
3. **Long press on a sample pad does nothing** — only block pads loop, and sample pads do not
   respond to a hold beyond their gate.
4. **Defaults kept**: 400 ms long press for now, and the existing eight live voices
   (`limits::JAM_VOICES`), a new hit stealing the oldest.
5. **Setups A and B open to the right**, their pads and pads of live-only samples dragged into the
   main grid; a setup can be unloaded or replaced only when none of its pads is running.
6. **Live-only samples** are loaded into Live's settings, never into a module.

Still open, to settle before the step that needs them:

- **What an unloaded setup leaves** in the main grid: greyed pads that wake when a setup is loaded
  into that slot again (proposed), or dropped pads, or unloading refused while any of its pads is
  assigned.
- **Cross-setup blocks**: what carries when a queued block from the other setup takes over at the
  end of the playing one — tempo, echo, instrument channel state.
- **Drag semantics**: a drag copies the source pad (proposed) or moves it; whether the source keeps
  its own key/binding and colour; whether a main-grid pad can be dragged to move it.
- **Where settings live**: one Live settings file keyed by module path for setups, plus the live
  samples library with each sample's path, size and checksum.

## Implementation steps

Each shippable and tested on its own:

1. **Move the audio output adapter to the library** so both `rocktamed` and `rocktamed-live`
   share it: the cpal stream, sample-format conversion and device pick out of the editor binary's
   `transport.rs`, behind the `audio` feature; the editor's own behaviour unchanged.
2. **The pad and setup model, and Live's settings** — `rocktamed::live`: setups A and B (module
   path and its source pads), the main grid (kind, source tag, block number or slot and note, group,
   gate/one-shot, colour, key and MIDI-pad bindings), live samples with location and checksum,
   named groups with palette colours; parse and format for Live's settings file, unknown lines
   skipped; pads naming a missing block are reported, not fatal. No audio yet.
3. **The Live player** — an independent `Player` per setup in the callback: a block pad from a
   setup uses `play_block`/`next_block`, with the hand-off when a queued block comes from the
   other setup; sample and note pads sound at once (gate and one-shot, long press ignored); stop-all
   silences everything; the unload rule is enforced against what is running; none of it allocates.
   Checked by rendering: A then B equals order A, B; a sample pad hit lands on its frame and its
   gate releases; one-shot outlives release; a live-only sample mixes in; stop-all silences;
   callback allocates nothing.
4. **The Live screen**, in its own `rocktamed-live` binary — main grid (ideas A and B) with source
   tags and states (PLAY / NEXT / LOOP / HIT, the hold ring), the setup A/B cards with running
   counts and unload/load gating, the live-samples card, drag from sources into the grid (idea D),
   the pad inspector and groups/colour editor; snapshot pictures beside the editor's.
5. **Inputs** — computer keys per main-grid pad with Esc and Space reserved, pointer and touch
   release, MIDI pad learn on a virtual port.
6. **Later, not yet:** pads saved in an RMED chunk (non-required, copyable), controller light
   feedback, full-screen touchscreen mode, loading a module by drag and drop.

## Why not now

Nothing here touches the RMED format or the replay core's semantics. The pad painting and the
four ideas are a mockup only: `examples/padmock.rs`, behind the `snapshot` feature, draws them
and is not built into any program.
