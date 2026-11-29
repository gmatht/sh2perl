a=0
b="seed"
c=3
d="w"
sp="x y"
for w in $(echo "$sp"); do echo "w=$w"; done
printf 'stop\c after\n' $b
if [ "$b" = seed ]; then echo eq; else echo ne; fi
for w in $sp; do echo "w=$w"; done
printf '%s\n' "$a" > r.txt
echo "r=$(cat r.txt)"
for w in $(echo "$sp"); do echo "w=$w"; done
h() { H="fn-$b"; }
H="$b"
h
echo "h=$H"
for w in $(echo "$sp"); do echo "w=$w"; done
echo "end $a $b $c"
