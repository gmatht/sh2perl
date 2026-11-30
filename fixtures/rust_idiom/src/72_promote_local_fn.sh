#!/usr/bin/env bash
# A `local` in a function NOTHING can reach dynamically: every mention sits in
# that one function, nothing names it at run time (no eval/source/trap/nameref/
# export/printf -v/read/indirect), the `local` declaration itself is the first
# mention and the name is read later. So it becomes a real Rust `let` in that
# function's frame — never a `__SH_VARS` key.
tally() {
  local acc=0
  local step=1
  acc=$((acc + step))
  acc=$((acc + step))
  acc=$((acc + step))
  printf 'acc=%d\n' "$acc"
}
tally
echo done
