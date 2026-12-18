#!/bin/bash
# Minimal driver for a manifest-based regression run.
#
# Usage:
#   bash sh2perl/js-backends/run_regression_manifest.sh <manifest>
#
# The manifest lines that end with .sh are run in order. Non-comment,
# non-empty lines that are not .sh paths are skipped.
#
# This is a small harness so regression controls can be listed and executed
# rather than only documented. It is intentionally minimal.

set -eu

if [ "$#" -ne 1 ]; then
  echo "Usage: bash $0 <manifest>" >&2
  exit 1
fi

manifest="$1"
root="$(cd "$(dirname "$0")/.." && pwd)"

if [ ! -f "$manifest" ]; then
  echo "Manifest not found: $manifest" >&2
  exit 1
fi

total=0
passed=0
failed=0

while IFS= read -r line || [ -n "$line" ]; do
  case "$line" in
    \#*|"") continue ;;
  esac

  case "$line" in
    *.sh) script="$line" ;;
    *) continue ;;
  esac

  if [ "${script#/}" = "$script" ]; then
    script="$root/$script"
  fi

  if [ ! -f "$script" ]; then
    echo "SKIP: $script (not found)" >&2
    total=$((total + 1))
    continue
  fi

  total=$((total + 1))
  if bash "$script"; then
    passed=$((passed + 1))
  else
    echo "FAIL: $script" >&2
    failed=$((failed + 1))
  fi
done < "$manifest"

echo "REGRESSION_RESULT=total=$total passed=$passed failed=$failed"

if [ "$failed" -gt 0 ]; then
  exit 1
fi
exit 0
