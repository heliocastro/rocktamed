# SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
#
# SPDX-License-Identifier: GPL-3.0-or-later

"""Read an AmigaOS loadseg() hunk executable: hunk table, contents, relocations.

    uv run tools/hunk.py Player_std.code [--relocs]
    uv run tools/hunk.py --selfcheck ../Soundstudio

Big-endian throughout; every size in the file is a longword count. Only the block
types the four OctaMED replay overlays actually contain are decoded, and anything
else raises rather than being skipped over.
"""

import struct
import sys
from dataclasses import dataclass, field

HUNK_CODE, HUNK_DATA, HUNK_BSS = 0x3E9, 0x3EA, 0x3EB
HUNK_RELOC32, HUNK_END, HUNK_HEADER = 0x3EC, 0x3F2, 0x3F3

NAMES = {
    0x3E7: "HUNK_UNIT",
    0x3E8: "HUNK_NAME",
    HUNK_CODE: "HUNK_CODE",
    HUNK_DATA: "HUNK_DATA",
    HUNK_BSS: "HUNK_BSS",
    HUNK_RELOC32: "HUNK_RELOC32",
    0x3ED: "HUNK_RELOC16",
    0x3EE: "HUNK_RELOC8",
    0x3EF: "HUNK_EXT",
    0x3F0: "HUNK_SYMBOL",
    0x3F1: "HUNK_DEBUG",
    HUNK_END: "HUNK_END",
    HUNK_HEADER: "HUNK_HEADER",
    0x3FC: "HUNK_RELOC32SHORT",
}
# The top two bits of a size entry (and of a block type) are memory attributes.
MEMF = {0: "any", 1: "chip", 2: "fast"}


@dataclass
class Hunk:
    """One loaded segment: its declared size, its contents, its relocations."""

    index: int
    size: int  # bytes, from the header size table
    memf: int
    kind: int = 0
    data: bytes = b""  # empty for HUNK_BSS
    relocs: dict[int, list[int]] = field(default_factory=dict)  # target hunk -> offsets

    @property
    def kind_name(self) -> str:
        return NAMES.get(self.kind, f"0x{self.kind:X}")

    @property
    def reloc_count(self) -> int:
        return sum(len(v) for v in self.relocs.values())


class Reader:
    def __init__(self, buf: bytes):
        self.buf, self.pos = buf, 0

    def u32(self) -> int:
        (v,) = struct.unpack_from(">I", self.buf, self.pos)
        self.pos += 4
        return v

    def bytes(self, n: int) -> bytes:
        b = self.buf[self.pos : self.pos + n]
        self.pos += n
        return b

    def strings(self) -> list[str]:
        """Longword-counted string list, terminated by a zero length."""
        out = []
        while n := self.u32():
            out.append(self.bytes(n * 4).rstrip(b"\0").decode("latin-1"))
        return out


def parse(buf: bytes) -> list[Hunk]:
    r = Reader(buf)
    if (magic := r.u32()) != HUNK_HEADER:
        raise ValueError(f"not a loadseg executable: first longword 0x{magic:08X}")
    r.strings()  # resident library names; empty in every file seen so far
    table_size, first, last = r.u32(), r.u32(), r.u32()
    if (first, last) != (0, table_size - 1):
        raise ValueError(
            f"unexpected hunk range {first}..{last} for table size {table_size}"
        )

    sizes = [r.u32() for _ in range(last - first + 1)]
    hunks = [Hunk(i, (s & 0x3FFFFFFF) * 4, s >> 30) for i, s in enumerate(sizes)]

    index = 0
    while r.pos < len(buf):
        block = r.u32() & 0x3FFFFFFF
        hunk = hunks[index]
        if block in (HUNK_CODE, HUNK_DATA):
            hunk.kind, hunk.data = block, r.bytes(r.u32() * 4)
        elif block == HUNK_BSS:
            hunk.kind = block
            r.u32()  # size again, already known from the header table
        elif block == HUNK_RELOC32:
            while count := r.u32():
                target = r.u32()
                hunk.relocs.setdefault(target, []).extend(r.u32() for _ in range(count))
        elif block == HUNK_END:
            index += 1
        else:
            raise ValueError(
                f"unhandled block {NAMES.get(block, hex(block))} at {r.pos - 4}"
            )
    return hunks


def relocate(hunk: Hunk, bases: list[int]) -> bytes:
    """Apply hunk.relocs to a copy of hunk.data, given a load address per hunk."""
    out = bytearray(hunk.data)
    for target, offsets in hunk.relocs.items():
        for off in offsets:
            (v,) = struct.unpack_from(">I", out, off)
            struct.pack_into(">I", out, off, (v + bases[target]) & 0xFFFFFFFF)
    return bytes(out)


def report(path: str, show_relocs: bool) -> None:
    with open(path, "rb") as f:
        hunks = parse(f.read())
    print(f"{path}: {len(hunks)} hunks")
    for h in hunks:
        targets = f" -> hunks {sorted(h.relocs)}" if h.relocs else ""
        print(
            f"  {h.index}  {h.kind_name:<12} {h.size:>7} bytes  "
            f"memf={MEMF[h.memf]:<4} relocs={h.reloc_count}{targets}"
        )
        if show_relocs:
            for target, offsets in sorted(h.relocs.items()):
                offs = " ".join(f"{o:04X}" for o in sorted(offsets))
                print(f"       -> hunk {target}: {offs}")


def selfcheck(distdir: str) -> None:
    for name in ("Player_std", "Player_8", "Player_mix", "Player_midi"):
        path = f"{distdir}/{name}.code"
        with open(path, "rb") as f:
            hunks = parse(f.read())
        for h in hunks:
            assert h.kind in (HUNK_CODE, HUNK_DATA, HUNK_BSS), (
                path,
                h.index,
                h.kind_name,
            )
            # The header size table must agree with the block that follows it.
            expected = 0 if h.kind == HUNK_BSS else h.size
            assert len(h.data) == expected, (path, h.index, len(h.data), expected)
            for target, offsets in h.relocs.items():
                assert target < len(hunks), (path, h.index, target)
                assert all(o + 4 <= h.size for o in offsets), (path, h.index, target)
        assert hunks[0].kind == HUNK_CODE, path
        # Relocating against zero bases must leave the segment untouched.
        assert relocate(hunks[0], [0] * len(hunks)) == hunks[0].data, path
        total = sum(h.reloc_count for h in hunks)
        print(f"ok {path}: {len(hunks)} hunks, {total} relocs")


if __name__ == "__main__":
    args = sys.argv[1:]
    if args and args[0] == "--selfcheck":
        selfcheck(args[1])
    elif args:
        for path in [a for a in args if not a.startswith("-")]:
            report(path, "--relocs" in args)
    else:
        sys.exit(__doc__)
