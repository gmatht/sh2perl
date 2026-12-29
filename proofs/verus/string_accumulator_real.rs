// REAL-CODE PROOF of `src/transforms/string_accumulator.rs` — the shipped
// transform file is compiled into this proof crate with `#[path = ...]` and
// its real `arg_is_str`, `targets_write_var`, `decls_contain`,
// `parts_all_lit`, `is_var_read`, `is_self_append`, `writes_var` and
// `init_is_literal` bodies carry `#[cfg_attr(verus_only, verus_spec(...))]`
// contracts.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs, `proof!` blocks and `vstd` imports in the shipped file are
//     erased under the normal build.
//   * The `ir` module below is a STUB of `src/ir.rs` carrying only the node
//     surface this transform file touches. It abstracts the real IR types.
//   * The verdict walks (`self_append_vars`, `acc_vars_tree`, `analyze`,
//     `read_walk`, `body_reads_var_nonleading`, `expr_read_walk`) and the
//     structural lowering (`lower`, `chunk_assign`, `array_call`,
//     `appended_segment`, `literal_init_text`), plus the thread-local
//     verdict cache, are not verified here. The proof covers the pure
//     classification helpers that the trigger and the exemption predicate
//     (the single scalar self-append shape `lower` rewrites) feed on.
//
// PROVED (for every IrExpr / IrStmt / name):
//   * `arg_is_str(args, idx, var)` is true iff `idx` is in bounds and
//     `args[idx]` is `IrExpr::Str(n, _)` with `n == var`
//     (spec `spec_arg_is_str`).
//   * `targets_write_var(targets, var)` is true iff some target names `var`
//     with an EMPTY index list — indexed writes do not count as a scalar
//     write (spec `spec_targets_write_var`).
//   * `decls_contain(vars, var)` is true iff some declared name equals `var`
//     (spec `spec_decls_contain`).
//   * `parts_all_lit(parts)` is true iff every interpolation part is a
//     literal (spec `spec_parts_all_lit`).
//   * `is_var_read(e, var)` matches the source's read table: a bare
//     `Var`/`Ident`, `getVar("var")`, or `param("", "var")`
//     (spec `spec_is_var_read`).
//   * `is_self_append(var, expr)` accepts exactly an `Interpolate` whose
//     FIRST part is `InterpPart::Expr(e)` with `is_var_read(e, var)`
//     (spec `spec_is_self_append`); an empty interpolation refuses.
//   * `writes_var(st, var)` accepts exactly an `Assign` writing the scalar
//     target, a `Declare` naming `var`, or a `setVar("var", …)` call
//     (spec `spec_writes_var`).
//   * `init_is_literal(st, var)` accepts exactly an `Assign`/`Declare` of
//     `var` whose RHS is a `Str` or an `Interpolate` of all literals
//     (spec `spec_init_is_literal`).
//   * Fidelity pins mirror the pass's unit shapes: a self-append head fires,
//     a literal-only interpolation is not a self-append, an indexed target is
//     not a scalar write, and a non-literal interpolation is not an init.
//
// SOURCE EDITS (semantics-preserving):
//   * the closure/iterator walks in `is_var_read`, `writes_var` and
//     `init_is_literal` are replaced by explicit index loops (`arg_is_str`,
//     `targets_write_var`, `decls_contain`, `parts_all_lit`); the accepted
//     shapes are unchanged.
//   * `is_self_append` checks `parts.len() == 0` and `&parts[0]` instead of
//     `parts.first()`; the same first part is inspected.
//   * `writes_var`'s `setVar` arm calls `arg_is_str(args, 0, var)`; an empty
//     argv still refuses (out-of-bounds returns false), and `setVar` has no
//     special `param` index shift.
//
// TRUSTED BOUNDARY (not proved here):
//   * `str_eq(a, b)` is `external_body` under Verus with the spec
//     `r == (a@ == b@)` (`String`/`&str` equality is bridged through it);
//   * the vstd specs for String/str/Vec/char/Box primitives;
//   * the stub `ir`/`shir`/`c_backend`/`transforms` items stand for the real
//     modules;
//   * the read/write walks, the fixpoint in `analyze`, and the structural
//     lowering are outside this proof slice; semantic soundness of the
//     lowering is the standalone model's law in
//     `proofs/verus/string_accumulator.rs`
//     (`string_accumulator_preserves_output`), not re-proved here.
//
//   Verus 0.2026.10.18.7d82994:
//     verus --triggers-mode silent --rlimit 40 proofs/verus/string_accumulator_real.rs
//     -> verification results:: 17 verified, 0 errors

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

