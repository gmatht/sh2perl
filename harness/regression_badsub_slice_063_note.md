# Regression: bad sliced `!` from the 063 example corpus

## Tracked source locus

The simplest bad shape is a single line from the corpus:

- `sh2perl/examples/063_04_complex_parameter_expansion.sh` line 6:
  `echo "${!prefix*[@]:0:3}"`

This is the tracked source used by the regression artifact below.

## Artifact

- Emitted-style program: `sh2perl/js-backends/_test_program_063_04.mjs`
- Runtime test: `sh2perl/harness/regression_badsub_slice_063_test.sh`
- Standalone entry point: `sh2perl/harness/run_regression_badsub_slice_063.sh`
- Manifest: `sh2perl/harness/regression_badsub_slice_063_manifest.txt`
- Manifest driver: `sh2perl/js-backends/run_regression_manifest.sh`

Run from the manifest:

```bash
bash sh2perl/js-backends/run_regression_manifest.sh sh2perl/harness/regression_badsub_slice_063_manifest.txt
```

## What the regression asserts

The emitted program for `echo "${!prefix*[@]:0:3}"` must refuse the shape.

Refusal means it should not print a value, key, or index from
`${!prefix*[@]:0:3}`. Acceptable refusal is real behavior of the emitted
program: a thrown error, a non-zero exit, or an explicit rejection message
from the emitted program's refusal path.

The current emitted JS program emits the BADSUB_MAGIC marker for this shape,
so the regression asserts the marker and the absence of a value/key/index.

## Scope

- This is about the emitted program, not the JS backend exec smoke.
- The JS backend exec gap is tracked separately in
  `sh2perl/js-backends/EXEC_GAP.md`.

## Out of scope

- Good non-slice `!` forms: `${!ref}`, `${!a[@]}`, `${!p*}/${!p@}`.
- Wider offset/length and negative-offset indirect-read-with-slice shapes.
  Those are a later verification step.
