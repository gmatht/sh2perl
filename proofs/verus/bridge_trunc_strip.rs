// verus-gate: crate-root
//
// ─────────────────────────────────────────────────────────────────────────
//  proofs/verus/bridge_trunc_strip.rs — ONE LAW PER FACT.
//
//  Three files prove the truncation fact and two prove the strip fact, each
//  in its own model:
//
//    uae_terminators.rs  trunc_sound    every terminator kind, own Stmt/run
//    pipeline_compose.rs trunc_sound     the signal arms, own Stmt/run
//    elim_trio.rs        uae_sound       the direct `exit` only, abort run
//    strip.rs            strip_preserves_lowering  the ForInit lowering
//    pipeline_compose.rs strip_sound     the same rewrite, own Stmt/run
//
//  Five files, two facts. The files cannot import each other: Verus verifies
//  ONE crate root, so `verus a.rs b.rs` is rejected. This file is that crate
//  root — `mod` declarations make the five models one crate, so the claims
//  below call the real lemmas instead of restating them.
//
//  WHAT IS CERTIFIED HERE (and what that buys)
//
//    1. `verdicts_agree` — on the statement shapes all three grammars share
//       (`core`), the uae verdict and the compose verdict are the SAME
//       decision: `terminates_u(st) == terminates_c(view_c(st))`. So the two
//       passes cut the list at the same statement; they do not merely both
//       "look right".
//    2. `truncs_agree` — on that core the two truncations emit the SAME
//       sequence, statement for statement (`view_l(trunc_u(l)) ==
//       trunc_c(view_l(l))`). With (1) this is the certificate that
//       `uae_terminators::trunc_sound` and `pipeline_compose::trunc_sound`
//       state ONE fact, in two run models.
//    3. `elim_decision_is_the_exit_instance` — elim_trio's exit-only cut is
//       the `Exit` instance of that same decision (`view_e(uae_trunc(l)) ==
//       trunc_u(view_e_l(l), false)`), so its `uae_sound` is the abort-model
//       statement of the instance that the general law already covers.
//    4. `strip_shape_is_the_lowered_recipe` — compose's `strip_stmt` on
//       `ForC` produces exactly the three ingredients strip.rs's
//       `run_lowered` runs: the init once, then a loop whose body is
//       `splice(body, step) ++ step`. One rewrite, two statements of it.
//
//  THE COUNT THIS FILE DOES NOT CLAIM
//    It adds no new pass coverage. It is the licence for VERUS.md to list the
//    older laws as INSTANCES of the newer ones instead of as separate
//    coverage, and for the totals to stop counting one fact twice. It is
//    verified by the gate, so the licence cannot rot.
//
//  WHAT IS OUT OF REACH, stated rather than hidden
//    The three run models are NOT identified with each other: `run` in
//    uae_terminators returns `(Seq<int>, Sig)`, `run` in pipeline_compose
//    returns `(Seq<int>, Sig, Store)`, and elim_trio's `run_abort` returns
//    `(Store, Seq<Ev>)` under an abort flag. Proving one joint run law would
//    need a refinement proof between all three state spaces. That is a
//    different project. What is proved here is the DECISION and the REWRITE
//    agreement, which is exactly the part the three files duplicate. The
//    per-model run-preservation laws stay where they are; nothing here
//    substitutes for them.
//
//    `strip.rs` models the lowering as combinators over a `Block`, not as a
//    `Stmt` value, so (4) is a shape theorem in the compose model plus the
//    citation of `strip::strip_preserves_lowering` (the store-level law).
//    The two strip laws are not derived from each other; they are one
//    rewrite proved in two models, and (4) pins the shared recipe.
//
//  MEASURED (2026-12-14, each mutant on a /tmp copy, this file restored
//  byte-identically from the clean copy and re-run green)
//    verus --crate-type=lib --triggers-mode silent --rlimit 40 \
//        bridge_trunc_strip.rs            -> 161 verified, 0 errors
//    `view_c(Exit) = Return`        -> 160/1, verdicts_agree red (the two
//                                      verdicts no longer agree on the core)
//    `view_e(Exit) = Print(0)`      -> 160/1, elim_decision_is_the_exit_
//                                      instance red (elim's cut vanishes)
//    the recipe loses the `++ step` -> 160/1, strip_shape_is_the_lowered_
//                                      recipe red (a different rewrite)
//    Dropping the `If` branches from `view_c` stays GREEN, and that is not a
//    hole: the equality still holds, because the verdict never looks inside
//    an `If` and both recursions then agree on the emptied shape. It is a
//    reminder that the certificate is about the decision and the shape, not
//    about what the statements mean — the run models are where meaning lives.
//
//  Called lemmas, so the dependency is mechanical:
//    uae_terminators::{trunc_sound (called), terminates, trunc, trunc_stmt}
//    pipeline_compose::{terminates, trunc, trunc_stmt, splice_l}
//    elim_trio::uae_trunc
//  `elim_trio::uae_sound` is private (`proof fn`, not `pub proof fn`), so it
//  is cited in prose only; (3) relates the DECISIONS, which is the fact it
//  states.
// ─────────────────────────────────────────────────────────────────────────

