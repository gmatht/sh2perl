#!/usr/bin/env bash
# refuse-fragx.sh — the refusal witness: a bound stage pair the compiler
# CANNOT derive a CPU reference for.
#
# `edge_fragment` reads frag_x, the per-pixel bridge. The stage's output
# therefore varies across the quad, while the CPU reference a rectangle
# can express is one colour — so the pair is not covered. The compiler
# says so (`stage-reference-uncovered: the stage reads 'frag_x', ...`)
# and emits NO stage split at all: nothing dispatches, nothing can be
# counted as a match, and the frame is the CPU frame.
#
# The draw itself is ordinary so the run still produces a frame.

edge_vertex() {
  px=$(( (ap_x * usc_x) / 1000 ))
  py=$(( (ap_y * usc_y) / 1000 ))
  vp_x=$(( (px * 4) / 10 ))
  vp_y=$(( (py * 4) / 10 ))
  vp_z=0
  vp_w=1000
  vc_r=1000
  vc_g=1000
  vc_b=1000
  vc_a=1000
  vu_u=$auv_u
  vu_v=$auv_v
}

edge_fragment() {
  # Per-pixel: the stripe changes with the fragment's x.
  shade=$(( frag_x % 8 ))
  r=$(( (tex_r * shade) / 100 ))
  putb $r
  putb $r
  putb $r
}

draw_edge() {
  echo "0 0 0 1 1 1 1 0 0 0 0" > /dev/fb0/blocks
  fb_present
}

fb_open 64 48
fb_clear 0
fb_set_camera 0 1 6 0 0
edge_vertex
edge_fragment
draw_edge
fb_dump_ppm "${1:-/tmp/refuse-fragx.ppm}"
