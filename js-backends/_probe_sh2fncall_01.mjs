// Standalone probe for the minimal sh2.fnCall export on the JS backend.
// Assertions match observed behavior of sh2perl/harness/sh2-namespace.mjs
// fnCall(name, args): argument flattening, magic markers, function dispatch,
// positional save/restore, return status, builtin fallback, command-not-found
// status 127, and RETURN-signal unwinding.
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
  return 0;
});
let ret = sh2.fnCall('probe_helper', ['a', ['b', 'c'], ['d'], 42]);
assert.equal(ret, true);
assert.equal(sh2.lastExit, 0);
assert.deepEqual(seenArgs, ['a', 'b', 'c', 'd', '42']);
assert.deepEqual(seenPositional, ['a', 'b', 'c', 'd', '42']);
assert.deepEqual(sh2.positional, ['orig']);

// Value arrays stay one container; raw objects pass through untouched.
const valueArray = [{ x: 1 }];
const rawObject = { k: 'v' };
seenArgs = undefined;
sh2.functions.set('probe_values', function (...args) {
  seenArgs = args;
  return 0;
});
assert.equal(sh2.fnCall('probe_values', [valueArray, rawObject]), true);
assert.equal(seenArgs.length, 2);
assert.equal(seenArgs[0], valueArray);
assert.equal(seenArgs[1], rawObject);

// Return status conversion: string '0'/'1' and numbers.
sh2.functions.set('ret0', () => '0');
sh2.functions.set('ret1', () => '1');
sh2.functions.set('ret5', () => 5);
sh2.functions.set('ret2str', () => '2');
sh2.functions.set('retundef', () => undefined);
assert.equal(sh2.fnCall('ret0', []), true);
assert.equal(sh2.lastExit, 0);
assert.equal(sh2.fnCall('ret1', []), false);
assert.equal(sh2.lastExit, 1);
assert.equal(sh2.fnCall('ret5', []), false);
assert.equal(sh2.lastExit, 5);
sh2.lastExit = 0;
assert.equal(sh2.fnCall('ret2str', []), true);
assert.equal(sh2.lastExit, 0);
sh2.lastExit = 0;
assert.equal(sh2.fnCall('retundef', []), true);
assert.equal(sh2.lastExit, 0);

// BADSUB/ARITH magic skip the function and return false with lastExit 1.
let called = false;
sh2.functions.set('probe_called', () => { called = true; return 0; });
assert.equal(sh2.fnCall('probe_called', ['x', BADSUB_MAGIC]), false);
assert.equal(sh2.lastExit, 1);
assert.equal(called, false);
assert.equal(sh2.fnCall('probe_called', [ARITH_BAD_MAGIC]), false);
assert.equal(sh2.lastExit, 1);
assert.equal(called, false);

// ARRAY_LIT placeholder is dropped; PS magic materializes to a temp file;
// GLOB magic expands or stays literal when no match.
seenArgs = undefined;
sh2.functions.set('probe_magic', function (...args) {
  seenArgs = args;
  return 0;
});
assert.equal(sh2.fnCall('probe_magic', ['x', ARRAY_LIT_MAGIC, 'y']), true);
assert.deepEqual(seenArgs, ['x', 'y']);
assert.equal(sh2.fnCall('probe_magic', [PS_MAGIC + 'hello']), true);
const psPath = seenArgs[0];
assert.ok(fs.existsSync(psPath));
assert.equal(fs.readFileSync(psPath, 'utf8'), 'hello\n');
fs.rmSync(path.dirname(psPath), { recursive: true, force: true });

const globDir = fs.mkdtempSync(path.join(os.tmpdir(), 'sh2-fncall-glob-'));
fs.writeFileSync(path.join(globDir, 'b.txt'), '');
fs.writeFileSync(path.join(globDir, 'a.txt'), '');
fs.writeFileSync(path.join(globDir, '.hidden.txt'), '');
assert.equal(sh2.fnCall('probe_magic', [GLOB_MAGIC + path.join(globDir, '*.txt')]), true);
assert.deepEqual(seenArgs, [
  path.join(globDir, 'a.txt'),
  path.join(globDir, 'b.txt'),
]);
assert.equal(sh2.fnCall('probe_magic', [GLOB_MAGIC + path.join(globDir, '*.md')]), true);
assert.deepEqual(seenArgs, [path.join(globDir, '*.md')]);
fs.rmSync(globDir, { recursive: true, force: true });

// Missing function falls back to the sync builtin table (echo).
let cap = captureStream(process.stdout, () => sh2.fnCall('echo', ['fallback']));
assert.equal(cap.out, 'fallback\n');
assert.equal(cap.ret, true);
assert.equal(sh2.lastExit, 0);

// Missing function with no builtin: command-not-found on stderr, status 127.
sh2.argv0 = 'sh';
sh2._srcLines = undefined;
cap = captureStream(process.stderr, () => sh2.fnCall('sh2_probe_missing_cmd', []));
assert.equal(cap.ret, false);
assert.equal(sh2.lastExit, 127);
assert.equal(cap.out, 'sh: sh2_probe_missing_cmd: command not found\n');

// RETURN signal unwinds to the function status and restores positional.
sh2.positional = ['keep'];
sh2.functions.set('probe_return', function () {
  sh2.return(3);
});
assert.equal(sh2.fnCall('probe_return', ['a']), false);
assert.equal(sh2.lastExit, 3);
assert.deepEqual(sh2.positional, ['keep']);
sh2.functions.set('probe_return0', function () {
  sh2.return(0);
});
assert.equal(sh2.fnCall('probe_return0', []), true);
assert.equal(sh2.lastExit, 0);

// A non-RETURN exception rethrows and still restores positional.
sh2.positional = ['keep2'];
sh2.functions.set('probe_throw', function () {
  throw new Error('boom');
});
assert.throws(() => sh2.fnCall('probe_throw', ['a']), { message: 'boom' });
assert.deepEqual(sh2.positional, ['keep2']);

process.stdout.write('ok\nsh2.fnCall probe: all assertions passed\n');
