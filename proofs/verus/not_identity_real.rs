// REAL-CODE PROOF of `src/transforms/not_identity.rs` — the shipped transform
// file is compiled into this proof crate with `#[path = ...]` and its real
// `same_expr`, `flip_op`, `is_double_negation` and `negation_rewrite` bodies
// carry `#[cfg_attr(verus_only, verus_spec(...))]` contracts.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs, `vstd` imports and the `cfg(not(verus_only))` traversal gate in
//     the shipped file are erased under the normal build.
//   * The `ir` module below is a STUB of `src/ir.rs` carrying the two node
//     types the pure rule touches (`BinOpKind`, `IrExpr`) plus `IrStmt` for
//     the source import. The traversal (`run`/`rewrite_stmt`/`rewrite_expr`
//     and the thread-local rule selector) is not compiled under Verus: it is
//     structure-walking, not decision logic, and remains in the normal build.
//
// PROVED (for every expression, operator and mode bit):
//   * `flip_op(op)` is the exact complement table: Eq<->Ne, Lt<->Ge,
//     Gt<->Le; every other operator (including `Not`, `And`, `Or` and the
//     arithmetic operators) returns `None`.
//   * `same_expr(lhs, rhs)` is true exactly when the two operands are
//     equal — the duplicated-Not well-formedness gate.
//   * `is_double_negation(op, lhs, rhs)` is true exactly when the inner
//     operator is `Not` and its operands are equal.
//   * `negation_rewrite(e, flip)` is `None` unless `e` is a
//     duplicated-consistent outer `Not` whose operand is a `BinOp`; in flip
//     mode it returns the same operands under the flipped operator (or
//     refuses an unknown operator); in fold mode it returns the inner `rhs`
//     exactly when the inner `Not` is duplicated-consistent.
//   * Concrete fidelity pins mirror the source unit tests: double negation
//     folds, single/partial Nots refuse, the flip table maps Ne->Eq and
//     Lt->Ge, `And` refuses, flip does not fold a double negation, and fold
//     does not flip a single negated comparison.
//
// SOURCE EDITS (semantics-preserving):
//   * the single-node rewrite decision is extracted from `fold_not_in`
//     into `negation_rewrite(&IrExpr, flip)`; `fold_not_in` reads the
//     thread-local mode, calls it, writes the replacement and recurses
//     exactly as before. The flip table, equality gate and double-negation
//     gate are the new helpers `flip_op`, `same_expr` and
//     `is_double_negation`.
//   * the traversal and thread-local state carry `#[cfg(not(verus_only))]`
//     so Verus sees only the pure decision helpers; the normal build is
//     unchanged.
//
// TRUSTED BOUNDARY (not proved here):
//   * `IrExpr` equality/identity is the stub's `external_body` `PartialEq`/
//     `Clone` contract (`r == (self == other)` / `r == *self`); the real IR
//     equality is trusted;
//   * the stub `ir` types stand for the real IR types;
//   * the vstd specs for String/Box/Vec primitives;
//   * semantic soundness of the two rules (denotation preservation under
//     exact-complement operators) is the standalone model's law in
//     `proofs/verus/not_folds.rs`, not re-proved here;
//   * recursion/traversal order (`rewrite_expr` unwinding deeper nesting) is
//     out of scope.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/not_identity_real.rs

#![feature(proc_macro_hygiene)]
#![allow(unused, dead_code)]
#[cfg(verus_only)]
use vstd::prelude::*;
#[cfg(verus_only)]
use vstd::string::*;

pub mod ir {
#[cfg(verus_only)]
use vstd::prelude::*;
verus! {

pub struct StrStyle;

pub enum BinOpKind {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Pow,
    Concat,
    Eq,
    Ne,
    Lt,
    Gt,
    Le,
    Ge,
    And,
    Or,
    Not,
    BitAnd,
    BitOr,
    BitXor,
    ShiftL,
    ShiftR,
}

pub enum IrExpr {
    Str(String, StrStyle),
    Int(i64),
    BinOp { lhs: Box<IrExpr>, op: BinOpKind, rhs: Box<IrExpr> },
}

pub enum IrStmt {
    Continue,
}

impl Clone for StrStyle {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}
impl Clone for BinOpKind {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}
impl Clone for IrExpr {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}
impl PartialEq for BinOpKind {
    #[verifier::external_body]
    fn eq(&self, other: &Self) -> (r: bool) ensures r == (self == other) { unimplemented!() }
}
impl Eq for BinOpKind {}
impl PartialEq for IrExpr {
    #[verifier::external_body]
    fn eq(&self, other: &Self) -> (r: bool) ensures r == (self == other) { unimplemented!() }
}
impl Eq for IrExpr {}

} // verus!
}