mod elim_trio;
mod pipeline_compose;
mod strip;
mod uae_terminators;

use vstd::prelude::*;

use crate::elim_trio as e;
use crate::pipeline_compose as c;
use crate::uae_terminators as u;

verus! {

// ──────────────────────────────── the shared core of the three grammars ──

/// The statements all three grammars have: prints/outputs, the signal
/// terminators, `if`, and a block. The loop arm is NOT in the core: the uae
/// model proves it and the compose model deliberately leaves it out (its
/// header says the loop arms live in uae_terminators.rs), so there is no
/// duplicate claim to certify there. `Case` and `BreakCall` are uae-only.
pub open spec fn core(st: u::Stmt) -> bool
    decreases u::ssize(st),
{
    match st {
        u::Stmt::Print(_) => true,
        u::Stmt::Exit => true,
        u::Stmt::Return => true,
        u::Stmt::Break => true,
        u::Stmt::Continue => true,
        u::Stmt::If { then, els, .. } => core_l(then) && core_l(els),
        u::Stmt::Block(b) => core_l(b),
        _ => false,
    }
}

pub open spec fn core_l(l: Seq<u::Stmt>) -> bool
    decreases u::lsize(l),
{
    if l.len() == 0 {
        true
    } else {
        core(l[0]) && core_l(l.drop_first())
    }
}

/// The core, seen in the compose model. Statements outside the core map to
/// the empty block, which is a non-terminator in both models; every theorem
/// below requires `core`/`core_l`, so that arm is never reached on a claim.
pub open spec fn view_c(st: u::Stmt) -> c::Stmt
    decreases u::ssize(st),
{
    match st {
        u::Stmt::Print(n) => c::Stmt::Print(n),
        u::Stmt::Exit => c::Stmt::Exit,
        u::Stmt::Return => c::Stmt::Return,
        u::Stmt::Break => c::Stmt::Break,
        u::Stmt::Continue => c::Stmt::Continue,
        u::Stmt::If { cond, then, els } => c::Stmt::If {
            cond,
            then: view_cl(then),
            els: view_cl(els),
        },
        u::Stmt::Block(b) => c::Stmt::Block(view_cl(b)),
        _ => c::Stmt::Block(Seq::empty()),
    }
}

pub open spec fn view_cl(l: Seq<u::Stmt>) -> Seq<c::Stmt>
    decreases u::lsize(l),
{
    if l.len() == 0 {
        Seq::empty()
    } else {
        seq![view_c(l[0])].add(view_cl(l.drop_first()))
    }
}

/// (1) THE VERDICT AGREEMENT. On the core, the two passes make one decision.
pub proof fn verdicts_agree(st: u::Stmt, in_fn: bool)
    requires core(st),
    ensures u::terminates(st, in_fn) == c::terminates(view_c(st), in_fn),
{
    reveal_with_fuel(view_c, 2);
}

/// `view_cl` on a cons, the shape every induction step below needs.
pub proof fn view_cl_cons(h: u::Stmt, t: Seq<u::Stmt>)
    ensures view_cl(seq![h].add(t)) == seq![view_c(h)].add(view_cl(t)),
{
    assert(view_cl(seq![h].add(t)) == seq![view_c((seq![h].add(t))[0])].add(
        view_cl((seq![h].add(t)).drop_first())
    )) by {
        reveal_with_fuel(view_cl, 3);
    };
    assert((seq![h].add(t))[0] == h);
    assert((seq![h].add(t)).drop_first() == t);
}

/// The head's cut alone.
pub proof fn view_trunc_stmt(st: u::Stmt, in_fn: bool)
    requires core(st),
    ensures view_c(u::trunc_stmt(st, in_fn)) == c::trunc_stmt(view_c(st), in_fn),
    decreases u::ssize(st),
{
    reveal_with_fuel(u::trunc_stmt, 2);
    reveal_with_fuel(c::trunc_stmt, 2);
    reveal_with_fuel(view_c, 2);
    match st {
        u::Stmt::If { then, els, .. } => {
            truncs_agree(then, in_fn);
            truncs_agree(els, in_fn);
        },
        u::Stmt::Block(b) => {
            truncs_agree(b, in_fn);
        },
        _ => {},
    }
}

/// (2) THE TRUNCATION AGREEMENT. On the core, one fact, two run models.
pub proof fn truncs_agree(l: Seq<u::Stmt>, in_fn: bool)
    requires core_l(l),
    ensures view_cl(u::trunc(l, in_fn)) == c::trunc(view_cl(l), in_fn),
    decreases u::lsize(l),
{
    if l.len() == 0 {
        assert(view_cl(l) == Seq::empty()) by {
            reveal_with_fuel(view_cl, 2);
        };
        assert(u::trunc(l, in_fn) == Seq::empty()) by {
            reveal_with_fuel(u::trunc, 2);
        };
        assert(c::trunc(view_cl(l), in_fn) == Seq::empty()) by {
            reveal_with_fuel(c::trunc, 2);
        };
        assert(view_cl(u::trunc(l, in_fn)) == Seq::<c::Stmt>::empty()) by {
            reveal_with_fuel(view_cl, 2);
        };
    } else {
        let h = l[0];
        let t = l.drop_first();
        assert(l =~= seq![h].add(t));
        assert(core(h) && core_l(t)) by {
            reveal_with_fuel(core_l, 2);
        };
        view_cl_cons(h, t);
        verdicts_agree(h, in_fn);
        view_trunc_stmt(h, in_fn);
        let ut = u::trunc(l, in_fn);
        let ct = c::trunc(view_cl(l), in_fn);
        assert(c::trunc(view_cl(l), in_fn) == (if c::terminates(view_cl(l)[0], in_fn) {
            seq![view_cl(l)[0]]
        } else {
            seq![c::trunc_stmt(view_cl(l)[0], in_fn)].add(c::trunc(view_cl(l).drop_first(), in_fn))
        })) by {
            reveal_with_fuel(c::trunc, 3);
        };
        assert(view_cl(l)[0] == view_c(h));
        assert(view_cl(l).drop_first() == view_cl(t));
        assert(u::trunc(l, in_fn) == (if u::terminates(h, in_fn) {
            seq![h]
        } else {
            seq![u::trunc_stmt(h, in_fn)].add(u::trunc(t, in_fn))
        })) by {
            reveal_with_fuel(u::trunc, 3);
        };
        if u::terminates(h, in_fn) {
            assert(c::terminates(view_c(h), in_fn));
            view_cl_cons(h, Seq::<u::Stmt>::empty());
            assert(view_cl(Seq::<u::Stmt>::empty()) == Seq::<c::Stmt>::empty()) by {
                reveal_with_fuel(view_cl, 2);
            };
            assert(view_cl(u::trunc(l, in_fn)) == seq![view_c(h)]);
            assert(c::trunc(view_cl(l), in_fn) == seq![view_c(h)]);
        } else {
            assert(!c::terminates(view_c(h), in_fn));
            truncs_agree(t, in_fn);
            view_cl_cons(u::trunc_stmt(h, in_fn), u::trunc(t, in_fn));
            assert(view_cl(u::trunc(l, in_fn)) == seq![view_c(u::trunc_stmt(h, in_fn))].add(
                view_cl(u::trunc(t, in_fn))
            ));
            assert(view_cl(u::trunc(l, in_fn)) == c::trunc(view_cl(l), in_fn));
        }
    }
}

// ────────────────────────────── elim_trio's exit-only cut as the instance ──

/// elim_trio's model, seen in the uae model: `Exit` stays `Exit`, `Return`
/// stays `Return` (a non-terminator at `in_fn = false`, which is the state
/// the instance is stated in), and every other statement is a print — a
/// non-terminator in the uae verdict too.
pub open spec fn view_e(st: e::Stmt) -> u::Stmt {
    match st {
        e::Stmt::Exit => u::Stmt::Exit,
        e::Stmt::Return => u::Stmt::Return,
        _ => u::Stmt::Print(0),
    }
}

pub open spec fn view_el(l: Seq<e::Stmt>) -> Seq<u::Stmt>
    decreases l.len(),
{
    if l.len() == 0 {
        Seq::empty()
    } else {
        seq![view_e(l[0])].add(view_el(l.drop_first()))
    }
}

pub proof fn view_el_cons(h: e::Stmt, t: Seq<e::Stmt>)
    ensures view_el(seq![h].add(t)) == seq![view_e(h)].add(view_el(t)),
{
    assert(view_el(seq![h].add(t)) == seq![view_e((seq![h].add(t))[0])].add(
        view_el((seq![h].add(t)).drop_first())
    )) by {
        reveal_with_fuel(view_el, 3);
    };
    assert((seq![h].add(t))[0] == h);
    assert((seq![h].add(t)).drop_first() == t);
}

pub proof fn view_e_not_exit(h: e::Stmt)
    requires h != e::Stmt::Exit,
    ensures view_e(h) != u::Stmt::Exit,
{
}

/// (3) elim_trio's decision IS the Exit instance of the general one: at
/// `in_fn = false` (top level, where the abort model is stated) the uae
/// truncation of the viewed list is the view of elim_trio's truncation. The
/// general law `uae_terminators::trunc_sound` therefore covers the list
/// elim_trio's `uae_sound` handles; that law is its abort-model statement.
pub proof fn elim_decision_is_the_exit_instance(l: Seq<e::Stmt>)
    ensures view_el(e::uae_trunc(l)) == u::trunc(view_el(l), false),
    decreases l.len(),
{
    if l.len() == 0 {
        assert(view_el(l) == Seq::empty()) by {
            reveal_with_fuel(view_el, 2);
        };
        assert(e::uae_trunc(l) == Seq::empty()) by {
            reveal_with_fuel(e::uae_trunc, 2);
        };
        assert(u::trunc(view_el(l), false) == Seq::empty()) by {
            reveal_with_fuel(u::trunc, 2);
        };
        assert(view_el(e::uae_trunc(l)) == Seq::<u::Stmt>::empty()) by {
            reveal_with_fuel(view_el, 2);
        };
    } else {
        let h = l[0];
        let t = l.drop_first();
        assert(l =~= seq![h].add(t));
        view_el_cons(h, t);
        assert(e::uae_trunc(l) == (if h == e::Stmt::Exit {
            seq![e::Stmt::Exit]
        } else {
            seq![h].add(e::uae_trunc(t))
        })) by {
            reveal_with_fuel(e::uae_trunc, 3);
        };
        assert(view_el(l)[0] == view_e(h));
        assert(view_el(l).drop_first() == view_el(t));
        assert(u::trunc(view_el(l), false) == (if u::terminates(view_el(l)[0], false) {
            seq![view_el(l)[0]]
        } else {
            seq![u::trunc_stmt(view_el(l)[0], false)].add(u::trunc(view_el(l).drop_first(), false))
        })) by {
            reveal_with_fuel(u::trunc, 3);
        };
        if h == e::Stmt::Exit {
            assert(view_e(h) == u::Stmt::Exit);
            assert(u::terminates(u::Stmt::Exit, false));
            view_el_cons(e::Stmt::Exit, Seq::<e::Stmt>::empty());
            assert(view_el(Seq::<e::Stmt>::empty()) == Seq::<u::Stmt>::empty()) by {
                reveal_with_fuel(view_el, 2);
            };
            assert(view_el(e::uae_trunc(l)) == seq![u::Stmt::Exit]);
            assert(u::trunc(view_el(l), false) == seq![u::Stmt::Exit]);
        } else {
            view_e_not_exit(h);
            assert(!u::terminates(view_e(h), false)) by {
            };
            assert(u::trunc_stmt(view_e(h), false) == view_e(h)) by {
                reveal_with_fuel(u::trunc_stmt, 2);
            };
            elim_decision_is_the_exit_instance(t);
            view_el_cons(h, e::uae_trunc(t));
            assert(view_el(e::uae_trunc(l)) == seq![view_e(h)].add(view_el(e::uae_trunc(t))));
            assert(view_el(e::uae_trunc(l)) == u::trunc(view_el(l), false));
        }
    }
}

// ─────────────────────────────── strip's lowered recipe (the same rewrite) ──

/// (4) compose's strip on one `ForC` produces exactly the recipe strip.rs's
/// `run_lowered` executes: `init` once, then a `WhileL` whose body is the
/// spliced body with the step appended — `splice(body, step) ++ step` — which
/// is `cat(splice(body, step), step)` on strip.rs's side.
pub proof fn strip_shape_is_the_lowered_recipe(
    init: Seq<c::Stmt>,
    cond_const: bool,
    cond: bool,
    step: Seq<c::Stmt>,
    body: Seq<c::Stmt>,
)
    ensures c::strip_stmt(c::Stmt::ForC {
        init,
        cond_const,
        cond,
        step,
        body,
    }) == c::Stmt::Block(init.add(seq![c::Stmt::WhileL {
        cond_const,
        cond,
        body: c::splice_l(body, step).add(step),
    }])),
{
    reveal_with_fuel(c::strip_stmt, 2);
}

/// The general law is CALLED on the elim instance's image, so the bridge's
/// dependency on it is a proof obligation and not a comment. compose's law
/// needs a `Store` and is a pass law over its own model, so it is cited.
pub proof fn the_general_laws_cover_the_instance(l: Seq<e::Stmt>)
    ensures view_el(e::uae_trunc(l)) == u::trunc(view_el(l), false),
{
    elim_decision_is_the_exit_instance(l);
    u::trunc_sound(view_el(l), false);
}

}
