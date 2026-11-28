#!/usr/bin/env bash
# Every DECLARATION shape routes through the shared variable store or a `let`
# — never its own static. The census measure is `pvar` (per-variable statics),
# pinned at zero over the whole corpus: this fixture is what makes that pin
# mean something instead of being satisfied by absent coverage.
declare plain=1
declare -i num=5
num=$(( num + 2 ))
typeset t=3
readonly R=4
echo "$plain $num $t $R"
f() {
  local a=1
  local b=2
  local -i c=3
  echo "$a$b$c"
}
f
declare -n ref=plain
ref=8
echo "ref=$plain"
