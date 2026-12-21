//! method-lowerings — shared shIR→shIR rewrites for method calls whose
//! semantics are backend-neutral: `abs` on an int receiver and `reverse`
//! on an array receiver. Both are Rust method names (rustc guarantees the
//! receiver type), so the rewrite needs no type table — only the method
//! name and a PURE receiver read.
//!
//! `unwrap_or_default` is deliberately NOT here: its default value depends
//! on the frontend's type inference (the Option's inner type: Int → 0,
//! Str → "", Bool → false). This layer sees only statements and carries
//! no `var_types`, so it cannot choose the default; that lowering stays
//! in the frontend.
//!
//! name: method-lowerings
//! prereqs: [none — pure local rewrites of frontend-emitted MethodCall nodes]
//! invariant:
//!   * `getVar(N).abs()` (no args) → `ternary(test("${N} -lt 0"), 0 - N, N)`
//!   * statement `getVar(N).reverse()` (no args) →
//!     `setVar(N, arrayItems(N).reverse())`
//!   Only a PURE `getVar(N)` receiver is rewritten, so the value is never
//!   evaluated twice. Any other receiver is left untouched (refuse > guess).
//! scope: offered to all backends (the A1 ingress runs it for every
//!   frontend; the shell pipeline never emits these MethodCall nodes, so
//!   it is a no-op there)
//! updates: none (first offer)

use crate::ir::{ArithAst, InterpPart, IrExpr, IrStmt, StrStyle};

fn str_lit(s: &str) -> IrExpr {
    IrExpr::Str(s.to_string(), StrStyle::DoubleQuoted)
}

/// The name of a pure `getVar(NAME)` read, if `e` is exactly that.
fn get_var_name(e: &IrExpr) -> Option<&str> {
    if let IrExpr::Call { func, args } = e {
        if func == "getVar" {
            if let Some(IrExpr::Str(n, _)) = args.first() {
                return Some(n);
            }
        }
    }
    None
}

/// The name of a pure `arrayItems(NAME)` read, if `e` is exactly that.
/// A frontend's ARRAY receiver lowers to this node (the native array),
/// not to `getVar` (the scalar view), so both spellings must match.
fn array_items_name(e: &IrExpr) -> Option<&str> {
    if let IrExpr::Call { func, args } = e {
        if func == "arrayItems" {
            if let Some(IrExpr::Str(n, _)) = args.first() {
                return Some(n);
            }
        }
    }
    None
}

/// `getVar(N).abs()` → `N < 0 ? -N : N` (the frontend's ternary shape:
/// a `ternary` call whose first argument is the `test` call).
fn abs_rewrite(e: &IrExpr) -> Option<IrExpr> {
    if let IrExpr::MethodCall { obj, method, args } = e {
        if method == "abs" && args.is_empty() {
            let name = get_var_name(obj)?;
            let test = IrExpr::Call {
                func: "test".into(),
                args: vec![str_lit(&format!("${{{}}} -lt 0", name))],
            };
            let then = IrExpr::Arith(
                Box::new(ArithAst::Bin {
                    op: "-".into(),
                    lhs: Box::new(ArithAst::Num(0)),
                    rhs: Box::new(ArithAst::Var(name.to_string())),
                }),
                None,
            );
            let else_ = IrExpr::Arith(Box::new(ArithAst::Var(name.to_string())), None);
            return Some(IrExpr::Call {
                func: "ternary".into(),
                args: vec![test, then, else_],
            });
        }
    }
    None
}

