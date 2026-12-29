// REAL-CODE PROOF of `src/shir_passes/split_inplace.rs` — the shipped pass
// file is compiled into this proof crate with `#[path = ...]` and its real
// `is_ident_start`, `is_ident_cont`, `is_ident`, `is_plain_mutable_name`,
// `split_source_arg`, `delim_from`, `split_inplace_eligible`,
// `contains_str` and `words_have_allexport` bodies carry
// `#[cfg_attr(verus_only, verus_spec(...))]` contracts.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs, `proof!` blocks and `vstd` imports in the shipped file are
//     erased under the normal build.
//   * The `ir` and `shir_nodes` modules below are STUBS of the real IR and
//     extension-node surfaces this pass file touches.
//   * The std-collection read/write walkers (`push_dollar_refs`,
//     `push_text_refs`, `word_write`, `command_writes`, `call_command`,
//     `expr_rw`, `arith_rw`, `stmt_rw`), the exported-name set scan and
//     `transform`'s loop are not verified here; the proof covers the pure
//     decision logic the census and rewrite gate feed.
//
// PROVED (for every name/string, IR node and candidate flags):
//   * `is_ident_start(c)` / `is_ident_cont(c)` follow the ASCII identifier
//     character classes (specs `spec_is_ident_start` / `spec_is_ident_cont`).
//   * `is_ident(s)` is true iff `s` is non-empty, starts with an identifier
//     start character, and every following character is an identifier
//     continuation character (spec `spec_is_ident`).
//   * `is_plain_mutable_name(x)` is exactly `is_ident(x)`.
//   * `split_source_arg(args)` returns `Some(y)` iff the first argument is
//     `Var(y)`, `Ident(y)`, or `Call{getVar, [Str(y, _), ..]}`; every other
//     shape returns `None` (spec `spec_split_source_arg`).
//   * `delim_from(args)` returns the second argument when it is a string
//     literal, else one space (spec `spec_delim_from`).
//   * `split_inplace_eligible(...)` is the source's nine-way conjunction:
//     one loop read, a store elsewhere, no loop write, no later read,
//     words outlive, no function read/write/wild, not exported
//     (spec `spec_split_inplace_eligible`).
//   * `words_have_allexport(args)` is true iff some word argument is a
//     `Str` whose text contains `allexport` (specs
//     `spec_arg_has_allexport` / `spec_words_have_allexport`); the string
//     contains test is the external `spec_contains_str`.
//
// SOURCE EDITS (semantics-preserving):
//   * `is_ident` scans collected chars with an index loop instead of
//     `chars().next().is_some_and` + `chars().all`; same ASCII classes.
//   * the split-source argument match is extracted into
//     `split_source_arg`; the old `getVar` guard and inner match both
//     return `continue`/`None` for a non-string first argument.
//   * the eligibility conjunction is extracted into
//     `split_inplace_eligible` with the same operands.
//   * `words_have_allexport` is moved out of `export_allexports` and
//     written as an index loop over `contains_str`; same any-word test.
//
// TRUSTED BOUNDARY (not proved here):
//   * `spec_contains_str` is uninterpreted (the `str::contains` behind
//     `contains_str`);
//   * the vstd specs for String/str/Vec/char primitives;
//   * the stub `ir` / `shir_nodes` types stand for the real IR and node
//     types;
//   * the census walkers, the exported-name set scan and the rewrite loop
//     are outside this proof slice; semantic soundness of the in-place
//     licence is the standalone model's law in
//     `proofs/verus/split_inplace.rs`, not re-proved here.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/split_inplace_real.rs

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

pub struct ExtExpr {
    pub text: crate::ir::IrExpr,
    pub delim: String,
    pub is_regex: bool,
    pub in_place: bool,
}

impl ExtExpr {
    pub fn children(&self) -> Vec<&crate::ir::IrExpr> {
        Vec::new()
    }
}

pub type Split = ExtExpr;

pub struct ExtNode;

impl ExtNode {
    pub fn children(&self) -> Vec<&crate::ir::IrStmt> {
        Vec::new()
    }
}

} // verus!
}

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
    Num(i64),
    Sizeof(Box<ArithAst>),
    Var(String),
    Ident(String),
    Index { var: String, key: Box<ArithAst> },
    Bin { lhs: Box<ArithAst>, rhs: Box<ArithAst> },
    Un { arg: Box<ArithAst> },
    Cond { test: Box<ArithAst>, then: Box<ArithAst>, else_: Box<ArithAst> },
    Assign { var: String, rhs: Box<ArithAst> },
    IncDec { var: String },
    Cast { arg: Box<ArithAst> },
}

