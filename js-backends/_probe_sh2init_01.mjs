// Standalone probe for the next single sh2.* call site on the JS backend
// namespace: sh2._init("probe", []).
import { sh2 } from './sh2-namespace.mjs';

const got = sh2._init('probe', []);
process.stdout.write('(d) sh2._init("probe", []) =' + String(got) + '\n');
