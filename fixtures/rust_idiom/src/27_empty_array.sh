#!/bin/sh
# An EMPTY array: nothing to observe but its length. `let e = [];` does not
# compile (E0282 — there is no element value to infer), so a zero-length
# constant array binds nothing and its length is the constant 0.
e=()
echo "${#e[@]}"
echo ok
