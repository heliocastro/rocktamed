<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# 04 — Disassembling the replay overlays

**Subject:** hunk 0 of `Player_std.code`, `Player_8.code`, `Player_mix.code`, `Player_midi.code`.
**Tool:** `tools/disasm.py` (this repository) over `capstone` 5.0.7, `CS_ARCH_M68K`,
`CS_MODE_BIG_ENDIAN | CS_MODE_M68K_000`.
**Goal:** decode the code hunks, and find the effect-command dispatch tables — the first target in
`PLAN.md`'s Phase 2 list.

Builds directly on [03 — Hunk and relocation layout](03-hunk-layout.md), which supplies the
segment map, the relocations, and the seed addresses.

## Why not a linear sweep

The code hunks have data embedded in them: [03](03-hunk-layout.md) already located a 70-entry
pointer table sitting inside `Player_mix`'s code hunk at `0x37BE`, and the switch tables below add
more. A linear sweep hits the first such table, decodes it as instructions, and every instruction
after it is misaligned garbage — with no indication that anything went wrong.

So this is a recursive-descent disassembler. It follows control flow from a seed set and reports
what it could not reach, which makes the *gaps* visible instead of hiding them behind plausible
nonsense. Seeds are the entry point at `0x0000` and every relocated longword, in any hunk, that
points into hunk 0.

Addresses are file offsets: hunk 0 is based at 0. Other hunks are based at `index << 24`, purely so
a relocated pointer says which hunk it aims at.

## What capstone gets wrong, and the cost of each

Four separate wrong answers, all of which produce *plausible* output rather than an error:

- **`disasm(buf, addr)` disassembles the whole buffer and merely labels it `addr`.** Passing the
  full code hunk with a start address decodes from byte 0 every time and prints the wrong addresses.
  Coverage sat at 0.5% until the buffer was sliced to `code[addr:addr + 16]`.
- **Branch operands report `imm = 0`.** For `bcc`/`bsr`/`dbcc` the operand type is
  `M68K_OP_BR_DISP` and its `imm` field is zero — the target exists only in the printed `op_str`.
  For `jmp (a0)` the same union field holds `9`, which is not an address at all. Targets are
  therefore parsed out of `op_str`, not read from the operand structure.
- **PC-relative targets are printed already resolved, but in displacement syntax.** `jsr $173c(pc)`
  means "call `0x173C`", not "call pc plus `0x173C`". Reading it as a displacement, or failing to
  match it at all, loses every pc-relative call — worth 30 percentage points of coverage in
  `Player_std` alone.
- **Undecodable bytes come back as a synthetic `data` instruction**, and touching `.groups` on it
  raises `CS_ERR_SKIPDATA` rather than returning nothing. Treated as end-of-trace.

## The switch idiom

The gaps that remained after control flow was followed correctly were all computed jumps:

```
0B00  d000        add.b   d0, d0                ; index * 2
0B02  303b0006    move.w  $b0a(pc, d0.w), d0    ; fetch a signed word from the table at T
0B06  4efb0002    jmp     $b0a(pc, d0.w)        ; branch to J + that word
```

Two bases, and **they are usually different** — `Player_std` at `0x05DE` fetches from `T = 0x05E2`
but jumps relative to `J = 0x0602`. Here they happen to coincide at `0x0B0A`, which is exactly the
kind of accident that makes a wrong rule look right.

Recovering a table needs its length, which is not stored anywhere. The rule used: **a table ends
where its own targets begin.** When `J > T` the table cannot reach past `J`, so `J` bounds it. When
`J == T` the bound is the lowest forward target seen so far, tightening as entries are read.

Entries are **signed**. `Player_std`'s table at `0x06FE` has `0xFFA8` at index `0x0D`, targeting
`0x06C6` — *above* the table. Rejecting negative entries truncated that table to 13 of its 16
entries and lost the code behind them.

## Coverage

```
$ uv run tools/disasm.py --selfcheck ../Soundstudio
```

