// REAL-CODE PROOF of `src/transforms/inline_pure_fns.rs` — the shipped
// transform file is compiled into this proof crate with `#[path = ...]` and
// its real `expr_pure_f`, `leaf_value`, `getvar_replacement`, `subst_f`,
// `find_leaf`, `args_pure`, `rewrite_expr_f`, `rewrite_stmt_f`, helpers and
// `inline_pure_fns` bodies carry `#[cfg_attr(verus_only, verus_spec(...))]`
// contracts.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs, `proof!` blocks and `vstd` imports in the shipped file are
//     erased under the normal build.
//   * The `ir` module below is a STUB of `src/ir.rs` carrying only the node
//     surface this transform file touches. Its `Clone` impls are
//     `external_body` with `r == *self`.
//   * Every recursive walk carries one uniform `usize` fuel budget. The
//     wrappers pass `usize::MAX`; a node with `fuel < 2` does not descend,
//     and list helpers take the parent's fuel and give `fuel - 1` to each
//     child. Cutoffs are only for Verus termination and are unreachable on
//     any physically constructible input.
//
// PROVED (for every expression, statement, leaf list and fuel >= 1):
//   * `expr_pure(e)` matches `spec_pure`: leaf expressions are pure; allowed
//     calls are pure iff every argument is pure; BinOp/Array/Interpolate
//     recurse into every child; every other shape is impure.
//   * `leaf_value(s)` is `Some(e)` iff `s` is `Expr(e)` with `expr_pure(e)`.
//   * `getvar_replacement` returns `Some(args[idx-1])` exactly for a
//     `getVar("N")` whose first argument is a Str decimal index `idx` in
//     `1..=args.len()`.
//   * `subst(e, args)` matches `spec_subst_ok`: it replaces that `getVar`
//     node with the selected argument and recursively preserves the shape
//     and payload of every Call/BinOp/Array/Interpolate/other node.
//   * `find_leaf` and `args_pure` return exactly the first matching pure-leaf
//     body and the all-arguments-pure predicate.
//   * `rewrite_expr_f`/`rewrite_stmt_f` and their list/part/elsif/statement
//     helpers return exactly the rewrite relation `spec_rewrite_*` and report
//     `changed` iff a `fnCall` was actually inlined somewhere in the subtree:
//     only `fnCall("name", args...)` with a matching collected leaf and all
//     pure call arguments is replaced; branch values and all other shapes are
//     preserved; unknown conditions/statements return unchanged with `false`.
//   * `inline_pure_fns(stmts)` rewrites every statement with the leaves
//     collected from the old list and returns true iff some statement subtree
//     contained an inlined call.
//
// TRUSTED BOUNDARY (not proved here):
//   * `parse_usize_opt` is `external_body` in the shipped file: Verus does
//     not model `str::parse::<usize>`, so its decimal parser contract
//     (`spec_parse_usize`) is assumed (including the 64-bit overflow cap).
//   * the vstd specs for String/Vec/char/String-view primitives;
//   * the stub `ir` types and their `external_body` Clone equality specs
//     stand for the real IR types;
//   * value/trace equivalence of inlining (that substituting a pure leaf
//     preserves behaviour) is the standalone model's law in
//     `proofs/verus/inline_pure_fns.rs`, not re-proved here;
//   * the module has no unit tests of its own; `cargo check --lib` only
//     confirms the shipped normal build still compiles.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/inline_pure_fns_real.rs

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

pub struct Sigil;

pub struct AsmSpec;

pub struct AssignTarget {
    pub var: String,
    pub indices: Vec<IrExpr>,
}

pub enum InterpPart {
    Lit(String),
    Expr(Box<IrExpr>),
}

pub enum IrExpr {
    Str(String, StrStyle),
    Int(i64),
    Bool(bool),
    Var(String, Option<Sigil>),
    Call { func: String, args: Vec<IrExpr> },
    BinOp { lhs: Box<IrExpr>, op: BinOpKind, rhs: Box<IrExpr> },
    Array(Vec<IrExpr>),
    Interpolate(Vec<InterpPart>),
}

pub enum IrStmt {
    Expr(IrExpr),
    Assign { targets: Vec<AssignTarget>, expr: IrExpr, asm: Option<AsmSpec> },
    If {
        cond: IrExpr,
        then: Vec<IrStmt>,
        elsifs: Vec<(IrExpr, Vec<IrStmt>)>,
        else_: Vec<IrStmt>,
    },
    Function { name: String, body: Vec<IrStmt> },
}

