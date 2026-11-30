#!/usr/bin/env bash
# BASH ARITHMETIC WRAPS. It is 64-bit two's complement with wrap on overflow,
# in every build of the generated program: a DEBUG rustc build has overflow
# checks on and a plain `+` would panic (rc 101, a stderr message bash never
# prints) where bash prints a number. Every shape below overflows on purpose,
# through a different path, so a single un-wrapped operator cannot hide:
#
#   add   a max-value literal in a plain assignment
#   sub   the minimum value minus one — the OTHER direction
#   neg   unary minus of the minimum (which does not fit a positive i64)
#   inc   `$((v + 1))` on a value already at the maximum
#   mul   a power-of-two multiply that leaves the range
#   arr   an ARRAY ELEMENT as the accumulator
#   loop  a variable counter driven by a `while` guard
#   cfor  the same through a `for ((;;))` counter
#   shift a shift wider than the value's width (the count is masked to 63)
max=9223372036854775807
b=$((max + 1))
echo "add=$b"
# The minimum is reached from `max` by a wrapping add: the POSITIVE literal
# 9223372036854775808 does not fit an i64, and a large literal inside the
# `$(( ))` would mark the name "bigint" in the emitter, which is a separate
# (pre-existing) domain that this fixture deliberately does not need.
min=$((max + 1))
nb=$((min - 1))
echo "sub=$nb"
echo "neg=$((-min))"
inc=9223372036854775807
inc=$((inc + 1))
echo "inc=$inc"
mul=4611686018427387904
mul=$((mul * 4))
echo "mul=$mul"
# The seed is READ before the accumulating write: an array element written
# twice with no read in between is a pre-existing emitter bug
# (docs/backend-rust-core-needs.md §12), not something this fixture is about.
arr[0]=9223372036854775807
echo "seed=${arr[0]}"
arr[0]=$((arr[0] + 1))
echo "arr=${arr[0]}"
c=9223372036854775807
i=0
while [ $i -lt 3 ]; do
  c=$((c + 1))
  i=$((i + 1))
done
echo "loop=$c"
s=9223372036854775807
for ((k = 0; k < 3; k++)); do
  s=$((s + 1))
done
echo "cfor=$s"
sh=1
echo "shift=$((sh << 65))"
# Division by zero is deliberately NOT here: bash reports it and abandons the
# command, and the emitted program's message differs today — recorded with a
# reproducer in docs/backend-rust-core-needs.md §13 rather than asserted.
echo "after"
