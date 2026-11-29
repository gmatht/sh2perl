a=0
b="seed"
c=3
d="w"
sp="x y"
g() { local u="$2"; echo "u=$u"; }
g "$b" "$d"
tmp="$b-$a"
echo "tmp=$tmp"
printf '%s\n' "$a" > r.txt
echo "r=$(cat r.txt)"
x=z$(printf %s "$b")
echo "x=$x"
printf '%s' "$b"
echo "rc=$?"
while [ "$c" -gt 0 ]; do c=$((c - 1)); a=$((a + 2)); done
false || echo alt
echo "end $a $b $c"
