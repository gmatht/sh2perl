//! ternary-desugar — lower the C frontend's `ternary(cond, a, b)` sh2.*
//! call into the backend-neutral `IrExpr::Ternary` node with a `test`
//! call condition.
//!
//! ## Need
//!
//! The C frontend lowers `c ? a : b` to `Call { func: "ternary", args:
//! [Str(test-string), a, b] }`. The ESTree renderer has a native arm for
//! that call (shir.rs `try_native_test` machinery), but every OTHER
//! backend (perl / python / sh / go / rust / java / zig / c / js) renders
//! an unknown call — perl emits `ternary(...)` (an undefined sub), sh
//! refuses ("word call not renderable"), so any C program using the
//! conditional operator fails on 9 of 10 backends.
//!
//! This transform rewrites the call into `IrExpr::Ternary { cond: Call {
//! func: "test", args: [Str(c)] }, then: a, else_: b }` — nodes every
//! renderer already lowers natively (perl's test-string grammar, python's
//! intVal compare, go's cond3, ...). The branch values are the
//! already-lowered A1 expressions, unchanged. NOT applied on the estree
//! path (its native arm is byte-pinned by the c-sh-go corpus; the
//! rewrite would only perturb it).
//!
//! ## Placement
//!
//! Run at the A1 ingress in the cli `--shir-in-{perl,sh,python,go,rust,
//! java,zig,c,js}` arms (drop-in file; wired next to strip_cfor /
//! restructure_goto_only). Semantics: bash `[ ... ]` status protocol per
//! segment is preserved because each renderer's existing `test`
//! lowering implements it.

#[cfg(verus_only)]
use vstd::prelude::*;
#[cfg(verus_only)]
use vstd::string::*;

use crate::ir::{IrExpr, IrProgram, IrStmt, IrSub};

#[cfg_attr(verus_only, verus_verify(external_body))]
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_contains_str(s@, needle@),
))]
fn contains_str(s: &str, needle: &str) -> bool {
    s.contains(needle)
}

#[cfg_attr(verus_only, verus_spec(r =>
    ensures
        crate::spec_walk_stmts_ok(old(prog).stmts@, usize::MAX, final(prog).stmts@),
        crate::spec_walk_subs_ok(old(prog).subs@, usize::MAX, final(prog).subs@),
        r == (crate::spec_changed_stmts(old(prog).stmts@, usize::MAX)
              || crate::spec_changed_subs(old(prog).subs@, usize::MAX)),
))]
pub fn transform_program(prog: &mut IrProgram) -> bool {
    let (new_stmts, c1) = walk_stmts_pure(&prog.stmts, usize::MAX);
    let (new_subs, c2) = walk_subs_pure(&prog.subs, usize::MAX);
    prog.stmts = new_stmts;
    prog.subs = new_subs;
    c1 || c2
}

#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_is_test_string(s@),
))]
fn is_test_string(s: &str) -> bool {
    contains_str(s, " -eq ")
        || contains_str(s, " -ne ")
        || contains_str(s, " -gt ")
        || contains_str(s, " -ge ")
        || contains_str(s, " -lt ")
        || contains_str(s, " -le ")
        || contains_str(s, " = ")
        || contains_str(s, " != ")
}

/// The single argument of a Call expr (for test/testArith/arith conds).
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_cond_args(*cond),
))]
fn cond_args_clone(cond: &IrExpr) -> IrExpr {
    match cond {
        IrExpr::Call { args, .. } => {
            if args.len() > 0 {
                args[0].clone()
            } else {
                IrExpr::Bool(false)
            }
        }
        _ => IrExpr::Bool(false),
    }
}

