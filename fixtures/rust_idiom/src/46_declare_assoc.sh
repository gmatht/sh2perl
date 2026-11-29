# `declare -A`: write through the map home, read back by key and by value.
# The key walk is order-independent on purpose: bash's `${!map[@]}` is hash
# order and the rendered map is a BTreeMap, so the fixture sums the key
# lengths instead of printing an order neither side guarantees.
declare -A map=([a]=v [b]=w)
echo "${map[a]} ${map[b]}"
map[a]=V
echo "${map[a]}"
echo "${#map[@]}"
n=0
for key in "${!map[@]}"; do n=$((n + ${#key})); done
echo "keys=$n"
