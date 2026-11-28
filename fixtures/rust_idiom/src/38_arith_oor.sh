#!/usr/bin/env bash
# A literal OUTSIDE i64 keeps bash's 64-bit two's-complement arithmetic: the
# literal itself wraps (`9223372036854775808` is i64::MIN), and everything
# computed from it then wraps as usual. All the values below were measured from
# this machine's bash; a renderer that keeps the literal in an unbounded domain
# (or that prints the raw digits, which does not even compile) diverges here.
big=$(( 9223372036854775808 ))
echo "big=$big"
echo "sum=$((big + big))"
echo "diff=$((big - 1))"
echo "prod=$((big * 3))"
echo "div=$((big / 3))"
echo "divovf=$((big / -1))"
echo "mod=$((big % 7))"
echo "shl=$((big << 2))"
echo "shr=$((big >> 1))"
# out-of-range literals that are FOLDED at render time (no variable)
echo "huge=$(( 99999999999999999999999999 ))"
echo "hex=$(( 0xffffffffffffffff ))"
echo "pow=$(( 2 ** 70 ))"
echo "zero=$(( 18446744073709551616 ))"
echo "acc=$(( (1<<62) * 4 + 7 ))"
echo "mix=$(( 9223372036854775807 * 9223372036854775807 ))"
