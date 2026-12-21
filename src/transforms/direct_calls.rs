//! direct-calls — resolve command substitutions of shell functions to
//! direct in-process calls, the shIR equivalent of sh2runtime's estree
//! pass `directShellFnCalls` (JS-only today: the measured hot cost in
//! the texture generators' per-pixel helpers).
//!
//! ## Need
//! `v=$(sq 3)` (command substitution of a defined shell function)
//! arrives in the IR as
//! `Assign { targets: [v], expr: Capture { expr: Arrow([Expr(Call {
//! func: "sq", args })]), native: false } }`. The C backend TODOs this
//! shape (`/* TODO(unsupported): expr Capture { expr: Arrow([...]) } */`)
//! — it has no way to run a function in-process and capture its output,
//! so the whole construct is left unsupported. The JS backend solved it
//! with `directShellFnCalls` (resolve the exec → direct call) — but only
//! for JS, and only on the estree.
//!
//! This transform makes the resolution at the IR level: when the capture
//! wraps a DIRECT call of a defined `IrStmt::Function` whose effects are
//! capturable in-process, it rewrites the capture's inner
//! `Arrow([Expr(Call …)])` to a bare `Call { func, args }`. The
//! `Capture { expr: Call }` shape (as opposed to `Capture { expr: Arrow }`)
//! is the established "capture a SUBPROCESS" vs "capture a FUNCTION" split:
//! backends emit `v = capOutput(sq(args))` (in-process, no fork) instead
//! of the subprocess form.
//!
//! ## Scope
//! Only captures whose arrow is EXACTLY one `Expr(Call{func, args})`
//! where:
//!   - `func` names a defined `IrStmt::Function` in the same program,
//!   - the shared `function_purity::classify` verdict for that function is
//!     `Pure` or `Emulable` (output computable in-process, no subprocess),
//!     never `Impure`,
//!   - the function is never redefined after this capture site (a
//!     second `Function { name }` definition later = refuse).
//! Anything else is left untouched — refuse > guess.
//!
//! ## Placement
//! Registered in `transforms.rs` (SH2_TRANSFORMS gated). The estree
//! worker mediates the renderer arms: estree.rs, cfront.rs and the
//! C/Go/Perl generators each add a `Capture { expr: Call }` arm (run the
//! function with a fresh output buffer, return the concatenated lines).

use std::collections::HashMap;

use crate::ir::{IrExpr, IrStmt};
use crate::transforms::function_purity::{classify, Purity};

/// Apply the transform. Returns whether anything changed.
pub fn transform(stmts: &mut Vec<IrStmt>) -> bool {
    // collect the defined function names + their bodies
    let mut defs: Vec<(String, Vec<IrStmt>)> = Vec::new();
    for st in stmts.iter() {
        if let IrStmt::Function { name, body, .. } = st {
            defs.push((name.clone(), body.clone()));
        }
    }
    // A redefined name cannot be resolved statically. bash resolves a call to
    // the LAST definition, the backends emit one function per `Function`
    // statement, and `find()` below is first-definition-wins — so the three
    // disagree. Refuse the name entirely whenever it is defined more than
    // once; this is the redefinition rule the header has always promised
    // (BUGS_FOUND.md 11a, `sq(){ echo 3; }; sq(){ echo 4; }; v=$(sq)`).
    let fns: Vec<(String, Vec<IrStmt>)> = defs
        .iter()
        .filter(|(n, _)| defs.iter().filter(|(m, _)| m == n).count() == 1)
        .cloned()
        .collect();
    // The shared verdict (function_purity::classify) decides whether a
    // function's effects are capturable in-process. Computed HERE rather
    // than read from the analysis's static: a bisect may enable
    // direct-calls without function-purity, and registry order must not
    // be part of the answer.
    let pur = classify(stmts);
    let mut c = false;
    for st in stmts.iter_mut() {
        c |= transform_stmt(st, &fns, &pur);
    }
    c
}

