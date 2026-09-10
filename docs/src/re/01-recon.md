<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# 01 — Recon of the original distribution

**Subject:** OctaMED SoundStudio, Amiga floppy distribution, files dated 1996–1997.
**Tools:** `file`, `xxd`, `strings`, `find` (all GNU/BSD base tools, open source).
**Goal:** decide what is worth disassembling before spending any effort disassembling it.

## What ships

No source code. Everything executable is an AmigaOS `loadseg()`-able hunk binary (m68k):

```
$ file OctaMED Player_*.code
OctaMED:          AmigaOS loadseg()ble executable/binary
Player_8.code:    AmigaOS loadseg()ble executable/binary
Player_midi.code: AmigaOS loadseg()ble executable/binary
Player_mix.code:  AmigaOS loadseg()ble executable/binary
Player_std.code:  AmigaOS loadseg()ble executable/binary
```

Alongside them: `libs/` (`amigaguide`, `asl`, `lh`, `powerpacker`, `reqtools`), bitmap fonts,
AmigaGuide documentation, ARexx scripts, and the keyboard/config files.

## The main executable is packed

```
$ xxd -l 64 OctaMED
00000000: 0000 03f3 0000 0000 0000 0002 0000 0000  ................
00000010: 0000 0001 0000 0013 0001 a78f 0000 03e9  ................
00000020: 0000 0013 487a 0048 48e7 fffe 49fa fff2  ....Hz.HH...I...
00000030: 2654 d7cb d7cb 4eab 0004 4a80 672c 2421  &T....N...J.g,$!
```

Reading the hunk header: `0x000003F3` = `HUNK_HEADER`, empty name list, table size 2, first hunk 0,
last hunk 1, then the size table — hunk 0 is `0x13` longwords (76 bytes) and hunk 1 is `0x1A78F`
longwords (**~1.7 MB**). Hunk 0 then opens (`0x000003E9` = `HUNK_CODE`, `0x13` longwords) with
`movem.l d0-a6,-(sp)` / `lea (pc),a4` / `jsr -4(a3)`: a 76-byte decruncher stub that calls a library
base. `libs/powerpacker.library` in the same distribution identifies which one.

Corroborating: `strings -n 4` yields only 2872 lines over a 256 KB file, and none of them are the
menu labels, error messages or `$VER:` tag a 1.7 MB Intuition application must contain. The payload
is compressed.

**Consequence:** recovering the editor means unpacking 1.7 MB of m68k, then reading through a
codebase that is mostly AmigaOS API calls. High cost, and the output would be discarded during
translation anyway.

## The replay overlays are not packed

```
$ xxd -l 32 Player_std.code
00000000: 0000 03f3 0000 0000 0000 0005 0000 0000  ................
00000010: 0000 0004 0000 06f2 0000 0625 0000 0024  ...........%...$
```

Five hunks, sizes `0x6F2`, `0x625`, `0x24`, … longwords — a normal multi-hunk layout with no
decruncher stub in front of it. Same shape for the other three:

| File | Hunks | Code hunk | Role (from file name and distribution docs) |
|---|---|---|---|
| `Player_std.code` | 5 | 0x6F2 lw ≈ 7.1 KB | 4-channel Paula replay |
| `Player_8.code` | 5 | 0x657 lw ≈ 6.5 KB | 5–8 channel replay |
| `Player_mix.code` | 3 | 0x1097 lw ≈ 16.6 KB | software mixing replay |
| `Player_midi.code` | 5 | 0x936 lw ≈ 9.4 KB | MIDI output |

All four begin with the same byte sequence a few hundred bytes in, consistent with a shared entry
stub and a common per-tick core, differing in the output stage. That is the hypothesis Phase 2
tests; it is **not yet proven**.

## Conclusion

Disassemble the ~40 KB of replay code. Respecify the editor. Recorded in `PLAN.md`.

## Not yet done

- The stub at `OctaMED+0x2C` has not been executed or symbolically traced; "PowerPacker" is inferred
  from the bundled library, not confirmed from the stub.
- Hunk types beyond the first `HUNK_CODE` of each overlay have not been enumerated. Phase 2 needs
  the `HUNK_RELOC32` tables to resolve absolute references before the disassembly is readable.
