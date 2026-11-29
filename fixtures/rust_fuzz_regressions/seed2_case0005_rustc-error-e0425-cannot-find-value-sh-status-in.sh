a=0
b="seed"
c=3
lv=orig
lvz() { local lv=inner; echo "lvz:$lv"; }
tmp="$b-$a"
echo "a=$(cat r.txt)"
echo "end $a $b $c"
