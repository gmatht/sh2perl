//! `$(( … $(cmd) … ))` — the command substitution inside an arithmetic
//! STRING becomes an IR `Capture` argument of the `arith` call.
//!
//! The arithmetic expression itself survives as a `Call { func: "arith",
//! args: [Str] }` because `ArithAst` has no command-substitution node. The
//! embedded `$( … )` was therefore invisible to every shared verdict: the
//! python renderer's `arith_bind` scanned the text and emitted one
//! `__sh_bash("wc -l < f")` per substitution, exactly the reentry class the
//! `run_spec` verdict exists to retire.
//!
//! This pass is the one place the inner text is PARSED. It uses the crate's
//! own shell parser (`Parser`) plus `shir::ast_to_ir`, so the result is the
//! same IR a normal `$( … )` word produces, and it refuses to lift unless
//! the shared `run_spec` verdict can execute that IR without shell text
//! (`Some(spec)` with no stdout file and no empty word — the same gate
//! `static_capture` applies). A refusal leaves the call untouched, so the
//! existing shell-text path keeps working.
//!
//! Result shape: `arith(Str("__sh_acap0 + 1"), Capture(Arrow[ … ]))` — the
//! renderer binds argument `i` as `__sh_acap{i}` (text, as bash splices it)
//! before evaluating the rewritten expression. Only the python backend runs
//! this rewrite; it happens in `shir_to_python` after the shared transforms,
//! so no other backend ever sees the extra arguments.

use crate::ir::{IrExpr, IrProgram, IrStmt};

/// Rewrite every `arith` call whose text hides a capturable `$( … )`.
/// Returns the number of substitutions turned into Capture arguments.
pub fn transform_program(prog: &mut IrProgram) -> usize {
    let mut n = 0;
    for s in prog.stmts.iter_mut() {
        n += rewrite_stmt(s);
    }
    for sub in prog.subs.iter_mut() {
        for s in sub.body.iter_mut() {
            n += rewrite_stmt(s);
        }
    }
    n
}

/// The placeholder for the i-th lifted substitution. Starts with `__sh_a`
/// so the renderer's arithmetic operand reader (`__sh_arith_operand` — empty
/// text is a syntax error, not 0) owns it, and carries a `c` so it can never
/// collide with the `__sh_a<digits>` names `arith_bind` still generates.
pub fn placeholder(i: usize) -> String {
    format!("__sh_acap{i}")
}

/// Split one arithmetic text into (rewritten text, capture expressions), or
/// `None` when any substitution is not a single capture-able command.
fn lift_text(text: &str) -> Option<(String, Vec<IrExpr>)> {
    // Placeholder hygiene: the renderer binds `__sh_acap{i}` to capture `i`,
    // so a variable of that name in the USER's arithmetic text would be
    // silently overwritten (bash reads the variable, the lowered form reads
    // the capture). Refuse the lift when the text mentions that prefix — a
    // superset of the names this call could generate, because
    // `__sh_acap99` is also `placeholder(99)` for a call with 100 captures.
    // A refusal leaves the shell-text path in place, which is correct.
    if text.contains("__sh_acap") {
        return None;
    }
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut caps: Vec<IrExpr> = Vec::new();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '$' && i + 1 < chars.len() && chars[i + 1] == '(' {
            // `$(( … ))` is nested arithmetic, not a command substitution:
            // leave it to `arith_bind`, which splices it as a parenthesized
            // subexpression.
            if i + 2 < chars.len() && chars[i + 2] == '(' {
                out.push('$');
                i += 1;
                continue;
            }
            let mut depth = 0i32;
            let mut close = None;
            let mut j = i + 1;
            while j < chars.len() {
                match chars[j] {
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            close = Some(j);
                            break;
                        }
                    }
                    _ => {}
                }
                j += 1;
            }
            let close = close?;
            let inner: String = chars[i + 2..close].iter().collect();
            let cap = capture_of(&inner)?;
            out.push_str(&placeholder(caps.len()));
            caps.push(cap);
            i = close + 1;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    // The renderer parses this text natively only when `parse_arith` accepts
    // it; every other arith spelling falls to a mathfunc/stub path that
    // cannot see the bound operand, so a placeholder there would read as an
    // unset name. Refusing keeps the shell text (correct, just not lifted).
    if caps.is_empty() || crate::shir::parse_arith(out.trim()).is_none() {
        return None;
    }
    Some((out, caps))
}

