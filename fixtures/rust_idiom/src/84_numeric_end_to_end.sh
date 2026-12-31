#!/usr/bin/env bash
# NUMERIC END TO END. Every value here is a shell INTEGER from its write to
# every read: an arithmetic result, a `${#…}` length, a comparison, a `%d`
# field and an accumulator. Nothing on these paths is text, so the emitted
# Rust must not stringify a value to parse it back — the `nrt` census counts
# `__sh_atoi(` over arith text, a hand-rolled `trim().parse`, and
# `to_string().len()` at ZERO for this program, and pins it by name. The
# negative case is covered too: `${#neg}` of -42 is 3, not 2, so the sign
# counts as a character.
n=$((6 * 7))
len=${#n}
printf 'n=%d len=%d\n' "$n" "$len"
m=$((n + len))
echo "m=$m"
if [ "$m" -gt 40 ]; then
    echo big
fi
acc=0
for i in 1 2 3; do
    acc=$((acc + i * n))
done
echo "acc=$acc"
printf '%d %d\n' "$((acc / 7))" "${#acc}"
while [ "$acc" -gt 200 ]; do
    acc=$((acc - 100))
done
echo "acc=$acc len=${#acc}"
neg=$((-42))
echo "neglen=${#neg}"
printf '|%d|\n' "${#neg}"
w=$(( ${#neg} + 1 ))
echo "w=$w"
