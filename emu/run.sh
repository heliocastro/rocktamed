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
midi=""
dry=0

usage() {
    cat <<'USAGE'
usage: emu/run.sh --dist DIR [options]

  --dist DIR       the OctaMED SoundStudio distribution (the directory holding ./OctaMED)
  --modules DIR    directory of .med files, mounted as DH2: (default: ./tracks)
  --module NAME    module inside --modules to play, as OctaMEDPlayer's command line argument
  --boot N         seconds to wait for AROS to boot and OctaMED to start (default 25)
  --seconds N      seconds to play/record once started (default 20)
  --record FILE    record the emulator's audio to FILE (needs BlackHole as the default output)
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
    command -v lha > /dev/null || { echo "lha is needed to unpack OctaMEDPlayer: brew install lha" >&2; exit 2; }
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

# FS-UAE plays through Apple's OpenAL, which follows the system default output device and has
# no device option of its own, so recording means making BlackHole the default for the duration.
# The old device is put back on the way out, including when the run fails.
restore=""
restore_input=""
volumes=""
# The devices to go back to are also written down, so that a run killed before it could put them
# back does not make the next run take BlackHole for the user's own device and "restore" it.
saved="${TMPDIR:-/tmp}/rocktamed-audio-restore"
if [ -n "$record" ] && command -v SwitchAudioSource > /dev/null; then
    if [ -s "$saved" ]; then
        { read -r restore; read -r restore_input; } < "$saved"
        echo "run.sh: an earlier run did not restore audio; will restore $restore / $restore_input" >&2
    else
        restore=$(SwitchAudioSource -c -t output)
        restore_input=$(SwitchAudioSource -c -t input)
        printf '%s\n%s\n' "$restore" "$restore_input" > "$saved"
    fi
    SwitchAudioSource -t output -s "BlackHole 2ch" > /dev/null
    SwitchAudioSource -t input -s "BlackHole 2ch" > /dev/null
    # Unity gain both ways, or the recording is quieter than what played by however far the two
    # sliders happen to be down. They come back from a coreaudiod restart at whatever it likes —
    # 31% and 27% once — and that cost 60 dB. Levels measured through a loopback that is not at
    # unity are not evidence of anything.
    volumes=$(osascript -e 'set v to get volume settings' \
        -e 'return (output volume of v as text) & " " & (input volume of v as text)')
    osascript -e 'set volume output volume 100' -e 'set volume input volume 100'
elif [ -n "$record" ]; then
    current=$(system_profiler SPAudioDataType 2>/dev/null |
        grep -B 20 "Default Output Device: Yes" | grep -E "^ {8}[A-Za-z].*:$" | tail -1 |
        sed 's/[[:space:]]*//; s/:$//')
    case "$current" in
        BlackHole*) ;;
        *) echo "default output is \"$current\", not BlackHole: FS-UAE will play somewhere else." >&2
           echo "install switchaudio-osx, or change it by hand in Sound settings." >&2
           exit 3 ;;
    esac
fi

# MIDI capture: FS-UAE can put Paula's UART on a TCP socket, and it is the listening end, so the
# emulator is told where to listen and a reader connects once it is up.
midi_port=21573
serial=()
if [ -n "$midi" ]; then
    serial=("--serial_port=tcp://127.0.0.1:$midi_port")
fi

command=(fs-uae "$here/octamed.fs-uae"
    "--hard_drive_1=$dist"
    "--hard_drive_2=$modules"
    ${serial[@]+"${serial[@]}"})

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
    if [ -n "$volumes" ]; then
        read -r out_volume in_volume <<< "$volumes"
        osascript -e "set volume output volume $out_volume" -e "set volume input volume $in_volume" || true
    fi
    [ -n "$restore" ] && SwitchAudioSource -t output -s "$restore" > /dev/null 2>&1
    [ -n "$restore_input" ] && SwitchAudioSource -t input -s "$restore_input" > /dev/null 2>&1
    [ -n "$restore" ] && rm -f "$saved"
    return 0
}
trap cleanup EXIT

# The recording covers the boot as well as the music: the player starts as soon as AROS reaches
# it, and there is no way to ask when that was. The silence at the head is where the boot went,
# and trimming it is how a comparison finds the first note.
recorder=""
if [ -n "$record" ]; then
    device=$(ffmpeg -hide_banner -f avfoundation -list_devices true -i "" 2>&1 |
        awk '/AVFoundation audio devices/,0' | grep -i blackhole | head -1 |
        sed -E 's/.*\[([0-9]+)\].*/\1/') || true   # ffmpeg exits non-zero after listing devices
    [ -n "$device" ] || { echo "no BlackHole input device; see docs/src/re/22-emulation.md" >&2; exit 3; }
    # 48 kHz because that is what BlackHole and FS-UAE both run at; resampling twice would put a
    # filter of our own on top of the one we are trying to measure.
    #
    # -nostdin: a backgrounded ffmpeg that reads the shell's stdin sees EOF and quits at once.
    #
    # -use_wallclock_as_timestamps with aresample=async=1: without them this capture silently
    # drops about a fifth of its frames, and a recording that is 0.8x as long as what it recorded
    # makes every tempo measured through it 25% wrong. A ten-second tone played into the device
    # comes back as 9.94 s with these and 7.96 s without.
    ffmpeg -hide_banner -nostdin -loglevel error -use_wallclock_as_timestamps 1 \
        -f avfoundation -i ":$device" -af "aresample=async=1:first_pts=0" \
        -t "$((boot + seconds))" -ac 2 -ar 48000 -c:a pcm_s16le -y "$record" &
    recorder=$!
fi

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

if [ -n "$recorder" ]; then
    wait $recorder
else
    sleep "$seconds"
fi

