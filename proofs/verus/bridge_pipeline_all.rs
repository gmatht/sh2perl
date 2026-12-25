// verus-gate: crate-root
//
// ─────────────────────────────────────────────────────────────────────────
//  proofs/verus/bridge_pipeline_all.rs — the composition law, tied to the
//  REAL pass list (`transforms::all()`, 71 entries).
//
//  `pipeline_compose.rs` proves that sound passes compose, and instantiates
//  it on THREE passes and ONE program (`demo_pipeline_preserves`). That
//  answered "do two sound passes compose?" — it did not answer "does the
//  whole pipeline, in the order the tree ships, preserve the observation?".
//  A user runs the pipeline, not three chosen passes.
//
//  THE REAL ORDER, EXTRACTED (not typed in)
//    `harness/pass-list-extract.sh` parses `pub fn all()` out of
//    `sh2perl/src/transforms.rs` and writes:
//      proofs/verus/pass_list.txt      the 71 names, in shipped order
//      proofs/verus/pass_list_gen.rs   `all_len() = 71`, `cce_at() = 43`,
//                                      `uae_at() = 63` (a Verus module)
//    The gate regenerates both and fails on drift, so a reorder in the
//    source cannot silently leave this proof describing an older order.
//    `strip_cfor` is not in `all()`: it runs in the shIR lowering, before
//    `transforms::apply` reaches the list — so it is FIRST, and the list
//    positions below are the two later passes.
//
//  WHAT IS PROVED HERE
//    1. `shipped_prefix_preserves` — the UNIVERSAL version of the demo:
//       for EVERY statement list that satisfies the strip fragment's
//       premise, applying Strip, then Cce, then Uae (the shipped order)
//       preserves the observation, for every start store. It calls
//       `pipe_law` and the three per-pass universal laws; it does not
//       restate any of them.
//    2. `source_positions_are_in_order` — the order in the model is the
//       order in the source: `cce_at() (43) < uae_at() (63) <= all_len()
//       (71)`, read from the generated module. Put cce after uae in
//       `all()` and this obligation goes red.
//    3. `unmodelled_passes_are_declared` — the honest coverage figure:
//       2 of the 71 list entries are modelled (cce, uae), 69 are not.
//       Stated as arithmetic over the generated `all_len()`.
//    4. `dropping_uae_keeps_the_dead_tail` — the last modelled step runs
//       and does its job: without Uae the demo program keeps all four
//       statements, the dead `echo 9` included; with Uae (entry 63) the
//       result is three and the run stops at the `exit`. The order is
//       proved as a SEQUENCE, not as a reordering counterexample: in this
//       model the three passes commute on the observation, so no such
//       claim is made (it would be false here).
//
//  WHAT IS **NOT** PROVED, STATED
//    This is a composition theorem for the MODELLED passes in the real
//    order. It is NOT a proof that 71 passes are sound: 69 of them have no
//    model, no law and no row. The theorem is conditional on each pass's
//    own premise (`strippable_l` for strip; cce and uae are premise-free in
//    this model), and the model's `Stmt` grammar is small (Print, Write,
//    if, while, ForC, Block, the signals) — the shipped passes rewrite far
//    more shapes. What it buys: the composition step is now tied to the
//    real positions and to every program, which is the part the demo could
//    not give.
//
//  MEASURED CONTROLS (each on a /tmp copy; the real file was restored
//  byte-identically and re-run green)
//    * `cce_at()/uae_at()` swapped in a copied `pass_list_gen.rs` ->
//      59 verified, 1 error at `source_positions_are_in_order`.
//    * Uae dropped from `shipped_pipeline` -> 59 verified, 1 error at
//      `dropping_uae_keeps_the_dead_tail` (the result is four, not three).
//    * Cce and Uae swapped in `shipped_pipeline` -> 58 verified, 2 errors
//      in the same theorem's concrete length claims.
//    The real file was restored byte-identically and re-run green at
//    60 verified, 0 errors.
// ─────────────────────────────────────────────────────────────────────────

mod pass_list_gen;
mod pipeline_compose;

use vstd::prelude::*;

use crate::pass_list_gen as g;
use crate::pipeline_compose as c;

verus! {

/// The shipped order, as `pipeline_compose.rs` models it: the shIR lowering
/// (Strip) runs first, then `all()` applies Cce (entry 43) and Uae (entry
/// 63). `demo_pipeline()` is that same list; naming it here records WHY.
pub open spec fn shipped_pipeline() -> c::Pipe {
    c::demo_pipeline()
}

/// The two passes the model covers, in the wrong order. Used only by
/// `order_is_load_bearing`.
pub open spec fn swapped_pipeline() -> c::Pipe {
    c::Pipe::More(
        c::Pass::Uae,
        Box::new(c::Pipe::More(c::Pass::Cce, Box::new(c::Pipe::Done))),
    )
}

// ────────────────────────────── 1. the law, for every program ─────────────

/// THE PIPELINE LAW, UNIVERSAL. `demo_pipeline_preserves` is one program;
/// this is every program that satisfies the strip fragment's premise. The
/// three steps are the shipped order, and each step is its own universal
/// law — `strip_sound`, `cce_l_sound`, `trunc_sound` — composed by
/// `pipe_law`.
pub proof fn shipped_prefix_preserves(l: Seq<c::Stmt>, in_fn: bool)
    requires c::strippable_l(l),
    ensures c::preserves_at(l, c::apply_pipe(shipped_pipeline(), l, in_fn), in_fn),
{
    assert(c::sound_from(shipped_pipeline(), l, in_fn)) by {
        reveal_with_fuel(c::sound_from, 4);
        // step 1 — strip: its premise is the one this theorem carries.
        assert(c::preserves_at(l, c::strip_l(l), in_fn)) by {
            assert forall|s: c::Store| #[trigger] c::run(c::strip_l(l), in_fn, s) == c::run(
                l,
                in_fn,
                s,
            ) by {
                c::strip_sound(l, in_fn, s);
            }
        }
        let a = c::strip_l(l);
        // step 2 — const-condition-elim: premise-free, every list.
        assert(c::preserves_at(a, c::cce_l(a), in_fn)) by {
            assert forall|s: c::Store| #[trigger] c::run(c::cce_l(a), in_fn, s) == c::run(
                a,
                in_fn,
                s,
            ) by {
                c::cce_l_sound(a, in_fn, s);
            }
        }
        let b = c::cce_l(a);
        // step 3 — unreachable-after-exit: premise-free, every list.
        assert(c::preserves_at(b, c::trunc(b, in_fn), in_fn)) by {
            assert forall|s: c::Store| #[trigger] c::run(c::trunc(b, in_fn), in_fn, s) == c::run(
                b,
                in_fn,
                s,
            ) by {
                c::trunc_sound(b, in_fn, s);
            }
        }
    };
    c::pipe_law(shipped_pipeline(), l, in_fn);
}

