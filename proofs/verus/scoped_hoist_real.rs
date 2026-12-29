// REAL-CODE PROOF of `src/shir_passes/scoped_hoist.rs` — the shipped pass
// file is compiled into this proof crate with `#[path = ...]` and its real
// `pure_value`, `all_lit`, `ident_word`, `has_double_underscore`,
// `first_is_upper` and `plain_name` bodies carry
// `#[cfg_attr(verus_only, verus_spec(...))]` contracts.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs, `proof!` blocks and `vstd` imports in the shipped file are
//     erased under the normal build.
//   * The `ir` module below is a STUB of `src/ir.rs` carrying only the node
//     surface this pass file touches. It abstracts the real IR types.
//   * The HashMap census (`census`, `walk_stmt`, `walk_expr`,
//     `mentioned_names`, `mentions_name`), the eligibility filter in `run`
//     and the statement rewrite loop use std collections and the IR walker
//     and are not verified here. The proof covers the pure value-shape and
//     name-shape decisions that filter and rewrite feed on.
//
// PROVED (for every IR expression and every string):
//   * `pure_value(e)` is true exactly for `Str`/`Int`/`Bool`, `Var`/`Ident`,
//     and an `Interpolate` whose every part is `Lit` (spec
//     `spec_pure_value`); `all_lit(parts)` is that every-part-literal test
//     (spec `spec_all_lit`).
//   * `ident_word(w)` is true iff `w` is non-empty, starts with an ASCII
//     letter or `_`, and every later byte is an ASCII alphanumeric or `_`
//     (spec `spec_ident_word`); the ASCII byte ranges are the source's
//     `is_ascii_alphabetic`/`is_ascii_alphanumeric` tests.
//   * `has_double_underscore(n)` is true iff `n` starts with `"__"`
//     (spec `spec_double_underscore`).
//   * `first_is_upper(n)` is true iff `n` starts with an ASCII uppercase
//     letter (spec `spec_first_upper_b`).
//   * `plain_name(n)` is `ident_word(n) && !has_double_underscore(n) &&
//     !first_is_upper(n)` (spec `spec_plain_name`).
//   * Fidelity pins mirror the pass's basic value and name shapes.
//
// SOURCE EDITS (semantics-preserving):
//   * `pure_value`'s `Interpolate` arm calls the extracted `all_lit`, an
//     explicit index loop over the parts instead of `iter().all(..)` (same
//     true/false answer; empty parts still true).
//   * `ident_word` scans the UTF-8 bytes with explicit ASCII range tests
//     instead of `chars()` iterators; any non-ASCII byte fails both, so the
//     answer is unchanged.
//   * `plain_name`'s `starts_with("__")` and first-char uppercase test are
//     extracted into `has_double_underscore` and `first_is_upper`.
//
// TRUSTED BOUNDARY (not proved here):
//   * the vstd specs for String/str/slice/Vec/Box primitives;
//   * the stub `ir` types stand for the real `IrExpr`/`IrStmt`/`IrProgram`;
//   * the HashMap census walk, the eligibility filter and the rewrite loop
//     in `run` are outside this proof slice; the standalone model's laws in
//     `proofs/verus/scoped_hoist.rs` are the separate semantic contract.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/scoped_hoist_real.rs

#![feature(proc_macro_hygiene)]
#![allow(unused, dead_code)]
#[cfg(verus_only)]
use vstd::prelude::*;
#[cfg(verus_only)]
use vstd::string::*;

