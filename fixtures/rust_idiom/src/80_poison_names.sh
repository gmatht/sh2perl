#!/usr/bin/env bash
# THE NAME-SCOPED HALF of the poison list, one construct per name. Each of
# these names has the slice's shape — one top-level write, read afterwards, one
# scope — and still stays in the __SH_VARS store, because the construct reaches
# it by a route a `let` cannot serve. `kept` is the control: same shape, nothing
# on the list, so it IS promoted. `STORE_RESIDENT_FIXTURES` in rust_fixtures
# asserts this program addresses store keys, and the promoted control is what
# makes a forgotten poison item visible: the run then diverges from bash.
export handed="$((1 + 1))"
readonly fixed="$((2 + 2))"
printf -v formed '%d' "$((2 + 3))"
dropped="$((3 + 4))"
unset dropped
dropped="$((4 + 4))"
read -r fromread < alpha.txt
echo "handed=$handed fixed=$fixed formed=$formed dropped=$dropped fromread=$fromread"
kept=$((4 + 5))
echo "kept=$kept"
