#!/usr/bin/env bash
set -euo pipefail
cd /home/john/src/sh2loop/sh2perl

src=$(mktemp)
cat > "$src" <<'EOF'
#!/bin/bash
if [ -nt /a /b ]; then echo nt; else echo not_nt; fi
if [ -ot /a /b ]; then echo ot; else echo not_ot; fi
if [ -ef /a /b ]; then echo ef; else echo not_ef; fi
EOF

py_path=$(mktemp --suffix=.py)
./bin/otranspilerl-cli --target py --input "$src" > "$py_path" 2>/dev/null || true

printf '=== rendered lines mentioning a predicate ===\n'
command grep -nE 'os\.path\.(exists|getmtime|samefile)|__sh_bash\(' "$py_path" || true
printf '\n=== does it fallback to __sh_bash for the binary predicates? ===\n'
if command grep -qE '__sh_bash\(.*\[' "$py_path"; then
  printf 'YES — binary predicates fall back to bash\n'
else
  printf 'NO — no __sh_bash([ ... ]) line in the render\n'
fi
printf '\n=== raw rendered tail ===\n'
tail -n 40 "$py_path"
rm -f "$src" "$py_path"
