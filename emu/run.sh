#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
#
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Run OctaMED SoundStudio under FS-UAE with a module already loaded, and optionally record what
# it plays. See docs/src/re/22-emulation.md for what each step is for and what it proves.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
dist=""
modules=""
module=""
boot=10
seconds=20
record=""
shot=""
midi=""
dry=0
fast=()

usage() {
    cat <<'USAGE'
usage: emu/run.sh --dist DIR [options]

  --dist DIR       the OctaMED SoundStudio distribution (the directory holding ./OctaMED)
  --modules DIR    directory of .med files, mounted as DH2: (default: ./tracks)
  --module NAME    module inside --modules to play, as OctaMEDPlayer's command line argument
  --boot N         seconds to allow for AROS to boot and OctaMED to start (default 10)
  --seconds N      seconds to play/record once started (default 20)
  --record FILE    record the emulator's audio to FILE, a 48 kHz stereo WAV
  --fast           an 68040 as fast as the host allows: the A1200 cannot mix 30 tracks in time
  --shot FILE      screenshot the screen after boot (needs Screen Recording)
  --midi FILE      record every byte the Amiga sends out of its serial port, which is where
                   Player_midi puts MIDI (docs/src/re/18-midi-pass.md)
  --dry-run        print what would run, touch nothing
USAGE
}

while [ $# -gt 0 ]; do
    case "$1" in
        --dist) dist="$2"; shift 2 ;;
        --modules) modules="$2"; shift 2 ;;
        --module) module="$2"; shift 2 ;;
        --boot) boot="$2"; shift 2 ;;
        --seconds) seconds="$2"; shift 2 ;;
        --record) record="$2"; shift 2 ;;
        --shot) shot="$2"; shift 2 ;;
        --midi) midi="$2"; shift 2 ;;
        --fast) fast=(--amiga_model=A4000/040 --uae_cpu_speed=max); shift ;;
        --dry-run) dry=1; shift ;;
        -h|--help) usage; exit 0 ;;
        *) echo "unknown argument: $1" >&2; usage >&2; exit 2 ;;
    esac
done

[ -n "$dist" ] || { echo "--dist is required" >&2; exit 2; }
[ -f "$dist/OctaMED" ] || { echo "no OctaMED in $dist" >&2; exit 2; }
modules=${modules:-$here/../tracks}
[ -d "$modules" ] || { echo "no module directory $modules" >&2; exit 2; }

# OctaMEDPlayer rather than the editor: it plays from the command line, so the run needs no input
# at all. It ships inside the distribution as an LHA archive, and is unpacked into the boot volume
# here rather than being kept in this repository, which has no licence to carry it.
archive="$dist/OctaMEDPlayer/OctaMEDPlayer.lha"
[ -f "$archive" ] || { echo "no OctaMEDPlayer archive in $dist" >&2; exit 2; }
if [ ! -f "$here/dh0/OctaMEDPlayer" ]; then
    command -v lha > /dev/null || { echo "lha is needed to unpack OctaMEDPlayer: brew install lhasa" >&2; exit 2; }
    (cd "$here/dh0" && lha -xq "$archive" OctaMEDPlayer)
fi

# OctaMED is started with the module on its command line, so no requester has to be driven to
# get one loaded. An empty MODULE leaves OctaMED with no song, which is what the boot test wants.
argument=""
if [ -n "$module" ]; then
    [ -f "$modules/$module" ] || [ "${allow_missing:-0}" = 1 ] || { echo "no module $modules/$module" >&2; exit 2; }
    # AmigaDOS splits on spaces like any shell, and plenty of these files have spaces in them.
    argument="\"DH2:$module\""
fi

# The cask puts the emulator in an application bundle with OpenAL Soft of its own, whose wave
# driver writes the recording. A fs-uae on the PATH may be linked to the system's OpenAL, which
# ignores ALSOFT_CONF and records nothing, so the bundle is preferred where it is installed.
emulate=/Applications/FS-UAE.app/Contents/MacOS/fs-uae
if [ ! -x "$emulate" ]; then
    emulate=$(command -v fs-uae || echo /Applications/FS-UAE.app/Contents/MacOS/fs-uae)
