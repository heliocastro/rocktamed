# /// script
# requires-python = ">=3.11"
# dependencies = ["capstone>=5.0"]
# ///
# SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
#
# SPDX-License-Identifier: GPL-3.0-or-later

"""Compare the command handlers of the four replay overlays, handler by handler.

    uv run tools/diffplayers.py ../Soundstudio            # per-command verdicts
    uv run tools/diffplayers.py ../Soundstudio --show 0C  # bodies of one command

Six log entries describe Player_std alone. Before any of it becomes normative, the
question is whether the other three players agree. This answers it mechanically:
walk each command's handler from its jump-table entry to its return, normalise the
addresses that are only different because the code sits elsewhere, and compare.

Branch targets and pc-relative references become "@" -- they encode position, not
behaviour. Everything else is kept verbatim, including a4/a6 offsets, because those
are the players' own state layouts and a difference there is a real difference.
"""

import re
import sys
from pathlib import Path

import capstone

sys.path.insert(0, str(Path(__file__).parent))
from disasm import load

PLAYERS = ("Player_std", "Player_8", "Player_mix", "Player_midi")
# A channel's first sixteen bytes are all a voiceless track gets; see docs/src/re/13-track-table.md.
STUB_SIZE = 0x10
CHANNEL_OFFSET = re.compile(r"\$([0-9a-f]+)\(a5\)")
# "$1234", "$1234.l", "$1234(pc)", "$1234(pc, d0.w)" -- all position, not behaviour.
# A whole operand that is an address: "$1234", "$1234.l", "$1234(pc, d0.w)".
# Deliberately not "$2ff(a4)" -- a register offset is state layout, and it is compared.
POSITION = re.compile(r"\$[0-9a-f]+(?:\.[wl]|\(pc(?:, d\d\.w)?\))?(?=,|$)")
# Each player puts its globals at its own offsets from a6; same code, different block.
GLOBAL = re.compile(r"\$[0-9a-f]+\(a6\)")
STOP = ("rts", "rte", "rtr", "rtd", "bra", "jmp")


def body(insns, start, limit=64):
    """Normalised text of the handler at `start`, to its first unconditional exit."""
    out, addr = [], start
    while addr in insns and len(out) < limit:
        insn = insns[addr]
        text = f"{insn.mnemonic} {insn.op_str}".strip()
        # A jump operand is a position; "btst" also starts with a b and is not one.
        if capstone.CS_GRP_JUMP in insn.groups or "(pc" in text:
            text = POSITION.sub("@", text)
        out.append(text)
        if insn.mnemonic.split(".")[0] in STOP:
            break
        addr += insn.size
    return out


def blind(text):
    """The same body with every a6 global offset erased."""
    return None if text is None else [GLOBAL.sub("(a6)", line) for line in text]


def handlers(path):
    """{(pass, command): normalised handler body} for both wide switches.

    The two wide switches are told apart by content, not by address or width: only
    the per-line pass implements 0x0B, the position jump.
    """
    _, _, (insns, _, _, tables) = load(path, [])
    found, seen = {}, set()
    for _, _, targets in sorted(tables.values()):
        if len(targets) < 32:
            continue  # the 16-entry sub-command switches are a separate question
        default = max(set(targets), key=targets.count)
        live = {c: t for c, t in enumerate(targets) if t != default}
        # Player_midi has a third wide switch; it is not one of these two and is
        # not silently merged into either.
        which = "line" if 0x0B in live else "tick" if "tick" not in seen else "other"
        seen.add(which)
        for command, target in live.items():
            found[which, command] = body(insns, target)
    return found


