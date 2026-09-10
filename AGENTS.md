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
| m68k disassembly | `capstone` (via `uv run`) | BSD-3-Clause |
| VCS | `git` | GPL-2.0 |

No proprietary tool enters the pipeline. If a step needs a tool not listed here, add it to this
table in the same commit that introduces it.

## Git

- Never commit to `main` directly. Branch first.
- Branch names: `<type>/<lower_snake_case_name>` — `feat/`, `fix/`, `docs/`, `refactor/`, `test/`,
  `chore/`, `ci/`, `perf/`.
- Commit subjects: short, imperative, lowercase after the type prefix. One logical change each.

## Documentation as you go

- `PLAN.md` is the living strategy. Update it in the same commit as the work it describes.
- `docs/NN-topic.md` records each reverse-engineering step: what was inspected, what tool was used,
  what was concluded, and what remains unproven.
- Every claim derived from the original Amiga binaries states its evidence (file, offset, tool).
  Anything taken from published format documentation instead of disassembly is marked as such,
  because it still has to be validated against the binaries later.

## Code

- Standard library first. A dependency needs a justification in `PLAN.md`.
- No speculative abstraction. The smallest thing that works, then stop.
- Non-trivial logic ships with a test in the same commit.
