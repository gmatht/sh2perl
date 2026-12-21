# JS backend exec plumbing

This note explains how `js-runner.mjs` wires the JS backend `sh2` surface and
why the bad sliced `!` shapes do not reach an exec flattener from that entry
point. The observed gap, outputs and exit code are in
`sh2perl/js-backends/EXEC_GAP.md`; this note does not repeat them.

## What the JS backend currently wires

`js-runner.mjs` imports `sh2perl/js-backends/sh2-namespace.mjs` as `sh2`.
`EXEC_GAP.md` lists the symbols it exports and the exec-family symbols it does
not export.

## Refusal path for the bad sliced `!` shapes

The generated path reaches the bad-sub slice refusal through
`sh2.param('slice', ...)` and `sh2.join(marker)` inside the refusal wrapper.
That is the same refusal path the runtime mirror uses for these shapes. The
wrapper's `.join()` path exits non-zero for the bad-sub case.

## What a later JS backend change would need

To make exec available through this path, `sh2-namespace.mjs` would need to
export the missing symbols listed in `EXEC_GAP.md` and connect them to the
exec/lower path. `js-runner.mjs` imports the whole namespace as `sh2`, so the
runner itself would not need a new import. The namespace module would also
need to implement the exec-family behavior, not only add the exports. That is
a JS backend change; this plumbing does not exist yet.

## Related notes

- `sh2perl/js-backends/EXEC_GAP.md` — observed gap and outputs.
- `sh2perl/harness/regression_badsub_slice_063.md` — regression scope for the
  one bad sliced `!` shape.
- `sh2perl/js-backends/sh2-js-backends-slice.mjs` — JS backend slice refusal
  mirror (`sliceBang`, `classify`, `badsubRefusal`).
- `sh2perl/js-backends/sh2-namespace.mjs` — JS backend namespace mirror.
