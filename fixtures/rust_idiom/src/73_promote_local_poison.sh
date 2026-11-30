#!/usr/bin/env bash
# The SAME shape as 72, with one poison in the frame: `printf -v` writes a
# name by WORD, so `acc` cannot be a `let` — it must stay in the store even
# though every other condition holds (single scope, `local` first mention, read
# later). `step`, which printf -v never touches, is still promoted, so the
# refusal is per-NAME rather than a program-wide bail.
tally() {
  local acc=0
  local step=1
  printf -v acc '%d' 6
  acc=$((acc + step))
  printf 'acc=%d\n' "$acc"
}
tally
echo done
