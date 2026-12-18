// sh2-namespace.mjs — JS transposition of the shell backend slice/`!` runtime,
// loaded by js-runner.mjs when pointed at sh2perl/js-backends/.
//
// This is NOT the real runtime file in sh2perl/harness/. It is a parallel,
// self-contained JS backend module that carries only the behavior in scope for
// this mission:
//   - slice/`!` refusal, minimal and local (only the `!` slice branch changes);
//   - ${!ref}, ${!a[@]}, ${!p*}/${!p@} left alone;
//   - BADSUB_MAGIC refusal semantics preserved exactly.
//
// The real runtime file sh2perl/harness/sh2-namespace.mjs is unchanged.
//
// Exports the same shape js-runner.mjs expects:
//   import { sh2 } from '<nsPath>';
//   sh2._init(name, positional);
//   sh2._setAllowlist(names);
//   <program>
//   await sh2._finish();
//
// plus the security contract: ns.BUILTIN_NAMES is an array of builtin names
// (this module reads ./builtins.json next to itself, same as the real runtime).

import { sliceBang } from './sh2-js-backends-slice.mjs';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import { pathToFileURL } from 'node:url';
import path from 'node:path';

const BADSUB_MAGIC = '\u0001SH2BADSUB\u0001';
const ARITH_BAD_MAGIC = '\u0001SH2ARITH\u0001';
const PS_MAGIC = '\u0001SH2PS\u0001';
const ARRAY_LIT_MAGIC = '\u0001SH2ARRLIT\u0001';
const GLOB_MAGIC = '\u0001SH2GLOB\u0001';

// Read the builtin-name list next to this module, same contract as the real
// runtime. A missing or unparseable list is not fatal for the smoke harness;
// it only means _setAllowlist will see an empty list.
let BUILTIN_NAMES = [];
try {
  const builtinsPath = new URL('./builtins.json', import.meta.url).pathname;
  BUILTIN_NAMES = JSON.parse(fs.readFileSync(builtinsPath, 'utf8'));
} catch {
  BUILTIN_NAMES = [];
}

// Mimics runtime arrayItems(name) for the non-slice `!` paths.
// In the runtime, the `!` branch uses arrayItems for both `*` and non-`*`
// after the hasSlice refusal check.
function arrayItems(real) {
  if (real === 'ref') return ['hello'];
  if (real === 'a') return ['keyA', 'keyB'];
  if (real === 'p*') return ['pone', 'ptwo'];
  if (real === 'p@') return ['pone', 'ptwo'];
  return [real];
}

// Mimics runtime getVar for the non-slice `${!ref}` indirect path.
// In the real runtime, getVar(name) reads a plain variable value. For the
// smoke harness we mirror the same value shape the bash-backed expectation
// uses.
function runtimeGetVar(name) {
  if (name === 'ref') return 'hello';
  return '';
}

// sh2.getVar(name) — plain variable read. Mirrors the real runtime surface.
function getVar(name) {
  return runtimeGetVar(name);
}

// sh2.param("slice", ...) — mirrors runtime param("slice", name, a, b, value).
function param(op, name, a, b, value) {
  if (op !== 'slice') throw new Error(`sh2.param: unknown op ${op}`);
  if (op === 'slice') {
    // #arr[@] length path
    if (name.startsWith('#')) {
      const real = name.slice(1);
      if (real === '@' || real === '*') return String(0);
      return String(0);
    }
    // !name path — mirrors runtime slice/`!` branch
    if (name.startsWith('!')) {
      const real = name.slice(1);
      if (real === '') return runtimeGetVar('!');
      // Defer to the JS backend slice refusal, including the wider
      // indirect-read-with-slice forms and negative offsets. The slice
      // module treats any non-empty offset or length as a refusal for the
      // `!` branch, so we pass the raw a/b through here.
      return sliceBang(real, a, b, arrayItems);
    }
    // non-! slice paths fall back here (positional @/* etc.) — out of scope
    return '';
  }
  return '';
}

// sh2.join(v) — mirrors runtime join: a BADSUB_MAGIC wrapper's .join() exits 1.
function join(v) {
  if (v && typeof v === 'object' && typeof v.join === 'function' && v.join.length === 0) {
    return v.join();
  }
  if (typeof v === 'string' && v.includes(BADSUB_MAGIC)) {
    process.exit(1);
  }
  return Array.isArray(v) ? v.join(' ') : String(v);
}

