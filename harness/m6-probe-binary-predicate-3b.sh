#!/usr/bin/env bash
set -euo pipefail
cd /home/john/src/sh2loop/sh2perl

src=$(mktemp)
cat > "$src" <<'EOF'
#!/bin/bash
grep -q hello <<< "hello world" && echo yes || echo no
EOF

py_path=$(mktemp --suffix=.py)
./target/debug/python_backend "$src" > "$py_path" 2>py.err || true
printf '=== stderr ===\n'
cat py.err || true
printf '\n=== whole rendered file ===\n'
cat "$py_path"
printf '\n=== here-related lines ===\n'
command grep -nE '__sh_here|__sh_bash_in' "$py_path" || true
rm -f "$src" "$py_path" py.err
