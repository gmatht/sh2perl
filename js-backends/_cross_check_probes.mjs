import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const refPath = path.join(here, '..', 'harness', 'sh2-namespace.mjs');
const builtinsPath = path.join(here, '..', 'harness', 'builtins.json');

let refSrc = fs.readFileSync(refPath, 'utf8');
refSrc = refSrc.replace('let _realStdoutWrite = null;', 'let _realStdoutWrite = process.stdout.write.bind(process.stdout);');
refSrc = refSrc.replace('    _installStdoutBuffer();\n', '');

const probes = fs.readdirSync(here)
  .filter((f) => /^_probe_.*\.mjs$/.test(f))
  .sort();

let pass = 0;
let fail = 0;
for (const probe of probes) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'sh2-xcheck-'));
  fs.writeFileSync(path.join(dir, 'sh2-namespace.mjs'), refSrc);
  fs.copyFileSync(builtinsPath, path.join(dir, 'builtins.json'));
  fs.copyFileSync(path.join(here, probe), path.join(dir, probe));
  const r = spawnSync(process.execPath, [probe], { cwd: dir, encoding: 'utf8' });
  if (r.status === 0) {
    pass++;
    console.log(`PASS ${probe}`);
  } else {
    fail++;
    console.log(`FAIL ${probe} (exit ${r.status})`);
    if (r.stdout) console.log(r.stdout.trim().split('\n').slice(-5).join('\n'));
    if (r.stderr) console.log(r.stderr.trim().split('\n').slice(-5).join('\n'));
  }
  fs.rmSync(dir, { recursive: true, force: true });
}
console.log(`cross-check: total=${probes.length} pass=${pass} fail=${fail}`);
process.exit(fail === 0 ? 0 : 1);
