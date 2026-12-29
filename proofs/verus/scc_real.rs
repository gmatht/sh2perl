// REAL-CODE PROOF of `src/shir_passes/scc.rs` — the shipped pass file is
// compiled into this proof crate with `#[path = ...]` and its real
// `call_target`, `scc_root` and `lower_lowlink` bodies carry
// `#[cfg_attr(verus_only, verus_spec(...))]` contracts.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs, proof! blocks and vstd imports in the shipped file are erased
//     under the normal build.
//   * The `ir` module below is a STUB of `src/ir.rs` carrying only the node
//     surface this pass file touches.
//   * The std-collection graph and Tarjan machinery (`build_call_graph*`,
//     `collect_*`, `tarjan_sccs`, `scc_index`, `scc_of`) is not verified
//     here: Verus does not model `BTreeMap`/`BTreeSet`/`HashMap`/`HashSet`.
//     The proof covers the pure decisions the graph walk and Tarjan loop
//     feed: the `exec`/`fnCall` call-target extraction, the SCC-root test,
//     and the lowlink update.
//
// PROVED (for every func/args and every usize pair):
//   * `call_target(func, args)` returns `Some(f)` iff `func` is `"exec"` or
//     `"fnCall"` and `args[0]` is `Str(f, _)` (spec `spec_call_target`).
//   * `scc_root(lowlink, index)` is true iff `lowlink == index`.
//   * `lower_lowlink(cur, other)` returns the minimum of the two and is
//     never greater than `cur`.
//
// SOURCE EDITS (semantics-preserving):
//   * the `exec`/`fnCall` first-argument test in `collect_expr` is extracted
//     into `call_target`; the caller inserts the same name string.
//   * the Tarjan pop condition is extracted into `scc_root`; the two
//     lowlink updates use `lower_lowlink` (`cur.min(other)`).
//
// TRUSTED BOUNDARY (not proved here):
//   * `tarjan_sccs`, `scc_index`, `scc_of`, `build_call_graph*` and the
//     `collect_*` walkers use std collections and are outside this proof
//     slice; the standalone model's laws in `proofs/verus/scc.rs`
//     (`condensation_acyclic` and the partition/strong-connectivity pins)
//     state the SCC output contract;
//   * the vstd specs for String/slice primitives;
//   * the stub `ir` types stand for the real `IrExpr`/`IrStmt`.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/scc_real.rs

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

pub enum StrStyle { DoubleQuoted, SingleQuoted, Raw }

pub enum InterpPart {
    Lit(String),
    Expr(Box<IrExpr>),
}

pub struct IrCaseClause {
    pub body: Vec<IrStmt>,
}

pub enum IrExpr {
    Str(String, StrStyle),
    Int(i64),
    Var(String),
    Index { var: String, key: Box<IrExpr> },
    BinOp { lhs: Box<IrExpr>, rhs: Box<IrExpr> },
    Call { func: String, args: Vec<IrExpr> },
    Capture { expr: Box<IrExpr>, native: bool },
    Arrow(Vec<IrStmt>),
    Interpolate(Vec<InterpPart>),
    Array(Vec<IrExpr>),
    Other,
}

pub enum IrStmt {
    If { cond: IrExpr, then: Vec<IrStmt>, elsifs: Vec<(IrExpr, Vec<IrStmt>)>, else_: Vec<IrStmt> },
    For { iter: IrExpr, body: Vec<IrStmt> },
    While { cond: IrExpr, body: Vec<IrStmt> },
    ForInit { init: Vec<IrStmt>, cond: IrExpr, step: Vec<IrStmt>, body: Vec<IrStmt> },
    Block(Vec<IrStmt>),
    Subshell(Vec<IrStmt>),
    Background(Vec<IrStmt>),
    Redirect { inner: Vec<IrStmt> },
    Function { name: String, body: Vec<IrStmt> },
    Return(Option<IrExpr>),
    Exit(Option<IrExpr>),
    Assign { expr: IrExpr },
    Declare { init: Option<IrExpr> },
    DeclareArray { elements: Vec<IrExpr> },
    Output { value: IrExpr },
    Expr(IrExpr),
    Case { discriminant: IrExpr, clauses: Vec<IrCaseClause> },
    Other,
}

impl Clone for IrStmt {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

pub struct IrProgram {
    pub stmts: Vec<IrStmt>,
}

} // verus!
}

verus! {

// ---- call-target extraction ------------------------------------------------

pub open spec fn spec_call_target(func: Seq<char>, args: Seq<ir::IrExpr>) -> Option<Seq<char>> {
    if func == "exec"@ || func == "fnCall"@ {
        if args.len() > 0 {
            match args[0] {
                ir::IrExpr::Str(fname, _) => Some(fname@),
                _ => None,
            }
        } else {
            None
        }
    } else {
        None
    }
}

// ---- Tarjan decisions ------------------------------------------------------

pub open spec fn spec_scc_root(lowlink: int, index: int) -> bool {
    lowlink == index
}

pub open spec fn spec_lower_lowlink(cur: int, other: int) -> int {
    if cur <= other { cur } else { other }
}

// ---- fidelity pins (mirror the source's call-graph shapes) ----------------

proof fn pin_capture_edge(fname: String) {
    let args: Seq<ir::IrExpr> = Seq::empty().push(ir::IrExpr::Str(fname, ir::StrStyle::DoubleQuoted));
    assert(spec_call_target("exec"@, args) == Some(fname@));
    assert(spec_call_target("fnCall"@, args) == Some(fname@));
}

proof fn pin_non_target_calls(fname: String, name: String) {
    let args: Seq<ir::IrExpr> = Seq::empty().push(ir::IrExpr::Str(fname, ir::StrStyle::DoubleQuoted));
    assert(spec_call_target("echo"@, args).is_none());
    assert(spec_call_target("exec"@, Seq::empty()).is_none());
    let var_args: Seq<ir::IrExpr> = Seq::empty().push(ir::IrExpr::Var(name));
    assert(spec_call_target("exec"@, var_args).is_none());
}

proof fn pin_scc_root() {
    assert(spec_scc_root(3, 3));
    assert(!spec_scc_root(2, 3));
}

proof fn pin_lower_lowlink() {
    assert(spec_lower_lowlink(5, 2) == 2);
    assert(spec_lower_lowlink(2, 5) == 2);
    assert(spec_lower_lowlink(4, 4) == 4);
    assert(spec_lower_lowlink(9, 1) <= 9);
}

} // verus!

#[path = "../../src/shir_passes/scc.rs"]
mod real;

fn main() {}
