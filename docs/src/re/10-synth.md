<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later

-->

# 10 — The synthetic instrument interpreter

**Subject:** `Player_std.code`, hunk 0, `0x0554`–`0x07B2`, and the two 16-entry switches
[04](04-disassembly.md) found at `0x05DE` and `0x06FA`.
**Tool:** `tools/disasm.py`, read by hand.
**Goal:** the routine the commit path calls when `0x2E(a5)` is non-zero — left open since
[06](06-tick-commands.md) — and with it the synthetic and hybrid instruments the replay core
currently leaves silent.

## What it is

A synthetic instrument is **two little programs**, run one tick at a time:

- a **volume sequence**, which drives the channel's volume, and
- a **waveform sequence**, which swaps the waveform Paula is playing.

Each has its own program counter, its own speed counter, its own wait counter, and its own
16-command instruction set — which is what the two 16-entry switches from
[04](04-disassembly.md) are. They are not effect commands at all, and this closes that question.

Each program is a byte string. A **non-negative** byte is a datum — a volume for one, a waveform
number for the other. A byte with bit 7 set is an **instruction**, and its low nibble selects the
handler.

## The instrument layout, confirmed

Three independent sites fix the layout, and they agree:

| Site | Instruction | Offset it implies |
|---|---|---|
| `0x05C6` | `move.b $15(a0, d0.w), d1` with `d0` starting at 1 | volume sequence at `0x16` |
| `0x06C8` | `move.b -$9(a0, d0.w), d1` after `adda.w #$9e, a0` | waveform sequence at `0x96` |
| `0x066A` | `lea.l $116(a0), a1` | waveform pointer array at `0x116` |
| `0x06D4` | `movea.l $78(a0, d1.w), a1` after the same `adda.w` | the same `0x116` |

The last two reach `0x116` by different arithmetic in different routines, which is what makes this
a confirmation rather than a reading. Offsets are from the start of the instrument structure,
including its six-byte length-and-type header.

This is the published `SynthInstr` layout — volume table at `0x16`, waveform table at `0x96`,
waveform pointers at `0x116` — **verified against the binary** rather than taken from
documentation, as [the format specification](../spec/mmd-format.md) requires.

A waveform is a **length word followed by data**: `0x0672` does `addq.l #$2, a1` after loading a
pointer, and `0x06E2` writes `(a1)+` to `AUDxLEN` before writing the pointer to `AUDxLC`.

## The volume sequence

Runs once per tick, gated by a speed counter: `0x36(a5)` counts down and reloads from `0x50(a5)`.
Before the program itself runs, two things happen unconditionally:

- if `0x52(a5)` is non-zero it is **added to** the volume `0x54(a5)`, clamped to `0…0x40` — a
  per-tick volume slide;
- if `0x44(a5)` is non-zero, a byte is taken from it, `0x80` is added and the result shifted right
  by two, and that **becomes** the volume — a waveform read as an envelope, advancing until
  `0x62(a5)` wraps, at which point it restarts from `0x5E(a5)`.

Then the program runs, unless the wait counter `0x3C(a5)` is still counting down.

| Cmd | At | Effect | Argument |
|---|---|---|---|
| `0x0` | `0x0608` | Set the sequence speed, `0x50(a5)`. | yes |
| `0x1` | `0x0610` | Wait: set `0x3C(a5)`. | yes |
| `0x2` | `0x0622` | Volume slide **down**: `0x52(a5) = −argument`. | yes |
| `0x3` | `0x061A` | Volume slide **up**: `0x52(a5) = argument`. | yes |
| `0x4` | `0x063A` | Use waveform *n* as the volume envelope: sets `0x44(a5)`, clears the restart pointer `0x5E(a5)` so it plays once. | yes |
| `0x5` | `0x0650` | As `0x4`, but also sets `0x5E(a5)`, so the envelope repeats. | yes |
| `0x6` | `0x065C` | Stop the envelope: clear `0x44(a5)`. | no |
| `0xA` | `0x062E` | Set `0x3B(a5)` and clear `0x3D(a5)` — the **waveform** sequence's wait counter. The two programs talk to each other here. | yes |
| `0xB`, `0xF` | `0x0676` | Step the program counter **back** one and stop: the sequence holds on this instruction for ever. End. | no |
| `0xE` | `0x0602` | Jump: the argument becomes the program counter. | yes |
| others | `0x0678` | No-op; the counter advances by one. | — |

