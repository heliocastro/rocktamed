<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# MMD module format

**Status:** partly confirmed. The layout came from published MED/OctaMED structure documentation,
and the fields the shipped replay code actually dereferences have since been checked against it —
thirteen of the file header, twelve of the song structure, and the synthetic instrument's three
table offsets. Those are listed in
[RE log 20](../re/20-format-revalidation.md), which also corrects the file header's offsets 40–51:
the documentation calls them editor state, and they are the player's live position registers.
Everything the replay does not read remains documentation-derived, and says so below.

**Reference implementation:** `src/mmd.rs`.

## 1. Conventions

1.1. All integers are **big-endian**, as on the m68k.

1.2. Types: `u8`, `i8`, `u16`, `i16`, `u32`, `i32`. `ptr` is a `u32`.

1.3. A `ptr` is a **byte offset from the first byte of the file**, not from the structure that
contains it. The value `0` means *absent*; a reader MUST treat it as absence and MUST NOT
dereference it.

1.4. Offsets in the tables below are relative to the start of the structure being described.

1.5. Text is NUL-terminated and encoded in the Amiga's 8-bit character set (ISO 8859-1 for the
printable range). A reader MUST stop at the first NUL and MUST NOT assume the declared length is
reached.

1.6. A file is a graph, not a stream: structures are reached by offset and MAY appear in any order,
MAY be shared, and MAY leave gaps. A reader MUST bounds-check every dereference against the file
length. It MUST NOT assume that following a `ptr` moves forward.

## 2. File header

52 bytes at offset 0.

