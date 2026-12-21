import fs from 'node:fs';
import assert from 'node:assert/strict';
import { sh2 } from './sh2-namespace.mjs';

const outPath = 'sh2_exec_redirect_out.txt';
for (const f of [outPath]) { try { fs.unlinkSync(f); } catch {} }

// output redirect
sh2.redirectSync(() => sh2.exec('echo', ['hello']), [{ mode: 'w', target: outPath }]);
assert.equal(fs.readFileSync(outPath, 'utf8'), 'hello\n');

// append redirect
sh2.redirectSync(() => sh2.exec('echo', ['world']), [{ mode: 'a', target: outPath }]);
assert.equal(fs.readFileSync(outPath, 'utf8'), 'hello\nworld\n');

// /dev/null discard
sh2.redirectSync(() => sh2.exec('echo', ['gone']), [{ mode: 'w', target: '/dev/null' }]);

// fd duplication 2>&1 captured into stdout capture
const cap = sh2.captureSync(() => {
  sh2.redirectSync(() => { sh2._reportCommandNotFound('sh2_probe_missing_redirect'); }, [{ fd: 2, target: '&1' }]);
});
assert.ok(String(cap).includes('command not found'));

process.stdout.write('ok\nsh2.exec-redirects probe: all assertions passed\n');
