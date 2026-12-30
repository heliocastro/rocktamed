<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# Dependencies

The replay core, its tests and the offline renderer to WAV need nothing but the standard
library: a plain `cargo build` or `cargo test` pulls in no crate at all. Everything else is behind
a feature, and each dependency here is there for a reason recorded in the [Plan](plan.md). The
tools of the build itself, and the licence of each, are in the table of the
[Conventions](conventions.md); this page is the crates the code links against.

| Crate | Feature | Licence | What it is for |
|---|---|---|---|
| `cpal` | `audio` | Apache-2.0 | Audio output: the editor's playback, `rocktamed-play` and Rocktamed Live (`rocktamed-live`). |
| `flacenc` | `flac` | Apache-2.0 | FLAC output from `rocktamed-render`; WAV needs no crate. |
| `eframe` / `egui` on `wgpu` | `gui` | MIT/Apache-2.0 | The editor's window and widgets, on Wayland and X11 under Linux. |
| `rfd` | `gui` | MIT | The native file dialogs: open, save, load a sample or a font. |
| `midir` | `midi-input` (which brings `midi-output`), `midi-output` | MIT | A MIDI keyboard playing the editor's current instrument; MIDI instruments played by a device on an output port. |
| `coremidi` | `midi-output`, on macOS only | MIT | Ports that take MIDI 2.0, which `midir` does not reach. `midir` is built on it there, so it adds nothing to compile. |
| `miniz_oxide` | `rmed` (which `gui` brings) | MIT/Zlib/Apache-2.0 | Deflate, for `.rmed` songs. Pure Rust; its one dependency is `adler2` (0BSD/MIT/Apache-2.0). |
| `oxisynth` | `sf2` | LGPL-2.1 | SoundFont instruments, `.sf2` and `.sf3`; a pure-Rust port of FluidSynth. |
| `vst3-host` | `vst3` | MIT | VST3 plugins playing MIDI instruments. |
| `clack-host` | `clap` | MIT/Apache-2.0 | CLAP plugins playing MIDI instruments. |
| `clack-extensions` | `clap` | MIT/Apache-2.0 | Asking a CLAP plugin which form of notes it takes: MIDI 2.0, MIDI 1.0 or CLAP's own; its state, and its window. |
| `objc2`, `objc2-app-kit`, `objc2-foundation` | `clap`, on macOS only | MIT (`objc2-app-kit` also Zlib/Apache-2.0) | The window a CLAP plugin puts its view in. `eframe` and `vst3-host` bring them anyway, so in the editor they add nothing to compile. |
| `egui_kittest` | `snapshot` | MIT/Apache-2.0 | Snapshot tests of the editor's panels. |

`oxisynth` brings `oxisynth-reverb` and `oxisynth-chorus` (LGPL-2.1), `soundfont` (MIT) to read
the file, and for `.sf3` the Ogg Vorbis decoder `lewton` (MIT/Apache-2.0) with `ogg`
(BSD-3-Clause). LGPL-2.1 code may be used under the GPL, so it sits in a GPL-3.0-or-later program
without trouble. It replaced RustySynth (MIT), which keeps its reverb and chorus parameters,
per-key tuning and voice count to itself and so could not carry the controls of Polyphone's plugin
that the SoundFont panel copies.

## egui_kittest, for snapshot tests

```
cargo test --features snapshot --bin rocktamed snapshot
```

[egui_kittest](https://crates.io/crates/egui_kittest) is egui's own testing library. It runs a
piece of the editor's interface without a window, renders it with wgpu to an image, and compares
that against a picture kept in `tests/snapshots/`. A test fails when a single pixel past its
threshold differs, and leaves a `.diff.png` and a `.new.png` beside the picture — ignored by git —
to show what moved. `UPDATE_SNAPSHOTS=1` in front of the command writes the new picture over the old
one where they no longer match; look at it before committing it.

Why it is here: the SoundFont panel's layout went round four times on descriptions of screenshots,
and twice came back worse, because the one changing it could not see it. A picture checked by a
test can be looked at by anyone, agent or human, and any later change to the layout shows up as a
failing test instead of on someone's screen. Its first picture found a bug no description had: the
recent-fonts button was labelled ▾, a glyph egui's built-in font does not have, and it drew as an
empty box.

How it is kept out of the way:

- It is an optional dependency behind the `snapshot` feature, **not a dev-dependency**. Cargo
  builds every dev-dependency for every test run, and a plain `cargo test` must stay free of
  dependencies (see the [Conventions](conventions.md)). `snapshot` turns on `gui`, `audio`, `sf2`
  and `midi-output` with it, since the panels it draws need them.
- It is pinned to the same minor version as `eframe` (0.36): egui_kittest drives egui directly,
  and the two must move together.
- Its `snapshot` and `wgpu` features are on: the first writes and compares the pictures, the
  second renders them the way the editor itself draws.
- The pictures are PNG files and carry no REUSE header; `REUSE.toml` declares
  `tests/snapshots/*.png` instead.
- A test that needs a SoundFont uses `sf2::tiny_font`, the smallest font there is, built in code,
  because the fonts in `assets/` are not in the repository.

What it covers so far is the SoundFont instrument's panel, every box switched on, and the MIDI
device panel on a port no machine has (`snapshot::the_soundfont_panel` and
`snapshot::the_midi_device_panel` in `src/bin/edit.rs`). It has been checked to catch a change:
narrowing the panel's boxes by forty points fails it on 48 655 pixels. A picture is rendered on
this machine's GPU through wgpu; another GPU or driver may draw text a pixel differently, and if
that happens the threshold is the thing to look at, not the picture.
