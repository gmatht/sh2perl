// REAL-CODE PROOF of `src/transforms/ternary_desugar.rs` — the shipped
// transform file is compiled into this proof crate with `#[path = ...]` and
// its real `is_test_string`, `cond_args_clone`, `walk_expr_pure`,
// `walk_stmt_pure`, `walk_stmts_pure`, `walk_elsifs_pure`,
// `walk_subs_pure` and `transform_program` bodies carry
// `#[cfg_attr(verus_only, verus_spec(...))]` contracts.
//
// PROVED (for every expression, statement, list and program, at the wrapper
// fuel `usize::MAX`):
//   * `is_test_string` is true exactly when the string contains one of the
//     eight test operators.
//   * `cond_args_clone(cond)` is the first Call argument, or `Bool(false)`
//     when `cond` is not a non-empty Call.
//   * `walk_expr` rewrites `ternary(cond, a, b)` to a `Ternary` node when
//     `cond` is a Str (test string -> `test`, else `arith`), a `test` /
//     `arith` call (unchanged), or a `testArith` call (normalized to
//     `arith`); it rewrites a lone `testArith(Str)` to `arith(Str)`;
//     otherwise it descends into the call arguments and child expressions.
//     The branch values become the `Ternary` branches unchanged. `changed`
//     is true iff a rewrite happened in that subtree.
//   * `walk_stmt` walks expressions in every statement arm and recurses
//     through statement/elsif lists; other statements stay unchanged.
//   * `transform_program` walks all top-level statements and all sub bodies
//     with the same rules and reports whether any changed.
//
// TRUSTED BOUNDARY (not proved here):
//   * `contains_str` is `external_body` in the shipped file: Verus does not
//     model `str::contains`, so `spec_contains_str` is assumed;
//   * the vstd specs for String/Vec primitives;
//   * the stub `ir` types and their `external_body` Clone equality specs
//     stand for the real IR types;
//   * the standalone model `proofs/verus/ternary_desugar.rs` proves branch
//     value preservation; this proof proves the rewrite structure and
//     traversal.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/ternary_desugar_real.rs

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

pub struct StrStyle;

pub struct BinOpKind;

pub struct AssignTarget;

pub struct AsmSpec;

pub enum InterpPart {
    Lit(String),
    Expr(Box<IrExpr>),
}

pub enum IrExpr {
    Str(String, StrStyle),
    Int(i64),
    Bool(bool),
    Call { func: String, args: Vec<IrExpr> },
    BinOp { lhs: Box<IrExpr>, op: BinOpKind, rhs: Box<IrExpr> },
    Ternary { cond: Box<IrExpr>, then: Box<IrExpr>, else_: Box<IrExpr> },
    Interpolate(Vec<InterpPart>),
    Array(Vec<IrExpr>),
    Capture { expr: Box<IrExpr>, native: bool },
    Index { var: String, key: Box<IrExpr> },
}

pub enum IrStmt {
    If { cond: IrExpr, then: Vec<IrStmt>, elsifs: Vec<(IrExpr, Vec<IrStmt>)>, else_: Vec<IrStmt> },
    Assign { targets: Vec<AssignTarget>, expr: IrExpr, asm: Option<AsmSpec> },
    Expr(IrExpr),
    Output { value: IrExpr, newline: bool, target: Option<String> },
    Return(Option<IrExpr>),
    Exit(Option<IrExpr>),
    While { cond: IrExpr, body: Vec<IrStmt> },
    DoWhile { cond: IrExpr, body: Vec<IrStmt>, until: bool },
    Block(Vec<IrStmt>),
    Function {
        name: String,
        params: Vec<String>,
        body: Vec<IrStmt>,
        named_blocks: Vec<(String, Vec<IrStmt>)>,
    },
    Subshell(Vec<IrStmt>),
    Background(Vec<IrStmt>),
}

pub struct IrSub {
    pub name: String,
    pub params: Vec<String>,
    pub param_defaults: Vec<Option<IrExpr>>,
    pub body: Vec<IrStmt>,
}

pub struct IrProgram {
    pub stmts: Vec<IrStmt>,
    pub subs: Vec<IrSub>,
}

impl Clone for StrStyle {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}
impl Clone for BinOpKind {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}
impl Clone for AssignTarget {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}
impl Clone for AsmSpec {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}
impl Clone for InterpPart {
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
impl Clone for IrSub {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

} // verus!
}

