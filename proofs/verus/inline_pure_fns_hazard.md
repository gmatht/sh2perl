# inline_pure_fns — read-disjointness hazard (evidence + next step)

Read-only this pass. No model edit, no harness edit, no build, no gate run.

## What the hazard is

`transforms/inline_pure_fns.rs` (registered in `transforms::all()` as `inline-pure-fns`) inlines a call to a single-expression pure leaf function by substituting the body's positional reads (`getVar("N")`) with the caller's Nth argument.

The model proves `inline_preserves`: inlining preserves the value and the effect count **under the pass's purity check PLUS a hypothesis the pass does not check** — that no argument reads a name the body writes.

The proof's own `capture_witness` shows the hazard is real, not hypothetical:
- body `x=5; getVar(0)` called with `$x` (model: `E::Var(3)` with store `x=1`, body writes `x=5` and returns `getVar(0)`)
- bash evaluates the argument first, so the call sees the OLD `x` → value 1
- the inlined form runs the body's write first, then reads positional 0 → value 5
- the pass's purity check **passes** for this argument (`pure(c.a0)` is true), but `ok_arg(capture_body(), c.a0)` is false
- so the pass lets this through with purity only, and the statement disagrees

This is exactly the "named, unguarded soundness hole" the request describes.

## What is proved vs what is unguarded

Proved (15 verified / 0 errors, `proofs/verus/inline_pure_fns.rs`, gate `inline_pure_fns.rs:15:40`):
- `inline_preserves` — the rewrite preserves value + effect count under `args_ok(b, c)` (purity + read-disjointness) and `c.n <= 1`
- `subst_agrees` — positional substitution agrees with the call's value binding
- `pure_arg_stable` — a pure argument reads the same before and after the body's write
- `capture_hypothesis_suffices` — the same body agrees once the argument does NOT read the written name (argument `$y`)
- `double_effect_witness` — the impure-argument double-run hazard
- 3 mirrored pins: `pin_leaf_is_pure`, `pin_substitution_is_positional`, `pin_constant_body` (all PASS in the manifest)

Unguarded (the hole):
- the pass checks purity only (`expr_pure`); it does **not** check that arguments read no name the body writes
- the model records this as a stated limitation, not proved away; `capture_witness` is an obligation, not a discharge

## Registration status (from the tree)

- Source pass: `sh2perl/src/transforms/inline_pure_fns.rs`, `pub fn inline_pure_fns(stmts: &mut Vec<IrStmt>) -> bool`, in `transforms::all()` as `("inline-pure-fns", inline_pure_fns::inline_pure_fns)` (line 286 of `src/transforms.rs`)
- Model: `sh2perl/proofs/verus/inline_pure_fns.rs`
- TRACE.md: `inline_pure_fns.rs — inline_pure_fns.rs:15:40` is in the "Gated by count only (no `SYNCS` line)" list — so the gate asserts the verified count (15), but no generator diffs the manifest; a rename is caught only when the count moves
- Manifest: `sh2perl/proofs/verus/inline_pure_fns_sync.txt` exists; recorded `source sha: inline_pure_fns=177f41c608d5  proof sha: 594843333e0f`; live `inline_pure_fns.rs` sha256 head12 = `594843333e0f` — byte match
- READ.me records (§12, `### inline_pure_fns.rs (15 verified, gate inline_pure_fns.rs:15:40)`): "15 verified, gate `inline_pure_fns.rs:15:40`", pass registered in `transforms::all()` as `inline-pure-fns`, suite asserts the transform's IR contract (not emitted bytes), theorem `inline_preserves`, capture_witness hazard recorded
- `verus-audit.pl`: inline_pure_fns is NOT in `%COVER` and NOT in `%NON_TRANSFORM`; the audit's coverage derives from the README/VERUS.md row + the `%COVER` map, and inline_pure_fns is treated as a registered law model (the README explicitly says "registered in `transforms::all()`"). NOTE: the model header sentence "The pass is NOT registered in `transforms::all()` today (parked offer)" does not match the current tree — `sh2perl/src/transforms.rs` registers `("inline-pure-fns", inline_pure_fns::inline_pure_fns)` in `transforms::all()`, and README §12 says "The pass is registered in `transforms::all()` as `inline-pure-fns`." The model header's parked-offer sentence is stale relative to the current registration. I am reading the current registration from the source + README §12, not from the model header.

