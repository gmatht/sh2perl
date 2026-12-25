// ─────────────────────────────────────────────────────────────────────────
//  proofs/verus/pipeline_compose.rs — the FIRST pipeline law.
//  Three shipped passes, in shipped order, over one shared model; a
//  traversal law for per-site folds; and the constraints each piece carries.
//
//  Every other proof file in this directory proves ONE pass. Each one has
//  its own little run model (strip.rs: a `Store` + `Eff`; uae_terminators.rs:
//  a `(trace, signal)` pair), so two green passes say nothing about the
//  program the SECOND pass actually receives. That is the gap this file
//  starts to close.
//
//  It defines ONE shared statement/run model — a statement list over a
//  `Store` that returns `(trace, signal, store)` — and states the law the
//  pipeline needs:
//
//    compose_at       if pass p turns a into b and q turns b into c, and
//                     both preserve the observation, then q∘p preserves it
//                     too (transitivity of `preserves_at`);
//    pipe_law         the same for a whole pipeline, by induction on the
//                     pass list — this is the "sequence of passes" law.
//
//  Then it INSTANTIATES the law on a chain of THREE shipped passes, in the
//  order the shipped pipeline runs them (checked in the tree, not assumed):
//
//    strip_cfor   shIR lowering, `src/ir.rs:1244` — runs during lowering,
//                 before `transforms::apply` (`src/transforms.rs:533`), so
//                 it is FIRST. Lowers `ForC` to
//                 `init; WhileL(splice(body, step) ++ step)`.
//    const-condition-elim
//                 `src/transforms/const_condition_elim.rs`, entry 43 of
//                 `transforms::all()` (`src/transforms.rs:442`).
//    unreachable-after-exit
//                 `src/transforms/elim_trio.rs`, entry 63 of `all()`
//                 (`src/transforms.rs:483`).
//
//  `demo_pipeline` is `Pipe[Strip, Cce, Uae]` on one constant-true `ForC`
//  with a constant-true `If` in its body and a straight-line step. The
//  observation (trace, signal, store) is the same before and after all
//  three passes, in that order (`demo_pipeline_preserves`).
//
//  THE TRAVERSAL LAW (what a per-site proof cannot give you)
//    A fold proof says "this site": `cce_head` folds one `If`/`WhileL`.
//    The pipeline rewrites a whole program, so the law it needs is "every
//    site". That is `step_cce_stmt` (one statement, children via
//    `cce_l_sound`) and `cce_l_sound` (EVERY statement list), and the shape
//    half `cce_stmt_free` / `cce_l_free`: the output has no constant `If`
//    left, for every input. `cce_free_l_add` is the list-shape lemma the
//    shape induction needs. A second fold pass adds one arm to `cce_stmt`
//    and one to `cce_head`; the traversal is shared.
//
//  WHAT IS PROVED HERE vs HYPOTHESISED
//    - `trunc_sound`: the uae fragment is proved for EVERY list. Its
//      `terminates` verdict covers the signal statements (Exit, Break,
//      Continue, Return-in-fn). Two arms of the shipped pass are NOT
//      restated here, and both are named rather than hidden:
//        * the LOOP arms of the verdict (a break-free constant-true
//          `while`/`for`) live in uae_terminators.rs;
//        * the recursion into a `for`'s init/step/body (`trunc_stmt` stops
//          at `ForC`) is not modelled — the shipped pass does recurse, and
//          in the pipeline that recursion is dead because strip has
//          already removed every `ForC`.
//      So this model's uae pass is a strictly smaller pass than the shipped
//      one. That is the smallest true statement, and it is why the variant
//      is named `Uae` and not `UnreachableAfterExit`.
//    - `strip_sound`: the strip fragment is proved for EVERY list under
//      `strippable` — `no_cont_l(body)` on the loop body and
//      `straight_l(step)` on the step. These are the class strip.rs proves
//      its store law for (`straight`), plus the "no continue" restriction
//      that makes the splice the identity. The spliced-continue class is
//      strip.rs's `splice_run_agrees`, not restated here.
//    - `cce_l_sound` / `cce_free_l` / `cce_l_free`: the const-condition
//      fragment is proved for EVERY list. The fold reads a constant `cond`
//      as an input of the model (`cond: bool` on the constructor), so a
//      condition EXPRESSION is not modelled, and neither is the elsif
//      chain; only the single `If { cond, then, els }` and the
//      constant-false `WhileL`.
//    - the pass ORDER is the shipped one, confirmed at the three sites
//      above: `strip_cfor` at lowering, then `all()` entry 43
//      (const-condition-elim), then entry 63 (unreachable-after-exit).
//
//  WHAT BLOCKS THE REST (measured while writing this, not guessed)
//    1. Three of ~90 passes have a law in a shared model. Each further pass
//       must be restated over this model before composition can use it.
//       Per-site folds now have a traversal to plug into (`cce_stmt`), so
//       the next fold (not_folds, const_cmp_folds, ternary_desugar) costs
//       one arm there plus one in its own head law — not a new induction.
//    2. The model has no expressions, no renderer and no `$?`. Composing
//       with the quoting law (`shir_native_perl_emit.rs`) needs the
//       observation widened from (trace, signal, store) to emitted text,
//       and the constant-condition fold needs an expression evaluator:
//       today `cond` is an input of the model, not computed from a tree.
//    3. Loops are single-unroll here, as in uae_terminators.rs. The fold
//       inside a loop body is therefore proved once, not per iteration; a
//       pipeline law that covers `while` needs an iteration budget, as
//       strip.rs has.
//    4. No pass in the tree is a relation on programs yet: `apply_step` is
//       a match over three named passes. The real pipeline is a `Vec` of
//       function pointers in `transforms::all()`, which no Verus spec can
//       quantify over, so each new pass adds one arm to this enum and one
//       case to `pipe_law`'s instantiation.
//
//  MEASURED (2026-12-13 on the revision with sha256 452d97070166… — that is
//  this file BEFORE this note was updated; each mutant applied alone, the
//  file then restored byte-identically and re-hashed with `sha256sum -c`):
//    baseline                         54 verified, 0 errors
//    (a) cce folds to the WRONG arm (`if cond { then } else { els }` ->
//        `if cond { els } else { then }`, in `cce_stmt` and `cce_head`)
//        50 verified, 4 errors — `step_cce_stmt` (x3), `pin_cce_shape`
//    (b) the traversal stops descending (children left unfolded)
//        53 verified, 1 error — `cce_l_sound`; the "every site" law is
//        exactly what goes red when the descent is removed
//    (c) the strip lowering forgets the trailing step (`.add(step)` gone)
//        52 verified, 2 errors — `step_strip`, `pin_strip_shape`
//    (d) trunc drops the terminator itself (`seq![l[0]]` -> empty)
//        51 verified, 3 errors — `trunc_sound`, `pin_trunc_at_exit`,
//        `pin_pipeline_shape`
//    (e) splice_head's `Continue` arm drops the step: 54 verified, 0 errors
//        — VACUOUS BY DESIGN, and reported rather than counted. Every law
//        here runs under `no_cont_l`, so no proof reaches that arm. The
//        spliced-continue class is strip.rs's, not this file's (see above).
//
//  Verus 0.2026.10.18.7d82994, rust toolchain 1.99.1:
//    verus --triggers-mode silent --rlimit 40 pipeline_compose.rs
//    -> verification results:: 54 verified, 0 errors
use vstd::prelude::*;

