# shIR transform / analysis consumption audit

Date: 2026-12-20. Scope: which registered transforms and analyses each backend
actually consumes, and where a §11 "offer" is accepted. Consumers were found by
grepping `src/` for each module's public accessor, excluding the module itself
and `src/transforms.rs` (the registry).

## Offers (target-gated transforms)

| offer | emitted node(s) | accepted by | verdict |
|---|---|---|---|
| `str-chop-cursor` | `FieldGrab`, `FieldStrip`, `FieldStripEnd` | c, rs/rust | rust accepted 2026-12-20 (`f1c20eb1`): O(1) cursor instead of repeated strips. Pinned by constructed cases vs bash, a registry end-to-end case, and 0 corpus examples fire (so corpus verdicts are unchanged). |
| `str-splice-fold` | `StrSplice` | c, python | python accepted 2026-12-20 (`5fa563eb`): its fallback wrapped every slice in an array-or-scalar test (`__sh_jv`) that the node's scalar base makes redundant. `fail-py` 552/0/7, py-determinism clean. Rust declines: its fallback is already ONE `format!` with no join temp. |
| `split-in-place` | `Ext(Split { in_place })` | c | C-only by nature: the flag only saves C's for-in tokenizer copy. |
| `fbdev-gpu-calls` | `fb_*` calls | c | C-only by nature: the framebuffer device. |
| `text-ops` / `text-ops-planner` / `case-lowering` | rich Ext nodes | per `node_manifest` | Already gated by each backend's manifest; `transforms::planner::tests` verifies every declared node has a renderer. |

## Lesson: one target set, one place

`str_chop_cursor` repeated its target set in a private `enabled()`
(`Some("c")`) while `transforms::transform_applies` also gated it. Extending the
registry alone looked correct in the registry test and in a unit test, yet the
transform still silently refused rust. A transform MUST ask
`transforms::transform_applies(<name>)` for its target decision; never re-spell
the set. Both halves are now pinned (`target_gate_is_the_central_one`,
`fires_through_the_registry_on_rust`).

## Analyses whose verdict has no consumer

| analysis | accessor | reads outside its module |
|---|---|---|
| `function_purity` | `purity(name)` / `classify(stmts)` | direct_calls (via `classify`, order-independent) |
| `background_decide` | `is_thread_body(body)` | **0** — UNREGISTERED 2026-12-20 until a consumer lands |
| `escape_classes` | `verdict(var)` | c_backend only |
| `f32_narrow` | `is_f32_var(name)` | c_backend only |
| `i32_provable` | `exact_i32_bound(a)` | c_backend only |
| `string_accumulator` | `acc_vars_tree(stmts)` | c_backend only |
| `sync_ok_loops` | `sync_ok` / `batch_ok` | shir.rs (shared) |

A verdict nobody reads is compile-time work with no payoff. `function_purity`
now feeds `direct_calls` (which calls `classify()` itself, so registry order
and `SH2_TRANSFORMS` subsets cannot change the answer);
`background_decide::is_thread_body` still has no reader: it is UNREGISTERED
as of 2026-12-20 (the analysis and its proofs stay; re-register it in the same
change as its first consumer).

## Two-gate checklist for a new offer

1. `transform_applies` lists the target (both the `SH2_TARGET_UNSET_ALL=0`
   branch and the main match).
2. The transform's own `enabled()` (if any) delegates to `transform_applies`.
3. Every emitted node tag has a render arm in the backend, or the backend is
   not in the target set.
4. A compile-and-run pin covers each node tag, and an end-to-end case proves
   the transform fires through the registry.
5. The backend's corpus gate and determinism harness are re-run.

## Per-backend consumption inventory (2026-12-21)

Produced by a parallel read-only audit over disjoint backend sets, then
spot-checked here. `source` means the backend reads the transform/analysis
directly; `handler` means it renders a node through the shared
`render_ext_expr` registry.