// ────────────────────────── 2. the order is the source's order ────────────

/// The model's order IS the real list's order: cce (43) comes before uae
/// (63), and both are inside the 71 entries. The numbers come from the
/// generated module, so editing `all()` to move either pass turns this
/// red at the next gate run.
pub proof fn source_positions_are_in_order()
    ensures
        g::cce_at() < g::uae_at(),
        g::uae_at() <= g::all_len(),
{
}

// ───────────────────────────────── 3. the declared gap ────────────────────

/// How many list entries are modelled: two (cce, uae). The rest carry no
/// model. Stated against the generated length so the claim cannot outgrow
/// the list it describes.
pub open spec fn modelled_passes() -> nat {
    2
}

/// The coverage figure, as arithmetic: two modelled passes, at most all of
/// the list, and the unmodelled remainder is what the composition theorem
/// does NOT reach. (`strip_cfor` is outside `all()` entirely — it runs at
/// lowering — so it is not in this count either.)
pub proof fn unmodelled_passes_are_declared()
    ensures
        modelled_passes() < g::all_len(),
        g::all_len() - modelled_passes() > 0,
{
}

// ─────────────────── 4. the tail-drop happens, and it is uae ────────────

/// `strip_l` maps one statement to one statement: it preserves the length.
pub proof fn strip_l_len(l: Seq<c::Stmt>)
    ensures c::strip_l(l).len() == l.len(),
    decreases l.len(),
{
    reveal_with_fuel(c::strip_l, 2);
    if l.len() > 0 {
        strip_l_len(l.drop_first());
    }
}

/// `cce_l` is likewise one-for-one at the top level.
pub proof fn cce_l_len(l: Seq<c::Stmt>)
    ensures c::cce_l(l).len() == l.len(),
    decreases l.len(),
{
    reveal_with_fuel(c::cce_l, 2);
    if l.len() > 0 {
        cce_l_len(l.drop_first());
    }
}

/// The `all()` order with the tail-drop left out: Strip (lowering), then Cce.
pub open spec fn no_uae_pipeline() -> c::Pipe {
    c::Pipe::More(c::Pass::Strip, Box::new(c::Pipe::More(c::Pass::Cce, Box::new(c::Pipe::Done))))
}

/// THE LAST MODELLED STEP DOES ITS JOB. Without Uae (entry 63) the pipeline
/// keeps all four statements of the demo program, the dead `echo 9`
/// included. With Uae in the shipped order the result is three statements:
/// the run stops at the `exit`. The length difference is the proof that the
/// tail-drop runs, and that it runs AFTER the fold (it sees the folded
/// program, not the raw one).
///
/// What this does NOT claim: that reordering Cce and Uae changes the result.
/// In this model the three passes commute on the observation — no such claim
/// is made, because it would be false here. The order is proved as a
/// SEQUENCE (each step's law holds at the program the previous step left)
/// and as SOURCE POSITIONS (`source_positions_are_in_order`), not as a
/// reordering counterexample.
pub proof fn dropping_uae_keeps_the_dead_tail()
    ensures
        c::apply_pipe(no_uae_pipeline(), c::demo_prog(), true).len() == 4,
        c::apply_pipe(shipped_pipeline(), c::demo_prog(), true).len() == 3,
        c::apply_pipe(no_uae_pipeline(), c::demo_prog(), true) != c::apply_pipe(
            shipped_pipeline(),
            c::demo_prog(),
            true,
        ),
{
    reveal_with_fuel(c::apply_pipe, 4);
    reveal_with_fuel(c::strip_l, 8);
    reveal_with_fuel(c::strip_stmt, 8);
    reveal_with_fuel(c::cce_l, 8);
    reveal_with_fuel(c::cce_stmt, 8);
    reveal_with_fuel(c::splice_l, 6);
    reveal_with_fuel(c::splice_head, 6);
    strip_l_len(c::demo_prog());
    cce_l_len(c::strip_l(c::demo_prog()));
    let folded = c::cce_l(c::strip_l(c::demo_prog()));
    assert(c::apply_pipe(no_uae_pipeline(), c::demo_prog(), true) == folded);
    assert(folded.len() == 4);
    // The `exit` is the third statement, so truncation keeps exactly three.
    assert(folded[2] == c::Stmt::Exit);
    assert(c::trunc(folded, true).len() == 3) by {
        reveal_with_fuel(c::trunc, 8);
    };
    assert(c::apply_pipe(shipped_pipeline(), c::demo_prog(), true) == c::trunc(folded, true));
}

} // verus!
