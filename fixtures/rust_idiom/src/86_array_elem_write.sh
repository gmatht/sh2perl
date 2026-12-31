# §12: a double write to an array element must not drop the first store
arr[0]=7
arr[0]=$((arr[0] + 1))
echo "${arr[0]}"
