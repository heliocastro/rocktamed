<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# 26 — Twenty-five modules against the original

`emu/batch.sh` records the original playing every 27th module of the corpus in name order — the
same 25 on every rerun — renders each here with `--loop`, and compares the two. About a minute a
module, unattended.

```
emu/batch.sh --dist /path/to/Soundstudio --count 25 --out results/
```

**The scores below are superseded** by [29](29-original-verification.md), where the same 25 modules
are compared by waveform.

## What it can say

Not that a module is right. Envelope correlation is a weak instrument on repetitive music
([23](23-timing.md)), and the scores here run from 0.08 to 0.71 without that meaning much on its
own. What the batch is for is the gross failure: a song that stops, falls silent, loops in the wrong
place, or comes out at a level far from the original's.

**None of the 25 stops or goes silent.** Every one plays for the whole recording on both sides.
The first run flagged two, `'22'22'22'` and `Mad Frenchman`, and both were quiet seconds in the
music — the original went nearly as quiet in the same place. `compare` now wants three seconds of
silence before it says so.

## What it did find: loudness

All 25 are mix-mode modules, and the level of ours relative to the original is not constant. It
runs from 0.25× to 2.66×, which is a factor of ten, and it follows two song-header fields this player
ignores:

| Module | Channels | `voladj` | Original ÷ ours |
| --- | ---: | ---: | ---: |
| Save Me | 16 | 80 | 0.25 |
| Day Of Legend | 20 | 296 | 0.30 |
| Concept Of M | 23 | 400 | 0.55 |
| Dreamers | 6 | 100 | 1.13 |
| Out Of Time | 4 | 100 | 1.72 |
| Highway Of Doubts | 7 | 800 | 2.19 |

A least-squares fit over the lot gives roughly `voladj^0.46 × channels^−0.91`: the original divides
by the number of channels it mixes and scales by the mixer's volume adjust, and this player does
neither — it sums every channel against one fixed headroom. The fit only explains about half the
variance (R² 0.46), because how many voices sound at once also varies from song to song, so it is
not a formula to implement. It is the evidence that the mixer's gain is worth reading out of
`Player_mix` properly, which [14](14-mixing-loop.md) set aside as not worth it until something
showed it mattered. This shows it does.

## The results

```
module                          corr   original ÷ ours
Aliens                          0.170  2.66
Back Into Time                  0.107  1.19
Calculated Risk [Asarhad Rmx]   0.482  0.67
Concept Of M                    0.406  0.55
Day Of Legend                   0.234  0.30
Dreamers                        0.484  1.13
Errrratttta                     0.331  0.73
Fokin Dead                      0.147  1.13
Go Insane [Speed Garage]        0.222  1.45
Highway Of Doubts               0.353  2.19
Inner Feelings                  0.294  1.06
Less Than Minimum               0.221  0.42
Mad Frenchman                   0.524  0.77
Mindless-Bom'in [B'nt Boy Mix]  0.524  1.37
New                             0.124  1.11
Out Of Time                     0.469  1.72
Race B                          0.557  0.74
Save Me                         0.075  0.25
Socks [Rock Your Soul Remix]    0.348  1.39
Sulphuric-Acid                  0.283  0.83
The Air                         0.707  0.90
Time                            0.292  1.08
Versailles Waltz                0.512  0.50
Whiter Than Snow                0.380  1.44
'22'22'22'                      0.565  0.63
```

These were rendered before the empty-slot fix in [25](25-midi-capture.md), which changes 42 corpus
modules. One of the 25 is among them — Sulphuric-Acid, with 37 notes on empty slots — and its
render with the fix is byte-for-byte the one above: none of those notes fall in the 45 seconds
compared. The numbers stand as they are.
