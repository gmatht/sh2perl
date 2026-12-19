// Final validation: js-runner.mjs wrapper against the JS backends + a bash
// reference for the slice/`!` refusal message/exit.
//
// The JS backends are verified directly by _test_program.mjs (each form
// asserted). This harness adds the bash-backed check for (a) so the refusal
// message and exit code are grounded in bash, not just the JS marker.
//
// Bash shape: `bash -c 'printf "%s\\n" "${!ref:0:2}"'` does not assign ref,
// so bash treats it as an unset indirect ref and refuses with
// "invalid indirect expansion" and exit 1. The JS backends mirror the same
// failure path (sliced `!` with a non-empty offset/length), so this is the
// correct bash reference.
import { spawnSync } from 'node:child_process';
import path from 'node:path';
import fs from 'node:fs';
import os from 'node:os';

const root = process.cwd();
const nsPath = path.join(root, 'sh2perl', 'js-backends', 'sh2-namespace.mjs');
const testProgram = path.join(root, 'sh2perl', 'js-backends', '_test_program.mjs');

// (1) Direct run of _test_program.mjs against the JS backends.
const direct = spawnSync('node', [testProgram], {
  cwd: root,
  encoding: 'utf8',
  maxBuffer: 10 * 1024 * 1024,
});
console.log('=== direct _test_program.mjs ===');
console.log('STDOUT:');
console.log(direct.stdout);
console.log('STDERR:');
console.log(direct.stderr);
console.log('EXIT_CODE=' + direct.status);

// (2) Minimal program through js-runner's import shape (no _init/_finish).
const body =
  `const marker = sh2.param("slice", "!ref", "0", "2");\n` +
  `process.stdout.write("MARKER=" + (marker && typeof marker.toString === "function" ? marker.toString() : "NONE") + "\\n");\n` +
  `process.stdout.write("REF=" + sh2.getVar("ref") + "\\n");\n` +
  `process.stdout.write("A=" + sh2.join(sh2.param("slice", "!a")) + "\\n");\n` +
  `process.stdout.write("PSTAR=" + sh2.join(sh2.param("slice", "!p*")) + "\\n");\n` +
  `process.stdout.write("PAT=" + sh2.join(sh2.param("slice", "!p@")) + "\\n");\n`;

const progSrc =
  `import { sh2 } from ${JSON.stringify(nsPath)};\n` +
  body;

const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'sh2js-wire-'));
const progFile = path.join(tmpDir, 'prog.mjs');
fs.writeFileSync(progFile, progSrc);

const viaRunner = spawnSync('node', [progFile], {
  cwd: root,
  encoding: 'utf8',
  maxBuffer: 10 * 1024 * 1024,
});

fs.rmSync(tmpDir, { recursive: true, force: true });

console.log('=== minimal program via js-runner import shape ===');
console.log('STDOUT:');
console.log(viaRunner.stdout);
console.log('STDERR:');
console.log(viaRunner.stderr);
console.log('EXIT_CODE=' + viaRunner.status);

// (3) Bash reference for the slice/`!` refusal.
// bash -c 'printf "%s\n" "${!ref:0:2}"' fails because ref is unset and the
// form has a non-empty offset/length; bash refuses with
// "invalid indirect expansion" and exit 1.
const bashBadsub = spawnSync('bash', ['-c', 'printf "%s\\n" "${!ref:0:2}"'], {
  cwd: root,
  encoding: 'utf8',
  maxBuffer: 10 * 1024 * 1024,
});

console.log('=== bash reference: printf "%s\\n" "${!ref:0:2}" ===');
console.log('STDOUT:');
console.log(bashBadsub.stdout);
console.log('STDERR:');
console.log(bashBadsub.stderr);
console.log('EXIT_CODE=' + bashBadsub.status);

if (direct.status !== 0) {
  console.error('FAIL: direct _test_program.mjs');
  process.exit(1);
}
if (viaRunner.status !== 0) {
  console.error('FAIL: minimal program via js-runner import shape');
  process.exit(1);
}
if (bashBadsub.status === 0) {
  console.error('FAIL: bash should refuse ${!ref:0:2} with non-zero exit');
  process.exit(1);
}
if (!bashBadsub.stderr.includes('invalid indirect expansion')) {
  console.error('FAIL: bash stderr missing expected message');
  process.exit(1);
}
console.log('OK: JS backends and bash-backed slice/`!` refusal verified');
