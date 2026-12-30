<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# Playing and rendering

## In the editor

**audio** in the toolbar picks where the editor plays. *system default* follows the machine's own
setting; below it are every output device there is. The pick is remembered, and when the device is
not there the editor plays on the default and says so.

**level**, beside it, is how loud the editor plays, in dB (+6 by default and remembered once
moved). Peaks pushed past full scale go through a soft limiter rather than clipping. Only the
editor's live output is raised: `rocktamed-render` writes the original's level.

**echo** switches the echo a mixing-mode song asks for; it is on by default, as in the original,
and takes effect while the song plays.

**MIDI in** picks a MIDI input for a keyboard, and remembers it. **rec** records its keys into the
block ([Making music](making-music.md)). **transpose** adds semitones to every key the keyboard
plays.

## Recording a take

A hardware synth plays in the room, not in the song's render. A **take** puts it in the song:
**take** in the toolbar picks an audio input and arms it. The next time the song plays from its
start, the input is recorded alongside it; when playback stops the take is written beside the song
as `<song>.take.wav` (16-bit stereo at the input's rate). Only a song played from its start records
one; started anywhere else, the status line says so.

**monitor** plays that input through the editor's output with the song, so the input is heard
where everything else is. It keeps a cushion of about 20 ms against the two devices' clocks
drifting apart. While it is on, the output stream stays open with nothing playing.

A song with a take plays with it when played from its start; **mute** in the menu leaves it out.
The take menu's **offset**, in milliseconds (kept in the song), mixes the take earlier to line it
up with the song: a recording lags by the way out and back in, and the offset is set by ear.

## `rocktamed-play`

```
rocktamed-play song.rmed
rocktamed-play song.rmed --no-echo
```

Plays a song through the default audio device, with the echo as the original plays it unless
`--no-echo` is given. Built with the `audio` feature.

## `rocktamed-render`

```
rocktamed-render song.rmed out.wav [seconds] [--loop] [--no-take]
rocktamed-render song.rmed out.flac [seconds]     # with --features flac
rocktamed-render song.rmed out.mid [seconds]
```

The format follows the extension:

| Extension | What is written |
| --- | --- |
| `.wav` | 16-bit PCM stereo, 44.1 kHz; needs no dependency |
| `.flac` | FLAC, needs the `flac` feature |
| `.mid` | a Standard MIDI File of the song's MIDI stream |

`seconds` defaults to 30. `--loop` plays the song round again at its end instead of stopping.
An `.rmed` plays through the fonts and plugins it names; `--no-take` leaves a recorded take out of
the mix.

To play the song's MIDI instruments through one font or plugin instead of the song's own, name it:

```
rocktamed-render song.rmed out.wav 60 --sf2 font.sf2
rocktamed-render song.rmed out.wav 60 --vst3 "/Library/Audio/Plug-Ins/VST3/Synth.vst3"
rocktamed-render song.rmed out.wav 60 --clap Synth.clap
```

These need the matching feature (`sf2`, `vst3`, `clap`) and play all the song's MIDI instruments
through the one named, by channel. Without any of them, an `.rmed` uses the fonts and plugins the
song names.