verus! {

pub open spec fn spec_fuel() -> usize {
    usize::MAX
}

pub uninterp spec fn spec_contains_str(s: Seq<char>, needle: Seq<char>) -> bool;

pub open spec fn spec_is_test_string(s: Seq<char>) -> bool {
    spec_contains_str(s, " -eq "@)
        || spec_contains_str(s, " -ne "@)
        || spec_contains_str(s, " -gt "@)
        || spec_contains_str(s, " -ge "@)
        || spec_contains_str(s, " -lt "@)
        || spec_contains_str(s, " -le "@)
        || spec_contains_str(s, " = "@)
        || spec_contains_str(s, " != "@)
}

pub open spec fn spec_cond_args(cond: ir::IrExpr) -> ir::IrExpr {
    match cond {
        ir::IrExpr::Call { args, .. } => {
            if args@.len() > 0 { args@[0] } else { ir::IrExpr::Bool(false) }
        }
        _ => ir::IrExpr::Bool(false),
    }
}

pub open spec fn spec_ternary_applies(cond: ir::IrExpr) -> bool {
    match cond {
        ir::IrExpr::Str(_, _) => true,
        ir::IrExpr::Call { func, .. } => {
            func@ == "test"@ || func@ == "arith"@ || func@ == "testArith"@
        }
        _ => false,
    }
}

pub open spec fn spec_testarith_case(func: Seq<char>, args: Seq<ir::IrExpr>) -> bool {
    func == "testArith"@ && args.len() == 1 && (match args[0] {
        ir::IrExpr::Str(_, _) => true,
        _ => false,
    })
}

pub open spec fn spec_cond_ok(cond: ir::IrExpr, out: ir::IrExpr) -> bool {
    match cond {
        ir::IrExpr::Str(c, _) => {
            if spec_is_test_string(c@) {
                match out {
                    ir::IrExpr::Call { func, args } => {
                        func@ == "test"@ && args@.len() == 1 && args@[0] == cond
                    }
                    _ => false,
                }
            } else {
                match out {
                    ir::IrExpr::Call { func, args } => {
                        func@ == "arith"@ && args@.len() == 1 && args@[0] == cond
                    }
                    _ => false,
                }
            }
        }
        ir::IrExpr::Call { func: cf, .. } => {
            if cf@ == "testArith"@ {
                let ca = spec_cond_args(cond);
                match out {
                    ir::IrExpr::Call { func, args } => {
                        func@ == "arith"@ && args@.len() == 1 && args@[0] == ca
                    }
                    _ => false,
                }
            } else if cf@ == "test"@ || cf@ == "arith"@ {
                out == cond
            } else {
                false
            }
        }
        _ => false,
    }
}

pub open spec fn spec_ternary_ok(
    cond: ir::IrExpr,
    then: ir::IrExpr,
    els: ir::IrExpr,
    out: ir::IrExpr,
) -> bool {
    match out {
        ir::IrExpr::Ternary { cond: oc, then: ot, else_: oe } => {
            *ot == then && *oe == els && spec_cond_ok(cond, *oc)
        }
        _ => false,
    }
}

pub open spec fn spec_walk_expr_ok(
    e: ir::IrExpr,
    fuel: usize,
    out: ir::IrExpr,
) -> bool
    decreases fuel,
{
    if fuel < 3 {
        out == e
    } else {
        match e {
            ir::IrExpr::Call { func, args } => {
                if func@ == "ternary"@ {
                    if args@.len() == 3 {
                        if spec_ternary_applies(args@[0]) {
                            spec_ternary_ok(args@[0], args@[1], args@[2], out)
                        } else {
                            match out {
                                ir::IrExpr::Call { func: of, args: oa } => {
                                    of@ == func@ && spec_walk_exprs_ok(
                                        args@, (fuel - 1) as usize, oa@)
                                }
                                _ => false,
                            }
                        }
                    } else {
                        match out {
                            ir::IrExpr::Call { func: of, args: oa } => {
                                of@ == func@ && spec_walk_exprs_ok(
                                    args@, (fuel - 1) as usize, oa@)
                            }
                            _ => false,
                        }
                    }
                } else if func@ == "testArith"@ && args@.len() == 1 && (match args@[0] {
                    ir::IrExpr::Str(_, _) => true,
                    _ => false,
                }) {
                    match out {
                        ir::IrExpr::Call { func: of, args: oa } => {
                            of@ == "arith"@ && oa@.len() == 1 && oa@[0] == args@[0]
                        }
                        _ => false,
                    }
                } else {
                    match out {
                        ir::IrExpr::Call { func: of, args: oa } => {
                            of@ == func@ && spec_walk_exprs_ok(
                                args@, (fuel - 1) as usize, oa@)
                        }
                        _ => false,
                    }
                }
            }
            ir::IrExpr::BinOp { lhs, op, rhs } => match out {
                ir::IrExpr::BinOp { lhs: ol, op: oo, rhs: orh } => {
                    oo == op
                        && spec_walk_expr_ok(*lhs, (fuel - 1) as usize, *ol)
                        && spec_walk_expr_ok(*rhs, (fuel - 1) as usize, *orh)
                }
                _ => false,
            },
            ir::IrExpr::Ternary { cond, then, else_ } => match out {
                ir::IrExpr::Ternary { cond: oc, then: ot, else_: oe } => {
                    spec_walk_expr_ok(*cond, (fuel - 1) as usize, *oc)
                        && spec_walk_expr_ok(*then, (fuel - 1) as usize, *ot)
                        && spec_walk_expr_ok(*else_, (fuel - 1) as usize, *oe)
                }
                _ => false,
            },
            ir::IrExpr::Interpolate(parts) => match out {
                ir::IrExpr::Interpolate(op) => {
                    spec_walk_parts_ok(parts@, (fuel - 1) as usize, op@)
                }
                _ => false,
            },
            ir::IrExpr::Array(items) => match out {
                ir::IrExpr::Array(oe) => {
                    spec_walk_exprs_ok(items@, (fuel - 1) as usize, oe@)
                }
                _ => false,
            },
            ir::IrExpr::Capture { expr, native } => match out {
                ir::IrExpr::Capture { expr: oe, native: on } => {
                    on == native && spec_walk_expr_ok(*expr, (fuel - 1) as usize, *oe)
                }
                _ => false,
            },
            ir::IrExpr::Index { var, key } => match out {
                ir::IrExpr::Index { var: ov, key: ok } => {
                    ov@ == var@ && spec_walk_expr_ok(*key, (fuel - 1) as usize, *ok)
                }
                _ => false,
            },
            _ => out == e,
        }
    }
}

pub open spec fn spec_changed_expr(
    e: ir::IrExpr,
    fuel: usize,
) -> bool
    decreases fuel,
{
    if fuel < 3 {
        false
    } else {
        match e {
            ir::IrExpr::Call { func, args } => {
                if func@ == "ternary"@ && args@.len() == 3
                    && spec_ternary_applies(args@[0])
                {
                    true
                } else if spec_testarith_case(func@, args@) {
                    true
                } else {
                    spec_changed_exprs(args@, (fuel - 1) as usize)
                }
            }
            ir::IrExpr::BinOp { lhs, rhs, .. } => {
                spec_changed_expr(*lhs, (fuel - 1) as usize)
                    || spec_changed_expr(*rhs, (fuel - 1) as usize)
            }
            ir::IrExpr::Ternary { cond, then, else_ } => {
                spec_changed_expr(*cond, (fuel - 1) as usize)
                    || spec_changed_expr(*then, (fuel - 1) as usize)
                    || spec_changed_expr(*else_, (fuel - 1) as usize)
            }
            ir::IrExpr::Interpolate(parts) => {
                spec_changed_parts(parts@, (fuel - 1) as usize)
            }
            ir::IrExpr::Array(items) => {
                spec_changed_exprs(items@, (fuel - 1) as usize)
            }
            ir::IrExpr::Capture { expr, .. } => {
                spec_changed_expr(*expr, (fuel - 1) as usize)
            }
            ir::IrExpr::Index { key, .. } => {
                spec_changed_expr(*key, (fuel - 1) as usize)
            }
            _ => false,
        }
    }
}

pub open spec fn spec_walk_exprs_ok(
    items: Seq<ir::IrExpr>,
    fuel: usize,
    outs: Seq<ir::IrExpr>,
) -> bool
    decreases fuel,
{
    if fuel < 2 {
        outs == items
    } else {
        outs.len() == items.len()
            && forall|j: int| 0 <= j < items.len()
                ==> spec_walk_expr_ok(items[j], (fuel - 1) as usize, outs[j])
    }
}

pub open spec fn spec_changed_exprs_prefix(
    items: Seq<ir::IrExpr>,
    fuel: usize,
    n: int,
) -> bool
    decreases fuel, n as nat,
{
    if fuel < 2 || n <= 0 {
        false
    } else {
        spec_changed_exprs_prefix(items, fuel, n - 1)
            || (n <= items.len()
                && spec_changed_expr(items[n - 1], (fuel - 1) as usize))
    }
}

pub open spec fn spec_changed_exprs(items: Seq<ir::IrExpr>, fuel: usize) -> bool
    decreases fuel,
{
    spec_changed_exprs_prefix(items, fuel, items.len() as int)
}

pub open spec fn spec_walk_parts_ok(
    parts: Seq<ir::InterpPart>,
    fuel: usize,
    outs: Seq<ir::InterpPart>,
) -> bool
    decreases fuel,
{
    if fuel < 2 {
        outs == parts
    } else {
        outs.len() == parts.len()
            && forall|j: int| 0 <= j < parts.len()
                ==> #[trigger] parts[j] == parts[j] && (match parts[j] {
                    ir::InterpPart::Lit(_) => outs[j] == parts[j],
                    ir::InterpPart::Expr(x) => match outs[j] {
                        ir::InterpPart::Expr(ox) => {
                            spec_walk_expr_ok(*x, (fuel - 1) as usize, *ox)
                        }
                        _ => false,
                    },
                })
    }
}

