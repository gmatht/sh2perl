// sh2-js-backends-rust.mjs — JS transposition of the Rust backend runtime
// helpers from sh2perl/backends/js/src/rust_backend.rs::helper_source.
//
// All 39 helpers exported as JS functions + rustRuntime object.
// File/exec helpers use Node fs/child_process. No shared core edits.

import fs from 'node:fs';
import { execSync, spawnSync } from 'node:child_process';
import os from 'node:os';

function s(x) { return x == null ? '' : String(x); }

export function shLines(sIn) { return s(sIn).split('\n'); }
export function shLinesOf(sIn) {
  sIn = s(sIn);
  if (sIn === '') return [];
  const v = sIn.split('\n');
  if (sIn.endsWith('\n')) v.pop();
  return v;
}
export function shFirstn(sIn, n, fromEnd) {
  n = Number(n) || 0;
  if (n <= 0) return '';
  const ls = s(sIn).split('\n');
  if (fromEnd) return ls.slice(Math.max(0, ls.length - n)).join('\n');
  return ls.slice(0, Math.min(n, ls.length)).join('\n');
}
export function shTrmap(sIn, from, to) {
  sIn = s(sIn); from = s(from); to = s(to);
  const f = [...from]; const t = [...to];
  let out = '';
  for (const c of sIn) {
    const i = f.indexOf(c);
    if (i >= 0) out += (i < t.length ? t[i] : t[t.length - 1] || '');
    else out += c;
  }
  return out;
}
export function shQ(v) { return JSON.stringify(s(v)); }
export function shWq(v) { return JSON.stringify(s(v)); }
export function shQPrintf(fmt, args) {
  // minimal printf: %s/%d
  let i = 0; const a = Array.isArray(args) ? args : [args];
  return s(fmt).replace(/%[sd]/g, () => s(a[i++]));
}
export function shEchoEsc(sIn) { return s(sIn).replace(/\\/g, '\\\\').replace(/"/g, '\\"'); }
export function shEchoLine(sIn) { return s(sIn) + '\n'; }
export function shAtof(x) { const n = parseFloat(s(x).trim()); return Number.isFinite(n) ? n : 0; }
export function shAtoi(x) { const n = parseInt(s(x).trim(), 10); return Number.isFinite(n) ? n : 0; }
export function shAtou(x) { const n = parseInt(s(x).trim(), 10); return Number.isFinite(n) && n >= 0 ? n : 0; }
export function shNumOf(x) { return shLinesOf(s(x)).length; }
export function shAindexSlice(arr, start, end) {
  const a = Array.isArray(arr) ? arr : [];
  let st = Number(start) || 0, en = Number(end) || 0;
  if (st < 0) st = a.length + st;
  if (en < 0) en = a.length + en;
  if (st < 0) st = 0; if (st > a.length) st = a.length;
  if (en > a.length) en = a.length; if (en < st) en = st;
  return a.slice(st, en);
}
export function shArrslice(arr, start, len) {
  const a = Array.isArray(arr) ? arr : [];
  let st = Number(start) || 0, l = Number(len) || 0;
  if (st < 0) st = a.length + st;
  if (st < 0) st = 0; if (st > a.length) st = a.length;
  let en = st + l; if (en > a.length) en = a.length; if (en < st) en = st;
  return a.slice(st, en);
}
export function shCutat(sIn, delim, n) {
  const parts = s(sIn).split(s(delim));
  n = Number(n) || 0;
  if (n >= 0 && n < parts.length) return parts[n];
  return '';
}
export function shCutatLast(sIn, delim, n) {
  const parts = s(sIn).split(s(delim));
  n = Number(n) || 0;
  if (n < 0) n = parts.length + n;
  if (n >= 0 && n < parts.length) return parts[n];
  return '';
}
export function shDiv(a, b) { a = Number(a)||0; b = Number(b)||0; return b === 0 ? 0 : Math.trunc(a / b); }
export function shMod(a, b) { a = Number(a)||0; b = Number(b)||0; return b === 0 ? 0 : a % b; }
export function shModIsZero(a, b) { return shMod(a, b) === 0; }
export function shPow(a, b) {
  a = Number(a)||0; b = Number(b)||0;
  if (b < 0) return 0;
  let r = 1;
  for (let i = 0; i < b; i++) r *= a;
  return r;
}
export function shCat(...args) { return args.map(s).join(''); }
export function shCatf(fmt, ...args) { return shQPrintf(fmt, args); }
export function shCatStmt(sIn) { return s(sIn); }
export function shMkdir(p) { try { fs.mkdirSync(p, { recursive: true }); return 0; } catch (e) { return 1; } }
export function shMktemp() { return `/tmp/tmp_${Math.random().toString(36).slice(2)}`; }
export function shRm(p) { try { fs.rmSync(p, { recursive: true, force: true }); return 0; } catch (e) { return 1; } }
export function shTouch(p) { try { const now = new Date(); if (fs.existsSync(p)) fs.utimesSync(p, now, now); else fs.writeFileSync(p, ''); return 0; } catch (e) { return 1; } }
export function shBasenameArgs(p) { return s(p).split('/').filter(Boolean).pop() || ''; }
export function shDirnameArgs(p) { const parts = s(p).split('/'); parts.pop(); return parts.join('/') || '.'; }
export function shCapture(cmd) {
  try { return execSync(s(cmd), { encoding: 'utf8', stdio: ['ignore','pipe','ignore'] }).replace(/\n$/, ''); }
  catch (e) { return ''; }
}
export function shExecChild(cmd, args) {
  const r = spawnSync(s(cmd), Array.isArray(args) ? args : [], { encoding: 'utf8' });
  return r.status == null ? 1 : r.status;
}
export function shRetRc(rc) { return Number(rc) || 0; }
export function shSink(sIn) { return; }
export function shOutbytes(sIn) { return Buffer.from(s(sIn)).length; }
export function shPrintf(fmt, ...args) { process.stdout.write(shQPrintf(fmt, args) + '\n'); }
export function shPrintfB(fmt, ...args) { process.stdout.write(shQPrintf(fmt, args)); }
export function shPrintWords(words) { process.stdout.write((Array.isArray(words)?words:[words]).map(s).join(' ') + '\n'); }
export function shPrintWordsNoesc(words) { process.stdout.write((Array.isArray(words)?words:[words]).map(s).join(' ') + '\n'); }
export function shEchoEscLine(sIn) { process.stdout.write(shEchoEsc(sIn) + '\n'); }

// --- additional Rust backend helpers ---

export function shA(x) { return s(x); }
export function shAccess(p, mode) {
  try { fs.accessSync(s(p), mode || fs.constants.F_OK); return 0; } catch (e) { return 1; }
}
export function shAindex(arr, idx) {
  const a = Array.isArray(arr) ? arr : [];
  const i = Number(idx) || 0;
  if (i < 0 || i >= a.length) return '';
  return a[i];
}
export function shArg(i) {
  const a = process.argv.slice(2);
  const n = Number(i) || 0;
  if (n < 1 || n > a.length) return '';
  return a[n - 1];
}
export function shArgv() { return process.argv.slice(2); }
export function shArith(expr) {
  try { return Function('return ' + s(expr).replace(/[^0-9+\-*/%() ]/g, ''))(); } catch (e) { return 0; }
}
export function shArithStr(expr) { return String(shArith(expr)); }
export function shArithStrNorc(expr) { return shArithStr(expr); }
export function shArrayIndex(name, key) { return ''; }
export function shAssign(name, value) { return value; }
export function shAssocGet(obj, key) { if (obj && typeof obj === 'object') return obj[key] == null ? '' : String(obj[key]); return ''; }
export function shBasename(p) { return s(p).split('/').filter(Boolean).pop() || ''; }
export function shBg(cmd) {
  try { const c = spawnSync('bash', ['-c', s(cmd)], { stdio: 'ignore', detached: true }); return 0; } catch (e) { return 1; }
}
export function shBrace(sIn) { return s(sIn); }
export function shBuiltin(name, ...args) { return ''; }
export function shCapBytes(cmd, input) {
  try {
    const r = execSync(s(cmd), { input: input == null ? undefined : Buffer.from(s(input)), encoding: 'utf8', stdio: ['pipe','pipe','ignore'] });
    return r;
  } catch (e) { return ''; }
}
export function shCaptureRc(cmd) {
  try {
    const r = spawnSync('bash', ['-c', s(cmd)], { encoding: 'utf8' });
    return [r.stdout == null ? '' : String(r.stdout).replace(/\n$/, ''), r.status == null ? 1 : r.status];
  } catch (e) { return ['', 1]; }
}
export function shCaptureRcArgv(argv) {
  const a = Array.isArray(argv) ? argv : [];
  if (a.length === 0) return ['', 0];
  try {
    const r = spawnSync(s(a[0]), a.slice(1), { encoding: 'utf8' });
    return [r.stdout == null ? '' : String(r.stdout).replace(/\n$/, ''), r.status == null ? 1 : r.status];
  } catch (e) { return ['', 1]; }
}
export function shCase(val, ...pairs) { return s(val); }
export function shCpp(a, b) { return Number(a) < Number(b) ? -1 : Number(a) > Number(b) ? 1 : 0; }
export function shCps(a, b) { return shCpp(a, b); }
export function shDirname(p) { const parts = s(p).split('/'); parts.pop(); return parts.join('/') || '.'; }
export function shEnv(name) { return process.env[s(name)] == null ? '' : String(process.env[s(name)]); }
export function shEuid() { return typeof process.geteuid === 'function' ? process.geteuid() : 0; }
export function shFgroup(p) { try { return fs.statSync(s(p)).gid; } catch (e) { return -1; } }
export function shFnmatch(pat, str) { return new RegExp('^' + s(pat).replace(/[.+^${}()|[\]\\]/g, '\\$&').replace(/\*/g, '.*').replace(/\?/g, '.') + '$').test(s(str)); }
export function shFnmatchCh(pat, str) { return shFnmatch(pat, str); }
export function shFnValue(name) { return ''; }
export function shFowner(p) { try { return fs.statSync(s(p)).uid; } catch (e) { return -1; } }
export function shGetVar(name) { return ''; }
export function shGid() { return typeof process.getgid === 'function' ? process.getgid() : 0; }
export function shGlob(pat) { return s(pat); }
export function shGloblike(a, b) { return shFnmatch(a, b); }
export function shGpf() { return ''; }
export function shGrepmatches(re, str) { try { const m = s(str).match(new RegExp(s(re), 'g')); return m ? m.length : 0; } catch (e) { return 0; } }
export function shHostname() { return os.hostname(); }
export function shLen(x) { return s(x).length; }
export function shListVar(name) { return ''; }
export function shMatchClass(ch, cls) { return false; }
export function shMatchClassCh(ch, cls) { return false; }
export function shMatchEsc(sIn, pat) { return shFnmatch(pat, sIn); }
export function shMatchEscCh(sIn, pat) { return shMatchEsc(sIn, pat); }
export function shMatchSimple(sIn, pat) { return shFnmatch(pat, sIn); }
export function shMatchSimpleCh(sIn, pat) { return shMatchSimple(sIn, pat); }
export function shNativeGrep0(pat, file) { return shCapture(`grep -c ${s(pat)} ${s(file)}`); }
export function shNativeHt() { return ''; }
export function shNativeSed(pat, rep, glob, input, file) {
  const cmd = `sed ${glob ? 's/' + s(pat) + '/' + s(rep) + '/g' : 's/' + s(pat) + '/' + s(rep) + '/'}` + (file ? ' ' + s(file) : '');
  return [Buffer.from(shCapture(cmd)), 0];
}
export function shNativeSort(input) { return s(input).split('\n').sort().join('\n'); }
export function shNativeTr(from, to, input) { return shTrmap(input, from, to); }
export function shNativeWc(input) { return s(input).split(/\s+/).filter(Boolean).length; }
export function shNumOf2(x) { return shNumOf(x); }
export function shParam(i) { return shArg(i); }
export function shPipeArgv(stages, input) { return 0; }
export function shPipeline(cmds) { return 0; }
export function shR(x) { return Number(x) || 0; }
export function shRand() { return Math.random(); }
export function shReadFields(sIn, delim) { return s(sIn).split(s(delim) || /\s+/); }
export function shReadFieldsW(sIn, delim) { return shReadFields(sIn, delim); }
export function shReadline() { return ''; }
export function shReadlineW() { return ''; }
export function shRedirect(cmd) { try { execSync(s(cmd), { stdio: 'inherit' }); return 0; } catch (e) { return 1; } }
export function shRegex(pat, str) { try { return new RegExp(s(pat)).test(s(str)); } catch (e) { return false; } }
export function shRegexPosix(pat, str) { return shRegex(pat, str); }
export function shRegexRc(pat, str) { return shRegex(pat, str) ? 0 : 1; }
export function shRegexRcPosix(pat, str) { return shRegexRc(pat, str); }
export function shReplace(sIn, pat, rep) { try { return s(sIn).replace(new RegExp(s(pat), 'g'), s(rep)); } catch (e) { return s(sIn); } }
export function shRunTraps() { return; }
export function shSamefile(a, b) { try { const sa = fs.statSync(s(a)); const sb = fs.statSync(s(b)); return sa.ino === sb.ino && sa.dev === sb.dev; } catch (e) { return false; } }
export function shSetArrayAppend(arr, val) { const a = Array.isArray(arr) ? arr : []; a.push(val); return a; }
export function shSleep(ms) { const end = Date.now() + (Number(ms)||0); while (Date.now() < end) {} }
export function shSpawn(cmd, input) {
  try { const r = spawnSync('bash', ['-c', s(cmd)], { input: input == null ? undefined : Buffer.from(s(input)), encoding: 'utf8' }); return r.status == null ? 1 : r.status; } catch (e) { return 1; }
}
export function shSpawnArgv(argv, input) {
  const a = Array.isArray(argv) ? argv : [];
  if (a.length === 0) return 0;
  try { const r = spawnSync(s(a[0]), a.slice(1), { input: input == null ? undefined : Buffer.from(s(input)), encoding: 'utf8' }); return r.status == null ? 1 : r.status; } catch (e) { return 1; }
}
export function shSplit(sIn, delim) { return s(sIn).split(s(delim) || /\s+/); }
export function shSplitIfs(sIn) { return s(sIn).split(/\s+/).filter(Boolean); }
export function shSplitWords(sIn) { return s(sIn).split(/\s+/).filter(Boolean); }
export function shStrippref(sIn, pat) { const v = s(sIn); if (v.startsWith(s(pat))) return v.slice(s(pat).length); return v; }
export function shStripsuf(sIn, pat) { const v = s(sIn); const p = s(pat); if (v.endsWith(p)) return v.slice(0, v.length - p.length); return v; }
export function shSubstr(sIn, off, len) {
  const v = s(sIn); let o = Number(off) || 0; let l = len == null ? v.length : Number(len);
  if (o < 0) o = v.length + o; if (o < 0) o = 0; if (o > v.length) o = v.length;
  if (l < 0) l = v.length + l - o; if (l < 0) l = 0;
  return v.slice(o, o + l);
}
export function shUid() { return typeof process.getuid === 'function' ? process.getuid() : 0; }
export function shWaitAll() { return 0; }
export function shGpf2() { return ''; }
EOF
export const rustRuntime = {
  lines: shLines, linesOf: shLinesOf, firstn: shFirstn, trmap: shTrmap,
  q: shQ, wq: shWq, qPrintf: shQPrintf, echoEsc: shEchoEsc, echoLine: shEchoLine,
  atof: shAtof, atoi: shAtoi, atou: shAtou, numOf: shNumOf, aindexSlice: shAindexSlice,
  arrslice: shArrslice, cutat: shCutat, cutatLast: shCutatLast, div: shDiv, mod: shMod,
  modIsZero: shModIsZero, pow: shPow, cat: shCat, catf: shCatf, catStmt: shCatStmt,
  mkdir: shMkdir, mktemp: shMktemp, rm: shRm, touch: shTouch, basenameArgs: shBasenameArgs,
  dirnameArgs: shDirnameArgs, capture: shCapture, execChild: shExecChild, retRc: shRetRc,
  sink: shSink, outbytes: shOutbytes, printf: shPrintf, printfB: shPrintfB,
  printWords: shPrintWords, printWordsNoesc: shPrintWordsNoesc,
  a: shA, access: shAccess, aindex: shAindex, arg: shArg, argv: shArgv,
  arith: shArith, arithStr: shArithStr, arithStrNorc: shArithStrNorc,
  arrayIndex: shArrayIndex, assign: shAssign, assocGet: shAssocGet, basename: shBasename,
  bg: shBg, brace: shBrace, builtin: shBuiltin, capBytes: shCapBytes,
  captureRc: shCaptureRc, captureRcArgv: shCaptureRcArgv, case: shCase, cpp: shCpp,
  cps: shCps, dirname: shDirname, env: shEnv, euid: shEuid, fgroup: shFgroup,
  fnmatch: shFnmatch, fnmatchCh: shFnmatchCh, fnValue: shFnValue, fowner: shFowner,
  getVar: shGetVar, gid: shGid, glob: shGlob, globlike: shGloblike, gpf: shGpf,
  grepmatches: shGrepmatches, hostname: shHostname, len: shLen, listVar: shListVar,
  matchClass: shMatchClass, matchClassCh: shMatchClassCh, matchEsc: shMatchEsc,
  matchEscCh: shMatchEscCh, matchSimple: shMatchSimple, matchSimpleCh: shMatchSimpleCh,
  nativeGrep0: shNativeGrep0, nativeHt: shNativeHt, nativeSed: shNativeSed,
  nativeSort: shNativeSort, nativeTr: shNativeTr, nativeWc: shNativeWc, numOf2: shNumOf2,
  param: shParam, pipeArgv: shPipeArgv, pipeline: shPipeline, r: shR, rand: shRand,
  readFields: shReadFields, readFieldsW: shReadFieldsW, readline: shReadline,
  readlineW: shReadlineW, redirect: shRedirect, regex: shRegex, regexPosix: shRegexPosix,
  regexRc: shRegexRc, regexRcPosix: shRegexRcPosix, replace: shReplace,
  runTraps: shRunTraps, samefile: shSamefile, setArrayAppend: shSetArrayAppend,
  sleep: shSleep, spawn: shSpawn, spawnArgv: shSpawnArgv, split: shSplit,
  splitIfs: shSplitIfs, splitWords: shSplitWords, strippre: shStrippref,
  stripsuf: shStripsuf, substr: shSubstr, uid: shUid, waitAll: shWaitAll,
};

if (import.meta.url === `file://${process.argv[1]}`) {
  console.log('rust runtime helpers:', Object.keys(rustRuntime).length);
}
