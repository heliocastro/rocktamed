<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# Summary

[Introduction](introduction.md)

# User guide

- [Getting started](guide/start.md)
- [Making music](guide/making-music.md)
- [Instruments](guide/instruments.md)
- [Playing and rendering](guide/playing-and-rendering.md)

# Specifications

- [MMD module format](spec/mmd-format.md)
- [Replay command set](spec/replay-commands.md)
- [RMED song format](spec/rmed-format.md)

# Reverse engineering log

- [01 — Recon of the distribution](re/01-recon.md)
- [02 — Establishing the MMD layout](re/02-mmd-format.md)
- [03 — Hunk and relocation layout](re/03-hunk-layout.md)
- [04 — Disassembling the replay overlays](re/04-disassembly.md)
- [05 — The per-line command handlers](re/05-row-commands.md)
- [06 — The per-tick command handlers](re/06-tick-commands.md)
- [07 — Note triggering and Paula](re/07-note-trigger.md)
- [08 — The note-on](re/08-note-on.md)
- [09 — Diffing the four players](re/09-player-diff.md)
- [10 — The synthetic instrument interpreter](re/10-synth.md)
- [11 — The period tables](re/11-period-tables.md)
- [12 — Player_mix's own commands](re/12-player-mix.md)
- [13 — The track pointer table](re/13-track-table.md)
- [14 — Inside the mixing loop](re/14-mixing-loop.md)
- [15 — Echo, and what 0x2F controls](re/15-echo.md)
- [16 — What the players do not do](re/16-write-only.md)
- [17 — The MIDI command set](re/17-midi-commands.md)
- [18 — The MIDI pass](re/18-midi-pass.md)
- [19 — The tempo constants](re/19-tempo-constants.md)
- [20 — Revalidating the format](re/20-format-revalidation.md)
- [21 — The last unread branches](re/21-remaining-branches.md)
- [22 — Running the original under emulation](re/22-emulation.md)
- [23 — Timing, measured against the original](re/23-timing.md)
- [24 — `Player_midi`'s note-on](re/24-midi-note-on.md)
- [25 — The original's MIDI, byte for byte](re/25-midi-capture.md)
- [26 — Twenty-five modules against the original](re/26-batch.md)
- [27 — The mixer's gain](re/27-mixer-gain.md)
- [28 — Commands `31`–`3F` and `10` on a MIDI track](re/28-midi-cmd3x.md)
- [29 — Verified against the original](re/29-original-verification.md)
- [30 — Track info and effect groups](re/30-effect-groups.md)

# Project

- [Plan](dev/plan.md)
- [The editor](dev/editor.md)
- [Rocktamed Live — the pad player](dev/live.md)
- [The design of RMED](dev/rmed-design.md)
- [Dependencies](dev/dependencies.md)
- [Conventions](dev/conventions.md)
