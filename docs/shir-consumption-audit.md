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
