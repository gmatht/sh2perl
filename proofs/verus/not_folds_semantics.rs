// not_folds_semantics.rs — `not_identity.rs` restated over a small shIR
// node semantics, without naming bash.
//
// The node semantics (written here, self-contained):
//
//   Observable state  st : State  (a map from variable names to values)
//   Terms             t  : Term   ::= Lit(n) | Var(name)
//   Conditions        c  : Cond   ::= Bool(b)
//                                  |  Cmp(op, t1, t2)
//                                  |  Not { inner, consistent }
//   Denotation        ⟦·⟧(st) : Cond -> bool
//     ⟦Bool(b)⟧(st)        = b
//     ⟦Cmp(op,t1,t2)⟧(st)  = cmp_den(op, ⟦t1⟧(st), ⟦t2⟧(st))
//     ⟦Not{inner,·}⟧(st)   = ¬ ⟦inner⟧(st)
//   Observational equality:
//     lhs ≡ rhs  iff  for every state st,  ⟦lhs⟧(st) = ⟦rhs⟧(st).
//
// A rewrite is correct when its rule preserves the denotation from every
// state (pointwise), hence the two nodes are observationally equal.
//
// The two rules of `src/transforms/not_identity.rs`:
//   (a) fold: `!(!x)` -> `x`, gated on both Nots being duplicated-
//       consistent (`lhs == rhs` in the source). Renderer-agnostic.
//   (b) flip: `!(a OP b)` -> `a (flip OP) b` for the six comparisons,
//       gated on the outer Not being duplicated-consistent, and sound
//       only when the backend's op pairs are exact complements (the
//       rust gate; Perl renders Eq numeric and Ne string).
//
// What is out of model (stated):
//   - Side effects of operands (the source says both rules evaluate the
//     operands once either way; terms here are pure).
//   - The `consistent` flag is the model of the source's `lhs == rhs`
//     duplication check; a false flag means refusual on both rules.
//   - `&&`/`||` De Morgan (the pass refuses), quadruple-negation
//     unwinding (iteration of the same per-node rule), and statement
//     traversal (`rewrite_expr` recursion).
//   - The Perl Eq/Ne asymmetry is the counterexample that makes the
//     complement hypothesis load-bearing; the model proves the flip is
//     sound where the hypothesis holds (over integers here).
use vstd::prelude::*;

