// REAL-CODE PROOF of `src/shir_passes/status_reads.rs` — the shipped pass
// file is compiled into this proof crate with `#[path = ...]` and its real
// `status_func`, `expr_definitely_stores_status`,
// `stmt_definitely_stores_status` and `expr_has_capture` bodies carry
// `#[cfg_attr(verus_only, verus_spec(...))]` contracts.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs, `proof!` blocks and `vstd` imports in the shipped file are
//     erased under the normal build.
//   * The `ir` module below is a STUB of `src/ir.rs` carrying only the node
//     surface this pass file touches. It abstracts the real IR types.
//   * The recursive walkers (`expr_reads_status`, `stmt_reads_status_in`,
//     `stmts_status_provably_zero`, `status_liveness`, ...) and the
//     `Vec`-based read/liveness scans are not verified here; the proof
//     covers the pure status-store decision table the liveness pass feeds.
//
// PROVED (for every func/string and every IR node):
//   * `status_func(func)` is true iff `func` is one of the five status
//     readers: `lastStatus`, `lastexit`, `lastExit`, `status`, `exitCode`
//     (spec `spec_status_func`).
//   * `expr_definitely_stores_status(e)` is true for every expression except
//     a `Call` whose func is one of the four non-storing shapes:
//     `grepMatches`, `pipeline`, `redirect`, `fnValue`
//     (spec `spec_expr_definitely_stores_status`); every `Arith` is true.
//   * `stmt_definitely_stores_status(s)` matches the source's decision table
//     exactly (spec `spec_stmt_definitely_stores_status`): an `Assign` stores
//     iff it has no asm label, one target, and a capture-free expr; a
//     `Declare` stores iff its init is absent or capture-free;
//     DeclareArray/Output/WriteFile/Exit/If/While/For/Case always store;
//     `Expr(e)` stores iff `expr_definitely_stores_status(e)`; all other
//     statement shapes do not.
//   * `expr_has_capture(e)` is an external body whose result is
//     `spec_expr_has_capture(e)` (uninterpreted: it searches the Debug text).
//   * Fidelity pins mirror the pass's basic shapes.
//
// SOURCE EDITS (semantics-preserving):
//   * `status_func`'s `matches!` table is written as explicit `==` tests.
//   * `stmt_definitely_stores_status`'s `Declare` arm uses a `match init` in
//     place of `init.as_ref().map(..).unwrap_or(true)`.
//   * `expr_definitely_stores_status`'s `matches!` test is written as
//     explicit `==` tests on `func.as_str()`.
//
// TRUSTED BOUNDARY (not proved here):
//   * the vstd specs for String/str/Vec/Box primitives;
//   * the stub `ir` types stand for the real `IrExpr`/`IrStmt`/`IrProgram`;
//   * `expr_has_capture` is external_body: `format!("{e:?}")` is not
//     modelled, so `spec_expr_has_capture` is assumed;
//   * the traversal and liveness walks, and the standalone model's laws in
//     `proofs/verus/status_reads.rs` and `status_reads_traversal.rs`, are
//     the separate semantic contract, not re-proved here.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/status_reads_real.rs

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

#[derive(Debug)]
pub enum StrStyle {
    SingleQuoted,
    DoubleQuoted,
    Command,
    Heredoc,
    Raw,
}

#[derive(Debug)]
pub enum InterpPart {
    Lit(String),
    Expr(Box<IrExpr>),
}

#[derive(Debug)]
pub enum ArithAst {
    Other,
}

#[derive(Debug)]
pub enum IrExpr {
    Int(i64),
    Str(String, StrStyle),
    Var(String, Option<String>),
    Ident(String),
    Index { var: String, key: Box<IrExpr> },
    BinOp { lhs: Box<IrExpr>, rhs: Box<IrExpr> },
    Call { func: String, args: Vec<IrExpr> },
    MethodCall { obj: Box<IrExpr>, args: Vec<IrExpr> },
    Ternary { cond: Box<IrExpr>, then: Box<IrExpr>, else_: Box<IrExpr> },
    DefinedOr { expr: Box<IrExpr>, default: Box<IrExpr> },
    Interpolate(Vec<InterpPart>),
    Capture { expr: Box<IrExpr> },
    RawExpr(String),
    Arrow(Vec<IrStmt>),
    Array(Vec<IrExpr>),
    Arith(Box<ArithAst>, Option<String>),
    Bool(bool),
    Range { start: i64, end: i64 },
    Other,
}

