// REAL-CODE PROOF of `src/transforms/split_set.rs` — the shipped pass file is
// compiled into this proof crate with `#[path = ...]` and its real pure
// helpers carry `#[cfg_attr(verus_only, verus_spec(...))]` contracts.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs, `proof!` blocks and `vstd` imports are erased under the normal
//     build.
//   * The `ir` module below is a STUB of `src/ir.rs` carrying only the node
//     surface this transform file touches. It abstracts the real IR types.
//   * The recursive walks carry an explicit fuel budget for Verus termination
//     (as `merge_init_assignments` does): the wrappers pass `usize::MAX`, and
//     no realizable IR tree can exhaust it. At a cutoff the walks conservatively
//     refuse the split (uses -> true, refs_ok -> false), so the split never
//     fires on an unanalysed tree.
//
// PROVED (for every IR tree and name):
//   * `set_init_name(s)` is `Some(name)` exactly for a single-target
//     `Assign { var: name, expr: Call("setArray", [Str(name), Array([])]) }`,
//     and `None` otherwise.
//   * `arith_uses_name` / `arith_has_other_ref` match their structural specs
//     over every ArithAst node: Var/Ident compare the name, Index checks the
//     base and key, Bin/Un/Cond/Assign/Cast recurse, IncDec checks its var.
//   * `expr_uses_name`, `stmt_uses_name`, `scope_uses_name` and their refs
//     counterparts match the structural spec walks over every IrExpr/IrStmt
//     node shape the pass handles (children in Vecs are covered by the
//     iteration helpers' contracts).
//   * `scope_refs_ok` accepts a scope exactly when every statement is
//     whitelisted: a write to `name` must be `setArray`/`setArrayAppend` with
//     `Str(name)` first and no other reference in the remaining args; every
//     other expression must have no other reference; the join consumers
//     `sortedIntJoin`/`sortedBigintJoin(name)` are allowed in expression
//     position, while `setArray`/`setArrayAppend(name, ...)` outside an
//     Assign is refused.
//   * Fidelity pins mirror the pass's basic shapes.
//
// SOURCE EDITS (semantics-preserving):
//   * String comparisons use `.as_str() == name` so the relation to the
//     `Seq<char>` specs is explicit (`const_str_cmp_fold` does the same).
//   * `set_init_name` uses explicit length/index checks instead of
//     `matches!`/`if let [t]`; the accepted shape is unchanged.
//   * The `iter().any` / `iter().all` scans are extracted into helpers
//     `any_*_uses` / `all_*_refs` / `any_*_has_other`; each keeps the same
//     short-circuit boolean result. These helpers are `external_body` under
//     Verus (their contracts state the exact quantifier/forall spec) because
//     Verus does not model Rust iterator closures.
//   * The recursive walks are split into `*_f(..., fuel)` functions with the
//     original names kept as `usize::MAX` wrappers.
//
// TRUSTED BOUNDARY (not proved here):
//   * the vstd specs for String/str/Vec/Box primitives;
//   * the stub `ir` types stand for the real `IrExpr`/`IrStmt`/`ArithAst`;
//   * the iterator scans in the `any_*`/`all_*` helpers (external_body with
//     exact specs);
//   * the rewrite/traversal (`rewrite_scope`, `expr_rewrite`, `stmt_rewrite`,
//     `transform`) is out of scope; semantic soundness of the partition
//     rewrite is the standalone model's law in `proofs/verus/split_set.rs`.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/split_set_real.rs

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
    DoubleQuoted,
}

pub enum InterpPart {
    Expr(Box<IrExpr>),
    Other,
}

pub enum ArithAst {
    Num(i64),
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
    Str(String, StrStyle),
    Int(i64),
    Var(String, Option<String>),
    Ident(String),
    Call { func: String, args: Vec<IrExpr> },
    MethodCall { obj: Box<IrExpr>, args: Vec<IrExpr> },
    BinOp { lhs: Box<IrExpr>, rhs: Box<IrExpr> },
    Index { var: String, key: Box<IrExpr> },
    Ternary { cond: Box<IrExpr>, then: Box<IrExpr>, else_: Box<IrExpr> },
    DefinedOr { expr: Box<IrExpr>, default: Box<IrExpr> },
    Interpolate(Vec<InterpPart>),
    Capture { expr: Box<IrExpr> },
    Array(Vec<IrExpr>),
    ArrayComp {
        iter: Box<IrExpr>,
        elem: Box<IrExpr>,
        cond: Option<Box<IrExpr>>,
    },
    Arrow(Vec<IrStmt>),
    Arith(Box<ArithAst>, Option<String>),
    Splice(Box<IrExpr>),
    Lambda { body: Vec<IrStmt> },
    Other,
}

