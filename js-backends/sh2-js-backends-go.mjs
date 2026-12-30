// sh2-js-backends-go.mjs — JS transposition of the Go backend runtime
// helpers (RUNTIME_HELPERS in sh2perl/backends/go/src/go_backend.rs).

import { execSync, spawnSync } from 'node:child_process';
import fs from 'node:fs';

function s(x) { return x == null ? '' : String(x); }

export function s2s(x) { return s(x); }
export function s2i(x) {
  const n = parseInt(s(x).trim(), 10);
  return Number.isFinite(n) ? n : 0;
}
export function truthy(x) {
  if (x === null || x === undefined) return false;
  if (typeof x === 'string') return x !== '';
  if (typeof x === 'boolean') return x;
  if (typeof x === 'number') return x !== 0;
  return true;
}
export function cond3(c, t, e) { return c ? t : e; }
export function land(a, b) { return (a !== 0 && b !== 0) ? 1 : 0; }
export function lor(a, b) { return (a !== 0 || b !== 0) ? 1 : 0; }
export function lnot(a) { return a === 0 ? 1 : 0; }
export function b2i(b) { return b ? 1 : 0; }
export function cmpN(a, b, op) {
  a = Number(a)||0; b = Number(b)||0;
  if (op === '==') return a === b ? 1 : 0;
  if (op === '!=') return a !== b ? 1 : 0;
  if (op === '<') return a < b ? 1 : 0;
  if (op === '>') return a > b ? 1 : 0;
  if (op === '<=') return a <= b ? 1 : 0;
  if (op === '>=') return a >= b ? 1 : 0;
  return 0;
}
export function powN(a, b) {
  a = Number(a)||0; b = Number(b)||0;
  let r = 1;
  for (let i = 0; i < b; i++) r *= a;
  return r;
}
export function runeLen(sIn) { return [...s(sIn)].length; }
export function arrLen(a) { return Array.isArray(a) ? a.length : 0; }
export function setArrAt(a, i, v) {
  a = Array.isArray(a) ? [...a] : [];
  i = Number(i) || 0;
  while (a.length <= i) a.push(null);
  a[i] = v;
  return a;
}
export function arrIdx(a, i) {
  a = Array.isArray(a) ? a : [];
  i = Number(i) || 0;
  if (i >= 0 && i < a.length) return a[i];
  return null;
}
export function arrSlice(a, start, end) {
  a = Array.isArray(a) ? a : [];
  let st = Number(start) || 0, en = Number(end) || 0;
  if (st < 0) st = a.length + st;
  if (en < 0) en = a.length + en;
  if (st < 0) st = 0; if (st > a.length) st = a.length;
  if (en > a.length) en = a.length; if (en < st) en = st;
  return a.slice(st, en);
}
let __fArgs = [];
export function setFArgs(args) { __fArgs = Array.isArray(args) ? [...args] : []; }
export function argsList() { return __fArgs.length > 0 ? __fArgs : []; }
export function shLine(sIn, n) {
  const parts = s(sIn).split('\n');
  n = Number(n) || 0;
  if (n >= 0 && n < parts.length) return parts[n];
  return '';
}
export function paramAt(i) {
  const a = argsList();
  i = Number(i) || 0;
  if (i >= 1 && i <= a.length) return a[i - 1];
  return '';
}
export function runCmd(cmd, args) {
  const r = spawnSync(s(cmd), Array.isArray(args) ? args : [], { stdio: 'inherit' });
  return r.status == null ? 1 : r.status;
}
export function capCmd(cmd, args) {
  try {
    const r = spawnSync(s(cmd), Array.isArray(args) ? args : [], { encoding: 'utf8' });
    return s(r.stdout).replace(/\n$/, '');
  } catch (e) { return ''; }
}
export function capCmdRaw(cmd, args) {
  try {
    const r = spawnSync(s(cmd), Array.isArray(args) ? args : [], { encoding: 'utf8' });
    return s(r.stdout);
  } catch (e) { return ''; }
}
export function capRun(script, env) {
  try {
    const r = execSync('bash -c ' + JSON.stringify(s(script)), { encoding: 'utf8', env: Object.assign({}, process.env, env || {}), stdio: ['ignore','pipe','ignore'] });
    return s(r).replace(/\n$/, '');
  } catch (e) { return ''; }
}
export function redirRun(script, env) {
  try {
    const r = spawnSync('bash', ['-c', s(script)], { encoding: 'utf8', env: Object.assign({}, process.env, env || {}), stdio: 'inherit' });
    return r.status == null ? 1 : r.status;
  } catch (e) { return 1; }
}
export function runPipe(stages) {
  if (!Array.isArray(stages) || stages.length === 0) return 0;
  // sequential fallback
  let rc = 0;
  for (const st of stages) {
    const r = spawnSync(st[0], st.slice(1), { stdio: 'inherit' });
    rc = r.status == null ? 1 : r.status;
  }
  return rc;
}
export function goStr(sIn) {
  let out = '"';
  for (const c of s(sIn)) {
    const code = c.codePointAt(0);
    if (c === '\\') out += '\\\\';
    else if (c === '"') out += '\\"';
    else if (c === '\n') out += '\\n';
    else if (c === '\t') out += '\\t';
    else if (c === '\r') out += '\\r';
    else if (code < 32) out += `\\x${code.toString(16).padStart(2, '0')}`;
    else out += c;
  }
  out += '"';
  return out;
}

