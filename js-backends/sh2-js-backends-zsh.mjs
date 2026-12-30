// sh2-js-backends-zsh.mjs — JS transposition of zsh backend helpers.
// Ported from sh2perl/backends/js/src/zsh_backend.rs.

const GLOB_MAGIC = '\u0001GLOB\u0001';
const PS_MAGIC = '\u0001PS\u0001';

export function strWord(s) {
  if (s.startsWith(GLOB_MAGIC)) return s.slice(GLOB_MAGIC.length);
  if (s.startsWith(PS_MAGIC)) return s.slice(PS_MAGIC.length);
  if (s === '') return "''";
  if (s.includes('`')) return s;
  const meta = "$'\"\\;&|()<> \t\n=".split('');
  if (meta.some((c) => s.includes(c)) || s.startsWith('#')) {
    let q = "'";
    for (const c of s) {
      if (c === "'") q += "'\\''";
      else q += c;
    }
    q += "'";
    return q;
  }
  if (/[?*\[]/.test(s)) return `'${s}'`;
  return s;
}

export function escapeQuotesInWord(s) {
  return String(s).replace(/"/g, '\\"');
}

export function arrBase(name) {
  return name.startsWith('!') ? name.slice(1) : name;
}

export function arrExpandCall(name) {
  return `${arrBase(name)}[@]`;
}

export function arrKeysCall(name) {
  return `${arrBase(name)}[(k)@]`;
}

export function padNum(n, width) {
  return String(n).padStart(width, '0');
}

export const zshRuntime = { strWord, escapeQuotesInWord, arrBase, arrExpandCall, arrKeysCall, padNum };

if (import.meta.url === `file://${process.argv[1]}`) {
  console.log('zsh runtime helpers:', Object.keys(zshRuntime).length);
}
