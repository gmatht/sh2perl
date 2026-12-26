//! status_site — which statement does a `$?` read observe?
//!
//! The python renderer carries the shell's `$?` in one module-level register:
//! every command stores its status there and every `$?` read loads it. That
//! is one line of bookkeeping per command, and most of it is avoidable — a
//! read that is *bound* to the statement before it is reading the value the
//! emitter has just computed, so the producer's status expression can be
//! inlined at the read (`sys.exit(__sh_run([…]))`, `print(f"…{(expr)}")`)
//! instead of being stored and loaded again.
//!
//! What keeps the register is a **branch or a loop**, exactly as in bash: if
//! anything runs between the producer and the reader, the read no longer
//! sees "the expression that just ran" — it sees whatever the register held,
//! and the producer may not have run at all. Such a read is reported with
//! `direct: false` (it still has a producer, but the register must carry it).
//!
//! This module answers only the *binding* question, over the IR. Whether the
//! producer's status really is a single reusable expression is the
//! renderer's own fact (a compound statement or a capture emits several
//! statements or a helper call), so a consumer defers the store only when its
//! own emission produced one.

use super::status_reads;
use crate::ir::{InterpPart, IrExpr, IrProgram, IrStmt};

/// A `$?` read and the statement whose status it observes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Site {
    /// Index (in the statement list it was found in) of the producing
    /// statement.
    pub producer: usize,
    /// The read is the NEXT statement of the same list, exactly once, and the
    /// reader is a statement that evaluates its value once and unconditionally
    /// — so the producer's status expression can be evaluated at the read
    /// instead of stored. `false` means something (a branch, a loop, another
    /// statement) separates them: the register carries the value.
    pub direct: bool,
}

/// The bindings of one program: per top-level statement, and the exit code.
#[derive(Debug, Default, Clone)]
pub struct ProgramSites {
    /// `stmts[i]` reads `$?`, and this is the statement that produced it.
    pub stmts: Vec<Option<Site>>,
    /// The process exit code observes this statement's status (bash: a
    /// program exits with its last command's status).
    pub exit: Option<Site>,
}

/// Bind every `$?` read of the program's top-level statement list.
///
/// Reads inside a function body or a nested block are *not* bound here: their
/// producer may be the caller's status, and the renderer keeps the register
/// for those (the sound direction). The consumer uses `direct` sites only.
pub fn bindings(prog: &IrProgram) -> ProgramSites {
    let stmts = &prog.stmts;
    let mut out = ProgramSites {
        stmts: vec![None; stmts.len()],
        exit: None,
    };
    let mut last_store: Option<usize> = None;
    for (i, s) in stmts.iter().enumerate() {
        if let Some(n) = simple_read_count(s) {
            if n > 0 {
                if let Some(p) = last_store {
                    // The nearest earlier store is the producer: `bash` `$?`
                    // is whatever the last command wrote, and every statement
                    // between them left it alone (the nearest store wins by
                    // construction).
                    out.stmts[i] = Some(Site {
                        producer: p,
                        // an f-string replacement field is not a place for a
                        // command call: `print(f"exit: {str(__sh_run(…))}")`
                        // is unreadable and (before python 3.12) unquotable,
                        // so a read rendered through an interpolation keeps
                        // the register
                        direct: n == 1 && p + 1 == i && !reads_in_interpolation(s),
                    });
                }
                // No earlier store: the read observes the program's initial
                // status (0), which the renderer folds or initialises. No
                // producer to bind.
            }
        }
        if status_reads::stmt_definitely_stores_status(s) {
            last_store = Some(i);
        }
    }
    // The exit code is the last statement's status (bash semantics). Only a
    // statement that evaluates its own value once can supply it directly; a
    // compound statement's status is its inner last command, which the
    // renderer does not expose as one expression.
    if let Some(last) = stmts.len().checked_sub(1) {
        if status_reads::stmt_definitely_stores_status(&stmts[last])
            && simple_read_count(&stmts[last]).is_some()
            && !reads_in_interpolation(&stmts[last])
        {
            out.exit = Some(Site {
                producer: last,
                direct: true,
            });
        }
    }
    out
}

/// Is this statement's value rendered through an interpolation (a python
/// f-string)? A multi-statement command call does not belong in a replacement
/// field, so a read there keeps the register. Over-approximates (any
/// interpolation in the statement declines), which is the safe direction.
fn reads_in_interpolation(s: &IrStmt) -> bool {
    format!("{s:?}").contains("Interpolate")
}