pub enum IrExpr {
    Int(i64),
    Bool(bool),
    Range { start: i64, end: i64 },
    Str(String, StrStyle),
    RawExpr(String),
    Var(String, Option<String>),
    Ident(String),
    Index { var: String, key: Box<IrExpr> },
    BinOp { lhs: Box<IrExpr>, rhs: Box<IrExpr> },
    Call { func: String, args: Vec<IrExpr> },
    MethodCall { obj: Box<IrExpr>, method: String, args: Vec<IrExpr> },
    Ternary { cond: Box<IrExpr>, then: Box<IrExpr>, else_: Box<IrExpr> },
    DefinedOr { expr: Box<IrExpr>, default: Box<IrExpr> },
    Interpolate(Vec<InterpPart>),
    Capture { expr: Box<IrExpr> },
    Regex { pattern: String, flags: String },
    Arrow(Vec<IrStmt>),
    Array(Vec<IrExpr>),
    ArrayComp {
        var: String,
        iter: Box<IrExpr>,
        elem: Box<IrExpr>,
        cond: Option<Box<IrExpr>>,
    },
    Lambda { params: Vec<String>, body: Vec<IrStmt> },
    Arith(Box<ArithAst>, Option<String>),
    Json(String),
    Object(String),
    Splice(Box<IrExpr>),
    Ext(Box<crate::shir_nodes::ExtExpr>),
}

pub struct AssignTarget {
    pub var: String,
    pub indices: Vec<IrExpr>,
}

pub struct Decl {
    pub name: String,
}

pub struct AsmSpec;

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

pub struct TryExcept {
    pub match_expr: Option<IrExpr>,
    pub as_name: Option<String>,
    pub body: Vec<IrStmt>,
}

pub struct RedirectSpec {
    pub target: IrExpr,
}

pub enum IrStmt {
    Ext(Box<crate::shir_nodes::ExtNode>),
    Output { value: IrExpr, target: Option<String> },
    WriteFile { path: IrExpr, content: IrExpr },
    Assign { targets: Vec<AssignTarget>, expr: IrExpr, asm: Option<AsmSpec> },
    Declare { vars: Vec<Decl>, init: Option<IrExpr> },
    DeclareArray { var: String, elements: Vec<IrExpr> },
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
    ForInit { init: Vec<IrStmt>, cond: IrExpr, step: Vec<IrStmt>, body: Vec<IrStmt> },
    Continue,
    Break,
    While { cond: IrExpr, body: Vec<IrStmt> },
    DoWhile { body: Vec<IrStmt>, cond: IrExpr },
    Die { expr: IrExpr },
    Warn { expr: IrExpr },
    Exec {
        cmd: IrExpr,
        args: Vec<IrExpr>,
        capture: Option<String>,
        redirects: Vec<IrExpr>,
        env: Vec<(String, IrExpr)>,
    },
    Pipeline {
        stages: Vec<Vec<IrStmt>>,
        last_output: Option<String>,
        capture: Option<String>,
        cmd_str: Option<String>,
    },
    Return(Option<IrExpr>),
    Exit(Option<IrExpr>),
    SetChildError(IrExpr),
    Require(String),
    RawText(String),
    Case { discriminant: IrExpr, clauses: Vec<IrCaseClause> },
    Redirect { inner: Vec<IrStmt>, redirects: Vec<RedirectSpec> },
    Function {
        name: String,
        params: Vec<String>,
        body: Vec<IrStmt>,
        named_blocks: Vec<(String, Vec<IrStmt>)>,
    },
    Subshell(Vec<IrStmt>),
    Background(Vec<IrStmt>),
    Block(Vec<IrStmt>),
    Select { clauses: Vec<SelectClause> },
    Asm { text: String },
    Expr(IrExpr),
    Label(String),
    Goto(String),
    Shaderize { var: String, body: Vec<IrStmt> },
}

} // verus!
}

