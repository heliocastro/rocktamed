<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# Rocktamed

A reimplementation of **OctaMED SoundStudio** (Amiga, 1996–1997) in Rust.

Not a decompilation. The original 1.7 MB editor is rewritten from observable behaviour; the four
small, unpacked replay overlays are disassembled, because they hold the exact audio semantics a
reimplementation would otherwise get wrong. The reasoning is in [`PLAN.md`](PLAN.md), and each step
is recorded in [`docs/`](docs/) as it happens.

## Status

Phase 1: reading MMD0/MMD1/MMD2/MMD3 module files. No dependencies.

```
cargo test
```

## Contributing

Read [`AGENTS.md`](AGENTS.md) first — it is short, and it is binding for humans and agents alike.

## License

GPL-3.0-or-later. Every file carries a REUSE header; run
`uv tool run --from reuse reuse lint` to check.
