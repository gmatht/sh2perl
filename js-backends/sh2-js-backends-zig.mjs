// sh2-js-backends-zig.mjs — JS transposition of the Zig backend runtime helpers.
// Ported from sh2perl/backends/js/src/zig_backend.rs (emit helper blocks).
// No shared core edits.

import fs from 'node:fs';
import { execFileSync, spawnSync } from 'node:child_process';

export function sh2TODO(name) {
  process.stderr.write(`TODO sh2.${name}\n`);
  process.exit(2);
}

export function sh2ToInt(s) {
  const t = String(s == null ? '' : s).trim();
  const n = parseInt(t, 10);
  return Number.isFinite(n) ? n : 0;
}

export function sh2IntStr(n) { return String(n); }

export function sh2Truthy(s) { return String(s == null ? '' : s).length !== 0; }

export function sh2StrCat(a, b) { return String(a == null ? '' : a) + String(b == null ? '' : b); }

export function sh2B2S(b) { return b ? '1' : '0'; }

export function sh2Env(name) {
  const v = process.env[String(name == null ? '' : name)];
  return v == null ? '' : String(v);
}

export function sh2FileTest(flag, p) {
  try {
    const st = fs.statSync(String(p == null ? '' : p));
    const f = String(flag == null ? '' : flag);
    if (f === '-f') return st.isFile();
    if (f === '-d') return st.isDirectory();
    if (f === '-e') return true;
    if (f === '-s') return st.size !== 0;
    return false;
  } catch (e) { return false; }
}

export function sh2WriteFile(p, data, append) {
  const path = String(p == null ? '' : p);
  const d = String(data == null ? '' : data);
  try {
    if (append) fs.appendFileSync(path, d);
    else fs.writeFileSync(path, d);
  } catch (e) {}
}

export function sh2Contains(hay, needle) {
  return String(hay == null ? '' : hay).includes(String(needle == null ? '' : needle));
}

export function sh2Sub(t, off, len) {
  const s = String(t == null ? '' : t);
  let o = Math.max(0, Math.min(Number(off) || 0, s.length));
  if (len < 0) return s.slice(o);
  const e = o + (Number(len) || 0);
  return s.slice(o, Math.min(e, s.length));
}

export function sh2Case(t, upper) {
  const s = String(t == null ? '' : t);
  return upper ? s.toUpperCase() : s.toLowerCase();
}

export function sh2ReplaceLit(t, pat, repl, all) {
  const s = String(t == null ? '' : t);
  const p = String(pat == null ? '' : pat);
  const r = String(repl == null ? '' : repl);
  if (p === '') return s;
  if (!all) {
    const i = s.indexOf(p);
    if (i < 0) return s;
    return s.slice(0, i) + r + s.slice(i + p.length);
  }
  return s.split(p).join(r);
}

export function sh2Fields(allocator, t, d, ids, suppress) {
  const s = String(t == null ? '' : t);
  const delim = String(d == null ? '' : d);
  if (!s.includes(delim)) return suppress ? '' : s;
  const parts = s.split(delim);
  const idArr = Array.isArray(ids) ? ids : [];
  const out = [];
  let first = true;
  for (const id of idArr) {
    const i = Number(id);
    if (Number.isFinite(i) && i >= 0 && i < parts.length) {
      if (!first) out.push(delim);
      out.push(parts[i]);
      first = false;
    }
  }
  const res = out.join('');
  if (res === '' && suppress) return '';
  return res === '' ? (suppress ? '' : s) : res;
}

export function sh2TakeLines(t, k, fromEnd) {
  const s = String(t == null ? '' : t);
  const lines = s.split('\n');
  const n = lines.length;
  const kk = Number(k) || 0;
  const start = fromEnd ? Math.max(0, n - kk) : 0;
  const end = fromEnd ? n : Math.min(kk, n);
  return lines.slice(start, end).join('\n');
}

export function sh2Basename(t) {
  const s = String(t == null ? '' : t);
  const i = s.lastIndexOf('/');
  return i < 0 ? s : s.slice(i + 1);
}

export function sh2Dirname(t) {
  const s = String(t == null ? '' : t);
  const i = s.lastIndexOf('/');
  if (i < 0) return '.';
  if (i === 0) return '/';
  return s.slice(0, i);
}

export function sh2ReadLine() {
  // synchronous stdin read of one line
  try {
    const buf = Buffer.alloc(4096);
    const fd = 0;
    let data = '';
    // read until newline
    const chunk = fs.readFileSync(0, 'utf8');
    // fs.readFileSync(0) reads all; take first line
    const idx = chunk.indexOf('\n');
    return idx < 0 ? chunk : chunk.slice(0, idx);
  } catch (e) { return ''; }
}

export function sh2TrimRightNl(t) {
  let s = String(t == null ? '' : t);
  while (s.length > 0 && s[s.length - 1] === '\n') s = s.slice(0, -1);
  return s;
}

