<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# 24 — `Player_midi`'s note-on, and what goes on the wire

**Subject:** `Player_midi.code`, hunk 0: the shared note trigger from `0x026A`, the MIDI note-on at
`0x0532`, the per-track release at `0x01EA`, and the initialisation that fills the preset table.
**Tool:** `tools/disasm.py`.
**Goal:** the branch [18](18-midi-pass.md) left as "not yet done" — enough to emit the same bytes.

## Release first, whatever comes next

Every note, MIDI or not, goes through the same trigger, and before it asks what kind of instrument
it has, it lets go of any MIDI note the track is holding:

```
028C  d22c02fe    add.b   $2fe(a4), d1     ; + the song's play transpose
0290  d22b0007    add.b   $7(a3), d1       ; + the instrument's transpose
...
02CC  5301        subq.b  #$1, d1          ; MED notes are 1-based
02CE  162d0004    move.b  $4(a5), d3       ; the MIDI note this track holds
02D2  6720        beq.b   $2f4             ;   none
02D4  422d0004    clr.b   $4(a5)
02D8  41ee0150    lea.l   $150(a6), a0
02DC  4210        clr.b   (a0)             ; velocity 0
02DE  1103        move.b  d3, -(a0)        ; that note
02E0  6b12        bmi.b   $2f4             ;   ... unless bit 7 says never release it
02E2  112d0003    move.b  $3(a5), -(a0)    ; on the channel it was played on
02E6  00100090    ori.b   #$90, (a0)
02EE  6100205a    bsr.w   $234a            ; three bytes, out now
02F4  4a2b0004    tst.b   $4(a3)           ; is the new instrument a MIDI one?
02F8  66000238    bne.w   $532
```

Three things follow directly:

- **A release is a note-on with velocity zero.** There is no `0x8n` in the player. Both are legal
  MIDI and mean the same to a receiver, but a byte-exact comparison has to expect `9n kk 00`.
- **A Paula note after a MIDI one ends it.** The release runs before the instrument is looked at.
- **The MIDI key is the MED note plus both transposes, less one.** MED note 1 is key 0. Nothing
  checks the range.

## `0x0532` — the note-on

```
0532  142d0002    move.b  $2(a5), d2       ; channel volume, 0..64
0538  c4ed0070    mulu.w  $70(a5), d2      ; times the track's scale
053C  ee4a        lsr.w   #$7, d2
053E  5302        subq.b  #$1, d2          ; less one
0540  6a02        bpl.b   $544
0542  7400        moveq   #$0, d2          ; floored at zero
0546  1a2b0004    move.b  $4(a3), d5       ; the instrument's channel byte
054A  6a06        bpl.b   $552
054C  422d0004    clr.b   $4(a5)           ; bit 7: hold nothing, so release nothing
0552  1b410004    move.b  d1, $4(a5)       ; otherwise hold this key
0556  0205001f    andi.b  #$1f, d5
055A  5305        subq.b  #$1, d5          ; channel 1..16 becomes 0..15
055C  1b450003    move.b  d5, $3(a5)
```

`0x70(a5)` is written once per track at `0x1BD6`: the track's volume times the song's master volume,
shifted right by four. With everything at 64 that is 256, so full volume gives
`64 * 256 >> 7 = 128`, less one: **velocity 127**. The same scale drives the Paula volume at
`0x12FE`, with `>> 8` instead of `>> 7`, which is why a MIDI and a Paula instrument at the same
settings come out at the same loudness.

The channel byte carries two flags above the channel number: **bit 7 suppresses the release**, and
**bit 6** selects a different program-change encoding, below.

## The program, only when it changes

```
0562  102d0001    move.b  $1(a5), d0       ; this track's instrument
0568  43ee0c16    lea.l   $c16(a6), a1     ; the per-instrument preset table
056C  30310000    move.w  (a1, d0.w), d0
0570  6732        beq.b   $5a4             ; no preset: straight to the note
0572  43ee0356    lea.l   $356(a6), a1     ; the last program sent, per MIDI channel
057A  b051        cmp.w   (a1), d0
057C  6726        beq.b   $5a4             ; unchanged: do not send it again
057E  3280        move.w  d0, (a1)
0580  5340        subq.w  #$1, d0          ; presets are 1-based
058A  ...                                  ; C0|channel, program: two bytes, out now
```

`0xC16(a6)` resolves to `0x01000CD0` with this overlay's `a6` of `0x010000BA`
([03](03-hunk-layout.md)), and the initialisation at `0x1D1E` fills it with each instrument's
`midi_preset` byte from the song header, one word per slot. Command `0x1C` overwrites the current
instrument's entry (`0x0E0C`, for arguments up to `0x80`). The table being per instrument and the
"last sent" being per channel is what makes a program go out once per change rather than once per
note.

With bit 6 of the channel byte set and a program of 100 or more, `0x05C2` sends three bytes
instead: `C0|channel`, `0x63` plus the number of hundreds, and the remainder — a convention for
devices that number their banks in hundreds.

## The note itself is queued, not sent

```
05A0  4a02        tst.b   d2
05A2  6718        beq.b   $5bc             ; velocity 0: send nothing ...
05A4  41ee0158    lea.l   $158(a6), a0     ; ... otherwise append to a queue
05AC  00050090    ori.b   #$90, d5
05B0  10c5        move.b  d5, (a0)+
05B2  10c1        move.b  d1, (a0)+
05B4  1082        move.b  d2, (a0)
05B8  5651        addq.w  #$3, (a1)
05BC  50ed0004    st.b    $4(a5)           ; velocity 0 marks the track held-but-unreleasable
```

The release and the program change go straight to the transmit routine; the note-on goes into a
queue at `0x158(a6)` that is flushed later in the same tick. So on the wire, a program change
always precedes the note it belongs to, and every release for a tick precedes every note-on.

## At the end

`0x0254` runs the per-track release at `0x01EA` over all 64 tracks when the song stops, and command
`0FFF` runs it for one. It sends the same `9n kk 00`, and skips a track whose held note has bit 7
set.

## In the implementation

`src/midi.rs` defines the sink and the running-status wire encoding from
[18](18-midi-pass.md); `Player::render_midi` hands it each message with its output frame. What is
not carried over yet:

- The long presets and the release-suppress flag that `InstrExt` can hold (`0x1CC4`, `0x1CAA`):
  the parser does not read `InstrExt` at all.
- The queue's exact flush point within a tick. The order it produces — releases and programs
  before note-ons — is kept; the frame is the tick's.
- Whether a `0C` on the same line as a note lands before the velocity is computed. The player loads
  the instrument's default volume, as the Paula path does. The capture settles it.