impl Clone for StrStyle {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}
impl Clone for BinOpKind {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}
impl Clone for Sigil {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}
impl Clone for AsmSpec {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}
impl Clone for AssignTarget {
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

} // verus!
}

verus! {

// ---- fuel budget ---------------------------------------------------------

pub open spec fn spec_fuel() -> usize {
    usize::MAX
}

// ---- purity walk ---------------------------------------------------------

pub open spec fn spec_is_pure_call(func: Seq<char>) -> bool {
    func == "getVar"@ || func == "setVar"@ || func == "arith"@
        || func == "arithEval"@ || func == "arrayIndex"@ || func == "arraySet"@
        || func == "assign"@
}

pub open spec fn spec_pure_f(e: ir::IrExpr, fuel: usize) -> bool
    decreases fuel,
{
    if fuel == 0 {
        false
    } else {
        match e {
            ir::IrExpr::Str(_, _) | ir::IrExpr::Int(_) | ir::IrExpr::Bool(_)
            | ir::IrExpr::Var(_, _) => true,
            ir::IrExpr::Call { func, args } => {
                spec_is_pure_call(func@) && fuel >= 3
                    && spec_pure_items(args@, (fuel - 1) as usize)
            }
            ir::IrExpr::BinOp { lhs, rhs, .. } => {
                fuel >= 3
                    && spec_pure_f(*lhs, (fuel - 1) as usize)
                    && spec_pure_f(*rhs, (fuel - 1) as usize)
            }
            ir::IrExpr::Array(elems) => {
                fuel >= 3 && spec_pure_items(elems@, (fuel - 1) as usize)
            }
            ir::IrExpr::Interpolate(parts) => {
                fuel >= 3 && spec_pure_parts(parts@, (fuel - 1) as usize)
            }
            _ => false,
        }
    }
}

pub open spec fn spec_pure_items(items: Seq<ir::IrExpr>, fuel: usize) -> bool
    decreases fuel,
{
    if fuel < 2 {
        items.len() == 0
    } else {
        forall|j: int| 0 <= j < items.len()
            ==> spec_pure_f(items[j], (fuel - 1) as usize)
    }
}

pub open spec fn spec_pure_parts(parts: Seq<ir::InterpPart>, fuel: usize) -> bool
    decreases fuel,
{
    if fuel < 2 {
        parts.len() == 0
    } else {
        forall|j: int| 0 <= j < parts.len()
            ==> spec_pure_part(parts[j], (fuel - 1) as usize)
    }
}

pub open spec fn spec_pure_part(p: ir::InterpPart, fuel: usize) -> bool
    decreases fuel,
{
    match p {
        ir::InterpPart::Lit(_) => true,
        ir::InterpPart::Expr(x) => {
            if fuel >= 2 {
                spec_pure_f(*x, (fuel - 1) as usize)
            } else {
                false
            }
        }
    }
}

pub open spec fn spec_pure(e: ir::IrExpr) -> bool {
    spec_pure_f(e, spec_fuel())
}

// ---- decimal usize parse (trusted helper contract) ----------------------

pub open spec fn spec_digit(c: char) -> bool {
    '0' <= c && c <= '9'
}

pub open spec fn spec_digit_val(c: char) -> nat {
    ((c as nat) - ('0' as nat)) as nat
}

pub open spec fn spec_parse_usize_go(s: Seq<char>, i: int, acc: nat) -> Option<nat>
    decreases (s.len() - i) as nat,
{
    if i >= s.len() {
        Some(acc)
    } else if !spec_digit(s[i]) {
        None
    } else {
        let d = spec_digit_val(s[i]);
        if acc > ((18446744073709551615 as nat) - d) / 10 {
            None
        } else {
            spec_parse_usize_go(s, i + 1, acc * 10 + d)
        }
    }
}

pub open spec fn spec_parse_usize(s: Seq<char>) -> Option<nat> {
    spec_parse_usize_go(s, 0, 0)
}

// ---- leaf value ----------------------------------------------------------

pub open spec fn spec_leaf_value(s: ir::IrStmt) -> Option<ir::IrExpr> {
    match s {
        ir::IrStmt::Expr(e) => if spec_pure(e) { Some(e) } else { None },
        _ => None,
    }
}

// ---- substitution relation ----------------------------------------------

pub open spec fn spec_getvar_replacement(
    func: Seq<char>,
    a: Seq<ir::IrExpr>,
    args: Seq<ir::IrExpr>,
) -> Option<ir::IrExpr> {
    if func == "getVar"@ && a.len() > 0 {
        match a[0] {
            ir::IrExpr::Str(n, _) => match spec_parse_usize(n@) {
                Some(idx) => if 1 <= idx && idx <= args.len() {
                    Some(args[idx - 1])
                } else {
                    None
                },
                None => None,
            },
            _ => None,
        }
    } else {
        None
    }
}

pub open spec fn spec_part_subst_ok(
    p: ir::InterpPart,
    args: Seq<ir::IrExpr>,
    child_fuel: usize,
    out: ir::InterpPart,
) -> bool
{
    match p {
        ir::InterpPart::Lit(_) => out == p,
        ir::InterpPart::Expr(x) => match out {
            ir::InterpPart::Expr(ox) => spec_subst_ok(*x, args, child_fuel, *ox),
            _ => false,
        },
    }
}

pub open spec fn spec_subst_parts_ok(
    parts: Seq<ir::InterpPart>,
    args: Seq<ir::IrExpr>,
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
                        spec_subst_ok(*x, args, (fuel - 1) as usize, *ox)
                    }
                    _ => false,
                },
            })
    }
}