verus! {

// ---- the small node semantics ----

pub type Name = nat;
pub type Value = int;
pub type State = Map<Name, Value>;

pub enum CmpOp {
    Eq,
    Ne,
    Lt,
    Gt,
    Le,
    Ge,
}

pub enum Term {
    Lit(Value),
    Var(Name),
}

pub open spec fn term_den(t: Term, st: State) -> Value {
    match t {
        Term::Lit(v) => v,
        Term::Var(n) => if st.dom().contains(n) { st[n] } else { 0 },
    }
}

pub open spec fn cmp_den(op: CmpOp, a: Value, b: Value) -> bool {
    match op {
        CmpOp::Eq => a == b,
        CmpOp::Ne => a != b,
        CmpOp::Lt => a < b,
        CmpOp::Gt => a > b,
        CmpOp::Le => a <= b,
        CmpOp::Ge => a >= b,
    }
}

// Conditions. `consistent` models the source's `lhs == rhs` duplication
// check on a Not node: false means the pass refuses to rewrite it.
pub enum Cond {
    Bool(bool),
    Cmp { op: CmpOp, lhs: Box<Term>, rhs: Box<Term> },
    Not { inner: Box<Cond>, consistent: bool },
}

// Per-node meaning over the observable state.
pub open spec fn den(c: Cond, st: State) -> bool
    decreases c,
{
    match c {
        Cond::Bool(v) => v,
        Cond::Cmp { op, lhs, rhs } => {
            cmp_den(op, term_den(*lhs, st), term_den(*rhs, st))
        },
        Cond::Not { inner, .. } => !den(*inner, st),
    }
}

// Observational equality: same truth value in every observable state.
pub open spec fn obs_equiv(lhs: Cond, rhs: Cond) -> bool {
    forall|st: State| den(lhs, st) == den(rhs, st)
}

// The flip table (exactly the pass's match).
pub open spec fn flip_op(op: CmpOp) -> CmpOp {
    match op {
        CmpOp::Eq => CmpOp::Ne,
        CmpOp::Ne => CmpOp::Eq,
        CmpOp::Lt => CmpOp::Ge,
        CmpOp::Gt => CmpOp::Le,
        CmpOp::Le => CmpOp::Gt,
        CmpOp::Ge => CmpOp::Lt,
    }
}

// The fold: Not(Not(x)) -> x, gated on both consistency flags.
pub open spec fn fold_not(c: Cond) -> Cond {
    match c {
        Cond::Not { inner, consistent } => {
            if consistent {
                match *inner {
                    Cond::Not { inner: x, consistent: inner_ok } => {
                        if inner_ok { *x } else { c }
                    },
                    _ => c,
                }
            } else {
                c
            }
        },
        _ => c,
    }
}

// The flip: Not(a OP b) -> a (flip OP) b, gated on the outer
// consistency flag (the source checks `ol == or` before the mode arm).
pub open spec fn flip_not(c: Cond) -> Cond {
    match c {
        Cond::Not { inner, consistent } => {
            if consistent {
                match *inner {
                    Cond::Cmp { op, lhs, rhs } => Cond::Cmp {
                        op: flip_op(op),
                        lhs,
                        rhs,
                    },
                    _ => c,
                }
            } else {
                c
            }
        },
        _ => c,
    }
}

// ---- the obligations: rewrite preserves ⟦·⟧ from every state ----

// (a) fold: ⟦fold_not(c)⟧(st) = ⟦c⟧(st).
proof fn fold_preserves_denotation(c: Cond, st: State)
    ensures den(fold_not(c), st) == den(c, st),
{
    match c {
        Cond::Bool(_) => {},
        Cond::Cmp { .. } => {},
        Cond::Not { inner, consistent } => {
            assert(den(c, st) == !den(*inner, st));
            if consistent {
                match *inner {
                    Cond::Not { inner: x, consistent: inner_ok } => {
                        assert(den(*inner, st) == !den(*x, st));
                        if inner_ok {
                            assert(fold_not(c) == *x);
                        } else {
                            assert(fold_not(c) == c);
                        }
                    },
                    _ => assert(fold_not(c) == c),
                }
            } else {
                assert(fold_not(c) == c);
            }
        },
    }
}

pub proof fn fold_obs_equiv(c: Cond)
    ensures obs_equiv(fold_not(c), c),
{
    assert forall|st: State| den(fold_not(c), st) == den(c, st) by {
        fold_preserves_denotation(c, st);
    }
}

// Exact complements over the integer value domain (the rust gate's
// content). A backend whose Eq/Ne are not complements does not satisfy
// this and must not flip.
proof fn int_complements(a: Value, b: Value)
    ensures
        cmp_den(CmpOp::Ne, a, b) == !cmp_den(CmpOp::Eq, a, b),
        cmp_den(CmpOp::Eq, a, b) == !cmp_den(CmpOp::Ne, a, b),
        cmp_den(CmpOp::Ge, a, b) == !cmp_den(CmpOp::Lt, a, b),
        cmp_den(CmpOp::Le, a, b) == !cmp_den(CmpOp::Gt, a, b),
        cmp_den(CmpOp::Gt, a, b) == !cmp_den(CmpOp::Le, a, b),
        cmp_den(CmpOp::Lt, a, b) == !cmp_den(CmpOp::Ge, a, b),
{
}

// (b) flip: ⟦flip_not(c)⟧(st) = ⟦c⟧(st) under the complement table.
proof fn flip_preserves_denotation(c: Cond, st: State)
    ensures den(flip_not(c), st) == den(c, st),
{
    match c {
        Cond::Bool(_) => {},
        Cond::Cmp { .. } => {},
        Cond::Not { inner, consistent } => {
            if consistent {
                match *inner {
                    Cond::Cmp { op, lhs, rhs } => {
                        assert(den(*inner, st) == cmp_den(
                            op,
                            term_den(*lhs, st),
                            term_den(*rhs, st),
                        ));
                        assert(den(c, st) == !den(*inner, st));
                        assert(den(c, st) == !cmp_den(
                            op,
                            term_den(*lhs, st),
                            term_den(*rhs, st),
                        ));
                        assert(flip_not(c) == Cond::Cmp {
                            op: flip_op(op),
                            lhs,
                            rhs,
                        });
                        let a = term_den(*lhs, st);
                        let b = term_den(*rhs, st);
                        int_complements(a, b);
                        match op {
                            CmpOp::Eq => {},
                            CmpOp::Ne => {},
                            CmpOp::Lt => {},
                            CmpOp::Gt => {},
                            CmpOp::Le => {},
                            CmpOp::Ge => {},
                        }
                    },
                    _ => assert(flip_not(c) == c),
                }
            } else {
                assert(flip_not(c) == c);
            }
        },
    }
}

pub proof fn flip_obs_equiv(c: Cond)
    ensures obs_equiv(flip_not(c), c),
{
    assert forall|st: State| den(flip_not(c), st) == den(c, st) by {
        flip_preserves_denotation(c, st);
    }
}

// ---- Fidelity pins (mirror the source's tests) ----

// `!(!x)` folds to `x` (doubled-consistent).
proof fn pin_double_not_folds()
    ensures fold_not(
        Cond::Not {
            inner: Box::new(Cond::Not {
                inner: Box::new(Cond::Bool(true)),
                consistent: true,
            }),
            consistent: true,
        },
    ) == Cond::Bool(true),
{
}

// A single `Not(x)` is untouched.
proof fn pin_single_not_untouched()
    ensures fold_not(
        Cond::Not { inner: Box::new(Cond::Bool(true)), consistent: true },
    ) == (Cond::Not { inner: Box::new(Cond::Bool(true)), consistent: true }),
{
}

// An inconsistent inner `Not` refuses.
proof fn pin_inconsistent_inner_refuses()
    ensures fold_not(
        Cond::Not {
            inner: Box::new(Cond::Not {
                inner: Box::new(Cond::Bool(false)),
                consistent: false,
            }),
            consistent: true,
        },
    ) == (Cond::Not {
        inner: Box::new(Cond::Not {
            inner: Box::new(Cond::Bool(false)),
            consistent: false,
        }),
        consistent: true,
    }),
{
}

// An inconsistent OUTER `Not` refuses the fold.
proof fn pin_inconsistent_outer_fold_refuses()
    ensures fold_not(
        Cond::Not { inner: Box::new(Cond::Bool(true)), consistent: false },
    ) == (Cond::Not { inner: Box::new(Cond::Bool(true)), consistent: false }),
{
}

// An inconsistent OUTER `Not` refuses the flip too (source gate).
proof fn pin_inconsistent_outer_flip_refuses()
    ensures flip_not(
        Cond::Not {
            inner: Box::new(Cond::Cmp {
                op: CmpOp::Ne,
                lhs: Box::new(Term::Var(0)),
                rhs: Box::new(Term::Lit(1)),
            }),
            consistent: false,
        },
    ) == (Cond::Not {
        inner: Box::new(Cond::Cmp {
            op: CmpOp::Ne,
            lhs: Box::new(Term::Var(0)),
            rhs: Box::new(Term::Lit(1)),
        }),
        consistent: false,
    }),
{
}

// Flip: `!(a Ne b)` -> `a Eq b`.
proof fn pin_flip_ne_to_eq()
    ensures flip_not(
        Cond::Not {
            inner: Box::new(Cond::Cmp {
                op: CmpOp::Ne,
                lhs: Box::new(Term::Lit(3)),
                rhs: Box::new(Term::Lit(5)),
            }),
            consistent: true,
        },
    ) == (Cond::Cmp {
        op: CmpOp::Eq,
        lhs: Box::new(Term::Lit(3)),
        rhs: Box::new(Term::Lit(5)),
    }),
{
}

// Flip: `!(a Lt b)` -> `a Ge b`.
proof fn pin_flip_lt_to_ge()
    ensures flip_not(
        Cond::Not {
            inner: Box::new(Cond::Cmp {
                op: CmpOp::Lt,
                lhs: Box::new(Term::Lit(1)),
                rhs: Box::new(Term::Lit(2)),
            }),
            consistent: true,
        },
    ) == (Cond::Cmp {
        op: CmpOp::Ge,
        lhs: Box::new(Term::Lit(1)),
        rhs: Box::new(Term::Lit(2)),
    }),
{
}

// And/Or are not comparisons, so the flip leaves them alone.
proof fn pin_flip_non_comparison_untouched()
    ensures flip_not(
        Cond::Not {
            inner: Box::new(Cond::Bool(true)),
            consistent: true,
        },
    ) == (Cond::Not {
        inner: Box::new(Cond::Bool(true)),
        consistent: true,
    }),
{
}

// Value check: the flip is invisible at runtime.
proof fn pin_flip_invisible_at_runtime(st: State)
    ensures den(
        flip_not(
            Cond::Not {
                inner: Box::new(Cond::Cmp {
                    op: CmpOp::Ne,
                    lhs: Box::new(Term::Lit(3)),
                    rhs: Box::new(Term::Lit(5)),
                }),
                consistent: true,
            },
        ),
        st,
    ) == den(
        Cond::Not {
            inner: Box::new(Cond::Cmp {
                op: CmpOp::Ne,
                lhs: Box::new(Term::Lit(3)),
                rhs: Box::new(Term::Lit(5)),
            }),
            consistent: true,
        },
        st,
    ),
{
    flip_preserves_denotation(
        Cond::Not {
            inner: Box::new(Cond::Cmp {
                op: CmpOp::Ne,
                lhs: Box::new(Term::Lit(3)),
                rhs: Box::new(Term::Lit(5)),
            }),
            consistent: true,
        },
        st,
    );
}

// Value check: `!(!false)` is false either way.
proof fn pin_fold_invisible_at_runtime(st: State)
    ensures den(
        fold_not(
            Cond::Not {
                inner: Box::new(Cond::Not {
                    inner: Box::new(Cond::Bool(false)),
                    consistent: true,
                }),
                consistent: true,
            },
        ),
        st,
    ) == false,
{
    fold_preserves_denotation(
        Cond::Not {
            inner: Box::new(Cond::Not {
                inner: Box::new(Cond::Bool(false)),
                consistent: true,
            }),
            consistent: true,
        },
        st,
    );
}

fn main() {}

}
