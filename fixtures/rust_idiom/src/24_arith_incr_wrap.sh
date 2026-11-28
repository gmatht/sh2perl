#!/usr/bin/env bash
# `((...))` increment at the signed-64-bit boundary, and the shift/div/mod
# edges of bash arithmetic. One program, no long literals (the boundary is
# built with `<< 63`), every value printed as an arithmetic expansion so the
# numbers never have to be materialised as strings.
#
# The value expression of `((i++))` is not a statement of its own: it renders
# inside a block whose binding belongs to the enclosing `let`
# (`let __sh_arith_v0 = { let __o = i; i = __sh_add(i, 1); __o };`). A store
# pass that only looked for line-level assignments dropped the `mut` from that
# binding — a hard rustc E0384 for this shape only.
#
# Every operation here is a wrapping call, so a DEBUG build of the emitted
# program (overflow checks on) must agree with bash and with `-O`.
mmax=1
mmax=$((mmax << 63))
hi=$((mmax - 1))
((hi++))
echo $((hi))
((hi--))
echo $((hi))
((hi-=1))
echo $((hi))
((hi+=hi))
echo $((hi))
n=1
n=$((n << 63))
echo $((n / -1))
echo $((n % -1))
echo $((-n))
echo $((1 << 70))
echo $((-1 >> 70))
