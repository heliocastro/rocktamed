<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# 02 — Establishing the MMD layout

**Phase:** 1.
**Tools:** `cargo` (build, test), `cargo fmt`, `cargo clippy` — all open source, all already in the
Rust toolchain.
**Produces:** [the MMD specification](../spec/mmd-format.md), `src/mmd.rs`.

## Where the offsets came from

**Published MED/OctaMED structure documentation, not disassembly.** This is the one phase of the
project that does not read machine code, for a reason worth stating: the container layout is the
part of OctaMED that was *documented on purpose*, because third-party players had to read it. There
is nothing to recover. Effort spent disassembling the loader would confirm what is already written
down, while the parts that were never documented — what the replay *does* with the fields — sit
untouched in `Player_*.code`.

The cost of that choice is that this specification is unverified against the shipped binaries.
Every field the replay reads is therefore marked *behavioural* in the specification and left
unspecified. Phase 2 revalidates the rest as a side effect of reading the code that consumes it.

## Method

No real modules shipped with the distribution under study — the disks carry the program, the
fonts, the docs and the ARexx scripts, but no `.med` files. So the fixtures are **hand-built**:
`src/mmd.rs` constructs a minimal `MMD0` and a minimal `MMD1` byte by byte inside the test module
and parses them back.

This turned out to be the right way round. A fixture assembled from a documented layout has *known
correct answers* — the test asserts the tempo is 33 because the test wrote 33. A real module only
tells you the parser did not crash. Two bugs below were caught by fixtures and neither would have
been caught by "it parses my file".

## The 764 mistake

`MMD0song` was first implemented with its common tail at offset **767** instead of **764**. The
symptom was not a parse failure. It was:

```
Truncated { what: "sample pointer", offset: 872 }
```

— three bytes of drift meant `numsamples` was read from outside the 788-byte song structure, which
happened to land on a byte that made the reader chase a sample table one entry too far.

Worth recording because of *how* it failed. Every field individually looked plausible; the structure
still summed to the right size; a real module would have produced a garbage sample count and either
an error far from the cause or, worse, silently wrong data. The fixture pinned it in one run
because the expected values were known in advance.

Correct layout, confirmed by the 788-byte total: `playseq[256]` ends at 764, so `deftempo` starts
there, and the tail runs 764–787.

## The block header mistake

Same class, second instance. `MMD1Block` was first implemented as 12 bytes — a spurious reserved
longword before the `info` pointer — putting the note data four bytes late and `MMD1BlockInfo`'s
name pointer at +16 instead of +4.

It passed its test, because the test fixture had been built to the same wrong layout. That is the
failure mode hand-built fixtures *do* have: they verify the parser against the author's belief, not
against reality. Caught only by re-deriving the structure sizes independently:
`MMD1Block` is `u16 numtracks`, `u16 lines`, `ptr info` = **8 bytes**, note data at +8.

Lesson carried into Phase 2: a fixture proves internal consistency, never correctness. The
correctness check for anything behavioural has to be the original binary — either the disassembly
or a rendering by the real program under emulation.

## Confirmed, unverified, and unknown

**Confirmed by structure arithmetic** (the sizes are over-determined, so these cannot be wrong
without the totals breaking):

- The song header is 788 bytes in all four versions, with a shared 24-byte tail at 764.
- `MMD0` notes are 3 bytes, later versions 4.
- Stored line counts are one less than the real count.
- The six-bit `MMD0` instrument number is split 2 + 4 across the first two bytes, which caps `MMD0`
  commands at `0x0F`.

**Unverified — from documentation only, not yet cross-checked against the replay:**

- Every offset in the `MMD2`/`MMD3` middle section (§3.2 of the specification).
- The extension block layout beyond `songname` and `annotxt`.
- The `type` word's flag bits for 16-bit and stereo samples. No such sample was available to test.

**Unknown — deliberately not attempted:**

- The synthetic and hybrid instrument payloads. These need the synth interpreter's stepping
  behaviour, which is Phase 2 disassembly work. The reader keeps the bytes verbatim.
- `flags`, `flags2`, `flags3`, `mmdflags`, `channelsplit`, `cmdexttable`, and both tempo fields.
  All behavioural.

## Open questions for Phase 2

1. Does the replay read `mastervol` and `trkvol` per tick or only on start? Determines whether they
   belong to the module or to the player state.
2. `MMD3` reinterprets `deftempo`. Which routine branches on the magic, and what is the formula?
3. Which `type` values does the replay actually dispatch on? The documented set may be wider than
   the shipped code handles.
4. Is `cmdexttable` consulted for every command or only for a subset?
