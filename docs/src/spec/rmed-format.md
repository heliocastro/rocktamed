<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# RMED song format

**Status:** draft of version 1.0. Rocktamed reads, writes and plays it. Until version 1.0 is released any part of it may change. The reasons behind it are in [The design of RMED](../dev/rmed-design.md).

RMED is Rocktamed's own song format. It holds everything a [MMD module](mmd-format.md) holds that
affects how the song plays, and what MMD has no place for: track colours, SoundFont instruments,
plugin instruments with their state, MIDI 2.0 devices and performance data, and a recorded take. It is not readable by
OctaMED, and is not meant to be.

A file's name ends in `.rmed`. A reader MUST recognise the format by its signature (§2), not by the
name.

## 1. Conventions

1.1. The words MUST, MUST NOT, SHOULD, SHOULD NOT and MAY are used as in RFC 2119.

1.2. All integers are **little-endian**, unlike MMD's. Types: `u8`, `i8`, `u16`, `i16`, `u32`, `i32`,
`u64`. Signed integers are two's complement.

1.3. `bool` is a `u8`: 0 is false, 1 is true. A reader MUST treat any other value as true.

1.4. `text` is UTF-8, without a byte order mark and without a terminating NUL. Its length is the
length of the field that holds it.

1.5. `id` is a `u32` naming a chunk (§3). 0 names none.

1.6. A **malformed** file is one that breaks a MUST of this document. A reader MUST NOT crash, hang, or
read outside its buffers on one. It MUST either refuse the file or report which part it left out.

## 2. File

A file is a header followed by chunks, with nothing between them.

| Offset | Type | Name | Meaning |
|---|---|---|---|
| 0 | `u8[8]` | `signature` | `89 52 4D 45 44 0D 0A 1A`: `0x89`, `RMED`, CR, LF, `0x1A` |
| 8 | `u16` | `major` | 1 |
| 10 | `u16` | `minor` | 0 |
| 12 | `u32` | `crc` | CRC-32 (§3.5) of bytes 0–11 |

2.1. A reader MUST refuse a file whose `major` is not one it knows, and SHOULD say which version the
file needs. It MUST NOT refuse a file for its `minor`.

2.2. The last chunk MUST be `END ` (§5.10). A file without one is truncated, and a reader MUST say so.
It MAY offer what it could read. A reader MUST ignore anything after `END `.

## 3. Chunks

3.1. A chunk is a 32-byte header followed by `stored` bytes.

| Offset | Type | Name | Meaning |
|---|---|---|---|
| 0 | `u8[4]` | `type` | Four ASCII characters |
| 4 | `u32` | `id` | Tells chunks of one type apart. 0 for a type that occurs once |
| 8 | `u8` | `flags` | Bit 0 *required*, bit 1 *copyable* (§3.4). The others are 0 |
| 9 | `u8` | `codec` | How the bytes are compressed (§4.1) |
| 10 | `u8` | `filter` | What was done to them first (§4.2) |
| 11 | `u8` | — | 0 |
| 12 | `u32` | `crc` | §3.5 |
| 16 | `u64` | `stored` | Bytes that follow in the file |
| 24 | `u64` | `size` | Bytes of **content**, after decompression and unfiltering |

3.2. No two chunks may have the same `type` and `id`.

3.3. A reader MUST accept chunks in any order. A writer SHOULD write them in the order of §5, with
every `DATA` chunk last before `END `, so that a song's settings can be read without its samples.

3.4. A reader that meets a type it does not know, or a chunk with an unknown `codec`, `filter` or flag
bit:

- MUST refuse the file when the chunk is *required*, and SHOULD name the chunk;
- MUST otherwise skip it, and carry on.

A writer that saves over a file it has read SHOULD keep chunks it did not know when they are
*copyable*, byte for byte, and MUST drop the ones that are not. *Copyable* means that the chunk is
still right whatever else in the song has changed.

3.5. `crc` is the CRC-32 of ISO 3309, as PNG and zlib use it (polynomial `0xEDB88320` reflected,
initial value and final exclusive-or `0xFFFFFFFF`). It is taken over the 32 bytes of the chunk header
with `crc` itself as 0, followed by the chunk's content. A reader MUST check it. A chunk that fails
is damaged. A damaged `DATA` chunk is treated as one the file does not have (§5.10). Any other makes the
file malformed if it is *required*, and is skipped and reported if it is not.

3.6. A type whose first character is a lowercase letter is private to the program that wrote it. A
private chunk MUST NOT be *required*. All other types are reserved for this document.

