//! merge-init-assignments — fold the emitter's conservative declaration
//! default followed by a first unconditional assignment into one init.
//!
//! The ESTree lower.js pass performs the equivalent rewrite after rendering:
//!
//! ```text
//! let x = 0; x = 6;
//! ```
//!
//! becomes:
//!
//! ```text
//! let x = 6;
//! ```
//!
//! Keeping this at A1 means every backend can remove the same dead default
//! and, more importantly, every backend sees the same first-definition fact.
//! This is deliberately narrower than general copy propagation: it does not
//! move an expression across a statement and does not fold calls, captures,
//! arithmetic ASTs, or assignments with indices.
//!
//! REFUSE > GUESS: only adjacent `Declare` + `Assign` pairs are touched.

#[cfg(verus_only)]
use vstd::prelude::*;
#[cfg(verus_only)]
use vstd::string::*;

use crate::ir::{IrExpr, IrStmt};

/// Apply the transform recursively to every statement list.
pub fn transform(stmts: &mut Vec<IrStmt>) -> bool {
    let mut changed = false;
    for st in stmts.iter_mut() {
        changed |= recurse(st);
    }
    changed |= merge_adjacent(stmts);
    changed
}

/// Fold adjacent declaration/assignment pairs in one statement list.
#[cfg_attr(verus_only, verus_spec(r =>
    ensures
        final(stmts)@ == crate::spec_run(old(stmts)@, 0),
        r == (final(stmts)@.len() < old(stmts)@.len()),
        !r ==> final(stmts)@ == old(stmts)@,
))]
fn merge_adjacent(stmts: &mut Vec<IrStmt>) -> bool {
    let mut k = 0;
    let mut changed = false;
    #[cfg_attr(verus_only, verus_spec(invariant
        0 <= k <= stmts@.len(),
        stmts@.len() <= old(stmts)@.len(),
        crate::spec_run(stmts@, k as int) == crate::spec_run(old(stmts)@, 0),
        changed == (stmts@.len() < old(stmts)@.len()),
        !changed ==> stmts@ == old(stmts)@,
        decreases stmts@.len() - k as int,
    ))]
    while k < stmts.len() && k + 1 < stmts.len() {
        let mergeable = match (&stmts[k], &stmts[k + 1]) {
            (
                IrStmt::Declare {
                    vars,
                    init: Some(init),
                    ..
                },
                IrStmt::Assign {
                    targets,
                    expr,
                    asm: None,
                },
            ) if vars.len() == 1
                && is_literal(init)
                && targets.len() == 1
                && targets[0].var == vars[0].name
                && targets[0].indices.is_empty()
                && pure(expr)
                && !reads_var(expr, &vars[0].name) =>
            {
                true
            }
            _ => false,
        };
        if mergeable {
            merge_step(stmts, k);
            changed = true;
        } else {
            k += 1;
        }
    }
    changed
}

/// Fold the adjacent pair at `k`: set the declaration's init to the
/// assignment RHS and remove the assignment. The caller has already checked
/// the pair shape.
#[cfg_attr(verus_only, verus_spec(r =>
    requires
        k < usize::MAX,
        crate::spec_mergeable(old(stmts)@, k as int),
    ensures final(stmts)@ == crate::spec_merge_step(old(stmts)@, k as int),
))]
fn merge_step(stmts: &mut Vec<IrStmt>, k: usize) {
    let removed = stmts.remove(k + 1);
    let rhs = match removed {
        IrStmt::Assign { expr, .. } => expr,
        _ => {
            #[cfg(verus_only)]
            proof! {
                assert(false);
            }
            return;
        }
    };
    if let IrStmt::Declare { init, .. } = &mut stmts[k] {
        *init = Some(rhs);
    }
}

#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_is_literal(*e),
))]
fn is_literal(e: &IrExpr) -> bool {
    matches!(e, IrExpr::Int(_) | IrExpr::Str(_, _) | IrExpr::Bool(_))
}

