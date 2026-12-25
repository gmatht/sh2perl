#!/usr/bin/env bash
set -euo pipefail
cd /home/john/src/sh2loop/sh2perl

here_bash=$(command grep -rc '__sh_bash_in(' examples harness 2>/dev/null | awk -F: '{s+=$NF} END {print s+0}')
here_native=$(command grep -rc '__sh_here(' examples harness 2>/dev/null | awk -F: '{s+=$NF} END {print s+0}')

printf 'workspace M6 seams over examples+harness:\n'
printf '  __sh_bash_in( call sites/text lines: %s\n' "$here_bash"
printf '  __sh_here( call sites/text lines:   %s\n' "$here_native"
