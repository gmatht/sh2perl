//! function-purity — compute FUNCTION-LEVEL side-effect classes (Pure /
//! Emulable / Impure) by fixpoint over the call graph, the shIR
//! equivalent of sh2runtime's estree passes `lowerPureFunctions` +
//! `flattenAndOrAll` (JS-only today). The A1 JSON already carries
//! PER-CALL purity from the Rust parser (`"purity": "Emulable" |
//! "PureCpu" | "Spawn"` on every `Call`) — this pass lifts that to
//! function-level verdicts the renderers can act on.
//!
//! ## Need
//! Three backends need function purity and each derives it separately:
//!   - the estree pass `lowerPureFunctions` specializes pure helpers
//!     (the texture generators' per-pixel math) and `flattenAndOrAll`
//!     flattens `sh2.and()`/`sh2.or()` to native `&&`/`||` ONLY when the
//!     operands are side-effect-free (a lazy native operator would skip
//!     a side effect);
//!   - the C backend wants `static` + `const`-style knowledge (and the
//!     `v=$(sq 3)` capture-of-function lowering — see direct-calls);
//!   - the GLSL backend must know a helper emits no strings (only pure
//!     math) to inline it into a shader.
//! A single shIR verdict set serves all three.
//!
//! ## The classes
//! ```text
//! Pure    — the function body has NO observable effect and NO control
//!           flow that could diverge: only Assign/Declare/DeclareArray/
//!           Expr of pure expressions, If/While/For over pure conds.
//!           A call is pure iff the callee is Pure AND the args are pure.
//! Emulable— pure PLUS the body is only arithmetic/string Output
//!           (the `v=$(sq 3)` capture form): the output can be computed
//!           in-process, no subprocess.
//! Impure  — anything else (any Exec/Pipeline/WriteFile/Capture/
//!           Background/Subshell/Output-with-side-effect/Exit/Die).
//! ```
//!
//! ## Scope
//! Analysis-only (like `sync-ok-loops`): verdicts stored in module
//! statics keyed by function name, read by the renderers. No structural
//! mutation.
//!
//! ## Placement
//! Registered in `transforms.rs` (SH2_TRANSFORMS gated). The estree
//! worker mediates the renderer hooks: estree.rs reads the verdicts for
//! its and/or flatten + pure-helper specialization; the C/GLSL/Go
//! generators consume the same.

use std::cell::RefCell;
use std::collections::HashMap;

#[cfg(verus_only)]
use vstd::prelude::*;

use crate::ir::{IrExpr, IrStmt};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Purity {
    Impure,
    Emulable,
    Pure,
}

///
/// THREAD-LOCAL: see `background_decide` — a verdict belongs to the one
/// compilation that installed it, not to the process.
thread_local! {
    static VERDICTS: RefCell<Option<HashMap<String, Purity>>> = const { RefCell::new(None) };
}

/// Drop the cached verdict — the out-of-band caller's reset (see
/// `transforms::reset_verdicts`). These transforms are analysis-only: they
/// return `false` from `run()` and a RENDERER reads the verdict, so without
/// a reset a second run observes the PREVIOUS input's verdict.
pub fn clear_verdicts() {
    VERDICTS.with(|c| *c.borrow_mut() = None);
}

pub fn purity(name: &str) -> Option<Purity> {
    VERDICTS.with(|c| c.borrow().as_ref().and_then(|m| m.get(name).copied()))
}

/// Classify every top-level function by the call-graph fixpoint.
///
/// Pure (no verdict install): `direct_calls` consumes the same map inside
/// its own pass, so the answer does not depend on registry ORDER or on
/// both transforms being enabled in a bisect.
pub fn classify(stmts: &[IrStmt]) -> HashMap<String, Purity> {
    // bodies keyed by function name
    let mut bodies: HashMap<String, Vec<IrStmt>> = HashMap::new();
    for st in stmts.iter() {
        if let IrStmt::Function { name, body, .. } = st {
            bodies.insert(name.clone(), body.clone());
        }
    }
    // fixpoint: purity(f) = min over its body of the per-stmt purity,
    // where a call's purity is the callee's (0 = Impure, 1 = Emulable,
    // 2 = Pure — the min is the conservative meet).
    let mut v: HashMap<String, Purity> = HashMap::new();
    loop {
        let mut changed = false;
        for (name, body) in bodies.iter() {
            let p = purity_or_pure(body.iter().map(|s| stmt_purity(s, &v)).min());
            if v.get(name) != Some(&p) {
                v.insert(name.clone(), p);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    v
}

/// Apply the transform (analysis-only — computes + caches the verdicts).
pub fn transform(stmts: &mut Vec<IrStmt>) -> bool {
    let v = classify(stmts);
    VERDICTS.with(|c| *c.borrow_mut() = Some(v));
    false // analysis-only
}

// ---- pure decision helpers (proved in proofs/verus/function_purity_real.rs) --

#[cfg_attr(verus_only, verus_spec(r =>
    ensures crate::spec_purity(r)
        == crate::spec_meet(crate::spec_purity(a), crate::spec_purity(b)),
))]
fn purity_meet(a: Purity, b: Purity) -> Purity {
    match (a, b) {
        (Purity::Impure, _) | (_, Purity::Impure) => Purity::Impure,
        (Purity::Emulable, _) | (_, Purity::Emulable) => Purity::Emulable,
        _ => Purity::Pure,
    }
}