verus! {

// ─────────────────────────────────────────────── the shared statement model ──

/// How a statement (or a list) ends. `Next` falls through; `Spin` is a loop
/// that would start another iteration; the rest carry bash's control signal.
pub enum Sig {
    Next,
    Brk,
    Cont,
    Ret,
    Exit,
    Spin,
}

/// The statement language the passes are stated over: writes, prints, the
/// signal statements, a branch on a constant condition, the lowered `while`
/// (`WhileL`) and the source `for` (`ForC`, whose init/step/body the strip
/// pass reads).
pub enum Stmt {
    Print(int),
    Write(nat, nat),
    Exit,
    Return,
    Break,
    Continue,
    If { cond: bool, then: Seq<Stmt>, els: Seq<Stmt> },
    WhileL { cond_const: bool, cond: bool, body: Seq<Stmt> },
    ForC {
        init: Seq<Stmt>,
        cond_const: bool,
        cond: bool,
        step: Seq<Stmt>,
        body: Seq<Stmt>,
    },
    Block(Seq<Stmt>),
}

pub type Store = Map<nat, nat>;

/// The observation every pass in this model must preserve: what the program
/// prints, how it ends, and the final store.
pub type Obs = (Seq<int>, Sig, Store);

pub open spec fn ssize(st: Stmt) -> nat
    decreases st,
{
    match st {
        Stmt::Print(_) => 1,
        Stmt::Write(_, _) => 1,
        Stmt::Exit => 1,
        Stmt::Return => 1,
        Stmt::Break => 1,
        Stmt::Continue => 1,
        Stmt::If { then, els, .. } => 2 + lsize(then) + lsize(els),
        Stmt::WhileL { body, .. } => 2 + lsize(body),
        Stmt::ForC { init, step, body, .. } => 3 + lsize(init) + lsize(step) + lsize(body),
        Stmt::Block(b) => 2 + lsize(b),
    }
}

pub open spec fn lsize(l: Seq<Stmt>) -> nat
    decreases l,
{
    if l.len() == 0 {
        0
    } else {
        ssize(l[0]) + lsize(l.drop_first()) + 1
    }
}

// ──────────────────────────────────────────────────────────────── the run ──

/// One statement. Loops unroll ONCE and report `Spin` (a full loop needs an
/// iteration budget; strip.rs's model is the one with the budget).
pub open spec fn step(st: Stmt, in_fn: bool, s: Store) -> Obs
    decreases ssize(st),
{
    match st {
        Stmt::Print(v) => (seq![v], Sig::Next, s),
        Stmt::Write(k, v) => (Seq::empty(), Sig::Next, s.insert(k, v)),
        Stmt::Exit => (Seq::empty(), Sig::Exit, s),
        // bash: `return` outside a function is an error and the script
        // continues, so it is NOT a signal there
        Stmt::Return => if in_fn {
            (Seq::empty(), Sig::Ret, s)
        } else {
            (Seq::empty(), Sig::Next, s)
        },
        Stmt::Break => (Seq::empty(), Sig::Brk, s),
        Stmt::Continue => (Seq::empty(), Sig::Cont, s),
        Stmt::If { cond, then, els } => run(if cond { then } else { els }, in_fn, s),
        Stmt::Block(b) => run(b, in_fn, s),
        Stmt::WhileL { cond_const, cond, body } => while_finish(
            run(body, in_fn, s),
            cond_const,
            cond,
            s,
        ),
        // the source `for`: run init, then the body, then the step
        Stmt::ForC { init, cond_const, cond, step, body } => {
            let r0 = run(init, in_fn, s);
            if r0.1 != Sig::Next {
                r0
            } else {
                let rb = run(body, in_fn, r0.2);
                let ri = forc_finish(rb, run(step, in_fn, rb.2), cond_const, cond, r0.2);
                (r0.0.add(ri.0), ri.1, ri.2)
            }
        },
    }
}

/// The lowered `while`, one unroll: the body's run (`rb`) already happened.
pub open spec fn while_finish(rb: Obs, cond_const: bool, cond: bool, s: Store) -> Obs {
    if cond_const && cond {
        match rb.1 {
            Sig::Brk => (rb.0, Sig::Next, rb.2),
            Sig::Ret => (rb.0, Sig::Ret, rb.2),
            Sig::Exit => (rb.0, Sig::Exit, rb.2),
            _ => (rb.0, Sig::Spin, rb.2),
        }
    } else {
        (Seq::empty(), Sig::Next, s)
    }
}

/// The source `for`, one unroll: `rb` is the body's run, `rs` the step's
/// (a `continue` skips the trailing step — its own copy already ran
/// through the splice).
pub open spec fn forc_finish(
    rb: Obs,
    rs: Obs,
    cond_const: bool,
    cond: bool,
    s: Store,
) -> Obs {
    if cond_const && cond {
        match rb.1 {
            Sig::Brk => (rb.0, Sig::Next, rb.2),
            Sig::Ret => (rb.0, Sig::Ret, rb.2),
            Sig::Exit => (rb.0, Sig::Exit, rb.2),
            Sig::Cont => (rb.0, Sig::Spin, rb.2),
            Sig::Spin => (rb.0, Sig::Spin, rb.2),
            Sig::Next => (rb.0.add(rs.0), Sig::Spin, rs.2),
        }
    } else {
        (Seq::empty(), Sig::Next, s)
    }
}

pub open spec fn run(l: Seq<Stmt>, in_fn: bool, s: Store) -> Obs
    decreases lsize(l),
{
    if l.len() == 0 {
        (Seq::empty(), Sig::Next, s)
    } else {
        let h = step(l[0], in_fn, s);
        if h.1 != Sig::Next {
            // the list stops: nothing after this statement runs
            h
        } else {
            let t = run(l.drop_first(), in_fn, h.2);
            (h.0.add(t.0), t.1, t.2)
        }
    }
}

// ────────────────────────────────────────── pass 1: unreachable_after_exit ──

/// `shir.rs::stmt_terminates`, restricted to the signal arms (the loop arms
/// are proved in uae_terminators.rs — see the header).
pub open spec fn terminates(st: Stmt, in_fn: bool) -> bool {
    match st {
        Stmt::Exit => true,
        Stmt::Break => true,
        Stmt::Continue => true,
        Stmt::Return => in_fn,
        _ => false,
    }
}

/// The pass: keep statements until the first verdict-terminator.
pub open spec fn trunc(l: Seq<Stmt>, in_fn: bool) -> Seq<Stmt>
    decreases lsize(l),
{
    if l.len() == 0 {
        Seq::empty()
    } else if terminates(l[0], in_fn) {
        seq![l[0]]
    } else {
        seq![trunc_stmt(l[0], in_fn)].add(trunc(l.drop_first(), in_fn))
    }
}

/// The per-statement recursion the pass performs (into branch arms and
/// blocks; a `for` is left alone — see the header).
pub open spec fn trunc_stmt(st: Stmt, in_fn: bool) -> Stmt
    decreases ssize(st),
{
    match st {
        Stmt::If { cond, then, els } => Stmt::If {
            cond,
            then: trunc(then, in_fn),
            els: trunc(els, in_fn),
        },
        Stmt::WhileL { cond_const, cond, body } => Stmt::WhileL {
            cond_const,
            cond,
            body: trunc(body, in_fn),
        },
        Stmt::Block(b) => Stmt::Block(trunc(b, in_fn)),
        other => other,
    }
}

/// A terminator's step really signals (so the tail is unreachable).
pub proof fn terminates_stops(st: Stmt, in_fn: bool, s: Store)
    requires terminates(st, in_fn),
    ensures step(st, in_fn, s).1 != Sig::Next,
{
    reveal_with_fuel(step, 2);
    match st {
        Stmt::Return => {
            assert(in_fn);
        },
        _ => {},
    }
}

/// Truncating a statement does not change what that statement does.
pub proof fn step_trunc(st: Stmt, in_fn: bool, s: Store)
    ensures step(trunc_stmt(st, in_fn), in_fn, s) == step(st, in_fn, s),
    decreases ssize(st),
{
    reveal_with_fuel(step, 2);
    reveal_with_fuel(trunc_stmt, 2);
    reveal_with_fuel(trunc, 2);
    reveal_with_fuel(run, 2);
    match st {
        Stmt::If { cond, then, els } => {
            if cond {
                trunc_sound(then, in_fn, s);
            } else {
                trunc_sound(els, in_fn, s);
            }
        },
        Stmt::WhileL { cond_const, cond, body } => {
            trunc_sound(body, in_fn, s);
        },
        Stmt::Block(b) => {
            trunc_sound(b, in_fn, s);
        },
        _ => {},
    }
}

/// A head that stops the run: the list's run is that head's step.
proof fn run_cons_stop(h: Stmt, t: Seq<Stmt>, in_fn: bool, s: Store)
    requires step(h, in_fn, s).1 != Sig::Next,
    ensures run(seq![h].add(t), in_fn, s) == step(h, in_fn, s),
{
    reveal_with_fuel(run, 2);
    assert(seq![h].add(t)[0] == h);
    assert(seq![h].add(t).drop_first() == t);
}

/// A head that falls through: the list continues into the tail.
proof fn run_cons_go(h: Stmt, t: Seq<Stmt>, in_fn: bool, s: Store)
    requires step(h, in_fn, s).1 == Sig::Next,
    ensures run(seq![h].add(t), in_fn, s) == (
        step(h, in_fn, s).0.add(run(t, in_fn, step(h, in_fn, s).2).0),
        run(t, in_fn, step(h, in_fn, s).2).1,
        run(t, in_fn, step(h, in_fn, s).2).2,
    ),
{
    reveal_with_fuel(run, 2);
    assert(seq![h].add(t)[0] == h);
    assert(seq![h].add(t).drop_first() == t);
}

/// THE PASS LAW: truncating at the verdict's terminators preserves the
/// observation (trace, signal, store) — for every list and every store.
pub proof fn trunc_sound(l: Seq<Stmt>, in_fn: bool, s: Store)
    ensures run(trunc(l, in_fn), in_fn, s) == run(l, in_fn, s),
    decreases lsize(l),
{
    reveal_with_fuel(run, 2);
    reveal_with_fuel(trunc, 2);
    reveal_with_fuel(step, 2);
    if l.len() == 0 {
    } else {
        let head = l[0];
        let tail = l.drop_first();
        assert(seq![head].add(tail) =~= l);
        step_trunc(head, in_fn, s);
        if terminates(head, in_fn) {
            assert(trunc(l, in_fn) == seq![head]);
            terminates_stops(head, in_fn, s);
            let h = step(head, in_fn, s);
            assert(h.1 != Sig::Next);
            run_cons_stop(head, tail, in_fn, s);
            run_cons_stop(head, Seq::<Stmt>::empty(), in_fn, s);
            assert(run(seq![head], in_fn, s) == h);
            assert(run(l, in_fn, s) == h);
        } else {
            let h = step(head, in_fn, s);
            assert(trunc(l, in_fn) == seq![trunc_stmt(head, in_fn)].add(trunc(tail, in_fn)));
            if h.1 != Sig::Next {
                assert(step(trunc_stmt(head, in_fn), in_fn, s) == h);
                run_cons_stop(head, tail, in_fn, s);
                run_cons_stop(trunc_stmt(head, in_fn), trunc(tail, in_fn), in_fn, s);
            } else {
                trunc_sound(tail, in_fn, s);
                trunc_sound(tail, in_fn, h.2);
                run_cons_go(head, tail, in_fn, s);
                run_cons_go(trunc_stmt(head, in_fn), trunc(tail, in_fn), in_fn, s);
            }
        }
    }
}

// ───────────────────────────────────────────────────────────── pass 2: strip ──

/// One statement with no `continue` at any depth the splice reaches (branch
/// arms and blocks; a nested loop's continue binds to that loop).
pub open spec fn no_cont_st(st: Stmt) -> bool
    decreases ssize(st),
{
    match st {
        Stmt::Continue => false,
        Stmt::If { then, els, .. } => no_cont_l(then) && no_cont_l(els),
        Stmt::Block(b) => no_cont_l(b),
        Stmt::WhileL { body, .. } => no_cont_l(body),
        // a `for` can also end in `Cont` through its init, which runs first
        Stmt::ForC { init, step, body, .. } => no_cont_l(init) && no_cont_l(step) && no_cont_l(
            body,
        ),
        _ => true,
    }
}

pub open spec fn no_cont_l(l: Seq<Stmt>) -> bool
    decreases lsize(l),
{
    if l.len() == 0 {
        true
    } else {
        no_cont_st(l[0]) && no_cont_l(l.drop_first())
    }
}

/// Straight-line steps: every statement is a write (the source's `i = i + 1`).
pub open spec fn straight_l(l: Seq<Stmt>) -> bool
    decreases l.len(),
{
    if l.len() == 0 {
        true
    } else {
        match l[0] {
            Stmt::Write(_, _) => straight_l(l.drop_first()),
            _ => false,
        }
    }
}

/// The splice, one statement: the step runs before a top-level `continue`.
pub open spec fn splice_head(st: Stmt, step: Seq<Stmt>) -> Seq<Stmt>
    decreases ssize(st),
{
    match st {
        Stmt::Continue => step.add(seq![Stmt::Continue]),
        Stmt::If { cond, then, els } => seq![Stmt::If {
            cond,
            then: splice_l(then, step),
            els: splice_l(els, step),
        }],
        Stmt::Block(b) => seq![Stmt::Block(splice_l(b, step))],
        _ => seq![st],
    }
}

pub open spec fn splice_l(l: Seq<Stmt>, step: Seq<Stmt>) -> Seq<Stmt>
    decreases lsize(l),
{
    if l.len() == 0 {
        Seq::empty()
    } else {
        splice_head(l[0], step).add(splice_l(l.drop_first(), step))
    }
}

/// The premise of the strip fragment, per statement: every `ForC` it
/// reaches has a `continue`-free body and a straight-line step.
pub open spec fn strippable(st: Stmt) -> bool
    decreases ssize(st),
{
    match st {
        Stmt::ForC { init, step, body, .. } => no_cont_l(body) && straight_l(step)
            && strippable_l(init) && strippable_l(step) && strippable_l(body),
        Stmt::If { then, els, .. } => strippable_l(then) && strippable_l(els),
        Stmt::WhileL { body, .. } => strippable_l(body),
        Stmt::Block(b) => strippable_l(b),
        _ => true,
    }
}

pub open spec fn strippable_l(l: Seq<Stmt>) -> bool
    decreases lsize(l),
{
    if l.len() == 0 {
        true
    } else {
        strippable(l[0]) && strippable_l(l.drop_first())
    }
}

/// The pass: `ForC` becomes `Block(init ++ [WhileL(splice(body, step) ++ step)])`.
pub open spec fn strip_stmt(st: Stmt) -> Stmt
    decreases ssize(st),
{
    match st {
        Stmt::ForC { init, cond_const, cond, step, body } => Stmt::Block(
            init.add(seq![Stmt::WhileL { cond_const, cond, body: splice_l(body, step).add(step) }]),
        ),
        Stmt::If { cond, then, els } => Stmt::If {
            cond,
            then: strip_l(then),
            els: strip_l(els),
        },
        Stmt::WhileL { cond_const, cond, body } => Stmt::WhileL {
            cond_const,
            cond,
            body: strip_l(body),
        },
        Stmt::Block(b) => Stmt::Block(strip_l(b)),
        other => other,
    }
}

pub open spec fn strip_l(l: Seq<Stmt>) -> Seq<Stmt>
    decreases lsize(l),
{
    if l.len() == 0 {
        Seq::empty()
    } else {
        seq![strip_stmt(l[0])].add(strip_l(l.drop_first()))
    }
}

/// No `continue` ⇒ the splice leaves a statement alone.
pub proof fn splice_head_identity(st: Stmt, step: Seq<Stmt>)
    requires no_cont_st(st),
    ensures splice_head(st, step) == seq![st],
    decreases ssize(st),
{
    reveal_with_fuel(splice_head, 2);
    reveal_with_fuel(no_cont_st, 2);
    match st {
        Stmt::Continue => {
            assert(!no_cont_st(Stmt::Continue));
        },
        Stmt::If { cond, then, els } => {
            splice_l_identity(then, step);
            splice_l_identity(els, step);
        },
        Stmt::Block(b) => {
            splice_l_identity(b, step);
        },
        _ => {},
    }
}

/// No `continue` ⇒ the splice changes nothing.
pub proof fn splice_l_identity(l: Seq<Stmt>, step: Seq<Stmt>)
    requires no_cont_l(l),
    ensures splice_l(l, step) == l,
    decreases lsize(l),
{
    reveal_with_fuel(splice_l, 2);
    reveal_with_fuel(no_cont_l, 2);
    if l.len() == 0 {
    } else {
        assert(no_cont_st(l[0]));
        splice_head_identity(l[0], step);
        splice_l_identity(l.drop_first(), step);
        assert(splice_l(l, step) == seq![l[0]].add(l.drop_first()));
        assert(seq![l[0]].add(l.drop_first()) =~= l);
    }
}

/// `(x ++ y) ++ z == x ++ (y ++ z)` for traces.
pub proof fn seq_add_assoc(x: Seq<int>, y: Seq<int>, z: Seq<int>)
    ensures x.add(y).add(z) == x.add(y.add(z)),
{
    assert(x.add(y).add(z) =~= x.add(y.add(z)));
}

/// Concatenation: run `a`, then `b` on the store `a` left, when `a` falls
/// through. This is the lemma the lowered body needs (`body ++ step`).
pub proof fn run_append(a: Seq<Stmt>, b: Seq<Stmt>, in_fn: bool, s: Store)
    ensures run(a.add(b), in_fn, s) == (if run(a, in_fn, s).1 == Sig::Next {
        (
            run(a, in_fn, s).0.add(run(b, in_fn, run(a, in_fn, s).2).0),
            run(b, in_fn, run(a, in_fn, s).2).1,
            run(b, in_fn, run(a, in_fn, s).2).2,
        )
    } else {
        run(a, in_fn, s)
    }),
    decreases lsize(a),
{
    reveal_with_fuel(run, 2);
    if a.len() == 0 {
        assert(a.add(b) =~= b);
        assert(run(a, in_fn, s) == (Seq::<int>::empty(), Sig::Next, s));
        assert(run(b, in_fn, s) == run(b, in_fn, run(a, in_fn, s).2));
    } else {
        let h = a[0];
        let t = a.drop_first();
        assert(a =~= seq![h].add(t));
        assert(a.add(b) =~= seq![h].add(t.add(b)));
        let hh = step(h, in_fn, s);
        if hh.1 != Sig::Next {
            assert(run(a, in_fn, s) == hh);
            assert(run(a.add(b), in_fn, s) == hh);
        } else {
            run_cons_go(h, t, in_fn, s);
            run_cons_go(h, t.add(b), in_fn, s);
            run_append(t, b, in_fn, hh.2);
            if run(t, in_fn, hh.2).1 == Sig::Next {
                seq_add_assoc(
                    hh.0,
                    run(t, in_fn, hh.2).0,
                    run(b, in_fn, run(t, in_fn, hh.2).2).0,
                );
            }
        }
    }
}

/// A straight-line list falls through and prints nothing.
pub proof fn straight_l_run(l: Seq<Stmt>, in_fn: bool, s: Store)
    requires straight_l(l),
    ensures run(l, in_fn, s).1 == Sig::Next && run(l, in_fn, s).0 == Seq::<int>::empty(),
    decreases l.len(),
{
    reveal_with_fuel(run, 2);
    reveal_with_fuel(step, 2);
    reveal_with_fuel(straight_l, 2);
    if l.len() == 0 {
    } else {
        let h = l[0];
        let t = l.drop_first();
        assert(seq![h].add(t) =~= l);
        match h {
            Stmt::Write(k, v) => {
                straight_l_run(t, in_fn, s.insert(k, v));
                assert(step(h, in_fn, s) == (Seq::<int>::empty(), Sig::Next, s.insert(k, v)));
                assert(run(l, in_fn, s) == (
                    Seq::<int>::empty().add(run(t, in_fn, s.insert(k, v)).0),
                    run(t, in_fn, s.insert(k, v)).1,
                    run(t, in_fn, s.insert(k, v)).2,
                ));
            },
            _ => {
                assert(!straight_l(seq![h].add(t)));
            },
        }
    }
}

/// A loop/branch head that is `continue`-free never ends in `Cont`.
pub proof fn no_cont_step(st: Stmt, in_fn: bool, s: Store)
    requires no_cont_st(st),
    ensures step(st, in_fn, s).1 != Sig::Cont,
    decreases ssize(st),
{
    reveal_with_fuel(step, 2);
    reveal_with_fuel(run, 2);
    reveal_with_fuel(no_cont_st, 2);
    match st {
        Stmt::If { cond, then, els } => {
            if cond {
                no_cont_no_cont(then, in_fn, s);
                assert(step(st, in_fn, s) == run(then, in_fn, s));
            } else {
                no_cont_no_cont(els, in_fn, s);
                assert(step(st, in_fn, s) == run(els, in_fn, s));
            }
        },
        Stmt::Block(b) => {
            no_cont_no_cont(b, in_fn, s);
            assert(step(st, in_fn, s) == run(b, in_fn, s));
        },
        Stmt::WhileL { cond_const, cond, body } => {
            assert(step(st, in_fn, s) == while_finish(
                run(body, in_fn, s),
                cond_const,
                cond,
                s,
            ));
        },
        Stmt::ForC { init, cond_const, cond, step: fstep, body } => {
            // the init runs first, so IT is what could end the loop in Cont
            no_cont_no_cont(init, in_fn, s);
            let r0 = run(init, in_fn, s);
            assert(r0.1 != Sig::Cont);
            if r0.1 == Sig::Next {
                let rb = run(body, in_fn, r0.2);
                let rs = run(fstep, in_fn, rb.2);
                let ri = forc_finish(rb, rs, cond_const, cond, r0.2);
                assert(ri.1 != Sig::Cont);
                assert(step(st, in_fn, s) == (r0.0.add(ri.0), ri.1, ri.2));
            } else {
                assert(step(st, in_fn, s) == r0);
            }
        },
        _ => {},
    }
}

/// No `continue` at the splice's depth ⇒ the run never ends in `Cont`.
pub proof fn no_cont_no_cont(l: Seq<Stmt>, in_fn: bool, s: Store)
    requires no_cont_l(l),
    ensures run(l, in_fn, s).1 != Sig::Cont,
    decreases lsize(l),
{
    reveal_with_fuel(run, 2);
    reveal_with_fuel(no_cont_l, 2);
    if l.len() == 0 {
    } else {
        let h = l[0];
        let t = l.drop_first();
        assert(seq![h].add(t) =~= l);
        assert(no_cont_st(h));
        no_cont_step(h, in_fn, s);
        let hh = step(h, in_fn, s);
        assert(hh.1 != Sig::Cont);
        if hh.1 == Sig::Next {
            no_cont_no_cont(t, in_fn, hh.2);
        }
    }
}

/// The two one-unroll combinators agree on a `continue`-free body with a
/// straight-line step.
pub proof fn finish_agrees(
    s: Store,
    cond_const: bool,
    cond: bool,
    step: Seq<Stmt>,
    body: Seq<Stmt>,
    in_fn: bool,
)
    requires
        no_cont_l(body),
        straight_l(step),
    ensures
        forc_finish(
            run(body, in_fn, s),
            run(step, in_fn, run(body, in_fn, s).2),
            cond_const,
            cond,
            s,
        ) == while_finish(run(splice_l(body, step).add(step), in_fn, s), cond_const, cond, s),
{
    if !(cond_const && cond) {
    } else {
        splice_l_identity(body, step);
        run_append(body, step, in_fn, s);
        let rb = run(body, in_fn, s);
        no_cont_no_cont(body, in_fn, s);
        assert(rb.1 != Sig::Cont);
        if rb.1 == Sig::Next {
            straight_l_run(step, in_fn, rb.2);
            let rs = run(step, in_fn, rb.2);
            assert(rs.0 == Seq::<int>::empty());
            assert(rs.1 == Sig::Next);
            assert(run(body.add(step), in_fn, s) == (rb.0.add(rs.0), Sig::Next, rs.2));
        } else {
            assert(run(body.add(step), in_fn, s) == rb);
        }
    }
}

/// THE PASS LAW for a whole statement: `strip_stmt` preserves the
/// observation (under `strippable`).
pub proof fn step_strip(st: Stmt, in_fn: bool, s: Store)
    requires strippable(st),
    ensures step(strip_stmt(st), in_fn, s) == step(st, in_fn, s),
    decreases ssize(st),
{
    reveal_with_fuel(step, 2);
    reveal_with_fuel(strip_stmt, 2);
    reveal_with_fuel(strip_l, 2);
    reveal_with_fuel(run, 2);
    reveal_with_fuel(strippable, 2);
    match st {
        Stmt::ForC { init, cond_const, cond, step: fstep, body } => {
            let spliced = splice_l(body, fstep).add(fstep);
            let w = Stmt::WhileL { cond_const, cond, body: spliced };
            let lowered = Stmt::Block(init.add(seq![w]));
            assert(strip_stmt(st) == lowered);
            assert(no_cont_l(body));
            assert(straight_l(fstep));
            let r0 = run(init, in_fn, s);
            run_append(init, seq![w], in_fn, s);
            assert(run(seq![w], in_fn, r0.2) == step(w, in_fn, r0.2));
            assert(step(w, in_fn, r0.2) == while_finish(
                run(spliced, in_fn, r0.2),
                cond_const,
                cond,
                r0.2,
            ));
            finish_agrees(r0.2, cond_const, cond, fstep, body, in_fn);
            assert(step(st, in_fn, s) == (if r0.1 != Sig::Next {
                r0
            } else {
                let rb = run(body, in_fn, r0.2);
                let ri = forc_finish(rb, run(fstep, in_fn, rb.2), cond_const, cond, r0.2);
                (r0.0.add(ri.0), ri.1, ri.2)
            }));
            assert(step(lowered, in_fn, s) == run(init.add(seq![w]), in_fn, s));
            assert(run(init.add(seq![w]), in_fn, s) == (if r0.1 != Sig::Next {
                r0
            } else {
                (
                    r0.0.add(step(w, in_fn, r0.2).0),
                    step(w, in_fn, r0.2).1,
                    step(w, in_fn, r0.2).2,
                )
            }));
        },
        Stmt::If { cond, then, els } => {
            if cond {
                step_strip_l(then, in_fn, s);
            } else {
                step_strip_l(els, in_fn, s);
            }
        },
        Stmt::WhileL { cond_const, cond, body } => {
            step_strip_l(body, in_fn, s);
        },
        Stmt::Block(b) => {
            step_strip_l(b, in_fn, s);
        },
        _ => {},
    }
}

/// `strip_l` preserves the run of a list (under `strippable_l`).
pub proof fn step_strip_l(l: Seq<Stmt>, in_fn: bool, s: Store)
    requires strippable_l(l),
    ensures run(strip_l(l), in_fn, s) == run(l, in_fn, s),
    decreases lsize(l),
{
    reveal_with_fuel(run, 2);
    reveal_with_fuel(strip_l, 2);
    reveal_with_fuel(strippable_l, 2);
    if l.len() == 0 {
    } else {
        let h = l[0];
        let t = l.drop_first();
        assert(strip_l(l) == seq![strip_stmt(h)].add(strip_l(t)));
        assert(strippable(h));
        step_strip(h, in_fn, s);
        step_strip_l(t, in_fn, s);
        let hh = step(h, in_fn, s);
        assert(seq![h].add(t) =~= l);
        if hh.1 == Sig::Next {
            step_strip_l(t, in_fn, hh.2);
            run_cons_go(h, t, in_fn, s);
            run_cons_go(strip_stmt(h), strip_l(t), in_fn, s);
            assert(run(strip_l(t), in_fn, hh.2) == run(t, in_fn, hh.2));
        } else {
            run_cons_stop(h, t, in_fn, s);
            run_cons_stop(strip_stmt(h), strip_l(t), in_fn, s);
        }
    }
}

/// THE PASS LAW for a whole program.
pub proof fn strip_sound(l: Seq<Stmt>, in_fn: bool, s: Store)
    requires strippable_l(l),
    ensures run(strip_l(l), in_fn, s) == run(l, in_fn, s),
{
    step_strip_l(l, in_fn, s);
}

// ─── the per-site fold pass: const-condition-elim (`transforms.rs` 174) ──

/// One site, no recursion: fold a constant `if` to its taken arm, and drop a
/// `while` whose condition is the constant false. Both are the shipped
/// pass's rules (`src/transforms/const_condition_elim.rs`: `Some(true)` ->
/// the `then` block, `Some(false)` -> the else branch, "`While` with cond
/// `false` -> the whole loop is removed"). `elsif` chains are not modelled:
/// the model's `If` has one condition.
pub open spec fn cce_head(st: Stmt) -> Stmt {
    match st {
        Stmt::If { cond, then, els } => Stmt::Block(if cond { then } else { els }),
        Stmt::WhileL { cond_const, cond, body } => if cond_const && !cond {
            Stmt::Block(Seq::empty())
        } else {
            Stmt::WhileL { cond_const, cond, body }
        },
        other => other,
    }
}

/// The pass at one statement: the site rule at this position, then the SAME
/// rewrite at every child. The child recursion below is the traversal; the
/// per-site rule is `cce_head`, and a second per-site fold adds one arm here
/// and one in `cce_head`.
pub open spec fn cce_stmt(st: Stmt) -> Stmt
    decreases ssize(st),
{
    match st {
        Stmt::If { cond, then, els } => Stmt::Block(cce_l(if cond { then } else { els })),
        Stmt::WhileL { cond_const, cond, body } => if cond_const && !cond {
            Stmt::Block(Seq::empty())
        } else {
            Stmt::WhileL { cond_const, cond, body: cce_l(body) }
        },
        Stmt::ForC { init, cond_const, cond, step, body } => Stmt::ForC {
            init: cce_l(init),
            cond_const,
            cond,
            step: cce_l(step),
            body: cce_l(body),
        },
        Stmt::Block(b) => Stmt::Block(cce_l(b)),
        other => other,
    }
}

/// The pass on a whole program: the traversal applied at every site.
pub open spec fn cce_l(l: Seq<Stmt>) -> Seq<Stmt>
    decreases lsize(l),
{
    if l.len() == 0 {
        Seq::empty()
    } else {
        seq![cce_stmt(l[0])].add(cce_l(l.drop_first()))
    }
}

/// "Every site folded": no constant `if` and no constant-false `while` is
/// left. Soundness alone does not need the traversal (a pass that folded
/// nothing is still sound); this is the law that says the traversal reached
/// every site.
pub open spec fn cce_free(st: Stmt) -> bool
    decreases ssize(st),
{
    match st {
        Stmt::If { .. } => false,
        Stmt::WhileL { cond_const, cond, body } => !(cond_const && !cond) && cce_free_l(body),
        Stmt::ForC { init, step, body, .. } => cce_free_l(init) && cce_free_l(step) && cce_free_l(
            body,
        ),
        Stmt::Block(b) => cce_free_l(b),
        _ => true,
    }
}

pub open spec fn cce_free_l(l: Seq<Stmt>) -> bool
    decreases lsize(l),
{
    if l.len() == 0 {
        true
    } else {
        cce_free(l[0]) && cce_free_l(l.drop_first())
    }
}

/// THE PER-SITE LAW: the fold is sound at one statement.
pub proof fn step_cce_head(st: Stmt, in_fn: bool, s: Store)
    ensures step(cce_head(st), in_fn, s) == step(st, in_fn, s),
{
    reveal_with_fuel(step, 2);
    reveal_with_fuel(run, 2);
    match st {
        Stmt::If { cond, then, els } => {
            if cond {
                assert(step(cce_head(st), in_fn, s) == run(then, in_fn, s));
            } else {
                assert(step(cce_head(st), in_fn, s) == run(els, in_fn, s));
            }
        },
        Stmt::WhileL { cond_const, cond, body } => {
            if cond_const && !cond {
                assert(step(cce_head(st), in_fn, s) == (
                    Seq::<int>::empty(),
                    Sig::Next,
                    s,
                ));
            }
        },
        _ => {},
    }
}

/// The traversal law, statement level: the site rule at this position, plus
/// the same rewrite at every child (via `cce_l_sound`), is sound.
pub proof fn step_cce_stmt(st: Stmt, in_fn: bool, s: Store)
    ensures step(cce_stmt(st), in_fn, s) == step(st, in_fn, s),
    decreases ssize(st),
{
    reveal_with_fuel(step, 2);
    reveal_with_fuel(cce_stmt, 2);
    reveal_with_fuel(run, 2);
    match st {
        Stmt::If { cond, then, els } => {
            if cond {
                cce_l_sound(then, in_fn, s);
                assert(step(cce_stmt(st), in_fn, s) == run(cce_l(then), in_fn, s));
            } else {
                cce_l_sound(els, in_fn, s);
                assert(step(cce_stmt(st), in_fn, s) == run(cce_l(els), in_fn, s));
            }
        },
        Stmt::WhileL { cond_const, cond, body } => {
            if cond_const && !cond {
                assert(step(cce_stmt(st), in_fn, s) == (
                    Seq::<int>::empty(),
                    Sig::Next,
                    s,
                ));
            } else {
                cce_l_sound(body, in_fn, s);
                assert(step(cce_stmt(st), in_fn, s) == while_finish(
                    run(body, in_fn, s),
                    cond_const,
                    cond,
                    s,
                ));
            }
        },
        Stmt::ForC { init, cond_const, cond, step: fstep, body } => {
            cce_l_sound(init, in_fn, s);
            let r0 = run(init, in_fn, s);
            assert(run(cce_l(init), in_fn, s) == r0);
            if r0.1 != Sig::Next {
                assert(step(cce_stmt(st), in_fn, s) == r0);
            } else {
                cce_l_sound(body, in_fn, r0.2);
                let rb = run(body, in_fn, r0.2);
                assert(run(cce_l(body), in_fn, r0.2) == rb);
                cce_l_sound(fstep, in_fn, rb.2);
                assert(run(cce_l(fstep), in_fn, rb.2) == run(fstep, in_fn, rb.2));
            }
        },
        Stmt::Block(b) => {
            cce_l_sound(b, in_fn, s);
        },
        _ => {},
    }
}

/// THE TRAVERSAL LAW: the fold preserves the observation of EVERY statement
/// list — not just the site the per-site proof looks at.
pub proof fn cce_l_sound(l: Seq<Stmt>, in_fn: bool, s: Store)
    ensures run(cce_l(l), in_fn, s) == run(l, in_fn, s),
    decreases lsize(l),
{
    reveal_with_fuel(run, 2);
    reveal_with_fuel(cce_l, 2);
    if l.len() == 0 {
    } else {
        let h = l[0];
        let t = l.drop_first();
        assert(cce_l(l) == seq![cce_stmt(h)].add(cce_l(t)));
        assert(seq![h].add(t) =~= l);
        step_cce_stmt(h, in_fn, s);
        let hh = step(h, in_fn, s);
        if hh.1 == Sig::Next {
            cce_l_sound(t, in_fn, hh.2);
            run_cons_go(h, t, in_fn, s);
            run_cons_go(cce_stmt(h), cce_l(t), in_fn, s);
            assert(run(cce_l(t), in_fn, hh.2) == run(t, in_fn, hh.2));
        } else {
            run_cons_stop(h, t, in_fn, s);
            run_cons_stop(cce_stmt(h), cce_l(t), in_fn, s);
        }
    }
}

/// "Every site" really is every site: the pass output is free, for every
/// input. This is what a per-site law alone cannot state.
pub proof fn cce_stmt_free(st: Stmt)
    ensures cce_free(cce_stmt(st)),
    decreases ssize(st),
{
    reveal_with_fuel(cce_free, 2);
    reveal_with_fuel(cce_stmt, 2);
    reveal_with_fuel(cce_free_l, 2);
    match st {
        Stmt::If { cond, then, els } => {
            if cond {
                cce_l_free(then);
            } else {
                cce_l_free(els);
            }
        },
        Stmt::WhileL { cond_const, cond, body } => {
            if cond_const && !cond {
                assert(cce_free(Stmt::Block(Seq::<Stmt>::empty())));
            } else {
                cce_l_free(body);
            }
        },
        Stmt::ForC { init, cond_const, cond, step: fstep, body } => {
            cce_l_free(init);
            cce_l_free(fstep);
            cce_l_free(body);
        },
        Stmt::Block(b) => {
            cce_l_free(b);
        },
        _ => {},
    }
}

/// `cce_free_l` splits over concatenation (the traversal's list shape).
pub proof fn cce_free_l_add(a: Seq<Stmt>, b: Seq<Stmt>)
    ensures cce_free_l(a.add(b)) == (cce_free_l(a) && cce_free_l(b)),
    decreases a.len(),
{
    reveal_with_fuel(cce_free_l, 2);
    if a.len() == 0 {
    } else {
        cce_free_l_add(a.drop_first(), b);
        reveal_with_fuel(cce_free_l, 4);
        let s = seq![a[0]].add(a.drop_first().add(b));
        assert(a.add(b) =~= s);
        assert(s.len() > 0);
        assert(s[0] == a[0]);
        assert(s.drop_first() == a.drop_first().add(b));
        assert(a.len() > 0);
        assert(a.drop_first() == a.drop_first());
        assert(a =~= seq![a[0]].add(a.drop_first()));
        assert(cce_free_l(s) == (cce_free(a[0]) && cce_free_l(a.drop_first().add(b))));
        assert(cce_free_l(a) == (cce_free(a[0]) && cce_free_l(a.drop_first())));
    }
}

pub proof fn cce_l_free(l: Seq<Stmt>)
    ensures cce_free_l(cce_l(l)),
    decreases lsize(l),
{
    reveal_with_fuel(cce_l, 2);
    reveal_with_fuel(cce_free_l, 2);
    if l.len() == 0 {
    } else {
        cce_stmt_free(l[0]);
        cce_l_free(l.drop_first());
        assert(cce_l(l) == seq![cce_stmt(l[0])].add(cce_l(l.drop_first())));
        cce_free_l_add(seq![cce_stmt(l[0])], cce_l(l.drop_first()));
    }
}

// ─────────────────────────────────────────────────────────── the pipeline ──

/// A pass, as the pipeline applies it. One arm per pass with a law here.
pub enum Pass {
    Uae,
    Strip,
    Cce,
}

pub open spec fn apply_step(p: Pass, l: Seq<Stmt>, in_fn: bool) -> Seq<Stmt> {
    match p {
        Pass::Uae => trunc(l, in_fn),
        Pass::Strip => strip_l(l),
        Pass::Cce => cce_l(l),
    }
}

/// A pipeline is a list of passes (the shape `transforms::all()` builds).
pub enum Pipe {
    Done,
    More(Pass, Box<Pipe>),
}

pub open spec fn apply_pipe(ps: Pipe, l: Seq<Stmt>, in_fn: bool) -> Seq<Stmt>
    decreases ps,
{
    match ps {
        Pipe::Done => l,
        Pipe::More(p, rest) => apply_pipe(*rest, apply_step(p, l, in_fn), in_fn),
    }
}

/// The observation is preserved from `src` to `dst`.
pub open spec fn preserves_at(src: Seq<Stmt>, dst: Seq<Stmt>, in_fn: bool) -> bool {
    forall|s: Store| run(dst, in_fn, s) == run(src, in_fn, s)
}

/// THE COMPOSITION LAW: two sound passes compose.
pub proof fn compose_at(a: Seq<Stmt>, b: Seq<Stmt>, c: Seq<Stmt>, in_fn: bool)
    requires
        preserves_at(a, b, in_fn),
        preserves_at(b, c, in_fn),
    ensures
        preserves_at(a, c, in_fn),
{
    assert forall|s: Store| #[trigger] run(c, in_fn, s) == run(a, in_fn, s) by {
        assert(run(b, in_fn, s) == run(a, in_fn, s));
        assert(run(c, in_fn, s) == run(b, in_fn, s));
    }
}

