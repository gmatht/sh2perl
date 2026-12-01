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
# `%d` of a value that ALREADY wrapped: the direct form hands the wrapped i64
# to `format!`, the pre-slice form formatted it to decimal text and parsed it
# back through `__sh_atoi`. Both print bash's number — this line is the
# overflow proof for the `%d` slot.
printf 'add=%d\n' "$b"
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
# The count is also allowed to be NEGATIVE: bash masks it to the low 6 bits, so
# `1 << -1` is `1 << 63` = i64::MIN and `8 >> -1` is `8 >> 63` = 0. A plain
# Rust `<<` with a negative count does not even type-check, so this is the
# shape that proves the emitter used the masking helper.
echo "shneg=$((sh << -1))"
echo "shrneg=$((8 >> -1))"
# Division and modulo at the one value whose quotient does not fit: bash wraps
# `i64::MIN / -1` back to i64::MIN and `i64::MIN % -1` to 0, while a plain `/`
# PANICS in a debug build ("attempt to divide with overflow").
echo "divmin=$((min / -1))"
echo "modmin=$((min % -1))"
# Unary minus of the minimum, through a multiply this time, so the `*` path
# wraps too and not only the `neg` helper.
echo "mulmin=$((min * -1))"
# Division by zero is deliberately NOT here: bash reports it and abandons the
# command, and the emitted program's message differs today — recorded with a
# reproducer in docs/backend-rust-core-needs.md §13 rather than asserted.
echo "after"