fi

# Every run boots from a copy of dh0 of its own, so that several can go at once.
work=$(mktemp -d "${TMPDIR:-/tmp}/rocktamed-emu.XXXXXX")
trap 'rm -rf "$work"' EXIT

# FS-UAE plays through the OpenAL Soft in its bundle, and that has a driver that writes what it
# plays to a WAV file. No loopback device, no system setting touched, nothing to put back.
if [ -n "$record" ]; then
    cat > "$work/alsoft.conf" <<CONF
[general]
drivers = wave
frequency = 48000
channels = stereo
sample-type = int16
stereo-encoding = basic
[wave]
file = $work/out.wav
CONF
    export ALSOFT_CONF="$work/alsoft.conf"
fi

# MIDI capture: FS-UAE can put Paula's UART on a TCP socket, and it is the listening end, so the
# emulator is told where to listen and a reader connects once it is up.
midi_port=21573
serial=()
if [ -n "$midi" ]; then
    serial=("--serial_port=tcp://127.0.0.1:$midi_port")
fi

command=("$emulate" "$here/octamed.fs-uae"
    "--hard_drive_0=$work/dh0"
    "--hard_drive_1=$dist"
    "--hard_drive_2=$modules"
    ${fast[@]+"${fast[@]}"}
    ${serial[@]+"${serial[@]}"})

if [ "$dry" = 1 ]; then
    printf 'startup-sequence would load: %s\n' "${argument:-(nothing)}"
    printf '%q ' "${command[@]}"
    printf '\n'
    exit 0
fi

mkdir -p "$work/dh0/S"
cp "$here/dh0/OctaMEDPlayer" "$work/dh0/"
line=$(printf '%s' "$argument" | sed 's/[&|\\]/\\&/g')
sed "s|MODULE|$line|" "$here/dh0/S/Startup-Sequence.in" > "$work/dh0/S/Startup-Sequence"

"${command[@]}" > "$work/fs-uae.out" 2>&1 &
emulator=$!

reader=""
if [ -n "$midi" ]; then
    # Keep trying until the emulator is listening, then keep whatever it sends.
    (
        # -d: never read stdin. Without it macOS's nc sees EOF on /dev/null and hangs up at
        # once — FS-UAE logs "connection accepted" and "disconnect" together, and the capture is
        # empty.
        # Appending, from a file emptied once: a connection that drops and is made again must
        # not wipe what the first one caught.
        : > "$midi"
        until nc -d 127.0.0.1 "$midi_port" >> "$midi" 2>/dev/null; do
            sleep 0.5
            kill -0 "$emulator" 2>/dev/null || exit 0
        done
    ) &
    reader=$!
fi

cleanup() {
    kill $emulator 2>/dev/null || true
    [ -n "$reader" ] && kill "$reader" 2>/dev/null
    pkill -f "nc -d 127.0.0.1 $midi_port" 2>/dev/null || true
    rm -rf "$work"
    return 0
}
trap cleanup EXIT

sleep "$boot"
[ -f "$work/dh0/STARTED" ] || echo "warning: the Startup-Sequence left no STARTED marker" >&2

if [ -n "$shot" ]; then
    osascript -e 'tell application "System Events" to set frontmost of process "fs-uae" to true' || true
    sleep 1
    # The whole screen, not a rectangle around the window: screencapture's -R is in a coordinate
    # space that is not the main display's on a multi-display desktop, and asking the window
    # server where the window is needs the Accessibility permission a screenshot does not.
    screencapture -x -o "$shot"
fi

sleep "$seconds"

# The recording covers the boot as well as the music: the player starts as soon as AROS reaches
# it, and there is no way to ask when that was. The silence at the head is where the boot went.
if [ -n "$record" ]; then
    kill "$emulator"
    wait "$emulator" 2>/dev/null || true
    [ -s "$work/out.wav" ] || { cat "$work/fs-uae.out" >&2; echo "nothing was recorded" >&2; exit 3; }
    mv "$work/out.wav" "$record"
fi