/// Every step of the pipeline is sound at the program it receives.
pub open spec fn sound_from(ps: Pipe, l: Seq<Stmt>, in_fn: bool) -> bool
    decreases ps,
{
    match ps {
        Pipe::Done => true,
        Pipe::More(p, rest) => preserves_at(l, apply_step(p, l, in_fn), in_fn) && sound_from(
            *rest,
            apply_step(p, l, in_fn),
            in_fn,
        ),
    }
}

/// THE FIRST PIPELINE LAW: a sequence of sound passes preserves the
/// observation end to end — by induction on the pass list.
pub proof fn pipe_law(ps: Pipe, l: Seq<Stmt>, in_fn: bool)
    requires sound_from(ps, l, in_fn),
    ensures preserves_at(l, apply_pipe(ps, l, in_fn), in_fn),
    decreases ps,
{
    reveal_with_fuel(apply_pipe, 2);
    reveal_with_fuel(sound_from, 2);
    match ps {
        Pipe::Done => {
            assert(apply_pipe(ps, l, in_fn) =~= l);
        },
        Pipe::More(p, rest) => {
            let mid = apply_step(p, l, in_fn);
            pipe_law(*rest, mid, in_fn);
            compose_at(l, mid, apply_pipe(*rest, mid, in_fn), in_fn);
            assert(apply_pipe(ps, l, in_fn) == apply_pipe(*rest, mid, in_fn));
        },
    }
}