export function fileTest(op, p) {
  try {
    const st = fs.statSync(p);
    switch (op) {
      case 'e': case 'a': return true;
      case 'f': return st.isFile();
      case 'd': return st.isDirectory();
      case 's': return st.size > 0;
      case 'L': case 'h': { const ls = fs.lstatSync(p); return ls.isSymbolicLink(); }
      case 'r': try { fs.accessSync(p, fs.constants.R_OK); return true; } catch (e) { return false; }
      case 'w': try { fs.accessSync(p, fs.constants.W_OK); return true; } catch (e) { return false; }
      case 'x': try { fs.accessSync(p, fs.constants.X_OK); return true; } catch (e) { return false; }
      case 'g': return !!(st.mode & 0o2000);
      case 'k': return !!(st.mode & 0o1000);
      case 'u': return !!(st.mode & 0o4000);
      case 'O': return st.uid === process.getuid();
      case 'G': return st.gid === process.getgid();
      default: return false;
    }
  } catch (e) { return false; }
}
export function fileNewer(a, b, nt) {
  try { const sa = fs.statSync(a), sb = fs.statSync(b); return nt ? sa.mtimeMs > sb.mtimeMs : sb.mtimeMs > sa.mtimeMs; } catch (e) { return false; }
}
export function fileSame(a, b) {
  try { const sa = fs.statSync(a), sb = fs.statSync(b); return sa.ino === sb.ino && sa.dev === sb.dev; } catch (e) { return false; }
}
export function globMatch(pattern, s) {
  const re = new RegExp('^' + String(pattern).replace(/[.+^${}()|[\]\\]/g, '\\$&').replace(/\*/g, '.*').replace(/\?/g, '.') + '$');
  return re.test(String(s == null ? '' : s));
}
export function globRe(pat, greedy) {
  let out = '';
  for (let i = 0; i < pat.length; i++) {
    const c = pat[i];
    if (c === '*') out += greedy ? '.*' : '.*?';
    else if (c === '?') out += '.';
    else if ('.()+|^$[]{}\\'.includes(c)) out += '\\' + c;
    else out += c;
  }
  return out;
}
export function eEsc(sIn) {
  const str = s(sIn); let out = ''; let i = 0;
  while (i < str.length) {
    const c = str[i];
    if (c !== '\\' || i + 1 >= str.length) { out += c; i++; continue; }
    i++; const ch = str[i];
    if (ch === 'n') out += '\n';
    else if (ch === 't') out += '\t';
    else if (ch === 'r') out += '\r';
    else if (ch === '\\') out += '\\';
    else out += '\\' + ch;
    i++;
  }
  return out;
}
export function bprintfStr(f, ...a) {
  f = bEsc(s(f));
  if (a.length === 0) return f;
  let out = '';
  let aa = [...a];
  while (aa.length > 0) {
    const used = { value: 0 };
    out += bfmtOnce(f, aa, used);
    if (used.value === 0) break;
    aa = aa.slice(used.value);
  }
  return out;
}
export function bprintf(f, ...a) { process.stdout.write(bprintfStr(f, ...a)); }