#[cfg_attr(verus_only, verus_spec(r =>
    ensures
        match r {
            Some(c) => crate::spec_ternary_applies(*cond)
                && crate::spec_cond_ok(*cond, c),
            None => !crate::spec_ternary_applies(*cond),
        },
))]
fn ternary_cond(cond: &IrExpr) -> Option<IrExpr> {
    match cond {
        IrExpr::Str(c, _) => {
            if is_test_string(c) {
                let out = IrExpr::Call {
                    func: "test".to_string(),
                    args: vec![cond.clone()],
                };
                #[cfg(verus_only)]
                proof! {
                    assert(crate::spec_ternary_applies(*cond));
                    assert(crate::spec_cond_ok(*cond, out));
                }
                Some(out)
            } else {
                let out = IrExpr::Call {
                    func: "arith".to_string(),
                    args: vec![cond.clone()],
                };
                #[cfg(verus_only)]
                proof! {
                    assert(crate::spec_ternary_applies(*cond));
                    assert(crate::spec_cond_ok(*cond, out));
                }
                Some(out)
            }
        }
        IrExpr::Call { func: cf, .. } => {
            if cf.as_str() == "test" || cf.as_str() == "arith"
                || cf.as_str() == "testArith"
            {
                if cf.as_str() == "testArith" {
                    // normalize to the universally-rendered arith
                    let out = IrExpr::Call {
                        func: "arith".to_string(),
                        args: vec![cond_args_clone(cond)],
                    };
                    #[cfg(verus_only)]
                    proof! {
                        assert(cf@ == "testArith"@);
                        assert(crate::spec_ternary_applies(*cond));
                        assert(crate::spec_cond_ok(*cond, out));
                    }
                    Some(out)
                } else {
                    let out = cond.clone();
                    #[cfg(verus_only)]
                    proof! {
                        assert(cf@ == "test"@ || cf@ == "arith"@);
                        assert(crate::spec_ternary_applies(*cond));
                        assert(crate::spec_cond_ok(*cond, out));
                    }
                    Some(out)
                }
            } else {
                #[cfg(verus_only)]
                proof! {
                    assert(!crate::spec_ternary_applies(*cond));
                }
                None
            }
        }
        _ => {
            #[cfg(verus_only)]
            proof! {
                assert(!crate::spec_ternary_applies(*cond));
            }
            None
        }
    }
}

