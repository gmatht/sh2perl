# `declare -x`: the store carries the flag, not a per-variable static.
declare -x ex=7
echo "$ex"
ex=9
echo "$ex"
declare ex=11
echo "$ex"
unset ex
echo "[${ex-none}]"
