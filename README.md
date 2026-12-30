<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# Rocktamed

Started as a port of **OctaMED SoundStudio** (Amiga, RBF Software, 1996–1997) and evolved into a
tracker and live pad player of its own that still speaks OctaMED, in Rust.

Not a decompilation. The original 1.7 MB editor is rewritten from observable behaviour; the four
small, unpacked replay overlays are disassembled, because they hold the exact audio semantics a
reimplementation would otherwise get wrong. The reasoning is in [`PLAN.md`](PLAN.md), and each step
is recorded as it happens in the book under [`docs/`](docs/).

## Status

Phases 1 to 8 are done; [`PLAN.md`](PLAN.md) is the living status and strategy. The editor reads
and writes `.rmed` songs and plays MMD modules, SoundFonts, MIDI devices and VST3/CLAP plugins.

```
cargo test
```

## Documentation

The book is published at <https://heliocastro.github.io/rocktamed/>. The user guide starts at
[`docs/src/guide/`](docs/src/guide/start.md): making music, instruments, playing and rendering.

```
cargo install mdbook   # MPL-2.0
mdbook build docs
```

Normative specifications live in `docs/src/spec/` — start with the
[MMD format](docs/src/spec/mmd-format.md). How each fact was established, and what is still
unproven, is in `docs/src/re/`.

## Credits

The SoundFont instrument panel in the editor takes its layout and its set of controls — the
font and its gain across the top, the patches down the left, tuning, velocity, reverb and chorus
beside them, a keyboard below — from the plugin of
[Polyphone](https://github.com/davy7125/polyphone), the soundfont editor by Davy Triponney
(GPL-3.0). Only the idea is taken: no Polyphone code is used. The sound comes from
[OxiSynth](https://github.com/PolyMeilex/oxisynth), a pure-Rust port of
[FluidSynth](https://www.fluidsynth.org/) (LGPL-2.1).

## Contributing

Read [`AGENTS.md`](AGENTS.md) first — it is short, and it is binding for humans and agents alike.

## License

GPL-3.0-or-later. Every file carries a REUSE header; run
`uv tool run --from reuse reuse lint` to check.
