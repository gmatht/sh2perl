# Exec surface gap in the JS backend wired by js-runner.mjs

`js-runner.mjs` imports `sh2perl/js-backends/sh2-namespace.mjs` as `sh2`.

That module exports:

- `_applyRedirectSpecs`
- `_capExceeded`
- `_chanSeq`
- `_enoexecAsBash`
- `_ensureRedirectFiles`
- `_finish`
- `_init`
- `_loadWasm`
- `_memArenaOf`
- `_memPos`
- `_nativeStage`
- `_objSeq`
- `_objStore`
- `_refTarget`
- `_reportCommandNotFound`
- `_runProc`
- `_scalar`
- `_serAssoc`
- `_serList`
- `_serObj`
- `_serVal`
- `_setAllowlist`
- `_setLang`
- `_spawnEnv`
- `_wasm`
- `a1Emit`
- `addrOf`
- `addrVar`
- `and`
- `appendTo`
- `argv0`
- `arith`
- `arithEval`
- `arrSplitFirst`
- `arrSplitLast`
- `arrWindows`
- `arrayIndex`
- `arrayItems`
- `arrayKeys`
- `arrayLen`
- `arraySlice`
- `arrayStore`
- `arrayToList`
- `arrayValues`
- `arrays`
- `assign`
- `assocDel`
- `assocGet`
- `assocHas`
- `assocKeys`
- `assocNames`
- `assocSet`
- `assocStore`
- `assocValues`
- `background`
- `basename`
- `bcSqrt`
- `bgCount`
- `block`
- `blockSync`
- `brace`
- `break`
- `builtin`
- `builtinText`
- `builtinValue`
- `byteAt`
- `byteCode`
- `bytesOf`
- `callDirect`
- `callUndefined`
- `capture`
- `captureSync`
- `captureWords`
- `captureWordsSync`
- `caseMatch`
- `cgoUnsupported`
- `chans`
- `chr`
- `cmdVResolved`
- `collateCmp`
- `contains`
- `continue`
- `cstyleFor`
- `cstyleForSync`
- `cutText`
- `cwd`
- `date`
- `define`
- `derefGet`
- `derefSet`
- `die`
- `dirname`
- `eachLine`
- `errexit`
- `exec`
- `execAllowlist`
- `execRedirect`
- `exported`
- `fdTargets`
- `fieldSplit`
- `fileTest`
- `fileTest2`
- `fnCall`
- `fnValue`
- `forLoop`
- `forLoopBatch`
- `forLoopSync`
- `fparith`
- `freezeOneTemp`
- `freezeStmts`
- `fs`
- `functions`
- `getVar`
- `globMatch`
- `grepMatches`
- `grepText`
- `guard`
- `hostname`
- `idiv`
- `imod`
- `inlineStrArgHelper`
- `int`
- `intVars`
- `isReturnSignal`
- `isSmallInt`
- `isType`
- `join`
- `joinSep`
- `jsonArrAppend`
- `jsonArrGet`
- `jsonArrNew`
- `jsonArrSet`
- `jsonGet`
- `jsonHas`
- `jsonMarshal`
- `jsonNew`
- `jsonObject`
- `jsonSet`
- `lastBg`
- `lastExit`
- `lc`
- `lcVars`
- `line`
- `listExtend`
- `listGet`
- `listItems`
- `listJoin`
- `listLen`
- `listNew`
- `listPush`
- `listSet`
- `listSlice`
- `listVar`
- `lit`
- `makeChan`
- `mapGet`
- `mapNew`
- `mapSet`
- `max`
- `maxArr`
- `memAdvance`
- `memAlloc`
- `memElemSize`
- `memFree`
- `memLoad`
- `memStore`
- `memTest`
- `min`
- `minArr`
- `mktemp`
- `mktempValue`
- `not`
- `nounset`
- `num_add`
- `num_mul`
- `num_sub`
- `objAdd`
- `objFieldLen`
- `objGet`
- `objNew`
- `objSet`
- `or`
- `param`
- `pathDir`
- `pathExt`
- `pending`
- `pipeStatuses`
- `pipefail`
- `pipeline`
- `pipelineCapture`
- `pipelineCaptureSync`
- `pipelineInputLines`
- `pipelineSync`
- `positional`
- `pyFloat`
- `rangeItems`
- `readBufSeq`
- `readBufs`
- `readLine`
- `readlink`
- `recv`
- `redirect`
- `redirectSync`
- `refVars`
- `regexMatch`
- `resolveTempResult`
- `return`
- `returnSignalValue`
- `roVars`
- `rustDebug`
- `select`
- `send`
- `setArray`
- `setArrayAppend`
- `setLastExit`
- `setVar`
- `shaderize`
- `shopt`
- `shoptState`
- `snapshotTemp`
- `sortedBigintJoin`
- `sortedBigintJoinArr`
- `sortedIntJoin`
- `sortedIntJoinArr`
- `sortedJoinMerge`
- `split`
- `strAtoi`
- `strChars`
- `strCompare`
- `strContains`
- `strContainsAny`
- `strContainsRune`
- `strCount`
- `strHasPrefix`
- `strHasSuffix`
- `strIndex`
- `strIsAsciiAlnum`
- `strItoa`
- `strLastIndex`
- `strLen`
- `strLines`
- `strParse`
- `strRSplitOnce`
- `strReplaceAll`
- `strReplaceN`
- `strSlice`
- `strSplit`
- `strSplitN`
- `strSplitOnce`
- `strStripPrefix`
- `strStripSuffix`
- `subshell`
- `subshellSync`
- `sum`
- `sumArr`
- `ternary`
- `test`
- `testArith`
- `textOfBytes`
- `toAssocInto`
- `toI64`
- `translate`
- `traps`
- `trimCapture`
- `trimMatches`
- `typeOf`
- `uc`
- `ucVars`
- `uname`
- `unsupported`
- `utf8Len`
- `vars`
- `walkLines`
- `warn`
- `whileLoop`
- `whileLoopBatch`
- `whileLoopSync`
- `whoami`
- `zshParamFlags`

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
