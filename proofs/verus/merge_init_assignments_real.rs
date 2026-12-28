// REAL-CODE PROOF of `src/transforms/merge_init_assignments.rs` — the shipped
// transform file is compiled into this proof crate with `#[path = ...]` and
// its real `is_literal`, `pure`, `reads_var`, `merge_adjacent`, `merge_step`
// bodies carry `#[cfg_attr(verus_only, verus_spec(...))]` contracts.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs, `proof!` blocks and `vstd` imports in the shipped file are
//     erased under the normal build.
//   * The `ir` module below is a STUB of `src/ir.rs` carrying only the node
//     surface this transform file touches.
//   * The recursive expression walks (`pure_f`, `reads_var_f` and their
//     helpers) carry an explicit fuel budget. The wrappers pass `usize::MAX`,
//     which no realizable expression can exhaust; at a fuel cutoff the walk
//     conservatively refuses. This is only for Verus termination: the
//     decisions on every physically constructible expression are unchanged.
//
// PROVED (for every statement list and index):
//   * `is_literal(e)` iff e is Int, Str or Bool.
//   * `pure(e)` / `reads_var(e, name)` match the spec walks `spec_pure` /
//     `spec_reads_var` (with fuel `usize::MAX` for the wrappers).
//   * `spec_pair_rhs(s, t)` is the exact adjacent-pair decision: `Declare`
//     with one variable and a literal init followed by an `Assign` with one
//     plain-target name equal to that variable, no `asm`, a pure RHS that
//     does not read the variable.
//   * `merge_step` replaces the declaration init with the RHS and removes the
//     adjacent assignment; result is exactly one merge step and shrinks by 1.
//   * `merge_adjacent` returns true iff the list shrank; on false the list is
//     unchanged; the result is exactly `spec_run(old_list, 0)` (repeated
//     leftmost merge steps, re-checking the same index after each removal).
//     `merge_adjacent` does this in an index loop (no recursion), so a long
//     statement list cannot overflow the stack.
//
// TRUSTED BOUNDARY (not proved here):
//   * the vstd specs for String/Vec/char primitives;
//   * the stub `ir` types stand for the real `IrExpr`/`IrStmt`;
//   * value equivalence of the merge rewrite (the pure expression evaluates
//     the same before/after the literal default) is the standalone model's
//     law in `proofs/verus/merge_init_assignments.rs` (`pair_equals_merged`,
//     `lower_sound`), not re-proved here.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/merge_init_assignments_real.rs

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

pub enum Sigil { S }
pub struct JsonVal;
pub struct ExtNode;
pub struct AsmSpec {}

pub enum BinOpKind { Add }

pub enum InterpPart {
    Lit(String),
    Expr(Box<IrExpr>),
}

pub struct Decl {
    pub name: String,
}

pub struct AssignTarget {
    pub var: String,
    pub indices: Vec<IrExpr>,
}

pub struct TryExcept {
    pub match_expr: Option<IrExpr>,
    pub body: Vec<IrStmt>,
}

pub struct IrCaseClause {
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

pub enum IrExpr {
    Int(i64),
    Str(String, StrStyle),
    Var(String, Option<Sigil>),
    Ident(String),
    Bool(bool),
    Json(JsonVal),
    Index { var: String, key: Box<IrExpr> },
    BinOp { lhs: Box<IrExpr>, op: BinOpKind, rhs: Box<IrExpr> },
    Call { func: String, args: Vec<IrExpr> },
    Ternary { cond: Box<IrExpr>, then: Box<IrExpr>, else_: Box<IrExpr> },
    DefinedOr { expr: Box<IrExpr>, default: Box<IrExpr> },
    Interpolate(Vec<InterpPart>),
    Array(Vec<IrExpr>),
    Arrow(Vec<IrStmt>),
    Lambda { params: Vec<String>, body: Vec<IrStmt> },
    ArrayComp { var: String, iter: Box<IrExpr>, elem: Box<IrExpr>, cond: Option<Box<IrExpr>> },
    Splice(Box<IrExpr>),
    Ext(ExtNode),
}

pub enum IrStmt {
    Declare { vars: Vec<Decl>, init: Option<IrExpr>, local: bool },
    Assign { targets: Vec<AssignTarget>, expr: IrExpr, asm: Option<AsmSpec> },
    If { cond: IrExpr, then: Vec<IrStmt>, elsifs: Vec<(IrExpr, Vec<IrStmt>)>, else_: Vec<IrStmt> },
    Try { body: Vec<IrStmt>, excepts: Vec<TryExcept>, else_body: Vec<IrStmt>, finally_body: Vec<IrStmt> },
    For { var: String, iter: IrExpr, body: Vec<IrStmt> },
    ForInit { init: Vec<IrStmt>, cond: IrExpr, step: Vec<IrStmt>, body: Vec<IrStmt> },
    While { cond: IrExpr, body: Vec<IrStmt> },
    DoWhile { body: Vec<IrStmt>, cond: IrExpr, until: bool },
    Case { discriminant: IrExpr, clauses: Vec<IrCaseClause> },
    Redirect { inner: Vec<IrStmt>, redirects: Vec<IrRedirect> },
    Function { name: String, params: Vec<String>, body: Vec<IrStmt>, named_blocks: Vec<(String, Vec<IrStmt>)> },
    Subshell(Vec<IrStmt>),
    Background(Vec<IrStmt>),
    Block(Vec<IrStmt>),
    Select { clauses: Vec<SelectClause> },
    Output { value: IrExpr, newline: bool, target: Option<String> },
    Expr(IrExpr),
}

} // verus!
}

