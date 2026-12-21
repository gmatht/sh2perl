// Standalone probe for the minimal sh2.builtin export on the JS backend.
// Assertions match observed behavior of sh2perl/harness/sh2-namespace.mjs
// builtin(name, args, env): env application, argument flattening, exact
// BADSUB/ARITH marker returns, echo output, and unknown-name throw.
import assert from 'node:assert/strict';
import { sh2 } from './sh2-namespace.mjs';

const BADSUB_MAGIC = '\u0001SH2BADSUB\u0001';
const ARITH_BAD_MAGIC = '\u0001SH2ARITH\u0001';

function captureStdout(fn) {
  let out = '';
  const orig = process.stdout.write;
  process.stdout.write = (chunk) => {
    out += String(chunk);
    return true;
  };
  try {
    const ret = fn();
    return { out, ret };
  } finally {
    process.stdout.write = orig;
  }
}

// echo output and status.
let r = captureStdout(() => sh2.builtin('echo', ['ok']));
assert.equal(r.out, 'ok\n');
assert.equal(r.ret, true);
assert.equal(sh2.lastExit, 0);

// echo -n and -e forms.
r = captureStdout(() => sh2.builtin('echo', ['-n', 'a', 'b']));
assert.equal(r.out, 'a b');
assert.equal(r.ret, true);
r = captureStdout(() => sh2.builtin('echo', ['-e', 'a\\nb\\tc']));
assert.equal(r.out, 'a\nb\tc\n');
assert.equal(r.ret, true);

// Argument flattening converts array items to strings in order.
r = captureStdout(() => sh2.builtin('echo', [['a', 'b'], 'c']));
assert.equal(r.out, 'a b c\n');
assert.equal(r.ret, true);

// Command-scoped env values become string process.env entries.
delete process.env.SH2_PROBE_ENV;
delete process.env.SH2_PROBE_NUM;
r = captureStdout(() => sh2.builtin('echo', ['envok'], {
  SH2_PROBE_ENV: 'set',
  SH2_PROBE_NUM: 42,
}));
assert.equal(r.out, 'envok\n');
assert.equal(r.ret, true);
assert.equal(process.env.SH2_PROBE_ENV, 'set');
assert.equal(process.env.SH2_PROBE_NUM, '42');

// Exact magic strings skip the command and return false with lastExit 1.
r = captureStdout(() => sh2.builtin('echo', [BADSUB_MAGIC]));
assert.equal(r.out, '');
assert.equal(r.ret, false);
assert.equal(sh2.lastExit, 1);
r = captureStdout(() => sh2.builtin('echo', [ARITH_BAD_MAGIC]));
assert.equal(r.out, '');
assert.equal(r.ret, false);
assert.equal(sh2.lastExit, 1);

// Markers inside a flattened array also skip the command.
r = captureStdout(() => sh2.builtin('echo', [['x', BADSUB_MAGIC]]));
assert.equal(r.out, '');
assert.equal(r.ret, false);
assert.equal(sh2.lastExit, 1);

// Unknown sync builtin throws the reference message.
assert.throws(
  () => sh2.builtin('nope', []),
  { message: "sh2.builtin: 'nope' is not a sync builtin" },
);

// exec routes a sync builtin name through the builtin table.
r = await (async () => {
  let out = '';
  const orig = process.stdout.write;
  process.stdout.write = (chunk) => {
    out += String(chunk);
    return true;
  };
  try {
    const ret = await sh2.exec('echo', ['ok']);
    return { out, ret };
  } finally {
    process.stdout.write = orig;
  }
})();
assert.equal(r.out, 'ok\n');
assert.equal(r.ret, true);

process.stdout.write('ok\nsh2.builtin probe: all assertions passed\n');
