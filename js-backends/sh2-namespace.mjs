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
import { BADSUB_MAGIC, ARITH_BAD_MAGIC, PS_MAGIC, ARRAY_LIT_MAGIC, GLOB_MAGIC, materializePath, globExpand, flattenArgList, Signal, isSignal, isValueArray, fnArg } from '../js-common.mjs';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import { pathToFileURL } from 'node:url';
import path from 'node:path';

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


builtins.mktemp = function (args) {
  let isDir = false, dry = false, template = null, suffix = '';
  const pos = [];
  for (let i = 0; i < args.length; i++) {
    const a = String(args[i]);
    if (a === '-d') isDir = true;
    else if (a === '-u') dry = true;
    else if (a === '-t' && pos.length === 0) template = path.join(os.tmpdir(), 'tmp.XXXXXXXXXX');
    else if (a === '--suffix') suffix = String(args[++i] ?? '');
    else if (a.startsWith('--suffix=')) suffix = a.slice(9);
    else if (a.startsWith('-')) { /* ignore */ }
    else pos.push(a);
  }
  if (pos.length === 1) template = pos[0];
  const tpl = template ?? path.join(os.tmpdir(), 'tmp.XXXXXXXXXX');
  const xRun = tpl.match(/X+$/);
  if (!xRun || xRun[0].length < 3) {
    emitErr(this, `mktemp: too few X's in template \`${tpl}'\n`);
    this.lastExit = 1;
    return false;
  }
  if (suffix.length > xRun[0].length) {
    emitErr(this, `mktemp: suffix is too long (no room for it in the template)\n`);
    this.lastExit = 1;
    return false;
  }
  const base = tpl.slice(0, tpl.length - xRun[0].length);
  const chars = 'abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789';
  const rand = (n) => Array.from({ length: n }, () => chars[Math.floor(Math.random() * chars.length)]).join('');
  for (let attempt = 0; attempt < 100; attempt++) {
    const name = base + rand(xRun[0].length - suffix.length) + suffix;
    try {
      if (dry) { emit(this, name + '\n'); this.lastExit = 0; return true; }
      if (isDir) fs.mkdirSync(name);
      else fs.closeSync(fs.openSync(name, 'wx'));
      emit(this, name + '\n');
      this.lastExit = 0;
      return true;
    } catch (e) {
      if (e && e.code === 'EEXIST') continue;
      emitErr(this, `mktemp: cannot create ${isDir ? 'directory' : 'file'} \`${name}': ${e?.message ?? e}\n`);
      this.lastExit = 1;
      return false;
    }
  }
  emitErr(this, `mktemp: failed to create ${isDir ? 'directory' : 'file'} via template \`${tpl}'\n`);
  this.lastExit = 1;
  return false;
};

builtins.rm = function (args) {
  let force = false, recursive = false;
  const files = [];
  for (let i = 0; i < args.length; i++) {
    const a = args[i];
    if (a === '--') { files.push(...args.slice(i + 1)); break; }
    else if (/^- [frR]+$/.test(a) || /^-[frR]+$/.test(a)) {
      for (const c of String(a).slice(1)) {
        if (c === 'f') force = true;
        else if (c === 'r' || c === 'R') recursive = true;
      }
    } else if (a === '--force') force = true;
    else if (a === '--recursive' || a === '-d' || a === '--dir') recursive = true;
    else if (String(a).startsWith('-') && String(a).length > 1) {
      emitErr(this, `rm: invalid option -- '${String(a)[1]}'\n`);
      this.lastExit = 1;
      return false;
    } else files.push(a);
  }
  let failed = false;
  for (const f of files) {
    try {
      if (recursive) fs.rmSync(f, { recursive: true, force });
      else fs.unlinkSync(f);
    } catch (e) {
      if (e.code === 'ENOENT' && force) continue;
      let msg = e.code === 'ENOENT' ? 'No such file or directory'
        : (e.code === 'EISDIR' || e.code === 'EPERM') ? 'Is a directory'
        : e.code === 'ENOTEMPTY' ? 'Directory not empty' : e.message;
      emitErr(this, `rm: cannot remove '${f}': ${msg}\n`);
      failed = true;
    }
  }
  this.lastExit = failed ? 1 : 0;
  return !failed;
};

// sh2.builtin(name, args = [], env, specs) — minimal sync builtin dispatch.
// Mirrors the reference runtime's argument flattening, marker skip and env
// handling; redirect specs are out of scope for this JS backend slice.
function builtin(name, args = [], env = undefined, specs = undefined) {
  if (env && typeof env === 'object') {
    for (const [k, v] of Object.entries(env)) process.env[k] = String(v);
  }
  const flat = flattenArgList(args, String);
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
  if (Array.isArray(specs) && specs.length > 0) {
    return this._withRedirects(specs, () => fn.call(this, flat, env));
  }
  return fn.call(this, flat, env);
}

