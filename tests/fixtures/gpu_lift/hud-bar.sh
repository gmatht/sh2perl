#!/usr/bin/env bash
# hud-bar.sh — the THIRD witness for the generated-stage split, and the
# second one that dispatches: a signal bar, not a quad pair.
#
# It exists to show the split is a compiler capability rather than a
# fixture. Everything here is written against the documented interfaces
# only — C1 device draw verbs, the C2/C3 bridge contract, C4 present —
# and NOTHING in this file is tuned to a pixel set: there is no CPU
# drawing of the bar at all. The compiler derives the bar's CPU
# counterpart by evaluating bar_vertex/bar_fragment at the host's fixed
# quad (stage_ref), so the CPU frame contains the same bar the GPU draws.
#
# The bar is deliberately unlike two-quads.sh: off-centre, a different
# scale on each axis, a different shade formula, and a non-grey colour
# (9,19,40) that no identity-atlas multiply would give on its own.

bar_vertex() {
  px=$(( (ap_x * usc_x) / 1000 ))
  py=$(( (ap_y * usc_y) / 1000 ))
  vp_x=$(( (px * 11) / 20 + 175 ))
  vp_y=$(( (py * 3) / 10 - 125 ))
  vp_z=$(( ap_z + uop_z ))
  vp_w=1000
  vc_r=$(( (ash_r * ublk_r) / 1000 ))
  vc_g=$(( (ash_g * ublk_g) / 1000 ))
  vc_b=$(( (ash_b * ublk_b) / 1000 ))
  vc_a=1000
  vu_u=$auv_u
  vu_v=$auv_v
}

bar_fragment() {
  sh=$(( (vcolor_r * 6) / 10 ))
  r=$(( (tex_r * sh) / 1000 ))
  g=$(( (tex_g * sh * 2) / 1000 ))
  b=40
  putb $r
  putb $g
  putb $b
}

# C1: one cube, well inside the viewport (the blocks leg's fill rule and
# the GPU's depth resolve agree away from a near-edge-on face).
draw_bar() {
  echo "2 0 0 1 1 1 1 0 0 0 0" > /dev/fb0/blocks
  fb_present
}

fb_open 64 48
fb_clear 0
fb_set_camera 0 1 6 0 0
bar_vertex
bar_fragment
draw_bar
fb_dump_ppm "${1:-/tmp/hud-bar.ppm}"