pub open spec fn spec_changed_parts_prefix(
    parts: Seq<ir::InterpPart>,
    fuel: usize,
    n: int,
) -> bool
    decreases fuel, n as nat,
{
    if fuel < 2 || n <= 0 {
        false
    } else {
        spec_changed_parts_prefix(parts, fuel, n - 1)
            || (n <= parts.len() && match parts[n - 1] {
                ir::InterpPart::Lit(_) => false,
                ir::InterpPart::Expr(x) => {
                    spec_changed_expr(*x, (fuel - 1) as usize)
                }
            })
    }
}

pub open spec fn spec_changed_parts(parts: Seq<ir::InterpPart>, fuel: usize) -> bool
    decreases fuel,
{
    spec_changed_parts_prefix(parts, fuel, parts.len() as int)
}

pub open spec fn spec_walk_stmt_ok(
    s: ir::IrStmt,
    fuel: usize,
    out: ir::IrStmt,
) -> bool
    decreases fuel,
{
    if fuel < 3 {
        out == s
    } else {
        match s {
            ir::IrStmt::If { cond, then, elsifs, else_ } => match out {
                ir::IrStmt::If { cond: oc, then: ot, elsifs: oo, else_: oel } => {
                    spec_walk_expr_ok(cond, (fuel - 1) as usize, oc)
                        && spec_walk_stmts_ok(then@, (fuel - 1) as usize, ot@)
                        && spec_walk_elsifs_ok(elsifs@, (fuel - 1) as usize, oo@)
                        && spec_walk_stmts_ok(else_@, (fuel - 1) as usize, oel@)
                }
                _ => false,
            },
            ir::IrStmt::Assign { targets, expr, asm } => match out {
                ir::IrStmt::Assign { targets: ot, expr: oe, asm: oa } => {
                    ot@ == targets@ && oa == asm
                        && spec_walk_expr_ok(expr, (fuel - 1) as usize, oe)
                }
                _ => false,
            },
            ir::IrStmt::Expr(e) => match out {
                ir::IrStmt::Expr(oe) => {
                    spec_walk_expr_ok(e, (fuel - 1) as usize, oe)
                }
                _ => false,
            },
            ir::IrStmt::Output { value, newline, target } => match out {
                ir::IrStmt::Output { value: ov, newline: on, target: ot } => {
                    on == newline && ot == target
                        && spec_walk_expr_ok(value, (fuel - 1) as usize, ov)
                }
                _ => false,
            },
            ir::IrStmt::Return(Option::Some(e)) => match out {
                ir::IrStmt::Return(Option::Some(oe)) => {
                    spec_walk_expr_ok(e, (fuel - 1) as usize, oe)
                }
                _ => false,
            },
            ir::IrStmt::Exit(Option::Some(e)) => match out {
                ir::IrStmt::Exit(Option::Some(oe)) => {
                    spec_walk_expr_ok(e, (fuel - 1) as usize, oe)
                }
                _ => false,
            },
            ir::IrStmt::While { cond, body } => match out {
                ir::IrStmt::While { cond: oc, body: ob } => {
                    spec_walk_expr_ok(cond, (fuel - 1) as usize, oc)
                        && spec_walk_stmts_ok(body@, (fuel - 1) as usize, ob@)
                }
                _ => false,
            },
            ir::IrStmt::DoWhile { cond, body, until } => match out {
                ir::IrStmt::DoWhile { cond: oc, body: ob, until: ou } => {
                    ou == until
                        && spec_walk_expr_ok(cond, (fuel - 1) as usize, oc)
                        && spec_walk_stmts_ok(body@, (fuel - 1) as usize, ob@)
                }
                _ => false,
            },
            ir::IrStmt::Block(body) => match out {
                ir::IrStmt::Block(ob) => {
                    spec_walk_stmts_ok(body@, (fuel - 1) as usize, ob@)
                }
                _ => false,
            },
            ir::IrStmt::Function { name, params, body, named_blocks } => match out {
                ir::IrStmt::Function { name: on, params: op, body: ob, named_blocks: onb } => {
                    on == name && op@ == params@ && onb@ == named_blocks@
                        && spec_walk_stmts_ok(body@, (fuel - 1) as usize, ob@)
                }
                _ => false,
            },
            ir::IrStmt::Subshell(body) => match out {
                ir::IrStmt::Subshell(ob) => {
                    spec_walk_stmts_ok(body@, (fuel - 1) as usize, ob@)
                }
                _ => false,
            },
            ir::IrStmt::Background(body) => match out {
                ir::IrStmt::Background(ob) => {
                    spec_walk_stmts_ok(body@, (fuel - 1) as usize, ob@)
                }
                _ => false,
            },
            _ => out == s,
        }
    }
}

