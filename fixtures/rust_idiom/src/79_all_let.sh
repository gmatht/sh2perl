#!/usr/bin/env bash
# EVERY name here is inside the safe slice: one top-level write, read
# afterwards, all mentions in one scope, nothing on the poison list. So the
# whole program is ordinary Rust `let` bindings and it addresses ZERO store
# keys — `STORE_FREE_FIXTURES` in rust_fixtures asserts that, so a widening
# that starts routing one of these names back through `__SH_VARS` fails the
# gate instead of quietly costing the store again. Output must stay
# byte-identical to bash: the promoted path and the store path have to agree
# on quoting, word splitting, unset-vs-empty, assignment order and status.
greeting="hello"
count=0
count=$((count + 1))
count=$((count + 2))
total=$((count * 3))
echo "$greeting: count=$count total=$total"
spaced="a  b"
echo "$spaced"
echo "empty=[$nothing_here]"
