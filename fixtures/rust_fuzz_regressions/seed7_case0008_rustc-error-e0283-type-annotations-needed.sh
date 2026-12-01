a=0
b="seed"
c=3
d="w"
sp="x y"
for i in 1 2 3; do a=$((a + i)); done
h() { H="fn-$b"; }
H="$b"
h
echo "h=$H"
fmt="%s/%s\n"
printf "$fmt" "$b" "$d"
readonly R="$b"
R="$b-x"
echo "r=$R rc=$?"
rn() {
  R="$b-y"
  echo "rn-after"
}
rn
echo "rn=$R rc=$?"
if [ -n "${b}x" ]; then
  R="$b-z"
  echo "ri-after"
fi
echo "ri=$R rc=$?"
for w in "$b" "$c"; do
  R="$b-w"
  echo "rf-after"
done
echo "rf=$R rc=$?"
( R="$b-s"; echo "rs-after" )
echo "rs=$R rc=$?"
unset R
echo "ru=$R rc=$?"
printf '%s\n' "$b" "$d" > pi.txt
printf 'pre-'
cat pi.txt
printf 'post'
echo -interleave
wv=1
wv=$((wv << 63))
wv=$((wv - 1))
wv=$((wv + 1))
echo "wv=$wv"
dd=1
dd=$((dd << 63))
ee=0
ee=$((ee * 7))
printf '%s\n' "$b" | while read -r l; do echo "l:$l"; done
echo "end $a $b $c"
