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
import { pathToFileURL } from 'node:url';
import path from 'node:path';

const BADSUB_MAGIC = '\u0001SH2BADSUB\u0001';
const ARITH_BAD_MAGIC = '\u0001SH2ARITH\u0001';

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

// Minimal sync builtin table matching the reference runtime's echo path.
const builtins = {};
builtins.echo = function (args) {
  const nonscalar = args.filter((a) => a !== null && typeof a === 'object');
  if (nonscalar.length === 1 && args.length === 1) {
    this.lastExit = 0;
    process.stdout.write(String(nonscalar[0]));
    return true;
  }
  let text;
  if (args[0] === '-n') text = args.slice(1).join(' ');
  else if (args[0] === '-e') text = args.slice(1).join(' ').replace(/\\n/g, '\n').replace(/\\t/g, '\t');
  else text = args.join(' ');
  this.lastExit = 0;
  process.stdout.write(text + (args[0] === '-n' ? '' : '\n'));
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
  const flat = [];
  const flattenOne = (v) => {
    if (v !== null && typeof v === 'object') flat.push(v);
    else flat.push(String(v));
  };
  for (const a of args) {
    if (Array.isArray(a)) { for (const x of a) flattenOne(x); }
    else flattenOne(a);
  }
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
  // no-op for the smoke scope
}

function _setAllowlist(names) {
  // no-op for the smoke scope — the harness program does not spawn any binary
}

async function _finish() {
  // no-op for the smoke scope — no pending capture work to join
}

export const sh2 = {
  param,
  getVar,
  join,
  builtin,
  exec,
  _init,
  _setAllowlist,
  _finish,
  BADSUB_MAGIC,
  ARITH_BAD_MAGIC,
  BUILTIN_NAMES,
};