#[derive(Debug)]
pub struct AssignTarget {
    pub var: String,
    pub sigil: Option<String>,
    pub indices: Vec<IrExpr>,
}

#[derive(Debug)]
pub struct IrCaseClause {
    pub body: Vec<IrStmt>,
}

#[derive(Debug)]
pub struct TryExcept {
    pub body: Vec<IrStmt>,
}

#[derive(Debug)]
pub struct IrSub {
    pub name: String,
    pub body: Vec<IrStmt>,
}

#[derive(Debug)]
pub struct IrProgram {
    pub stmts: Vec<IrStmt>,
    pub subs: Vec<IrSub>,
}

#[derive(Debug)]
pub struct Decl {
    pub name: String,
}

#[derive(Debug)]
pub struct AsmSpec;

#[derive(Debug)]
pub enum IrStmt {
    Function {
        name: String,
        body: Vec<IrStmt>,
        named_blocks: Vec<(String, Vec<IrStmt>)>,
    },
    Assign {
        targets: Vec<AssignTarget>,
        expr: IrExpr,
        asm: Option<AsmSpec>,
    },
    Declare {
        vars: Vec<Decl>,
        init: Option<IrExpr>,
    },
    DeclareArray {
        var: String,
        elements: Vec<IrExpr>,
    },
    Output {
        value: IrExpr,
        newline: bool,
        target: Option<String>,
    },
    WriteFile {
        path: IrExpr,
        content: IrExpr,
        append: bool,
    },
    If {
        cond: IrExpr,
        then: Vec<IrStmt>,
        elsifs: Vec<(IrExpr, Vec<IrStmt>)>,
        else_: Vec<IrStmt>,
    },
    For {
        var: String,
        iter: IrExpr,
        body: Vec<IrStmt>,
    },
    While { cond: IrExpr, body: Vec<IrStmt> },
    DoWhile {
        body: Vec<IrStmt>,
        cond: IrExpr,
        until: bool,
    },
    ForInit {
        init: Vec<IrStmt>,
        cond: IrExpr,
        step: Vec<IrStmt>,
        body: Vec<IrStmt>,
    },
    Try {
        body: Vec<IrStmt>,
        excepts: Vec<TryExcept>,
        else_body: Vec<IrStmt>,
        finally_body: Vec<IrStmt>,
    },
    Exit(Option<IrExpr>),
    Block(Vec<IrStmt>),
    Subshell(Vec<IrStmt>),
    Background(Vec<IrStmt>),
    Redirect { inner: Vec<IrStmt> },
    Pipeline { stages: Vec<Vec<IrStmt>> },
    Case { discriminant: IrExpr, clauses: Vec<IrCaseClause> },
    Expr(IrExpr),
    Other,
}

impl Clone for StrStyle {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}
impl Clone for InterpPart {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}
impl Clone for IrExpr {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}
impl Clone for AssignTarget {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}
impl Clone for AsmSpec {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}
impl Clone for IrStmt {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

} // verus!
}

