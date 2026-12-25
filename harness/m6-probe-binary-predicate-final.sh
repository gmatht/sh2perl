#!/usr/bin/env bash
set -euo pipefail
cd /home/john/src/sh2loop/sh2perl

src=probe_hist.sh
py_out=probe_hist_final.py

printf '=== render command ===\n'
printf './target/debug/python_backend %s > %s 2>/dev/null\n' "$src" "$py_out"

./target/debug/python_backend "$src" > "$py_out" 2>/dev/null || true

printf '\n=== native predicate lines (os.path.exists/getmtime/samefile) ===\n'
command grep -nE 'os\.path\.(exists|getmtime|samefile)' "$py_out" || true

printf '\n=== __sh_bash( lines ===\n'
command grep -nE '__sh_bash\(' "$py_out" || true

printf '\n=== sample rendered lines for the binary-predicate bodies ===\n'
command grep -nE '\[ -nt|\[ -ot|\[ -ef' "$py_out" || true
