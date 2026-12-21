import assert from 'node:assert/strict';
import { sh2 } from './sh2-namespace.mjs';

// Basic two-stage pipeline: echo one | cat
let out = '';
const orig = process.stdout.write;
process.stdout.write = (c) => { out += String(c); return true; };
sh2.pipelineSync([() => sh2.builtin('echo', ['one']), () => sh2.builtin('cat', [])]);
process.stdout.write = orig;
assert.equal(out, 'one\n');

// captureSync around pipelineSync
const cap = sh2.captureSync(() => {
  sh2.pipelineSync([() => sh2.builtin('echo', ['two']), () => sh2.builtin('cat', [])]);
});
assert.equal(cap, 'two');

// string stage
let out2 = '';
const orig2 = process.stdout.write;
process.stdout.write = (c) => { out2 += String(c); return true; };
sh2.pipelineSync(['hello\n', (prev) => [prev.toUpperCase(), 0]]);
process.stdout.write = orig2;
assert.equal(out2, 'HELLO\n');

process.stdout.write('ok\nsh2.pipeline probe: all assertions passed\n');
