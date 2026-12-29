// REAL-CODE PROOF of `src/transforms/function_purity.rs` — the shipped pass
// file is compiled into this proof crate with `#[path = ...]` and its real
// `purity_meet`, `purity_or_pure`, `purity_or_impure` and `output_purity`
// bodies carry `#[cfg_attr(verus_only, verus_spec(...))]` contracts.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs, proof! blocks and vstd imports in the shipped file are erased
//     under the normal build.
//   * The `ir` module below is a STUB of `src/ir.rs` carrying only the node
//     surface this transform file touches. It abstracts the real IR types.
//   * The HashMap call-graph fixpoint (`classify`, `transform`, `purity`,
//     `clear_verdicts`, `VERDICTS`), and the recursive walkers `stmt_purity`
//     and `expr_purity`, are not verified here: Verus does not model
//     `std::collections::HashMap` or the thread-local verdict cache. The
//     proof covers the pure lattice decisions those walkers feed.
//
// PROVED (for every Purity value and every Option<Purity>):
//   * `purity_meet(a, b)` returns the meet of the three-point lattice
//     Impure(0) < Emulable(1) < Pure(2) (spec `spec_meet`).
//   * `purity_or_pure(opt)` returns `Pure` for `None` and the inner value
//     for `Some(p)` (spec `spec_or_pure`).
//   * `purity_or_impure(opt)` returns `Impure` for `None` and the inner
//     value for `Some(p)` (spec `spec_or_impure`). This is the unknown-callee
//     default.
//   * `output_purity(v)` returns `Impure` for an Impure value and `Emulable`
//     otherwise, never `Pure` (spec `spec_output_purity`).
//   * Fidelity pins mirror the pass's lattice shapes.
//
// SOURCE EDITS (semantics-preserving):
//   * the lattice meet `.min()` calls are extracted into `purity_meet`;
//   * iterator/optional `.min().unwrap_or(Pure)` and `unwrap_or(Pure)` are
//     extracted into `purity_or_pure`;
//   * the callee `.get(..).copied().unwrap_or(Impure)` is extracted into
//     `purity_or_impure`;
//   * the Output arm's Impure/Emulable test is extracted into
//     `output_purity`.
//
// TRUSTED BOUNDARY (not proved here):
//   * the vstd specs for String/slice/Vec/Option primitives;
//   * the stub `ir` types stand for the real `IrExpr`/`IrStmt`/`InterpPart`;
//   * the HashMap fixpoint iteration and the recursive statement/expression
//     purity walks (`classify`, `stmt_purity`, `expr_purity`) are outside
//     this proof slice; the standalone model's soundness law in
//     `proofs/verus/function_purity.rs` is the separate semantic contract.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/function_purity_real.rs

#![feature(proc_macro_hygiene)]
#![allow(unused, dead_code)]
#[cfg(verus_only)]
use vstd::prelude::*;

