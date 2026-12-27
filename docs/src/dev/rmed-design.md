<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# The design of RMED

[RMED song format](../spec/rmed-format.md) says what an `.rmed` file is. This page says why it is
like that, for whoever has to change it. Nothing here is normative.

## Why a new format

A song made in Rocktamed no longer fits in a `.med`. What MMD has no place for goes into
`song.med.instruments` beside it, and a recording into `song.med.take.wav`. The plugin state would have
been a fourth file. Lose one, and the song opens without its sounds.

MMD could not be stretched to hold them. Its structures are at fixed offsets, its instrument table
stops at 63, and a module OctaMED cannot make sense of is worse than one it cannot open. So `.med`
stays as it is, opened but no longer written, and RMED has no duty to be readable by OctaMED.

| | `.med` and its sidecar | `.rmed` |
|---|---|---|
| Files | up to three | one, and the fonts it names |
| Opens in OctaMED | yes, without the sidecar's part | no |
| Track colours | a number in the editor's palette | the colour itself |
| Track names | in the sidecar | up to 64 characters |
| Licence | no | an SPDX identifier, or a text of one's own |
| Plugins | a path | identity, path and state |
| SoundFonts | an absolute path | relative and absolute, with a check |
| MIDI | 1.0: 7-bit bank, port name | 2.0 first: groups, 14-bit banks, device identity, per-note data |
| Damage | goes unnoticed | a checksum on every part |
| Size of the corpus | 473 MB | 222 MB |

## What a file looks like

```text
┌──────────┐
│ header   │  signature, version
├──────────┤
│ INFO     │  title, annotation, licence
│ SONG     │  tempo, mixer, echo
│ TRAK     │  volume, pan, colour, name of each track
│ SEQS     │  play order
│ PATT × n │  one block each
│ INST × n │  one slot each ──────┬───────────┬──────────┐
│ FONT × n │  ◄── SoundFont slots ┘           │          │
│ PLUG × n │  ◄── plugin slots ───────────────┘          │
│ MIDI     │  controllers, dumps                         │
│ TAKE     │  a recording                                │
├──────────┤                                             │
│ DATA × n │  ◄── samples, plugin states                 ┘
├──────────┤
│ END      │  a count, so a cut file is noticed
└──────────┘
```

The settings come before the bulk, so a file browser can show a song's name and instruments without
reading its samples.

## The choices

**Chunks, not offsets.** An MMD is a graph of offsets, and most of what can go wrong in reading one is an
offset. A chunk says how long it is, so a reader can step over what it does not know, and each is
checked and compressed on its own.

**Tagged fields, not structures.** MMD's extension records grew between releases, and each reader has to
work out from the entry's size which fields it has. A field with a number and a length can be added,
left out, or skipped. It costs six bytes, on settings, where size does not matter. Cells and samples,
where it does, are plain arrays.

**Required and copyable.** An older version must not play a song wrongly in silence, and must not refuse one
over an unimportant addition either. The writer knows which it is, so the file says so. The same bits
let an older version save a song without throwing away what it did not understand.

**Little-endian.** MMD is big-endian because the m68k is. Everything this runs on, and WAV and SF2, are not.

**The colour, not its number.** The sidecar keeps an index into the editor's palette, so changing the palette
would repaint old songs. *No colour* is kept apart from every colour, so that the default follows the
program's background, in the dark theme or the light one.

**Binary, not JSON in a ZIP.** That was the other candidate: easy to look into, and it needs a JSON reader
and a ZIP reader. By the project's rule on dependencies, field lists win: they take some tens of lines
of the standard library.

**A licence by its SPDX identifier.** Those are the names other tools already use, and each stands for one
exact text, so a listed licence needs none in the song. The list grows several times a year. That is
why the writer is held to the list it knows and the reader is not: an old program must not call a new
licence wrong. `Custom` is ours, not SPDX's, and has its text with it because nothing else could say
what it means. The copyright line is there because a licence such as CC-BY asks for credit, and that needs
a name. No licence is not a free licence, so the program says when there is none.

**One rule for names.** Tracks, blocks and play sequences are all named by one line of up to 64
characters, so that a name fits a track head, a list, or a pad. No block name found in the test songs
is longer than 41. Blocks are referred to by number, never by name: names repeat and change.

**Track names out of the way of numbers.** An unnamed track has nothing in the file, and *Track #3* is
made when it is shown. Were it written, moving the track would leave it with the wrong number.

## Compression

Measured on every third module of `tracks/`: 226 modules, 144.3 MB, of which samples are 83%.

| Samples | Raw | Deflate | Delta, then Deflate | Delta, then zstd |
|---|---:|---:|---:|---:|
| 8-bit | 71.2 MB | 42.7 | 37.4 | 36.9 |
| 16-bit | 48.5 MB | 34.9 | 24.8 | 21.1 |

- **The filter matters more than the codec.** Neighbouring samples are close, so their differences are small
  numbers, and splitting 16-bit ones into low and high bytes puts the near-constant half together.