fn transform_stmt(st: &mut IrStmt, fns: &[(String, Vec<IrStmt>)], pur: &HashMap<String, Purity>) -> bool {
    let mut c = false;
    match st {
        IrStmt::Assign { expr, .. } => c |= transform_expr(expr, fns, pur),
        IrStmt::If {
            cond,
            then,
            elsifs,
            else_,
        } => {
            c |= transform_expr(cond, fns, pur);
            for s in then.iter_mut() {
                c |= transform_stmt(s, fns, pur);
            }
            for (ec, eb) in elsifs.iter_mut() {
                c |= transform_expr(ec, fns, pur);
                for s in eb.iter_mut() {
                    c |= transform_stmt(s, fns, pur);
                }
            }
            for s in else_.iter_mut() {
                c |= transform_stmt(s, fns, pur);
            }
        }
        IrStmt::For { iter, body, .. } => {
            c |= transform_expr(iter, fns, pur);
            for s in body.iter_mut() {
                c |= transform_stmt(s, fns, pur);
            }
        }
        IrStmt::While { cond, body } => {
            c |= transform_expr(cond, fns, pur);
            for s in body.iter_mut() {
                c |= transform_stmt(s, fns, pur);
            }
        }
        IrStmt::DoWhile { body, cond, .. } => {
            for s in body.iter_mut() {
                c |= transform_stmt(s, fns, pur);
            }
            c |= transform_expr(cond, fns, pur);
        }
        IrStmt::Return(Some(e)) => c |= transform_expr(e, fns, pur),
        IrStmt::Exit(Some(e)) => c |= transform_expr(e, fns, pur),
        IrStmt::Function { body, .. } => {
            // a defined function's body may itself contain captures of
            // OTHER pure functions — recurse (its own name stays out)
            for s in body.iter_mut() {
                c |= transform_stmt(s, fns, pur);
            }
        }
        IrStmt::Subshell(v) | IrStmt::Background(v) | IrStmt::Block(v) | IrStmt::Redirect { inner: v, .. } => {
            for s in v.iter_mut() {
                c |= transform_stmt(s, fns, pur);
            }
        }
        IrStmt::Expr(e) => c |= transform_expr(e, fns, pur),
        _ => {}
    }
    c
}

fn transform_expr(e: &mut IrExpr, fns: &[(String, Vec<IrStmt>)], pur: &HashMap<String, Purity>) -> bool {
    let mut c = false;
    match e {
        // the target shape: v=$(sq 3)
        IrExpr::Capture { expr, .. } => {
            // clone the call OUT first — assigning `*expr` below would
            // invalidate a borrow of the old tree
            let direct = match extract_call(&**expr).cloned() {
                Some(call) if is_defined_pure_function(&call, fns, pur) => Some(call),
                _ => None,
            };
            if let Some(call) = direct {
                *expr = Box::new(call);
                c = true;
            } else {
                c |= transform_expr(expr, fns, pur);
            }
        }
        IrExpr::BinOp { lhs, rhs, .. } => {
            c |= transform_expr(lhs, fns, pur);
            c |= transform_expr(rhs, fns, pur);
        }
        IrExpr::Call { args, .. } => {
            for a in args.iter_mut() {
                c |= transform_expr(a, fns, pur);
            }
        }
        IrExpr::Index { key, .. } => c |= transform_expr(key, fns, pur),
        IrExpr::Ternary { cond, then, else_ } => {
            c |= transform_expr(cond, fns, pur);
            c |= transform_expr(then, fns, pur);
            c |= transform_expr(else_, fns, pur);
        }
        IrExpr::Interpolate(parts) => {
            for p in parts.iter_mut() {
                if let crate::ir::InterpPart::Expr(x) = p {
                    c |= transform_expr(x, fns, pur);
                }
            }
        }
        IrExpr::Arrow(body) => {
            for s in body.iter_mut() {
                c |= transform_stmt(s, fns, pur);
            }
        }
        _ => {}
    }
    c
}

/// Is `call` a `Call { func }` of a DEFINED function whose shared purity
/// verdict says its effects are capturable in-process?
fn is_defined_pure_function(
    call: &IrExpr,
    fns: &[(String, Vec<IrStmt>)],
    pur: &HashMap<String, Purity>,
) -> bool {
    let func = match call {
        IrExpr::Call { func, .. } => func,
        _ => return false,
    };
    // the redefinition filter already removed ambiguous names
    if !fns.iter().any(|(n, _)| n == func) {
        return false;
    }
    // Pure (no output at all) and Emulable (output computable in-process)
    // are both capturable; Impure is not. This is WIDER than the old
    // structural test in exactly the sound direction: control flow over
    // pure conditions is still capturable, an Exec never is.
    matches!(pur.get(func), Some(Purity::Pure) | Some(Purity::Emulable))
}

