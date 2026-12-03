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
}

/// Extract the range form of a `ForInit`. `None` keeps the loop a `while`.
pub fn range_of(init: &[IrStmt], cond: &IrExpr, step: &[IrStmt]) -> Option<RangeLoop> {
    let (counter, start) = match init {
        [IrStmt::Assign {
            targets,
            expr,
            asm: None,
        }] if targets.len() == 1 && targets[0].indices.is_empty() => {
            let value = match expr {
                IrExpr::Int(n) => IrExpr::Int(*n),
                IrExpr::Str(s, _) => IrExpr::Int(s.trim().parse::<i64>().ok()?),
                _ => return None,
            };
            (targets[0].var.clone(), value)
        }
        _ => return None,
    };
    // the trailing update must be exactly `c = c + 1`
    let step_ok = match step {
        [IrStmt::Assign {
            targets,
            expr,
            asm: None,
        }] if targets.len() == 1 && targets[0].indices.is_empty() => {
            targets[0].var == counter
                && match expr {
                    IrExpr::Arith(a, _) => matches!(
                        a.as_ref(),
                        ArithAst::Bin { op, lhs, rhs }
                            if op == "+"
                                && matches!(lhs.as_ref(), ArithAst::Var(v) if v == &counter)
                                && matches!(rhs.as_ref(), ArithAst::Num(1))
                    ),
                    IrExpr::BinOp {
                        lhs,
                        op: BinOpKind::Add,
                        rhs,
                    } => {
                        matches!(lhs.as_ref(), IrExpr::Var(v, _) if v == &counter)
                            && matches!(rhs.as_ref(), IrExpr::Int(1))
                    }
                    _ => false,
                }
        }
        _ => return None,
    };
    if !step_ok {
        return None;
    }
    // the condition must read the counter, ascending
    let (stop, inclusive) = match cond {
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
            (rhs.as_ref().clone(), matches!(cond, IrExpr::BinOp { op: BinOpKind::Le, .. }))
        }
        _ => return None,
    };
    Some(RangeLoop {
        counter,
        start,
        stop,
        inclusive,
    })
}

/// The counters that appear ONLY inside their own `ForInit`.
///
/// A name whose every occurrence is inside one loop cannot be observed after
/// that loop, so turning the loop into a `range` cannot change a value the
/// rest of the program can see.
pub fn sole_loop_counters(stmts: &[IrStmt]) -> HashSet<String> {
    let whole = format!("{stmts:?}");
    let mut out = HashSet::new();
    collect(stmts, &whole, &mut out);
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

fn collect(stmts: &[IrStmt], whole: &str, out: &mut HashSet<String>) {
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
                        if occurrences(whole, n) == occurrences(&inside, n) {
                            out.insert(n.clone());
                        }
                    }
                }
                collect(init, whole, out);
                collect(step, whole, out);
                collect(body, whole, out);
            }
            IrStmt::If {
                then,
                elsifs,
                else_,
                ..
            } => {
                collect(then, whole, out);
                for (_, b) in elsifs {
                    collect(b, whole, out);
                }
                collect(else_, whole, out);
            }
            IrStmt::While { body, .. }
            | IrStmt::DoWhile { body, .. }
            | IrStmt::For { body, .. }
            | IrStmt::Block(body)
            | IrStmt::Subshell(body)
            | IrStmt::Background(body)
            | IrStmt::Redirect { inner: body, .. } => collect(body, whole, out),
            IrStmt::Pipeline { stages, .. } => {
                for stage in stages {
                    collect(stage, whole, out);
                }
            }
            IrStmt::Function { body, .. } => collect(body, whole, out),
            IrStmt::Case { clauses, .. } => {
                for c in clauses {
                    collect(&c.body, whole, out);
                }
            }
            IrStmt::Select { clauses } => {
                for c in clauses {
                    collect(&c.body, whole, out);
                }
            }
            IrStmt::Try {
                body,
                excepts,
                else_body,
                finally_body,
            } => {
                collect(body, whole, out);
                for e in excepts {
                    collect(&e.body, whole, out);
                }
                collect(else_body, whole, out);
                collect(finally_body, whole, out);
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