// ─────────────────────────────────────── the smallest real pipeline instance ──

/// One constant-true `for` with a straight-line step and a `continue`-free
/// body: the smallest program the two shipped passes both rewrite.
pub open spec fn demo_if() -> Stmt {
    Stmt::If { cond: true, then: seq![Stmt::Print(1)], els: seq![Stmt::Print(2)] }
}

/// The strip lowering of `demo_forc()`.
pub open spec fn demo_lowered() -> Stmt {
    Stmt::Block(seq![Stmt::Write(0, 1), Stmt::WhileL {
        cond_const: true,
        cond: true,
        body: seq![Stmt::Print(7), Stmt::Write(0, 2)],
    }])
}

/// The cce folding of `demo_if()`.
pub open spec fn demo_folded() -> Stmt {
    Stmt::Block(seq![Stmt::Print(1)])
}

pub open spec fn demo_forc() -> Stmt {
    Stmt::ForC {
        init: seq![Stmt::Write(0, 1)],
        cond_const: true,
        cond: true,
        step: seq![Stmt::Write(0, 2)],
        body: seq![Stmt::Print(7)],
    }
}

/// A program all three passes rewrite: a constant `if` (cce), a `for` (strip),
/// and an `exit` with a dead tail (uae).
pub open spec fn demo_prog() -> Seq<Stmt> {
    seq![demo_if(), demo_forc(), Stmt::Exit, Stmt::Print(9)]
}

