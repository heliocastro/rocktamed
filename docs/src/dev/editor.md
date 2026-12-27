<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# The editor

```
cargo run --features gui,audio --bin rocktamed -- song.med
```

The module is optional: without one the editor starts a new song. Names are edited where they are shown: the song's at the top of the left panel, the play
sequences' and the annotation in the sections under it, a block's beside its number, and an
instrument's in the instrument window. A block's name is one line of up to 64 characters, and *Block #3* until it has one; the block
list shows it, and the play order when the pointer is on an entry. The toolbar has *new*,
*open…*, *recent* (the last five songs opened or saved) and *save as…*. A new song has no file
until it is saved, so its first *save* asks where to put it. Opening or starting a song keeps the
loaded plugin and the MIDI input, and with unsaved edits it asks once, on the status line, before
dropping them. The song's name is the field at the top of the left panel, saved with the song.

A new song is `MMD2`: one block of four tracks by 64 lines, at 125 BPM with four lines to the
beat and six ticks to the line (`Module::new_song`).

The editor keeps what it remembers in a `settings` file: the recent songs and the MIDI input,
which it connects again at start if the device is there. The file is in
`~/Library/Application Support/rocktamed/` on macOS, `%APPDATA%\rocktamed\` on Windows, and
`$XDG_CONFIG_HOME/rocktamed/` or `~/.config/rocktamed/` elsewhere.

Built with `gui` alone the editor opens and edits; playback needs `audio` as well, and the toolbar
says so when it is missing.

## The cursor

A tracker line is four fields — note, instrument, command, data — and the cursor sits in one of
them. Sideways movement runs from field to field and then from track to track, because the screen
is one long row of fields rather than four columns per track. Clicking a field puts the cursor
there.

| Key | What it does |
| --- | --- |
| arrows | move by a line or a field |
| `Tab` / `Shift+Tab` | next or previous track |
| `PageUp` / `PageDown` | sixteen lines |
| `Home` / `End` | first or last line of the block |
| `Backspace` / `Delete` | clear the field, then step |
| `Ctrl+Z` / `Ctrl+Shift+Z` | undo, redo (`Ctrl+Y` also redoes) |
| `Ctrl+S` | save |
| `F12` | keep a picture of the window |

**F12** works in both windows, with a menu open and while a name is typed. The picture is the
window as it is at that moment, at the screen's own resolution, written to `Pictures/rocktamed` in
the home folder as `<song>-001.png`, or the next number free; the status line says where. On a Mac
keyboard whose top row is set to brightness and volume it is `fn`-F12.

Deleting a note clears its instrument too. An instrument number with no note is legal MED — the
replay keeps it for the next note on that track — but it is never what pressing delete on a note
meant.

## Typing

In the **note** column the letter keys are a piano: `Z S X D C V G B H N J M` is a chromatic
octave and `Q W E R T Y U` the white notes of the one above. The number keys pick the octave, which
is why the upper row's black notes — the number keys on a real tracker — are missing here; an
octave switch is worth more than five notes. A typed note carries the current instrument, and the
cursor then drops by the edit step.

Notes above `D-6` are refused rather than clamped: that is the last note the period tables have an
entry for (see [11 — The period tables](../re/11-period-tables.md)), so anything higher would be a
note the replay cannot sound.

In the **instrument**, **command** and **data** columns a hex digit shifts into the low nibble and
pushes what was there into the high one, so `0` then `C` gives `0C`. The cursor stays put; only a
note or a delete steps. Typing an instrument number also makes it the one new notes get, and so
does clicking an instrument in the list.

## Blocks

**add block** makes an empty block as wide as the song, 64 lines long, and puts it at the end of
the play order — a block nothing plays is a block the user cannot hear. The line count beside the
block heading resizes the current block.

Shortening a block drops the cells past its new end, and that is the one edit here that loses
music without an undo behind it: structural changes are not in the cell history. Growing the block
again gives back empty lines, not the ones that were there.

## Listening: mute, solo, a block alone, the sequence

Each track's head, above its column, has **M** and **S**. A muted track plays nothing. When any
track is soloed only the soloed ones play, and when none is every track does; a track both soloed
and muted stays silent. *reset M/S*, beside the block's size, clears them all. They are heard at
once while the song plays, are not saved, and leave the music alone: a silenced track keeps
running, so one let back in picks up mid-note and in time. On a MIDI track a silenced note is not
sent, and one held is released. Silenced tracks show dimmed.

Under each track's number is its name, to type over: up to 64 characters, and *Track #3* for track 03
until it has one. A `.med` that names its tracks brings the names along.

The song panel has the song's **licence**: an SPDX identifier, picked or typed, or *Custom* with a text of
its own, and a copyright line. 

Beside **M** and **S** is the track's colour, a swatch that opens the palette. Every track starts
on *default*, the panel's own background. The other 64 are eight muted hues — slate, sage, ochre,
clay, plum, teal, olive, rose — then sixteen hues bright, deep and pale, and eight greyed. They
are laid over the panel at 35%, and a coloured track's notes are drawn in the theme's strong text
colour. A test checks every one against WCAG's 4.5:1
contrast for text, in the dark theme and the light one. Colours are saved with the song.

*▶ block* plays the block on screen, round and round, instead of the song. *▶ play* plays the
song in its order. The song starts where it was last stopped, at the start of that block, or at the entry last
picked in the sequence strip: a click there picks it, and it stays marked until playing moves it.
Commands met earlier in the order, a tempo change say, are not replayed. **Shift-space** starts
from the first entry, over a song already playing too. **Space** starts the song and stops
whatever is playing; **⇧⌘-space** (Shift-Ctrl-space off a Mac) does the same with the block —
⌘-space alone is the system's, Spotlight on macOS. None of them is taken while a text field is
being typed into, and all are taken before any button sees them, so a button left focused by a
click does not press itself as well.

The strip above the block is the song's play order, as the player follows it — the sections'
sequences one after another in `MMD2`/`MMD3`, the one sequence before. Each entry is a block
number; the one playing is marked and kept in view while following, and a click shows that
block.

## Songs it opens

RMED, `MMD0` to `MMD3`, `MED2` to `MED4`, and MOD: ProTracker's `M.K.` and its relatives of up to 64 channels, and the
fifteen-instrument songs of the first Soundtrackers. What a file is, is read from its first bytes and
not from its name.

Any of them may be packed with PowerPacker (`PP20`): it is unpacked in memory, and the file is left as it is. The
layout comes from published descriptions. Encrypted files (`PX20`) are not read.

`MED2` to `MED4` are what MED 1.12, 2.00 and 2.10 to 3.x wrote. The layouts come from published source,
[libxmp](https://github.com/libxmp/libxmp)'s loaders, and not from MED itself. Read from libxmp's six test modules, all
336 tracks and 22 samples are the ones libxmp reads (2026-12-27); how they sound was not compared with MED.
A song saved without its samples, as every `MED2` is, opens without them and names the files they were. Left out,
and said, are the hold and decay of a `MED4`, and commands MED 2.00 is not known to have.

A MOD becomes an ordinary song: each effect is replaced by the MED command that does the same. Left out
are glissando, the vibrato and tremolo waveforms and the inverted loop, and a tempo above 240 plays at 240. No
real MOD has been played with it yet, only those its tests make.

## Saving

Every song is saved as an `.rmed`, [Rocktamed's own format](../spec/rmed-format.md), with everything in
one file. The older formats are only opened: the first save of a song from one asks where its `.rmed` goes,
beside the old file unless told otherwise, and the old file is never written. A take, `song.rmed.take.wav`, stays beside the song,
and *save as…* takes a copy of it along.

Opening an `.rmed` says on the status line what is missing or damaged: a SoundFont that is not where it
was, or is another one than the song was made with; a sample whose checksum is wrong. A plugin is
loaded only from the system's plugin folders or if this machine's own scan found it, because a song from
someone else could name any program. It is looked for where the song says, then by its class ID in the last scan's list, then by its
file name in the plugin folders. A list from before 2026-12-27 has no class IDs until *rescan*. A plugin that is not
installed is named, its slot stays silent, and the song keeps all it had for it.

**SoundFonts** are never inside a song: it has their name, place, size and checksum. One that is not where the song has it is
looked for by name where fonts are kept, and taken only if its size and checksum match: the folders of the recent fonts and
the system's (`Library/Audio/Sounds/Banks`, the user's and the machine's, on macOS; `/usr/share/soundfonts` and
`/usr/share/sounds/sf2` on Linux). Failing that, *find it…* in the instrument's panel names the file, for every slot
that plays it, and the patches stay as they are.

**Plugins' sounds** are saved in an `.rmed`: the state of each slot's instance as it is at that moment, shaped in its window or
picked as a patch, and given back when the song is opened. An instance that goes because its slot got
another plugin, or because the audio device's rate changed, is remembered too, so an undo brings its sound back. A sound
changed since the last save counts as an unsaved edit when another song is opened, but is not in the undo history. If
a plugin refuses its saved state, the status line says so and the song keeps that state until the sound is
changed.

`Ctrl+S`, or the button. The file is written through a temporary that is renamed over the target,
so an interrupted write cannot leave half a module behind, and the first save of a session copies
the file it is about to overwrite to `<name>.rmed.bak`.

## Undo

One keystroke is one undo. Each cell edit records the block, the line, the track and the note on
either side of it, which is small enough that a whole session's history costs nothing worth
measuring — so there is no snapshotting and no coalescing of the two digits typed into a field.
Undoing moves the cursor to the cell it changed and turns follow off, because an undo the user
cannot see happen is indistinguishable from one that did not.

Typing after an undo drops whatever was ahead of the cursor in the history. If the save marker was
in the part that got dropped, it is forgotten rather than left to match some later edit that
happens to have the same count: the module is then dirty even at the same number of edits, because
the file on disk holds the other version.

Every other edit is undoable too: a block added or resized, an instrument's MIDI channel or
preset, a slot made MIDI, a sample loaded, and every name and the annotation. Those record the
module's parts before and after the edit (the song header, the blocks, the instrument extensions
and names, the song name and the annotation), and a loaded sample records its slot's old and new
sample. The audio itself is never copied into the history otherwise. A text field merges its
keystrokes into one step, so typing a name is one undo. It stops merging at a save, so the saved
point stays reachable. Shortening a block no longer loses anything: an undo brings back the cells
it dropped. The SoundFont instruments and what a MIDI slot plays through live in the sidecar rather than
the module, and undo with everything else, track colours, track names and the licence included.

Undo did not need the writer, which an earlier version of this page claimed. It only needs the
module in memory, and the module in memory is the thing the editor already owns.

## SoundFont instruments

```
cargo run --release --features gui,audio,sf2 --bin rocktamed -- song.med
```

A SoundFont instrument is a slot of its own kind, beside samples and MIDI: it plays a patch from
an `.sf2` or `.sf3` with [OxiSynth](https://github.com/PolyMeilex/oxisynth), a pure-Rust port of
FluidSynth, mixed with the samples. It is not a MIDI instrument and has no channel, so any number
of them play side by side, each its own font or the same one, and none takes a channel from the
MIDI instruments. *+ SoundFont…* in the instrument list, or *make SoundFont…* on an empty slot,
asks for the font and starts at its first patch, named after it. A font file is read once however
many slots play it; each slot has a synth of its own, made when its font is chosen and kept
while the editor runs, so opening the audio stream does not read the font again.

The player sends a SoundFont slot's notes to that slot's synth alone, tagged with the slot rather
than put on a channel, and nothing of them enters the MIDI stream — that stays exactly what
`Player_midi` sends. The key is the MED note plus 23, transposes included, so C-3 is key 48: the
key a keyboard plays C-3 with, so a keyboard plays the font at the keys pressed. (A MIDI
instrument keeps OctaMED's own mapping, the note less one, so C-3 is key 24: the breakbeat slices
of `ultrakill.sf2`, from key 48 up, are silent there and play here.) Velocity is made from the
volume as for a MIDI note, once, when the note starts. A note ends at the track's next note, at a
note-off, and when playing stops. OxiSynth, like FluidSynth, takes events at the start of its next
64-frame block, so a note starts up to 64 frames — 1.5 ms at 44.1 kHz — after the frame it was
sent on. MED has no such instrument: in the module the slot is empty, and OctaMED plays the song
without it.

### A SoundFont as a MIDI output

Every SoundFont in the song is also a MIDI port of its own, inside the editor: it is in the *output* list
of every MIDI instrument that plays through a *MIDI output*, before this machine's ports, and *add a SoundFont…*
there brings in another. No other program sees these ports. A MIDI instrument put on one stays a MIDI instrument.
It keeps its channel, its hold and decay, its controllers and bends, and OctaMED's own keys (C-3 is key 24), so
a song written for a synth on a cable plays at the pitch it was written at. The patch picked in the panel is
also the preset the song sends. Two instruments on one channel of one font are one part of it, as on
a device, with the first one's tone.

The player's MIDI stream has channels and not ports, so two instruments on the same channel of *different*
outputs are heard by both. The instrument window warns of it.

### The panel

Laid out after [Polyphone](https://github.com/davy7125/polyphone)'s plugin (credited in the
README). Across the top, the font's name and path, a **Gain** knob in dB, **Open…** and ▾, the
last five fonts opened. Down the left, the patches by bank, program and name. Beside them:

- **Tuning** — the reference pitch, A4 from 400 to 480 Hz, and the transposition, which is the
  instrument's own.
- **Velocity** — the curve, drawn as velocity in against out across most of the box, and to its
  right two knobs, centred on its height: **Curve**, from harder (-4) through straight (0) to
  softer (4), the velocity raised to 2^(curve/2); and **Volume**, the instrument's, which velocity
  is made from.
- **Temperaments and scales** — on or off, a temperament, and the tonality it is turned to, with
  one octave of keys showing what it does to each, in cents. Equal, Pythagorean, just intonation,
  quarter-comma meantone, Werckmeister III, Kirnberger III and Vallotti, each twelve offsets from
  equal temperament taken from the published tables, not from anything of OctaMED's. Tuning and
  temperament together are one table of 128 keys, given to OxiSynth as a key tuning.
- **Reverb** — on or off; level, size, width and damping.
- **Chorus** — on or off; level, depth and frequency.

The boxes are one column, stacked and left-aligned, all the same width, each on a muted
background of its own — track colours, laid over the panel as a coloured track's are, with text in
the theme's strong colour, which those colours are checked to carry (4.5:1 or better): Tuning
slate, Velocity sage, Temperaments teal, Reverb plum, Chorus ochre. Inside a box the title stays at the
top left and the controls are centred; the controls' own wells — knob tracks, number fields,
lists — are drawn in the theme's extreme background, near black or white, so they stand off the
tint. The column scrolls when the window is short. **Panic**, under it, silences everything at once. The keyboard along the bottom of the
window plays the instrument. Knobs turn by dragging up and down, or take a number typed under
them. A SoundFont's gain, patch, tuning, velocity curve, reverb and chorus reach its synth as
they are moved, while a song plays too: each synth is the editor's, kept across streams, and takes
them through its lock. Until 2026-11-21 they waited for the stream to reopen, which a playing song
never let happen, so the gain seemed to do nothing against a song — measured note for note, a
SoundFont at 0 dB was as loud as Lorelie's own samples all along. What the player itself holds,
an instrument's volume and transposition, needs the stream reopened: that happens once the mouse
is let go and nothing plays, not on every frame of a drag, which would stutter. A tone that is all defaults is not written; otherwise the
sidecar has a `tone` line for the slot. Reverb and chorus are each slot's own, since each slot has
its own synth.

What Polyphone's plugin has and this does not: the velocity-to-filter-cutoff curve and its choice
between the SoundFont 2.01 and 2.04 default, which OxiSynth fixes at 2.04; the voice and CPU
count, which it does not report; and its "16 channels" and MPE modes, which do not apply to an
instrument that is one slot. Nor its sfz and DLS import yet (PLAN.md).

A font is the same through OxiSynth as through RustySynth, which played it before, only on
average: 0 dB is set to match RustySynth over the twelve sounding presets of the two first test
fonts, and preset by preset the two ran from 0.65 to 2.1 times each other, each synth reading a
font's attenuation and filters its own way.

A sample header pointing outside a font's sample data would make the font unreadable; it is
silenced instead, the status line names it, and the rest plays. `Trance.sf2` has one, `*Crash5`,
which its "Rev.&Norm. Cymbals" preset plays alone: that preset is silent.

## MIDI instruments

A MIDI instrument is a slot with a MIDI channel, 1 to 16: it plays no sample, as in the original,
and sends its notes on that channel instead. *+ MIDI* adds one on the first channel no other MIDI
slot uses. What is on the other end of the channel is picked in the instrument window, under
*plays through*:

- **nothing** — the notes go nowhere, as from an Amiga with nothing on its serial port.
- **plugin** — a VST3 or CLAP plugin of the slot's own (below): two slots never share an instance.
- **MIDI device** — a device on a MIDI output port: a synth on a cable, a hardware module, or
  another program listening on a virtual port (macOS's IAC bus, say). Built with `midi-output`,
  which `midi-input` brings with it: the same crate, and a build that took a keyboard but could
  not reach a device on the same machine was taken, on first use, for one that did not list the
  machine's devices. A build without it says so beside the greyed-out choice.
  The window picks the port, listed as the menu opens since devices come and go, and warns when
  the one picked is not there. **bank select** sends controller 0 before each program change on
  the slot's channel — MED sends no bank, and most devices keep their own otherwise. **send
  patch** sends the bank and program at once, so the patch can be heard before a note asks for
  it; the song itself sends the program before the instrument's first note, as OctaMED does.

  A port that takes MIDI 2.0 is sent MIDI 2.0, and any other MIDI 1.0; the window says which, and
  the group. macOS only: elsewhere every port is MIDI 1.0. The song's values are scaled up, and
  the bank goes inside the program change.

  **Rocktamed, for other programs** is a port the editor puts up itself while it runs, on macOS
  and Linux. A program that listens to MIDI inputs finds *Rocktamed* among them, with no IAC bus
  between. On macOS it speaks MIDI 2.0, and the system translates for a program that listens in
  MIDI 1.0. The editor's own *MIDI in* does not list it.

  Several MIDI instruments on one port share it: it is opened once, and carries every channel
  routed to it. The audio thread never calls into CoreMIDI or ALSA: it queues each message for a
  thread of the port's own, and a full queue drops a message rather than make the audio wait.
  The player is ahead of what is heard by the output's latency, so each message of the song carries
  the time its audio is due, and the port's thread holds it until then. A key played live goes out
  at once. When playback stops, every routed
  channel gets all notes off and all sound off, since the device keeps sounding what the player
  no longer plays. A MIDI dump (`10` in the song) goes to every port in use, since
  it is for no channel.

The preset is a number from 1 to 128, one more than the program change sent, written where the
player reads it, so it plays and saves as set. That place is the extension block's long preset
when the file has one, which MMD3 files usually do, and the song header's preset byte otherwise.
The header byte is read sign-extended, so without a long preset, programs above 127 do not fit,
and the window says so instead of saving something else.

A destination plays what arrives on its slot's channel, because that is all a MIDI stream says.
So two MIDI slots on one channel hear each other's notes, and the window says so when they share
one.

## FM-1 SLOOP instruments

An [M-VAVE FM-1](https://www.m-vave.com/) running [SLOOP](https://github.com/isod89/sloop-fm1) is a
four-track groovebox — three synth parts on twelve engines, and the drums — with an editor
protocol spoken as SysEx over its USB-MIDI port (`rocktamed::sloop`). A MIDI instrument's *plays
through* has **FM-1 SLOOP**: the port, which SLOOP names "Felucca" though macOS may keep the
name the device had before ("Melodee FM-1" here), and the track it plays, **T1**, **T2**, **T3** or
**DRUMS**. The song's notes on that instrument go to the track's MIDI channel, the one SLOOP gives
it (GLO > MIDI: CH1..CH3, and CH4 for the drums; 1, 2, 3 and 10 out of the box), as for a MIDI
device; no program change is sent, which would change the sound under the editor.

The panel copies SLOOP's web editor. **Sound** is the track's engine, its presets, and every
parameter of the track in boxes grouped as the device's own pages are — Engine (titled with the
engine's two pages, VOWL / TONE on VOICE), Envelope, Filter, LFO, Insert, Voice, Mix, Key,
Arpeggiator, Pattern, Slicer — each on its own muted colour as the SoundFont panel's. None of it is
built into the editor: the device describes each parameter (its label, range, format and value
names) and the panel draws a knob for a number, written as SLOOP writes it ("HP 17%", "1/16",
"+0 st"), and a menu for a list. So a newer firmware's parameters appear without a change here.
The drum track shows what it uses: its kit, its pattern and its mix. Choosing a track selects it on
the device too, since the device's pages edit the selected one.

**Tracks** is SLOOP's mixer: a strip per track with its engine and preset, its level and pan,
mute and solo, and its meter. **LIVE** drives the groovebox itself, each control doing what the
FM-1's own buttons do: play and stop, REC, undo and redo, the tempo, the master level (and *knob*,
which gives it back to the FM-1's MASTER knob), the four sections A..D — playing, next, stored or
empty, a tap asking for one on the next bar — the fill while held and the fill on the next bar,
the CPU load and the four meters. Both read SLOOP's LIVE state, asked for about eight times a
second while one of them shows, as SLOOP's own page does. A meter is SLOOP's, 8 log2 of the peak:
48 is -54 dB and 128 is +6 dB. Solo is GLO + white keys 5..8, as on the device: a tap toggles it.

The link runs on a thread of its own: one request at a time (the device holds one incoming frame),
each waiting for its reply; a value dragged makes a request a frame, and a newer one for the same
parameter replaces the one still waiting. It watches the device and pings it every second, so a
knob turned on the FM-1, or a preset loaded there, shows in the panel. On an FM-1 with SLOOP 2.8.5
the link has the whole device — 121 descriptions, the sound, the tracks — in about a quarter of a
second.

Two tests reach a real device and are skipped unless asked for, both reading only (the panel's
selects the instrument's track):

```
SLOOP_PORT="Melodee FM-1" cargo test --features snapshot --bin rocktamed -- --ignored sloop
```

`the_sloop_panel_on_a_real_device` draws the panel into `target/sloop_panel_<page>.png`, the page
`SLOOP_PAGE` names: 0 Sound, 1 Tracks, 2 LIVE. Those pictures found two things before anyone saw
them: a box laid its title beside its contents inside a row of boxes (a box now always stacks
them), and egui's built-in font has no ● either — the LIVE page's *rec*, and the tracker's toolbar
marker for unsaved edits, which has read *edited* in plain text since.

## Takes: recording an input into the song

What a device plays — an FM-1, or anything on the MIDI cable — is in the room, not in the song's
render. A **take** puts it there: **take** in the toolbar picks an audio input (every input the
system has, the FM-1's own USB audio among them, or the system's default) and arms it. The next
time the song plays from its start, the input is recorded alongside it; when playback stops, the
take is written beside the song as `song.med.take.wav`, 16-bit stereo at the input's rate (a song
not saved yet keeps it until its first save). Only a song played from its start records one, so the
take and the render share time zero; started anywhere else, the status line says so.

**monitor**, in the same menu, plays that input through the editor's output with the song, so
an FM-1 is heard where everything else is: the input on one device and clock (the FM-1's own USB
audio is "Felucca", 2 channels at 48 kHz), the output on another. The input's thread pushes stereo
frames into a ring of atomics — one writer, one reader, neither ever waits — and the output's
thread reads them, converting the rate as it goes and keeping a cushion of 20 ms against the two
clocks drifting apart: an input running ahead is skipped back to it, one running dry waits for it
to fill again rather than clicking on every frame. So monitoring adds about 20 ms to the input's
and the output's own buffers. An input of more than two channels gives its first two (the
UMC404HD's inputs 1 and 2). While it is on, the stream stays open with nothing playing, as for
the instrument window's keys, and the switch is remembered. It goes through the output's level and
limiter with the song. macOS asks for microphone permission the first time a program records;
until it is given, an input reads as silence.

A song with a take plays with it, before the level and the limiter, when it is played from its start; **mute** in
the menu leaves it out. It is not heard while another is being recorded over it.

`rocktamed-render` mixes the take into what it writes — resampled to the render's rate when the
input ran at another — unless given `--no-take`. A recording lags the song by the way out and back
in (the MIDI out, the device, the input), so the take menu has an **offset** in milliseconds, kept
in the sidecar as `take <ms>`, that mixes it that much earlier. It is not measured: set it by ear,
or by lining up a hit in the render against the same hit in the take.

Checked offline: a one-second tone written as a take at 48 kHz, mixed into a 44.1 kHz render of
Lorelie, changes the render by exactly the tone (RMS 0.1767 against 0.1768) for that second and by
nothing after it. The recording itself has not been heard through the FM-1 yet.

## The sidecar

Only a `.med` has one, from when the editor saved songs as `.med` (until 2026-12-27). It is read when the
`.med` is opened, and no longer written. The MMD format has no place for a SoundFont or a plugin. So the SoundFont instruments (slot, bank, program, font; and on a `tone` line, gain, A4 in tenths
of a hertz, velocity curve, temperament on, temperament, tonality, reverb on, level, size, width,
damping, chorus on, level, depth, frequency), what each MIDI
slot plays through, and the tracks' colours and names are beside the song, in
`song.med.instruments`, one line each:

```text
sf2 05 0 12 /Users/me/fonts/Piano.sf2
tone 05 -6 4400 2 1 4 2 1 30 60 0 0 0 20 40 0
vst3 06 /Library/Audio/Plug-Ins/VST3/Mini V3.vst3
midi 07 3 IAC Driver Bus 1
sloop 08 1 Melodee FM-1
take 25
color 3 2
track 3 Bass
```

A font's path is absolute. The first form of `sf2` lines, with no program, is no longer read.
A bare `vst3 06`, from before each slot had a plugin of its own, plays the plugin picked last.

`rocktamed-render` plays an `.rmed` through the fonts and plugins it names, found as the editor finds them but
without its scan's list, and says what is missing and what a device would have played. Of a `.med` it does
not read the sidecar. Told of a font or a plugin, it plays all MIDI instruments through that one, by channel:

```
cargo run --release --features sf2 --bin rocktamed-render -- song.med out.wav 60 --sf2 font.sf2
```

## Plugin instruments

```
cargo run --release --features gui,audio,sf2,midi-input,vst3,clap --bin rocktamed -- song.med
```

Built with `vst3`, `clap` or both, the instrument panel has *scan plugins*. It finds the installed VST3
instruments through [vst3-host](https://github.com/HelgeSverre/rust-vst3-host), which keeps
VST3's COM behind a safe API, and the CLAP ones through [Clack](https://github.com/prokopyl/clack), in the
folders CLAP names and those in `CLAP_PATH`. Scanning loads every plugin to read it, so it takes a while (about
20 seconds for 30 plugins). It runs in separate processes, the editor itself started with
`--scan-vst3` and with `--scan-clap`, which print what they find and exit. That is because a plugin can crash whatever
loaded it just by being loaded and unloaded. Arturia's Wurli V2 leaves a run-loop callback behind
that fires once it is gone, and it crashed the editor twice before the scan moved out. The
editor keeps whatever each helper listed before any crash. The list is kept in `plugin-cache`
beside the settings file and read back at start, so a scan runs once. *rescan* makes it again
after new plugins are installed. The list then picks the slot's plugin, which loads
at the output device's rate, on the main thread, as VST3 and CLAP require of everything but processing.
It was loaded on a thread of its own at first, and Arturia's ARP 2600 V3 then flooded the main
run loop with timers and callbacks until the editor never drew another frame: JUCE plugins take
whichever thread initialises them for their message thread. Loading blocks the window for a
second or so, after a frame that says so. Each plugin slot gets an instance of its own, the same
plugin in two slots included, loaded one after the other when a song opens; it plays the slot's
MIDI channel, and the keyboard's notes on the slot. Two slots on one channel each hear both, as
any two instruments on one channel do. The slot's plugin is kept in the song; the one picked
last, in the settings file, is what a slot newly set to *plugin* starts with. A CLAP file may hold several
plugins, and each instrument among them is in the list.

Once a slot's plugin has loaded, the panel has:

- **open GUI / close GUI** — the plugin's own window, which is where a plugin like Arturia's
  shapes its sound. One is open at a time: opening another slot's closes it.
- **stop sound** — every note off and every sound off, on all sixteen channels, at the plugin's
  next buffer. It flips a switch the audio thread reads, so it never waits on the lock the plugin
  renders under.
- **patch** — for VST3 only, the plugin's patches, browsed with ◀ and ▶ or picked from the list. They are read
  when the plugin loads, and again with *reread*: first the programs the plugin lists itself
  (VST3's `IUnitInfo`, named after their unit when more than one unit has programs), then the
  `.vstpreset` files installed for it, marked *(file)*. Those are looked for, a few folders deep,
  where Steinberg's published VST3 documentation puts them, a folder per vendor then per plugin:
  `~/Library/Audio/Presets` and `/Library/Audio/Presets` on macOS, `~/.vst3/presets`,
  `/usr/share/vst3/presets` and `/usr/local/share/vst3/presets` on Linux, `Documents/VST3
  Presets` and `%PROGRAMDATA%/VST3 Presets` on Windows. Only the macOS user folder has been seen
  laid out so. Picking a program sets the plugin's program-change parameter; picking a file loads
  it as the plugin's state. Osirus and JE8086, the two plugins on the test machine, list a single
  program, *default*, and no files: they keep their presets in their own browser, in their window.
  Nor does a MIDI program change (an instrument's *preset*) reach them: VST3 has no such event,
  and vst3-host turns one into the root unit's `kIsProgramChange` parameter, which neither has;
  their `IMidiMapping` maps no controller 130 either. Rendered after programs none, 0, 5 and 20,
  a note came out identical to the bit on both (2026-12-21).

A CLAP plugin gets the song's messages in the best form it takes: MIDI 2.0, so with the 16-bit
velocities and note bends of the block's events, MIDI 1.0, or CLAP's own notes. On macOS its window is one
the editor makes and the plugin puts its view in. Elsewhere only a plugin that can open a window of its own
shows one, which has not been tried. The window cannot be resized by hand, only by the plugin. Checked on
Osirus (2026-12-27): it is found, sounds, takes a Virus parameter change, opens and closes its window, and
after its song is opened again its state is the same to the byte.

A song's MIDI dumps (`10`) do reach the plugins, whole, `F0` to `F7`, as VST3 data events or CLAP SysEx: every
plugin gets each one, whatever channels it plays, as every device on a cable would. Osirus
took a Virus parameter change so, and ignored the same bytes without `F0` and `F7`. At most 64
dumps and 64 KiB wait for one buffer; more are dropped.

A plugin is kept loaded across play and stop, and silenced (all notes off, all sound off, every
channel) each time a stream starts on it. It runs in the audio callback, behind a lock its window
also takes. The callback only ever tries that lock. A buffer the window holds it for goes out
without the plugin, and its messages wait for the next buffer, so a note-off is late at worst,
never missing. Timing comes from the player's own frame count, so a skipped buffer does not put
the plugin out of time.

The patch picked and the sound shaped in the plugin's window are saved with an `.rmed` song (*Saving*, above). Not yet: running plugins in a separate process so one that crashes cannot take the editor down. The same playback works offline:

```
cargo run --release --features vst3 --bin rocktamed-render -- song.med out.wav 60 --vst3 "/Library/Audio/Plug-Ins/VST3/Mini V3.vst3"
cargo run --release --features clap --bin rocktamed-render -- song.med out.wav 60 --clap /Library/Audio/Plug-Ins/CLAP/Osirus.clap
```

## Playing from a MIDI keyboard

```
cargo run --release --features gui,audio,sf2,midi-input --bin rocktamed -- song.med
```

The toolbar's *MIDI in* picker lists the MIDI inputs, and reads the list again each time it
opens, so a keyboard plugged in later shows up. Once an input is picked, its keys play the
current instrument, the one typed notes get. Key 48, the C under middle C, plays C-3,
whatever the editor's octave: a keyboard has octave buttons of its own, and an earlier version
that followed the editor's octave was moved by any digit typed in the note column. Keys under
C-1 play a sampled instrument's lowest note rather than nothing. Velocity scales the
instrument's volume. A MIDI instrument sends the key pressed less an octave, so key 48 sends 36.
That is set by ear on a keyboard against two SoundFonts. MED itself sends a note as its number
less one (C-3 as key 24), and a live note on a MIDI instrument is lifted an octave from there.

*transpose*, next to the input, adds semitones to every key. It is there because where a
SoundFont sounds right is the preset's business: a preset plays its recording at its own pitch
on its root key, and in GeneticFailure.sf2 SONAR has that on 72, "Samples" on 48 and "Bass Dragon
Choir" on 78. Three rounds of moving the mapping by an octave to suit one preset were three
rounds of getting it wrong for the next one.

A preset is also silent outside the keys it has samples for, and the synth does not stretch the
nearest sample to cover the gap. TS-10's GRAN-PIANO has one sample per key from 36 to 96, so on
it key 48, which sends 36, is the piano's lowest note and everything under it is silent. That is
the font, not the mapping.

For a MIDI instrument, the velocity sent is worked out from the scaled volume by the same
arithmetic as for a note in the song, so a SoundFont plays the key the way the song would. The
keyboard is read on every MIDI channel.

A keyboard that speaks MIDI 2.0 is read in it, on macOS, and the toolbar says which protocol the
input speaks. Its 16-bit velocity, and the bend and controllers of a single note, reach a device
that takes MIDI 2.0 whole. Plugins and MIDI 1.0 devices get the MIDI 1.0 messages that say the
same, without what MIDI 1.0 cannot say, such as one note's bend. SoundFonts and samples play the
velocity in 7 bits.

Live notes get voices of their own: eight past the song's tracks (`replay::JAM_VOICES`), so
playing along never cuts off a note of the song. With the song stopped, the audio stream stays
open while an input is connected, because a live note needs something to play it. The player
simply renders with the song stopped. That stream plays the module as it was when opened, and
it is opened again when an instrument's settings change. The notes cross from the MIDI thread to
the audio thread through a fixed ring of atomics, with one writer and one reader, so neither side
ever waits.

Everything else the keyboard sends on a channel goes to the current instrument too: controllers
(mod wheel, the knobs and faders a controller maps to attack, cutoff and so on), pitch bend,
program changes and channel and key pressure. Like notes, they are moved onto the instrument's
own MIDI channel whatever channel they came in on. A sampled instrument has nowhere to take
them. A SoundFont takes them as General MIDI does, a CLAP plugin as the MIDI they are, and a VST3 plugin through its own MIDI
mapping, which is how vst3-host turns controllers and pitch bend into the plugin's parameters
and a program change into its program list. A program chosen on the keyboard stays for as long
as playback runs, so the instrument's next note does not send its own preset over it. It is not
written into the song. Clock and SysEx from the keyboard are not passed on.

*rec*, next to the picker, records as well: each key that goes down is entered at the cursor
with the current instrument, and the cursor steps down by the edit step, exactly as a typed note.
So it undoes like one. The note entered is the one that plays back what was heard: C-3 on key 48,
moved by *transpose*, and an octave higher on a MIDI instrument, where live notes play an octave
up. A key past the notes the module holds (63 in `MMD0`, 127 otherwise) is not entered. Chords
go in one note after another, down the track, not across tracks.

While the song plays with *follow* on, keys go into the block being played instead, on the line
nearest to when they were pressed. A chord goes across tracks: from the cursor's track, each key
takes the next one to the right that holds no other key. Everything between one time all keys are
up and the next is one undo. The song being played is a copy, so what is recorded is heard the
next time it is started. With *follow* off, keys go in at the cursor as above.

On a MIDI instrument of an `.rmed` song the key's velocity is recorded too, in 16 bits, times the
instrument's volume, whose place it takes. While the song plays so are the release, and bends,
controllers and pressure, each as long after its note as it was played, to the tick. They are the MIDI 2.0
events of [RMED §5.5.4](../spec/rmed-format.md), and a MIDI 1.0 keyboard's are scaled up into
them. Program changes are not recorded. A cell with events beside it has a dot at its right-hand end, which lists them when
pointed at. Deleting the cell's note deletes its events, typing another drops the recorded velocity, and
a cell with events alone is emptied the same way.

A click on the dot, or *events* beside the block's size, opens a window with the events of the cell at the
cursor. It follows the cursor. Each has how far into the line it is, the controller's number if it has one, and
its value: velocities from 0 to 127, the rest in per cent of their range, all kept in full resolution.
*add* puts in a new one at the start of the line, and 🗑 takes one away. A note has one velocity at most, and it stays at
the line's start. Dragging or typing one value is one undo.

Keys go down on the instrument current at that moment, and changing instrument while holding one
does not move it.

## New instruments

Samples load the way OctaMED SoundStudio's instrument loader loads them, in the formats its ARexx
reference names (`IN_SAVE` in `Help/App.guide`): raw, IFF 8SVX, AIFF and WAVE. MAUD is left
out, because it belonged to one Amiga sound card and nothing writes it now. `rocktamed::import`
reads:

| Format | What it takes |
| --- | --- |
| WAV | PCM at 8, 16, 24 and 32 bits, 32- and 64-bit float, extensible headers, the first `smpl` loop |
| AIFF, AIFC | PCM at 8 to 32 bits; AIFC uncompressed (`NONE`, `twos`, `sowt`) |
| IFF 8SVX, 16SV | 8- and 16-bit, the `VHDR` loop and the `NAME`; the first octave of a multi-octave sound; not Fibonacci-compressed |
| anything else | raw signed 8-bit, as OctaMED takes it |

The format is found from the file's first bytes, not its name. Everything comes in mono, with a
multichannel file mixed down. An 8-bit source stays 8-bit and anything wider becomes a 16-bit
instrument, so modern 16-, 24-bit and float samples keep their depth, down to 16 bits. The
sample rate is never converted, as in OctaMED, so a sample plays at its recorded pitch only on the
note whose Amiga period matches its rate. The instrument is named after the file, or after the
name an 8SVX gives itself. A loop the file marks becomes the instrument's loop, unless it is too
long for the loop fields to hold.

*+ sample…* above the instrument list loads into the first free slot, and *load sample…* in the
instrument window into the current one, replacing what it had. Either way the slot becomes the
current instrument, at full volume and with no transpose. *+ MIDI* makes the first free slot a
MIDI instrument on channel 1. *remove* empties the current slot — sample, settings and name — in
one undo.

## Audio output

*audio* in the toolbar picks where the editor plays. *system default* — the default — follows the
machine's own setting, read again each time playback starts, so changing it in the system
settings takes effect on the next play. Below it are every output device there is: on macOS the
CoreAudio devices Audio MIDI Setup lists, aggregate and multi-output devices and virtual ones like
BlackHole included, and on Linux ALSA's. The inputs are listed under them, greyed: nothing records
yet. Picking a device reopens a running stream on it, and reloads the plugins at its rate.

**level**, beside it, is how loud the editor plays, in dB, +6 by default and remembered once
moved. The mixer plays at the original's level, and that is quiet next to music on a Mac: over 76
corpus modules, 30 seconds each, the median loudness (RMS) is -21.3 dBFS, against roughly -14 to
-9 for commercial music. At +6 dB it is -15.3. Peaks pushed past -1.9 dBFS go through a soft
limiter, bent smoothly towards full scale and never past it, rather than clipped: at +6 dB that
is 1.6% of samples, in 55 of the 76 modules. It has no look-ahead, so it adds no latency. Only the
editor's live output is raised: `rocktamed-render` writes the original's level, which is what a
comparison with a recording of the original needs.

**echo**, before it, switches the echo a mixing-mode song asks for in its header
([RE log 15](../re/15-echo.md)). It is on by default, as in the original, takes effect while the
song plays, and is remembered. It changes neither the song nor a render; `rocktamed-play` takes
`--no-echo` for the same.

The pick is remembered by device id (`coreaudio:<UID>`, `alsa:<name>`), which survives a device
being plugged into another port. When it is not there at start, the editor plays on the default
and says so; the pick stays, for when the device is back.

## The instrument window

*instruments* in the toolbar, or `F2`, switches to it; *tracker*, or `F1`, back. The slots are
listed on the left, and the one picked there is the current instrument, the one typed notes get.
The window edits that one: its name (up to 39 characters), volume and transpose, and then
whatever its kind has. A SoundFont slot has its font and patch, a MIDI slot its channel and what it plays through
(above).

A sampled slot has the sample editor, in the manner of OctaMED's:

- The waveform, with the loop's ends marked. Dragging across it selects a range; a click puts an
  empty selection where a paste goes in.
- *cut*, *copy*, *paste* and *delete*. Paste replaces the selection, or goes in at it when it is
  empty, and converts between 8 and 16 bits. Each is one undo.
- The loop, in words as the file keeps it (two frames of an 8-bit sample, one of a 16-bit one):
  on or off, start and length, or *loop selection*, which makes the selected range the loop. Its
  two ends are also handles on the waveform: dragging one moves it, snapped to words and never
  closer than two words to the other, and a drag is one undo. An edit before the loop moves it with the
  sound, one inside it stretches it, and one across either end drops it.

Only mono 8- and 16-bit PCM is cut. Stereo, multi-octave and synthetic samples show their kind and
keep their settings editable; their data is left alone.

While a key plays the slot, a green line on the waveform shows where in the sample each voice
is, round the loop and all. The audio thread stores it once per callback, one atomic per live
voice, and the window redraws only while one is sounding.

Along the bottom is a keyboard of three octaves from the current octave. The mouse plays it, and so
do the tracker's piano rows (`ZSXDCVGBHNJM`, `QWERTYU`) while the window shows, with the number
keys picking the octave. They play the current slot, through whatever it plays through, without
entering anything into a block. A name being typed keeps its letters. The window keeps the audio
stream open while it shows, so a key sounds at once; the on-screen keys reach it through a ring of
their own beside the MIDI keyboard's, because each ring takes one writer.

## Snapshot tests

```
cargo test --features snapshot --bin rocktamed snapshot
```

A panel is rendered with wgpu by [egui_kittest](https://crates.io/crates/egui_kittest) into a
picture and compared against the one kept in `tests/snapshots/`; one that no longer matches fails
the test and leaves a `.diff.png` and a `.new.png` beside it (ignored by git). `UPDATE_SNAPSHOTS=1`
in front of the command writes the new picture where the old one no longer matches — after
looking at it. It is a feature rather than a dev-dependency, so a plain `cargo test` builds none of
it; [Dependencies](dependencies.md) has why it is here and how it is kept out of the way. So far: the SoundFont instrument's panel, every box switched on, playing the library's tiny
test font (`sf2::tiny_font`), since `assets/` is not in the repository. Narrowing its boxes by
forty points fails it on 48 655 pixels.

Pictures of the whole window, a few modules from `tracks/` on the tracker and instrument
screens, are drawn into `target/screens/` by an ignored test, to be looked at or published rather
than compared:

```
cargo test --release --features snapshot --bin rocktamed screens -- --ignored
```

The first picture showed what four rounds of describing the layout had not: egui's built-in font
has no ▾, which the recent-fonts button was labelled with and which drew as an empty box. It is
*Recent* now.

## What is not here

Editing the play sequence itself (only adding a block appends to it), and adding or removing
sequences and sections.

Editing while playing changes the module on screen, not the one being played: the transport hands
the player its own clone when playback starts. Stopping and starting again picks up the edits.
