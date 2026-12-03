//! loop-range — is a `ForInit` a native counted loop (`for i in range(…)`)?
//!
//! `transforms::counted_while_forinit` / `counted_arith_forinit` recover
//! `IrStmt::ForInit { init, cond, step, body }` from a counted `while`. That
//! node is still a while-shape: `init; while cond: body; step`. A renderer
//! that has a native counted loop (python's `range`, JS's `for (…;…;…)`)
//! needs two more facts, and both belong here rather than in the printer:
//!
//! 1. **the arithmetic is a `+1` induction** — `c = <int literal>` and a
//!    trailing `c = c + 1`, with a condition that reads `c` as
//!    `c < stop` / `c <= stop` ([`range_of`]);
//! 2. **the counter is not observed outside its own loop** — otherwise the
//!    while and the `for` leave different values (`while` stops at the first
//!    failing value, `range` leaves the last iterated one), which is a real
//!    semantic difference ([`sole_loop_counters`]).
//!
//! A body that `break`s, `continue`s, `return`s, exits or writes the counter
//! never reaches here: the recovery transforms decline those shapes
//! (`writes_or_escapes`), and for a frontend-built `ForInit` python's `for`
//! runs the step on `continue` exactly as C's `for` does.
//!
//! Both are conservative: anything unrecognised is `None`/absent, so the
//! consumer keeps the `while` rendering.
//!
//! The escape test is a **whole-identifier** occurrence count over the IR's
//! debug form. Two properties make that sound enough without a second
//! IR-wide visitor: (a) every way the IR can name a variable (a `Var` node, an
//! assignment target, a `Declare` name, `$i` inside raw text) puts the
//! identifier in the debug text, and (b) the matcher rejects an identifier
//! embedded in a longer one (`i` is not found in `ix`), so the only errors it
//! can make are *extra* hits - a string literal containing the name - and an
//! extra hit only declines a conversion. The rule is never applied in the
//! direction that would need the count to be exact.
//!
//! Sharing: c/rust/estree can consume both facts unchanged; the storage
//! decision (`range` vs `while`) stays backend-owned.

use crate::ir::{ArithAst, BinOpKind, IrExpr, IrStmt};
use std::collections::HashSet;

/// A `ForInit` that a native `for c in range(start, stop)` reproduces.
pub struct RangeLoop {
    pub counter: String,
    pub start: IrExpr,
    /// Exclusive upper bound as written in the source (`range` semantics
    /// after `inclusive` is applied by the renderer).
    pub stop: IrExpr,
    /// `c <= stop` in the source: the renderer must add one.
    pub inclusive: bool,
    /// The induction step, a positive literal (`i += 2` sorts candidates).
    pub step: i64,
}