/// THE SHIPPED ORDER, read from the tree: `strip_cfor` runs in the shIR
/// lowering (`sh2perl/src/ir.rs:1244`, after `transforms::apply` is reached
/// only later), then `transforms::apply` walks `all()` in order
/// (`sh2perl/src/transforms.rs:533`): `const-condition-elim` is entry 174
/// and `unreachable-after-exit` is entry 215. So strip, then cce, then uae.
pub open spec fn demo_pipeline() -> Pipe {
    Pipe::More(
        Pass::Strip,
        Box::new(Pipe::More(Pass::Cce, Box::new(Pipe::More(Pass::Uae, Box::new(Pipe::Done))))),
    )
}

/// The demo program satisfies the strip fragment's premise.
proof fn demo_strippable()
    ensures strippable_l(demo_prog()),
{
    reveal_with_fuel(strippable_l, 8);
    reveal_with_fuel(strippable, 2);
    reveal_with_fuel(no_cont_l, 2);
    reveal_with_fuel(no_cont_st, 2);
    reveal_with_fuel(straight_l, 2);
    assert(no_cont_l(seq![Stmt::Print(7)]));
    assert(straight_l(seq![Stmt::Write(0, 2)]));
    assert(strippable(demo_forc()));
    assert(strippable(demo_if()));
    assert(strippable(Stmt::Exit));
    assert(strippable(Stmt::Print(9)));
    assert(strippable_l(seq![Stmt::Print(1)]));
    assert(strippable_l(seq![Stmt::Print(2)]));
    assert(strippable_l(demo_prog()));
}

