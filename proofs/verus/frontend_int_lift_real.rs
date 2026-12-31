// REAL-CODE PROOF of `src/shir_passes/frontend_int_lift.rs` — the shipped
// pass file is compiled into this proof crate with `#[path = ...]` and its
// real `arith_is_int` and `arith_eval` bodies carry
// `#[cfg_attr(verus_only, verus_spec(...))]` contracts.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs, `vstd` import and trusted wrappers in the shipped file are erased
//     under the normal build.
//   * The `ir` module below is a STUB of `src/ir.rs` carrying only the node
//     surface this pass touches. `frontend_types` stubs the two A2 helpers
//     (`int_names`, `int_literal`) called by `run`.
//   * `count_writes` and `Transform::run` are not verified here (std HashMap
//     census and the statement rewrite loop). The proof covers the pure
//     arithmetic decision core the model `proofs/verus/frontend_int_lift.rs`
//     states the laws about.
//
// PROVED (for every ArithAst and int-name set):
//   * `arith_is_int(ast, ints)` is true exactly when every leaf is a `Num`
//     literal or a `Var`/`Ident` name in `ints`, and every `Bin` operator is
//     one of `+`, `-`, `*` (spec `spec_arith_is_int`).
//   * `arith_eval(ast)` returns `Some(v)` exactly when `spec_arith_eval(ast)`
//     is `Some(v)`, and `None` exactly when that spec is `None`; the spec is
//     the exact unbounded mathematical value under `+ - *`, with `None` on
//     i64 overflow or any non-literal/non-`+ - *` node.
//   * Fidelity pins mirror the pass's core cases: literal and integer
//     addition fold, overflow refuses, division and variable leaves refuse.
//
// SOURCE EDITS (semantics-preserving):
//   * `HashSet::contains` goes through `set_contains`, and the operator test
//     goes through `is_add_sub_mul`; both are `external_body` under Verus with
//     contracts (`spec_set_contains`, `spec_is_add_sub_mul`). Normal builds
//     call the same `contains`/`matches!` tests.
//   * `arith_eval` chains `?` into explicit match arms and if/else on the
//     same operator strings, with the same evaluated operands and results.
//
// TRUSTED BOUNDARY (not proved here):
//   * `spec_set_contains` (std HashSet membership is uninterpreted) and
//     `spec_is_add_sub_mul` (std string comparison is not modelled) are
//     assumed via the two `external_body` wrappers;
//   * the stub `ir`/`frontend_types` types stand for the real IR and A2
//     helpers;
//   * `count_writes` and the `Transform::run` rewrite loop are outside this
//     proof slice; the standalone model's value-preservation and scope laws
//     stay in `proofs/verus/frontend_int_lift.rs`;
//   * the vstd specs for String/Vec/i64 checked arithmetic primitives.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/frontend_int_lift_real.rs

#![feature(proc_macro_hygiene)]
#![allow(unused, dead_code)]
#[cfg(verus_only)]
use vstd::prelude::*;
use std::collections::HashSet;

pub mod ir {
#[cfg(verus_only)]
use vstd::prelude::*;
verus! {

pub enum StrStyle {
    SingleQuoted,
    DoubleQuoted,
}

pub struct AssignTarget {
    pub var: String,
    pub indices: Vec<IrExpr>,
}

pub struct DeclareVar {
    pub name: String,
}

pub struct IrSub {
    pub body: Vec<IrStmt>,
}

pub struct TryExcept {
    pub body: Vec<IrStmt>,
}

pub struct CaseClause {
    pub body: Vec<IrStmt>,
}

pub enum ArithAst {
    Num(i64),
    Var(String),
    Ident(String),
    Bin {
        op: String,
        lhs: Box<ArithAst>,
        rhs: Box<ArithAst>,
    },
}

pub enum IrExpr {
    Str(String, StrStyle),
    Int(i64),
    Arith(Box<ArithAst>, Option<String>),
}

pub enum IrStmt {
    Assign {
        targets: Vec<AssignTarget>,
        expr: IrExpr,
    },
    Declare {
        vars: Vec<DeclareVar>,
        init: Option<IrExpr>,
    },
    DeclareArray {
        var: String,
    },
    If {
        then: Vec<IrStmt>,
        elsifs: Vec<(IrExpr, Vec<IrStmt>)>,
        else_: Vec<IrStmt>,
    },
    While {
        body: Vec<IrStmt>,
    },
    DoWhile {
        body: Vec<IrStmt>,
    },
    For {
        body: Vec<IrStmt>,
    },
    ForInit {
        body: Vec<IrStmt>,
    },
    Block(Vec<IrStmt>),
    Subshell(Vec<IrStmt>),
    Background(Vec<IrStmt>),
    Function {
        body: Vec<IrStmt>,
    },
    Try {
        body: Vec<IrStmt>,
        excepts: Vec<TryExcept>,
        else_body: Vec<IrStmt>,
        finally_body: Vec<IrStmt>,
    },
    Case {
        clauses: Vec<CaseClause>,
    },
}

pub struct IrProgram {
    pub stmts: Vec<IrStmt>,
    pub subs: Vec<IrSub>,
}

} // verus!
}

