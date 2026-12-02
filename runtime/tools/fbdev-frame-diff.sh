#!/bin/sh
# fbdev-frame-diff.sh — prove fb_frame_b's escape grammar IS bash's.
#
# The device decodes `printf '%b'` escapes itself, so the grammar it
# implements is a re-implementation of another program's. A pixel test
# cannot see the difference between the bytes bash would write and the
# bytes the device thought bash would write: it sees a frame either way.
# So the oracle here is bash, the case list tools/fbdev-frame-cases.txt is
# walked by BOTH sides, and what gets compared is hex, not pixels.
#
#   bash printf '%b' <case> | od -tx1     the reference
#   ./fbdev-frame-diff <cases>            what fb_frame_b decodes
#
# Both sides print one line per case (empty input ⇒ empty line), so a
# differing LENGTH shows up as well as a differing byte, and the diff names
# the line — which is the case text, in the same order in both outputs.
#
# Usage: fbdev-frame-diff.sh [cases.txt]
#   Defaults to tools/fbdev-frame-cases.txt. The fb0 conformance corpus
#   (bash-o4/tools/fb0_conformance/run.sh) passes its own matrix.txt, so the
#   SAME table is pinned at both layers: the pixels through /dev/fb0 and the
#   raw decoded bytes here (the device does not carry a pixel's alpha byte).
set -eu
cd "$(dirname "$0")/.."

cases=${1:-tools/fbdev-frame-cases.txt}
[ -f "$cases" ] || { echo "fbdev-frame-diff: missing $cases"; exit 2; }

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT INT TERM

if ! cc -Wall -O2 -I. tools/fbdev-frame-diff.c fbdev.c fbwin.c fb_gpu.c \
        -lm -ldl -o "$tmp/frame-diff" 2> "$tmp/build.log"; then
    cat "$tmp/build.log"
    echo "fbdev-frame-diff: build failed"
    exit 2
fi

awk 'length($0) && $0 !~ /^#/' "$cases" > "$tmp/cases"
[ -s "$tmp/cases" ] || { echo "fbdev-frame-diff: $cases has no cases"; exit 2; }

# The reference: real BASH, real printf, real bytes. Not `sh`: on this box
# /bin/sh is dash, whose %b has no \x at all, so a dash reference would
# disagree with the device about the whole hex half of the grammar — and
# would be right about neither one. The grammar under test is bash's.
command -v bash >/dev/null 2>&1 || { echo "fbdev-frame-diff: no bash"; exit 2; }
command -v xxd  >/dev/null 2>&1 || { echo "fbdev-frame-diff: no xxd"; exit 2; }
bash -c '
    while IFS= read -r line || [ -n "$line" ]; do
        printf "%b" "$line" | xxd -p -c 100000 | tr -d "\n"
        printf "\n"
    done
' < "$tmp/cases" > "$tmp/bash.hex"

# The device's decoder over the same lines, in the same order. Its exit
# status is checked: a driver that crashed after printing nothing must not
# be compared as if it had decoded every case.
"$tmp/frame-diff" "$tmp/cases" > "$tmp/dev.hex" \
    || { echo "fbdev-frame-diff: the decoder driver failed"; exit 2; }

if cmp -s "$tmp/bash.hex" "$tmp/dev.hex"; then
    printf '== frame %%b: %s cases match bash printf ==\n' "$(wc -l < "$tmp/cases" | tr -d ' ')"
    exit 0
fi

echo "== frame %b: DIVERGES from bash printf =="
i=0
paste -d'|' "$tmp/bash.hex" "$tmp/dev.hex" | while IFS='|' read -r want got; do
    i=$((i + 1))
    case_text=$(sed -n "${i}p" "$tmp/cases")
    if [ "$want" != "$got" ]; then
        printf '  case %d: %s\n    bash:   %s\n    device: %s\n' \
            "$i" "$case_text" "${want:-<empty>}" "${got:-<empty>}"
    fi
done
exit 1
