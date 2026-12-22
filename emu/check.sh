#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Helio Castro <dev@heliocastro.info>
#
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Record every click track listed in emu/checks.tsv from the original under FS-UAE and fail when
# its repeat period moves outside the tolerance kept there. The calibration and tempo checks of
# docs/src/re/23-timing.md, as one command that can be rerun whenever the player or the capture
# chain changes:
#
#   emu/check.sh --dist /path/to/Soundstudio [--modules DIR] [--out DIR]
#
# The click-track modules named in emu/checks.tsv are made beforehand with examples/clicktrack
# (see docs/src/re/23-timing.md) and live in the modules directory. A tab-separated report of
# what was measured is written to --out/report.tsv, and the exit status is non-zero if any check
# failed or could not be recorded.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/.." && pwd)
dist=""
modules="$root/tracks"
out="${TMPDIR:-/tmp}/rocktamed-check"

usage() {
    cat <<'USAGE'
usage: emu/check.sh --dist DIR [--modules DIR] [--out DIR]

  --dist DIR      the OctaMED SoundStudio distribution (the directory holding ./OctaMED)
  --modules DIR   directory holding the click-track modules named in emu/checks.tsv
  --out DIR       where recordings and report.tsv go (default: $TMPDIR/rocktamed-check)
USAGE
}

while [ $# -gt 0 ]; do
    case "$1" in
        --dist) dist="$2"; shift 2 ;;
        --modules) modules="$2"; shift 2 ;;
        --out) out="$2"; shift 2 ;;
        -h|--help) usage; exit 0 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done
[ -n "$dist" ] || { echo "--dist is required" >&2; exit 2; }
mkdir -p "$out"

(cd "$root" && cargo build --release -q --example compare)

report="$out/report.tsv"
printf 'check\tmeasured_ms\texpected_ms\twithin\tverdict\n' > "$report"
failed=0
while IFS=$'\t' read -r name module lines expect within note; do
    case "$name" in ''|'#'*) continue ;; esac
    [ "$name" = "name" ] && continue
    wav="$out/$name.wav"
    "$here/run.sh" --dist "$dist" --modules "$modules" --module "$module" \
        --seconds 15 --record "$wav" > "$out/$name.log" 2>&1 || true
    if [ ! -s "$wav" ]; then
        printf '%s\t-\t%s\t%s\tno recording\n' "$name" "$expect" "$within" >> "$report"
        echo "FAIL: $name: no recording of $module (see $out/$name.log)" >&2
        failed=1
        continue
    fi
    result=$("$root/target/release/examples/compare" --period "$wav" "$lines" \
        --expect "$expect" --within "$within" 2>&1 || true)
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
done < "$here/checks.tsv"

echo "report: $report"
exit "$failed"
