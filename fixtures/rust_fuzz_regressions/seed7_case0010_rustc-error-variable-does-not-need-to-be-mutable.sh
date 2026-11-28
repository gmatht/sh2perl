a=0
b="seed"
c=3
d="w"
if [ "$a" -gt 1 ]; then echo big; else echo small; fi
out=$(printf '%s!' "$b")
case "$b" in seed) echo s;; *) echo o;; esac
n=$(cat pa.txt pb.txt | wc -l)
