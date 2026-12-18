# Regression test: bad sliced `!` in the 063 example corpus

## Source locus

Both corpus files carry the same bad sliced `!` shape:

- `sh2perl/examples/063_04_complex_parameter_expansion.sh` line 6:
  `echo "${!prefix*[@]:0:3}"`
- `sh2perl/examples/063_hard_to_parse.sh` line 22:
  `echo "${!prefix*[@]:0:3}"`

Both files are tracked and currently match git HEAD for those lines
(`git -C sh2perl diff HEAD -- examples/063_04_complex_parameter_expansion.sh`
and the same for `examples/063_hard_to_parse.sh` are empty). The exact line
numbers above were read from the tracked files on disk, not inferred.

## Simplest bad shape chosen for the test

A single bad shape, taken verbatim from the corpus:

```
echo "${!prefix*[@]:0:3}"
```

This is a sliced name-listing/indirect form with a nonzero offset and length.
It reaches the bad-sub slice refusal path. It is not one of the allowed
non-slice `!` forms.

## What the regression test asserts

The test is about the **emitted program**, not the JS backend exec smoke.

The emitted program for `echo "${!prefix*[@]:0:3}"` should not print a value,
key, or index from that expansion. It should refuse the shape. The refusal
must be detectable from the emitted program's observable behavior and should
match the same refusal path used by the runtime and the JS backend mirror:

- Runtime source of truth: `sh2perl/harness/sh2-namespace.mjs`,
  `case 'slice'` with a `!`-prefixed name and a non-empty offset/length.
- JS backend mirror: `sh2perl/js-backends/sh2-namespace.mjs` plus
  `sh2perl/js-backends/sh2-js-backends-slice.mjs` (`sliceBang` / `classify`),
  with `BADSUB_MAGIC = \u0001SH2BADSUB\u0001`.

The regression test should assert at least one of these in the emitted run:

- The emitted program exits non-zero, **or**
- The emitted program's stderr contains the bad-sub refusal wording and no
  value/key/index from `${!prefix*[@]:0:3}` appears in stdout.

The exact assertion form is a gate decision, not fixed by this note. What is
fixed is the scope: the emitted program's refusal of that one shape.

## Bash reference

One bash reference shape is enough for wording/exit parity:

```
bash -c 'printf "%s\n" "${!prefix*[@]:0:3}"'
```

Expected: non-zero exit and stderr wording similar to
`bash: !prefix*[@]: bad substitution`.

## What the test should not become

This should **not** become a JS backend exec smoke test.

The JS backend namespace module wired by `js-runner.mjs` does not expose
`exec`/etc. A generated program that calls `sh2.exec` on the bad shapes only
reaches the bad-sub slice refusal and then throws
`TypeError: sh2.exec is not a function`. That exec-throw gap is tracked
separately in `sh2perl/js-backends/EXEC_GAP.md`.

## Out of scope

- Good non-slice `!` forms: `${!ref}`, `${!a[@]}`, `${!p*}/${!p@}`.
- Wider offset/length and negative-offset indirect-read-with-slice variants.
  Those are a later verification step, not this simplest first regression.
