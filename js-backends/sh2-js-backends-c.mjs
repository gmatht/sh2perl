// sh2-js-backends-c.mjs — JS transposition of the C backend runtime helpers.
//
// Ported from sh2perl/backends/js/src/c_backend.rs:
//   STAT_HELPERS table (~line 14943) + _sh_mkdir_p + _sh_pow.
// Uses Node fs. No shared core edits.

import fs from 'node:fs';

function statSyncOrNull(p) {
  try { return fs.statSync(p); } catch (e) { return null; }
}

function lstatSyncOrNull(p) {
  try { return fs.lstatSync(p); } catch (e) { return null; }
}

export function shMtime(p) {
  const st = statSyncOrNull(p);
  return st ? Math.trunc(st.mtimeMs / 1000) : -1;
}

export function shIsF(p) { const st = statSyncOrNull(p); return !!st && st.isFile(); }
export function shIsD(p) { const st = statSyncOrNull(p); return !!st && st.isDirectory(); }
export function shIsE(p) { return statSyncOrNull(p) !== null; }
export function shIsS(p) { const st = statSyncOrNull(p); return !!st && st.size > 0; }
export function shIsL(p) { const st = lstatSyncOrNull(p); return !!st && st.isSymbolicLink(); }
export function shIsH(p) { return shIsL(p); }
export function shIsSsocket(p) { const st = statSyncOrNull(p); return !!st && st.isSocket(); }
export function shIsP(p) { const st = statSyncOrNull(p); return !!st && st.isFIFO(); }
export function shIsB(p) { const st = statSyncOrNull(p); return !!st && st.isBlockDevice(); }
export function shIsC(p) { const st = statSyncOrNull(p); return !!st && st.isCharacterDevice(); }
export function shIsG(p) { const st = statSyncOrNull(p); return !!st && !!(st.mode & 0o2000); }
export function shIsK(p) { const st = statSyncOrNull(p); return !!st && !!(st.mode & 0o1000); }
export function shIsU(p) { const st = statSyncOrNull(p); return !!st && !!(st.mode & 0o4000); }
export function shIsT(p) { return false; } // isatty not meaningful in node fs context
export function shIsGowner(p) { const st = statSyncOrNull(p); return !!st && st.gid === process.getgid(); }
export function shIsOowner(p) { const st = statSyncOrNull(p); return !!st && st.uid === process.getuid(); }
export function shIsN(p) { const st = statSyncOrNull(p); return !!st && st.mtimeMs > Date.now(); }
export function shIsR(p) { try { fs.accessSync(p, fs.constants.R_OK); return true; } catch (e) { return false; } }
export function shIsW(p) { try { fs.accessSync(p, fs.constants.W_OK); return true; } catch (e) { return false; } }
export function shIsX(p) { try { fs.accessSync(p, fs.constants.X_OK); return true; } catch (e) { return false; } }

export function shMkdirP(p) {
  try { fs.mkdirSync(p, { recursive: true, mode: 0o777 }); return 0; } catch (e) { return 1; }
}

export function shPow(b, e) {
  if (e < 0) return 0;
  let r = 1n, ub = BigInt(b);
  let ee = BigInt(e);
  while (ee-- > 0n) r *= ub;
  // reinterpret as signed 64-bit
  const MASK = (1n << 64n) - 1n;
  let v = r & MASK;
  if (v >= (1n << 63n)) v -= (1n << 64n);
  return Number(v);
}

export const cRuntime = {
  mtime: shMtime,
  isF: shIsF, isD: shIsD, isE: shIsE, isS: shIsS, isL: shIsL, isH: shIsH,
  isSsocket: shIsSsocket, isP: shIsP, isB: shIsB, isC: shIsC, isG: shIsG,
  isK: shIsK, isU: shIsU, isT: shIsT, isGowner: shIsGowner, isOowner: shIsOowner,
  isN: shIsN, isR: shIsR, isW: shIsW, isX: shIsX, mkdirP: shMkdirP, pow: shPow,
};

if (import.meta.url === `file://${process.argv[1]}`) {
  console.log('c runtime helpers:', Object.keys(cRuntime).length);
}
