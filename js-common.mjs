// Shared runtime helpers for the JS backends (glob matcher, magic constants,
// flatten helpers). Imported by both sh2perl/js-backends and
// sh2perl/backends/go/js-backends.

import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

export const BADSUB_MAGIC = '\u0001SH2BADSUB\u0001';
export const ARITH_BAD_MAGIC = '\u0001SH2ARITH\u0001';
export const PS_MAGIC = '\u0001SH2PS\u0001';
export const ARRAY_LIT_MAGIC = '\u0001SH2ARRLIT\u0001';
export const GLOB_MAGIC = '\u0001SH2GLOB\u0001';

export function materializePath(content) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'sh2-ps-'));
  const f = path.join(dir, 'ps');
  if (!content.endsWith('\n')) content += '\n';
  fs.writeFileSync(f, content);
  return f;
}

export function parseGlob(pattern) {
  const segs = [];
  let i = 0;
  const n = pattern.length;
  while (i < n) {
    const c = pattern[i];
    if (c === '\\' && i + 1 < n) { segs.push({ type: 'lit', ch: pattern[i + 1] }); i += 2; continue; }
    if (c === '*') { segs.push({ type: 'star' }); i++; continue; }
    if (c === '?') { segs.push({ type: 'any' }); i++; continue; }
    if (c === '[') {
      let j = i + 1;
      let neg = false;
      let cls = '';
      if (pattern[j] === '!' || pattern[j] === '^') { neg = true; j++; }
      while (j < n && pattern[j] !== ']') { cls += pattern[j]; j++; }
      if (j < n) { segs.push({ type: 'class', cls, neg }); i = j + 1; continue; }
      segs.push({ type: 'lit', ch: '[' }); i++; continue;
    }
    if (c === '?' || c === '*' || c === '+' || c === '@' || c === '!') {
      if (pattern[i + 1] === '(') {
        let depth = 0;
        let j = i + 1;
        while (j < n) {
          if (pattern[j] === '(') depth++;
          else if (pattern[j] === ')') { depth--; if (depth === 0) break; }
          j++;
        }
        if (j < n) {
          const inner = pattern.slice(i + 2, j);
          const alts = splitTopLevel(inner).map((a) => parseGlob(a));
          segs.push({ type: 'extglob', op: c, alts });
          i = j + 1;
          continue;
        }
      }
    }
    segs.push({ type: 'lit', ch: c });
    i++;
  }
  return segs;
}

export function classMatch(seg, ch) {
  const cls = seg.cls;
  let hit = false;
  for (let i = 0; i < cls.length; i++) {
    if (cls[i] === '\\' && i + 1 < cls.length) { if (cls[i + 1] === ch) hit = true; i++; continue; }
    if (cls[i + 1] === '-' && cls[i + 2] !== undefined && cls[i + 2] !== ']') {
      if (cls[i] <= ch && ch <= cls[i + 2]) hit = true;
      i += 2;
      continue;
    }
    if (cls[i] === ch) hit = true;
  }
  return seg.neg ? !hit : hit;
}

export function splitTopLevel(s) {
  const parts = [];
  let depth = 0;
  let cur = '';
  for (const ch of s) {
    if (ch === '(') depth++;
    else if (ch === ')') depth--;
    if (ch === '|' && depth === 0) { parts.push(cur); cur = ''; continue; }
    cur += ch;
  }
  parts.push(cur);
  return parts;
}

export function matchEnds(segs, si, s, j) {
  if (si === segs.length) return j <= s.length ? [j] : [];
  const seg = segs[si];
  if (seg.type === 'lit') {
    if (s.startsWith(seg.ch, j)) return matchEnds(segs, si + 1, s, j + seg.ch.length);
    return [];
  }
  if (seg.type === 'any') {
    if (j >= s.length) return [];
    return matchEnds(segs, si + 1, s, j + 1);
  }
  if (seg.type === 'star') {
    const out = [];
    for (let k = j; k <= s.length; k++) out.push(...matchEnds(segs, si + 1, s, k));
    return out;
  }
  if (seg.type === 'class') {
    if (j >= s.length) return [];
    return classMatch(seg, s[j]) ? matchEnds(segs, si + 1, s, j + 1) : [];
  }
  const ge = extglobEnds(seg, s, j);
  const out = [];
  for (const g of ge) out.push(...matchEnds(segs, si + 1, s, g));
  return out;
}

export function extglobEnds(seg, s, j) {
  const seen = new Set();
  const add = (k) => { if (!seen.has(k)) seen.add(k); };
  const alts = seg.alts;
  if (seg.op === '@') {
    for (const a of alts) for (const k of matchEnds(a, 0, s, j)) add(k);
  } else if (seg.op === '?') {
    add(j);
    for (const a of alts) for (const k of matchEnds(a, 0, s, j)) add(k);
  } else if (seg.op === '!') {
    for (let k = j; k <= s.length; k++) {
      let matched = false;
      for (const a of alts) if (matchEnds(a, 0, s, j).includes(k)) { matched = true; break; }
      if (!matched) add(k);
    }
  } else {
    let frontier = [];
    for (const a of alts) for (const k of matchEnds(a, 0, s, j)) add(k);
    if (seg.op === '*') add(j);
    frontier = [...seen];
    for (let round = 0; round < s.length + 2; round++) {
      let grew = false;
      for (const f of frontier) {
        for (const a of alts) for (const k of matchEnds(a, 0, s, f)) {
          if (!seen.has(k)) { seen.add(k); grew = true; }
        }
      }
      if (!grew) break;
      frontier = [...seen];
    }
  }
  return [...seen].sort((x, y) => x - y);
}

export function globMatch(pattern, value) {
  const s = String(value);
  try {
    const ends = matchEnds(parseGlob(pattern), 0, s, 0);
    return ends.includes(s.length);
  } catch { return false; }
}

export function globExpand(pattern) {
  const parts = pattern.split('/');
  let dirs = [''];
  let i = 0;
  if (parts[0] === '') { dirs = ['/']; i = 1; }
  for (; i < parts.length; i++) {
    const part = parts[i];
    const last = i === parts.length - 1;
    const next = [];
    for (const d of dirs) {
      const base = d === '' ? '.' : d;
      let entries;
      try { entries = fs.readdirSync(base, { withFileTypes: true }); } catch { continue; }
      for (const ent of entries) {
        const name = ent.name;
        if (name.startsWith('.') && !part.startsWith('.')) continue;
        if (!globMatch(part, name)) continue;
        const p = d === '/' ? '/' + name : (d === '' ? name : d + '/' + name);
        if (last) next.push(p);
        else if (ent.isDirectory()) next.push(p);
      }
    }
    dirs = next;
  }
  return dirs.sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
}

export function flattenArgList(args, perElem) {
  const out = [];
  for (const a of args) {
    if (Array.isArray(a)) { for (const x of a) out.push(perElem(x)); }
    else out.push(perElem(a));
  }
  return out;
}

export class Signal {
  constructor(kind, value, raw) { this.kind = kind; this.value = value; this.raw = raw; }
}

export function isSignal(e, kind) { return e instanceof Signal && e.kind === kind; }

export function isValueArray(a) {
  if (!Array.isArray(a)) return false;
  for (let i = 0; i < a.length; i++) {
    const x = a[i];
    if (x !== null && typeof x === 'object') return true;
  }
  return false;
}

export function fnArg(a) {
  if (a !== null && typeof a === 'object') {
    if (!Array.isArray(a)) return a;
    return isValueArray(a) ? a : String(a);
  }
  return String(a);
}