verus! {

// ---- fuel budget ---------------------------------------------------------

pub open spec fn spec_fuel() -> usize {
    usize::MAX
}

// ---- literals ------------------------------------------------------------

pub open spec fn spec_is_literal(e: ir::IrExpr) -> bool {
    match e {
        ir::IrExpr::Int(_) | ir::IrExpr::Str(_, _) | ir::IrExpr::Bool(_) => true,
        _ => false,
    }
}

// ---- purity walk (fuel-bounded) -----------------------------------------

pub open spec fn spec_pure_f(e: ir::IrExpr, fuel: usize) -> bool
    decreases fuel,
{
    if fuel == 0 {
        false
    } else {
        match e {
            ir::IrExpr::Int(_) | ir::IrExpr::Str(_, _) | ir::IrExpr::Var(_, _)
            | ir::IrExpr::Ident(_) | ir::IrExpr::Bool(_) | ir::IrExpr::Json(_) => true,
            ir::IrExpr::BinOp { lhs, rhs, .. } => {
                fuel >= 2
                    && spec_pure_f(*lhs, ((fuel - 1) as usize))
                    && spec_pure_f(*rhs, ((fuel - 1) as usize))
            }
            ir::IrExpr::Ternary { cond, then, else_ } => {
                fuel >= 2
                    && spec_pure_f(*cond, ((fuel - 1) as usize))
                    && spec_pure_f(*then, ((fuel - 1) as usize))
                    && spec_pure_f(*else_, ((fuel - 1) as usize))
            }
            ir::IrExpr::DefinedOr { expr, default } => {
                fuel >= 2
                    && spec_pure_f(*expr, ((fuel - 1) as usize))
                    && spec_pure_f(*default, ((fuel - 1) as usize))
            }
            ir::IrExpr::Interpolate(parts) => {
                fuel >= 2 && spec_pure_parts(parts@, ((fuel - 1) as usize))
            }
            ir::IrExpr::Array(items) => {
                fuel >= 2 && spec_pure_items(items@, ((fuel - 1) as usize))
            }
            _ => false,
        }
    }
}

pub open spec fn spec_pure_parts(parts: Seq<ir::InterpPart>, fuel: usize) -> bool
    decreases fuel,
{
    if fuel == 0 {
        false
    } else {
        forall|j: int| 0 <= j < parts.len()
            ==> (spec_pure_part(parts[j], ((fuel - 1) as usize)))
    }
}

pub open spec fn spec_pure_part(p: ir::InterpPart, fuel: usize) -> bool
    decreases fuel,
{
    match p {
        ir::InterpPart::Lit(_) => true,
        ir::InterpPart::Expr(x) => {
            if fuel >= 2 {
                spec_pure_f(*x, ((fuel - 1) as usize))
            } else {
                false
            }
        }
    }
}

pub open spec fn spec_pure_items(items: Seq<ir::IrExpr>, fuel: usize) -> bool
    decreases fuel,
{
    if fuel == 0 {
        false
    } else {
        forall|j: int| 0 <= j < items.len()
            ==> (spec_pure_f(items[j], ((fuel - 1) as usize)))
    }
}

pub open spec fn spec_pure(e: ir::IrExpr) -> bool {
    spec_pure_f(e, spec_fuel())
}

// ---- reads walk (fuel-bounded) ------------------------------------------

pub open spec fn spec_reads_f(e: ir::IrExpr, name: Seq<char>, fuel: usize) -> bool
    decreases fuel,
{
    if fuel == 0 {
        false
    } else {
        match e {
            ir::IrExpr::Var(v, _) | ir::IrExpr::Ident(v) => v@ == name,
            ir::IrExpr::Index { var, key } => {
                var@ == name
                    || (fuel >= 2 && spec_reads_f(*key, name, ((fuel - 1) as usize)))
            }
            ir::IrExpr::BinOp { lhs, rhs, .. } => {
                fuel >= 2
                    && (spec_reads_f(*lhs, name, ((fuel - 1) as usize))
                        || spec_reads_f(*rhs, name, ((fuel - 1) as usize)))
            }
            ir::IrExpr::Ternary { cond, then, else_ } => {
                fuel >= 2
                    && (spec_reads_f(*cond, name, ((fuel - 1) as usize))
                        || spec_reads_f(*then, name, ((fuel - 1) as usize))
                        || spec_reads_f(*else_, name, ((fuel - 1) as usize)))
            }
            ir::IrExpr::DefinedOr { expr, default } => {
                fuel >= 2
                    && (spec_reads_f(*expr, name, ((fuel - 1) as usize))
                        || spec_reads_f(*default, name, ((fuel - 1) as usize)))
            }
            ir::IrExpr::Interpolate(parts) => {
                fuel >= 2 && spec_reads_parts(parts@, name, ((fuel - 1) as usize))
            }
            ir::IrExpr::Array(items) => {
                fuel >= 2 && spec_reads_items(items@, name, ((fuel - 1) as usize))
            }
            _ => false,
        }
    }
}

pub open spec fn spec_reads_parts(
    parts: Seq<ir::InterpPart>,
    name: Seq<char>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    if fuel == 0 {
        false
    } else {
        exists|j: int| 0 <= j < parts.len()
            && (spec_reads_part(parts[j], name, ((fuel - 1) as usize)))
    }
}

pub open spec fn spec_reads_part(
    p: ir::InterpPart,
    name: Seq<char>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    match p {
        ir::InterpPart::Lit(_) => false,
        ir::InterpPart::Expr(x) => {
            if fuel >= 2 {
                spec_reads_f(*x, name, ((fuel - 1) as usize))
            } else {
                false
            }
        }
    }
}

pub open spec fn spec_reads_items(
    items: Seq<ir::IrExpr>,
    name: Seq<char>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    if fuel == 0 {
        false
    } else {
        exists|j: int| 0 <= j < items.len()
            && (spec_reads_f(items[j], name, ((fuel - 1) as usize)))
    }
}

pub open spec fn spec_reads_var(e: ir::IrExpr, name: Seq<char>) -> bool {
    spec_reads_f(e, name, spec_fuel())
}

// ---- the adjacent-pair decision -----------------------------------------

pub open spec fn spec_pair_rhs(s: ir::IrStmt, t: ir::IrStmt) -> Option<ir::IrExpr> {
    match s {
        ir::IrStmt::Declare { vars, init: Some(init), .. } => {
            if vars@.len() == 1 && spec_is_literal(init) {
                match t {
                    ir::IrStmt::Assign { targets, expr, asm: None } => {
                        if targets@.len() == 1
                            && targets@[0].var@ == vars@[0].name@
                            && targets@[0].indices@.len() == 0
                            && spec_pure(expr)
                            && !spec_reads_var(expr, vars@[0].name@)
                        {
                            Some(expr)
                        } else {
                            None
                        }
                    }
                    _ => None,
                }
            } else {
                None
            }
        }
        _ => None,
    }
}

pub open spec fn spec_mergeable(p: Seq<ir::IrStmt>, i: int) -> bool {
    0 <= i && i + 1 < p.len() && spec_pair_rhs(p[i], p[i + 1]) is Some
}

pub open spec fn spec_decl_with_init(s: ir::IrStmt, e: ir::IrExpr) -> ir::IrStmt {
    match s {
        ir::IrStmt::Declare { vars, local, .. } => ir::IrStmt::Declare {
            vars,
            init: Some(e),
            local,
        },
        other => other,
    }
}

pub open spec fn spec_merge_step(p: Seq<ir::IrStmt>, i: int) -> Seq<ir::IrStmt> {
    if spec_mergeable(p, i) {
        match spec_pair_rhs(p[i], p[i + 1]) {
            Some(e) => p.update(i, spec_decl_with_init(p[i], e)).remove(i + 1),
            None => p,
        }
    } else {
        p
    }
}

pub open spec fn spec_run(p: Seq<ir::IrStmt>, i: int) -> Seq<ir::IrStmt>
    decreases p.len(), p.len() - i,
{
    if i < 0 || i + 1 >= p.len() {
        p
    } else if spec_mergeable(p, i) {
        spec_run(spec_merge_step(p, i), i)
    } else {
        spec_run(p, i + 1)
    }
}

} // verus!

#[path = "../../src/transforms/merge_init_assignments.rs"]
mod real;

fn main() {}
