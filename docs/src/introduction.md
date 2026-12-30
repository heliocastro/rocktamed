<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# Introduction

Rocktamed started as a port of **OctaMED SoundStudio** (Amiga, RBF Software, 1996–1997) and evolved
into software of its own that still speaks OctaMED: the replay follows the original's semantics and the
OctaMED module formats are read, so an old song sounds as it did, while the editor and everything
around it are new.

This book is in four parts:

- **The user guide** walks through making music in the editor: entering notes, shaping blocks,
picking instruments, and playing or rendering a song.
- **Specifications** describe the formats and behaviours as they are, with no narrative. A reader
  implementing a compatible player should need nothing else. Each specification states, once and up
  front, how much of it is verified.
- **The reverse engineering log** records how each fact was established: which binary, which offset,
  which tool, and what is still unproven. Facts move from the log into a specification only after
  they are pinned down; the log is what makes a later disagreement resolvable.
- **Project** holds the living plan and the conventions the work follows.

Keeping provenance out of the specifications is what lets the specifications stay short. Keeping it
*somewhere* is what stops a guess from hardening into a fact by repetition.

## Building this book

```
mdbook build docs
```

`mdbook` is MPL-2.0 and installs with `cargo install mdbook`.