## 4. Content

### 4.1 Codecs

| `codec` | Meaning |
|---|---|
| 0 | Stored: `stored` and `size` are equal |
| 1 | Deflate, RFC 1951, with no zlib or gzip wrapper |

4.1.1. A reader MUST know both. It MUST stop decompressing as soon as the output would pass `size`, and
MUST treat output of any other length than `size` as damage. It MUST NOT allocate `size` bytes merely
because the header asks for them (§7.1).

4.1.2. A writer MUST store a chunk that compressing does not make smaller.

### 4.2 Filters

A filter rearranges the content, without loss, into bytes that compress better. A writer filters and
then compresses. A reader decompresses and then undoes the filter. All arithmetic wraps.

| `filter` | Name | Stored form |
|---|---|---|
| 0 | None | The content |
| 1 | Delta 8 | Each byte less the one before it; the first is unchanged |
| 2 | Delta 16 | The content as `u16`s, each less the one before it, the first unchanged; then the low byte of every result, then the high byte of every result. The last byte of an odd length comes after them, unchanged |

A reader MUST know all three. A filter never changes the length.

### 4.3 Field lists

4.3.1. The content of every chunk except `DATA` is a **field list**: fields one after another until
the content ends.

| Offset | Type | Name |
|---|---|---|
| 0 | `u16` | `tag` |
| 2 | `u32` | `length` |
| 6 | `u8[length]` | `value` |

4.3.2. Bits 0–14 of `tag` are the number the tables below give. Bit 15 is set by a writer on a field
a reader cannot do without. A reader that does not know a field MUST skip it if bit 15 is clear, and
MUST treat the whole chunk as one it does not know (§3.4) if it is set. No field of version 1.0 has
the bit set.

4.3.3. A field that is absent has the default the tables give, or is simply absent where they give
none. A writer MAY leave out a field that has its default. A chunk without a field marked **always**
is malformed.

4.3.4. A field marked *repeats* may occur any number of times, and the order of its occurrences counts.
Any other field that occurs twice makes the chunk malformed. Apart from that a reader MUST accept
fields in any order.

4.3.5. A value longer than its type is a later version's: a reader MUST use the part it knows and
ignore the rest. A value shorter than its type is malformed. `text`, `list` and array fields take
their size from `length`.

4.3.6. `list` is a field whose value is itself a field list, with tags of its own.

4.3.7. A number outside the range its table gives MUST be brought to the nearest end of the range, except
where the text says otherwise.

## 5. Chunk types

