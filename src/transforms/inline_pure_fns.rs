//! inline-pure-fns — inline pure, non-recursive LEAF functions at their
//! `fnCall` sites (stalled estree-20260813-182431-inline-pure-fns,
//! converted to a marketplace offer).
//!
//! name: inline-pure-fns
//! depends: []
//! prereqs: []
//! invariant: ONLY single-expression pure-leaf functions are inlined
//!   (body is one IrStmt::Expr of getVar/setVar/arith/arrayIndex — the
//!   get_cell → map_get chain class; ~1500–2300 sh2.fnCall dispatches per
//!   frame on MIMEcroft). The positional reads (getVar("N")) substitute
//!   the call's Nth arg; calls with IMPURE args (capture/exec/…) refuse.
//!   Every other function (multi-stmt, If, recursion, subprocess) is left
//!   untouched — refuse > guess. Pure leaves have no process/redirect/
//!   subshell, so inlining is behaviourally identical.
//! scope: [estree] (the sh2.* fnCall dispatch; other backends may adopt)
//! updates: inline-pure-fns (v1 in done/ had Array-shape compile errors — this re-offer fixes them)

#[cfg(verus_only)]
use vstd::prelude::*;
#[cfg(verus_only)]
use vstd::string::*;

use crate::ir::{IrExpr, IrStmt, InterpPart};

/// `n.parse::<usize>().ok()`.  The body is trusted under Verus because the
/// standard-library parser is not modelled; its contract is the decimal
/// spec `spec_parse_usize`.
#[cfg_attr(verus_only, verus_verify(external_body))]
#[cfg_attr(verus_only, verus_spec(r =>
    ensures
        r is Some <==> crate::spec_parse_usize(n@) is Some,
        r is Some ==> r->Some_0 as int == crate::spec_parse_usize(n@)->Some_0 as int,
))]
fn parse_usize_opt(n: &str) -> Option<usize> {
    n.parse::<usize>().ok()
}

/// Pure = no capture/exec/process/pipeline — store/arith reads+writes only.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_pure(*e),
))]
fn expr_pure(e: &IrExpr) -> bool {
    expr_pure_f(e, usize::MAX)
}

/// Fuel-bounded purity walk. The wrapper passes `usize::MAX`; the `fuel < 2`
/// cutoff exists only for termination and is unreachable on real inputs.
#[cfg_attr(verus_only, verus_spec(r =>
    requires fuel >= 1,
    ensures r == crate::spec_pure_f(*e, fuel),
    decreases fuel,
))]
fn expr_pure_f(e: &IrExpr, fuel: usize) -> bool {
    match e {
        IrExpr::Str(_, _) | IrExpr::Int(_) | IrExpr::Bool(_) | IrExpr::Var(_, _) => true,
        IrExpr::Call { func, args } => {
            if func.as_str() == "getVar"
                || func.as_str() == "setVar"
                || func.as_str() == "arith"
                || func.as_str() == "arithEval"
                || func.as_str() == "arrayIndex"
                || func.as_str() == "arraySet"
                || func.as_str() == "assign"
            {
                if fuel < 3 {
                    false
                } else {
                    expr_items_pure_f(args, fuel - 1)
                }
            } else {
                false
            }
        }
        IrExpr::BinOp { lhs, op, rhs } => {
            let _ = op;
            if fuel < 3 {
                false
            } else {
                expr_pure_f(lhs, fuel - 1) && expr_pure_f(rhs, fuel - 1)
            }
        }
        IrExpr::Array(elems) => {
            if fuel < 3 {
                false
            } else {
                expr_items_pure_f(elems, fuel - 1)
            }
        }
        IrExpr::Interpolate(parts) => {
            if fuel < 3 {
                false
            } else {
                expr_parts_pure_f(parts, fuel - 1)
            }
        }
        _ => false,
    }
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires fuel >= 2,
    ensures r == crate::spec_pure_items(items@, fuel),
    decreases fuel,
))]
fn expr_items_pure_f(items: &Vec<IrExpr>, fuel: usize) -> bool {
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        0 <= i <= items@.len(),
        fuel >= 2,
        forall|j: int| 0 <= j < i ==> crate::spec_pure_f(items@[j], (fuel - 1) as usize),
        decreases items@.len() - i,
    ))]
    while i < items.len() {
        if !expr_pure_f(&items[i], fuel - 1) {
            return false;
        }
        i += 1;
    }
    true
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires fuel >= 2,
    ensures r == crate::spec_pure_parts(parts@, fuel),
    decreases fuel,
))]
fn expr_parts_pure_f(parts: &Vec<InterpPart>, fuel: usize) -> bool {
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        0 <= i <= parts@.len(),
        fuel >= 2,
        forall|j: int| 0 <= j < i ==> crate::spec_pure_part(parts@[j], (fuel - 1) as usize),
        decreases parts@.len() - i,
    ))]
    while i < parts.len() {
        if !expr_part_pure_f(&parts[i], fuel - 1) {
            return false;
        }
        i += 1;
    }
    true
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires fuel >= 1,
    ensures r == crate::spec_pure_part(*p, fuel),
    decreases fuel,
))]
fn expr_part_pure_f(p: &InterpPart, fuel: usize) -> bool {
    match p {
        InterpPart::Lit(_) => true,
        InterpPart::Expr(x) => {
            if fuel < 2 {
                false
            } else {
                expr_pure_f(x, fuel - 1)
            }
        }
    }
}

