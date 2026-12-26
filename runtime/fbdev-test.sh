#!/bin/sh
# fbdev-test.sh — run the fb0 device's tests, under BOTH toolchains.
#
# The device is compiled by tcc on the bash-O4 path, so a suite that
# only passes under cc is not evidence of anything. Both must be green.
#
# The silhouette check is NOT in the C suite: the C suite writes its
# 112 cases to /tmp/fbsil and tools/fbdev-silhouette.py (an oracle
# written independently) diffs them. Three C oracles were tried first
# and every one of them was the broken half.
set -e
cd "$(dirname "$0")"

# A test run must never open a window on the machine it runs on. FBWIN=off
# is what every other headless check uses; the frame-write cases call the
# real present path, so this suite needs it rather than merely assuming it.
export FBWIN=off

rc=0

# fbdev_program_gen.h is a generated build artifact. On a clean checkout
# create it from the bash script before anything reads it (the generator
# falls back to parsing the script when bash-O4 is not built yet).
GEN=../../bash-o4/tools/gen_cube_tables.py
if [ ! -f fbdev_program_gen.h ] && [ -f "$GEN" ]; then
    if ! python3 "$GEN"; then
        echo "fbdev-test: cannot generate fbdev_program_gen.h" >&2
        exit 1
    fi
fi

# FACE_N (the back-face-cull normals) is a second statement about the
# cube geometry CUBE_P/CUBE_I already carry, and a wrong one removes
# VISIBLE faces rather than drawing bad ones — the silhouette oracle
# catches it, but only after a full build and 112 renders. This is the
# check that says so directly, and it runs before either.
if ! python3 tools/fbdev-faces.py fbdev.c; then rc=1; fi

# The frame channel's escape grammar is bash's, and bash is the only
# acceptable oracle for it: this diffs fb_frame_decode against real
# `printf '%b'` over one shared case list. It runs before the C builds
# because it is the cheapest statement about the channel.
if ! tools/fbdev-frame-diff.sh; then rc=1; fi

for CC in cc tcc; do
    echo "== $CC =="
    if ! command -v "$CC" >/dev/null 2>&1; then
        echo "  SKIP: $CC is not installed"
        continue
    fi
    rm -f /tmp/fbdev-test-$CC
    # shellcheck disable=SC2086
    # fbwin.c is on the line because fbdev.c now CALLS it: fb_present
    # blits to the window and fb_window_* asks about it, so the fb0
    # rasterizer suite links the window half too. FBWIN=off (exported
    # above) means no window is opened here — the window's own tests are
    # in fbwin-test.sh, which needs a DISPLAY.
    # fb_gpu.c is on the line because fbdev.c CALLS it: a payload is
    # routed, the host is resized and the atlas staged from here. Without
    # SH2_FB_GPU every one of those is a no-op, so the CPU assertions
    # below still test the CPU device.
    $CC -Wall -O2 fbdev.c fbwin.c fb_gpu.c fbdev-test.c \
        -lm -ldl -o /tmp/fbdev-test-$CC
    rm -rf /tmp/fbsil && mkdir -p /tmp/fbsil
    /tmp/fbdev-test-$CC || rc=1
    if [ -f /tmp/fbsil/cases.txt ]; then
        python3 tools/fbdev-silhouette.py /tmp/fbsil/cases.txt /tmp/fbsil || rc=1
    fi
done
[ "$rc" -eq 0 ] && echo "== fbdev: all green ==" || echo "== fbdev: FAILURES =="
exit $rc
