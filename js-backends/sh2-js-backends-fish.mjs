// sh2-js-backends-fish.mjs — JS transposition of the fish backend's
// array runtime helper table (sh2perl/backends/fish/src/fish_backend.rs,
// ARR_HELPERS). Mirrors sh2-js-backends-slice.mjs / sh2-js-backends-python.mjs
// style: one module, plain JS, no shared core edits.
//
// Scope: transposes the sh2.* / fish runtime helpers the fish backend emits
// (indexed + assoc array helpers) into their JS equivalents, so a JS host
// can reproduce the fish backend's runtime behavior.

const __fish_arrays = Object.create(null);   // name -> string[]
const __fish_scalars = Object.create(null);  // flat name -> string

export function fishSetArray(name, elements) {
  const arr = Array.isArray(elements) ? [...elements] : [];
  __fish_arrays[String(name)] = arr;
  // mirror the fish flat-var convention: name_i for each element
  for (let i = 0; i < arr.length; i++) {
    __fish_scalars[String(name) + '_' + i] = String(arr[i] == null ? '' : arr[i]);
  }
  __fish_scalars[String(name) + '_len'] = String(arr.length);
}

export function fishSetVar(name, value) {
  __fish_scalars[String(name)] = value == null ? '' : String(value);
}

export function fishGetVar(name) {
  const v = __fish_scalars[String(name)];
  return v == null ? '' : String(v);
}

// `${arr[@]}` in a word-split position — one element per line (JS: array).
export function fishArrExpand(name) {
  const arr = __fish_arrays[String(name)];
  return Array.isArray(arr) ? arr.map(v => String(v == null ? '' : v)) : [];
}

// `${arr[@]}` / `${arr[*]}` where bash joins with a space.
export function fishArrExpandJoin(name) {
  const out = fishArrExpand(name);
  if (out.length === 0) return '\n';
  return out.join(' ');
}

// element INDICES — a plain list, one per line (JS: array of index strings).
export function fishArrKeys(name) {
  const arr = __fish_arrays[String(name)];
  if (!Array.isArray(arr)) return [];
  const out = [];
  for (let i = 0; i < arr.length; i++) out.push(String(i));
  return out;
}

// `${base[$key]}` — indirect assoc element read.
export function fishGetEl(base, key) {
  const nk = String(base) + String(key == null ? '' : key);
  if (Object.prototype.hasOwnProperty.call(__fish_scalars, nk)) {
    return String(__fish_scalars[nk]);
  }
  return '';
}

// elements off..off+len-1, space-joined.
export function fishArrSlice(name, off, len) {
  const arr = __fish_arrays[String(name)];
  if (!Array.isArray(arr)) return '\n';
  const n = arr.length;
  let start = parseInt(String(off == null ? 0 : off), 10);
  if (!Number.isFinite(start)) start = 0;
  let l;
  if (len === undefined || len === null || len === '') {
    l = n - start;
  } else {
    l = parseInt(String(len), 10);
    if (!Number.isFinite(l)) l = 0;
  }
  const out = [];
  let i = start;
  const lim = start + l;
  while (i < lim && i < n) {
    if (i >= 0) out.push(String(arr[i] == null ? '' : arr[i]));
    i += 1;
  }
  if (out.length === 0) return '\n';
  return out.join(' ');
}

export const fishRuntime = {
  setArray: fishSetArray,
  setVar: fishSetVar,
  getVar: fishGetVar,
  arrExpand: fishArrExpand,
  arrExpandJoin: fishArrExpandJoin,
  arrKeys: fishArrKeys,
  getEl: fishGetEl,
  arrSlice: fishArrSlice,
};
