#!/usr/bin/env bash
# NUMERIC-LOOKING TEXT is still bash's text, and bash coerces it base-0 when a
# value is used as a number: `0x1f` is hex, `012` is OCTAL, surrounding blanks
# are ignored, the empty value is 0, and a decimal too large for an i64 wraps
# (bash is two's complement, not saturating). None of these names is written by
# an integer-valued expression, so the type layer must keep them TEXT and route
# every numeric read through `__sh_atoi` — the one parser that knows the bases.
oct=012
hex=0x1f
sp=" 7 "
empty=
neg=-5
pos=+9
echo "oct=$((oct + 1)) hex=$((hex + 1)) sp=$((sp + 2)) empty=$((empty + 3)) neg=$((neg * 2)) pos=$((pos - 1))"
# an arithmetic result past i64 WRAPS (two's complement); built from run-time
# values so this stays in the i64 domain rather than the BigInt one
max=9223372036854775807
echo "wrap=$((max * 10))"
printf '%d\n' "$((oct * hex))"
printf '%d\n' "$oct"
n=${#oct}
echo "n=$n n1=$((n + 1))"
printf '%s\n' "$((hex - oct))"
