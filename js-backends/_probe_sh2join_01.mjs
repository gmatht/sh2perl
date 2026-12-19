// Standalone probe for the next single sh2.* call site on the JS backend
// namespace: sh2.join(["a", "b"]).
import { sh2 } from './sh2-namespace.mjs';

const got = sh2.join(['a', 'b']);
process.stdout.write('(c) sh2.join(["a", "b"]) =' + got + '\n');