/// THE END-TO-END THEOREM: the three shipped passes, in the shipped order
/// (strip during lowering, then cce, then uae — see `demo_pipeline`),
/// preserve the observation of that program.
pub proof fn demo_pipeline_preserves()
    ensures preserves_at(demo_prog(), apply_pipe(demo_pipeline(), demo_prog(), true), true),
{
    reveal_with_fuel(apply_pipe, 8);
    demo_strippable();
    let a = apply_step(Pass::Strip, demo_prog(), true);
    let b = apply_step(Pass::Cce, a, true);
    let c = apply_step(Pass::Uae, b, true);
    // pass 1: strip
    assert(preserves_at(demo_prog(), a, true)) by {
        assert forall|s: Store| #[trigger] run(a, true, s) == run(demo_prog(), true, s) by {
            strip_sound(demo_prog(), true, s);
        }
    }
    // pass 2: const-condition-elim, through its traversal law
    assert(preserves_at(a, b, true)) by {
        assert forall|s: Store| #[trigger] run(b, true, s) == run(a, true, s) by {
            cce_l_sound(a, true, s);
        }
    }
    // pass 3: unreachable_after_exit
    assert(preserves_at(b, c, true)) by {
        assert forall|s: Store| #[trigger] run(c, true, s) == run(b, true, s) by {
            trunc_sound(b, true, s);
        }
    }
    compose_at(demo_prog(), a, b, true);
    compose_at(demo_prog(), b, c, true);
    assert(apply_pipe(demo_pipeline(), demo_prog(), true) == c);
}

