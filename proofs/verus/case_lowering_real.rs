// REAL-CODE PROOF of `src/transforms/case_lowering.rs` — the shipped
// transform file is compiled into this proof crate with `#[path = ...]`
// and its real `pure_subject`, `bind_init`, `pattern_cond`, `exact_cond`,
// `affix_cond` and `glob_cond` bodies carry `#[cfg_attr(verus_only,
// verus_spec(...))]` contracts.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs, `proof!` blocks and `vstd` imports in the shipped file are
//     erased under the normal build.
//   * The `ir` module below is a STUB of `src/ir.rs` carrying only the node
//     surface this transform file touches. The `shir` module stubs the two
//     helpers (`classify_case_pat`, `is_reserved_var`) and `CasePat` type;
//     `test_lowering` stubs `not_wrap`; `transforms` stubs `target()`.
//   * The recursive walker (`transform`, `walk`, `walk_expr`) and the
//     clause/fresh-name machinery (`lower_case`, `fresh_subject_name`,
//     `classify_pattern`, `glob_target_ok`) are not verified here: string
//     parsing (`strip_prefix`/`contains`) and the thread-local fresh-name
//     probe are outside this proof slice.
//
// PROVED (for every IR expression / string / pattern class):
//   * `pure_subject(e)` is true exactly for the safe-re-read subjects
//     (`spec_pure_subject`): Str / Int, a non-reserved Var, an Index whose
//     key is pure, an Interpolate whose parts are all pure, and
//     `getVar("<nonempty non-reserved>")`. Everything else (Capture,
//     reserved names, other calls, ...) is false.
//   * `bind_init(disc)` binds a `Str`, `Interpolate` or `Capture` verbatim
//     and wraps every other expression in a one-part `Interpolate`
//     (`spec_bind_init_ok`), keeping the temp text-typed.
//   * `pattern_cond(disc, cls, alt, glob_ok)` maps Exact -> exact_cond,
//     Prefix/Suffix/Substr -> the affix primitives, Glob -> glob_cond only
//     when `glob_ok`, and Any / non-accepting Glob -> None
//     (`spec_pattern_cond_ok`).
//   * `exact_cond` is `Not(Ne(disc, SingleQuoted(lit)))` with the operand
//     on both sides of the `Not` (`spec_exact_cond_ok`).
//   * `affix_cond` / `glob_cond` build a two-argument Call with the
//     discriminant first and a SingleQuoted literal second, and the
//     requested function name (`spec_affix_cond_ok`, `spec_glob_cond_ok`).
//   * Fidelity pins mirror the pass's pure shapes: Int is a pure subject,
//     Capture is not, stale string binding is verbatim text, dynamic
//     pattern/glob heads are correct.
//
// SOURCE EDITS (semantics-preserving):
//   * the per-pattern condition table in `lower_case` is extracted into
//     `pattern_cond`; the caller handles `Any` and passes the same
//     `glob_target_ok()` flag.
//   * `pure_subject`'s Interpolate arm is an indexed loop with a verus
//     invariant instead of `Iterator::all` (same answer), and the Call arm
//     tests `args.len() == 1` / `&args[0]` instead of slice pattern
//     matching (same answer). `is_reserved_var` calls pass `.as_str()`.
//
// TRUSTED BOUNDARY (not proved here):
//   * `spec_is_reserved_var` is uninterpreted: the `shir` stub's
//     `is_reserved_var` is `external_body` with that postcondition;
//   * `not_wrap` is `external_body` in the `test_lowering` stub with the
//     both-sides `Not` postcondition;
//   * `lit.to_string()` and strings' views (`s@`) follow vstd String specs;
//   * the stub `ir`/`shir` types stand for the real IR and analyzers;
//   * dispatch soundness (the if/elif chain selects the same branch as
//     bash's first-match case) is the standalone model's law
//     `dispatch_sound` in `proofs/verus/case_lowering.rs`, not re-proved
//     here. The string-carrying `classify_pattern` quote/escape decisions
//     are outside this slice.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/case_lowering_real.rs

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
pub enum BinOpKind {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Pow,
    Concat,
    Eq,
    Ne,
    Lt,
    Gt,
    Le,
    Ge,
    And,
    Or,
    Not,
    BitAnd,
    BitOr,
    BitXor,
    ShiftL,
    ShiftR,
}