| Type | `id` | Required | Holds |
|---|---|---|---|
| [`INFO`](#51-info--about-the-song) | 0 | no, copyable | Title, annotation, origin |
| [`SONG`](#52-song--song-settings) | 0 | yes | Tempo, volume, mixer |
| [`TRAK`](#53-trak--tracks) | 0 | yes | Volume, pan, colour and name of each track |
| [`SEQS`](#54-seqs--play-order) | 0 | yes | Play sequences and sections |
| [`PATT`](#55-patt--a-block) | block number, plus 1 | yes | One block's notes |
| [`INST`](#56-inst--an-instrument) | slot, from 1 | yes | One instrument's settings |
| [`FONT`](#57-font--a-soundfont) | any but 0 | yes | Which SoundFont, and where it is |
| [`PLUG`](#58-plug--a-plugin-instance) | any but 0 | yes | A plugin instance and its state |
| [`MIDI`](#59-midi-and-take) | 0 | yes | Controller assignments and dumps |
| [`TAKE`](#59-midi-and-take) | 0 | no | An audio take |
| [`DATA`](#510-data-and-end) | any but 0 | yes | Bulk bytes for the others |
| [`END `](#510-data-and-end) | 0 | yes | The end |

`SONG`, `TRAK`, `SEQS`, at least one `PATT`, and `END ` MUST be present. The rest are there when the
song needs them.

How the song *plays* is the [Replay command set](replay-commands.md)'s matter. Where a field below is
an MMD one under a better name, the table says which, and it means what it means there.

### 5.1 `INFO` — about the song

Nothing here affects playback.

| Tag | Type | Name | Default |
|---|---|---|---|
| 1 | `text` | Title | |
| 2 | `text` | Annotation. Lines end with LF | |
| 3 | `text` | The program that wrote the file, with its version | |
| 4 | `text` | The format the song was imported from: `MMD0`–`MMD3`, `MED2`–`MED4` or `MOD` | |
| 5 | `u8[6]` | The imported song's `flags`, `flags2` and `flags3`, the last as a `u32`. A record only: a player MUST NOT read them | |
| 6 | `list` | Licence, below | none stated |

A licence:

| Tag | Type | Name |
|---|---|---|
| 1 | `text` | Identifier: one from the SPDX License List, such as `CC0-1.0`, `CC-BY-4.0` or `GPL-3.0-or-later`, or `Custom`. **Always** |
| 2 | `text` | The whole text of a `Custom` licence, and present only for one. Lines end with LF |
| 3 | `text` | Copyright: the year and who holds the rights, such as `2026 Name`. It is who to credit where the licence asks for it |

5.1.1. A writer MUST NOT put a new identifier in a song unless it is `Custom` or is on the version of the
SPDX list it knows, not marked there as deprecated, and spelled as there. It is one identifier: SPDX
expressions, with `AND`, `OR` or `WITH`, are not used.

5.1.2. A reader compares identifiers without regard to case. One it does not know may be from a later
list, or be a mistake: it MUST show it as it is, say that it does not know it, and keep it.

5.1.3. The text of a `Custom` licence MUST be in the song, and MUST NOT be empty or only white space. It is
plain text: it has no control characters but LF and tab, and a reader MUST show it as it is, without
taking markup or links from it. If it is missing, the reader MUST say so.

5.1.4. A song without a licence states none, and a reader MUST NOT show it as free to use. A writer
MUST NOT choose a licence for the user.

5.1.5. The licence is the song's. It does not say that the samples, fonts or plugins in it may be given
away.

### 5.2 `SONG` — song settings

| Tag | Type | Name | Range | Default | In MMD |
|---|---|---|---|---|---|
| 1 | `u8` | Output: 0 hardware channels, 1 mixer. **Always** | 0–1 | | `flags2` bit 7 |
| 2 | `u16` | Tempo. **Always** | 0–65535 | | `deftempo` |
| 3 | `bool` | The tempo is in beats per minute. **Always** | | | `flags2` bit 5 |
| 4 | `u8` | Lines per beat | 1–32 | 4 | `flags2` bits 0–4, plus 1 |
| 5 | `u8` | Ticks per line | 1–255 | 6 | `tempo2` |
| 6 | `i8` | Transpose, in semitones | | 0 | `playtransp` |
| 7 | `u8` | Master volume | 0–64 | 64 | `mastervol` |
| 8 | `bool` | Audio filter on | | false | `flags` bit 0 |
| 9 | `bool` | Volume commands are hexadecimal | | false | `flags` bit 4 |
| 10 | `bool` | Slides skip the first tick | | false | `flags` bit 5 |
| 16 | `u16` | Voices the mixer divides its output between | | 4 | `channels` |
| 17 | `u16` | Mix level, in percent | | 100 | `voladj` |
| 18 | `bool` | Stereo | | true | `flags3` bit 0 |
| 19 | `bool` | Free panning | | true | `flags3` bit 1 |
| 20 | `u8` | Echo: 0 off, 1 normal, 2 cross | 0–2 | 0 | `mix_echotype` |
| 21 | `u8` | Echo depth, as a right shift | 1–6 | 2 | `mix_echodepth` |
| 22 | `u16` | Echo length, in milliseconds | | 150 | `mix_echolen` |
| 23 | `i8` | Stereo separation | −4–4 | 0 | `mix_stereosep` |

5.2.1. Tags 16–23 apply only when the output is the mixer. A writer SHOULD keep them otherwise.

5.2.2. An imported value outside its range is written as the player would have used it. An echo type
other than 1 and 2 is 0.

### 5.3 `TRAK` — tracks

| Tag | Type | Name | Range | Default |
|---|---|---|---|---|
| 1 | `u16` | Tracks in the song. **Always** | 1– | |
| 2 | `list`, *repeats* | A track that has anything but the defaults | | |

A track:

| Tag | Type | Name | Range | Default |
|---|---|---|---|---|
| 1 | `u16` | Number, from 0. **Always** | | |
| 2 | `u8` | Volume | 0–64 | 64 |
| 3 | `i8` | Pan, as MMD's `trackpans` | −16–16 | 0 |
| 4 | `u8[3]` | Colour: red, green, blue, in sRGB | | none |
| 5 | `text` | Name | 1–64 characters | none |

5.3.1. A track without a colour has the default, which is the program's own background, and MUST NOT be
written as that background's colour. A program that offers fewer colours SHOULD show the nearest, and
MUST keep the one in the file until the user picks another.

5.3.2. A name is one line: at most 64 Unicode code points, none of them a control character. A writer
MUST NOT write a longer one, nor one that is empty or only white space. A reader MUST cut a longer one
to 64, and treat an empty one as absent.

5.3.3. A track without a name is shown as `Track #` and its number, from 0 as in tag 1: the first is
`Track #0`. A writer MUST NOT write that text for a track the user has not named.

### 5.4 `SEQS` — play order

| Tag | Type | Name |
|---|---|---|
| 1 | `list`, *repeats* | A play sequence. The first is number 0 |
| 2 | `u16[]` | Sections: the numbers of the sequences to play, in order |

A play sequence:

| Tag | Type | Name |
|---|---|---|
| 1 | `text` | Name, 1–64 characters |
| 2 | `u16[]` | Block numbers, in order, from 0 |

5.4.1. The song plays the sequences the sections name, skipping a number that names none. If that gives
no block at all, it plays sequence 0.

5.4.2. A sequence's name follows §5.3.2. One without a name is shown as `Sequence #` and its number, the
first being `Sequence #0`, and a writer MUST NOT write that text for it.

### 5.5 `PATT` — a block

The chunk's `id` is the block's number plus 1. Block numbers MUST run from 0 without a gap.

| Tag | Type | Name | Range |
|---|---|---|---|
| 1 | `text` | Name | 1–64 characters |
| 2 | `u16` | Tracks. **Always** | 1– |
| 3 | `u32` | Lines, the real count. **Always** | 1– |
| 4 | `u8[tracks × lines × 4]` | Cells | |
| 5 | `u8[tracks × lines × 2]`, *repeats* | A command page past the first | |
| 6 | `u8[16][]` | MIDI 2.0 events, §5.5.4 | |

5.5.1. A cell is four bytes: note (0 for none), instrument slot (0 to keep the current one), command,
and command argument, as in [MMD §5.2](mmd-format.md#52-note-encoding). A page has only the last two.

5.5.2. Cells are stored by track, then by byte, then by line: every note of track 0, every instrument of
track 0, every command, every argument, then track 1. The byte *b* of the cell at `line` and `track`,
where a cell has *n* bytes, is at

```text
(track × n + b) × lines + line
```

5.5.3. An absent tag 4 is an empty block. A length other than the one given is malformed.

5.5.4. **MIDI 2.0 events** hold what a cell has no room for: a 16-bit velocity, a release, the bend of a
single note. They play on instruments of the MIDI and plugin kinds, and on a SoundFont played as a MIDI port (§5.6.3), and a player MUST pass over them on
any other. Each is 16 bytes:

| Offset | Type | Name | Meaning |
|---|---|---|---|
| 0 | `u32` | `line` | |
| 4 | `u16` | `track` | |
| 6 | `u16` | `position` | How far into the line, in 65536ths of it |
| 8 | `u32` | `word1` | The first word of a MIDI 2.0 Channel Voice packet |
| 12 | `u32` | `word2` | The second |

The words are those of a Universal MIDI Packet of message type 4 (M2-104-UM §7.4 and Appendix G), as
numbers: the message type is the top four bits of `word1`. The group, the channel, and the note number
of a message that has one, are written as 0. The player fills them in: the group and channel from the
instrument the track plays, the note from the last note the track started.

Events MUST be in order of line, then position, and then as they are to be sent. One at the start of a
line comes after the cell's own commands. These messages are allowed, by the opcode in bits 20–23 of
`word1`:

| Opcode | Message | Here |
|---|---|---|
| `0x0`, `0x1` | Registered and assignable per-note controller | |
| `0x2`, `0x3` | Registered and assignable controller | |
| `0x4`, `0x5` | The same, relative | |
| `0x6` | Per-note pitch bend | |
| `0x8` | Note off | Ends the track's note there, with this release velocity and attribute |
| `0x9` | Note on | Only at position 0 of a cell with a note. Starts no note: it gives the cell's note its velocity and attribute |
| `0xA` | Poly pressure | |
| `0xB` | Control change | |
| `0xD`, `0xE` | Channel pressure and pitch bend | |
| `0xF` | Per-note management | |

A player MUST ignore an event with any other opcode, with another message type, or outside the block.

A velocity given this way takes the place of the instrument's volume, and is scaled by the track's
volume and the master volume as that is. A cell without one has the velocity the
[Replay command set](replay-commands.md) gives it.

5.5.5. A block's name follows §5.3.2. One without a name is shown as `Block #` and its number, the first
being `Block #0`, and a writer MUST NOT write that text for it.

5.5.6. Two blocks MAY have the same name. A name is for display: whatever refers to a block MUST do so by
its number.

### 5.6 `INST` — an instrument

The chunk's `id` is the slot, from 1 to 255. A slot without a chunk is of kind 0 with every default. A
reader MAY have fewer slots, no fewer than 63, and MUST say which it left out.

| Tag | Type | Name | Range | Default |
|---|---|---|---|---|
| 1 | `text` | Name | | |
| 2 | `u8` | Kind, below. **Always** | | |
| 3 | `u8` | Volume | 0–64 | 64 |
| 4 | `i8` | Transpose, in semitones | | 0 |
| 5 | `i8` | Finetune | −8–7 | 0 |
| 6 | `u8` | Hold, in ticks; 0 for ever | | 0 |
| 7 | `u8` | Decay, in volume steps a tick | | 0 |

| Kind | Instrument | Uses |
|---|---|---|
| 0 | None: nothing plays, but the slot may have a name, and a line that names it sets its volume, hold, decay and finetune | |
| 1 | Sample | §5.6.1 |
| 2 | Synthetic | §5.6.1 |
| 3 | Hybrid | §5.6.1 |
| 4 | MIDI, to an output port | §5.6.2 |
| 5 | SoundFont | §5.6.3 |
| 6 | Plugin | §5.6.2, §5.6.4 |
| 7 | One track of an FM-1 running SLOOP | §5.6.2 |

A reader that does not know a kind MUST leave the slot silent and say so, and that saving loses it if
it does. A writer MAY keep the fields of other kinds than the slot's own, so that switching back
loses nothing. A reader MUST NOT play them.

#### 5.6.1 Samples and synthetic instruments

| Tag | Type | Name | Range | Default |
|---|---|---|---|---|
| 16 | `id` | The `DATA` chunk with the audio. **Always**, for these kinds | | |
| 17 | `u8` | Sample format: 1 signed 8-bit, 2 signed 16-bit | 1–2 | 1 |
| 18 | `u8` | Channels: 1 mono, 2 stereo | 1–2 | 1 |
| 19 | `u8` | For a multi-octave sample, bits 0–3 of its MMD type | 0–15 | 0, not one |
| 20 | `u8` | Loop: 0 none, 1 forward, 2 back and forth | 0–2 | 0 |
| 21 | `u32` | Loop start, in frames | | 0 |
| 22 | `u32` | Loop length, in frames | | 0 |

- A sample's data is its frames, 16-bit ones little-endian. A stereo one is the whole of the left
  channel and then the whole of the right, both the same length.
- A multi-octave sample is 8-bit. Its octaves follow one another as MMD has them. Tag 19 means nothing
  for a 16-bit one.
- A loop that passes the end of the sample, or has no length, is no loop.
- A synthetic or hybrid instrument's data is the MMD instrument's payload, unchanged and so
  big-endian ([MMD §6.3](mmd-format.md#63-synthetic-instruments)). Tags 17–19 do not apply to it.
- Two instruments MAY name the same data.

#### 5.6.2 MIDI

| Tag | Type | Name | Range | Default |
|---|---|---|---|---|
| 32 | `u8` | Channel | 1–16 | 1 |
| 33 | `u8` | Group | 1–16 | 1 |
| 34 | `u8` | Protocol: 0 the best the device takes, 1 MIDI 1.0 only | 0–1 | 0 |
| 35 | `u16` | Preset, as MMD's: the program plus 1, or 0 for no program change | | 0 |
| 36 | `u16` | Bank to select with the program, the MSB in bits 7–13 and the LSB in bits 0–6 | 0–16383 | none is sent |
| 37 | `bool` | Never send note-off | | false |
| 38 | `list` | The device, below | | |
| 39 | `u8` | SLOOP track: 0–2 a synth part, 3 the drums | 0–3 | |
| 40 | `bool` | Presets of 101 and up are sent in hundreds, as MMD's `instr_flags` bit 1 asks. MIDI 1.0 only | | false |

A device:

| Tag | Type | Name |
|---|---|---|
| 1 | `text` | Name of the UMP endpoint, or of the MIDI 1.0 port |
| 2 | `text` | Product Instance Id, when the endpoint gives one: ASCII, up to 42 characters |

- **MIDI 2.0 comes first.** With protocol 0 a player MUST use the MIDI 2.0 Protocol with a device that
  takes it, and MIDI 1.0 with one that does not.
- Values the song has in 7 or 14 bits are scaled up for MIDI 2.0, and those it has in 16 or 32 are
  scaled down for MIDI 1.0, as M2-115-U has it. A note-on whose velocity comes down to 0 is sent
  with 1. A message MIDI 1.0 has no form for is not sent.
- On MIDI 2.0 the bank and program are one Program Change message with its Bank Valid bit set, or
  clear when there is no bank. On MIDI 1.0 they are controller 0, controller 32 and the program.
- A device is found by its Product Instance Id if the song has one, and otherwise by its exact name. If
  it is not there the slot is silent and the device is kept in the song: it is the user's to replace.
- For a plugin, the channel and group say which of the song's messages are its own.

#### 5.6.3 SoundFont

| Tag | Type | Name | Range | Default |
|---|---|---|---|---|
| 48 | `id` | The `FONT` chunk. **Always**, for this kind | | |
| 49 | `u16` | Bank | 0–128 | 0 |
| 50 | `u8` | Program | 0–127 | 0 |
| 51 | `list` | Tone, below | | the defaults |
| 52 | `bool` | The font is played as a MIDI port | | false |

Any number of instruments MAY name the same font, each with a patch and a tone of its own.

With tag 52 the instrument is a MIDI one, and tags 32, 35, 37 and 40 of §5.6.2 apply to it: the font takes the
messages on its channel, at the keys a MIDI device would be sent. Instruments that name one font and one
channel are one part of it, with the patch and tone of the first until another's program is sent. A program
the font does not have changes nothing. Without tag 52 the instrument has no channel, and the font plays
that instrument's notes alone.

| Tag | Type | Tone | Range | Default |
|---|---|---|---|---|
| 1 | `i8` | Gain, in dB | −40–12 | 0 |
| 2 | `u16` | Pitch of A4, in tenths of a hertz | 4000–4800 | 4400 |
| 3 | `i8` | Velocity curve | −4–4 | 0 |
| 4 | `bool` | Temperament on | | false |
| 5 | `u8` | Temperament: 0 equal, 1 Pythagorean, 2 just, 3 quarter-comma meantone, 4 Werckmeister III, 5 Kirnberger III, 6 Vallotti | 0–6 | 0 |
| 6 | `u8` | The scale's root, in semitones above C | 0–11 | 0 |
| 7 | `bool` | Reverb on | | false |
| 8 | `u8[4]` | Reverb level, room size, width, damping | 0–100 | 30, 60, 0, 0 |
| 9 | `bool` | Chorus on | | false |
| 10 | `u8[3]` | Chorus level, depth, frequency | 0–100 | 20, 40, 0 |

#### 5.6.4 Plugin

| Tag | Type | Name |
|---|---|---|
| 64 | `id` | The `PLUG` chunk. **Always**, for this kind |

Two instruments MUST NOT name the same `PLUG`: each has an instance of its own.

### 5.7 `FONT` — a SoundFont

| Tag | Type | Name |
|---|---|---|
| 1 | `list` | Where the font is, as a [location](#6-external-files). **Always** |

5.7.1. A SoundFont itself is never embedded in a song, as a plugin is not (5.8.5).

### 5.8 `PLUG` — a plugin instance

| Tag | Type | Name |
|---|---|---|
| 1 | `u8` | Interface: 1 VST3, 2 CLAP. **Always** |
| 2 | `text` | Class ID, **always** when there is a state. A writer that never loaded the plugin may not know it. For VST3, 32 uppercase hexadecimal digits, as a `.vstpreset` file has it. For CLAP, the `id` of the plugin's descriptor, exactly |
| 3 | `text` | Plugin name |
| 4 | `text` | Vendor |
| 5 | `text` | The version that saved the state |
| 6 | `text` | Path of the plugin on the machine that saved it |
| 7 | `id` | The `DATA` chunk with the component's state, or a CLAP plugin's whole state |
| 8 | `id` | The `DATA` chunk with the controller's state. Never for CLAP |
| 9 | `text` | The patch last picked, by name. For display only |

5.8.1. The two states are exactly the bytes the plugin wrote: for VST3, from `IComponent::getState` and
from `IEditController::getState`; for CLAP, to the stream of `clap_plugin_state.save`. A writer MUST NOT add a wrapper of its own. A plugin whose
component and controller are one object, or whose controller keeps no state, has no tag 8. One that
keeps none at all has neither.

5.8.2. To restore, a reader gives the component's state to `IComponent::setState` and then to
`IEditController::setComponentState`, and the controller's to `IEditController::setState`, as a
*project* state. For CLAP it gives the state to `clap_plugin_state.load`.

5.8.3. The **class ID** says which plugin it is. A reader MUST look for it among the plugins installed on
the machine, SHOULD try the path first, and MUST check that what it finds there has that class ID. It
MUST NOT give a state to a plugin with another one, except where the plugin itself declares that it
replaces it. Without a class ID there is no state either, and the path and the name are all there is.

5.8.4. A plugin that is not installed leaves its slot silent. The reader MUST say which one is missing, by
name and vendor, and MUST keep the chunk and its states unchanged when it saves.

5.8.5. A plugin itself is never embedded in a song.

5.8.6. An interface the reader does not know is a plugin that is not installed (5.8.4).

### 5.9 `MIDI` and `TAKE`

`MIDI`:

| Tag | Type | Name |
|---|---|---|
| 1 | `u8[4]`, *repeats* | A controller assignment: the command, `0x31`–`0x3F`; its kind; and a `u16` number |
| 2 | `list`, *repeats* | A System Exclusive dump, which command `0x10` sends by its place in this order, from 0 |

The kinds are 0 to 5, as in [RE log 28](../re/28-midi-cmd3x.md). For a MIDI 2.0 device the result is
translated by M2-104-UM Appendix D, so that a parameter number becomes one registered or assignable
controller message.

A dump:

| Tag | Type | Name | Default |
|---|---|---|---|
| 1 | `text` | Name | |
| 2 | `id` | The `DATA` chunk with its bytes. **Always** | |
| 3 | `u8` | 0: a 7-bit message, `F0` to `F7`. 1: the data of a System Exclusive 8 message, which MIDI 1.0 devices are not sent | 0 |

`TAKE`, a recording mixed into the song:

| Tag | Type | Name | Default |
|---|---|---|---|
| 1 | `list` | Where the recording is, as a [location](#6-external-files) | |
| 3 | `i32` | How many milliseconds earlier it is mixed in | 0 |

A recording itself is never embedded in a song, as a SoundFont is not (5.7.1). Without a location there is
no recording yet, and the offset is for the one to come.

### 5.10 `DATA` and `END `

`DATA` has no fields: its content is bytes, and what they are is said by the chunk that names it. An
`id` that names a `DATA` chunk the file does not have is damage to the instrument, plugin or dump
that named it, and to nothing else: a reader MUST report it and play the rest.

`END ` has one field.

| Tag | Type | Name |
|---|---|---|
| 1 | `u32` | How many chunks come before this one. **Always** |

A reader MUST treat another count as a damaged file.

## 6. External files

A **location** is a list that says where a file is and how to know it again.

| Tag | Type | Name |
|---|---|---|
| 1 | `text` | File name, without folders. **Always** |
| 2 | `text` | Path relative to the folder of the `.rmed` file. Folders are separated by `/`, and `..` is allowed |
| 3 | `text` | Absolute path, as the system that saved it writes one |
| 4 | `u64` | Size of the file, in bytes |
| 5 | `u32` | CRC-32 of the file |

6.1. A reader looks in this order and takes the first that is there: the relative path; the absolute
path; the file name in the folders the user keeps such files in.

6.2. A file found whose size or CRC differs is not the one the song was made with. A reader SHOULD use it
and MUST say that it differs. A file found by name alone MUST match both.

6.3. When there is none, the instruments that need it are silent, the reader MUST say which file is
missing, and the location MUST be kept when it saves.

6.4. A writer MUST write the relative path when the file is on the same volume as the song, and SHOULD
write the absolute one. An absolute path often holds a person's name. A writer SHOULD offer to leave
absolute paths out of a song that is to be given away, those of tag 6 of `PLUG` included.

## 7. Safety

A song is something people send each other, so a reader MUST treat a file as hostile.

7.1. **Sizes.** No size or count in a file may be believed before the bytes are there. A reader MUST check
`stored` against what is left of the file, grow its buffers as decompression produces output, and set
a limit on `size`. It MUST say so when a file passes the limit.

7.2. **Plugins are code.** A reader MUST NOT load a plugin because a song names its path, unless that path
is in a folder where the system or the user keeps plugins. In particular it MUST NOT load one found
beside the song. For this reason `PLUG` has a path and not a location.

7.3. **States are untrusted.** A plugin's state is read by the plugin's own code. A reader cannot check it,
and SHOULD load a plugin in a way that its failure does not lose the user's work.

7.4. **Paths.** A reader MUST open a location only to read it, and MUST NOT write or create anything at a
path taken from a file.

7.5. A writer MUST NOT leave a half-written file in place of a good one: it writes the whole song under
another name in the same folder, and then renames it over the old one.

## 8. Versions

8.1. `minor` goes up when something is added that an older reader can skip: a field without bit 15, a
chunk that is not *required*. `major` goes up when anything a reader of the version before would get
wrong has changed.

8.2. A tag, a chunk type, a kind, a codec or a filter, once given a meaning in a released version, MUST NOT
be given another.

8.3. A writer MUST write the lowest version that holds the song.

## 9. From MMD

9.1. What an importer carries over: every field the tables above give an MMD name to, the blocks with their
names and command pages, the sequences and sections, and the instruments with their names, samples and
synthetic payloads. Text is converted from ISO 8859-1, and the name of a block or a sequence is brought
to §5.3.2. The song MUST play the same.

- `MMD0` and `MMD1` have one unnamed sequence and no sections, and give one sequence.
- An MMD loop comes from the instrument header, in words of two frames, or from the extension, in
  frames. The importer writes the one the player uses for that song.
- A preset comes from the extension where the entry is long enough to have one, zero included.
- MIDI values stay as they are, in 7 bits. The importer MUST NOT write MIDI 2.0 events for them: scaling
  is the player's work, and undoes exactly.
- A song gets no licence, for which [MMD format](mmd-format.md) specifies no place. A track gets the name
  its `trackinfo` has, brought to §5.3.2.
- `RMED` keeps the loop the song's own mode plays: the hardware players' and the mixer's can differ.

9.2. What it does not: ARexx triggers, notation settings, line highlights, the editor's palette, the jump
mask, the per-line command extensions, the player's saved position, the effect groups other than the song's own echo, and any song after the first in
a multi-song file. None of them affects playback here. An importer SHOULD say when a file has more
than one song.

9.3. The importer MUST NOT change the `.med` file.

9.4. From Rocktamed's `song.med.instruments`, `sf2` and `tone` lines become SoundFont instruments, `vst3`
lines plugin ones without a state, `midi` and `sloop` lines kinds 4 and 7, a `midi` line's bank the MSB
of tag 36, `take` the offset of
`TAKE`, and `color` lines the colour the palette has at that number.

## 10. The smallest song

One track, one line, nothing on it, through the mixer at 125 beats per minute. 248 bytes, every chunk stored:

```text
0000  89 52 4D 45 44 0D 0A 1A 01 00 00 00 54 5B 5F A6
0010  53 4F 4E 47 00 00 00 00 01 00 00 00 A9 3E 5A BF
0020  16 00 00 00 00 00 00 00 16 00 00 00 00 00 00 00
0030  01 00 01 00 00 00 01 02 00 02 00 00 00 7D 00 03
0040  00 01 00 00 00 01 54 52 41 4B 00 00 00 00 01 00
0050  00 00 47 90 A0 E3 08 00 00 00 00 00 00 00 08 00
0060  00 00 00 00 00 00 01 00 02 00 00 00 01 00 53 45
0070  51 53 00 00 00 00 01 00 00 00 FC 6C 51 37 0E 00
0080  00 00 00 00 00 00 0E 00 00 00 00 00 00 00 01 00
0090  08 00 00 00 02 00 02 00 00 00 00 00 50 41 54 54
00A0  01 00 00 00 01 00 00 00 4A 60 F8 E6 12 00 00 00
00B0  00 00 00 00 12 00 00 00 00 00 00 00 02 00 02 00
00C0  00 00 01 00 03 00 04 00 00 00 01 00 00 00 45 4E
00D0  44 20 00 00 00 00 01 00 00 00 8E 1D C9 20 0A 00
00E0  00 00 00 00 00 00 0A 00 00 00 00 00 00 00 01 00
00F0  04 00 00 00 04 00 00 00
```

## 11. References

Published documentation, not taken from OctaMED's binaries:

- **M2-104-UM** v1.1.1, *Universal MIDI Packet (UMP) Format and MIDI 2.0 Protocol*, The MIDI Association
  and AMEI, 2023. Read for the messages, their layout, and the endpoint's name and identity.
- **M2-115-U** v1.0.2, *MIDI 2.0 Bit Scaling and Resolution*. Read for the scaling.
- **SPDX License List**, <https://spdx.org/licenses/>. Read for the identifiers, in the list of 2026-11-25.
- **RFC 1951**, *DEFLATE Compressed Data Format Specification*.
- **VST 3** state and preset files, as Steinberg's published documentation and `vst3-host` have them. Not
  yet checked by restoring a state from a file of this format.