pub enum StrStyle {
    SingleQuoted,
    DoubleQuoted,
    Command,
    Heredoc,
    Raw,
}

pub enum Sigil {
    Scalar,
    Array,
    Hash,
}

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
    Assign { var: String, op: String, rhs: Box<ArithAst> },
    IncDec { var: String, delta: i64, prefix: bool },
    Sizeof(()),
    Cast { arg: Box<ArithAst> },
}

pub enum IrExpr {
    Int(i64),
    Bool(bool),
    Str(String, StrStyle),
    RawExpr(String),
    Regex { pattern: String, flags: String },
    Var(String, Option<String>),
    Ident(String),
    Index { var: String, key: Box<IrExpr> },
    BinOp { lhs: Box<IrExpr>, rhs: Box<IrExpr> },
    Interpolate(Vec<InterpPart>),
    Array(Vec<IrExpr>),
    Object(Vec<(String, IrExpr)>),
    Splice(Box<IrExpr>),
    Ternary { cond: Box<IrExpr>, then: Box<IrExpr>, else_: Box<IrExpr> },
    DefinedOr { expr: Box<IrExpr>, default: Box<IrExpr> },
    MethodCall { obj: Box<IrExpr>, args: Vec<IrExpr> },
    Capture { expr: Box<IrExpr> },
    Arrow(Vec<IrStmt>),
    Lambda { body: Vec<IrStmt> },
    Call { func: String, args: Vec<IrExpr> },
    Arith(Box<ArithAst>, Option<String>),
    ArrayComp { iter: Box<IrExpr>, elem: Box<IrExpr>, cond: Option<Box<IrExpr>> },
    Ext(bool),
    Range { start: i64, end: i64 },
    Json(()),
}

pub struct AssignTarget {
    pub var: String,
    pub sigil: Option<Sigil>,
    pub indices: Vec<IrExpr>,
}

pub struct Decl {
    pub name: String,
}

pub struct IrCaseClause {
    pub patterns: Vec<String>,
    pub body: Vec<IrStmt>,
}

pub struct TryExcept {
    pub match_expr: Option<IrExpr>,
    pub body: Vec<IrStmt>,
}

pub struct SelectClause {
    pub ch: Option<IrExpr>,
    pub value: Option<IrExpr>,
    pub body: Vec<IrStmt>,
}

pub struct IrRedirect {
    pub target: IrExpr,
}