export function sh2GlobName(pat, name) {
  const p = String(pat == null ? '' : pat);
  const n = String(name == null ? '' : name);
  if (p === '') return n === '';
  if (p[0] === '*') {
    for (let k = 0; k <= n.length; k++) {
      if (sh2GlobName(p.slice(1), n.slice(k))) return true;
    }
    return false;
  }
  if (n === '') return false;
  if (p[0] === '?') return sh2GlobName(p.slice(1), n.slice(1));
  if (p[0] === '[') {
    const close = p.indexOf(']');
    if (close < 2) return false;
    let body = p.slice(1, close);
    const negate = body[0] === '!' || body[0] === '^';
    if (negate) body = body.slice(1);
    let hit = false;
    let bi = 0;
    while (bi < body.length) {
      if (bi + 2 < body.length && body[bi + 1] === '-') {
        if (n[0] >= body[bi] && n[0] <= body[bi + 2]) hit = true;
        bi += 2;
      } else if (body[bi] === n[0]) hit = true;
      bi += 1;
    }
    if ((hit !== negate)) return sh2GlobName(p.slice(close + 1), n.slice(1));
    return false;
  }
  return p[0] === n[0] && sh2GlobName(p.slice(1), n.slice(1));
}

export function sh2TrimSides(t, lead, trail) {
  let s = String(t == null ? '' : t);
  if (lead) s = s.replace(/^[\t\n\r ]+/, '');
  if (trail) s = s.replace(/[\t\n\r ]+$/, '');
  return s;
}

export function sh2BigIntStr(v) { return String(v == null ? '' : v); }

function _sortedUnique(arr) {
  const out = [];
  const seen = new Set();
  for (const x of arr) {
    const k = String(x);
    if (!seen.has(k)) { seen.add(k); out.push(x); }
  }
  // numeric sort if all numbers
  const allNum = arr.every(x => Number.isFinite(Number(x)));
  if (allNum) out.sort((a,b) => Number(a) - Number(b));
  else out.sort();
  return out;
}

export function sh2SortedIntJoin(a, n) {
  const arr = Array.isArray(a) ? a.slice(0, Number(n) || a.length) : [];
  return _sortedUnique(arr).join(', ');
}

export function sh2SortedBigintJoin(a, n) {
  const arr = Array.isArray(a) ? a.slice(0, Number(n) || a.length) : [];
  return _sortedUnique(arr).join(', ');
}

export function sh2Max(a, n) {
  const arr = Array.isArray(a) ? a.slice(0, Number(n) || a.length) : [];
  if (arr.length === 0) return '0';
  let best = Number(arr[0]);
  for (let i = 1; i < arr.length; i++) { const v = Number(arr[i]); if (v > best) best = v; }
  return String(best);
}

export function sh2Min(a, n) {
  const arr = Array.isArray(a) ? a.slice(0, Number(n) || a.length) : [];
  if (arr.length === 0) return '0';
  let best = Number(arr[0]);
  for (let i = 1; i < arr.length; i++) { const v = Number(arr[i]); if (v < best) best = v; }
  return String(best);
}

export function sh2Sum(a, n) {
  const arr = Array.isArray(a) ? a.slice(0, Number(n) || a.length) : [];
  let total = 0;
  for (const v of arr) total += Number(v) || 0;
  return String(total);
}

export function sh2MaxBigint(a, n) { return sh2Max(a, n); }
export function sh2MinBigint(a, n) { return sh2Min(a, n); }
export function sh2SumBigint(a, n) { return sh2Sum(a, n); }

export function sh2Run(argv) {
  try {
    const args = Array.isArray(argv) ? argv : [];
    const cmd = String(args[0] == null ? '' : args[0]);
    const rest = args.slice(1).map(String);
    const r = spawnSync(cmd, rest, { encoding: 'utf8', stdio: ['ignore','pipe','ignore'] });
    const out = r.stdout == null ? '' : String(r.stdout);
    return out.replace(/\n$/, '');
  } catch (e) { return ''; }
}

export function sh2Capture() {
  // best-effort: capture not tied to a command here
  return '';
}

export const zigRuntime = {
  TODO: sh2TODO, toInt: sh2ToInt, intStr: sh2IntStr, truthy: sh2Truthy,
  strCat: sh2StrCat, b2s: sh2B2S, env: sh2Env, fileTest: sh2FileTest,
  writeFile: sh2WriteFile, contains: sh2Contains, sub: sh2Sub, case: sh2Case,
  replaceLit: sh2ReplaceLit, fields: sh2Fields, takeLines: sh2TakeLines,
  basename: sh2Basename, dirname: sh2Dirname, readLine: sh2ReadLine,
  trimRightNl: sh2TrimRightNl, globName: sh2GlobName, trimSides: sh2TrimSides,
  bigIntStr: sh2BigIntStr, sortedIntJoin: sh2SortedIntJoin,
  sortedBigintJoin: sh2SortedBigintJoin, max: sh2Max, min: sh2Min, sum: sh2Sum,
  maxBigint: sh2MaxBigint, minBigint: sh2MinBigint, sumBigint: sh2SumBigint,
  run: sh2Run, capture: sh2Capture,
};

if (import.meta.url === `file://${process.argv[1]}`) {
  console.log('zig runtime helpers:', Object.keys(zigRuntime).length);
}
