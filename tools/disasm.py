# /// script
# requires-python = ">=3.11"
# dependencies = ["capstone>=5.0"]
# ///
# SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
#
# SPDX-License-Identifier: GPL-3.0-or-later

"""Recursive-descent m68k disassembly of an AmigaOS hunk executable.

    uv run tools/disasm.py ../Soundstudio/Player_mix.code           # listing
    uv run tools/disasm.py ../Soundstudio/Player_mix.code --stats   # coverage only
    uv run tools/disasm.py ../Soundstudio/Player_mix.code --tables  # switch tables
    uv run tools/disasm.py ../Soundstudio/Player_std.code --from 0x1aa6
    uv run tools/disasm.py --selfcheck ../Soundstudio

A linear sweep is wrong here: the code hunks have pointer tables embedded in them
(see docs/src/re/03-hunk-layout.md), and one table desynchronises every instruction
after it. So this follows control flow instead, seeded from the entry point and from
every relocated code pointer, and reports what it could not reach.

Hunk 0 is based at 0, so a printed address is also a file offset into the code hunk.
Other hunks are based at `index << 24` purely so a relocated longword says which
hunk it points into.
"""

import re
import sys
from pathlib import Path

import capstone

sys.path.insert(0, str(Path(__file__).parent))
from hunk import HUNK_CODE, parse, relocate

BASE_SHIFT = 24  # hunk i is based at i << 24; hunk 0 therefore at 0
# capstone prints a pc-relative target already resolved, as "$1234(pc)".
# capstone resolves a pc-relative target and prints it as "$1234(pc)".
TARGET = re.compile(r"\$([0-9a-f]+)(?:\.[wl])?(?:\(pc\))?$")
# The two halves of the switch idiom below.
PC_JUMP = re.compile(r"^\$([0-9a-f]+)\(pc, (d\d)\.w\)$")
PC_FETCH = re.compile(r"^\$([0-9a-f]+)\(pc, (d\d)\.w\), (d\d)$")

STOP = ("rts", "rte", "rtr", "rtd")
CALL = ("bsr", "jsr")
TAIL = ("bra", "jmp")


def branch_target(insn):
    """Absolute target of a jump, or None when it is register/table driven."""
    if m := TARGET.match(insn.op_str.split(", ")[-1]):
        return int(m.group(1), 16)
    return None


def jump_table(code, prev, insn):
    """Decode the m68k switch idiom, which spans two instructions:

        add.b   d0, d0                  ; index * 2
        move.w  $b0a(pc, d0.w), d0      ; fetch a word from the table at T
        jmp     $b0a(pc, d0.w)          ; branch to J + that word

    T and J are unrelated bases and are often different. The table ends where its
    own targets begin: at J when J lies above T, otherwise at the lowest forward
    target reached so far. Returns (table base, jump base, targets) or None.
    """
    jump = PC_JUMP.match(insn.op_str)
    if not (jump and prev is not None and prev.mnemonic == "move.w"):
        return None
    fetch = PC_FETCH.match(prev.op_str)
    if not (fetch and fetch.group(2) == fetch.group(3) == jump.group(2)):
        return None

    table, base = int(fetch.group(1), 16), int(jump.group(1), 16)
    limit, targets, i = (base if base > table else len(code)), [], 0
    while table + 2 * i + 2 <= limit:
        # Entries are signed: a table can point backwards, above itself in the file.
        target = base + int.from_bytes(
            code[table + 2 * i : table + 2 * i + 2], "big", signed=True
        )
        if not 0 <= target < len(code):
            break
        if base == table and target > table:
            limit = min(limit, target)
        targets.append(target)
        i += 1
    return table, base, targets


def code_pointers(hunks):
    """Every relocated longword in any hunk that points into the code hunk."""
    out = set()
    for h in hunks:
        data = relocate(h, [i << BASE_SHIFT for i in range(len(hunks))])
        for off in h.relocs.get(0, []):
            out.add(int.from_bytes(data[off : off + 4], "big"))
    return out


