#!/usr/bin/env bash
# A LENGTH USED AS A SHELL INTEGER goes through ONE conversion helper
# (`__sh_i64`), not a hand-written cast per site. The positional slice is the
# shape that exercises it: `${@:off:len}` compares a 1-based offset and a
# length against the parameter count, so its bounds ARE lengths.
#
# ${#s} and $# INSIDE ARITHMETIC are a separate, pre-existing gap (they
# contribute 0 / an error instead of the count) — recorded with a reproducer in
# docs/backend-rust-core-needs.md §14, deliberately not asserted here.
set -- alpha beta gamma
echo "slice=${@:2:2}"
echo "one=${@:1:1}"
echo "rest=${@:2}"
