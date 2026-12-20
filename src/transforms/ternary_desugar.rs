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
//！ lowering implements it.

use crate::ir::{IrExpr, IrProgram, IrStmt};

pub fn transform_program(prog: &mut IrProgram) -> bool {
    let mut changed = false;
    for st in prog.stmts.iter_mut() {
        changed |= walk_stmt(st);
    }
    for sub in prog.subs.iter_mut() {
        for st in sub.body.iter_mut() {
            changed |= walk_stmt(st);
        }
    }
    changed
}

fn walk_stmt(st: &mut IrStmt) -> bool {
    let mut changed = false;
    match st {
        IrStmt::If { cond, then, elsifs, else_, .. } => {
            changed |= walk_expr(cond);
            for b in then.iter_mut() { changed |= walk_stmt(b); }
            for (_, b) in elsifs.iter_mut() { for x in b.iter_mut() { changed |= walk_stmt(x); } }
            for b in else_.iter_mut() { changed |= walk_stmt(b); }
        }
        IrStmt::Assign { expr, .. } => changed |= walk_expr(expr),
        IrStmt::Expr(e) => changed |= walk_expr(e),
        IrStmt::Output { value, .. } => changed |= walk_expr(value),
        IrStmt::Return(Some(e)) | IrStmt::Exit(Some(e)) => changed |= walk_expr(e),
        IrStmt::While { cond, body, .. } | IrStmt::DoWhile { cond, body, .. } => {
            changed |= walk_expr(cond);
            for b in body.iter_mut() { changed |= walk_stmt(b); }
        }
        IrStmt::Block(body)
        | IrStmt::Function { body, .. }
        | IrStmt::Subshell(body)
        | IrStmt::Background(body) => {
            for b in body.iter_mut() { changed |= walk_stmt(b); }
        }
        _ => {}
    }
    changed
}

fn is_test_string(s: &str) -> bool {
    [" -eq ", " -ne ", " -gt ", " -ge ", " -lt ", " -le ", " = ", " != "]
        .iter()
        .any(|op| s.contains(op))
}

/// The single argument of a Call expr (for test/testArith/arith conds).
fn cond_args_clone(cond: &IrExpr) -> IrExpr {
    match cond {
        IrExpr::Call { args, .. } => args.first().cloned().unwrap_or(IrExpr::Bool(false)),
        _ => IrExpr::Bool(false),
    }
}

fn walk_expr(e: &mut IrExpr) -> bool {
    let mut changed = false;
    match e {
        IrExpr::Call { func, args } => {
            // ternary/testArith checks BEFORE descending (a nested
            // testArith cond must be rewritten as part of the ternary,
            // not pre-rewritten to arith)
            if func == "ternary" {
                if let [cond, then, else_] = args.as_slice() {
                    let cond2: Option<IrExpr> = match cond {
                        IrExpr::Str(c, _) => {
                            if is_test_string(c) {
                                Some(IrExpr::Call { func: "test".to_string(), args: vec![cond.clone()] })
                            } else {
                                Some(IrExpr::Call { func: "arith".to_string(), args: vec![cond.clone()] })
                            }
                        }
                        IrExpr::Call { func: cf, .. }
                            if cf == "test" || cf == "arith" || cf == "testArith" =>
                        {
                            if cf == "testArith" {
                                // normalize to the universally-rendered arith
                                Some(IrExpr::Call { func: "arith".to_string(), args: vec![cond_args_clone(cond)] })
                            } else {
                                Some(cond.clone())
                            }
                        }
                        _ => None,
                    };
                    if let Some(cnd) = cond2 {
                        *e = IrExpr::Ternary {
                            cond: Box::new(cnd),
                            then: Box::new(then.clone()),
                            else_: Box::new(else_.clone()),
                        };
                        return true;
                    }
                }
            }
            if func == "testArith" {
                if let [IrExpr::Str(_, _)] = args.as_slice() {
                    let a = args[0].clone();
                    *e = IrExpr::Call { func: "arith".to_string(), args: vec![a] };
                    return true;
                }
            }
            for a in args.iter_mut() {
                changed |= walk_expr(a);
            }
        }
        IrExpr::BinOp { lhs, rhs, .. } => {
            changed |= walk_expr(lhs);
            changed |= walk_expr(rhs);
        }
        IrExpr::Ternary { cond, then, else_ } => {
            changed |= walk_expr(cond);
            changed |= walk_expr(then);
            changed |= walk_expr(else_);
        }
        IrExpr::Interpolate(parts) => {
            for p in parts.iter_mut() {
                if let crate::ir::InterpPart::Expr(x) = p {
                    changed |= walk_expr(x);
                }
            }
        }
        IrExpr::Array(items) => {
            for i in items.iter_mut() {
                changed |= walk_expr(i);
            }
        }
        IrExpr::Capture { expr, .. } => changed |= walk_expr(expr),
        IrExpr::Index { key, .. } => changed |= walk_expr(key),
        _ => {}
    }
    changed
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
