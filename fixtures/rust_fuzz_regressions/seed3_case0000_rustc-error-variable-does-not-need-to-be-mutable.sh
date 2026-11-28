a=0
b="seed"
c=3
d="w"
sp="x y"
while [ "$c" -gt 0 ]; do c=$((c - 1)); a=$((a + 2)); done
case "$b" in seed) echo s;; *) echo o;; esac
dd=1
dd=$((dd << 63))
ee=0
ee=$((ee * 7))
echo "$a" "$b"
echo "len=${#b}"
echo "b=${b}"
printf '%d\n' $a
while [ "$c" -gt 0 ]; do c=$((c - 1)); a=$((a + 2)); done
echo "end $a $b $c"
