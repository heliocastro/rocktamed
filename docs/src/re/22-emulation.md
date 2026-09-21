<!--
SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>

SPDX-License-Identifier: GPL-3.0-or-later
-->

# 22 — Running the original under emulation

Every claim in this log so far comes from reading the binaries or from rendering the corpus.
Neither compares Rocktamed against OctaMED itself, which is the one check that can find a mistake
both of those share. This entry sets up the comparison: OctaMED SoundStudio running under FS-UAE,
started without a human touching it.

## The machine

```
brew install --cask fs-uae     # 3.2.35 here
```

**No Kickstart ROM is needed.** FS-UAE carries the AROS m68k replacement ROM inside its own data
file — `aros-amiga-m68k-rom.bin` and `aros-amiga-m68k-ext.bin`, in
`/opt/homebrew/share/fs-uae/fs-uae.dat` — and falls back to it when `~/Documents/FS-UAE/Kickstarts`
is empty, which it is here. AROS turned out to run SoundStudio without complaint, so no copyrighted
ROM image and no Workbench installation are part of this setup. A real Kickstart would be a better
reference, and is the first thing to try if anything below behaves oddly; it has to come from a
licence the user owns, such as Amiga Forever.

The distribution itself is disk two of the CU Amiga cover-disk release and says so:
`S/Startup-sequence` prints "You cannot boot directly from this disk", and `c/` holds only `assign`
and `copy`. It is a data disk, not a system, which is why the boot volume below is ours.

## Booting without a keyboard

The emulator is driven entirely from a Startup-Sequence, because keystrokes into the emulator
window need macOS Accessibility permission and a repeatable run should not need it at all.

Three volumes ([`emu/octamed.fs-uae`](https://github.com/heliocastro/rocktamed/blob/main/emu/octamed.fs-uae)):

| Volume | What it is | Mode |
| --- | --- | --- |
| `DH0:` | `emu/dh0` in this repository: a Startup-Sequence and nothing else | read-write |
| `DH1:` | the SoundStudio distribution | **read-only** |
| `DH2:` | a directory of `.med` modules | **read-only** |

`DH0:` being a host directory is what makes the run observable: anything the Amiga writes there
appears on the host immediately, so the Startup-Sequence can report progress without a screen.

```
; emu/dh0/S/Startup-Sequence
FailAt 100
Echo >DH0:STARTED "startup-sequence ran"
DH1:OctaMED "DH2:Zoom In.med"
Echo >DH0:EXITED "octamed returned"
```

Passing the module on OctaMED's command line is the whole trick: no file requester has to be
driven, so loading a specific module needs no input at all. The quotes are not decoration —
AmigaDOS splits arguments on spaces, and plenty of these files have spaces in their names.

**The AROS ROM has almost no `C:` commands.** A probe Startup-Sequence asking for `Version`,
`Assign`, `Which` and `List` got `object not found` from every one of them; `Echo` and `FailAt`
work because the ROM shell has them built in. An earlier version of this script began with
`Assign LIBS: DH1:libs ADD`, which silently did nothing — and OctaMED started anyway, so it finds
what it needs without the assign. `FailAt 100` is there so a missing command cannot abort the
script.

That also rules out the obvious way to drive the program. OctaMED has a large ARexx port —
`Help/App.guide` documents `PL_PLAYSONG`, `PL_GETPLAYSTATE` and a hundred more — but ARexx needs
`rexxsyslib.library` and `RexxMast`, and this AROS has neither, so playback cannot be triggered
from the Amiga side.

```
emu/run.sh --dist /path/to/Soundstudio --module "Zoom In.med" --shot boot.png
emu/run.sh --dist /path/to/Soundstudio --dry-run     # prints the fs-uae command, touches nothing
```

`run.sh` writes the Startup-Sequence from its `.in` template, clears the markers, starts FS-UAE
with the two outside paths as command-line overrides, and tears the emulator down on exit.

## What it does

AROS boots, runs the Startup-Sequence, and OctaMED SoundStudio comes up: the Main Control window,
the instrument list, and the status line reading `Chip: 1911304 Fast: 1152` and `- Stopped -`.

Two things worth recording, both found by running it:

- **`STARTED` and `EXITED` both appear within a second, while OctaMED is still on screen.** It
  detaches from the shell rather than holding it, so the markers say the Startup-Sequence ran to
  the end — not that OctaMED finished. Waiting on `EXITED` to mean "the program quit" would be
  wrong.
- **The distribution opens a requester before anything else**, the CU Amiga cover-disk copyright
  notice, with a single `Proceed` button. Nothing plays until it is dismissed, which is the one
  place a keystroke is unavoidable.

From `Help/PCKS.guide`, node `key_ot`, the keys that matter afterwards:

| Key | What |
| --- | --- |
| `Shift-Alt-Space` | play song |
| `Alt-Space` | continue block |
| `Space` | stop |

## Capturing what it plays

FS-UAE has no WAV dump. Its option list has `sound_output`, `sound_filter`, `sound_frequency` and
the rest of the UAE audio settings, but nothing that writes a file, and the WinUAE facilities that
do — the sample ripper, the module ripper — dump individual Paula samples rather than the mix.
macOS has no system-audio capture of its own either: `screencapture -g` records the default
*input*, and `ffmpeg -f avfoundation` can only open real input devices.

So the emulator's output has to be routed through a loopback device:

```
brew install --cask blackhole-2ch
sudo killall coreaudiod            # CoreAudio only sees a new HAL driver after this
```

Then set the system's **default output** to BlackHole 2ch — FS-UAE plays through Apple's OpenAL,
which follows the default output device and has no device option of its own — and record its input
side:

```
ffmpeg -f avfoundation -i ":<index of BlackHole>" -t 20 -ac 2 -ar 44100 -c:a pcm_s16le out.wav
```

`emu/run.sh --record out.wav` does the lookup and the recording; `--play` sends `Return` to the
requester and then `Shift-Alt-Space`.

## Permissions this needs on macOS

Both are per-application, granted in System Settings → Privacy & Security:

- **Screen Recording**, for `--shot`. Without it `screencapture` fails with
  `could not create image from display`. `--shot` takes the whole screen rather than a rectangle
  around the emulator: `screencapture -R` uses a coordinate space that is not the main display's
  once there is more than one display, and finding the window instead needs the very permission
  the screenshot does not.
- **Accessibility**, for `--play`. Without it every keystroke fails with
  `osascript is not allowed to send keystrokes. (1002)`, and the requester cannot be dismissed.

Neither is needed to boot the emulator and see the Startup-Sequence markers appear.

## Status

Verified by running it: the emulator boots AROS from the bundled ROM, mounts the distribution and
the module directory, and OctaMED SoundStudio starts with a module named on its command line. That
is the harness.

Not yet done: the comparison itself. It needs the requester dismissed and `Shift-Alt-Space` sent,
which waits on Accessibility, and a recording, which waits on `coreaudiod` picking up BlackHole.
Until a capture exists there is nothing to compare, and nothing here should be read as saying the
replay agrees with the original.