/// The literal a start value must be: `0`, `"0"`, `$(…)`-free. The shell
/// frontends hand a C-style `for (( i = 2; … ))` its start as
/// `i = $(( i = 2 ))`, so an `Arith` node holding just the number (or an
/// assignment of one) reads the same.
fn literal(e: &IrExpr) -> Option<IrExpr> {
    match e {
        IrExpr::Int(n) => Some(IrExpr::Int(*n)),
        IrExpr::Str(s, _) => Some(IrExpr::Int(s.trim().parse::<i64>().ok()?)),
        IrExpr::Arith(a, _) => match a.as_ref() {
            ArithAst::Num(n) => Some(IrExpr::Int(*n)),
            ArithAst::Assign { op, rhs, .. } if op == "=" => match rhs.as_ref() {
                ArithAst::Num(n) => Some(IrExpr::Int(*n)),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    }
}

/// A comparison the shell wrote inside `(( … ))` reaches the IR wrapped in
/// its truth value (`i < n ? 1 : 0`, then `… != 0`), because `(( ))` yields a
/// status, not a boolean. The wrapper is exact — `(( i < n ))` succeeds iff
/// `i < n` — so a range reads through it.
fn unwrap_truth(e: &IrExpr) -> &IrExpr {
    match e {
        IrExpr::Ternary { cond, then, else_ } => {
            if int_text(then, 1) && int_text(else_, 0) {
                return unwrap_truth(cond);
            }
            e
        }
        IrExpr::BinOp {
            lhs,
            op: BinOpKind::Ne,
            rhs,
        } => {
            if int_text(rhs, 0) {
                return unwrap_truth(lhs);
            }
            e
        }
        _ => e,
    }
}

/// An integer-valued literal expression (`3`, `"3"`), as `(( … ))` writes it.
fn int_text(e: &IrExpr, want: i64) -> bool {
    match e {
        IrExpr::Int(n) => *n == want,
        IrExpr::Str(s, _) => s.trim() == want.to_string(),
        _ => false,
    }
}

/// Extract the range form of a `ForInit`. `None` keeps the loop a `while`.
pub fn range_of(init: &[IrStmt], cond: &IrExpr, step: &[IrStmt]) -> Option<RangeLoop> {
    // `i=0`, or the `local i=0` the recovery consumes into the header: the
    // loop's own `for` binding supplies the value either way.
    let (counter, start) = match init {
        [IrStmt::Assign {
            targets,
            expr,
            asm: None,
        }] if targets.len() == 1 && targets[0].indices.is_empty() => {
            (targets[0].var.clone(), literal(expr)?)
        }
        [IrStmt::Declare {
            vars,
            init: Some(e),
            ..
        }] if vars.len() == 1 => (vars[0].name.clone(), literal(e)?),
        _ => return None,
    };
    // the update must be `c = c + K` (K a positive literal)
    let stride = match step {
        [IrStmt::Assign {
            targets,
            expr,
            asm: None,
        }] if targets.len() == 1 && targets[0].indices.is_empty() => {
            if targets[0].var != counter {
                return None;
            }
            match expr {
                IrExpr::Arith(a, _) => match a.as_ref() {
                    // `i++` / `++i`: the frontends' own step spelling
                    ArithAst::IncDec { var, delta, .. } if var == &counter => {
                        if *delta != 1 {
                            return None;
                        }
                        1
                    }
                    ArithAst::Bin { op, lhs, rhs }
                        if op == "+"
                            && matches!(lhs.as_ref(), ArithAst::Var(v) if v == &counter) =>
                    {
                        match rhs.as_ref() {
                            ArithAst::Num(k) if *k > 0 => *k,
                            _ => return None,
                        }
                    }
                    _ => return None,
                },
                IrExpr::BinOp {
                    lhs,
                    op: BinOpKind::Add,
                    rhs,
                } => {
                    if !matches!(lhs.as_ref(), IrExpr::Var(v, _) if v == &counter) {
                        return None;
                    }
                    match rhs.as_ref() {
                        IrExpr::Int(k) if *k > 0 => *k,
                        _ => return None,
                    }
                }
                _ => return None,
            }
        }
        _ => return None,
    };
    // the condition must read the counter, ascending: `c < stop` / `c <= stop`,
    // either as a structured comparison or as the `let` text `(( c < stop ))`
    // that the shell frontend produces.
    let (stop, inclusive) = match unwrap_truth(cond) {
        IrExpr::BinOp {
            lhs,
            op: BinOpKind::Lt | BinOpKind::Le,
            rhs,
        } => {
            let reads_counter = matches!(
                lhs.as_ref(),
                IrExpr::Arith(a, _) if matches!(a.as_ref(), ArithAst::Var(v) if v == &counter)
            );
            if !reads_counter {
                return None;
            }
            (rhs.as_ref().clone(), matches!(unwrap_truth(cond), IrExpr::BinOp { op: BinOpKind::Le, .. }))
        }
        _ => {
            let text = crate::shir_passes::arith_text::let_cond_text(cond)?;
            let expanded = crate::shir_passes::arith_text::expand_arith_plen(text);
            let ast = crate::shir::parse_arith(&expanded)?;
            match ast {
                ArithAst::Bin { op, lhs, rhs }
                    if (op == "<" || op == "<=")
                        && matches!(lhs.as_ref(), ArithAst::Var(v) if v == &counter) =>
                {
                    (IrExpr::Arith(rhs, None), op == "<=")
                }
                _ => return None,
            }
        }
    };
    Some(RangeLoop {
        counter,
        start,
        stop,
        inclusive,
        step: stride,
    })
}

/// The counters that appear ONLY inside their own `ForInit`.
///
/// A name whose every occurrence is inside one loop cannot be observed after
/// that loop, so turning the loop into a `range` cannot change a value the
/// rest of the program can see.
pub fn sole_loop_counters(stmts: &[IrStmt]) -> HashSet<String> {
    let whole = format!("{stmts:?}");
    // A `declare`/`local` NAMES the variable without observing its value, and
    // a consumed one never reaches the output at all, so its textual hit is
    // not an observation.
    let mut decls: Vec<String> = Vec::new();
    declared_names(stmts, &mut decls);
    let mut out = HashSet::new();
    collect(stmts, &whole, &decls, &mut out);
    out
}

/// Occurrences of `name` in `text` as a whole identifier: `i` matches
/// `Var("i")`, `var: "i"` and `echo $i`, but not `ix` or `size`.
fn occurrences(text: &str, name: &str) -> usize {
    let (hay, needle) = (text.as_bytes(), name.as_bytes());
    let is_ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    if needle.is_empty() {
        return 0;
    }
    let mut n = 0;
    let mut at = 0;
    while at + needle.len() <= hay.len() {
        if &hay[at..at + needle.len()] == needle
            && (at == 0 || !is_ident(hay[at - 1]))
            && (at + needle.len() == hay.len() || !is_ident(hay[at + needle.len()]))
        {
            n += 1;
            at += needle.len();
        } else {
            at += 1;
        }
    }
    n
}

/// Every name introduced by a `declare`/`local` (at any depth).
fn declared_names(stmts: &[IrStmt], out: &mut Vec<String>) {
    for s in stmts {
        match s {
            IrStmt::Declare { vars, .. } => {
                out.extend(vars.iter().map(|v| v.name.clone()));
            }
            IrStmt::DeclareArray { var, .. } => out.push(var.clone()),
            IrStmt::If {
                then,
                elsifs,
                else_,
                ..
            } => {
                declared_names(then, out);
                for (_, b) in elsifs {
                    declared_names(b, out);
                }
                declared_names(else_, out);
            }
            IrStmt::ForInit {
                init, step, body, ..
            } => {
                declared_names(init, out);
                declared_names(step, out);
                declared_names(body, out);
            }
            IrStmt::While { body, .. }
            | IrStmt::DoWhile { body, .. }
            | IrStmt::For { body, .. }
            | IrStmt::Block(body)
            | IrStmt::Subshell(body)
            | IrStmt::Background(body)
            | IrStmt::Redirect { inner: body, .. } => declared_names(body, out),
            IrStmt::Pipeline { stages, .. } => {
                for stage in stages {
                    declared_names(stage, out);
                }
            }
            IrStmt::Function { body, .. } => declared_names(body, out),
            IrStmt::Case { clauses, .. } => {
                for c in clauses {
                    declared_names(&c.body, out);
                }
            }
            IrStmt::Select { clauses } => {
                for c in clauses {
                    declared_names(&c.body, out);
                }
            }
            IrStmt::Try {
                body,
                excepts,
                else_body,
                finally_body,
            } => {
                declared_names(body, out);
                for e in excepts {
                    declared_names(&e.body, out);
                }
                declared_names(else_body, out);
                declared_names(finally_body, out);
            }
            _ => {}
        }
    }
}

fn collect(stmts: &[IrStmt], whole: &str, decls: &[String], out: &mut HashSet<String>) {
    for s in stmts {
        match s {
            IrStmt::ForInit {
                init,
                cond,
                step,
                body,
            } => {
                if let Some(IrStmt::Assign { targets, .. }) = init.first() {
                    if targets.len() == 1 {
                        let n = &targets[0].var;
                        let inside = format!("{init:?}{cond:?}{step:?}{body:?}");
                        let declared = decls.iter().filter(|d| *d == n).count();
                        if occurrences(whole, n).saturating_sub(declared)
                            == occurrences(&inside, n)
                        {
                            out.insert(n.clone());
                        }
                    }
                }
                collect(init, whole, decls, out);
                collect(step, whole, decls, out);
                collect(body, whole, decls, out);
            }
            IrStmt::If {
                then,
                elsifs,
                else_,
                ..
            } => {
                collect(then, whole, decls, out);
                for (_, b) in elsifs {
                    collect(b, whole, decls, out);
                }
                collect(else_, whole, decls, out);
            }
            IrStmt::While { body, .. }
            | IrStmt::DoWhile { body, .. }
            | IrStmt::For { body, .. }
            | IrStmt::Block(body)
            | IrStmt::Subshell(body)
            | IrStmt::Background(body)
            | IrStmt::Redirect { inner: body, .. } => collect(body, whole, decls, out),
            IrStmt::Pipeline { stages, .. } => {
                for stage in stages {
                    collect(stage, whole, decls, out);
                }
            }
            IrStmt::Function { body, .. } => collect(body, whole, decls, out),
            IrStmt::Case { clauses, .. } => {
                for c in clauses {
                    collect(&c.body, whole, decls, out);
                }
            }
            IrStmt::Select { clauses } => {
                for c in clauses {
                    collect(&c.body, whole, decls, out);
                }
            }
            IrStmt::Try {
                body,
                excepts,
                else_body,
                finally_body,
            } => {
                collect(body, whole, decls, out);
                for e in excepts {
                    collect(&e.body, whole, decls, out);
                }
                collect(else_body, whole, decls, out);
                collect(finally_body, whole, decls, out);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{AssignTarget, StrStyle};

    fn assign(name: &str, e: IrExpr) -> IrStmt {
        IrStmt::Assign {
            targets: vec![AssignTarget {
                var: name.to_string(),
                sigil: None,
                indices: vec![],
            }],
            expr: e,
            asm: None,
        }
    }

    fn inc(name: &str) -> IrStmt {
        assign(
            name,
            IrExpr::Arith(
                Box::new(ArithAst::Bin {
                    op: "+".to_string(),
                    lhs: Box::new(ArithAst::Var(name.to_string())),
                    rhs: Box::new(ArithAst::Num(1)),
                }),
                None,
            ),
        )
    }

    fn cond(name: &str, op: &str, n: i64) -> IrExpr {
        let kind = if op == "<" { "Lt" } else { "Le" };
        // the shell frontend's BinOp spelling (`i < 3`)
        IrExpr::BinOp {
            lhs: Box::new(IrExpr::Arith(
                Box::new(ArithAst::Var(name.to_string())),
                None,
            )),
            op: if kind == "Lt" { BinOpKind::Lt } else { BinOpKind::Le },
            rhs: Box::new(IrExpr::Int(n)),
        }
    }

    #[test]
    fn ascending_loop_is_a_range() {
        let r = range_of(&[assign("i", IrExpr::Int(0))], &cond("i", "<", 3), &[inc("i")])
            .expect("range");
        assert_eq!(r.counter, "i");
        assert!(!r.inclusive);
    }

    #[test]
    fn inclusive_loop_marks_the_bound() {
        let r = range_of(&[assign("i", IrExpr::Int(1))], &cond("i", "<=", 5), &[inc("i")])
            .expect("range");
        assert!(r.inclusive);
        assert!(matches!(r.start, IrExpr::Int(1)));
    }

    // `(( i < n ))` reaches the IR as `(i < n ? 1 : 0) != 0`, because the
    // shell's arithmetic test yields a status, not a boolean.
    #[test]
    fn the_truth_value_wrapper_is_read_through() {
        let wrapped = IrExpr::BinOp {
            lhs: Box::new(IrExpr::Ternary {
                cond: Box::new(cond("i", "<", 3)),
                then: Box::new(IrExpr::Int(1)),
                else_: Box::new(IrExpr::Int(0)),
            }),
            op: BinOpKind::Ne,
            rhs: Box::new(IrExpr::Int(0)),
        };
        let r = range_of(&[assign("i", IrExpr::Int(0))], &wrapped, &[inc("i")]).expect("range");
        assert_eq!(r.counter, "i");
        assert!(!r.inclusive);
    }

    #[test]
    fn descending_and_string_init_are_refused() {
        let down = IrExpr::BinOp {
            lhs: Box::new(IrExpr::Arith(Box::new(ArithAst::Var("i".into())), None)),
            op: BinOpKind::Gt,
            rhs: Box::new(IrExpr::Int(0)),
        };
        assert!(range_of(&[assign("i", IrExpr::Int(0))], &down, &[inc("i")]).is_none());
        assert!(range_of(
            &[assign("i", IrExpr::Str("x".into(), StrStyle::DoubleQuoted))],
            &cond("i", "<", 3),
            &[inc("i")]
        )
        .is_none());
    }

    #[test]
    fn a_counter_used_only_inside_its_loop_is_a_candidate() {
        let counting = IrStmt::ForInit {
            init: vec![assign("i", IrExpr::Int(0))],
            cond: cond("i", "<", 3),
            step: vec![inc("i")],
            body: vec![IrStmt::Expr(IrExpr::Call {
                func: "builtin".into(),
                args: vec![IrExpr::Str("echo".into(), StrStyle::DoubleQuoted)],
            })],
        };
        let p = vec![counting.clone(), IrStmt::Expr(IrExpr::Int(0))];
        assert!(sole_loop_counters(&p).contains("i"));
        // a read after the loop disqualifies it
        let p2 = vec![counting.clone(), IrStmt::Expr(IrExpr::Var("i".into(), None))];
        assert!(!sole_loop_counters(&p2).contains("i"));
        // ... in raw text too, which names the variable without a `Var` node
        let p3 = vec![
            counting.clone(),
            IrStmt::RawText("echo $i".into()),
        ];
        assert!(!sole_loop_counters(&p3).contains("i"));
        // a longer name that merely contains the counter does not
        let p4 = vec![counting, IrStmt::Expr(IrExpr::Var("ix".into(), None))];
        assert!(sole_loop_counters(&p4).contains("i"));
    }

    /// `(( i < N ))` — the shell frontend's `let` text guard — is a range
    /// condition too, and `${#arr[@]}` inside it arrives as its expansion.
    #[test]
    fn let_text_condition_is_a_range() {
        let cond = IrExpr::Call {
            func: "exec".to_string(),
            args: vec![
                IrExpr::Str("let".to_string(), StrStyle::DoubleQuoted),
                IrExpr::Array(vec![IrExpr::Str(
                    "i<${#args[@]}".to_string(),
                    StrStyle::DoubleQuoted,
                )]),
            ],
        };
        let r = range_of(&[assign("i", IrExpr::Int(0))], &cond, &[inc("i")]).expect("range");
        assert_eq!(r.counter, "i");
        assert!(!r.inclusive);
        assert_eq!(r.step, 1);
        assert!(
            matches!(&r.stop, IrExpr::Arith(a, _)
                if matches!(a.as_ref(), ArithAst::Var(v) if v == "__sh_len_args")),
            "the length expansion is the stop: {:?}",
            r.stop
        );
    }

    /// `local i=0` initialises the counter just as `i=0` does.
    #[test]
    fn declare_initialiser_is_a_range() {
        let init = IrStmt::Declare {
            vars: vec![crate::ir::Decl {
                name: "i".to_string(),
                sigil: None,
            }],
            init: Some(IrExpr::Int(1)),
            local: true,
        };
        let r = range_of(&[init], &cond("i", "<=", 5), &[inc("i")]).expect("range");
        assert!(r.inclusive);
        assert!(matches!(r.start, IrExpr::Int(1)));
    }

    /// `i += 2` keeps its stride (`sqrt` trials, 051).
    #[test]
    fn a_unit_stride_is_reported() {
        let step = assign(
            "i",
            IrExpr::Arith(
                Box::new(ArithAst::Bin {
                    op: "+".to_string(),
                    lhs: Box::new(ArithAst::Var("i".to_string())),
                    rhs: Box::new(ArithAst::Num(2)),
                }),
                None,
            ),
        );
        let r = range_of(&[assign("i", IrExpr::Int(3))], &cond("i", "<=", 9), &[step])
            .expect("range");
        assert_eq!(r.step, 2);
    }

    /// A zero or negative stride never reaches a `range` (it would not
    /// advance, or would descend where the condition ascends).
    #[test]
    fn a_non_ascending_stride_refuses() {
        for k in [0, -1] {
            let step = assign(
                "i",
                IrExpr::Arith(
                    Box::new(ArithAst::Bin {
                        op: "+".to_string(),
                        lhs: Box::new(ArithAst::Var("i".to_string())),
                        rhs: Box::new(ArithAst::Num(k)),
                    }),
                    None,
                ),
            );
            assert!(range_of(&[assign("i", IrExpr::Int(0))], &cond("i", "<", 3), &[step]).is_none());
        }
    }

    /// A `declare`/`local` names the counter without observing its value, so
    /// it does not disqualify the loop (the 063/092 function-local shape).
    #[test]
    fn a_declaration_is_not_an_observation() {
        let counting = IrStmt::ForInit {
            init: vec![assign("i", IrExpr::Int(0))],
            cond: cond("i", "<", 3),
            step: vec![inc("i")],
            body: vec![],
        };
        let declared = IrStmt::Declare {
            vars: vec![crate::ir::Decl {
                name: "i".to_string(),
                sigil: None,
            }],
            init: None,
            local: true,
        };
        assert!(sole_loop_counters(&[declared, counting.clone()]).contains("i"));
        // a real read after the loop still disqualifies it
        let read = IrStmt::Expr(IrExpr::Var("i".into(), None));
        assert!(!sole_loop_counters(&[counting, read]).contains("i"));
    }

    #[test]
    fn the_identifier_matcher_sees_every_spelling_and_no_substring() {
        assert_eq!(occurrences("Var(\"i\")", "i"), 1);
        assert_eq!(occurrences("Assign { var: \"i\" }", "i"), 1);
        assert_eq!(occurrences("RawText(\"echo $i\")", "i"), 1);
        assert_eq!(occurrences("Declare { name: \"i\" }", "i"), 1);
        assert_eq!(occurrences("Var(\"ix\")", "i"), 0);
        assert_eq!(occurrences("size", "i"), 0);
        assert_eq!(occurrences("i18n", "i"), 0);
        assert_eq!(occurrences("", "i"), 0);
        assert_eq!(occurrences("i i", "i"), 2);
    }
}