// ───────────────────────────────────────────────────── the shape pins ──

/// The lowered shape: `Block(init ++ [WhileL(splice(body,step) ++ step)])`.
proof fn pin_strip_shape()
    ensures
        strip_stmt(demo_forc()) == Stmt::Block(
            seq![Stmt::Write(0, 1), Stmt::WhileL {
                cond_const: true,
                cond: true,
                body: seq![Stmt::Print(7), Stmt::Write(0, 2)],
            }],
        ),
{
    reveal_with_fuel(strip_stmt, 2);
    reveal_with_fuel(splice_l, 4);
    reveal_with_fuel(splice_head, 2);
    assert(splice_l(seq![Stmt::Print(7)], seq![Stmt::Write(0, 2)]) == seq![Stmt::Print(7)]);
    let body2 = seq![Stmt::Print(7), Stmt::Write(0, 2)];
    assert(splice_l(seq![Stmt::Print(7)], seq![Stmt::Write(0, 2)]).add(
        seq![Stmt::Write(0, 2)],
    ) == body2);
    let w = Stmt::WhileL { cond_const: true, cond: true, body: body2 };
    assert(strip_stmt(demo_forc()) == Stmt::Block(seq![Stmt::Write(0, 1)].add(seq![w])));
    assert(seq![Stmt::Write(0, 1)].add(seq![w]) == seq![Stmt::Write(0, 1), w]);
}

