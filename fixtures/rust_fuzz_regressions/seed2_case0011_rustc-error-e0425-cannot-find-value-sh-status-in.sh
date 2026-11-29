a=0
b="seed"
c=3
d="w"
sp="x y"
echo "a=$(cat r.txt)"
lv=orig
lvz() { local lv=inner; echo "lvz:$lv"; }
fmt="%s/%s\n"
echo same
echo same
echo "end $a $b $c"
