// REAL-CODE PROOF of `src/shir_passes/lane_private.rs` — the shipped pass
// file is compiled into this proof crate with `#[path = ...]` and its real
// `strip_cast`, `pure_chain_arith` and `is_plain_scalar` bodies carry
// `#[cfg_attr(verus_only, verus_spec(...))]` contracts.
//
// PROVED (for every ArithAst input):
//   * `strip_cast(a)` returns exactly `spec_strip_cast(*a)` — every outer
//     `Cast { .. }` marker is peeled recursively and a non-Cast node is
//     returned unchanged. This is the marker-peeling the model's
//     `classify_seq_chain` relies on for cast-wrapped accumulator tails.
//   * `pure_chain_arith(a)` matches `spec_pure_chain_arith(*a)`: Index,
//     Assign and IncDec anywhere in the tree are impure; Bin/Un/Cond/Cast
//     recurse; literals, variables, idents and Sizeof are pure. The child
//     clauses of Bin/Un/Cond/Cast are therefore load-bearing.
//   * `is_plain_scalar(name)` matches `spec_is_plain_scalar(name@)`:
//     an ASCII identifier (`[A-Za-z_][A-Za-z0-9_]*`). Empty names,
//     `$?`/`$@`/positionals and non-identifier spellings are refused
//     (the std iterator body is trusted via `external_body`).
//   * Fidelity pins cover the model's plain-name law and the purity/cast
//     shapes the model uses (Num/Var pure, Cast peeling, plain identifiers).
//
// SOURCE EDITS (semantics-preserving):
//   * `is_plain_scalar` keeps its original `chars()` body and gains a
//     trusted contract (`external_body`); the accepted language is identical.
//   * `strip_cast` / `pure_chain_arith` keep their bodies and gain specs.
//
// TRUSTED BOUNDARY (not proved here):
//   * the stub `ir` types below stand for the real IR nodes;
//   * the full `classify_seq_chain` walk and its BTreeSet bookkeeping are
//     outside this slice: the standalone model's `classify_sound` and
//     `acc_is_never_chain_written` laws live in `proofs/verus/lane_private.rs`;
//   * vstd String/str/Vec/char specs.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/lane_private_real.rs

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StrStyle { DoubleQuoted }

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IrType { Int64 }

#[derive(Debug, PartialEq, Eq)]
pub enum ArithAst {
    Num(i64),
    Var(String),
    Ident(String),
    Index { var: String, key: Box<ArithAst> },
    Bin { op: String, lhs: Box<ArithAst>, rhs: Box<ArithAst> },
    Un { op: String, arg: Box<ArithAst> },
    Cond { test: Box<ArithAst>, then: Box<ArithAst>, else_: Box<ArithAst> },
    Assign { var: String, rhs: Box<ArithAst> },
    IncDec { var: String },
    Sizeof(Box<ArithAst>),
    Cast { ty: IrType, arg: Box<ArithAst> },
}