/// Backend-neutral purity subset. Variable reads are harmless here because
/// the two original statements are adjacent and the assignment remains at
/// the same evaluation point relative to all other statements.
///
/// The walk carries an explicit fuel budget for Verus termination: the
/// wrappers pass `usize::MAX`, which no realizable expression can exhaust
/// (recursion depth is bounded by the stack). At a fuel cutoff the walk
/// conservatively refuses (purity false, reads false).
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_pure(*e),
))]
fn pure(e: &IrExpr) -> bool {
    pure_f(e, usize::MAX)
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires fuel >= 1,
    ensures r == crate::spec_pure_f(*e, fuel),
    decreases fuel,
))]
fn pure_f(e: &IrExpr, fuel: usize) -> bool {
    match e {
        IrExpr::Int(_)
        | IrExpr::Str(_, _)
        | IrExpr::Var(_, _)
        | IrExpr::Ident(_)
        | IrExpr::Bool(_)
        | IrExpr::Json(_) => true,
        IrExpr::BinOp { lhs, rhs, .. } => {
            if fuel < 2 {
                false
            } else {
                pure_f(lhs, fuel - 1) && pure_f(rhs, fuel - 1)
            }
        }
        IrExpr::Ternary { cond, then, else_ } => {
            if fuel < 2 {
                false
            } else {
                pure_f(cond, fuel - 1) && pure_f(then, fuel - 1) && pure_f(else_, fuel - 1)
            }
        }
        IrExpr::DefinedOr { expr, default } => {
            if fuel < 2 {
                false
            } else {
                pure_f(expr, fuel - 1) && pure_f(default, fuel - 1)
            }
        }
        IrExpr::Interpolate(parts) => {
            if fuel < 2 {
                false
            } else {
                pure_parts_f(parts, fuel - 1)
            }
        }
        IrExpr::Array(items) => {
            if fuel < 2 {
                false
            } else {
                pure_items_f(items, fuel - 1)
            }
        }
        // Calls, captures, redirects, arithmetic evaluators, and raw host
        // expressions can observe status or throw, so keep the pair intact.
        _ => false,
    }
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires fuel >= 1,
    ensures r == crate::spec_pure_parts(parts@, fuel),
    decreases fuel,
))]
fn pure_parts_f(parts: &Vec<crate::ir::InterpPart>, fuel: usize) -> bool {
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        0 <= i <= parts@.len(),
        fuel >= 1,
        forall|j: int| 0 <= j < i ==> (crate::spec_pure_part(parts@[j], (fuel - 1) as usize)),
        decreases parts@.len() - i,
    ))]
    while i < parts.len() {
        if !pure_part_f(&parts[i], fuel - 1) {
            return false;
        }
        i += 1;
    }
    true
}

#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_pure_part(*p, fuel),
    decreases fuel,
))]
fn pure_part_f(p: &crate::ir::InterpPart, fuel: usize) -> bool {
    match p {
        crate::ir::InterpPart::Lit(_) => true,
        crate::ir::InterpPart::Expr(x) => {
            if fuel < 2 {
                false
            } else {
                pure_f(x, fuel - 1)
            }
        }
    }
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires fuel >= 1,
    ensures r == crate::spec_pure_items(items@, fuel),
    decreases fuel,
))]
fn pure_items_f(items: &Vec<IrExpr>, fuel: usize) -> bool {
    if fuel < 2 {
        #[cfg(verus_only)]
        proof! {
            if items@.len() > 0 {
                assert(!crate::spec_pure_f(items@[0], 0usize));
            }
        }
        return items.is_empty();
    }
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        0 <= i <= items@.len(),
        fuel >= 2,
        forall|j: int| 0 <= j < i ==> (crate::spec_pure_f(items@[j], (fuel - 1) as usize)),
        decreases items@.len() - i,
    ))]
    while i < items.len() {
        if !pure_f(&items[i], fuel - 1) {
            return false;
        }
        i += 1;
    }
    true
}

