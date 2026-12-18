# Exec surface gap in the JS backend wired by js-runner.mjs

`js-runner.mjs` imports `sh2perl/js-backends/sh2-namespace.mjs` as `sh2`.

That module exports:

- `param`
- `getVar`
- `join`
- `_init`
- `_setAllowlist`
- `_finish`
- `BADSUB_MAGIC`
- `ARITH_BAD_MAGIC`
- `BUILTIN_NAMES`

It does **not** export:

- `exec`
- `builtin`
- `fnCall`
- `fnValue`
- `expandItem`
- `templateCmd`

So a generated program that calls `sh2.exec(...)` on the bad sliced `!` shapes runs, but the
call throws before any exec flattener is reached. The JS backend still runs the bad-sub refusal
through `sh2.param('slice', ...)` and `sh2.join(marker)`, so refusal messages still appear on stderr.

## Shapes tried

- `${!ref:0:2}`
- `${!ref:off}`
- `${!ref:-off}`
- `${!ref:off:len}`
- `${!a[@]:0:2}`
- `${!a[*]:0:2}`
- `${!p*:0:2}`
- `${!p[@]:0:2}`
- `${!prefix@[@]:0:2}`
- `${!prefix*[@]:0:3}`

## Run command

```bash
node /home/john/src/sh2loop/sh2perl/js-backends/harness-js-runner-wire.mjs
  /home/john/src/sh2loop/sh2perl/js-backends/_test_program.mjs \\
  --ns /home/john/src/sh2loop/sh2perl/js-backends/sh2-namespace.mjs
```

The generated program in `_test_program.mjs` was edited for this run to call `sh2.exec` on each
bad sliced `!` shape.

## Verbatim stdout

```
!ref:0:2=error=TypeError: sh2.exec is not a function
!ref:off=error=TypeError: sh2.exec is not a function
!ref:-off=error=TypeError: sh2.exec is not a function
!ref:off:len=error=TypeError: sh2.exec is not a function
!a[@]:0:2=error=TypeError: sh2.exec is not a function
!a[*]:0:2=error=TypeError: sh2.exec is not a function
!p*:0:2=error=TypeError: sh2.exec is not a function
!p[@]:0:2=error=TypeError: sh2.exec is not a function
!prefix@[@]:0:2=error=TypeError: sh2.exec is not a function
!prefix*[@]:0:3=error=TypeError: sh2.exec is not a function
```

## Verbatim stderr

```
bash: ref: invalid indirect expansion
bash: a[@]: invalid indirect expansion
bash: !a[*]: bad substitution
bash: !p*: bad substitution
bash: p[@]: invalid indirect expansion
bash: prefix: invalid indirect expansion
bash: !prefix*[@]: bad substitution
```

## Runtime mirror stderr wording for these shapes:

- `${!ref:0:2}`, `${!ref:off}`, `${!ref:-off}`, `${!ref:off:len}` → `bash: ref: invalid indirect expansion`
- `${!a[@]:0:2}` → `bash: a[@]: invalid indirect expansion`
- `${!a[*]:0:2}` → `bash: !a[*]: bad substitution`
- `${!p*:0:2}` → `bash: !p*: bad substitution`
- `${!p[@]:0:2}` → `bash: p[@]: invalid indirect expansion`
- `${!prefix@[@]:0:2}` → `bash: prefix: invalid indirect expansion`
- `${!prefix*[@]:0:3}` → `bash: !prefix*[@]: bad substitution`

## Exit code

`js-runner.mjs` exited with `0`.

## Meaning

From this entry point, the generated path reaches the bad-sub slice refusal (`param('slice', ...)`
+ `join(...)`), but it does **not** reach an exec flattener because the JS backend namespace
module wired by `js-runner.mjs` does not expose `exec`. Reaching `sh2.exec` on the bad sliced `!`
shapes is not available from this entry point.

## Non-slice `!` forms are out of scope for this note

`${!ref}`, `${!a[@]}`, `${!p*}` / `${!p@}` are not sliced forms and were not part of this exec run.
