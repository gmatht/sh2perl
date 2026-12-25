// for_recovery.rs — model of `transforms/for_recovery.rs`.
//
// The pass rewrites a COUNTER WHILE into an inclusive `Range` For:
//
//     i = a;  while (i <op> b) { B; i = i + 1 };  rest
//         =>  For { var: i, iter: Range { start: a, end: hi }, body: B };  rest
//
// with the ascending-only `end` table of `try_convert_at`:
//     (Lt, +1) => checked_sub(b, 1)    (Le, +1) => b
// and a refusal (`None`) for every other shape: descending `(Gt, -1)` /
// `(Ge, -1)`, a step other than +1, a body containing `continue`, a
// bound whose `b - 1` underflows i64, or an empty range (`start > end`).
//
// What this model states and discharges:
//
//   lt_recovery_preserves_the_trace / le_recovery_preserves_the_trace
//       For the ACCEPTED ascending shapes the recovered `For` visits
//       exactly the `while`'s counter values, in the same order
//       (`while_run == for_run`), with the same trip count.
//   the_ascending_recovery_matches_the_while /
//   the_le_recovery_matches_the_while
//       The same two laws stated through `fires`, the guard predicate that
//       mirrors `try_convert_at`'s order: tail-is-increment, body scan
//       (`stmt_mentions` over everything but the trailing increment),
//       the separate `continue` scan, post-loop scan, immediately-preceding
//       `i = literal`, `end` table.
//   the_structural_guards_refuse
//       Each of those guards is pinned by refutation (no init, tail not an
//       increment, a second counter mention, a `continue` in the body, an
//       escaping read), with the accepted control beside it.
//   while_final_lt / the_escape_guard_is_load_bearing
//       The `while` leaves the counter AT the bound, the `For` at its last
//       iterated value — the divergence that makes the post-loop scan
//       necessary, proved in general (not just as an instance).
//   the_table_refuses_what_it_cannot_express
//       `step = 2`, both descending shapes, an empty ascending shape and
//       the unchecked-bound corner are refused; the accepted shapes return
//       the exact pairs.
//
// The three defects found in the earlier pass are CLOSED in the transform
// and pinned as refusals here:
//
//   descending_is_refused
//       `(Gt, -1)` / `(Ge, -1)` were accepted and their bounds normalised
//       to `lo <= hi`, so the `For` ran ascending while the `while` ran
//       descending. `try_convert_at` now refuses every descending
//       comparison (`end_of` returns `None` for `Gt`/`Ge` for every step).
//   the_continue_guard_refuses_the_stalling_body
//       The body scan is expression-only and `IrStmt::Continue` has no
//       expression, so a body containing `continue` was accepted. The
//       transform now scans statements for `Continue`
//       (`stmt_has_continue`) and refuses the loop; `fires` consults
//       `continue_in_body` and returns `None`. The stalling while trace is
//       kept here to show what the guard prevents.
//   the_gt_corner_is_refused / the_lt_corner_is_refused
//       The `end` table computed `b ± 1` in i64 without a checked op, so
//       `i64_max`/`i64_min` wrapped and invented a loop. The transform now
//       computes `Lt` with `checked_sub(1)` and refuses a `Gt`/`Ge` shape;
//       `end_of` returns `None` at both corners.
//
// Out of scope, named and not proved:
// - the RENDERERS. The `For`/`Range` node is printed by backends (C, Go,
//   estree, ...); the laws above are about the IR the pass builds and the
//   trace a consumer must reproduce. What each printer emits is not in this
//   model.
// - whether the pass FIRES on shell input at all: the audit's own note
//   (the proof-campaign plan) records that the parser hands the lowered comparison
//   operands wrapped in `Arith`, so `loop_cond`'s `Var/Int` match never
//   sees them and the transform is dormant on the corpus. That is a
//   reachability fact about the front end, measured there, not a law this
//   model can state; the laws above hold for the IR shapes `fires`
//   describes.
// - the Isabelle development `proofs/ForRecovery/ForRecovery.thy` proves
//   the ascending trace laws and only SET equality for the descending
//   direction (order deliberately not claimed). It could not be rebuilt in
//   this environment (no Isabelle binary, mirrors unreachable), so it is
//   corroboration, not the proof of record.
//
// Verus 0.2026.10.18.7d82994:
//   verus --triggers-mode silent --rlimit 60 for_recovery.rs
use vstd::prelude::*;

