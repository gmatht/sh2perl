a=0
b="seed"
c=3
d="w"
sp="x y"
echo same
echo same
g() { local u="$2"; echo "u=$u"; }
g "$b" "$d"
printf '%s\n' "$a" > r.txt
echo "r=$(cat r.txt)"
echo "len=${#b}"
echo "b=${b}"
for w in $(echo "$sp"); do echo "w=$w"; done
echo "end $a $b $c"
