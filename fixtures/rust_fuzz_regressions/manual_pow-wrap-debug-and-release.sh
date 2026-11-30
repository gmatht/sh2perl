# `**` at RUN time: the operands are variables, so no render-time literal fold
# can answer it and the emitted program must call __sh_pow. bash `**` is int64
# two's-complement, so 2**200 is 0, 3**100 is negative and (-2)**63 is i64::MIN;
# a DEBUG build must WRAP like bash, not panic with rc 101.
pa=2
pe=200
echo "pw=$((pa ** pe))"
pa=3
pe=100
echo "odd=$((pa ** pe))"
pa=-2
pe=63
echo "p63=$((pa ** pe))"
pa=7
pe=23
echo "odd2=$((pa ** pe))"