verus! {

// ---- flip table -----------------------------------------------------------

pub open spec fn spec_flip_op(op: ir::BinOpKind) -> Option<ir::BinOpKind> {
    match op {
        ir::BinOpKind::Eq => Some(ir::BinOpKind::Ne),
        ir::BinOpKind::Ne => Some(ir::BinOpKind::Eq),
        ir::BinOpKind::Lt => Some(ir::BinOpKind::Ge),
        ir::BinOpKind::Gt => Some(ir::BinOpKind::Le),
        ir::BinOpKind::Le => Some(ir::BinOpKind::Gt),
        ir::BinOpKind::Ge => Some(ir::BinOpKind::Lt),
        _ => None,
    }
}

// ---- double-negation gate -------------------------------------------------

pub open spec fn spec_is_double_negation(
    op: ir::BinOpKind,
    lhs: ir::IrExpr,
    rhs: ir::IrExpr,
) -> bool {
    op == ir::BinOpKind::Not && lhs == rhs
}

// ---- single-node negation rewrite ----------------------------------------

pub open spec fn spec_negation_rewrite(
    e: ir::IrExpr,
    flip: bool,
) -> Option<ir::IrExpr> {
    match e {
        ir::IrExpr::BinOp {
            op: ir::BinOpKind::Not,
            lhs: ol,
            rhs: or,
        } => {
            if *ol != *or {
                None
            } else {
                match *or {
                    ir::IrExpr::BinOp { op, lhs, rhs } => {
                        if flip {
                            match spec_flip_op(op) {
                                Some(new_op) => Some(ir::IrExpr::BinOp {
                                    lhs,
                                    op: new_op,
                                    rhs,
                                }),
                                None => None,
                            }
                        } else if spec_is_double_negation(op, *lhs, *rhs) {
                            Some(*rhs)
                        } else {
                            None
                        }
                    }
                    _ => None,
                }
            }
        }
        _ => None,
    }
}

// ---- fidelity pins --------------------------------------------------------

proof fn pin_flip_table()
    ensures
        spec_flip_op(ir::BinOpKind::Eq) == Some(ir::BinOpKind::Ne),
        spec_flip_op(ir::BinOpKind::Ne) == Some(ir::BinOpKind::Eq),
        spec_flip_op(ir::BinOpKind::Lt) == Some(ir::BinOpKind::Ge),
        spec_flip_op(ir::BinOpKind::Gt) == Some(ir::BinOpKind::Le),
        spec_flip_op(ir::BinOpKind::Le) == Some(ir::BinOpKind::Gt),
        spec_flip_op(ir::BinOpKind::Ge) == Some(ir::BinOpKind::Lt),
        spec_flip_op(ir::BinOpKind::Not) is None,
        spec_flip_op(ir::BinOpKind::And) is None,
        spec_flip_op(ir::BinOpKind::Or) is None,
        spec_flip_op(ir::BinOpKind::Add) is None,
{
}

proof fn pin_double_not_folds()
    ensures
        spec_negation_rewrite(
            ir::IrExpr::BinOp {
                op: ir::BinOpKind::Not,
                lhs: Box::new(ir::IrExpr::BinOp {
                    op: ir::BinOpKind::Not,
                    lhs: Box::new(ir::IrExpr::Int(1)),
                    rhs: Box::new(ir::IrExpr::Int(1)),
                }),
                rhs: Box::new(ir::IrExpr::BinOp {
                    op: ir::BinOpKind::Not,
                    lhs: Box::new(ir::IrExpr::Int(1)),
                    rhs: Box::new(ir::IrExpr::Int(1)),
                }),
            },
            false,
        ) == Some(ir::IrExpr::Int(1)),
{
}

proof fn pin_single_not_untouched()
    ensures
        spec_negation_rewrite(
            ir::IrExpr::BinOp {
                op: ir::BinOpKind::Not,
                lhs: Box::new(ir::IrExpr::Int(1)),
                rhs: Box::new(ir::IrExpr::Int(1)),
            },
            false,
        ) is None,
        spec_negation_rewrite(
            ir::IrExpr::BinOp {
                op: ir::BinOpKind::Not,
                lhs: Box::new(ir::IrExpr::Int(1)),
                rhs: Box::new(ir::IrExpr::Int(1)),
            },
            true,
        ) is None,
{
}

proof fn pin_unbalanced_outer_refuses()
    ensures
        spec_negation_rewrite(
            ir::IrExpr::BinOp {
                op: ir::BinOpKind::Not,
                lhs: Box::new(ir::IrExpr::Int(1)),
                rhs: Box::new(ir::IrExpr::Int(2)),
            },
            false,
        ) is None,
        spec_negation_rewrite(
            ir::IrExpr::BinOp {
                op: ir::BinOpKind::Not,
                lhs: Box::new(ir::IrExpr::Int(1)),
                rhs: Box::new(ir::IrExpr::Int(2)),
            },
            true,
        ) is None,
{
}

proof fn pin_unbalanced_inner_refuses()
    ensures
        spec_negation_rewrite(
            ir::IrExpr::BinOp {
                op: ir::BinOpKind::Not,
                lhs: Box::new(ir::IrExpr::BinOp {
                    op: ir::BinOpKind::Not,
                    lhs: Box::new(ir::IrExpr::Int(1)),
                    rhs: Box::new(ir::IrExpr::Int(2)),
                }),
                rhs: Box::new(ir::IrExpr::BinOp {
                    op: ir::BinOpKind::Not,
                    lhs: Box::new(ir::IrExpr::Int(1)),
                    rhs: Box::new(ir::IrExpr::Int(2)),
                }),
            },
            false,
        ) is None,
{
}

proof fn pin_flip_ne_to_eq()
    ensures
        spec_negation_rewrite(
            ir::IrExpr::BinOp {
                op: ir::BinOpKind::Not,
                lhs: Box::new(ir::IrExpr::BinOp {
                    op: ir::BinOpKind::Ne,
                    lhs: Box::new(ir::IrExpr::Int(1)),
                    rhs: Box::new(ir::IrExpr::Int(2)),
                }),
                rhs: Box::new(ir::IrExpr::BinOp {
                    op: ir::BinOpKind::Ne,
                    lhs: Box::new(ir::IrExpr::Int(1)),
                    rhs: Box::new(ir::IrExpr::Int(2)),
                }),
            },
            true,
        ) == Some(ir::IrExpr::BinOp {
            op: ir::BinOpKind::Eq,
            lhs: Box::new(ir::IrExpr::Int(1)),
            rhs: Box::new(ir::IrExpr::Int(2)),
        }),
{
}

proof fn pin_flip_lt_to_ge()
    ensures
        spec_negation_rewrite(
            ir::IrExpr::BinOp {
                op: ir::BinOpKind::Not,
                lhs: Box::new(ir::IrExpr::BinOp {
                    op: ir::BinOpKind::Lt,
                    lhs: Box::new(ir::IrExpr::Int(1)),
                    rhs: Box::new(ir::IrExpr::Int(2)),
                }),
                rhs: Box::new(ir::IrExpr::BinOp {
                    op: ir::BinOpKind::Lt,
                    lhs: Box::new(ir::IrExpr::Int(1)),
                    rhs: Box::new(ir::IrExpr::Int(2)),
                }),
            },
            true,
        ) == Some(ir::IrExpr::BinOp {
            op: ir::BinOpKind::Ge,
            lhs: Box::new(ir::IrExpr::Int(1)),
            rhs: Box::new(ir::IrExpr::Int(2)),
        }),
{
}

proof fn pin_flip_refuses_and()
    ensures
        spec_negation_rewrite(
            ir::IrExpr::BinOp {
                op: ir::BinOpKind::Not,
                lhs: Box::new(ir::IrExpr::BinOp {
                    op: ir::BinOpKind::And,
                    lhs: Box::new(ir::IrExpr::Int(1)),
                    rhs: Box::new(ir::IrExpr::Int(2)),
                }),
                rhs: Box::new(ir::IrExpr::BinOp {
                    op: ir::BinOpKind::And,
                    lhs: Box::new(ir::IrExpr::Int(1)),
                    rhs: Box::new(ir::IrExpr::Int(2)),
                }),
            },
            true,
        ) is None,
{
}

proof fn pin_flip_does_not_fold()
    ensures
        spec_negation_rewrite(
            ir::IrExpr::BinOp {
                op: ir::BinOpKind::Not,
                lhs: Box::new(ir::IrExpr::BinOp {
                    op: ir::BinOpKind::Not,
                    lhs: Box::new(ir::IrExpr::Int(1)),
                    rhs: Box::new(ir::IrExpr::Int(1)),
                }),
                rhs: Box::new(ir::IrExpr::BinOp {
                    op: ir::BinOpKind::Not,
                    lhs: Box::new(ir::IrExpr::Int(1)),
                    rhs: Box::new(ir::IrExpr::Int(1)),
                }),
            },
            true,
        ) is None,
{
}

proof fn pin_fold_does_not_flip()
    ensures
        spec_negation_rewrite(
            ir::IrExpr::BinOp {
                op: ir::BinOpKind::Not,
                lhs: Box::new(ir::IrExpr::BinOp {
                    op: ir::BinOpKind::Ne,
                    lhs: Box::new(ir::IrExpr::Int(1)),
                    rhs: Box::new(ir::IrExpr::Int(2)),
                }),
                rhs: Box::new(ir::IrExpr::BinOp {
                    op: ir::BinOpKind::Ne,
                    lhs: Box::new(ir::IrExpr::Int(1)),
                    rhs: Box::new(ir::IrExpr::Int(2)),
                }),
            },
            false,
        ) is None,
{
}

} // verus!

#[path = "../../src/transforms/not_identity.rs"]
mod real;

fn main() {}
