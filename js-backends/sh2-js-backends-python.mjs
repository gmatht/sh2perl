import { execSync } from 'node:child_process';

// sh2-js-backends-python.mjs — JS transposition of the Python backend's
// runtime helper table (sh2perl/backends/python/src/python_backend.rs,
// Render::RUNTIME). Mirrors sh2-js-backends-slice.mjs style: one module,
// plain JS, no shared core edits.
//
// Scope: transposes the sh2.* runtime helpers the Python backend emits into
// their JS equivalents, so a JS host can reproduce the Python backend's
// runtime behavior. Helpers that are Python-specific (subprocess capture)
// are represented as stubs that throw/return "" like the runtime's TODO path.

const __sh_store = Object.create(null);
const __sh_arrays = Object.create(null);
const __sh_mem = Object.create(null);
let __sh_mem_seq = 0;

export function pythonGetVar(name) {
  return __sh_store[name] == null ? '' : String(__sh_store[name]);
}

export function pythonSetVar(name, value) {
  __sh_store[name] = value == null ? '' : String(value);
}

export function pythonStrip(v, pat, which) {
  v = String(v == null ? '' : v);
  // JS has no fnmatch; use a tiny glob->regex for * and ? only.
  function toRe(g) { return new RegExp('^' + g.replace(/[.+^${}()|[\]\\]/g, '\\$&').replace(/\*/g, '.*').replace(/\?/g, '.') + '$'); }
  const re = toRe(pat);
  if (which === 'p') {
    let m = 0;
    for (let i = 1; i <= v.length; i++) { if (re.test(v.slice(0, i))) { m = i; break; } }
    return v.slice(m);
  }
  if (which === 'P') {
    let m = 0;
    for (let i = 1; i <= v.length; i++) { if (re.test(v.slice(0, i))) m = i; }
    return v.slice(m);
  }
  if (which === 's') {
    let n = v.length;
    for (let i = v.length - 1; i >= 0; i--) { if (re.test(v.slice(i))) { n = i; break; } }
    return v.slice(0, n);
  }
  // 'S' longest suffix
  let n = v.length;
  for (let i = v.length - 1; i >= 0; i--) { if (re.test(v.slice(i))) { n = i; break; } }
  return v.slice(0, n);
}

export function pythonMemAlloc(size) {
  __sh_mem_seq += 1;
  let n = parseInt(String(size == null ? 0 : size), 10);
  if (!Number.isFinite(n) || n < 0) n = 0;
  __sh_mem[__sh_mem_seq] = new Array(n).fill(0);
  return `\u0001mem:${__sh_mem_seq}:0`;
}

const MEM_SIZES = { char:1, 'signed char':1, 'unsigned char':1, short:2, 'short int':2, int:4, 'unsigned int':4, unsigned:4, long:8, 'long int':8, 'long long':8, 'unsigned long':8, 'unsigned long long':8, float:4, double:8, 'void*':8, ptr:8, pointer:8, int8:1, int16:2, int32:4, int64:8, u32:4, u64:8 };
export function pythonMemElemSize(t) { return MEM_SIZES[String(t)] || 1; }

export function pythonMemParse(h) {
  const s = String(h == null ? '' : h);
  if (!s.startsWith('\u0001mem:')) return null;
  const r = s.slice(5).split(':');
  if (r.length !== 2) return null;
  const a = parseInt(r[0], 10), b = parseInt(r[1], 10);
  if (!Number.isFinite(a) || !Number.isFinite(b)) return null;
  return [a, b];
}

export function pythonMemLoad(h, offset = 0, t = 4) {
  const p = pythonMemParse(h);
  if (!p || !__sh_mem[p[0]]) return '';
  const i = (p[1] + (parseInt(offset, 10) || 0)) * pythonMemElemSize(t);
  const a = __sh_mem[p[0]];
  if (i < 0 || i >= a.length) return '';
  return String(a[i]);
}

export function pythonMemStore(h, offset = 0, t = 4, v = null) {
  const p = pythonMemParse(h);
  if (!p || !__sh_mem[p[0]]) return;
  const i = (p[1] + (parseInt(offset, 10) || 0)) * pythonMemElemSize(t);
  const a = __sh_mem[p[0]];
  if (i >= 0 && i < a.length) a[i] = v == null ? '' : String(v);
}

export function pythonMemAdvance(h, n) {
  const p = pythonMemParse(h);
  if (!p) return h;
  return `\u0001mem:${p[0]}:${p[1] + (parseInt(n, 10) || 0)}`;
}

export function pythonMemFree(h) {
  const p = pythonMemParse(h);
  if (p && __sh_mem[p[0]]) delete __sh_mem[p[0]];
}

export function pythonSetArray(name, elements) {
  __sh_arrays[name] = Array.isArray(elements) ? [...elements] : [];
}

export function pythonArrayIndex(name, key) {
  const arr = __sh_arrays[name] || [];
  try { return String(arr[parseInt(key, 10)]); } catch (e) { return ''; }
}

