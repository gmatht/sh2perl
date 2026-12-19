// Standalone probe for the next single sh2.* call site on the JS backend
// namespace: sh2._setAllowlist(["echo"]).
import { sh2 } from './sh2-namespace.mjs';

const got = sh2._setAllowlist(['echo']);
process.stdout.write('(e) sh2._setAllowlist(["echo"]) =' + String(got) + '\n');
