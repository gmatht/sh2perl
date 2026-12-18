import { sh2 } from '/home/john/src/sh2loop/sh2perl/js-backends/sh2-namespace.mjs';

const NAME = '!prefix*[@]';
const A = '0';
const B = '3';

const result = sh2.param('slice', NAME, A, B, '');

const out = [];
out.push(NAME + '=' + (typeof result === 'object' && result !== null
  ? (typeof result.toString === 'function' ? result.toString() : 'NON_STRING_OBJ')
  : String(result)));

if (typeof result === 'object' && result !== null && typeof result.join === 'function' && result.join.length === 0) {
  try {
    result.join();
    out.push(NAME + '=JOIN_DID_NOT_EXIT');
  } catch (e) {
    out.push(NAME + '=JOIN_THREW=' + e.message);
  }
} else {
  out.push(NAME + '=NO_JOIN_WRAPPER');
}

process.stdout.write(out.join('\\n') + '\\n');
