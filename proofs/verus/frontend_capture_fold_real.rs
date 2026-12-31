// REAL-CODE PROOF of `src/shir_passes/frontend_capture_fold.rs` — the shipped
// pass file is compiled into this proof crate with `#[path = ...]` and its
// real `capture_site` body carries a `#[cfg_attr(verus_only,
// verus_spec(...))]` contract.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs, `vstd` imports and `verus_verify(external_body)` marks in the
//     shipped file are erased under the normal build.
//   * The `ir` module below is a STUB of `src/ir.rs` carrying only the node
//     surface this pass touches. `transforms::const_capture_fold` stubs the
//     verdict call; `shir_passes` stubs the trait/signature surface.
//   * The recursive walkers (`fold_expr`, `fold_children`, `fold_stmts`) are
//     outside this proof slice (marked `external_body` under Verus). The proof
//     covers the exact fold-site decision they feed: which capture node the
//     real `fold_const_echo` verdict is applied to.
//
// PROVED (for every expression):
//   * `capture_site(e)` returns `Some(inner)` exactly when `e` is
//       - `IrExpr::Capture { expr: inner, native: false }`, or
//       - `IrExpr::Call { func: "capture", args }` with `args.len() > 0` and
//         `inner == args[0]`;
//     and `None` in every other case (spec `spec_capture_site`).
//   * Consequently a `native: true` capture is NEVER a fold site, a
//     non-`capture` call is never a fold site, an empty `capture` call is not
//     a fold site, and a shell capture's inner expression is exactly the
//     expression whose literal text is folded.
//
// SOURCE EDITS (semantics-preserving):
//   * the inline match selecting the expression handed to
//     `const_capture_fold::fold_const_echo` is extracted into `capture_site`;
//     `fold_expr` calls it and then `fold_const_echo` with the same inner
//     expression as before. `native: true` captures and non-`capture` calls
//     still yield `None`, and the replacement is still `Str(text,
//     DoubleQuoted)`.
//   * `fold_expr`, `fold_children` and `fold_stmts` are marked
//     `verus_verify(external_body)` under Verus only; normal builds are
//     unchanged.
//
// TRUSTED BOUNDARY (not proved here):
//   * the recursive walkers (`fold_expr`, `fold_children`, `fold_stmts`) and
//     the `Transform::run` entry point are not verified; the standalone
//     model's laws in `proofs/verus/frontend_capture_fold.rs`
//     (`fold_preserves_value`, `fold_leaves_no_foldable_capture`,
//     `fold_is_idempotent`) state the rewrite/completeness/idempotence law;
//   * `const_capture_fold::fold_const_echo` is stubbed (the verdict itself is
//     `proofs/verus/const_capture_fold` / its source tests);
//   * the vstd specs for String/Vec/Option/Box primitives;
//   * the stub `ir` types stand for the real IR types.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/frontend_capture_fold_real.rs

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
    Int(i64),
    Str(String, StrStyle),
    Var(String, Option<bool>),
    Index { var: String, key: Box<IrExpr> },
    BinOp { lhs: Box<IrExpr>, rhs: Box<IrExpr> },
    Call { func: String, args: Vec<IrExpr> },
    MethodCall { obj: Box<IrExpr>, args: Vec<IrExpr> },
    Ternary { cond: Box<IrExpr>, then: Box<IrExpr>, else_: Box<IrExpr> },
    DefinedOr { expr: Box<IrExpr>, default: Box<IrExpr> },
    Interpolate(Vec<InterpPart>),
    Capture { expr: Box<IrExpr>, native: bool },
    Arrow(Vec<IrStmt>),
    Array(Vec<IrExpr>),
    Object(Vec<(String, IrExpr)>),
    Splice(Box<IrExpr>),
    Other,
}

pub struct IrSub {
    pub body: Vec<IrStmt>,
}

pub struct IrProgram {
    pub stmts: Vec<IrStmt>,
    pub subs: Vec<IrSub>,
}

