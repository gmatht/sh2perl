#!/usr/bin/env bash
set -euo pipefail
cd /home/john/src/sh2loop/sh2perl

examples_dir=examples
harness_dir=harness

here_bash=$(command grep -rc '__sh_bash_in(' "$examples_dir" "$harness_dir" 2>/dev/null \
  | command grep -v 'm6-seam-census-workspace' \
  | awk -F: '{s+=$NF} END {print s+0}')

here_native=$(command grep -rc '__sh_here(' "$examples_dir" "$harness_dir" 2>/dev/null \
  | command grep -v 'm6-seam-census-workspace' \
  | awk -F: '{s+=$NF} END {print s+0}')

printf 'workspace M6 seams (corpus only, excluding query scripts):\n'
printf '  __sh_bash_in( occurrences: %s\n' "$here_bash"
printf '  __sh_here( occurrences:   %s\n' "$here_native"
