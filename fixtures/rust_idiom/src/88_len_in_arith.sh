# §14: ${#x} and $# read as numbers inside arithmetic
s=hello
echo "len=$(( ${#s} + 1 ))"
set -- a b c
echo "params=$(( $# - 1 ))"
