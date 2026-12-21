#!/usr/bin/env bash
# Run every JS-backend probe from a fresh temp dir.
# Catches working-directory and relative-import bugs.
set -u
SRC_DIR="$(cd "$(dirname "$0")" && pwd)"
TMP_ROOT="$(mktemp -d)"
TMP_DIR="$TMP_ROOT/sh2perl/js-backends"
mkdir -p "$TMP_DIR"
trap 'rm -rf "$TMP_ROOT"' EXIT
cp "$SRC_DIR"/sh2-namespace.mjs "$SRC_DIR"/sh2-js-backends-slice.mjs "$SRC_DIR"/builtins.json "$TMP_DIR"/
cp "$SRC_DIR"/../js-common.mjs "$TMP_ROOT/sh2perl/js-common.mjs"
pass=0; fail=0; total=0
for f in "$SRC_DIR"/_probe_*.mjs; do
  total=$((total+1))
  base="$(basename "$f")"
  cp "$f" "$TMP_DIR"/
  if (cd "$TMP_DIR" && node "$base" >/tmp/probe_out.txt 2>&1); then
    pass=$((pass+1))
  else
    fail=$((fail+1))
    echo "FAIL $base"
    cat /tmp/probe_out.txt | tail -5
  fi
done
echo "probes: total=$total pass=$pass fail=$fail"
[ "$fail" -eq 0 ]
