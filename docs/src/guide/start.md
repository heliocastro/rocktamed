<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# Getting started

Rocktamed reads, plays and edits OctaMED songs. It has three programs:

- **`rocktamed`** — the editor: a tracker with a sample, SoundFont and plugin instrument window.
- **`rocktamed-play`** — plays a song through the system's default audio device.
- **`rocktamed-render`** — writes a song to WAV, FLAC or a Standard MIDI File, with no audio device.

## Installing

Tagged releases are on the
[releases page](https://github.com/heliocastro/rocktamed/releases): one archive per platform for
the editor and the two command-line tools.

From a checkout, build everything (Rust stable needed):

```
cargo build --release --all-features --bins
```

That puts the three programs in `target/release/`. The editor alone is:

```
cargo run --release --features gui,audio --bin rocktamed
```

Add `sf2`, `midi-input`, `vst3` or `clap` to play SoundFonts, read a MIDI keyboard, or host plugins.
MIDI output (`midi-output`) comes with `midi-input`. Without `audio`, the editor opens but cannot
play, and its toolbar says so.

## Starting the editor

```
rocktamed                  # a new song
rocktamed song.rmed        # an existing song
```

A song can be `.rmed` (Rocktamed's own format), an OctaMED `MMD0`–`MMD3` module, `MED2`–`MED4`,
a ProTracker `MOD`, or any of these packed with PowerPacker. The format is read from the file's
contents, not its name.

A new song is a `MMD2`: one block of four tracks by 64 lines, 125 BPM, four lines to the beat and
six ticks to the line.

There are two screens: the **tracker** (the song) and the **instrument window** (the slots).
`F1` shows the tracker, `F2` the instrument window; the toolbar has both as buttons.

## Saving

Every song is saved as **`.rmed`**, one file holding the module, the track colours and names, the
song's licence, its SoundFonts with their patches and settings, its plugins with their state, its
MIDI devices and its MIDI 2.0 events. The older formats are only opened, never written: the first
save of an older song asks where its `.rmed` goes, beside the old file unless you say otherwise.

`Ctrl+S` or the *save* button saves. The file is written through a temporary and renamed over the
old one, so an interrupted write cannot leave half a song behind; the first save of a session
copies the file it is about to overwrite to `<name>.rmed.bak`.

SoundFonts, plugins and a recorded take are never inside the song: it holds their name, place,
size and checksum, and finds them again when it opens. See
[Instruments](instruments.md) and [Playing and rendering](playing-and-rendering.md).