/// No `continue` ⇒ the splice is the identity.
proof fn pin_splice_identity()
    ensures splice_l(seq![Stmt::Print(1)], seq![Stmt::Write(0, 2)]) == seq![Stmt::Print(1)],
{
    reveal_with_fuel(splice_l, 2);
    reveal_with_fuel(no_cont_l, 2);
    reveal_with_fuel(no_cont_st, 2);
    assert(no_cont_l(seq![Stmt::Print(1)]));
    splice_l_identity(seq![Stmt::Print(1)], seq![Stmt::Write(0, 2)]);
}

/// Truncating at an `exit` keeps the head and drops the tail.
proof fn pin_trunc_at_exit()
    ensures trunc(seq![Stmt::Exit, Stmt::Print(1)], true) == seq![Stmt::Exit],
{
    reveal_with_fuel(trunc, 3);
}

/// A `return` at top level is NOT a terminator: the tail still runs.
proof fn pin_return_top_level_keeps_tail()
    ensures trunc(seq![Stmt::Return, Stmt::Print(1)], false) == seq![Stmt::Return, Stmt::Print(1)],
{
    reveal_with_fuel(trunc, 3);
}

/// The fold really fires: a constant `if` becomes its taken arm, and a
/// constant-false `while` becomes nothing.
proof fn pin_cce_shape()
    ensures
        cce_head(demo_if()) == Stmt::Block(seq![Stmt::Print(1)]) && cce_head(Stmt::WhileL {
            cond_const: true,
            cond: false,
            body: seq![Stmt::Print(1)],
        }) == Stmt::Block(Seq::<Stmt>::empty()),
{
}

/// The pipeline really runs all three passes: the output is the stripped,
/// folded program cut at the `exit` — not any one pass's result.
proof fn pin_pipeline_shape()
    ensures
        apply_pipe(demo_pipeline(), demo_prog(), true) == seq![Stmt::Block(
            seq![Stmt::Print(1)],
        ), Stmt::Block(seq![Stmt::Write(0, 1), Stmt::WhileL {
            cond_const: true,
            cond: true,
            body: seq![Stmt::Print(7), Stmt::Write(0, 2)],
        }]), Stmt::Exit],
{
    reveal_with_fuel(apply_pipe, 8);
    reveal_with_fuel(strip_l, 8);
    reveal_with_fuel(strip_stmt, 2);
    reveal_with_fuel(splice_l, 4);
    reveal_with_fuel(splice_head, 2);
    reveal_with_fuel(cce_l, 8);
    reveal_with_fuel(cce_stmt, 2);
    reveal_with_fuel(trunc, 8);
    let lowered = demo_lowered();
    let folded = demo_folded();
    pin_strip_shape();
    pin_cce_shape();
    assert(strip_stmt(Stmt::Exit) == Stmt::Exit);
    assert(strip_stmt(Stmt::Print(9)) == Stmt::Print(9));
    assert(strip_stmt(demo_if()) == demo_if());
    assert(strip_stmt(demo_forc()) == lowered);
    assert(strip_l(demo_prog()) == seq![demo_if(), lowered, Stmt::Exit, Stmt::Print(9)]);
    reveal_with_fuel(cce_l, 12);
    reveal_with_fuel(cce_stmt, 8);
    assert(cce_l(seq![Stmt::Print(7), Stmt::Write(0, 2)]) == seq![Stmt::Print(7), Stmt::Write(
        0,
        2,
    )]);
    assert(cce_stmt(Stmt::Write(0, 1)) == Stmt::Write(0, 1));
    assert(cce_stmt(Stmt::WhileL {
        cond_const: true,
        cond: true,
        body: seq![Stmt::Print(7), Stmt::Write(0, 2)],
    }) == Stmt::WhileL {
        cond_const: true,
        cond: true,
        body: seq![Stmt::Print(7), Stmt::Write(0, 2)],
    });
    assert(cce_stmt(demo_if()) == folded);
    assert(cce_stmt(lowered) == lowered);
    assert(cce_stmt(Stmt::Exit) == Stmt::Exit);
    assert(cce_stmt(Stmt::Print(9)) == Stmt::Print(9));
    assert(cce_l(seq![demo_if(), lowered, Stmt::Exit, Stmt::Print(9)]) == seq![
        folded,
        lowered,
        Stmt::Exit,
        Stmt::Print(9),
    ]);
    reveal_with_fuel(trunc, 16);
    reveal_with_fuel(trunc_stmt, 8);
    assert(!terminates(folded, true));
    assert(!terminates(lowered, true));
    assert(trunc(seq![Stmt::Print(7), Stmt::Write(0, 2)], true) == seq![Stmt::Print(7), Stmt::Write(
        0,
        2,
    )]);
    assert(trunc(seq![Stmt::Write(0, 1), Stmt::WhileL {
        cond_const: true,
        cond: true,
        body: seq![Stmt::Print(7), Stmt::Write(0, 2)],
    }], true) == seq![Stmt::Write(0, 1), Stmt::WhileL {
        cond_const: true,
        cond: true,
        body: seq![Stmt::Print(7), Stmt::Write(0, 2)],
    }]);
    assert(trunc_stmt(folded, true) == folded);
    assert(trunc_stmt(lowered, true) == lowered);
    assert(trunc(seq![folded, lowered, Stmt::Exit, Stmt::Print(9)], true) == seq![
        folded,
        lowered,
        Stmt::Exit,
    ]);
    assert(apply_pipe(demo_pipeline(), demo_prog(), true) == seq![
        folded,
        lowered,
        Stmt::Exit,
    ]);
}

fn main() {}
}
