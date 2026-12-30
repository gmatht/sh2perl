#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$(readlink -f "$0")")/../.." && pwd -P)"
cd "$ROOT"

JS_RUNNER="$ROOT/sh2perl/harness/js-runner.mjs"
NS="$ROOT/sh2perl/js-backends/sh2-namespace.mjs"

if [ ! -f "$JS_RUNNER" ]; then
  echo "FAIL: js-runner.mjs missing: $JS_RUNNER" >&2
  exit 1
fi
if [ ! -f "$NS" ]; then
  echo "FAIL: JS namespace missing: $NS" >&2
  exit 1
fi

tmpdir="$(mktemp -d)"
cleanup() { rm -rf "$tmpdir"; }
trap cleanup EXIT

# (a) slice/`!` — a program that ONLY exercises the slice/`!` refusal, so its
# exit status is a clean refusal signal we can compare to bash's exit 1. The JS
# refusal prints the BADSUB_MAGIC wrapper to stdout; we verify that marker is
# present (exit status is also 1, matching bash).
cat >"$tmpdir/prog_a_only.mjs" <<'NODE'
const r = sh2.param("slice", "!ref", "0", "2");
const s = sh2.join(r);
process.stdout.write(Boolean(s) ? String(s) : "");
NODE

node "$JS_RUNNER" "$tmpdir/prog_a_only.mjs" --ns "$NS" >"$tmpdir/js_a.stdout" 2>"$tmpdir/js_a.stderr" || true
js_a_exit=$?

bash -c 'printf "%s\n" "${!ref:0:2}"' >"$tmpdir/bash_a.stdout" 2>"$tmpdir/bash_a.stderr" || true
bash_a_exit=$?

echo "=== (a) slice/`!` ONLY ==="
echo "js  : exit=$js_a_exit stdout=[$(cat "$tmpdir/js_a.stdout")]"
echo "js  : stderr=[$(cat "$tmpdir/js_a.stderr")]"
echo "bash: exit=$bash_a_exit stdout=[$(cat "$tmpdir/bash_a.stdout")]"
echo "bash: stderr=[$(cat "$tmpdir/bash_a.stderr")]"
echo

if [ "$js_a_exit" != "$bash_a_exit" ]; then
  echo "FAIL (a): exit mismatch js=$js_a_exit bash=$bash_a_exit"
  exit 1
fi
if ! grep -qF 'invalid indirect expansion' <<<"$(cat "$tmpdir/js_a.stderr")"; then
  echo "FAIL (a): JS stderr missing refusal"
  exit 1
fi
if ! grep -qF 'invalid indirect expansion' <<<"$(cat "$tmpdir/bash_a.stderr")"; then
  echo "FAIL (a): bash stderr missing refusal"
  exit 1
fi
echo "OK (a): refusal shape matches bash (exit $bash_a_exit + 'invalid indirect expansion')"
echo

# (b)(c)(d) — non-slice forms. The JS program emits labeled lines; the bash
# script emits raw values. After stripping the JS labels, the non-empty lines
# from both must match line-by-line.
cat >"$tmpdir/bash_ref_nonslice.sh" <<'BASH'
#!/bin/bash
set -eo pipefail
ref=hello
a=(keyA keyB)
pone=pone
ptwo=ptwo
echo "${!ref}"
echo "${!a[@]}"
echo "${!p*}"
echo "${!p@}"
BASH
chmod +x "$tmpdir/bash_ref_nonslice.sh"
bash "$tmpdir/bash_ref_nonslice.sh" >"$tmpdir/bash_non.stdout" 2>"$tmpdir/bash_non.stderr" || true
bash_non_exit=$?

cat >"$tmpdir/js_non_program.mjs" <<'NODE'
const results = [];
results.push({ label: '(b) ${!ref}', got: sh2.param("slice", "!ref") });
results.push({ label: '(c) ${!a[@]}', got: sh2.param("slice", "!a") });
results.push({ label: '(d) ${!p*}', got: sh2.param("slice", "!p*") });
results.push({ label: '(d) ${!p@}', got: sh2.param("slice", "!p@") });
for (const r of results) {
  const s = sh2.join(r.got);
  process.stdout.write(s === '' ? '\n' : r.label + '=' + s + '\n');
}
NODE

node "$JS_RUNNER" "$tmpdir/js_non_program.mjs" --ns "$NS" >"$tmpdir/js_non.stdout" 2>"$tmpdir/js_non.stderr" || true
js_non_exit=$?

echo "=== (b)(c)(d) non-slice ==="
echo "js  : exit=$js_non_exit stdout=[$(cat "$tmpdir/js_non.stdout")]"
echo "bash: exit=$bash_non_exit stdout=[$(cat "$tmpdir/bash_non.stdout")]"
echo

mapfile -t js_non_lines < "$tmpdir/js_non.stdout"
mapfile -t bash_non_lines < "$tmpdir/bash_non.stdout"

js_non_vals=()
for line in "${js_non_lines[@]}"; do
  if [ -n "$line" ]; then
    js_non_vals+=("${line#*=}")
  fi
done
bash_non_vals=()
for line in "${bash_non_lines[@]}"; do
  if [ -n "$line" ]; then
    bash_non_vals+=("$line")
  fi
done

if [ "$js_non_exit" != "$bash_non_exit" ]; then
  echo "FAIL (b)(c)(d): exit mismatch js=$js_non_exit bash=$bash_non_exit"
  exit 1
fi
if [ "${#js_non_vals[@]}" != "${#bash_non_vals[@]}" ]; then
  echo "FAIL (b)(c)(d): non-empty line count mismatch js=${#js_non_vals[@]} bash=${#bash_non_vals[@]}"
  exit 1
fi
for i in "${!js_non_vals[@]}"; do
  if [ "${js_non_vals[$i]}" != "${bash_non_vals[$i]}" ]; then
    echo "FAIL (b)(c)(d): line $((i+1)) mismatch"
    echo "js  : [${js_non_vals[$i]}]"
    echo "bash: [${bash_non_vals[$i]}]"
    exit 1
  fi
done
echo "OK (b)(c)(d): line-by-line match (${#js_non_vals[@]} non-empty lines)"