pub open spec fn spec_changed_stmt(s: ir::IrStmt, fuel: usize) -> bool
    decreases fuel,
{
    if fuel < 3 {
        false
    } else {
        match s {
            ir::IrStmt::If { cond, then, elsifs, else_ } => {
                spec_changed_expr(cond, (fuel - 1) as usize)
                    || spec_changed_stmts(then@, (fuel - 1) as usize)
                    || spec_changed_elsifs(elsifs@, (fuel - 1) as usize)
                    || spec_changed_stmts(else_@, (fuel - 1) as usize)
            }
            ir::IrStmt::Assign { expr, .. } => {
                spec_changed_expr(expr, (fuel - 1) as usize)
            }
            ir::IrStmt::Expr(e) => spec_changed_expr(e, (fuel - 1) as usize),
            ir::IrStmt::Output { value, .. } => {
                spec_changed_expr(value, (fuel - 1) as usize)
            }
            ir::IrStmt::Return(Option::Some(e)) => {
                spec_changed_expr(e, (fuel - 1) as usize)
            }
            ir::IrStmt::Exit(Option::Some(e)) => {
                spec_changed_expr(e, (fuel - 1) as usize)
            }
            ir::IrStmt::While { cond, body } => {
                spec_changed_expr(cond, (fuel - 1) as usize)
                    || spec_changed_stmts(body@, (fuel - 1) as usize)
            }
            ir::IrStmt::DoWhile { cond, body, .. } => {
                spec_changed_expr(cond, (fuel - 1) as usize)
                    || spec_changed_stmts(body@, (fuel - 1) as usize)
            }
            ir::IrStmt::Block(body)
            | ir::IrStmt::Function { body, .. }
            | ir::IrStmt::Subshell(body)
            | ir::IrStmt::Background(body) => {
                spec_changed_stmts(body@, (fuel - 1) as usize)
            }
            _ => false,
        }
    }
}

