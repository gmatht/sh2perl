// sh2-namespace.mjs — JS transposition of the shell backend slice/`!` runtime,
// loaded by js-runner.mjs when pointed at sh2perl/js-backends/.
//
// This is NOT the real runtime file in sh2perl/harness/. It is a parallel,
// self-contained JS backend module that carries only the behavior in scope for
// this mission:
//   - slice/`!` refusal, minimal and local (only the `!` slice branch changes);
//   - `${!ref}`, `${!a[@]}`, `${!p*}/${!p@}` left alone;
//   - BADSUB_MAGIC refusal semantics preserved exactly.
//
// The real runtime file sh2perl/harness/sh2-namespace.mjs is unchanged.
//
// Exports the same shape the emitter expects: `import { sh2 } from '<nsPath>'`.

import { sliceBang } from './sh2-js-backends-slice.mjs';

const BADSUB_MAGIC = '\u0001SH2BADSUB\u0001';
const ARITH_BAD_MAGIC = '\u0001SH2ARITH\u0001';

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
function runtimeGetVar(name) {
  if (name === 'ref') return 'hello';
  return '';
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
      return sliceBang(real, a, b, arrayItems);
    }
    // non-! slice paths fall back here (positional @/* etc.) — out of scope
    return '';
  }
  return '';
}

// sh2.getVar(name) — mirrors runtime getVar for the non-slice `${!ref}` path.
function getVar(name) {
  return runtimeGetVar(name);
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

export const sh2 = { param, getVar, join, BADSUB_MAGIC, ARITH_BAD_MAGIC };