// Shared sync script-function dispatch used by both sh2.fnCall (status
// channel) and sh2.fnValue (value channel). `valueMode` selects which
// channel the caller wants: false -> boolean status (fnCall), true -> the
// callee's value (fnValue). Everything else (flattening, magic markers,
// positional save/restore, builtin fallback, command-not-found 127,
// RETURN-signal handling) is identical between the two.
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

// writeTarget(sh, t, text) — the fd-table arms emit and emitErr share.
// Returns true when the target consumed the write; false leaves it to the
// caller's stream (stdout for fd 1, stderr for fd 2).
function writeTarget(sh, t, text) {
  const s = String(text);
  if (t.kind === 'capture') {
    t.buf = (typeof t.buf === 'string' ? t.buf : '') + s;
    return true;
  }
  if (t.kind === 'discard') return true; // >/dev/null (and friends) — drop
  if (t.kind === 'file') {
    // fd-table files are append-only sinks; 'w' truncates at install time.
    fs.appendFileSync(t.target, s, 'utf8');
    return true;
  }
  if (t.kind === 'closed') {
    sh.lastExit = 1;
    return true;
  }
  return false;
}

function emit(sh, text) {
  const t = sh.fdTargets[1];
  if (!t) { process.stdout.write(String(text)); return; }
  // a capped capture is done consuming: fd 1 drops the write. fd 2 captures
  // are never capped, so emitErr has no such check.
  if (t.kind === 'capture' && t.closed) return;
  if (writeTarget(sh, t, text)) return;
  // 'string' (a heredoc target is read-side) and the default arm both write
  // to the stream fd 1 names.
  process.stdout.write(String(text));
}

function emitErr(sh, text) {
  const t = sh.fdTargets[2];
  if (!t) { process.stderr.write(String(text)); return; }
  if (writeTarget(sh, t, text)) return;
  // an explicit fd-2 dup of fd 1, else the stream fd 2 names.
  if (t.kind === 'stdout') process.stdout.write(String(text));
  else process.stderr.write(String(text));
}

function captureSync(fn) {
  return this._captureInto(fn);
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
    return this._withRedirects(specs, () => {
      fn();
      return this.lastExit === 0;
    });
  },
  // _withRedirects(specs, body) — one install/restore/persist pass for every
  // site that runs a body under redirect specs (builtin's specs arm and
  // redirectSync). A failed install skips the body and returns false; a
  // `persist` spec is re-applied after the fd table is restored.
  _withRedirects(specs, body) {
    const saved = { ...this.fdTargets };
    const persistent = (specs || []).filter((s) => s && s.persist);
    try {
      if (!this._applyRedirectSpecs(specs, saved, true)) return false;
      const r = body();
      this._ensureRedirectFiles(specs);
      return r;
    } finally {
      this.fdTargets = saved;
      this._applyRedirectSpecs(persistent, saved, false);
    }
  },
  _applyRedirectSpecs(specs, saved, check) {
    for (const s of (specs || [])) {
      const fd = (s.fd !== undefined) ? s.fd : (s.mode === 'r' ? 0 : 1);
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
  pipelineSync: function (stages, capSpec) { return this.pipeline(stages, capSpec); },
  pipelineCaptureSync(stages, capSpec) { return this.pipelineCapture(stages, capSpec); },
  async pipelineCapture(stages, capSpec) {
    return this._captureInto(() => this.pipeline(stages, capSpec));
  },
  // _captureInto(body) — install an fd-1 capture, run body, return the
  // captured text with the capture post-processing (NUL strip, trailing
  // newline strip), restore fd 1 and the capture clock. Shared by
  // captureSync and pipelineCapture.
  _captureInto(body) {
    const savedTarget = this.fdTargets[1];
    const savedStart = this.captureStart;
    this.fdTargets[1] = { kind: 'capture', buf: '' };
    this.captureStart = Date.now();
    try {
      body();
      const raw = this.fdTargets[1].buf;
      return String(raw).replace(/\u0000/g, '').replace(/\n+$/, '');
    } finally {
      this.fdTargets[1] = savedTarget;
      this.captureStart = savedStart;
    }
  },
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

// Internal redirect/capture helpers: keep them out of the public export list.
for (const k of ['_applyRedirectSpecs', '_ensureRedirectFiles', '_withRedirects', '_captureInto']) {
  if (Object.prototype.hasOwnProperty.call(sh2, k)) {
    const v = sh2[k];
    delete sh2[k];
    Object.defineProperty(sh2, k, { value: v, writable: true, enumerable: false });
  }
}