/// How many `$?` reads does this statement make — or `None` when its value is
/// not evaluated once and unconditionally (a branch, a loop, a nested body,
/// or a read this module cannot count), in which case no single producer
/// expression may replace the register.
fn simple_read_count(s: &IrStmt) -> Option<usize> {
    match s {
        IrStmt::Output { value, .. } => expr_read_count(value),
        IrStmt::WriteFile { path, content, .. } => {
            Some(expr_read_count(path)? + expr_read_count(content)?)
        }
        IrStmt::Assign { targets, expr, .. } => {
            let mut n = expr_read_count(expr)?;
            for t in targets {
                for idx in &t.indices {
                    n += expr_read_count(idx)?;
                }
            }
            Some(n)
        }
        IrStmt::Declare { init, .. } => init.as_ref().map(expr_read_count).unwrap_or(Some(0)),
        IrStmt::DeclareArray { elements, .. } => {
            let mut n = 0;
            for e in elements {
                n += expr_read_count(e)?;
            }
            Some(n)
        }
        IrStmt::Expr(e) => expr_read_count(e),
        // Everything else (`if`, loops, `case`, `try`, a subshell, a
        // pipeline, `exit`, a definition…) either branches or is not a
        // single value: the register keeps it.
        _ => None,
    }
}

/// Count `$?` reads in an expression. `None` = not countable here (a `$( … )`
/// body is a statement list of its own, and it may branch).
fn expr_read_count(e: &IrExpr) -> Option<usize> {
    Some(match e {
        IrExpr::Var(n, _) => usize::from(n == "?"),
        IrExpr::Str(s, _) | IrExpr::RawExpr(s) => s.matches("$?").count(),
        IrExpr::Index { key, .. } => expr_read_count(key)?,
        IrExpr::BinOp { lhs, rhs, .. } => expr_read_count(lhs)? + expr_read_count(rhs)?,
        IrExpr::Call { func, args } => {
            let mut n = usize::from(matches!(
                func.as_str(),
                "lastStatus" | "lastexit" | "lastExit" | "status" | "exitCode"
            ));
            // the `block` seam's helper is `return __sh_rc == 0`
            n += usize::from(func == "block");
            n += usize::from(
                func == "getVar"
                    && matches!(args.first(), Some(IrExpr::Str(s, _)) if s == "?"),
            );
            for a in args {
                n += expr_read_count(a)?;
            }
            n
        }
        IrExpr::MethodCall { obj, args, .. } => {
            let mut n = expr_read_count(obj)?;
            for a in args {
                n += expr_read_count(a)?;
            }
            n
        }
        IrExpr::Ternary { cond, then, else_ } => {
            expr_read_count(cond)? + expr_read_count(then)? + expr_read_count(else_)?
        }
        IrExpr::DefinedOr { expr, default } => {
            expr_read_count(expr)? + expr_read_count(default)?
        }
        IrExpr::Interpolate(parts) => {
            let mut n = 0;
            for p in parts {
                n += match p {
                    InterpPart::Lit(t) => t.matches("$?").count(),
                    InterpPart::Expr(x) => expr_read_count(x)?,
                };
            }
            n
        }
        // a `$( … )` body is its own statement list (and may branch): the
        // read inside it cannot be served by one outer expression
        IrExpr::Capture { .. } | IrExpr::Arrow(_) => return None,
        IrExpr::Array(items) => {
            let mut n = 0;
            for i in items {
                n += expr_read_count(i)?;
            }
            n
        }
        _ => 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{IrProgram, StrStyle};

    fn var(n: &str) -> IrExpr {
        IrExpr::Var(n.to_string(), None)
    }

    /// `echo $?`
    fn echo_status() -> IrStmt {
        IrStmt::Output {
            value: IrExpr::Interpolate(vec![InterpPart::Expr(Box::new(var("?")))]),
            newline: true,
            target: None,
        }
    }

    /// `[ $? -eq 0 ]` — a statement-position test on the status
    fn test_status() -> IrStmt {
        IrStmt::Expr(IrExpr::Call {
            func: "test".to_string(),
            args: vec![IrExpr::Str("$? -eq 0".to_string(), StrStyle::DoubleQuoted)],
        })
    }

    fn program(stmts: Vec<IrStmt>) -> IrProgram {
        IrProgram {
            imports: Vec::new(),
            requires: Vec::new(),
            stmts,
            subs: Vec::new(),
            var_types: Vec::new(),
            stmt_lines: Vec::new(),
            var_lengths: Vec::new(),
            var_const: Vec::new(),
            var_lifetimes: Vec::new(),
            var_nospace: Vec::new(),
            var_storage: Vec::new(),
            var_bash_env: Vec::new(),
            var_int_widths: vec![],
        }
    }

    #[test]
    fn a_test_on_status_stores_it() {
        // `[ $? -eq 0 ]` — a statement-position test
        let t = IrStmt::Expr(IrExpr::Call {
            func: "test".to_string(),
            args: vec![IrExpr::Str("$? -eq 0".to_string(), StrStyle::DoubleQuoted)],
        });
        assert_eq!(simple_read_count(&t), Some(1));
    }

    #[test]
    fn an_adjacent_single_read_is_direct() {
        let cmd = IrStmt::Expr(IrExpr::Call {
            func: "run".to_string(),
            args: vec![IrExpr::Str("true".to_string(), StrStyle::DoubleQuoted)],
        });
        let p = program(vec![cmd, test_status()]);
        let b = bindings(&p);
        assert_eq!(
            b.stmts[1],
            Some(Site {
                producer: 0,
                direct: true
            })
        );
    }

    #[test]
    fn a_branch_reader_is_bound_but_not_direct() {
        let cmd = IrStmt::Expr(IrExpr::Call {
            func: "run".to_string(),
            args: vec![IrExpr::Str("false".to_string(), StrStyle::DoubleQuoted)],
        });
        let iff = IrStmt::If {
            cond: var("?"),
            then: vec![echo_status()],
            elsifs: Vec::new(),
            else_: Vec::new(),
        };
        let p = program(vec![cmd, iff]);
        let b = bindings(&p);
        // an `if` is not evaluated once and unconditionally: the register
        // keeps the status (bash's `if` reads the condition's status).
        assert_eq!(b.stmts[1], None);
    }

    #[test]
    fn a_statement_between_producer_and_reader_keeps_the_register() {
        let cmd = IrStmt::Expr(IrExpr::Call {
            func: "run".to_string(),
            args: vec![IrExpr::Str("false".to_string(), StrStyle::DoubleQuoted)],
        });
        // a pure-print statement: it does not store a status, so the read
        // still observes the command before it
        let between = IrStmt::Expr(IrExpr::Call {
            func: "grepMatches".to_string(),
            args: vec![IrExpr::Str("x".to_string(), StrStyle::DoubleQuoted)],
        });
        let p = program(vec![cmd, between, echo_status()]);
        let b = bindings(&p);
        assert_eq!(
            b.stmts[2],
            Some(Site {
                producer: 0,
                direct: false
            })
        );
    }

    #[test]
    fn a_read_inside_an_interpolation_is_not_direct() {
        // `echo "exit: $?"` renders as an f-string replacement field, where a
        // command call does not belong
        let cmd = IrStmt::Expr(IrExpr::Call {
            func: "run".to_string(),
            args: vec![IrExpr::Str("false".to_string(), StrStyle::DoubleQuoted)],
        });
        let echo = IrStmt::Output {
            value: IrExpr::Interpolate(vec![
                InterpPart::Lit("exit: ".to_string()),
                InterpPart::Expr(Box::new(var("?"))),
            ]),
            newline: true,
            target: None,
        };
        let p = program(vec![cmd, echo]);
        assert_eq!(
            bindings(&p).stmts[1],
            Some(Site {
                producer: 0,
                direct: false
            })
        );
    }

    #[test]
    fn two_reads_in_one_statement_are_not_direct() {
        let cmd = IrStmt::Expr(IrExpr::Call {
            func: "run".to_string(),
            args: vec![IrExpr::Str("false".to_string(), StrStyle::DoubleQuoted)],
        });
        let both = IrStmt::Output {
            value: IrExpr::Interpolate(vec![
                InterpPart::Expr(Box::new(var("?"))),
                InterpPart::Lit(" ".to_string()),
                InterpPart::Expr(Box::new(var("?"))),
            ]),
            newline: true,
            target: None,
        };
        let p = program(vec![cmd, both]);
        let b = bindings(&p);
        assert_eq!(
            b.stmts[1],
            Some(Site {
                producer: 0,
                direct: false
            })
        );
    }

    #[test]
    fn a_read_with_no_earlier_store_has_no_producer() {
        let p = program(vec![echo_status()]);
        let b = bindings(&p);
        assert_eq!(b.stmts[0], None);
    }

    #[test]
    fn the_exit_code_binds_the_last_statement() {
        let cmd = IrStmt::Expr(IrExpr::Call {
            func: "run".to_string(),
            args: vec![IrExpr::Str("grep -q p f".to_string(), StrStyle::DoubleQuoted)],
        });
        let p = program(vec![cmd]);
        let b = bindings(&p);
        assert_eq!(
            b.exit,
            Some(Site {
                producer: 0,
                direct: true
            })
        );
    }

    #[test]
    fn a_compound_tail_does_not_bind_the_exit() {
        let iff = IrStmt::If {
            cond: var("x"),
            then: vec![echo_status()],
            elsifs: Vec::new(),
            else_: Vec::new(),
        };
        let p = program(vec![iff]);
        assert_eq!(bindings(&p).exit, None);
    }

    #[test]
    fn a_capture_body_is_not_counted() {
        // `echo $(true; $?)` — the subshell may branch, so it is not a
        // single reusable expression.
        let st = IrStmt::Output {
            value: IrExpr::Capture {
                expr: Box::new(IrExpr::Arrow(vec![echo_status()])),
                native: false,
            },
            newline: true,
            target: None,
        };
        assert_eq!(simple_read_count(&st), None);
    }
}
