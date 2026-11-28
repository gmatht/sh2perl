a=0
b="seed"
c=3
case "$b" in seed) echo s;; *) echo o;; esac
printf '%s\n' "$a" > r.txt
a=$((a * 2))
