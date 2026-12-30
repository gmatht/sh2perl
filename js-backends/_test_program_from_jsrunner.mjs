// _test_program_from_jsrunner.mjs
// First concrete target for the "transple backends into js" mission.
// One file, one surface item, one known output shape.
//
// Imports the same sh2 namespace shape the emitter generates, then exercises
// one call site end to end: sh2.param("slice", "!ref", "0", "2").
//
// Expected shape:
//   - stdout: one line with a marker produced through a safe toString path,
//     because the bad-slice refusal wrapper's .join() exits 1.
//   - stderr: the refusal message the runtime/JS-backend mirrors emit.
import { sh2 } from './sh2-namespace.mjs';

const got = sh2.param("slice", "!ref", "0", "2");

// Safe output path only: toString() on the refusal wrapper returns the marker
// without exiting, so this file can be read as the first end-to-end artifact.
const marker =
  got && typeof got.toString === 'function' ? got.toString() : String(got);

process.stdout.write(`(a) slice/\`!\` =MARKER= ${marker}\n`);