#[allow(inconsistent_fields)]
pub enum IrStmt {
    Assign { expr: IrExpr },
    Output { value: IrExpr },
    Expr(IrExpr),
    Die { expr: IrExpr },
    Warn { expr: IrExpr },
    SetChildError(IrExpr),
    Return(Option<IrExpr>),
    Exit(Option<IrExpr>),
    Declare { init: Option<IrExpr> },
    DeclareArray { elements: Vec<IrExpr> },
    If {
        cond: IrExpr,
        then: Vec<IrStmt>,
        elsifs: Vec<(IrExpr, Vec<IrStmt>)>,
        else_: Vec<IrStmt>,
    },
    While { cond: IrExpr, body: Vec<IrStmt> },
    DoWhile { body: Vec<IrStmt>, cond: IrExpr },
    For { iter: IrExpr, body: Vec<IrStmt> },
    ForInit { init: Vec<IrStmt>, cond: IrExpr, step: Vec<IrStmt>, body: Vec<IrStmt> },
    Block(Vec<IrStmt>),
    Subshell(Vec<IrStmt>),
    Background(Vec<IrStmt>),
    Function { body: Vec<IrStmt> },
    Case { discriminant: IrExpr, clauses: Vec<IrCaseClause> },
    WriteFile { path: IrExpr, content: IrExpr },
    Other,
}

} // verus!
}

pub mod transforms {
pub mod const_capture_fold {
#[cfg(verus_only)]
use vstd::prelude::*;
verus! {

#[verifier::external_body]
pub fn fold_const_echo(expr: &crate::ir::IrExpr) -> Option<String> {
    unimplemented!()
}

} // verus!
}
}

pub mod shir_passes {
#[cfg(verus_only)]
use vstd::prelude::*;
verus! {

pub struct PassContext { }

pub trait Transform {
    fn name(&self) -> &'static str;
    fn run(&self, prog: &mut crate::ir::IrProgram, ctx: &PassContext);
}

} // verus!
}

pub use shir_passes::{PassContext, Transform};

verus! {

// ---- the fold-site decision ------------------------------------------------

pub open spec fn spec_capture_site(e: ir::IrExpr) -> Option<ir::IrExpr> {
    match e {
        ir::IrExpr::Capture { expr, native } => {
            if native { None } else { Some(*expr) }
        }
        ir::IrExpr::Call { func, args } => {
            if func@ == "capture"@ && args@.len() > 0 {
                Some(args@[0])
            } else {
                None
            }
        }
        _ => None,
    }
}

// ---- fidelity pins ---------------------------------------------------------

/// The first argument of a `capture` call is the fold site.
proof fn pin_call_capture_is_site(
    func: String,
    args: Vec<ir::IrExpr>,
    inner: ir::IrExpr,
)
    requires
        func@ == "capture"@,
        args@.len() > 0,
        args@[0] == inner,
    ensures
        spec_capture_site(ir::IrExpr::Call { func, args }) == Some(inner),
{
    assert(args@[0] == inner);
}

/// An empty `capture` call has no fold site.
proof fn pin_empty_call_not_site(func: String, args: Vec<ir::IrExpr>)
    requires
        func@ == "capture"@,
        args@.len() == 0,
    ensures
        spec_capture_site(ir::IrExpr::Call { func, args }).is_none(),
{
}

/// A call with another name is not a fold site, even with arguments.
proof fn pin_non_capture_call_not_site(func: String, args: Vec<ir::IrExpr>)
    requires func@ != "capture"@,
    ensures
        spec_capture_site(ir::IrExpr::Call { func, args }).is_none(),
{
}

/// A shell capture (`native: false`) exposes its wrapped expression.
proof fn pin_shell_capture_is_site(inner: ir::IrExpr)
    ensures
        spec_capture_site(ir::IrExpr::Capture {
            expr: Box::new(inner),
            native: false,
        }) == Some(inner),
{
}

/// A native capture (`native: true`) is never a fold site.
proof fn pin_native_capture_not_site(inner: ir::IrExpr)
    ensures
        spec_capture_site(ir::IrExpr::Capture {
            expr: Box::new(inner),
            native: true,
        }).is_none(),
{
}

/// Non-capture expressions are never fold sites.
proof fn pin_other_exprs_not_site(s: String, items: Vec<ir::IrExpr>)
    ensures
        spec_capture_site(ir::IrExpr::Str(s, ir::StrStyle::DoubleQuoted)).is_none(),
        spec_capture_site(ir::IrExpr::Int(7)).is_none(),
        spec_capture_site(ir::IrExpr::Array(items)).is_none(),
        spec_capture_site(ir::IrExpr::Other).is_none(),
{
}

} // verus!

#[path = "../../src/shir_passes/frontend_capture_fold.rs"]
mod real;

fn main() {}
