// REAL-CODE PROOF of `src/transforms/f32_narrow.rs` — the shipped pass file
// is compiled into this proof crate with `#[path = ...]` and its real
// `operand_exact`, `combine_dom`, `form_ok`, `combine_nonlit_exact`, `join`,
// `classify_rhs` and `FVal` lattice constructors carry
// `#[cfg_attr(verus_only, verus_spec(...))]` contracts.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs and `vstd` imports in the shipped file are erased under the
//     normal build.
//   * The `ir` module below is a STUB of `src/ir.rs` carrying only the node
//     surface this transform file touches. It abstracts the real IR types.
//   * The HashMap/HashSet definition walkers, the arith-string parser and the
//     per-process verdict cache are not verified here. The proof covers the
//     pure decision logic the analysis feeds: the per-definition lattice
//     join, the operand exactness rule, the exactness-preserving form table,
//     the non-literal combine rule, the branch join and the RHS classifier.
//
// PROVED (for every IrExpr / FVal / operand string):
//   * `FVal::unknown()` constructs the Unknown/inexact/no-constant lattice
//     value; `FVal::int_val()` constructs Int/inexact/no-constant.
//   * `operand_exact(v)` is true exactly for a Float value marked exact, or
//     an Int value with a constant that passes `spec_f32_exact`; Unknown is
//     never exact (spec `spec_operand_exact`).
//   * `combine_dom(l, r)` follows the source domain rule: Float wins, else
//     Unknown if either side is Unknown, else Int (spec
//     `spec_combine_dom_kind`).
//   * `form_ok(op, l, r)` accepts exactly the four exactness-preserving
//     forms: `+` with a zero side, `-` with a zero right side, `*` with a
//     zero or ±1 side, `/` with a ±1 right side; every other op refuses
//     (including `%`, `//`, `**`).
//   * `combine_nonlit_exact` is the conjunction of both operands' exactness
//     and `form_ok`.
//   * `join(a, b)` follows the source branch-join table: Float+Float keeps
//     both domains and conjoins exactness with no constant; Int+Int gives
//     int_val; every mixed pair gives unknown.
//   * `classify_rhs(e)` follows the source classification table exactly:
//     integer-literal Str -> Int; `getVar("<str>")` and Var -> Copy with the
//     same name; Arith/Ternary/DefinedOr (and non-getVar Call) -> Expr; every
//     other shape -> Other (spec `spec_classify_rhs`).
//
// SOURCE EDITS (semantics-preserving):
//   * the domain join is extracted into `combine_dom`; the exactness table
//     into `form_ok`; the non-literal conjunction into
//     `combine_nonlit_exact`; `combine` calls them with the same operands.
//   * `operand_exact`'s `map(...).unwrap_or(false)` is written as an explicit
//     `match` on the constant.
//   * `classify_rhs` uses `func.as_str() == "getVar"` and checks
//     `args.is_empty()` before indexing `&args[0]`; same shapes and results.
//   * `Dom`, `FVal` (and its fields) and `Rhs` are `pub(crate)` so the proof
//     crate can name them in specs.
//
// TRUSTED BOUNDARY (not proved here):
//   * `f32_exact`, `is_zero`, `is_one` and `is_int_literal_str` are
//     `external_body`: Rust float casts / float comparison and Unicode
//     `trim` are not modelled, so `spec_f32_exact`, `spec_is_zero`,
//     `spec_is_one` and `spec_is_int_literal_str` are assumed.
//   * the vstd specs for String/Vec/slice primitives;
//   * the stub `ir` types stand for the real `IrExpr`/`IrStmt`/`ArithAst`;
//   * the analysis walkers, parser and cache are outside this proof;
//   * semantic soundness of binary32 narrowing is the standalone model's
//     `verdict_is_exact` law in `proofs/verus/f32_narrow.rs`, not re-proved
//     here.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/f32_narrow_real.rs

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
    Num(i64),
    Var(String),
    Ident(String),
    Index { var: String, key: Box<ArithAst> },
    Bin { op: String, lhs: Box<ArithAst>, rhs: Box<ArithAst> },
    Un { op: String, arg: Box<ArithAst> },
    Cond { test: Box<ArithAst>, then: Box<ArithAst>, else_: Box<ArithAst> },
}

