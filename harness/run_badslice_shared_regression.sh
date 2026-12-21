#!/bin/bash
# Shared regression driver for bad sliced `!` forms.
# Exercises each shape through both mirrors:
#   - runtime mirror:     sh2perl/harness/sh2-namespace.mjs
#   - JS backend mirror:  sh2perl/js-backends/sh2-namespace.mjs
#                         + sh2perl/js-backends/sh2-js-backends-slice.mjs
# One stored helper per mirror per shape, so each mirror keeps one artifact
# per shape on disk. The driver also runs each stored helper through its own
# mirror. All runs happen in a temp dir so a process.exit(1) inside Node
# cannot kill the shell session.

set -xuo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
RUNTIME_NS="$ROOT/harness/sh2-namespace.mjs"
JS_NS="$ROOT/js-backends/sh2-namespace.mjs"
JS_SLICE="$ROOT/js-backends/sh2-js-backends-slice.mjs"

usage() {
  cat >&2 <<'USAGE'
Usage:
  bash harness/run_badslice_shared_regression.sh
USAGE
  exit 2
}

if [ "${1:-}" = "--help" ]; then
  usage
fi

mkdir -p "$ROOT/harness/badslice_progs"

SHAPES=(
  "!ref:0:2"
  "!ref:off"
  "!ref:-off"
  "!ref:off:len"
  "!a[@]:0:2"
  "!a[*]:0:2"
  "!p*:0:2"
  "!p[@]:0:2"
  "!prefix@[@]:0:2"
  "!prefix*[@]:0:3"
)

base_of_shape() {
  local out="${1//:/_}"
  printf '%s' "$out"
}

shape_displayname() {
  local shape="$1"
  local displayName="${shape#@}"
  printf '%s' "${displayName%%:*}"
}

write_js_prog() {
  local out="$1"
  local nsPath="$2"
  local displayName="$3"
  local a="$4"
  local b="$5"

  cat > "$out" <<'PROG'
import { sh2 } from 'NSPATH';

const NAME = 'DISPLAYNAME';
const A = AARG;
const B = BARG;

const result = sh2.param('slice', NAME, A, B, '');

const out = [];
out.push(NAME + '=' + (typeof result === 'object' && result !== null
  ? (typeof result.toString === 'function' ? result.toString() : 'NON_STRING_OBJ')
  : String(result)));

if (typeof result === 'object' && result !== null && typeof result.join === 'function' && result.join.length === 0) {
  try {
    result.join();
    out.push(NAME + '=JOIN_DID_NOT_EXIT');
  } catch (e) {
    out.push(NAME + '=JOIN_THREW=' + e.message);
  }
} else {
  out.push(NAME + '=NO_JOIN_WRAPPER');
}

process.stdout.write(out.join('\\n') + '\\n');
PROG

  sed -i "s#NSPATH#${nsPath}#" "$out"
  sed -i "s#DISPLAYNAME#${displayName}#" "$out"
  sed -i "s#AARG#${a}#" "$out"
  sed -i "s#BARG#${b}#" "$out"
}

declare -A ProgA ProgB ProgDisplayName

ProgA["!ref:0:2"]="'0'";        ProgB["!ref:0:2"]="'2'";        ProgDisplayName["!ref:0:2"]="!ref"
ProgA["!ref:off"]="'off'";      ProgB["!ref:off"]="'2'";        ProgDisplayName["!ref:off"]="!ref"
ProgA["!ref:-off"]="'-off'";    ProgB["!ref:-off"]="'2'";       ProgDisplayName["!ref:-off"]="!ref"
ProgA["!ref:off:len"]="'off'";  ProgB["!ref:off:len"]="'len'";  ProgDisplayName["!ref:off:len"]="!ref"
ProgA["!a[@]:0:2"]="'0'";       ProgB["!a[@]:0:2"]="'2'";       ProgDisplayName["!a[@]:0:2"]="!a[@]"
ProgA["!a[*]:0:2"]="'0'";       ProgB["!a[*]:0:2"]="'2'";       ProgDisplayName["!a[*]:0:2"]="!a[*]"
ProgA["!p*:0:2"]="'0'";         ProgB["!p*:0:2"]="'2'";         ProgDisplayName["!p*:0:2"]="!p*"
ProgA["!p[@]:0:2"]="'0'";       ProgB["!p[@]:0:2"]="'2'";       ProgDisplayName["!p[@]:0:2"]="!p[@]"
ProgA["!prefix@[@]:0:2"]="'0'"; ProgB["!prefix@[@]:0:2"]="'2'"; ProgDisplayName["!prefix@[@]:0:2"]="!prefix@[@]"
ProgA["!prefix*[@]:0:3"]="'0'"; ProgB["!prefix*[@]:0:3"]="'3'"; ProgDisplayName["!prefix*[@]:0:3"]="!prefix*[@]"

