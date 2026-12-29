// REAL-CODE PROOF of `src/transforms/escape_classes.rs` — the shipped pass
// file is compiled into this proof crate with `#[path = ...]` and its real
// `class_of`, `multi_scope_of`, `target_has_dynamic_key`, `literal_key` and
// `literal_key_arith` bodies carry `#[cfg_attr(verus_only, verus_spec(...))]`
// contracts.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs, `proof!` blocks and `vstd` imports in the shipped file are
//     erased under the normal build.
//   * The `ir` module below is a STUB of `src/ir.rs` carrying only the node
//     surface this transform file touches. It abstracts the real IR types.
//   * The HashMap/HashSet census walkers (`census`, `census_stmt`,
//     `census_expr`, `arith_census`, `touch`) and the thread-local verdict
//     cache (`transform`, `clear_verdicts`, `verdict`) are not verified
//     here. The proof covers the pure decisions the census and pass 2 feed:
//     the literal-key / dynamic-index classification, the multi-scope test,
//     and the EscapeClass verdict table.
//
// PROVED (for every IrExpr / ArithAst / index list):
//   * `literal_key(k)` is true iff `k` is `IrExpr::Int(_)`.
//   * `literal_key_arith(k)` is true iff `k` is `ArithAst::Num(_)`.
//   * `target_has_dynamic_key(indices)` is true iff some index expression in
//     `indices` is not an integer literal (spec `spec_indices_dynamic`).
//   * `multi_scope_of(size, has_none, has_some)` is true iff
//     `size == 1 && has_none && has_some` (spec `spec_multi_scope_extra`);
//     the other disjunct `len > 1` stays inline in `transform` and is kept
//     by the source guard.
//   * `class_of(multi_scope, is_array, marked)` returns the source's
//     verdict table exactly: multi-scope -> Store, array+marked ->
//     StoreArray, array unmarked -> NativeArray, scalar+marked -> Store,
//     else Local (spec `spec_class_of`).
//   * Fidelity pins mirror the pass's four unit shapes: plain scalar is
//     Local, literal-keyed array is NativeArray, dynamic-key array is
//     StoreArray, and a name in two scopes is Store.
//
// SOURCE EDITS (semantics-preserving):
//   * the pass-2 verdict if-chain is extracted into `class_of`; `transform`
//     calls it with the same `multi_scope`, `is_array`, and
//     `dynamic_key || whole_array` flags.
//   * the `None`-plus-some scope disjunct is extracted into `multi_scope_of`;
//     the caller passes the same set length / membership booleans after the
//     unchanged `scope_set.len() > 1 ||` test.
//   * the indexed-assignment target loop is replaced by
//     `target_has_dynamic_key(&t.indices)`; marking a set when any index is
//     non-literal is the same final `dynamic_key` set as inserting once per
//     non-literal index.
//   * `EscapeClass` keeps Debug/PartialEq/Eq only under `not(verus_only)` so
//     the proof crate derives just Clone/Copy, as `fs_predicate.rs` does.
//
// TRUSTED BOUNDARY (not proved here):
//   * the vstd specs for slice/String/Vec primitives;
//   * the stub `ir` types stand for the real `IrExpr`/`IrStmt`/`ArithAst`;
//   * the HashMap/HashSet census mutation and `touch` insertion (the proof
//     covers the pure key and verdict decisions, not the set machinery);
//   * the per-thread verdict cache (`thread_local!`, `clear_verdicts`,
//     `verdict`, `transform`'s store of the map) is outside this proof;
//   * semantic soundness of the class as a renderer contract is the
//     standalone model's law in `proofs/verus/escape_classes.rs`
//     (`local_sound`, `marked_not_local`), not re-proved here.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/escape_classes_real.rs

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
    Ident(String),
    Index { var: String, key: Box<ArithAst> },
    Bin { op: String, lhs: Box<ArithAst>, rhs: Box<ArithAst> },
    Un { op: String, arg: Box<ArithAst> },
    Cond { test: Box<ArithAst>, then: Box<ArithAst>, else_: Box<ArithAst> },
    Assign { var: String, rhs: Box<ArithAst> },
    Other,
}

pub enum InterpPart {
    Expr(Box<IrExpr>),
    Other,
}

pub enum IrExpr {
    Str(String),
    Int(i64),
    Var(String, Option<String>),
    Ident(String),
    Index { var: String, key: Box<IrExpr> },
    BinOp { lhs: Box<IrExpr>, rhs: Box<IrExpr> },
    Call { args: Vec<IrExpr> },
    Arith(Box<ArithAst>, Option<String>),
    Capture { expr: Box<IrExpr> },
    Arrow(Vec<IrStmt>),
    Interpolate(Vec<InterpPart>),
    Array(Vec<IrExpr>),
    Other,
}

