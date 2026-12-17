// sh2-js-backends-slice.mjs — JS transposition of the shell backend slice/`!`
// behavior that lives in sh2perl/harness/sh2-namespace.mjs, case 'slice'.
//
// Transposition scope (minimal and local):
//  - only the `!` slice branch changes behavior vs the bash source;
//  - `${!ref}`, `${!a[@]}`, and `${!p*}/${!p@}` are left alone (same path as
//    the runtime: they fall through to arrayItems after the non-slice check);
//  - BADSUB_MAGIC refusal semantics are preserved exactly as the runtime does
//    (stderr message + exit-1 via the .join() wrapper + BADSUB_MAGIC toString).
//
// This mirrors the reference implementation in:
//   sh2perl/harness/sh2-namespace.mjs
//   case 'slice', name.startsWith('!') branch (around lines 5188–5210 there).

const BADSUB_MAGIC = '\u0001SH2BADSUB\u0001';

/**
 * Return the bash-accurate refusal for a sliced `!` form.
 *
 * For `${!ref:0:2}` (and the related `*`/`@` slice forms) bash prints the
 * message to stderr, SKIPS the whole command with exit status 1, and
 * continues the script. The returned wrapper reproduces that:
 *   - .join() exits the process with code 1 (template-literal interpolation
 *     path);
 *   - .toString() returns BADSUB_MAGIC (exec/builtin arg path, so the
 *     arg-flattener can skip the command).
 */
function badsubRefusal(displayName, msg) {
  process.stderr.write(`bash: ${displayName}: ${msg}\n`);
  return {
    join() { process.exit(1); },
    toString() { return BADSUB_MAGIC; },
  };
}

/**
 * Bash form classification for the sliced `!` branch.
 *
 * This is the same classification the runtime uses after stripping the
 * trailing `[@]`/`[*]` subscript:
 *   - standalone @  → invalid indirect expansion, message = varname (no !,
 *                     no trailing subscript/@)
 *   - *             → bad substitution, message = full expansion (with !)
 *   - neither       → invalid indirect expansion, message = varname (no !,
 *                     keep subscript)
 */
function classify(sliceReal, sliceDisplayNameFull) {
  const stripped = sliceReal.replace(/\[@|\[\*\]\)$/, '');
  const atIdx = stripped.indexOf('@');
  const isNameListing = stripped.includes('*');
  let displayName;
  let msg;
  if (atIdx !== -1) {
    // indirect read through a name with @ (e.g. !prefix@ → prefix)
    displayName = stripped.slice(0, atIdx);
    msg = 'invalid indirect expansion';
  } else if (isNameListing) {
    // name listing with * (e.g. !prefix* → full expansion)
    displayName = sliceDisplayNameFull;
    msg = 'bad substitution';
  } else {
    // plain indirect read with optional subscript (e.g. !ref[@] → ref[@])
    displayName = sliceReal;
    msg = 'invalid indirect expansion';
  }
  return { displayName, msg };
}

/**
 * Slice/`!` backend behavior for the JS harness.
 *
 * This is the minimal, local transposition. The runtime behaves like this:
 *   - bare `!` (real === '') → getVar('!')
 *   - any offset or length present → refuse (bad substitution / invalid
 *     indirect expansion), do NOT do `${!name}` indirect expansion and then
 *     slice the result. This covers all of the same shapes the runtime
 *     refuses in the `!` slice branch:
 *       - `${!ref:0:2}`        — sliced indirect read
 *       - `${!ref:-2}`         — negative offset on indirect read
 *       - `${!ref:2}`          — offset on indirect read
 *       - `${!ref:0}`          — offset with implicit length
 *       - `${!a[@]:0:2}`       — sliced keys/indices
 *       - `${!a[*]:0:2}`       — sliced keys/indices (alternate subscript)
 *       - `${!p*:0:2}`         — sliced name listing
 *       - `${!p[@]:0:2}`       — sliced name listing (alternate subscript)
 *       - `${!prefix@[@]:0:2}` — sliced name listing with [@] subscript
 *       - `${!prefix*[@]:0:3}` — sliced name listing with [@] subscript
 *   - otherwise:
 *       - * → arrayItems(real)  (name listing)
 *       - otherwise → arrayItems(real)  (keys/indices path; the runtime
 *         uses arrayItems for both * and non-* here)
 *
 * This keeps the three non-slice forms untouched:
 *   - `${!ref}`     → no slice, no *, falls through to arrayItems(ref) in the
 *                     runtime; in this module the caller handles the no-slice
 *                     indirect path.
 *   - `${!a[@]}`    → no slice, falls through to arrayItems in the runtime.
 *   - `${!p*}`/${!p@}` → no slice, * present, falls through to arrayItems in
 *                     the runtime.
 *
 * Negative offsets are included in the refusal by the same rule that triggers
 * any other offset-or-length presence: once a or b is a non-empty offset or
 * length, bash does NOT perform `${!name}` indirect expansion and then slice
 * the result. It refuses the whole form. We do not parse or interpret the
 * offset value here.
 */
function sliceBang(real, a, b, arrayItems) {
  if (real === '') return ''; // bare $! — not a slice shape we model here; mirrors runtime getVar('!') ?? ''

  const aOff = a !== undefined && a !== null && a !== '';
  const hasSlice = aOff || (b !== undefined && b !== null && b !== '');
  if (hasSlice) {
    // Cover the same refusal for every sliced `!` shape, including negative
    // offsets. We do not parse the offset here; we just detect offset-or-length
    // presence and refuse.
    const { displayName, msg } = classify(real, `!${real}`);
    return badsubRefusal(displayName, msg);
  }
  // The non-slice paths keep the same behavior: the `*` path and the
  // non-`*` path both fall through to arrayItems at this point. That mirrors
  // the runtime's behavior after the refusal check.
  if (real.includes('*')) return arrayItems(real);
  return arrayItems(real);
}

// exports for the harness
export { BADSUB_MAGIC, classify, badsubRefusal, sliceBang };