#[cfg_attr(verus_only, verus_spec(r =>
    ensures crate::spec_purity(r) == crate::spec_or_pure(opt),
))]
fn purity_or_pure(opt: Option<Purity>) -> Purity {
    match opt {
        Some(p) => p,
        None => Purity::Pure,
    }
}

#[cfg_attr(verus_only, verus_spec(r =>
    ensures crate::spec_purity(r) == crate::spec_or_impure(opt),
))]
fn purity_or_impure(opt: Option<Purity>) -> Purity {
    match opt {
        Some(p) => p,
        None => Purity::Impure,
    }
}

#[cfg_attr(verus_only, verus_spec(r =>
    ensures crate::spec_purity(r) == crate::spec_output_purity(crate::spec_purity(v)),
))]
fn output_purity(v: Purity) -> Purity {
    match v {
        Purity::Impure => Purity::Impure,
        _ => Purity::Emulable,
    }
}

fn stmt_purity(st: &IrStmt, callees: &HashMap<String, Purity>) -> Purity {
    match st {
        IrStmt::Assign { expr, .. } => expr_purity(expr, callees),
        IrStmt::Declare { init, .. } => purity_or_pure(
            init.as_ref().map(|i| expr_purity(i, callees)),
        ),
        IrStmt::DeclareArray { elements, .. } => purity_or_pure(
            elements.iter().map(|e| expr_purity(e, callees)).min(),
        ),
        IrStmt::Expr(e) => expr_purity(e, callees),
        IrStmt::If { cond, then, elsifs, else_, .. } => {
            let mut p = expr_purity(cond, callees);
            for s in then {
                p = purity_meet(p, stmt_purity(s, callees));
            }
            for (c, b) in elsifs {
                p = purity_meet(p, expr_purity(c, callees));
                for s in b {
                    p = purity_meet(p, stmt_purity(s, callees));
                }
            }
            for s in else_ {
                p = purity_meet(p, stmt_purity(s, callees));
            }
            p
        }
        IrStmt::For { iter, body, .. } | IrStmt::While { cond: iter, body } => {
            let mut p = expr_purity(iter, callees);
            for s in body {
                p = purity_meet(p, stmt_purity(s, callees));
            }
            p
        }
        IrStmt::Output { value, .. } => {
            // an Output is EMULABLE (the value can be captured) but not
            // PURE (it emits bytes)
            output_purity(expr_purity(value, callees))
        }
        _ => Purity::Impure, // Exec/Pipeline/WriteFile/Capture/Background/… 
    }
}

