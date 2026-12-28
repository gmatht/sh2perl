// REAL-CODE PROOF of `src/transforms/test_simplification.rs` — the shipped
// transform file is compiled into this proof crate with `#[path = ...]` and
// its real `self_compare`, `expr_pass_pure` and `expr_pass` (and the string
// helpers) carry `#[cfg_attr(verus_only, verus_spec(...))]` contracts.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs, `proof!` blocks and `vstd` imports in the shipped file are
//     erased under the normal build.
//   * The `ir` module below is a STUB of `src/ir.rs` carrying only the node
//     surface this transform touches.
//
// PROVED (for every string and expression):
//   * `has_char(w, ch)` is true iff `ch` occurs in `w`.
//   * `self_compare(s)` returns Some(true) exactly for a 3-word
//     self-comparison with an always-true operator (`-eq -le -ge = ==`),
//     Some(false) for an always-false operator (`-ne -lt -gt !=`), and None
//     for a different operand, a malformed word count, a parenthesized
//     operand, or an unknown operator.
//   * `expr_pass_pure(e)` rewrites a `test(Str(s))` call to `Bool(b)` only
//     when `self_compare(s)` returns `Some(b)`, and otherwise returns the
//     expression unchanged; it recurses through And/Or.
//   * `expr_pass(e)` writes the pure result back exactly when it changed.
//
// SOURCE EDITS (semantics-preserving):
//   * `self_compare` uses `split_ws` and `has_char` helpers and if-chains
//     for the operator table (Verus cannot pattern-match `&str`).
//   * `expr_pass` is split into the pure `expr_pass_pure` and a thin
//     mutable wrapper; the walker still rewrites the same `test` calls.
//
// TRUSTED BOUNDARY (not proved here):
//   * `split_ws` is marked `external_body` in the shipped file: Verus does
//     not model `str::split_whitespace`, so its contract (`spec_split_ws`,
//     an uninterpreted spec) is assumed; the normal build keeps the loop;
//   * `Clone` for the stub `IrExpr` / `BinOpKind` / `StrStyle` is
//     `external_body` with the equality contract, because the real derived
//     Clone is a trusted stub boundary;
//   * the vstd specs for String/Vec/char primitives;
//   * the stub `ir` types stand for the real `IrExpr`/`IrStmt`;
//   * full `stmt_pass` / `transform` traversal is not verified here.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/test_simplification_real.rs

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

pub enum StrStyle { DoubleQuoted }

impl Clone for StrStyle {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

pub enum BinOpKind { And, Or }

impl Clone for BinOpKind {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

pub enum IrExpr {
    Str(String, StrStyle),
    Bool(bool),
    Call { func: String, args: Vec<IrExpr> },
    BinOp { lhs: Box<IrExpr>, op: BinOpKind, rhs: Box<IrExpr> },
}

impl Clone for IrExpr {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

pub enum IrStmt {
    If { cond: IrExpr, then: Vec<IrStmt>, elsifs: Vec<(IrExpr, Vec<IrStmt>)>, else_: Vec<IrStmt> },
    While { cond: IrExpr, body: Vec<IrStmt> },
    For { iter: IrExpr, body: Vec<IrStmt>, var: String },
    Other,
}

} // verus!
}

verus! {

pub uninterp spec fn spec_split_ws(s: Seq<char>) -> Seq<Seq<char>>;

pub open spec fn spec_has_char(s: Seq<char>, ch: char) -> bool {
    exists|i: int| 0 <= i < s.len() && s[i] == ch
}

pub open spec fn spec_self_compare(s: Seq<char>) -> Option<bool> {
    let ws = spec_split_ws(s);
    if ws.len() == 3 {
        let a = ws[0];
        let op = ws[1];
        let b = ws[2];
        if a != b || spec_has_char(a, '(') || spec_has_char(a, ')') {
            None
        } else if op == "-eq"@ || op == "-le"@ || op == "-ge"@ || op == "="@ || op == "=="@ {
            Some(true)
        } else if op == "-ne"@ || op == "-lt"@ || op == "-gt"@ || op == "!="@ {
            Some(false)
        } else {
            None
        }
    } else {
        None
    }
}

pub open spec fn spec_first_str(args: Seq<ir::IrExpr>) -> Option<Seq<char>> {
    if args.len() > 0 {
        match args[0] {
            ir::IrExpr::Str(s, _) => Some(s@),
            _ => None,
        }
    } else {
        None
    }
}

pub open spec fn spec_expr_pass(e: ir::IrExpr) -> (ir::IrExpr, bool)
    decreases e,
{
    match e {
        ir::IrExpr::BinOp { lhs, op, rhs } => match op {
            ir::BinOpKind::And => {
                let (l, cl) = spec_expr_pass(*lhs);
                let (r, cr) = spec_expr_pass(*rhs);
                if cl || cr {
                    (ir::IrExpr::BinOp { lhs: Box::new(l), op, rhs: Box::new(r) }, true)
                } else {
                    (e, false)
                }
            }
            ir::BinOpKind::Or => {
                let (l, cl) = spec_expr_pass(*lhs);
                let (r, cr) = spec_expr_pass(*rhs);
                if cl || cr {
                    (ir::IrExpr::BinOp { lhs: Box::new(l), op, rhs: Box::new(r) }, true)
                } else {
                    (e, false)
                }
            }
        },
        ir::IrExpr::Call { func, args } => {
            if func@ == "test"@ {
                match spec_first_str(args@) {
                    Some(s) => match spec_self_compare(s) {
                        Some(b) => (ir::IrExpr::Bool(b), true),
                        None => (e, false),
                    },
                    None => (e, false),
                }
            } else {
                (e, false)
            }
        }
        _ => (e, false),
    }
}

} // verus!

#[path = "../../src/transforms/test_simplification.rs"]
mod real;

fn main() {}