/// A single-expression pure leaf: `IrStmt::Expr(pure)`.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_leaf_value(*s),
))]
fn leaf_value(s: &IrStmt) -> Option<IrExpr> {
    match s {
        IrStmt::Expr(e) if expr_pure(e) => Some(e.clone()),
        _ => None,
    }
}

/// The positional-read replacement for one `getVar("N")` call, if it has a
/// parseable 1-based index inside the call arguments.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures
        r is Some <==> crate::spec_getvar_replacement(func@, a@, args@) is Some,
        r is Some ==> r->Some_0 == crate::spec_getvar_replacement(func@, a@, args@)->Some_0,
))]
fn getvar_replacement(func: &str, a: &Vec<IrExpr>, args: &[IrExpr]) -> Option<IrExpr> {
    if func == "getVar" && a.len() > 0 {
        if let IrExpr::Str(n, _) = &a[0] {
            if let Some(idx) = parse_usize_opt(n) {
                if idx >= 1 && idx <= args.len() {
                    return Some(args[idx - 1].clone());
                }
            }
        }
    }
    None
}

/// Substitute the function's positional reads (getVar("N")) with the call's
/// Nth arg; recurse into every other expression shape unchanged.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures crate::spec_subst_ok(*e, args@, crate::spec_fuel(), r),
))]
fn subst(e: &IrExpr, args: &[IrExpr]) -> IrExpr {
    subst_f(e, args, usize::MAX)
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires fuel >= 1,
    ensures crate::spec_subst_ok(*e, args@, fuel, r),
    decreases fuel,
))]
fn subst_f(e: &IrExpr, args: &[IrExpr], fuel: usize) -> IrExpr {
    match e {
        IrExpr::Call { func, args: a } => {
            if let Some(rep) = getvar_replacement(func, a, args) {
                return rep;
            }
            if fuel < 3 {
                return e.clone();
            }
            let new_args = subst_items_f(a, args, fuel - 1);
            IrExpr::Call {
                func: func.clone(),
                args: new_args,
            }
        }
        IrExpr::BinOp { lhs, op, rhs } => {
            if fuel < 3 {
                return e.clone();
            }
            IrExpr::BinOp {
                lhs: Box::new(subst_f(lhs, args, fuel - 1)),
                op: op.clone(),
                rhs: Box::new(subst_f(rhs, args, fuel - 1)),
            }
        }
        IrExpr::Array(elems) => {
            if fuel < 3 {
                return e.clone();
            }
            IrExpr::Array(subst_items_f(elems, args, fuel - 1))
        }
        IrExpr::Interpolate(parts) => {
            if fuel < 3 {
                return e.clone();
            }
            IrExpr::Interpolate(subst_parts_f(parts, args, fuel - 1))
        }
        other => other.clone(),
    }
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires fuel >= 2,
    ensures crate::spec_subst_items_ok(items@, args@, fuel, r@),
    decreases fuel,
))]
fn subst_items_f(items: &Vec<IrExpr>, args: &[IrExpr], fuel: usize) -> Vec<IrExpr> {
    let mut out: Vec<IrExpr> = Vec::new();
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        0 <= i <= items@.len(),
        fuel >= 2,
        out@.len() == i,
        forall|j: int| 0 <= j < i
            ==> crate::spec_subst_ok(items@[j], args@, (fuel - 1) as usize, out@[j]),
        decreases items@.len() - i,
    ))]
    while i < items.len() {
        let v = subst_f(&items[i], args, fuel - 1);
        out.push(v);
        i += 1;
    }
    out
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires fuel >= 2,
    ensures crate::spec_subst_parts_ok(parts@, args@, fuel, r@),
    decreases fuel,
))]
fn subst_parts_f(parts: &Vec<InterpPart>, args: &[IrExpr], fuel: usize) -> Vec<InterpPart> {
    let mut out: Vec<InterpPart> = Vec::new();
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        0 <= i <= parts@.len(),
        fuel >= 2,
        out@.len() == i,
        forall|j: int| 0 <= j < i
            ==> crate::spec_part_subst_ok(
                parts@[j], args@, (fuel - 1) as usize, out@[j]),
        decreases parts@.len() - i,
    ))]
    while i < parts.len() {
        let v = match &parts[i] {
            InterpPart::Lit(_) => parts[i].clone(),
            InterpPart::Expr(x) => InterpPart::Expr(Box::new(subst_f(x, args, fuel - 1))),
        };
        out.push(v);
        i += 1;
    }
    out
}

