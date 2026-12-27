<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# AGENTS.md — Rocktamed conventions

Rules any agent (or human) working in this repository must follow.

## Licensing

- The project is **GPL-3.0-or-later**. No exceptions, no dual licensing.
- **Every** file carries a REUSE header:

  ```
  SPDX-FileCopyrightText: <year> Helio Castro <dev@heliocastro.info>

  SPDX-License-Identifier: GPL-3.0-or-later
  ```

  Files that cannot carry comments (binaries, fixtures) are declared in `REUSE.toml`.
- Compliance is checked with `uv tool run --from reuse reuse lint`. It must pass before every commit.

## Tooling — open source only

| Purpose | Tool | License |
|---|---|---|
| Build / test | `cargo`, `rustc` | MIT/Apache-2.0 |
| Formatting / lint | `cargo fmt`, `cargo clippy` | MIT/Apache-2.0 |
| License compliance | `reuse` (via `uv tool run`) | Apache-2.0 |
| Reverse-engineering scripts | CPython standard library (via `uv run --no-project`) | PSF-2.0 |
| Python formatting / lint | `ruff` (via `uv tool run`) | MIT |
| m68k disassembly | `capstone` (via `uv run`, pinned in the script's PEP 723 header) | BSD-3-Clause |
| FLAC output (optional) | `flacenc` | Apache-2.0 |
| Audio output (optional) | `cpal` | Apache-2.0 |
| Editor UI (optional) | `eframe` / `egui` on `wgpu` | MIT/Apache-2.0 |
| Editor snapshot tests (optional, `snapshot` feature) | `egui_kittest` | MIT/Apache-2.0 |
| File dialog in the editor | `rfd` | MIT |
| SoundFont playback (optional) | `oxisynth` (with its `oxisynth-reverb`, `oxisynth-chorus` and `soundfont`) | LGPL-2.1 (`soundfont`: MIT) |
| SF3 Ogg Vorbis samples (with `oxisynth`) | `lewton`, `ogg` | MIT/Apache-2.0, BSD-3-Clause |
| CLAP hosting (optional) | `clack-host`, `clack-extensions` | MIT/Apache-2.0 |
| CLAP plugins' windows on macOS (with `clack-host`) | `objc2`, `objc2-app-kit`, `objc2-foundation` | MIT (`objc2-app-kit` also Zlib/Apache-2.0) |
| MIDI input and output (optional) | `midir` | MIT |
| MIDI 2.0 ports on macOS (with `midir`, optional) | `coremidi` | MIT |
| Compression in `.rmed` songs (optional) | `miniz_oxide` (with `adler2`) | MIT/Zlib/Apache-2.0 (`adler2`: 0BSD/MIT/Apache-2.0) |
| VST3 hosting (optional) | `vst3-host` | MIT |
| Running the original (optional) | `fs-uae` (cask `fs-uae-emulator`) | GPL-2.0-or-later |
| Unpacking the original's player (optional) | `lhasa` | ISC |
| Documentation | `mdbook` | MPL-2.0 |
| VCS | `git` | GPL-2.0 |
| Release publishing | `gh` (GitHub CLI) | MIT |

No proprietary tool enters the pipeline. If a step needs a tool not listed here, add it to this
table in the same commit that introduces it.

## Git

- Never commit to `main` directly. Branch first.
- Branch names: `<type>/<lower_snake_case_name>` — `feat/`, `fix/`, `docs/`, `refactor/`, `test/`,
  `chore/`, `ci/`, `perf/`.
- Commit subjects: short, imperative, lowercase after the type prefix. One logical change each.
- **Every commit is signed off.** Use `git commit -s`, or end the message with
  `Signed-off-by: <name> <email>` matching `user.name` and `user.email`. A commit without a
  sign-off does not go in.
- **`main` is the trunk.** Every feature branch is cut from `main` and merged back into it.
- **Finished work is merged into `main` immediately.** When a branch's feature is complete — tests,
  clippy, `fmt`, the tool self-checks, `mdbook build` and `reuse lint` all clean — merge it into
  `main` with `--no-ff`, so the branch stays visible in the history, push `main`, and cut a new
  branch for the next piece of work. Do not carry several features on one branch. A branch is not
  unfinished merely because it left an open question: record those in `PLAN.md` and merge.
- Never rewrite history that has been pushed. If a local branch has diverged from its remote, say
  so and ask; do not force-push.

## Documentation as you go

- `PLAN.md` is the living strategy. Update it in the same commit as the work it describes.
- Documentation is an `mdbook` in `docs/`, split into three kinds that must not be mixed:
  - `docs/src/spec/` — normative. What something *is*. No narrative, no history, no guesses:
    anything unproven is marked and left unspecified.
  - `docs/src/re/` — the reverse-engineering log. How each fact was established, with the tool and
    the offset, plus the mistakes made and what is still unproven. Facts graduate from the log into
    a specification, never the other way.
  - `docs/src/dev/` — plan and conventions, `{{#include}}`d from the repository root.
  Add every new page to `docs/src/SUMMARY.md`, and check it with `mdbook build docs`.
- Every claim derived from the original Amiga binaries states its evidence (file, offset, tool).
  Anything taken from published format documentation instead of disassembly is marked as such,
  because it still has to be validated against the binaries later.

## Code

- Standard library first. A dependency needs a justification in `PLAN.md`, a row in the tooling
  table above, and an entry in `docs/src/dev/dependencies.md` — what it is for, the feature that
  brings it in, its licence — all in the commit that introduces it.
- No speculative abstraction. The smallest thing that works, then stop.
- Non-trivial logic ships with a test in the same commit. The audio adapter's own tests live in
  `src/bin/play.rs` and need `cargo test --features audio`; plain `cargo test` must stay
  dependency-free.
- Reverse-engineering scripts live in `tools/`, are Python, stay standard-library-only unless a
  dependency is listed above, and carry a `--selfcheck` mode that asserts against the real
  binaries. Run `uv tool run ruff format` and `uv tool run ruff check` on them before committing.