#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_reads_var(*e, name@),
))]
fn reads_var(e: &IrExpr, name: &str) -> bool {
    reads_var_f(e, name, usize::MAX)
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires fuel >= 1,
    ensures r == crate::spec_reads_f(*e, name@, fuel),
    decreases fuel,
))]
fn reads_var_f(e: &IrExpr, name: &str, fuel: usize) -> bool {
    match e {
        IrExpr::Var(v, _) | IrExpr::Ident(v) => v.as_str() == name,
        IrExpr::Index { var, key } => {
            var.as_str() == name
                || (if fuel < 2 {
                    false
                } else {
                    reads_var_f(key, name, fuel - 1)
                })
        }
        IrExpr::BinOp { lhs, rhs, .. } => {
            if fuel < 2 {
                false
            } else {
                reads_var_f(lhs, name, fuel - 1) || reads_var_f(rhs, name, fuel - 1)
            }
        }
        IrExpr::Ternary { cond, then, else_ } => {
            if fuel < 2 {
                false
            } else {
                reads_var_f(cond, name, fuel - 1)
                    || reads_var_f(then, name, fuel - 1)
                    || reads_var_f(else_, name, fuel - 1)
            }
        }
        IrExpr::DefinedOr { expr, default } => {
            if fuel < 2 {
                false
            } else {
                reads_var_f(expr, name, fuel - 1) || reads_var_f(default, name, fuel - 1)
            }
        }
        IrExpr::Interpolate(parts) => {
            if fuel < 2 {
                false
            } else {
                reads_parts_f(parts, name, fuel - 1)
            }
        }
        IrExpr::Array(items) => {
            if fuel < 2 {
                false
            } else {
                reads_items_f(items, name, fuel - 1)
            }
        }
        _ => false,
    }
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires fuel >= 1,
    ensures r == crate::spec_reads_parts(parts@, name@, fuel),
    decreases fuel,
))]
fn reads_parts_f(parts: &Vec<crate::ir::InterpPart>, name: &str, fuel: usize) -> bool {
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        0 <= i <= parts@.len(),
        fuel >= 1,
        forall|j: int| 0 <= j < i ==> !(crate::spec_reads_part(parts@[j], name@, (fuel - 1) as usize)),
        decreases parts@.len() - i,
    ))]
    while i < parts.len() {
        if reads_part_f(&parts[i], name, fuel - 1) {
            return true;
        }
        i += 1;
    }
    false
}

#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_reads_part(*p, name@, fuel),
    decreases fuel,
))]
fn reads_part_f(p: &crate::ir::InterpPart, name: &str, fuel: usize) -> bool {
    match p {
        crate::ir::InterpPart::Lit(_) => false,
        crate::ir::InterpPart::Expr(x) => {
            if fuel < 2 {
                false
            } else {
                reads_var_f(x, name, fuel - 1)
            }
        }
    }
}

#[cfg_attr(verus_only, verus_spec(r =>
    requires fuel >= 1,
    ensures r == crate::spec_reads_items(items@, name@, fuel),
    decreases fuel,
))]
fn reads_items_f(items: &Vec<IrExpr>, name: &str, fuel: usize) -> bool {
    if fuel < 2 {
        #[cfg(verus_only)]
        proof! {
            assert forall|j: int| 0 <= j < items@.len()
                implies !(crate::spec_reads_f(items@[j], name@, 0usize)) by {
            };
        }
        return false;
    }
    let mut i = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        0 <= i <= items@.len(),
        fuel >= 2,
        forall|j: int| 0 <= j < i ==> !(crate::spec_reads_f(items@[j], name@, (fuel - 1) as usize)),
        decreases items@.len() - i,
    ))]
    while i < items.len() {
        if reads_var_f(&items[i], name, fuel - 1) {
            return true;
        }
        i += 1;
    }
    false
}

fn recurse(st: &mut IrStmt) -> bool {
    match st {
        IrStmt::If {
            cond,
            then,
            elsifs,
            else_,
        } => {
            let mut c = recurse_expr(cond);
            c |= transform(then);
            for (cond, body) in elsifs {
                c |= recurse_expr(cond);
                c |= transform(body);
            }
            c |= transform(else_);
            c
        }
        IrStmt::Try {
            body,
            excepts,
            else_body,
            finally_body,
        } => {
            let mut c = transform(body) | transform(else_body) | transform(finally_body);
            for ex in excepts {
                if let Some(e) = &mut ex.match_expr {
                    c |= recurse_expr(e);
                }
                c |= transform(&mut ex.body);
            }
            c
        }
        IrStmt::For { iter, body, .. } => recurse_expr(iter) | transform(body),
        IrStmt::ForInit {
            init,
            cond,
            step,
            body,
        } => {
            let c = transform(init) | recurse_expr(cond) | transform(step) | transform(body);
            c
        }
        IrStmt::While { cond, body } => recurse_expr(cond) | transform(body),
        IrStmt::DoWhile { body, cond, .. } => transform(body) | recurse_expr(cond),
        IrStmt::Case {
            discriminant,
            clauses,
        } => {
            let mut c = recurse_expr(discriminant);
            for cl in clauses {
                c |= transform(&mut cl.body);
            }
            c
        }
        IrStmt::Redirect { inner, redirects } => {
            let mut c = transform(inner);
            for r in redirects {
                c |= recurse_expr(&mut r.target);
            }
            c
        }
        IrStmt::Function {
            body, named_blocks, ..
        } => {
            let mut c = transform(body);
            for (_, b) in named_blocks {
                c |= transform(b);
            }
            c
        }
        IrStmt::Subshell(body) | IrStmt::Background(body) | IrStmt::Block(body) => transform(body),
        IrStmt::Select { clauses } => {
            let mut c = false;
            for cl in clauses {
                if let Some(e) = &mut cl.ch {
                    c |= recurse_expr(e);
                }
                if let Some(e) = &mut cl.value {
                    c |= recurse_expr(e);
                }
                c |= transform(&mut cl.body);
            }
            c
        }
        _ => false,
    }
}