#[derive(Debug)]
pub enum IrExpr {
    Int(i64),
    Str(String, StrStyle),
    Var(String, Option<String>),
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
    ArrayComp {
        var: String,
        iter: Box<IrExpr>,
        elem: Box<IrExpr>,
        cond: Option<Box<IrExpr>>,
    },
    Lambda { params: Vec<String>, body: Vec<IrStmt> },
    Arith(Box<ArithAst>, Option<String>),
    Object(Vec<(String, IrExpr)>),
    Splice(Box<IrExpr>),
    Other,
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
}

#[derive(Debug)]
pub struct IrCaseClause {
    pub patterns: Vec<String>,
    pub body: Vec<IrStmt>,
}

#[derive(Debug)]
pub struct TryExcept {
    pub match_expr: Option<IrExpr>,
    pub as_name: Option<String>,
    pub body: Vec<IrStmt>,
}

#[derive(Debug)]
pub struct SelectClause {
    pub comm: String,
    pub target: Option<String>,
    pub ch: Option<IrExpr>,
    pub value: Option<IrExpr>,
    pub body: Vec<IrStmt>,
}

#[derive(Debug)]
pub enum IrStmt {
    Assign { targets: Vec<AssignTarget>, expr: IrExpr, asm: Option<String> },
    Declare { vars: Vec<Decl>, init: Option<IrExpr>, local: bool },
    DeclareArray { var: String, sigil: Option<String>, elements: Vec<IrExpr> },
    If { cond: IrExpr, then: Vec<IrStmt>, elsifs: Vec<(IrExpr, Vec<IrStmt>)>, else_: Vec<IrStmt> },
    Try {
        body: Vec<IrStmt>,
        excepts: Vec<TryExcept>,
        else_body: Vec<IrStmt>,
        finally_body: Vec<IrStmt>,
    },
    For { var: String, iter: IrExpr, body: Vec<IrStmt> },
    ForInit { init: Vec<IrStmt>, cond: IrExpr, step: Vec<IrStmt>, body: Vec<IrStmt> },
    While { cond: IrExpr, body: Vec<IrStmt> },
    DoWhile { body: Vec<IrStmt>, cond: IrExpr, until: bool },
    Function { name: String, params: Vec<String>, body: Vec<IrStmt>, named_blocks: Vec<(String, Vec<IrStmt>)> },
    Subshell(Vec<IrStmt>),
    Background(Vec<IrStmt>),
    Block(Vec<IrStmt>),
    Case { discriminant: IrExpr, clauses: Vec<IrCaseClause> },
    Redirect { inner: Vec<IrStmt>, redirects: Vec<IrExpr> },
    Select { clauses: Vec<SelectClause> },
    Asm {
        template: String,
        volatile: bool,
        outputs: Vec<(String, IrExpr)>,
        inputs: Vec<(String, IrExpr)>,
        clobbers: Vec<String>,
    },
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
    Output { value: IrExpr, newline: bool, target: Option<String> },
    WriteFile { path: IrExpr, content: IrExpr, append: bool },
    Die { expr: IrExpr, carp: bool },
    Warn { expr: IrExpr, carp: bool },
    Return(Option<IrExpr>),
    Exit(Option<IrExpr>),
    SetChildError(IrExpr),
    Require(String),
    RawText(String),
    Continue,
    Break,
    Label(String),
    Goto(String),
    Shaderize { var: String, body: Vec<IrStmt> },
    Expr(IrExpr),
    Ext(bool),
}

impl Clone for IrExpr {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

} // verus!
}

pub mod transforms {
    pub fn transform_enabled(_: &str) -> bool {
        true
    }
}

