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
DH0:OctaMEDPlayer "DH2:octamed_test.med"
Echo >DH0:EXITED "octamed returned"
```

Passing the module on the command line is the whole trick: no file requester has to be driven, so
loading a specific module needs no input at all. The quotes are not decoration — AmigaDOS splits
arguments on spaces, and plenty of these files have spaces in their names.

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

## Not the editor: the player

The editor was the obvious thing to run, and it is a dead end for an unattended comparison.

It starts fine — the Main Control window, the instrument list, `Chip: 1911304 Fast: 1152`,
`- Stopped -` — but the CU Amiga release opens a copyright requester over it with a single
`Proceed` button, and nothing plays until that is dismissed. `Return`, `Escape`, keypad `Enter`
and `P` all leave it sitting there; it wants a click on the gadget.

**Keystrokes reach the Amiga. Mouse clicks do not reach FS-UAE at all.** Both halves of that were
tested rather than assumed:

- Typing `Echo >DH0:TYPED hello` into a bare AROS shell and pressing Return made `TYPED` appear on
  the host. The keyboard path works end to end.
- `F12` opens FS-UAE's own menu, so synthetic keys reach the emulator as well as the Amiga.
- A click at the `Proceed` gadget's screen position, tried through both System Events and
  `cliclick`, left the Amiga pointer parked in the corner where it started. Turning the input grab
  off (`keyboard_input_grab = 0`, `automatic_input_grab = 0`) and switching on `mouse_integration`
  changed nothing: the pointer never moved.

So the editor cannot be driven unattended on this setup, and the answer is not to drive it.
**`OctaMEDPlayer` plays from the command line** — `OctaMEDPlayer <song>` loads the song and starts
playing immediately, per its own guide — with no window, no requester and nothing to click. It
ships inside the distribution as `OctaMEDPlayer/OctaMEDPlayer.lha`, which `emu/run.sh` unpacks
into the boot volume with the host's `lha`; it is not kept in this repository, which has no licence
to carry it.

That is also the better thing to be comparing against. It is the same author's replay of the same
formats — the guide lists `MMD0` through `MMD3`, mixing mode included — without an editor's worth
of user interface between the module and Paula.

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

**Superseded.** `emu/run.sh` now has FS-UAE's own OpenAL write the WAV, with no loopback device
and no system setting touched: [29](29-original-verification.md). What follows is how it was done
before.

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

`emu/run.sh --record out.wav` does the whole chain: it saves the current output device, switches
to BlackHole, records, and switches back on the way out — including when the run fails.
`switchaudio-osx` supplies the switching (`brew install switchaudio-osx`); without it the script
refuses to record rather than quietly capturing silence from the wrong device.

Three details that each cost a silent take:

- **`-nostdin`.** A backgrounded `ffmpeg` that inherits the shell's stdin sees EOF and exits
  immediately.
- **`|| true` after the device lookup.** `ffmpeg -list_devices` exits non-zero *after* printing the
  list, and under `set -o pipefail` that killed the script before it recorded anything.
- **Record from the emulator's launch, not from the end of the boot.** The player starts as soon
  as AROS reaches it and there is no way to ask when that was, so the recording covers the boot
  too. The silence at the head is where the boot went, and trimming it is how a comparison finds
  the first note.

Two more that surfaced later, after a `coreaudiod` restart, and both are handled by `run.sh` now:

- **Unity gain, both ways.** The restart brought BlackHole back with its output slider at 31% and
  the input at 27%, and together those cost about 60 dB: a host tone recorded back at −70 dB. With
  both pinned to 100 for the length of the run — and put back afterwards — a tone at −21.1 dB comes
  back at −21.1 dB. A loopback not at unity makes every level comparison through it meaningless,
  so the script does not leave it to chance.
- **A bigger audio buffer** (`audio_buffer_target_size = 150`, from the default 40 ms). An
  underrun can leave FS-UAE's OpenAL stream stopped, and a capture that goes quiet halfway through
  looks exactly like a song that stopped. `compare` flags either side falling silent while the
  other still sounds, which is how the dead loopback was noticed.

A capture of `octamed_test.med` comes out at `mean_volume: -13.8 dB`, `max_volume: -1.3 dB`: real
music, from the original player, on the host's disk.

## Capturing what it sends

`emu/run.sh --midi out.bin` records every byte the Amiga sends out of its serial port, which is
where `Player_midi` puts MIDI. FS-UAE listens on a TCP socket for it; the details, and what else
arrives on that port, are in [25](25-midi-capture.md).

## Permissions this needs on macOS

Both are per-application, granted in System Settings → Privacy & Security:

- **Screen Recording**, for `--shot`. Without it `screencapture` fails with
  `could not create image from display`. `--shot` takes the whole screen rather than a rectangle
  around the emulator: `screencapture -R` uses a coordinate space that is not the main display's
  once there is more than one display, and finding the window instead needs the very permission
  the screenshot does not.
- **Accessibility**, for anything that types into the emulator. Without it every keystroke fails
  with `osascript is not allowed to send keystrokes. (1002)`. The permission belongs to the
  application that spawns the shell — here `/Applications/Claude.app`, not Terminal.

Neither is needed for a capture: `run.sh` drives the emulator entirely through the
Startup-Sequence, and only `--shot` wants Screen Recording.

## Status

The harness works end to end: FS-UAE boots AROS from the bundled ROM, mounts the distribution and
a module directory, OctaMEDPlayer loads a module named on its command line and plays it, and the
audio lands on the host as a WAV file. One command, no interaction:

```
emu/run.sh --dist /path/to/Soundstudio --module octamed_test.med --record amiga.wav
```

What that turned up is in [23 — Timing, measured against the original](23-timing.md).