#[cfg_attr(verus_only, verus_spec(r =>
    ensures
        crate::spec_walk_expr_ok(*old(e), usize::MAX, *final(e)),
        r == crate::spec_changed_expr(*old(e), usize::MAX),
))]
fn walk_expr(e: &mut IrExpr) -> bool {
    let (new_e, changed) = walk_expr_pure(e, usize::MAX);
    *e = new_e;
    changed
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires fuel >= 1,
    ensures
        crate::spec_walk_expr_ok(*e, fuel, r.0),
        r.1 == crate::spec_changed_expr(*e, fuel),
    decreases fuel,
))]
fn walk_expr_pure(e: &IrExpr, fuel: usize) -> (IrExpr, bool) {
    if fuel < 3 {
        let out = e.clone();
        #[cfg(verus_only)]
        proof! {
            assert(crate::spec_walk_expr_ok(*e, fuel, out));
            assert(!crate::spec_changed_expr(*e, fuel));
        }
        return (out, false);
    }
    match e {
        IrExpr::Call { func, args } => {
            // ternary/testArith checks BEFORE descending (a nested
            // testArith cond must be rewritten as part of the ternary,
            // not pre-rewritten to arith)
            // guard: func == "ternary"
            if func.as_str() == "ternary" {
                if let [cond, then, else_] = args.as_slice() {
                    let cond2 = ternary_cond(cond);
                    if let Some(cnd) = cond2 {
                        let out = IrExpr::Ternary {
                            cond: Box::new(cnd.clone()),
                            then: Box::new(then.clone()),
                            else_: Box::new(else_.clone()),
                        };
                        #[cfg(verus_only)]
                        proof! {
                            assert(args@.len() == 3);
                            assert(args@[0] == *cond);
                            assert(args@[1] == *then);
                            assert(args@[2] == *else_);
                            assert(crate::spec_ternary_applies(*cond));
                            assert(crate::spec_cond_ok(*cond, cnd));
                            assert(crate::spec_ternary_ok(args@[0], args@[1], args@[2], out));
                            assert(crate::spec_walk_expr_ok(*e, fuel, out));
                            assert(crate::spec_changed_expr(*e, fuel));
                        }
                        return (out, true);
                    } else {
                        let (new_args, changed) = walk_exprs_pure(args, fuel - 1);
                        let out = IrExpr::Call {
                            func: func.clone(),
                            args: new_args,
                        };
                        #[cfg(verus_only)]
                        proof! {
                            assert(args@.len() == 3);
                            assert(args@[0] == *cond);
                            assert(!crate::spec_ternary_applies(*cond));
                            assert(!(func@ == "ternary"@ && args@.len() == 3
                                && crate::spec_ternary_applies(args@[0])));
                            assert(crate::spec_walk_exprs_ok(
                                args@, (fuel - 1) as usize, new_args@));
                            assert(crate::spec_walk_expr_ok(*e, fuel, out));
                            assert(changed == crate::spec_changed_expr(*e, fuel));
                        }
                        return (out, changed);
                    }
                }
            }
            // guard: func == "testArith"
            if func.as_str() == "testArith" {
                if let [IrExpr::Str(_, _)] = args.as_slice() {
                    let a = args[0].clone();
                    let out = IrExpr::Call {
                        func: "arith".to_string(),
                        args: vec![a],
                    };
                    #[cfg(verus_only)]
                    proof! {
                        assert(crate::spec_walk_expr_ok(*e, fuel, out));
                        assert(crate::spec_changed_expr(*e, fuel));
                    }
                    return (out, true);
                }
            }
            let (new_args, changed) = walk_exprs_pure(args, fuel - 1);
            let out = IrExpr::Call {
                func: func.clone(),
                args: new_args,
            };
            #[cfg(verus_only)]
            proof! {
                assert(!(func@ == "ternary"@ && args@.len() == 3));
                assert(!crate::spec_testarith_case(func@, args@));
                assert(crate::spec_walk_exprs_ok(
                    args@, (fuel - 1) as usize, new_args@));
                assert(crate::spec_walk_expr_ok(*e, fuel, out));
                assert(changed == crate::spec_changed_expr(*e, fuel));
            }
            (out, changed)
        }
        IrExpr::BinOp { lhs, op, rhs } => {
            let (nl, c1) = walk_expr_pure(lhs, fuel - 1);
            let (nr, c2) = walk_expr_pure(rhs, fuel - 1);
            let out = IrExpr::BinOp {
                lhs: Box::new(nl),
                op: op.clone(),
                rhs: Box::new(nr),
            };
            let changed = c1 || c2;
            #[cfg(verus_only)]
            proof! {
                assert(crate::spec_walk_expr_ok(*e, fuel, out));
                assert(changed == crate::spec_changed_expr(*e, fuel));
            }
            (out, changed)
        }
        IrExpr::Ternary { cond, then, else_ } => {
            let (nc, c1) = walk_expr_pure(cond, fuel - 1);
            let (nt, c2) = walk_expr_pure(then, fuel - 1);
            let (ne, c3) = walk_expr_pure(else_, fuel - 1);
            let out = IrExpr::Ternary {
                cond: Box::new(nc),
                then: Box::new(nt),
                else_: Box::new(ne),
            };
            let changed = c1 || c2 || c3;
            #[cfg(verus_only)]
            proof! {
                assert(crate::spec_walk_expr_ok(*e, fuel, out));
                assert(changed == crate::spec_changed_expr(*e, fuel));
            }
            (out, changed)
        }
        IrExpr::Interpolate(parts) => {
            let (np, c) = walk_parts_pure(parts, fuel - 1);
            let out = IrExpr::Interpolate(np);
            #[cfg(verus_only)]
            proof! {
                assert(crate::spec_walk_expr_ok(*e, fuel, out));
                assert(c == crate::spec_changed_expr(*e, fuel));
            }
            (out, c)
        }
        IrExpr::Array(items) => {
            let (ni, c) = walk_exprs_pure(items, fuel - 1);
            let out = IrExpr::Array(ni);
            #[cfg(verus_only)]
            proof! {
                assert(crate::spec_walk_expr_ok(*e, fuel, out));
                assert(c == crate::spec_changed_expr(*e, fuel));
            }
            (out, c)
        }
        IrExpr::Capture { expr, native } => {
            let (ne, c) = walk_expr_pure(expr, fuel - 1);
            let out = IrExpr::Capture {
                expr: Box::new(ne),
                native: *native,
            };
            #[cfg(verus_only)]
            proof! {
                assert(crate::spec_walk_expr_ok(*e, fuel, out));
                assert(c == crate::spec_changed_expr(*e, fuel));
            }
            (out, c)
        }
        IrExpr::Index { var, key } => {
            let (nk, c) = walk_expr_pure(key, fuel - 1);
            let out = IrExpr::Index {
                var: var.clone(),
                key: Box::new(nk),
            };
            #[cfg(verus_only)]
            proof! {
                assert(crate::spec_walk_expr_ok(*e, fuel, out));
                assert(c == crate::spec_changed_expr(*e, fuel));
            }
            (out, c)
        }
        other => {
            let out = other.clone();
            #[cfg(verus_only)]
            proof! {
                assert(crate::spec_walk_expr_ok(*e, fuel, out));
                assert(!crate::spec_changed_expr(*e, fuel));
            }
            (out, false)
        }
    }
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires fuel >= 2,
    ensures
        crate::spec_walk_exprs_ok(items@, fuel, r.0@),
        r.1 == crate::spec_changed_exprs(items@, fuel),
    decreases fuel,
))]
fn walk_exprs_pure(items: &Vec<IrExpr>, fuel: usize) -> (Vec<IrExpr>, bool) {
    let mut out: Vec<IrExpr> = Vec::new();
    let mut changed = false;
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        0 <= i <= items@.len(),
        fuel >= 2,
        out@.len() == i,
        changed == crate::spec_changed_exprs_prefix(items@, fuel, i as int),
        forall|j: int| 0 <= j < i
            ==> crate::spec_walk_expr_ok(items@[j], (fuel - 1) as usize, out@[j]),
        decreases items@.len() - i,
    ))]
    while i < items.len() {
        let (ne, c) = walk_expr_pure(&items[i], fuel - 1);
        out.push(ne);
        changed = changed || c;
        i += 1;
    }
    (out, changed)
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires fuel >= 2,
    ensures
        crate::spec_walk_parts_ok(parts@, fuel, r.0@),
        r.1 == crate::spec_changed_parts(parts@, fuel),
    decreases fuel,
))]
fn walk_parts_pure(parts: &Vec<crate::ir::InterpPart>, fuel: usize) -> (Vec<crate::ir::InterpPart>, bool) {
    let mut out: Vec<crate::ir::InterpPart> = Vec::new();
    let mut changed = false;
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        0 <= i <= parts@.len(),
        fuel >= 2,
        out@.len() == i,
        changed == crate::spec_changed_parts_prefix(parts@, fuel, i as int),
        forall|j: int| 0 <= j < i
            ==> #[trigger] parts@[j] == parts@[j] && (match parts@[j] {
                crate::ir::InterpPart::Lit(_) => out@[j] == parts@[j],
                crate::ir::InterpPart::Expr(x) => match out@[j] {
                    crate::ir::InterpPart::Expr(ox) => crate::spec_walk_expr_ok(
                        *x, (fuel - 1) as usize, *ox),
                    _ => false,
                },
            }),
        decreases parts@.len() - i,
    ))]
    while i < parts.len() {
        let v = match &parts[i] {
            crate::ir::InterpPart::Lit(_) => parts[i].clone(),
            crate::ir::InterpPart::Expr(x) => {
                let (nx, c) = walk_expr_pure(x, fuel - 1);
                changed = changed || c;
                crate::ir::InterpPart::Expr(Box::new(nx))
            }
        };
        out.push(v);
        i += 1;
    }
    (out, changed)
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires fuel >= 1,
    ensures
        crate::spec_walk_stmt_ok(*s, fuel, r.0),
        r.1 == crate::spec_changed_stmt(*s, fuel),
    decreases fuel,
))]
fn walk_stmt_pure(s: &IrStmt, fuel: usize) -> (IrStmt, bool) {
    if fuel < 3 {
        let out = s.clone();
        #[cfg(verus_only)]
        proof! {
            assert(crate::spec_walk_stmt_ok(*s, fuel, out));
            assert(!crate::spec_changed_stmt(*s, fuel));
        }
        return (out, false);
    }
    match s {
        IrStmt::If { cond, then, elsifs, else_ } => {
            let (ncond, c1) = walk_expr_pure(cond, fuel - 1);
            let (nthen, c2) = walk_stmts_pure(then, fuel - 1);
            let (nelsifs, c3) = walk_elsifs_pure(elsifs, fuel - 1);
            let (nelse, c4) = walk_stmts_pure(else_, fuel - 1);
            let out = IrStmt::If {
                cond: ncond,
                then: nthen,
                elsifs: nelsifs,
                else_: nelse,
            };
            let changed = c1 || c2 || c3 || c4;
            #[cfg(verus_only)]
            proof! {
                assert(crate::spec_walk_stmt_ok(*s, fuel, out));
                assert(changed == crate::spec_changed_stmt(*s, fuel));
            }
            (out, changed)
        }
        IrStmt::Assign { expr, .. } => {
            let (ne, c) = walk_expr_pure(expr, fuel - 1);
            let mut out = s.clone();
            if let IrStmt::Assign { expr: oe, .. } = &mut out {
                *oe = ne;
            }
            #[cfg(verus_only)]
            proof! {
                assert(crate::spec_walk_stmt_ok(*s, fuel, out));
                assert(c == crate::spec_changed_stmt(*s, fuel));
            }
            (out, c)
        }
        IrStmt::Expr(e) => {
            let (ne, c) = walk_expr_pure(e, fuel - 1);
            let out = IrStmt::Expr(ne);
            #[cfg(verus_only)]
            proof! {
                assert(crate::spec_walk_stmt_ok(*s, fuel, out));
                assert(c == crate::spec_changed_stmt(*s, fuel));
            }
            (out, c)
        }
        IrStmt::Output { value, .. } => {
            let (nv, c) = walk_expr_pure(value, fuel - 1);
            let mut out = s.clone();
            if let IrStmt::Output { value: ov, .. } = &mut out {
                *ov = nv;
            }
            #[cfg(verus_only)]
            proof! {
                assert(crate::spec_walk_stmt_ok(*s, fuel, out));
                assert(c == crate::spec_changed_stmt(*s, fuel));
            }
            (out, c)
        }
        IrStmt::Return(Some(e)) => {
            let (ne, c) = walk_expr_pure(e, fuel - 1);
            let out = IrStmt::Return(Some(ne));
            #[cfg(verus_only)]
            proof! {
                assert(crate::spec_walk_stmt_ok(*s, fuel, out));
                assert(c == crate::spec_changed_stmt(*s, fuel));
            }
            (out, c)
        }
        IrStmt::Exit(Some(e)) => {
            let (ne, c) = walk_expr_pure(e, fuel - 1);
            let out = IrStmt::Exit(Some(ne));
            #[cfg(verus_only)]
            proof! {
                assert(crate::spec_walk_stmt_ok(*s, fuel, out));
                assert(c == crate::spec_changed_stmt(*s, fuel));
            }
            (out, c)
        }
        IrStmt::While { cond, body } => {
            let (nc, c1) = walk_expr_pure(cond, fuel - 1);
            let (nb, c2) = walk_stmts_pure(body, fuel - 1);
            let out = IrStmt::While { cond: nc, body: nb };
            let changed = c1 || c2;
            #[cfg(verus_only)]
            proof! {
                assert(crate::spec_walk_stmt_ok(*s, fuel, out));
                assert(changed == crate::spec_changed_stmt(*s, fuel));
            }
            (out, changed)
        }
        IrStmt::DoWhile { cond, body, until } => {
            let (nc, c1) = walk_expr_pure(cond, fuel - 1);
            let (nb, c2) = walk_stmts_pure(body, fuel - 1);
            let out = IrStmt::DoWhile {
                cond: nc,
                body: nb,
                until: *until,
            };
            let changed = c1 || c2;
            #[cfg(verus_only)]
            proof! {
                assert(crate::spec_walk_stmt_ok(*s, fuel, out));
                assert(changed == crate::spec_changed_stmt(*s, fuel));
            }
            (out, changed)
        }
        IrStmt::Block(body) => {
            let (nb, c) = walk_stmts_pure(body, fuel - 1);
            let out = IrStmt::Block(nb);
            #[cfg(verus_only)]
            proof! {
                assert(crate::spec_walk_stmt_ok(*s, fuel, out));
                assert(c == crate::spec_changed_stmt(*s, fuel));
            }
            (out, c)
        }
        IrStmt::Function { body, .. } => {
            let (nb, c) = walk_stmts_pure(body, fuel - 1);
            let mut out = s.clone();
            if let IrStmt::Function { body: ob, .. } = &mut out {
                *ob = nb;
            }
            #[cfg(verus_only)]
            proof! {
                assert(crate::spec_walk_stmt_ok(*s, fuel, out));
                assert(c == crate::spec_changed_stmt(*s, fuel));
            }
            (out, c)
        }
        IrStmt::Subshell(body) => {
            let (nb, c) = walk_stmts_pure(body, fuel - 1);
            let out = IrStmt::Subshell(nb);
            #[cfg(verus_only)]
            proof! {
                assert(crate::spec_walk_stmt_ok(*s, fuel, out));
                assert(c == crate::spec_changed_stmt(*s, fuel));
            }
            (out, c)
        }
        IrStmt::Background(body) => {
            let (nb, c) = walk_stmts_pure(body, fuel - 1);
            let out = IrStmt::Background(nb);
            #[cfg(verus_only)]
            proof! {
                assert(crate::spec_walk_stmt_ok(*s, fuel, out));
                assert(c == crate::spec_changed_stmt(*s, fuel));
            }
            (out, c)
        }
        other => {
            let out = other.clone();
            #[cfg(verus_only)]
            proof! {
                assert(crate::spec_walk_stmt_ok(*s, fuel, out));
                assert(!crate::spec_changed_stmt(*s, fuel));
            }
            (out, false)
        }
    }
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires fuel >= 1,
    ensures
        crate::spec_walk_stmts_ok(stmts@, fuel, r.0@),
        r.1 == crate::spec_changed_stmts(stmts@, fuel),
    decreases fuel,
))]
fn walk_stmts_pure(stmts: &Vec<IrStmt>, fuel: usize) -> (Vec<IrStmt>, bool) {
    if fuel < 2 {
        let out = stmts.clone();
        #[cfg(verus_only)]
        proof! {
            assert(crate::spec_walk_stmts_ok(stmts@, fuel, out@));
            assert(!crate::spec_changed_stmts(stmts@, fuel));
        }
        return (out, false);
    }
    let mut out: Vec<IrStmt> = Vec::new();
    let mut changed = false;
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        0 <= i <= stmts@.len(),
        fuel >= 2,
        out@.len() == i,
        changed == crate::spec_changed_stmts_prefix(stmts@, fuel, i as int),
        forall|j: int| 0 <= j < i
            ==> crate::spec_walk_stmt_ok(stmts@[j], (fuel - 1) as usize, out@[j]),
        decreases stmts@.len() - i,
    ))]
    while i < stmts.len() {
        let (ns, c) = walk_stmt_pure(&stmts[i], fuel - 1);
        out.push(ns);
        changed = changed || c;
        i += 1;
    }
    (out, changed)
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires fuel >= 2,
    ensures
        crate::spec_walk_elsifs_ok(elsifs@, fuel, r.0@),
        r.1 == crate::spec_changed_elsifs(elsifs@, fuel),
    decreases fuel,
))]
fn walk_elsifs_pure(
    elsifs: &Vec<(IrExpr, Vec<IrStmt>)>,
    fuel: usize,
) -> (Vec<(IrExpr, Vec<IrStmt>)>, bool) {
    let mut out: Vec<(IrExpr, Vec<IrStmt>)> = Vec::new();
    let mut changed = false;
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        0 <= i <= elsifs@.len(),
        fuel >= 2,
        out@.len() == i,
        changed == crate::spec_changed_elsifs_prefix(elsifs@, fuel, i as int),
        forall|j: int| 0 <= j < i
            ==> #[trigger] elsifs@[j] == elsifs@[j] && {
                let (c, b) = elsifs@[j];
                let (oc, ob) = out@[j];
                crate::spec_walk_expr_ok(c, (fuel - 1) as usize, oc)
                    && crate::spec_walk_stmts_ok(b@, (fuel - 1) as usize, ob@)
            },
        decreases elsifs@.len() - i,
    ))]
    while i < elsifs.len() {
        let (nc, c1) = walk_expr_pure(&elsifs[i].0, fuel - 1);
        let (nb, c2) = walk_stmts_pure(&elsifs[i].1, fuel - 1);
        out.push((nc, nb));
        changed = changed || c1 || c2;
        i += 1;
    }
    (out, changed)
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires fuel >= 1,
    ensures
        crate::spec_walk_subs_ok(subs@, fuel, r.0@),
        r.1 == crate::spec_changed_subs(subs@, fuel),
    decreases fuel,
))]
fn walk_subs_pure(subs: &Vec<IrSub>, fuel: usize) -> (Vec<IrSub>, bool) {
    if fuel < 2 {
        let out = subs.clone();
        #[cfg(verus_only)]
        proof! {
            assert(crate::spec_walk_subs_ok(subs@, fuel, out@));
            assert(!crate::spec_changed_subs(subs@, fuel));
        }
        return (out, false);
    }
    let mut out: Vec<IrSub> = Vec::new();
    let mut changed = false;
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        0 <= i <= subs@.len(),
        fuel >= 2,
        out@.len() == i,
        changed == crate::spec_changed_subs_prefix(subs@, fuel, i as int),
        forall|j: int| 0 <= j < i
            ==> out@[j].name == subs@[j].name
            && out@[j].params@ == subs@[j].params@
            && out@[j].param_defaults@ == subs@[j].param_defaults@
            && crate::spec_walk_stmts_ok(
                subs@[j].body@, (fuel - 1) as usize, out@[j].body@),
        decreases subs@.len() - i,
    ))]
    while i < subs.len() {
        let mut sub = subs[i].clone();
        let (body, c) = walk_stmts_pure(&sub.body, fuel - 1);
        sub.body = body;
        out.push(sub);
        changed = changed || c;
        i += 1;
    }
    (out, changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::StrStyle;

    fn s(t: &str) -> IrExpr {
        IrExpr::Str(t.to_string(), StrStyle::DoubleQuoted)
    }

    fn call(func: &str, args: Vec<IrExpr>) -> IrExpr {
        IrExpr::Call {
            func: func.to_string(),
            args,
        }
    }

    fn ternary(cond: IrExpr) -> IrExpr {
        call("ternary", vec![cond, IrExpr::Int(1), IrExpr::Int(2)])
    }

    fn parts(e: IrExpr) -> (IrExpr, IrExpr, IrExpr) {
        match e {
            IrExpr::Ternary { cond, then, else_ } => (*cond, *then, *else_),
            other => panic!("expected a Ternary, got {other:?}"),
        }
    }

    /// `pin_teststr_becomes_test`: a test-string condition becomes the native
    /// `test(s)` call.
    #[test]
    fn a_test_string_condition_becomes_a_test_call() {
        let mut e = ternary(s("$a -eq 1"));
        assert!(walk_expr(&mut e));
        let (cond, then, else_) = parts(e);
        assert_eq!(cond, call("test", vec![s("$a -eq 1")]));
        assert_eq!((then, else_), (IrExpr::Int(1), IrExpr::Int(2)));
    }

    /// `pin_arithstr_becomes_arith`: a non-test-string condition becomes the
    /// native `arith(s)` call.
    #[test]
    fn a_non_test_string_condition_becomes_an_arith_call() {
        let mut e = ternary(s("1 + 1"));
        assert!(walk_expr(&mut e));
        let (cond, _, _) = parts(e);
        assert_eq!(cond, call("arith", vec![s("1 + 1")]));
    }

    /// `pin_calls_pass_through`: a condition that is already a `test` or
    /// `arith` call keeps its spelling.
    #[test]
    fn an_existing_test_or_arith_call_passes_through() {
        for func in ["test", "arith"] {
            let mut e = ternary(call(func, vec![s("x")]));
            assert!(walk_expr(&mut e));
            let (cond, _, _) = parts(e);
            assert_eq!(cond, call(func, vec![s("x")]), "{func} was respelled");
        }
    }

    /// `pin_testarith_normalizes`: `testArith(s)` becomes `arith(s)`, in a
    /// ternary condition and standing alone.
    #[test]
    fn testarith_normalizes_to_the_arith_call() {
        let mut e = ternary(call("testArith", vec![s("c")]));
        assert!(walk_expr(&mut e));
        let (cond, _, _) = parts(e);
        assert_eq!(cond, call("arith", vec![s("c")]));

        let mut lone = call("testArith", vec![s("c")]);
        assert!(walk_expr(&mut lone));
        assert_eq!(lone, call("arith", vec![s("c")]));
    }

    /// `pin_other_refuses`: anything else is left as the `ternary` call, and
    /// the walk reports no change.
    #[test]
    fn an_unknown_condition_is_refused() {
        let mut e = ternary(IrExpr::Int(1));
        let before = format!("{e:?}");
        assert!(!walk_expr(&mut e));
        assert_eq!(format!("{e:?}"), before);
    }

    /// `pin_branch_preserved`: both branch values move into the node unchanged.
    #[test]
    fn the_two_branches_are_preserved() {
        for cond in [s("$a -eq 1"), s("1 + 1")] {
            let (then, else_) = (IrExpr::Int(11), IrExpr::Int(22));
            let mut e = call("ternary", vec![cond, then.clone(), else_.clone()]);
            assert!(walk_expr(&mut e));
            let (_, t, f) = parts(e);
            assert_eq!((t, f), (then, else_));
        }
    }
}
