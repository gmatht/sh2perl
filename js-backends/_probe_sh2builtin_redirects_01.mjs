// Standalone probe for sh2.builtin's redirect-specs arm.
//
// The specs pass around a builtin is the same install/restore/persist pass
// redirectSync uses: a write/append redirect, an fd-2 dup into a capture,
// and a persistent redirect that outlives the call. Assertions are byte
// comparisons plus the fd-1 target identity after a persistent call, so the
// shared helper must reproduce the old inline arms exactly.
import fs from 'node:fs';
import assert from 'node:assert/strict';
import { sh2 } from './sh2-namespace.mjs';

const outPath = 'sh2_builtin_redirect_out.txt';
try { fs.unlinkSync(outPath); } catch {}

// write redirect (truncate at install)
sh2.builtin('echo', ['hello'], undefined, [{ mode: 'w', target: outPath }]);
assert.equal(fs.readFileSync(outPath, 'utf8'), 'hello\n');

// append redirect
sh2.builtin('echo', ['world'], undefined, [{ mode: 'a', target: outPath }]);
assert.equal(fs.readFileSync(outPath, 'utf8'), 'hello\nworld\n');

// fd-2 dup of fd 1 lands in the enclosing capture
const cap = sh2.captureSync(() => {
  sh2.builtin('echo', ['to-stdout'], undefined, [{ fd: 2, target: '&1' }]);
});
assert.equal(String(cap), 'to-stdout');

// a persistent spec is re-installed after the fd table is restored
const saved1 = sh2.fdTargets[1];
try {
  sh2.builtin('echo', ['persist'], undefined, [{ mode: 'a', target: outPath, persist: true }]);
  assert.equal(sh2.fdTargets[1].kind, 'file');
  assert.equal(sh2.fdTargets[1].target, outPath);
  sh2.builtin('echo', ['after']);
} finally {
  sh2.fdTargets[1] = saved1;
}
assert.ok(fs.readFileSync(outPath, 'utf8').endsWith('persist\nafter\n'));

// a non-persistent spec does NOT leak into the next call
sh2.builtin('echo', ['leak?'], undefined, [{ mode: 'w', target: outPath }]);
sh2.builtin('echo', ['gone']);
assert.equal(fs.readFileSync(outPath, 'utf8'), 'leak?\n');

process.stdout.write('ok\nsh2.builtin-redirects probe: all assertions passed\n');