pub struct AssignTarget {
    pub var: String,
    pub indices: Vec<IrExpr>,
}

pub struct DeclareVar {
    pub name: String,
}

pub enum IrStmt {
    Function { name: String, body: Vec<IrStmt> },
    Assign { targets: Vec<AssignTarget>, expr: IrExpr },
    DeclareArray { var: String },
    Declare { vars: Vec<DeclareVar>, init: Option<IrExpr> },
    Output { value: IrExpr },
    If {
        cond: IrExpr,
        then: Vec<IrStmt>,
        elsifs: Vec<(IrExpr, Vec<IrStmt>)>,
        else_: Vec<IrStmt>,
    },
    For { iter: IrExpr, body: Vec<IrStmt> },
    While { cond: IrExpr, body: Vec<IrStmt> },
    Subshell(Vec<IrStmt>),
    Background(Vec<IrStmt>),
    Block(Vec<IrStmt>),
    Redirect { inner: Vec<IrStmt> },
    Expr(IrExpr),
    Other,
}

} // verus!
}

verus! {

#[verifier::external_type_specification]
pub struct ExEscapeClass(pub real::EscapeClass);

// ---- the literal-key census decision --------------------------------------

pub open spec fn spec_literal_key(e: ir::IrExpr) -> bool {
    match e {
        ir::IrExpr::Int(_) => true,
        _ => false,
    }
}

pub open spec fn spec_literal_key_arith(a: ir::ArithAst) -> bool {
    match a {
        ir::ArithAst::Num(_) => true,
        _ => false,
    }
}

pub open spec fn spec_indices_dynamic(xs: Seq<ir::IrExpr>) -> bool {
    exists|i: int| 0 <= i < xs.len() && !spec_literal_key(xs[i])
}

// ---- the scope-set and verdict tables -------------------------------------

pub open spec fn spec_multi_scope_extra(size: int, has_none: bool, has_some: bool) -> bool {
    size == 1 && has_none && has_some
}

pub open spec fn spec_class(c: real::EscapeClass) -> nat {
    match c {
        real::EscapeClass::Local => 0,
        real::EscapeClass::Store => 1,
        real::EscapeClass::NativeArray => 2,
        real::EscapeClass::StoreArray => 3,
    }
}

pub open spec fn spec_class_of(multi_scope: bool, is_array: bool, marked: bool) -> nat {
    if multi_scope {
        1
    } else if is_array {
        if marked {
            3
        } else {
            2
        }
    } else if marked {
        1
    } else {
        0
    }
}

// ---- fidelity pins (mirror the real pass's unit shapes) -------------------

proof fn pin_literal_keys(v: String, w: String) {
    assert(spec_literal_key(ir::IrExpr::Int(7)));
    assert(!spec_literal_key(ir::IrExpr::Str(v)));
    assert(spec_literal_key_arith(ir::ArithAst::Num(4)));
    assert(!spec_literal_key_arith(ir::ArithAst::Var(w)));
}

proof fn pin_indices_dynamic(s: String) {
    let empty: Seq<ir::IrExpr> = Seq::empty();
    let one_lit: Seq<ir::IrExpr> = empty.push(ir::IrExpr::Int(1));
    let one_var: Seq<ir::IrExpr> = empty.push(ir::IrExpr::Var(s, None));
    assert(!spec_indices_dynamic(empty));
    assert(!spec_indices_dynamic(one_lit));
    assert(!spec_literal_key(one_var[0]));
    assert(spec_indices_dynamic(one_var)) by {
        assert(!spec_literal_key(one_var[0]));
    };
}

proof fn pin_multi_scope_extra() {
    assert(!spec_multi_scope_extra(1, true, false));
    assert(!spec_multi_scope_extra(1, false, true));
    assert(!spec_multi_scope_extra(1, false, false));
    assert(spec_multi_scope_extra(1, true, true));
    assert(!spec_multi_scope_extra(2, false, true));
}

proof fn pin_plain_scalar_local() {
    assert(spec_class_of(false, false, false) == 0);
}

proof fn pin_native_array() {
    assert(spec_class_of(false, true, false) == 2);
}

proof fn pin_dynamic_key_store_array() {
    assert(spec_class_of(false, true, true) == 3);
}

proof fn pin_two_scopes_store() {
    assert(spec_class_of(true, false, false) == 1);
}

proof fn pin_marked_scalar_store() {
    assert(spec_class_of(false, false, true) == 1);
}

} // verus!

#[path = "../../src/transforms/escape_classes.rs"]
mod real;

fn main() {}