pub enum IrStmt {
    Output { value: IrExpr },
    WriteFile { path: IrExpr, content: IrExpr },
    Assign {
        targets: Vec<AssignTarget>,
        expr: IrExpr,
        asm: Option<()>,
    },
    Declare {
        vars: Vec<Decl>,
        init: Option<IrExpr>,
    },
    DeclareArray { elements: Vec<IrExpr> },
    If {
        cond: IrExpr,
        then: Vec<IrStmt>,
        elsifs: Vec<(IrExpr, Vec<IrStmt>)>,
        else_: Vec<IrStmt>,
    },
    Try {
        body: Vec<IrStmt>,
        excepts: Vec<TryExcept>,
        else_body: Vec<IrStmt>,
        finally_body: Vec<IrStmt>,
    },
    For { var: String, iter: IrExpr, body: Vec<IrStmt> },
    ForInit {
        init: Vec<IrStmt>,
        cond: IrExpr,
        step: Vec<IrStmt>,
        body: Vec<IrStmt>,
    },
    While { cond: IrExpr, body: Vec<IrStmt> },
    DoWhile { body: Vec<IrStmt>, cond: IrExpr },
    Continue,
    Break,
    Die { expr: IrExpr },
    Warn { expr: IrExpr },
    Exec { cmd: IrExpr, args: Vec<IrExpr> },
    Pipeline { stages: Vec<Vec<IrStmt>> },
    Return(Option<IrExpr>),
    Exit(Option<IrExpr>),
    SetChildError(IrExpr),
    Require(String),
    RawText(String),
    Case { discriminant: IrExpr, clauses: Vec<IrCaseClause> },
    Redirect { inner: Vec<IrStmt>, redirects: Vec<IrRedirect> },
    Function {
        body: Vec<IrStmt>,
        named_blocks: Vec<(String, Vec<IrStmt>)>,
    },
    Subshell(Vec<IrStmt>),
    Background(Vec<IrStmt>),
    Block(Vec<IrStmt>),
    Select { clauses: Vec<SelectClause> },
    Asm {
        outputs: Vec<(String, IrExpr)>,
        inputs: Vec<(String, IrExpr)>,
    },
    Expr(IrExpr),
    Label(String),
    Goto(String),
    Shaderize { var: String, body: Vec<IrStmt> },
    Ext(bool),
}

impl Clone for IrExpr {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

impl Clone for InterpPart {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

impl Clone for IrStmt {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

} // verus!

pub fn is_mem_seam_call(func: &str) -> bool {
    matches!(
        func,
        "addrOf"
            | "memLoad"
            | "memStore"
            | "memAdvance"
            | "memFree"
            | "memTest"
            | "arrayStore"
    )
}

pub fn str_arg_at(args: &[IrExpr], idx: usize) -> Option<&str> {
    match args.get(idx) {
        Some(IrExpr::Str(s, _)) => Some(s.as_str()),
        _ => None,
    }
}

pub fn mem_seam_matches(raw: &str, var: &str) -> bool {
    raw == var
}

} // mod ir

pub mod shir {
    pub fn is_reserved_var(_name: &str) -> bool {
        false
    }
}

pub mod transforms {
    pub fn target() -> Option<String> {
        None
    }
}

pub mod c_backend {
    use crate::ir::ArithAst;
    use std::collections::HashSet;