verus! {

pub open spec fn spec_is_ident_start(c: char) -> bool {
    ('a' <= c && c <= 'z') || ('A' <= c && c <= 'Z') || c == '_'
}

pub open spec fn spec_is_ident_cont(c: char) -> bool {
    spec_is_ident_start(c) || ('0' <= c && c <= '9')
}

pub open spec fn spec_is_ident(s: Seq<char>) -> bool {
    s.len() > 0
        && spec_is_ident_start(s[0])
        && forall|j: int| 1 <= j < s.len() ==> spec_is_ident_cont(s[j])
}

pub open spec fn spec_split_source_arg(args: Seq<ir::IrExpr>) -> Option<Seq<char>> {
    if args.len() == 0 {
        None
    } else {
        let first = args[0];
        match first {
            ir::IrExpr::Var(v, _) => Some(v@),
            ir::IrExpr::Ident(v) => Some(v@),
            ir::IrExpr::Call { func, args: ca } => {
                if func@ == "getVar"@ {
                    if ca@.len() > 0 {
                        let c0 = ca@[0];
                        match c0 {
                            ir::IrExpr::Str(nm, _) => Some(nm@),
                            _ => None,
                        }
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
            _ => None,
        }
    }
}

pub open spec fn spec_delim_from(args: Seq<ir::IrExpr>) -> Seq<char> {
    if args.len() > 1 {
        let a1 = args[1];
        match a1 {
            ir::IrExpr::Str(d, _) => d@,
            _ => " "@,
        }
    } else {
        " "@
    }
}

pub open spec fn spec_split_inplace_eligible(
    cnt_i: usize,
    wrote_elsewhere: bool,
    wrote_i: bool,
    later: bool,
    words_outlive: bool,
    fn_read: bool,
    fn_write: bool,
    fn_wild: bool,
    exported: bool,
) -> bool {
    cnt_i == 1
        && wrote_elsewhere
        && !wrote_i
        && !later
        && words_outlive
        && !fn_read
        && !fn_write
        && !fn_wild
        && !exported
}

pub uninterp spec fn spec_contains_str(s: Seq<char>, needle: Seq<char>) -> bool;

pub open spec fn spec_arg_has_allexport(e: ir::IrExpr) -> bool {
    match e {
        ir::IrExpr::Str(w, _) => spec_contains_str(w@, "allexport"@),
        _ => false,
    }
}

pub open spec fn spec_words_have_allexport(args: Seq<ir::IrExpr>) -> bool {
    exists|i: int| 0 <= i < args.len() && spec_arg_has_allexport(args[i])
}

// ---- fidelity pins (mirror the pass's pure decision shapes) ---------------

proof fn pin_ident_plain() {
    assert(spec_is_ident_start('y'));
    assert(spec_is_ident_start('_'));
    assert(spec_is_ident_cont('7'));
    assert(spec_is_ident(seq!['y']));
    assert(spec_is_ident(seq!['_', 'a', '1']));
    assert(!spec_is_ident(seq![]));
    assert(!spec_is_ident(seq!['1', 'a']));
    assert(!spec_is_ident(seq!['a', '-', 'b']));
    assert(!spec_is_ident(seq!['$', 'y']));
}

proof fn pin_source_empty() {
    assert(spec_split_source_arg(Seq::empty()).is_none());
    let non_str: Seq<ir::IrExpr> = Seq::empty().push(ir::IrExpr::Int(0));
    assert(spec_split_source_arg(non_str).is_none());
}

proof fn pin_source_var(v: String)
    requires v@ == "y"@,
{
    let e = ir::IrExpr::Var(v, None);
    let args = Seq::empty().push(e);
    assert(spec_split_source_arg(args) == Some("y"@));
}

proof fn pin_source_ident(v: String)
    requires v@ == "y"@,
{
    let e = ir::IrExpr::Ident(v);
    let args = Seq::empty().push(e);
    assert(spec_split_source_arg(args) == Some("y"@));
}

proof fn pin_source_getvar(func: String, ca: Vec<ir::IrExpr>)
    requires
        func@ == "getVar"@,
        ca@.len() == 1,
        match ca@[0] {
            ir::IrExpr::Str(nm, _) => nm@ == "y"@,
            _ => false,
        },
{
    let e = ir::IrExpr::Call { func, args: ca };
    let args = Seq::empty().push(e);
    assert(spec_split_source_arg(args) == Some("y"@));
}

proof fn pin_delim_literal(d: String)
    requires d@ == "-"@,
{
    let args: Seq<ir::IrExpr> = Seq::empty()
        .push(ir::IrExpr::Int(0))
        .push(ir::IrExpr::Str(d, ir::StrStyle::DoubleQuoted));
    assert(spec_delim_from(args) == "-"@);
}

proof fn pin_delim_missing() {
    let args: Seq<ir::IrExpr> = Seq::empty().push(ir::IrExpr::Int(0));
    assert(spec_delim_from(args) == " "@);
    assert(spec_delim_from(Seq::empty()) == " "@);
}

proof fn pin_eligible_clean() {
    assert(spec_split_inplace_eligible(1, true, false, false, true, false, false, false, false));
}

proof fn pin_ineligible_each_cause() {
    assert(!spec_split_inplace_eligible(2, true, false, false, true, false, false, false, false));
    assert(!spec_split_inplace_eligible(0, true, false, false, true, false, false, false, false));
    assert(!spec_split_inplace_eligible(1, false, false, false, true, false, false, false, false));
    assert(!spec_split_inplace_eligible(1, true, true, false, true, false, false, false, false));
    assert(!spec_split_inplace_eligible(1, true, false, true, true, false, false, false, false));
    assert(!spec_split_inplace_eligible(1, true, false, false, false, false, false, false, false));
    assert(!spec_split_inplace_eligible(1, true, false, false, true, true, false, false, false));
    assert(!spec_split_inplace_eligible(1, true, false, false, true, false, true, false, false));
    assert(!spec_split_inplace_eligible(1, true, false, false, true, false, false, true, false));
    assert(!spec_split_inplace_eligible(1, true, false, false, true, false, false, false, true));
}

proof fn pin_allexport_detected(w: String)
    requires spec_contains_str(w@, "allexport"@),
    ensures spec_words_have_allexport(Seq::empty().push(ir::IrExpr::Str(w, ir::StrStyle::DoubleQuoted))),
{
    assert(spec_arg_has_allexport(Seq::empty().push(ir::IrExpr::Str(w, ir::StrStyle::DoubleQuoted))[0]));
}

proof fn pin_allexport_only_strings() {
    let none: Seq<ir::IrExpr> = Seq::empty().push(ir::IrExpr::Int(0));
    assert(!spec_words_have_allexport(none));
    assert(!spec_words_have_allexport(Seq::empty()));
}

} // verus!

#[path = "../../src/shir_passes/split_inplace.rs"]
mod real;

fn main() {}