fn rewrite_expr(e: &mut IrExpr) -> bool {
    let mut c = false;
    match e {
        IrExpr::Call { args, .. } => {
            for a in args.iter_mut() {
                c |= rewrite_expr(a);
            }
        }
        IrExpr::MethodCall { obj, args, .. } => {
            c |= rewrite_expr(obj);
            for a in args.iter_mut() {
                c |= rewrite_expr(a);
            }
        }
        IrExpr::Ternary { cond, then, else_ } => {
            c |= rewrite_expr(cond);
            c |= rewrite_expr(then);
            c |= rewrite_expr(else_);
        }
        IrExpr::BinOp { lhs, rhs, .. } => {
            c |= rewrite_expr(lhs);
            c |= rewrite_expr(rhs);
        }
        IrExpr::Index { key, .. } => {
            c |= rewrite_expr(key);
        }
        IrExpr::Interpolate(parts) => {
            for p in parts.iter_mut() {
                if let InterpPart::Expr(x) = p {
                    c |= rewrite_expr(x);
                }
            }
        }
        IrExpr::Capture { expr, .. } => {
            c |= rewrite_expr(expr);
        }
        IrExpr::Array(items) => {
            for it in items.iter_mut() {
                c |= rewrite_expr(it);
            }
        }
        IrExpr::Object(props) => {
            for (_, v) in props.iter_mut() {
                c |= rewrite_expr(v);
            }
        }
        _ => {}
    }
    if let Some(new) = abs_rewrite(e) {
        *e = new;
        c = true;
    }
    c
}

fn rewrite_stmts(stmts: &mut Vec<IrStmt>) -> bool {
    let mut c = false;
    for st in stmts.iter_mut() {
        c |= rewrite_stmt(st);
    }
    c
}

fn rewrite_stmt(st: &mut IrStmt) -> bool {
    let mut c = false;
    match st {
        IrStmt::Expr(e) => {
            // Statement-position `getVar(N).reverse()` — the copy
            // `arrayItems` returns is reversed and written back through
            // `setVar`, whose Array.isArray branch adopts the native
            // array into the store (the same path `setArray` uses).
            if let IrExpr::MethodCall { obj, method, args } = e {
                if method == "reverse" && args.is_empty() {
                    if let Some(name) = get_var_name(obj).or_else(|| array_items_name(obj)) {
                        let name = name.to_string();
                        let items = IrExpr::Call {
                            func: "arrayItems".into(),
                            args: vec![str_lit(&name)],
                        };
                        let rev = IrExpr::MethodCall {
                            obj: Box::new(items),
                            method: "reverse".into(),
                            args: vec![],
                        };
                        *e = IrExpr::Call {
                            func: "setVar".into(),
                            args: vec![str_lit(&name), rev],
                        };
                        c = true;
                    }
                }
            }
            c |= rewrite_expr(e);
        }
        IrStmt::Assign { expr, .. } => {
            c |= rewrite_expr(expr);
        }
        IrStmt::Output { value, .. } => {
            c |= rewrite_expr(value);
        }
        IrStmt::Return(Some(e)) => {
            c |= rewrite_expr(e);
        }
        IrStmt::If {
            cond,
            then,
            elsifs,
            else_,
        } => {
            c |= rewrite_expr(cond);
            c |= rewrite_stmts(then);
            for (ec, eb) in elsifs.iter_mut() {
                c |= rewrite_expr(ec);
                c |= rewrite_stmts(eb);
            }
            c |= rewrite_stmts(else_);
        }
        IrStmt::For { iter, body, .. } => {
            c |= rewrite_expr(iter);
            c |= rewrite_stmts(body);
        }
        IrStmt::ForInit {
            init,
            cond,
            step,
            body,
        } => {
            c |= rewrite_stmts(init);
            c |= rewrite_expr(cond);
            c |= rewrite_stmts(step);
            c |= rewrite_stmts(body);
        }
        IrStmt::While { cond, body } => {
            c |= rewrite_expr(cond);
            c |= rewrite_stmts(body);
        }
        IrStmt::DoWhile { body, cond, .. } => {
            c |= rewrite_stmts(body);
            c |= rewrite_expr(cond);
        }
        IrStmt::Function { body, .. } => {
            c |= rewrite_stmts(body);
        }
        IrStmt::Subshell(b) | IrStmt::Background(b) => {
            c |= rewrite_stmts(b);
        }
        _ => {}
    }
    c
}

pub fn transform(stmts: &mut Vec<IrStmt>) -> bool {
    rewrite_stmts(stmts)
}
