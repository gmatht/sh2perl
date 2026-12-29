// REAL-CODE PROOF of `src/shir_passes/used_before_decl.rs` — the shipped
// pass file is compiled into this proof crate with `#[path = ...]` and its
// real `read_needs_report`, `if_has_skip`, `case_pattern_is_default`,
// `case_clause_has_default`, `case_clauses_have_default`,
// `select_clause_is_default` and `select_clauses_have_default` bodies carry
// `#[cfg_attr(verus_only, verus_spec(...))]` contracts.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs, `proof!` blocks and `vstd` imports in the shipped file are
//     erased under the normal build.
//   * The `ir` module below is a STUB of `src/ir.rs` carrying only the node
//     surface this pass file touches. `shir_nodes` stubs the ext-node child
//     accessors, and `shir_passes::PassContext` / the root `Analysis` trait
//     stand in for the real pass context.
//   * The HashSet dataflow walkers (`analyze_use_before_decl`,
//     `analyze_block`, `analyze_stmt`, `walk_expr_reads`,
//     `walk_arith_reads`, `meet`, `meet_branches`, `collect_*`) are not
//     verified here: Verus does not model std HashSet. The proof covers the
//     pure read-flag rule, the branch skip-path decisions, and the default
//     clause scans that decide `has_skip`.
//
// PROVED (for every bool, string, pattern list, clause list and comm):
//   * `read_needs_report(defined)` is true iff `!defined` (spec
//     `spec_read_needs_report`): the flag rule.
//   * `if_has_skip(else_empty)` is true iff the `if` has no trailing `else`
//     (spec `spec_if_has_skip`).
//   * `case_pattern_is_default(p)` is true iff `p == "*"` (spec
//     `spec_pattern_is_default`).
//   * `case_clause_has_default(clause)` is true iff some pattern of the
//     clause is `*` (spec `spec_patterns_have_default`).
//   * `case_clauses_have_default(clauses)` is true iff some clause has a
//     `*` pattern (spec `spec_clauses_have_default`).
//   * `select_clause_is_default(cl)` is true iff `cl.comm == "default"`
//     (spec `spec_comm_is_default`).
//   * `select_clauses_have_default(clauses)` is true iff some clause has
//     the `default` comm (spec `spec_select_clauses_have_default`).
//   * Fidelity pins mirror the pass's rule shapes: a defined read is clean,
//     an undefined read reports, a trailing else removes the skip path,
//     `*` and `default` remove the skip path, and empty clause/pattern
//     lists never have a default.
//
// SOURCE EDITS (semantics-preserving):
//   * every `!must_def.contains(x)` read test calls `read_needs_report`.
//   * the `if` skip test calls `if_has_skip(else_.is_empty())`.
//   * the `case` skip test calls `!case_clauses_have_default(clauses)`;
//     the iterator scan is written as indexed loops over the same clause
//     and pattern vectors (same `any` answer).
//   * the `select` skip test calls `!select_clauses_have_default(clauses)`;
//     the iterator scan is written as an indexed loop over the same
//     clauses (same `any` answer).
//
// TRUSTED BOUNDARY (not proved here):
//   * the vstd specs for String/str/Vec/char/String-view primitives;
//   * the stub `ir`/`shir_nodes`/`shir_passes` types stand for the real
//     IR, ext nodes and pass context;
//   * the HashSet dataflow and report collection are outside this proof
//     slice; the standalone model's laws in `proofs/verus/used_before_decl.rs`
//     (`meet_sound`, `def_sound`, `flag_sound`, `loop_fallback`) are the
//     separate semantic contract, not re-proved here.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/used_before_decl_real.rs

#![feature(proc_macro_hygiene)]
#![allow(unused, dead_code)]
#[cfg(verus_only)]
use vstd::prelude::*;
#[cfg(verus_only)]
use vstd::string::*;

pub mod shir_nodes {
#[cfg(verus_only)]
use vstd::prelude::*;
verus! {

pub struct ExtNode;
impl ExtNode {
    pub fn children(&self) -> Vec<&crate::ir::IrStmt> {
        Vec::new()
    }
}

pub struct ExtExpr;
impl ExtExpr {
    pub fn children(&self) -> Vec<&crate::ir::IrExpr> {
        Vec::new()
    }
}

} // verus!
}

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

pub struct AsmSpec {
    pub outputs: Vec<(String, IrExpr)>,
    pub inputs: Vec<(String, IrExpr)>,
}

