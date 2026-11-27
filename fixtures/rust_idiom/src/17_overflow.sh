# Overflow: bash arithmetic is signed 64-bit and WRAPS (add, multiply, shift,
# division of i64::MIN by -1, modulo, negation, the wrap boundary). Every
# profile of the generated program must agree — a debug build used to panic
# here (rc 101) while the -O build matched bash.
#
# `a` is built in a loop and `mmax` is shifted up at run time so no compiler
# can constant-fold the operands into an `arithmetic_overflow` lint.
a=0
i=0
while [ "$i" -lt 2 ]; do
  a=$((a + 2000000000))
  i=$((i + 1))
done
b=$((a * a))
echo "$b"
echo "$((a * 3))"
echo "$((b - 1))"
echo "$((1 << 64))"
echo "$((1 << 65))"
echo "$((1 << -1))"
echo "$((-1 >> 64))"
mmax=1
mmax=$((mmax << 63))
echo "$((mmax / -1))"
echo "$((mmax % -1))"
echo "$((-mmax))"
echo "$((mmax - 1))"
echo "$((mmax + mmax))"
# 5 * 1000^6 = 5e18, built in a loop: no long literal reaches the emitted
# program (clippy::unreadable_literal) and no compiler can fold it
big=5
j=0
while [ "$j" -lt 6 ]; do
  big=$((big * 1000))
  j=$((j + 1))
done
echo "$((big * 2))"
echo "$((big << 2))"
