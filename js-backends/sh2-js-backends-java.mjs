// sh2-js-backends-java.mjs — JS transposition of Java backend runtime helpers.
// Ported from sh2perl/backends/js/src/java_backend.rs helper_src.
import fs from 'node:fs';
import { execFileSync } from 'node:child_process';

let __SH_CWD = process.cwd();
let __SH_RC = 0;
const __SH_ARGV = [];
const __SH_EXPORTS = {};

export function shCwd() { return __SH_CWD; }
export function shAbs(p) { p = String(p == null ? '' : p); if (p === '' || p.startsWith('/')) return p; return __SH_CWD + '/' + p; }
export function shEnv(n) { return process.env[n] == null ? '' : String(process.env[n]); }

export function shTrTranslate(s, from, to) {
  s = String(s == null ? '' : s); from = String(from == null ? '' : from); to = String(to == null ? '' : to);
  let b = '';
  for (let i = 0; i < s.length; i++) {
    const c = s[i];
    const k = from.indexOf(c);
    if (k < 0) { b += c; continue; }
    b += (to === '' ? c : to[Math.min(k, to.length - 1)]);
  }
  return b;
}
export function shTrDelete(s, set) {
  s = String(s == null ? '' : s); set = String(set == null ? '' : set);
  let b = '';
  for (let i = 0; i < s.length; i++) if (set.indexOf(s[i]) < 0) b += s[i];
  return b;
}
export function shTrSqueeze(s, set) {
  s = String(s == null ? '' : s); set = String(set == null ? '' : set);
  let b = ''; let prev = '';
  for (let i = 0; i < s.length; i++) {
    const c = s[i];
    if (c === prev && set.indexOf(c) >= 0) continue;
    b += c; prev = c;
  }
  return b;
}
export function shXargsTrim(s) {
  s = String(s == null ? '' : s);
  let b = ''; let spaced = false; let started = false;
  for (let i = 0; i < s.length; i++) {
    const c = s[i];
    if (/\s/.test(c)) { spaced = true; continue; }
    if (started && spaced) b += ' ';
    b += c; started = true; spaced = false;
  }
  return b;
}
export function shCutsetTrim(s, cut, side) {
  s = String(s == null ? '' : s); cut = String(cut == null ? '' : cut);
  let a = 0, z = s.length;
  if (side !== 'right') while (a < z && cut.indexOf(s[a]) >= 0) a++;
  if (side !== 'left') while (z > a && cut.indexOf(s[z-1]) >= 0) z--;
  return s.substring(a, z);
}
export function shWcWords(s) {
  s = String(s == null ? '' : s);
  let n = 0, inw = false;
  for (let i = 0; i < s.length; i++) {
    if (/\s/.test(s[i])) inw = false;
    else if (!inw) { inw = true; n++; }
  }
  return n;
}
export function shCutField(s, delim, fields) {
  s = String(s == null ? '' : s); delim = String(delim == null ? '' : delim);
  if (!s.includes(delim)) return s;
  const parts = s.split(delim);
  const fs = (Array.isArray(fields) ? fields : []).slice().sort((a,b)=>a-b);
  let out = ''; let first = true;
  for (const f of fs) {
    if (f < 0 || f >= parts.length) continue;
    if (!first) out += delim;
    out += parts[f]; first = false;
  }
  return out;
}
export function shRegSub(s, pat, rep) { return shRegSubImpl(s, pat, rep, false); }
export function shRegSubAll(s, pat, rep) { return shRegSubImpl(s, pat, rep, true); }
function shExpandSed(m, rep) {
  let b = '';
  for (let i = 0; i < rep.length; i++) {
    const c = rep[i];
    if (c === '&') { b += m[0]; continue; }
    if (c === '\\' && i + 1 < rep.length) {
      const d = rep[++i];
      if (d >= '1' && d <= '9') {
        const g = d.charCodeAt(0) - 48;
        b += (g <= (m.groups || []).length ? (m.groups[g-1] || '') : '');
      } else b += d;
      continue;
    }
    b += c;
  }
  return b;
}
function shRegSubImpl(s, pat, rep, global) {
  s = String(s == null ? '' : s);
  let re;
  try { re = new RegExp(pat, global ? 'g' : ''); } catch (e) { return s; }
  if (!re.test(s)) return s;
  re.lastIndex = 0;
  let out = ''; let last = 0; let m;
  const r = new RegExp(pat, global ? 'g' : '');
  while ((m = r.exec(s)) !== null) {
    out += s.slice(last, m.index);
    out += shExpandSed(m, String(rep == null ? '' : rep));
    last = m.index + m[0].length;
    if (!global) break;
    if (m[0] === '') r.lastIndex++;
  }
  out += s.slice(last);
  return out;
}
export function shRegCount(s, pat) {
  s = String(s == null ? '' : s);
  try {
    const re = new RegExp(pat, 'g');
    let n = 0; let m;
    while ((m = re.exec(s)) !== null) { n++; if (m[0] === '') re.lastIndex++; }
    return n;
  } catch (e) { return 0; }
}
export function shTakeLines(s, n) {
  if (n <= 0) return '';
  const l = String(s == null ? '' : s).split('\n');
  let b = '';
  for (let i = 0; i < l.length && i < n; i++) { if (i > 0) b += '\n'; b += l[i]; }
  return b;
}
export function shTakeLinesEnd(s, n) {
  if (n <= 0) return '';
  const l = String(s == null ? '' : s).split('\n');
  let b = ''; const start = Math.max(0, l.length - n);
  for (let i = start; i < l.length; i++) { if (i > start) b += '\n'; b += l[i]; }
  return b;
}
export function shTakeBytes(s, n) {
  s = String(s == null ? '' : s);
  return n <= 0 ? '' : s.substring(0, Math.min(n, s.length));
}
export function shTakeBytesEnd(s, n) {
  s = String(s == null ? '' : s);
  return n <= 0 ? '' : s.substring(Math.max(0, s.length - n));
}
export function shLen(s) { return Array.from(String(s == null ? '' : s)).length; }
export function shNum(s) {
  s = String(s == null ? '' : s).trim();
  const n = parseInt(s, 10);
  if (Number.isFinite(n)) return n;
  const f = parseFloat(s);
  return Number.isFinite(f) ? Math.trunc(f) : 0;
}
export function shArg(i) { return (i >= 0 && i < __SH_ARGV.length) ? __SH_ARGV[i] : ''; }
export function shShift(n) { for (let i = 0; i < n && __SH_ARGV.length; i++) __SH_ARGV.shift(); return 0; }
export function shCd(dir) {
  if (dir === '' || dir == null) dir = shEnv('HOME');
  dir = String(dir);
  let d;
  try { d = fs.statSync(dir); } catch (e) { process.stderr.write(`cd: ${dir}: No such file or directory\n`); return 1; }
  if (!d.isDirectory()) { process.stderr.write(`cd: ${dir}: No such file or directory\n`); return 1; }
  __SH_CWD = dir; return 0;
}
export function shRun(cmdline) {
  try {
    execFileSync('bash', ['-c', String(cmdline)], { cwd: __SH_CWD, stdio: 'inherit' });
    __SH_RC = 0; return 0;
  } catch (e) { __SH_RC = (e.status || 127); return __SH_RC; }
}
export function shRunEval(code) { return shRun(code); }
export function shCapture(cmdline) {
  try {
    const out = execFileSync('bash', ['-c', String(cmdline)], { cwd: __SH_CWD, encoding: 'utf8', stdio: ['inherit','pipe','pipe'] });
    __SH_RC = 0;
    return String(out).replace(/[\n\r]+$/, '');
  } catch (e) { __SH_RC = 127; return ''; }
}
export function shPrintf(fmt, args) {
  // simplified
  args = Array.isArray(args) ? args : [];
  let f = String(fmt == null ? '' : fmt);
  // unescape
  let fu = '';
  for (let i = 0; i < f.length; i++) {
    const c = f[i];
    if (c === '\\' && i + 1 < f.length) {
      const n = f[++i];
      if (n === 'n') fu += '\n';
      else if (n === 't') fu += '\t';
      else if (n === 'r') fu += '\r';
      else if (n === '\\') fu += '\\';
      else fu += '\\' + n;
    } else fu += c;
  }
  let sb = '';
  let ai = 0;
  // single pass
  let i = 0;
  while (i < fu.length) {
    const c = fu[i];
    if (c === '%' && i + 1 < fu.length) {
      const n = fu[++i];
      if (n === '%') { sb += '%'; i++; continue; }
      let wstart = i;
      while (i + 1 < fu.length && (fu[i] === '-' || /\d/.test(fu[i]))) i++;
      const fw = fu.substring(wstart, i);
      const conv = fu[i];
      const leftJust = fw.includes('-');
      const width = parseInt(fw.replace(/-/g, '') || '0', 10) || 0;
      const arg = ai < args.length ? args[ai] : '';
      if (conv === 'd' || conv === 'i') {
        try { sb += parseInt(String(arg).trim(), 10); } catch (e) { sb += '0'; }
        if (ai < args.length) ai++;
      } else if (conv === 's') {
        let padded = String(arg);
        while (padded.length < width) { if (leftJust) padded += ' '; else padded = ' ' + padded; }
        sb += padded;
        if (ai < args.length) ai++;
      } else if (conv === 'b') {
        sb += String(arg).replace(/\\n/g, '\n').replace(/\\t/g, '\t');
        if (ai < args.length) ai++;
      } else {
        sb += arg;
        if (ai < args.length) ai++;
      }
      i++;
    } else {
      sb += c; i++;
    }
  }
  return sb;
}
export function shEscapes(s) {
  return String(s == null ? '' : s).replace(/\\n/g, '\n').replace(/\\t/g, '\t').replace(/\\\\/g, '\\');
}
export function shSubstr(s, off, len) {
  const cp = Array.from(String(s == null ? '' : s));
  let start = off < 0 ? cp.length + Number(off) : Number(off);
  if (start < 0) start = 0;
  if (start > cp.length) return '';
  let end = len < 0 ? cp.length : start + Number(len);
  if (end > cp.length) end = cp.length;
  return cp.slice(start, end).join('');
}
export function shFnmatch(pat, s) {
  // basic glob to regex
  const re = new RegExp('^' + String(pat).replace(/[.+^${}()|[\]\\]/g, '\\$&').replace(/\*/g, '.*').replace(/\?/g, '.') + '$');
  return re.test(String(s));
}
export function shStripShortestPrefix(s, pat) { // placeholder
  return String(s == null ? '' : s);
}
export function shReplaceAll(s, pat, rep) {
  try { return String(s).replace(new RegExp(pat, 'g'), rep); } catch (e) { return String(s); }
}
export function shUpperAll(s) { return String(s == null ? '' : s).toUpperCase(); }
export function shBasename(s) {
  const parts = String(s == null ? '' : s).split('/');
  return parts[parts.length - 1];
}
export function shDirname(s) {
  const parts = String(s == null ? '' : s).split('/');
  parts.pop();
  return parts.join('/') || '.';
}
export function shDiv(a, b) { return b === 0 ? 0 : Math.trunc(a / b); }
export function shPow(a, b) {
  let r = 1; for (let i = 0; i < b; i++) r *= a; return r;
}
export function shFtype(kind, path) {
  try {
    const st = fs.statSync(path);
    if (kind === 'f') return st.isFile();
    if (kind === 'd') return st.isDirectory();
    return false;
  } catch (e) { return false; }
}
export function shReadln() {
  try {
    const data = fs.readFileSync(0, 'utf8');
    const line = data.split('\n')[0];
    return line == null ? null : line;
  } catch (e) { return null; }
}
export function shSplit(v) {
  const n = Number(v);
  return Array.from({ length: Math.max(0, n) }, (_, i) => String(i));
}
export function shAset(a, idx, val) {
  if (!Array.isArray(a)) return;
  const i = Number(idx);
  while (a.length <= i) a.push('');
  a[i] = String(val == null ? '' : val);
}
export function shAget(a, idx) {
  if (!Array.isArray(a)) return '';
  const i = Number(idx);
  if (i < 0 || i >= a.length) return '';
  return a[i] == null ? '' : String(a[i]);
}
export function shWriteFile(path, content, append) {
  if (append) fs.appendFileSync(path, String(content == null ? '' : content));
  else fs.writeFileSync(path, String(content == null ? '' : content));
}
export function shQuote(w) {
  w = String(w == null ? '' : w);
  if (w === '') return "''";
  let plain = true;
  for (const c of w) if (!(/[A-Za-z0-9]/.test(c) || '_-./=:@%^+,~'.includes(c))) { plain = false; break; }
  if (plain) return w;
  return "'" + w.replace(/'/g, "'\\''") + "'";
}
export function shDeclared(n) { return true; }
export function shSnapshot() { return ''; }
export function shRegex(pat, flags) { return false; }
export function shAslice(a, off, len) {
  if (!Array.isArray(a)) return '';
  let start = off < 0 ? a.length + Number(off) : Number(off);
  if (start < 0) start = 0;
  let end = len < 0 ? a.length : start + Number(len);
  if (end > a.length) end = a.length;
  if (end <= start) return '';
  return a.slice(start, end).join(' ');
}
export function shTestRc(b) { __SH_RC = b ? 0 : 1; return !!b; }
export function shEq(a, b) { return String(a) === String(b); }
export function shRegexMatch(s, re) { try { return new RegExp(re).test(String(s)); } catch (e) { return false; } }
export function shErrIfEmpty(v, msg) { if (String(v) === '') { process.stderr.write(String(msg) + '\n'); process.exit(1); } return v; }
export function shContains(hay, needle) { return String(hay).includes(String(needle)) ? 1 : 0; }
export function shDefinedOr(subject, dflt) {
  const v = typeof subject === 'function' ? subject() : subject;
  return (v === '' || v == null) ? (typeof dflt === 'function' ? dflt() : dflt) : v;
}

export const javaRuntime = {
  shCwd, shAbs, shEnv, shTrTranslate, shTrDelete, shTrSqueeze, shXargsTrim, shCutsetTrim,
  shWcWords, shCutField, shRegSub, shRegSubAll, shRegCount, shTakeLines, shTakeLinesEnd,
  shTakeBytes, shTakeBytesEnd, shLen, shNum, shArg, shShift, shCd, shRun, shRunEval,
  shCapture, shPrintf, shEscapes, shSubstr, shFnmatch, shReplaceAll, shUpperAll,
  shBasename, shDirname, shDiv, shPow, shFtype, shReadln, shSplit, shAset, shAget,
  shWriteFile, shQuote, shDeclared, shSnapshot, shRegex, shAslice, shTestRc, shEq,
  shRegexMatch, shErrIfEmpty, shContains, shDefinedOr,
};

if (import.meta.url === `file://${process.argv[1]}`) {
  console.log('java runtime helpers:', Object.keys(javaRuntime).length);
}
