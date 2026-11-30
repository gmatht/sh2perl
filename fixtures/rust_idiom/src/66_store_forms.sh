#!/usr/bin/env bash
# THE STORE, exercised the ways the single per-program store has to survive.
# Every name here is refused by the promotion slice, so all of them live in the
# ONE `__SH_VARS` table — the generated Rust has no per-variable static.
#
#   n         written in main AND written/read by functions: bash's dynamic
#             scoping makes those the same storage, which is exactly what the
#             store supplies (two per-frame `let`s would print the wrong value)
#   shadow    `local n=inner` inside a function: a promoted `let` in that frame
#             must NOT leak into the store's value once the call returns
#   exported  exported, then REASSIGNED, then read by a CHILD process: the
#             value must reach the child's environment, not only the store
#   arr       an indexed array: element write, element read, and its length
n=outer
shadowme() {
  local n=inner
  echo "shadow=$n"
}
touch_n() {
  n="$n+fn"
}
touch_n
shadowme
touch_n
echo "n=$n"
export exported=env-value
exported="store-value"
bash -c 'echo "child=$exported"'
arr=(a b)
arr[1]=B
echo "arr=${arr[0]}/${arr[1]}/${#arr[@]}"