/// One command substitution body as an `IrExpr::Capture`, or `None` when the
/// body is not statically capturable (a compound body, a stdout redirect, a
/// non-literal argv word, an fd-2 dup — `run_spec`'s own refusals).
fn capture_of(inner: &str) -> Option<IrExpr> {
    let src = format!("{inner}\n");
    let cmds = crate::Parser::new(&src).parse().ok()?;
    let prog = crate::shir::ast_to_ir(&cmds);
    // The renderer reaches `static_capture` for this Arrow body, so lifting a
    // shape it would not render natively only moves the shell text.
    let spec = crate::shir_passes::run_spec::run_spec(&prog.stmts)?;
    if !spec.is_capture() {
        return None;
    }
    Some(IrExpr::Capture {
        expr: Box::new(IrExpr::Arrow(prog.stmts)),
        native: false,
    })
}

fn lift_args(args: &[IrExpr]) -> Option<Vec<IrExpr>> {
    let [IrExpr::Str(text, style)] = args else {
        return None;
    };
    let (rewritten, caps) = lift_text(text)?;
    let mut out = Vec::with_capacity(caps.len() + 1);
    out.push(IrExpr::Str(rewritten, style.clone()));
    out.extend(caps);
    Some(out)
}

fn rewrite_expr(e: &mut IrExpr) -> usize {
    match e {
        IrExpr::Call { func, args } => {
            if func == "arith" {
                if let Some(new) = lift_args(args) {
                    let n = new.len() - 1;
                    *args = new;
                    return n;
                }
            }
            args.iter_mut().map(rewrite_expr).sum()
        }
        IrExpr::Index { key, .. } => rewrite_expr(key),
        IrExpr::BinOp { lhs, rhs, .. } => rewrite_expr(lhs) + rewrite_expr(rhs),
        IrExpr::MethodCall { obj, args, .. } => {
            rewrite_expr(obj) + args.iter_mut().map(rewrite_expr).sum::<usize>()
        }
        IrExpr::Ternary { cond, then, else_ } => {
            rewrite_expr(cond) + rewrite_expr(then) + rewrite_expr(else_)
        }
        IrExpr::DefinedOr { expr, default } => rewrite_expr(expr) + rewrite_expr(default),
        IrExpr::Interpolate(parts) => parts
            .iter_mut()
            .map(|p| match p {
                crate::ir::InterpPart::Expr(x) => rewrite_expr(x),
                _ => 0,
            })
            .sum(),
        IrExpr::Capture { expr, .. } | IrExpr::Splice(expr) => rewrite_expr(expr),
        IrExpr::Arrow(v) => v.iter_mut().map(rewrite_stmt).sum(),
        IrExpr::Lambda { body, .. } => body.iter_mut().map(rewrite_stmt).sum(),
        IrExpr::Array(elems) => elems.iter_mut().map(rewrite_expr).sum(),
        IrExpr::ArrayComp {
            iter, elem, cond, ..
        } => {
            let mut n = rewrite_expr(iter) + rewrite_expr(elem);
            if let Some(c) = cond.as_mut() {
                n += rewrite_expr(c);
            }
            n
        }
        IrExpr::Object(pairs) => pairs.iter_mut().map(|(_, x)| rewrite_expr(x)).sum(),
        IrExpr::Ext(x) => x.children_mut().into_iter().map(rewrite_expr).sum(),
        _ => 0,
    }
}

fn rewrite_stmts(stmts: &mut [IrStmt]) -> usize {
    stmts.iter_mut().map(rewrite_stmt).sum()
}

