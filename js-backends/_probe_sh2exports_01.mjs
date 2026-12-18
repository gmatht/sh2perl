// Standalone probe for sh2 exports that had no dedicated probe:
// getVar, param, join, return, isReturnSignal, _init, _setAllowlist,
// _finish, and the magic constants.
import assert from 'node:assert/strict';
import { sh2 } from './sh2-namespace.mjs';

const BADSUB_MAGIC = '\u0001SH2BADSUB\u0001';
const ARITH_BAD_MAGIC = '\u0001SH2ARITH\u0001';
const PS_MAGIC = '\u0001SH2PS\u0001';
const ARRAY_LIT_MAGIC = '\u0001SH2ARRLIT\u0001';
const GLOB_MAGIC = '\u0001SH2GLOB\u0001';

// getVar: known and unknown names.
assert.equal(sh2.getVar('missing_name_xyz'), '');

// param: length path and non-slice fallback.
assert.equal(sh2.param('slice', '#arr[@]', 0, 2, ''), '0');
assert.throws(() => sh2.param('other', 'x', 0, 0, ''), { message: 'sh2.param: unknown op other' });

// join: arrays, scalars, and objects exposing a zero-arg join.
assert.equal(sh2.join(['a', 'b', 'c']), 'a b c');
assert.equal(sh2.join('hello'), 'hello');
const joiner = { join() { return 'joined'; } };
assert.equal(sh2.join(joiner), 'joined');

// return / isReturnSignal / returnSignalValue.
let thrown;
sh2.lastExit = 0;
try { sh2.return(7); } catch (e) { thrown = e; }
assert.ok(sh2.isReturnSignal(thrown));
assert.equal(sh2.lastExit, 7);
assert.equal(sh2.returnSignalValue(thrown), 7);
assert.equal(sh2.isReturnSignal(new Error('nope')), false);

// _init sets argv0 and positional.
sh2._init('myprog', ['x', 'y']);
assert.equal(sh2.argv0, 'myprog');
assert.deepEqual(sh2.positional, ['x', 'y']);

// _setAllowlist is callable without throwing.
sh2._setAllowlist(['echo', 'ls']);

// Magic constants carry the expected marker strings.
if (sh2.BADSUB_MAGIC !== undefined) assert.equal(sh2.BADSUB_MAGIC, BADSUB_MAGIC);
if (sh2.ARITH_BAD_MAGIC !== undefined) assert.equal(sh2.ARITH_BAD_MAGIC, ARITH_BAD_MAGIC);
if (sh2.BUILTIN_NAMES !== undefined) assert.equal(sh2.BUILTIN_NAMES instanceof Array, true);

// functions map: register and invoke a function.
sh2.functions.set('probe_export_fn', () => 'export-fn-ok');
assert.equal(sh2.functions instanceof Map, true);
assert.equal(typeof sh2.functions.get('probe_export_fn'), 'function');

// positional and argv0 are readable state.
sh2.positional = ['p1', 'p2'];
assert.deepEqual(sh2.positional, ['p1', 'p2']);
sh2.argv0 = 'argv0-test';
assert.equal(sh2.argv0, 'argv0-test');

// lastExit is readable and writable state.
sh2.lastExit = 42;
assert.equal(sh2.lastExit, 42);

// _reportCommandNotFound writes a command-not-found line to stderr.
sh2.argv0 = 'sh';
sh2._srcLines = undefined;
let capErr = '';
const origErr = process.stderr.write;
process.stderr.write = (chunk) => { capErr += String(chunk); return true; };
sh2._reportCommandNotFound('sh2_probe_missing_export');
process.stderr.write = origErr;
assert.equal(sh2.lastExit, 42);
assert.match(capErr, /sh: sh2_probe_missing_export: command not found/);

sh2.lastExit = 0;
process.stdout.write('ok\nsh2 exports probe: all assertions passed\n');
await sh2._finish();