fn recurse_expr(e: &mut IrExpr) -> bool {
    match e {
        IrExpr::BinOp { lhs, rhs, .. } => recurse_expr(lhs) | recurse_expr(rhs),
        IrExpr::Ternary { cond, then, else_ } => {
            recurse_expr(cond) | recurse_expr(then) | recurse_expr(else_)
        }
        IrExpr::DefinedOr { expr, default } => recurse_expr(expr) | recurse_expr(default),
        IrExpr::Index { key, .. } => recurse_expr(key),
        IrExpr::Call { args, .. } | IrExpr::Array(args) => {
            args.iter_mut().map(recurse_expr).any(|x| x)
        }
        IrExpr::Interpolate(parts) => parts
            .iter_mut()
            .map(|p| match p {
                crate::ir::InterpPart::Lit(_) => false,
                crate::ir::InterpPart::Expr(x) => recurse_expr(x),
            })
            .any(|x| x),
        IrExpr::Arrow(body) => transform(body),
        IrExpr::Lambda { body, .. } => transform(body),
        IrExpr::ArrayComp {
            iter, elem, cond, ..
        } => {
            let mut c = recurse_expr(iter) | recurse_expr(elem);
            if let Some(x) = cond {
                c |= recurse_expr(x);
            }
            c
        }
        IrExpr::Splice(x) => recurse_expr(x),
        _ => false,
        IrExpr::Ext(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::StrStyle;

    fn declare(name: &str, init: IrExpr) -> IrStmt {
        IrStmt::Declare {
            vars: vec![crate::ir::Decl {
                name: name.to_string(),
                sigil: None,
            }],
            init: Some(init),
            local: false,
        }
    }

    fn assign(name: &str, e: IrExpr) -> IrStmt {
        IrStmt::Assign {
            targets: vec![crate::ir::AssignTarget {
                var: name.to_string(),
                sigil: None,
                indices: Vec::new(),
            }],
            expr: e,
            asm: None,
        }
    }

    fn output(name: &str) -> IrStmt {
        IrStmt::Output {
            value: IrExpr::Var(name.to_string(), None),
            newline: true,
            target: None,
        }
    }

    fn init_of(st: &IrStmt) -> &Option<IrExpr> {
        match st {
            IrStmt::Declare { init, .. } => init,
            other => panic!("expected a declaration, got {other:?}"),
        }
    }

    /// `x=0; x=6` merges to `x=6`: the assignment statement is gone, the
    /// declaration carries the real first value, and the tail survives.
    #[test]
    fn the_declaration_default_merges_into_the_first_assignment() {
        let mut p = vec![declare("x", IrExpr::Int(0)), assign("x", IrExpr::Int(6)), output("x")];
        assert!(transform(&mut p));
        assert_eq!(p.len(), 2, "the assignment statement must be removed");
        assert_eq!(init_of(&p[0]), &Some(IrExpr::Int(6)));
        assert_eq!(p[1], output("x"));
    }

    /// A different name is not a pair: the declaration and the assignment are
    /// both kept, unchanged.
    #[test]
    fn an_assignment_to_another_name_is_refused() {
        let mut p = vec![declare("x", IrExpr::Int(0)), assign("y", IrExpr::Int(6))];
        let before = format!("{p:?}");
        assert!(!transform(&mut p));
        assert_eq!(format!("{p:?}"), before);
    }

    /// The self-read guard: `x=0; x=x` would change meaning if merged (the
    /// first value is read), so the pair stays.
    #[test]
    fn an_rhs_that_reads_the_name_is_refused() {
        let mut p = vec![
            declare("x", IrExpr::Int(0)),
            assign("x", IrExpr::Var("x".to_string(), None)),
        ];
        let before = format!("{p:?}");
        assert!(!transform(&mut p));
        assert_eq!(format!("{p:?}"), before);
    }

    /// The purity guard: an RHS that can observe status or throw (here a
    /// call) keeps the pair intact.
    #[test]
    fn an_impure_rhs_is_refused() {
        let mut p = vec![
            declare("x", IrExpr::Int(0)),
            assign(
                "x",
                IrExpr::Call {
                    func: "exec".to_string(),
                    args: vec![IrExpr::Str("true".to_string(), StrStyle::DoubleQuoted)],
                },
            ),
        ];
        let before = format!("{p:?}");
        assert!(!transform(&mut p));
        assert_eq!(format!("{p:?}"), before);
    }

    /// After a merge the same index is re-checked, so a second adjacent
    /// assignment folds too: `x=0; x=6; x=7` becomes `x=7`.
    #[test]
    fn a_second_adjacent_assignment_folds_too() {
        let mut p = vec![
            declare("x", IrExpr::Int(0)),
            assign("x", IrExpr::Int(6)),
            assign("x", IrExpr::Int(7)),
        ];
        assert!(transform(&mut p));
        assert_eq!(p.len(), 1);
        assert_eq!(init_of(&p[0]), &Some(IrExpr::Int(7)));
    }

    fn declare_uninit(name: &str) -> IrStmt {
        IrStmt::Declare {
            vars: vec![crate::ir::Decl {
                name: name.to_string(),
                sigil: None,
            }],
            init: None,
            local: false,
        }
    }

    fn target(name: &str) -> crate::ir::AssignTarget {
        crate::ir::AssignTarget {
            var: name.to_string(),
            sigil: None,
            indices: Vec::new(),
        }
    }

    fn decl_of(name: &str) -> crate::ir::Decl {
        crate::ir::Decl {
            name: name.to_string(),
            sigil: None,
        }
    }

    /// The single-variable guard: one literal init serves two names, so it is
    /// not the first value of either one. The pair stays.
    #[test]
    fn a_multi_variable_declaration_is_refused() {
        let mut p = vec![
            IrStmt::Declare {
                vars: vec![decl_of("x"), decl_of("y")],
                init: Some(IrExpr::Int(0)),
                local: false,
            },
            assign("x", IrExpr::Int(6)),
        ];
        let before = format!("{p:?}");
        assert!(!transform(&mut p), "a two-name declaration must not fold");
        assert_eq!(format!("{p:?}"), before);
    }

    /// The literal-default guard: only the emitter's literal default is a
    /// throwaway initialiser. A computed default may have an effect, so the
    /// pair stays.
    #[test]
    fn a_non_literal_default_is_refused() {
        let mut p = vec![
            declare("x", IrExpr::Var("y".to_string(), None)),
            assign("x", IrExpr::Int(6)),
        ];
        let before = format!("{p:?}");
        assert!(!transform(&mut p), "a computed default must not be replaced");
        assert_eq!(format!("{p:?}"), before);
    }

    /// No init at all is not a pair: there is no default to replace.
    #[test]
    fn a_declaration_without_init_is_refused() {
        let mut p = vec![declare_uninit("x"), assign("x", IrExpr::Int(6))];
        let before = format!("{p:?}");
        assert!(!transform(&mut p), "an uninitialised declaration must not fold");
        assert_eq!(format!("{p:?}"), before);
    }

    /// The single-target guard: `x=y=6` assigns two names at once, so it is
    /// not the first value of `x` alone.
    #[test]
    fn a_multi_target_assignment_is_refused() {
        let mut p = vec![
            declare("x", IrExpr::Int(0)),
            IrStmt::Assign {
                targets: vec![target("x"), target("y")],
                expr: IrExpr::Int(6),
                asm: None,
            },
        ];
        let before = format!("{p:?}");
        assert!(!transform(&mut p), "a two-target assignment must not fold");
        assert_eq!(format!("{p:?}"), before);
    }

    /// The index guard: `x[1]=6` writes one ELEMENT, not the whole variable.
    /// Folding it into the declaration would drop the element write.
    #[test]
    fn an_indexed_target_is_refused() {
        let mut indexed = target("x");
        indexed.indices = vec![IrExpr::Int(1)];
        let mut p = vec![
            declare("x", IrExpr::Int(0)),
            IrStmt::Assign {
                targets: vec![indexed],
                expr: IrExpr::Int(6),
                asm: None,
            },
        ];
        let before = format!("{p:?}");
        assert!(!transform(&mut p), "an element write must not fold");
        assert_eq!(format!("{p:?}"), before);
    }

    /// The asm guard: an asm-label assignment carries symbol metadata that a
    /// declaration cannot express.
    #[test]
    fn an_assignment_with_asm_is_refused() {
        let mut p = vec![
            declare("x", IrExpr::Int(0)),
            IrStmt::Assign {
                targets: vec![target("x")],
                expr: IrExpr::Int(6),
                asm: Some(crate::ir::AsmSpec {
                    template: "mov".to_string(),
                    volatile: false,
                    outputs: Vec::new(),
                    inputs: Vec::new(),
                    clobbers: Vec::new(),
                }),
            },
        ];
        let before = format!("{p:?}");
        assert!(!transform(&mut p), "an asm assignment must not fold");
        assert_eq!(format!("{p:?}"), before);
    }

    /// Accept path for the purity guard: variable reads, arithmetic, ternary,
    /// defined-or, interpolation and array shapes are pure, so they fold.
    #[test]
    fn pure_rhs_shapes_merge() {
        let v = || IrExpr::Var("y".to_string(), None);
        let shapes: Vec<(&str, IrExpr)> = vec![
            ("variable", v()),
            (
                "arithmetic",
                IrExpr::BinOp {
                    lhs: Box::new(v()),
                    op: crate::ir::BinOpKind::Add,
                    rhs: Box::new(IrExpr::Int(1)),
                },
            ),
            (
                "ternary",
                IrExpr::Ternary {
                    cond: Box::new(v()),
                    then: Box::new(IrExpr::Int(1)),
                    else_: Box::new(IrExpr::Int(2)),
                },
            ),
            (
                "defined-or",
                IrExpr::DefinedOr {
                    expr: Box::new(v()),
                    default: Box::new(IrExpr::Int(3)),
                },
            ),
            (
                "interpolation",
                IrExpr::Interpolate(vec![
                    crate::ir::InterpPart::Lit("a".to_string()),
                    crate::ir::InterpPart::Expr(Box::new(v())),
                ]),
            ),
            ("array", IrExpr::Array(vec![v(), IrExpr::Int(4)])),
        ];
        for (label, rhs) in shapes {
            let mut p = vec![declare("x", IrExpr::Int(0)), assign("x", rhs.clone())];
            assert!(transform(&mut p), "{label}: a pure rhs must fold");
            assert_eq!(init_of(&p[0]), &Some(rhs), "{label}: the rhs must land in the init");
        }
    }

    /// Refuse path for the self-read guard, nested: the read of `x` hides in
    /// a ternary, so `x=0; x=(x?1:2)` must stay two statements.
    #[test]
    fn a_nested_read_of_the_name_is_refused() {
        let mut p = vec![
            declare("x", IrExpr::Int(0)),
            assign(
                "x",
                IrExpr::Ternary {
                    cond: Box::new(IrExpr::Var("x".to_string(), None)),
                    then: Box::new(IrExpr::Int(1)),
                    else_: Box::new(IrExpr::Int(2)),
                },
            ),
        ];
        let before = format!("{p:?}");
        assert!(!transform(&mut p), "a nested self-read must not fold");
        assert_eq!(format!("{p:?}"), before);
    }

    /// Every container body is visited: a declaration/assignment pair inside
    /// each statement form folds, so no recursion arm is a no-op.
    #[test]
    fn every_container_body_is_recursed() {
        let cond = || IrExpr::Var("c".to_string(), None);
        let pair = || vec![declare("x", IrExpr::Int(0)), assign("x", IrExpr::Int(6))];
        let cases: Vec<(&str, Vec<IrStmt>)> = vec![
            (
                "if-then",
                vec![IrStmt::If {
                    cond: cond(),
                    then: pair(),
                    elsifs: Vec::new(),
                    else_: Vec::new(),
                }],
            ),
            (
                "if-elsif",
                vec![IrStmt::If {
                    cond: cond(),
                    then: Vec::new(),
                    elsifs: vec![(cond(), pair())],
                    else_: Vec::new(),
                }],
            ),
            (
                "if-else",
                vec![IrStmt::If {
                    cond: cond(),
                    then: Vec::new(),
                    elsifs: Vec::new(),
                    else_: pair(),
                }],
            ),
            (
                "try-body",
                vec![IrStmt::Try {
                    body: pair(),
                    excepts: Vec::new(),
                    else_body: Vec::new(),
                    finally_body: Vec::new(),
                }],
            ),
            (
                "try-except",
                vec![IrStmt::Try {
                    body: Vec::new(),
                    excepts: vec![crate::ir::TryExcept {
                        match_expr: None,
                        as_name: None,
                        body: pair(),
                    }],
                    else_body: Vec::new(),
                    finally_body: Vec::new(),
                }],
            ),
            (
                "try-else",
                vec![IrStmt::Try {
                    body: Vec::new(),
                    excepts: Vec::new(),
                    else_body: pair(),
                    finally_body: Vec::new(),
                }],
            ),
            (
                "try-finally",
                vec![IrStmt::Try {
                    body: Vec::new(),
                    excepts: Vec::new(),
                    else_body: Vec::new(),
                    finally_body: pair(),
                }],
            ),
            (
                "for-body",
                vec![IrStmt::For {
                    var: "i".to_string(),
                    iter: IrExpr::Array(Vec::new()),
                    body: pair(),
                }],
            ),
            (
                "forinit-init",
                vec![IrStmt::ForInit {
                    init: pair(),
                    cond: cond(),
                    step: Vec::new(),
                    body: Vec::new(),
                }],
            ),
            (
                "forinit-step",
                vec![IrStmt::ForInit {
                    init: Vec::new(),
                    cond: cond(),
                    step: pair(),
                    body: Vec::new(),
                }],
            ),
            (
                "forinit-body",
                vec![IrStmt::ForInit {
                    init: Vec::new(),
                    cond: cond(),
                    step: Vec::new(),
                    body: pair(),
                }],
            ),
            (
                "while-body",
                vec![IrStmt::While {
                    cond: cond(),
                    body: pair(),
                }],
            ),
            (
                "dowhile-body",
                vec![IrStmt::DoWhile {
                    body: pair(),
                    cond: cond(),
                    until: false,
                }],
            ),
            (
                "case-body",
                vec![IrStmt::Case {
                    discriminant: cond(),
                    clauses: vec![crate::ir::IrCaseClause {
                        patterns: vec!["*".to_string()],
                        body: pair(),
                    }],
                }],
            ),
            (
                "redirect-inner",
                vec![IrStmt::Redirect {
                    inner: pair(),
                    redirects: Vec::new(),
                }],
            ),
            (
                "function-body",
                vec![IrStmt::Function {
                    name: "f".to_string(),
                    params: Vec::new(),
                    body: pair(),
                    named_blocks: Vec::new(),
                }],
            ),
            (
                "function-named-block",
                vec![IrStmt::Function {
                    name: "f".to_string(),
                    params: Vec::new(),
                    body: Vec::new(),
                    named_blocks: vec![("begin".to_string(), pair())],
                }],
            ),
            ("subshell", vec![IrStmt::Subshell(pair())]),
            ("background", vec![IrStmt::Background(pair())]),
            ("block", vec![IrStmt::Block(pair())]),
            (
                "select-body",
                vec![IrStmt::Select {
                    clauses: vec![crate::ir::SelectClause {
                        comm: "default".to_string(),
                        target: None,
                        ch: None,
                        value: None,
                        body: pair(),
                    }],
                }],
            ),
            (
                "arrow-in-condition",
                vec![IrStmt::While {
                    cond: IrExpr::Arrow(pair()),
                    body: Vec::new(),
                }],
            ),
            (
                "lambda-in-condition",
                vec![IrStmt::While {
                    cond: IrExpr::Lambda {
                        params: Vec::new(),
                        body: pair(),
                    },
                    body: Vec::new(),
                }],
            ),
        ];
        for (label, mut p) in cases {
            assert!(transform(&mut p), "{label}: the nested pair must fold");
        }
    }

    /// `pin_mia_pair_agrees`: the merged program is the direct first-value
    /// program — the same declaration with the same value.
    #[test]
    fn the_merged_pair_agrees_with_the_direct_first_value() {
        let mut merged = vec![declare("x", IrExpr::Int(0)), assign("x", IrExpr::Int(6))];
        assert!(transform(&mut merged));
        let mut direct = vec![declare("x", IrExpr::Int(6))];
        assert!(!transform(&mut direct));
        assert_eq!(merged, direct, "the pair must fold to the direct declaration");
    }
}
