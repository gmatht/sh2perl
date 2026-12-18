// Minimal emitted-style program for the simplest bad sliced `!` shape from
// sh2perl/examples/063_04_complex_parameter_expansion.sh line 6:
//   echo "${!prefix*[@]:0:3}"
//
// This is an emitted-program refusal test, not a JS backend exec smoke test.
//
// The real emitter generates:
//   import { sh2 } from '<nsPath>';
// and calls sh2.param("slice", ...), sh2.getVar(...), sh2.join(...).
//
// For the JS backends smoking, we import { sh2 } from './sh2-namespace.mjs'
// so the same paths are exercised.
import { sh2 } from '/home/john/src/sh2loop/sh2perl/harness/sh2-namespace.mjs';

// The bad shape is a sliced name-listing/indirect expansion with a nonzero
// offset/length. It should be refused, not expanded to a value, key, or index.
const marker = sh2.param("slice", "!prefix*[@]", "0", "3");

// Write the refusal marker through a path that does not itself exit.
// BADSUB_MAGIC wrapper.toString() returns the marker string; BADSUB_MAGIC
// wrapper.join() exits 1, so only toString() is used here.
const out = marker && typeof marker.toString === "function" ? marker.toString() : String(marker);
process.stdout.write("RESULT=" + out + "\n");