pub open spec fn spec_walk_stmts_ok(
    stmts: Seq<ir::IrStmt>,
    fuel: usize,
    outs: Seq<ir::IrStmt>,
) -> bool
    decreases fuel,
{
    if fuel < 2 {
        outs == stmts
    } else {
        outs.len() == stmts.len()
            && forall|j: int| 0 <= j < stmts.len()
                ==> spec_walk_stmt_ok(stmts[j], (fuel - 1) as usize, outs[j])
    }
}

pub open spec fn spec_changed_stmts_prefix(
    stmts: Seq<ir::IrStmt>,
    fuel: usize,
    n: int,
) -> bool
    decreases fuel, n as nat,
{
    if fuel < 2 || n <= 0 {
        false
    } else {
        spec_changed_stmts_prefix(stmts, fuel, n - 1)
            || (n <= stmts.len()
                && spec_changed_stmt(stmts[n - 1], (fuel - 1) as usize))
    }
}

pub open spec fn spec_changed_stmts(stmts: Seq<ir::IrStmt>, fuel: usize) -> bool
    decreases fuel,
{
    spec_changed_stmts_prefix(stmts, fuel, stmts.len() as int)
}

pub open spec fn spec_walk_elsif_ok(
    p: (ir::IrExpr, Vec<ir::IrStmt>),
    list_fuel: usize,
    out: (ir::IrExpr, Vec<ir::IrStmt>),
) -> bool {
    let (c, b) = p;
    let (oc, ob) = out;
    spec_walk_expr_ok(c, (list_fuel - 1) as usize, oc)
        && spec_walk_stmts_ok(b@, (list_fuel - 1) as usize, ob@)
}