- **Deflate rather than zstd.** zstd would save about another 3% of the file. Deflate is thirty years of
  readers in every language, a pure Rust crate with one small dependency, and already in the editor's
  build. Another codec can be added under a new number.
- **Not FLAC.** It might do better on 16-bit samples and was not measured. The project has an encoder for it
  and no decoder, and most of the corpus is 8-bit.
- **Cells by track and field.** An instrument column is nearly constant and a note column is not, so keeping
  them apart helps: 6.4% of the raw size against 8.2% in MMD's order, over a sixth of the corpus.

A throwaway writer and reader in Python, made from the specification alone, took 673 of the 679 modules
there and back before any of it was built: a line in every block compared cell by cell at the start, middle and end, and every
sample byte for byte. No file grew. Of the six left out, four are `MMD1`, which the script did not read,
and two it could not parse. It did not carry names, loops, finetunes or command pages, so its 218 MB was a little under what the real one writes: 679 modules, 473 MB, come to 222 MB.

## How it is checked

`examples/rmedtest.rs` writes every module of `tracks/` as RMED, reads it back, and renders both: 40
seconds of each from three places in the song. All 679 give the same samples, bit for bit, and the same MIDI. Each file is then cut short or has
a bit flipped, twelve times, and the reader has to refuse it, say what it left out, or show that the
song is unchanged.

```sh
cargo run --release --features rmed --example rmedtest -- tracks/*.med
```

Building it changed the specification in a few places: a loop past the end of a sample is no loop, as
in the player; the class ID of a plugin that was never loaded is not known; a slot without an instrument
still has a volume, which a line that names it sets.

## SoundFonts

A song refers to its fonts, as it does to its plugins, and never holds one. Fonts are large, one serves many
songs, and giving away a song with a font in it is giving away the font, which its licence may not allow.
Embedding one by a switch was specified first, and dropped on 2026-12-27 before it was released: it would have made
a song file as large as its fonts. Giving a song away with its fonts is a bundle's work, which is planned (Phase 10).
A recorded take is kept outside for the same reasons.

The song has the file's name, two paths, its size and its CRC. The relative path survives
moving a folder of songs with their fonts. The absolute one survives moving the song alone. The size
and CRC tell the right font from another of the same name, which is how one that has moved is found.

## Plugins

**What the state is.** A VST3 plugin has two halves, and each writes a stream of bytes only it understands.
The song keeps both exactly as written. `vst3-host` hands them over in an envelope of its own; storing
that would tie every song to one library.

**Checked on three plugins.** `examples/statetest.rs` moves a dozen parameters, passes the state through an
`.rmed`, and gives it to a new instance (2026-12-27). On JE8086, Osirus and Abyss Drums Lite every parameter came
back; on an untouched instance 12 to 18 differed. The two synths do not give the same
samples, and that is the moment, not the state: their oscillators run freely. The restored sound is off by 0.026 RMS on JE8086
(level 0.083) and 0.009 on Osirus (0.032), and the same parameters set by hand 21 ms later by 0.115 and 0.033. Abyss Drums Lite was silent on the notes played, so only its parameters were compared. None of the three gives a controller state,
so that half has only been checked with made-up bytes. A JUCE plugin takes its state in on the main thread's event
loop: without one running, the parameters do not follow.

**What finds the plugin.** Its class ID, which is the same on every system, where a path is not. The path
is a hint. The name and vendor are there so that a missing plugin can be asked for by name.

**What the state does not hold.** Samples a plugin streams from its own library stay in that library. A song
opened elsewhere needs the plugin, and whatever the plugin needs.

**Why no relative path.** A plugin is a program. If a song could name one beside itself, opening a song from
a stranger would run their code.

## MIDI 2.0

MIDI 2.0 is what the format is laid out for, and MIDI 1.0 is what comes of translating it.

- **A song's own values stay 7-bit.** That is what a MED cell holds, and what the check of the MIDI stream
  against the original compares. They are scaled up on the way to a MIDI 2.0 device, by rules under which
  scaling back gives the same number.
- **What a cell cannot hold is an event beside it.** A keyboard's 16-bit velocity, its release, the bend of one
  note in a chord. An event is the packet's own two words, so nothing is lost and nothing has to be
  invented for each kind of message. The group, channel and note are left out, because the instrument
  and the cell already say them, and a transposed block would make them wrong.
- **They are optional.** A song without them is an ordinary MED song. A reader that does not know them
  plays the cells.
- **A device is known by its Product Instance Id,** usually its serial number, so that two of one model are
  told apart and one that moves to another socket is still found.

Not in the format: the state of an external device, which MIDI-CI could ask for. No device here
answers it.

## What was left out on purpose

- **Mute, solo, the cursor, the window.** They are about a session, not about the song.
- **Automation, a volume column, more than one song in a file.** Nobody has asked for them, and each can be
  added as a field or a chunk.
- **The original `.med` inside.** It would double the size to keep what nothing here plays.
- **A digital signature.** The CRC finds accidents. It does not find a person who means harm, and §7 of the
  specification assumes one.
