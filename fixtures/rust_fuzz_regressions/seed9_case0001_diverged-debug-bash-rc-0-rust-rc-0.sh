a=0
b="seed"
c=3
d="w"
sp="x y"
test -n q && echo yes
test -z q || echo noz
exec 3>ef.txt
echo fi >&3
exec 3>&-
cat ef.txt
printf '%s' "$b"
echo "rc=$?"
exec 3>ef.txt
echo fi >&3
exec 3>&-
cat ef.txt
printf '%s\n' "$a" > r.txt
echo "r=$(cat r.txt)"
for w in $sp; do echo "w=$w"; done
(exit 2)
echo "x=$?"
printf '%s\n' "$a" > r.txt
echo "r=$(cat r.txt)"
echo "end $a $b $c"