impl Clone for ArithAst {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

#[derive(Debug, PartialEq, Eq)]
pub enum IrExpr {
    Int(i64),
    Str(String, StrStyle),
    Arith(Box<ArithAst>, Option<String>),
    Call { func: String, args: Vec<IrExpr> },
    Array(Vec<IrExpr>),
}

impl Clone for IrExpr {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssignTarget {
    pub var: String,
    pub indices: Vec<IrExpr>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum IrStmt {
    Assign { targets: Vec<AssignTarget>, expr: IrExpr, asm: Option<String> },
    While { cond: IrExpr, body: Vec<IrStmt> },
    If {
        cond: IrExpr,
        then: Vec<IrStmt>,
        elsifs: Vec<(IrExpr, Vec<IrStmt>)>,
        else_: Vec<IrStmt>,
    },
    Output { value: IrExpr, newline: bool, target: Option<String> },
}

impl Clone for IrStmt {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

} // verus!
}

verus! {

pub open spec fn spec_ident_start(c: char) -> bool {
    ('a' <= c && c <= 'z') || ('A' <= c && c <= 'Z') || c == '_'
}

pub open spec fn spec_ident_continue(c: char) -> bool {
    ('a' <= c && c <= 'z') || ('A' <= c && c <= 'Z')
        || ('0' <= c && c <= '9') || c == '_'
}

// The source's `is_plain_scalar`: ASCII identifier `[A-Za-z_][A-Za-z0-9_]*`.
pub open spec fn spec_is_plain_scalar(s: Seq<char>) -> bool {
    s.len() > 0 && spec_ident_start(s[0])
        && forall|j: int| 1 <= j < s.len() ==> spec_ident_continue(s[j])
}

// Peel every outer `Cast { .. }` marker from an arithmetic tree.
pub open spec fn spec_strip_cast(a: ir::ArithAst) -> ir::ArithAst
    decreases a,
{
    match a {
        ir::ArithAst::Cast { arg, .. } => spec_strip_cast(*arg),
        other => other,
    }
}

// Chain-arith purity: Index/Assign/IncDec anywhere veto; Bin/Un/Cond/Cast
// recurse; leaves and Sizeof are deterministic and pure.
pub open spec fn spec_pure_chain_arith(a: ir::ArithAst) -> bool
    decreases a,
{
    match a {
        ir::ArithAst::Index { .. } => false,
        ir::ArithAst::Assign { .. } => false,
        ir::ArithAst::IncDec { .. } => false,
        ir::ArithAst::Bin { lhs, rhs, .. } => {
            spec_pure_chain_arith(*lhs) && spec_pure_chain_arith(*rhs)
        }
        ir::ArithAst::Un { arg, .. } => spec_pure_chain_arith(*arg),
        ir::ArithAst::Cond { test, then, else_, .. } => {
            spec_pure_chain_arith(*test) && spec_pure_chain_arith(*then)
                && spec_pure_chain_arith(*else_)
        }
        ir::ArithAst::Cast { arg, .. } => spec_pure_chain_arith(*arg),
        _ => true,
    }
}

// ---- fidelity pins ---------------------------------------------------------

proof fn pin_plain_name_language() {
    assert(spec_is_plain_scalar(seq!['v']));
    assert(spec_is_plain_scalar(seq!['t', 'o', 't', 'a', 'l']));
    assert(spec_is_plain_scalar(seq!['_', 'a', '1']));
    assert(!spec_is_plain_scalar(seq![]));
    assert(!spec_is_plain_scalar(seq!['$', '?']));
    assert(!spec_is_plain_scalar(seq!['1', 'x']));
    assert(!spec_is_plain_scalar(seq!['a', '-', 'b']));
}

proof fn pin_ident_predicates() {
    assert(spec_ident_start('a'));
    assert(spec_ident_start('Z'));
    assert(spec_ident_start('_'));
    assert(!spec_ident_start('0'));
    assert(!spec_ident_start('$'));
    assert(spec_ident_continue('0'));
    assert(spec_ident_continue('_'));
    assert(!spec_ident_continue('-'));
}

proof fn pin_strip_cast_non_cast() {
    assert(spec_strip_cast(ir::ArithAst::Num(3))
        == ir::ArithAst::Num(3));
}

proof fn pin_pure_leaves(v: String, w: String) {
    assert(spec_pure_chain_arith(ir::ArithAst::Num(1)));
    assert(spec_pure_chain_arith(ir::ArithAst::Var(v)));
    assert(spec_pure_chain_arith(ir::ArithAst::Ident(w)));
}

proof fn pin_impure_nodes_veto(a: String, b: String) {
    // An Index node is impure; its child shape does not matter.
    assert(!spec_pure_chain_arith(ir::ArithAst::Index {
        var: a,
        key: Box::new(ir::ArithAst::Num(0)),
    }));
    assert(!spec_pure_chain_arith(ir::ArithAst::Assign {
        var: b,
        rhs: Box::new(ir::ArithAst::Num(1)),
    }));
}

proof fn pin_incdec_vetoes(a: String) {
    assert(!spec_pure_chain_arith(ir::ArithAst::IncDec { var: a }));
}

proof fn pin_cast_purity_follows_operand(a: String) {
    reveal_with_fuel(spec_pure_chain_arith, 2);
    assert(spec_pure_chain_arith(ir::ArithAst::Cast {
        ty: ir::IrType::Int64,
        arg: Box::new(ir::ArithAst::Num(7)),
    }));
    assert(!spec_pure_chain_arith(ir::ArithAst::Cast {
        ty: ir::IrType::Int64,
        arg: Box::new(ir::ArithAst::Index {
            var: a,
            key: Box::new(ir::ArithAst::Num(0)),
        }),
    }));
}

proof fn pin_strip_cast_peels_marker(v: String) {
    reveal_with_fuel(spec_strip_cast, 2);
    let peeled = spec_strip_cast(ir::ArithAst::Cast {
        ty: ir::IrType::Int64,
        arg: Box::new(ir::ArithAst::Var(v)),
    });
    match peeled {
        ir::ArithAst::Var(_) => {},
        _ => assert(false),
    }
}

} // verus!

#[path = "../../src/shir_passes/lane_private.rs"]
mod real;

fn main() {}