pub open spec fn spec_walk_elsifs_ok(
    elsifs: Seq<(ir::IrExpr, Vec<ir::IrStmt>)>,
    fuel: usize,
    outs: Seq<(ir::IrExpr, Vec<ir::IrStmt>)>,
) -> bool
    decreases fuel,
{
    if fuel < 2 {
        outs == elsifs
    } else {
        outs.len() == elsifs.len()
            && forall|j: int| 0 <= j < elsifs.len()
                ==> #[trigger] elsifs[j] == elsifs[j] && {
                    let (c, b) = elsifs[j];
                    let (oc, ob) = outs[j];
                    spec_walk_expr_ok(c, (fuel - 1) as usize, oc)
                        && spec_walk_stmts_ok(b@, (fuel - 1) as usize, ob@)
                }
    }
}

pub open spec fn spec_changed_elsifs_prefix(
    elsifs: Seq<(ir::IrExpr, Vec<ir::IrStmt>)>,
    fuel: usize,
    n: int,
) -> bool
    decreases fuel, n as nat,
{
    if fuel < 2 || n <= 0 {
        false
    } else {
        spec_changed_elsifs_prefix(elsifs, fuel, n - 1)
            || (n <= elsifs.len() && {
                let (c, b) = elsifs[n - 1];
                spec_changed_expr(c, (fuel - 1) as usize)
                    || spec_changed_stmts(b@, (fuel - 1) as usize)
            })
    }
}

pub open spec fn spec_changed_elsifs(
    elsifs: Seq<(ir::IrExpr, Vec<ir::IrStmt>)>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    spec_changed_elsifs_prefix(elsifs, fuel, elsifs.len() as int)
}

pub open spec fn spec_walk_subs_ok(
    subs: Seq<ir::IrSub>,
    fuel: usize,
    outs: Seq<ir::IrSub>,
) -> bool
    decreases fuel,
{
    if fuel < 2 {
        outs == subs
    } else {
        outs.len() == subs.len()
            && forall|j: int| 0 <= j < subs.len()
                ==> #[trigger] subs[j] == subs[j] && (
                    outs[j].name == subs[j].name
                        && outs[j].params@ == subs[j].params@
                        && outs[j].param_defaults@ == subs[j].param_defaults@
                        && spec_walk_stmts_ok(
                            subs[j].body@, (fuel - 1) as usize, outs[j].body@)
                )
    }
}

pub open spec fn spec_changed_subs_prefix(
    subs: Seq<ir::IrSub>,
    fuel: usize,
    n: int,
) -> bool
    decreases fuel, n as nat,
{
    if fuel < 2 || n <= 0 {
        false
    } else {
        spec_changed_subs_prefix(subs, fuel, n - 1)
            || (n <= subs.len()
                && spec_changed_stmts(subs[n - 1].body@, (fuel - 1) as usize))
    }
}

pub open spec fn spec_changed_subs(subs: Seq<ir::IrSub>, fuel: usize) -> bool
    decreases fuel,
{
    spec_changed_subs_prefix(subs, fuel, subs.len() as int)
}

#[path = "../../src/transforms/ternary_desugar.rs"]
mod real;

} // verus!

fn main() {}
