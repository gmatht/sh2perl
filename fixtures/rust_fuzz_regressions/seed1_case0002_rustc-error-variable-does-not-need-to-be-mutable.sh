a=0
b="seed"
c=3
case "$b" in seed) echo s;; *) echo o;; esac
a=$((a * 1))
x=$(printf %s "$(printf %s hi)")
echo "rc=$?"
echo "end $a $b $c"