| File | Code hunk | Instructions | Covered | Jump tables | Undecodable |
|---|---|---|---|---|---|
| `Player_std.code` | 7112 | 2104 | **93.4%** | 4 | 2 |
| `Player_8.code` | 6492 | 2012 | **95.4%** | 2 | 0 |
| `Player_mix.code` | 16988 | 5536 | **90.6%** | 4 | 8 |
| `Player_midi.code` | 9432 | 2794 | **92.2%** | 5 | 2 |

The uncovered remainder is expected to be a mix of embedded data (the pointer tables from
[03](03-hunk-layout.md) are inside these ranges) and code reached only through register-indirect
jumps. It has **not** been classified.

## The effect-command dispatch tables

Every player has **two** wide switches, and their shapes match across all four binaries:

| | `Player_std` | `Player_8` | `Player_mix` | `Player_midi` |
|---|---|---|---|---|
| wide switch A | `0x0B06`, 64 entries | `0x0CEC`, 32 | `0x086C`, 64 | `0x0C14`, 64 |
| wide switch B | `0x0EF6`, 32 entries | `0x0FF4`, 32 | `0x0C4A`, 64 | `0x1042`, 32 |
| 16-entry pair | `0x05DE`, `0x06FA` | — | `0x03B6`, `0x04CA` | `0x06E8`, `0x0804` |
| extra | — | — | — | `0x1552` |

Commands whose entry is *not* the default arm — that is, the commands each player actually
implements:

| Switch | Command indices with their own handler |
|---|---|
| A, `Player_std` and `Player_midi` | `03 08 09 0B 0C 0E 0F 15 16 19 1C 1D 1E 1F` |
| A, `Player_8` | the same, **minus `0E` and `1C`** |
| A, `Player_mix` | the same, **plus `20 2E 2F`** |
| B, `Player_std` and `Player_midi` | `00 01 02 03 04 05 06 07 0A 0C 0D 0F 10 11 12 13 14 18 1A 1B 1F` |
| B, `Player_8` | the same, **minus `0C` and `10`** |
| B, `Player_mix` | the same, **plus `20 21 22`** |

Two facts fall straight out of this, without reading a single handler:

- **The command set is split in two and the split is disjoint.** Switch A handles
  `03 08 09 0B 0C 0E 0F 15 16 19 1C 1D 1E 1F`; switch B handles `00 01 02 04 05 06 07 0A 0D 10 …`.
  Only `03`, `0C`, `0F` and `1F` appear in both. A tracker replay has exactly this shape: work done
  once when a row is read, and work repeated on every tick of that row. Which switch is which is
  **not yet established** — it is inferred from the shape, not from the code.
- **The players differ in their command set, not only in their output stage.** `Player_8` implements
  strictly fewer commands than `Player_std`; `Player_mix` implements strictly more, including three
  above `0x1F` that no hardware player has. A reimplementation cannot assume one command table.

The two 16-entry switches, present in three players and absent from `Player_8`, are reached after an
`andi.w #$f` — a sub-command selector nested inside one of the commands above. Which command owns
them is not established.

## Not yet done

- **No handler has been read.** This entry establishes *which* commands exist per player, not what
  any of them does. That is the next step, and it is where the specification content comes from.
- Which of switch A and switch B is per-row and which is per-tick is unproven.
- `Player_midi`'s table at `0x1552` recovers 64 entries, but its top half (`0x31`–`0x3F`) is
  non-default in a way the others are not; the bound rule may be over-reading past its real end.
- The uncovered 5–10% of each code hunk has not been split into data versus unreached code.
- ~~The 70-entry code-pointer table at `Player_mix` `0x37BE` ... its selector has not been found.~~
  Found: it is the mixing-routine table, selected by stereo position at `0x3606`
  ([12](12-player-mix.md)).
- `Player_mix` has 8 undecodable addresses, `Player_std` and `Player_midi` 2 each. Not investigated;
  they are most likely the middle of embedded data.