def trace(code, seeds):
    """Decode from every seed, following control flow. Returns insns and labels."""
    md = capstone.Cs(
        capstone.CS_ARCH_M68K, capstone.CS_MODE_BIG_ENDIAN | capstone.CS_MODE_M68K_000
    )
    md.detail = True

    insns, labels, bad, tables = {}, set(), set(), {}
    work = sorted(seeds)
    while work:
        addr, prev = work.pop(), None
        while 0 <= addr < len(code) and addr not in insns:
            decoded = next(md.disasm(code[addr : addr + 16], addr, count=1), None)
            if decoded is None or decoded.id == 0:
                bad.add(addr)  # capstone emits a synthetic 'data' instruction here
                break
            insns[addr] = decoded
            mnem = decoded.mnemonic.split(".")[0]
            if mnem in STOP:
                break
            target = (
                branch_target(decoded)
                if capstone.CS_GRP_JUMP in decoded.groups
                else None
            )
            if target is not None and target < len(code):
                labels.add(target)
                work.append(target)
            if (found := jump_table(code, prev, decoded)) is not None:
                tables[decoded.address] = found
                labels.update(found[2])
                work.extend(found[2])
            if mnem in TAIL:
                break  # no fall-through past an unconditional transfer
            prev, addr = decoded, addr + decoded.size
    return insns, labels, bad, tables


def load(path, extra_seeds):
    hunks = parse(Path(path).read_bytes())
    if hunks[0].kind != HUNK_CODE:
        raise SystemExit(f"{path}: hunk 0 is {hunks[0].kind_name}, expected HUNK_CODE")
    code = relocate(hunks[0], [i << BASE_SHIFT for i in range(len(hunks))])
    seeds = {0} | {p for p in code_pointers(hunks) if p < len(code)} | set(extra_seeds)
    return hunks, code, trace(code, seeds)


def listing(code, insns, labels):
    covered = 0
    for addr in sorted(insns):
        insn = insns[addr]
        covered += insn.size
        if addr in labels:
            print(f"\nL_{addr:04X}:")
        raw = code[addr : addr + insn.size].hex()
        print(f"  {addr:04X}  {raw:<20} {insn.mnemonic:<10} {insn.op_str}")
    return covered


def selfcheck(distdir):
    """Guard the two things that silently rot: coverage, and table recovery."""
    for name, floor in (
        ("Player_std", 90),
        ("Player_8", 90),
        ("Player_mix", 90),
        ("Player_midi", 90),
    ):
        path = f"{distdir}/{name}.code"
        _, code, (insns, _, _, tables) = load(path, [])
        covered = 100 * sum(i.size for i in insns.values()) / len(code)
        assert covered >= floor, (
            f"{path}: coverage fell to {covered:.1f}%, floor is {floor}%"
        )
        assert insns[0].mnemonic == "jmp", (
            f"{path}: entry is {insns[0].mnemonic}, expected jmp"
        )
        # Every player dispatches effect commands through at least one wide switch.
        wide = [t for t in tables.values() if len(t[2]) >= 32]
        assert len(wide) >= 2, (
            f"{path}: found {len(wide)} wide jump tables, expected at least 2"
        )
        print(f"ok {path}: {covered:.1f}% covered, {len(tables)} jump tables")


def main(argv):
    path = next(a for a in argv if not a.startswith("-"))
    extra = (
        [int(a, 0) for a in argv[argv.index("--from") + 1 :][:1]]
        if "--from" in argv
        else []
    )
    _, code, (insns, labels, bad, tables) = load(path, extra)

    covered = 0
    if "--stats" in argv:
        covered = sum(i.size for i in insns.values())
    else:
        covered = listing(code, insns, labels)

    print(
        f"\n{path}: hunk 0 = {len(code)} bytes, "
        f"{len(insns)} instructions covering {covered} bytes "
        f"({100 * covered / len(code):.1f}%), {len(labels)} labels, "
        f"{len(bad)} undecodable addresses",
        file=sys.stderr,
    )
    for at, (table, base, targets) in sorted(tables.items()):
        # The target most entries share is the switch's default arm.
        default = max(set(targets), key=targets.count) if targets else None
        used = [i for i, t in enumerate(targets) if t != default]
        print(
            f"  jump table at {at:04X}: {len(targets)} entries at {table:04X}, "
            f"relative to {base:04X}, default {default:04X}, "
            f"{len(used)} non-default: " + " ".join(f"{i:02X}" for i in used),
            file=sys.stderr,
        )
        if "--tables" in argv:
            for i, t in enumerate(targets):
                mark = "  (default)" if t == default else ""
                print(f"      {i:02X} -> {t:04X}{mark}", file=sys.stderr)
    if bad:
        print(
            "  undecodable: " + " ".join(f"{a:04X}" for a in sorted(bad)),
            file=sys.stderr,
        )


if __name__ == "__main__":
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    if sys.argv[1] == "--selfcheck":
        selfcheck(sys.argv[2])
    else:
        main(sys.argv[1:])
