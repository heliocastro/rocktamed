<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# Rocktamed — plan

Reimplementation of **OctaMED SoundStudio** (Amiga, RBF Software / Teijo Kinnunen,
1996–1997) in Rust. Living document: it is updated in the same commit as the work it describes.

## Why not a straight decompilation

The shipped distribution contains two very different kinds of binary. This distinction drives the
whole strategy, so it is stated first.

| Artifact | On-disk | Decrunched | Nature | Decision |
|---|---|---|---|---|
| `OctaMED` | 256 KB | ~1.7 MB | GUI/editor, self-decrunching, needs `powerpacker.library` | **Do not decompile.** Rewrite. |
| `Player_std.code` | 14 KB | 6.5 KB code | 4-channel Paula replay | **Disassemble.** |
| `Player_8.code` | 12 KB | 6.4 KB code | 5–8 channel replay | **Disassemble.** |
| `Player_mix.code` | 27 KB | 16.6 KB code | software mixer | **Disassemble.** |
| `Player_midi.code` | 17 KB | 9.4 KB code | MIDI output | **Disassemble.** |

Evidence for the sizes and the packing is in [the recon log](docs/src/re/01-recon.md).

The 1.7 MB main executable is overwhelmingly AmigaOS glue — Intuition gadgets, `asl` and `reqtools`
requesters, AmigaGuide help, ARexx ports. None of that has a Rust counterpart; it would be
translated only to be deleted. The editor is therefore respecified from observable behaviour
(the manual, the help files, the running program under emulation), not recovered from machine code.

The four replay overlays are the opposite case: small, **not packed**, and they are the only place
where the exact semantics of OctaMED's effects, timing and mixing are recorded. Those semantics are
what a reimplementation gets wrong, so that is where disassembly effort goes.

## Phases

### Phase 1 — module format (done)

Parse MMD0/MMD1/MMD2/MMD3 into plain Rust data. This is pure data handling with no behavioural
guesswork, so it comes first and gives every later phase something to load.

Source of truth: the published MMD structure documentation shipped with OctaMED and the MED
developer material. **Marked as unverified against the binaries** — Phase 2 revalidates every field
that the replay code actually reads.

Deliverable: the `rocktamed::mmd` module, no dependencies, tests built on synthetic modules, and a
normative [format specification](docs/src/spec/mmd-format.md).

The last open part, *done 2026-12-27*: the extension block's words from +68 are the tracks' names and
effect groups, each group with an echo of its own ([log](docs/src/re/30-effect-groups.md)). The original's
player ignores the groups, so this one does; an import takes the names.

### Phase 2 — replay semantics from disassembly (done)

The container comes first: `tools/hunk.py` parses the `loadseg()` hunk format and its
`HUNK_RELOC32` tables, so absolute addresses resolve instead of printing as raw longwords. The
resulting segment map is in [the hunk layout log](docs/src/re/03-hunk-layout.md); the overlays
are stripped, so no symbol names are recoverable.

Then disassemble the four overlays with `capstone` (`CS_ARCH_M68K`). Recursive descent, not a
linear sweep: the code hunks have pointer tables embedded in them, and a sweep silently
desynchronises after the first one. `tools/disasm.py` reaches 90–95% of each code hunk and reports
the gaps; the method and capstone's several plausible-looking wrong answers are in
[the disassembly log](docs/src/re/04-disassembly.md).

Targets, in order of value:

1. the effect-command dispatch table — which of the 0x00–0x1F commands exist and what each does,
2. the per-tick update (tempo, groove, delays, note retrigger),
3. `Player_mix`'s inner mixing loop — interpolation, volume scaling, clipping, echo/stereo split,
4. `Player_midi`'s message construction.

Output: an annotated disassembly in the reverse-engineering log, and a normative replay
specification next to the format one. Rust follows the specification, not the register allocation.
Phase 2 also revalidates every field Phase 1 took from documentation rather than from code.

**Closed.** All four targets are read, the specification exists, and the revalidation is in
[20](docs/src/re/20-format-revalidation.md) — twenty-eight fields confirmed, and the file header's
"editor state" corrected to the player's live position registers. Five quantities are **declared
out of scope**: the two mixer volume tables, the pan word, the echo buffer length and the
interrupt handler behind `0x770(a6)`. The editor allocates all of them at run time and they are
provably absent from the overlays, so recovering them means unpacking the 1.7 MB main executable —
which [the recon](docs/src/re/01-recon.md) ruled out for the same reasons it still holds. They are
calibration, not semantics, and Phase 3 can fit them by ear.

### Phase 3 — replay core in Rust (done)

Sample-accurate player, no I/O, driven by a caller-supplied buffer. Cross-checked against the
Phase 2 specification and against real modules rendered by the original under emulation.

`rocktamed::replay::Player` implements the specified command set. Its one invariant worth stating
is that **the audio callback owns the buffer size**: a tick that straddles a buffer boundary is
carried, and a test renders the same module in 1-, 7-, 64- and 333-frame chunks and asserts the
output is identical to one large call.

The player's per-flush queues are fixed-capacity and count what they drop, so a render never grows
a heap buffer on the audio thread; a flush happens every 1024 frames so a long call delivers all
of its messages.

Where the specification leaves something open the choice is marked `ponytail:` in the source rather
than hidden. Open at present: the synthetic instrument's waveform-as-envelope commands, which no
module to hand uses ([10](docs/src/re/10-synth.md)).

The core applies a fixed quarter-scale mix headroom — Paula sums four channels, so four channels
cannot clip — and does not otherwise manage loudness. That belongs to whatever drives it. A test
with a thread-local counting allocator asserts that a render allocates nothing, so the callback's
promise is checked rather than only stated.

- [x] sequencing, the per-line and per-tick command set, 8-bit sample playback
- [x] offline rendering to WAV, with no audio dependency
- [x] parses and renders 679 real modules — `MMD1`, `MMD2` and `MMD3`; 8-bit, 16-bit,
  multi-octave, synthetic and hybrid instruments
- [x] the tempo scales, from the constants recovered in Phase 2
- [x] song order from the `MMD2`/`MMD3` section table
- [x] audit the core against the replay specification, clause by clause
- [x] verify against the same modules rendered by the original under emulation
  ([29](docs/src/re/29-original-verification.md))

### Phase 4 — audio output (done)

`cpal` (Apache-2.0) is the choice: it is the portable, callback-based option, it is the one the Rust
audio ecosystem actually standardised on, and it pulls in no runtime.

It is wired in behind the **optional `audio` feature**, so the library, its tests and the offline
renderer build and run with no dependencies at all:

```
cargo test                                              # no dependencies
cargo test --features audio                             # plus the adapter's own tests
cargo run --bin rocktamed-render -- song.med out.wav    # no dependencies
cargo run --features audio --bin rocktamed-play -- song.med
```

The core renders interleaved stereo `f32` at whatever rate it is handed, so the adapter bridges
only the three things the **device** chooses and the core does not:

- **Sample format.** `F32`, `I16` and `U16`, through one generic stream function, rather than only
  the format the machine in front of us happens to use.
- **Channel count.** A mono device gets the two sides summed — not the left one only, which is the
  easy mistake. Two or more get the pair, and anything past the pair stays silent: this is a stereo
  player and inventing a surround layout would be worse than silence. The machine this was written
  on has a four-channel interface at 192 kHz, which an earlier version of the adapter refused
  outright with "need a stereo device".
- **Buffer size.** The callback renders through a scratch buffer allocated once, outside; a callback
  asking for more frames than it holds is served in several passes. That is only safe because the
  core carries its tick remainder across calls, which is what
  `buffer_size_does_not_change_the_output` exists to protect.