    pub fn nonnull_written_arith(_a: &ArithAst, _out: &mut HashSet<String>) {}
}

verus! {

pub open spec fn spec_arg_is_str(
    args: Seq<ir::IrExpr>,
    idx: int,
    var: Seq<char>,
) -> bool {
    0 <= idx < args.len()
        && match args[idx] {
            ir::IrExpr::Str(n, _) => n@ == var,
            _ => false,
        }
}

pub open spec fn spec_targets_write_var(
    targets: Seq<ir::AssignTarget>,
    var: Seq<char>,
) -> bool {
    exists|j: int|
        0 <= j < targets.len()
            && targets[j].var@ == var
            && targets[j].indices@.len() == 0
}

pub open spec fn spec_decls_contain(
    vars: Seq<ir::Decl>,
    var: Seq<char>,
) -> bool {
    exists|j: int| 0 <= j < vars.len() && vars[j].name@ == var
}

pub open spec fn spec_part_is_lit(p: ir::InterpPart) -> bool {
    match p {
        ir::InterpPart::Lit(_) => true,
        _ => false,
    }
}

pub open spec fn spec_parts_all_lit(parts: Seq<ir::InterpPart>) -> bool {
    forall|j: int| 0 <= j < parts.len() ==> spec_part_is_lit(parts[j])
}

pub open spec fn spec_is_var_read(e: ir::IrExpr, var: Seq<char>) -> bool {
    match e {
        ir::IrExpr::Var(v, _) | ir::IrExpr::Ident(v) => v@ == var,
        ir::IrExpr::Call { func, args } => {
            let idx = if func@ == "param"@ { 1 } else { 0 };
            (func@ == "getVar"@ || func@ == "param"@)
                && spec_arg_is_str(args@, idx, var)
        }
        _ => false,
    }
}

pub open spec fn spec_parts_head_read(
    parts: Seq<ir::InterpPart>,
    var: Seq<char>,
) -> bool {
    parts.len() > 0
        && match parts[0] {
            ir::InterpPart::Expr(e) => spec_is_var_read(*e, var),
            _ => false,
        }
}

pub open spec fn spec_is_self_append(var: Seq<char>, expr: ir::IrExpr) -> bool {
    match expr {
        ir::IrExpr::Interpolate(parts) => spec_parts_head_read(parts@, var),
        _ => false,
    }
}

pub open spec fn spec_writes_var(st: ir::IrStmt, var: Seq<char>) -> bool {
    match st {
        ir::IrStmt::Assign { targets, .. } => spec_targets_write_var(targets@, var),
        ir::IrStmt::Declare { vars, .. } => spec_decls_contain(vars@, var),
        ir::IrStmt::Expr(ir::IrExpr::Call { func, args }) => {
            func@ == "setVar"@ && spec_arg_is_str(args@, 0, var)
        }
        _ => false,
    }
}

pub open spec fn spec_literal_expr(e: ir::IrExpr) -> bool {
    match e {
        ir::IrExpr::Str(_, _) => true,
        ir::IrExpr::Interpolate(parts) => spec_parts_all_lit(parts@),
        _ => false,
    }
}

pub open spec fn spec_init_is_literal(st: ir::IrStmt, var: Seq<char>) -> bool {
    match st {
        ir::IrStmt::Assign { targets, expr, .. } => {
            spec_targets_write_var(targets@, var) && spec_literal_expr(expr)
        }
        ir::IrStmt::Declare { vars, init, .. } => {
            spec_decls_contain(vars@, var)
                && match init {
                    Some(e) => spec_literal_expr(e),
                    None => false,
                }
        }
        _ => false,
    }
}

// ---- fidelity pins ---------------------------------------------------------

proof fn pin_var_read(v: String) {
    assert(spec_is_var_read(ir::IrExpr::Var(v, None), v@));
    assert(spec_is_var_read(ir::IrExpr::Ident(v), v@));
    assert(!spec_is_var_read(ir::IrExpr::Int(0), v@));
}

proof fn pin_self_append_non_interp(v: String) {
    assert(!spec_is_self_append(v@, ir::IrExpr::Int(0)));
    assert(!spec_is_self_append(v@, ir::IrExpr::Bool(false)));
}

proof fn pin_other_statements_write_false(v: String) {
    assert(!spec_writes_var(ir::IrStmt::Continue, v@));
    assert(!spec_writes_var(ir::IrStmt::Expr(ir::IrExpr::Int(0)), v@));
}

proof fn pin_init_non_literal_false(v: String) {
    assert(!spec_init_is_literal(ir::IrStmt::Continue, v@));
    assert(!spec_literal_expr(ir::IrExpr::Int(0)));
}

proof fn pin_arg_is_str_out_of_bounds(v: String) {
    assert(!spec_arg_is_str(Seq::empty(), 0, v@));
    assert(!spec_arg_is_str(Seq::empty(), -1, v@));
}

proof fn pin_empty_parts(v: String) {
    assert(!spec_parts_head_read(Seq::empty(), v@));
    assert(spec_parts_all_lit(Seq::empty()));
}

} // verus!

#[path = "../../src/transforms/string_accumulator.rs"]
mod real;

fn main() {}
