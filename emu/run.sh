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
boot=25
seconds=20
record=""
shot=""
play=0
dry=0

usage() {
    cat <<'USAGE'
usage: emu/run.sh --dist DIR [options]

  --dist DIR       the OctaMED SoundStudio distribution (the directory holding ./OctaMED)
  --modules DIR    directory of .med files, mounted as DH2: (default: ./tracks)
  --module NAME    module inside --modules to load, as OctaMED's command line argument
  --boot N         seconds to wait for AROS to boot and OctaMED to start (default 25)
  --seconds N      seconds to play/record once started (default 20)
  --play           dismiss the startup requester and press play (needs Accessibility)
  --record FILE    record the emulator's audio to FILE (needs BlackHole as the default output)
  --shot FILE      screenshot the screen after boot (needs Screen Recording)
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
        --play) play=1; shift ;;
        --dry-run) dry=1; shift ;;
        -h|--help) usage; exit 0 ;;
        *) echo "unknown argument: $1" >&2; usage >&2; exit 2 ;;
    esac
done

[ -n "$dist" ] || { echo "--dist is required" >&2; exit 2; }
[ -f "$dist/OctaMED" ] || { echo "no OctaMED in $dist" >&2; exit 2; }
modules=${modules:-$here/../tracks}
[ -d "$modules" ] || { echo "no module directory $modules" >&2; exit 2; }

# OctaMED is started with the module on its command line, so no requester has to be driven to
# get one loaded. An empty MODULE leaves OctaMED with no song, which is what the boot test wants.
argument=""
if [ -n "$module" ]; then
    [ -f "$modules/$module" ] || [ "${allow_missing:-0}" = 1 ] || { echo "no module $modules/$module" >&2; exit 2; }
    # AmigaDOS splits on spaces like any shell, and plenty of these files have spaces in them.
    argument="\"DH2:$module\""
fi

command=(fs-uae "$here/octamed.fs-uae"
    "--hard_drive_1=$dist"
    "--hard_drive_2=$modules")

if [ "$dry" = 1 ]; then
    printf 'startup-sequence would load: %s\n' "${argument:-(nothing)}"
    printf '%q ' "${command[@]}"
    printf '\n'
    exit 0
fi

sed "s|MODULE|$argument|" "$here/dh0/S/Startup-Sequence.in" > "$here/dh0/S/Startup-Sequence"
rm -f "$here/dh0/STARTED" "$here/dh0/EXITED" "$here"/dh0/*.uaem

"${command[@]}" > "$here/dh0/fs-uae.out" 2>&1 &
emulator=$!
trap 'kill $emulator 2>/dev/null || true' EXIT

sleep "$boot"
[ -f "$here/dh0/STARTED" ] || echo "warning: the Startup-Sequence left no STARTED marker" >&2

if [ -n "$shot" ]; then
    osascript -e 'tell application "System Events" to set frontmost of process "fs-uae" to true' || true
    sleep 1
    # The whole screen, not a rectangle around the window: screencapture's -R is in a coordinate
    # space that is not the main display's on a multi-display desktop, and asking the window
    # server where the window is needs the Accessibility permission a screenshot does not.
    screencapture -x -o "$shot"
fi

if [ "$play" = 1 ]; then
    # Proceed through the distribution's copyright requester, then Shift-Alt-Space, which is
    # "Play song" (Help/PCKS.guide, node key_ot).
    osascript -e 'tell application "System Events" to set frontmost of process "fs-uae" to true'
    sleep 1
    osascript -e 'tell application "System Events" to key code 36'
    sleep 1
    osascript -e 'tell application "System Events" to key code 49 using {shift down, option down}'
fi

if [ -n "$record" ]; then
    device=$(ffmpeg -hide_banner -f avfoundation -list_devices true -i "" 2>&1 |
        awk '/AVFoundation audio devices/,0' | grep -i blackhole | head -1 |
        sed -E 's/.*\[([0-9]+)\].*/\1/')
    [ -n "$device" ] || { echo "no BlackHole input device; see docs/src/re/22-emulation.md" >&2; exit 3; }
    ffmpeg -hide_banner -loglevel error -f avfoundation -i ":$device" \
        -t "$seconds" -ac 2 -ar 44100 -c:a pcm_s16le -y "$record"
else
    sleep "$seconds"
fi

if [ "$play" = 1 ]; then
    osascript -e 'tell application "System Events" to key code 49' || true
fi