`0x3B(a5)` is also written by the per-line command `0x0E` ([05](05-row-commands.md)), which was
recorded there as "purpose unknown". It is the waveform sequence's wait counter, so `0x0E` stalls a
synthetic instrument's waveform program — and that is why `Player_8`, which has no `0x0E`, is the
odd one out.

Afterwards the volume is committed as `channelVolume * synthVolume >> 6` into `0x6B(a5)` — the same
one-tick volume slot tremolo uses ([06](06-tick-commands.md)), so the two cannot both apply.

## The waveform sequence

The same shape: `0x37(a5)` counts down and reloads from `0x51(a5)`, `0x3A(a5)` is the program
counter, `0x3D(a5)` the wait. A non-negative byte selects waveform *n* and writes its length and
pointer straight to `AUDxLEN` and `AUDxLC`.

| Cmd | At | Effect |
|---|---|---|
| `0x0` | `0x074E` | Set the sequence speed, `0x51(a5)`. |
| `0x1` | `0x0758` | Wait: set `0x3D(a5)`. |
| `0x2` | `0x077A` | Set `0x40(a5)` to the argument. |
| `0x3` | `0x0788` | Set `0x40(a5)` to the negated argument. |
| `0x4` | `0x0762` | Set `0x49(a5)`. |
| `0x5` | `0x076C` | Set `0x3F(a5)` to the argument **plus one**. |
| `0x7` | `0x071E` | Set `0x4A(a5)` to waveform *n*'s data pointer, without giving it to Paula. |
| `0x8`, `0x9` | `0x07AE` | Stop for this tick, having advanced: the program resumes at the next instruction. |
| `0xC` | `0x073A` | Record the counter in `0x32(a5)` and `0x34(a5)`, then scan forward to the next non-negative byte. A loop marker. |
| `0xD` | `0x06C6` | Falls straight into the fetch: a no-op that does not advance. |
| `0xE` | `0x0734` | Jump: the argument becomes the program counter. |
| `0x6` | `0x0792` | Clear the modulation accumulator `0x42(a5)` and reload `d5` from the pitch. Advances one. |
| `0xA` | `0x079E` | Set `0x39(a5)` and clear `0x3C(a5)` — the **volume** program's counters. The mirror of the volume program's `0xA`. |
| `0xB`, `0xF` | `0x07AC` | **End**: `subq.b #$1, d0` steps the counter back onto this instruction before storing it, so the program holds here for ever. |

`0x40(a5)` is accumulated into `0x42(a5)` every tick before the program runs, which is the shape of
a pitch modulation, and commands `0x2` and `0x3` set it to opposite signs. Where `0x42(a5)` is
consumed has not been traced.

## Not yet done

- `0x42(a5)`, `0x49(a5)`, `0x4A(a5)` and `0x3F(a5)` are written here and consumed somewhere not
  yet found.
- ~~The waveform pointer array's base is not established.~~ **Settled by a real module.** See the
  addendum below.
- Hybrid instruments — `type == -2` — are a sampled attack followed by a synthetic body. Nothing
  here distinguishes them; the branch that would is unread.
- The second echo path and the `0x2F` settings belong to `Player_mix`; see [15](15-echo.md).

## Addendum: checked against a real synthetic instrument

`playroutine_test.med` — an `MMD2` — carries one at instrument slot 48, and it settles two things.

**The waveform pointers are offsets from the start of the instrument structure.** Its `wf[0]` is
`0x11A`, which is four bytes past the pointer array at `0x116` — exactly where the data would begin
after a single pointer. At that offset sits a length word of 64, then 128 bytes of waveform. No
other base makes those numbers line up.

**The declared length excludes the waveform data.** The instrument header says 272 bytes, and
`0x116 − 6 = 272`: the length covers the fixed part and stops precisely where the pointer array
begins. Everything past it — the pointers and the waveforms — lies outside the declared length.
The parser was truncating there and losing every waveform, so it now derives the real extent from
the pointers, as `max(wf[k] + 2 + lengthWord * 2)`.

**The command tables decode it on the first attempt.** Its two programs are four bytes each:

| Program | Bytes | Reading |
|---|---|---|
| volume | `40 F2 02 FF` | set volume 64; slide down by 2 a tick; end |
| waveform | `00 F2 7F FF` | select waveform 0; set `0x40(a5)` to `0x7F`; end |

A decaying tone on a single waveform, which is what a test instrument would be. That the volume
sequence reads as a sensible musical instruction with no adjustment to the table is the strongest
evidence that the reading above is right — and `synth_volume_program_decays` in `src/replay.rs`
pins that exact byte string to the volume series 64, 64, 62, 60, 58, 56.

The song plays instrument 49 — slot 48 — six times, so the path is exercised by rendering it.

## Addendum: 94 instruments, and the bug they found

The corpus carries **94** synthetic and hybrid instruments. Every one of them resolves under the
extent rule and the structure-relative pointer convention established above — 94 for 94, no bad
pointers, none without waveforms. That is the pointer question closed properly rather than on a
sample of one.

Counting which opcodes real instruments actually use:

| Program | Opcodes used |
|---|---|
| volume | `0x1` ×4, `0x2` ×32, `0x3` ×3, `0xE` ×1, `0xF` ×95 |
| waveform | `0x1` ×5, `0x2` ×12, `0x3` ×2, `0x4` ×14, `0x5` ×14, `0xC` ×3, `0xD` ×3, `0xE` ×9, `0xF` ×94 |

Which exposed a real bug in the replay core. It treated every opcode it did not implement as a
reason to **stop the program**, and `0xF` — the terminator, present in essentially every
instrument — was one of them. Three distinct behaviours had been collapsed into one:

- **advance past the argument and keep running** — what `0x2`–`0x5`, `0x7` and `0xA` do,
- **stop, but resume at the next instruction** — `0x8` and `0x9`,
- **end**, which steps the counter *back* onto itself so the program holds for ever — `0xB`, `0xF`
  and the default arm.

Getting the third wrong meant a waveform program ran off the end of its 128-byte table into the
zeros beyond, and zero reads as "select waveform 0". Every synthetic instrument in the corpus was
re-triggering its first waveform for ever instead of holding.

## Addendum: what a hybrid is

`0x04D8` is the note-on branch both kinds take, and it is where they part:

```
04D8  1b410053    move.b  d1, $53(a5)          ; the note
04DC  2b48002e    move.l  a0, $2e(a5)          ; arms the interpreter, for both kinds
04E0  0c68fffe0004  cmpi.w #$fffe, $4(a0)      ; type -2?
04E6  660c        bne.b   $4f4
04E8  50ed0055    st.b    $55(a5)              ; hybrid: 0x55 = 0xFF
04EC  20680116    movea.l $116(a0), a0         ; follow the FIRST waveform pointer
04F0  6000fde0    bra.w   $2d2                 ; and run the ordinary sampled note-on
04F4  1b7c00010055  move.b #$1, $55(a5)        ; synth: 0x55 = 1
04FA  43ee17ba    lea.l   $17ba(a6), a1
050C  92fc0030    suba.w  #$30, a1             ; two octaves down
051E  42ad001c    clr.l   $1c(a5)              ; no loop
0522  ...         reset 0x32..0x52, store 0x814, copy 0x12(a0)
0550  7840        moveq   #$40, d4             ; volume 64
```

So a **hybrid is its own waveform 0 played as an ordinary one-shot sample**, through the normal
period table, with the two programs running over the top — the sampled attack is not a separate
field, it is the first waveform. A **pure synthetic instrument** instead takes its pitch from the
table with the pointer **backed up by `0x30`**, which is what the two octaves below the origin in
[11](11-period-tables.md) exist for, gets no loop, and has its state block cleared — including a
store of `0x814`, the vibrato sine table from [06](06-tick-commands.md), as its default waveform.

`0x55(a5)` also separates them: `1` for synthetic, `0xFF` for hybrid. [08](08-note-on.md) found
that a **positive** `0x55(a5)` together with an instrument word of `0xFFFF` prevents a note being
cut off, so that protection covers synthetic instruments and not hybrids.

Both are implemented, and `hybrid_starts_on_its_first_waveform` in `src/replay.rs` pins the
difference: a hybrid is audible the instant it is triggered, a synthetic instrument is silent until
its waveform program chooses something, and its period comes from the bottom of the block.