fn rewrite_stmt(st: &mut IrStmt) -> usize {
    match st {
        IrStmt::Expr(e) => rewrite_expr(e),
        IrStmt::Assign { expr, .. } => rewrite_expr(expr),
        IrStmt::Declare { init, .. } => init.as_mut().map(rewrite_expr).unwrap_or(0),
        IrStmt::DeclareArray { elements, .. } => elements.iter_mut().map(rewrite_expr).sum(),
        IrStmt::If {
            cond,
            then,
            elsifs,
            else_,
        } => {
            let mut n = rewrite_expr(cond) + rewrite_stmts(then) + rewrite_stmts(else_);
            for (c, b) in elsifs.iter_mut() {
                n += rewrite_expr(c) + rewrite_stmts(b);
            }
            n
        }
        IrStmt::Try {
            body,
            excepts,
            else_body,
            finally_body,
        } => {
            let mut n = rewrite_stmts(body) + rewrite_stmts(else_body) + rewrite_stmts(finally_body);
            for ex in excepts.iter_mut() {
                if let Some(m) = ex.match_expr.as_mut() {
                    n += rewrite_expr(m);
                }
                n += rewrite_stmts(&mut ex.body);
            }
            n
        }
        IrStmt::For { iter, body, .. } => rewrite_expr(iter) + rewrite_stmts(body),
        IrStmt::ForInit {
            init,
            cond,
            step,
            body,
        } => {
            rewrite_stmts(init) + rewrite_expr(cond) + rewrite_stmts(step) + rewrite_stmts(body)
        }
        IrStmt::While { cond, body } | IrStmt::DoWhile { cond, body, .. } => {
            rewrite_expr(cond) + rewrite_stmts(body)
        }
        IrStmt::Die { expr, .. } | IrStmt::Warn { expr, .. } | IrStmt::SetChildError(expr) => {
            rewrite_expr(expr)
        }
        IrStmt::Exec {
            cmd,
            args,
            redirects,
            env,
            ..
        } => {
            let mut n = rewrite_expr(cmd)
                + args.iter_mut().map(rewrite_expr).sum::<usize>()
                + redirects.iter_mut().map(rewrite_expr).sum::<usize>();
            for (_, e) in env.iter_mut() {
                n += rewrite_expr(e);
            }
            n
        }
        IrStmt::Pipeline { stages, .. } => stages.iter_mut().map(|s| rewrite_stmts(s)).sum(),
        IrStmt::Return(Some(e)) | IrStmt::Exit(Some(e)) => rewrite_expr(e),
        IrStmt::Case {
            discriminant,
            clauses,
        } => {
            let mut n = rewrite_expr(discriminant);
            for cl in clauses.iter_mut() {
                n += rewrite_stmts(&mut cl.body);
            }
            n
        }
        IrStmt::Redirect { inner, redirects } => {
            let mut n = rewrite_stmts(inner);
            for r in redirects.iter_mut() {
                n += rewrite_expr(&mut r.target);
            }
            n
        }
        IrStmt::Function {
            body, named_blocks, ..
        } => {
            let mut n = rewrite_stmts(body);
            for (_, blk) in named_blocks.iter_mut() {
                n += rewrite_stmts(blk);
            }
            n
        }
        IrStmt::Subshell(v) | IrStmt::Background(v) | IrStmt::Block(v) => rewrite_stmts(v),
        IrStmt::Select { clauses } => {
            let mut n = 0;
            for cl in clauses.iter_mut() {
                for e in cl.ch.iter_mut().chain(cl.value.iter_mut()) {
                    n += rewrite_expr(e);
                }
                n += rewrite_stmts(&mut cl.body);
            }
            n
        }
        IrStmt::Asm {
            outputs, inputs, ..
        } => outputs
            .iter_mut()
            .chain(inputs.iter_mut())
            .map(|(_, e)| rewrite_expr(e))
            .sum(),
        IrStmt::Shaderize { body, .. } => rewrite_stmts(body),
        IrStmt::Ext(x) => x.children_mut().into_iter().map(rewrite_stmt).sum(),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::StrStyle;

    fn program(src: &str) -> IrProgram {
        let cmds = crate::Parser::new(src).parse().expect("parse");
        crate::shir::ast_to_ir(&cmds)
    }

    fn arith_call(prog: &IrProgram) -> &IrExpr {
        match &prog.stmts[0] {
            IrStmt::Expr(e) => e,
            other => panic!("unexpected first stmt: {other:?}"),
        }
    }

    #[test]
    fn a_arithmetic_wc_capture_becomes_a_capture_argument() {
        let mut p = program("n=$(( $(wc -l < /etc/passwd) + 1 ))\n");
        // `n=…` arrives as an Assign; find the arith call wherever it is.
        let n = transform_program(&mut p);
        assert_eq!(n, 1, "one substitution lifted");
        let text = format!("{:?}", p.stmts);
        assert!(text.contains("__sh_acap0"), "placeholder in the text: {text}");
        assert!(
            text.contains("Capture"),
            "the substitution is a Capture node: {text}"
        );
        // Nothing is left to re-enter a shell for.
        assert!(!text.contains("wc -l"));
    }

    #[test]
    fn a_compound_substitution_is_not_lifted() {
        let mut p = program("n=$(( $(echo a; echo b) + 1 ))\n");
        let before = format!("{:?}", p.stmts);
        assert_eq!(transform_program(&mut p), 0);
        assert_eq!(format!("{:?}", p.stmts), before);
    }

    #[test]
    fn a_stdout_redirect_is_not_lifted() {
        let mut p = program("n=$(( $(wc -l < /etc/passwd > /tmp/x) + 1 ))\n");
        let before = format!("{:?}", p.stmts);
        assert_eq!(transform_program(&mut p), 0);
        assert_eq!(format!("{:?}", p.stmts), before);
    }

    #[test]
    fn an_array_element_operand_still_parses_natively() {
        // the 063_20 / 063_hard_to_parse shape: the lift is only kept when the
        // rewritten text is one the renderer parses itself.
        let mut p = program("result[i]=$(( result[i] + $(wc -l < \"/etc/passwd\") ))\n");
        assert_eq!(transform_program(&mut p), 1);
    }

    #[test]
    fn a_text_the_native_parser_rejects_is_not_lifted() {
        // `$x` is normalized by the renderer before `parse_arith`, so the
        // placeholder could reach a path that never reads the binding.
        let mut p = program("n=$(( $x + $(wc -l < /etc/passwd) ))\n");
        let before = format!("{:?}", p.stmts);
        assert_eq!(transform_program(&mut p), 0);
        assert_eq!(format!("{:?}", p.stmts), before);
    }

    #[test]
    fn a_text_that_names_a_placeholder_is_not_lifted() {
        // The placeholder hygiene gate: the pass must not lift a text that
        // reads a name it would bind, because the binding would clobber the
        // user's variable (`n=$(( __sh_acap0 + 1 ))` with `__sh_acap0=100`
        // would change value). Refusing keeps the shell-text path.
        let mut p = program("n=$(( __sh_acap0 + $(wc -l < /etc/passwd) ))\n");
        let before = format!("{:?}", p.stmts);
        assert_eq!(transform_program(&mut p), 0);
        assert_eq!(format!("{:?}", p.stmts), before);
    }

    #[test]
    fn a_placeholder_named_far_beyond_the_capture_count_is_refused() {
        // The guard is the `__sh_acap` prefix, not the exact names this call
        // generates, so `__sh_acap99` refuses too (conservative by design).
        let mut p = program("n=$(( __sh_acap99 + $(wc -l < /etc/passwd) ))\n");
        assert_eq!(transform_program(&mut p), 0);
    }

    #[test]
    fn nested_arithmetic_is_left_to_arith_bind() {
        let mut p = program("n=$(( 1 + $((2*3)) ))\n");
        assert_eq!(transform_program(&mut p), 0);
    }

    #[test]
    fn two_substitutions_keep_their_order() {
        let mut p = program("n=$(( $(wc -l < /etc/passwd) + $(wc -l < /etc/group) ))\n");
        assert_eq!(transform_program(&mut p), 2);
        let text = format!("{:?}", p.stmts);
        let a = text.find("__sh_acap0").expect("first placeholder");
        let b = text.find("__sh_acap1").expect("second placeholder");
        assert!(a < b);
    }

    #[test]
    fn the_str_style_survives() {
        let mut args = vec![IrExpr::Str(
            "x + $(wc -l < /etc/passwd)".into(),
            StrStyle::Command,
        )];
        let new = lift_args(&args).expect("lifted");
        assert!(matches!(&new[0], IrExpr::Str(_, StrStyle::Command)));
        args = new;
        assert_eq!(args.len(), 2);
    }
}