pub mod frontend_types {
    use crate::ir::IrProgram;
    use std::collections::HashSet;

    pub fn int_names(_prog: &IrProgram) -> HashSet<String> {
        HashSet::new()
    }

    pub fn int_literal(_text: &str) -> Option<i64> {
        None
    }
}

pub trait Transform {
    fn name(&self) -> &'static str;
    fn run(&self, prog: &mut crate::ir::IrProgram, ctx: &PassContext);
}

pub struct PassContext;

verus! {

pub uninterp spec fn spec_set_contains(set: &HashSet<String>, name: Seq<char>) -> bool;

pub open spec fn spec_is_add_sub_mul(op: Seq<char>) -> bool {
    op == "+"@ || op == "-"@ || op == "*"@
}

pub open spec fn spec_arith_is_int(a: ir::ArithAst, ints: &HashSet<String>) -> bool
    decreases a,
{
    match a {
        ir::ArithAst::Num(_) => true,
        ir::ArithAst::Var(n) | ir::ArithAst::Ident(n) => spec_set_contains(ints, n@),
        ir::ArithAst::Bin { op, lhs, rhs } => {
            spec_is_add_sub_mul(op@)
                && spec_arith_is_int(*lhs, ints)
                && spec_arith_is_int(*rhs, ints)
        }
    }
}

pub open spec fn in_i64(v: int) -> bool {
    -9223372036854775808 <= v <= 9223372036854775807
}

pub open spec fn spec_arith_eval(a: ir::ArithAst) -> Option<int>
    decreases a,
{
    match a {
        ir::ArithAst::Num(n) => Some(n as int),
        ir::ArithAst::Bin { op, lhs, rhs } => match (
            spec_arith_eval(*lhs),
            spec_arith_eval(*rhs),
        ) {
            (Some(x), Some(y)) => {
                if op@ == "+"@ {
                    if in_i64(x + y) {
                        Some(x + y)
                    } else {
                        None
                    }
                } else if op@ == "-"@ {
                    if in_i64(x - y) {
                        Some(x - y)
                    } else {
                        None
                    }
                } else if op@ == "*"@ {
                    if in_i64(x * y) {
                        Some(x * y)
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
            _ => None,
        },
        _ => None,
    }
}

// ---- fidelity pins: the pass's core arithmetic decisions ------------------

proof fn pin_num_is_int(ints: &HashSet<String>)
    ensures spec_arith_is_int(ir::ArithAst::Num(42), ints),
{
}

proof fn pin_var_membership(ints: &HashSet<String>, n: String)
    requires spec_set_contains(ints, n@),
    ensures spec_arith_is_int(ir::ArithAst::Var(n), ints),
{
}

proof fn pin_eval_num()
    ensures spec_arith_eval(ir::ArithAst::Num(42)) == Some(42),
{
}

proof fn pin_eval_add(op: String)
    requires op@ == "+"@,
    ensures spec_arith_eval(
            ir::ArithAst::Bin {
                op,
                lhs: Box::new(ir::ArithAst::Num(1)),
                rhs: Box::new(ir::ArithAst::Num(2)),
            },
        ) == Some(3),
{
    reveal_with_fuel(spec_arith_eval, 4);
}

proof fn pin_eval_overflow_refuses(op: String)
    requires op@ == "+"@,
    ensures spec_arith_eval(
            ir::ArithAst::Bin {
                op,
                lhs: Box::new(ir::ArithAst::Num(9223372036854775807)),
                rhs: Box::new(ir::ArithAst::Num(1)),
            },
        ) is None,
{
    reveal_with_fuel(spec_arith_eval, 4);
}

proof fn pin_division_not_arith_int(ints: &HashSet<String>, op: String)
    requires op@ == "/"@,
    ensures !spec_arith_is_int(
            ir::ArithAst::Bin {
                op,
                lhs: Box::new(ir::ArithAst::Num(6)),
                rhs: Box::new(ir::ArithAst::Num(2)),
            },
            ints,
        )
        && spec_arith_eval(
            ir::ArithAst::Bin {
                op,
                lhs: Box::new(ir::ArithAst::Num(6)),
                rhs: Box::new(ir::ArithAst::Num(2)),
            },
        ) is None,
{
    reveal_with_fuel(spec_arith_eval, 4);
}

proof fn pin_var_eval_refuses(n: String)
    ensures spec_arith_eval(ir::ArithAst::Var(n)) is None,
{
}

} // verus!

#[path = "../../src/shir_passes/frontend_int_lift.rs"]
mod real;

fn main() {}