verus! {

pub uninterp spec fn spec_expr_has_capture(e: ir::IrExpr) -> bool;

// ---- status reader names ---------------------------------------------------

pub open spec fn spec_status_func(func: Seq<char>) -> bool {
    func == "lastStatus"@
        || func == "lastexit"@
        || func == "lastExit"@
        || func == "status"@
        || func == "exitCode"@
}

// ---- the store-decision tables --------------------------------------------

pub open spec fn spec_expr_definitely_stores_status(e: ir::IrExpr) -> bool {
    match e {
        ir::IrExpr::Arith(_, _) => true,
        ir::IrExpr::Call { func, .. } => !(func@ == "grepMatches"@
            || func@ == "pipeline"@
            || func@ == "redirect"@
            || func@ == "fnValue"@),
        _ => true,
    }
}

pub open spec fn spec_stmt_definitely_stores_status(s: ir::IrStmt) -> bool {
    match s {
        ir::IrStmt::Assign { targets, asm, expr, .. } => match asm {
            None => targets@.len() == 1 && !spec_expr_has_capture(expr),
            Some(_) => false,
        },
        ir::IrStmt::Declare { init, .. } => match init {
            Some(e) => !spec_expr_has_capture(e),
            None => true,
        },
        ir::IrStmt::DeclareArray { .. } => true,
        ir::IrStmt::Output { .. } => true,
        ir::IrStmt::WriteFile { .. } => true,
        ir::IrStmt::Exit(_) => true,
        ir::IrStmt::Expr(e) => spec_expr_definitely_stores_status(e),
        ir::IrStmt::If { .. }
        | ir::IrStmt::While { .. }
        | ir::IrStmt::For { .. }
        | ir::IrStmt::Case { .. } => true,
        _ => false,
    }
}

// ---- fidelity pins --------------------------------------------------------

proof fn pin_status_func_names() {
    assert(spec_status_func("lastStatus"@));
    assert(spec_status_func("lastexit"@));
    assert(spec_status_func("lastExit"@));
    assert(spec_status_func("status"@));
    assert(spec_status_func("exitCode"@));
    assert(!spec_status_func("echo"@));
    assert(!spec_status_func("block"@));
}

proof fn pin_expr_call_decisions(f: String, args: Vec<ir::IrExpr>) {
    assert(spec_expr_definitely_stores_status(ir::IrExpr::Call { func: f, args })
        == !(f@ == "grepMatches"@
            || f@ == "pipeline"@
            || f@ == "redirect"@
            || f@ == "fnValue"@));
}

proof fn pin_expr_other_stores(e: ir::IrExpr) {
    assert(spec_expr_definitely_stores_status(ir::IrExpr::Other));
    assert(spec_expr_definitely_stores_status(e) || !spec_expr_definitely_stores_status(e));
}

proof fn pin_output_stores() {
    assert(spec_stmt_definitely_stores_status(ir::IrStmt::Output {
        value: ir::IrExpr::Other,
        newline: true,
        target: None,
    }));
}

proof fn pin_exit_stores(e: Option<ir::IrExpr>) {
    assert(spec_stmt_definitely_stores_status(ir::IrStmt::Exit(e)));
}

proof fn pin_nested_control_stores(
    then: Vec<ir::IrStmt>,
    elsifs: Vec<(ir::IrExpr, Vec<ir::IrStmt>)>,
    else_: Vec<ir::IrStmt>,
    body: Vec<ir::IrStmt>,
    clauses: Vec<ir::IrCaseClause>,
) {
    assert(spec_stmt_definitely_stores_status(ir::IrStmt::If {
        cond: ir::IrExpr::Other,
        then,
        elsifs,
        else_,
    }));
    assert(spec_stmt_definitely_stores_status(ir::IrStmt::While {
        cond: ir::IrExpr::Other,
        body,
    }));
    assert(spec_stmt_definitely_stores_status(ir::IrStmt::Case {
        discriminant: ir::IrExpr::Other,
        clauses,
    }));
}

proof fn pin_other_not_store() {
    assert(!spec_stmt_definitely_stores_status(ir::IrStmt::Other));
}

proof fn pin_assign_decision(
    targets: Vec<ir::AssignTarget>,
    asm: Option<ir::AsmSpec>,
    expr: ir::IrExpr,
) {
    assert(spec_stmt_definitely_stores_status(ir::IrStmt::Assign { targets, expr, asm })
        == (match asm {
            None => targets@.len() == 1 && !spec_expr_has_capture(expr),
            Some(_) => false,
        }));
}

} // verus!

#[path = "../../src/shir_passes/status_reads.rs"]
mod real;

fn main() {}