const __go_vars = Object.create(null);
export function readInto() {
  try {
    const line = fs.readFileSync(0, 'utf8');
    const fields = String(line).replace(/\n$/, '').split(/\s+/).filter(Boolean);
    return fields;
  } catch (e) { return []; }
}
export function globArgs(pat) {
  try {
    if (typeof fs.globSync === 'function') {
      const m = fs.globSync(String(pat));
      if (Array.isArray(m) && m.length) return m;
    }
  } catch (e) {}
  return [String(pat)];
}
export function reMatch(pattern, s) {
  try { return new RegExp(String(pattern)).test(String(s)); } catch (e) { return false; }
}
function goGlobRe(pat, greedy) {
  let out = '';
  for (let i = 0; i < pat.length; i++) {
    const c = pat[i];
    if (c === '*') out += greedy ? '.*' : '.*?';
    else if (c === '?') out += '.';
    else if ('.+()|^$[]{}\\'.indexOf(c) >= 0) out += '\\' + c;
    else out += c;
  }
  return out;
}
export function pStrip(shortest, v, pat) {
  v = String(v == null ? '' : v); pat = String(pat == null ? '' : pat);
  const re = new RegExp('^(?:' + goGlobRe(pat, !shortest) + ')');
  const m = v.match(re);
  if (!m) return v;
  return v.slice(m[0].length);
}
export function pSuf(shortest, v, pat) {
  v = String(v == null ? '' : v); pat = String(pat == null ? '' : pat);
  let re;
  if (shortest) re = new RegExp('^(.*)' + goGlobRe(pat, true) + '.*?$');
  else re = new RegExp('^(.*?)' + goGlobRe(pat, true) + '.*$');
  const m = v.match(re);
  if (!m) return v;
  return v.slice(0, m[1].length);
}
export function pRep(v, pat, rep, all) {
  v = String(v == null ? '' : v); pat = String(pat == null ? '' : pat); rep = String(rep == null ? '' : rep);
  const re = new RegExp(goGlobRe(pat, true), all ? 'g' : '');
  if (all) return v.replace(re, rep);
  const m = v.match(re);
  if (!m) return v;
  return v.slice(0, m.index) + rep + v.slice(m.index + m[0].length);
}
export function pValRaw(name) {
  name = String(name == null ? '' : name);
  if (Object.prototype.hasOwnProperty.call(__go_vars, name)) return __go_vars[name];
  return process.env[name] == null ? '' : process.env[name];
}
export function pVal(name) {
  name = String(name == null ? '' : name);
  if (name.startsWith('#')) {
    const n = name.slice(1);
    if (n.endsWith('[@]')) {
      const a = pValRaw(n.slice(0, -3));
      return String(Array.isArray(a) ? a.length : 0);
    }
    const a = pValRaw(n);
    if (Array.isArray(a)) return String(a.length);
    return String(s2s(pValRaw(n)).length);
  }
  if (name.endsWith('[@]')) {
    const base = name.slice(0, -3);
    const a = pValRaw(base);
    const arr = Array.isArray(a) ? a : [];
    return arr.map(v => s2s(v)).join(' ');
  }
  const i = name.indexOf('[');
  if (i > 0 && name.endsWith(']')) {
    const base = name.slice(0, i);
    const key = name.slice(i + 1, -1);
    const a = pValRaw(base);
    let k;
    try { k = parseInt(key, 10); } catch (e) { k = NaN; }
    if (!Number.isFinite(k)) {
      const m = (a && typeof a === 'object' && !Array.isArray(a)) ? a[key] : undefined;
      return s2s(m);
    }
    return s2s(Array.isArray(a) ? a[k] : undefined);
  }
  return s2s(pValRaw(name));
}
export function pList(op, name, ...args) {
  name = String(name == null ? '' : name);
  if (op === '@' || op === '*') return argsList();
  if (name.startsWith('#')) return [pVal(name)];
  if (name.endsWith('[@]')) {
    const base = name.slice(0, -3);
    let a = pValRaw(base);
    a = Array.isArray(a) ? a : [];
    if (op === 'slice' && args.length >= 1) {
      let st = args.length > 0 ? (parseInt(args[0], 10) || 0) : 0;
      let en = a.length;
      if (args.length > 1) en = parseInt(args[1], 10) || 0;
      a = arrSlice(a, st, st + en);
    }
    return a.map(v => s2s(v));
  }
  return [pExp(op, name, ...args)];
}
export function pExp(op, name, ...args) {
  const v = pVal(name);
  switch (op) {
    case '': return v;
    case '^': return v === '' ? v : v[0].toUpperCase() + v.slice(1);
    case '^^': return v.toUpperCase();
    case ',': return v === '' ? v : v[0].toLowerCase() + v.slice(1);
    case ',,': return v.toLowerCase();
    case '#':
      if (args.length > 0) return pStrip(true, v, args[0]);
      return v;
    case '##':
      if (args.length > 0) return pStrip(false, v, args[0]);
      return v;
    case '%':
      if (args.length > 0) return pSuf(true, v, args[0]);
      return v;
    case '%%':
      if (args.length > 0) return pSuf(false, v, args[0]);
      return v;
    case '/':
      if (args.length >= 2) return pRep(v, args[0], args[1], false);
      if (args.length >= 1) return pRep(v, args[0], '', false);
      return v;
    case '//':
      if (args.length >= 2) return pRep(v, args[0], args[1], true);
      if (args.length >= 1) return pRep(v, args[0], '', true);
      return v;
    case 'len': return String(runeLen(v));
    case 'basename': return String(v).split('/').filter(Boolean).pop() || '';
    case 'dirname': { const parts = String(v).split('/'); parts.pop(); return parts.join('/') || '.'; }
    case 'slice': {
      let st = args.length > 0 ? (parseInt(args[0], 10) || 0) : 0;
      const rl = runeLen(v);
      if (st < 0) st = rl + st;
      if (st > rl) st = rl;
      if (st < 0) st = 0;
      const rs = Array.from(v);
      if (args.length < 2) return rs.slice(st).join('');
      let ln = parseInt(args[1], 10) || 0;
      let en = st + ln;
      if (en < 0) en = rs.length + en;
      if (en > rs.length) en = rs.length;
      if (en < st) en = st;
      return rs.slice(st, en).join('');
    }
    case ':-':
    case '-':
      if (v === '' && args.length > 0) return expand(args[0]);
      return v;
    case ':=':
      if (v === '' && args.length > 0) {
        const d = expand(args[0]);
        __go_vars[name] = d;
        return d;
      }
      return v;
    case ':?':
      if (v === '') {
        if (args.length > 0) expand(args[0]);
        process.exit(1);
      }
      return v;
    case '+':
      if (v === '') return '';
      if (args.length > 0) return expand(args[0]);
      return v;
    default: return v;
  }
}
export function pExpStr(inner) {
  inner = String(inner == null ? '' : inner);
  for (const op of [':-', ':=', ':?', '##', '%%', '//', '^^', ',,', '#', '%', '/', '^', ',']) {
    const idx = inner.indexOf(op);
    if (idx > 0) return pExp(op, inner.slice(0, idx), inner.slice(idx + op.length));
  }
  if (inner.startsWith('#')) return pVal(inner);
  return pVal(inner);
}
export function expand(s) {
  s = String(s == null ? '' : s);
  let out = '';
  let i = 0;
  while (i < s.length) {
    if (s[i] === '$' && i + 1 < s.length) {
      if (s[i+1] === '(') {
        let d = 1, j = i + 2;
        while (j < s.length && d > 0) {
          if (s[j] === '(') d++;
          if (s[j] === ')') d--;
          j++;
        }
        const cmd = s.slice(i + 2, j - 1);
        out += capRun(cmd, null);
        i = j;
        continue;
      }
      if (s[i+1] === '{') {
        let j = i + 2;
        while (j < s.length && s[j] !== '}') j++;
        if (j >= s.length) { out += s.slice(i); break; }
        out += pExpStr(s.slice(i + 2, j));
        i = j + 1;
        continue;
      }
      let j = i + 1;
      while (j < s.length && /[A-Za-z0-9_]/.test(s[j])) j++;
      out += pVal(s.slice(i + 1, j));
      i = j;
      continue;
    }
    out += s[i];
    i++;
  }
  return out;
}
export function bWidth(spec, val) {
  val = String(val == null ? '' : val);
  const d = spec.slice(1);
  let minus = d.startsWith('-');
  let dd = minus ? d.slice(1) : d;
  let w = 0;
  while (dd.length > 0 && dd[0] >= '0' && dd[0] <= '9') { w = w * 10 + (dd.charCodeAt(0) - 48); dd = dd.slice(1); }
  if (w <= val.length) return val;
  const pad = ' '.repeat(w - val.length);
  return minus ? val + pad : pad + val;
}
export function bNum(v, arg) {
  v = String(v); arg = String(arg == null ? '' : arg).trim();
  let n = parseInt(arg, 10);
  if (!Number.isFinite(n)) n = 0;
  let fl = parseFloat(arg);
  if (!Number.isFinite(fl)) fl = 0;
  switch (v) {
    case 'd': case 'i': case 'u': return String(n);
    case 'o': return n.toString(8);
    case 'x': return n.toString(16);
    case 'X': return n.toString(16).toUpperCase();
    case 'e': case 'E': return fl.toExponential();
    case 'f': case 'F': return String(fl);
    case 'g': case 'G': return String(fl);
  }
  return arg;
}
export function bEsc(f) {
  f = String(f == null ? '' : f);
  let out = '';
  let i = 0;
  while (i < f.length) {
    const c = f[i];
    if (c !== '\\' || i + 1 >= f.length) { out += c; i++; continue; }
    i++;
    const ch = f[i];
    switch (ch) {
      case 'n': out += '\n'; break;
      case 't': out += '\t'; break;
      case 'r': out += '\r'; break;
      case 'a': out += '\x07'; break;
      case 'b': out += '\b'; break;
      case 'f': out += '\f'; break;
      case 'v': out += '\v'; break;
      case '\\': out += '\\'; break;
      case "'": out += "'"; break;
      case '"': out += '"'; break;
      case 'e': out += '\x1b'; break;
      case 'c': return out;
      default:
        if (ch >= '0' && ch <= '7') {
          let v = ch.charCodeAt(0) - 48;
          let k = 0;
          while (k < 2 && i + 1 < f.length && f[i+1] >= '0' && f[i+1] <= '7') { i++; v = v * 8 + (f[i].charCodeAt(0) - 48); k++; }
          out += String.fromCharCode(v);
        } else {
          out += '\\' + ch;
        }
    }
    i++;
  }
  return out;
}
export function bfmtOnce(f, a, used) {
  // used is an object { value: number } to allow mutation
  const u = used || { value: 0 };
  let out = '';
  let i = 0;
  while (i < f.length) {
    const c = f[i];
    if (c !== '%' || i + 1 >= f.length) { out += c; i++; continue; }
    let j = i + 1;
    while (j < f.length && '-+ #0'.indexOf(f[j]) >= 0) j++;
    while (j < f.length && f[j] >= '0' && f[j] <= '9') j++;
    if (j < f.length && f[j] === '.') {
      j++;
      while (j < f.length && f[j] >= '0' && f[j] <= '9') j++;
    }
    while (j < f.length && 'lhLzjt'.indexOf(f[j]) >= 0) j++;
    if (j >= f.length) { out += '%'; break; }
    const v = f[j];
    const spec = f.slice(i, j + 1);
    i = j;
    switch (v) {
      case '%': out += '%'; break;
      case 's': case 'q': case 'd': case 'i': case 'u': case 'o': case 'x': case 'X':
      case 'e': case 'E': case 'f': case 'F': case 'g': case 'G': case 'c': {
        const arg = (u.value < a.length) ? a[u.value] : '';
        u.value++;
        if (v === 's') out += bWidth(spec, arg);
        else if (v === 'q') out += JSON.stringify(String(arg));
        else if (v === 'c') { const s = String(arg); if (s.length > 0) out += s[0]; }
        else out += bWidth(spec, bNum(v, arg));
        break;
      }
      case 'b': {
        const arg = (u.value < a.length) ? a[u.value] : '';
        u.value++;
        out += bEsc(String(arg));
        break;
      }
      default: out += spec; break;
    }
    i++;
  }
  if (used && typeof used.value === 'number') used.value = u.value;
  return out;
}

export const goRuntime = {
  s2s, s2i, truthy, cond3, land, lor, lnot, b2i, cmpN, powN,
  runeLen, arrLen, setArrAt, arrIdx, arrSlice, argsList, setFArgs, shLine, paramAt,
  runCmd, capCmd, capCmdRaw, capRun, redirRun, runPipe, goStr,
  fileTest, fileNewer, fileSame, globMatch, globRe, eEsc, bprintf, bprintfStr,
  readInto, globArgs, reMatch, pStrip, pSuf, pRep, pVal, pValRaw, pList, pExp, pExpStr, expand,
  bWidth, bNum, bEsc, bfmtOnce,
};

if (import.meta.url === `file://${process.argv[1]}`) {
  console.log('go runtime helpers:', Object.keys(goRuntime).length);
}
