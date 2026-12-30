#!/usr/bin/env bash
set -uo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
NS="$ROOT/sh2perl/js-backends/sh2-namespace.mjs"

if [ ! -f "$NS" ]; then
  echo "FAIL: namespace missing: $NS" >&2
  exit 1
fi

# variants: real|a|b|expected_js_keyword
variants=(
  "ref|0|2|invalid indirect expansion"
  "ref|off||invalid indirect expansion"
  "ref|-off||invalid indirect expansion"
  "ref|off|len|invalid indirect expansion"
  "a[@]|0|2|invalid indirect expansion"
  "a[*]|0|2|bad substitution"
  "p*|0|2|bad substitution"
  "p[@]|0|2|invalid indirect expansion"
  "prefix@[@]|0|2|invalid indirect expansion"
  "prefix*[@]|0|3|bad substitution"
)

tmpdir="$(mktemp -d)"
cleanup() { rm -rf "$tmpdir"; }
trap cleanup EXIT

pass=0; fail=0
for v in "${variants[@]}"; do
  IFS='|' read -r real a b kw <<< "$v"
  # Build bash form
  if [ -z "$a" ] && [ -z "$b" ]; then
    form="!${real}"
  elif [ -z "$b" ]; then
    form="!${real}:${a}"
  else
    form="!${real}:${a}:${b}"
  fi

  # JS run
  jsprog="$tmpdir/js_${real//[^a-zA-Z0-9]/_}.mjs"
  cat > "$jsprog" <<NODE
const { sh2 } = await import('file://$NS');
const r = sh2.param('slice', '!$real', '$a', '$b');
const s = sh2.join(r);
process.stdout.write(String(s));
NODE
  node "$jsprog" >"$tmpdir/js.out" 2>"$tmpdir/js.err"
  js_exit=$?
  # bash run
  bashprog="$tmpdir/bash_${real//[^a-zA-Z0-9]/_}.sh"
  cat > "$bashprog" <<BASH
#!/bin/bash
# Leave variables unset so bash treats each sliced ! form as a refusal,
# matching the harness_roundtrip.sh (a) convention.
printf '%s\n' "\${$form}" 2>&1
BASH
  bash "$bashprog" >"$tmpdir/bash.out" 2>"$tmpdir/bash.err"
  bash_exit=$?

  ok=1
  if [ "$js_exit" != "1" ]; then ok=0; fi
  if [ "$bash_exit" != "1" ]; then ok=0; fi
  if ! grep -qF "$kw" "$tmpdir/js.err"; then ok=0; fi

  if [ "$ok" = "1" ]; then
    pass=$((pass+1))
    echo "OK  $form (exit js=$js_exit bash=$bash_exit; js stderr has '$kw')"
  else
    fail=$((fail+1))
    echo "FAIL $form (js_exit=$js_exit bash_exit=$bash_exit)"
    echo "  js stderr: $(cat "$tmpdir/js.err")"
    echo "  bash stderr: $(cat "$tmpdir/bash.err")"
  fi
done

echo
echo "refusal variants: pass=$pass fail=$fail total=${#variants[@]}"
exit $([ "$fail" = "0" ] && echo 0 || echo 1)
'