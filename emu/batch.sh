#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
#
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Record the original playing a spread of modules and compare each waveform with ours.
# Unattended; about ten seconds per module. See docs/src/re/29-original-verification.md for what
# it can and cannot tell you.
#
#   emu/batch.sh --dist /path/to/Soundstudio [--count 25] [--jobs N] [--out DIR]
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
root="$here/.."
dist=""
count=25
out="${TMPDIR:-/tmp}/rocktamed-batch"
seconds=22
jobs=4

while [ $# -gt 0 ]; do
    case "$1" in
        --dist) dist="$2"; shift 2 ;;
        --count) count="$2"; shift 2 ;;
        --out) out="$2"; shift 2 ;;
        --seconds) seconds="$2"; shift 2 ;;
        --jobs) jobs="$2"; shift 2 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done
[ -n "$dist" ] || { echo "--dist is required" >&2; exit 2; }
mkdir -p "$out"

# A spread rather than the first N: every k-th module in name order, so a rerun picks the same
# ones and the sample is not all one composer's names starting with the same letter.
# (A read loop rather than mapfile, which the bash 3.2 macOS ships does not have.)
all=()
while IFS= read -r name; do all+=("$name"); done < <(cd "$root/tracks" && ls -1 | grep -iE '\.med$' | sort)
step=$(( ${#all[@]} / count ))
[ "$step" -ge 1 ] || step=1

(cd "$root" && cargo build --release -q --example compare)

picked=()
for (( i = 0; i < ${#all[@]} && i / step < count; i += step )); do picked+=("${all[$i]}"); done

# Unpacking the player is the first run's job, and must not be everyone's at once.
"$here/run.sh" --dist "$dist" --dry-run > /dev/null

one() {
    safe=$(printf '%s' "$1" | tr -c 'A-Za-z0-9._-' '_')
    rm -f "$out/$safe.wav"
    "$here/run.sh" --dist "$dist" --module "$1" --fast --seconds "$seconds" \
        --record "$out/$safe.wav" > "$out/$safe.log" 2>&1 || true
    result=$("$root/target/release/examples/compare" --wave "$out/$safe.wav" \
        "$root/tracks/$1" 2>&1 || true)
    # A stereo recording is 200 kB a second, and nothing reads it again.
    [ -n "${KEEP:-}" ] || rm -f "$out/$safe.wav"
    median=$(sed -nE 's/.*median ([0-9.]+).*/\1/p' <<< "$result")
    lowest=$(sed -nE 's/.*lowest tenth ([-0-9.]+).*/\1/p' <<< "$result")
    printf '%s\t%s\t%s\n' "$1" "${median:--}" "${lowest:--}" | tee "$out/$safe.tsv"
}
export -f one
export here root dist out seconds
printf '%s\0' "${picked[@]}" | xargs -0 -P "$jobs" -I '{}' bash -c 'one "$1"' _ '{}'

report="$out/report.tsv"
printf 'module\tmedian\tlowest_tenth\n' > "$report"
for module in "${picked[@]}"; do
    cat "$out/$(printf '%s' "$module" | tr -c 'A-Za-z0-9._-' '_').tsv" >> "$report"
done
echo "report: $report"