| backend | shared inputs it consumes |
|---|---|
| c | `escape_classes`, `f32_narrow`, `i32_provable`, `string_accumulator` (all `transform_enabled`-gated), `list_profile`, `numeric_observed`, `numstr`, `lifetime`; own arms for `StrSplice`, `FieldGrab`, `FieldStrip`, `FieldStripEnd`, `CutAt`, `StrLen`, `WordCount`, `RegCount`, `ArrayLen`, `Split`, `GpuOp`, `ForEachLine` |
| rs | `numeric_observed`, `analysis::needs_runtime`, `status_register`, `list_profile`, `echo_fold`; own arms for `TextFilter`, `CaseTransform`, `AffixStrip`, `CutAt`, `FieldGrab`, `FieldStrip(-End)`, `CharTranslate`, `SortLines`, `UniqLines` |
| python | the widest set: `loop_int_lift`, `counted_while/arith_forinit`, `echo-return`, `cat-heredoc`, `type-query`, `loop_range`, `numstr`, `child_env`, `glob_match`, `list_profile`, `status_register`, `dead_predecl`, `py_globals`, `char_lit`, `arith_text`, `bad_substitution`, `fs_predicate`, `param_default`, `run_spec`, `status_reads`, `decl_defaults`, `status_site`; arms `StrSplice`, `ForEachLine` |
| perl | `type_query`; Ext statement nodes `CountedFor`, `ForEachLine`, `GpuOp`; many handler arms |
| estree/js | `strip-cfor`, `builtin-fallback`, `StoreToNative` + `analyze_store_only`, `sync-ok-loops`, `optimize`; handler arms `render_ext_estree` + `ext_to_native_estree` |
| zig | `builtin-fallback`; handler arms `ReadLine`, `StrLen`, `CaseTransform`, `SubStrExtract`, `StringContains`, `RegSub`, `FieldExtract`, `TakeLines`, `PathName`, `StringTrim`; statement `ForEachLine`, `WalkDir`, `GpuOp` |
| go | `builtin-fallback`; arms `StringContains`, `FieldExtract`, `StrLen`, `CaseTransform`, `ForEachLine`, `GpuOp` |
| java | no transform/analysis source; renders Ext nodes only through the shared registry |
| sh / zsh | `builtin-fallback`, `strip-cfor`; handler arms `SubStrExtract`, `StrLen`, `StringContains`, `StringAffix`, `CaseTransform`, `PathName` (zsh also `ForEachLine`, `GpuOp`) |
| fish | `builtin-fallback`, `strip-cfor`, `ForEachLine` (statement only) |

### Verified gaps / open questions

- **Go panics on an unrendered Ext STATEMENT** (`go_backend.rs:2782`,
  verified) and **Java errors on an unrendered Ext EXPR**
  (`java_backend.rs:2169`, verified). `text-ops-planner` is enabled for both
  (`transforms.rs:101`); reachability of a node outside their arms is the
  open question, not the error path.
- **`fbdev-gpu` has no target gate** (`transforms/fbdev_gpu.rs` has no
  `target()` check, and the central gate does not exclude it), so it can emit
  `GpuOp` to backends with no `GpuOp` arm (python's Ext fallback is a
  `sh2_GpuOp` stub; sh/fish refuse). Whether the corpus reaches it is
  unmeasured here.
- **Go and Java read no `shir_passes` verdict at all**, while Python reads
  twenty-plus; the shell-family backends read almost none.
- Not a gap: `str-chop-cursor` is c/rs only (`transforms.rs:78`),
  `str-splice-fold` c/python (`:81`), so Perl's missing `FieldGrab`/`StrSplice`
  arms are latent, not reachable today.
- A claimed estree `SortLines`/`UniqLines` contradiction did NOT hold: those
  nodes are declared for `rs` (`planner.rs:336`), not estree, and estree's
  `=> None` (`shir.rs:64481`) is therefore correct.