pub mod ir {
#[cfg(verus_only)]
use vstd::prelude::*;
#[cfg(verus_only)]
use vstd::string::*;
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
pub enum IrExpr {
    Str(String, StrStyle),
    Int(i64),
    Bool(bool),
    Var(String, Option<String>),
    Ident(String),
    Call { func: String, args: Vec<IrExpr> },
    Interpolate(Vec<InterpPart>),
    Array(Vec<IrExpr>),
    Arrow(Vec<IrStmt>),
    Ext(ExtExpr),
}

impl Clone for IrExpr {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

#[derive(Debug)]
pub struct AssignTarget {
    pub var: String,
    pub sigil: Option<String>,
    pub indices: Vec<IrExpr>,
}

#[derive(Debug)]
pub struct Decl {
    pub name: String,
    pub sigil: Option<String>,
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
pub struct IrRedirect {
    pub target: IrExpr,
}

#[derive(Debug)]
pub struct IrSub {
    pub body: Vec<IrStmt>,
}

#[derive(Debug)]
pub struct IrProgram {
    pub stmts: Vec<IrStmt>,
    pub subs: Vec<IrSub>,
}

#[derive(Debug)]
pub enum IrStmt {
    Function {
        body: Vec<IrStmt>,
        named_blocks: Vec<(String, Vec<IrStmt>)>,
    },
    Assign {
        targets: Vec<AssignTarget>,
        expr: IrExpr,
    },
    Declare {
        vars: Vec<Decl>,
        init: Option<IrExpr>,
        local: bool,
    },
    DeclareArray {
        var: String,
        elements: Vec<IrExpr>,
    },
    If {
        cond: IrExpr,
        then: Vec<IrStmt>,
        elsifs: Vec<(IrExpr, Vec<IrStmt>)>,
        else_: Vec<IrStmt>,
    },
    While {
        cond: IrExpr,
        body: Vec<IrStmt>,
    },
    DoWhile {
        body: Vec<IrStmt>,
        cond: IrExpr,
        until: bool,
    },
    For {
        var: String,
        iter: IrExpr,
        body: Vec<IrStmt>,
    },
    ForInit {
        init: Vec<IrStmt>,
        cond: IrExpr,
        step: Vec<IrStmt>,
        body: Vec<IrStmt>,
    },
    Block(Vec<IrStmt>),
    Subshell(Vec<IrStmt>),
    Background(Vec<IrStmt>),
    Try {
        body: Vec<IrStmt>,
        excepts: Vec<TryExcept>,
        else_body: Vec<IrStmt>,
        finally_body: Vec<IrStmt>,
    },
    Case {
        discriminant: IrExpr,
        clauses: Vec<IrCaseClause>,
    },
    Redirect {
        inner: Vec<IrStmt>,
        redirects: Vec<IrRedirect>,
    },
    Output {
        value: IrExpr,
        newline: bool,
        target: Option<String>,
    },
    Die {
        expr: IrExpr,
        carp: bool,
    },
    Warn {
        expr: IrExpr,
        carp: bool,
    },
    SetChildError(IrExpr),
    WriteFile {
        path: IrExpr,
        content: IrExpr,
        append: bool,
    },
    Exec {
        cmd: IrExpr,
        args: Vec<IrExpr>,
        redirects: Vec<IrExpr>,
        env: Vec<(String, IrExpr)>,
    },
    Pipeline {
        stages: Vec<Vec<IrStmt>>,
        capture: Option<String>,
    },
    Return(Option<IrExpr>),
    Exit(Option<IrExpr>),
    Expr(IrExpr),
    Ext(ExtStmt),
}

impl Clone for AssignTarget {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

#[derive(Debug)]
pub struct ExtStmt;

impl ExtStmt {
    #[verifier::external_body]
    pub fn children(&self) -> Vec<&IrStmt> {
        unimplemented!()
    }
}

#[derive(Debug)]
pub struct ExtExpr;

impl ExtExpr {
    #[verifier::external_body]
    pub fn children(&self) -> Vec<&IrExpr> {
        unimplemented!()
    }
}

} // verus!

pub fn is_mem_seam_call(_func: &str) -> bool {
    false
}

pub fn str_arg_at(_args: &[IrExpr], _idx: usize) -> Option<&str> {
    None
}

pub fn mem_seam_target(raw: &str) -> (&str, &str) {
    (raw, raw)
}

} // ir

pub trait Transform: Sync {
    fn name(&self) -> &'static str;
    fn run(&self, prog: &mut crate::ir::IrProgram, ctx: &PassContext);
}

#[derive(Default)]
pub struct PassContext;

verus! {

pub open spec fn spec_is_lit(p: ir::InterpPart) -> bool {
    match p {
        ir::InterpPart::Lit(_) => true,
        _ => false,
    }
}

pub open spec fn spec_all_lit(parts: Seq<ir::InterpPart>) -> bool {
    forall|j: int| 0 <= j < parts.len() ==> spec_is_lit(parts[j])
}

pub open spec fn spec_pure_value(e: ir::IrExpr) -> bool {
    match e {
        ir::IrExpr::Str(_, _) | ir::IrExpr::Int(_) | ir::IrExpr::Bool(_) => true,
        ir::IrExpr::Var(_, _) | ir::IrExpr::Ident(_) => true,
        ir::IrExpr::Interpolate(parts) => spec_all_lit(parts@),
        _ => false,
    }
}

pub open spec fn spec_ident_start_b(c: u8) -> bool {
    (b'a' <= c && c <= b'z') || (b'A' <= c && c <= b'Z') || c == b'_'
}

pub open spec fn spec_ident_cont_b(c: u8) -> bool {
    spec_ident_start_b(c) || (b'0' <= c && c <= b'9')
}

pub open spec fn spec_ident_word(s: Seq<u8>) -> bool {
    s.len() > 0 && spec_ident_start_b(s[0])
        && forall|j: int| 1 <= j < s.len() ==> spec_ident_cont_b(s[j])
}

pub open spec fn spec_double_underscore(s: Seq<u8>) -> bool {
    s.len() >= 2 && s[0] == b'_' && s[1] == b'_'
}

pub open spec fn spec_first_upper_b(s: Seq<u8>) -> bool {
    s.len() > 0 && s[0] >= b'A' && s[0] <= b'Z'
}

pub open spec fn spec_plain_name(s: Seq<u8>) -> bool {
    spec_ident_word(s) && !spec_double_underscore(s) && !spec_first_upper_b(s)
}

// ---- fidelity pins (mirror the real pass's pure decision shapes) ----------

proof fn pin_pure_literal(s: String, st: ir::StrStyle)
    ensures spec_pure_value(ir::IrExpr::Str(s, st)),
{
}

proof fn pin_pure_read(s: String, sigil: Option<String>)
    ensures
        spec_pure_value(ir::IrExpr::Var(s, sigil)),
        spec_pure_value(ir::IrExpr::Ident(s)),
{
}

proof fn pin_pure_other_true()
    ensures
        spec_pure_value(ir::IrExpr::Int(0)),
        spec_pure_value(ir::IrExpr::Bool(true)),
{
}

proof fn pin_pure_interpolate_lit_only(parts: Vec<ir::InterpPart>)
    requires
        forall|j: int| 0 <= j < parts@.len() ==> spec_is_lit(parts@[j]),
    ensures
        spec_pure_value(ir::IrExpr::Interpolate(parts)),
{
    assert(spec_all_lit(parts@));
}

proof fn pin_pure_interpolate_with_expr_is_not_pure(parts: Vec<ir::InterpPart>, k: int)
    requires
        0 <= k < parts@.len(),
        !spec_is_lit(parts@[k]),
    ensures
        !spec_pure_value(ir::IrExpr::Interpolate(parts)),
{
    assert(!spec_all_lit(parts@));
}

proof fn pin_ident_word_good()
    ensures
        spec_ident_word(seq![b'a', b'1', b'_']),
        spec_ident_word(seq![b'_']),
        spec_ident_word(seq![b'Z']),
{
}

proof fn pin_ident_word_bad()
    ensures
        !spec_ident_word(seq![]),
        !spec_ident_word(seq![b'1', b'a']),
        !spec_ident_word(seq![b'a', b'-', b'b']),
        !spec_ident_word(seq![0x80u8, b'a']),
{
}

proof fn pin_double_underscore()
    ensures
        spec_double_underscore(seq![b'_', b'_']),
        spec_double_underscore(seq![b'_', b'_', b'x']),
        !spec_double_underscore(seq![b'_']),
        !spec_double_underscore(seq![b'x', b'_', b'_']),
{
}

proof fn pin_first_upper()
    ensures
        spec_first_upper_b(seq![b'A']),
        spec_first_upper_b(seq![b'Z', b'a']),
        !spec_first_upper_b(seq![]),
        !spec_first_upper_b(seq![b'a']),
        !spec_first_upper_b(seq![b'_', b'A']),
{
}

proof fn pin_plain_name()
    ensures
        spec_plain_name(seq![b's']),
        spec_plain_name(seq![b'_', b'a']),
        !spec_plain_name(seq![b'_', b'_', b'x']),
        !spec_plain_name(seq![b'H', b'o', b'm', b'e']),
        !spec_plain_name(seq![b'1']),
{
}

} // verus!

#[path = "../../src/shir_passes/scoped_hoist.rs"]
mod real;

fn main() {}
