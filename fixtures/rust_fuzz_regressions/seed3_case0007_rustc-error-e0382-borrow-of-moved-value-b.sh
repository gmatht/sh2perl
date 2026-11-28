a=0
b="seed"
c=3
sp="x y"
b="$b-x"
case "$b" in seed) echo s;; *) echo o;; esac
tmp="$b-$a"
mmax=1
mmax2=1
mmax2=$((mmax2 << 63))
echo "ov-add=$((mmax + mmax))"
echo "end $a $b $c"
