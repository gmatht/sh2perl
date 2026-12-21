# Exec surface gap in the JS backend wired by js-runner.mjs

`js-runner.mjs` imports `sh2perl/js-backends/sh2-namespace.mjs` as `sh2`.

That module exports:

- `param`
- `getVar`
- `join`
- `builtin`
- `fnCall`
- `fnValue`
- `exec`
- `captureSync`
- `redirectSync`
- `pipeline`
- `pipelineSync`
- `pipelineCapture`
- `pipelineCaptureSync`
- `pipeStatuses`
- `functions`
- `positional`
- `argv0`
- `lastExit`
- `return`
- `isReturnSignal`
- `returnSignalValue`
- `_reportCommandNotFound`
- `_init`
- `_setAllowlist`
- `_finish`
- `BADSUB_MAGIC`
- `ARITH_BAD_MAGIC`
- `BUILTIN_NAMES`

Missing `sh2.*` call sites in the current `js-backends` sources: none. Every `sh2.*` call site
found in those sources resolves to an exported name (`param`, `getVar`, `join`, `builtin`,
`fnCall`, `exec`, `_init`, `_setAllowlist`, `_finish`, `BADSUB_MAGIC`, `ARITH_BAD_MAGIC`, `return`,
`functions`, `positional`, `argv0`, `lastExit`).

The only non-exported `sh2.*` token in the sources is `sh2._srcLines`, a lazily created
state field used by `_reportCommandNotFound` and the fnCall probe; it is not an initial
export or a call site. (`expandItem` and `templateCmd` are not `sh2` exports or call sites
in either runtime; they are local helpers inside the reference runtime.)

`sh2.exec` and `sh2.builtin` now exist. A generated program that calls `sh2.exec(...)` on the bad
sliced `!` shapes reaches the exec flattener instead of throwing a `TypeError`. The JS backend
still runs the bad-sub refusal through `sh2.param('slice', ...)` and `sh2.join(marker)`, so refusal
messages still appear on stderr. `sh2.fnCall` and `sh2.fnValue` also exist.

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

## Verbatim stdout (recorded before `sh2.exec` existed)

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

## Verbatim stderr (recorded with the earlier run)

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

The earlier run above reached the bad-sub slice refusal (`param('slice', ...)` + `join(...)`),
but it did **not** reach an exec flattener because the JS backend namespace module wired by
`js-runner.mjs` did not expose `exec` at that time. The JS backend now exports `sh2.exec` and
`sh2.builtin` (and `sh2.fnCall`, `sh2.fnValue`), so those call sites are available from this entry point. No
`sh2.*` call sites are missing from the current `js-backends` sources. (`sh2.fnValue` is
now exported.)

## Non-slice `!` forms are out of scope for this note

`${!ref}`, `${!a[@]}`, `${!p*}` / `${!p@}` are not sliced forms and were not part of this exec run.

## Process-substitution redirects

- Supported end to end: the emitter rewrites `<(...)`/`>(...)` redirects to here-string redirects before codegen, and both runtimes apply them via builtin specs (input and output forms). Verified with generated programs under node.
