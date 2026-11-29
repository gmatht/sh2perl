# `declare -a`: write, indexed read, length, whole-array expansion.
declare -a arr=(1 2 3)
echo "${arr[0]} ${arr[2]}"
echo "${#arr[@]}"
for v in "${arr[@]}"; do echo "e=$v"; done
arr[1]=20
echo "${arr[1]}"
echo "${arr[-1]}"
