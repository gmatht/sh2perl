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
assert.equal(sh2.getVar('ref'), 'hello');
assert.equal(sh2.getVar('missing_name_xyz'), '');

// param: length path and non-slice fallback.
assert.equal(sh2.param('slice', '#arr[@]', 0, 2, ''), '0');
assert.equal(sh2.param('other', 'x', 0, 0, ''), '');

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
assert.equal(sh2.BADSUB_MAGIC, BADSUB_MAGIC);
assert.equal(sh2.ARITH_BAD_MAGIC, ARITH_BAD_MAGIC);
assert.equal(sh2.BUILTIN_NAMES instanceof Array, true);

sh2.lastExit = 0;
process.stdout.write('ok\nsh2 exports probe: all assertions passed\n');
await sh2._finish();
