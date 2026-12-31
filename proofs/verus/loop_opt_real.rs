// REAL-CODE PROOF of `src/shir_passes/loop_opt.rs` — the shipped pass file is
// compiled into this proof crate with `#[path = ...]` and its real guard
// helpers carry `#[cfg_attr(verus_only, verus_spec(...))]` contracts.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs, `proof!` blocks and vstd imports in the shipped file are erased
//     under the normal build.
//   * The `ir` module below is a STUB of `src/ir.rs` carrying only the node
//     surface this pass file touches.
//   * The HashMap/HashSet walks (`analyze_functions`, `stmt_purity`,
//     `expr_purity`, `arith_purity`, the read/write collectors, `pass`,
//     `hoist_loop_invariants`) are not verified here: Verus does not model
//     std HashSet/HashMap. `hoist_group_len`'s collection scan is outside the
//     slice; its pure per-row guard decisions are proved here.
//
// PROVED (for every string, bool and length):
//   * `is_control_escape_leaf(st)` is true iff `st` is one of the control
//     transfer/escape statement leaves (`Brake`/`Continue`/`Return`/`Exit`/
//     `Goto`/`Die`/`Warn`/`Label`), the no_escape guard's leaf rule.
//   * `observes_status_call(func)` is true iff `func` is one of the five
//     statement-level status calls; `expr_status_call(func)` is true iff
//     `func` is one of the four expression-level status calls;
//     `arith_status_var(n)` is true iff `n == "?"` — the status veto's
//     name rules (model guard `no_status`).
//   * `hoist_read_is_invariant(read, in_writer_count, in_group)` is true iff
//     `read != "*"` and (not written in the body OR written by an earlier
//     group member OR `read == "?"`) — the model's `invariant_reads` rule.
//   * `hoist_write_is_unclobbered(total, in_group)` is true iff the total
//     writer count is exactly one plus the in-group flag — the model's
//     `clobber_free` rule.
//   * `hoist_group_bounds_ok(group_ends, body_len)` is true iff the group is
//     non-empty and a strict subset of the body — the model's
//     `strict_subset` rule.
//   * `hoist_group_call_function(func)` is true iff `func` is `exec` or
//     `fnCall` — the group-has-call rule that arms the status veto.
//   * Fidelity pins mirror the model's guard shapes: every call name accepts
//     only its exact spelling, `"?"` is the only status variable, the `*`
//     wildcard read is never invariant, an in-group second write is
//     unclobbered while a body clobber is not, and a full-body group is
//     rejected.
//
// SOURCE EDITS (semantics-preserving):
//   * the leaf control-escape test is extracted into
//     `is_control_escape_leaf`; `has_control_escape` calls it first and keeps
//     the same recursive match for nested bodies.
//   * the status-call name tests are extracted into `observes_status_call`,
//     `expr_status_call` and `arith_status_var`; `observes_status`,
//     `expr_has_status` and `arith_has_status` call them in the same arms.
//   * the invariant-read test, unclobbered-writer test, strict-subset bound
//     test and group-call-name test are extracted into
//     `hoist_read_is_invariant`, `hoist_write_is_unclobbered`,
//     `hoist_group_bounds_ok` and `hoist_group_call_function`; the callers
//     keep the same loop/break decisions.
//
// TRUSTED BOUNDARY (not proved here):
//   * the vstd specs for str/String/slice/Vec primitives;
//   * the stub `ir` types and seam helpers stand for the real `src/ir.rs`
//     surface;
//   * purity (`Purity`, `stmt_hoistable`, `expr_purity`), the read/write
//     censuses over HashSet/HashMap, the leading-run scan and the recursive
//     `has_control_escape`/`observes_status`/`expr_has_status`/
//     `arith_has_status` walks are outside this proof slice; the standalone
//     model's laws in `proofs/verus/loop_opt.rs` (`hoist_sound`,
//     `pin_zero_trip_diverges`) are the separate semantic contract, not
//     re-proved here.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/loop_opt_real.rs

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