pub open spec fn spec_subst_items_ok(
    items: Seq<ir::IrExpr>,
    args: Seq<ir::IrExpr>,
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
            ==> spec_subst_ok(items[j], args, (fuel - 1) as usize, outs[j])
    }
}

pub open spec fn spec_subst_ok(
    e: ir::IrExpr,
    args: Seq<ir::IrExpr>,
    fuel: usize,
    out: ir::IrExpr,
) -> bool
    decreases fuel,
{
    if fuel == 0 {
        out == e
    } else {
        match e {
            ir::IrExpr::Call { func, args: a } => {
                match spec_getvar_replacement(func@, a@, args) {
                    Some(r) => out == r,
                    None => {
                        if fuel < 3 {
                            out == e
                        } else {
                            match out {
                                ir::IrExpr::Call { func: of, args: oa } => {
                                    of@ == func@
                                    && spec_subst_items_ok(
                                        a@, args, (fuel - 1) as usize, oa@)
                                }
                                _ => false,
                            }
                        }
                    }
                }
            }
            ir::IrExpr::BinOp { lhs, op, rhs } => {
                if fuel < 3 {
                    out == e
                } else {
                    match out {
                        ir::IrExpr::BinOp { lhs: ol, op: oo, rhs: orh } => {
                            oo == op
                            && spec_subst_ok(*lhs, args, (fuel - 1) as usize, *ol)
                            && spec_subst_ok(*rhs, args, (fuel - 1) as usize, *orh)
                        }
                        _ => false,
                    }
                }
            }
            ir::IrExpr::Array(elems) => {
                if fuel < 3 {
                    out == e
                } else {
                    match out {
                        ir::IrExpr::Array(oe) => {
                            spec_subst_items_ok(
                                elems@, args, (fuel - 1) as usize, oe@)
                        }
                        _ => false,
                    }
                }
            }
            ir::IrExpr::Interpolate(parts) => {
                if fuel < 3 {
                    out == e
                } else {
                    match out {
                        ir::IrExpr::Interpolate(op) => {
                            spec_subst_parts_ok(
                                parts@, args, (fuel - 1) as usize, op@)
                        }
                        _ => false,
                    }
                }
            }
            _ => out == e,
        }
    }
}

// ---- leaves and rewrite relations ---------------------------------------

pub open spec fn spec_all_pure(args: Seq<ir::IrExpr>) -> bool {
    forall|j: int| 0 <= j < args.len() ==> spec_pure_f(args[j], spec_fuel())
}

pub open spec fn spec_find_leaf_from(
    leaves: Seq<(String, ir::IrExpr)>,
    name: Seq<char>,
    i: int,
) -> Option<ir::IrExpr>
    decreases (leaves.len() - i) as nat,
{
    if i >= leaves.len() {
        None
    } else {
        let (n, b) = leaves[i];
        if n@ == name {
            Some(b)
        } else {
            spec_find_leaf_from(leaves, name, i + 1)
        }
    }
}

pub open spec fn spec_find_leaf(
    leaves: Seq<(String, ir::IrExpr)>,
    name: Seq<char>,
) -> Option<ir::IrExpr> {
    spec_find_leaf_from(leaves, name, 0)
}