/// Is every call argument pure?  Used by the `fnCall` inlining gate.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_all_pure(args@),
))]
fn args_pure(args: &[IrExpr]) -> bool {
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        0 <= i <= args@.len(),
        forall|j: int| 0 <= j < i ==> crate::spec_pure_f(args@[j], crate::spec_fuel()),
        decreases args@.len() - i,
    ))]
    while i < args.len() {
        if !expr_pure(&args[i]) {
            return false;
        }
        i += 1;
    }
    true
}

/// First collected leaf with this name, as a cloned body.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_find_leaf(leaves@, name@),
))]
fn find_leaf(leaves: &[(String, IrExpr)], name: &str) -> Option<IrExpr> {
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        0 <= i <= leaves@.len(),
        crate::spec_find_leaf(leaves@, name@)
            == crate::spec_find_leaf_from(leaves@, name@, i as int),
        decreases leaves@.len() - i,
    ))]
    while i < leaves.len() {
        if leaves[i].0.as_str() == name {
            return Some(leaves[i].1.clone());
        }
        i += 1;
    }
    None
}

/// Rewrite one statement's fnCall sites: `fnCall("name", pure-args…)` where
/// `name` is a pure leaf → the substituted leaf expression.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures
        crate::spec_rewrite_stmt_ok(*s, leaves@, crate::spec_fuel(), r.0),
        r.1 == crate::spec_changed_stmt(*s, leaves@, crate::spec_fuel()),
))]
fn rewrite_stmt(s: &IrStmt, leaves: &[(String, IrExpr)]) -> (IrStmt, bool) {
    rewrite_stmt_f(s, leaves, usize::MAX)
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires fuel >= 1,
    ensures
        crate::spec_rewrite_stmt_ok(*s, leaves@, fuel, r.0),
        r.1 == crate::spec_changed_stmt(*s, leaves@, fuel),
    decreases fuel,
))]
fn rewrite_stmt_f(s: &IrStmt, leaves: &[(String, IrExpr)], fuel: usize) -> (IrStmt, bool) {
    if fuel < 3 {
        return (s.clone(), false);
    }
    match s {
        IrStmt::Expr(e) => {
            let (ne, c) = rewrite_expr_f(e, leaves, fuel - 1);
            (IrStmt::Expr(ne), c)
        }
        IrStmt::Assign { targets, expr, asm, .. } => {
            let (ne, c) = rewrite_expr_f(expr, leaves, fuel - 1);
            (
                IrStmt::Assign {
                    targets: targets.clone(),
                    expr: ne,
                    asm: asm.clone(),
                },
                c,
            )
        }
        IrStmt::If {
            cond,
            then,
            elsifs,
            else_,
        } => {
            let (ncond, c1) = rewrite_expr_f(cond, leaves, fuel - 1);
            let (nthen, c2) = rewrite_stmts_f(then, leaves, fuel - 1);
            let (nelsifs, c3) = rewrite_elsifs_f(elsifs, leaves, fuel - 1);
            let (nelse, c4) = rewrite_stmts_f(else_, leaves, fuel - 1);
            (
                IrStmt::If {
                    cond: ncond,
                    then: nthen,
                    elsifs: nelsifs,
                    else_: nelse,
                },
                c1 || c2 || c3 || c4,
            )
        }
        other => (other.clone(), false),
    }
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires fuel >= 1,
    ensures
        crate::spec_rewrite_stmts_ok(stmts@, leaves@, fuel, r.0@),
        r.1 == crate::spec_changed_stmts(stmts@, leaves@, fuel),
    decreases fuel,
))]
fn rewrite_stmts_f(
    stmts: &Vec<IrStmt>,
    leaves: &[(String, IrExpr)],
    fuel: usize,
) -> (Vec<IrStmt>, bool) {
    if fuel < 2 {
        return (stmts.clone(), false);
    }
    let mut out: Vec<IrStmt> = Vec::new();
    let mut changed = false;
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        0 <= i <= stmts@.len(),
        fuel >= 2,
        out@.len() == i,
        changed == crate::spec_changed_stmts_prefix(stmts@, leaves@, fuel, i as int),
        forall|j: int| 0 <= j < i
            ==> crate::spec_rewrite_stmt_ok(
                stmts@[j], leaves@, (fuel - 1) as usize, out@[j]),
        decreases stmts@.len() - i,
    ))]
    while i < stmts.len() {
        let (ns, c) = rewrite_stmt_f(&stmts[i], leaves, fuel - 1);
        out.push(ns);
        changed = changed || c;
        i += 1;
    }
    (out, changed)
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires fuel >= 2,
    ensures
        crate::spec_rewrite_elsifs_ok(elsifs@, leaves@, fuel, r.0@),
        r.1 == crate::spec_changed_elsifs(elsifs@, leaves@, fuel),
    decreases fuel,
))]
fn rewrite_elsifs_f(
    elsifs: &Vec<(IrExpr, Vec<IrStmt>)>,
    leaves: &[(String, IrExpr)],
    fuel: usize,
) -> (Vec<(IrExpr, Vec<IrStmt>)>, bool) {
    let mut out: Vec<(IrExpr, Vec<IrStmt>)> = Vec::new();
    let mut changed = false;
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        0 <= i <= elsifs@.len(),
        fuel >= 2,
        out@.len() == i,
        changed == crate::spec_changed_elsifs_prefix(elsifs@, leaves@, fuel, i as int),
        forall|j: int| 0 <= j < i
            ==> crate::spec_rewrite_elsif_ok(
                elsifs@[j], leaves@, (fuel - 1) as usize, out@[j]),
        decreases elsifs@.len() - i,
    ))]
    while i < elsifs.len() {
        let (nc, c1) = rewrite_expr_f(&elsifs[i].0, leaves, fuel - 1);
        let (nb, c2) = rewrite_stmts_f(&elsifs[i].1, leaves, fuel - 1);
        out.push((nc, nb));
        changed = changed || c1 || c2;
        i += 1;
    }
    (out, changed)
}