| Offset | Type | Name | Meaning |
|---|---|---|---|
| 0 | `u8[4]` | `id` | `MMD0`, `MMD1`, `MMD2` or `MMD3` |
| 4 | `u32` | `modlen` | Total file length |
| 8 | `ptr` | `song` | → [song header](#3-song-header). Never absent. |
| 12 | `u16` | `psecnum` | Editor state: current section (`MMD2`/`MMD3`) |
| 14 | `u16` | `pseq` | Editor state: current play sequence |
| 16 | `ptr` | `blockarr` | → `ptr[numblocks]`, the [block table](#5-blocks) |
| 20 | `u32` | `mmdflags` | *Behavioural.* Filler/sample-precision flags |
| 24 | `ptr` | `smplarr` | → `ptr[numsamples]`, the [instrument table](#6-instruments) |
| 28 | `u32` | — | Reserved |
| 32 | `ptr` | `expdata` | → [extension block](#7-extension-block) |
| 36 | `u32` | — | Reserved |
| 40 | `u16` | `pstate` | **Live playback state.** Cleared by command `0x0F` argument `0xFE` |
| 42 | `u16` | `pblock` | **Live playback state.** The block being played |
| 44 | `u16` | `pline` | **Live playback state.** The line being played |
| 46 | `u16` | `pseqnum` | **Live playback state.** Written by command `0x0B` |
| 48 | `i16` | `actplayline` | Editor state: highlighted line |
| 50 | `u8` | `counter` | **Live playback state.** The tick within the line |
| 51 | `u8` | `extra_songs` | Number of additional songs chained via `expdata.nextmod` |

A reader MUST reject a file whose `id` is not one of the four magics. A reader SHOULD NOT rely on
`modlen`: it is redundant with the actual file size and is not required to be correct.

### 2.1 Version differences

| Magic | Note encoding | Sequencing | Tracks |
|---|---|---|---|
| `MMD0` | 3 bytes, [packed](#52-note-encoding) | one inline sequence of `u8` block numbers | 16 |
| `MMD1` | 4 bytes, plain | as `MMD0` | 16 |
| `MMD2` | 4 bytes, plain | many named sequences, plus a section table | unbounded |
| `MMD3` | 4 bytes, plain | as `MMD2` | unbounded |

`MMD2` and `MMD3` have byte-identical structures. They differ only in how the replay interprets
`deftempo` (§3.3), which is behaviour. A reader MUST preserve which of the two it read.

## 3. Song header

788 bytes, at `header.song`. The size is the same in all four versions; only the middle differs.

### 3.1 Common prefix

| Offset | Type | Name |
|---|---|---|
| 0 | `InstrSettings[63]` | `sample` — see [§4](#4-instrument-settings) |
| 504 | `u16` | `numblocks` |

### 3.2 Version-dependent middle

**`MMD0` / `MMD1`** — offsets 506 to 763:

| Offset | Type | Name | Meaning |
|---|---|---|---|
| 506 | `u16` | `songlen` | Number of valid entries in `playseq` |
| 508 | `u8[256]` | `playseq` | Block numbers, in playing order |

**`MMD2` / `MMD3`** — offsets 506 to 763:

| Offset | Type | Name | Meaning |
|---|---|---|---|
| 506 | `u16` | `numsections` | Entries in `sectiontable` |
| 508 | `ptr` | `playseqtable` | → `ptr[numpseqs]`, each → a [play sequence](#33-play-sequence) |
| 512 | `ptr` | `sectiontable` | → `u16[numsections]`, indices into `playseqtable` |
| 516 | `ptr` | `trackvols` | → `u8[numtracks]`, 0–64 |
| 520 | `u16` | `numtracks` | |
| 522 | `u16` | `numpseqs` | |
| 524 | `ptr` | `trackpans` | → `i8[numtracks]`, −16…+16, negative is left. Command `0x2E` writes into this array |
| 528 | `i32` | `flags3` | *Behavioural* |
| 532 | `u16` | `voladj` | *Behavioural.* Volume adjust, percent |
| 534 | `u16` | `channels` | *Behavioural.* Mixing channels |
| 536 | `u8` | `mix_echotype` | *Behavioural* |
| 537 | `u8` | `mix_echodepth` | Echo attenuation as a right shift, 1–6; command `0x2F` `0xEx` writes it |
| 538 | `u16` | `mix_echolen` | *Behavioural.* Milliseconds |
| 540 | `i8` | `mix_stereosep` | Stereo separation, −4…+4; command `0x2F` `0xDx` writes it |
| 541 | `u8[223]` | — | Padding |

### 3.3 Common tail

Identical in every version. This is what makes a single parse of the tail correct for all four.

| Offset | Type | Name | Meaning |
|---|---|---|---|
| 764 | `u16` | `deftempo` | *Behavioural.* Primary tempo |
| 766 | `i8` | `playtransp` | Semitone transpose applied to the whole song |
| 767 | `u8` | `flags` | *Behavioural* |
| 768 | `u8` | `flags2` | *Behavioural* |
| 769 | `u8` | `tempo2` | *Behavioural.* Ticks per line |
| 770 | `u8[16]` | `trkvol` | Track volumes, `MMD0`/`MMD1` only; padding otherwise |
| 786 | `u8` | `mastervol` | 0–64 |
| 787 | `u8` | `numsamples` | Entries in the instrument table |

> Offset 764 is the single most error-prone number in the format: the tail is easy to place three
> bytes late, which silently corrupts `mastervol` and `numsamples` rather than failing. See the
> [RE log](../re/02-mmd-format.md#the-764-mistake).

### 3.4 Play sequence

`MMD2`/`MMD3` only, reached through `playseqtable`.

| Offset | Type | Name |
|---|---|---|
| 0 | `u8[32]` | `name`, NUL-terminated |
| 32 | `u32[2]` | Reserved |
| 40 | `u16` | `length` |
| 42 | `u16[length]` | `seq` — block numbers |

For `MMD0`/`MMD1` a reader SHOULD synthesise the equivalent: one unnamed sequence holding the first
`songlen` bytes of `playseq`, widened to `u16`.

## 4. Instrument settings

8 bytes per slot, 63 slots, at the start of the song header. These describe how a slot *plays*. The
audio data is separate ([§6](#6-instruments)) and is reached through a parallel table.

| Offset | Type | Name | Meaning |
|---|---|---|---|
| 0 | `u16` | `rep` | Loop start, **in words** |
| 2 | `u16` | `replen` | Loop length, **in words**. `1` means no loop. |
| 4 | `u8` | `midich` | MIDI channel 1–16, or `0` for a sampled instrument |
| 5 | `u8` | `midipreset` | MIDI program |
| 6 | `u8` | `svol` | Default volume, 0–64 |
| 7 | `i8` | `strans` | Semitone transpose for every note using this slot |

Word units are not a quirk: Paula fetched samples a word at a time and could not loop at odd byte
offsets. A reader MUST multiply by two to obtain byte offsets, and MUST NOT assume the result is
within the sample if the file is damaged.

An instrument with `midich != 0` produces MIDI output and has no audio data. Its entry in the
instrument table is normally absent.

## 5. Blocks

A block is one pattern: `lines` rows by `tracks` columns of [notes](#52-note-encoding). The block
table at `header.blockarr` holds `numblocks` pointers; an absent pointer means an empty block.

**In every version, the stored line count is one less than the real line count.** A block storing
`0` has one line. A reader MUST add one.

### 5.1 Block header

**`MMD0`:**

| Offset | Type | Name |
|---|---|---|
| 0 | `u8` | `numtracks` |
| 1 | `u8` | `lines` — real count minus one |
| 2 | `u8[…]` | note data |

**`MMD1` / `MMD2` / `MMD3`:**

| Offset | Type | Name |
|---|---|---|
| 0 | `u16` | `numtracks` |
| 2 | `u16` | `lines` — real count minus one |
| 4 | `ptr` | `info` → [block info](#53-block-info) |
| 8 | `u8[…]` | note data |

Note data is row-major: every track of line 0, then every track of line 1. Its size is
`numtracks × (lines + 1) × note_size`, where `note_size` is 3 for `MMD0` and 4 otherwise.

### 5.2 Note encoding

Four values per cell: note number, instrument slot, effect command, effect data.

**`MMD1` and later** spend one plain byte on each:

| Byte | Meaning |
|---|---|
| 0 | Note number, 0 = none. Bit 7 reserved. |
| 1 | Instrument slot, 1-based; 0 = keep the current one. Bits 6–7 reserved. |
| 2 | Command |
| 3 | Command data |

**`MMD0`** packs the same into three bytes, because the instrument number needs six bits while the
command then only had four:

```
byte 0:   i5 i4 n5 n4 n3 n2 n1 n0
byte 1:   i3 i2 i1 i0 c3 c2 c1 c0
byte 2:   d7 d6 d5 d4 d3 d2 d1 d0
```

```text
note       =  byte0 & 0x3F
instrument = (byte0 & 0x80) >> 3 | (byte0 & 0x40) >> 1 | byte1 >> 4
command    =  byte1 & 0x0F
data       =  byte2
```

Consequence: **an `MMD0` file cannot encode a command above `0x0F`.** Any effect numbered higher
exists only from `MMD1` onward. A reader MUST NOT report a command above `0x0F` for an `MMD0` file,
and a writer MUST refuse to save such a module as `MMD0`.

### 5.3 Block info

`MMD1` and later, optional.

| Offset | Type | Name |
|---|---|---|
| 0 | `ptr` | `hlmask` → line highlight bitmap |
| 4 | `ptr` | `blockname` |
| 8 | `u32` | `blocknamelen` |
| 12 | `ptr` | `pagetable` → command pages |
| 16 | `ptr` | `cmdexttable` — per-line command extension bytes |
| 20 | `u32[4]` | Reserved |

The page table is a `u16` count, a `u16` reserved, and that many `ptr`. Each page holds two bytes, a
command and its argument, for every cell of the block, in the order of the block's own cells.

> `blockname`, `blocknamelen` and `pagetable` are read by the reference implementation. `cmdexttable`
> carries the high bits of extended effect data and is *behavioural*: it cannot be specified until
> the replay's command dispatch is known.

## 6. Instruments

`header.smplarr` points at `numsamples` pointers. An absent pointer means an empty slot, or a MIDI
instrument whose settings live in the song header only.

### 6.1 Instrument header

| Offset | Type | Name |
|---|---|---|
| 0 | `u32` | `length` — payload length in bytes |
| 4 | `i16` | `type` |
| 6 | `u8[length]` | payload |

### 6.2 The `type` word

`type` is an enum smeared across a sign bit and two flag bits:

| `type` | Payload |
|---|---|
| `0` | Signed 8-bit PCM |
| `1`–`6` | Multi-octave: that many octaves of 8-bit PCM, concatenated |
| `& 0x10` | Signed 16-bit PCM |
| `& 0x20` | Stereo: two halves of `length` bytes **each**, one after the other. `length` counts one half |
| `-1` | Synthetic instrument — waveform and volume tables, no PCM |
| `-2` | Hybrid — a sampled attack followed by a synthetic body |

A reader MUST test the sign first: the flag bits are meaningless for negative types.

### 6.3 Synthetic instruments

*Behavioural, deliberately unspecified here.* The payload holds waveform and volume tables plus the
speeds at which the replay steps them. How it steps them is replay behaviour and is being recovered
from disassembly, so this document does not describe the payload beyond noting that a conforming
reader SHOULD retain it verbatim rather than discard it.

## 7. Extension block

At `header.expdata`. Everything in it is optional.

An `exp_smp` record. A field is present only if the stored entry size reaches past it.

| Offset | Type | Meaning |
|---|---|---|
| 0 | `u8` | Hold, in ticks; 0 holds for ever |
| 1 | `u8` | Decay, in volume steps per tick |
| 2 | `u8` | MIDI: suppress note-off |
| 3 | `i8` | Finetune, −8…+7 |
| 5 | `u8` | Flags: bit 0 loops, bit 3 loops back and forth |
| 10 | `u32` | Loop start, in frames |
| 14 | `u32` | Loop length, in frames |

The loop of the instrument header counts in words of two frames, for 16-bit samples too.

| Offset | Type | Name | Meaning |
|---|---|---|---|
| 0 | `ptr` | `nextmod` | → the next song's file header, for multi-song files |
| 4 | `ptr` | `exp_smp` | → per-instrument extension records |
| 8 | `u16` | `s_ext_entries` | Number of those records |
| 10 | `u16` | `s_ext_entrsz` | Size of each; a reader MUST use it as the stride rather than assuming |
| 12 | `ptr` | `annotxt` | → free-text annotation |
| 16 | `u32` | `annolen` | Its length |
| 20 | `ptr` | `iinfo` | → instrument names |
| 24 | `u16` | `i_ext_entries` | |
| 26 | `u16` | `i_ext_entrsz` | Stride, as above |
| 28 | `u32` | `jumpmask` | Editor state |
| 32 | `ptr` | `rgbtable` | Editor palette |
| 36 | `u8[4]` | `channelsplit` | *Behavioural* |
| 40 | `ptr` | `n_info` | → note info |
| 44 | `ptr` | `songname` | |
| 48 | `u32` | `songnamelen` | |
| 52 | `ptr` | `dumps` | → MIDI dump data |
| 56 | `ptr` | `mmdinfo` | |
| 60 | `ptr` | `mmdrexx` | ARexx trigger data |
| 64 | `ptr` | `mmdcmd3x` | MIDI command 3x settings |
| 68 | `ptr` | `trackinfo` | → a `ptr` for each track, to a tag list or 0. `MMD2` and up |
| 72 | `ptr` | `effectinfo` | → a `ptr` for each effect group, to a tag list or 0 |
| 76 | `u32[2]…` | | A tag list |

A **tag list** is pairs of `u32`, a tag and its value, ended by a tag of 0. The low 29 bits are the tag.
The others are flags: `0x80000000` the value is a file offset, `0x40000000` a reader MUST refuse a file
whose tag it does not know, `0x20000000` it MUST warn. The tags depend on the list:

| List | Tag | Value |
|---|---|---|
| +76 | 1 | Number of effect groups, group 0 included. 1 when absent |
| track | 1, 2 | → the track's name, and its length with the zero. *From published source, not seen in a file* |
| track | 3 | The track's effect group. 0 when absent |
| group | 1 | Echo: 0 off, 1 normal, 2 cross. 0 when absent |
| group | 2 | Echo length in milliseconds. 300 when absent |
| group | 3 | Echo depth. 2 when absent |
| group | 4 | Stereo separation, signed. 0 when absent |
| group | 5, 6 | → the group's name, and its length with the zero |

Group 0 repeats the song header's echo and separation. None of this is *Behavioural*: the original's
player uses the header's for the whole song.

The `*_entrsz` fields exist because these arrays grew between OctaMED releases. A reader MUST stride
by the stored size and MUST ignore trailing bytes it does not recognise; that is how the format
stays forward-compatible.

## 8. Conformance summary

A reader conforming to this document:

- MUST bounds-check every dereference (§1.6);
- MUST treat a `0` pointer as absence (§1.3);
- MUST add one to every stored line count (§5);
- MUST NOT report `MMD0` commands above `0x0F` (§5.2);
- MUST test the sign of `type` before its flag bits (§6.2);
- MUST stride extension arrays by their stored entry size (§7);
- SHOULD retain payloads it cannot decode rather than discard them.
