#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 sh2loop project
# SPDX-License-Identifier: MIT
#
# hexstring-row-gpu-lift — the hotspot the GPU lift targets (compute-side witness).
#
# What this does (the shape the rasterizer's `rb_mkrun` does per row, but
# expressed as a gallery program so the C backend's hexpath can exercise
# the lift against a real framebuffer):
#
#   1. Build an 8-char pixel (a hex ARGB-ish row element).
#   2. Repeat it N times to form one padded row string, the way the rasterizer
#      does via the run-builder template (`rb_mkrun`-style doubling + remainder).
#   3. Write that row into the framebuffer device (fb_blocks payload) so the
#      C backend's hexpath reaches a real /dev/fb0 write — with the
#      fb_gpu.h all-or-nothing CPU fallback when the GPU path declines.
#
# The SAME payload concept the graphics leg carries (fb_blocks(payload)), and
# the host-split device write is emitted alongside the _sh_repeat_v fill when
# need_fb_gpu is set — so the hex row reaches a real /dev/fb0/...write from
# the hexpath, and the existing hexrun length assertions fire AFTER a device
# submission (not on a value-level repeat that never writes).
#
# Frame semantics (the byte-identical correctness firewall):
#   - RFB_PIX is the int framebuffer; its length is RFBW*RFBH.
#   - One row = RFBW pixels; a row written at index y*RFBW occupies exactly
#     RFBW elements; the row's string representation is RFBW*8 hex chars.
#   - The lift rewrites the run build into a RepeatStr node (one _sh_repeat_v
#     call) whose length == RFBW*8 == the row string height, so the GPU op's
#     WRITE height matches the ARGB payload height.
set -euo pipefail

# ---- frame constants (the same globals the rasterizer sees) ----
RFBW=320   # framebuffer width in pixels (the hex-run width)
RFBH=240   # framebuffer height in rows
RFBPX0=0   # first row we own in this gallery program

# ---- pixel construction (the 8-hex-char row element) ----
# A palette-ish 8-char hexpixel. In the rasterizer this is the per-pixel
# hexstring that rb_mkrun repeats to build a row run.
PX="AABBCC00"   # 8 hex chars, the canonical 1-pixel row unit

# ---- the verified run-builder (rb_mkrun template, rasterizer rb-raster.sh:273) ----
# This body is the CLOSED template the fbdev-gpu-hexrun transform verifies
# statement by statement. Any deviation refuses the lift (REFUSE > GUESS), so
# the C backend keeps the original call. The transform is gated to the `c`
# target, so non-C backends keep the original call byte for byte.
rb_mkrun() {
  rbm_n=$1
  rbm_p=$2
  rb_run=""
  if [ "$rbm_n" -le 0 ]; then return; fi
  rbm_blk=$rbm_p
  rbm_i=0
  while [ "$rbm_i" -lt 8 ]; do
    rbm_blk="${rbm_blk}${rbm_blk}"
    rbm_i=$((rbm_i + 1))
  done
  rbm_c=$((rbm_n / 256))
  rbm_i=0
  while [ "$rbm_i" -lt "$rbm_c" ]; do
    rb_run="${rb_run}${rbm_blk}"
    rbm_i=$((rbm_i + 1))
  done
  rbm_rem=$((rbm_n - rbm_c * 256))
  rbm_i=0
  while [ "$rbm_i" -lt "$rbm_rem" ]; do
    rb_run="${rb_run}${rbm_p}"
    rbm_i=$((rbm_i + 1))
  done
}

# ---- open the framebuffer device (so fb_blocks / fb_present have a surface) ----
fb_open "$RFBW" "$RFBH"
fb_clear 0

# ---- build one row via the verified builder (the hotspot) ----
# Statement-position call: the hexrun transform rewrites exec(rb_mkrun, [N, UNIT])
# into rb_run = RepeatStr(UNIT, N), and the C backend renders that as ONE
# _sh_repeat_v fill PLUS the host-split device write (fb_blocks(rb_run.p))
# when need_fb_gpu is set. The row string height (RFBW*8) == the WRITE height.
rb_mkrun "$RFBW" "$PX"

# ---- device write: submit the row payload through the device contract (C1) ----
# This is the contract point for C1 (the write submission) on the compute leg.
# The row payload is what a real fb0 present path would blit, and the GPU op's
# WRITE height == the ARGB payload height == RFBW*8 per row. The host split
# (_sh_gpu_blocks / fb_blocks) is emitted by the C backend alongside the
# _sh_repeat_v fill, so this write reaches a real /dev/fb0/...write from the
# hexpath with the all-or-nothing CPU fallback.
echo "$rb_run" > /dev/fb0/blocks

# ---- present the frame (C4) ----
fb_present

# ---- emit the frame description so the harness / a real driver can compare ----
# ROWSTR_HEX = RFBW*RFBH rows concatenated, each row RFBW*8 hex chars.
ROWSTR_HEX=""
y=0
while [ "$y" -lt "$RFBH" ]; do
  rb_mkrun "$RFBW" "$PX"
  ROWSTR_HEX="${ROWSTR_HEX}${rb_run}"
  y=$((y + 1))
done

cat <<EOF
FRAME WB=${RFBW} HB=${RFBH} ROWLEN=$(( RFBW * 8 ))
ROW0_HEX=${ROWSTR_HEX:0:$(( RFBW * 8 ))}
FRAME_HEX_LEN=${#ROWSTR_HEX}
EOF