pub struct RedirectSpec {
    pub target: IrExpr,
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

pub struct SelectClause {
    pub comm: String,
    pub target: Option<String>,
    pub ch: Option<IrExpr>,
    pub value: Option<IrExpr>,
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
    Ext(Box<crate::shir_nodes::ExtExpr>),
}

pub enum IrStmt {
    Ext(Box<crate::shir_nodes::ExtNode>),
    Assign { targets: Vec<AssignTarget>, expr: IrExpr, asm: Option<AsmSpec> },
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
    Select { clauses: Vec<SelectClause> },
    While { cond: IrExpr, body: Vec<IrStmt> },
    DoWhile { cond: IrExpr, body: Vec<IrStmt> },
    For { var: String, iter: IrExpr, body: Vec<IrStmt> },
    ForInit { init: Vec<IrStmt>, cond: IrExpr, step: Vec<IrStmt>, body: Vec<IrStmt> },
    Block(Vec<IrStmt>),
    Subshell(Vec<IrStmt>),
    Background(Vec<IrStmt>),
    Pipeline { stages: Vec<Vec<IrStmt>> },
    Redirect { inner: Vec<IrStmt>, redirects: Vec<RedirectSpec> },
    Function { name: String, body: Vec<IrStmt>, named_blocks: Vec<(String, Vec<IrStmt>)> },
    Output { value: IrExpr, newline: bool, target: Option<String> },
    WriteFile { path: IrExpr, content: IrExpr },
    Exec {
        cmd: IrExpr,
        args: Vec<IrExpr>,
        redirects: Vec<IrExpr>,
        env: Vec<(String, IrExpr)>,
    },
    SetChildError(IrExpr),
    Warn { expr: IrExpr },
    Die { expr: IrExpr },
    Return(Option<IrExpr>),
    Exit(Option<IrExpr>),
    Continue,
    Break,
    Label(String),
    Goto(String),
    Expr(IrExpr),
    Asm { outputs: Vec<(String, IrExpr)>, inputs: Vec<(String, IrExpr)> },
    Require(String),
    RawText(String),
    Shaderize { body: Vec<IrStmt> },
}

pub struct IrProgram {
    pub stmts: Vec<IrStmt>,
    pub subs: Vec<IrSub>,
}

pub fn is_mem_seam_call(func: &str) -> bool {
    false
}

pub fn str_arg_at(args: &[IrExpr], idx: usize) -> Option<&str> {
    None
}

pub fn mem_seam_target(raw: &str) -> (&str, &str) {
    ("", "")
}

} // verus!
}

pub mod shir_passes {
    pub struct PassContext {
        pub use_before_decl: Vec<crate::real::UseBeforeDeclFinding>,
    }
}

pub trait Analysis {
    fn name(&self) -> &'static str;
    fn run(&self, prog: &crate::ir::IrProgram, ctx: &mut crate::shir_passes::PassContext);
}

verus! {

// ---- the read-flag rule ----------------------------------------------------

pub open spec fn spec_read_needs_report(defined: bool) -> bool {
    !defined
}

// ---- the branch skip-path decisions ---------------------------------------

pub open spec fn spec_if_has_skip(else_empty: bool) -> bool {
    else_empty
}

pub open spec fn spec_pattern_is_default(p: Seq<char>) -> bool {
    p == "*"@
}

pub open spec fn spec_patterns_have_default(ps: Seq<String>) -> bool {
    exists|j: int| 0 <= j < ps.len() && spec_pattern_is_default(ps[j]@)
}

pub open spec fn spec_clauses_have_default(cs: Seq<ir::IrCaseClause>) -> bool {
    exists|i: int| 0 <= i < cs.len() && spec_patterns_have_default(cs[i].patterns@)
}

pub open spec fn spec_comm_is_default(c: Seq<char>) -> bool {
    c == "default"@
}

pub open spec fn spec_select_clauses_have_default(cs: Seq<ir::SelectClause>) -> bool {
    exists|i: int| 0 <= i < cs.len() && spec_comm_is_default(cs[i].comm@)
}

// ---- fidelity pins ---------------------------------------------------------

proof fn pin_flag_rule() {
    assert(spec_read_needs_report(false));
    assert(!spec_read_needs_report(true));
}

proof fn pin_if_skip_path() {
    assert(spec_if_has_skip(true));
    assert(!spec_if_has_skip(false));
}

proof fn pin_default_pattern() {
    assert(spec_pattern_is_default("*"@));
    assert(!spec_pattern_is_default("a"@));
    assert(!spec_pattern_is_default("**"@));
}

proof fn pin_default_comm() {
    assert(spec_comm_is_default("default"@));
    assert(!spec_comm_is_default("recv"@));
    assert(!spec_comm_is_default("send"@));
    assert(!spec_comm_is_default("defaultx"@));
}

proof fn pin_empty_lists_have_no_default() {
    assert(!spec_patterns_have_default(Seq::<String>::empty()));
    assert(!spec_clauses_have_default(Seq::<ir::IrCaseClause>::empty()));
    assert(!spec_select_clauses_have_default(Seq::<ir::SelectClause>::empty()));
}

} // verus!

#[path = "../../src/shir_passes/used_before_decl.rs"]
mod real;

fn main() {}
