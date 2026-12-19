// Machine check: EXEC_GAP.md export list == actual keys of sh2.
// Exit 0 on match, 1 on drift (prints the difference).
import fs from 'node:fs';
import { sh2 } from './sh2-namespace.mjs';

const md = fs.readFileSync(new URL('./EXEC_GAP.md', import.meta.url), 'utf8');
const start = md.indexOf('That module exports:');
if (start < 0) { console.error('section not found'); process.exit(1); }
const rest = md.slice(start);
const end = rest.search(/\n\s*\nMissing|\nMissing `sh2\.\*`/);
const section = end >= 0 ? rest.slice(0, end) : rest;
const documented = [];
for (const line of section.split('\n')) {
  const m = line.match(/^\s*-\s+`([^`]+)`\s*$/);
  if (m) documented.push(m[1]);
}
const actual = Object.keys(sh2);

const docSet = new Set(documented);
const actSet = new Set(actual);
const missing = actual.filter((k) => !docSet.has(k));
const extra = documented.filter((k) => !actSet.has(k));

if (missing.length === 0 && extra.length === 0 && documented.length === actual.length) {
  console.log(`OK: EXEC_GAP.md lists all ${actual.length} sh2 exports`);
  process.exit(0);
}
console.error('DRIFT: EXEC_GAP.md export list != sh2 keys');
if (missing.length) console.error('in sh2 but missing from doc:', missing.join(', '));
if (extra.length) console.error('in doc but not in sh2:', extra.join(', '));
if (documented.length !== new Set(documented).size) console.error('duplicate entries in doc');
process.exit(1);