#[derive(Clone)]
pub struct ExtNode;
#[derive(Clone)]
pub struct ExtExpr;

} // verus!
}

pub mod ir {
#[cfg(verus_only)]
use vstd::prelude::*;
verus! {

#[derive(Clone)]
pub enum StrStyle { DoubleQuoted, SingleQuoted, Raw }

#[derive(Clone)]
pub enum Sigil { S }

pub enum InterpPart {
    Lit(String),
    Expr(Box<IrExpr>),
}

impl Clone for InterpPart {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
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

impl Clone for ArithAst {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

#[derive(Clone)]
pub struct AssignTarget {
    pub var: String,
    pub sigil: Option<Sigil>,
    pub indices: Vec<IrExpr>,
}

#[derive(Clone)]
pub struct Decl {
    pub name: String,
}

#[derive(Clone)]
pub struct AsmSpec {
    pub outputs: Vec<(String, IrExpr)>,
    pub inputs: Vec<(String, IrExpr)>,
}

#[derive(Clone)]
pub struct RedirectSpec;

#[derive(Clone)]
pub struct IrRedirect;

#[derive(Clone)]
pub struct TryExcept {
    pub match_expr: Option<IrExpr>,
    pub as_name: Option<String>,
    pub body: Vec<IrStmt>,
}

#[derive(Clone)]
pub struct IrCaseClause {
    pub patterns: Vec<String>,
    pub body: Vec<IrStmt>,
}

#[derive(Clone)]
pub struct SelectClause {
    pub comm: String,
    pub target: Option<String>,
    pub ch: Option<IrExpr>,
    pub value: Option<IrExpr>,
    pub body: Vec<IrStmt>,
}

#[derive(Clone)]
pub struct IrSub {
    pub name: String,
    pub params: Vec<String>,
    pub param_defaults: Vec<Option<IrExpr>>,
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
    BinOp { op: String, lhs: Box<IrExpr>, rhs: Box<IrExpr> },
    Call { func: String, args: Vec<IrExpr> },
    MethodCall { obj: Box<IrExpr>, args: Vec<IrExpr> },
    Ternary { cond: Box<IrExpr>, then: Box<IrExpr>, else_: Box<IrExpr> },
    DefinedOr { expr: Box<IrExpr>, default: Box<IrExpr> },
    Interpolate(Vec<InterpPart>),
    Capture { expr: Box<IrExpr>, native: bool },
    Arrow(Vec<IrStmt>),
    Array(Vec<IrExpr>),
    Arith(Box<ArithAst>, Option<String>),
    ArrayComp { iter: Box<IrExpr>, elem: Box<IrExpr>, cond: Option<Box<IrExpr>> },
    Lambda { params: Vec<String>, body: Vec<IrStmt> },
    Object(Vec<(String, IrExpr)>),
    Splice(Box<IrExpr>),
    Ext(Box<crate::shir_nodes::ExtExpr>),
}

impl Clone for IrExpr {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

pub enum IrStmt {
    Ext(Box<crate::shir_nodes::ExtNode>),
    Output { value: IrExpr, newline: bool, target: Option<String> },
    WriteFile { path: IrExpr, content: IrExpr, append: bool },
    Assign { targets: Vec<AssignTarget>, expr: IrExpr, asm: Option<AsmSpec> },
    Declare { vars: Vec<Decl>, init: Option<IrExpr>, local: bool },
    DeclareArray { var: String, sigil: Option<Sigil>, elements: Vec<IrExpr> },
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
    DoWhile { body: Vec<IrStmt>, cond: IrExpr, until: bool },
    For { var: String, iter: IrExpr, body: Vec<IrStmt> },
    ForInit { init: Vec<IrStmt>, cond: IrExpr, step: Vec<IrStmt>, body: Vec<IrStmt> },
    Block(Vec<IrStmt>),
    Subshell(Vec<IrStmt>),
    Background(Vec<IrStmt>),
    Pipeline { stages: Vec<Vec<IrStmt>>, last_output: Option<String>, capture: Option<String>, cmd_str: Option<String> },
    Redirect { inner: Vec<IrStmt>, redirects: Vec<IrRedirect> },
    Function { name: String, params: Vec<String>, body: Vec<IrStmt>, named_blocks: Vec<(String, Vec<IrStmt>)> },
    Exec { cmd: IrExpr, args: Vec<IrExpr>, capture: Option<String>, redirects: Vec<IrExpr>, env: Vec<(String, IrExpr)> },
    SetChildError(IrExpr),
    Warn { expr: IrExpr, carp: bool },
    Die { expr: IrExpr, carp: bool },
    Return(Option<IrExpr>),
    Exit(Option<IrExpr>),
    Continue,
    Break,
    Label(String),
    Goto(String),
    Expr(IrExpr),
    Asm { template: String, volatile: bool, outputs: Vec<(String, IrExpr)>, inputs: Vec<(String, IrExpr)>, clobbers: Vec<String> },
    Require(String),
    RawText(String),
    Shaderize { var: String, start: i64, end: i64, step: i64, op: String, body: Vec<IrStmt> },
}

impl Clone for IrStmt {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

#[derive(Clone)]
pub struct IrProgram {
    pub stmts: Vec<IrStmt>,
    pub subs: Vec<IrSub>,
}

#[derive(Clone)]
pub struct MemSeamScan {
    pub names: std::collections::HashSet<String>,
    pub addr_taken: std::collections::HashSet<String>,
    pub dynamic: bool,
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

pub fn scan_mem_seam_program(prog: &IrProgram) -> MemSeamScan {
    MemSeamScan {
        names: std::collections::HashSet::new(),
        addr_taken: std::collections::HashSet::new(),
        dynamic: false,
    }
}

} // verus!
}

verus! {

// ---- guard-decision specs --------------------------------------------------

pub open spec fn spec_is_control_escape_leaf(st: ir::IrStmt) -> bool {
    match st {
        ir::IrStmt::Break | ir::IrStmt::Continue | ir::IrStmt::Return(_)
        | ir::IrStmt::Exit(_) | ir::IrStmt::Goto(_) | ir::IrStmt::Die { .. }
        | ir::IrStmt::Warn { .. } | ir::IrStmt::Label(_) => true,
        _ => false,
    }
}

pub open spec fn spec_observes_status_call(func: Seq<char>) -> bool {
    func == "lastStatus"@ || func == "lastexit"@ || func == "status"@
        || func == "getStatus"@ || func == "exitCode"@
}

pub open spec fn spec_expr_status_call(func: Seq<char>) -> bool {
    func == "lastStatus"@ || func == "lastexit"@ || func == "status"@
        || func == "getStatus"@
}

pub open spec fn spec_arith_status_var(n: Seq<char>) -> bool {
    n == "?"@
}

pub open spec fn spec_hoist_read_is_invariant(read: Seq<char>, in_writer_count: bool, in_group: bool) -> bool {
    read != "*"@ && (!in_writer_count || in_group || read == "?"@)
}

pub open spec fn spec_hoist_write_is_unclobbered(total: int, in_group: bool) -> bool {
    total == if in_group { 2int } else { 1int }
}

pub open spec fn spec_hoist_group_bounds_ok(group_ends: int, body_len: int) -> bool {
    group_ends > 0 && group_ends < body_len
}

pub open spec fn spec_hoist_group_call_function(func: Seq<char>) -> bool {
    func == "exec"@ || func == "fnCall"@
}

// ---- model guard parity (six-guard conjunction from loop_opt.rs model) -----

pub open spec fn spec_hoistable(
    pure_group: bool,
    no_escape: bool,
    clobber_free: bool,
    invariant_reads: bool,
    no_status: bool,
    strict_subset: bool,
) -> bool {
    pure_group && no_escape && clobber_free && invariant_reads && no_status && strict_subset
}

proof fn pin_hoistable_accepts() {
    assert(spec_hoistable(true, true, true, true, true, true));
}

proof fn pin_each_guard_is_load_bearing() {
    assert(!spec_hoistable(false, true, true, true, true, true));
    assert(!spec_hoistable(true, false, true, true, true, true));
    assert(!spec_hoistable(true, true, false, true, true, true));
    assert(!spec_hoistable(true, true, true, false, true, true));
    assert(!spec_hoistable(true, true, true, true, false, true));
    assert(!spec_hoistable(true, true, true, true, true, false));
}

// ---- fidelity pins ---------------------------------------------------------

proof fn pin_status_call_names() {
    assert(spec_observes_status_call("lastStatus"@));
    assert(spec_observes_status_call("lastexit"@));
    assert(spec_observes_status_call("status"@));
    assert(spec_observes_status_call("getStatus"@));
    assert(spec_observes_status_call("exitCode"@));
    assert(!spec_observes_status_call("echo"@));
    assert(!spec_observes_status_call("exitCodex"@));
    assert(spec_expr_status_call("lastStatus"@));
    assert(spec_expr_status_call("lastexit"@));
    assert(spec_expr_status_call("status"@));
    assert(spec_expr_status_call("getStatus"@));
    // expression status does NOT include exitCode (statement-level only)
    assert(!spec_expr_status_call("exitCode"@));
    assert(!spec_expr_status_call("echo"@));
}

proof fn pin_arith_status_var() {
    assert(spec_arith_status_var("?"@));
    assert(!spec_arith_status_var(""@));
    assert(!spec_arith_status_var("??"@));
    assert(!spec_arith_status_var("x"@));
}

proof fn pin_control_escape_leaves(s: String, t: String, v: Vec<ir::IrStmt>) {
    assert(spec_is_control_escape_leaf(ir::IrStmt::Break));
    assert(spec_is_control_escape_leaf(ir::IrStmt::Continue));
    assert(spec_is_control_escape_leaf(ir::IrStmt::Goto(s)));
    assert(spec_is_control_escape_leaf(ir::IrStmt::Label(t)));
    assert(!spec_is_control_escape_leaf(ir::IrStmt::Expr(ir::IrExpr::Int(0))));
    assert(!spec_is_control_escape_leaf(ir::IrStmt::Block(v)));
}

proof fn pin_invariant_read() {
    assert(!spec_hoist_read_is_invariant("*"@, false, false));
    assert(!spec_hoist_read_is_invariant("*"@, true, true));
    assert(spec_hoist_read_is_invariant("x"@, false, false));
    assert(!spec_hoist_read_is_invariant("x"@, true, false));
    assert(spec_hoist_read_is_invariant("x"@, true, true));
    assert(spec_hoist_read_is_invariant("?"@, true, false));
    assert(spec_hoist_read_is_invariant("?"@, false, false));
}

proof fn pin_unclobbered_write() {
    assert(spec_hoist_write_is_unclobbered(1, false));
    assert(!spec_hoist_write_is_unclobbered(2, false));
    assert(!spec_hoist_write_is_unclobbered(0, false));
    assert(spec_hoist_write_is_unclobbered(2, true));
    assert(!spec_hoist_write_is_unclobbered(1, true));
    assert(!spec_hoist_write_is_unclobbered(3, true));
}

proof fn pin_group_bounds() {
    assert(spec_hoist_group_bounds_ok(1, 2));
    assert(spec_hoist_group_bounds_ok(2, 5));
    assert(!spec_hoist_group_bounds_ok(0, 2));
    assert(!spec_hoist_group_bounds_ok(2, 2));
    assert(!spec_hoist_group_bounds_ok(3, 2));
}

proof fn pin_group_call_function() {
    assert(spec_hoist_group_call_function("exec"@));
    assert(spec_hoist_group_call_function("fnCall"@));
    assert(!spec_hoist_group_call_function("builtin"@));
    assert(!spec_hoist_group_call_function("echo"@));
}

} // verus!

#[path = "../../src/shir_passes/loop_opt.rs"]
mod real;

fn main() {}