verus! {

#[verifier::external_type_specification]
pub struct ExFVal(pub real::FVal);
#[verifier::external_type_specification]
pub struct ExDom(pub real::Dom);
#[verifier::external_type_specification]
pub struct ExRhs(pub real::Rhs);

pub uninterp spec fn spec_f32_exact(v: f64) -> bool;
pub uninterp spec fn spec_is_zero(v: real::FVal) -> bool;
pub uninterp spec fn spec_is_one(v: real::FVal) -> bool;
pub uninterp spec fn spec_is_int_literal_str(s: Seq<char>) -> bool;

pub open spec fn spec_dom_kind(d: real::Dom) -> int {
    match d {
        real::Dom::Float => 0,
        real::Dom::Int => 1,
        real::Dom::Unknown => 2,
    }
}

pub open spec fn spec_no_cval(v: real::FVal) -> bool {
    match v.cval {
        None => true,
        Some(_) => false,
    }
}

pub open spec fn spec_is_unknown(v: real::FVal) -> bool {
    spec_dom_kind(v.dom) == 2 && !v.exact && spec_no_cval(v)
}

pub open spec fn spec_is_int_val(v: real::FVal) -> bool {
    spec_dom_kind(v.dom) == 1 && !v.exact && spec_no_cval(v)
}

pub open spec fn spec_operand_exact(v: real::FVal) -> bool {
    if spec_dom_kind(v.dom) == 0 {
        v.exact
    } else if spec_dom_kind(v.dom) == 1 {
        match v.cval {
            Some(x) => spec_f32_exact(x),
            None => false,
        }
    } else {
        false
    }
}

pub open spec fn spec_is_one_or_zero(v: real::FVal) -> bool {
    spec_is_zero(v) || spec_is_one(v)
}

pub open spec fn spec_combine_dom_kind(l: real::FVal, r: real::FVal) -> int {
    if spec_dom_kind(l.dom) == 0 || spec_dom_kind(r.dom) == 0 {
        0
    } else if spec_dom_kind(l.dom) == 2 || spec_dom_kind(r.dom) == 2 {
        2
    } else {
        1
    }
}

pub open spec fn spec_form_ok(op: Seq<char>, l: real::FVal, r: real::FVal) -> bool {
    if op == "+"@ {
        spec_is_zero(l) || spec_is_zero(r)
    } else if op == "-"@ {
        spec_is_zero(r)
    } else if op == "*"@ {
        spec_is_one_or_zero(l) || spec_is_one_or_zero(r)
    } else if op == "/"@ {
        spec_is_one(r)
    } else {
        false
    }
}

pub open spec fn spec_combine_nonlit_exact(
    op: Seq<char>,
    l: real::FVal,
    r: real::FVal,
) -> bool {
    spec_operand_exact(l) && spec_operand_exact(r) && spec_form_ok(op, l, r)
}

pub open spec fn spec_join_ok(a: real::FVal, b: real::FVal, out: real::FVal) -> bool {
    if spec_dom_kind(a.dom) == 0 && spec_dom_kind(b.dom) == 0 {
        spec_dom_kind(out.dom) == 0 && out.exact == (a.exact && b.exact) && spec_no_cval(out)
    } else if spec_dom_kind(a.dom) == 1 && spec_dom_kind(b.dom) == 1 {
        spec_is_int_val(out)
    } else {
        spec_is_unknown(out)
    }
}

pub open spec fn spec_rhs_kind(rhs: real::Rhs) -> int {
    match rhs {
        real::Rhs::Expr(_) => 0,
        real::Rhs::Copy(_) => 1,
        real::Rhs::Int => 2,
        real::Rhs::Other => 3,
    }
}

pub open spec fn spec_classify_rhs(e: ir::IrExpr, out: real::Rhs) -> bool {
    match e {
        ir::IrExpr::Str(s, _) => {
            if spec_is_int_literal_str(s@) {
                spec_rhs_kind(out) == 2
            } else {
                spec_rhs_kind(out) == 3
            }
        }
        ir::IrExpr::Call { func, args } => {
            if func@ == "getVar"@ {
                if args@.len() > 0 {
                    match args@[0] {
                        ir::IrExpr::Str(w, _) => match out {
                            real::Rhs::Copy(name) => name@ == w@,
                            _ => false,
                        },
                        _ => spec_rhs_kind(out) == 3,
                    }
                } else {
                    spec_rhs_kind(out) == 3
                }
            } else {
                match out {
                    real::Rhs::Expr(e2) => e2 == e,
                    _ => false,
                }
            }
        }
        ir::IrExpr::Var(w, _) => match out {
            real::Rhs::Copy(name) => name@ == w@,
            _ => false,
        },
        ir::IrExpr::Arith(_, _)
        | ir::IrExpr::Ternary { .. }
        | ir::IrExpr::DefinedOr { .. } => match out {
            real::Rhs::Expr(e2) => e2 == e,
            _ => false,
        },
        _ => spec_rhs_kind(out) == 3,
    }
}

// ---- fidelity pins (mirror the real pass's pure decision shapes) ----------

proof fn pin_mod_refused(op: Seq<char>, l: real::FVal, r: real::FVal)
    requires op == "%"@,
    ensures !spec_form_ok(op, l, r),
{
}

proof fn pin_plus_zero(l: real::FVal, r: real::FVal)
    requires spec_is_zero(r),
    ensures spec_form_ok("+"@, l, r),
{
}

proof fn pin_minus_zero(l: real::FVal, r: real::FVal)
    requires spec_is_zero(r),
    ensures spec_form_ok("-"@, l, r),
{
}

proof fn pin_mul_one(l: real::FVal, r: real::FVal)
    requires spec_is_one(l),
    ensures spec_form_ok("*"@, l, r),
{
}

proof fn pin_div_one(l: real::FVal, r: real::FVal)
    requires spec_is_one(r),
    ensures spec_form_ok("/"@, l, r),
{
}

proof fn pin_general_mul_refuses(l: real::FVal, r: real::FVal)
    requires !spec_is_one_or_zero(l), !spec_is_one_or_zero(r),
    ensures !spec_form_ok("*"@, l, r),
{
}

proof fn pin_unknown_not_exact(v: real::FVal)
    requires spec_is_unknown(v),
    ensures !spec_operand_exact(v),
{
}

proof fn pin_combine_dom_float_wins(l: real::FVal, r: real::FVal)
    requires spec_dom_kind(l.dom) == 0,
    ensures spec_combine_dom_kind(l, r) == 0,
{
}

proof fn pin_combine_dom_int_int(l: real::FVal, r: real::FVal)
    requires spec_dom_kind(l.dom) == 1, spec_dom_kind(r.dom) == 1,
    ensures spec_combine_dom_kind(l, r) == 1,
{
}

proof fn pin_combine_dom_unknown(l: real::FVal, r: real::FVal)
    requires spec_dom_kind(l.dom) == 2, spec_dom_kind(r.dom) == 1,
    ensures spec_combine_dom_kind(l, r) == 2,
{
}

proof fn pin_join_mixed_unknown(a: real::FVal, b: real::FVal, out: real::FVal)
    requires
        spec_dom_kind(a.dom) == 0,
        spec_dom_kind(b.dom) == 2,
        spec_is_unknown(out),
    ensures spec_join_ok(a, b, out),
{
}

proof fn pin_join_int_int(a: real::FVal, b: real::FVal, out: real::FVal)
    requires
        spec_dom_kind(a.dom) == 1,
        spec_dom_kind(b.dom) == 1,
        spec_is_int_val(out),
    ensures spec_join_ok(a, b, out),
{
}

proof fn pin_int_literal_classifies_int(s: String, out: real::Rhs)
    requires spec_is_int_literal_str(s@), spec_rhs_kind(out) == 2,
    ensures spec_classify_rhs(ir::IrExpr::Str(s, ir::StrStyle::DoubleQuoted), out),
{
}

proof fn pin_var_classifies_copy(w: String, out: real::Rhs)
    requires match out {
        real::Rhs::Copy(name) => name@ == w@,
        _ => false,
    },
    ensures spec_classify_rhs(ir::IrExpr::Var(w, None), out),
{
}

proof fn pin_getvar_missing_arg_is_other(
    func: String,
    args: Vec<ir::IrExpr>,
    out: real::Rhs,
)
    requires func@ == "getVar"@, args@.len() == 0, spec_rhs_kind(out) == 3,
    ensures spec_classify_rhs(ir::IrExpr::Call { func, args }, out),
{
}

proof fn pin_arith_classifies_expr(a: ir::ArithAst)
    ensures spec_classify_rhs(
        ir::IrExpr::Arith(Box::new(a), None),
        real::Rhs::Other,
    ) == false,
{
}

} // verus!

#[path = "../../src/transforms/f32_narrow.rs"]
mod real;

fn main() {}