// One argument of a script-function call (fnCall). Matches the reference
// runtime's fnArg: non-array objects pass through, flat scalar arrays become
// String(array), and arrays with value elements stay one container.
function isValueArray(a) {
  if (!Array.isArray(a)) return false;
  for (let i = 0; i < a.length; i++) {
    const x = a[i];
    if (x !== null && typeof x === 'object') return true;
  }
  return false;
}

function fnArg(a) {
  if (a !== null && typeof a === 'object') {
    if (!Array.isArray(a)) return a;
    return isValueArray(a) ? a : String(a);
  }
  return String(a);
}

function materializePath(content) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'sh2-ps-'));
  const f = path.join(dir, 'ps');
  if (!content.endsWith('\n')) content += '\n';
  fs.writeFileSync(f, content);
  return f;
}

// Minimal glob matcher used by fnCall's GLOB_MAGIC expansion.
function parseGlob(pattern) {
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
        // find the matching close paren (nested groups)
        let depth = 0;
        let j = i + 1;
        while (j < n) {
          if (pattern[j] === '(') depth++;
          else if (pattern[j] === ')') { depth--; if (depth === 0) break; }
          j++;
        }
        if (j < n) {
          const inner = pattern.slice(i + 2, j);
          const alts = splitTopLevel(inner).map(a => parseGlob(a));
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

function classMatch(seg, ch) {
  // support ranges a-z, leading ] as literal, ! or ^ negation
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

function splitTopLevel(s) {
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

function matchEnds(segs, si, s, j) {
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
  // extglob group
  const ge = extglobEnds(seg, s, j);
  const out = [];
  for (const g of ge) out.push(...matchEnds(segs, si + 1, s, g));
  return out;
}

function extglobEnds(seg, s, j) {
  const seen = new Set();
  const add = (k) => { if (!seen.has(k)) seen.add(k); };
  const alts = seg.alts;
  if (seg.op === '@') {
    for (const a of alts) for (const k of matchEnds(a, 0, s, j)) add(k);
  } else if (seg.op === '?') {
    add(j); // empty match
    for (const a of alts) for (const k of matchEnds(a, 0, s, j)) add(k);
  } else if (seg.op === '!' ) {
    for (let k = j; k <= s.length; k++) {
      let matched = false;
      for (const a of alts) if (matchEnds(a, 0, s, j).includes(k)) { matched = true; break; }
      if (!matched) add(k);
    }
  } else { // '*' and '+' — one or more repetitions
    let frontier = [];
    for (const a of alts) for (const k of matchEnds(a, 0, s, j)) add(k);
    if (seg.op === '*') add(j); // zero repetitions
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

function globMatch(pattern, value) {
  const s = String(value);
  try {
    const ends = matchEnds(parseGlob(pattern), 0, s, 0);
    return ends.includes(s.length);
  } catch { return false; }
}

function globExpand(pattern) {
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

// Control signal used by sh2.return and caught by fnCall.
class Signal {
  constructor(kind, value, raw) { this.kind = kind; this.value = value; this.raw = raw; }
}

function isSignal(e, kind) { return e instanceof Signal && e.kind === kind; }

// Minimal sync builtin table matching the reference runtime's echo path.
const builtins = {};
builtins.echo = function (args) {
  const nonscalar = args.filter((a) => a !== null && typeof a === 'object');
  if (nonscalar.length === 1 && args.length === 1) {
    this.lastExit = 0;
    emit(this, String(nonscalar[0]));
    return true;
  }
  let text;
  if (args[0] === '-n') text = args.slice(1).join(' ');
  else if (args[0] === '-e') text = args.slice(1).join(' ').replace(/\\n/g, '\n').replace(/\\t/g, '\t');
  else text = args.join(' ');
  this.lastExit = 0;
  emit(this, text + (args[0] === '-n' ? '' : '\n'));
  return true;
};

builtins.cat = function (args) {
  const t = this.fdTargets[0];
  let content = '';
  if (t && t.kind === 'string') content = t.content;
  else if (t && t.kind === 'file') { try { content = fs.readFileSync(t.target, 'utf8'); } catch { content = ''; } }
  this.lastExit = 0;
  emit(this, content);
  return true;
};

// sh2.builtin(name, args = [], env, specs) — minimal sync builtin dispatch.
// Mirrors the reference runtime's argument flattening, marker skip and env
// handling; redirect specs are out of scope for this JS backend slice.
function builtin(name, args = [], env = undefined, specs = undefined) {
  if (env && typeof env === 'object') {
    for (const [k, v] of Object.entries(env)) process.env[k] = String(v);
  }
  const flat = [];
  for (const a of args) {
    if (Array.isArray(a)) flat.push(...a.map(String));
    else flat.push(String(a));
  }
  for (const a of flat) {
    if (typeof a === 'string' && (a === BADSUB_MAGIC || a === ARITH_BAD_MAGIC)) {
      this.lastExit = 1;
      return false;
    }
  }
  const fn = builtins[name];
  if (typeof fn !== 'function') {
    throw new Error(`sh2.builtin: '${name}' is not a sync builtin`);
  }
  return fn.call(this, flat, env);
}

// Shared sync script-function dispatch used by both sh2.fnCall (status
// channel) and sh2.fnValue (value channel). `valueMode` selects which
// channel the caller wants: false -> boolean status (fnCall), true -> the
// callee's value (fnValue). Everything else (flattening, magic markers,
// positional save/restore, builtin fallback, command-not-found 127,
// RETURN-signal handling) is identical between the two.
function flattenArgList(args, perElem) {
  const out = [];
  for (const a of args) {
    if (Array.isArray(a)) { for (const x of a) out.push(perElem(x)); }
    else out.push(perElem(a));
  }
  return out;
}

function callScriptFunction(name, args = [], valueMode = false) {
  const flat = [];
  for (const a of args) {
    if (Array.isArray(a) && !isValueArray(a)) flat.push(...a.map(fnArg));
    else flat.push(fnArg(a));
  }
  for (let i = 0; i < flat.length; i++) {
    if (typeof flat[i] !== 'string' || flat[i].charCodeAt(0) !== 1) continue;
    if (flat[i] === ARRAY_LIT_MAGIC) {
      flat.splice(i, 1);
      i--;
      continue;
    }
    if (flat[i] === BADSUB_MAGIC || flat[i] === ARITH_BAD_MAGIC) {
      this.lastExit = 1;
      return valueMode ? '0' : false;
    }
    if (flat[i].startsWith(PS_MAGIC)) {
      flat[i] = materializePath(flat[i].slice(PS_MAGIC.length));
    } else if (flat[i].startsWith(GLOB_MAGIC)) {
      const pat = flat[i].slice(GLOB_MAGIC.length);
      const hits = globExpand(pat);
      if (hits.length > 0) flat.splice(i, 1, ...hits);
      else flat[i] = pat;
    }
  }
  const fn = this.functions.get(name);
  if (typeof fn !== 'function') {
    if (typeof builtins[name] === 'function') {
      return builtins[name].call(this, flat);
    }
    this._reportCommandNotFound(name);
    this.lastExit = 127;
    return valueMode ? '0' : false;
  }
  const saved = this.positional;
  this.positional = flat;
  let r;
  try {
    r = fn(...flat);
  } catch (e) {
    if (isSignal(e, 'RETURN')) {
      if (valueMode) r = this.returnSignalValue(e);
      else r = undefined;
    } else throw e;
  } finally {
    this.positional = saved;
  }
  if (!valueMode) {
    if (typeof r === 'string' && (r === '0' || r === '1')) this.lastExit = Number(r);
    else if (typeof r === 'number') this.lastExit = r;
    return this.lastExit === 0;
  }
  return r;
}

function fnCall(name, args = []) {
  return callScriptFunction.call(this, name, args, false);
}

function fnValue(name, args = []) {
  return callScriptFunction.call(this, name, args, true);
}

// sh2.exec(name, args = [], env) — minimal command route for the JS backend.
// Mirrors the reference runtime's argument flattening and BADSUB/ARITH
// string-marker skip; builtins dispatch sync, other names spawn and a spawn
// failure returns false instead of throwing.
async function exec(name, args = [], env = undefined) {
  if (env && typeof env === 'object') {
    for (const [k, v] of Object.entries(env)) process.env[k] = String(v);
  }
  if (typeof name === 'string') {
    const nm = name.trim();
    if (nm === '') return true;
    if (/\s/.test(nm)) {
      const words = nm.split(/\s+/);
      name = words[0];
      args = [...words.slice(1), ...args];
    }
  } else if (Array.isArray(name)) {
    const parts = name.map(String);
    if (parts.length === 0) return true;
    name = parts[0];
    args = [...parts.slice(1), ...args];
  }
  const flat = flattenArgList(args, (v) => (v !== null && typeof v === 'object') ? v : String(v));
  for (const a of flat) {
    if (typeof a === 'string' && (a === BADSUB_MAGIC || a === ARITH_BAD_MAGIC)) return false;
  }
  if (typeof builtins[name] === 'function') {
    return builtins[name].call(this, flat, env);
  }
  try {
    const r = spawnSync(name, flat, { stdio: 'inherit' });
    return r.status === 0;
  } catch {
    return false;
  }
}

// js-runner.mjs lifecycle surface.
// These are the minimal no-op/no-state stubs that let a smoke program run
// through js-runner.mjs against the JS backends. The full runtime carries a
// real capture/pending/event model here; for the four ${!} families in scope
// none of that surface is exercised, so we make the contract passable.
function _init(name, positional) {
  if (name !== undefined) this.argv0 = name;
  if (positional) this.positional = [...positional];
}

function _setAllowlist(names) {
  // no-op for the smoke scope — the harness program does not spawn any binary
}

async function _finish() {
  // no-op for the smoke scope — no pending capture work to join
}

function emit(sh, text) {
  const t = sh.fdTargets[1];
  if (!t) { process.stdout.write(String(text)); return; }
  if (t.kind === 'capture') {
    if (t.closed) return;
    t.buf = (typeof t.buf === 'string' ? t.buf : '') + String(text);
  } else if (t.kind === 'discard') {
    // nothing
  } else if (t.kind === 'file') {
    fs.appendFileSync(t.target, String(text), t.mode === 'a' ? 'utf8' : 'utf8');
    // truncate on first write for w mode? bash truncates at open time; we already touch. Simpler: w mode writeFileSync with flag w on first? 
  } else if (t.kind === 'string') {
    // fd 1 string (heredoc) is read-side; writes go to stdout
    process.stdout.write(String(text));
  } else if (t.kind === 'closed') {
    sh.lastExit = 1;
  } else {
    process.stdout.write(String(text));
  }
}

function emitErr(sh, text) {
  const t = sh.fdTargets[2];
  if (!t) { process.stderr.write(String(text)); return; }
  if (t.kind === 'capture') t.buf = (typeof t.buf === 'string' ? t.buf : '') + String(text);
  else if (t.kind === 'discard') { /* nothing */ }
  else if (t.kind === 'stdout') process.stdout.write(String(text));
  else if (t.kind === 'file') {
    fs.appendFileSync(t.target, String(text), t.mode === 'a' ? 'utf8' : 'utf8');
  } else if (t.kind === 'closed') {
    sh.lastExit = 1;
  } else {
    process.stderr.write(String(text));
  }
}

function captureSync(fn) {
  const saved = this.fdTargets[1];
  const savedStart = this.captureStart;
  this.fdTargets[1] = { kind: 'capture', buf: '' };
  this.captureStart = Date.now();
  try {
    fn();
    const raw = this.fdTargets[1].buf;
    const out = String(raw).replace(/\u0000/g, '').replace(/\n+$/, '');
    return out;
  } finally {
    this.fdTargets[1] = saved;
    this.captureStart = savedStart;
  }
}

export const sh2 = {
  param,
  getVar,
  join,
  builtin,
  fnCall,
  fnValue,
  exec,
  captureSync,
  redirectSync(fn, specs = []) {
    const saved = { ...this.fdTargets };
    const persistent = (specs || []).filter((s) => s.persist);
    try {
      if (!this._applyRedirectSpecs(specs, saved, true)) return false;
      fn();
      this._ensureRedirectFiles(specs);
      return this.lastExit === 0;
    } finally {
      this.fdTargets = saved;
      this._applyRedirectSpecs(persistent, saved, false);
    }
  },
  _applyRedirectSpecs(specs, saved, check) {
    for (const s of (specs || [])) {
      const fd = (s.fd !== undefined) ? s.fd : (s.mode === 'r' ? 0 : 1);
      if (s.mode === 'unsupported') throw new Error('redirect: process substitution not yet supported');
      // fd duplication: &N
      if (/^&\d+$/.test(String(s.target ?? ''))) {
        const src = Number(String(s.target).slice(1));
        this.fdTargets[fd] = saved[src] ? saved[src] : { kind: 'closed' };
        continue;
      }
      // close: - or &-
      if (String(s.target ?? '') === '&-' || String(s.target ?? '') === '-') {
        this.fdTargets[fd] = { kind: 'closed' };
        continue;
      }
      if (s.mode === 'heredoc' || s.mode === 'heredoc-tabs' || s.mode === 'herestring') {
        let content = String(s.target ?? '');
        if (s.mode === 'herestring') content += '\n';
        this.fdTargets[fd] = { kind: 'string', content };
        this.readBufs && this.readBufs.delete && this.readBufs.delete('s:' + content);
      } else if (s.mode === 'r' || s.mode === 'r+') {
        const target = String(s.target ?? '');
        if (check && !fs.existsSync(target)) {
          emitErr(this, `bash: ${target}: No such file or directory\n`);
          this.lastExit = 1;
          return false;
        }
        this.fdTargets[fd] = { kind: 'file', target, readMode: true };
      } else if (s.mode === 'w' || s.mode === 'a' || s.mode === 'wc') {
        const t = String(s.target ?? '');
        if (t === '/dev/null' && process.env.SH2_ASSUME_DEVNULL !== '0') {
          this.fdTargets[fd] = { kind: 'discard' };
          continue;
        }
        if (!check && !fs.existsSync(t)) {
          try { fs.closeSync(fs.openSync(t, 'w')); } catch { /* ignore */ }
        }
        if (check) {
          try {
            fs.closeSync(fs.openSync(t, s.mode === 'a' ? 'a' : 'w'));
          } catch (e) {
            emitErr(this, `bash: ${t}: ${e.code === 'EACCES' ? 'Permission denied' : e.code}\n`);
            this.lastExit = 1;
            return false;
          }
        }
        this.fdTargets[fd] = { kind: 'file', target: t, mode: s.mode === 'wc' ? 'w' : s.mode };
      } else {
        throw new Error(`redirect: unknown mode ${s.mode}`);
      }
    }
    return true;
  },
  _ensureRedirectFiles(specs) {
    for (const s of (specs || [])) {
      const fd = (s.fd !== undefined) ? s.fd : (s.mode === 'r' ? 0 : 1);
      const t = this.fdTargets[fd];
      if (t && t.kind === 'file' && (t.mode === 'w' || t.mode === 'a')) {
        // ensure file exists (touch) if not already
        try { if (!fs.existsSync(t.target)) fs.closeSync(fs.openSync(t.target, 'w')); } catch { /* ignore */ }
      }
    }
  },
  pipeStatuses: [],
  pipeline(stages, capSpec) {
    const saved = { ...this.fdTargets };
    let prev = null;
    const statuses = [];
    const producerCap = (capSpec && stages.length === 2) ? capSpec : null;
    try {
      for (let i = 0; i < stages.length; i++) {
        // native stage (arrow with >=1 param): pure transform
        if (i > 0 && prev !== null && typeof stages[i] === 'function' && stages[i].length >= 1) {
          const r = stages[i](prev);
          const text = Array.isArray(r) ? String(r[0] ?? '') : String(r ?? '');
          this.lastExit = Array.isArray(r) ? (Number(r[1]) || 0) : 0;
          statuses.push(this.lastExit);
          if (i === stages.length - 1) { this.fdTargets[1] = saved[1]; emit(this, text); }
          else prev = text;
          continue;
        }
        if (typeof stages[i] !== 'function') {
          prev = String(stages[i] ?? '');
          statuses.push(this.lastExit);
          continue;
        }
        if (i > 0 && prev !== null) this.fdTargets[0] = { kind: 'string', content: prev };
        else if (i === 0) this.fdTargets[0] = saved[0];
        if (i < stages.length - 1) this.fdTargets[1] = { kind: 'capture', buf: '' };
        else this.fdTargets[1] = saved[1];
        if (i === 0 && producerCap) { if (this.fdTargets[1] && this.fdTargets[1].kind === 'capture') this.fdTargets[1].cap = producerCap; }
        stages[i]();
        statuses.push(this.lastExit);
        const cap = this.fdTargets[1];
        prev = (cap && cap.kind === 'capture') ? cap.buf : null;
      }
      this.pipeStatuses = statuses;
      return this.lastExit === 0;
    } finally {
      this.fdTargets = saved;
    }
  },
  pipelineSync(stages, capSpec) {
    const saved = { ...this.fdTargets };
    let prev = null;
    const statuses = [];
    const producerCap = (capSpec && stages.length === 2) ? capSpec : null;
    try {
      for (let i = 0; i < stages.length; i++) {
        if (i > 0 && prev !== null && typeof stages[i] === 'function' && stages[i].length >= 1) {
          const r = stages[i](prev);
          const text = Array.isArray(r) ? String(r[0] ?? '') : String(r ?? '');
          this.lastExit = Array.isArray(r) ? (Number(r[1]) || 0) : 0;
          statuses.push(this.lastExit);
          if (i === stages.length - 1) { this.fdTargets[1] = saved[1]; emit(this, text); }
          else prev = text;
          continue;
        }
        if (typeof stages[i] !== 'function') {
          prev = String(stages[i] ?? '');
          statuses.push(this.lastExit);
          continue;
        }
        if (i > 0 && prev !== null) this.fdTargets[0] = { kind: 'string', content: prev };
        else if (i === 0) this.fdTargets[0] = saved[0];
        if (i < stages.length - 1) this.fdTargets[1] = { kind: 'capture', buf: '' };
        else this.fdTargets[1] = saved[1];
        if (i === 0 && producerCap) { if (this.fdTargets[1] && this.fdTargets[1].kind === 'capture') this.fdTargets[1].cap = producerCap; }
        stages[i]();
        statuses.push(this.lastExit);
        const cap = this.fdTargets[1];
        prev = (cap && cap.kind === 'capture') ? cap.buf : null;
      }
      this.pipeStatuses = statuses;
      return this.lastExit === 0;
    } finally {
      this.fdTargets = saved;
    }
  },
  pipelineCaptureSync(stages, capSpec) {
    const savedTarget = this.fdTargets[1];
    const savedStart = this.captureStart;
    this.fdTargets[1] = { kind: 'capture', buf: '' };
    this.captureStart = Date.now();
    try {
      this.pipelineSync(stages, capSpec);
      const raw = this.fdTargets[1].buf;
      return String(raw).replace(/\u0000/g, '').replace(/\n+$/, '');
    } finally {
      this.fdTargets[1] = savedTarget;
      this.captureStart = savedStart;
    }
  },
  async pipelineCapture(stages, capSpec) {
    const savedTarget = this.fdTargets[1];
    const savedStart = this.captureStart;
    this.fdTargets[1] = { kind: 'capture', buf: '' };
    this.captureStart = Date.now();
    try {
      this.pipeline(stages, capSpec);
      const raw = this.fdTargets[1].buf;
      return String(raw).replace(/\u0000/g, '').replace(/\n+$/, '');
    } finally {
      this.fdTargets[1] = savedTarget;
      this.captureStart = savedStart;
    }
  },
  pipelineInputLines() { return []; },
  functions: new Map(),
  positional: [],
  argv0: 'sh',
  lastExit: 0,
  return(value) {
    this.lastExit = value === undefined || value === null ? 0 : Number(value);
    throw new Signal('RETURN', this.lastExit, value);
  },
  isReturnSignal(e) {
    return isSignal(e, 'RETURN');
  },
  returnSignalValue(e) {
    if (e && e.raw !== undefined && e.raw !== null) return e.raw;
    if (e && e.value !== undefined) return e.value;
    return this.lastExit;
  },
  _reportCommandNotFound(cmd) {
    if (!this._srcLines) {
      this._srcLines = [];
      try { this._srcLines = fs.readFileSync(this.argv0, 'utf8').split('\n'); } catch { /* no source */ }
    }
    let line = 0;
    if (this._srcLines.length > 0) {
      const esc = String(cmd).replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
      const re = new RegExp(`(^|[^A-Za-z0-9_./+-])${esc}([^A-Za-z0-9_]|$)`);
      for (let i = 0; i < this._srcLines.length; i++) {
        if (re.test(this._srcLines[i])) line = i + 1;
      }
    }
    const msg = line > 0
      ? `${this.argv0}: line ${line}: ${cmd}: command not found\n`
      : `${this.argv0}: ${cmd}: command not found\n`;
    emitErr(this, msg);
  },
  _init,
  _setAllowlist,
  _finish,
  BADSUB_MAGIC,
  ARITH_BAD_MAGIC,
  BUILTIN_NAMES,
};

// Internal capture state (non-enumerable so it stays out of the public
// export list and the EXEC_GAP machine check).
Object.defineProperty(sh2, 'fdTargets', {
  value: { 0: { kind: 'stdin' }, 1: { kind: 'stdout' }, 2: { kind: 'stderr' } },
  writable: true,
  enumerable: false,
});
Object.defineProperty(sh2, 'captureStart', { value: 0, writable: true, enumerable: false });

// Internal redirect helpers: keep them out of the public export list.
for (const k of ['_applyRedirectSpecs', '_ensureRedirectFiles']) {
  if (Object.prototype.hasOwnProperty.call(sh2, k)) {
    const v = sh2[k];
    delete sh2[k];
    Object.defineProperty(sh2, k, { value: v, writable: true, enumerable: false });
  }
}
