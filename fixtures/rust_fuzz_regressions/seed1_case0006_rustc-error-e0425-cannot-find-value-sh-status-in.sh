a=0
b="seed"
c=3
d="w"
sp="x y"
printf '%s\n' "$a" > r.txt
echo "r=$(cat r.txt)"
printf 'a\\b\n'
echo "n=$((c + 1))"
echo "$a" "$b"