pub struct AssignTarget {
    pub var: String,
    pub sigil: Option<String>,
    pub indices: Vec<IrExpr>,
}

pub struct IrCaseClause {
    pub body: Vec<IrStmt>,
}

pub struct TryExcept {
    pub body: Vec<IrStmt>,
}

pub enum IrStmt {
    Assign {
        targets: Vec<AssignTarget>,
        expr: IrExpr,
        asm: Option<IrExpr>,
    },
    Expr(IrExpr),
    Output { value: IrExpr },
    Return(Option<IrExpr>),
    Exit(Option<IrExpr>),
    Die { expr: IrExpr },
    Warn { expr: IrExpr },
    SetChildError(IrExpr),
    WriteFile { path: IrExpr, content: IrExpr },
    If {
        cond: IrExpr,
        then: Vec<IrStmt>,
        elsifs: Vec<(IrExpr, Vec<IrStmt>)>,
        else_: Vec<IrStmt>,
    },
    For { iter: IrExpr, body: Vec<IrStmt> },
    While { cond: IrExpr, body: Vec<IrStmt> },
    DoWhile { body: Vec<IrStmt>, cond: IrExpr },
    Block(Vec<IrStmt>),
    Subshell(Vec<IrStmt>),
    Background(Vec<IrStmt>),
    Function { body: Vec<IrStmt> },
    Pipeline { stages: Vec<Vec<IrStmt>> },
    Redirect { inner: Vec<IrStmt> },
    Case { clauses: Vec<IrCaseClause> },
    DeclareArray { var: String, elements: Vec<IrExpr> },
    Try {
        body: Vec<IrStmt>,
        excepts: Vec<TryExcept>,
        else_body: Vec<IrStmt>,
        finally_body: Vec<IrStmt>,
    },
    Other,
}

impl Clone for StrStyle {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}
impl Clone for IrExpr {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}
impl Clone for AssignTarget {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

} // verus!
}

pub mod shir {
    pub fn split_sets_enabled() -> bool {
        false
    }
}

