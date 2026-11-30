#!/usr/bin/env bash
# bash integers are 64-bit two's complement and WRAP silently on overflow; a
# Rust `+`/`-`/`*` PANICS in a debug build instead. Every line below overflows
# (or is a sign/truncation corner) and the values are computed at RUN time, so
# nothing can be folded away at compile time — which is also why the two end
# values are DERIVED rather than written out: `-9223372036854775808` is not a
# representable i64 literal (it is unary minus on 2^63). The BigInt domain (a
# shell variable holding more digits than an i64, or a value tainted by one)
# reduces to 64-bit two's complement at every operator boundary too, so long
# literals there would be correct — this fixture still derives them to stay on
# the i64 path, and `08_bigint`/`67_arith_overflow` cover the edges.
half=$(( 1 << 62 ))
max=$(( half + half - 1 ))
min=$(( 0 - max - 1 ))
echo "add=$((max + 1))"
echo "sum=$((max + max))"
echo "sub=$((min - 1))"
echo "diff=$((min - min))"
echo "mul=$((max * 2))"
echo "sq=$((half * half))"
echo "neg=$((-max - 2))"
echo "shl=$((1 << 63))"
echo "shl64=$((1 << 64))"
echo "shl76=$((1 << 76))"
echo "shr=$((-8 >> 1))"
echo "shrneg=$((8 >> -1))"
echo "div=$((7 / -2))"
echo "div2=$((-7 / 2))"
echo "mod=$((-7 % 3))"
echo "mod2=$((7 % -3))"
echo "divext=$((min / -1))"
# a variable, not a literal: `acc = acc + 1` on an overflowing value
acc=$max
acc=$((acc + 1))
echo "assign=$acc"
prod=$max
prod=$((prod * 2))
echo "mulassign=$prod"
# `((ctr++))` on an overflowing value
ctr=$max
((ctr++))
echo "inc=$ctr"
down=$min
((down--))
echo "dec=$down"
# a running total that overflows while a loop keeps adding
total=0
step=0
while [ "$step" -lt 3 ]; do
    total=$((total + max))
    step=$((step + 1))
done
echo "loop=$total"
