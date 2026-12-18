// Standalone probe for the minimal sh2.fnValue export on the JS backend.
// Assertions match observed behavior of sh2perl/harness/sh2-namespace.mjs
// fnValue(name, args): argument flattening, magic markers, function dispatch,
// positional save/restore, value return, builtin fallback, command-not-found
// status 127, and RETURN-signal value unwinding.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { sh2 } from './sh2-namespace.mjs';

const BADSUB_MAGIC = '\u0001SH2BADSUB\u0001';
const ARITH_BAD_MAGIC = '\u0001SH2ARITH\u0001';
const PS_MAGIC = '\u0001SH2PS\u0001';
const ARRAY_LIT_MAGIC = '\u0001SH2ARRLIT\u0001';
const GLOB_MAGIC = '\u0001SH2GLOB\u0001';

function captureStream(stream, fn) {
  let out = '';
  const orig = stream.write;
  stream.write = (chunk) => {
    out += String(chunk);
    return true;
  };
  try {
    const ret = fn();
    return { out, ret };
  } finally {
    stream.write = orig;
  }
}

// Basic function dispatch, flattening, and positional save/restore.
let seenArgs;
let seenPositional;
sh2.positional = ['orig'];
sh2.functions.set('probe_helper', function (...args) {
  seenArgs = args;
  seenPositional = [...sh2.positional];
  return 'value-result';
});
let ret = sh2.fnValue('probe_helper', ['a', ['b', 'c'], ['d'], 42]);
assert.equal(ret, 'value-result');
assert.deepEqual(seenArgs, ['a', 'b', 'c', 'd', '42']);
assert.deepEqual(seenPositional, ['a', 'b', 'c', 'd', '42']);
assert.deepEqual(sh2.positional, ['orig']);

// Return values of various kinds pass through unchanged.
sh2.functions.set('retNum', () => 7);
sh2.functions.set('retObj', () => ({ k: 9 }));
sh2.functions.set('retUndef', () => undefined);
assert.equal(sh2.fnValue('retNum', []), 7);
assert.deepEqual(sh2.fnValue('retObj', []), { k: 9 });
assert.equal(sh2.fnValue('retUndef', []), undefined);

// Value arrays stay one container; raw objects pass through untouched.
const valueArray = [{ x: 1 }];
const rawObject = { k: 'v' };
seenArgs = undefined;
sh2.functions.set('probe_values', function (...args) {
  seenArgs = args;
  return 'ok';
});
assert.equal(sh2.fnValue('probe_values', [valueArray, rawObject]), 'ok');
assert.equal(seenArgs.length, 2);
assert.equal(seenArgs[0], valueArray);
assert.equal(seenArgs[1], rawObject);

// BADSUB/ARITH magic skip the function and return '0' with lastExit 1.
let called = false;
sh2.functions.set('probe_called', () => { called = true; return 'ok'; });
assert.equal(sh2.fnValue('probe_called', ['x', BADSUB_MAGIC]), '0');
assert.equal(sh2.lastExit, 1);
assert.equal(called, false);
assert.equal(sh2.fnValue('probe_called', [ARITH_BAD_MAGIC]), '0');
assert.equal(sh2.lastExit, 1);
assert.equal(called, false);

// ARRAY_LIT placeholder is dropped; PS magic materializes to a temp file;
// GLOB magic expands or stays literal when no match.
seenArgs = undefined;
sh2.functions.set('probe_magic', function (...args) {
  seenArgs = args;
  return 'ok';
});
assert.equal(sh2.fnValue('probe_magic', ['x', ARRAY_LIT_MAGIC, 'y']), 'ok');
assert.deepEqual(seenArgs, ['x', 'y']);
assert.equal(sh2.fnValue('probe_magic', [PS_MAGIC + 'hello']), 'ok');
const psPath = seenArgs[0];
assert.ok(fs.existsSync(psPath));
assert.equal(fs.readFileSync(psPath, 'utf8'), 'hello\n');
fs.rmSync(path.dirname(psPath), { recursive: true, force: true });

const globDir = fs.mkdtempSync(path.join(os.tmpdir(), 'sh2-fnvalue-glob-'));
fs.writeFileSync(path.join(globDir, 'b.txt'), '');
fs.writeFileSync(path.join(globDir, 'a.txt'), '');
fs.writeFileSync(path.join(globDir, '.hidden.txt'), '');
assert.equal(sh2.fnValue('probe_magic', [GLOB_MAGIC + path.join(globDir, '*.txt')]), 'ok');
assert.deepEqual(seenArgs, [
  path.join(globDir, 'a.txt'),
  path.join(globDir, 'b.txt'),
]);
assert.equal(sh2.fnValue('probe_magic', [GLOB_MAGIC + path.join(globDir, '*.md')]), 'ok');
assert.deepEqual(seenArgs, [path.join(globDir, '*.md')]);
fs.rmSync(globDir, { recursive: true, force: true });

// Missing function falls back to the sync builtin table (echo).
let cap = captureStream(process.stdout, () => sh2.fnValue('echo', ['fallback']));
assert.equal(cap.out, 'fallback\n');
assert.equal(cap.ret, true);

// Missing function with no builtin: command-not-found on stderr, status 127, returns '0'.
sh2.argv0 = 'sh';
sh2._srcLines = undefined;
cap = captureStream(process.stderr, () => sh2.fnValue('sh2_probe_missing_cmd', []));
assert.equal(cap.ret, '0');
assert.equal(sh2.lastExit, 127);
assert.equal(cap.out, 'sh: sh2_probe_missing_cmd: command not found\n');

// RETURN signal unwinds to the carried value and restores positional.
sh2.positional = ['keep'];
sh2.functions.set('probe_return', function () {
  sh2.return(3);
});
assert.equal(sh2.fnValue('probe_return', ['a']), 3);
assert.equal(sh2.lastExit, 3);
assert.deepEqual(sh2.positional, ['keep']);
sh2.functions.set('probe_return0', function () {
  sh2.return(0);
});
assert.equal(sh2.fnValue('probe_return0', []), 0);

// A non-RETURN exception rethrows and still restores positional.
sh2.positional = ['keep2'];
sh2.functions.set('probe_throw', function () {
  throw new Error('boom');
});
assert.throws(() => sh2.fnValue('probe_throw', ['a']), { message: 'boom' });
assert.deepEqual(sh2.positional, ['keep2']);

process.stdout.write('ok\nsh2.fnValue probe: all assertions passed\n');