verus! {

pub enum Cmp { Lt, Le, Gt, Ge }

pub open spec fn i64_min() -> int { -9223372036854775808 }
pub open spec fn i64_max() -> int { 9223372036854775807 }

// the transform's `end` table after the fix: ascending shapes only, and
// `Lt` uses checked subtraction (refuses at i64::MIN)
pub open spec fn end_of(cmp: Cmp, step: int, bound: int) -> Option<int> {
    match cmp {
        Cmp::Lt => if step == 1 && bound > i64_min() { Some(bound - 1) } else { None },
        Cmp::Le => if step == 1 { Some(bound) } else { None },
        Cmp::Gt => None,
        Cmp::Ge => None,
    }
}

pub open spec fn decide(cmp: Cmp, step: int, start: int, bound: int) -> Option<(int, int)> {
    match end_of(cmp, step, bound) {
        None => None,
        Some(e) => if start > e { None } else { Some((start, e)) },
    }
}

pub open spec fn test(cmp: Cmp, i: int, bound: int) -> bool {
    match cmp {
        Cmp::Lt => i < bound,
        Cmp::Le => i <= bound,
        Cmp::Gt => i > bound,
        Cmp::Ge => i >= bound,
    }
}

pub open spec fn while_run(cmp: Cmp, step: int, i: int, bound: int, fuel: nat) -> Seq<int>
    decreases fuel,
{
    if fuel == 0 || !test(cmp, i, bound) {
        Seq::empty()
    } else {
        seq![i] + while_run(cmp, step, i + step, bound, (fuel - 1) as nat)
    }
}

pub open spec fn for_run(lo: int, hi: int) -> Seq<int>
    decreases if hi >= lo { (hi - lo + 1) as nat } else { 0nat },
{
    if lo > hi { Seq::empty() } else { seq![lo] + for_run(lo + 1, hi) }
}

proof fn for_run_len(lo: int, hi: int)
    ensures for_run(lo, hi).len() == if hi >= lo { (hi - lo + 1) as nat } else { 0nat },
    decreases if hi >= lo { (hi - lo + 1) as nat } else { 0nat },
{
    if lo > hi {
    } else {
        for_run_len(lo + 1, hi);
    }
}

proof fn lt_trace(a: int, b: int, fuel: nat)
    requires a <= b, fuel >= (b - a) as nat,
    ensures while_run(Cmp::Lt, 1, a, b, fuel) == for_run(a, b - 1),
    decreases (b - a) as nat,
{
    if a == b {
        assert(test(Cmp::Lt, a, b) == false);
    } else {
        assert(test(Cmp::Lt, a, b) == true);
        assert(fuel > 0);
        lt_trace(a + 1, b, (fuel - 1) as nat);
    }
}

proof fn le_trace(a: int, b: int, fuel: nat)
    requires a <= b + 1, fuel >= (b + 1 - a) as nat,
    ensures while_run(Cmp::Le, 1, a, b, fuel) == for_run(a, b),
    decreases (b + 1 - a) as nat,
{
    if a == b + 1 {
        assert(test(Cmp::Le, a, b) == false);
    } else {
        assert(test(Cmp::Le, a, b) == true);
        assert(fuel > 0);
        le_trace(a + 1, b, (fuel - 1) as nat);
    }
}

// the accepted ascending shapes, as the table spells them
proof fn lt_recovery_preserves_the_trace(start: int, bound: int, fuel: nat)
    requires start <= bound - 1, bound > i64_min(), fuel >= (bound - start) as nat,
    ensures decide(Cmp::Lt, 1, start, bound) == Some((start, bound - 1)),
            while_run(Cmp::Lt, 1, start, bound, fuel) == for_run(start, bound - 1),
            while_run(Cmp::Lt, 1, start, bound, fuel).len() == (bound - start) as nat,
{
    lt_trace(start, bound, fuel);
    for_run_len(start, bound - 1);
}

proof fn le_recovery_preserves_the_trace(start: int, bound: int, fuel: nat)
    requires start <= bound, fuel >= (bound - start + 1) as nat,
    ensures decide(Cmp::Le, 1, start, bound) == Some((start, bound)),
            while_run(Cmp::Le, 1, start, bound, fuel) == for_run(start, bound),
            while_run(Cmp::Le, 1, start, bound, fuel).len() == (bound - start + 1) as nat,
{
    le_trace(start, bound, fuel);
    for_run_len(start, bound);
}

// the descending shapes are refused: neither `Gt` nor `Ge` fires, at any
// bound and for any step
proof fn descending_is_refused(a: int, b: int)
    ensures decide(Cmp::Gt, -1, a, b) == None::<(int, int)>,
            decide(Cmp::Ge, -1, a, b) == None::<(int, int)>,
            fires(Cmp::Gt, -1, Some(a), b, true, false, false, false)
                == None::<(int, int)>,
            fires(Cmp::Ge, -1, Some(a), b, true, false, false, false)
                == None::<(int, int)>,
{
}

// the refused shapes
proof fn the_table_refuses_what_it_cannot_express()
{
    assert(decide(Cmp::Lt, 2, 0, 3) == None::<(int, int)>) by (compute_only);
    assert(decide(Cmp::Lt, -1, 3, 0) == None::<(int, int)>) by (compute_only);
    assert(decide(Cmp::Gt, 1, 0, 3) == None::<(int, int)>) by (compute_only);
    assert(decide(Cmp::Lt, 1, 3, 3) == None::<(int, int)>) by (compute_only);
    assert(decide(Cmp::Gt, -1, 3, 3) == None::<(int, int)>) by (compute_only);
    assert(decide(Cmp::Lt, 1, 0, 1) == Some((0, 0))) by (compute_only);
    assert(decide(Cmp::Le, 1, 0, 3) == Some((0, 3))) by (compute_only);
    assert(decide(Cmp::Gt, -1, 3, 0) == None::<(int, int)>) by (compute_only);
    assert(decide(Cmp::Ge, -1, 3, 0) == None::<(int, int)>) by (compute_only);
}

// the counter AFTER the loop: the escape guard is what makes this irrelevant
pub open spec fn while_final(cmp: Cmp, step: int, i: int, bound: int, fuel: nat) -> int
    decreases fuel,
{
    if fuel == 0 || !test(cmp, i, bound) { i } else { while_final(cmp, step, i + step, bound, (fuel - 1) as nat) }
}

// the For leaves the loop variable at its last ITERATED value (`hi`)
pub open spec fn for_final(lo: int, hi: int) -> int { hi }

// the general law: the `while` leaves the counter AT the bound
proof fn while_final_lt(a: int, b: int, fuel: nat)
    requires a <= b, fuel >= (b - a) as nat,
    ensures while_final(Cmp::Lt, 1, a, b, fuel) == b,
    decreases (b - a) as nat,
{
    if a == b {
    } else {
        assert(fuel > 0);
        assert(while_final(Cmp::Lt, 1, a, b, fuel)
            == while_final(Cmp::Lt, 1, a + 1, b, (fuel - 1) as nat));
        while_final_lt(a + 1, b, (fuel - 1) as nat);
    }
}

// ... while the `For` leaves it at the last ITERATED value, so the two
// forms disagree after the loop: this is why the escape guard exists.
proof fn the_escape_guard_is_load_bearing(a: int, b: int, fuel: nat)
    requires a < b, fuel >= (b - a) as nat,
    ensures while_final(Cmp::Lt, 1, a, b, fuel) == b,
            for_final(a, b - 1) == b - 1,
            while_final(Cmp::Lt, 1, a, b, fuel) != for_final(a, b - 1),
{
    while_final_lt(a, b, fuel);
}

proof fn post_loop_counter_differs(fuel: nat)
    requires fuel >= 3,
    ensures while_final(Cmp::Lt, 1, 0, 3, fuel) == 3,
            for_final(0, 2) == 2,
            while_final(Cmp::Lt, 1, 0, 3, fuel) != for_final(0, 2),
{
    assert(fuel > 0);
    assert(while_final(Cmp::Lt, 1, 0, 3, fuel)
        == while_final(Cmp::Lt, 1, 1, 3, (fuel - 1) as nat));
    assert(fuel - 1 > 0);
    assert(while_final(Cmp::Lt, 1, 1, 3, (fuel - 1) as nat)
        == while_final(Cmp::Lt, 1, 2, 3, (fuel - 2) as nat));
    assert(fuel - 2 > 0);
    assert(while_final(Cmp::Lt, 1, 2, 3, (fuel - 2) as nat)
        == while_final(Cmp::Lt, 1, 3, 3, (fuel - 3) as nat));
    assert(while_final(Cmp::Lt, 1, 3, 3, (fuel - 3) as nat) == 3);
}

// ── the firing guard, as try_convert_at orders it ──────────────────────
// `start` is the initial value the immediately-preceding Assign supplies
// (None = no `i = literal` there); `rest_mentions` is the body scan
// (`stmt_mentions` over everything but the trailing increment);
// `after_mentions` the post-loop scan; `continue_in_body` is the separate
// statement scan (`stmt_has_continue`) the transform now runs.
pub open spec fn fires(
    cmp: Cmp,
    step: int,
    start: Option<int>,
    bound: int,
    tail_is_increment: bool,
    rest_mentions: bool,
    after_mentions: bool,
    continue_in_body: bool,
) -> Option<(int, int)> {
    match start {
        None => None,
        Some(a) => {
            if !tail_is_increment || rest_mentions || after_mentions || continue_in_body {
                None
            } else {
                decide(cmp, step, a, bound)
            }
        }
    }
}

proof fn the_ascending_recovery_matches_the_while(start: int, bound: int, fuel: nat)
    requires start <= bound - 1, bound > i64_min(), fuel >= (bound - start) as nat,
    ensures fires(Cmp::Lt, 1, Some(start), bound, true, false, false, false)
                == Some((start, bound - 1)),
            fires(Cmp::Lt, 1, Some(start), bound, true, false, false, false)
                != None::<(int, int)>,
            while_run(Cmp::Lt, 1, start, bound, fuel) == for_run(start, bound - 1),
{
    lt_recovery_preserves_the_trace(start, bound, fuel);
}

proof fn the_le_recovery_matches_the_while(start: int, bound: int, fuel: nat)
    requires start <= bound, fuel >= (bound - start + 1) as nat,
    ensures fires(Cmp::Le, 1, Some(start), bound, true, false, false, false)
                == Some((start, bound)),
            while_run(Cmp::Le, 1, start, bound, fuel) == for_run(start, bound),
{
    le_recovery_preserves_the_trace(start, bound, fuel);
}

// every structural guard is load-bearing: each refusal, and why
proof fn the_structural_guards_refuse()
{
    // no `i = literal` immediately before the loop
    assert(fires(Cmp::Lt, 1, None::<int>, 3, true, false, false, false)
        == None::<(int, int)>) by (compute_only);
    // the body's last statement is not the increment
    assert(fires(Cmp::Lt, 1, Some(0), 3, false, false, false, false)
        == None::<(int, int)>) by (compute_only);
    // the body mentions the counter elsewhere (a second writer / a read)
    assert(fires(Cmp::Lt, 1, Some(0), 3, true, true, false, false)
        == None::<(int, int)>) by (compute_only);
    // the counter escapes: read after the loop
    assert(fires(Cmp::Lt, 1, Some(0), 3, true, false, true, false)
        == None::<(int, int)>) by (compute_only);
    // the body contains a `continue`: the trailing increment can be skipped
    assert(fires(Cmp::Lt, 1, Some(0), 3, true, false, false, true)
        == None::<(int, int)>) by (compute_only);
    // the accepted control
    assert(fires(Cmp::Lt, 1, Some(0), 3, true, false, false, false)
        == Some((0, 2))) by (compute_only);
}

// ── `continue`: the defect the expression-only scan could not see ──────
// In the `while`, `continue` skips the trailing increment, so the counter
// never advances; the `For` always advances. The fix refuses the loop
// (`fires` consults `continue_in_body`); these traces show what that
// guard prevents.
pub open spec fn while_continue_run(i: int, bound: int, fuel: nat) -> Seq<int>
    decreases fuel,
{
    if fuel == 0 || !(i < bound) {
        Seq::empty()
    } else {
        seq![i] + while_continue_run(i, bound, (fuel - 1) as nat)
    }
}

proof fn continue_run_len(i: int, bound: int, fuel: nat)
    requires i < bound,
    ensures while_continue_run(i, bound, fuel).len() == fuel,
    decreases fuel,
{
    if fuel == 0 {
    } else {
        continue_run_len(i, bound, (fuel - 1) as nat);
    }
}

proof fn the_continue_guard_refuses_the_stalling_body(fuel: nat)
    requires fuel >= 3,
    ensures fires(Cmp::Lt, 1, Some(0), 2, true, false, false, true)
                == None::<(int, int)>,
            while_continue_run(0, 2, fuel).len() == fuel,
            for_run(0, 1).len() == 2,
            while_continue_run(0, 2, fuel) != for_run(0, 1),
{
    continue_run_len(0, 2, fuel);
    for_run_len(0, 1);
}

// ── the i64 corners are refused, not wrapped ───────────────────────────
proof fn the_gt_corner_is_refused(fuel: nat)
    ensures end_of(Cmp::Gt, -1, i64_max()) == None,
            decide(Cmp::Gt, -1, i64_max(), i64_max()) == None,
            while_run(Cmp::Gt, -1, i64_max(), i64_max(), fuel) == Seq::<int>::empty(),
{
    assert(!test(Cmp::Gt, i64_max(), i64_max()));
}

proof fn the_lt_corner_is_refused(fuel: nat)
    ensures end_of(Cmp::Lt, 1, i64_min()) == None,
            decide(Cmp::Lt, 1, i64_min(), i64_min()) == None,
            while_run(Cmp::Lt, 1, i64_min(), i64_min(), fuel) == Seq::<int>::empty(),
{
    assert(!test(Cmp::Lt, i64_min(), i64_min()));
}


// ── the four correct-behaviour theorems, anchored against the pre-fix model ──
//
// Each theorem states what the FIXED transform MUST do on one bug shape and
// is refuted by the PRE-FIX version of the same decision function. The
// `prefix_*` specs below are the pre-fix code (`3d12ac12^`): they accept the
// descending shape, ignore `continue`, wrap the corner, and normalise the
// empty range. A theorem that passes on `fires`/`end_of` but fails on its
// `prefix_*` twin is therefore anchored: it provably failed before the fix.

// the pre-fix `end` table: descending accepted, unchecked subtraction
pub open spec fn prefix_end_of(cmp: Cmp, step: int, bound: int) -> Option<int> {
    match cmp {
        Cmp::Lt => if step == 1 { Some(bound - 1) } else { None },
        Cmp::Le => if step == 1 { Some(bound) } else { None },
        Cmp::Gt => if step == -1 { Some(bound + 1) } else { None },
        Cmp::Ge => if step == -1 { Some(bound) } else { None },
    }
}

// the pre-fix decision: descends and NORMALISES to lo<=hi, ignores continue
pub open spec fn prefix_decide(cmp: Cmp, step: int, start: int, bound: int) -> Option<(int, int)> {
    match prefix_end_of(cmp, step, bound) {
        None => None,
        Some(e) => {
            let (lo, hi) = if step > 0 { (start, e) } else { (e, start) };
            if lo > hi { None } else { Some((lo, hi)) }
        }
    }
}

// BUG 1: a descending `Gt` loop with step -1 must NOT be recovered as an
// ascending Range. The fixed `end_of` refuses it (`None`); the pre-fix table
// returns the normalised ascending pair, which is a different loop.
proof fn the_descending_gt_is_refused_correctly(start: int, bound: int)
    requires bound + 1 <= start, // the pre-fix normalised range is non-empty
    ensures end_of(Cmp::Gt, -1, bound) == None,
            fires(Cmp::Gt, -1, Some(start), bound, true, false, false, false)
                == None::<(int, int)>,
            prefix_decide(Cmp::Gt, -1, start, bound).is_some(),
            prefix_decide(Cmp::Gt, -1, start, bound) != Some((start, bound - 1)),
{
}

// BUG 2: a body with a `continue` must NOT be recovered. The fixed `fires`
// refuses when `continue_in_body`; the pre-fix decision ignores it and
// returns a pair.
proof fn the_continue_body_is_refused_correctly()
    ensures fires(Cmp::Lt, 1, Some(0), 10, true, false, false, true)
                == None::<(int, int)>,
            prefix_decide(Cmp::Lt, 1, 0, 10) == Some((0, 9)),
            fires(Cmp::Lt, 1, Some(0), 10, true, false, false, false)
                == Some((0, 9)),
{
}

// BUG 3: the i64::MIN `Lt` bound must be refused, not wrapped. The fixed
// `end_of` returns `None`; the pre-fix `prefix_end_of` would compute
// `i64_min() - 1` and (in i64) wrap to i64::MAX.
proof fn the_lt_min_bound_is_refused_correctly()
    ensures end_of(Cmp::Lt, 1, i64_min()) == None,
            fires(Cmp::Lt, 1, Some(0), i64_min(), true, false, false, false)
                == None::<(int, int)>,
            // the pre-fix table would compute bound - 1 with NO check, a
            // bound one below the i64 range the fixed refuses
            prefix_end_of(Cmp::Lt, 1, i64_min()) == Some(i64_min() - 1),
            prefix_end_of(Cmp::Lt, 1, i64_min()) != end_of(Cmp::Lt, 1, i64_min()),
{
}

// BUG 4: a descending loop whose counter starts AT the bound (the empty
// descending range, e.g. `i = 10; while (i >= 10) { ...; i -= 1 }`) must NOT
// be normalised into an ascending Range. The pre-fix `lo/hi` swap produced
// `Range { start: 10, end: 10 }` and accepted it; the fixed `end_of` refuses
// every `Gt`/`Ge`, so `fires` returns `None`.
proof fn the_empty_range_is_refused_correctly()
    ensures end_of(Cmp::Ge, -1, 10) == None,
            fires(Cmp::Ge, -1, Some(10), 10, true, false, false, false)
                == None::<(int, int)>,
            prefix_end_of(Cmp::Ge, -1, 10) == Some(10),
            prefix_decide(Cmp::Ge, -1, 10, 10) == Some((10, 10)),
{
}

fn main() {}
}
