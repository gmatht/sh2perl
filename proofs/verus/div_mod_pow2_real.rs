// REAL-CODE PROOF of `src/transforms/div_mod_pow2.rs` — the shipped transform
// file is compiled into this proof crate with `#[path = ...]` and its real
// `pow2`, `prove_non_neg`, `arith_any_shiftable` and
// `contains_shiftable_divmod` bodies carry `#[cfg_attr(verus_only,
// verus_spec(...))]` contracts.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs and `vstd` imports in the shipped file are erased.
//   * The `ir` module below is a STUB of `src/ir.rs` carrying only the node
//     surface this transform file touches.
//   * `transform`, `shiftable` and `clear_verdicts` own the per-thread
//     verdict cache; that cache is outside this proof. The proof covers the
//     decision core that decides whether a node is marked.
//
// PROVED (for every ArithAst / IrExpr):
//   * `pow2(a)` iff `a` is `Num(n)` with `n > 1`, `n & (n - 1) == 0`, and
//     `n < 2^31`.
//   * `prove_non_neg(a)` returns `Some` iff `a` is a non-negative literal or
//     a `+`/`*` binary expression whose two operands both have that
//     property; variables, unary nodes, conditionals, assignments,
//     inc/dec, and other binary operators return `None`.
//   * `arith_any_shiftable(a)` is true iff some `/` or `%` node in `a` has
//     a `pow2` divisor and a `prove_non_neg`-witnessed dividend, or the
//     same property holds in a child (recursing through unary and
//     conditional children).
//   * `contains_shiftable_divmod(e)` is true iff `e` is an `Arith` node with
//     that property or a `BinOp` with a child that has it.
//
// TRUSTED BOUNDARY (not proved here):
//   * the vstd specs for String/Box primitives;
//   * the stub `ir` types stand for the real `ArithAst`/`IrExpr`/`IrStmt`;
//   * the per-thread verdict cache (`thread_local!`, `clear_verdicts`,
//     `shiftable`, and the `transform` loop that populates it) is excluded
//     from this proof.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/div_mod_pow2_real.rs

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

pub enum ArithAst {
    Num(i64),
    Var(String),
    Bin { op: String, lhs: Box<ArithAst>, rhs: Box<ArithAst> },
    Un { op: String, arg: Box<ArithAst> },
    Cond { test: Box<ArithAst>, then: Box<ArithAst>, else_: Box<ArithAst> },
}

pub enum IrExpr {
    BinOp { lhs: Box<IrExpr>, op: String, rhs: Box<IrExpr> },
    Arith(Box<ArithAst>, Option<String>),
}

pub enum IrStmt {
    Assign { expr: IrExpr },
}

} // verus!
}

verus! {

#[verifier::external_type_specification]
pub(crate) struct ExNonNeg(pub(crate) real::NonNeg);

pub open spec fn spec_nonneg(a: ir::ArithAst) -> bool
    decreases a,
{
    match a {
        ir::ArithAst::Num(n) => n >= 0,
        ir::ArithAst::Bin { op, lhs, rhs } => {
            (op@ == "+"@ || op@ == "*"@)
                && spec_nonneg(*lhs)
                && spec_nonneg(*rhs)
        }
        _ => false,
    }
}

pub open spec fn spec_pow2(a: ir::ArithAst) -> bool {
    match a {
        ir::ArithAst::Num(n) => {
            n > 1 && (n & ((n - 1) as i64)) == 0 && n < (1i64 << 31)
        }
        _ => false,
    }
}

pub open spec fn spec_shiftable_at(a: ir::ArithAst) -> bool
    decreases a,
{
    match a {
        ir::ArithAst::Bin { op, lhs, rhs } => {
            ((op@ == "/"@ || op@ == "%"@) && spec_pow2(*rhs) && spec_nonneg(*lhs))
                || spec_shiftable_at(*lhs)
                || spec_shiftable_at(*rhs)
        }
        ir::ArithAst::Un { arg, .. } => spec_shiftable_at(*arg),
        ir::ArithAst::Cond { test, then, else_ } => {
            spec_shiftable_at(*test)
                || spec_shiftable_at(*then)
                || spec_shiftable_at(*else_)
        }
        _ => false,
    }
}

pub open spec fn spec_contains_shiftable(e: ir::IrExpr) -> bool
    decreases e,
{
    match e {
        ir::IrExpr::Arith(a, _) => spec_shiftable_at(*a),
        ir::IrExpr::BinOp { lhs, rhs, .. } => {
            spec_contains_shiftable(*lhs) || spec_contains_shiftable(*rhs)
        }
        _ => false,
    }
}

} // verus!

#[path = "../../src/transforms/div_mod_pow2.rs"]
mod real;

fn main() {}
