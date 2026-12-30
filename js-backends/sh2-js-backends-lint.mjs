// sh2-js-backends-lint.mjs — JS transposition of the lint backend.
//
// The lint backend (sh2perl/backends/js/src/lint_backend.rs) is an analysis
// pass, not a runtime; it exposes no runtime helpers.

export const lintRuntime = Object.create(null);

if (import.meta.url === `file://${process.argv[1]}`) {
  console.log('lint backend transposition: no runtime helpers');
}
