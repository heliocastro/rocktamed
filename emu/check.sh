#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
#
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Record every click track listed in emu/checks.tsv from the original under FS-UAE and fail when
# its repeat period moves outside the tolerance kept there: the calibration and tempo checks of
# docs/src/re/29-original-verification.md, as one command that can be rerun whenever the player or
# the capture chain changes:
#
#   emu/check.sh --dist /path/to/Soundstudio [--source FILE] [--jobs N] [--out DIR]
#
# The click tracks are made here, by examples/clicktrack, the hardware ones out of --source and the
# mixing ones out of the module examples/echotest writes. A tab-separated report of what was
# measured is written to --out/report.tsv, and the exit status is non-zero if any check failed or
# could not be recorded.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/.." && pwd)
dist=""
source="$root/tracks/octamed_test.med"
jobs=4
out="${TMPDIR:-/tmp}/rocktamed-check"

usage() {
    cat <<'USAGE'
usage: emu/check.sh --dist DIR [--source FILE] [--jobs N] [--out DIR]

  --dist DIR      the OctaMED SoundStudio distribution (the directory holding ./OctaMED)
  --source FILE   hardware-channel module with a short sample in instrument 4
                  (default: tracks/octamed_test.med)
  --jobs N        recordings to make at once (default 4)
  --out DIR       where recordings and report.tsv go (default: $TMPDIR/rocktamed-check)
USAGE
}

while [ $# -gt 0 ]; do
    case "$1" in
        --dist) dist="$2"; shift 2 ;;
        --source) source="$2"; shift 2 ;;
        --jobs) jobs="$2"; shift 2 ;;
        --out) out="$2"; shift 2 ;;
        -h|--help) usage; exit 0 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done
[ -n "$dist" ] || { echo "--dist is required" >&2; exit 2; }
[ -f "$source" ] || { echo "no module $source" >&2; exit 2; }
mkdir -p "$out/modules"

(cd "$root" && cargo build --release -q --example compare --example clicktrack --example echotest)
bin="$root/target/release/examples"
(cd "$out/modules" && "$bin/echotest" . > /dev/null)

checks() { grep -v '^#' "$here/checks.tsv" | tail -n +2; }

names=()
while IFS=$'\t' read -r name kind lines tempo flags2 ticks _; do
    case "$kind" in
        hw) from="$source" instrument=4 ;;
        mix) from="$out/modules/echo_off.med" instrument=1 ;;
        *) echo "$name: unknown source $kind" >&2; exit 2 ;;
    esac
    "$bin/clicktrack" "$from" "$out/modules/$name.med" "$lines" "$instrument" \
        "$tempo" "$flags2" "$ticks" > /dev/null
    rm -f "$out/$name.wav"
    names+=("$name")
done < <(checks)

# Unpacking the player is the first run's job, and must not be everyone's at once.
"$here/run.sh" --dist "$dist" --modules "$out/modules" --dry-run > /dev/null
printf '%s\n' "${names[@]}" | xargs -P "$jobs" -I '{}' sh -c \
    '"$0/run.sh" --dist "$1" --modules "$2/modules" --module "$3.med" --seconds 8 \
        --record "$2/$3.wav" > "$2/$3.log" 2>&1 || true' "$here" "$dist" "$out" '{}'

report="$out/report.tsv"
printf 'check\tmeasured_ms\texpected_ms\twithin\tverdict\n' > "$report"
failed=0
while IFS=$'\t' read -r name _ lines _ _ _ expect within note; do
    wav="$out/$name.wav"
    if [ ! -s "$wav" ]; then
        printf '%s\t-\t%s\t%s\tno recording\n' "$name" "$expect" "$within" >> "$report"
        echo "FAIL: $name: no recording (see $out/$name.log)" >&2
        failed=1
        continue
    fi
    result=$("$bin/compare" --period "$wav" "$lines" --expect "$expect" --within "$within" 2>&1 || true)
    measured=$(sed -nE 's/.*block ([0-9.]+) ms.*/\1/p' <<< "$result" | head -1)
    if grep -q '^  ok:' <<< "$result"; then
        printf '%s\t%s\t%s\t%s\tok\n' "$name" "${measured:--}" "$expect" "$within" >> "$report"
        echo "ok: $name ($note)"
    else
        reason=$(sed -nE 's/^  FAIL: //p' <<< "$result" | head -1)
        printf '%s\t%s\t%s\t%s\tFAIL: %s\n' "$name" "${measured:--}" "$expect" "$within" \
            "${reason:-no measurement}" >> "$report"
        echo "FAIL: $name ($note)" >&2
        echo "$result" >&2
        failed=1
    fi
done < <(checks)

echo "report: $report"
exit "$failed"
