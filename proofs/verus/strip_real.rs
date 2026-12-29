// REAL-CODE PROOF of `src/shir_passes/strip.rs` — the shipped pass file is
// compiled into this proof crate with `#[path = ...]` and its real
// `is_continue` and `continue_block` bodies carry `#[cfg_attr(verus_only,
// verus_spec(...))]` contracts.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs and `vstd` imports in the shipped file are erased under the
//     normal build.
//   * The `ir` module below is a STUB of `src/ir.rs` carrying only the node
//     surface this pass file touches. It abstracts the real IR types.
//   * The `Vec`-recursive traversal (`strip_stmt`, `strip_expr`, `strip_cfor`)
//     and the `Vec`-mapping splice (`splice_continue`) are not verified here.
//     The proof covers the pure continue verdict and the block the splice
//     puts before a continue.
//
// PROVED (for every IR statement and step list):
//   * `is_continue(st)` is true exactly for a first-class `Continue` or a
//     legacy `Expr(Call { func: "continue", .. })` (spec
//     `spec_is_continue`).
//   * `continue_block(step)` returns
//     `Block(step ++ [Continue])` (spec `spec_continue_block`): the pushed
//     block has length `step.len() + 1`, and its last element is
//     `Continue`.
//   * Fidelity pins mirror the pass's continue verdict and splice shape:
//     `Continue` and the legacy call are continues, `Break` and other
//     expressions are not, and an empty step list splices to the singleton
//     `[Continue]` block.
//
// SOURCE EDITS (semantics-preserving):
//   * the `Continue` arm of `splice_continue` calls `continue_block(step)`
//     instead of pushing inline; the resulting block is the same.
//
// TRUSTED BOUNDARY (not proved here):
//   * the vstd specs for String/str/Vec/Seq primitives;
//   * the stub `ir` types stand for the real `IrExpr`/`IrStmt`/`IrProgram`;
//   * the traversal walks and `splice_continue`'s recursive `If`/`Vec`
//     mapping are outside this proof slice; the standalone model's laws in
//     `proofs/verus/strip.rs` (`strip_preserves_run`,
//     `strip_preserves_lowering`) are the separate semantic contract, not
//     re-proved here.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/strip_real.rs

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
    Cast { arg: Box<ArithAst> },
}

pub struct AssignTarget {
    pub var: String,
    pub indices: Vec<IrExpr>,
}

pub struct DeclareVar {
    pub name: String,
}

pub struct TryExcept {
    pub match_expr: Option<IrExpr>,
    pub as_name: Option<String>,
    pub body: Vec<IrStmt>,
}

pub struct IrCaseClause {
    pub patterns: Vec<String>,
    pub body: Vec<IrStmt>,
}

pub struct IrSub {
    pub name: String,
    pub body: Vec<IrStmt>,
}

pub enum IrExpr {
    Str(String, StrStyle),
    Int(i64),
    Bool(bool),
    Json(i64),
    Regex { pattern: String, flags: String },
    Range { start: i64, end: i64 },
    RawExpr(String),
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
    Arrow(Vec<IrStmt>),
    Array(Vec<IrExpr>),
    Arith(Box<ArithAst>, Option<String>),
    ArrayComp { iter: Box<IrExpr>, elem: Box<IrExpr>, cond: Option<Box<IrExpr>> },
    Lambda { params: Vec<String>, body: Vec<IrStmt> },
    Object(Vec<(String, IrExpr)>),
    Splice(Box<IrExpr>),
}

pub enum IrStmt {
    Assign { targets: Vec<AssignTarget>, expr: IrExpr, asm: Option<String> },
    Declare { vars: Vec<DeclareVar>, init: Option<IrExpr> },
    DeclareArray { var: String, elements: Vec<IrExpr> },
    If {
        cond: IrExpr,
        then: Vec<IrStmt>,
        elsifs: Vec<(IrExpr, Vec<IrStmt>)>,
        else_: Vec<IrStmt>,
    },
    Case { discriminant: IrExpr, clauses: Vec<IrCaseClause> },
    Try {
        body: Vec<IrStmt>,
        excepts: Vec<TryExcept>,
        else_body: Vec<IrStmt>,
        finally_body: Vec<IrStmt>,
    },
    While { cond: IrExpr, body: Vec<IrStmt> },
    DoWhile { cond: IrExpr, body: Vec<IrStmt> },
    For { var: String, iter: IrExpr, body: Vec<IrStmt> },
    ForInit { init: Vec<IrStmt>, cond: IrExpr, step: Vec<IrStmt>, body: Vec<IrStmt> },
    Block(Vec<IrStmt>),
    Subshell(Vec<IrStmt>),
    Background(Vec<IrStmt>),
    Pipeline { stages: Vec<Vec<IrStmt>> },
    Redirect { inner: Vec<IrStmt> },
    Function { name: String, body: Vec<IrStmt>, named_blocks: Vec<(String, Vec<IrStmt>)> },
    Output { value: IrExpr, newline: bool, target: Option<String> },
    WriteFile { path: IrExpr, content: IrExpr },
    Return(Option<IrExpr>),
    Exit(Option<IrExpr>),
    Continue,
    Break,
    Label(String),
    Goto(String),
    Expr(IrExpr),
    Require(String),
    RawText(String),
    Shaderize { body: Vec<IrStmt> },
}

pub struct IrProgram {
    pub stmts: Vec<IrStmt>,
    pub subs: Vec<IrSub>,
}

impl Clone for IrStmt {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

} // verus!
}

verus! {

// The continue verdict: the first-class Continue or the legacy
// `Expr(Call { func: "continue" })` spelling.
pub open spec fn spec_is_continue(st: ir::IrStmt) -> bool {
    match st {
        ir::IrStmt::Continue => true,
        ir::IrStmt::Expr(ir::IrExpr::Call { func, .. }) => func@ == "continue"@,
        _ => false,
    }
}

// The block spliced before a continue: the step followed by Continue.
pub open spec fn spec_continue_block(step: Seq<ir::IrStmt>) -> Seq<ir::IrStmt> {
    step.push(ir::IrStmt::Continue)
}

// ---- fidelity pins ---------------------------------------------------------

proof fn pin_first_class_continue(v: Vec<ir::IrStmt>) {
    assert(spec_is_continue(ir::IrStmt::Continue));
    assert(!spec_is_continue(ir::IrStmt::Break));
    assert(!spec_is_continue(ir::IrStmt::Block(v)));
}

proof fn pin_legacy_call(func: String, args: Vec<ir::IrExpr>) {
    assert(spec_is_continue(ir::IrStmt::Expr(ir::IrExpr::Call { func, args }))
        == (func@ == "continue"@));
}

proof fn pin_empty_step_block() {
    assert(spec_continue_block(Seq::empty())
        == Seq::<ir::IrStmt>::empty().push(ir::IrStmt::Continue));
}

// Every step list splices to a block whose length is one more than the
// step list and whose last statement is Continue.
proof fn continue_block_shape(step: Seq<ir::IrStmt>)
    ensures
        spec_continue_block(step).len() == step.len() + 1,
        spec_continue_block(step)[step.len() as int] == ir::IrStmt::Continue,
{
    let pushed = step.push(ir::IrStmt::Continue);
    assert(pushed.len() == step.len() + 1);
    assert(pushed[step.len() as int] == ir::IrStmt::Continue);
}

} // verus!

#[path = "../../src/shir_passes/strip.rs"]
mod real;

fn main() {}