## Why it matters

This is a live pass (in `transforms::all()`), with a named soundness hole that the proof itself exposes and keeps as an un-discharged witness. Inlining changes the value when the body writes a name the argument reads, and the pass does not guard against it. That is the exact shape of a correctness bug a consumer could hit.

## Recommended next step (easiest to prove first)

Two options, in priority order:

1. **Add the guard** — extend the pass's check so an inlining candidate is refused when any argument reads a name the body writes (read-disjointness). The model already has the exact predicate: `ok_arg(b, e)` = `pure(e) && match b.wname { Some(n) => !reads(e, n), None => true }`. The proof `capture_hypothesis_suffices` shows that once the argument does not read the written name, the call and the inline form agree. So the guard is the missing hypothesis made into a pass check. After adding it, the theorem goes from `inline_preserves under a hypothesis the pass does not check` to `inline_preserves` with the guard making that hypothesis always true at inlining time — the proof's `ok_arg` precondition is then satisfied by the pass, not assumed.

2. **If the guard is not wanted, remove the registration** — if read-disjointness is too expensive or out of scope for this pass, then `inline_pure_fns` should not be in `transforms::all()` until it is guarded, because a registered pass that changes program value under a check it does not run is the thing the suite is meant to catch. That is the "or remove the registration" path.

Either way, the proof's `capture_witness` is the evidence that the current state is a genuine hole, not a missed lemma. The easiest first action is the guard, because the predicate already exists in the model and the witness already shows the shape of the failing case. The source pass would need a read-set computation over the argument expressions (which names they read) and over the body's write name, and a refusal when the body writes a name any argument reads — exactly the `reads(e, n)` relation the model uses.

## What I verified this pass

- Read `sh2perl/src/transforms/inline_pure_fns.rs` (the pass; purity check only, no read-disjointness check)
- Read `sh2perl/proofs/verus/inline_pure_fns.rs` (the model; `inline_preserves`, `capture_witness`, `capture_hypothesis_suffices`, `double_effect_witness`, the 3 pins, the model header's stated limitation)
- Read `sh2perl/proofs/verus/inline_pure_fns_sync.txt` (3 MAPPED pins, all PASS; guards present; proof sha `594843333e0f`)
- Read `sh2perl/proofs/verus/TRACE.md` (inline_pure_fns is in the "gated by count only" list as `inline_pure_fns.rs:15:40`)
- Read `sh2perl/proofs/verus/README.md` §12 row (15 verified, gate `inline_pure_fns.rs:15:40`, registered in `transforms::all()` as `inline-pure-fns`, theorem `inline_preserves`, capture_witness hazard recorded)
- Confirmed registration in source: `sh2perl/src/transforms.rs` line 193 (`pub mod inline_pure_fns`) and line 286 (`("inline-pure-fns", inline_pure_fns::inline_pure_fns)`)
- Confirmed manifest proof sha matches the live file (`594843333e0f`)
- Did NOT edit any file, run any build, or run the gate

## What is still open

- The hole itself is open: the pass still inlines when the body writes a name the argument reads, with no guard.
- The model's `ok_arg` predicate exists but is not enforced by the pass.
- The registration is live, so the pass currently runs on the corpus; the hazard is therefore reachable in principle wherever a pure leaf's body writes a name an argument reads.
- The README/model both name the read-disjointness hypothesis as the missing guard; the next action is to either add it or deregister the pass.