pub open spec fn spec_collect_leaves_upto(
    stmts: Seq<ir::IrStmt>,
    n: int,
) -> Seq<(String, ir::IrExpr)>
    decreases n as nat,
{
    if n <= 0 {
        Seq::empty()
    } else {
        let prev = spec_collect_leaves_upto(stmts, n - 1);
        if n > stmts.len() {
            prev
        } else {
            match stmts[n - 1] {
                ir::IrStmt::Function { name, body } => {
                    if body@.len() == 1 {
                        match spec_leaf_value(body@[0]) {
                            Some(v) => prev.push((name, v)),
                            None => prev,
                        }
                    } else {
                        prev
                    }
                }
                _ => prev,
            }
        }
    }
}

pub open spec fn spec_collect_leaves(
    stmts: Seq<ir::IrStmt>,
) -> Seq<(String, ir::IrExpr)> {
    spec_collect_leaves_upto(stmts, stmts.len() as int)
}

pub open spec fn spec_call_args(args: Seq<ir::IrExpr>) -> Seq<ir::IrExpr> {
    if args.len() >= 1 {
        args.subrange(1, args.len() as int)
    } else {
        Seq::empty()
    }
}

pub open spec fn spec_inline_match(
    func: Seq<char>,
    args: Seq<ir::IrExpr>,
    leaves: Seq<(String, ir::IrExpr)>,
) -> bool {
    func == "fnCall"@ && args.len() >= 1 && (match args[0] {
        ir::IrExpr::Str(name, _) => {
            spec_all_pure(spec_call_args(args)) && spec_find_leaf(leaves, name@) is Some
        }
        _ => false,
    })
}

pub open spec fn spec_inline_body(
    func: Seq<char>,
    args: Seq<ir::IrExpr>,
    leaves: Seq<(String, ir::IrExpr)>,
) -> ir::IrExpr {
    if args.len() >= 1 {
        match args[0] {
            ir::IrExpr::Str(name, _) => match spec_find_leaf(leaves, name@) {
                Some(b) => b,
                None => ir::IrExpr::Int(0),
            },
            _ => ir::IrExpr::Int(0),
        }
    } else {
        ir::IrExpr::Int(0)
    }
}

pub open spec fn spec_changed_expr(
    e: ir::IrExpr,
    leaves: Seq<(String, ir::IrExpr)>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    if fuel < 3 {
        false
    } else {
        match e {
            ir::IrExpr::Call { func, args } => {
                if spec_inline_match(func@, args@, leaves) {
                    true
                } else {
                    spec_changed_exprs(args@, leaves, (fuel - 1) as usize)
                }
            }
            ir::IrExpr::BinOp { lhs, rhs, .. } => {
                spec_changed_expr(*lhs, leaves, (fuel - 1) as usize)
                || spec_changed_expr(*rhs, leaves, (fuel - 1) as usize)
            }
            ir::IrExpr::Array(elems) => {
                spec_changed_exprs(elems@, leaves, (fuel - 1) as usize)
            }
            ir::IrExpr::Interpolate(parts) => {
                spec_changed_parts(parts@, leaves, (fuel - 1) as usize)
            }
            _ => false,
        }
    }
}

pub open spec fn spec_changed_exprs_prefix(
    items: Seq<ir::IrExpr>,
    leaves: Seq<(String, ir::IrExpr)>,
    fuel: usize,
    n: int,
) -> bool
    decreases fuel, n as nat,
{
    if fuel < 2 || n <= 0 {
        false
    } else {
        spec_changed_exprs_prefix(items, leaves, fuel, n - 1)
        || (n <= items.len()
            && spec_changed_expr(items[n - 1], leaves, (fuel - 1) as usize))
    }
}

pub open spec fn spec_changed_exprs(
    items: Seq<ir::IrExpr>,
    leaves: Seq<(String, ir::IrExpr)>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    spec_changed_exprs_prefix(items, leaves, fuel, items.len() as int)
}

pub open spec fn spec_changed_parts_prefix(
    parts: Seq<ir::InterpPart>,
    leaves: Seq<(String, ir::IrExpr)>,
    fuel: usize,
    n: int,
) -> bool
    decreases fuel, n as nat,
{
    if fuel < 2 || n <= 0 {
        false
    } else {
        spec_changed_parts_prefix(parts, leaves, fuel, n - 1)
        || (n <= parts.len() && match parts[n - 1] {
            ir::InterpPart::Lit(_) => false,
            ir::InterpPart::Expr(x) => {
                spec_changed_expr(*x, leaves, (fuel - 1) as usize)
            }
        })
    }
}