/// `Arrow([Expr(Call { func, args })])` → the Call, if that is exactly
/// the arrow's shape.
fn extract_call(expr: &IrExpr) -> Option<&IrExpr> {
    match expr {
        IrExpr::Arrow(body) => match body.as_slice() {
            [IrStmt::Expr(c)] => Some(c),
            _ => None,
        },
        _ => None,
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{AssignTarget, StrStyle};

    fn fn_def(name: &str, text: &str) -> IrStmt {
        IrStmt::Function {
            name: name.to_string(),
            params: vec![],
            body: vec![IrStmt::Output {
                value: IrExpr::Str(text.to_string(), StrStyle::DoubleQuoted),
                newline: true,
                target: None,
            }],
            named_blocks: vec![],
        }
    }

    fn capture_of(name: &str) -> IrStmt {
        IrStmt::Assign {
            targets: vec![AssignTarget {
                var: "v".to_string(),
                sigil: None,
                indices: vec![],
            }],
            expr: IrExpr::Capture {
                expr: Box::new(IrExpr::Arrow(vec![IrStmt::Expr(IrExpr::Call {
                    func: name.to_string(),
                    args: vec![],
                })])),
                native: false,
            },
            asm: None,
        }
    }

    fn captured_func(st: &IrStmt) -> Option<&str> {
        match st {
            IrStmt::Assign {
                expr: IrExpr::Capture { expr, .. },
                ..
            } => match &**expr {
                IrExpr::Call { func, .. } => Some(func),
                _ => None,
            },
            _ => None,
        }
    }

    /// One definition: the capture becomes a direct in-process call.
    #[test]
    fn rewrites_capture_of_a_single_definition() {
        let mut stmts = vec![fn_def("sq", "3"), capture_of("sq")];
        assert!(transform(&mut stmts));
        assert_eq!(captured_func(&stmts[1]), Some("sq"));
    }

    /// Redefinition: bash runs the LAST definition and the backends emit one
    /// function per statement, so the first-definition-wins table would
    /// resolve the wrong body. Regression for BUGS_FOUND.md 11a: refuse.
    #[test]
    fn refuses_capture_of_a_redefined_function() {
        let mut stmts = vec![fn_def("sq", "3"), fn_def("sq", "4"), capture_of("sq")];
        assert!(!transform(&mut stmts));
        assert_eq!(captured_func(&stmts[2]), None, "capture left as an Arrow");
    }

    fn if_echo_fn(name: &str) -> IrStmt {
        IrStmt::Function {
            name: name.to_string(),
            params: vec![],
            body: vec![IrStmt::If {
                cond: IrExpr::Int(1),
                then: vec![IrStmt::Output {
                    value: IrExpr::Str("y".to_string(), StrStyle::DoubleQuoted),
                    newline: true,
                    target: None,
                }],
                elsifs: vec![],
                else_: vec![],
            }],
            named_blocks: vec![],
        }
    }

    fn exec_fn(name: &str) -> IrStmt {
        IrStmt::Function {
            name: name.to_string(),
            params: vec![],
            body: vec![IrStmt::Exec {
                cmd: IrExpr::Str("rm".to_string(), StrStyle::DoubleQuoted),
                args: vec![],
                capture: None,
                redirects: vec![],
                env: vec![],
            }],
            named_blocks: vec![],
        }
    }

    /// The shared verdict is WIDER than the old structural test exactly
    /// where it is still sound: control flow over pure conditions is
    /// Emulable, so the capture can run in-process.
    #[test]
    fn control_flow_pure_output_is_direct_called() {
        let mut stmts = vec![if_echo_fn("f"), capture_of("f")];
        assert!(transform(&mut stmts));
        assert_eq!(captured_func(&stmts[1]), Some("f"));
    }

    /// …and a body with a real side effect is Impure, so it stays a subprocess.
    #[test]
    fn exec_body_is_not_direct_called() {
        let mut stmts = vec![exec_fn("f"), capture_of("f")];
        assert!(!transform(&mut stmts));
        assert_eq!(captured_func(&stmts[1]), None, "impure capture rewritten");
    }
}

// name: direct-calls
// prereqs: [function_purity — CONSUMED: classify() is called in this pass
//   (not read from a static), so a bisect that enables only direct-calls
//   still gets the verdict]
// invariant: `Capture { expr: Arrow([Expr(Call…)]) }` of a DEFINED
//   pure-output function becomes `Capture { expr: Call }`; every other
//   capture and every other statement is untouched.
// scope: offered to c (closes the `v=$(sq 3)` TODO), go, perl, sh,
//   estree (the estree owner — `directShellFnCalls` is superseded once
//   this lands)
// updates: none (first offer)
