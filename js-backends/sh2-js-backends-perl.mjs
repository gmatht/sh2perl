// sh2-js-backends-perl.mjs — JS transposition of the Perl backend's
// `perl_str` helper (the one funnel every literal Str passes into a Perl
// double-quoted context).
//
// Transposition scope (minimal and local):
//  - only the escaping rules for a Perl double-quoted string literal;
//  - surrounds the result in double quotes, exactly as the Rust helper;
//  - control characters below U+0020 become \x{hex}.
//
// This mirrors the reference implementation in:
//   sh2perl/backends/perl/src/perl_backend.rs
//   Render::perl_str (around the `fn perl_str` definition).

/**
 * Escape a raw string into a Perl double-quoted string literal.
 *
 * Returns the literal including the surrounding double quotes, matching
 * the Rust `perl_str` helper byte-for-byte for the modelled cases.
 */
function perlStr(s) {
  let out = '"';
  for (const c of String(s)) {
    const code = c.codePointAt(0);
    if (c === '"') out += '\\"';
    else if (c === '\\') out += '\\\\';
    else if (c === '$') out += '\\$';
    else if (c === '@') out += '\\@';
    else if (c === '\n') out += '\\n';
    else if (c === '\t') out += '\\t';
    else if (c === '\r') out += '\\r';
    else if (code < 32) out += `\\x{${code.toString(16)}}`;
    else out += c;
  }
  out += '"';
  return out;
}

// exports for the harness
export { perlStr };
export default { perlStr };