pub open spec fn spec_changed_parts(
    parts: Seq<ir::InterpPart>,
    leaves: Seq<(String, ir::IrExpr)>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    spec_changed_parts_prefix(parts, leaves, fuel, parts.len() as int)
}

pub open spec fn spec_changed_stmt(
    s: ir::IrStmt,
    leaves: Seq<(String, ir::IrExpr)>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    if fuel < 3 {
        false
    } else {
        match s {
            ir::IrStmt::Expr(e) => spec_changed_expr(e, leaves, (fuel - 1) as usize),
            ir::IrStmt::Assign { expr, .. } => {
                spec_changed_expr(expr, leaves, (fuel - 1) as usize)
            }
            ir::IrStmt::If { cond, then, elsifs, else_ } => {
                spec_changed_expr(cond, leaves, (fuel - 1) as usize)
                || spec_changed_stmts(then@, leaves, (fuel - 1) as usize)
                || spec_changed_elsifs(elsifs@, leaves, (fuel - 1) as usize)
                || spec_changed_stmts(else_@, leaves, (fuel - 1) as usize)
            }
            _ => false,
        }
    }
}

pub open spec fn spec_changed_stmts_prefix(
    stmts: Seq<ir::IrStmt>,
    leaves: Seq<(String, ir::IrExpr)>,
    fuel: usize,
    n: int,
) -> bool
    decreases fuel, n as nat,
{
    if fuel < 2 || n <= 0 {
        false
    } else {
        spec_changed_stmts_prefix(stmts, leaves, fuel, n - 1)
        || (n <= stmts.len()
            && spec_changed_stmt(stmts[n - 1], leaves, (fuel - 1) as usize))
    }
}

pub open spec fn spec_changed_stmts(
    stmts: Seq<ir::IrStmt>,
    leaves: Seq<(String, ir::IrExpr)>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    spec_changed_stmts_prefix(stmts, leaves, fuel, stmts.len() as int)
}

pub open spec fn spec_changed_elsifs_prefix(
    elsifs: Seq<(ir::IrExpr, Vec<ir::IrStmt>)>,
    leaves: Seq<(String, ir::IrExpr)>,
    fuel: usize,
    n: int,
) -> bool
    decreases fuel, n as nat,
{
    if fuel < 2 || n <= 0 {
        false
    } else {
        spec_changed_elsifs_prefix(elsifs, leaves, fuel, n - 1)
        || (n <= elsifs.len() && {
            let (c, b) = elsifs[n - 1];
            spec_changed_expr(c, leaves, (fuel - 1) as usize)
            || spec_changed_stmts(b@, leaves, (fuel - 1) as usize)
        })
    }
}

pub open spec fn spec_changed_elsifs(
    elsifs: Seq<(ir::IrExpr, Vec<ir::IrStmt>)>,
    leaves: Seq<(String, ir::IrExpr)>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    spec_changed_elsifs_prefix(elsifs, leaves, fuel, elsifs.len() as int)
}

pub open spec fn spec_rewrite_expr_ok(
    e: ir::IrExpr,
    leaves: Seq<(String, ir::IrExpr)>,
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
                if spec_inline_match(func@, args@, leaves) {
                    spec_subst_ok(
                        spec_inline_body(func@, args@, leaves),
                        spec_call_args(args@),
                        spec_fuel(),
                        out,
                    )
                } else {
                    match out {
                        ir::IrExpr::Call { func: of, args: oa } => {
                            of@ == func@
                            && spec_rewrite_exprs_ok(
                                args@, leaves, (fuel - 1) as usize, oa@)
                        }
                        _ => false,
                    }
                }
            }
            ir::IrExpr::BinOp { lhs, op, rhs } => {
                match out {
                    ir::IrExpr::BinOp { lhs: ol, op: oo, rhs: orh } => {
                        oo == op
                        && spec_rewrite_expr_ok(*lhs, leaves, (fuel - 1) as usize, *ol)
                        && spec_rewrite_expr_ok(*rhs, leaves, (fuel - 1) as usize, *orh)
                    }
                    _ => false,
                }
            }
            ir::IrExpr::Array(elems) => {
                match out {
                    ir::IrExpr::Array(oe) => {
                        spec_rewrite_exprs_ok(
                            elems@, leaves, (fuel - 1) as usize, oe@)
                    }
                    _ => false,
                }
            }
            ir::IrExpr::Interpolate(parts) => {
                match out {
                    ir::IrExpr::Interpolate(op) => {
                        spec_rewrite_parts_ok(
                            parts@, leaves, (fuel - 1) as usize, op@)
                    }
                    _ => false,
                }
            }
            _ => out == e,
        }
    }
}

