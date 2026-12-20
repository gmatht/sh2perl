// Minimal transpiled-style program that exercises the sh2.* surface the JS
// backends expose, using the same import shape the emitter generates.
//
// The real emitter generates:
//   import { sh2 } from '<nsPath>';
// and calls sh2.param("slice", ...), sh2.getVar(...), sh2.join(...).
//
// For the JS backends smoking, we import { sh2 } from './sh2-namespace.mjs'
// so the same paths are exercised.
import { sh2 } from './sh2-namespace.mjs';

const results = [];

// (a) slice/`!` — sh2.param("slice", "!ref", "0", "2")
results.push({ label: '(a) slice/`!`', got: sh2.param("slice", "!ref", "0", "2") });

// (b) ${!ref} — sh2.getVar("ref")
results.push({ label: '(b) ${!ref}', got: sh2.getVar("ref") });

// (c) ${!a[@]} — sh2.param("slice", "!a")
results.push({ label: '(c) ${!a[@]}', got: sh2.param("slice", "!a") });

// (d) ${!p*}/${!p@} — sh2.param("slice", "!p*") / sh2.param("slice", "!p@")
results.push({ label: '(d) ${!p*}', got: sh2.param("slice", "!p*") });
results.push({ label: '(d) ${!p@}', got: sh2.param("slice", "!p@") });

// Emit one line per form.
// For (a), join() on the BADSUB_MAGIC wrapper exits 1, so we emit the marker
// through a safe path instead: only toString() is used for (a).
for (const r of results) {
  if (r.label.startsWith('(a)')) {
    // BADSUB_MAGIC wrapper: toString() returns the marker, join() exits 1.
    const marker = r.got && typeof r.got.toString === 'function' ? r.got.toString() : String(r.got);
    process.stdout.write(r.label + "=MARKER=" + marker + "\n");
  } else {
    const s = sh2.join(r.got);
    process.stdout.write(r.label + "=" + s + "\n");
  }
}
