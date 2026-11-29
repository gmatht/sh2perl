a=0
b="seed"
c=3
tmp="$b-$a"
hn=3
while [ "$hn" -gt 0 ]; do hn=$((hn - 1)); echo "hn=$hn"; done
echo "hn=$hn"
hn=3
echo hoist
hn=3
while [ "$hn" -gt 0 ]; do hn=$((hn - 1)); echo "hn=$hn"; done
echo "hn=$hn"
echo "end $a $b $c"