The adapter's own callback allocates nothing, blocks on nothing and does no I/O, and a test
asserts that a core render allocates nothing. The editor's playback, which mixes SoundFonts and
plugins into the same callback, adds non-blocking `try_lock`s on their voices: a slot whose lock
the UI holds plays without it for that piece and keeps its messages for the next (Phase 7), and
whether OxiSynth itself allocates inside its render is still unchecked. The fixed sizes those
queues and buffers depend on — slots, piece frames, outbox and event capacities, dumps, the take
cap — live in `rocktamed::limits`, so what happens past a limit is audited in one place.

- [x] the adapter, across sample formats and channel counts
- [x] played on a real device — a 4-channel interface at 192 kHz, no stream errors, and audible
- [x] its renders compared against the original under Phase 3
  ([29](docs/src/re/29-original-verification.md)); it has not been compared by ear through a
      device, and the render comparison is what stands in for that

#### Offline output

Two formats, chosen by the output file's extension:

| Extension | Needs | Why |
|---|---|---|
| `.wav` | nothing | 16-bit PCM in a 44-byte header is smaller than any dependency that writes it |
| `.flac` | the `flac` feature, `flacenc` (Apache-2.0) | a real codec — LPC order search, Rice partitions, stereo decorrelation — and writing one to avoid a dependency would be the wrong trade |

`flacenc` is pure Rust, so FLAC costs no C toolchain, and both stay behind their own feature so
`cargo test` and the WAV path remain dependency-free. Checked against `ffmpeg`: a FLAC render
decodes back to samples identical to the WAV render of the same module, at about 65% of the size.

```
cargo run --features flac --bin rocktamed-render -- song.med out.flac 30
```

### Phase 5 — editor UI (done)

`egui` + `eframe` on the `wgpu` backend, behind the optional `gui` feature. A tracker screen is a
large grid of monospace cells redrawn every frame, which is exactly immediate mode's shape; menus,
tables and file dialogs come for free and it is portable without per-platform work.