fn expr_purity(e: &IrExpr, callees: &HashMap<String, Purity>) -> Purity {
    match e {
        IrExpr::Int(_) | IrExpr::Str(_, _) | IrExpr::Var(_, _) | IrExpr::Bool(_) | IrExpr::Range { .. } => Purity::Pure,
        IrExpr::BinOp { lhs, rhs, .. } => {
            purity_meet(expr_purity(lhs, callees), expr_purity(rhs, callees))
        }
        IrExpr::Call { func, args } => {
            // a builtin (arith/test/…) is pure; a shell function's
            // purity is the callee verdict (unknown → conservative
            // Impure)
            let f = purity_or_impure(callees.get(func).copied());
            let a = purity_or_pure(args.iter().map(|a| expr_purity(a, callees)).min());
            purity_meet(f, a)
        }
        IrExpr::Arith(_, _) => Purity::Pure,
        IrExpr::Interpolate(parts) => purity_or_pure(
            parts
                .iter()
                .map(|p| match p {
                    crate::ir::InterpPart::Lit(_) => Purity::Pure,
                    crate::ir::InterpPart::Expr(x) => expr_purity(x, callees),
                })
                .min(),
        ),
        IrExpr::Index { key, .. } => expr_purity(key, callees),
        IrExpr::Ternary { cond, then, else_, .. } => purity_meet(
            purity_meet(expr_purity(cond, callees), expr_purity(then, callees)),
            expr_purity(else_, callees),
        ),
        IrExpr::Capture { .. } | IrExpr::Arrow(_) | IrExpr::MethodCall { .. } => Purity::Impure,
        _ => Purity::Impure,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{AssignTarget, StrStyle};

    fn assign(name: &str) -> IrStmt {
        IrStmt::Assign {
            targets: vec![AssignTarget {
                var: name.to_string(),
                sigil: None,
                indices: vec![],
            }],
            expr: IrExpr::Int(1),
            asm: None,
        }
    }

    fn echo() -> IrStmt {
        IrStmt::Output {
            value: IrExpr::Str("hi".to_string(), StrStyle::DoubleQuoted),
            newline: true,
            target: None,
        }
    }

    fn exec() -> IrStmt {
        IrStmt::Exec {
            cmd: IrExpr::Str("rm".to_string(), StrStyle::DoubleQuoted),
            args: vec![],
            capture: None,
            redirects: vec![],
            env: vec![],
        }
    }

    fn fn_def(name: &str, body: Vec<IrStmt>) -> IrStmt {
        IrStmt::Function {
            name: name.to_string(),
            params: vec![],
            body,
            named_blocks: vec![],
        }
    }

    /// Run the analysis over `stmts` and report the verdict for `name`.
    fn verdict(stmts: &mut Vec<IrStmt>, name: &str) -> Option<Purity> {
        clear_verdicts();
        transform(stmts);
        purity(name)
    }

    /// `pin_pure_assign_body`: a body of plain assignments is Pure.
    #[test]
    fn an_assignment_body_is_pure() {
        let mut stmts = vec![fn_def("f", vec![assign("x")])];
        assert_eq!(verdict(&mut stmts, "f"), Some(Purity::Pure));
    }

    /// `pin_output_body_emulable`: a body that only echoes is Emulable (the
    /// value can be computed in-process) but not Pure (it emits bytes).
    #[test]
    fn an_echo_body_is_emulable() {
        let mut stmts = vec![fn_def("f", vec![echo()])];
        assert_eq!(verdict(&mut stmts, "f"), Some(Purity::Emulable));
    }

    /// `pin_other_body_impure`: any other statement kind (a shell-out here)
    /// makes the body Impure.
    #[test]
    fn a_shell_out_body_is_impure() {
        let mut stmts = vec![fn_def("f", vec![assign("x"), exec()])];
        assert_eq!(verdict(&mut stmts, "f"), Some(Purity::Impure));
    }

    /// `pin_pure_call_pure`: a call to a Pure callee with pure args is Pure.
    #[test]
    fn a_call_to_a_pure_function_is_pure() {
        let g = fn_def("g", vec![assign("x")]);
        let f = fn_def(
            "f",
            vec![IrStmt::Expr(IrExpr::Call {
                func: "g".to_string(),
                args: vec![IrExpr::Int(1)],
            })],
        );
        let mut stmts = vec![g, f];
        assert_eq!(verdict(&mut stmts, "g"), Some(Purity::Pure));
        assert_eq!(verdict(&mut stmts, "f"), Some(Purity::Pure));
    }

    /// `pin_unknown_callee_impure`: a call to a function the program never
    /// defines is Impure (the conservative direction).
    #[test]
    fn a_call_to_an_unknown_function_is_impure() {
        let f = fn_def(
            "f",
            vec![IrStmt::Expr(IrExpr::Call {
                func: "nowhere".to_string(),
                args: vec![],
            })],
        );
        let mut stmts = vec![f];
        assert_eq!(verdict(&mut stmts, "f"), Some(Purity::Impure));
    }

    /// `pin_impure_arg_taints`: an impure argument taints the call, even to a
    /// Pure callee.
    #[test]
    fn a_capture_argument_taints_a_pure_call() {
        let g = fn_def("g", vec![assign("x")]);
        let f = fn_def(
            "f",
            vec![IrStmt::Expr(IrExpr::Call {
                func: "g".to_string(),
                args: vec![IrExpr::Capture {
                    expr: Box::new(IrExpr::Arrow(vec![])),
                    native: false,
                }],
            })],
        );
        let mut stmts = vec![g, f];
        assert_eq!(verdict(&mut stmts, "f"), Some(Purity::Impure));
    }
}

// name: function-purity
// prereqs: [none — the call-graph fixpoint is self-contained; CONSUMED by
//   direct-calls through classify() (the Pure/Emulable verdict gates the
//   capture lowering)]
// invariant: analysis-only; no structural mutation. A function is
//   Impure unless every statement/expr in its body meets the class —
//   the meet is the MIN (conservative). The renderers must re-run (or
//   reset) the transform per program.
// scope: offered to estree (owner — supersedes lowerPureFunctions +
//   the flattenAndOrAll operand gate), c, glsl, go, perl, sh
// updates: none (first offer)