#[derive(Debug)]
pub enum InterpPart {
    Lit(String),
    Expr(Box<IrExpr>),
}

#[derive(Debug)]
pub struct Decl {
    pub name: String,
    pub sigil: Option<String>,
}

#[derive(Debug)]
pub struct IrCaseClause {
    pub patterns: Vec<String>,
    pub body: Vec<IrStmt>,
}

#[derive(Debug)]
pub struct TryExcept {
    pub body: Vec<IrStmt>,
}

#[derive(Debug)]
pub struct SelectClause {
    pub body: Vec<IrStmt>,
}

#[derive(Debug)]
pub enum IrExpr {
    Str(String, StrStyle),
    Int(i64),
    Var(String, Option<String>),
    Index { var: String, key: Box<IrExpr> },
    BinOp { lhs: Box<IrExpr>, op: BinOpKind, rhs: Box<IrExpr> },
    Call { func: String, args: Vec<IrExpr> },
    Interpolate(Vec<InterpPart>),
    Capture { expr: Box<IrExpr>, native: bool },
    Arrow(Vec<IrStmt>),
    Array(Vec<IrExpr>),
    Other,
}

#[derive(Debug)]
pub enum IrStmt {
    Case { discriminant: IrExpr, clauses: Vec<IrCaseClause> },
    If {
        cond: IrExpr,
        then: Vec<IrStmt>,
        elsifs: Vec<(IrExpr, Vec<IrStmt>)>,
        else_: Vec<IrStmt>,
    },
    Function { name: String, body: Vec<IrStmt> },
    Block(Vec<IrStmt>),
    Subshell(Vec<IrStmt>),
    Background(Vec<IrStmt>),
    For { body: Vec<IrStmt> },
    While { body: Vec<IrStmt> },
    DoWhile { body: Vec<IrStmt> },
    ForInit { init: Vec<IrStmt>, step: Vec<IrStmt>, body: Vec<IrStmt> },
    Redirect { inner: Vec<IrStmt> },
    Pipeline { stages: Vec<Vec<IrStmt>> },
    Try {
        body: Vec<IrStmt>,
        excepts: Vec<TryExcept>,
        else_body: Vec<IrStmt>,
        finally_body: Vec<IrStmt>,
    },
    Select { clauses: Vec<SelectClause> },
    Output { value: IrExpr },
    Expr(IrExpr),
    Die { expr: IrExpr },
    Warn { expr: IrExpr },
    Return(Option<IrExpr>),
    Exit(Option<IrExpr>),
    SetChildError(IrExpr),
    Assign { expr: IrExpr },
    Declare { vars: Vec<Decl>, init: Option<IrExpr>, local: bool },
    WriteFile { path: IrExpr, content: IrExpr },
    Other,
}

