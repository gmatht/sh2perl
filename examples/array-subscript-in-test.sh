#!/usr/bin/env bash

# Regression: ${arr[i]} expansion inside a [ ... ] test expression.
# Previously the C backend lowered this to an environment lookup
# (_sh_env) instead of an array read, so the test always failed.
arr=(0 1 0)
i=1
if [ "${arr[$i]}" = "1" ]; then
  echo yes
else
  echo no
fi