export function pythonTest(s) {
  const t = String(s == null ? '' : s).split(/\s+/).filter(Boolean);
  function val(x) {
    x = String(x).trim().replace(/^"|"$/g, '');
    if (x.startsWith('$')) return pythonGetVar(x.slice(1));
    const n = parseInt(x, 10);
    return Number.isFinite(n) ? n : x;
  }
  if (t.length === 3) {
    const a = val(t[0]), op = t[1], b = val(t[2]);
    const va = (typeof a === 'number') ? a : Number(a);
    const vb = (typeof b === 'number') ? b : Number(b);
    if (['-gt','-lt','-ge','-le'].includes(op)) {
      if (!Number.isFinite(va) || !Number.isFinite(vb)) return false;
      return op === '-gt' ? va > vb : op === '-lt' ? va < vb : op === '-ge' ? va >= vb : va <= vb;
    }
    return { '-eq': a == b, '=': a == b, '==': a == b, '-ne': a != b, '!=': a != b }[op] || false;
  }
  if (t.length === 2 && t[0] === '-n') return Boolean(val(t[1]));
  if (t.length === 2 && t[0] === '-z') return !Boolean(val(t[1]));
  if (t.length === 1) return Boolean(val(t[0]));
  return false;
}

// Python-specific subprocess capture: run cmd via bash, return stdout (trimmed).
export function pythonCapture(cmd) {
  if (cmd !== undefined && cmd !== null && typeof cmd !== 'object') return String(cmd);
  try {
    const out = execSync(String(cmd == null ? '' : cmd), { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'], shell: '/bin/bash' });
    return String(out).replace(/\n$/, '');
  } catch (e) {
    return '';
  }
}

function pyGlobRe(pat) {
  return new RegExp('^' + String(pat).replace(/[.+^${}()|[\]\\]/g, '\\$&').replace(/\*/g, '.*').replace(/\?/g, '.') + '$');
}

const __py_shopt = { extglob: false, nocasematch: false };
let __py_rc = 0;

export function pythonParam(op, key, a = '', b = '') {
  key = String(key == null ? '' : key);
  a = a == null ? '' : a; b = b == null ? '' : b;
  if (key.includes('[') && key.endsWith(']')) {
    const name = key.slice(0, key.indexOf('['));
    const idx = key.slice(key.indexOf('[') + 1, -1);
    const arr = __sh_arrays[name];
    const k = parseInt(idx, 10);
    if (arr !== undefined) {
      if (Number.isFinite(k) && k >= -arr.length && k < arr.length) return String(arr[k < 0 ? arr.length + k : k]);
      return '';
    }
    const v = pythonGetVar(name);
    if (Number.isFinite(k) && k >= -v.length && k < v.length) return v[k < 0 ? v.length + k : k];
    return '';
  }
  const v = pythonGetVar(key);
  if (op === 'len') return String(v.length);
  if (op === '^^') return v.toUpperCase();
  if (op === ',,') return v.toLowerCase();
  if (op === '^') return v ? v[0].toUpperCase() + v.slice(1) : '';
  if (op === ',') return v ? v[0].toLowerCase() + v.slice(1) : '';
  if (op === '#' || op === '##') {
    const re = pyGlobRe(a);
    let best = 0;
    for (let i = 0; i <= v.length; i++) {
      if (re.test(v.slice(0, i))) { best = i; if (op === '#') break; }
    }
    return v.slice(best);
  }
  if (op === '%' || op === '%%') {
    const re = pyGlobRe(a);
    let best = v.length;
    for (let i = v.length; i >= 0; i--) {
      if (re.test(v.slice(i))) { best = i; if (op === '%') break; }
    }
    return v.slice(0, best);
  }
  if (op === '/' || op === '//') {
    const re = pyGlobRe(a);
    let out = ''; let i = 0;
    while (i < v.length) {
      let m = 0;
      for (let L = v.length - i; L > 0; L--) {
        if (re.test(v.slice(i, i + L))) { m = L; break; }
      }
      if (m) { out += String(b); i += m; if (op === '/') { out += v.slice(i); break; } }
      else { out += v[i]; i += 1; }
    }
    return out;
  }
  if (op === ':-' || op === '-') return v !== '' ? v : String(a);
  if (op === ':=' || op === '=') { if (v === '') { pythonSetVar(key, a); return String(a); } return v; }
  if (op === ':+' || op === '+') return v !== '' ? String(a) : '';
  if (op === 'slice') {
    let off = parseInt(String(a), 10); if (!Number.isFinite(off)) off = 0;
    if (String(b).trim() === '') return off >= 0 ? v.slice(off) : v.slice(off);
    let ln = parseInt(String(b), 10); if (!Number.isFinite(ln)) ln = 0;
    return v.slice(off, off + ln);
  }
  return v;
}

export function pythonShopt(name, onOff) {
  if (name in __py_shopt) __py_shopt[name] = Boolean(onOff);
  return true;
}
export function pythonSplit(v) { return v; }
export function pythonListVar(name) {
  name = String(name == null ? '' : name);
  if (name === '@' || name === '*') return process.argv.slice(2);
  return Array.isArray(__sh_arrays[name]) ? [...__sh_arrays[name]] : [];
}
export function pythonFnValue() { return ''; }
export function pythonBlock(body) {
  if (body === null || body === undefined) return false;
  if (typeof body === 'string') {
    if (body) process.stdout.write(body.endsWith('\n') ? body : body + '\n');
    return __py_rc === 0;
  }
  return false;
}
export function pythonArith(s) {
  if (s === null || s === undefined) return '';
  s = String(s).trim();
  if (!s) return '';
  try {
    const t = s.replace(/\$([A-Za-z_][A-Za-z0-9_]*)/g, (m, n) => pythonGetVar(n))
               .replace(/\$([0-9]+)/g, (m, n) => (process.argv[2 + parseInt(n, 10)] || '0'));
    // eslint-disable-next-line no-new-func
    const r = Function('"use strict";return (' + t + ');')();
    return String(r);
  } catch (e) {
    __py_rc = 1;
    return '';
  }
}
export function pythonInt(v) {
  const n = parseInt(String(v == null ? '' : v), 10);
  return Number.isFinite(n) ? n : 0;
}
export function pythonLc(v) { return String(v == null ? '' : v).toLowerCase(); }
export function pythonUc(v) { return String(v == null ? '' : v).toUpperCase(); }
export function pythonStrHasSuffix(s, suf) { return String(s).endsWith(String(suf)); }
export function pythonContinue() { return null; }
export function pythonBreak() { return null; }
export function pythonArrayItems(name) {
  const arr = __sh_arrays[String(name)];
  return Array.isArray(arr) ? arr.map(x => String(x)).join(' ') : '';
}
export function pythonArrow(cmd) {
  return {
    _sh_cmd: cmd,
    toString() {
      if (cmd === null || cmd === undefined) return '';
      try {
        const out = execSync(Array.isArray(cmd) ? cmd.join(' ') : String(cmd), { encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'], shell: '/bin/bash' });
        __py_rc = 0;
        return String(out).replace(/\n$/, '');
      } catch (e) {
        __py_rc = e.status == null ? 127 : e.status;
        return e.stdout ? String(e.stdout).replace(/\n$/, '') : '';
      }
    },
  };
}
export function pythonCaptureWords(v) { return String(v == null ? '' : v).split(/\s+/).filter(Boolean); }
export function pythonPipeline(stages) {
  let out = '';
  for (const st of (stages || [])) {
    if (typeof st === 'string') out = st;
    else if (st && st._sh_cmd !== undefined) out = String(pythonArrow(st._sh_cmd));
  }
  out = out.replace(/\n$/, '');
  return out;
}
export function pythonRedirect() { return __py_rc === 0; }
export function pythonMemTest(op, a, b) {
  const pa = pythonMemPos(a), pb = pythonMemPos(b);
  return { '<': pa < pb, '<=': pa <= pb, '>': pa > pb, '>=': pa >= pb, '==': pa === pb, '!=': pa !== pb }[op] || false;
}
export function pythonTestVal(x) {
  x = String(x == null ? '' : x).trim().replace(/^"|"$/g, '');
  if (x.startsWith('$')) return pythonGetVar(x.slice(1));
  const n = parseInt(x, 10);
  return Number.isFinite(n) ? n : x;
}
export function pythonMemPos(h) {
  const p = pythonMemParse(h);
  if (p) return p[1];
  const n = parseInt(String(h), 10);
  return Number.isFinite(n) ? n : 0;
}

export const pythonRuntime = {
  getVar: pythonGetVar,
  setVar: pythonSetVar,
  strip: pythonStrip,
  memAlloc: pythonMemAlloc,
  memElemSize: pythonMemElemSize,
  memLoad: pythonMemLoad,
  memStore: pythonMemStore,
  memAdvance: pythonMemAdvance,
  memFree: pythonMemFree,
  memTest: pythonMemTest,
  memParse: pythonMemParse,
  memPos: pythonMemPos,
  setArray: pythonSetArray,
  arrayIndex: pythonArrayIndex,
  test: pythonTest,
  testVal: pythonTestVal,
  capture: pythonCapture,
  param: pythonParam,
  shopt: pythonShopt,
  split: pythonSplit,
  listVar: pythonListVar,
  fnValue: pythonFnValue,
  block: pythonBlock,
  arith: pythonArith,
  int: pythonInt,
  lc: pythonLc,
  uc: pythonUc,
  strHasSuffix: pythonStrHasSuffix,
  continue: pythonContinue,
  break: pythonBreak,
  arrayItems: pythonArrayItems,
  arrow: pythonArrow,
  captureWords: pythonCaptureWords,
  pipeline: pythonPipeline,
  redirect: pythonRedirect,
};