def main(distdir, show):
    tables = {name: handlers(f"{distdir}/{name}.code") for name in PLAYERS}
    reference = tables["Player_std"]

    print(
        f"{'pass cmd':<10}"
        + "".join(f"{n.removeprefix('Player_'):<8}" for n in PLAYERS)
    )
    for key in sorted(set().union(*(t for t in tables.values()))):
        which, command = key
        row = f"{which} 0x{command:02X} "
        for name in PLAYERS:
            got = tables[name].get(key)
            if got is None:
                verdict = "absent"
            elif name == "Player_std":
                verdict = "--"
            elif got == reference.get(key):
                verdict = "same"
            elif blind(got) == blind(reference.get(key)):
                verdict = "layout"  # identical but for where a6 globals live
            else:
                verdict = "DIFFERS"
            row += f"{verdict:<8}"
        print(row)

    if show is not None:
        command = int(show, 16)
        for which in ("line", "tick", "other"):
            for name in PLAYERS:
                text = tables[name].get((which, command))
                if text:
                    print(f"\n--- {name} {which} 0x{command:02X}")
                    print("\n".join(f"    {line}" for line in text))


def selfcheck(distdir):
    tables = {name: handlers(f"{distdir}/{name}.code") for name in PLAYERS}
    for name, found in tables.items():
        assert found, f"{name}: no handlers recovered at all"
        # Every player must implement the commands that move the song along.
        for command in (0x0B, 0x09, 0x1D):
            assert ("line", command) in found, (
                f"{name}: no per-line handler for 0x{command:02X}"
            )
        print(f"ok {name}: {len(found)} commands with a handler")

    # Player_midi is Player_std plus a MIDI output stage: every command they share is
    # identical once a6 offsets are allowed to move, except the tick 0x10 that only
    # Player_midi implements.
    std, midi = tables["Player_std"], tables["Player_midi"]
    shared = set(std) & set(midi)
    for key in shared:
        if key == ("tick", 0x10):
            continue
        assert blind(std[key]) == blind(midi[key]), f"Player_midi diverges at {key}"
    print(f"ok Player_midi matches Player_std on {len(shared) - 1} shared commands")

    # In the players that can be handed more tracks than they have voices, a *per-line* handler
    # reaching past offset 0x10 of a channel checks the track first: Player_std against a literal
    # 4, Player_mix against its configured voice count. Player_8 never checks -- every track it
    # takes has a voice -- and the per-tick pass does not check either, which is an open
    # contradiction; see docs/src/re/13-track-table.md.
    for name in ("Player_std", "Player_mix"):
        deep_handlers = 0
        for (which, command), lines in sorted(tables[name].items()):
            if which != "line":
                continue
            deep = [
                int(m, 16)
                for line in lines
                for m in CHANNEL_OFFSET.findall(line)
                if int(m, 16) >= STUB_SIZE
            ]
            if not deep:
                continue
            deep_handlers += 1
            guarded = any("d7" in line and line.startswith("cmp") for line in lines)
            assert guarded, (
                f"{name} line 0x{command:02X} touches {[hex(o) for o in deep]} "
                f"without checking the track against the voice count"
            )
        assert deep_handlers >= 2, (
            f"{name}: expected at least two deep handlers, found {deep_handlers}"
        )
    print("ok every handler reaching past a channel stub checks the track first")

    # 0x3B(a5) and 0x39(a5) are reload values for the two synthetic-instrument wait counters, and
    # no shipped player ever reads them back: they only ever appear as the destination of a move.
    # See docs/src/re/16-write-only.md.
    for name in PLAYERS:
        _, _, (insns, _, _, _) = load(f"{distdir}/{name}.code", [])
        reads = []
        for insn in insns.values():
            text = f"{insn.mnemonic} {insn.op_str}"
            for field in ("$3b(a5)", "$39(a5)"):
                if field in text and not text.endswith(field):
                    reads.append(f"{insn.address:04X}: {text}")
        assert not reads, f"{name} reads a wait reload: {reads}"
    print("ok no player reads back either wait reload")


if __name__ == "__main__":
    args = sys.argv[1:]
    if not args:
        sys.exit(__doc__)
    if args[0] == "--selfcheck":
        selfcheck(args[1])
    else:
        main(args[0], args[args.index("--show") + 1] if "--show" in args else None)
