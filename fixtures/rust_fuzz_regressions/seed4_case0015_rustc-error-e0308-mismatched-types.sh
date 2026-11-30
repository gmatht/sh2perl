a=0
b="seed"
c=3
sp="x y"
x="$(printf %s "$b")z"
echo "x=$x"
axq=(a b)
echo "axq=${axq[0]}/${axq[1]}/${#axq[@]}"
wv=1
wv=$((wv - 1))
wv=$((wv + 1))
echo "wv=$wv"
wv=1
wv=$((wv << 63))
wv=$((wv - 1))
wv=$((wv + 1))
echo "wv=$wv"
echo "end $a $b $c"
