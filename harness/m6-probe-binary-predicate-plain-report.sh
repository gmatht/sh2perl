#!/usr/bin/env bash
set -euo pipefail
cd /home/john/src/sh2loop/sh2perl

src=probe_hist.sh
py_out=probe_hist_report.py

./target/debug/python_backend "$src" > "$py_out" 2>/dev/null || true

native=$(command grep -cE 'os\.path\.(exists|getmtime|samefile)' "$py_out" || true)
fallback=$(command grep -cE '__sh_bash\(' "$py_out" || true)

printf '\n=== result ===\n'
printf 'native os.path predicate lines for -nt/-ot/-ef: %s\n' "$native"
printf '__sh_bash( lines total: %s\n' "$fallback"
printf '\n=== exact rendered lines for the binary-predicate bodies ===\n'
command grep -nE '\[ -nt|\[ -ot|\[ -ef' "$py_out" || true