impl Clone for StrStyle {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

impl Clone for BinOpKind {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

impl Clone for InterpPart {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

impl Clone for Decl {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

impl Clone for IrCaseClause {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

impl Clone for IrExpr {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

impl Clone for IrStmt {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

} // verus!
}

pub mod shir {
#[cfg(verus_only)]
use vstd::prelude::*;
verus! {

#[derive(Debug)]
pub enum CasePat {
    Any,
    Substr(String),
    Prefix(String),
    Suffix(String),
    Exact(String),
    Glob(String),
}

#[verifier::external_body]
pub fn classify_case_pat(pat: &str) -> (r: Option<CasePat>) {
    None
}

#[verifier::external_body]
pub fn is_reserved_var(name: &str) -> (r: bool)
    ensures r == crate::spec_is_reserved_var(name@),
{
    false
}

pub fn split_case_alternatives(pat: &str) -> Vec<String> {
    vec![pat.to_string()]
}

} // verus!
}

pub mod test_lowering {
#[cfg(verus_only)]
use vstd::prelude::*;
verus! {

use crate::ir::{BinOpKind, IrExpr};

#[verifier::external_body]
pub fn not_wrap(inner: IrExpr) -> (r: IrExpr)
    ensures crate::spec_not_wrap_out(inner, r),
{
    IrExpr::BinOp {
        op: BinOpKind::Not,
        lhs: Box::new(inner.clone()),
        rhs: Box::new(inner),
    }
}

} // verus!
}

pub mod transforms {
    pub fn target() -> Option<String> {
        None
    }
}

verus! {

pub uninterp spec fn spec_is_reserved_var(name: Seq<char>) -> bool;

pub open spec fn spec_not_wrap(inner: ir::IrExpr) -> ir::IrExpr {
    ir::IrExpr::BinOp {
        op: ir::BinOpKind::Not,
        lhs: Box::new(inner),
        rhs: Box::new(inner),
    }
}

pub open spec fn spec_not_wrap_out(inner: ir::IrExpr, out: ir::IrExpr) -> bool {
    match out {
        ir::IrExpr::BinOp { op, lhs, rhs } => {
            op == ir::BinOpKind::Not && *lhs == inner && *rhs == inner
        }
        _ => false,
    }
}

pub open spec fn spec_single_quoted(st: ir::StrStyle) -> bool {
    match st {
        ir::StrStyle::SingleQuoted => true,
        _ => false,
    }
}

// ---- pure subject ---------------------------------------------------------

pub open spec fn spec_fuel() -> usize {
    usize::MAX
}

pub open spec fn spec_part_pure_f(p: ir::InterpPart, fuel: usize) -> bool
    decreases fuel,
{
    match p {
        ir::InterpPart::Lit(_) => true,
        ir::InterpPart::Expr(inner) => {
            fuel >= 2 && spec_pure_subject_f(*inner, (fuel - 1) as usize)
        }
    }
}

pub open spec fn spec_pure_subject_f(e: ir::IrExpr, fuel: usize) -> bool
    decreases fuel,
{
    match e {
        ir::IrExpr::Str(_, _) | ir::IrExpr::Int(_) => true,
        ir::IrExpr::Var(name, _) => !spec_is_reserved_var(name@),
        ir::IrExpr::Index { key, .. } => {
            fuel >= 2 && spec_pure_subject_f(*key, (fuel - 1) as usize)
        }
        ir::IrExpr::Interpolate(parts) => {
            fuel >= 2 && forall|j: int|
                0 <= j < parts@.len()
                    ==> spec_part_pure_f(parts@[j], (fuel - 1) as usize)
        }
        ir::IrExpr::Call { func, args } => {
            func@ == "getVar"@ && args@.len() == 1 && match args@[0] {
                ir::IrExpr::Str(name, _) => {
                    name@.len() > 0 && !spec_is_reserved_var(name@)
                }
                _ => false,
            }
        }
        _ => false,
    }
}

pub open spec fn spec_pure_subject(e: ir::IrExpr) -> bool {
    spec_pure_subject_f(e, spec_fuel())
}

// ---- bind_init ------------------------------------------------------------

pub open spec fn spec_bind_init_ok(disc: ir::IrExpr, out: ir::IrExpr) -> bool {
    match disc {
        ir::IrExpr::Str(..) | ir::IrExpr::Interpolate(..) | ir::IrExpr::Capture { .. } => {
            out == disc
        }
        other => match out {
            ir::IrExpr::Interpolate(parts) => {
                parts@.len() == 1 && match parts@[0] {
                    ir::InterpPart::Expr(inner) => *inner == other,
                    _ => false,
                }
            }
            _ => false,
        },
    }
}

// ---- condition constructors ----------------------------------------------

pub open spec fn spec_exact_cond_ok(
    disc: ir::IrExpr,
    lit: Seq<char>,
    out: ir::IrExpr,
) -> bool {
    match out {
        ir::IrExpr::BinOp { op, lhs, rhs } => {
            op == ir::BinOpKind::Not && *lhs == *rhs && match *lhs {
                ir::IrExpr::BinOp { op: nop, lhs: nl, rhs: nr } => {
                    nop == ir::BinOpKind::Ne && *nl == disc && match *nr {
                        ir::IrExpr::Str(s, st) => s@ == lit && spec_single_quoted(st),
                        _ => false,
                    }
                }
                _ => false,
            }
        }
        _ => false,
    }
}

pub open spec fn spec_call2_str_ok(
    func: Seq<char>,
    disc: ir::IrExpr,
    lit: Seq<char>,
    out: ir::IrExpr,
) -> bool {
    match out {
        ir::IrExpr::Call { func: f, args } => {
            f@ == func && args@.len() == 2 && args@[0] == disc && match args@[1] {
                ir::IrExpr::Str(s, st) => s@ == lit && spec_single_quoted(st),
                _ => false,
            }
        }
        _ => false,
    }
}

pub open spec fn spec_affix_cond_ok(
    disc: ir::IrExpr,
    func: Seq<char>,
    lit: Seq<char>,
    out: ir::IrExpr,
) -> bool {
    spec_call2_str_ok(func, disc, lit, out)
}

pub open spec fn spec_glob_cond_ok(
    disc: ir::IrExpr,
    pat: Seq<char>,
    out: ir::IrExpr,
) -> bool {
    spec_call2_str_ok("globMatch"@, disc, pat, out)
}

pub open spec fn spec_pattern_cond_ok(
    disc: ir::IrExpr,
    cls: crate::shir::CasePat,
    alt: Seq<char>,
    glob_ok: bool,
    out: Option<ir::IrExpr>,
) -> bool {
    match cls {
        crate::shir::CasePat::Exact(s) => match out {
            Some(e) => spec_exact_cond_ok(disc, s@, e),
            None => false,
        },
        crate::shir::CasePat::Prefix(s) => match out {
            Some(e) => spec_affix_cond_ok(disc, "strHasPrefix"@, s@, e),
            None => false,
        },
        crate::shir::CasePat::Suffix(s) => match out {
            Some(e) => spec_affix_cond_ok(disc, "strHasSuffix"@, s@, e),
            None => false,
        },
        crate::shir::CasePat::Substr(s) => match out {
            Some(e) => spec_affix_cond_ok(disc, "contains"@, s@, e),
            None => false,
        },
        crate::shir::CasePat::Glob(_) => {
            if glob_ok {
                match out {
                    Some(e) => spec_glob_cond_ok(disc, alt, e),
                    None => false,
                }
            } else {
                out.is_none()
            }
        }
        crate::shir::CasePat::Any => out.is_none(),
    }
}

// ---- fidelity pins (mirror the real pass's pure unit shapes) --------------

proof fn pin_int_is_pure() {
    assert(spec_pure_subject(ir::IrExpr::Int(7)));
}

proof fn pin_reserved_var_is_not_pure(name: String)
    requires spec_is_reserved_var(name@),
    ensures !spec_pure_subject(ir::IrExpr::Var(name, None)),
{
    assert(!spec_pure_subject(ir::IrExpr::Var(name, None)));
}

proof fn pin_nonreserved_var_is_pure(name: String)
    requires !spec_is_reserved_var(name@),
    ensures spec_pure_subject(ir::IrExpr::Var(name, None)),
{
    assert(spec_pure_subject(ir::IrExpr::Var(name, None)));
}

proof fn pin_capture_binds_once(cmd: String)
    ensures spec_bind_init_ok(
        ir::IrExpr::Capture { expr: Box::new(ir::IrExpr::Str(cmd, ir::StrStyle::DoubleQuoted)), native: false },
        ir::IrExpr::Capture { expr: Box::new(ir::IrExpr::Str(cmd, ir::StrStyle::DoubleQuoted)), native: false },
    ),
{
}

proof fn pin_arith_wraps_text() {
    assert forall|out: ir::IrExpr| spec_bind_init_ok(ir::IrExpr::Int(42), out)
        implies match out {
            ir::IrExpr::Interpolate(parts) => parts@.len() == 1,
            _ => false,
        } by {
    };
}

proof fn pin_not_wrap_shape(inner: ir::IrExpr) {
    assert(spec_not_wrap_out(inner, spec_not_wrap(inner)));
}

proof fn pin_glob_lowers_with_target(pat: String, out: ir::IrExpr)
    requires spec_pattern_cond_ok(
        ir::IrExpr::Int(1),
        crate::shir::CasePat::Glob(pat),
        pat@,
        true,
        Some(out),
    ),
    ensures spec_glob_cond_ok(ir::IrExpr::Int(1), pat@, out),
{
    assert(spec_glob_cond_ok(ir::IrExpr::Int(1), pat@, out));
}

} // verus!

#[path = "../../src/transforms/case_lowering.rs"]
mod real;

fn main() {}
