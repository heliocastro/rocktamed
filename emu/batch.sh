#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
#
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Record the original playing a spread of modules and compare each against our looped render.
# Unattended; about a minute per module. See docs/src/re/24-batch.md for what it can and cannot
# tell you.
#
#   emu/batch.sh --dist /path/to/Soundstudio [--count 25] [--out DIR]
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
root="$here/.."
dist=""
count=25
out="${TMPDIR:-/tmp}/rocktamed-batch"
seconds=40

while [ $# -gt 0 ]; do
    case "$1" in
        --dist) dist="$2"; shift 2 ;;
        --count) count="$2"; shift 2 ;;
        --out) out="$2"; shift 2 ;;
        --seconds) seconds="$2"; shift 2 ;;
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

report="$out/report.tsv"
printf 'module\tcorrelation\tlevel_ratio\tnotes\n' > "$report"

(cd "$root" && cargo build --release -q --bin rocktamed-render --example compare)

for (( i = 0; i < ${#all[@]} && i / step < count; i += step )); do
    module="${all[$i]}"
    safe=$(printf '%s' "$module" | tr -c 'A-Za-z0-9._-' '_')
    amiga="$out/$safe.amiga.wav"
    ours="$out/$safe.ours.wav"
    echo "== $module"

    "$root/target/release/rocktamed-render" "$root/tracks/$module" "$ours" "$((seconds + 5))" --loop > /dev/null
    "$here/run.sh" --dist "$dist" --module "$module" --seconds "$seconds" --record "$amiga" > /dev/null 2>&1 || true

    if [ ! -s "$amiga" ]; then
        printf '%s\t-\t-\tno recording\n' "$module" >> "$report"
        continue
    fi
    result=$("$root/target/release/examples/compare" "$amiga" "$ours" 2>&1 || true)
    corr=$(sed -nE 's/.*best correlation ([-0-9.]+).*/\1/p' <<< "$result" | head -1)
    ratio=$(sed -nE 's/.*median level ratio ([0-9.]+)x.*/\1/p' <<< "$result" | head -1)
    notes=$(grep -oE '(amiga|ours)\.wav falls silent at [0-9]+s' <<< "$result" | sed 's/.*\///' | paste -sd ';' - || true)
    printf '%s\t%s\t%s\t%s\n' "$module" "${corr:--}" "${ratio:--}" "${notes:-}" >> "$report"
    tail -1 "$report"
done

echo "report: $report"