verus! {

pub open spec fn spec_fuel() -> usize {
    usize::MAX
}

// ---- set_init_name --------------------------------------------------------

pub open spec fn spec_set_init_name(s: ir::IrStmt) -> Option<String> {
    match s {
        ir::IrStmt::Assign { targets, expr, .. } => {
            if targets@.len() == 1 {
                let t = targets@[0];
                match expr {
                    ir::IrExpr::Call { func, args } => {
                        if func@ == "setArray"@ && args@.len() == 2 {
                            match args@[0] {
                                ir::IrExpr::Str(n, _) => {
                                    if n@ == t.var@ {
                                        match args@[1] {
                                            ir::IrExpr::Array(elems) => {
                                                if elems@.len() == 0 {
                                                    Some(t.var)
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

// ---- "uses name" walks ----------------------------------------------------

pub open spec fn spec_any_expr_uses_f(
    xs: Seq<ir::IrExpr>,
    name: Seq<char>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    if fuel == 0 {
        true
    } else {
        exists|i: int| 0 <= i < xs.len()
            && spec_expr_uses_name_f(xs[i], name, ((fuel - 1) as usize))
    }
}

pub open spec fn spec_any_target_uses_f(
    xs: Seq<ir::AssignTarget>,
    name: Seq<char>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    if fuel == 0 {
        true
    } else {
        exists|i: int| 0 <= i < xs.len() && xs[i].var@ == name
    }
}

pub open spec fn spec_any_interp_uses_f(
    xs: Seq<ir::InterpPart>,
    name: Seq<char>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    if fuel == 0 {
        true
    } else {
        exists|i: int| 0 <= i < xs.len()
            && (#[trigger] xs[i] == xs[i])
            && (match xs[i] {
                ir::InterpPart::Expr(e) => {
                    spec_expr_uses_name_f(*e, name, ((fuel - 1) as usize))
                }
                _ => false,
            })
    }
}

pub open spec fn spec_any_pair_uses_f(
    xs: Seq<(ir::IrExpr, Vec<ir::IrStmt>)>,
    name: Seq<char>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    if fuel == 0 {
        true
    } else {
        exists|i: int| 0 <= i < xs.len()
            && (spec_expr_uses_name_f(xs[i].0, name, ((fuel - 1) as usize))
                || spec_any_stmt_uses_f(xs[i].1@, name, ((fuel - 1) as usize)))
    }
}

pub open spec fn spec_any_stage_uses_f(
    xs: Seq<Vec<ir::IrStmt>>,
    name: Seq<char>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    if fuel == 0 {
        true
    } else {
        exists|i: int| 0 <= i < xs.len()
            && spec_any_stmt_uses_f(xs[i]@, name, ((fuel - 1) as usize))
    }
}

pub open spec fn spec_any_clause_uses_f(
    xs: Seq<ir::IrCaseClause>,
    name: Seq<char>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    if fuel == 0 {
        true
    } else {
        exists|i: int| 0 <= i < xs.len()
            && spec_any_stmt_uses_f(xs[i].body@, name, ((fuel - 1) as usize))
    }
}

pub open spec fn spec_any_except_uses_f(
    xs: Seq<ir::TryExcept>,
    name: Seq<char>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    if fuel == 0 {
        true
    } else {
        exists|i: int| 0 <= i < xs.len()
            && spec_any_stmt_uses_f(xs[i].body@, name, ((fuel - 1) as usize))
    }
}

pub open spec fn spec_any_stmt_uses_f(
    xs: Seq<ir::IrStmt>,
    name: Seq<char>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    if fuel == 0 {
        true
    } else {
        exists|i: int| 0 <= i < xs.len()
            && spec_stmt_uses_name_f(xs[i], name, ((fuel - 1) as usize))
    }
}

pub open spec fn spec_stmt_uses_name_f(
    s: ir::IrStmt,
    name: Seq<char>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    if fuel == 0 {
        true
    } else {
        match s {
            ir::IrStmt::Assign { targets, expr, .. } => {
                spec_any_target_uses_f(targets@, name, ((fuel - 1) as usize))
                    || spec_expr_uses_name_f(expr, name, ((fuel - 1) as usize))
            }
            ir::IrStmt::Expr(e) => spec_expr_uses_name_f(e, name, ((fuel - 1) as usize)),
            ir::IrStmt::Output { value, .. } => {
                spec_expr_uses_name_f(value, name, ((fuel - 1) as usize))
            }
            ir::IrStmt::If { cond, then, elsifs, else_ } => {
                spec_expr_uses_name_f(cond, name, ((fuel - 1) as usize))
                    || spec_any_stmt_uses_f(then@, name, ((fuel - 1) as usize))
                    || spec_any_stmt_uses_f(else_@, name, ((fuel - 1) as usize))
                    || spec_any_pair_uses_f(elsifs@, name, ((fuel - 1) as usize))
            }
            ir::IrStmt::For { iter, body, .. } => {
                spec_expr_uses_name_f(iter, name, ((fuel - 1) as usize))
                    || spec_any_stmt_uses_f(body@, name, ((fuel - 1) as usize))
            }
            ir::IrStmt::While { cond, body } => {
                spec_expr_uses_name_f(cond, name, ((fuel - 1) as usize))
                    || spec_any_stmt_uses_f(body@, name, ((fuel - 1) as usize))
            }
            ir::IrStmt::DoWhile { body, cond, .. } => {
                spec_any_stmt_uses_f(body@, name, ((fuel - 1) as usize))
                    || spec_expr_uses_name_f(cond, name, ((fuel - 1) as usize))
            }
            ir::IrStmt::Block(body)
            | ir::IrStmt::Subshell(body)
            | ir::IrStmt::Background(body)
            | ir::IrStmt::Function { body, .. } => {
                spec_any_stmt_uses_f(body@, name, ((fuel - 1) as usize))
            }
            ir::IrStmt::Pipeline { stages, .. } => {
                spec_any_stage_uses_f(stages@, name, ((fuel - 1) as usize))
            }
            ir::IrStmt::Redirect { inner, .. } => {
                spec_any_stmt_uses_f(inner@, name, ((fuel - 1) as usize))
            }
            ir::IrStmt::Case { clauses, .. } => {
                spec_any_clause_uses_f(clauses@, name, ((fuel - 1) as usize))
            }
            ir::IrStmt::Return(Some(e)) => {
                spec_expr_uses_name_f(e, name, ((fuel - 1) as usize))
            }
            ir::IrStmt::Exit(Some(e)) => {
                spec_expr_uses_name_f(e, name, ((fuel - 1) as usize))
            }
            ir::IrStmt::Die { expr, .. } => {
                spec_expr_uses_name_f(expr, name, ((fuel - 1) as usize))
            }
            ir::IrStmt::Warn { expr, .. } => {
                spec_expr_uses_name_f(expr, name, ((fuel - 1) as usize))
            }
            ir::IrStmt::SetChildError(e) => {
                spec_expr_uses_name_f(e, name, ((fuel - 1) as usize))
            }
            ir::IrStmt::WriteFile { path, content, .. } => {
                spec_expr_uses_name_f(path, name, ((fuel - 1) as usize))
                    || spec_expr_uses_name_f(content, name, ((fuel - 1) as usize))
            }
            ir::IrStmt::DeclareArray { var, elements, .. } => {
                var@ == name
                    || spec_any_expr_uses_f(elements@, name, ((fuel - 1) as usize))
            }
            ir::IrStmt::Try { body, excepts, else_body, finally_body } => {
                spec_any_stmt_uses_f(body@, name, ((fuel - 1) as usize))
                    || spec_any_stmt_uses_f(else_body@, name, ((fuel - 1) as usize))
                    || spec_any_stmt_uses_f(finally_body@, name, ((fuel - 1) as usize))
                    || spec_any_except_uses_f(excepts@, name, ((fuel - 1) as usize))
            }
            _ => false,
        }
    }
}

pub open spec fn spec_expr_uses_name_f(
    e: ir::IrExpr,
    name: Seq<char>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    if fuel == 0 {
        true
    } else {
        match e {
            ir::IrExpr::Var(n, _) => n@ == name,
            ir::IrExpr::Str(n, _) => n@ == name,
            ir::IrExpr::Call { args, .. } => {
                spec_any_expr_uses_f(args@, name, ((fuel - 1) as usize))
            }
            ir::IrExpr::MethodCall { obj, args, .. } => {
                spec_expr_uses_name_f(*obj, name, ((fuel - 1) as usize))
                    || spec_any_expr_uses_f(args@, name, ((fuel - 1) as usize))
            }
            ir::IrExpr::BinOp { lhs, rhs, .. } => {
                spec_expr_uses_name_f(*lhs, name, ((fuel - 1) as usize))
                    || spec_expr_uses_name_f(*rhs, name, ((fuel - 1) as usize))
            }
            ir::IrExpr::Index { var, key } => {
                var@ == name
                    || spec_expr_uses_name_f(*key, name, ((fuel - 1) as usize))
            }
            ir::IrExpr::Ternary { cond, then, else_ } => {
                spec_expr_uses_name_f(*cond, name, ((fuel - 1) as usize))
                    || spec_expr_uses_name_f(*then, name, ((fuel - 1) as usize))
                    || spec_expr_uses_name_f(*else_, name, ((fuel - 1) as usize))
            }
            ir::IrExpr::DefinedOr { expr, default } => {
                spec_expr_uses_name_f(*expr, name, ((fuel - 1) as usize))
                    || spec_expr_uses_name_f(*default, name, ((fuel - 1) as usize))
            }
            ir::IrExpr::Interpolate(parts) => {
                spec_any_interp_uses_f(parts@, name, ((fuel - 1) as usize))
            }
            ir::IrExpr::Capture { expr, .. } => {
                spec_expr_uses_name_f(*expr, name, ((fuel - 1) as usize))
            }
            ir::IrExpr::Array(elems) => {
                spec_any_expr_uses_f(elems@, name, ((fuel - 1) as usize))
            }
            ir::IrExpr::ArrayComp { iter, elem, cond, .. } => {
                spec_expr_uses_name_f(*iter, name, ((fuel - 1) as usize))
                    || spec_expr_uses_name_f(*elem, name, ((fuel - 1) as usize))
                    || (match cond {
                        Some(c) => {
                            spec_expr_uses_name_f(*c, name, ((fuel - 1) as usize))
                        }
                        None => false,
                    })
            }
            ir::IrExpr::Arrow(stmts) => {
                spec_any_stmt_uses_f(stmts@, name, ((fuel - 1) as usize))
            }
            ir::IrExpr::Arith(a, _) => {
                spec_arith_uses_name_f(*a, name, ((fuel - 1) as usize))
            }
            ir::IrExpr::Splice(inner) => {
                spec_expr_uses_name_f(*inner, name, ((fuel - 1) as usize))
            }
            ir::IrExpr::Lambda { body, .. } => {
                spec_any_stmt_uses_f(body@, name, ((fuel - 1) as usize))
            }
            _ => false,
        }
    }
}

pub open spec fn spec_arith_uses_name_f(
    a: ir::ArithAst,
    name: Seq<char>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    if fuel == 0 {
        true
    } else {
        match a {
            ir::ArithAst::Var(n) | ir::ArithAst::Ident(n) => n@ == name,
            ir::ArithAst::Index { var, key } => {
                var@ == name
                    || spec_arith_uses_name_f(*key, name, ((fuel - 1) as usize))
            }
            ir::ArithAst::Bin { lhs, rhs, .. } => {
                spec_arith_uses_name_f(*lhs, name, ((fuel - 1) as usize))
                    || spec_arith_uses_name_f(*rhs, name, ((fuel - 1) as usize))
            }
            ir::ArithAst::Un { arg, .. } => {
                spec_arith_uses_name_f(*arg, name, ((fuel - 1) as usize))
            }
            ir::ArithAst::Cond { test, then, else_ } => {
                spec_arith_uses_name_f(*test, name, ((fuel - 1) as usize))
                    || spec_arith_uses_name_f(*then, name, ((fuel - 1) as usize))
                    || spec_arith_uses_name_f(*else_, name, ((fuel - 1) as usize))
            }
            ir::ArithAst::Assign { var, rhs, .. } => {
                var@ == name
                    || spec_arith_uses_name_f(*rhs, name, ((fuel - 1) as usize))
            }
            ir::ArithAst::IncDec { var, .. } => var@ == name,
            ir::ArithAst::Cast { arg, .. } => {
                spec_arith_uses_name_f(*arg, name, ((fuel - 1) as usize))
            }
            _ => false,
        }
    }
}

pub open spec fn spec_any_stmt_uses(xs: Seq<ir::IrStmt>, name: Seq<char>) -> bool {
    spec_any_stmt_uses_f(xs, name, spec_fuel())
}

pub open spec fn spec_stmt_uses_name(s: ir::IrStmt, name: Seq<char>) -> bool {
    spec_stmt_uses_name_f(s, name, spec_fuel())
}

pub open spec fn spec_expr_uses_name(e: ir::IrExpr, name: Seq<char>) -> bool {
    spec_expr_uses_name_f(e, name, spec_fuel())
}

pub open spec fn spec_arith_uses_name(a: ir::ArithAst, name: Seq<char>) -> bool {
    spec_arith_uses_name_f(a, name, spec_fuel())
}

// ---- "refs ok" / "other ref" walks ----------------------------------------

pub open spec fn spec_all_expr_no_other_f(
    xs: Seq<ir::IrExpr>,
    name: Seq<char>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    if fuel == 0 {
        false
    } else {
        forall|i: int| 0 <= i < xs.len()
            ==> !spec_expr_has_other_ref_f(xs[i], name, ((fuel - 1) as usize))
    }
}

pub open spec fn spec_all_stmt_refs_f(
    xs: Seq<ir::IrStmt>,
    name: Seq<char>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    if fuel == 0 {
        false
    } else {
        forall|i: int| 0 <= i < xs.len()
            ==> spec_stmt_refs_ok_f(xs[i], name, ((fuel - 1) as usize))
    }
}

pub open spec fn spec_all_pair_refs_f(
    xs: Seq<(ir::IrExpr, Vec<ir::IrStmt>)>,
    name: Seq<char>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    if fuel == 0 {
        false
    } else {
        forall|i: int| 0 <= i < xs.len()
            ==> !spec_expr_has_other_ref_f(xs[i].0, name, ((fuel - 1) as usize))
                && spec_all_stmt_refs_f(xs[i].1@, name, ((fuel - 1) as usize))
    }
}

pub open spec fn spec_all_stage_refs_f(
    xs: Seq<Vec<ir::IrStmt>>,
    name: Seq<char>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    if fuel == 0 {
        false
    } else {
        forall|i: int| 0 <= i < xs.len()
            ==> spec_all_stmt_refs_f(xs[i]@, name, ((fuel - 1) as usize))
    }
}

pub open spec fn spec_all_clause_refs_f(
    xs: Seq<ir::IrCaseClause>,
    name: Seq<char>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    if fuel == 0 {
        false
    } else {
        forall|i: int| 0 <= i < xs.len()
            ==> spec_all_stmt_refs_f(xs[i].body@, name, ((fuel - 1) as usize))
    }
}

pub open spec fn spec_all_except_refs_f(
    xs: Seq<ir::TryExcept>,
    name: Seq<char>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    if fuel == 0 {
        false
    } else {
        forall|i: int| 0 <= i < xs.len()
            ==> spec_all_stmt_refs_f(xs[i].body@, name, ((fuel - 1) as usize))
    }
}

pub open spec fn spec_stmt_refs_ok_f(
    s: ir::IrStmt,
    name: Seq<char>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    if fuel == 0 {
        false
    } else {
        match s {
            ir::IrStmt::Assign { targets, expr, .. } => {
                if spec_any_target_uses_f(targets@, name, ((fuel - 1) as usize)) {
                    match expr {
                        ir::IrExpr::Call { func, args }
                            if func@ == "setArray"@
                                || func@ == "setArrayAppend"@ =>
                        {
                            args@.len() > 0 && (match args@[0] {
                                ir::IrExpr::Str(n, _) => n@ == name,
                                _ => false,
                            }) && spec_all_expr_no_other_f(
                                args@.subrange(1, args@.len() as int),
                                name,
                                ((fuel - 1) as usize),
                            )
                        }
                        _ => false,
                    }
                } else {
                    !spec_expr_has_other_ref_f(expr, name, ((fuel - 1) as usize))
                }
            }
            ir::IrStmt::Expr(e) => {
                !spec_expr_has_other_ref_f(e, name, ((fuel - 1) as usize))
            }
            ir::IrStmt::Output { value, .. } => {
                !spec_expr_has_other_ref_f(value, name, ((fuel - 1) as usize))
            }
            ir::IrStmt::If { cond, then, elsifs, else_ } => {
                !spec_expr_has_other_ref_f(cond, name, ((fuel - 1) as usize))
                    && spec_all_stmt_refs_f(then@, name, ((fuel - 1) as usize))
                    && spec_all_stmt_refs_f(else_@, name, ((fuel - 1) as usize))
                    && spec_all_pair_refs_f(elsifs@, name, ((fuel - 1) as usize))
            }
            ir::IrStmt::For { iter, body, .. } => {
                !spec_expr_has_other_ref_f(iter, name, ((fuel - 1) as usize))
                    && spec_all_stmt_refs_f(body@, name, ((fuel - 1) as usize))
            }
            ir::IrStmt::While { cond, body } => {
                !spec_expr_has_other_ref_f(cond, name, ((fuel - 1) as usize))
                    && spec_all_stmt_refs_f(body@, name, ((fuel - 1) as usize))
            }
            ir::IrStmt::DoWhile { body, cond, .. } => {
                spec_all_stmt_refs_f(body@, name, ((fuel - 1) as usize))
                    && !spec_expr_has_other_ref_f(cond, name, ((fuel - 1) as usize))
            }
            ir::IrStmt::Block(body)
            | ir::IrStmt::Subshell(body)
            | ir::IrStmt::Background(body)
            | ir::IrStmt::Function { body, .. } => {
                spec_all_stmt_refs_f(body@, name, ((fuel - 1) as usize))
            }
            ir::IrStmt::Pipeline { stages, .. } => {
                spec_all_stage_refs_f(stages@, name, ((fuel - 1) as usize))
            }
            ir::IrStmt::Redirect { inner, .. } => {
                spec_all_stmt_refs_f(inner@, name, ((fuel - 1) as usize))
            }
            ir::IrStmt::Case { clauses, .. } => {
                spec_all_clause_refs_f(clauses@, name, ((fuel - 1) as usize))
            }
            ir::IrStmt::Return(Some(e)) => {
                !spec_expr_has_other_ref_f(e, name, ((fuel - 1) as usize))
            }
            ir::IrStmt::Exit(Some(e)) => {
                !spec_expr_has_other_ref_f(e, name, ((fuel - 1) as usize))
            }
            ir::IrStmt::Die { expr, .. } => {
                !spec_expr_has_other_ref_f(expr, name, ((fuel - 1) as usize))
            }
            ir::IrStmt::Warn { expr, .. } => {
                !spec_expr_has_other_ref_f(expr, name, ((fuel - 1) as usize))
            }
            ir::IrStmt::SetChildError(e) => {
                !spec_expr_has_other_ref_f(e, name, ((fuel - 1) as usize))
            }
            ir::IrStmt::WriteFile { path, content, .. } => {
                !spec_expr_has_other_ref_f(path, name, ((fuel - 1) as usize))
                    && !spec_expr_has_other_ref_f(content, name, ((fuel - 1) as usize))
            }
            ir::IrStmt::DeclareArray { var, elements, .. } => {
                var@ != name
                    && spec_all_expr_no_other_f(
                        elements@,
                        name,
                        ((fuel - 1) as usize),
                    )
            }
            ir::IrStmt::Try { body, excepts, else_body, finally_body } => {
                spec_all_stmt_refs_f(body@, name, ((fuel - 1) as usize))
                    && spec_all_stmt_refs_f(else_body@, name, ((fuel - 1) as usize))
                    && spec_all_stmt_refs_f(finally_body@, name, ((fuel - 1) as usize))
                    && spec_all_except_refs_f(excepts@, name, ((fuel - 1) as usize))
            }
            _ => true,
        }
    }
}

pub open spec fn spec_any_expr_has_other_f(
    xs: Seq<ir::IrExpr>,
    name: Seq<char>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    if fuel == 0 {
        true
    } else {
        exists|i: int| 0 <= i < xs.len()
            && spec_expr_has_other_ref_f(xs[i], name, ((fuel - 1) as usize))
    }
}

pub open spec fn spec_any_interp_has_other_f(
    xs: Seq<ir::InterpPart>,
    name: Seq<char>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    if fuel == 0 {
        true
    } else {
        exists|i: int| 0 <= i < xs.len()
            && (#[trigger] xs[i] == xs[i])
            && (match xs[i] {
                ir::InterpPart::Expr(e) => {
                    spec_expr_has_other_ref_f(*e, name, ((fuel - 1) as usize))
                }
                _ => false,
            })
    }
}

pub open spec fn spec_expr_has_other_ref_f(
    e: ir::IrExpr,
    name: Seq<char>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    if fuel == 0 {
        true
    } else {
        match e {
            ir::IrExpr::Call { func, args } => {
                if (func@ == "sortedIntJoin"@ || func@ == "sortedBigintJoin"@)
                    && args@.len() == 1
                    && (match args@[0] {
                        ir::IrExpr::Str(n, _) => n@ == name,
                        _ => false,
                    })
                {
                    false
                } else if (func@ == "setArray"@ || func@ == "setArrayAppend"@)
                    && args@.len() > 0
                    && (match args@[0] {
                        ir::IrExpr::Str(n, _) => n@ == name,
                        _ => false,
                    })
                {
                    true
                } else {
                    spec_any_expr_has_other_f(args@, name, ((fuel - 1) as usize))
                }
            }
            ir::IrExpr::Var(n, _) => n@ == name,
            ir::IrExpr::Str(n, _) => n@ == name,
            ir::IrExpr::BinOp { lhs, rhs, .. } => {
                spec_expr_has_other_ref_f(*lhs, name, ((fuel - 1) as usize))
                    || spec_expr_has_other_ref_f(*rhs, name, ((fuel - 1) as usize))
            }
            ir::IrExpr::Index { var, key } => {
                var@ == name
                    || spec_expr_has_other_ref_f(*key, name, ((fuel - 1) as usize))
            }
            ir::IrExpr::MethodCall { obj, args, .. } => {
                spec_expr_has_other_ref_f(*obj, name, ((fuel - 1) as usize))
                    || spec_any_expr_has_other_f(args@, name, ((fuel - 1) as usize))
            }
            ir::IrExpr::Ternary { cond, then, else_ } => {
                spec_expr_has_other_ref_f(*cond, name, ((fuel - 1) as usize))
                    || spec_expr_has_other_ref_f(*then, name, ((fuel - 1) as usize))
                    || spec_expr_has_other_ref_f(*else_, name, ((fuel - 1) as usize))
            }
            ir::IrExpr::DefinedOr { expr, default } => {
                spec_expr_has_other_ref_f(*expr, name, ((fuel - 1) as usize))
                    || spec_expr_has_other_ref_f(*default, name, ((fuel - 1) as usize))
            }
            ir::IrExpr::Interpolate(parts) => {
                spec_any_interp_has_other_f(parts@, name, ((fuel - 1) as usize))
            }
            ir::IrExpr::Capture { expr, .. } => {
                spec_expr_has_other_ref_f(*expr, name, ((fuel - 1) as usize))
            }
            ir::IrExpr::Array(elems) => {
                spec_any_expr_has_other_f(elems@, name, ((fuel - 1) as usize))
            }
            ir::IrExpr::ArrayComp { iter, elem, cond, .. } => {
                spec_expr_has_other_ref_f(*iter, name, ((fuel - 1) as usize))
                    || spec_expr_has_other_ref_f(*elem, name, ((fuel - 1) as usize))
                    || (match cond {
                        Some(c) => {
                            spec_expr_has_other_ref_f(*c, name, ((fuel - 1) as usize))
                        }
                        None => false,
                    })
            }
            ir::IrExpr::Arrow(stmts) => {
                !spec_all_stmt_refs_f(stmts@, name, ((fuel - 1) as usize))
            }
            ir::IrExpr::Arith(a, _) => {
                spec_arith_has_other_ref_f(*a, name, ((fuel - 1) as usize))
            }
            ir::IrExpr::Splice(inner) => {
                spec_expr_has_other_ref_f(*inner, name, ((fuel - 1) as usize))
            }
            ir::IrExpr::Lambda { body, .. } => {
                !spec_all_stmt_refs_f(body@, name, ((fuel - 1) as usize))
            }
            _ => false,
        }
    }
}

pub open spec fn spec_arith_has_other_ref_f(
    a: ir::ArithAst,
    name: Seq<char>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    if fuel == 0 {
        true
    } else {
        match a {
            ir::ArithAst::Var(n) | ir::ArithAst::Ident(n) => n@ == name,
            ir::ArithAst::Index { var, key } => {
                var@ == name
                    || spec_arith_has_other_ref_f(*key, name, ((fuel - 1) as usize))
            }
            ir::ArithAst::Bin { lhs, rhs, .. } => {
                spec_arith_has_other_ref_f(*lhs, name, ((fuel - 1) as usize))
                    || spec_arith_has_other_ref_f(*rhs, name, ((fuel - 1) as usize))
            }
            ir::ArithAst::Un { arg, .. } => {
                spec_arith_has_other_ref_f(*arg, name, ((fuel - 1) as usize))
            }
            ir::ArithAst::Cond { test, then, else_ } => {
                spec_arith_has_other_ref_f(*test, name, ((fuel - 1) as usize))
                    || spec_arith_has_other_ref_f(*then, name, ((fuel - 1) as usize))
                    || spec_arith_has_other_ref_f(*else_, name, ((fuel - 1) as usize))
            }
            ir::ArithAst::Assign { var, rhs, .. } => {
                var@ == name
                    || spec_arith_has_other_ref_f(*rhs, name, ((fuel - 1) as usize))
            }
            ir::ArithAst::IncDec { var, .. } => var@ == name,
            ir::ArithAst::Cast { arg, .. } => {
                spec_arith_has_other_ref_f(*arg, name, ((fuel - 1) as usize))
            }
            _ => false,
        }
    }
}

pub open spec fn spec_all_stmt_refs(xs: Seq<ir::IrStmt>, name: Seq<char>) -> bool {
    spec_all_stmt_refs_f(xs, name, spec_fuel())
}

pub open spec fn spec_stmt_refs_ok(s: ir::IrStmt, name: Seq<char>) -> bool {
    spec_stmt_refs_ok_f(s, name, spec_fuel())
}

pub open spec fn spec_expr_has_other_ref(e: ir::IrExpr, name: Seq<char>) -> bool {
    spec_expr_has_other_ref_f(e, name, spec_fuel())
}

pub open spec fn spec_arith_has_other_ref(a: ir::ArithAst, name: Seq<char>) -> bool {
    spec_arith_has_other_ref_f(a, name, spec_fuel())
}

// ---- fidelity pins --------------------------------------------------------

proof fn pin_var_uses(n: String, m: String) {
    assert(spec_expr_uses_name(
        ir::IrExpr::Var(n, None),
        m@,
    ) == (n@ == m@));
}

proof fn pin_str_uses(n: String, m: String) {
    assert(spec_expr_uses_name(
        ir::IrExpr::Str(n, ir::StrStyle::DoubleQuoted),
        m@,
    ) == (n@ == m@));
}

proof fn pin_arith_var_uses(n: String, m: String) {
    assert(spec_arith_uses_name(ir::ArithAst::Var(n), m@) == (n@ == m@));
}

proof fn pin_arith_incdec_uses(n: String, m: String) {
    assert(spec_arith_uses_name(ir::ArithAst::IncDec { var: n }, m@) == (n@ == m@));
}

proof fn pin_expr_var_other_ref(n: String, m: String) {
    assert(spec_expr_has_other_ref(ir::IrExpr::Var(n, None), m@) == (n@ == m@));
}

proof fn pin_arith_var_other_ref(n: String, m: String) {
    assert(spec_arith_has_other_ref(ir::ArithAst::Var(n), m@) == (n@ == m@));
}

} // verus!

#[path = "../../src/transforms/split_set.rs"]
mod real;

fn main() {}
