// Standalone probe for the first exec call site on the JS backend namespace:
// await sh2.exec('/bin/echo', ['ok']).
import { sh2 } from './sh2-namespace.mjs';

const got = await sh2.exec('/bin/echo', ['ok']);
process.stdout.write('(a) sh2.exec("/bin/echo", ["ok"]) =' + String(got) + '\n');
