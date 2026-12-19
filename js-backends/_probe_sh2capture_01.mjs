// Standalone probe for sh2.captureSync.
import assert from 'node:assert/strict';
import { sh2 } from './sh2-namespace.mjs';

const out = sh2.captureSync(() => {
  sh2.builtin('echo', ['captured']);
});
assert.equal(out, 'captured');

const out2 = sh2.captureSync(() => {
  sh2.builtin('echo', ['-n', 'no-newline']);
});
assert.equal(out2, 'no-newline');

process.stdout.write('ok\nsh2.captureSync probe: all assertions passed\n');
