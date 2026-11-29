# `readonly`: the write is REFUSED (status 1, bash's diagnostic) and the
# value survives — the store keeps the flag, the plain path never reads it.
readonly r=1
r=2
echo "status=$?"
echo "r=$r"
readonly s
s=3
echo "status=$?"
