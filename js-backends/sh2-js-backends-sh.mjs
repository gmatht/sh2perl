// sh2-js-backends-sh.mjs — JS transposition of sh backend helpers.
// Ported from sh2perl/backends/js/src/sh_backend.rs.

export function arrBase(name) {
  return name.startsWith('!') ? name.slice(1) : name;
}

export function arrExpandCall(name) {
  return `_arr_expand ${name}`;
}

export function arrKeysCall(name) {
  return `_arr_keys ${name}`;
}

export function sedEscapePattern(p) {
  return String(p).replace(/[\\^$.*[\]]/g, (c) => '\\' + c);
}

export function ereSafe(p) {
  // basic check: pattern contains only ERE-safe chars
  return !/[\\]/.test(p);
}

export function gnuOnlyFlag(cmd, flag) {
  return false;
}

export function readlinkFlag(s) {
  return s === '-f' || s === '-e' || s === '-m';
}

export function cmpFlag(s) {
  return s === '-eq' || s === '-ne' || s === '-lt' || s === '-le' || s === '-gt' || s === '-ge';
}

export const shRuntime = {
  arrBase, arrExpandCall, arrKeysCall, sedEscapePattern,
  ereSafe, gnuOnlyFlag, readlinkFlag, cmpFlag,
};

if (import.meta.url === `file://${process.argv[1]}`) {
  console.log('sh runtime helpers:', Object.keys(shRuntime).length);
}
