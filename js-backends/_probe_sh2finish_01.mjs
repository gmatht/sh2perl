// Standalone probe for the remaining sh2.* call site on the JS backend
// namespace: await sh2._finish().
import { sh2 } from './sh2-namespace.mjs';

const got = await sh2._finish();
process.stdout.write('(f) await sh2._finish() =' + String(got) + '\n');