pub mod ir {
#[cfg(verus_only)]
use vstd::prelude::*;
verus! {

pub enum StrStyle {
    SingleQuoted,
    DoubleQuoted,
    Command,
    Heredoc,
    Raw,
}

pub enum InterpPart {
    Lit(String),
    Expr(Box<IrExpr>),
}

pub enum ArithAst {
    Other,
}

pub enum IrExpr {
    Int(i64),
    Str(String, StrStyle),
    Var(String, Option<String>),
    Bool(bool),
    Range { start: i64, end: i64 },
    BinOp { op: String, lhs: Box<IrExpr>, rhs: Box<IrExpr> },
    Call { func: String, args: Vec<IrExpr> },
    Arith(Box<ArithAst>, Option<String>),
    Interpolate(Vec<InterpPart>),
    Index { var: String, key: Box<IrExpr> },
    Ternary { cond: Box<IrExpr>, then: Box<IrExpr>, else_: Box<IrExpr> },
    Capture { expr: Box<IrExpr>, native: bool },
    Arrow(Vec<IrStmt>),
    MethodCall { obj: Box<IrExpr>, method: String, args: Vec<IrExpr> },
    Other,
}

pub enum IrStmt {
    Function { name: String, body: Vec<IrStmt>, named_blocks: Vec<(String, Vec<IrStmt>)> },
    Assign { targets: Vec<String>, expr: IrExpr, asm: Option<String> },
    Declare { init: Option<IrExpr> },
    DeclareArray { elements: Vec<IrExpr> },
    Expr(IrExpr),
    If {
        cond: IrExpr,
        then: Vec<IrStmt>,
        elsifs: Vec<(IrExpr, Vec<IrStmt>)>,
        else_: Vec<IrStmt>,
    },
    For { iter: IrExpr, body: Vec<IrStmt> },
    While { cond: IrExpr, body: Vec<IrStmt> },
    Output { value: IrExpr },
    Other,
}

impl Clone for IrStmt {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

} // verus!
}

verus! {

#[verifier::external_type_specification]
pub struct ExPurity(pub real::Purity);

// ---- the lattice and helper tables ----------------------------------------

pub open spec fn spec_purity(p: real::Purity) -> nat {
    match p {
        real::Purity::Impure => 0,
        real::Purity::Emulable => 1,
        real::Purity::Pure => 2,
    }
}

pub open spec fn spec_meet(a: nat, b: nat) -> nat {
    if a <= b {
        a
    } else {
        b
    }
}

pub open spec fn spec_or_pure(opt: Option<real::Purity>) -> nat {
    match opt {
        Some(p) => spec_purity(p),
        None => 2,
    }
}

pub open spec fn spec_or_impure(opt: Option<real::Purity>) -> nat {
    match opt {
        Some(p) => spec_purity(p),
        None => 0,
    }
}

pub open spec fn spec_output_purity(v: nat) -> nat {
    if v == 0 {
        0
    } else {
        1
    }
}

// ---- fidelity pins --------------------------------------------------------

proof fn pin_purity_values() {
    assert(spec_purity(real::Purity::Impure) == 0);
    assert(spec_purity(real::Purity::Emulable) == 1);
    assert(spec_purity(real::Purity::Pure) == 2);
}

proof fn pin_lattice_meet() {
    assert(spec_meet(0, 0) == 0);
    assert(spec_meet(0, 1) == 0);
    assert(spec_meet(0, 2) == 0);
    assert(spec_meet(1, 0) == 0);
    assert(spec_meet(1, 1) == 1);
    assert(spec_meet(1, 2) == 1);
    assert(spec_meet(2, 0) == 0);
    assert(spec_meet(2, 1) == 1);
    assert(spec_meet(2, 2) == 2);
}

proof fn pin_or_pure(opt: Option<real::Purity>) {
    assert(spec_or_pure(opt) == 2 || spec_or_pure(opt) != 2);
    assert(spec_or_pure(None) == 2);
    assert(spec_or_pure(Some(real::Purity::Impure)) == 0);
    assert(spec_or_pure(Some(real::Purity::Emulable)) == 1);
    assert(spec_or_pure(Some(real::Purity::Pure)) == 2);
}

proof fn pin_or_impure(opt: Option<real::Purity>) {
    assert(spec_or_impure(opt) <= 2);
    assert(spec_or_impure(None) == 0);
    assert(spec_or_impure(Some(real::Purity::Impure)) == 0);
    assert(spec_or_impure(Some(real::Purity::Emulable)) == 1);
    assert(spec_or_impure(Some(real::Purity::Pure)) == 2);
}

proof fn pin_output_never_pure() {
    assert(spec_output_purity(0) == 0);
    assert(spec_output_purity(1) == 1);
    assert(spec_output_purity(2) == 1);
    assert(spec_output_purity(0) != 2);
    assert(spec_output_purity(1) != 2);
    assert(spec_output_purity(2) != 2);
}

} // verus!

#[path = "../../src/transforms/function_purity.rs"]
mod real;

fn main() {}
