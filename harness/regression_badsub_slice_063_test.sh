#!/bin/bash
# Regression test: the emitted program for the simplest bad sliced `!` shape
# from sh2perl/examples/063_04_complex_parameter_expansion.sh line 6 refuses it.
#
# Tracked source locus (verified against git HEAD):
#   sh2perl/examples/063_04_complex_parameter_expansion.sh line 6
#   shape: echo "${!prefix*[@]:0:3}"
#
# This is an emitted-program refusal test, not a JS backend exec smoke test.
# The JS exec gap is tracked separately in sh2perl/js-backends/EXEC_GAP.md.

set -eu

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PROG="$ROOT/js-backends/_test_program_063_04.mjs"
NS="$ROOT/harness/sh2-namespace.mjs"

expected_marker="$(printf '\u0001SH2BADSUB\u0001')"

# --- run emitted program ---
outtmp="$(mktemp -d)"
mkdir -p "$outtmp/js"
cp "$PROG" "$outtmp/js/prog.mjs"
cp "$NS" "$outtmp/js/sh2-namespace.mjs"
node "$outtmp/js/prog.mjs" >"$outtmp/out.txt" 2>"$outtmp/err.txt" || true
emitted="$(cat "$outtmp/out.txt")"
emitted_err="$(cat "$outtmp/err.txt")"
node_exit=$?
rm -rf "$outtmp"

if ! printf '%s\n' "$emitted" | grep -qE "RESULT=${expected_marker}"; then
  echo "FAIL: emitted program did not refuse the bad shape with BADSUB_MAGIC" >&2
  exit 1
fi

if printf '%s\n' "$emitted" | grep -qE 'RESULT=prefix|RESULT=\['; then
  echo "FAIL: emitted program produced a value/key/index for the bad shape" >&2
  exit 1
fi

# If the emitted program somehow succeeds and prints no marker, that is a
# regression. The refusal path can also show up as stderr wording or a
# non-zero exit, but with the current emitted program the marker is the
# primary refusal signal.
if [ "$node_exit" -eq 0 ] && ! printf '%s\n' "$emitted_err" | grep -qE 'bad substitution|invalid indirect expansion|SH2BADSUB'; then
  echo "FAIL: emitted program exited 0 with no refusal signal" >&2
  exit 1
fi

# --- bash reference ---
bash_errfile="$(mktemp)"
bash_errfile_runner="$(mktemp -d)/bashref.sh"
mkdir -p "$(dirname "$bash_errfile_runner")"
printf '%s\n' '#!/bin/bash' 'printf "%s\n" "${!prefix*[@]:0:3}"' >"$bash_errfile_runner"
chmod +x "$bash_errfile_runner"
set +e
bash "$bash_errfile_runner" </dev/null >/dev/null 2>"$bash_errfile"
bash_exit=$?
set -e
bash_err_content="$(cat "$bash_errfile")"
rm -f "$bash_errfile" "$bash_errfile_runner"

if ! printf '%s' "$bash_err_content" | grep -qE 'bad substitution|invalid indirect expansion'; then
  echo "FAIL: bash stderr missing expected bad-sub refusal wording" >&2
  exit 1
fi

if [ "$bash_exit" -eq 0 ]; then
  echo "FAIL: bash should refuse the bad shape with non-zero exit" >&2
  exit 1
fi

echo "OK: bad sliced ! shape refused by emitted program"
