#!/usr/bin/env bash
set -euo pipefail
check() {
  local name="$1"
  local js_stdout="$2"
  local js_exit="$3"
  local bash_stdout="$4"
  local bash_exit="$5"
  if [ "$js_exit" != "$bash_exit" ]; then
    echo "FAIL $name: exit mismatch js=$js_exit bash=$bash_exit"
    return 1
  fi
  if [ "$js_stdout" != "$bash_stdout" ]; then
    echo "FAIL $name: stdout mismatch"
    echo "js  : [$js_stdout]"
    echo "bash: [$bash_stdout]"
    return 1
  fi
  echo "OK $name"
}
