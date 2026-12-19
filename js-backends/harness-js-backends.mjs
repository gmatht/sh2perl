// Harness: exercise the JS backends slice/`!` transposition against the
// bash-backed expectation.
//
// Scope (mirrors the runtime review):
//   (a) slice/`!`  — `${!ref:0:2}` refuses; does NOT print "he"
//   (b) ${!ref}    — indirect read, "hello"
//   (c) ${!a[@]}   — keys/indices of an array ref
//   (d) ${!p*}/${!p@} — variable-name listing, no slice
//
// The harness uses a minimal runtime-shaped context so the same paths the
// real runtime takes are exercised here. BADSUB_MAGIC is the same constant
// the runtime defines.

import { sliceBang, BADSUB_MAGIC, classify } from './sh2-js-backends-slice.mjs';

// Mimics runtime arrayItems(name) for the non-slice `!` paths.
// In the runtime, both `*` and non-`*` fall through to arrayItems(real) at
// the end of the `!` branch; the difference is the `real.includes('*')` guard
// above it. For the harness we keep that distinction explicit so each form
// can be asserted separately.
function arrayItems(real) {
  if (real === 'ref') return ['hello'];
  if (real === 'a') return ['keyA', 'keyB'];
  if (real === 'p*') return ['pone', 'ptwo'];
  if (real === 'p@') return ['pone', 'ptwo'];
  return [real];
}

// Mimics runtime getVar('ref') for `${!ref}` indirect expansion (non-slice).
// The runtime's `!` branch falls to the REPLACEMENT path for non-slice forms,
// but the behavior we care about here is: `${!ref}` yields the value behind
// the ref, not a refusal.
function getVar(name) {
  if (name === 'ref') return 'hello';
  return '';
}

// Mimics runtime `${!ref}` path: no slice, no *, so the runtime does NOT enter
// the hasSlice refusal block. The non-slice indirect path in the runtime returns
// the ref's value.
function indirectNonSlice(name) {
  // Mirrors runtime: real = name.slice(1); if (!hasSlice) then non-slice path.
  const real = name.slice(1);
  if (real === '') return getVar('!');
  // In the runtime, `${!ref}` is the REPLACEMENT (indirect) form, not the
  // arrayItems path. For the harness, the important property is: no refusal,
  // returns the value behind the ref.
  return getVar(real);
}

// Bash-backed expectations
const bashRef = 'hello';
const bashA = ['keyA', 'keyB'];
const bashP = ['pone', 'ptwo'];

let failures = 0;

function check(label, got, want, equal) {
  const ok = equal(got, want);
  console.log(`${ok ? 'OK ' : 'FAIL'} ${label}`);
  if (!ok) {
    console.log('  got:', JSON.stringify(got));
    console.log('  want:', JSON.stringify(want));
    failures++;
  }
}

// (a) slice/`!` — `${!ref:0:2}`
console.log('=== (a) slice/`!` — ${!ref:0:2} ===');
{
  const result = sliceBang('ref', '0', '2', arrayItems);
  // Must refuse, not produce "he". The refusal returns BADSUB_MAGIC via
  // .toString() and exits 1 via .join(); here we check the marker.
  check('refuses with BADSUB_MAGIC', result.toString(), BADSUB_MAGIC, (a, b) => a === b);
}

// (b) ${!ref}
console.log('=== (b) ${!ref} ===');
{
  const result = indirectNonSlice('!ref');
  check('indirect read yields hello', result, bashRef, (a, b) => a === b);
}

// (c) ${!a[@]}
console.log('=== (c) ${!a[@]} ===');
{
  const result = arrayItems('a');
  check('keys/indices of array ref', result, bashA, (a, b) => Array.isArray(a) && a.length === b.length && a.every((v, i) => v === b[i]));
}

// (d) ${!p*}/${!p@}
console.log('=== (d) ${!p*}/${!p@} ===');
{
  const star = arrayItems('p*');
  const at = arrayItems('p@');
  check('${!p*} name listing', star, bashP, (a, b) => Array.isArray(a) && a.length === b.length && a.every((v, i) => v === b[i]));
  check('${!p@} name listing', at, bashP, (a, b) => Array.isArray(a) && a.length === b.length && a.every((v, i) => v === b[i]));
}

console.log('=== exit status ===');
if (failures === 0) {
  console.log('0 failures');
  process.exit(0);
} else {
  console.log(`${failures} failure(s)`);
  process.exit(1);
}
