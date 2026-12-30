<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# Instruments

Instruments live in the **instrument window**, `F2` from the tracker (`F1` goes back). The slots
are listed on the left; the one picked there is the **current instrument**, the one typed notes
get. The panel edits that slot: its name (up to 39 characters), volume and transpose, and then
whatever its kind is.

A slot can be one of four kinds. Add one with the buttons above the slot list:

| Kind | Added with | Plays |
| --- | --- | --- |
| Sample | *+ sample…* | the slot's own 8- or 16-bit sample, as in OctaMED |
| MIDI | *+ MIDI* | sends its notes on a MIDI channel to whatever *plays through* |
| SoundFont | *+ SoundFont…* | a patch from an `.sf2` or `.sf3` font |
| Plugin | *MIDI* slot set to *plugin* | a VST3 or CLAP instrument of the slot's own |

*remove* empties the current slot — sample, settings and name — in one undo.

Along the bottom of the window is a keyboard of three octaves from the current octave. The mouse
plays it, and so do the tracker's piano keys (`ZSXDCVGBHNJM`, `QWERTYU`) with the number keys
picking the octave; they play the current slot without entering anything into a block. The window
keeps the audio output open while it shows, so a key sounds at once. A MIDI keyboard plays the
same slot too (see [Making music](making-music.md)).

## Sample instruments

*+ sample…* loads into the first free slot, and *load sample…* in the panel into the current one,
replacing what it had. The file can be WAV (8- to 32-bit PCM or float), AIFF/AIFC, IFF 8SVX/16SV,
or raw signed 8-bit; the format is read from the file's first bytes, not its name. Everything
comes in mono, and an 8-bit source stays 8-bit while anything wider becomes 16-bit. The sample
rate is not converted, as in OctaMED: a sample plays at its recorded pitch on the note whose
Amiga period matches its rate. The slot is named after the file, at full volume and with no
transpose.

The panel is a sample editor:

- the waveform, with the loop's ends marked; drag across it to select a range, click to put an
  empty selection where a paste goes;
- *cut*, *copy*, *paste* and *delete* — paste replaces the selection or goes in at it, and
  converts between 8 and 16 bits; each is one undo;
- the loop: on or off, start and length, or *loop selection* to make the selected range the loop;
  the two ends are handles on the waveform that snap to words.

Only mono 8- and 16-bit PCM is cut; stereo, multi-octave and synthetic samples keep their
settings editable and their data alone. While a key plays the slot, a green line on the waveform
shows where in the sample each voice is.

## MIDI instruments

A MIDI instrument is a slot with a MIDI channel, 1 to 16: it plays no sample, and sends its notes
on that channel instead. What is on the other end is picked under **plays through**:

- **nothing** — the notes go nowhere, as from an Amiga with nothing on its serial port.
- **MIDI output** — a device on a MIDI output port: a synth on a cable, a hardware module, or
  another program listening on a virtual port. The window lists the ports when the menu opens.
  **bank select** sends controller 0 before each program change on the slot's channel; **send
  patch** sends the bank and program at once so the patch can be heard before a note asks for it.
  A build with MIDI output also puts up a port of its own, *Rocktamed*, for other programs to
  listen to. A port that speaks MIDI 2.0 is sent MIDI 2.0, any other MIDI 1.0, and the window says
  which.
- **plugin** — a VST3 or CLAP plugin of the slot's own; two slots never share an instance.

A destination plays what arrives on its slot's channel, because that is all a MIDI stream says:
two MIDI slots on one channel hear each other's notes, and the window warns when they share one.
The instrument's **preset** is a number from 1 to 128, one more than the program change sent.

The slot's channel, preset, hold, decay and finetune are the module's; what it plays through, the
SoundFont panel's settings and the plugin's state are the song's `.rmed`.

### Plugins

Built with `vst3` and/or `clap`, the instrument panel has *scan plugins*. Scanning loads each
plugin to read it, takes a while, and runs in helper processes so a crashing plugin cannot take
the editor with it. The result is kept, and picked from the slot's list; *rescan* after installing
new plugins. A plugin loads at the output device's rate and plays the slot's MIDI channel.

Once loaded, the panel has:

- **open GUI / close GUI** — the plugin's own window, one at a time;
- **stop sound** — silences it at once (all notes off, all sound off);
- **patch** — a VST3 plugin's own programs and `.vstpreset` files, browsed with ◀/▶ or a list,
  read on load and again with *reread*; a CLAP plugin keeps its presets in its own window.

The patch picked and the sound shaped in the plugin's window are saved with the song and given
back when it opens. A plugin that is not installed is named when the song opens, its slot stays
silent, and the song keeps all it had for it. A song's MIDI dumps (command `10`) reach every
plugin, whole, `F0` to `F7`.

## SoundFont instruments

A SoundFont instrument is a slot of its own kind beside samples and MIDI: it plays a patch from
an `.sf2` or `.sf3` file, mixed with the samples. It is not a MIDI instrument and has no channel,
so any number of them play side by side, each its own font or the same one. In the module the slot
is empty; OctaMED would play the song without it.

*+ SoundFont…* asks for the font and starts at its first patch, named after the font. A font file
is read once however many slots play it; each slot has a synth of its own. The panel, laid out
after Polyphone's plugin, holds:

- **Gain** in dB, and **Open…** with the last five fonts opened;
- the patches by bank, program and name, down the left;
- **Tuning** — reference pitch (A4 400–480 Hz) and the instrument's transposition;
- **Velocity** — a curve from harder to softer, and the instrument's volume that velocity is made
  from;
- **Temperaments** — on or off, a temperament and its tonality;
- **Reverb** and **Chorus** — on or off, with their levels and settings;
- **Panic**, which silences everything at once.

Every SoundFont in the song is also a MIDI **output** inside the editor: it appears in the *output*
list of any MIDI instrument that plays through *MIDI output*, so a MIDI instrument written for a
synth on a cable can play a font at the pitch it was written at. *add a SoundFont…* there brings in
another. The patch picked in its panel is also the preset the song sends.

SoundFonts are never inside a song: it keeps each font's name, place, size and checksum. A font
that has moved is looked for by name where fonts are kept, and taken only if its size and checksum
match; failing that, *find it…* in the panel names the file, for every slot that plays it, and the
patches stay as they are.