pub open spec fn spec_rewrite_exprs_ok(
    items: Seq<ir::IrExpr>,
    leaves: Seq<(String, ir::IrExpr)>,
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
            ==> spec_rewrite_expr_ok(items[j], leaves, (fuel - 1) as usize, outs[j])
    }
}

pub open spec fn spec_rewrite_part_ok(
    p: ir::InterpPart,
    leaves: Seq<(String, ir::IrExpr)>,
    child_fuel: usize,
    out: ir::InterpPart,
) -> bool
{
    match p {
        ir::InterpPart::Lit(_) => out == p,
        ir::InterpPart::Expr(x) => match out {
            ir::InterpPart::Expr(ox) => {
                spec_rewrite_expr_ok(*x, leaves, child_fuel, *ox)
            }
            _ => false,
        },
    }
}

pub open spec fn spec_rewrite_parts_ok(
    parts: Seq<ir::InterpPart>,
    leaves: Seq<(String, ir::IrExpr)>,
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
                        spec_rewrite_expr_ok(*x, leaves, (fuel - 1) as usize, *ox)
                    }
                    _ => false,
                },
            })
    }
}

pub open spec fn spec_rewrite_stmt_ok(
    s: ir::IrStmt,
    leaves: Seq<(String, ir::IrExpr)>,
    fuel: usize,
    out: ir::IrStmt,
) -> bool
    decreases fuel,
{
    if fuel < 3 {
        out == s
    } else {
        match s {
            ir::IrStmt::Expr(e) => match out {
                ir::IrStmt::Expr(oe) => {
                    spec_rewrite_expr_ok(e, leaves, (fuel - 1) as usize, oe)
                }
                _ => false,
            },
            ir::IrStmt::Assign { targets, expr, asm } => match out {
                ir::IrStmt::Assign { targets: ot, expr: oe, asm: oa } => {
                    ot@ == targets@
                    && oa == asm
                    && spec_rewrite_expr_ok(expr, leaves, (fuel - 1) as usize, oe)
                }
                _ => false,
            },
            ir::IrStmt::If { cond, then, elsifs, else_ } => match out {
                ir::IrStmt::If { cond: oc, then: ot, elsifs: oo, else_: oel } => {
                    spec_rewrite_expr_ok(cond, leaves, (fuel - 1) as usize, oc)
                    && spec_rewrite_stmts_ok(then@, leaves, (fuel - 1) as usize, ot@)
                    && spec_rewrite_elsifs_ok(
                        elsifs@, leaves, (fuel - 1) as usize, oo@)
                    && spec_rewrite_stmts_ok(else_@, leaves, (fuel - 1) as usize, oel@)
                }
                _ => false,
            },
            _ => out == s,
        }
    }
}

pub open spec fn spec_rewrite_stmts_ok(
    stmts: Seq<ir::IrStmt>,
    leaves: Seq<(String, ir::IrExpr)>,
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
            ==> spec_rewrite_stmt_ok(stmts[j], leaves, (fuel - 1) as usize, outs[j])
    }
}

pub open spec fn spec_rewrite_elsif_ok(
    p: (ir::IrExpr, Vec<ir::IrStmt>),
    leaves: Seq<(String, ir::IrExpr)>,
    child_fuel: usize,
    out: (ir::IrExpr, Vec<ir::IrStmt>),
) -> bool
{
    let (c, b) = p;
    let (oc, ob) = out;
    spec_rewrite_expr_ok(c, leaves, child_fuel, oc)
    && spec_rewrite_stmts_ok(b@, leaves, child_fuel, ob@)
}

pub open spec fn spec_rewrite_elsifs_ok(
    elsifs: Seq<(ir::IrExpr, Vec<ir::IrStmt>)>,
    leaves: Seq<(String, ir::IrExpr)>,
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
                spec_rewrite_expr_ok(c, leaves, (fuel - 1) as usize, oc)
                && spec_rewrite_stmts_ok(b@, leaves, (fuel - 1) as usize, ob@)
            }
    }
}

} // verus!

#[path = "../../src/transforms/inline_pure_fns.rs"]
mod real;

fn main() {}
