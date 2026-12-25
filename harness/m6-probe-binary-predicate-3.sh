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
./target/debug/python_backend "$src" > "$py_path" 2>py.err || true
printf '=== stderr ===\n'
cat py.err || true
printf '\n=== whole rendered file ===\n'
cat "$py_path"
printf '\n=== predicate / fallback lines ===\n'
command grep -nE 'os\.path\.(exists|getmtime|samefile)|__sh_bash\(' "$py_path" || true
rm -f "$src" "$py_path" py.err