Rejected: `blade` (Zed's graphics layer) — it is a GPU abstraction, not a widget toolkit, so it
leaves the entire UI to be written by hand for no benefit at this scale. Bare `wgpu` stays open as
an option only if a pixel-exact reproduction of the original 640×256 planar screen is wanted, in
which case the UI is software-rendered into one texture.

**Re-checked 2026-12-30: keep `egui`, do not move to `gpui`.** GPUI left the Zed repository for
[its own](https://github.com/zed-industries/gpui) on 2026-12-09, Apache-2.0, released 0.3 on
crates.io, and targets macOS, Linux, Windows, the web and (experimentally) iOS. It is a real
general-purpose option now, so the earlier "not a general-purpose library" no longer holds. The
decision stands because what it would buy is not what this editor needs: the grid already draws
only the visible rows (`show_rows`) and holds its frame budget, and the heavy work is audio on
another thread. Moving would rewrite the tracker, the instrument window and the events window with
about 340 `egui` call sites — custom painting (grid, waveform), keyboard handling taken ahead of
widgets, the `egui_kittest` snapshot tests, the screenshot and the close request handling — weeks
of work with high regression risk, for a toolkit at 0.3 without a snapshot harness, whose
strengths are Zed-scale text shaping and web targets, neither of which a tracker needs. Revisit if
the editor comes to need web/WASM, text at Zed's scale, or `egui` stops being maintained.

```
cargo run --features gui --bin rocktamed -- song.med
```

- [x] the pattern grid, the block list and the instrument list — a read-only viewer
- [x] transport: play the module being viewed, with the playing line following along
- [x] editing: type notes, commands and instrument numbers into the grid — the key map is in
      [The editor](docs/src/dev/editor.md)
- [x] saving — by patching edited cells into the file that was opened, which is not the same
      thing as an MMD *writer*; see [The editor](docs/src/dev/editor.md) for where that stops
- [x] undo and redo, one keystroke at a time
- [x] adding and resizing blocks, which needed the writer to relocate what no longer fits

Transport needs both features: `cargo run --features gui,audio --bin rocktamed`. Built with
`gui` alone the editor still opens and says so.

Two decisions worth recording, both about the 60 fps the follow needs:

- **The grid draws only the rows the viewport shows.** A 128-line block on sixteen tracks is two
  thousand cells, and formatting all of them every frame does not hold 60 fps. `show_rows` makes
  the per-frame cost proportional to the window rather than to the block.
- **The playhead crosses to the UI through one atomic.** The player lives on the audio thread and
  the UI never touches it; the callback packs order, block, line and tick into a `u64` and stores
  it once per callback, and the UI loads it each frame. Wait-free both ways, no queue, and the UI
  always reads a whole position rather than parts of two. Starting playback builds a stream and
  stopping drops it, which is the entire control protocol.

The frame rate is displayed in the editor rather than asserted here, because it depends on the
window size and the machine.

Saving turned out not to need the writer. Editing changes cells and nothing else, and a cell is
the one thing in an MMD file whose size never moves, so `Module::save` patches the edited cells
into the image the module was parsed from and leaves every other byte alone. All 679 corpus
modules come back byte for byte, which is a stronger guarantee than a serialiser could give: the
instrument extensions, the palette and the block command pages this reader does not model survive
because they are never rebuilt.

The same idea then took the writer as far as it needs to go. A structure that outgrows its place —
a block that gained lines, a block table that gained an entry, a play sequence that got longer — is
appended to the end of the file and its pointer patched, so the file grows but nothing that was
already in it moves. All 679 corpus modules survive gaining a block. A laying-out writer would
have to model every structure in the file to avoid dropping one, and would buy only a smaller
file.

Undo never needed any of it — a cell edit records the note on either side of itself — and it is
in. Structural edits joined that history later, so shortening a block is undoable too; an undo
brings back the cells it dropped.

The viewer comes first deliberately: it puts every part of the parser in front of a human at once,
which is the one kind of check 679 automated renders cannot give. Nothing in it edits anything, so
a bug in it cannot damage a module.

### Phase 6 — external instruments: SoundFont and plugins (done 2026-12-27)

OctaMED already has the idea this needs. An instrument slot with a MIDI channel set is a voice the
module does not carry: `Player_midi` turns its notes into MIDI bytes and pushes them out of Paula's
UART ([18](docs/src/re/18-midi-pass.md)), and whatever is on the other end of the cable makes the
sound. Rocktamed mutes those slots today. This phase puts something on the end of the cable.

**What the corpus says first.** Not one of the 679 modules declares a MIDI instrument. So nothing
here fixes a song anyone has; it is for songs written in the editor from now on, and for the one
optional extra below. It also means there is no test material, which shapes step 1.

**The seam is the MIDI byte stream, not an instrument API.** The replay emits exactly what the
original would have sent — note on and off from the MIDI pass, program change `0x1C`, the
controllers and pitch bend of [17](docs/src/re/17-midi-commands.md) and
[18](docs/src/re/18-midi-pass.md), running status and all — each stamped with the output frame it
belongs to:

```rust
pub trait MidiSink {
    /// `frame` is the output frame the message belongs to. Called from the audio thread:
    /// no allocation, no locking, no I/O, and a sink used there must be `Send` (the trait does
    /// not require it: a CLAP instance cannot honestly be `Send`).
    fn event(&mut self, frame: u64, message: &[u8]);
    /// A note for a SoundFont slot of its own, tagged with the slot and never part of the MIDI
    /// stream; a sink that is a cable ignores it. The default is that no-op.
    fn slot_event(&mut self, _frame: u64, _slot: u8, _message: &[u8]) {}
}

/// A sink that sounds: given a piece's messages, it adds what they play to that piece.
pub trait Voice: MidiSink {
    /// Mix whatever the sink synthesises into `piece`, interleaved stereo, at most `PIECE` frames.
    fn play(&mut self, piece: &mut [f32]);
}
```

`MidiSink` is the cable and `Voice` the thing that sounds, because there is one kind of thing on
the other end of a MIDI cable; `midi::render` runs the player in pieces of `PIECE` frames and fans
each message out to every `Voice`. That keeps every backend below out of the replay core, and it
keeps the core faithful: what it produces is what `Player_midi` produced, not a reinterpretation
of it.

**Steps, each one shippable and checked on its own:**

1. **Emit the stream and verify it byte for byte against the original.** *Done:* 372 bytes out of
   372 identical, loop point included ([25](docs/src/re/25-midi-capture.md)). FS-UAE can put the
   Amiga's serial port on a TCP socket (`serial_port = tcp://…`), so the harness from
   [22](docs/src/re/22-emulation.md) can record exactly what `Player_midi` sends while
   OctaMEDPlayer plays. The test modules have to be built — the corpus has none — by setting MIDI
   channels on instrument slots, which means teaching `Module::save` to write the instrument
   table, the first of the "still only read" parts it would learn. This step alone replaces a
   documented guess with a byte-exact check, which is the strongest verification anything in this
   project has had.
2. **Standard MIDI file export — done.** `rocktamed-render song.med out.mid [seconds]` writes a
   format 0 file (`midi::smf`): one track, 500 ticks a quarter at 120 BPM so a tick is a
   millisecond, and every note still held when the render stops released there. It makes every
   MIDI module playable by any sequencer, SoundFont player or DAW on the host with no code of ours
   in the audio path at all.
3. **SoundFont (`.sf2`) playback — done**, behind the `sf2` feature, with
   [RustySynth](https://github.com/sinshu/rustysynth) (pure Rust, MIT). (Replaced by OxiSynth in Phase 7, for the controls of
   Polyphone's plugin; what follows describes the first form.) `sf2::Synth` is a
   `MidiSink` that renders the font in pieces cut at each message's frame and adds it to the
   player's mix, so a note starts on the frame it was sent whatever the buffer size. It works in
   `rocktamed-render --sf2` and in the editor, which loads a font from a file dialog and picks
   each MIDI instrument's preset from it by name ([The editor](docs/src/dev/editor.md)). Not
   done: the font's level against the samples is RustySynth's default. The original has no
   SoundFont to measure it against, so it wants a gain setting rather than a derived constant.
4. **Plugin hosting — VST3 first, done in its first form.** No CLAP plugins were installed where
   this was built, but 43 VST3 instruments were, so VST3 went first. It is behind the `vst3`
   feature, through [vst3-host](https://github.com/HelgeSverre/rust-vst3-host) (MIT), which keeps
   VST3's COM behind a safe API. `vst3::Synth` is a `MidiSink` shaped like the SoundFont one. It
   plays a song's MIDI instruments in `rocktamed-render --vst3` and in the editor, which scans,
   loads and remembers a plugin and opens its own window. A plugin for
   each slot and its state in the song came with Phases 7 and 8. Not done: out-of-process hosting.
5. **CLAP, behind a `clap` feature, with [Clack](https://github.com/prokopyl/clack)'s
   `clack-host`** (0.2) — *done in its first form.* `clap::Synth` is a `MidiSink` shaped like the
   VST3 one and plays a song's MIDI instruments in `rocktamed-render --clap synth.clap`: it loads
   the first plugin of the file, sends the messages as CLAP MIDI events at their sample offsets
   and adds the output to the mix. Osirus, a CLAP synth, played a song's slots turned into MIDI
   instruments (2026-12-27): it sounds, by its level; nobody has listened. **In the editor — done (2026-12-27).**
   `src/plugin.rs` makes one thing of both kinds: scan, picker, window, state, and `api` 2 in an `.rmed`. A
   plugin is loaded in two halves, a `Synth` for the audio thread and a `Plugin` that stays on the main
   one, so nothing is `Send` by force; an instance let go of while a stream still plays it is destroyed on
   the main thread once the stream is gone. A plugin's window on macOS wants an `NSWindow`, made with `objc2` and its
   AppKit crates (MIT), which `eframe` and `vst3-host` already build. Not done: embedding a view on Linux
   and Windows, CLAP's timers and file descriptors, which Linux plugins may want for their windows, presets
   outside a plugin's own window, and a restart a plugin asks for. **VST2 is out of scope for
   good:** its SDK has not been licensable since 2018.

**Where the mapping lives.** A MIDI slot says "channel 3, preset 12"; something has to say "channel
3 is this `.sf2`, bank 0" or "channel 3 is this plugin, with this state". That is not in the MMD
format and must not be smuggled into it — OctaMED would not know what to do with it, and a module
saved by Rocktamed has to stay a module OctaMED can open. It goes in a sidecar next to the module,
`song.med.instruments`, which a module without one simply does not need.

**The optional extra: replacing a sampled instrument.** With a sink in place, pointing a *Paula*
instrument slot at a SoundFont preset instead of its sample is a small step in the code and a
large one for the song, because it stops being the song as written. It is an editor feature,
opt-in per slot, stored in the same sidecar, and it is never the default: the default is always
what OctaMED would have played.

**What this phase does not do.** Emulate a particular MIDI module of the period — an MT-32, an SC-55
— whose sound these songs may originally have been written against. A SoundFont of one is the
user's to choose.

### Phase 7 — the instrument window (done)

Today instruments are managed from a list on the left of the tracker and a panel that grows a
control per feature. It does not scale to four kinds of instrument. The tracker gets a second
window, switched to from the tracker and back, that owns every instrument.

**One window, one instrument at a time, four kinds.** Each slot is individual, so a song can hold
any mix: several SoundFonts, several plugins, MIDI slots, and sample waves.

| Kind | Window holds | Where it is stored |
|---|---|---|
| Sample | the sample editor, like OctaMED's: waveform, range selection, loop, cut/copy/paste, volume, tuning | the module, as today |
| SoundFont | the `.sf2` to use and a patch picker listing its presets | sidecar `song.med.instruments` |
| MIDI | the output device and the channel, as `Player_midi` already takes it | channel in the module; device in the sidecar |
| VST3 | the plugin, a patch picker, and a button to open the plugin's own GUI | sidecar |

The sidecar is the one from Phase 6: nothing here goes into the MMD, and a module saved by
Rocktamed stays one OctaMED can open. A slot's kind is *sample* unless the sidecar says otherwise,
so a song without one plays as OctaMED would play it.

**Common to all four:** add and remove an instrument (which needs the instrument table writer to
grow and shrink, undoably), a name field, and a **virtual keyboard along the bottom of the window**
that plays the slot being edited — through the sample voice, the font, the MIDI port or the plugin,
whichever the kind is. The computer keyboard's note keys drive it too. The keyboard does not
replace the MIDI input of Phase 5; both play the same slot.

**The instrument list on the left of the tracker goes away** once the window manages them. The
tracker keeps only the current instrument number for note entry, which the window sets.

**Steps, each shippable and checked on its own, in this order.** After step 1 work stops and the
result is handed over for testing before step 2 starts.

1. **The window, the virtual keyboard, add/remove, and the sample instrument with its editor —
   done, accepted on 2026-11-20 as the first installment.** `F1`/`F2` switch screens; the left-hand list is gone
   ([The editor](docs/src/dev/editor.md)). Verified against the corpus: for every sample slot of
   all 679 modules, emptying it saves an empty slot, and putting it back saves the module byte for
   byte. `Module::save` learned to clear a removed slot's pointer, and only where the file had a
   sample — two modules point at slots that parse as empty, and the first attempt zeroed those.
   Bugs and enhancements found in use are taken up later, alongside the steps below.
2. **SoundFont instruments — done, as a slot kind of their own (2026-11-20).** A first form made
   SoundFont one of a MIDI instrument's destinations, routed by channel; that tied fonts to
   sixteen channels and made two slots on one channel hear each other, and was backed out the
   same day. Now a slot is a sample, a MIDI instrument, or a SoundFont instrument with its own
   font and patch. `Player::set_font_slots` marks the slots, and their notes go to
   `MidiSink::slot_event` tagged with the slot, never into the MIDI stream, so the byte-exact
   `Player_midi` stream is untouched. Key is the MED note + 23 (C-3 is 48), velocity as for MIDI,
   fixed at note on. In the module the slot is empty; the sidecar `song.med.instruments` holds
   the font and patch, and the track colours. Not done: volume changes during a note, pitch
   commands, and the MIDI commands (`0x3x` and the rest) on SoundFont slots.
   MIDI instruments keep *plays through*: nothing, VST3, and next a MIDI device.
   **The SoundFont panel, after Polyphone's plugin — done (2026-11-20), on OxiSynth.** A first
   panel on RustySynth had to leave half of Polyphone's controls out: RustySynth keeps its
   reverb and chorus parameters, per-key tuning and voice count to itself. So the synth was
   replaced by [OxiSynth](https://github.com/PolyMeilex/oxisynth), a pure-Rust port of
   FluidSynth (LGPL-2.1, compatible with this project's GPL-3.0-or-later), which exposes reverb
   room size, damping, width and level, chorus level, depth and speed, a 128-key tuning table
   per channel, and reads `.sf3` through `lewton`. The panel now has gain, Open… and recent
   fonts, the patch list, reference pitch and transposition, velocity curve, temperaments with
   tonality, reverb and chorus, and Panic, kept per slot on a sidecar `tone` line; Polyphone is
   credited in the README. Costs found and accepted: OxiSynth is a 0.1.0 release; it takes
   events at 64-frame block boundaries (≤ 1.5 ms late); its synth cannot share a font, so each
   SoundFont slot keeps a synth of its own, made once and kept across streams; it does not list
   a font's presets, so `sf2` reads them from `phdr` itself. Not checked: whether it allocates on
   the audio thread. Still missing from Polyphone's plugin: velocity to filter cutoff, the voice
   count. `cargo run --release --features sf2 --example fonts` surveys every font in `assets/`.
   **Formats still to do**, each converted to an SF2 image in memory and each needing real files
   in `assets/` first: **sfz** (a text format over WAV/FLAC/Ogg samples; WAV is already read by
   `import`) and **DLS** (RIFF, PCM; the closest to SF2). sf3 has no test file yet either.
   **Follow-up (2026-11-20):** the panel's on/off switches sit left of their titles — on the right
   they stretched the Reverb box and pushed Chorus off the window — and its rows of boxes wrap.
   The editor plays 6 dB above the original's level by default, with a soft limiter; see "Audio
   output" in [The editor](docs/src/dev/editor.md).
   **Snapshot tests (2026-11-20).** The panel's layout went round four times on descriptions of
   screenshots, twice made worse. `egui_kittest` (MIT/Apache-2.0, egui's own) renders a panel to
   a PNG kept in `tests/snapshots/` and fails on any change, behind a `snapshot` feature so plain
   `cargo test` stays dependency-free: the dependency is justified by layout being checked by
   looking at it, by the agent as well as the user.
   Whole-window pictures for publishing (2026-12-23): `Editor::draw` is the window apart from
   eframe, and an ignored `screens` test draws modules from `tracks/` into `target/screens/`.
3. **MIDI device — done (2026-11-21).** A MIDI instrument's *plays through* has **MIDI device**:
   an output port, the slot's channel, an optional bank select before each program change, and
   *send patch* to hear the patch at once; the song sends its programs as OctaMED does. Kept in
   the sidecar as `midi <slot> <bank|-> <port>`. Behind `midi-output`, through `midir`, which
   `midi-input` already brought: no new dependency; `midi-input` turns `midi-output` on, after a
   build with only the first left MIDI device greyed out and the machine's devices (a Melodee
   FM-1 among them) apparently unlisted. The audio thread queues messages for a
   thread per port and never touches CoreMIDI or ALSA. Checked end to end on macOS through a
   virtual port: the bytes arrive as sent. *Since 2026-12-27* MIDI dumps go to every port in use, and
   the song's messages are held until their audio is heard, by the latency the output reports; live
   ones are not. Checked on virtual ports and by the clock, not against a device's sound.
3b. **Audio take and monitoring — done.** An input recorded while the song plays from its start,
   written as `song.med.take.wav`, mixed into `rocktamed-render` (resampled, at the sidecar's
   offset; `--no-take` leaves it out). Checked offline with a known tone; not yet recorded through
   an input by ear.
   **Monitoring — done:** the input heard through the output with the song, through a ring of
   atomics and a rate-converting reader with a 20 ms cushion against clock drift (tests feed it
   buffer by buffer at 48 → 44.1 kHz); an input opens and streams, and it has not been heard by
   ear yet.
   The editor plays the take with a song played from its start (2026-12-27).
   Not done: the offset is set by hand, not measured; the input's thread stops at 128 MiB of
   samples — a little over five minutes of stereo at 48 kHz — drops the rest and says so when the
   take ends.
4. **VST3 per slot,** last because it is the heaviest: a plugin instance per slot (the "plugin per
   MIDI channel" left over from Phase 6 step 4), the patch picker, and its window. Saving a
   plugin's state with the song comes here. In installments:
   - **an instance per slot — done (2026-12-21).** Each VST3 slot names its plugin in the sidecar
     (`vst3 <slot> <path>`) and gets an instance of its own, the same plugin in two slots
     included, playing the slot's MIDI channel; the transport sums them all, holding their locks
     on the stack as it does the fonts'; a slot whose lock the UI holds keeps its messages for the
     next piece instead of losing them. The editor loads what the slots want one per frame,
     drops what they no longer want or what was loaded at another device rate, and remembers
     what failed so it is not retried every frame. One plugin window at a time, the slot's. A
     bare `vst3 <slot>` from an older sidecar plays the plugin picked last, which is also what a
     slot newly set to VST3 starts with. Not heard yet with two plugins at once.
   - **the patch picker — done (2026-12-21).** The plugin's own programs (`IUnitInfo`) and the
     `.vstpreset` files in the standard preset folders (from Steinberg's published documentation;
     only the macOS user folder seen), browsed with ◀/▶ or a list, read on load and on *reread*;
     the plugin's window opened and closed from the panel; *stop sound* silences it through an
     atomic switch the audio thread reads, never its lock. Checked on Osirus and JE8086: both
     load and list their one program, *default*, and no files, so stepping through several
     programs has not been seen on a real plugin. The patch picked is not kept with the song.
     A MIDI program change does not reach either: VST3 has no program-change event, vst3-host
     routes one to a `kIsProgramChange` parameter, neither plugin has one, and neither maps
     controller 130; a note rendered after programs none, 0, 5 and 20 was identical to the bit.
     Both are hardware emulators that take their hardware's SysEx, which VST3 carries as a data
     event. **SysEx to plugins — done (2026-12-21):** a song's MIDI dumps (`10`) reach every
     VST3 plugin whole, `F0` to `F7`, whatever channels it plays, before the notes of the same
     buffer. Checked on Osirus: a Virus parameter change (page A, parameter 40, filter cutoff, to
     0; the layout from the Virus's published SysEx documentation) lowered a note's level from
     0.00319 to 0.00258 RMS; the same bytes without `F0`/`F7` changed nothing, so the framing
     stays. Queued in storage made once (64 dumps, 64 KiB a buffer); handing one to vst3-host
     allocates, marked `ponytail:`.
   - **state saved with the song** — in an `.rmed`: Phase 8 step 3, *done 2026-12-27*.

**Plugin scan comes with it, not before.** Scanning (`--scan-vst3` run out of process, already
in) gets a cache, so the picker in steps 2–4 does not wait on every plugin each time. CLAP
plugins are in the same picker since 2026-12-27.

**Before step 1 is tested: the audio output is picked**, in the toolbar, and remembered; the
default is always the system's ([The editor](docs/src/dev/editor.md)). On macOS the list was checked
against `system_profiler SPAudioDataType`: the same eight devices, an aggregate one included, and
every saved id finds its device again. **Unverified on Linux**, where cpal is built with ALSA only:
PulseAudio, PipeWire and JACK are cpal features not turned on, and would each be a dependency to
justify here. `rocktamed-play` still plays on the default.

**Settled in step 1.** Sample edits are in the undo history, one step each, as loading a sample
already was: the slot's sample before and after, beside the module's parts. Two slots never share
a plugin instance: each gets its own, which costs memory and never steals a voice.

### Phase 8 — RMED, a song format of our own (done 2026-12-27)

Asked for on 2026-12-26: a new default format, `.rmed`, an evolution of `.med` that does not have to be
readable by OctaMED. It holds in one file what now takes a module and a sidecar, and what neither has:
track colours, plugins with their state, SoundFonts with their patch and tone, MIDI devices, and MIDI
2.0 data. It is compressed. SoundFonts, plugins and the recorded take stay outside the song, which only refers to them.

The format is in [RMED song format](docs/src/spec/rmed-format.md) and the reasons in
[The design of RMED](docs/src/dev/rmed-design.md). The specification stays a draft until version 1.0 is released.

**Steps, each shippable and checked on its own:**

1. **`src/rmed.rs`: the container and the song** — *done 2026-12-26.* Header, chunks, field lists, filters, CRC; `INFO` to
   `INST` and `DATA`, to and from `Module`. Checked over the corpus: every module converted, read back,
   and rendered to the same samples as the `.med`. Malformed files — cut short, bits flipped, sizes
   that lie — give an error and never a panic. Deflate wants a dependency, `miniz_oxide`
   (MIT/Zlib/Apache-2.0, with `adler2`), behind an `rmed` feature that `gui` turns on, so that a plain `cargo test`
   stays without any; the editor already builds it through `eframe`.
2. **The editor and the tools open and save it** — *done 2026-12-26.* `rocktamed-render` and `rocktamed-play` read both.
   Every song is saved as an `.rmed`, an opened `.med` too since 2026-12-27. Track colours, SoundFonts, tones, devices and the take come from the sidecar on import.
   The song's licence is picked from the SPDX list, which the editor carries, or is *Custom* with a
   text. A track's name is typed in its header, 64 characters at most, and is *Track #n* without one.
3. **Plugin state** — *done 2026-12-27.* The component's and controller's bytes for each slot, out of
   `vst3-host`'s in-memory envelope, whose layout `src/vst3.rs` checks and refuses if it changes. Given back as a
   project state, to a plugin with the same class ID. Checked with `examples/statetest.rs` on three plugins: every parameter comes
   back. The same samples were asked for here and are not to be had from a synth whose oscillators run
   freely: setting the parameters by hand 21 ms later changes more samples than the round trip does. This is Phase 7 step 4's *state saved with the song*, and replaces it.
   `rocktamed-render` plays an `.rmed` through its own fonts and plugins (`src/voices.rs`, 2026-12-27), unless
   `--sf2`, `--vst3` or `--clap` names another. Checked on Osirus: the same levels either way.
4. **Finding a SoundFont that has moved** — *done 2026-12-27.* By name where fonts are kept, if size and checksum match, or
   named by the user. Embedding one, first part of this step, is dropped: a song refers to its fonts only, as to
   its plugins.
5. **MIDI 2.0 events** in patterns — *done 2026-12-27.* The player sends each on its own frame, with the
   channel and note of its track, and a cell's 16-bit velocity in place of the instrument's volume. The
   editor records them (`src/bin/edit/record.rs`): the velocity always, the rest while the song plays and is followed.
   A song without events plays as before. Tested on made-up messages, not with a keyboard, as
   there is none here. They are edited one by one in a window of their own (`src/bin/edit/events.rs`),
   *done 2026-12-27*. Left: a VST3 plugin gets the MIDI 1.0 translation of the MIDI 2.0 events, and
   recorded times are to the tick and not corrected for the output's latency.

6. **MOD, and the MED formats before OctaMED.** Asked for with step 1: every older format has to be
   readable. `src/protracker.rs` reads MOD, *done 2026-12-26*, checked only on songs its tests make:
   there is no MOD among the test material. `src/med.rs` reads `MED2` to `MED4`, *done 2026-12-27*, from
   libxmp's published loaders, and reads its six test modules as it does. No dependency, and none of those
   files is in the repository. `src/powerpacker.rs` unpacks songs kept in PowerPacker's `PP20`, *done
   2026-12-27*, from its published descriptions and with no dependency; four real songs packed with it open.

   Songs written for a synth on a cable: each SoundFont in the song is a MIDI port inside the editor, which
   its MIDI instruments can be sent to, *done 2026-12-27*. Left: the MIDI stream has channels and not
   ports, so instruments sharing a channel on two outputs are heard by both.

**Settled by the user on 2026-12-27:** older formats are opened and never written. Every save is an `.rmed`.
`Module::save` stays in the library, for the examples that make test songs for the original's player.

### Phase 9 — Rocktamed Live: the pad player (under way again 2026-12-30)

Asked for on 2026-12-27: a window of virtual pads, each assigned to a block. Pressing a pad plays its
block round and round, and pressing another moves to that one, so a song is arranged live. A pad shows
its block's name. Put off on 2026-12-27, taken up again on 2026-12-30 as **Rocktamed Live**, an
independent pad player — its own binary `rocktamed-live`, for live playing and not editing: its
own player and module, pads that hold a block or a sample/instrument note, coloured by named
groups, driven by pointer, touch, the computer keyboard or a MIDI pad grid (a Launchpad X), with
two **setups A and B** open to the right whose pads — and pads of **live-only samples** — are
dragged into the main grid, so one performance mixes assets from two modules and samples that are
in no module. The design and four drawn layout ideas are in
[Rocktamed Live](docs/src/dev/live.md); the RMED format is not touched for now.

What is there already: `Player::play_block` loops one block, and the editor's *▶ block* uses it;
`Player::next_block` moves to a requested block when that one ends (step 2 below).
`Transport::play_block` starts the audio stream again, which cuts the echo and every sounding note,
so it cannot change blocks in a performance. Keys cross to the audio thread through a lock-free ring.

**How a pad behaves** (settled 2026-12-30, before the steps, so they can be built to it):

- A tap on a block pad starts that block if nothing plays, or queues it as **NEXT** when a block is
  playing: the player moves to it when the current block ends, on the exact sample its last line's
  last tick ends. The latest pad pressed before the end is the one that plays next.
- A **long press** on a block pad fills a ring on the pad, then plays the block in a loop; the pad
  keeps a loop mark while it loops. Pressing the pad of the block already playing changes nothing.
- Sample and note pads play **at once and mixed**, any time, not waiting for a block boundary. A
  sample pad is **gated by default** (sounds while held, stops on release) with a per-pad option
  for **one-shot** (plays to its end); a long press on a sample pad does nothing more.
- **Esc** and **Space** always stop all audio, wherever the focus is; neither can be bound to a pad.
- Only one block plays at a time. Pads do not layer blocks. A switch changes the block, its position
  and the line, and leaves the tempo, the echo, the instruments' state and held notes alone.
- Pads are coloured by **group**, each group with a name and a palette colour from the editor's 64;
  groups can be renamed and recoloured, and a pad may take its own colour.
- Bindings: pointer/touch, one computer key per main-grid pad (Esc and Space reserved), and a MIDI
  pad grid learned by pressing a pad on the controller. Pads, setups and live samples are stored in
  Live's settings for now.
- **Setups A and B** open to the right, each a loaded module with pads to drag from into the main
  grid; the main grid pad shows its source (`A`, `B` or `S`) and mixes assets from both and from
  **live-only samples** (sample files loaded into Live, in no module). A setup can be unloaded or
  another module loaded into it only when **none of its pads is running**; its pads left in the
  main grid stay greyed and silent until reloaded (to settle).

**Steps, each shippable and checked on its own:**

1. **Block names** — *done 2026-12-27.* They were in the MMD and RMED formats and the editor already. Now the
   specification says what a name may be and what an unnamed block is called (§5.5.5), the reader and
   writer hold to it, and blocks of an `MMD0` song can be named once it is saved as `.rmed`.
2. **Changing block while playing** — *done 2026-12-30.* The player is told which block comes next
   (`Player::next_block`) and moves to it when the current block ends, on the exact sample, with the
   tempo, the echo and the instruments' state left alone. Block mode keeps its order as one entry,
   replaced in place, and the request is a plain field and one `AtomicU32` in `Transport` (latest
   wins), so neither the request nor its use allocates. Checked by rendering:
   `the_next_block_plays_when_the_current_one_ends` compares A then B with an order of A, B;
   `the_last_block_pressed_before_the_end_wins`, `a_next_block_is_ignored_while_a_song_order_plays`,
   `a_block_switch_allocates_nothing` and `the_last_pad_pressed_reaches_the_audio_thread` cover the
   rest.
3. **The Live model, the sample pool and the engine** — *done 2026-12-30, first approach.*
   `rocktamed::live`, standard library only: setups A and B (module paths and the pads derived
   from them), the main grid (block, instrument slot and note, or live sample, with gate/one-shot,
   group and key), six starter groups, and the settings text file `rocktamed/live` beside the
   editor's. The **sample pool** scans folders recursively for WAV/AIFF/AIFC/8SVX/16SV/IFF,
   keeps its folders and entries between runs and shows them in a searchable browser. `Engine`
   drives one `Player` whose second module is swapped in place at a block end
   (`Player::set_second_module`, `play_block_from`, `queue_block_from`), plus a fixed bank of
   voices for sample, note and live-sample pads; commands cross a packed `u32` ring and state
   comes back through atomics. Tests: settings round trip, recursive scan, tap/queue/loop,
   gate against one-shot, stop-all, command packing.
4. **Rocktamed Live, the binary** — *done 2026-12-30, first approach.* `rocktamed-live` with the
   `gui,audio` features: the 4×4 main grid (source tag, key, PLAY / NEXT / LOOP / HIT, hold ring),
   setup A/B cards whose pads drag into it and whose *load…* and *unload* refuse while running,
   the sample-pool card (add folder, rescan, search, drag), the pad inspector (gate/one-shot,
   group, clear) and Esc/Space stop-all; its own cpal output. Not yet shared with the editor's
   `transport.rs`, and the Live screen writes a render to `target/screens/` under `snapshot`
   rather than a kept snapshot.
5. **Still to do in Live** — MIDI pad learn on a virtual port; the group editor (rename, recolour,
   add a group, a pad's own colour) and editing key bindings; what an unloaded setup leaves in the
   main grid (kept greyed until reloaded for now); cross-setup hand-off keeping tempo and echo as
   the player does it today; full Amiga-period pitch and MIDI-instrument pads (the first engine
   sampler plays PCM at 2^((note-25)/12) around C-3 and leaves MIDI slots silent); sharing one
   audio adapter with the editor (pad assignment, clearing and gate changes already reach the
   running engine as a new configuration on the next buffer, without stopping playback); and the
   questions left open in
   [live.md](docs/src/dev/live.md).
6. **Later, not yet:** pads saved in an RMED chunk (non-required, copyable); controller light
   feedback; fullscreen touchscreen; loading a module by drag and drop.

### Phase 10 — bundles: a song with all it needs (for the future, the last phase)

Asked for on 2026-12-27: a bundle to distribute, holding a set of files: songs, the SoundFonts they refer to, and
whatever later kinds of file a song comes to need. It is what makes up for an `.rmed` only referring to its
fonts: the song stays small, and the bundle is for giving it away.

**What is there already:** an `.rmed` refers to a font by a path relative to itself, with its size and
checksum. So a song and its fonts, unpacked together with the folders kept, are found without a change to
the song format. A take is found the same way.

**Steps, each shippable and checked on its own:**

1. **The bundle's format,** specified first, as RMED was: the container, a list of what is inside with each file's kind, size
   and checksum, and what a reader does with a kind it does not know, so that later ones can be added.
2. **Making one** from the editor: the open song, its fonts and its take, with a list to
   choose from and what is missing named. Fonts shared by several songs go in once.
3. **Opening one:** unpacked to a folder the user picks, and the song opened from there. A bundle comes from
   anyone, so no entry may be written outside that folder or over a file already there.

**Not in a bundle:** plugins, which are programs with installers and licences of their own. The bundle lists those the songs need, by name
and vendor.

**Open, and blocking step 1 — to be decided before it starts:**

- whether the container is an existing one, such as ZIP, or RMED's own chunks;
- whether one bundle holds several songs;
- how the licence of each font is shown to whoever makes the bundle and whoever gets it;
- and which other kinds of file come first.

**Settled by the plan, so that step 1's specification states them:**

- The bundle's reader follows RMED §7: limits on sizes so a bundle from a stranger cannot exhaust
  memory or disk, no entry written outside the folder the user picks, nothing written over a file
  already there, and no entry allowed to follow a symbolic link out of the folder. These are rules in
  the specification from step 1, not only in the editor's step 3.
- A song inside a bundle is found by its location ([RMED](docs/src/spec/rmed-format.md) §6): a font
  path relative to the song is kept in the bundle as it is written, except that making a bundle
  refuses (or rewrites) a path with `..` that would escape the bundle, and opening one rejects the
  same. Step 1's specification says which, so the relative lookup in §6.1 stays inside the folder.
- Step 1 is tested as RMED §5.10 and §1 of Phase 8 are: a bundle round trip; a bundle cut short, with
  bits flipped, and with sizes that lie, refused and never a panic; an entry that tries to escape the
  folder; and a missing font reported by name.

## MIDI 2.0 — done (2026-12-27)

**Priority since 2026-12-26: MIDI 2.0 comes first.** Where a device takes it, it is what is sent, and
MIDI 1.0 is the translation for one that does not. RMED is laid out for it (Phase 8): 14-bit banks,
groups, endpoints known by their Product Instance Id, and 16- and 32-bit events in patterns. The
player's own stream stays MIDI 1.0, for the reason below, and is scaled up on the way out. So MIDI 2.0
output, through CoreMIDI's UMP event lists, joins input in step 2.

Asked for: MIDI 2.0 as the standard for every MIDI operation. What stands in the way, and what it
would buy, from the dependencies in `Cargo.lock` and one search:

- **The reference stream stays MIDI 1.0.** `Player_midi` matches the original byte for byte, and
  MED's data are MIDI 1.0 values (7-bit notes, velocities, controllers). MIDI 2.0 could only be an
  encoding of that stream. If a Universal MIDI Packet (UMP) form became the one inside, the
  upscaling from MIDI 1.0 has to undo exactly, or the byte-for-byte check is lost; a round-trip
  test over the corpus's streams would hold it. The translation rules are in the MIDI
  Association's UMP specification, not checked here.
- **What it buys an original song: nothing.** Its values are 7-bit. The gain is at the edges: a
  MIDI 2.0 keyboard's 16-bit velocity and per-note pitch bend, CLAP plugins, and MIDI 2.0
  devices. None of the devices here speaks it (the FM-1 is a MIDI 1.0 USB device).
- **Ports:** `midir` 0.11 is MIDI 1.0 only (`send(&[u8])`, input as `&[u8]`). On macOS the
  `coremidi` 0.9.2 it brings in already offers `Protocol` and UMP `EventList`. On Linux, ALSA
  has a UMP sequencer since kernel 6.5 and converts between MIDI 1.0 and 2.0 clients by itself
  ([kernel docs](https://docs.kernel.org/6.5/sound/designs/midi-2.0.html)), so the MIDI 1.0
  path keeps working there. The `alsa` crate's UMP support and Windows MIDI Services are not
  looked at.
- **Instruments:** VST3 takes no MIDI as such: vst3-host maps MIDI 1.0 bytes to events and
  parameters, and VST3's own high resolution is note expression. CLAP has a MIDI 2.0 event
  (`clap_event_midi2`, in `clack-common` 0.2). OxiSynth takes MIDI 1.0 values.
- **Files:** `rocktamed-render` writes a MIDI 1.0 Standard MIDI File. A MIDI 2.0 clip file format
  exists; not looked at.
- **Libraries:** `midi2` and `midi20` are Rust UMP crates (licences not checked). A UMP word is
  32 to 128 bits with a fixed layout, small enough to write on the standard library.

If taken up, in this order, each on its own: a UMP type and the MIDI 1.0 ↔ 2.0 translation, with
the corpus round trip; MIDI 2.0 input through CoreMIDI for velocity and per-note pitch bend; CLAP's
MIDI 2.0 events. Devices, VST3, SoundFonts and the Standard MIDI File stay MIDI 1.0 until
something on the other end speaks 2.0.

**Step 1, the UMP type and the translation — done (2026-12-21).** `rocktamed::ump`, standard
library only: MIDI 1.0 messages to MIDI 2.0 Protocol packets on a group and back — channel voice
messages as type 4, system messages as type 1, a dump as type 3 packets of six bytes. Value
scaling is M2-115-U v1.0.2's min-center-max (§3.3.1, §3.4.1), read from the document and checked
against its tables 6 and 7; every 7-, 14- and 16-bit value comes back from 16 and 32 bits. The
packet layout was M2-104-UM's from memory; it has since been read (v1.1.1, §7.4 and Appendix G,
2026-12-26) and agrees, message by message. And the two note rules (a velocity-zero
note-on becomes a note-off at `0x8000`; a note-on never comes back at 0) are from Microsoft's
Windows MIDI Services notes, which cite it. Stateless: bank select and RPN/NRPN stay
controllers. `cargo run --release --example ump_roundtrip -- <folder>` turns each module's slots
into MIDI instruments and sends 30 s of its stream there and back: over the 41 modules of `mods/`
that parse, 29,521 messages — note-ons, controllers, program changes, channel pressure, pitch
bends — came back as sent, except 11,048 velocity-zero note-ons, back as the note-offs they mean.
Not yet run over `tracks/` (which is on this machine now); it is in the backlog below.

**Step 2, input and output — done (2026-12-27), on macOS.** CoreMIDI says which protocol each endpoint
takes (`kMIDIPropertyProtocolID`). One that takes MIDI 2.0 is opened through `coremidi`, any other
through `midir` in MIDI 1.0 as before; so is every port on Linux and Windows.

- *Out:* `ump::Upgrade` puts the player's MIDI 1.0 together into MIDI 2.0, a bank into its program change
  and a parameter number into its value. Checked against the words CoreMIDI itself makes of the
  same messages; it passes the controllers on beside them, which is not done here. The song's group and *MIDI 1.0
  only* (§5.6.2 of the format) are honoured, but the editor does not set them yet.
- *In:* 16-bit velocities, one note's bend and controllers, and 32-bit values cross to the audio thread
  whole. A device that takes MIDI 2.0 is sent them; plugins and MIDI 1.0 devices are sent the MIDI 1.0 that says
  the same, and SoundFonts and samples play the 7-bit velocity. Phase 8 step 5 records them.
- *A port of our own*, *Rocktamed*, is up while the editor runs (macOS and Linux), for programs that
  only listen to inputs, such as Virtual FM-1.
- *Dependency:* `coremidi` 0.9.2 (MIT), named directly because `midir` hides it. It was already
  built.
- *Tested on virtual ports only*, of both protocols, end to end: no MIDI 2.0 device is at hand. A note's
  attribute (Pitch 7.9, say) is dropped.

**Step 3, CLAP — done (2026-12-27).** `clap::Synth` asks the plugin's first note port what it takes, through
`clack-extensions` 0.2 (MIT/Apache-2.0, `clack-host`'s companion, whose safe wrapper of that extension saves
writing the FFI), and sends the first of these it has: MIDI 2.0, MIDI 1.0, CLAP's own notes. The last was silent
before. A plugin that says nothing gets MIDI 1.0. Checked with a throwaway plugin that logs its events: for each of the
three, a song's 93 messages arrived as expected, and in MIDI 2.0 a live note's 16-bit velocity and its bend. The editor
hosts CLAP since the same day, and hands its plugins the packets whole.

## Documentation

The book lives in `docs/`, built with `mdbook` (MPL-2.0):

```
mdbook build docs
```

It is split four ways, and the split is load-bearing:

- **`docs/src/guide/`** — the user guide: how to make music in the editor, pick instruments, and
  play or render a song.
- **`docs/src/spec/`** — normative specifications. What the format or behaviour *is*, no narrative,
  no history. Anything not yet pinned down is marked and left unspecified rather than guessed at.
- **`docs/src/re/`** — the reverse-engineering log. How each fact was established: which binary,
  which offset, which tool, which mistakes were made, and what remains unproven. Facts graduate
  from here into a specification, never the reverse.
- **`docs/src/dev/`** — this plan and the conventions, included from the repository root so they
  exist in exactly one place.

## Continuous integration

`.github/workflows/build.yml` builds `rocktamed` — the editor binary of Phase 5 — with every
feature on macOS, GNU/Linux and Windows on every push and pull request, with the Cargo lock file
held (`--locked`). A tag matching `v<major>.<minor>.*` additionally publishes the three platform
builds as a GitHub release, created and uploaded with `gh`; other tags and branches only build.

`.github/workflows/pages.yml` builds the book with `mdbook` and deploys `docs/book` to GitHub
Pages, on a `v*` tag or when started by hand (`workflow_dispatch`). It pins the `mdbook` version
the book is checked with. The repository's Pages source has to be set to *GitHub Actions*.

The Linux build was checked in an Ubuntu 24.04 container with the packages the workflow installs.
`eframe` is taken without its default features, so its `wayland` and `x11` have to be asked for;
without them `winit` does not compile there. x86_64 and arm64 both build. On arm64 the editor opens a
module under Xvfb and the tests pass, but for two that open a MIDI port and need ALSA's sequencer
(`/dev/snd/seq`). Sound, MIDI and a Wayland session are not checked: the container has none.

## Status

- [x] Phase 0 — recon
- [x] Phase 1 — MMD parser and format specification
- [x] Phase 2 — disassembly
  - [x] hunk and relocation parsing
  - [x] m68k disassembly of the four overlays (90–95% of each code hunk)
  - [x] locate the effect-command dispatch tables
  - [x] read the per-line handlers of `Player_std` (14 arms)
  - [x] read the per-tick handlers of `Player_std` (21 arms)
  - [x] partial layout of the channel state block
  - [x] read the note-trigger routine at `0x11E2` and the Paula output stage
  - [x] read the note-on at `0x0244`
  - [x] diff all of it against `Player_8`, `Player_mix` and `Player_midi`
  - [x] write the normative replay command specification
  - [x] read the synthetic instrument interpreter
  - [x] recover the period tables
  - [x] read `Player_mix`'s inner mixing loop
  - [x] read `Player_midi`'s message construction
  - [x] recover both tempo constants and correct the tick rate
  - [x] revalidate the format against the binaries
  - [x] read the last unread branches, and declare the editor-supplied constants out of scope
- [x] Phase 3 — replay core
- [x] Phase 4 — audio output
- [x] Phase 5 — editor UI
- [x] Phase 6 — external instruments
- [x] Phase 7 — instrument window
- [x] Phase 8 — RMED, a song format of our own
- [ ] Phase 9 — Rocktamed Live, the pad player (steps 1–2 in; design and mockups ready)
- [ ] Phase 10 — bundles: a song with all it needs (for the future, the last phase)

## Where to pick up

**In since:** per-track mute and solo (heard at once, not saved), playing one block, the play order
shown as a strip, a colour per track from a palette of 64 and over the panel's background as the
default (saved in the `.rmed`), and `F12` for a picture of the window
([The editor](docs/src/dev/editor.md)). The player takes a mask of silenced tracks and mixes them at
zero gain rather than skipping them, so they stay in time.

**Phases 1 to 8 are done.** Phase 9, live pads, was put off by the user on 2026-12-27 and taken up
again on 2026-12-30 as Rocktamed Live: steps 1 and 2, block names and changing block while playing,
are done, and its design and three drawn layout ideas are in
[Rocktamed Live](docs/src/dev/live.md); the next step is the pad model. Phase 10, bundles, waits on the questions in its
section. The list below is what is open besides them.

Ranked.

1. **Verification against the original is done** ([29](docs/src/re/29-original-verification.md)).
   `emu/check.sh` measures the tempo of eleven click tracks and `emu/batch.sh` compares the
   waveforms of 25 modules, both in a few minutes and unattended. Run them after a change to
   the replay core. Open, and none of it known to be wrong here: Slide Up and New World Disorder
   score lower than anything found in them explains, and the pitch table of a machine with an FPU
   is not measured.
   The song's echo can be switched off in the editor's toolbar and with `rocktamed-play
   --no-echo`; it is on by default, as the original plays it.
2. **Left out on purpose:** the original's 8-bit output, and its ticks cut to whole samples, which
   depend on settings of the player rather than on the song.
3. The synthetic instrument's volume envelope (volume program `4`–`6`) is implemented from the
   disassembly, and no corpus instrument uses it.
4. **The editing is complete as far as the file goes.** Notes, block sizes, new blocks, the
   play order, instrument settings and names, imported samples (WAV, AIFF, IFF 8SVX/16SV, raw),
   block and sequence names, the song name and annotation, and whole new songs are all written,
   and every edit undoes ([The editor](docs/src/dev/editor.md)). What is left is editing the play
   sequence directly and adding sequences and sections. Import never resamples, as OctaMED does
   not.
5. **Phase 6, external instruments** — steps 1 to 3 are done: the MIDI stream matches the original
   byte for byte, `rocktamed-render` writes it as a Standard MIDI File, and SoundFonts play it
   in render and the editor. VST3 instruments play too (step 4), and so do CLAP ones (step 5). The MIDI pass is complete: `31`–`3F` send the
   song's controllers, matching the original byte for byte, and `10` sends MIDI dumps
   ([28](docs/src/re/28-midi-cmd3x.md)). Program changes, bends and pressure still want captured
   modules of their own. MIDI input is in: with `midi-input`, a keyboard plays the
   current instrument in the editor, song running or not ([The editor](docs/src/dev/editor.md)).
   With *rec* on it enters them into the block at the cursor.
6. **Recorded inside phases called done, still open.** Where each lives is in its phase above:
   - *Older formats (Phase 8 step 6):* `protracker.rs` has only been tried on songs its tests make —
     no MOD is in `tracks/`; the six libxmp test modules for `MED2`–`MED4` are not in the repository.
   - *SoundFonts (Phase 7):* `sfz` and `DLS` import; no `.sf3` test file; whether OxiSynth allocates
     on the audio thread; Polyphone's velocity-to-cutoff and voice count.
   - *Plugins (Phases 6–7):* out-of-process hosting; a plugin's view embedded on Linux and Windows;
     CLAP timers and file descriptors; presets outside a plugin's own window; a restart a plugin
     asks for.
   - *MIDI 2.0:* never tested against a real MIDI 2.0 device, only virtual ports; the editor does not
     set the song's group or *MIDI 1.0 only* yet; CoreMIDI's controllers pass-through beside the
     translation; the UMP round trip has not been run over `tracks/`; VST3 gets MIDI 2.0 events only
     as their MIDI 1.0 translation; recorded MIDI 2.0 event times are to the tick and not corrected
     for the output's latency.
   - *MIDI ports:* the stream has channels and not ports, so instruments sharing a channel on two
     outputs are heard by both.
   - *Takes (Phase 7 step 3b):* the take offset is set by hand, not measured; neither the take nor
     monitoring has been heard through a real input by ear; the input stops at 128 MiB of samples.

## Test material

Modules live in `tracks/`, which is **ignored by git** in `.gitignore` and must never
be committed — they are copyrighted music, kept only to test against. 679 of them: `MMD3` ×674,
`MMD1` ×4, `MMD2` ×1, with 10441 8-bit, 1628 16-bit, 94 synthetic or hybrid and 3 multi-octave
instruments between them.

```
cargo run --release -q --example survey -- tracks
```

SoundFonts to test against live in `assets/`, as `*.sf2`, **ignored by git** the same way and
for the same reason: test and checks only, never committed. Three so far, surveyed with
`cargo run --release --features sf2 --example fonts`. `Activate.sf2` has five
presets in bank 0 and loads as it is. `Trance.sf2` has eight, and one sample, `*Crash5`, that
points past the end of the sample data: RustySynth refused the whole font for it until
`sf2::load_checked` learned to silence such a sample. `ultrakill.sf2` (4.8 MB, "ULTRAKILL Breakbeats")
has nine presets of breakbeat slices from key 48 up, silent at a MIDI instrument's C-3 (key 24)
and played at a SoundFont instrument's (key 48). None has a drum bank, so channel 10's kit is
still unchecked against a real font, and none is an `.sf3`.

The survey parses and renders the lot in process and reports parse failures, modules that render
silence, and a census of every command real music uses. Every correction since it arrived was
found by running it.
