a=0
b="seed"
c=3
d="w"
sp="x y"
printf '%s' "$b"
echo "rc=$?"
x=z$(printf %s "$b")
echo "x=$x"
for w in $(echo "$sp"); do echo "w=$w"; done
axq=(a b)
axq[1]=B
echo "axq=${axq[0]}/${axq[1]}/${#axq[@]}"
g() { local u="$2"; echo "u=$u"; }
g "$b" "$d"
printf '%s' "$b"
echo "rc=$?"
while [ "$c" -gt 0 ]; do c=$((c - 1)); a=$((a + 2)); done
echo "end $a $b $c"
