// Bad-slice end-to-end check for the JS backend namespace:
// compute the refusal wrapper, then pass it to sh2.exec with no args.
// The refusal stderr must appear and exec must return false without throwing.
import { sh2 } from './sh2-namespace.mjs';

const marker = sh2.param('slice', '!ref', '0', '2');
const got = await sh2.exec(marker);
process.stdout.write('badslice sh2.exec(marker) =' + String(got) + '\n');
