#!/usr/bin/env bash
s=hello
n=${#s}
echo $((n + 1))
echo $((n * 2))
a=(1 2 3)
cnt=$(( ${#a[@]} - 1 ))
echo $((cnt + 1))
m=0
while [ "$m" -lt ${#a[@]} ]; do
  m=$((m + 1))
done
echo $((m))
for w in "${a[@]}"; do echo "$w"; done
printf 'm=%d cnt=%d len=%d\n' "$m" "$cnt" "$n"
