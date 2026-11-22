#!/usr/bin/env bash
# two-quads.sh — the SECOND witness for the general-purpose GPU lift.
#
# It is deliberately not a game and not a copy of one: two shaded textured
# quads, written only against the shader bridge contract (C2/C3) and the
# device draw verbs (C1/C4). If the lift needs a compiler edit to accept
# this file, the lift is not general.
#
# Nothing here is a program the compiler may name. Every identifier below
# is either a local of the function it appears in, or one of the
# interfaces `sh2glsl` documents:
#   vertex   ap_* ash_* auv_* ucp_* ucy_* uop_* usc_* ublk_* uov  ->  vp_* vc_* vu_*
#   fragment frag_x frag_y vcolor_* uv_* tex_* damage cr_*        ->  putb
#
# The rename gate rewrites every name the program owns to a `zz_` prefix
# and requires identical verdicts; a name-keyed match dies there.

# Vertex stage: object position -> NDC (milli-units), shade, uv.
quad_vertex() {
  px=$(( (ap_x * usc_x) / 1000 ))
  py=$(( (ap_y * usc_y) / 1000 ))
  pz=$(( (ap_z * usc_z) / 1000 ))
  vp_x=$(( ((px + uop_x) * 7) / 10 ))
  vp_y=$(( ((py + uop_y) * 45) / 100 ))
  vp_z=$(( pz + uop_z ))
  vp_w=1000
  vc_r=$(( (ash_r * ublk_r) / 1000 ))
  vc_g=$(( (ash_g * ublk_g) / 1000 ))
  vc_b=$(( (ash_b * ublk_b) / 1000 ))
  vc_a=1000
  vu_u=$auv_u
  vu_v=$auv_v
}

# Fragment stage: shade the sampled texel and emit one byte per channel.
quad_fragment() {
  fx=$frag_x
  fy=$frag_y
  sh=$(( vcolor_r * 9 / 10 ))
  r=$(( (tex_r * sh) / 1000 ))
  g=$(( (tex_g * sh) / 1000 ))
  b=$(( (tex_b * sh) / 1000 ))
  putb $r
  putb $g
  putb $b
}

# Draw submission (C1) and present (C4): plain device writes.
#
# There is deliberately NO CPU drawing of the stage quad here. The stage
# split's CPU counterpart is the compiler's job: it evaluates these two
# stage functions at the host's fixed quad and emits the rectangle and
# colour they produce (`fb_stage_ref`), so the CPU frame and the GPU frame
# are the same frame without this file carrying a single number tuned to
# one. A pair the compiler cannot derive that way refuses instead.
#
# Both cubes are inside the viewport on purpose. At a near-edge-on face
# this device's painter order (12 triangles centroid-sorted, no depth
# buffer) paints a back face over a front one on one- or two-pixel
# slivers, while the GPU blocks pass resolves the same pixels by depth:
# the two rasterisers disagree there. That is the blocks leg's known
# parity gap (fb_frag.rs: "not byte-identical yet"), not the stage
# split's, and a witness for the stage split must not be scored on it.
draw_two_quads() {
  echo "0 0 0 1 1 1 1 0 0 0 0" > /dev/fb0/blocks
  echo "4 0 0 1 1 1 0 1 0 0 0" > /dev/fb0/blocks
  # Present (C4). `fb_present` is the executor's present/reconcile point:
  # it composites the HUD layer into the frame, which is what makes the
  # CPU frame the frame the stage pair is compared against. (The literal
  # `/dev/fb0/call` + `swap` write is the same C4 site in the device's own
  # protocol, but this backend lowers it to a file write, so it would not
  # composite anything.)
  fb_present
}

# A driver calls the stages once per vertex / once per fragment. The calls
# are also what keeps the stages REACHABLE: the driver's `--check` parses
# the post-transform program, and dead-function elimination removes an
# uncalled definition before any verdict could see it.
#
# The frame is REAL, through the device's public surface, because the
# acceptance gate is a RUN: the same witness is executed with the GPU on
# and with it off and the two PPMs are compared byte for byte. `$1` is the
# output path, so the harness names both files.
fb_open 64 48
fb_clear 0
fb_set_camera 0 1 6 0 0
quad_vertex
quad_fragment
draw_two_quads
fb_dump_ppm "${1:-/tmp/two-quads.ppm}"