emit_progs() {
  local nsPath="$1"
  local prefix="$2"
  for shape in "${SHAPES[@]}"; do
    local dn="${ProgDisplayName[$shape]:-}"
    if [ -z "$dn" ]; then
      dn="$(shape_displayname "$shape")"
    fi
    write_js_prog "${ROOT}/harness/badslice_progs/${prefix}_$(base_of_shape "$shape").mjs" \
      "$nsPath" \
      "$dn" \
      "${ProgA[$shape]:-}" \
      "${ProgB[$shape]:-}"
  done
}

emit_progs "$RUNTIME_NS" "runtime"
emit_progs "$JS_NS" "js-backend"

shape_wording() {
  local shape="$1"

  case "$shape" in
    "!ref:0:2")          printf '%s\n' "bash: ref: invalid indirect expansion" ;;
    "!ref:off")          printf '%s\n' "bash: ref: invalid indirect expansion" ;;
    "!ref:-off")         printf '%s\n' "bash: ref: invalid indirect expansion" ;;
    "!ref:off:len")      printf '%s\n' "bash: ref: invalid indirect expansion" ;;
    "!a[@]:0:2")         printf '%s\n' "bash: a[@]: invalid indirect expansion" ;;
    "!a[*]:0:2")         printf '%s\n' "bash: !a[*]: bad substitution" ;;
    "!p*:0:2")           printf '%s\n' "bash: !p*: bad substitution" ;;
    "!p[@]:0:2")         printf '%s\n' "bash: p[@]: invalid indirect expansion" ;;
    "!prefix@[@]:0:2")  printf '%s\n' "bash: prefix: invalid indirect expansion" ;;
    "!prefix*[@]:0:3")  printf '%s\n' "bash: !prefix*[@]: bad substitution" ;;
    *)                   printf '%s\n' "bash: UNKNOWN_SHAPE" ;;
  esac
}

FAILS=0
RUNS=0

run_one() {
  local mirror="$1"
  local shape="$2"
  local displayName="$3"
  local expectedWording="$4"
  local expectedExit="$5"
  local nsCopy="$6"
  local progPrefix="$7"

  RUNS=$(( RUNS + 1 ))

  local prog="${ROOT}/harness/badslice_progs/${progPrefix}_$(base_of_shape "$shape").mjs"
  if [ ! -f "$prog" ]; then
    echo "FAIL: missing program $prog" >&2
    FAILS=$(( FAILS + 1 ))
    return
  fi

  local tmpDir
  tmpDir="$(mktemp -d)"
  local outFile="${tmpDir}/out.txt"
  local errFile="${tmpDir}/err.txt"

  cp "$prog" "${tmpDir}/prog.mjs"
  cp "$nsCopy" "${tmpDir}/sh2-namespace.mjs"
  if [ "$mirror" = "js-backend" ]; then
    cp "$JS_SLICE" "${tmpDir}/sh2-js-backends-slice.mjs"
  fi

  local nodeExit=0
  node "${tmpDir}/prog.mjs" < /dev/null >"$outFile" 2>"$errFile"; nodeExit=$?

  local stdoutText stderrText
  stdoutText="$(cat "$outFile")"
  stderrText="$(cat "$errFile")"

  if ! printf '%s\n' "$stderrText" | grep -qF -- "$expectedWording"; then
    echo "FAIL: [${mirror}] $shape stderr wording mismatch" >&2
    printf '  expected: %s\n' "$expectedWording" >&2
    printf '  actual:   %s\n' "$stderrText" >&2
    FAILS=$(( FAILS + 1 ))
    rm -rf "$tmpDir"
    return
  fi

  if [ "$nodeExit" -ne "$expectedExit" ]; then
    echo "FAIL: [${mirror}] $shape did not exit $expectedExit" >&2
    printf '  expected_exit: %s\n' "$expectedExit" >&2
    printf '  actual_exit: %s\n' "$nodeExit" >&2
    printf '  stderr: %s\n' "$stderrText" >&2
    FAILS=$(( FAILS + 1 ))
    rm -rf "$tmpDir"
    return
  fi

  if printf '%s\n' "$stdoutText" | grep -qE "=${displayName}$|${displayName}="; then
    echo "FAIL: [${mirror}] $shape leaked a value/key/index" >&2
    printf '  stdout: %s\n' "$stdoutText" >&2
    FAILS=$(( FAILS + 1 ))
    rm -rf "$tmpDir"
    return
  fi

  echo "OK:       [${mirror}] $shape refused by emitted program"
  rm -rf "$tmpDir"
}

echo "=== Bad-slice shared regression: runtime mirror ==="
for shape in "${SHAPES[@]}"; do
  base="$(base_of_shape "$shape")"
  run_one "runtime" "$shape" "$(shape_displayname "$shape")" \
    "$(shape_wording "$shape")" "1" "$RUNTIME_NS" "runtime"
done

echo
echo "=== Bad-slice shared regression: JS backend mirror ==="
for shape in "${SHAPES[@]}"; do
  base="$(base_of_shape "$shape")"
  run_one "js-backend" "$shape" "$(shape_displayname "$shape")" \
    "$(shape_wording "$shape")" "1" "$JS_NS" "js-backend"
done

echo
echo "=== Result ==="
echo "runs=$RUNS fails=$FAILS"
if [ "$FAILS" -gt 0 ]; then
  exit 1
fi
exit 0