#[cfg_attr(verus_only, verus_spec(r =>
    ensures
        crate::spec_rewrite_expr_ok(*e, leaves@, crate::spec_fuel(), r.0),
        r.1 == crate::spec_changed_expr(*e, leaves@, crate::spec_fuel()),
))]
fn rewrite_expr(e: &IrExpr, leaves: &[(String, IrExpr)]) -> (IrExpr, bool) {
    rewrite_expr_f(e, leaves, usize::MAX)
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires fuel >= 1,
    ensures
        crate::spec_rewrite_expr_ok(*e, leaves@, fuel, r.0),
        r.1 == crate::spec_changed_expr(*e, leaves@, fuel),
    decreases fuel,
))]
fn rewrite_expr_f(e: &IrExpr, leaves: &[(String, IrExpr)], fuel: usize) -> (IrExpr, bool) {
    if fuel < 3 {
        let r = (e.clone(), false);
        #[cfg(verus_only)]
        proof! {
            assert(crate::spec_rewrite_expr_ok(*e, leaves@, fuel, r.0));
            assert(r.1 == crate::spec_changed_expr(*e, leaves@, fuel));
        }
        return r;
    }
    match e {
        IrExpr::Call { func, args } => {
            if func.as_str() == "fnCall" && args.len() >= 1 {
                if let IrExpr::Str(name, _) = &args[0] {
                    let call_args = &args[1..];
                    #[cfg(verus_only)]
                    proof! {
                        assert(call_args@ == crate::spec_call_args(args@));
                    }
                    if args_pure(call_args) {
                        if let Some(body) = find_leaf(leaves, name.as_str()) {
                            let result = subst(&body, call_args);
                            #[cfg(verus_only)]
                            proof! {
                                assert(func@ == "fnCall"@);
                                assert(args@.len() >= 1);
                                assert(crate::spec_all_pure(crate::spec_call_args(args@)));
                                assert(crate::spec_find_leaf(leaves@, name@) == Some(body));
                                assert(crate::spec_inline_match(func@, args@, leaves@));
                                assert(crate::spec_inline_body(func@, args@, leaves@) == body);
                                assert(crate::spec_rewrite_expr_ok(*e, leaves@, fuel, result));
                                assert(true == crate::spec_changed_expr(*e, leaves@, fuel));
                            }
                            return (result, true);
                        }
                    }
                }
            }
            let (new_args, c) = rewrite_exprs_f(args, leaves, fuel - 1);
            let func2 = func.clone();
            #[cfg(verus_only)]
            proof! {
                assert(func2@ == func@);
                assert(!crate::spec_inline_match(func@, args@, leaves@));
            }
            let result = IrExpr::Call {
                func: func2,
                args: new_args,
            };
            #[cfg(verus_only)]
            proof! {
                assert(crate::spec_rewrite_expr_ok(*e, leaves@, fuel, result));
                assert(c == crate::spec_changed_expr(*e, leaves@, fuel));
            }
            (result, c)
        }
        IrExpr::BinOp { lhs, op, rhs } => {
            let (nl, c1) = rewrite_expr_f(lhs, leaves, fuel - 1);
            let (nr, c2) = rewrite_expr_f(rhs, leaves, fuel - 1);
            let result = IrExpr::BinOp {
                lhs: Box::new(nl),
                op: op.clone(),
                rhs: Box::new(nr),
            };
            let ch = c1 || c2;
            #[cfg(verus_only)]
            proof! {
                assert(crate::spec_rewrite_expr_ok(*e, leaves@, fuel, result));
                assert(ch == crate::spec_changed_expr(*e, leaves@, fuel));
            }
            (result, ch)
        }
        IrExpr::Array(elems) => {
            let (ne, c) = rewrite_exprs_f(elems, leaves, fuel - 1);
            let result = IrExpr::Array(ne);
            #[cfg(verus_only)]
            proof! {
                assert(crate::spec_rewrite_expr_ok(*e, leaves@, fuel, result));
                assert(c == crate::spec_changed_expr(*e, leaves@, fuel));
            }
            (result, c)
        }
        IrExpr::Interpolate(parts) => {
            let (np, c) = rewrite_parts_f(parts, leaves, fuel - 1);
            let result = IrExpr::Interpolate(np);
            #[cfg(verus_only)]
            proof! {
                assert(crate::spec_rewrite_expr_ok(*e, leaves@, fuel, result));
                assert(c == crate::spec_changed_expr(*e, leaves@, fuel));
            }
            (result, c)
        }
        other => {
            let result = other.clone();
            #[cfg(verus_only)]
            proof! {
                assert(crate::spec_rewrite_expr_ok(*e, leaves@, fuel, result));
                assert(!crate::spec_changed_expr(*e, leaves@, fuel));
            }
            (result, false)
        }
    }
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires fuel >= 2,
    ensures
        crate::spec_rewrite_exprs_ok(items@, leaves@, fuel, r.0@),
        r.1 == crate::spec_changed_exprs(items@, leaves@, fuel),
    decreases fuel,
))]
fn rewrite_exprs_f(
    items: &Vec<IrExpr>,
    leaves: &[(String, IrExpr)],
    fuel: usize,
) -> (Vec<IrExpr>, bool) {
    let mut out: Vec<IrExpr> = Vec::new();
    let mut changed = false;
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        0 <= i <= items@.len(),
        fuel >= 2,
        out@.len() == i,
        changed == crate::spec_changed_exprs_prefix(items@, leaves@, fuel, i as int),
        forall|j: int| 0 <= j < i
            ==> crate::spec_rewrite_expr_ok(
                items@[j], leaves@, (fuel - 1) as usize, out@[j]),
        decreases items@.len() - i,
    ))]
    while i < items.len() {
        let (ne, c) = rewrite_expr_f(&items[i], leaves, fuel - 1);
        out.push(ne);
        changed = changed || c;
        i += 1;
    }
    (out, changed)
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires fuel >= 2,
    ensures
        crate::spec_rewrite_parts_ok(parts@, leaves@, fuel, r.0@),
        r.1 == crate::spec_changed_parts(parts@, leaves@, fuel),
    decreases fuel,
))]
fn rewrite_parts_f(
    parts: &Vec<InterpPart>,
    leaves: &[(String, IrExpr)],
    fuel: usize,
) -> (Vec<InterpPart>, bool) {
    let mut out: Vec<InterpPart> = Vec::new();
    let mut changed = false;
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        0 <= i <= parts@.len(),
        fuel >= 2,
        out@.len() == i,
        changed == crate::spec_changed_parts_prefix(parts@, leaves@, fuel, i as int),
        forall|j: int| 0 <= j < i
            ==> crate::spec_rewrite_part_ok(
                parts@[j], leaves@, (fuel - 1) as usize, out@[j]),
        decreases parts@.len() - i,
    ))]
    while i < parts.len() {
        let v = match &parts[i] {
            InterpPart::Lit(_) => parts[i].clone(),
            InterpPart::Expr(x) => {
                let (nx, c) = rewrite_expr_f(x, leaves, fuel - 1);
                changed = changed || c;
                InterpPart::Expr(Box::new(nx))
            }
        };
        out.push(v);
        i += 1;
    }
    (out, changed)
}

/// The transform entry (the §11 offer contract): returns true when any
/// call was inlined.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures
        crate::spec_rewrite_stmts_ok(
            old(stmts)@, crate::spec_collect_leaves(old(stmts)@),
            crate::spec_fuel(), final(stmts)@),
        r == crate::spec_changed_stmts(
            old(stmts)@, crate::spec_collect_leaves(old(stmts)@),
            crate::spec_fuel()),
))]
pub fn inline_pure_fns(stmts: &mut Vec<IrStmt>) -> bool {
    let mut leaves: Vec<(String, IrExpr)> = Vec::new();
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        0 <= i <= stmts@.len(),
        leaves@ == crate::spec_collect_leaves_upto(stmts@, i as int),
        decreases stmts@.len() - i,
    ))]
    while i < stmts.len() {
        if let IrStmt::Function { name, body, .. } = &stmts[i] {
            if body.len() == 1 {
                if let Some(v) = leaf_value(&body[0]) {
                    leaves.push((name.clone(), v));
                }
            }
        }
        i += 1;
    }
    let (rewritten, changed) = rewrite_stmts_f(stmts, &leaves, usize::MAX);
    *stmts = rewritten;
    changed
}
