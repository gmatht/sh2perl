a=0
b="seed"
c=3
d="w"
echo "a=$(cat r.txt)"
out=$(printf '%s!' "$b")
fmt="%s/%s\n"
printf "$fmt" "$b" "$d"
echo "${b%%e*}"
h() { H="fn-$b"; }
H="$b"
h
echo "h=$H"
echo "end $a $b $c"
