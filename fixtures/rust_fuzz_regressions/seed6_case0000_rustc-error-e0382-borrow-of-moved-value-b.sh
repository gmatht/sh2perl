a=0
b="seed"
c=3
d="w"
sp="x y"
f() { local t="$1"; echo "t=$t"; }
f "$b"
echo "len=${#b}"
echo "b=${b}"
echo "${#b}"
true
echo "st=$?"
b="$b-x"
dd=1
dd=$((dd << 63))
echo "${b^^}"
if [ "$a" -gt 4 ]; then echo big; else echo small; fi
echo "end $a $b $c"
