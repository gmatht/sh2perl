#!/usr/bin/env bash
# The BAIL half of the poison list: a construct that can write ANY name at run
# time refuses the whole program, so every name (not just the one named) stays
# in the store and the program must still match bash.
#   declare -g   writes the GLOBAL frame from inside a function
#   declare -n   aliases storage chosen by a name
#   ${!name}     computes the name at run time
target=$((1 + 0))
show() {
  local inside=$((1 + 1))
  declare -g global=$((1 + 2))
  echo "inside=$inside global=$global"
}
show
declare -n ref=target
target=$((2 + 2))
echo "target=$target"
name=target
echo "indirect=${!name}"
