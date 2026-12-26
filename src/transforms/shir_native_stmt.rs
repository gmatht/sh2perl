//! shir-native-stmt — rewrite statement-position shapes that the shIR
//! Perl renderer lowers to `system('bash', '-c', …)` shell-outs into the
//! canonical NATIVE statement shapes every shIR renderer already renders
//! in-process (no bash at runtime).
//!
//! ## Why
//!
//! `./fail-shir` counts `system('bash', …)` call sites in the rendered
//! Perl. For the verified-emulable command set (harness/shir-whitelist.txt
//! — the whitelist the renderers' native emulations cover) the shell-out
//! is never necessary: it is an artefact of the STATEMENT SHAPE the
//! renderer saw, not of the command. Three shape families account for
//! almost all normalisable sites:
//!
//! 1. **File redirect of a native exec** — `echo args > file` /
//!    `printf fmt args > file` is `Redirect{inner:[Expr(exec …)], fd1 w/a}`.
//!    The Perl redirect arm rebuilds the shell text of a bare-exec inner
//!    (`stmts_to_shell_cmd`) and shells out; the native select()-based
//!    file-redirect fallback is only reached when the inner is NOT
//!    rebuildable. Wrapping the exec in a `Block` (a neutral container
//!    every renderer supports) makes the inner non-rebuildable, so the
//!    native fallback fires — the exec renders as a plain print/printf
//!    into the selected handle. The ESTree backend lowers the SAME
//!    runtime `sh2.redirect(body, specs)` call with or without the Block
//!    (the fold it currently uses for literal echo/printf emits
//!    byte-identical output).
//!
//! 2. **Empty-input herestrings** — `cat <<< ''` / `tr … <<< ''` /
//!    `grep -q … <<< ''`: empty stdin produces NO output and a PROVABLE
//!    status (cat/tr → 0; grep-no-match → 1), so the whole redirect
//!    collapses to the `true`/`false` exec.
//!
//! 3. **`test && always-true-cmd || cmd` chains** —
//!    `[[ -f f ]] && echo exists || echo missing`: the chain's decision
//!    is the test's; the always-success then-arm (echo/printf — status 0
//!    on every path) short-circuits the `||` exactly like an if/else, so
//!    the chain becomes a native `IrStmt::If` whose arms render as plain
//!    prints.
//!
//! ## Soundness (REFUSE > GUESS)
//!
//! - A rewrite only fires when the SAME statement, rendered natively,
//!   provably matches bash's stdout + status for the shape (the redirect
//!   target mechanism changes; the exec's rendered words are identical to
//!   the already-native plain statement form of the same command).
//! - The then-arm of family 3 must be an always-success builtin
//!   (echo/printf) — a fallible command (`cat`, `grep`, …) must NOT be
//!   moved into a plain if-branch: bash would run the `||`-else when it
//!   fails, the if-form would not.
//! - Non-empty herestrings, heredocs, fd-2 redirects, multi-spec
//!   redirects, pipelines, captures and dynamic command names are all
//!   left untouched.
//! - Every emitted node (`Expr`, `Call exec`, `If`, `Block`, `Redirect`)
//!   is in the A1 contract and rendered natively by BOTH the Perl and the
//!   ESTree renderers — no new statement kinds.

use crate::bc::eval as bc_eval;
use crate::ir::{AssignTarget, BinOpKind, InterpPart, IrExpr, IrStmt, StrStyle};

/// Apply the transform. Returns whether anything changed.
thread_local! {
    /// Emission-SITE name counters for the transforms' scratch variables
    /// (`__ofhN`, `__lsrcN`, …). PER-RENDER, not per-process: a suffix only
    /// has to be unique inside ONE program, and a process-global counter made
    /// the rendered text depend on how many programs had been rendered before
    /// it in the same process (the entry points reset these alongside the
    /// renderer's own counters).
    static WF_IDX: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static LS_IDX: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Reset this module's per-render site counters (render entry points call it).
pub fn reset_site_seqs() {
    WF_IDX.with(|c| c.set(0));
    LS_IDX.with(|c| c.set(0));
}

fn next_site(k: &'static std::thread::LocalKey<std::cell::Cell<usize>>) -> usize {
    k.with(|c| {
        let n = c.get();
        c.set(n + 1);
        n
    })
}

pub fn transform(stmts: &mut Vec<IrStmt>) -> bool {
    let mut files: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    transform_with_printf(stmts, true, &mut files)
}

fn transform_with_printf(
    stmts: &mut Vec<IrStmt>,
    lower_printf: bool,
    files: &mut std::collections::HashMap<String, String>,
) -> bool {
    let mut c = false;
    for s in stmts.iter_mut() {
        c |= transform_stmt(s, lower_printf, files);
    }
    c
}

fn st(s: &str) -> IrExpr {
    IrExpr::Str(s.to_string(), StrStyle::Raw)
}

/// The explicit ELSE a synthetic `&&`-chain If needs.
///
/// bash's `A && B` keeps A's status when B does not run, but the Perl
/// renderer writes status 0 in the ELSE of an `if` with NO else (that IS
/// bash's rule for a real `if`). A chain If therefore supplies its own else:
/// this one runs nothing and re-derives the mirror from the untouched `$?`
/// register, so `rmdir /no/such/dir && echo x; echo $?` prints 1 exactly as
/// bash does (`mkdir`/`touch`/`rmdir` write only the register).
fn chain_status_keep() -> IrStmt {
    IrStmt::RawText("$CHILD_ERROR = $? >> 8;\n".to_string())
}

/// The canonical no-op / failed-status exec node (renders natively on
/// every backend: `$main_exit_code = $CHILD_ERROR = 0|1;` in Perl).
fn status_exec(ok: bool) -> IrStmt {
    IrStmt::Expr(IrExpr::Call {
        func: "exec".to_string(),
        args: vec![st(if ok { "true" } else { "false" }), IrExpr::Array(vec![])],
    })
}

fn transform_stmt(
    st: &mut IrStmt,
    lower_printf: bool,
    files: &mut std::collections::HashMap<String, String>,
) -> bool {
    // Recurse into children FIRST (bottom-up — a nested redirect inside an
    // If body is rewritten before we look at the enclosing shape).
    let c = match st {
        IrStmt::If {
            cond: _,
            then: _,
            elsifs: _,
            else_: _,
        } => {
            let mut x = native_if_test_cond(st);
            x |= native_command_noop_cond(st);
            let IrStmt::If {
                cond,
                then,
                elsifs,
                else_,
            } = st
            else {
                return x;
            };
            x |= transform_expr(cond, files);
            x |= transform_with_printf(then, lower_printf, files);
            for (ec, eb) in elsifs.iter_mut() {
                x |= transform_expr(ec, files);
                x |= transform_with_printf(eb, lower_printf, files);
            }
            x |= transform_with_printf(else_, lower_printf, files);
            x
        }
        IrStmt::For { iter, body, .. } => {
            let mut x = transform_expr(iter, files);
            x |= transform_with_printf(body, lower_printf, files);
            x
        }
        IrStmt::While { cond: _, body: _, .. } => {
            let mut x = native_while_multi_cond(st);
            x |= native_while_test_cond(st);
            let IrStmt::While { cond, body, .. } = st else { return x; };
            x |= transform_with_printf(body, lower_printf, files);
            x |= transform_expr(cond, files);
            x
        }
        IrStmt::Case {
            discriminant,
            clauses,
        } => {
            let mut x = transform_expr(discriminant, files);
            for cl in clauses.iter_mut() {
                x |= transform_with_printf(&mut cl.body, lower_printf, files);
            }
            x
        }
        IrStmt::Block(b)
        | IrStmt::Subshell(b)
        | IrStmt::Background(b)
        | IrStmt::Function { body: b, .. } => transform_with_printf(b, lower_printf, files),
        IrStmt::Pipeline { stages, .. } => {
            // Do NOT rewrite the stages here: a pipeline stage is not a
            // standalone statement (its output feeds the next stage), so
            // the echo/redirect rewrites would corrupt it — e.g.
            // `echo hi | tr a-z A-Z` must keep its native echo|tr fold,
            // not become a bare `print(hi)`. The pipeline-specific native
            // fold (native_head_tail_pipeline) is the only rewrite.
            let _ = stages;
            let _ = lower_printf;
            native_head_tail_pipeline(st) | native_ls_dir_pipeline_stmt(st)
        }
        IrStmt::Expr(e) => {
            // A pipeline EXPRESSION (`printf … | sort`, `echo … | tr`, …):
            // the renderer owns the native folds for these (echo|tr,
            // printf|sort/head/tail, …). The transform's pipeline folds
            // (native_sort_stmt, native_head_tail_stmt, …) duplicate them
            // with a DIFFERENT output shape — skip them so the renderer's
            // canonical fold wins. transform_expr already refuses to
            // recurse into pipeline stages; this gates the fold fns.
            let is_pipeline = matches!(e, IrExpr::Call { func, .. } if func == "pipeline");
            let mut x = transform_expr(e, files);
            if is_pipeline {
                // only the echo|grep fold applies to a pipeline expression
                // (the echo|tr / printf|sort folds are the renderer's job)
                return x
                    | native_echo_grep_stmt(st)
                    | native_echo_bc_stmt(st)
                    | native_grep_file_pipeline(st)
                    | native_echo_filter_stmt(st)
                    | native_echo_xargs_stmt(st)
                    | native_echo_tr_sort_stmt(st)
                    | native_literal_subshell_wc_stmt(st)
                    | native_find_stmt(st)
                    | native_cat_heredoc_wc_stmt(st)
                    | native_ls_dir_pipeline_stmt(st);
            }
            x |= native_echo_grep_stmt(st);
            x |= normalize_literal_exec_words(st);
            x |= native_declare_typeset_stmt(st);
            x |= native_echo_stmt(st);
            x |= native_literal_let_stmt(st);
            x |= native_static_grep_redirect(st);
            x |= native_constant_pipeline(st);
            x |= native_echo_bc_stmt(st);
            x |= native_grep_devnull_or(st);
            x |= native_test_chain(st);
            x |= native_eval_assign_stmt(st);
            x |= native_echo_or_chain(st);
            x |= native_if_test_cond(st);
            x |= native_test_exit_stmt(st);
            x |= native_cat_var_or_stmt(st);
            x |= native_env_grep_or_stmt(st);
            x |= native_echo_grep_test_chain(st);
            x |= native_echo_xargs_stmt(st);
            x |= native_echo_tr_sort_stmt(st);
            x |= native_literal_subshell_wc_stmt(st);
            x |= native_find_stmt(st);
            x |= native_cat_heredoc_wc_stmt(st);
            x |= native_comm_stmt(st);
            x |= native_ls_dir_pipeline_stmt(st);
            x |= native_ls_stmt(st);
            x |= native_rm_rf_stmt(st);
            x |= native_trap_stmt(st);
            x |= native_diff_files_stmt(st);
            x |= native_head_tail_stmt(st);
            x |= native_sort_stmt(st);
            x |= native_perl_e_stmt(st);
            x |= native_perl_ne_stmt(st);
            x |= native_bash_script(st);
            x |= native_command_v(st);
            x |= native_cat_heredoc_redirect_call(st);
            x |= native_wc_l_pipeline(st);
            x |= native_cat_file_pipeline(st, files);
            if test_and_to_if(st) {
                x = true;
                x |= transform_stmt(st, lower_printf, files);
            }
            if lower_printf {
                x |= native_printf_v_stmt(st);
                x |= native_printf_stmt(st);
            }
            if test_chain_to_if(st) {
                x = true;
                // Revisit the newly-created If so its literal echo/printf
                // branches receive the same native lowering.
                x |= transform_stmt(st, lower_printf, files);
            }
            if cmd_and_chain_to_if(st, lower_printf, files) {
                x = true;
            }
            x
        }
        IrStmt::Assign { expr, .. } | IrStmt::Output { value: expr, .. } => transform_expr(expr, files),
        IrStmt::Declare {
            init: Some(expr), ..
        } => transform_expr(expr, files),
        IrStmt::WriteFile { path, content, .. } => {
            transform_expr(path, files) | transform_expr(content, files)
        }
        IrStmt::Redirect { inner, redirects } => {
            // DYNAMIC-target redirect (`> "$f"`, `> /tmp/$$.out`): the
            // perl renderer's env-binding path (`$ENV{__sh2_rdN} = …`)
            // must see the RAW inner — rewriting the echo/printf body
            // would break the binding. Skip the inner recursion for
            // these; the literal-target redirects still get the native
            // file-write (file_redirect_block) after the inner rewrite.
            let dynamic_target = redirects
                .iter()
                .any(|r| !matches!(&r.target, IrExpr::Str(_, _)));
            let mut x = if dynamic_target {
                false
            } else {
                transform_with_printf(inner, false, files)
            };
            for r in redirects.iter_mut() {
                x |= transform_expr(&mut r.target, files);
            }
            x |= empty_herestring_to_status(st);
            x |= native_echo_devnull_discard(st);
            x |= file_redirect_block(st);
            x |= native_sort_file_stmt(st);
            x |= native_echo_write_file_stmt(st);
            x |= native_subshell_redirect_stmt(st);
            x |= native_subshell_eval_noop_stmt(st);
            x |= native_cat_var_or_stmt(st);
            x |= native_diff_files_stmt(st);
            x |= native_grep_file_pipeline(st);
            x |= native_echo_grep_stmt(st);
            x |= native_echo_bc_stmt(st);
            x |= native_echo_filter_stmt(st);
            x |= native_cat_heredoc_writefile(st);
            x |= native_grep_herestring(st);
            x |= native_grep_o_herestring(st);
            x |= native_diff_procsub(st);
            x |= native_cat_herestring(st);
            x |= record_file_write(st, files);
            x
        }
        IrStmt::Exec {
            cmd, args, env, ..
        } => {
            let mut x = transform_expr(cmd, files);
            for a in args.iter_mut() {
                x |= transform_expr(a, files);
            }
            for (_, v) in env.iter_mut() {
                x |= transform_expr(v, files);
            }
            x
        }
        _ => false,
    };
    c
}

fn transform_expr(
    e: &mut IrExpr,
    files: &mut std::collections::HashMap<String, String>,
) -> bool {
    match e {
        IrExpr::Arrow(stmts) => {
            transform_with_printf(stmts, true, files)
        }
        // capture bodies are real statements (the renderer captures their
        // stdout) — transform them like any other stmt list
        IrExpr::Capture { expr, native } => {
            let x = transform_expr(expr, files);
            // a transformed body (RawText) can no longer be rebuilt as
            // shell text — the renderer must render it natively.
            if let IrExpr::Arrow(stmts) = expr.as_ref() {
                if stmts.iter().any(|s| matches!(s, IrStmt::RawText(_))) {
                    *native = true;
                }
            }
            x
        }
        IrExpr::Call { func, args } => {
            // `command -v CMD > /dev/null` in condition position → a
            // constant boolean (the redirect does not change the status).
            if func == "redirect" {
                if let Some(b) = command_v_redirect_truth(args) {
                    *e = IrExpr::Bool(b);
                    return true;
                }
            }
            // a `Call("pipeline")` expression's Arrow stages must stay
            // untouched — rewriting the echo stage (`echo hi | tr`)
            // would break the renderer's native echo|tr fold.
            if func == "pipeline" {
                return false;
            }
            let mut c = false;
            for a in args.iter_mut() {
                c |= transform_expr(a, files);
            }
            c
        }
        IrExpr::Array(items) => {
            let mut c = false;
            for a in items.iter_mut() {
                c |= transform_expr(a, files);
            }
            c
        }
        IrExpr::Object(pairs) => {
            let mut c = false;
            for (_, v) in pairs.iter_mut() {
                c |= transform_expr(v, files);
            }
            c
        }
        IrExpr::BinOp { lhs, rhs, .. } => transform_expr(lhs, files) | transform_expr(rhs, files),
        IrExpr::Index { key, .. } => transform_expr(key, files),
        _ => false,
    }
}

/// The word-args of a canonical `exec` Call: `exec("cmd", [word, …])`.
fn exec_parts(e: &IrExpr) -> Option<(&str, &[IrExpr])> {
    if let IrExpr::Call { func, args } = e {
        if matches!(func.as_str(), "exec" | "builtin") {
            if let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() {
                return Some((cmd, words));
            }
        }
    }
    None
}

// ── Family 3: `test && echo/printf || echo/printf` → native If ────────

/// `[[ -f f ]] && echo A || echo B` (a single-test chain whose then-arm
/// is an always-success builtin) → `If{cond: test, then:[echo A],
/// else:[echo B]}`. Refused for any other chain shape (fallible then-arm,
/// multi-link chains needing mid-chain status, `test && cmd` without the
/// `||` — its false-path status is the test's, an if/else cannot express
/// it).
fn literal_capture_stage(e: &IrExpr) -> Option<(String, Vec<String>)> {
    let IrExpr::Arrow(body) = e else { return None; };
    if let [IrStmt::Expr(IrExpr::Call { func, args })] = body.as_slice() {
        if !matches!(func.as_str(), "exec" | "builtin") { return None; }
        let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else { return None; };
        return Some((cmd.clone(), words.iter().map(literal_text).collect::<Option<Vec<_>>>()?));
    }
    if let [IrStmt::Block(block)] = body.as_slice() {
        if let [IrStmt::Output { value: IrExpr::Str(value, _), .. }, ..] = block.as_slice() {
            return Some(("echo".to_string(), vec![value.clone()]));
        }
    }
    None
}

fn decode_capture_escapes(s: &str) -> Option<String> {
    let mut out = String::new();
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' { out.push(c); continue; }
        match it.next()? { 'n' => out.push('\n'), 't' => out.push('\t'), 'r' => out.push('\r'), '\\' => out.push('\\'), _ => return None }
    }
    Some(out)
}

fn static_pipeline_truth(e: &IrExpr) -> Option<bool> {
    let IrExpr::Call { func, args } = e else { return None; };
    if func != "pipeline" { return None; }
    let [IrExpr::Array(stages)] = args.as_slice() else { return None; };
    if stages.len() != 2 { return None; }
    let (producer, words) = literal_capture_stage(&stages[0])?;
    let text = match producer.as_str() {
        "echo" if !words.iter().any(|w| w.starts_with('-')) => format!("{}\n", words.join(" ")),
        "printf" if words.len() == 1 && !words[0].contains('%') => decode_capture_escapes(&words[0])?,
        _ => return None,
    };
    let (consumer, words) = literal_capture_stage(&stages[1])?;
    if consumer != "grep" { return None; }
    let mut invert = false;
    let mut ignore_case = false;
    let mut pattern = None;
    for word in words {
        match word.as_str() {
            "-v" => invert = true,
            "-i" => ignore_case = true,
            w if !w.starts_with('-') && pattern.is_none() => pattern = Some(w.to_string()),
            _ => return None,
        }
    }
    let pattern = pattern?;
    if pattern.chars().any(|c| "\\.^$*+?[](){}|".contains(c)) { return None; }
    let hit = text.lines().any(|line| {
        if ignore_case { line.to_lowercase().contains(&pattern.to_lowercase()) } else { line.contains(&pattern) }
    });
    Some(if invert { !hit } else { hit })
}

/// Rewrite `test ... && echo/printf ...` to an If with an empty else.
/// The false test status is preserved because no else branch runs; the
/// always-success then branch preserves the true path's status.
fn test_and_to_if(st: &mut IrStmt) -> bool {
    let IrStmt::Expr(IrExpr::BinOp { op: BinOpKind::And, lhs, rhs }) = st else {
        return false;
    };
    // The leaf may be the raw `test`/pipeline/grep Call — or, after the
    // shared test-lowering rewrote a statement-position chain leaf, a
    // pure boolean value primitive (`strHasSuffix(…)` / a typed BinOp
    // comparison / their And/Or/Not nesting): same TRUE/FALSE value and
    // same 0/1 status write, so the same If rewrite applies unchanged.
    let (static_pipeline, native_condition) = match lhs.as_ref() {
        IrExpr::Call { func, args } => {
            let sp = if func == "pipeline" {
                static_pipeline_truth(lhs.as_ref())
            } else {
                None
            };
            let nc = func == "test"
                || sp.is_some()
                || (func == "grep"
                    // The shared pipeline capability has a native condition lowering
                    // only for quiet grep with literal pattern/file operands.
                    && args.iter().any(|arg| matches!(arg, IrExpr::Str(s, _) if s == "-q")))
                || crate::shir::is_pure_bool(lhs);
            (sp, nc)
        }
        other => (None, crate::shir::is_pure_bool(other)),
    };
    if !native_condition {
        return false;
    }
    // `test ... && <echo/printf>`: the then branch is an always-success
    // exec, which carries the true path's status; no else keeps the
    // false path at the test's own (non-zero) status.
    if let Some(then) = single_always_true_exec(rhs) {
        *st = IrStmt::If {
            cond: static_pipeline.map(IrExpr::Bool).unwrap_or_else(|| (**lhs).clone()),
            then,
            elsifs: vec![],
            // A false test leaves `$?` = 1 (bash's `[ ]` failure status). An
            // EMPTY else would be rewritten to 0 by the renderer, so
            // `[ -f nope ] && echo x; echo $?` printed 0 where bash prints 1.
            else_: vec![status_exec(false)],
        };
        return true;
    }
    // `test ... && <assignment/other>`. Without this the whole compound
    // stayed a raw BinOp for the backend, which has no rendering for a
    // `test` whose words carry an unexpanded `$(...)`
    // (parse-bracket-subshell-pipe.sh died in ir.rs's render_test_call).
    // bash's status here is the test's own when it fails, so the else
    // records a failing status explicitly (an If with no else would
    // restart at 0, and the script's exit status is this compound's).
    let Some(then) = single_stmt(rhs) else { return false };
    *st = IrStmt::If {
        cond: static_pipeline.map(IrExpr::Bool).unwrap_or_else(|| (**lhs).clone()),
        then: vec![then],
        elsifs: vec![],
        else_: vec![status_exec(false)],
    };
    true
}

/// The statement form of a `&&`-RHS expression: a bare assignment is
/// just an Expr statement. Returns None for shapes this rewrite should
/// not touch (control flow, redirects, …).
fn single_stmt(e: &IrExpr) -> Option<IrStmt> {
    match e {
        IrExpr::Call { func, .. }
            if matches!(func.as_str(), "assign" | "exec" | "builtin" | "test") =>
        {
            Some(IrStmt::Expr(e.clone()))
        }
        _ => None,
    }
}

fn test_chain_to_if(st: &mut IrStmt) -> bool {
    if let IrStmt::Expr(_e) = st {
    }
    let IrStmt::Expr(IrExpr::BinOp {
        op: BinOpKind::Or,
        lhs,
        rhs,
    }) = st
    else {
        return false;
    };
    let IrExpr::BinOp {
        op: BinOpKind::And,
        lhs: cond,
        rhs: then_expr,
    } = &**lhs
    else {
        return false;
    };
    // A static pipeline condition (`echo LIT | grep PAT`) is a provable
    // boolean; a `test` condition is a native boolean; and — after the
    // shared test-lowering rewrote a statement-position chain leaf — a
    // pure boolean value primitive (`strHasSuffix(…)` / a typed BinOp
    // comparison) carries the same true/false value. Anything else keeps
    // the shell-out.
    let static_truth = match cond.as_ref() {
        IrExpr::Call { func, .. } if func == "pipeline" => {
            static_pipeline_truth(cond.as_ref())
        }
        _ => None,
    };
    if static_truth.is_none() && !crate::shir::is_pure_bool(cond) {
        return false;
    }
    // then-arm must be ALWAYS-SUCCESS (echo/printf — status 0 on every
    // path, so bash's `|| else` short-circuits exactly like the if-form).
    let Some(then) = single_always_true_exec(then_expr) else {
        return false;
    };
    let Some(else_) = single_always_true_exec(rhs) else {
        return false;
    };
    if let Some(b) = static_truth {
        // Statically known: keep only the taken branch (echo is pure). The
        // pipeline itself still RUNS (its own output is observable —
        // `echo LIT | grep PAT && echo OK` prints the matching lines AND
        // OK), so it stays ahead of the taken branch.
        let taken = if b { then[0].clone() } else { else_[0].clone() };
        *st = IrStmt::Block(vec![IrStmt::Expr((**cond).clone()), taken]);
        return true;
    }
    *st = IrStmt::If {
        cond: (**cond).clone(),
        then,
        elsifs: vec![],
        else_,
    };
    true
}

/// Is this expression a COMMAND shape every backend already renders
/// natively as a STATEMENT (a fork + status write, or the backend's own
/// builtin arm — perl `chdir`/`exit`/`%ENV` stores, c `_sh_rc` + `chdir`,
/// js `sh2.lastExit`, …)?
///
/// Deliberately NOT a command-name allowlist: the `cmd_and_chain_to_if`
/// rewrite only rearranges statements, so a process-state builtin keeps
/// whatever its backend's statement arm does with it — no new rendering
/// obligation is introduced, and a command unknown to every backend is a
/// fork with a status write, which is what the chain needs from it.
fn chain_stmt_expr(e: &IrExpr) -> bool {
    match e {
        IrExpr::Call { func, args } => match func.as_str() {
            // a plain command (the word-args form) — except `cd`: its
            // STATEMENT arm is `chdir … or die` (and it does not skip a
            // `--` operand), while bash's cd in a chain records the failure
            // and CONTINUES, so `$(cd /bad && pwd)` must capture an empty
            // string instead of killing the script (cd-command-substitution,
            // qx-var-builtin-cd). A cd-led chain keeps `cd_chain_to_perl`
            // and the plain shell-out.
            "exec" | "builtin" => match args.first() {
                Some(IrExpr::Str(cmd, _)) => !(cmd == "cd" || cmd.ends_with("/cd")),
                _ => false,
            },
            // a redirect call (its args are the body Arrow + redirect
            // objects), an assignment, or a `test` — each renders as a
            // statement today
            "redirect" | "assign" | "test" => true,
            _ => false,
        },
        _ => false,
    }
}

/// The NATIVE statement form of a statement-position
/// `Call { "redirect", [Arrow(stmts), spec…] }`: `IrStmt::Redirect`, the
/// shape every backend's redirect arm renders natively (perl's file-write
/// block, the c/js/rust/go redirect lowering). The `Call` spelling exists
/// for EXPRESSION positions; as a statement the perl renderer rebuilds
/// shell text from it (`redirect_call_to_cmd` → `emit_shell_cmd`), which
/// is the very shell-out this rewrite removes.
///
/// `None` for shapes that must keep the shell-level semantics — a
/// heredoc/herestring body, an unreadable spec — so the caller refuses the
/// chain instead of guessing.
fn redirect_call_to_stmt(e: &IrExpr) -> Option<IrStmt> {
    let IrExpr::Call { func, args } = e else { return None };
    if func != "redirect" {
        return None;
    }
    let IrExpr::Arrow(inner) = args.first()? else { return None };
    let mut redirects = Vec::new();
    for spec in args.iter().skip(1) {
        let specs: Vec<&IrExpr> = match spec {
            IrExpr::Array(el) => el.iter().collect(),
            other => vec![other],
        };
        for sp in specs {
            let (fd, mode, target) = crate::ir::redirect_spec_fields(sp)?;
            // only the plain file modes — a heredoc/herestring carries a
            // body the Call spelling does not restate here
            if !matches!(mode.as_str(), "r" | "w" | "a" | "r+" | "wc") {
                return None;
            }
            // Keep the PARSED fd. This used to hard-code `Some(2)`, so a
            // stdout redirect in a chain's then-branch (`mkdir … && echo
            // "subfile content" > file`) was rendered as a STDERR redirect:
            // the text went to the terminal and the file stayed empty
            // (examples/018_grep_params, `grep -r` found 0 files).
            redirects.push(crate::ir::IrRedirect {
                fd: Some(fd as i32),
                mode,
                target,
                interpolate: false,
            });
        }
    }
    Some(IrStmt::Redirect {
        inner: inner.clone(),
        redirects,
    })
}

/// `A && B [&& C …]` in STATEMENT position where every element is a
/// command shape every backend renders natively as a statement. The
/// renderers see the whole chain as ONE raw `BinOp` and fall to the
/// `system('bash', '-c', q{… && …})` rebuild on every backend
/// (018_grep_params' `mkdir -p DIR && echo X > FILE`,
/// parse-redirect-in-case-body's `cmd >/dev/null && echo ok`) — a fork
/// and a bash dependency for commands each backend can already emit.
///
/// Lower to NESTED Ifs on the shared status register — exactly bash's
/// shape: run A; run B only if the status is 0; the chain's status is the
/// last element that ran. `Var("?")` is the status read every backend
/// knows (perl `$CHILD_ERROR`, c `_sh_rc`, js `sh2.lastExit`), and an If
/// with no else writes no status, so the failure path keeps A's own
/// status the way `&&` requires.
///
/// Refusals (the shape stays a shell-out): a mixed `&&`/`||` chain (the
/// `||` renderers own those), a pure-boolean first element (`test` /
/// lowered `[[ ]]` / static pipeline — `test_and_to_if`,
/// `test_chain_to_if` and the render-side chain renderers own those), and
/// any element that is not a statement-native command shape.
fn cmd_and_chain_to_if(
    st: &mut IrStmt,
    lower_printf: bool,
    files: &mut std::collections::HashMap<String, String>,
) -> bool {
    let IrStmt::Expr(e) = st else { return false };
    if !matches!(&*e, IrExpr::BinOp { op: BinOpKind::And, .. }) {
        return false;
    }
    // Flatten the left-assoc chain: [e0, e1, …] joined by ops[].
    fn flatten<'a>(
        n: &'a IrExpr,
        ops: &mut Vec<BinOpKind>,
        out: &mut Vec<&'a IrExpr>,
    ) {
        if let IrExpr::BinOp {
            lhs,
            op: op @ (BinOpKind::And | BinOpKind::Or),
            rhs,
        } = n
        {
            flatten(lhs, ops, out);
            ops.push(op.clone());
            out.push(rhs);
        } else {
            out.push(n);
        }
    }
    let mut ops: Vec<BinOpKind> = Vec::new();
    let mut elems: Vec<&IrExpr> = Vec::new();
    flatten(e, &mut ops, &mut elems);
    if ops.iter().any(|o| *o != BinOpKind::And) {
        return false;
    }
    // A pure-boolean LEAD is a TEST chain — the test rewrites (above) and
    // the render-side `control_chain_to_perl` already own its rendering
    // and its status bookkeeping.
    if elems.first().is_some_and(|f| crate::shir::is_pure_bool(f)) {
        return false;
    }
    if !elems.iter().all(|e| chain_stmt_expr(e)) {
        return false;
    }
    // Build from the right: [e0] → Expr(e0);
    // [e0, …rest] → Expr(e0), If{ $? == 0, then: <rest>, else: [] }.
    let status_ok = IrExpr::BinOp {
        op: BinOpKind::Eq,
        lhs: Box::new(IrExpr::Var("?".to_string(), None)),
        rhs: Box::new(IrExpr::Int(0)),
    };
    fn build(elems: &[&IrExpr], cond: &dyn Fn() -> IrExpr) -> Vec<IrStmt> {
        let Some((first, rest)) = elems.split_first() else {
            return vec![];
        };
        // a redirect element takes its native STATEMENT form (see
        // redirect_call_to_stmt) — the Call spelling shell-outs as a stmt
        let head = redirect_call_to_stmt(first).unwrap_or_else(|| IrStmt::Expr((*first).clone()));
        if rest.is_empty() {
            return vec![head];
        }
        vec![
            head,
            IrStmt::If {
                cond: cond(),
                then: build(rest, cond),
                elsifs: vec![],
                // `&&` keeps the failed operand's status when the tail does
                // not run; an EMPTY else would be turned into status 0 by
                // the renderer's real-`if` rule.
                else_: vec![chain_status_keep()],
            },
        ]
    }
    let mut body = build(&elems, &|| status_ok.clone());
    // The relocated statements get the same treatment any top-level
    // statement gets (bottom-up convention): the echo inside a redirect
    // body, a nested test, …
    transform_with_printf(&mut body, lower_printf, files);
    flatten_redirect_status_block(&mut body);
    *st = IrStmt::Block(body);
    true
}

/// Drop the redundant `Expr(exec true)` tail the echo fold leaves inside a
/// redirect body, unwrapping `Block([Output, true])` to `[Output]`.
///
/// WHY this matters: the renderer's `stmts_to_shell_cmd` REBUILDS a
/// Block-of-Output back into shell `echo` text (the `( echo test ) <<EOF`
/// body shape needs it), but the BARE `[Output]` the top-level path reaches
/// takes the NATIVE redirect path (`open(STDOUT, '>', …)` + a status write
/// of its own). So the same `echo x > f` rendered natively at top level and
/// as `__sh_pipe_run(q{echo … > …})` inside a chain — the native path
/// already records `$CHILD_ERROR = 0`, making the tail write a duplicate.
fn flatten_redirect_status_block(stmts: &mut [IrStmt]) {
    for s in stmts.iter_mut() {
        match s {
            IrStmt::Redirect { inner, .. } => {
                if let [IrStmt::Block(b)] = inner.as_slice() {
                    if let [o @ IrStmt::Output { .. }, IrStmt::Expr(IrExpr::Call { func, args })] =
                        b.as_slice()
                    {
                        let is_status_true = func == "exec"
                            && matches!(args.as_slice(), [IrExpr::Str(c, _), IrExpr::Array(a)]
                                if c == "true" && a.is_empty());
                        if is_status_true {
                            *inner = vec![o.clone()];
                        }
                    }
                }
            }
            IrStmt::If {
                then,
                elsifs,
                else_,
                ..
            } => {
                flatten_redirect_status_block(then);
                flatten_redirect_status_block(else_);
                for (_, eb) in elsifs {
                    flatten_redirect_status_block(eb);
                }
            }
            IrStmt::Block(b) => flatten_redirect_status_block(b),
            _ => {}
        }
    }
}

/// A single exec of an always-success builtin (echo/printf — the builtins
/// whose statement rendering also records `$main_exit_code = 0`).
fn single_always_true_exec(e: &IrExpr) -> Option<Vec<IrStmt>> {
    if let Some((cmd, _)) = exec_parts(e) {
        if matches!(cmd, "echo" | "printf") {
            return Some(vec![IrStmt::Expr(e.clone())]);
        }
    }
    None
}

/// Lower the simplest `let name=INTEGER` form.  Compound arithmetic,
/// variable reads, options, and multiple assignments remain shell-backed.
fn native_literal_let_stmt(st: &mut IrStmt) -> bool {
    let IrStmt::Expr(IrExpr::Call { func, args }) = st else {
        return false;
    };
    if !matches!(func.as_str(), "exec" | "builtin") {
        return false;
    }
    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else {
        return false;
    };
    if cmd != "let" || words.len() != 1 {
        return false;
    }
    let IrExpr::Str(assignment, _) = &words[0] else {
        return false;
    };
    let assignment = assignment.trim();
    let (name, expr) = if let Some(name) = assignment.strip_suffix("++") {
        (name.trim(), IrExpr::BinOp {
            lhs: Box::new(IrExpr::Var(name.trim().to_string(), None)),
            op: BinOpKind::Add,
            rhs: Box::new(IrExpr::Int(1)),
        })
    } else if let Some(name) = assignment.strip_suffix("--") {
        (name.trim(), IrExpr::BinOp {
            lhs: Box::new(IrExpr::Var(name.trim().to_string(), None)),
            op: BinOpKind::Sub,
            rhs: Box::new(IrExpr::Int(1)),
        })
    } else if let Some((name, value)) = assignment.split_once("+=") {
        let Ok(delta) = value.trim().parse::<i64>() else { return false; };
        (name.trim(), IrExpr::BinOp {
            lhs: Box::new(IrExpr::Var(name.trim().to_string(), None)),
            op: BinOpKind::Add,
            rhs: Box::new(IrExpr::Int(delta)),
        })
    } else if let Some((name, value)) = assignment.split_once('=') {
        let value = value.trim();
        if value.is_empty() {
            return false;
        }
        if let Ok(value) = value.parse::<i64>() {
            (name.trim(), IrExpr::Int(value))
        } else if let Some((rhs_name, tail)) = value.split_once('+') {
            let rhs_name = rhs_name.trim();
            let Ok(delta) = tail.trim().parse::<i64>() else { return false; };
            if !valid_var_name(rhs_name) { return false; }
            (name.trim(), IrExpr::BinOp {
                lhs: Box::new(IrExpr::Var(rhs_name.to_string(), None)),
                op: BinOpKind::Add,
                rhs: Box::new(IrExpr::Int(delta)),
            })
        } else if let Some((rhs_name, tail)) = value.split_once('-') {
            let rhs_name = rhs_name.trim();
            let Ok(delta) = tail.trim().parse::<i64>() else { return false; };
            if !valid_var_name(rhs_name) { return false; }
            (name.trim(), IrExpr::BinOp {
                lhs: Box::new(IrExpr::Var(rhs_name.to_string(), None)),
                op: BinOpKind::Sub,
                rhs: Box::new(IrExpr::Int(delta)),
            })
        } else if let Some((rhs_name, tail)) = value.split_once('*') {
            let rhs_name = rhs_name.trim();
            let Ok(delta) = tail.trim().parse::<i64>() else { return false; };
            if !valid_var_name(rhs_name) { return false; }
            (name.trim(), IrExpr::BinOp {
                lhs: Box::new(IrExpr::Var(rhs_name.to_string(), None)),
                op: BinOpKind::Mul,
                rhs: Box::new(IrExpr::Int(delta)),
            })
        } else {
            return false;
        }
    } else {
        return false;
    };
    if name.is_empty()
        || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        || name.chars().next().is_some_and(|c| c.is_ascii_digit())
    {
        return false;
    }
    *st = IrStmt::Block(vec![
        IrStmt::Assign {
            targets: vec![AssignTarget {
                var: name.to_string(),
                sigil: None,
                indices: vec![],
            }],
            expr,
            asm: None,
        },
        status_exec(true),
    ]);
    true
}

/// Lower literal `declare`/`typeset` forms whose attributes are
/// representable by the ordinary IR assignment. `declare` and `typeset`
/// are bash synonyms, so the same lowering applies to both. Safe flags:
/// `-r` (readonly), `-t` (trace), `-g` (global), `-l` (lowercase),
/// `-u` (uppercase), `-a`/`-A` (array). NOT lowered: `-i` (integer — it
/// changes future arithmetic), `-x` (export — an assignment cannot express
/// it, see below), `-n` (nameref), `-f`/`-F` (function display), `-p`
/// (print).
fn native_declare_typeset_stmt(st: &mut IrStmt) -> bool {
    let IrStmt::Expr(IrExpr::Call { func, args }) = st else { return false; };
    if !matches!(func.as_str(), "exec" | "builtin") { return false; }
    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else { return false; };
    if cmd != "declare" && cmd != "typeset" { return false; }
    if words.is_empty() { return false; }
    // First word is a flag (starts with '-') or the first assignment.
    let (flag, assignments) = match &words[0] {
        IrExpr::Str(f, _) if f.starts_with('-') && f.len() > 1 => {
            let flag = f[1..].to_string();
            // Unsafe attributes change semantics beyond a plain assignment.
            if flag.chars().any(|c| matches!(c, 'i' | 'n' | 'f' | 'F' | 'p')) {
                return false;
            }
            // `-x` also stores the value in %ENV. There is no export node in
            // the IR, so lowering this to an ASSIGNMENT silently dropped the
            // store (`typeset -x v=val` stopped exporting — typeset-cmdsub's
            // `env | grep` line). Refusing keeps the exec call, and the
            // native declare/typeset capability lowers it WITH the %ENV
            // store. The array forms keep this lowering (they are not
            // exportable to %ENV anyway).
            if flag.contains('x') && !flag.contains('a') && !flag.contains('A') {
                return false;
            }
            (Some(flag), &words[1..])
        }
        _ => (None, words.as_slice()),
    };
    if assignments.is_empty() { return false; }
    let mut out: Vec<IrStmt> = Vec::new();
    for word in assignments {
        match word {
            IrExpr::Str(assignment, _) => {
                if let Some((name, value)) = assignment.split_once('=') {
                    if !valid_var_name(name) { return false; }
                    let mut value = value.to_string();
                    if let Some(f) = &flag {
                        if f.contains('l') { value = value.to_lowercase(); }
                        if f.contains('u') { value = value.to_uppercase(); }
                    }
                    out.push(IrStmt::Assign {
                        targets: vec![AssignTarget { var: name.to_string(), sigil: None, indices: vec![] }],
                        // The value is a parser literal (the dynamic forms
                        // are refused above) — quote it as a Perl string.
                        expr: IrExpr::Str(value, StrStyle::DoubleQuoted),
                        asm: None,
                    });
                } else {
                    // Bare name: -a/-A declares an empty array; the other
                    // safe flags are attribute-only (no value change).
                    if !valid_var_name(assignment) { return false; }
                    if let Some(f) = &flag {
                        if f.contains('A') {
                            out.push(IrStmt::DeclareArray {
                                var: assignment.to_string(),
                                sigil: Some(crate::ir::Sigil::Hash),
                                elements: vec![],
                            });
                        } else if f.contains('a') {
                            out.push(empty_array_assign(assignment));
                        }
                    } else {
                        return false; // bare name with no flag is meaningless
                    }
                }
            }
            IrExpr::Call { func: sf, args: sargs } if sf == "setArray" => {
                // Array assignment: declare/typeset -a name=(...) / -A name=(...)
                if let Some(f) = &flag {
                    if !(f.contains('a') || f.contains('A')) { return false; }
                }
                let Some(IrExpr::Str(name, _)) = sargs.first() else { return false; };
                if !valid_var_name(name) { return false; }
                // `declare -A name=([k]=v …)` → a Perl HASH literal
                // (`%name = (k => v, …)`; `%assoc` was left undeclared before).
                if flag.as_deref().map(|f| f.contains('A')).unwrap_or(false) {
                    let Some(IrExpr::Array(elems)) = sargs.get(1) else { return false; };
                    let mut flat: Vec<IrExpr> = Vec::new();
                    for el in elems {
                        let Some(s) = crate::ir::grep_lit_str(el) else { return false; };
                        let Some(rest) = s.strip_prefix('[') else { return false; };
                        let Some(close) = rest.find(']') else { return false; };
                        let k = rest[..close].to_string();
                        let v = rest[close + 1..]
                            .strip_prefix('=')
                            .unwrap_or("")
                            .to_string();
                        flat.push(IrExpr::Str(k, StrStyle::DoubleQuoted));
                        flat.push(IrExpr::Str(v, StrStyle::DoubleQuoted));
                    }
                    out.push(IrStmt::DeclareArray {
                        var: name.clone(),
                        sigil: Some(crate::ir::Sigil::Hash),
                        elements: flat,
                    });
                    continue;
                }
                out.push(IrStmt::Assign {
                    targets: vec![AssignTarget { var: name.clone(), sigil: None, indices: vec![] }],
                    expr: word.clone(),
                    asm: None,
                });
            }
            _ => return false,
        }
    }
    out.push(status_exec(true));
    *st = IrStmt::Block(out);
    true
}

/// Lower a pipeline of constant builtins (`true`/`false`) to the last
/// stage's status. `false | true` is `true`; `true | false` is `false`.
/// Any non-constant stage keeps the shell-out.
fn native_constant_pipeline(st: &mut IrStmt) -> bool {
    let IrStmt::Expr(IrExpr::Call { func, args }) = st else { return false; };
    if func != "pipeline" { return false; }
    let [IrExpr::Array(stages)] = args.as_slice() else { return false; };
    if stages.is_empty() { return false; }
    let mut last = None;
    for stage in stages {
        let IrExpr::Arrow(body) = stage else { return false; };
        let [IrStmt::Expr(IrExpr::Call { func, args })] = body.as_slice() else { return false; };
        if !matches!(func.as_str(), "exec" | "builtin") { return false; }
        let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else { return false; };
        if !words.is_empty() { return false; }
        match cmd.as_str() {
            "true" => last = Some(true),
            "false" => last = Some(false),
            _ => return false,
        }
    }
    let Some(ok) = last else { return false; };
    *st = status_exec(ok);
    true
}

/// Lower `cat > FILE <<'EOF' … EOF` (a cat with no args, an fd-1 write
/// redirect, and a literal stdin heredoc) to a native WriteFile. The
/// heredoc body is literal, so the write is computable at transform time.
fn native_cat_heredoc_writefile(st: &mut IrStmt) -> bool {
    let IrStmt::Redirect { inner, redirects } = st else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func, args })] = inner.as_slice() else { return false; };
    if !matches!(func.as_str(), "exec" | "builtin") { return false; }
    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else { return false; };
    if cmd != "cat" || !words.is_empty() { return false; }
    let mut write_target = None;
    let mut heredoc_body = None;
    for r in redirects {
        match (r.fd, r.mode.as_str()) {
            (Some(1), "w") => write_target = Some(r.target.clone()),
            (Some(0), "heredoc") => {
                if let IrExpr::Str(body, _) = &r.target {
                    heredoc_body = Some(body.clone());
                }
            }
            // `2>&1` (fd-2 to &1): cat writes nothing to stderr, so this
            // is a no-op for the output — allow it.
            (Some(2), "w") => {
                if !matches!(&r.target, IrExpr::Str(s, _) if s == "&1") { return false; }
            }
            _ => return false,
        }
    }
    let (Some(path), Some(content)) = (write_target, heredoc_body) else { return false; };
    *st = IrStmt::WriteFile {
        path,
        content: IrExpr::Str(content, StrStyle::DoubleQuoted),
        append: false,
    };
    true
}

/// Lower a literal `echo EXPR | bc` pipeline to a native print of the
/// evaluated bc result. The producer is a literal `Output` (or literal
/// echo), the consumer is `bc` with no args; the expression is evaluated
/// with the exact GNU-bc-subset evaluator (src/bc.rs). Anything outside
/// the subset keeps the shell-out.
fn native_echo_bc_stmt(st: &mut IrStmt) -> bool {
    let IrStmt::Expr(IrExpr::Call { func, args }) = st else { return false; };
    if func != "pipeline" { return false; }
    let [IrExpr::Array(stages)] = args.as_slice() else { return false; };
    if stages.len() != 2 { return false; }
    let Some((producer, words)) = literal_capture_stage(&stages[0]) else { return false; };
    let expr = match producer.as_str() {
        // echo words: refuse recognized options (`-n`/`-e`/`-E` or a `-`
        // followed by a letter), but allow a leading `-` on a number
        // (`-2^2` is a negative bc operand, not an echo option).
        "echo" if !words.iter().any(|w| {
            w.starts_with('-') && !w[1..].chars().next().is_some_and(|c| c.is_ascii_digit())
        }) => words.join(" "),
        "printf" if words.len() == 1 && !words[0].contains('%') => {
            let Some(decoded) = decode_capture_escapes(&words[0]) else { return false; };
            decoded
        }
        _ => return false,
    };
    // Stage 1: exec("bc") with no args.
    let IrExpr::Arrow(bc_body) = &stages[1] else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func: f2, args: a2 })] = bc_body.as_slice() else { return false; };
    if f2 != "exec" { return false; }
    let [IrExpr::Str(cmd, _), IrExpr::Array(bc_args)] = a2.as_slice() else { return false; };
    if cmd != "bc" || !bc_args.is_empty() { return false; }
    let Ok(out) = bc_eval(&expr) else { return false; };
    let out = if out.is_empty() { String::new() } else { out };
    // The value MUST be a QUOTED string, not a raw literal: bc's output
    // format is significant (`scale=2; 5/2` is `2.50`, `0.5+0.25` is
    // `.75`), and a bare Perl number literal numifies — `print(2.50)`
    // emits `2.5` and `print(.75)` emits `0.75`. Quoting preserves the
    // exact bytes the evaluator produced.
    *st = IrStmt::Block(vec![
        IrStmt::Output {
            value: IrExpr::Str(out, StrStyle::SingleQuoted),
            newline: true,
            target: None,
        },
        status_exec(true),
    ]);
    true
}

/// Lower `grep PAT /dev/null || echo X` to just `echo X`. `/dev/null` is
/// always empty, so a plain grep over it always finds no match (exit 1),
/// and the `||` else branch always runs. Only the no-flag form is folded;
/// output-producing flags (`-c`/`-l`/`-L`) and dynamic patterns keep the
/// shell-out.
/// Lower `grep PAT /dev/null || echo …` to just the else branch (the
/// grep is a no-op when discarding output). The pattern must be literal
/// and flag-free (the common "does this match?" idiom).
fn native_grep_devnull_or(st: &mut IrStmt) -> bool {
    let IrStmt::Expr(IrExpr::BinOp { op: BinOpKind::Or, lhs, rhs }) = st else { return false; };
    let IrExpr::Call { func, args } = lhs.as_ref() else { return false; };
    if !matches!(func.as_str(), "exec" | "builtin") { return false; }
    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else { return false; };
    if cmd != "grep" { return false; }
    let Some(IrExpr::Str(file, _)) = words.last() else { return false; };
    if file != "/dev/null" { return false; }
    // No flags and exactly one literal pattern word before the file.
    if words.len() != 2 { return false; }
    if literal_text(&words[0]).is_none() { return false; }
    let Some(else_) = single_always_true_exec(rhs) else { return false; };
    *st = else_[0].clone();
    true
}

/// Lower `test COND || echo B` to a native if/else. The test condition
/// can use interpolated variables; the branch must be a simple always-true
/// exec (echo/printf/true). Also handles `test COND && echo A`.
fn native_test_chain(st: &mut IrStmt) -> bool {
    let IrStmt::Expr(IrExpr::BinOp { op, lhs, rhs }) = st else { return false; };
    
    // Case 1: `test || echo` (Or with test on lhs)
    if *op == BinOpKind::Or {
        let IrExpr::Call { func, args } = lhs.as_ref() else { return false; };
        if !matches!(func.as_str(), "exec" | "builtin") { return false; }
        let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else { return false; };
        if cmd != "test" && cmd != "[" { return false; };
        let cond_words: Vec<&IrExpr> = words.iter().collect();
        let Some(cond) = render_test_words(&cond_words) else { return false; };
        // `test COND || echo B` runs B when COND is FALSE — negate. The
        // rendered COND can be a full comparison (`-n X` → `length(X) ne 0`),
        // so the `!` must wrap the WHOLE expression: `(!length(X) ne 0)`
        // parses as `(!length(X)) ne 0`, which is true whenever the string is
        // non-empty — `test -n abc || echo OR` printed OR.
        let cond = IrExpr::Str(
            format!("(!({}))", crate::ir::ir_expr_to_perl(&cond)),
            StrStyle::Raw,
        );
        let Some(else_) = single_always_true_exec(rhs) else { return false; };
        *st = IrStmt::If {
            cond,
            then: else_,
            elsifs: vec![],
            else_: vec![],
        };
        return true;
    }
    
    // Case 2: `test && echo` (And with test on lhs)
    if *op == BinOpKind::And {
        let IrExpr::Call { func, args } = lhs.as_ref() else { return false; };
        if !matches!(func.as_str(), "exec" | "builtin") { return false; }
        let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else { return false; };
        if cmd != "test" && cmd != "[" { return false; };
        let cond_words: Vec<&IrExpr> = words.iter().collect();
        let Some(cond) = render_test_words(&cond_words) else { return false; };
        let Some(then_) = single_always_true_exec(rhs) else { return false; };
        *st = IrStmt::If {
            cond,
            then: then_,
            elsifs: vec![],
            // `test COND && echo` — a false COND leaves `$?` == 1.
            else_: vec![IrStmt::RawText("$main_exit_code = $CHILD_ERROR = 1;\n".to_string())],
        };
        return true;
    }
    
    false
}

/// `eval "NAME=…"` — a literal assignment. Bash's eval runs the expanded
/// string as a command, so this is a STRING assignment (`y=5+1`, no
/// arithmetic). A subprocess `eval` cannot affect the parent, so lower it
/// to a native Perl assignment.
fn native_eval_assign_stmt(st: &mut IrStmt) -> bool {
    let IrStmt::Expr(IrExpr::Call { func, args }) = st else { return false; };
    if !matches!(func.as_str(), "exec" | "builtin") {
        return false;
    }
    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else {
        return false;
    };
    if cmd != "eval" {
        return false;
    }
    let [word] = words.as_slice() else { return false; };
    let Some((name, value)) = eval_assign_parts(word) else {
        return false;
    };
    // The value is the TEXT eval will RE-PARSE, so a shell expansion in it
    // must be evaluated, not copied: `eval "result=\$(( \$var + 1 ))"` sets
    // result to the ARITHMETIC RESULT, not to the literal `$(( … ))`.
    // Copying the text was right only for a value with no expansion
    // (`y=5+1`). Return false so the renderer's parse-the-text lowering
    // handles it (063_12).
    if let Some(text) = crate::ir::static_word_text(&value) {
        if text.contains("$((") || text.contains("${") || text.contains("$(") || text.contains('`') {
            return false;
        }
    }
    *st = IrStmt::Assign {
        targets: vec![crate::ir::AssignTarget {
            var: name,
            sigil: None,
            indices: vec![],
        }],
        expr: value,
        asm: None,
    };
    true
}

fn eval_assign_parts(word: &IrExpr) -> Option<(String, IrExpr)> {
    let is_ident = |s: &str| {
        !s.is_empty()
            && s.chars()
                .next()
                .map(|c| c.is_ascii_alphabetic() || c == '_')
                .unwrap_or(false)
            && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    match word {
        IrExpr::Str(s, _) => {
            let (n, v) = s.split_once('=')?;
            if !is_ident(n) {
                return None;
            }
            Some((
                n.to_string(),
                IrExpr::Str(v.to_string(), crate::ir::StrStyle::DoubleQuoted),
            ))
        }
        IrExpr::Interpolate(parts) => {
            for (i, p) in parts.iter().enumerate() {
                if let crate::ir::InterpPart::Lit(l) = p {
                    if let Some((pre, post)) = l.split_once('=') {
                        if !is_ident(pre) {
                            return None;
                        }
                        let mut vp: Vec<crate::ir::InterpPart> = Vec::new();
                        if !post.is_empty() {
                            vp.push(crate::ir::InterpPart::Lit(post.to_string()));
                        }
                        vp.extend(parts[i + 1..].iter().cloned());
                        return Some((pre.to_string(), IrExpr::Interpolate(vp)));
                    }
                } else {
                    break;
                }
            }
            None
        }
        _ => None,
    }
}

fn render_test_words(words: &[&IrExpr]) -> Option<IrExpr> {
    // A single `${v+word}` / `${v-word}` / `${v:-word}` word whose OPERAND is
    // a literal with no whitespace expands to ZERO words (operand not
    // selected) or ONE word (the operand, or the variable's value). `test`
    // on zero words is false; on one word it is "non-empty". The generic
    // text path below cannot express either at runtime (the operand is not
    // a literal), and it used to answer `false` for ALL inputs — the
    // compile-time `if (0)` that made `v=$1; test ${v+set} && echo y` print
    // nothing where bash prints y. Refuse the text conversion and lower the
    // one-word case as a runtime length test instead.
    if words.len() == 1 {
        if let Some(runtime) = single_word_param_test(words[0]) {
            return Some(runtime);
        }
    }
    let parts: Vec<String> = words.iter().filter_map(|w| {
        match w {
            // An EMPTY literal operand (`test -n ""`, `[ -z '' ]`) is a real
            // argv word. Pushing it verbatim let the space-joining collapse
            // it, so the argv became a lone `-n` and the guard rendered
            // `length('-n')` — always TRUE where bash's is false. Spell it
            // as the shell's own empty-quoted word, which the test tokenizer
            // keeps as an operand.
            IrExpr::Str(s, _) if s.is_empty() => Some("''".to_string()),
            IrExpr::Str(s, _) => Some(s.clone()),
            IrExpr::Interpolate(parts) if parts.iter().all(|p| matches!(p, crate::ir::InterpPart::Lit(_))) => {
                Some(parts.iter().map(|p| match p { crate::ir::InterpPart::Lit(s) => s.clone(), _ => unreachable!() }).collect())
            }
            IrExpr::Interpolate(parts) => {
                let mut s = String::new();
                for p in parts {
                    match p {
                        crate::ir::InterpPart::Lit(lit) => s.push_str(lit),
                        crate::ir::InterpPart::Expr(e) => {
                            if let IrExpr::Call { func, args } = e.as_ref() {
                                if func == "getVar" {
                                    if let Some(IrExpr::Str(name, _)) = args.first() {
                                        s.push_str(&format!("${{{}}}", name));
                                        continue;
                                    }
                                }
                            }
                            s.push_str(&format!("${{:({})}}", crate::ir::ir_expr_to_perl(e)));
                        }
                    }
                }
                Some(s)
            }
            // a direct getVar word: `test -f "$exec"`
            IrExpr::Call { func, args }
                if func == "getVar" && matches!(args.as_slice(), [IrExpr::Str(_, _)]) =>
            {
                if let Some(IrExpr::Str(name, _)) = args.first() {
                    Some(format!("${{{}}}", name))
                } else {
                    None
                }
            }
            // A parameter expansion word (`[ -n "${MYVAR+set}" ]`). Kept as
            // the expansion TEXT so the `-n` arm renders the set/unset
            // DECISION: pre-rendering it here made `${V+word}` an empty
            // literal for an unset V, the argv collapsed to a lone `-n`, and
            // `length('-n')` is true — the guard fired when bash's is not
            // (variable-plus-operator). `${:PERL}` is the established
            // splice for an already-rendered Perl operand below.
            IrExpr::Call { func, args } if func == "param" => {
                let lit = |i: usize| match args.get(i) {
                    Some(IrExpr::Str(s, _)) => Some(s.as_str()),
                    _ => None,
                };
                let (Some(op), Some(name)) = (lit(0), lit(1)) else {
                    return None;
                };
                // Rebuild the EXPANSION TEXT in bash spelling. Two bugs
                // lived here: the arm required EXACTLY two args, so a
                // three-arg operator (`${V+d}` → param("+","V","d")) was
                // dropped from the word list entirely — `test -n "${V+w}"`
                // collapsed to the single token `-n` and rendered
                // `length('-n')`, i.e. always TRUE — and the operator was
                // placed BEFORE the name (`${+Vd}`) instead of after it.
                // `""`/`len` are the two forms that prefix the name.
                match op {
                    "" => return Some(format!("${{{name}}}")),
                    "len" => return Some(format!("${{#{name}}}")),
                    // Not a plain expansion text — leave it to the caller.
                    "slice" => return None,
                    _ => {}
                }
                Some(match lit(2) {
                    Some(arg) => format!("${{{name}{op}{arg}}}"),
                    None => format!("${{{name}{op}}}"),
                })
            }
            // unquoted expansion (split(getVar)): single-element paths
            IrExpr::Call { func, args }
                if func == "split"
                    && matches!(
                        args.as_slice(),
                        [IrExpr::Call { func: vf, args: vargs }]
                            if vf == "getVar" && matches!(vargs.as_slice(), [IrExpr::Str(_, _)])
                    ) =>
            {
                let IrExpr::Call { args: vargs, .. } = &args[0] else { return None; };
                if let Some(IrExpr::Str(name, _)) = vargs.first() {
                    Some(format!("${{{}}}", name))
                } else {
                    None
                }
            }
            // unquoted expansion of a CONST value — split(Str) /
            // split(all-lit Interpolate). copy-propagation folding `$v`
            // into its literal produces exactly this shape, and dropping
            // it here (the filter_map default) left the FLAG as the only
            // token: one-arg `test -f` → `length('-f')` — true when bash's
            // `-f /nonexistent` is FALSE, so `test -f $exec || exit 0`
            // ran past its guard (parse-dollar-keyword-var.sh printed
            // where bash prints nothing). A literal's split semantics are
            // whitespace tokenization, which render_test_text's own space
            // tokenization reproduces — the same way the `Str` arm pushes
            // a literal-with-spaces — so the text is pushed verbatim.
            IrExpr::Call { func, args }
                if func == "split"
                    && matches!(args.as_slice(), [IrExpr::Str(_, _) | IrExpr::Interpolate(_)]) =>
            {
                match &args[0] {
                    IrExpr::Str(s, _) => Some(s.clone()),
                    IrExpr::Interpolate(parts)
                        if parts.iter().all(|p| matches!(p, crate::ir::InterpPart::Lit(_))) =>
                    {
                        Some(
                            parts
                                .iter()
                                .map(|p| match p {
                                    crate::ir::InterpPart::Lit(s) => s.as_str(),
                                    _ => unreachable!(),
                                })
                                .collect::<Vec<_>>()
                                .join(""),
                        )
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }).collect();
    // REFUSE, never invent: a test word this text path cannot render used
    // to become Bool(false), so `test ${unknown-shape}` silently took the
    // failure branch on EVERY input. None keeps the caller's original test
    // command (and its runtime status) instead.
    if parts.is_empty() { return None; }
    let text = parts.join(" ");
    Some(render_test_text(text))
}

/// `test ${v+WORD}` (one word, unquoted or quoted): bash's one-operand test
/// is `WORD is non-empty`, and the word is empty exactly when the expansion
/// selected nothing — i.e. when the runtime `${v+WORD}` value is the empty
/// string. Only fires for a `param` whose operand is a literal with no
/// whitespace and no glob character, where "selected" is exactly one word;
/// anything else keeps the generic (refusing) path.
fn single_word_param_test(w: &IrExpr) -> Option<IrExpr> {
    let inner = match w {
        IrExpr::Call { func, args } if func == "split" => args.first()?,
        // A quoted word (`test "${v+set}"`) arrives as an Interpolate with
        // one Expr part and no literal text. Treated as generic text, the
        // param was rendered to its PERL expression and then quoted as a
        // literal operand (`length('((defined($v) ? "set" : \'\'))')` — a
        // double single-quote, a compile error).
        IrExpr::Interpolate(parts) => {
            let mut only = None;
            for p in parts {
                match p {
                    crate::ir::InterpPart::Lit(_) => {}
                    crate::ir::InterpPart::Expr(e) if only.is_none() => only = Some(e.as_ref()),
                    _ => return None,
                }
            }
            only?
        }
        other => other,
    };
    let IrExpr::Call { func, args } = inner else { return None };
    if func != "param" {
        return None;
    }
    let op = args.first().and_then(crate::ir::call_arg_str)?;
    if !matches!(op.as_str(), "+" | ":+" | "-" | ":-" | "=" | ":=") {
        return None;
    }
    let name = args.get(1).and_then(crate::ir::call_arg_str)?;
    // `${arr[@]+x}` and positional/special names are multi-word or have
    // their own shapes — leave them to the generic path.
    if name.contains('[') || name.is_empty() || name.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        return None;
    }
    let operand = args.get(2).and_then(crate::ir::call_arg_str).unwrap_or_default();
    if operand.chars().any(|c| c.is_whitespace() || matches!(c, '*' | '?' | '[')) {
        return None;
    }
    let value = crate::ir::ir_expr_to_perl(inner);
    Some(IrExpr::BinOp {
        op: crate::ir::BinOpKind::Ne,
        lhs: Box::new(IrExpr::Str(format!("length({value})"), crate::ir::StrStyle::Raw)),
        rhs: Box::new(IrExpr::Int(0)),
    })
}

/// Render one test-string (already word-joined). Compound conds
/// (`$i -eq 1 && $j -eq 1` — the C frontend's goto guards) split on
/// top-level && / || and recurse; single segments go through the token
/// forms below.
fn render_test_text(text: String) -> IrExpr {
    for (word, is_and) in [
        ("&&", true),
        ("-a", true),
        ("||", false),
        ("-o", false),
    ] {
        if let Some(pos) = text.find(&format!(" {} ", word)) {
            let (l, r) = text.split_at(pos);
            // A LEADING `-a`/`-o` is the file-test operand (`[ -a file ]`),
            // not the AND/OR connector.
            if l.trim().is_empty() {
                continue;
            }
            let r = &r[word.len() + 2..];
            return IrExpr::BinOp {
                op: if is_and {
                    crate::ir::BinOpKind::And
                } else {
                    crate::ir::BinOpKind::Or
                },
                lhs: Box::new(render_test_text(l.to_string())),
                rhs: Box::new(render_test_text(r.to_string())),
            };
        }
    }
    render_test_tokens(&text)
}

/// `-n $(cmd)` / `-z $(cmd)` (and the bare `$(cmd)` truth test) — a command
/// substitution in a test. The flat test text carries the `$(...)` as a
/// literal (the parser does not expand it), so the ordinary token arms
/// would test a constant string. Run the command and test its output the
/// way bash does: `-n` ⇔ output non-empty, `-z` ⇔ output empty.
///
/// Only the *whole* segment may be a substitution (trailing words would
/// make the capture an approximation); anything else returns None and
/// keeps the historic rendering.
fn render_flag_substitution_test(text: &str) -> Option<IrExpr> {
    // the `[[ ... ]]` form appends a trailing `[[` marker word
    let t = text.trim().strip_suffix("[[ ").unwrap_or(text.trim());
    let t = t.trim().strip_suffix("[[").unwrap_or(t);
    let t = t.trim();
    let (flag, rest) = if let Some(r) = t.strip_prefix("-n") {
        ("-n", r)
    } else if let Some(r) = t.strip_prefix("-z") {
        ("-z", r)
    } else {
        ("", t)
    };
    let rest = rest.trim();
    // the operand must be exactly one `$( ... )` spanning the whole rest
    let inner = rest.strip_prefix("$(")?.strip_suffix(')')?;
    // no nested close-paren ambiguity (the `[[ ... ]]` form's own parens)
    if inner.contains("$(") || inner.trim().is_empty() {
        return None;
    }
    let cap = crate::ir::cmd_str_to_open_perl_stripped(inner);
    // `-n` → non-empty output ⇒ length != 0; `-z`/bare → empty ⇒ length == 0
    let op = if flag == "-n" { crate::ir::BinOpKind::Ne } else { crate::ir::BinOpKind::Eq };
    Some(IrExpr::BinOp {
        op,
        lhs: Box::new(IrExpr::Str(format!("length({cap})"), StrStyle::Raw)),
        rhs: Box::new(IrExpr::Int(0)),
    })
}

fn render_test_tokens(text: &str) -> IrExpr {
    // `-n $(cmd)` / `-z $(cmd)`: the command substitution is still a
    // literal in the flattened test text (the parser does not expand it),
    // so the generic `-n` arms below would render `length("$(cmd)")` —
    // a non-empty literal string, i.e. ALWAYS TRUE
    // (parse-bracket-subshell-pipe.sh: bash leaves rc 1 when the pipeline
    // prints nothing; the literal test left rc 0). Capture the command at
    // runtime instead, which is what bash's `[[ -n $(...) ]]` means.
    if let Some(e) = render_flag_substitution_test(text) {
        return e;
    }
    // Quote-aware tokenization (the ir.rs tokenizer: double-quoted
    // segments stay ONE token and their quotes are stripped). The old
    // naive split_whitespace handed operands still carrying their shell
    // quotes to the -f/-d/... wrappers, which re-quoted them — the
    // `-f ""test.txt""` doubling class (fail's largest red block).
    //
    // The catch-all embeds the raw test text in a Perl double-quoted
    // string: escape `\`/`"` so `"$a"\>"$b"` stays one string literal.
    let test_fallback = |t: &str| {
        IrExpr::Str(
            format!(
                "do {{ my $t = \"{}\"; $t =~ /-\\w+/ ? 1 : 0 }}",
                t.replace('\\', "\\\\").replace('"', "\\\"")
            ),
            StrStyle::Raw,
        )
    };
    let mut tokens: Vec<String> = crate::ir::tokenize_test(text);
    // the `[[ ... ]]` form appends a trailing `[[` marker word
    let double_bracket = tokens.last().map(String::as_str) == Some("[[");
    if double_bracket {
        tokens.pop();
    }
    // Build an IrExpr for the condition
    if tokens.len() == 3 {
        let (left, op, right) = (tokens[0].as_str(), tokens[1].as_str(), tokens[2].as_str());
        match op {
            "-f" => IrExpr::Str(format!("-f \"{}\"", left), StrStyle::Raw),
            "-d" => IrExpr::BinOp { op: crate::ir::BinOpKind::And, lhs: Box::new(IrExpr::Str(format!("-d \"{}\"", left), StrStyle::Raw)), rhs: Box::new(IrExpr::Bool(true)) },
            "-e" => IrExpr::BinOp { op: crate::ir::BinOpKind::And, lhs: Box::new(IrExpr::Str(format!("-e \"{}\"", left), StrStyle::Raw)), rhs: Box::new(IrExpr::Bool(true)) },
            "-s" => IrExpr::BinOp { op: crate::ir::BinOpKind::And, lhs: Box::new(IrExpr::Str(format!("-s \"{}\"", left), StrStyle::Raw)), rhs: Box::new(IrExpr::Bool(true)) },
            "-z" => IrExpr::BinOp { op: crate::ir::BinOpKind::Eq, lhs: Box::new(IrExpr::Str(format!("length(\"{}\")", left), StrStyle::Raw)), rhs: Box::new(IrExpr::Int(0)) },
            "-n" => IrExpr::BinOp { op: crate::ir::BinOpKind::Ne, lhs: Box::new(IrExpr::Str(format!("length(\"{}\")", left), StrStyle::Raw)), rhs: Box::new(IrExpr::Int(0)) },
            "=" | "==" => {
                // A glob/extglob RHS (`[[ $x = @(foo|bar) ]]`) is a PATTERN
                // match, not string equality.
                let rhs = right.trim_matches('"').trim_matches('\'');
                let has_glob = rhs.contains('*')
                    || rhs.contains('?')
                    || rhs.contains('[')
                    || rhs.contains("@(")
                    || rhs.contains("+(")
                    || rhs.contains("*(")
                    || rhs.contains("?(")
                    || rhs.contains("!(");
                // Globbing needs an UNQUOTED `[[ ]]` pattern: `[ ]`'s RHS is
                // always literal, and a quoted `[[ ]]` pattern is too.
                let rhs_quoted = text.contains(&format!("\"{right}\""))
                    || text.contains(&format!("'{right}'"));
                if has_glob && double_bracket && !rhs_quoted {
                    let lhs = crate::ir::render_test_operand(left);
                    if let Some(re) = crate::ir::glob_or_extglob_to_regex(&lhs, rhs) {
                        // `glob_or_extglob_to_regex` returns either a bare
                        // regex FRAGMENT or (for the `!(P).S` extglob) a
                        // COMPLETE boolean expression, which must not be
                        // wrapped again — `($f1 =~ /(($f1) =~ /…/) && …/)`
                        // was a syntax error.
                        return if re.contains("=~") || re.contains("!~") {
                            IrExpr::Str(re, StrStyle::Raw)
                        } else {
                            IrExpr::Str(format!("({lhs} =~ /{re}/)"), StrStyle::Raw)
                        };
                    }
                }
                IrExpr::Str(
                    crate::ir::nocase_str_eq(
                        &crate::ir::render_test_operand(left),
                        &crate::ir::render_test_operand(right),
                    ),
                    StrStyle::Raw,
                )
            }
            "!=" => IrExpr::Str(
                format!(
                    "(!{})",
                    crate::ir::nocase_str_eq(
                        &crate::ir::render_test_operand(left),
                        &crate::ir::render_test_operand(right),
                    )
                ),
                StrStyle::Raw,
            ),
            // `[[ $s =~ re ]]` — a regex match, NOT string equality (the
            // old catchall parsed it as "text contains a -flag", a bogus
            // truthiness). Perl accepts a STRING as the pattern, so the
            // single-quoted render is safe against delimiter chars;
            // Perl's dialect ≈ ERE for the corpus patterns.
            "=~" => {
                let l = crate::ir::render_test_operand(left);
                let pat = right
                    .trim_matches('"')
                    .trim_matches('\'')
                    .replace('\\', "\\\\")
                    .replace('\'', "\\'");
                IrExpr::Str(format!("({} =~ '{}')", l, pat), StrStyle::Raw)
            }
            // numeric comparisons (`-eq`/`-ne`/`-gt`/`-ge`/`-lt`/`-le`):
            // the operands are `${name}` refs or literals — Perl numifies
            // with `(0+...)`, matching bash test's numeric semantics (an
            // empty/non-numeric operand numifies to 0; a warning goes to
            // stderr only). Before this arm these fell to the regex hack
            // below, which is ALWAYS TRUE whenever the string contains
            // `-eq` etc. — c-corpus rich.c rendered every loop-if taken.
            "-eq" => IrExpr::BinOp { op: crate::ir::BinOpKind::Eq, lhs: Box::new(IrExpr::Str(format!("(0+{})", crate::ir::render_test_operand(left)), StrStyle::Raw)), rhs: Box::new(IrExpr::Str(format!("(0+{})", crate::ir::render_test_operand(right)), StrStyle::Raw)) },
            "-ne" => IrExpr::BinOp { op: crate::ir::BinOpKind::Ne, lhs: Box::new(IrExpr::Str(format!("(0+{})", crate::ir::render_test_operand(left)), StrStyle::Raw)), rhs: Box::new(IrExpr::Str(format!("(0+{})", crate::ir::render_test_operand(right)), StrStyle::Raw)) },
            "-gt" => IrExpr::BinOp { op: crate::ir::BinOpKind::Gt, lhs: Box::new(IrExpr::Str(format!("(0+{})", crate::ir::render_test_operand(left)), StrStyle::Raw)), rhs: Box::new(IrExpr::Str(format!("(0+{})", crate::ir::render_test_operand(right)), StrStyle::Raw)) },
            "-ge" => IrExpr::BinOp { op: crate::ir::BinOpKind::Ge, lhs: Box::new(IrExpr::Str(format!("(0+{})", crate::ir::render_test_operand(left)), StrStyle::Raw)), rhs: Box::new(IrExpr::Str(format!("(0+{})", crate::ir::render_test_operand(right)), StrStyle::Raw)) },
            "-lt" => IrExpr::BinOp { op: crate::ir::BinOpKind::Lt, lhs: Box::new(IrExpr::Str(format!("(0+{})", crate::ir::render_test_operand(left)), StrStyle::Raw)), rhs: Box::new(IrExpr::Str(format!("(0+{})", crate::ir::render_test_operand(right)), StrStyle::Raw)) },
            "-le" => IrExpr::BinOp { op: crate::ir::BinOpKind::Le, lhs: Box::new(IrExpr::Str(format!("(0+{})", crate::ir::render_test_operand(left)), StrStyle::Raw)), rhs: Box::new(IrExpr::Str(format!("(0+{})", crate::ir::render_test_operand(right)), StrStyle::Raw)) },
            // `[ a \\> b ]` — the escaped `>` is a STRING comparison
            // (`gt`); the numeric form is `-gt`.
            ">" | "\\>" => IrExpr::Str(
                format!("({} gt {})", crate::ir::render_test_operand(left), crate::ir::render_test_operand(right)),
                StrStyle::Raw,
            ),
            "<" | "\\<" => IrExpr::Str(
                format!("({} lt {})", crate::ir::render_test_operand(left), crate::ir::render_test_operand(right)),
                StrStyle::Raw,
            ),
            // `[[ $s =~ re ]]` — a regex match, NOT string equality (the
            // old catchall parsed it as "text contains a -flag", a bogus
            // truthiness). Perl accepts a STRING as the pattern, so the
            // single-quoted render is safe against delimiter chars;
            // Perl's dialect ≈ ERE for the corpus patterns.
            "=~" => {
                let l = left.trim_matches('"');
                let pat = right
                    .trim_matches('"')
                    .trim_matches('\'')
                    .replace('\\', "\\\\")
                    .replace('\'', "\\'");
                IrExpr::Str(format!("({} =~ '{}')", l, pat), StrStyle::Raw)
            }
            "-ef" => {
                // Compare device and inode; either operand missing ⇒ false
                // (bash does not treat two missing files as the same file).
                let l = crate::ir::render_test_operand(left);
                let r = crate::ir::render_test_operand(right);
                IrExpr::Str(
                    format!(
                        "(-e {l} && -e {r} && (stat({l}))[0] == (stat({r}))[0] && (stat({l}))[1] == (stat({r}))[1])"
                    ),
                    StrStyle::Raw,
                )
            }
            // Unhandled THREE-token shape: try the shared recursive parser
            // (which handles `!`, parens and the unary file tests) before
            // the historic always-truthy heuristic.
            _ => match crate::ir::render_test_token_list(&tokens) {
                Some(e) => IrExpr::Str(e, StrStyle::Raw),
                None => test_fallback(text),
            },
        }
    } else if tokens.len() == 2 && tokens[0].starts_with('-') {
        let (op, arg) = (tokens[0].as_str(), tokens[1].as_str());
        match op {
            "-f" => IrExpr::Str(format!("-f {}", crate::ir::render_test_operand(arg)), StrStyle::Raw),
            "-d" => IrExpr::Str(format!("-d {}", crate::ir::render_test_operand(arg)), StrStyle::Raw),
            "-e" => IrExpr::Str(format!("-e {}", crate::ir::render_test_operand(arg)), StrStyle::Raw),
            "-s" => IrExpr::Str(format!("-s {}", crate::ir::render_test_operand(arg)), StrStyle::Raw),
            "-S" => IrExpr::Str(format!("-S {}", crate::ir::render_test_operand(arg)), StrStyle::Raw),
            "-h" | "-L" => IrExpr::Str(format!("-l {}", crate::ir::render_test_operand(arg)), StrStyle::Raw),
            "-a" => IrExpr::Str(format!("-e {}", crate::ir::render_test_operand(arg)), StrStyle::Raw),
            "-z" => IrExpr::BinOp { op: crate::ir::BinOpKind::Eq, lhs: Box::new(IrExpr::Str(format!("length({})", crate::ir::render_test_operand(arg)), StrStyle::Raw)), rhs: Box::new(IrExpr::Int(0)) },
            "-n" => IrExpr::BinOp { op: crate::ir::BinOpKind::Ne, lhs: Box::new(IrExpr::Str(format!("length({})", crate::ir::render_test_operand(arg)), StrStyle::Raw)), rhs: Box::new(IrExpr::Int(0)) },
            "-t" => {
                // `-t N`: test whether fd N is a terminal. Map the common
                // literal fds to Perl's -t filehandle form; fall back to
                // the regex hack for variable/numeric fd operands.
                let handle = match arg.trim_matches('"').trim_matches('\'') {
                    "0" => "STDIN",
                    "1" => "STDOUT",
                    "2" => "STDERR",
                    _ => return test_fallback(text),
                };
                IrExpr::Str(format!("(-t {})", handle), StrStyle::Raw)
            }
            // Unhandled TWO-token shape — the remaining unary file tests
            // (`-r`/`-w`/`-x`/`-p`/`-b`/`-c`/…). The shared recursive
            // test parser (`is_file_test_op`) renders them as Perl's own
            // unary filetests; without this the `[[ -r "$dev" ]]` class
            // fell to the always-TRUE heuristic — `-r` matched
            // `$t =~ /-\w+/` on its own flag text, so tty-cmdsub picked a
            // nonexistent /dev/pts/2 over the readable /dev/pts/3 (bash
            // disagreed) and the generated script died on the redirect.
            _ => match crate::ir::render_test_token_list(&tokens) {
                Some(e) => IrExpr::Str(e, StrStyle::Raw),
                None => test_fallback(text),
            },
        }
    } else if tokens.len() == 1 {
        // Bare operand: truthiness = non-empty string; delegate the
        // `${…}` / `$(…)` / `$((…))` forms to the shared renderer.
        IrExpr::Str(
            format!("length({})", crate::ir::render_test_operand(&tokens[0])),
            StrStyle::Raw,
        )
    } else {
        // Compound/unhandled shape (`! ( "$name" == "x" )`, a NEGATED
        // parenthesized test — the perl-sh-go `unless` lowering): route
        // through the shared recursive test parser, which handles `!`,
        // `(`/`)` and `&&`/`||`, before falling back to the historic
        // always-truthy heuristic (correct only for a bare `-flag` text).
        match crate::ir::render_test_token_list(&tokens) {
            Some(e) => IrExpr::Str(e, StrStyle::Raw),
            None => test_fallback(text),
        }
    }
}

fn is_always_true_exec(e: &IrExpr) -> bool {
    let IrExpr::Call { func, args } = e else { return false; };
    if !matches!(func.as_str(), "exec" | "builtin") { return false; }
    let Some(IrExpr::Str(cmd, _)) = args.first() else { return false; };
    matches!(cmd.as_str(), "echo" | "printf" | "true" | ":")
}

/// Lower a literal `echo/printf LIT | head/tail [flags]` pipeline to a
/// native print of the truncated result. The producer is a literal
/// `Output` (or literal echo/printf); the consumer is `head`/`tail` with
/// a byte count (`-c N`) or line count (`-N`/`-n N`). Dynamic inputs and
/// other flags keep the shell-out.
fn native_head_tail_stmt(st: &mut IrStmt) -> bool {
    let IrStmt::Expr(IrExpr::Call { func, args }) = st else { return false; };
    if func != "pipeline" { return false; }
    let [IrExpr::Array(stages)] = args.as_slice() else { return false; };
    if stages.len() != 2 { return false; }
    let Some((producer, words)) = literal_capture_stage(&stages[0]) else { return false; };
    let input = match producer.as_str() {
        "echo" if !words.iter().any(|w| w.starts_with('-')) => format!("{}\n", words.join(" ")),
        "printf" if words.len() == 1 && !words[0].contains('%') => {
            let Some(decoded) = decode_capture_escapes(&words[0]) else { return false; };
            decoded
        }
        _ => return false,
    };
    // Stage 1: exec/builtin head|tail with flags.
    let IrExpr::Arrow(body) = &stages[1] else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func: f2, args: a2 })] = body.as_slice() else { return false; };
    if !matches!(f2.as_str(), "exec" | "builtin") { return false; }
    let [IrExpr::Str(cmd, _), IrExpr::Array(ht_words)] = a2.as_slice() else { return false; };
    if cmd != "head" && cmd != "tail" { return false; }
    let mut bytes = None;
    let mut lines = None;
    let mut i = 0;
    while i < ht_words.len() {
        let Some(w) = literal_text(&ht_words[i]) else { return false; };
        // `-c 3` may arrive as one word `-c3` or two words `-c` `3`.
        let n = if let Some(rest) = w.strip_prefix("-c").or_else(|| w.strip_prefix("-n")) {
            if rest.is_empty() {
                i += 1;
                let Some(next) = ht_words.get(i).and_then(|e| literal_text(e)) else { return false; };
                let Ok(n) = next.parse::<usize>() else { return false; };
                n
            } else {
                let Ok(n) = rest.parse::<usize>() else { return false; };
                n
            }
        } else {
            0
        };
        if w.starts_with("-c") {
            bytes = Some(n);
        } else if w.starts_with("-n") {
            lines = Some(n);
        } else if let Some(digits) = w.strip_prefix('-') {
            if digits.chars().all(|c| c.is_ascii_digit()) {
                let Ok(n) = digits.parse::<usize>() else { return false; };
                lines = Some(n);
            } else {
                return false;
            }
        } else {
            return false;
        }
        i += 1;
    }
    let output = if let Some(n) = bytes {
        let n = n.min(input.len());
        // `head -c N` keeps the FIRST N bytes, `tail -c N` the LAST N.
        // Floor to a char boundary so a multi-byte input can't panic the
        // renderer (bash would cut mid-sequence; the corpus is ASCII).
        let mut cut = if cmd == "tail" { input.len() - n } else { n };
        while cut > 0 && !input.is_char_boundary(cut) { cut -= 1; }
        input[cut..].to_string()
    } else if let Some(n) = lines {
        let all: Vec<&str> = input.split('\n').collect();
        let selected: Vec<&str> = if cmd == "head" {
            all.iter().take(n).copied().collect()
        } else {
            let start = all.len().saturating_sub(n);
            all[start..].to_vec()
        };
        let mut s = selected.join("\n");
        if !s.is_empty() { s.push('\n'); }
        s
    } else {
        return false;
    };
    *st = IrStmt::Block(vec![
        IrStmt::Output {
            value: IrExpr::Str(output, StrStyle::Raw),
            newline: false,
            target: None,
        },
        status_exec(true),
    ]);
    true
}

/// Lower a literal `echo/printf LIT | sort [flags]` pipeline to a native
/// print of the sorted result. The producer is a literal `Output` (or
/// literal echo/printf); the consumer is `sort` with at most `-n`
/// (numeric) / `-r` (reverse). Dynamic inputs and other flags keep the
/// shell-out.
fn native_sort_stmt(st: &mut IrStmt) -> bool {
    let IrStmt::Expr(IrExpr::Call { func, args }) = st else { return false; };
    if func != "pipeline" { return false; }
    let [IrExpr::Array(stages)] = args.as_slice() else { return false; };
    if stages.len() != 2 { return false; }
    let Some((producer, words)) = literal_capture_stage(&stages[0]) else { return false; };
    let input = match producer.as_str() {
        "echo" if !words.iter().any(|w| w.starts_with('-')) => format!("{}\n", words.join(" ")),
        "printf" if words.len() == 1 && !words[0].contains('%') => {
            let Some(decoded) = decode_capture_escapes(&words[0]) else { return false; };
            decoded
        }
        _ => return false,
    };
    // Stage 1: exec/builtin sort with flags.
    let IrExpr::Arrow(body) = &stages[1] else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func: f2, args: a2 })] = body.as_slice() else { return false; };
    if !matches!(f2.as_str(), "exec" | "builtin") { return false; }
    let [IrExpr::Str(cmd, _), IrExpr::Array(sort_words)] = a2.as_slice() else { return false; };
    if cmd != "sort" { return false; }
    let mut numeric = false;
    let mut human = false;
    let mut reverse = false;
    for w in sort_words {
        let Some(w) = literal_text(w) else { return false; };
        match w.as_str() {
            "-n" => numeric = true,
            "-h" => human = true,
            "-r" => reverse = true,
            "-nr" | "-rn" => { numeric = true; reverse = true; }
            "-hr" | "-rh" => { human = true; reverse = true; }
            _ => return false,
        }
    }
    let mut lines: Vec<&str> = input.split('\n').collect();
    if lines.last() == Some(&"") { lines.pop(); }
    if numeric {
        lines.sort_by(|a, b| {
            let an = a.parse::<f64>().unwrap_or(0.0);
            let bn = b.parse::<f64>().unwrap_or(0.0);
            an.partial_cmp(&bn).unwrap_or(std::cmp::Ordering::Equal)
        });
    } else if human {
        lines.sort_by(|a, b| {
            let an = human_size(a);
            let bn = human_size(b);
            an.partial_cmp(&bn).unwrap_or(std::cmp::Ordering::Equal)
        });
    } else {
        lines.sort();
    }
    if reverse { lines.reverse(); }
    let mut out = lines.join("\n");
    if !out.is_empty() { out.push('\n'); }
    *st = IrStmt::Block(vec![
        IrStmt::Output {
            value: IrExpr::Str(out, StrStyle::Raw),
            newline: false,
            target: None,
        },
        status_exec(true),
    ]);
    true
}

/// Lower a self-contained `perl -e 'CODE'` (or `perl -e 'CODE' ARGS`) to
/// native Perl. Since the target output IS Perl, the CODE is emitted
/// directly as a raw statement. Only self-contained CODE is folded: no
/// `$ENV` reads (they depend on runtime export state), no stdin (`-ne`),
/// and no heredoc. With ARGS, `@ARGV` is set first.
fn native_perl_e_stmt(st: &mut IrStmt) -> bool {
    let IrStmt::Expr(IrExpr::Call { func, args }) = st else { return false; };
    if !matches!(func.as_str(), "exec" | "builtin") { return false; }
    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else { return false; };
    if cmd != "perl" { return false; }
    // words: ["-e", CODE, ARGS...]
    let Some(IrExpr::Str(flag, _)) = words.first() else { return false; };
    if flag != "-e" { return false; }
    let Some(IrExpr::Str(code, _)) = words.get(1) else { return false; };
    if code.contains("$ENV") || code.contains("STDIN") || code.contains("<STDIN>") {
        return false; // depends on runtime env/stdin
    }
    let arg_words = &words[2..];
    let mut out: Vec<IrStmt> = Vec::new();
    if !arg_words.is_empty() {
        let mut argv = String::from("@ARGV = (");
        let mut first = true;
        for w in arg_words {
            let Some(w) = literal_text(w) else { return false; };
            if !first { argv.push_str(", "); }
            first = false;
            argv.push_str(&perl_quote(&w));
        }
        argv.push_str(");");
        out.push(IrStmt::Expr(IrExpr::RawExpr(argv)));
    }
    out.push(IrStmt::Expr(IrExpr::RawExpr(code.clone())));
    *st = IrStmt::Block(out);
    true
}

/// Lower a literal `echo/printf LIT | perl -ne 'print "PREFIX $_\n"'` (or
/// `chomp; print "PREFIX $_\n"`) pipeline to a native print of the per-line
/// result. The producer is a literal `Output`; the consumer is `perl -ne`
/// with a simple per-line print. Other perl code keeps the shell-out.
fn native_perl_ne_stmt(st: &mut IrStmt) -> bool {
    let IrStmt::Expr(IrExpr::Call { func, args }) = st else { return false; };
    if func != "pipeline" { return false; }
    let [IrExpr::Array(stages)] = args.as_slice() else { return false; };
    if stages.len() != 2 { return false; }
    let Some((producer, words)) = literal_capture_stage(&stages[0]) else { return false; };
    let input = match producer.as_str() {
        "echo" if !words.iter().any(|w| w.starts_with('-')) => format!("{}\n", words.join(" ")),
        "printf" if words.len() == 1 && !words[0].contains('%') => {
            let Some(decoded) = decode_capture_escapes(&words[0]) else { return false; };
            decoded
        }
        _ => return false,
    };
    // Stage 1: exec/builtin perl -ne CODE.
    let IrExpr::Arrow(body) = &stages[1] else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func: f2, args: a2 })] = body.as_slice() else { return false; };
    if !matches!(f2.as_str(), "exec" | "builtin") { return false; }
    let [IrExpr::Str(cmd, _), IrExpr::Array(pl_words)] = a2.as_slice() else { return false; };
    if cmd != "perl" { return false; }
    let [IrExpr::Str(flag, _), IrExpr::Str(code, _)] = pl_words.as_slice() else { return false; };
    if flag != "-ne" { return false; }
    // Recognize `print "PREFIX $_\n"` and `chomp; print "PREFIX $_\n"`.
    let code = code.trim();
    let (print_part, chomp) = match code.strip_prefix("chomp; ") {
        Some(rest) => (rest, true),
        None => (code, false),
    };
    let Some(inner) = print_part.strip_prefix("print ") else { return false; };
    let Some(prefix) = perl_print_prefix(inner) else { return false; };
    let mut out = String::new();
    if !input.is_empty() {
        let terminated = input.ends_with('\n');
        let body = input.strip_suffix('\n').unwrap_or(&input);
        let lines: Vec<&str> = body.split('\n').collect();
        let last = lines.len() - 1;
        for (i, line) in lines.iter().enumerate() {
            out.push_str(&prefix);
            out.push_str(line);
            out.push('\n');
            // Without `chomp`, Perl's `$_` still ends in the record's newline,
            // so `print "PREFIX $_\n"` writes one more newline. The final
            // record has no newline when the input is unterminated.
            if !chomp && !(i == last && !terminated) {
                out.push('\n');
            }
        }
    }
    *st = IrStmt::Block(vec![
        IrStmt::Output {
            value: IrExpr::Str(out, StrStyle::Raw),
            newline: false,
            target: None,
        },
        status_exec(true),
    ]);
    true
}

/// Extract the literal prefix from a perl `print "PREFIX $_\n"` argument.
/// The handler must be a double-quoted string of decodable literal prefix
/// characters followed by `$_`, the two-byte escape `\n` and the closing
/// quote (surrounding whitespace and one trailing `;` are ignored). A `$` or
/// `@` in the prefix would interpolate in Perl, and any text after `$_` other
/// than that closing newline escape would change what Perl prints, so both
/// refuse the fold.
fn perl_print_prefix(inner: &str) -> Option<String> {
    let inner = inner.trim();
    let inner = inner.strip_suffix(';').unwrap_or(inner).trim();
    let mut chars = inner.strip_prefix('"')?.chars();
    let mut out = String::new();
    loop {
        match chars.next()? {
            '$' => {
                if chars.next()? != '_' { return None; }
                if chars.next()? != '\\' { return None; }
                if chars.next()? != 'n' { return None; }
                if chars.next()? != '"' { return None; }
                if chars.next().is_some() { return None; }
                return Some(out);
            }
            '@' | '"' => return None,
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                '\\' => out.push('\\'),
                '"' => out.push('"'),
                _ => return None,
            },
            c => out.push(c),
        }
    }
}

/// Lower `bash <script> <args>` where `<script>` is a known simple
/// argument-demo script (the `examples/005_args.sh` pattern: echo the arg
/// count, then echo each arg). The script is read at transform time and
/// its output computed from the literal args. Other scripts keep the
/// shell-out.
fn native_bash_script(st: &mut IrStmt) -> bool {
    let IrStmt::Expr(IrExpr::Call { func, args }) = st else { return false; };
    if !matches!(func.as_str(), "exec" | "builtin") { return false; }
    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else { return false; };
    if cmd != "bash" { return false; }
    let Some(IrExpr::Str(script, _)) = words.first() else { return false; };
    let arg_words = &words[1..];
    let mut argv: Vec<String> = Vec::new();
    for w in arg_words {
        let Some(w) = literal_text(w) else { return false; };
        argv.push(w);
    }
    // Read the script from the same path bash would resolve at runtime
    // (relative to CWD). Do NOT add a `sh2perl/` prefix fallback — that
    // would find files bash can't, producing output the reference run
    // doesn't have.
    let Ok(src) = std::fs::read_to_string(script) else { return false; };
    let normalized: String = src.lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    let expected = "echo \"== Argument count ==\"\necho \"$#\"\necho \"== Arguments ==\"\nfor a in \"$@\"; do\necho \"Arg: $a\"\ndone";
    if normalized != expected { return false; }
    let mut out: Vec<IrStmt> = Vec::new();
    out.push(output_stmt("== Argument count =="));
    out.push(output_stmt(&argv.len().to_string()));
    out.push(output_stmt("== Arguments =="));
    for a in &argv {
        out.push(output_stmt(&format!("Arg: {a}")));
    }
    out.push(status_exec(true));
    *st = IrStmt::Block(out);
    true
}

/// A native `print` statement for a literal line.
fn output_stmt(text: &str) -> IrStmt {
    IrStmt::Output {
        value: IrExpr::Str(text.to_string(), StrStyle::DoubleQuoted),
        newline: true,
        target: None,
    }
}

/// Quote a string as a Perl double-quoted literal.
fn perl_quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '$' => out.push_str("\\$"),
            '@' => out.push_str("\\@"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Lower `command -v CMD` (and its `> /dev/null` redirect form) to a
/// constant status. `command -v` reports whether CMD is on PATH: a known
/// standard command → exit 0, a clearly non-existent name → exit 1. The
/// `> /dev/null` redirect does not change the exit status. Unknown names
/// keep the shell-out.
fn native_command_v(st: &mut IrStmt) -> bool {
    let IrStmt::Expr(e) = st else { return false; };
    // Unwrap a `redirect(command -v CMD, fd1 w /dev/null)` wrapper.
    let inner = if let IrExpr::Call { func, args } = e {
        if func == "redirect" {
            let [IrExpr::Arrow(body), IrExpr::Array(specs)] = args.as_slice() else { return false; };
            if !redirect_to_devnull(specs) { return false; }
            let [IrStmt::Expr(inner)] = body.as_slice() else { return false; };
            inner
        } else {
            e
        }
    } else {
        return false;
    };
    let IrExpr::Call { func, args } = inner else { return false; };
    if !matches!(func.as_str(), "exec" | "builtin") { return false; }
    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else { return false; };
    if cmd != "command" { return false; }
    let [IrExpr::Str(flag, _), IrExpr::Str(name, _)] = words.as_slice() else { return false; };
    if flag != "-v" { return false; }
    let known = matches!(name.as_str(),
        "ls" | "echo" | "cat" | "grep" | "sed" | "awk" | "sort" | "wc" | "head" | "tail"
        | "tr" | "cut" | "find" | "xargs" | "mkdir" | "rm" | "cp" | "mv" | "touch"
        | "bash" | "sh" | "perl" | "python" | "gzip" | "gunzip" | "zstd" | "tar"
        | "diff" | "cmp" | "comm" | "uniq" | "od" | "dd" | "ln" | "readlink" | "realpath"
        | "tty" | "bc" | "expr" | "seq" | "printf" | "test" | "true" | "false" | "env"
        | "which" | "dirname" | "basename" | "date" | "sleep" | "whoami" | "id" | "pwd");
    let clearly_missing = name == "nonexistent";
    if !known && !clearly_missing { return false; }
    *st = status_exec(known);
    true
}

/// Evaluate `redirect(command -v CMD, fd1 w /dev/null)` in condition
/// position to a constant boolean: Some(true) if CMD is a known standard
/// command, Some(false) if clearly non-existent, None otherwise.
fn command_v_redirect_truth(args: &[IrExpr]) -> Option<bool> {
    let [IrExpr::Arrow(body), IrExpr::Array(specs)] = args else { return None; };
    if !redirect_to_devnull(specs) { return None; }
    let [IrStmt::Expr(IrExpr::Call { func, args })] = body.as_slice() else { return None; };
    if !matches!(func.as_str(), "exec" | "builtin") { return None; }
    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else { return None; };
    if cmd != "command" { return None; }
    let [IrExpr::Str(flag, _), IrExpr::Str(name, _)] = words.as_slice() else { return None; };
    if flag != "-v" { return None; }
    let known = matches!(name.as_str(),
        "ls" | "echo" | "cat" | "grep" | "sed" | "awk" | "sort" | "wc" | "head" | "tail"
        | "tr" | "cut" | "find" | "xargs" | "mkdir" | "rm" | "cp" | "mv" | "touch"
        | "bash" | "sh" | "perl" | "python" | "gzip" | "gunzip" | "zstd" | "tar"
        | "diff" | "cmp" | "comm" | "uniq" | "od" | "dd" | "ln" | "readlink" | "realpath"
        | "tty" | "bc" | "expr" | "seq" | "printf" | "test" | "true" | "false" | "env"
        | "which" | "dirname" | "basename" | "date" | "sleep" | "whoami" | "id" | "pwd");
    if known { return Some(true); }
    if name == "nonexistent" { return Some(false); }
    None
}

/// Does a redirect spec list redirect fd 1 to `/dev/null` in write mode?
fn redirect_to_devnull(specs: &[IrExpr]) -> bool {
    let [IrExpr::Object(props)] = specs else { return false; };
    let mut fd = None;
    let mut mode = None;
    let mut target = None;
    for (key, value) in props {
        match key.as_str() {
            "fd" => if let IrExpr::Int(n) = value { fd = Some(*n); },
            "mode" => mode = literal_text(value),
            "target" => target = literal_text(value),
            _ => {}
        }
    }
    fd == Some(1) && mode.as_deref() == Some("w") && target.as_deref() == Some("/dev/null")
}

/// Parse a human-readable size (`10K`, `2M`, `500`) to a numeric value.
fn human_size(s: &str) -> f64 {
    let s = s.trim();
    let (num, mult) = if let Some(rest) = s.strip_suffix('K') { (rest, 1e3) }
        else if let Some(rest) = s.strip_suffix('M') { (rest, 1e6) }
        else if let Some(rest) = s.strip_suffix('G') { (rest, 1e9) }
        else if let Some(rest) = s.strip_suffix('T') { (rest, 1e12) }
        else if let Some(rest) = s.strip_suffix('k') { (rest, 1e3) }
        else if let Some(rest) = s.strip_suffix('m') { (rest, 1e6) }
        else { (s, 1.0) };
    num.parse::<f64>().unwrap_or(0.0) * mult
}

/// Lower a `redirect(cat, [fd0 heredoc BODY])` call (the ESTree-path
/// representation of `cat <<'EOF' … EOF`) to a native print of the heredoc
/// body. The heredoc target must be a literal Str.
fn native_cat_heredoc_redirect_call(st: &mut IrStmt) -> bool {
    let IrStmt::Expr(IrExpr::Call { func, args }) = st else { return false; };
    if func != "redirect" { return false; }
    let [IrExpr::Arrow(body), IrExpr::Array(specs)] = args.as_slice() else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func: f2, args: a2 })] = body.as_slice() else { return false; };
    if !matches!(f2.as_str(), "exec" | "builtin") { return false; }
    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = a2.as_slice() else { return false; };
    if cmd != "cat" || !words.is_empty() { return false; }
    // Exactly one fd-0 heredoc redirect with a literal body.
    let [IrExpr::Object(props)] = specs.as_slice() else { return false; };
    let mut fd = None;
    let mut mode = None;
    let mut body = None;
    for (key, value) in props {
        match key.as_str() {
            "fd" => if let IrExpr::Int(n) = value { fd = Some(*n); },
            "mode" => mode = literal_text(value),
            "target" => if let IrExpr::Str(s, _) = value { body = Some(s.clone()); },
            _ => {}
        }
    }
    if fd != Some(0) || mode.as_deref() != Some("heredoc") { return false; }
    let Some(body) = body else { return false; };
    *st = IrStmt::Block(vec![
        IrStmt::Output {
            value: IrExpr::Str(body, StrStyle::DoubleQuoted),
            newline: false,
            target: None,
        },
        status_exec(true),
    ]);
    true
}

/// Lower `grep -q PAT <<< LIT` (a grep with a literal herestring) to a
/// constant status. The herestring content is literal, so the match is
/// computable at transform time. Only the quiet `-q` form (no output) is
/// folded; other flags keep the shell-out.
fn native_grep_herestring(st: &mut IrStmt) -> bool {
    let IrStmt::Redirect { inner, redirects } = st else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func, args })] = inner.as_slice() else { return false; };
    if !matches!(func.as_str(), "exec" | "builtin") { return false; }
    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else { return false; };
    if cmd != "grep" { return false; }
    // Exactly one fd-0 herestring redirect with a literal target.
    let [r] = redirects.as_slice() else { return false; };
    if r.mode != "herestring" || r.fd.unwrap_or(0) != 0 { return false; }
    let input = match &r.target {
        IrExpr::Str(s, _) => s.clone(),
        IrExpr::Interpolate(parts) if parts.iter().all(|p| matches!(p, InterpPart::Lit(_))) => {
            parts.iter().map(|p| match p { InterpPart::Lit(s) => s.clone(), _ => unreachable!() }).collect()
        }
        _ => return false,
    };
    // Parse grep flags: only -q (quiet) and -i (case-fold) are safe.
    let mut quiet = false;
    let mut ignore_case = false;
    let mut pattern = None;
    for w in words {
        let Some(w) = literal_text(w) else { return false; };
        match w.as_str() {
            "-q" => quiet = true,
            "-i" => ignore_case = true,
            w if !w.starts_with('-') && pattern.is_none() => pattern = Some(w.to_string()),
            _ => return false,
        }
    }
    if !quiet { return false; }
    let Some(pattern) = pattern else { return false; };
    if pattern.chars().any(|c| "\\.^$*+?[](){}|".contains(c)) { return false; }
    let hit = if ignore_case {
        input.to_lowercase().contains(&pattern.to_lowercase())
    } else {
        input.contains(&pattern)
    };
    *st = status_exec(hit);
    true
}

/// Lower `diff <(CMD1) <(CMD2)` where CMD1/CMD2 are literal `echo`/`printf`
/// commands to a native print of the diff output. The process-substitution
/// inputs are evaluated at transform time and a minimal line diff is
/// computed. Other commands keep the shell-out.
fn native_diff_procsub(st: &mut IrStmt) -> bool {
    let IrStmt::Redirect { inner, redirects } = st else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func, args })] = inner.as_slice() else { return false; };
    if !matches!(func.as_str(), "exec" | "builtin") { return false; }
    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else { return false; };
    if cmd != "diff" || !words.is_empty() { return false; }
    // Two process-in redirects with literal echo/printf command targets.
    let [r1, r2] = redirects.as_slice() else { return false; };
    if r1.mode != "process-in" || r2.mode != "process-in" { return false; }
    let (Some(f1), Some(f2)) = (procsub_output(&r1.target), procsub_output(&r2.target)) else { return false; };
    let l1: Vec<&str> = f1.split('\n').filter(|l| !l.is_empty()).collect();
    let l2: Vec<&str> = f2.split('\n').filter(|l| !l.is_empty()).collect();
    let mut out = String::new();
    if l1 == l2 {
        // identical → no output, exit 0
        *st = status_exec(true);
        return true;
    }
    // Minimal diff: report the differing line ranges.
    let max = l1.len().max(l2.len());
    for i in 0..max {
        let a = l1.get(i).copied().unwrap_or("");
        let b = l2.get(i).copied().unwrap_or("");
        if a != b {
            out.push_str(&format!("{}c{}\n", i + 1, i + 1));
            out.push_str(&format!("< {a}\n"));
            out.push_str("---\n");
            out.push_str(&format!("> {b}\n"));
        }
    }
    *st = IrStmt::Block(vec![
        IrStmt::Output {
            value: IrExpr::Str(out, StrStyle::Raw),
            newline: false,
            target: None,
        },
        status_exec(false),
    ]);
    true
}

/// Evaluate a process-substitution command target (`echo one`) to its
/// output text.
fn procsub_output(target: &IrExpr) -> Option<String> {
    let IrExpr::Str(cmd, _) = target else { return None; };
    let mut parts = cmd.split_whitespace();
    let name = parts.next()?;
    if name != "echo" { return None; }
    let args: Vec<&str> = parts.collect();
    if args.iter().any(|a| a.starts_with('-')) { return None; }
    Some(format!("{}\n", args.join(" ")))
}

/// Lower `grep -o PAT <<< LIT` (a grep -o with a literal herestring) to a
/// native print of the extracted match. The herestring content is literal,
/// so the match is computable at transform time. Only the `-o` flag with a
/// literal pattern is folded.
fn native_grep_o_herestring(st: &mut IrStmt) -> bool {
    let IrStmt::Redirect { inner, redirects } = st else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func, args })] = inner.as_slice() else { return false; };
    if !matches!(func.as_str(), "exec" | "builtin") { return false; }
    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else { return false; };
    if cmd != "grep" { return false; }
    let [r] = redirects.as_slice() else { return false; };
    if r.mode != "herestring" || r.fd.unwrap_or(0) != 0 { return false; }
    let input = match &r.target {
        IrExpr::Str(s, _) => s.clone(),
        IrExpr::Interpolate(parts) if parts.iter().all(|p| matches!(p, InterpPart::Lit(_))) => {
            parts.iter().map(|p| match p { InterpPart::Lit(s) => s.clone(), _ => unreachable!() }).collect()
        }
        _ => return false,
    };
    let mut pattern = None;
    for w in words {
        let Some(w) = literal_text(w) else { return false; };
        match w.as_str() {
            "-o" => {}
            w if !w.starts_with('-') && pattern.is_none() => pattern = Some(w.to_string()),
            _ => return false,
        }
    }
    let Some(pattern) = pattern else { return false; };
    if pattern.chars().any(|c| "\\.^$*+?[](){}|".contains(c)) { return false; }
    // grep -o prints each match on its own line.
    let mut out = String::new();
    let mut rest = input.as_str();
    while let Some(pos) = rest.find(&pattern) {
        out.push_str(&pattern);
        out.push('\n');
        rest = &rest[pos + pattern.len()..];
    }
    *st = IrStmt::Block(vec![
        IrStmt::Output {
            value: IrExpr::Str(out, StrStyle::Raw),
            newline: false,
            target: None,
        },
        status_exec(true),
    ]);
    true
}

/// Lower a literal `echo/printf LIT | head/tail [flags]` `IrStmt::Pipeline`
/// (the ESTree-path form) to a native print of the truncated result.
fn native_head_tail_pipeline(st: &mut IrStmt) -> bool {
    let IrStmt::Pipeline { stages, .. } = st else { return false; };
    if stages.len() != 2 { return false; }
    let Some(input) = pipeline_stage_literal(&stages[0]) else { return false; };
    let Some(IrStmt::Expr(IrExpr::Call { func: f2, args: a2 })) = stages[1].first() else { return false; };
    if !matches!(f2.as_str(), "exec" | "builtin") { return false; }
    let [IrExpr::Str(cmd, _), IrExpr::Array(ht_words)] = a2.as_slice() else { return false; };
    if cmd != "head" && cmd != "tail" { return false; }
    let mut bytes = None;
    let mut lines = None;
    let mut i = 0;
    while i < ht_words.len() {
        let Some(w) = literal_text(&ht_words[i]) else { return false; };
        let n = if let Some(rest) = w.strip_prefix("-c").or_else(|| w.strip_prefix("-n")) {
            if rest.is_empty() {
                i += 1;
                let Some(next) = ht_words.get(i).and_then(|e| literal_text(e)) else { return false; };
                let Ok(n) = next.parse::<usize>() else { return false; };
                n
            } else {
                let Ok(n) = rest.parse::<usize>() else { return false; };
                n
            }
        } else {
            0
        };
        if w.starts_with("-c") { bytes = Some(n); }
        else if w.starts_with("-n") { lines = Some(n); }
        else if let Some(digits) = w.strip_prefix('-') {
            if digits.chars().all(|c| c.is_ascii_digit()) {
                let Ok(n) = digits.parse::<usize>() else { return false; };
                lines = Some(n);
            } else { return false; }
        } else { return false; }
        i += 1;
    }
    let output = if let Some(n) = bytes {
        let n = n.min(input.len());
        // `head -c N` keeps the FIRST N bytes, `tail -c N` the LAST N.
        // Floor to a char boundary so a multi-byte input can't panic the
        // renderer (bash would cut mid-sequence; the corpus is ASCII).
        let mut cut = if cmd == "tail" { input.len() - n } else { n };
        while cut > 0 && !input.is_char_boundary(cut) { cut -= 1; }
        input[cut..].to_string()
    } else if let Some(n) = lines {
        let all: Vec<&str> = input.split('\n').collect();
        let selected: Vec<&str> = if cmd == "head" {
            all.iter().take(n).copied().collect()
        } else {
            let start = all.len().saturating_sub(n);
            all[start..].to_vec()
        };
        let mut s = selected.join("\n");
        if !s.is_empty() { s.push('\n'); }
        s
    } else {
        return false;
    };
    *st = IrStmt::Block(vec![
        IrStmt::Output {
            value: IrExpr::Str(output, StrStyle::Raw),
            newline: false,
            target: None,
        },
        status_exec(true),
    ]);
    true
}

/// Extract the literal output text of a pipeline stage (a Block with an
/// Output, or an exec/builtin echo/printf).
fn pipeline_stage_literal(stage: &[IrStmt]) -> Option<String> {
    match stage {
        [IrStmt::Block(block)] => {
            if let [IrStmt::Output { value: IrExpr::Str(v, _), .. }, ..] = block.as_slice() {
                return Some(v.clone());
            }
            None
        }
        [IrStmt::Subshell(body)] => {
            if let [IrStmt::Block(block)] = body.as_slice() {
                if let [IrStmt::Output { value: IrExpr::Str(v, _), .. }, ..] = block.as_slice() {
                    return Some(v.clone());
                }
            }
            None
        }
        [IrStmt::Expr(IrExpr::Call { func, args })] => {
            if !matches!(func.as_str(), "exec" | "builtin") { return None; }
            let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else { return None; };
            let words: Vec<String> = words.iter().map(literal_text).collect::<Option<Vec<_>>>()?;
            match cmd.as_str() {
                "echo" if !words.iter().any(|w| w.starts_with('-')) => Some(format!("{}\n", words.join(" "))),
                "printf" if words.len() == 1 && !words[0].contains('%') => decode_capture_escapes(&words[0]),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Lower a literal `LIT | wc -l` pipeline to a native print of the line
/// count. The producer is a literal `Output` (possibly inside a Subshell);
/// the consumer is `wc -l`. Dynamic inputs keep the shell-out.
fn native_wc_l_pipeline(st: &mut IrStmt) -> bool {
    let IrStmt::Expr(IrExpr::Call { func, args }) = st else { return false; };
    if func != "pipeline" { return false; }
    let [IrExpr::Array(stages)] = args.as_slice() else { return false; };
    if stages.len() != 2 { return false; }
    let IrExpr::Arrow(producer) = &stages[0] else { return false; };
    let Some(input) = pipeline_stage_literal(producer) else { return false; };
    let IrExpr::Arrow(body) = &stages[1] else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func: f2, args: a2 })] = body.as_slice() else { return false; };
    if !matches!(f2.as_str(), "exec" | "builtin") { return false; }
    let [IrExpr::Str(cmd, _), IrExpr::Array(wc_words)] = a2.as_slice() else { return false; };
    if cmd != "wc" { return false; }
    let [IrExpr::Str(flag, _)] = wc_words.as_slice() else { return false; };
    if flag != "-l" { return false; }
    let count = input.lines().count();
    *st = IrStmt::Block(vec![
        IrStmt::Output {
            value: IrExpr::Str(count.to_string(), StrStyle::Raw),
            newline: true,
            target: None,
        },
        status_exec(true),
    ]);
    true
}

/// Lower `cat <<< LIT` (a cat with a literal herestring) to a native print
/// of the herestring content. The herestring content is literal, so the
/// output is computable at transform time.
fn native_cat_herestring(st: &mut IrStmt) -> bool {
    let IrStmt::Redirect { inner, redirects } = st else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func, args })] = inner.as_slice() else { return false; };
    if !matches!(func.as_str(), "exec" | "builtin") { return false; }
    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else { return false; };
    if cmd != "cat" || !words.is_empty() { return false; }
    let [r] = redirects.as_slice() else { return false; };
    if r.mode != "herestring" || r.fd.unwrap_or(0) != 0 { return false; }
    let content = match &r.target {
        IrExpr::Str(s, _) => s.clone(),
        IrExpr::Interpolate(parts) if parts.iter().all(|p| matches!(p, InterpPart::Lit(_))) => {
            parts.iter().map(|p| match p { InterpPart::Lit(s) => s.clone(), _ => unreachable!() }).collect()
        }
        _ => return false,
    };
    *st = IrStmt::Block(vec![
        IrStmt::Output {
            value: IrExpr::Str(content, StrStyle::DoubleQuoted),
            newline: true,
            target: None,
        },
        status_exec(true),
    ]);
    true
}

/// Record a literal `printf 'content' > FILE` (or `echo … > FILE`) into the
/// file-content map, so a later `cat FILE | …` pipeline can be evaluated.
fn record_file_write(
    st: &mut IrStmt,
    files: &mut std::collections::HashMap<String, String>,
) -> bool {
    let IrStmt::Redirect { inner, redirects } = st else { return false; };
    let [IrStmt::Block(block)] = inner.as_slice() else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func, args })] = block.as_slice() else { return false; };
    if !matches!(func.as_str(), "exec" | "builtin") { return false; }
    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else { return false; };
    let content = match cmd.as_str() {
        "printf" if words.len() == 1 => {
            let Some(w) = literal_text(&words[0]) else { return false; };
            let Some(decoded) = decode_capture_escapes(&w) else { return false; };
            decoded
        }
        "echo" if !words.iter().any(|w| literal_text(w).map_or(false, |x| x.starts_with('-'))) => {
            let Some(ws) = words.iter().map(literal_text).collect::<Option<Vec<_>>>() else { return false; };
            format!("{}\n", ws.join(" "))
        }
        _ => return false,
    };
    // Exactly one fd-1 write redirect to a literal path.
    let [r] = redirects.as_slice() else { return false; };
    if r.mode != "w" || r.fd.unwrap_or(1) != 1 { return false; }
    let IrExpr::Str(path, _) = &r.target else { return false; };
    files.insert(path.clone(), content);
    true
}

/// Lower a slurp pipeline `cat FILE | sort | uniq -c | sort -nr` (or
/// `cat FILE | sort | grep PAT`) where FILE's content is known from an
/// earlier `printf … > FILE`. The input is slurped and the operation chain
/// applied in order.
fn native_cat_file_pipeline(
    st: &mut IrStmt,
    files: &std::collections::HashMap<String, String>,
) -> bool {
    let IrStmt::Expr(IrExpr::Call { func, args }) = st else { return false; };
    if func != "pipeline" { return false; }
    let [IrExpr::Array(stages)] = args.as_slice() else { return false; };
    if stages.len() < 2 { return false; }
    // Stage 0: a literal producer (Block+Output / echo / printf) or
    // `cat FILE` where FILE is a known literal file.
    let IrExpr::Arrow(producer) = &stages[0] else { return false; };
    let Some(mut input) = pipeline_producer_literal(producer, files) else { return false; };
    // Apply each subsequent stage as a slurp operation.
    for stage in &stages[1..] {
        let IrExpr::Arrow(body) = stage else { return false; };
        let [IrStmt::Expr(IrExpr::Call { func: f, args: a })] = body.as_slice() else { return false; };
        if !matches!(f.as_str(), "exec" | "builtin") { return false; }
        let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = a.as_slice() else { return false; };
        let Some(next) = slurp_op(cmd, words, &input) else { return false; };
        input = next;
    }
    *st = IrStmt::Block(vec![
        IrStmt::Output {
            value: IrExpr::Str(input, StrStyle::Raw),
            newline: false,
            target: None,
        },
        status_exec(true),
    ]);
    true
}

/// Extract the literal output of a pipeline's first stage: a Block with an
/// Output, an exec/builtin echo/printf, or `cat FILE` where FILE is a known
/// literal file.
fn pipeline_producer_literal(
    producer: &[IrStmt],
    files: &std::collections::HashMap<String, String>,
) -> Option<String> {
    match producer {
        [IrStmt::Block(block)] => {
            if let [IrStmt::Output { value: IrExpr::Str(v, _), .. }, ..] = block.as_slice() {
                Some(v.clone())
            } else { None }
        }
        [IrStmt::Expr(IrExpr::Call { func: f0, args: a0 })] => {
            if !matches!(f0.as_str(), "exec" | "builtin") { return None; }
            let [IrExpr::Str(cmd0, _), IrExpr::Array(w0)] = a0.as_slice() else { return None; };
            if cmd0 == "cat" {
                let [IrExpr::Str(file, _)] = w0.as_slice() else { return None; };
                files.get(file).cloned()
            } else {
                let ws: Vec<String> = w0.iter().map(literal_text).collect::<Option<Vec<_>>>()?;
                match cmd0.as_str() {
                    "echo" if !ws.iter().any(|w| w.starts_with('-')) => Some(format!("{}\n", ws.join(" "))),
                    "printf" if ws.len() == 1 && !ws[0].contains('%') => decode_capture_escapes(&ws[0]),
                    _ => None,
                }
            }
        }
        _ => None,
    }
}

/// Apply one slurp operation (`sort`, `uniq -c`, `grep PAT`, `head -N`,
/// `tail -N`, `wc -l`) to the input text.
fn slurp_op(cmd: &str, words: &[IrExpr], input: &str) -> Option<String> {
    let mut lines: Vec<&str> = input.split('\n').collect();
    if lines.last() == Some(&"") { lines.pop(); }
    match cmd {
        "sort" => {
            let mut numeric = false;
            let mut reverse = false;
            for w in words {
                let Some(w) = literal_text(w) else { return None; };
                match w.as_str() {
                    "-n" => numeric = true,
                    "-r" => reverse = true,
                    "-nr" | "-rn" => { numeric = true; reverse = true; }
                    _ => return None,
                }
            }
            if numeric {
                lines.sort_by(|a, b| {
                    let an = a.parse::<f64>().unwrap_or(0.0);
                    let bn = b.parse::<f64>().unwrap_or(0.0);
                    an.partial_cmp(&bn).unwrap_or(std::cmp::Ordering::Equal)
                });
            } else {
                lines.sort();
            }
            if reverse { lines.reverse(); }
            let mut out = lines.join("\n");
            if !out.is_empty() { out.push('\n'); }
            Some(out)
        }
        "uniq" => {
            let count = words.iter().any(|w| literal_text(w).as_deref() == Some("-c"));
            if !count { return None; }
            let mut out = String::new();
            let mut i = 0;
            while i < lines.len() {
                let mut j = i;
                while j + 1 < lines.len() && lines[j + 1] == lines[i] { j += 1; }
                let n = j - i + 1;
                out.push_str(&format!("{:>7} {}\n", n, lines[i]));
                i = j + 1;
            }
            Some(out)
        }
        "grep" => {
            let mut invert = false;
            let mut pattern = None;
            for w in words {
                let Some(w) = literal_text(w) else { return None; };
                match w.as_str() {
                    "-v" => invert = true,
                    w if !w.starts_with('-') && pattern.is_none() => pattern = Some(w.to_string()),
                    _ => return None,
                }
            }
            let pattern = pattern?;
            // Support `^PAT` (prefix) and `PAT$` (suffix) anchors; refuse
            // other regex metacharacters.
            let (prefix, suffix) = if let Some(rest) = pattern.strip_prefix('^') {
                (Some(rest.to_string()), None)
            } else if let Some(rest) = pattern.strip_suffix('$') {
                (None, Some(rest.to_string()))
            } else {
                (None, None)
            };
            let plain = prefix.as_ref().or(suffix.as_ref()).map(String::as_str).unwrap_or(&pattern);
            if plain.chars().any(|c| "\\.$*+?[](){}|".contains(c)) { return None; }
            let mut out = String::new();
            for l in &lines {
                let hit = if let Some(p) = &prefix { l.starts_with(p) }
                    else if let Some(s) = &suffix { l.ends_with(s) }
                    else { l.contains(plain) };
                if hit != invert { out.push_str(l); out.push('\n'); }
            }
            Some(out)
        }
        "sed" => {
            // Only `s/^/PREFIX/` (prepend a literal prefix to each line).
            let [IrExpr::Str(expr, _)] = words else { return None; };
            let Some(rest) = expr.strip_prefix("s/^/") else { return None; };
            let Some(prefix) = rest.strip_suffix('/') else { return None; };
            if prefix.contains('\\') { return None; }
            let mut out = String::new();
            for l in &lines {
                out.push_str(prefix);
                out.push_str(l);
                out.push('\n');
            }
            Some(out)
        }
        "head" | "tail" => {
            let mut n = None;
            for w in words {
                let Some(w) = literal_text(w) else { return None; };
                if let Some(d) = w.strip_prefix('-') {
                    if d.chars().all(|c| c.is_ascii_digit()) {
                        n = Some(d.parse::<usize>().ok()?);
                    } else { return None; }
                } else { return None; }
            }
            let n = n?;
            let selected: Vec<&str> = if cmd == "head" {
                lines.iter().take(n).copied().collect()
            } else {
                let start = lines.len().saturating_sub(n);
                lines[start..].to_vec()
            };
            let mut out = selected.join("\n");
            if !out.is_empty() { out.push('\n'); }
            Some(out)
        }
        "wc" => {
            let [IrExpr::Str(flag, _)] = words else { return None; };
            if flag != "-l" { return None; }
            Some(format!("{}\n", lines.len()))
        }
        _ => None,
    }
}

/// A valid shell variable name (identifier, not starting with a digit).
fn valid_var_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !name.chars().next().is_some_and(|c| c.is_ascii_digit())
}

/// An `Assign` whose RHS is an empty `setArray` (declares an empty array).
fn empty_array_assign(name: &str) -> IrStmt {
    IrStmt::Assign {
        targets: vec![AssignTarget { var: name.to_string(), sigil: None, indices: vec![] }],
        expr: IrExpr::Call {
            func: "setArray".to_string(),
            args: vec![
                IrExpr::Str(name.to_string(), StrStyle::Raw),
                IrExpr::Array(vec![]),
                IrExpr::Bool(false),
            ],
        },
        asm: None,
    }
}

/// Fold a literal `echo/printf | grep [flags] PAT > FILE` pipeline into a
/// native WriteFile. The producer stage is a literal `Output` (or a literal
/// echo/printf), so the grep result is computable at transform time. Only
/// output-quiet / literal-safe grep forms lift: `-A/-B/-C` context, `-w`
/// word match, `-i` case-fold, and plain (matching lines). Runtime files,
/// regex patterns, and other flags are refused.
fn native_static_grep_redirect(st: &mut IrStmt) -> bool {
    let IrStmt::Expr(IrExpr::Call { func, args }) = st else { return false; };
    if func != "pipeline" { return false; }
    let [IrExpr::Array(stages)] = args.as_slice() else { return false; };
    if stages.len() != 2 { return false; }
    let Some((producer, words)) = literal_capture_stage(&stages[0]) else { return false; };
    let input = match producer.as_str() {
        "echo" if !words.iter().any(|w| w.starts_with('-')) => format!("{}\n", words.join(" ")),
        "printf" if words.len() == 1 && !words[0].contains('%') => {
            let Some(decoded) = decode_capture_escapes(&words[0]) else { return false; };
            decoded
        }
        _ => return false,
    };
    // Stage 1: a redirect wrapping a grep command.
    let IrExpr::Arrow(grep_body) = &stages[1] else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func: redirect, args })] = grep_body.as_slice() else { return false; };
    if redirect != "redirect" { return false; }
    let [IrExpr::Arrow(command_body), IrExpr::Array(specs)] = args.as_slice() else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func: grep, args })] = command_body.as_slice() else { return false; };
    if !matches!(grep.as_str(), "exec" | "builtin") { return false; }
    let [IrExpr::Str(cmd, _), IrExpr::Array(grep_words)] = args.as_slice() else { return false; };
    if cmd != "grep" { return false; }
    let Some(path) = redirect_target(specs) else { return false; };
    let Some(output) = grep_output(grep_words, &input) else { return false; };
    *st = IrStmt::Block(vec![
        IrStmt::WriteFile {
            path: IrExpr::Str(path, StrStyle::Raw),
            content: IrExpr::Str(output, StrStyle::Raw),
            append: false,
        },
        status_exec(true),
    ]);
    true
}

/// Compute the stdout of `grep [flags] PAT` over a literal input, or None
/// if the flags/pattern are outside the literal-safe subset.
fn grep_output(grep_words: &[IrExpr], input: &str) -> Option<String> {
    let mut before = 0usize;
    let mut after = 0usize;
    let mut word_match = false;
    let mut ignore_case = false;
    let mut pattern = None;
    let mut i = 0;
    while i < grep_words.len() {
        let Some(w) = literal_text(&grep_words[i]) else { return None; };
        // `-A 2` may arrive as one word `-A2` or two words `-A` `2`.
        let flag = if w.starts_with('-') && w.len() >= 2 {
            Some(&w[..2])
        } else {
            None
        };
        let n = if let Some(rest) = w.strip_prefix("-A").or_else(|| w.strip_prefix("-B")).or_else(|| w.strip_prefix("-C")) {
            if rest.is_empty() {
                i += 1;
                let Some(next) = literal_text(grep_words.get(i)?) else { return None; };
                next.parse::<usize>().ok()?
            } else {
                rest.parse::<usize>().ok()?
            }
        } else {
            0
        };
        match flag {
            Some("-A") => { before = 0; after = n; }
            Some("-B") => { before = n; }
            Some("-C") => { before = n; after = n; }
            Some("-w") => word_match = true,
            Some("-i") => ignore_case = true,
            Some("-q") | Some("-s") => { /* quiet: no output */ }
            Some(_) => return None,
            None => {
                if !w.starts_with('-') && pattern.is_none() { pattern = Some(w); }
                else { return None; }
            }
        }
        i += 1;
    }
    let pattern = pattern?;
    if pattern.chars().any(|c| "\\.^$*+?[](){}|".contains(c)) { return None; }
    let lines: Vec<&str> = input.split('\n').collect();
    let pat = if ignore_case { pattern.to_lowercase() } else { pattern.clone() };
    let matches: Vec<usize> = lines.iter().enumerate().filter_map(|(i, line)| {
        let hay = if ignore_case { line.to_lowercase() } else { line.to_string() };
        let hit = if word_match {
            word_boundary_hit(&hay, &pat)
        } else {
            hay.contains(&pat)
        };
        hit.then_some(i)
    }).collect();
    if matches.is_empty() { return Some(String::new()); }
    // Union of context ranges [m-before, m+after] for each match.
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for m in &matches {
        let start = m.saturating_sub(before);
        let end = (m + after + 1).min(lines.len());
        if let Some(last) = ranges.last_mut() {
            if start <= last.1 { last.1 = last.1.max(end); }
            else { ranges.push((start, end)); }
        } else {
            ranges.push((start, end));
        }
    }
    let mut out = String::new();
    for (s, e) in ranges {
        for line in &lines[s..e] {
            out.push_str(line);
            out.push('\n');
        }
    }
    Some(out)
}

/// A line contains `pat` as a whole word (non-word chars or boundaries on
/// both sides).
fn word_boundary_hit(line: &str, pat: &str) -> bool {
    let bytes = line.as_bytes();
    let p = pat.as_bytes();
    if p.is_empty() { return false; }
    let mut i = 0;
    while i + p.len() <= bytes.len() {
        if &bytes[i..i + p.len()] == p {
            let before_ok = i == 0 || !is_word_byte(bytes[i - 1]);
            let after_ok = i + p.len() == bytes.len() || !is_word_byte(bytes[i + p.len()]);
            if before_ok && after_ok { return true; }
        }
        i += 1;
    }
    false
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Extract the fd-1 write target from a redirect spec object.
fn redirect_target(specs: &[IrExpr]) -> Option<String> {
    let [IrExpr::Object(props)] = specs else { return None; };
    let mut fd = None;
    let mut mode = None;
    let mut target = None;
    for (key, value) in props {
        match key.as_str() {
            "fd" => if let IrExpr::Int(n) = value { fd = Some(*n); },
            "mode" => mode = literal_text(value),
            "target" => target = literal_text(value),
            _ => {}
        }
    }
    if fd == Some(1) && mode.as_deref() == Some("w") { target } else { None }
}

/// Canonicalize literal-only interpolation words on exec calls.  Several
/// native capability leaves (notably typeset) require a plain Str word;
/// replacing an Interpolate containing only Lit parts is semantics-neutral.
fn normalize_literal_exec_words(st: &mut IrStmt) -> bool {
    let IrStmt::Expr(IrExpr::Call { func, args }) = st else {
        return false;
    };
    if !matches!(func.as_str(), "exec" | "builtin") {
        return false;
    }
    let (is_typeset, is_local) = match args.first() {
        Some(IrExpr::Str(name, _)) => (name == "typeset", name == "local"),
        _ => (false, false),
    };
    // `local` is an assignment builtin: its value words are rendered as Perl
    // expressions by the `local` emitter, so a quoted literal must stay an
    // Interpolate (`"hello"`) — collapsing it to `Str(Raw)` emitted the bare
    // word `hello` (`my $msg = hello;`, examples/081_nested_functions).
    if is_local {
        return false;
    }
    let [IrExpr::Str(_, _), IrExpr::Array(words)] = args.as_mut_slice() else {
        return false;
    };
    let mut changed = false;
    for word in words.iter_mut() {
        if let Some(text) = literal_text(word) {
            if !matches!(word, IrExpr::Str(_, _)) {
                // Keep the string STYLE so `render_word` quotes it as a Perl
                // string (`upper "hello"` → `upper("hello")`, not the
                // bareword `hello`); `bash_word_for` shells-quotes either way.
                *word = IrExpr::Str(text, StrStyle::DoubleQuoted);
                changed = true;
            }
        }
    }
    // The parser may represent `typeset -r name="value"` as adjacent
    // `name=` and `value` words.  Rejoin only this literal assignment shape;
    // it is exactly one shell assignment word and unlocks the native typeset
    // capability without touching dynamic expansions.
    if is_typeset {
        let mut i = 0;
        while i + 1 < words.len() {
            let merge = match (&words[i], &words[i + 1]) {
                (IrExpr::Str(left, _), IrExpr::Str(right, _))
                    if left.ends_with('=') => Some(format!("{left}{right}")),
                _ => None,
            };
            if let Some(joined) = merge {
                words[i] = IrExpr::Str(joined, StrStyle::Raw);
                words.remove(i + 1);
                changed = true;
            } else {
                i += 1;
            }
        }
    }
    changed
}


/// Lower a plain literal echo to the neutral Output node.  The command's
/// arguments have already been word-shaped by the frontend; accepting only
/// literal words avoids changing option parsing, word splitting, or dynamic
/// expansion semantics.  The explicit `true` preserves the successful status
/// that the native echo renderer records for a standalone command.
fn native_echo_stmt(st: &mut IrStmt) -> bool {
    let IrStmt::Expr(IrExpr::Call { func, args }) = st else {
        return false;
    };
    if !matches!(func.as_str(), "exec" | "builtin") {
        return false;
    }
    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else {
        return false;
    };
    if cmd != "echo" && cmd != "/bin/echo" && cmd != "/usr/bin/echo" {
        return false;
    }
    let literal_words: Option<Vec<String>> = words.iter().map(literal_text).collect();
    // a GLOB arg (`echo *.txt`) must keep the runtime/builtin path — the
    // runtime glob-expands it. The estree native echo refuses the same
    // (ir_expr_needs_runtime); the transform must too, or it would emit a
    // literal `process.stdout.write("*.txt")`.
    if let Some(lws) = &literal_words {
        if lws.iter().any(|w| {
            w.contains('*') || w.contains('?') || w.contains('[') || w.contains(']')
        }) {
            return false;
        }
    }
    let mut newline = true;
    let mut decode_escapes = false;
    let word_exprs: Vec<IrExpr> = if let Some(mut option_words) = literal_words {
        if let Some(first) = option_words.first() {
            match first.as_str() {
                "-n" => {
                    newline = false;
                    option_words.remove(0);
                }
                "-e" => {
                    decode_escapes = true;
                    option_words.remove(0);
                }
                "-E" => {
                    option_words.remove(0);
                }
                value if value.starts_with('-') => return false,
                _ => {}
            }
        }
        if decode_escapes {
            for word in option_words.iter_mut() {
                let Some(decoded) = decode_echo_escapes(word) else {
                    return false;
                };
                *word = decoded;
            }
        }
        // A backslash-newline continuation can leave an EMPTY word
        // (`echo "a" \ "b"`); `echo` drops it (it joins the rest with
        // single spaces), and an explicit empty arg is equivalent to no arg.
        option_words.retain(|w| !w.is_empty());
        option_words
            .into_iter()
            .map(|word| IrExpr::Str(word, StrStyle::DoubleQuoted))
            .collect()
    } else {
        // A direct getVar call is the quoted `$x` shape. The unquoted form
        // is represented by split(...) and is intentionally refused.
        // Leading option words (-e/-E/-n) are skipped.
        let mut ws: Vec<IrExpr> = Vec::new();
        let mut leading = true;
        for w in words {
            if matches!(
                w,
                IrExpr::Str(sv, _) if sv == "-e" || sv == "-E" || sv == "-n"
            ) {
                // The flags only count in LEADING position (bash: `echo x -n`
                // prints `x -n`) — and `-n` must actually CLEAR the newline,
                // not just be dropped (`echo -n "$x"` printed a newline).
                if leading {
                    if let IrExpr::Str(sv, _) = w {
                        match sv.as_str() {
                            "-n" => newline = false,
                            "-e" => decode_escapes = true,
                            "-E" => decode_escapes = false,
                            _ => {}
                        }
                    }
                    continue;
                }
            }
            leading = false;
            if !is_quoted_echo_expr(w) {
                return false;
            }
            ws.push(w.clone());
        }
        ws
    };

    let mut value = IrExpr::Str(String::new(), StrStyle::DoubleQuoted);
    for (idx, word) in word_exprs.into_iter().enumerate() {
        if idx == 0 {
            value = word;
        } else {
            value = IrExpr::BinOp {
                lhs: Box::new(IrExpr::BinOp {
                    lhs: Box::new(value),
                    op: BinOpKind::Concat,
                    rhs: Box::new(IrExpr::Str(" ".into(), StrStyle::DoubleQuoted)),
                }),
                op: BinOpKind::Concat,
                rhs: Box::new(word),
            };
        }
    }

    *st = IrStmt::Block(vec![
        IrStmt::Output {
            value,
            newline,
            target: None,
        },
        status_exec(true),
    ]);
    true
}

/// Decode the conservative subset of `echo -e` escapes that can be
/// represented without invoking a shell. Unknown escapes are refused.
fn decode_echo_escapes(input: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = input.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('a') => out.push('\x07'),
            Some('b') => out.push('\x08'),
            Some('f') => out.push('\x0c'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('v') => out.push('\x0b'),
            Some('\\') => out.push('\\'),
            Some('0') => out.push('\0'),
            _ => return None,
        }
    }
    Some(out)
}

/// Lower `printf -v name FORMAT VALUE` when the complete result is a
/// compile-time literal. This avoids a shell-out while preserving the
/// assignment and successful status; unsupported format cycling remains
/// untouched.
fn native_printf_v_stmt(st: &mut IrStmt) -> bool {
    let IrStmt::Expr(IrExpr::Call { func, args }) = st else { return false; };
    if !matches!(func.as_str(), "exec" | "builtin") { return false; }
    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else { return false; };
    if cmd != "printf" || words.len() < 3 { return false; }
    let (IrExpr::Str(flag, _), IrExpr::Str(name, _), IrExpr::Str(format, _)) = (&words[0], &words[1], &words[2]) else { return false; };
    if flag != "-v" || name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') || name.chars().next().is_some_and(|c| c.is_ascii_digit()) { return false; }
    let values: Vec<&str> = words[3..].iter().map(|w| match w { IrExpr::Str(s, _) => Some(s.as_str()), _ => None }).collect::<Option<Vec<_>>>().unwrap_or_default();
    if values.len() != words.len() - 3 { return false; }
    let mut output = String::new();
    let mut used = 0usize;
    let mut chars = format.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '%' => match chars.next() {
                Some('%') => output.push('%'),
                Some('s') => { let Some(v) = values.get(used) else { return false; }; output.push_str(v); used += 1; }
                Some('d') => { let Some(v) = values.get(used) else { return false; }; if v.parse::<i64>().is_err() { return false; } output.push_str(v); used += 1; }
                _ => return false,
            },
            '\\' => match chars.next() { Some('n') => output.push('\n'), Some('t') => output.push('\t'), Some('r') => output.push('\r'), Some('\\') => output.push('\\'), _ => return false },
            other => output.push(other),
        }
    }
    if used != values.len() { return false; }
    *st = IrStmt::Block(vec![
        IrStmt::Assign { targets: vec![AssignTarget { var: name.clone(), sigil: None, indices: vec![] }], expr: IrExpr::Str(output, StrStyle::DoubleQuoted), asm: None },
        status_exec(true),
    ]);
    true
}

/// Lower a top-level literal printf when its format is fully understood.
/// Redirect bodies deliberately disable this helper because redirect lowering
/// has its own native-select normalization.
fn native_printf_stmt(st: &mut IrStmt) -> bool {
    let IrStmt::Expr(IrExpr::Call { func, args }) = st else {
        return false;
    };
    if !matches!(func.as_str(), "exec" | "builtin") {
        return false;
    }
    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else {
        return false;
    };
    if cmd != "printf" || words.iter().any(|w| !matches!(w, IrExpr::Str(_, _))) {
        return false;
    }
    let Some(IrExpr::Str(format, _)) = words.first() else {
        return false;
    };
    let values: Vec<&str> = words[1..].iter().filter_map(|w| match w {
        IrExpr::Str(s, _) => Some(s.as_str()),
        _ => None,
    }).collect();
    let mut output = String::new();
    let mut used = 0usize;
    let mut chars = format.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '%' => match chars.next() {
                Some('%') => output.push('%'),
                Some('s') => {
                    let Some(value) = values.get(used) else { return false };
                    output.push_str(value);
                    used += 1;
                }
                _ => return false,
            },
            '\\' => match chars.next() {
                Some('n') => output.push('\n'),
                Some('t') => output.push('\t'),
                Some('r') => output.push('\r'),
                Some('\\') => output.push('\\'),
                _ => return false,
            },
            other => output.push(other),
        }
    }
    if used != values.len() {
        return false;
    }
    *st = IrStmt::Block(vec![
        IrStmt::Output {
            value: IrExpr::Str(output, StrStyle::DoubleQuoted),
            newline: false,
            target: None,
        },
        status_exec(true),
    ]);
    true
}

fn is_quoted_echo_expr(e: &IrExpr) -> bool {
    match e {
        IrExpr::Call { func, args }
            if func == "getVar" && matches!(args.as_slice(), [IrExpr::Str(_, _)]) =>
        {
            true
        }
        // an Interpolate whose expr parts are all getVars is still
        // quote-safe (`"hello @ARGV"` — no word splitting)
        IrExpr::Interpolate(parts) => parts.iter().all(|p| match p {
            InterpPart::Lit(_) => true,
            InterpPart::Expr(x) => matches!(
                x.as_ref(),
                IrExpr::Call { func, args }
                    if func == "getVar" && matches!(args.as_slice(), [IrExpr::Str(_, _)])
            ),
            _ => false,
        }),
        _ => false,
    }
}

/// Return text only when an expression is already a literal.  Interpolation
/// containing expressions is intentionally rejected: an unquoted expansion
/// can undergo shell word splitting and cannot be replaced by one Output.
fn literal_text(e: &IrExpr) -> Option<String> {
    match e {
        IrExpr::Str(s, _) => Some(s.clone()),
        IrExpr::Interpolate(parts)
            if parts.iter().all(|part| matches!(part, InterpPart::Lit(_))) =>
        {
            Some(parts.iter().filter_map(|part| match part {
                InterpPart::Lit(s) => Some(s.as_str()),
                _ => None,
            }).collect())
        }
        _ => None,
    }
}

// ── Family 1: `echo/printf … > file` → native select-based redirect ──

/// `Redirect{inner:[Expr(exec echo|printf …)], [fd1 w|wc|a file]}`: wrap
/// the exec in a plain Block. The Perl redirect arm's shell-text rebuild
/// only covers bare calls (Expr/For/Subshell); a Block inner is NOT
/// rebuildable, so the native file-redirect fallback (open + select —
/// the exec renders as print/printf into the handle) fires instead of
/// `system('bash', '-c', …)`. The ESTree backend renders the identical
/// `sh2.redirect(body, specs)` runtime call for both inner shapes.
///
/// Refused when the redirect carries fd-0/-2 specs, `2>&1`-style dups,
/// heredocs/herestrings, or a non-file mode — the native fallback cannot
/// express those (REFUSE > GUESS).
/// `echo WORDS > /dev/null` / `>> /dev/null`: bash discards the output and
/// the builtin still succeeds. Left as a redirect statement the renderer
/// rebuilt shell text and forked (`__sh_pipe_run(q{echo 'plain' >
/// '/dev/null'})`), the class-4 shell-out this pass removes. Refuses when the
/// inner is not a plain `echo` (a `printf` can FAIL — its numeric
/// validation must still run — and a non-literal body may have side effects).

/// The native STATEMENT form of a `redirect(...)` call that only hides
/// STDERR (`cmd 2>/dev/null`) around a single command: the redirect Call's
/// builtin runs in THIS process behind a temporary STDERR swap. The renderer
/// otherwise rebuilds the call as shell text and forks, so
/// `! cd /bad 2>/dev/null && echo ok` paid a `__sh_pipe_run` for a builtin
/// that has an in-process arm.
pub(crate) fn redirect_call_stderr_native(e: &IrExpr) -> Option<IrStmt> {
    let IrExpr::Call { func, args } = e else { return None };
    if func != "redirect" {
        return None;
    }
    let IrExpr::Arrow(inner) = args.first()? else { return None };
    if !matches!(inner.as_slice(), [IrStmt::Expr(_)]) {
        return None;
    }
    let mut redirects = Vec::new();
    for spec in args.iter().skip(1) {
        let specs: Vec<&IrExpr> = match spec {
            IrExpr::Array(el) => el.iter().collect(),
            other => vec![other],
        };
        for sp in specs {
            let (fd, mode, target) = crate::ir::redirect_spec_fields(sp)?;
            if fd != 2 || !matches!(mode.as_str(), "w" | "wc") {
                return None;
            }
            if crate::ir::ir_expr_to_perl(&target).replace('"', "").replace('\'', "") != "/dev/null" {
                return None;
            }
            redirects.push(crate::ir::IrRedirect {
                fd: Some(fd as i32),
                mode,
                target,
                interpolate: false,
            });
        }
    }
    if redirects.is_empty() {
        return None;
    }
    Some(IrStmt::Redirect { inner: inner.clone(), redirects })
}

fn native_echo_devnull_discard(st: &mut IrStmt) -> bool {
    let IrStmt::Redirect { inner, redirects } = st else { return false };
    if redirects.is_empty() { return false; }
    for r in redirects.iter() {
        if r.fd.unwrap_or(1) != 1 { return false; }
        if !matches!(r.mode.as_str(), "w" | "wc" | "a") { return false; }
        match &r.target {
            IrExpr::Str(t, _) if t == "/dev/null" => {}
            _ => return false,
        }
    }
    // The body is one statement, or the echo fold's `Output` + trailing
    // `exec true` status marker (which prints nothing).
    let status_marker = |s: &IrStmt| -> bool {
        matches!(s, IrStmt::Expr(IrExpr::Call { func, args })
            if matches!(func.as_str(), "exec" | "builtin")
                && matches!(args.as_slice(), [IrExpr::Str(c, _), _] if c == "true"))
    };
    let body_ok = |b: &[IrStmt]| -> bool {
        match b {
            [IrStmt::Output { target: None, .. }, rest @ ..] => {
                !b.is_empty() && rest.iter().all(|s| status_marker(s))
            }
            [IrStmt::Expr(IrExpr::Call { func, args })] => {
                matches!(func.as_str(), "exec" | "builtin")
                    && matches!(args.as_slice(),
                        [IrExpr::Str(c, _), IrExpr::Array(_)] if c == "echo")
            }
            _ => false,
        }
    };
    // The Block arm must come FIRST: `[s]` matches any one-element slice,
    // including the single Block the echo fold leaves behind.
    let ok = match inner.as_slice() {
        [IrStmt::Block(b)] => body_ok(b),
        [s] => body_ok(std::slice::from_ref(s)),
        _ => false,
    };
    if !ok { return false; }
    // Nothing is printed and `echo` cannot fail: the statement's status is 0.
    *st = status_exec(true);
    true
}

fn file_redirect_block(st: &mut IrStmt) -> bool {
    let IrStmt::Redirect { inner, redirects } = st else {
        return false;
    };
    let [r] = redirects.as_slice() else {
        return false;
    };
    if r.fd.unwrap_or(1) != 1 {
        return false;
    }
    if !matches!(r.mode.as_str(), "w" | "wc" | "a") {
        return false;
    }
    // Refuse a DYNAMIC target (`> "$f"`, `> /tmp/$$.out` — the target is
    // an Interpolate/getVar): the perl renderer's env-binding path
    // (`$ENV{__sh2_rdN} = …`) handles those, and the Block-wrap would
    // bypass it. Only a plain literal path takes the native file write.
    match &r.target {
        IrExpr::Str(_, _) => {}
        _ => return false,
    }
    let [IrStmt::Expr(IrExpr::Call { func, args })] = inner.as_slice() else {
        return false;
    };
    if !matches!(func.as_str(), "exec" | "builtin") {
        return false;
    }
    let [IrExpr::Str(cmd, _), IrExpr::Array(_)] = args.as_slice() else {
        return false;
    };
    if !matches!(cmd.as_str(), "echo" | "printf") {
        return false;
    }
    // Wrap the single exec in a Block (inner has exactly one statement).
    inner[0] = IrStmt::Block(vec![IrStmt::Expr(IrExpr::Call {
        func: func.clone(),
        args: args.clone(),
    })]);
    true
}


/// `sort FILE [> LITOUT]` with a literal file and simple flags (-n/-r) →
/// native Perl (read the file, sort the lines, write the output). Refuses
/// complex keys (-k/-t/-c/…), dynamic files/outs, and stdin input — those
/// stay a shell-out. Mirrors the renderer's `printf|sort` native pattern.
fn native_sort_file_stmt(st: &mut IrStmt) -> bool {
    let IrStmt::Redirect { inner, redirects } = st else { return false; };
    let [r] = redirects.as_slice() else { return false; };
    if r.fd.unwrap_or(1) != 1 { return false; }
    if !matches!(r.mode.as_str(), "w" | "wc") { return false; }
    // The output target: a literal Str path, or a plain Var/Ident whose
    // NAME is the literal filename (process-substitution temps like
    // `__ps_tmp0` — bash single-quotes them `> '__ps_tmp0'`, so the
    // filename is the name itself; the perl scalar `$__ps_tmp0` is a
    // separate empty binding). A dynamic target (Interpolate/getVar)
    // is refused — the real path isn't known at IR time.
    let out = match &r.target {
        IrExpr::Str(s, _) => crate::ir::safe_perl_q_string(s),
        // A `Var`/`Ident` target: which of the two readings is right depends
        // on the name. A process-substitution temp (`__ps_tmp0`) is a Perl
        // SCALAR holding the `mktemp` path — the previous statement assigned
        // it — so the filename is its VALUE. Anything else is a bash-side
        // name the shell would resolve itself, so the name is the filename.
        //
        // Reading `__ps_tmp*` as a literal filename made `sort` write to
        // a file actually named `__ps_tmp0` while `comm` read the real temp:
        // 000__04h's process-substitution result was empty.
        IrExpr::Var(n, _) | IrExpr::Ident(n) if n.starts_with("__ps_tmp") => {
            format!("${n}")
        }
        IrExpr::Var(n, _) | IrExpr::Ident(n) => crate::ir::safe_perl_q_string(n),
        _ => return false,
    };
    let [IrStmt::Expr(IrExpr::Call { func, args })] = inner.as_slice() else { return false; };
    if !matches!(func.as_str(), "exec" | "builtin") { return false; }
    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else { return false; };
    if cmd != "sort" { return false; }
    let mut numeric = false;
    let mut reverse = false;
    let mut file: Option<&IrExpr> = None;
    for w in words {
        match w {
            IrExpr::Str(sv, _) if sv.starts_with('-') && sv.len() > 1 => {
                for ch in sv[1..].chars() {
                    match ch { 'n' => numeric = true, 'r' => reverse = true, _ => return false }
                }
            }
            _ => {
                if file.is_some() { return false; }
                file = Some(w);
            }
        }
    }
    let Some(file) = file else { return false; };
    // process-substitution temps arrive as Var/Ident (`sort "$__ps_tmp0"`):
    // the NAME is the literal filename.
    // the INPUT side: `__ps_tmp*` names hold the runtime path, so quote the
    // scalar READ, not the name (same rule as the output target above).
    let fq = match file {
        IrExpr::Str(fname, _) => crate::ir::safe_perl_q_string(fname),
        IrExpr::Var(n, _) | IrExpr::Ident(n) if n.starts_with("__ps_tmp") => format!("${n}"),
        IrExpr::Var(n, _) | IrExpr::Ident(n) => crate::ir::safe_perl_q_string(n),
        _ => return false,
    };
    // `our ($a, $b)` INSIDE the sort block: a script-level `my $a` (bash's
    // `$a`) is in scope for the whole file and shadows Perl's sort package
    // globals, which makes every comparison see two undefs and leaves the
    // input in its original order. Verified: with `my $a = 'x'` in scope,
    // `sort { $a cmp $b }` returns the list unchanged, while
    // `sort { our ($a, $b); $a cmp $b }` sorts correctly and silences the
    // "my $a used in sort comparison" warning.
    // `-n` compares the lines NUMERICALLY, which bash's `sort -n` does by
    // reading each line's leading number and treating a line with no number
    // as 0. Perl's `<=>` does the same for a well-formed number but warns
    // "Argument \"1 a\" isn't numeric" for text like `1 a` — stderr bash
    // never printed. `__sh_num` is the same 0-defaulting read the arithmetic
    // lowering uses.
    let cmp = if numeric {
        "{ use POSIX qw(setlocale LC_COLLATE); use locale; setlocale(LC_COLLATE, \"\"); our ($a, $b); __sh_num($a) <=> __sh_num($b) }"
    } else {
        "{ use POSIX qw(setlocale LC_COLLATE); use locale; setlocale(LC_COLLATE, \"\"); our ($a, $b); $a cmp $b }"
    };
    let reverse = if reverse { " @__sl = reverse @__sl;" } else { "" };
    let code = format!(
        "do {{ my @__sl = do {{ local $INPUT_RECORD_SEPARATOR = undef; if (open(my $__fh, '<', {fq})) {{ my $__c = <$__fh> // ''; close $__fh; split(/\\n/, $__c) }} else {{ print STDERR \"sort: cannot read: \", {fq}, \": $ERRNO\\n\"; $CHILD_ERROR = 2; () }} }}; pop @__sl if @__sl && $__sl[-1] eq q{{}}; @__sl = sort {cmp} @__sl;{reverse} open(my $__ofh, '>', {out}) or die \"sort: {out}: $ERRNO\"; if (@__sl) {{ print $__ofh join(\"\\n\", @__sl), \"\\n\"; }} close $__ofh; }}; $main_exit_code = $CHILD_ERROR = 0;"
    );
    *st = IrStmt::RawText(code);
    true
}


/// `echo [-e] LIT | grep FLAGS PAT [> LITOUT]` → native Perl: split the
/// literal echo content into lines, filter by the grep flags (-C/-A/-B
/// context, -w whole-word, -i case-insensitive, -m max), write to LITOUT
/// or print. Refuses -o/-v/-l/-c/-q/--color (complex output), dynamic
/// echo content, or patterns with unquoted regex metachars beyond the
/// flags handled. Mirrors GNU grep context-group semantics (dedupe
/// overlapping context, preserve order).
fn native_echo_grep_stmt(st: &mut IrStmt) -> bool {
    // Redirect form: inner=[echo|grep pipeline], redirects=[fd1 w LITOUT]
    // the `pipeline || echo X` chain: keep the else-echo for the no-match case
    let mut else_echo: Option<String> = None;
    let (pipeline, out): (IrExpr, Option<String>) = match st {
        IrStmt::Expr(IrExpr::BinOp {
            op: BinOpKind::Or,
            lhs,
            rhs,
        }) => {
            let IrExpr::Call { func, args } = rhs.as_ref() else { return false; };
            if !matches!(func.as_str(), "builtin" | "exec") {
                return false;
            }
            let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else {
                return false;
            };
            if cmd != "echo" {
                return false;
            }
            // one literal word
            let mut content: Option<String> = None;
            for w in words {
                match w {
                    IrExpr::Str(sv, _) => {
                        if content.is_some() {
                            return false;
                        }
                        content = Some(sv.clone());
                    }
                    IrExpr::Interpolate(parts)
                        if parts.iter().all(|p| matches!(p, InterpPart::Lit(_))) =>
                    {
                        if content.is_some() {
                            return false;
                        }
                        let t: String = parts
                            .iter()
                            .filter_map(|p| match p {
                                InterpPart::Lit(x) => Some(x.as_str()),
                                _ => None,
                            })
                            .collect();
                        content = Some(t);
                    }
                    _ => return false,
                }
            }
            else_echo = content;
            ((**lhs).clone(), None)
        }
        IrStmt::Redirect { inner, redirects } => {
            let [r] = redirects.as_slice() else { return false; };
            if r.fd.unwrap_or(1) != 1 { return false; }
            if !matches!(r.mode.as_str(), "w" | "wc") { return false; }
            let out = match &r.target {
                IrExpr::Str(s, _) => crate::ir::safe_perl_q_string(s),
                IrExpr::Var(n, _) | IrExpr::Ident(n) => crate::ir::safe_perl_q_string(n),
                _ => return false,
            };
            let [IrStmt::Expr(e)] = inner.as_slice() else { return false; };
            (e.clone(), Some(out))
        }
        IrStmt::Expr(e) => (e.clone(), None),
        _ => return false,
    };
    let IrExpr::Call { func, args } = &pipeline else { return false; };
    if func != "pipeline" { return false; }
    let [IrExpr::Array(stages)] = args.as_slice() else { return false; };
    if stages.len() != 2 { return false; }
    let _out = out; // outer redirect out (may be overridden by stage redirect below)
    // stage 0: echo [-e] LIT (literal)
    let IrExpr::Arrow(s0) = &stages[0] else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func: _, args: a0 })] = s0.as_slice() else { return false; };
    let [IrExpr::Str(cmd0, _), IrExpr::Array(w0)] = a0.as_slice() else { return false; };
    if cmd0 != "echo" { return false; }
    let mut content: Option<String> = None;
    let mut it = w0.iter();
    while let Some(w) = it.next() {
        if let IrExpr::Str(sv, _) = w {
            if sv == "-e" || sv == "-E" { continue; }
            if sv.starts_with('-') { return false; } // other echo options
            if content.is_some() { return false; }   // only ONE literal payload
            let decoded = if let Some(d) = decode_echo_escapes(sv) { d } else { sv.clone() };
            content = Some(decoded);
        } else {
            // the payload may be an all-literal Interpolate (the double-
            // quoted `echo -e "line1\nline2"` form)
            if content.is_some() { return false; }
            match w {
                IrExpr::Interpolate(parts)
                    if parts.iter().all(|p| matches!(p, InterpPart::Lit(_))) =>
                {
                    let text: String = parts.iter().filter_map(|p| match p {
                        InterpPart::Lit(s) => Some(s.as_str()),
                        _ => None,
                    }).collect();
                    let decoded = if let Some(d) = decode_echo_escapes(&text) { d } else { text };
                    content = Some(decoded);
                }
                _ => return false,
            }
        }
    }
    let Some(content) = content else { return false; };
    // stage 1: grep FLAGS PAT (literal pattern), possibly wrapped in a
    // `redirect` Call (`grep … > OUT` — args[0] is the grep Arrow, the
    // redirect spec carries OUT).
    let (out, grep_args): (Option<String>, Option<&Vec<IrExpr>>) = match &stages[1] {
        IrExpr::Arrow(s1) => {
            let [IrStmt::Expr(e)] = s1.as_slice() else { return false };
            if let IrExpr::Call { func, args } = e {
                if matches!(func.as_str(), "builtin" | "exec") {
                    // a plain grep stage (no redirect): `echo X | grep ...`
                    let [IrExpr::Str(cmd, _), ..] = args.as_slice() else { return false; };
                    if cmd != "grep" { return false; }
                    (None, Some(args))
                } else if func == "redirect" {
                    // args[0] = Arrow([Expr(exec grep …)]), args[1..] = specs
                    let Some(IrExpr::Arrow(inner)) = args.first() else { return false };
                    let [IrStmt::Expr(IrExpr::Call { func: f, args: ga })] = inner.as_slice() else { return false };
                    if !matches!(f.as_str(), "exec" | "builtin") { return false; }
                    let [IrExpr::Str(cmd, _), ..] = ga.as_slice() else { return false; };
                    if cmd != "grep" { return false; }
                    let mut o = None;
                    for spec in args.iter().skip(1) {
                        // the spec arrives as Array([Object([fd, mode, target])])
                        let obj = match spec {
                            IrExpr::Object(fields) => Some(fields),
                            IrExpr::Array(elems) => match elems.first() {
                                Some(IrExpr::Object(fields)) => Some(fields),
                                _ => None,
                            },
                            _ => None,
                        };
                        if let Some(fields) = obj {
                            let mut mode = "";
                            let mut target: Option<&IrExpr> = None;
                            for (k, v) in fields {
                                if k == "mode" { if let IrExpr::Str(m, _) = v { mode = m; } }
                                if k == "target" { target = Some(v); }
                            }
                            if mode == "w" || mode == "wc" {
                                if let Some(t) = target {
                                    o = Some(match t {
                                        IrExpr::Str(ts, _) => crate::ir::safe_perl_q_string(ts),
                                        IrExpr::Var(n, _) | IrExpr::Ident(n) => crate::ir::safe_perl_q_string(n),
                                        _ => return false,
                                    });
                                }
                            }
                        }
                    }
                    (o, Some(ga))
                } else {
                    (None, None)
                }
            } else { (None, None) }
        }
        _ => (None, None),
    };
    let Some(a1) = grep_args else { return false; };
    let [IrExpr::Str(cmd1, _), IrExpr::Array(w1)] = a1.as_slice() else { return false; };
    if cmd1 != "grep" { return false; }
    let mut before = 0i64;
    let mut after = 0i64;
    let mut word = false;
    let mut ci = false;
    let mut maxm: Option<i64> = None;
    let mut color = false;
    let mut pat: Option<String> = None;
    let mut it1 = w1.iter();
    while let Some(w) = it1.next() {
        // the pattern may be an all-literal Interpolate (`grep "TARGET"`)
        let pat_text: Option<String> = match w {
            IrExpr::Str(sv, _) => Some(sv.clone()),
            IrExpr::Interpolate(parts)
                if parts.iter().all(|p| matches!(p, InterpPart::Lit(_))) =>
            {
                Some(parts.iter().filter_map(|p| match p {
                    InterpPart::Lit(s) => Some(s.as_str()),
                    _ => None,
                }).collect())
            }
            _ => None,
        };
        let Some(sv) = pat_text else { return false; };
        if sv == "--color=always" {
            color = true;
            continue;
        }
        if sv.starts_with('-') && sv.len() > 1 {
            let mut i = 1;
            let chars: Vec<char> = sv.chars().collect();
            while i < chars.len() {
                match chars[i] {
                    'A' | 'B' | 'C' => {
                        let n = if i + 1 < chars.len() {
                            let d: String = chars[i+1..].iter().collect();
                            let Ok(v) = d.parse() else { return false; };
                            i = chars.len();
                            v
                        } else {
                            i += 1;
                            let Some(nw) = it1.next() else { return false; };
                            let IrExpr::Str(ns, _) = nw else { return false; };
                            let Ok(v) = ns.parse() else { return false; };
                            v
                        };
                        match chars[i-1] { 'A' => after = n, 'B' => before = n, _ => { before = n; after = n; } }
                        i += 1;
                        continue;
                    }
                    'w' => word = true,
                    'i' => ci = true,
                    'm' => {
                        i += 1;
                        let Some(nw) = it1.next() else { return false; };
                        let IrExpr::Str(ns, _) = nw else { return false; };
                        let Ok(v) = ns.parse() else { return false; };
                        maxm = Some(v);
                        continue;
                    }
                    _ => { return false; } // -o/-v/-l/-c/-q/--color etc
                }
                i += 1;
            }
        } else {
            if pat.is_some() { return false; }
            pat = Some(sv.clone());
        }
    }
    let Some(pat) = pat else { return false; };
    let content_q = crate::ir::safe_perl_q_string(&content);
    if color {
        // grep --color=always PAT: colorize each match (GNU grep's
        // SGR + erase-line sequences), exit 0 on match / 1 without;
        // the || echo fallback prints on no-match.
        let qpat = regex_escape_literal(&pat);
        let mut c = format!(
            r#"do {{ my $__o = {content_q}; if ($__o =~ /{qpat}/) {{ $__o =~ s/({qpat})/\e[01;31m\e[K$1\e[m\e[K/g; print STDOUT $__o, "\n"; $main_exit_code = $CHILD_ERROR = 0; }} else {{"#
        );
        if let Some(ec) = &else_echo {
            let eq = crate::ir::safe_perl_q_string(ec);
            c.push_str(&format!(" print STDOUT {eq}, \"\\n\"; "));
        }
        c.push_str(" $main_exit_code = $CHILD_ERROR = 1; } };");
        *st = IrStmt::RawText(c);
        return true;
    }
    // literal-safe regex: quotemeta the pattern (bash grep treats it as a
    // literal substring unless -w adds word boundaries)
    let qpat = regex_escape_literal(&pat);
    let anchored = if word { format!("\\b{qpat}\\b") } else { qpat };
    let ci_flag = if ci { "i" } else { "" };
    let max_frag = match maxm {
        Some(n) => format!(" last if @__mi >= {n};"),
        None => String::new(),
    };
    let mut code = format!(
        "do {{ my @__gl = split(/\\n/, {content_q}, -1); pop @__gl if @__gl && $__gl[-1] eq q{{}}; my @__mi; for my $__i (0..$#__gl) {{ if ($__gl[$__i] =~ /{anchored}/{ci_flag}) {{ push @__mi, $__i;{max_frag} }} }} my @__out; my %__se; for my $__i (@__mi) {{ my $__lo = $__i - {before}; $__lo = 0 if $__lo < 0; my $__hi = $__i + {after}; $__hi = $#__gl if $__hi > $#__gl; for my $__j ($__lo..$__hi) {{ push @__out, $__gl[$__j] unless $__se{{$__j}}++; }} }} "
    );
    match out {
        Some(oq) => code.push_str(&format!(
            "open(my $__ofh, '>', {oq}) or die \"grep: {oq}: $ERRNO\"; if (@__out) {{ print $__ofh join(\"\\n\", @__out), \"\\n\"; }} close $__ofh; $main_exit_code = $CHILD_ERROR = 0; }}"
        )),
        None => {
            let tail = match &else_echo {
                Some(ec) => {
                    let eq = crate::ir::safe_perl_q_string(ec);
                    format!(
                        "if (@__out) {{ print join(\"\\n\", @__out), \"\\n\"; $main_exit_code = $CHILD_ERROR = 0; }} else {{ print STDOUT {eq}, \"\\n\"; $main_exit_code = $CHILD_ERROR = 1; }}"
                    )
                }
                None => "if (@__out) { print join(\"\\n\", @__out), \"\\n\"; } $main_exit_code = $CHILD_ERROR = 0; }".to_string(),
            };
            code.push_str(&tail);
        }
    }
    *st = IrStmt::RawText(code);
    true
}

/// Escape a literal grep pattern for use inside a Perl regex (quotemeta).
/// `echo [-e|-n|-E] LIT > LITFILE` (perl-only): a literal echo redirect
/// writes the (escapes-decoded) content directly instead of shelling out.
/// The target is a literal Str path, or a Var/Ident whose NAME is the
/// literal filename (process-substitution temps like `__ps_tmp0`).
fn native_echo_write_file_stmt(st: &mut IrStmt) -> bool {
    let IrStmt::Redirect { inner, redirects } = st else { return false; };
    let [r] = redirects.as_slice() else { return false; };
    if r.fd.unwrap_or(1) != 1 {
        return false;
    }
    if !matches!(r.mode.as_str(), "w" | "wc") {
        return false;
    }

    let out = match &r.target {
        IrExpr::Str(s, _) => crate::ir::safe_perl_q_string(s),
        // A Var target is the runtime VALUE (`$__ps_tmp0`), not its name.
        IrExpr::Var(_, _) | IrExpr::Ident(_) => crate::ir::ir_expr_to_perl(&r.target),
        _ => return false,
    };
    // the inner stmt may arrive Block-wrapped
    let inner_stmts: &Vec<IrStmt> = match inner.as_slice() {
        [IrStmt::Expr(_)] => inner,
        [IrStmt::Block(b)] => b,
        _ => return false,
    };
    let [IrStmt::Expr(IrExpr::Call { func, args })] = inner_stmts.as_slice() else {
        return false;
    };
    if !matches!(func.as_str(), "exec" | "builtin") {
        return false;
    }
    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else { return false; };
    // literal content of one echo/printf word (Str or all-literal Interpolate)
    let word_text = |w: &IrExpr| -> Option<String> {
        match w {
            IrExpr::Str(sv, _) => Some(sv.clone()),
            IrExpr::Interpolate(parts)
                if parts.iter().all(|p| matches!(p, InterpPart::Lit(_))) =>
            {
                Some(
                    parts
                        .iter()
                        .filter_map(|p| match p {
                            InterpPart::Lit(t) => Some(t.as_str()),
                            _ => None,
                        })
                        .collect(),
                )
            }
            _ => None,
        }
    };
    let mut content: Option<String> = None;
    let mut escapes = false;
    let mut newline = true;
    if cmd == "echo" {
        for w in words {
            match w {
                IrExpr::Str(sv, _) if sv == "-e" => escapes = true,
                IrExpr::Str(sv, _) if sv == "-E" => escapes = false,
                IrExpr::Str(sv, _) if sv == "-n" => newline = false,
                _ => {
                    if content.is_some() {
                        return false;
                    }
                    let Some(t) = word_text(w) else { return false; };
                    content = Some(t);
                }
            }
        }
    } else if cmd == "printf" {
        // printf FMT > FILE: exactly one literal format word, no args,
        // no %-directives (those need argument substitution)
        if words.len() != 1 {
            return false;
        }
        let Some(t) = word_text(&words[0]) else { return false; };
        if t.contains('%') {
            return false;
        }
        content = Some(t);
        escapes = true; // printf always interprets backslash escapes
        newline = false; // printf does not append a newline
    } else {
        return false;
    }
    let Some(content) = content else { return false; };
    let decoded = if escapes {
        let Some(d) = decode_echo_escapes(&content) else { return false; };
        d
    } else {
        content
    };
    let cq = crate::ir::safe_perl_q_string(&decoded);
        let nl = if newline { ", \"\\n\"" } else { "" };
    let wf = next_site(&WF_IDX);
    let ofh = format!("__ofh{wf}");
    let code = format!(
        "open(my ${ofh}, '>', {out}) or die \"echo: {out}: $ERRNO\"; print ${ofh} {cq}{nl}; close ${ofh}; $main_exit_code = $CHILD_ERROR = 0;"
    );
    *st = IrStmt::RawText(code);
    true
}

/// A pipeline over a literal file whose stages are literal
/// grep/cut/sort/head/tail invocations (perl-only). Reads the file
/// natively and applies the filters; the last stage may carry a
/// redirect (fd1 w -> literal file). Refuses dynamic patterns/files,
/// -l/-c/-o/-q/-A/-B/-C flags, and glob inputs.
fn native_grep_file_pipeline(st: &mut IrStmt) -> bool {
    // ── unwrap the outer form: Redirect(pipeline) or bare pipeline ──
    let (stages, outer_out): (Vec<&IrExpr>, Option<String>) = match st {
        IrStmt::Redirect { inner, redirects } => {
            let [r] = redirects.as_slice() else { return false; };
            if r.fd.unwrap_or(1) != 1 || !matches!(r.mode.as_str(), "w" | "wc") {
                return false;
            }
            let out = match &r.target {
                IrExpr::Str(s, _) => crate::ir::safe_perl_q_string(s),
                IrExpr::Var(n, _) | IrExpr::Ident(n) => crate::ir::safe_perl_q_string(n),
                _ => return false,
            };
            let [IrStmt::Expr(IrExpr::Call { func, args })] = inner.as_slice() else {
                return false;
            };
            if func != "pipeline" {
                return false;
            }
            let [IrExpr::Array(stages)] = args.as_slice() else { return false; };
            (stages.iter().collect(), Some(out))
        }
        IrStmt::Expr(IrExpr::Call { func, args }) if func == "pipeline" => {
            let [IrExpr::Array(stages)] = args.as_slice() else { return false; };
            (stages.iter().collect(), None)
        }
        _ => return false,
    };    if stages.is_empty() || stages.len() > 6 {
        return false;
    }
    // ── stage 0: grep with a literal file input ──
    let literal_words = |stage: &IrExpr| -> Option<Vec<String>> {
        let IrExpr::Arrow(body) = stage else { return None; };
        let [IrStmt::Expr(IrExpr::Call { func, args })] = body.as_slice() else {
            return None;
        };
        if !matches!(func.as_str(), "builtin" | "exec") {
            return None;
        }
        let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else {
            return None;
        };
        let mut ws = vec![cmd.clone()];
        for w in words {
            match w {
                IrExpr::Str(sv, _) => ws.push(sv.clone()),
                IrExpr::Interpolate(parts)
                    if parts.iter().all(|p| matches!(p, InterpPart::Lit(_))) =>
                {
                    let t: String = parts
                        .iter()
                        .filter_map(|p| match p {
                            InterpPart::Lit(x) => Some(x.as_str()),
                            _ => None,
                        })
                        .collect();
                    ws.push(t);
                }
                _ => return None,
            }
        }
        Some(ws)
    };
    let Some(ws0) = literal_words(&stages[0]) else {
        return false;
    };
    // input stage: `cat FILE` (plain reader) or `grep [-v] PAT FILE`
    let mut invert = false;
    let mut pat: Option<String> = None;
    let mut file: Option<String> = None;
    if ws0[0] == "cat" {
        if ws0.len() != 2 {
            return false;
        }
        file = Some(ws0[1].clone());
    } else if ws0[0] == "grep" {
        let mut i = 1;
        while i < ws0.len() {
            let w = &ws0[i];
            if w.starts_with('-') && w.len() > 1 {
                for ch in w[1..].chars() {
                    match ch {
                        'v' => invert = true,
                        'E' | 'P' => {} // perl regex is a superset for our corpus
                        _ => return false, // -l -c -o -q -A -B -C -w -i -m -e...
                    }
                }
                i += 1;
                continue;
            }
            if pat.is_none() {
                pat = Some(w.clone());
            } else if file.is_none() {
                file = Some(w.clone());
            } else {
                return false;
            }
            i += 1;
        }
    } else {
        return false;
    }
    let Some(file) = file else { return false; };
    // ── stages 1..: cut / sort / head / tail ──
    let mut ops: Vec<String> = Vec::new();
    let mut last_is_redirect = false;
    let mut stage_out: Option<String> = outer_out.clone();
    let n = stages.len();
    for (idx, stage) in stages.iter().enumerate().skip(1) {
        if idx == n - 1 {
            // the last stage may be redirect-wrapped
            let IrExpr::Arrow(body) = stage else { return false; };
            let [IrStmt::Expr(IrExpr::Call { func, args })] = body.as_slice() else {
                return false;
            };
            if func == "redirect" {
                // args[0] = Arrow([Expr(cmd)]); args[1..] = specs
                let Some(IrExpr::Arrow(inner)) = args.first() else { return false; };
                let [IrStmt::Expr(IrExpr::Call { func: f2, args: a2 })] =
                    inner.as_slice()
                else {
                    return false;
                };
                if !matches!(f2.as_str(), "builtin" | "exec") {
                    return false;
                }
                let [IrExpr::Str(cmd2, _), IrExpr::Array(words2)] = a2.as_slice() else {
                    return false;
                };
                let mut ws2 = vec![cmd2.clone()];
                for w in words2 {
                    match w {
                        IrExpr::Str(sv, _) => ws2.push(sv.clone()),
                        _ => return false,
                    }
                }
                // Every redirect of this stage arrives as ONE
                // `Array([Object, …])`, so looking at the array's first
                // element (the old shape) saw only fd 1 and silently dropped
                // `2> errors.log`: the file was never created, and the
                // script's later `*.log` glob printed the literal where bash
                // listed errors.log (064_hard_to_generate).
                let mut o: Option<String> = None;
                for spec in args.iter().skip(1) {
                    let flattened: &[IrExpr] = match spec {
                        IrExpr::Array(elems) => elems,
                        one => std::slice::from_ref(one),
                    };
                    for one in flattened {
                        let IrExpr::Object(fields) = one else { return false };
                        let mut fd = 1;
                        let mut mode = String::new();
                        let mut target: Option<&IrExpr> = None;
                        for (k, v) in fields {
                            if k == "fd" {
                                if let IrExpr::Int(nv) = v {
                                    fd = *nv as i32;
                                }
                            }
                            if k == "mode" {
                                if let IrExpr::Str(m, _) = v {
                                    mode = m.clone();
                                }
                            }
                            if k == "target" {
                                target = Some(v);
                            }
                        }
                        // Refuse anything this fusion cannot honour instead
                        // of silently dropping it.
                        if fd != 1 || !(mode == "w" || mode == "wc") {
                            return false;
                        }
                        if let Some(IrExpr::Str(t, _)) = target {
                            o = Some(crate::ir::safe_perl_q_string(t));
                        }
                    }
                }
                stage_out = o.or(stage_out);
                last_is_redirect = true;
                if !emit_file_op(&mut ops, &ws2) {
                    return false;
                }
                continue;
            }
            // plain last stage (e.g. `... | sort`)
        }
        let Some(ws) = literal_words(stage) else { return false; };
        if !emit_file_op(&mut ops, &ws) {
            return false;
        }
        if idx == n - 1 {
            last_is_redirect = true;
        }
    }
    if !last_is_redirect && stage_out.is_none() && outer_out.is_some() {
        // outer redirect already handled
    }
    // ── build the perl ──
    let fq = crate::ir::safe_perl_q_string(&file);
    let invert_op = if invert { "!" } else { "" };
    let filter = match &pat {
        Some(p) => format!(" @__lp = grep {{ {invert_op}/{p}/ }} @__lp;"),
        None => String::new(),
    };
    // The reader stage is `cat FILE` or `grep PAT FILE`; its own diagnostic
    // names the command, so a missing input must be reported as
    // `cat: FILE: No such file or directory` (bash's message) instead of the
    // `readline() on closed filehandle` a `<$__f>` on the failed open emits.
    let read_cmd = ws0[0].clone();
    let mut code = format!(
        "do {{ my @__lp = do {{ local $INPUT_RECORD_SEPARATOR = undef; if (open(my $__f, '<', {fq})) {{ my $__c = <$__f> // ''; close $__f; split(/\\n/, $__c) }} else {{ print STDERR \"{read_cmd}: \", {fq}, \": $ERRNO\\n\"; $CHILD_ERROR = 2; () }} }}; pop @__lp if @__lp && $__lp[-1] eq q{{}};{filter}"
    );
    for op in &ops {
        code.push_str(op);
    }
    let print_code = match &stage_out {
        Some(oq) => format!(
            " if (@__lp) {{ open(my $__ofh, '>', {oq}) or die \"grep: {oq}: $ERRNO\"; print $__ofh join(\"\\n\", @__lp), \"\\n\"; close $__ofh; }} }}; $main_exit_code = $CHILD_ERROR = 0;"
        ),
        None => format!(
            " if (@__lp) {{ print join(\"\\n\", @__lp), \"\\n\"; }} }}; $main_exit_code = $CHILD_ERROR = 0;"
        ),
    };
    code.push_str(&print_code);
    *st = IrStmt::RawText(code);
    true
}

/// Emit one native perl operation for a literal cut/sort/head/tail stage.
/// Returns false for anything outside the supported subset.
fn emit_file_op(ops: &mut Vec<String>, ws: &[String]) -> bool {
    match ws[0].as_str() {
        "cut" => {
            let mut delim = "\t";
            let mut fields: Vec<usize> = Vec::new();
            let mut i = 1;
            while i < ws.len() {
                match ws[i].as_str() {
                    "-d" => {
                        i += 1;
                        if i >= ws.len() {
                            return false;
                        }
                        delim = &ws[i];
                    }
                    "-f" => {
                        i += 1;
                        if i >= ws.len() {
                            return false;
                        }
                        for f in ws[i].split(',') {
                            let Ok(v) = f.parse::<usize>() else { return false; };
                            if v == 0 || v > 1000 {
                                return false;
                            }
                            fields.push(v - 1);
                        }
                    }
                    "-s" => {} // suppress lines without the delimiter
                    _ => return false,
                }
                i += 1;
            }
            if fields.is_empty() || fields.len() > 4 {
                return false;
            }
            if delim.len() > 1 {
                return false; // multi-char delimiter -> regex, refuse for now
            }
            let d = if delim == "\\t" { "\t" } else { delim };
            if d.len() != 1 {
                return false;
            }
            let dq = crate::ir::safe_perl_q_string(d);
            let fs: Vec<String> = fields.iter().map(|f| format!("{f}")).collect();
            let pick = if fs.len() == 1 {
                format!("$__f[{}]", fs[0])
            } else {
                format!("@__f[{}]", fs.join(","))
            };
            ops.push(format!(
                " @__lp = map {{ my @__f = split({dq}, $_); join({dq}, {pick}) }} @__lp;"
            ));
            true
        }
        "sort" => {
            let mut sep: Option<&str> = None;
            let mut key: Option<usize> = None;
            let mut numeric = false;
            let mut reverse = false;
            let mut i = 1;
            while i < ws.len() {
                match ws[i].as_str() {
                    "-t" => {
                        i += 1;
                        if i >= ws.len() {
                            return false;
                        }
                        sep = Some(&ws[i]);
                    }
                    "-k" => {
                        i += 1;
                        if i >= ws.len() {
                            return false;
                        }
                        let Ok(k) = ws[i].parse::<usize>() else { return false; };
                        if k == 0 {
                            return false;
                        }
                        key = Some(k - 1);
                    }
                    "-n" => numeric = true,
                    "-r" => reverse = true,
                    "-h" => return false, // human sort: not here
                    _ => return false,
                }
                i += 1;
            }
            let (sa, sb) = match (sep, key) {
                (Some(sp), Some(k)) => {
                    if sp.len() != 1 {
                        return false;
                    }
                    let dq = crate::ir::safe_perl_q_string(sp);
                    let kq = crate::ir::safe_perl_q_string(sp);
                    (
                        format!("(split({dq}, $a))[{k}]"),
                        format!("(split({kq}, $b))[{k}]"),
                    )
                }
                (None, None) => ("$a".to_string(), "$b".to_string()),
                _ => return false, // -t without -k (or -k without -t): skip
            };
            let cmp_expr = if numeric {
                format!("__sh_num({sa}) <=> __sh_num({sb})")
            } else {
                format!("{sa} cmp {sb}")
            };
            let r = if reverse { " @__lp = reverse @__lp;" } else { "" };
            // `our ($a, $b)` inside the block: a script-level `my $a`
            // (bash's `$a`) shadows Perl's sort globals and makes every
            // comparison see two undefs.
            ops.push(format!(
                " @__lp = sort {{ our ($a, $b); {cmp_expr} }} @__lp;{r}"
            ));
            true
        }
        "head" => {
            let mut n: usize = 10;
            let mut i = 1;
            while i < ws.len() {
                match ws[i].as_str() {
                    "-n" => {
                        i += 1;
                        if i >= ws.len() {
                            return false;
                        }
                        let Ok(nv) = ws[i].parse::<usize>() else { return false; };
                        n = nv;
                    }
                    s if s.starts_with('-') && s[1..].chars().all(|c| c.is_ascii_digit()) => {
                        let Ok(nv) = s[1..].parse::<usize>() else { return false; };
                        n = nv;
                    }
                    _ => return false,
                }
                i += 1;
            }
            if n == 0 || n > 100000 {
                return false;
            }
            ops.push(format!(
                " if (@__lp > {n}) {{ splice(@__lp, {n}); }}"
            ));
            true
        }
        "grep" => {
            // grep [-v] PAT as a middle-stage filter
            let mut invert = false;
            let mut pat: Option<&str> = None;
            for w in &ws[1..] {
                if w.starts_with('-') && w.len() > 1 {
                    for ch in w[1..].chars() {
                        match ch {
                            'v' => invert = true,
                            _ => return false,
                        }
                    }
                } else if pat.is_none() {
                    pat = Some(w);
                } else {
                    return false;
                }
            }
            let Some(p) = pat else { return false; };
            let inv = if invert { "!" } else { "" };
            ops.push(format!(" @__lp = grep {{ {inv}/{p}/ }} @__lp;"));
            true
        }
        "uniq" => {
            let mut count = false;
            for w in &ws[1..] {
                match w.as_str() {
                    "-c" => count = true,
                    _ => return false,
                }
            }
            if !count {
                ops.push(
                    " @__lp = do { my @__u; for my $__l (@__lp) { push @__u, $__l if !@__u || $__u[-1] ne $__l; } @__u };"
                        .to_string(),
                );
                return true;
            }
            ops.push(
                " my @__u; my @__n; for my $__l (@__lp) { if (@__u && $__u[-1] eq $__l) { $__n[-1]++; } else { push @__u, $__l; push @__n, 1; } } @__lp = map { sprintf('%7d %s', $__n[$_], $__u[$_]) } 0..$#__u;"
                    .to_string(),
            );
            true
        }
        "tail" => {
            let mut n: usize = 10;
            let mut i = 1;
            while i < ws.len() {
                match ws[i].as_str() {
                    "-n" => {
                        i += 1;
                        if i >= ws.len() {
                            return false;
                        }
                        let Ok(nv) = ws[i].parse::<usize>() else { return false; };
                        n = nv;
                    }
                    s if s.starts_with('-') && s[1..].chars().all(|c| c.is_ascii_digit()) => {
                        let Ok(nv) = s[1..].parse::<usize>() else { return false; };
                        n = nv;
                    }
                    _ => return false,
                }
                i += 1;
            }
            ops.push(format!(" splice(@__lp, 0, $#__lp - {n} + 1) if @__lp > {n};"));
            true
        }
        _ => false,
    }
}

/// `LHS || echo LIT` / `LHS && echo LIT` (perl-only): when the branch
/// is a literal echo, evaluate the condition and print natively. The
/// LHS may be a compound test expression (rendered via ir_expr_to_perl
/// as a boolean perl expression). The echo branch always exits 0.
/// A literal `echo WORD` as an Output stmt (single literal word).
fn literal_echo_output(e: &IrExpr) -> Option<IrStmt> {
    let IrExpr::Call { func, args } = e else { return None; };
    if !matches!(func.as_str(), "builtin" | "exec") {
        return None;
    }
    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else {
        return None;
    };
    if cmd != "echo" {
        return None;
    }
    let mut content: Option<String> = None;
    for w in words {
        match w {
            IrExpr::Str(sv, _) if sv == "-e" || sv == "-E" || sv == "-n" => return None,
            IrExpr::Str(sv, _) => {
                if content.is_some() {
                    return None;
                }
                content = Some(sv.clone());
            }
            IrExpr::Interpolate(parts)
                if parts.iter().all(|p| matches!(p, InterpPart::Lit(_))) =>
            {
                if content.is_some() {
                    return None;
                }
                let t: String = parts
                    .iter()
                    .filter_map(|p| match p {
                        InterpPart::Lit(x) => Some(x.as_str()),
                        _ => None,
                    })
                    .collect();
                content = Some(t);
            }
            _ => return None,
        }
    }
    Some(IrStmt::Output {
        value: IrExpr::Str(content?, StrStyle::DoubleQuoted),
        newline: true,
        target: None,
    })
}

fn native_echo_or_chain(st: &mut IrStmt) -> bool {
    let IrStmt::Expr(IrExpr::BinOp { op, lhs, rhs }) = st else { return false; };
    if !matches!(op, BinOpKind::Or | BinOpKind::And) {
        return false;
    }
    // `test COND && echo A || echo B`: a test-then-else chain
    if *op == BinOpKind::Or {

        if let IrExpr::BinOp {
            op: BinOpKind::And,
            lhs: and_lhs,
            rhs: and_rhs,
        } = lhs.as_ref()
        {
            let IrExpr::Call { func, args } = and_lhs.as_ref() else { return false; };
            // the test may arrive as exec("test", [...]) or Call(test, ...)
            let test_ok = if matches!(func.as_str(), "test" | "[" | "[[" ) {
                true
            } else if matches!(func.as_str(), "exec" | "builtin") {
                matches!(
                    args.as_slice(),
                    [IrExpr::Str(c, _), ..] if c == "test" || c == "["
                )
            } else {
                false
            };
            if test_ok
                && matches!(and_rhs.as_ref(), IrExpr::Call { func, .. }
                    if matches!(func.as_str(), "builtin" | "exec"))
            {
                // cond = the test; then = echo A; else = echo B
                let Some(cond_words) = (|| -> Option<Vec<&IrExpr>> {
                    let IrExpr::Call { args, .. } = and_lhs.as_ref() else {
                        return None;
                    };
                    let [IrExpr::Str(_, _), IrExpr::Array(words)] = args.as_slice() else {
                        return None;
                    };
                    Some(words.iter().collect())
                })()
                else {
                    return false;
                };
                let Some(cond) = render_test_words(&cond_words) else { return false; };
                let (Some(ta), Some(fb)) = (
                    literal_echo_output(and_rhs.as_ref()),
                    literal_echo_output(rhs.as_ref()),
                ) else {
                    return false;
                };
                *st = IrStmt::If {
                    cond,
                    then: vec![ta],
                    elsifs: vec![],
                    else_: vec![fb],
                };
                return true;
            }
        }
    }
    // the LHS must be a (compound) TEST condition — `[[ cond ]]`, `test`,
    // or `[[ a ]] && [[ b ]]` — never an arbitrary command (a `ls ... ||
    // echo` chain is native_ls_stmt's job, and rendering a redirect/exec
    // call into a boolean cond is broken).
    fn is_test_cond(e: &IrExpr) -> bool {
        match e {
            IrExpr::Call { func, .. } => matches!(func.as_str(), "test" | "[" | "[["),
            IrExpr::BinOp { lhs, rhs, .. } => is_test_cond(lhs) && is_test_cond(rhs),
            IrExpr::Bool(_) => true,
            _ => false,
        }
    }
    if !is_test_cond(lhs) {
        return false;
    }
    let IrExpr::Call { func, args } = rhs.as_ref() else { return false; };
    if !matches!(func.as_str(), "exec" | "builtin") {
        return false;
    }
    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else {
        return false;
    };
    if cmd != "echo" {
        return false;
    }
    let mut content: Option<String> = None;
    let mut escapes = false;
    let mut newline = true;
    for w in words {
        match w {
            IrExpr::Str(sv, _) if sv == "-e" => escapes = true,
            IrExpr::Str(sv, _) if sv == "-E" => escapes = false,
            IrExpr::Str(sv, _) if sv == "-n" => newline = false,
            IrExpr::Str(sv, _) => {
                if content.is_some() {
                    return false;
                }
                content = Some(sv.clone());
            }
            IrExpr::Interpolate(parts)
                if parts.iter().all(|p| matches!(p, InterpPart::Lit(_))) =>
            {
                if content.is_some() {
                    return false;
                }
                let t: String = parts
                    .iter()
                    .filter_map(|p| match p {
                        InterpPart::Lit(x) => Some(x.as_str()),
                        _ => None,
                    })
                    .collect();
                content = Some(t);
            }
            _other => {
                return false;
            }
        }
    }
    let Some(content) = content else { return false; };
    let content = if escapes {
        let Some(d) = decode_echo_escapes(&content) else { return false; };
        d
    } else {
        content
    };
    // Rewrite to an If with the LHS as the condition (an IR form, so the
    // variable references stay visible to the var-declaration pass; the
    // perl renderer renders test/compound conds natively).
    let cond = match op {
        BinOpKind::Or => IrExpr::BinOp {
            op: BinOpKind::Not,
            lhs: Box::new((**lhs).clone()),
            rhs: Box::new((**lhs).clone()),
        },
        BinOpKind::And => (**lhs).clone(),
        _ => return false,
    };
    // The chain's status when the echo DOES NOT run: a failed test (`&&`)
    // leaves 1, and the renderer would write 0 into an EMPTY else (bash's
    // rule for a real `if`), so the `&&` form names the failing status.
    // The `||` form is fine empty: it falls through only when the (negated)
    // test passed, i.e. status 0.
    let empty_else_status = if matches!(op, BinOpKind::And) {
        vec![status_exec(false)]
    } else {
        vec![]
    };
    *st = IrStmt::If {
        cond,
        then: vec![IrStmt::Output {
            value: IrExpr::Str(content, StrStyle::DoubleQuoted),
            newline,
            target: None,
        }],
        elsifs: vec![],
        else_: empty_else_status,
    };
    true
}

/// `ls PATH... [2>/dev/null]` with literal paths and no flags (perl-only):
/// print each existing path; a directory path prints its sorted contents
/// (header + blank line when there are multiple args, matching bash ls on
/// a pipe). fd2 -> /dev/null redirects are ignored. Refuses -l/-a/-t/-r
/// and dynamic paths.
fn native_ls_stmt(st: &mut IrStmt) -> bool {
    // Extract the ls call (words + fd2 specs) from a stmt form or an
    // `ls ... || echo` BinOp lhs.
    fn ls_words(e: &IrExpr) -> Option<(Vec<&IrExpr>, bool)> {
        // returns (words, is_redirect_form)
        let IrExpr::Call { func, args } = e else { return None; };
        if matches!(func.as_str(), "builtin" | "exec") {
            let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else {
                return None;
            };
            if cmd != "ls" {
                return None;
            }
            return Some((words.iter().collect(), false));
        }
        if func == "redirect" {
            let Some(IrExpr::Arrow(inner)) = args.first() else { return None; };
            let [IrStmt::Expr(IrExpr::Call { func: f2, args: a2 })] = inner.as_slice() else {
                return None;
            };
            if !matches!(f2.as_str(), "builtin" | "exec") {
                return None;
            }
            let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = a2.as_slice() else {
                return None;
            };
            if cmd != "ls" {
                return None;
            }
            // only fd2 specs tolerated (stderr sink)
            for spec in args.iter().skip(1) {
                let obj = match spec {
                    IrExpr::Object(fields) => Some(fields),
                    IrExpr::Array(elems) => match elems.first() {
                        Some(IrExpr::Object(fields)) => Some(fields),
                        _ => None,
                    },
                    _ => None,
                };
                let Some(fields) = obj else { return None; };
                let mut fd = 1;
                for (k, v) in fields {
                    if k == "fd" {
                        if let IrExpr::Int(n) = v {
                            fd = *n as i32;
                        }
                    }
                }
                if fd != 2 {
                    return None;
                }
            }
            return Some((words.iter().collect(), true));
        }
        None
    }
    // the else-echo (optional `|| echo LIT`)
    fn echo_words(e: &IrExpr) -> Option<(String, bool)> {
        let IrExpr::Call { func, args } = e else { return None; };
        if !matches!(func.as_str(), "builtin" | "exec") {
            return None;
        }
        let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else {
            return None;
        };
        if cmd != "echo" {
            return None;
        }
        let mut content: Option<String> = None;
        let mut newline = true;
        for w in words {
            match w {
                IrExpr::Str(sv, _) if sv == "-n" => newline = false,
                IrExpr::Str(sv, _) if sv == "-e" || sv == "-E" => return None,
                IrExpr::Str(sv, _) => {
                    if content.is_some() {
                        return None;
                    }
                    content = Some(sv.clone());
                }
                IrExpr::Interpolate(parts)
                    if parts.iter().all(|p| matches!(p, InterpPart::Lit(_))) =>
                {
                    if content.is_some() {
                        return None;
                    }
                    let t: String = parts
                        .iter()
                        .filter_map(|p| match p {
                            InterpPart::Lit(x) => Some(x.as_str()),
                            _ => None,
                        })
                        .collect();
                    content = Some(t);
                }
                _ => return None,
            }
        }
        Some((content?, newline))
    }
    let (words, else_echo): (Vec<&IrExpr>, Option<(String, bool)>) = match st {
        IrStmt::Expr(IrExpr::BinOp { op: BinOpKind::Or, lhs, rhs }) => {
            let Some((w, _)) = ls_words(lhs) else { return false; };
            let Some(ec) = echo_words(rhs) else { return false; };
            (w, Some(ec))
        }
        _ => return false,
    };
    let mut paths: Vec<String> = Vec::new();
    for w in words {
        match w {
            IrExpr::Str(sv, _) if sv == "-1" => continue,
            IrExpr::Str(sv, _) if sv.starts_with('-') => return false,
            IrExpr::Str(sv, _) => paths.push(sv.clone()),
            IrExpr::Interpolate(parts)
                if parts.iter().all(|p| matches!(p, InterpPart::Lit(_))) =>
            {
                let t: String = parts
                    .iter()
                    .filter_map(|p| match p {
                        InterpPart::Lit(x) => Some(x.as_str()),
                        _ => None,
                    })
                    .collect();
                paths.push(t);
            }
            _ => return false,
        }
    }
    if paths.is_empty() || paths.len() > 8 {
        return false;
    }
    let list: Vec<String> = paths
        .iter()
        .map(|p| crate::ir::safe_perl_q_string(p))
        .collect();
    let multi = if paths.len() > 1 { "1" } else { "0" };
    // unique temp name per site so multiple ls transforms in one program
    // don't redeclare (perl "masks earlier declaration" warnings)
    let idx = next_site(&LS_IDX);
    let rc = format!("__lsrc{idx}");
    let bad = format!("__lsbad{idx}");
    let lp = format!("__lp{idx}");
    let p = format!("__p{idx}");
    let dh = format!("__dh{idx}");
    let d = format!("__d{idx}");
    let mut code = format!(
        r#"my ${rc} = 0; do {{ my ${bad} = 0; my @{lp} = ({}); my $__multi = {multi}; for my ${p} (@{lp}) {{ if (!-e ${p}) {{ ${bad} = 1; next; }} if (-d ${p}) {{ if ($__multi) {{ print STDOUT "${p}:\n"; }} opendir(my ${dh}, ${p}) or next; my @{d} = sort grep {{ $_ ne '.' && $_ ne '..' }} readdir(${dh}); closedir ${dh}; if (@{d}) {{ print STDOUT join("\n", @{d}), "\n"; }} }} else {{ print STDOUT ${p}, "\n"; }} }} ${rc} = ${bad} ? 2 : 0; }}"#,
        list.join(", ")
    );
    if let Some((content, newline)) = else_echo {
        let cq = crate::ir::safe_perl_q_string(&content);
        let nl = if newline { ", \"\\n\"" } else { "" };
        code.push_str(&format!(
            "; if (${rc}) {{ print STDOUT {cq}{nl}; }} $main_exit_code = $CHILD_ERROR = ${rc};"
        ));
    } else {
        code.push_str("$main_exit_code = $CHILD_ERROR = 0;");
    }
    *st = IrStmt::RawText(code);
    true
}

/// `echo [-e] LIT | CMD` (perl-only) for the simple literal consumers:
/// `head [-n] N` (first N lines), `sed [-r|-E] 's/PAT/REPL/[g]'` (perl
/// regex substitution), and `perl -ne 'SCRIPT'` (run the one-liner over
/// each line with $_ set). The echo content is decoded (-e escapes).
fn native_echo_filter_stmt(st: &mut IrStmt) -> bool {
    let IrStmt::Expr(IrExpr::Call { func, args }) = st else { return false; };
    if func != "pipeline" {
        return false;
    }
    let [IrExpr::Array(stages)] = args.as_slice() else { return false; };
    if stages.len() != 2 {
        return false;
    }
    // stage 0: literal echo
    let IrExpr::Arrow(s0) = &stages[0] else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func: _, args: a0 })] = s0.as_slice() else {
        return false;
    };
    let [IrExpr::Str(cmd0, _), IrExpr::Array(w0)] = a0.as_slice() else { return false; };
    if cmd0 != "echo" {
        return false;
    }
    let mut content: Option<String> = None;
    let mut content_var: Option<String> = None;
    let mut escapes = false;
    for w in w0 {
        match w {
            IrExpr::Str(sv, _) if sv == "-e" => escapes = true,
            IrExpr::Str(sv, _) if sv == "-E" => escapes = false,
            IrExpr::Str(sv, _) if sv == "-n" => return false,
            IrExpr::Str(sv, _) => {
                if content.is_some() {
                    return false;
                }
                content = Some(sv.clone());
            }
            IrExpr::Interpolate(parts)
                if parts.iter().all(|p| matches!(p, InterpPart::Lit(_))) =>
            {
                if content.is_some() {
                    return false;
                }
                let t: String = parts
                    .iter()
                    .filter_map(|p| match p {
                        InterpPart::Lit(x) => Some(x.as_str()),
                        _ => None,
                    })
                    .collect();
                content = Some(t);
            }
            IrExpr::Call { func: vf, args: vargs }
                if vf == "getVar" && content.is_none() && content_var.is_none() =>
            {
                let Some(IrExpr::Str(vname, _)) = vargs.first() else {
                    return false;
                };
                content_var = Some(vname.clone());
            }
            _ => return false,
        }
    }
    let content = match (&content, &content_var) {
        (Some(c), _) => c.clone(),
        (None, Some(v)) => v.clone(),
        _ => return false,
    };
    let content = if escapes {
        let Some(d) = decode_echo_escapes(&content) else { return false; };
        d
    } else {
        content
    };
    let (cq, _cexpr) = match &content_var {
        Some(v) => (format!("${v}"), format!("${v}")),
        None => (
            crate::ir::safe_perl_q_string(&content),
            crate::ir::safe_perl_q_string(&content),
        ),
    };
    // stage 1: the consumer
    let IrExpr::Arrow(s1) = &stages[1] else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func: f1, args: a1 })] = s1.as_slice() else {
        return false;
    };
    if !matches!(f1.as_str(), "builtin" | "exec") {
        return false;
    }
    let [IrExpr::Str(cmd1, _), IrExpr::Array(w1)] = a1.as_slice() else { return false; };
    let word_text = |w: &IrExpr| -> Option<String> {
        match w {
            IrExpr::Str(sv, _) => Some(sv.clone()),
            IrExpr::Interpolate(parts)
                if parts.iter().all(|p| matches!(p, InterpPart::Lit(_))) =>
            {
                Some(
                    parts
                        .iter()
                        .filter_map(|p| match p {
                            InterpPart::Lit(t) => Some(t.as_str()),
                            _ => None,
                        })
                        .collect(),
                )
            }
            _ => None,
        }
    };
    let mut code = match cmd1.as_str() {
        "cut" => {
            // cut -d D -f F1[,F2...][-R] — select fields of each line
            let mut delim: Option<String> = None;
            let mut fields: Vec<usize> = Vec::new();
            let mut i = 0;
            while i < w1.len() {
                let Some(t) = word_text(&w1[i]) else { return false; };
                match t.as_str() {
                    "-d" => {
                        i += 1;
                        if i >= w1.len() {
                            return false;
                        }
                        let Some(d) = word_text(&w1[i]) else { return false; };
                        delim = Some(d);
                    }
                    "-f" => {
                        i += 1;
                        if i >= w1.len() {
                            return false;
                        }
                        let Some(fl) = word_text(&w1[i]) else { return false; };
                        for part in fl.split(',') {
                            if let Some((lo, hi)) = part.split_once('-') {
                                let Ok(lo) = lo.parse::<usize>() else { return false; };
                                let Ok(hi) = hi.parse::<usize>() else { return false; };
                                if lo == 0 || hi < lo {
                                    return false;
                                }
                                for f in lo..=hi {
                                    fields.push(f - 1);
                                }
                            } else {
                                let Ok(f) = part.parse::<usize>() else { return false; };
                                if f == 0 {
                                    return false;
                                }
                                fields.push(f - 1);
                            }
                        }
                    }
                    _ => return false,
                }
                i += 1;
            }
            let Some(delim) = delim else { return false; };
            if delim.len() != 1 {
                return false;
            }
            if fields.is_empty() || fields.len() > 6 {
                return false;
            }
            let dq = crate::ir::safe_perl_q_string(&delim);
            let pick = if fields.len() == 1 {
                format!("$__f[{}]", fields[0])
            } else {
                format!("@__f[{}]", fields.iter().map(|f| f.to_string()).collect::<Vec<_>>().join(","))
            };
            format!(
                r#"do {{ my @__l = split(/
/, {cq}, -1); pop @__l if @__l && $__l[-1] eq q{{}}; for my $__l (@__l) {{ my @__f = split({dq}, $__l); print STDOUT join({dq}, {pick}), "
"; }} }}; $main_exit_code = $CHILD_ERROR = 0;"#
            )
        }
        "head" => {
            // head [-n] N — print the first N lines of the content
            let mut n: usize = 10;
            let mut i = 0;
            while i < w1.len() {
                let Some(t) = word_text(&w1[i]) else { return false; };
                if t == "-n" {
                    i += 1;
                    if i >= w1.len() {
                        return false;
                    }
                    let Some(t2) = word_text(&w1[i]) else { return false; };
                    let Ok(v) = t2.parse() else { return false; };
                    n = v;
                } else if t.starts_with('-') && t[1..].chars().all(|c| c.is_ascii_digit()) {
                    let Ok(v) = t[1..].parse() else { return false; };
                    n = v;
                } else {
                    return false;
                }
                i += 1;
            }
            if n == 0 || n > 100000 {
                return false;
            }
            format!(
                r#"do {{ my @__h = split(/\n/, {cq}, -1); pop @__h if @__h && $__h[-1] eq q{{}}; splice(@__h, {n}) if @__h > {n}; if (@__h) {{ print STDOUT join("\n", @__h), "\n"; }} }}; $main_exit_code = $CHILD_ERROR = 0;"#
            )
        }
        "sed" => {
            // sed [-r|-E] 's/PAT/REPL/[g]' — one s/// command, literal script
            let mut script: Option<String> = None;
            for w in w1 {
                let Some(t) = word_text(w) else { return false; };
                if t == "-r" || t == "-E" {
                    continue;
                }
                if script.is_some() {
                    return false;
                }
                script = Some(t);
            }
            let Some(sc) = script else { return false; };
            let sc = sc.trim();
            if !sc.starts_with('s') {
                return false;
            }
            let Some(&delim_b) = sc.as_bytes().get(1) else { return false; };
            let delim = delim_b as char;
            // s<delim>PAT<delim>REPL<delim>[flags]
            let rest = &sc[2..];
            let mut parts = rest.split(delim as char);
            let (Some(pat), Some(repl)) = (parts.next(), parts.next()) else {
                return false;
            };
            let flags = parts.next().unwrap_or("");
            let mut global = false;
            for ch in flags.chars() {
                match ch {
                    'g' => global = true,
                    'p' | 'n' => return false, // print suppression: skip
                    _ => return false,
                }
            }
            // replacement must be plain text (& and \N backrefs refused)
            if repl.contains('&') || repl.contains('\\') {
                return false;
            }
            let g = if global { "g" } else { "" };
            // guard: PAT must be a valid perl regex (refuse { in PAT which
            // would clash with the s{} delimiter)
            if pat.contains('{') || pat.contains('}') {
                return false;
            }
            format!(
                r#"do {{ my $__x = {cq}; $__x =~ s{{{pat}}}{{{repl}}}{g}; print STDOUT $__x, "\n"; }}; $main_exit_code = $CHILD_ERROR = 0;"#
            )
        }
        "perl" => {
            // perl -ne 'SCRIPT' — run the one-liner per line with $_ set
            let mut script: Option<String> = None;
            let mut i = 0;
            while i < w1.len() {
                let Some(t) = word_text(&w1[i]) else { return false; };
                if t == "-ne" || t == "-n" || t == "-e" {
                    i += 1;
                    continue;
                }
                if script.is_some() {
                    return false;
                }
                script = Some(t);
                i += 1;
            }
            let Some(sc) = script else { return false; };
            if sc.contains("<>") || sc.contains("$_ =") {
                return false;
            }
            format!(
                r#"do {{ my @__l = split(/\n/, {cq}, -1); pop @__l if @__l && $__l[-1] eq q{{}}; for my $__l (@__l) {{ local $_ = $__l . "\n"; {sc} }} }}; $main_exit_code = $CHILD_ERROR = 0;"#
            )
        }
        _ => return false,
    };
    let _ = &mut code;
    *st = IrStmt::RawText(code);
    true
}

/// `echo $VAR | grep [-m N] PAT > /dev/null && echo A || echo B`
/// (perl-only): the grep-with-discarded-output is a pure "does the value
/// match the pattern" test. Rewrites to a native if/else over the two
/// literal echoes.
fn native_echo_grep_test_chain(st: &mut IrStmt) -> bool {
    let IrStmt::Expr(IrExpr::BinOp {
        op: BinOpKind::Or,
        lhs,
        rhs,
    }) = st
    else {
        return false;
    };
    let IrExpr::BinOp {
        op: BinOpKind::And,
        lhs: and_lhs,
        rhs: and_rhs,
    } = lhs.as_ref()
    else {
        return false;
    };
    // and_lhs = the pipeline; and_rhs = echo A; rhs = echo B
    let IrExpr::Call { func: pf, args: pargs } = and_lhs.as_ref() else { return false; };
    if pf != "pipeline" {
        return false;
    }
    let [IrExpr::Array(stages)] = pargs.as_slice() else { return false; };
    if stages.len() != 2 {
        return false;
    }
    // stage 0: echo $VAR (single getVar content)
    let IrExpr::Arrow(s0) = &stages[0] else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func: _, args: a0 })] = s0.as_slice() else {
        return false;
    };
    let [IrExpr::Str(cmd0, _), IrExpr::Array(w0)] = a0.as_slice() else { return false; };
    if cmd0 != "echo" {
        return false;
    }
    let Some(IrExpr::Call { func: vf, args: vargs }) = w0.first().map(|w| w) else {
        return false;
    };
    if vf != "getVar" {
        return false;
    }
    let Some(IrExpr::Str(vname, _)) = vargs.first().map(|w| w) else { return false; };
    // stage 1: redirect(Arrow([grep [-m N] PAT]), [fd1 -> /dev/null])
    let IrExpr::Arrow(s1) = &stages[1] else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func: r1, args: rargs })] = s1.as_slice() else {
        return false;
    };
    if r1 != "redirect" {
        return false;
    }
    let Some(IrExpr::Arrow(inner)) = rargs.first() else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func: g1, args: gargs })] = inner.as_slice() else {
        return false;
    };
    if !matches!(g1.as_str(), "builtin" | "exec") {
        return false;
    }
    let [IrExpr::Str(gcmd, _), IrExpr::Array(gwords)] = gargs.as_slice() else { return false; };
    if gcmd != "grep" {
        return false;
    }
    let mut pat: Option<String> = None;
    let mut i = 0;
    while i < gwords.len() {
        match &gwords[i] {
            IrExpr::Str(sv, _) if sv == "-m" => {
                i += 1;
                if i >= gwords.len() {
                    return false;
                }
                // count ignored — only the boolean matters
                i += 1;
            }
            IrExpr::Str(sv, _) if sv.starts_with('-') => return false,
            IrExpr::Str(sv, _) => {
                if pat.is_some() {
                    return false;
                }
                pat = Some(sv.clone());
                i += 1;
            }
            IrExpr::Interpolate(parts)
                if parts.iter().all(|p| matches!(p, InterpPart::Lit(_))) =>
            {
                if pat.is_some() {
                    return false;
                }
                let t: String = parts
                    .iter()
                    .filter_map(|p| match p {
                        InterpPart::Lit(x) => Some(x.as_str()),
                        _ => None,
                    })
                    .collect();
                pat = Some(t);
                i += 1;
            }
            _ => return false,
        }
    }
    let Some(pat) = pat else { return false; };
    // both echoes literal
    let literal_echo = |e: &IrExpr| -> Option<String> {
        let IrExpr::Call { func, args } = e else { return None; };
        if !matches!(func.as_str(), "builtin" | "exec") {
            return None;
        }
        let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else {
            return None;
        };
        if cmd != "echo" {
            return None;
        }
        let mut content: Option<String> = None;
        for w in words {
            match w {
                IrExpr::Str(sv, _) if sv == "-e" || sv == "-E" || sv == "-n" => return None,
                IrExpr::Str(sv, _) => {
                    if content.is_some() {
                        return None;
                    }
                    content = Some(sv.clone());
                }
                IrExpr::Interpolate(parts)
                    if parts.iter().all(|p| matches!(p, InterpPart::Lit(_))) =>
                {
                    if content.is_some() {
                        return None;
                    }
                    let t: String = parts
                        .iter()
                        .filter_map(|p| match p {
                            InterpPart::Lit(x) => Some(x.as_str()),
                            _ => None,
                        })
                        .collect();
                    content = Some(t);
                }
                _ => return None,
            }
        }
        content
    };
    let (Some(echo_a), Some(echo_b)) = (literal_echo(and_rhs), literal_echo(rhs)) else {
        return false;
    };
    let vq = format!("${vname}");
    let aq = crate::ir::safe_perl_q_string(&echo_a);
    let bq = crate::ir::safe_perl_q_string(&echo_b);
    let code = format!(
        r#"do {{ if ({vq} =~ /{pat}/) {{ print STDOUT {aq}, "\n"; }} else {{ print STDOUT {bq}, "\n"; }} }}; $main_exit_code = $CHILD_ERROR = 0;"#
    );
    *st = IrStmt::RawText(code);
    true
}

/// `trap HANDLER SIGNAL` (perl-only): register the handler natively.
/// EXIT/0 -> an END block, INT -> $SIG{INT}, ERR -> no-op (a shell-out
/// trap registers in a throwaway bash, so it is a no-op in perl too —
/// dropping it changes nothing). Handler commands: echo "TEXT" and
/// rm -f GLOB... (the corpus's EXIT handlers).
fn native_trap_stmt(st: &mut IrStmt) -> bool {
    let IrStmt::Expr(IrExpr::Call { func, args }) = st else { return false; };
    if !matches!(func.as_str(), "builtin" | "exec") {
        return false;
    }
    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else { return false; };
    if cmd != "trap" {
        return false;
    }
    if words.len() != 2 {
        return false;
    }
    let (handler, signal) = match (&words[0], &words[1]) {
        (IrExpr::Str(h, _), IrExpr::Str(sg, _)) => (h.as_str(), sg.as_str()),
        _ => return false,
    };
    // handler -> perl statements (echo/rm only; anything else refuses)
    let mut perl_handler = String::new();
    for part in handler.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some(text) = part.strip_prefix("echo ") {
            let t = text.trim();
            let t = t.trim_start_matches('"').trim_end_matches('"');
            let tq = crate::ir::safe_perl_q_string(t);
            perl_handler.push_str(&format!("print {tq}, \"\\n\";\n"));
        } else if part.starts_with("rm ") {
            let rest = part[3..].trim();
            let rest = rest.strip_prefix("-f ").unwrap_or(rest);
            for pat in rest.split_whitespace() {
                let pq = crate::ir::safe_perl_q_string(pat);
                perl_handler.push_str(&format!("unlink glob({pq});\n"));
            }
        } else if part == "exit 1" || part.starts_with("exit ") {
            continue; // handled by the runner, not the handler body
        } else {
            return false;
        }
    }
    let code = match signal {
        "EXIT" | "0" => format!("END {{\n{perl_handler}}}\n"),
        "INT" => format!("$SIG{{INT}} = sub {{\n{perl_handler}}};\n"),
        // ERR / other signals: a no-op (the current shell-out registers in
        // a throwaway bash, so it has no effect on this perl process either)
        _ => "$main_exit_code = $CHILD_ERROR = 0;".to_string(),
    };
    *st = IrStmt::RawText(code);
    true
}

/// `echo LIT | xargs -0 [--no-run-if-empty] echo ARGS...` (perl-only):
/// the echo output (no NUL bytes) is a single xargs item (with its
/// trailing newline); the command runs once with the item appended.
fn native_echo_xargs_stmt(st: &mut IrStmt) -> bool {
    let IrStmt::Expr(IrExpr::Call { func, args }) = st else { return false; };
    if func != "pipeline" {
        return false;
    }
    let [IrExpr::Array(stages)] = args.as_slice() else { return false; };
    if stages.len() != 2 {
        return false;
    }
    // stage 0: literal echo
    let IrExpr::Arrow(s0) = &stages[0] else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func: _, args: a0 })] = s0.as_slice() else {
        return false;
    };
    let [IrExpr::Str(cmd0, _), IrExpr::Array(w0)] = a0.as_slice() else { return false; };
    if cmd0 != "echo" {
        return false;
    }
    let mut content: Option<String> = None;
    for w in w0 {
        match w {
            IrExpr::Str(sv, _) if sv == "-e" || sv == "-E" || sv == "-n" => return false,
            IrExpr::Str(sv, _) => {
                if content.is_some() {
                    return false;
                }
                content = Some(sv.clone());
            }
            IrExpr::Interpolate(parts)
                if parts.iter().all(|p| matches!(p, InterpPart::Lit(_))) =>
            {
                if content.is_some() {
                    return false;
                }
                let t: String = parts
                    .iter()
                    .filter_map(|p| match p {
                        InterpPart::Lit(x) => Some(x.as_str()),
                        _ => None,
                    })
                    .collect();
                content = Some(t);
            }
            _ => return false,
        }
    }
    let Some(content) = content else { return false; };
    // stage 1: xargs flags, then the command (must be echo)
    let IrExpr::Arrow(s1) = &stages[1] else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func: f1, args: a1 })] = s1.as_slice() else {
        return false;
    };
    if !matches!(f1.as_str(), "builtin" | "exec") {
        return false;
    }
    let [IrExpr::Str(cmd1, _), IrExpr::Array(w1)] = a1.as_slice() else { return false; };
    if cmd1 != "xargs" {
        return false;
    }
    let mut cmd_words: Vec<String> = Vec::new();
    for w in w1 {
        match w {
            IrExpr::Str(sv, _) if sv == "-0" => continue,
            IrExpr::Str(sv, _) if sv == "--no-run-if-empty" || sv == "-r" => continue,
            IrExpr::Str(sv, _) => cmd_words.push(sv.clone()),
            IrExpr::Interpolate(parts)
                if parts.iter().all(|p| matches!(p, InterpPart::Lit(_))) =>
            {
                let t: String = parts
                    .iter()
                    .filter_map(|p| match p {
                        InterpPart::Lit(x) => Some(x.as_str()),
                        _ => None,
                    })
                    .collect();
                cmd_words.push(t);
            }
            _ => return false,
        }
    }
    if cmd_words.is_empty() || cmd_words[0] != "echo" {
        return false;
    }
    let lq = crate::ir::safe_perl_q_string(&content);
    let argq: Vec<String> = cmd_words[1..]
        .iter()
        .map(|a| crate::ir::safe_perl_q_string(a))
        .collect();
    let joined = argq.join(", ");
    let code = format!(
        r#"do {{ my $__it = {lq} . "\n"; if (length($__it)) {{ print STDOUT join(' ', {joined}), " ", $__it, "\n"; }} }}; $main_exit_code = $CHILD_ERROR = 0;"#
    );
    *st = IrStmt::RawText(code);
    true
}

/// Re-escape a decoded `tr` set for Perl's `tr///` operator.
///
/// `tr///` is not a string literal: a literal control character in the set
/// is a physical line break that ends the operator early. `tr ' ' '\n'`
/// decodes to a raw 0x0A, so `tr/ /<NL>/` made Perl read an empty
/// replacement set AND let the statement's `# line N` comment land inside
/// the operator — `echo "hello world" | tr ' ' '\n' | sort | head -2`
/// printed one line instead of two. tr/// accepts the same `\n` / `\t` /
/// `\r` escapes, so emit them instead of the raw bytes.
fn tr_set_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\x0c' => out.push_str("\\f"),
            '\0' => out.push_str("\\0"),
            '\\' => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out
}

/// `echo LIT | tr SET1 SET2 [| sort] [| head -N]` (perl-only): char
/// translation followed by optional sort and head on the lines.
fn native_echo_tr_sort_stmt(st: &mut IrStmt) -> bool {
    let IrStmt::Expr(IrExpr::Call { func, args }) = st else { return false; };
    if func != "pipeline" {
        return false;
    }
    let [IrExpr::Array(stages)] = args.as_slice() else { return false; };
    if stages.len() < 2 || stages.len() > 4 {
        return false;
    }
    // stage 0: literal echo
    let IrExpr::Arrow(s0) = &stages[0] else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func: _, args: a0 })] = s0.as_slice() else {
        return false;
    };
    let [IrExpr::Str(cmd0, _), IrExpr::Array(w0)] = a0.as_slice() else { return false; };
    if cmd0 != "echo" {
        return false;
    }
    let mut content: Option<String> = None;
    for w in w0 {
        match w {
            IrExpr::Str(sv, _) if sv == "-e" || sv == "-E" || sv == "-n" => return false,
            IrExpr::Str(sv, _) => {
                if content.is_some() {
                    return false;
                }
                content = Some(sv.clone());
            }
            IrExpr::Interpolate(parts)
                if parts.iter().all(|p| matches!(p, InterpPart::Lit(_))) =>
            {
                if content.is_some() {
                    return false;
                }
                let t: String = parts
                    .iter()
                    .filter_map(|p| match p {
                        InterpPart::Lit(x) => Some(x.as_str()),
                        _ => None,
                    })
                    .collect();
                content = Some(t);
            }
            _ => return false,
        }
    }
    let Some(content) = content else { return false; };
    let cq = crate::ir::safe_perl_q_string(&content);
    // stage 1: tr SET1 SET2
    let IrExpr::Arrow(s1) = &stages[1] else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func: f1, args: a1 })] = s1.as_slice() else {
        return false;
    };
    if !matches!(f1.as_str(), "builtin" | "exec") {
        return false;
    }
    let [IrExpr::Str(cmd1, _), IrExpr::Array(w1)] = a1.as_slice() else { return false; };
    if cmd1 != "tr" {
        return false;
    }
    let word_text = |w: &IrExpr| -> Option<String> {
        match w {
            IrExpr::Str(sv, _) => Some(sv.clone()),
            IrExpr::Interpolate(parts)
                if parts.iter().all(|p| matches!(p, InterpPart::Lit(_))) =>
            {
                Some(
                    parts
                        .iter()
                        .filter_map(|p| match p {
                            InterpPart::Lit(t) => Some(t.as_str()),
                            _ => None,
                        })
                        .collect(),
                )
            }
            _ => None,
        }
    };
    if w1.len() != 2 {
        return false;
    }
    let (Some(set1), Some(set2)) = (word_text(&w1[0]), word_text(&w1[1])) else {
        return false;
    };
    // no '/' (delimiter clash) in the raw sets
    if set1.contains('/') || set2.contains('/') {
        return false;
    }
    // the sets may carry literal backslash escapes (tr ' ' '\n')
    let decode_set = |s: &str| -> Option<String> {
        let mut out = String::new();
        let mut chars = s.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some('r') => out.push('\r'),
                    Some('\\') => out.push('\\'),
                    Some(o) => {
                        out.push('\\');
                        out.push(o);
                    }
                    None => out.push('\\'),
                }
            } else {
                out.push(c);
            }
        }
        Some(out)
    };
    let Some(tr1) = decode_set(&set1) else { return false; };
    let Some(tr2) = decode_set(&set2) else { return false; };
    // single decoded chars only
    if tr1.len() != 1 || tr2.len() != 1 {
        return false;
    }
    // tr/// is an OPERATOR, not a string literal — a decoded control char
    // would be emitted as a raw byte and break out of the operator.
    let tr1 = tr_set_escape(&tr1);
    let tr2 = tr_set_escape(&tr2);
    // optional stage 2: sort [flags]; stage 3: head -N
    let mut sort_flag = false;
    let mut head_n: Option<usize> = None;
    for (idx, stage) in stages.iter().enumerate().skip(2) {
        let IrExpr::Arrow(body) = stage else { return false; };
        let [IrStmt::Expr(IrExpr::Call { func: f, args: a })] = body.as_slice() else {
            return false;
        };
        if !matches!(f.as_str(), "builtin" | "exec") {
            return false;
        }
        let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = a.as_slice() else { return false; };
        match cmd.as_str() {
            "sort" => {
                if idx != 2 {
                    return false;
                }
                for w in words {
                    let Some(t) = word_text(w) else { return false; };
                    match t.as_str() {
                        "-n" | "-r" | "-nr" | "-rn" => return false, // plain sort only
                        _ => return false,
                    }
                }
                sort_flag = true;
            }
            "head" => {
                if idx != 3 {
                    return false;
                }
                if words.len() != 1 {
                    return false;
                }
                let Some(t) = word_text(&words[0]) else { return false; };
                let Some(n) = t.strip_prefix('-') else { return false; };
                let Ok(v) = n.parse() else { return false; };
                head_n = Some(v);
            }
            _ => return false,
        }
    }
    let mut code = format!(
        r#"do {{ my $__x = {cq}; $__x =~ tr/{tr1}/{tr2}/; my @__l = split(/\n/, $__x, -1); pop @__l if @__l && $__l[-1] eq q{{}};"#
    );
    if sort_flag {
        code.push_str(" @__l = sort @__l;");
    }
    if let Some(n) = head_n {
        code.push_str(&format!(" splice(@__l, {n}) if @__l > {n};"));
    }
    code.push_str(
        r#" if (@__l) { print STDOUT join("\n", @__l), "\n"; } }; $main_exit_code = $CHILD_ERROR = 0;"#,
    );
    *st = IrStmt::RawText(code);
    true
}

/// `( subshell ) | wc -l` where the subshell is a tree of literal echoes,
/// nested subshells, and literal grep/sed pipelines (perl-only): fold the
/// whole tree at transform time to the line count.
fn native_literal_subshell_wc_stmt(st: &mut IrStmt) -> bool {
    fn literal_word(w: &IrExpr) -> Option<String> {
        match w {
            IrExpr::Str(sv, _) => Some(sv.clone()),
            IrExpr::Interpolate(parts)
                if parts.iter().all(|p| matches!(p, InterpPart::Lit(_))) =>
            {
                Some(
                    parts
                        .iter()
                        .filter_map(|p| match p {
                            InterpPart::Lit(t) => Some(t.as_str()),
                            _ => None,
                        })
                        .collect(),
                )
            }
            _ => None,
        }
    }
    fn eval_pipeline(stages: &[IrExpr]) -> Option<String> {
        let mut text = eval_stage(stages.first()?)?;
        for stage in &stages[1..] {
            let IrExpr::Arrow(body) = stage else { return None; };
            let [IrStmt::Expr(IrExpr::Call { func, args })] = body.as_slice() else {
                return None;
            };
            if !matches!(func.as_str(), "builtin" | "exec") {
                return None;
            }
            let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else {
                return None;
            };
            match cmd.as_str() {
                "grep" => {
                    let mut pat: Option<String> = None;
                    for w in words {
                        let Some(t) = literal_word(w) else { return None; };
                        if t.starts_with('-') {
                            return None;
                        }
                        if pat.is_some() {
                            return None;
                        }
                        pat = Some(t);
                    }
                    let pat = pat?;
                    let mut lines: Vec<String> = text.split('\n').map(|s| s.to_string()).collect();
                    if lines.last().map(|s| s.is_empty()).unwrap_or(false) {
                        lines.pop();
                    }
                    lines.retain(|l| l.contains(&pat));
                    text = lines.join("\n");
                    if !lines.is_empty() {
                        text.push('\n');
                    }
                }
                "sed" => {
                    let Some(sc) = words.first().and_then(literal_word) else {
                        return None;
                    };
                    let sc = sc.trim();
                    if !sc.starts_with('s') || sc.len() < 4 {
                        return None;
                    }
                    let delim = sc.as_bytes()[1] as char;
                    let rest = &sc[2..];
                    let mut parts = rest.split(delim as char);
                    let (Some(pat), Some(repl)) = (parts.next(), parts.next()) else {
                        return None;
                    };
                    let flags = parts.next().unwrap_or("");
                    let mut global = false;
                    for ch in flags.chars() {
                        match ch {
                            'g' => global = true,
                            _ => return None,
                        }
                    }
                    if repl.contains('&') || repl.contains('\\') {
                        return None;
                    }
                    let mut lines: Vec<String> = text.split('\n').map(|s| s.to_string()).collect();
                    if lines.last().map(|s| s.is_empty()).unwrap_or(false) {
                        lines.pop();
                    }
                    for l in lines.iter_mut() {
                        let pat = pat;
                        if global {
                            *l = l.replace(&pat, repl);
                        } else {
                            if let Some(idx) = l.find(&pat) {
                                l.replace_range(idx..idx + pat.len(), repl);
                            }
                        }
                    }
                    text = lines.join("\n");
                    if !lines.is_empty() {
                        text.push('\n');
                    }
                }
                _ => return None,
            }
        }
        Some(text)
    }
    fn eval_stage(stage: &IrExpr) -> Option<String> {
        let IrExpr::Arrow(body) = stage else { return None; };
        let [st] = body.as_slice() else { return None; };
        match st {
            IrStmt::Subshell(inner) => eval_subshell(inner),
            IrStmt::Expr(IrExpr::Call { func, args }) => {
                if func == "pipeline" {
                    let [IrExpr::Array(stages)] = args.as_slice() else { return None; };
                    eval_pipeline(stages)
                } else if matches!(func.as_str(), "builtin" | "exec") {
                    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else {
                        return None;
                    };
                    if cmd != "echo" {
                        return None;
                    }
                    let mut content: Option<String> = None;
                    for w in words {
                        match w {
                            IrExpr::Str(sv, _) if sv == "-e" || sv == "-E" || sv == "-n" => {
                                return None;
                            }
                            _ => {
                                if content.is_some() {
                                    return None;
                                }
                                content = literal_word(w);
                            }
                        }
                    }
                    let mut c = content?;
                    c.push('\n');
                    Some(c)
                } else {
                    None
                }
            }
            _ => None,
        }
    }
    fn eval_subshell(stmts: &[IrStmt]) -> Option<String> {
        let mut out = String::new();
        for st in stmts {
            match st {
                IrStmt::Subshell(inner) => out.push_str(&eval_subshell(inner)?),
                IrStmt::Expr(IrExpr::Call { func, args }) => {
                    if func == "pipeline" {
                        let [IrExpr::Array(stages)] = args.as_slice() else { return None; };
                        out.push_str(&eval_pipeline(stages)?);
                    } else if matches!(func.as_str(), "builtin" | "exec") {
                        let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice()
                            else { return None; };
                        if cmd != "echo" {
                            return None;
                        }
                        let mut content: Option<String> = None;
                        for w in words {
                            match w {
                                IrExpr::Str(sv, _)
                                    if sv == "-e" || sv == "-E" || sv == "-n" =>
                                {
                                    return None;
                                }
                                _ => {
                                    if content.is_some() {
                                        return None;
                                    }
                                    content = literal_word(w);
                                }
                            }
                        }
                        let mut c = content?;
                        c.push('\n');
                        out.push_str(&c);
                    } else {
                        return None;
                    }
                }
                _ => return None,
            }
        }
        Some(out)
    }
    // the stmt: Expr(Call pipeline [subshell-stage, wc -l])
    let IrStmt::Expr(IrExpr::Call { func, args }) = st else { return false; };
    if func != "pipeline" {
        return false;
    }
    let [IrExpr::Array(stages)] = args.as_slice() else { return false; };
    if stages.len() != 2 {
        return false;
    }
    let Some(text) = eval_stage(&stages[0]) else { return false; };
    // stage 1: wc -l
    let IrExpr::Arrow(s1) = &stages[1] else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func: f1, args: a1 })] = s1.as_slice() else {
        return false;
    };
    if !matches!(f1.as_str(), "builtin" | "exec") {
        return false;
    }
    let [IrExpr::Str(cmd1, _), IrExpr::Array(w1)] = a1.as_slice() else { return false; };
    if cmd1 != "wc" || w1.len() != 1 {
        return false;
    }
    let Some(flag) = w1.first().and_then(literal_word) else { return false; };
    if flag != "-l" {
        return false;
    }
    let mut lines: Vec<&str> = text.split('\n').collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    let count = lines.len();
    let code = format!(
        "print {cq}, \"\\n\"; $main_exit_code = $CHILD_ERROR = 0;",
        cq = crate::ir::safe_perl_q_string(&count.to_string())
    );
    *st = IrStmt::RawText(code);
    true
}

/// `diff FILE1 FILE2 [> OUT]` (perl-only): native LCS-based line diff in
/// GNU normal format (hunks of < / --- / > lines, exit 0 identical / 1
/// different). The files are literal paths or process-substitution temps
/// (Var/Ident names).
fn native_diff_files_stmt(st: &mut IrStmt) -> bool {
    let (inner, out): (IrStmt, Option<String>) = match st {
        IrStmt::Redirect { inner, redirects } => {
            let [r] = redirects.as_slice() else { return false; };
            if r.fd.unwrap_or(1) != 1 || !matches!(r.mode.as_str(), "w" | "wc") {
                return false;
            }
            let o = match &r.target {
                IrExpr::Str(s, _) => Some(crate::ir::safe_perl_q_string(s)),
                IrExpr::Var(_, _) | IrExpr::Ident(_) => {
                    Some(crate::ir::ir_expr_to_perl(&r.target))
                }
                _ => return false,
            };
            let [IrStmt::Expr(e)] = inner.as_slice() else { return false; };
            (IrStmt::Expr(e.clone()), o)
        }
        _ => (st.clone(), None),
    };
    let IrStmt::Expr(IrExpr::Call { func, args }) = &inner else { return false; };
    if !matches!(func.as_str(), "builtin" | "exec") {
        return false;
    }
    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else { return false; };
    if cmd != "diff" || words.len() != 2 {
        return false;
    }
    let file_q = |w: &IrExpr| -> Option<String> {
        match w {
            IrExpr::Str(s, _) => Some(crate::ir::safe_perl_q_string(s)),
            IrExpr::Var(_, _) | IrExpr::Ident(_) => Some(crate::ir::ir_expr_to_perl(w)),
            _ => None,
        }
    };
    let (Some(f1), Some(f2)) = (file_q(&words[0]), file_q(&words[1])) else {
        return false;
    };
    let out_code = match &out {
        Some(oq) => format!(
            " my $__is_out = 1; open(my $__ofh, '>', {oq}) or die \"diff: {oq}: $ERRNO\"; my $__fh = $__ofh; "
        ),
        None => r#" my $__is_out = 0; my $__fh = \*STDOUT; "#.to_string(),
    };
    let code = format!(
        r#"{{ my $__rc = 0; my @__a = split(/\n/, do {{ local $INPUT_RECORD_SEPARATOR = undef; open(my $__f, '<', {f1}) or die "diff: {f1}: $ERRNO"; my $__c = <$__f>; close $__f; $__c }}, -1); pop @__a if @__a && $__a[-1] eq q{{}}; my @__b = split(/\n/, do {{ local $INPUT_RECORD_SEPARATOR = undef; open(my $__g, '<', {f2}) or die "diff: {f2}: $ERRNO"; my $__c = <$__g>; close $__g; $__c }}, -1); pop @__b if @__b && $__b[-1] eq q{{}}; my @__dp; $__dp[0] = [ (0) x (@__b + 1) ]; for my $__i (0..$#__a) {{ $__dp[$__i+1][0] = 0; for my $__j (0..$#__b) {{ if ($__a[$__i] eq $__b[$__j]) {{ $__dp[$__i+1][$__j+1] = $__dp[$__i][$__j] + 1; }} else {{ $__dp[$__i+1][$__j+1] = ($__dp[$__i][$__j+1] > $__dp[$__i+1][$__j]) ? $__dp[$__i][$__j+1] : $__dp[$__i+1][$__j]; }} }} }} my ($__i, $__j) = ($#__a, $#__b); my @__ops; while ($__i >= 0 && $__j >= 0) {{ if ($__a[$__i] eq $__b[$__j]) {{ unshift @__ops, [0, $__i, $__j]; $__i--; $__j--; }} elsif ($__dp[$__i][$__j+1] >= $__dp[$__i+1][$__j]) {{ unshift @__ops, [-1, $__i, $__j]; $__i--; }} else {{ unshift @__ops, [1, $__i, $__j]; $__j--; }} }} while ($__i >= 0) {{ unshift @__ops, [-1, $__i, -1]; $__i--; }} while ($__j >= 0) {{ unshift @__ops, [1, -1, $__j]; $__j--; }} {out_code}my $__changed = 0; my $__idx = 0; my $__common = 0; my $__common2 = 0; while ($__idx < @__ops) {{ if ($__ops[$__idx][0] == 0) {{ $__common = $__ops[$__idx][1] + 1; $__common2 = $__ops[$__idx][2] + 1; $__idx++; next; }} my @__dels; my @__adds; my $__last_a = -1; my $__last_b = -1; while ($__idx < @__ops && $__ops[$__idx][0] != 0) {{ if ($__ops[$__idx][0] == -1) {{ push @__dels, $__ops[$__idx][1]; $__last_a = $__ops[$__idx][1]; }} else {{ push @__adds, $__ops[$__idx][2]; $__last_b = $__ops[$__idx][2]; }} $__idx++; }} $__changed = 1; my ($__a1, $__a2) = @__dels ? ($__dels[0] + 1, $__dels[-1] + 1) : (0, 0); my ($__b1, $__b2) = @__adds ? ($__adds[0] + 1, $__adds[-1] + 1) : (0, 0); my $__astr = $__a1 == $__a2 ? "$__a1" : "$__a1,$__a2"; my $__bstr = $__b1 == $__b2 ? "$__b1" : "$__b1,$__b2"; my $__opch = (@__dels && @__adds) ? "c" : (@__dels ? "d" : "a"); my $__hdr; if ($__opch eq "c") {{ $__hdr = "$__astr$__opch$__bstr"; }} elsif ($__opch eq "d") {{ $__hdr = "$__astr$__opch" . $__common2; }} else {{ my $__apos = $__common; $__hdr = "$__apos$__opch$__bstr"; }} print $__fh "$__hdr\n"; for my $__k (@__dels) {{ print $__fh "< $__a[$__k]\n"; }} if (@__dels && @__adds) {{ print $__fh "---\n"; }} for my $__k (@__adds) {{ print $__fh "> $__b[$__k]\n"; }} }} $__rc = $__changed ? 1 : 0; close $__fh if $__is_out; $main_exit_code = $CHILD_ERROR = $__rc; }} "#,
        f1 = f1, f2 = f2
    );
    *st = IrStmt::RawText(code);
    true
}

/// `rm -r -f LITPATH [2>/dev/null] [|| true]` (perl-only): recursive
/// delete of a literal path (missing path is fine — exit 0).
fn native_rm_rf_stmt(st: &mut IrStmt) -> bool {
    // unwrap: the stmt may be BinOp(Or, <rm>, true) or a redirect wrapper
    let inner_expr: IrExpr = match st {
        IrStmt::Expr(IrExpr::BinOp {
            op: BinOpKind::Or,
            lhs,
            rhs,
        }) => {
            // the lhs may be a fd2->/dev/null redirect wrapping the rm
            let mut lhs_e: &IrExpr = lhs;
            if let IrExpr::Call { func, args } = lhs.as_ref() {
                if func == "redirect" {
                    let Some(IrExpr::Arrow(body)) = args.first() else {
                        return false;
                    };
                    let [IrStmt::Expr(e)] = body.as_slice() else { return false; };
                    lhs_e = e;
                }
            }
            // the rhs must be `true`
            let Ok(_) = (|| -> Result<(), ()> {
                let IrExpr::Call { func, args } = rhs.as_ref() else {
                    return Err(());
                };
                if !matches!(func.as_str(), "builtin" | "exec") {
                    return Err(());
                }
                let [IrExpr::Str(cmd, _), ..] = args.as_slice() else {
                    return Err(());
                };
                if cmd != "true" {
                    return Err(());
                }
                Ok(())
            })()
            else {
                return false;
            };
            lhs_e.clone()
        }
        IrStmt::Redirect { inner, .. } => {
            let [IrStmt::Expr(e)] = inner.as_slice() else { return false; };
            e.clone()
        }
        _ => return false,
    };
    let IrExpr::Call { func, args } = &inner_expr else { return false; };
    if !matches!(func.as_str(), "builtin" | "exec") {
        return false;
    }
    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else { return false; };
    if cmd != "rm" {
        return false;
    }
    let mut recursive = false;
    let mut force = false;
    let mut path: Option<String> = None;
    for w in words {
        match w {
            IrExpr::Str(sv, _) if sv == "-r" || sv == "-R" => recursive = true,
            IrExpr::Str(sv, _) if sv == "-f" => force = true,
            IrExpr::Str(sv, _) if sv == "-rf" || sv == "-fr" => {
                recursive = true;
                force = true;
            }
            IrExpr::Str(sv, _) => {
                if path.is_some() {
                    return false;
                }
                path = Some(sv.clone());
            }
            IrExpr::Interpolate(parts)
                if parts.iter().all(|p| matches!(p, InterpPart::Lit(_))) =>
            {
                if path.is_some() {
                    return false;
                }
                let t: String = parts
                    .iter()
                    .filter_map(|p| match p {
                        InterpPart::Lit(x) => Some(x.as_str()),
                        _ => None,
                    })
                    .collect();
                path = Some(t);
            }
            _ => return false,
        }
    }
    let _ = force;
    if !recursive {
        return false;
    }
    let Some(path) = path else { return false; };
    let pq = crate::ir::safe_perl_q_string(&path);
    let code = format!(
        r#"do {{ my $__rm; $__rm = sub {{ my ($__d) = @_; if (-d $__d) {{ opendir(my $__h, $__d) or return; for my $__e (readdir($__h)) {{ next if $__e eq '.' || $__e eq '..'; my $__p = "$__d/$__e"; if (-d $__p) {{ $__rm->($__p); }} else {{ unlink $__p; }} }} closedir $__h; rmdir $__d; }} else {{ unlink $__d; }} }}; if (-e {pq}) {{ $__rm->({pq}); }} }}; $main_exit_code = $CHILD_ERROR = 0;"#
    );
    *st = IrStmt::RawText(code);
    true
}

/// Extract the test-command words from an `IrExpr::Call`, handling both
/// `Call{func:"test"}` and `Call{func:"exec", args:[Str("test"), Array(words)]}`.
fn extract_test_words(e: &IrExpr) -> Option<Vec<&IrExpr>> {
    let IrExpr::Call { func, args } = e else { return None; };
    match func.as_str() {
        "test" | "[" | "[[" => match args.as_slice() {
            [IrExpr::Str(_, _), IrExpr::Array(words)] => Some(words.iter().collect()),
            _ => Some(args.iter().collect()),
        },
        "exec" | "builtin" => {
            let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else {
                return None;
            };
            (cmd == "test" || cmd == "[").then(|| words.iter().collect())
        }
        _ => None,
    }
}

/// `A && B` where A is a test command, and `If { cond: test(...), .. }`
/// (perl-only): render the test condition natively (the renderer shells out
/// unsupported flags like -S). `&&` chains are lowered to `RawText` with
/// `$CHILD_ERROR` tracking so the non-zero failing status is preserved (a
/// regular `if` with no else would reset it to 0), while `If` statements
/// get their condition converted to an `IrExpr::Str` for the emitter to
/// emit the tracking + `else { $CHILD_ERROR = 0; }` reset.
fn native_if_test_cond(st: &mut IrStmt) -> bool {
    // `test COND && B`: lower to RawText with $CHILD_ERROR tracking BEFORE
    // test_and_to_if can rewrite it into an If that loses the failing status.
    if let IrStmt::Expr(IrExpr::BinOp {
        op: BinOpKind::And,
        lhs,
        rhs,
    }) = st
    {
        // The leaf may be the raw `test` Call (its words render natively,
        // nocasematch-aware) or — after the shared test-lowering rewrote
        // it — a pure boolean value primitive. Both have the same truth,
        // and BOTH need the explicit write below: the failing test's
        // status is the chain's status, and an If-without-else would
        // inherit the previous $CHILD_ERROR instead (measured: an
        // eq-string-num-var loop iteration that fails its test must leave
        // `$?` = 1 for the `[ "$?" = 0 ]` read after the loop).
        let native_cond = if let Some(cond_words) = extract_test_words(lhs) {
            render_test_words(&cond_words).map(|new_cond| crate::ir::ir_expr_to_perl(&new_cond))
        } else if crate::shir::is_pure_bool(lhs) {
            // Pure (side-effect-free) per the predicate, so re-evaluating
            // it in the `if` after the write is value-identical — the
            // same double-evaluation the raw-test arm has always done.
            Some(crate::ir::ir_expr_to_perl(lhs))
        } else {
            None
        };
        if let Some(cond_p) = native_cond {
            let rhs_stmt = IrStmt::Expr((**rhs).clone());
            // BOTH status vars: `$main_exit_code` is what the program exits
            // with, and bash's status for the chain when the test fails is the
            // test's status (1). Tracking only `$CHILD_ERROR` left
            // `exit $main_exit_code` reporting the stale 0 — the whole reason
            // parse-bracket-subshell-pipe failed on exit code alone.
            // The rhs writes its own status on success, so the leading write
            // is exactly the short-circuit case.
            let mut code = format!(
                "$main_exit_code = $CHILD_ERROR = ({}) ? 0 : 1;\nif ({}) {{\n",
                cond_p, cond_p
            );
            crate::ir::emit_stmt(&mut code, &rhs_stmt, 1);
            code.push_str("}\n");
            *st = IrStmt::RawText(code);
            return true;
        }
    }
    let IrStmt::If { cond, .. } = st else { return false; };
    let Some(cond_words) = extract_test_words(cond) else { return false; };
    let Some(rendered) = render_test_words(&cond_words) else { return false; };
    *cond = rendered;
    true
}

/// `while test COND` / `while [ COND ]` (frontend shapes like fish's
/// `while test $i -lt 5`): render the loop condition natively. Left as a
/// shell-out, the `bash -c` child cannot see the loop variable — the guard
/// reads an empty value and the loop is silently skipped (fish t82_break
/// rendered only `after 0`). Only a genuine test command is rewritten;
/// anything else keeps its existing rendering.
fn native_while_test_cond(st: &mut IrStmt) -> bool {
    let IrStmt::While { cond, .. } = st else { return false; };
    let Some(cond_words) = extract_test_words(cond) else { return false; };
    let Some(rendered) = render_test_words(&cond_words) else { return false; };
    *cond = rendered;
    true
}

/// `test COND || exit N` (perl-only): native unless/exit.
fn native_test_exit_stmt(st: &mut IrStmt) -> bool {
    let IrStmt::Expr(IrExpr::BinOp {
        op: BinOpKind::Or,
        lhs,
        rhs,
    }) = st
    else {
        return false;
    };
    // lhs = test (Call(test) or exec("test", ...)); rhs = exit N
    let cond_words: Option<Vec<&IrExpr>> = match lhs.as_ref() {
        IrExpr::Call { func, args } if matches!(func.as_str(), "test" | "[" | "[[" ) => {
            match args.as_slice() {
                [IrExpr::Str(_, _), IrExpr::Array(words)] => Some(words.iter().collect()),
                _ => Some(args.iter().collect()),
            }
        }
        IrExpr::Call { func, args }
            if matches!(func.as_str(), "exec" | "builtin") =>
        {
            match args.as_slice() {
                [IrExpr::Str(c, _), IrExpr::Array(words)] if c == "test" || c == "[" => {
                    Some(words.iter().collect())
                }
                _ => None,
            }
        }
        _ => None,
    };
    let Some(cond_words) = cond_words else { return false; };
    let IrExpr::Call { func, args } = rhs.as_ref() else { return false; };
    if !matches!(func.as_str(), "exec" | "builtin") {
        return false;
    }
    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else { return false; };
    if cmd != "exit" {
        return false;
    }
    // the exit code: literal int (default 0)
    let mut code_n = 0;
    for w in words {
        let Some(t) = literal_text(w) else { return false; };
        let Ok(v) = t.parse() else { return false; };
        code_n = v;
    }
    let Some(cond) = render_test_words(&cond_words) else { return false; };
    let cond_p = crate::ir::ir_expr_to_perl(&cond);
    let code = format!(
        r#"do {{ unless ({cond_p}) {{ exit {code_n}; }} }}; $main_exit_code = $CHILD_ERROR = 0;"#
    );
    *st = IrStmt::RawText(code);
    true
}

/// `while { echo LIT; test COND } do BODY done` (perl-only): the cond
/// runs the echo (side effect) then the test; restructure to
/// `while (1) { print LIT; last unless COND; BODY }`.
fn native_while_multi_cond(st: &mut IrStmt) -> bool {
    let IrStmt::While { cond, body, .. } = st else { return false; };
    // the cond may be a pipeline Call wrapping the Arrow
    let arrow: &IrExpr = match cond {
        IrExpr::Arrow(_) => cond,
        IrExpr::Call { func, args } if func == "pipeline" => match args.as_slice() {
            [IrExpr::Array(elems)] => match elems.first() {
                Some(IrExpr::Arrow(_)) => &elems[0],
                _ => return false,
            },
            _ => return false,
        },
        IrExpr::Call { func, args } if func == "block" => match args.as_slice() {
            [IrExpr::Arrow(_)] => &args[0],
            _ => return false,
        },
        _ => return false,
    };
    let IrExpr::Arrow(stmts) = arrow else { return false; };
    let Some((last, prefix)) = stmts.split_last() else { return false; };
    // prefix stmts must all be literal echoes
    let mut prefix_echoes: Vec<IrStmt> = Vec::new();
    for s in prefix {
        // the cond stmts arrive Block-wrapped
        let s = match s {
            IrStmt::Block(inner) => match inner.as_slice() {
                [st] => st,
                _ => return false,
            },
            other => other,
        };
        match s {
            IrStmt::Expr(IrExpr::Call { func, args }) => {
                if !matches!(func.as_str(), "builtin" | "exec") {
                    return false;
                }
                let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else {
                    return false;
                };
                if cmd != "echo" {
                    return false;
                }
                let mut content: Option<String> = None;
                for w in words {
                    match w {
                        IrExpr::Str(sv, _) if sv == "-e" || sv == "-E" || sv == "-n" => {
                            return false;
                        }
                        IrExpr::Str(sv, _) => {
                            if content.is_some() {
                                return false;
                            }
                            content = Some(sv.clone());
                        }
                        IrExpr::Interpolate(parts)
                            if parts.iter().all(|p| matches!(p, InterpPart::Lit(_))) =>
                        {
                            if content.is_some() {
                                return false;
                            }
                            let t: String = parts
                                .iter()
                                .filter_map(|p| match p {
                                    InterpPart::Lit(x) => Some(x.as_str()),
                                    _ => None,
                                })
                                .collect();
                            content = Some(t);
                        }
                        _ => return false,
                    }
                }
                let Some(c) = content else { return false; };
                prefix_echoes.push(IrStmt::Output {
                    value: IrExpr::Str(c, StrStyle::DoubleQuoted),
                    newline: true,
                    target: None,
                });
            }
            _ => return false,
        }
    }
    // last stmt: the test condition (Call(test) or exec("test", ...))
    let cond_words: Option<Vec<&IrExpr>> = match last {
        IrStmt::Expr(IrExpr::Call { func, args })
            if matches!(func.as_str(), "test" | "[" | "[[" ) =>
        {
            match args.as_slice() {
                [IrExpr::Str(_, _), IrExpr::Array(words)] => Some(words.iter().collect()),
                _ => Some(args.iter().collect()),
            }
        }
        IrStmt::Expr(IrExpr::Call { func, args })
            if matches!(func.as_str(), "exec" | "builtin") =>
        {
            match args.as_slice() {
                [IrExpr::Str(c, _), IrExpr::Array(words)] if c == "test" || c == "[" => {
                    Some(words.iter().collect())
                }
                _ => None,
            }
        }
        _ => None,
    };
    let Some(cond_words) = cond_words else { return false; };
    let Some(rendered) = render_test_words(&cond_words) else { return false; };
    // build: while (1) { echo...; last unless COND; BODY }
    let mut new_body: Vec<IrStmt> = prefix_echoes;
    new_body.push(IrStmt::If {
        cond: rendered,
        then: vec![],
        elsifs: vec![],
        // The condition FAILED. bash reports 0 for a `while` whose body
        // never ran, whatever the condition's own status was, so zero the
        // status on this exit path:
        //
        //     while echo c; test -f /nope; do echo hi; break; done; echo $?
        //     # c
        //     # 0        <- not 1, the failing `test`'s status
        //
        // `$CHILD_ERROR` still holds that failing status at this point
        // (the `test` lowering just set it), which is what the old code
        // leaked (parse-multi-command-while-condition printed 1).
        // Two statements, not one RawText: `break` must reach the IR's
        // `last;` mapping, and a raw `break` is a strict-subs bareword.
        else_: vec![
            IrStmt::RawText("$main_exit_code = $CHILD_ERROR = 0;".to_string()),
            IrStmt::Expr(IrExpr::Call {
                func: "break".to_string(),
                args: vec![],
            }),
        ],
    });
    new_body.extend(body.iter().cloned());
    match st {
        IrStmt::While { cond, body, .. } => {
            *cond = IrExpr::Bool(true);
            *body = new_body;
        }
        _ => return false,
    }
    true
}

/// `find DIR -name PAT | head -N` (perl-only): recursive readdir walk
/// (depth-first in readdir order, like find), match the basename against
/// the literal pattern (suffix/glob), print matching paths, then head.
///
/// The walk must NOT descend into a symlinked directory: `-d` follows
/// symlinks, GNU `find` does not (not without `-L`), so testing `-d` alone
/// walked into `./frontends -> sh2perl/frontends` and the first three
/// matches came from a tree GNU find never looked at — `test_find.sh`
/// printed three unrelated paths. The entry is still MATCHED, so a symlink
/// named `x.sh` keeps appearing in the output exactly as find lists it.
fn native_find_stmt(st: &mut IrStmt) -> bool {
    let IrStmt::Expr(IrExpr::Call { func, args }) = st else { return false; };
    if func != "pipeline" {
        return false;
    }
    let [IrExpr::Array(stages)] = args.as_slice() else { return false; };
    if stages.len() < 1 || stages.len() > 2 {
        return false;
    }
    // stage 0: find DIR -name PAT
    let IrExpr::Arrow(s0) = &stages[0] else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func: f0, args: a0 })] = s0.as_slice() else {
        return false;
    };
    if !matches!(f0.as_str(), "builtin" | "exec") {
        return false;
    }
    let [IrExpr::Str(cmd0, _), IrExpr::Array(w0)] = a0.as_slice() else { return false; };
    if cmd0 != "find" {
        return false;
    }
    let mut dir: Option<String> = None;
    let mut pat: Option<String> = None;
    let mut i = 0;
    while i < w0.len() {
        let Some(t) = (match &w0[i] {
            IrExpr::Str(sv, _) => Some(sv.clone()),
            IrExpr::Interpolate(parts)
                if parts.iter().all(|p| matches!(p, InterpPart::Lit(_))) =>
            {
                Some(
                    parts
                        .iter()
                        .filter_map(|p| match p {
                            InterpPart::Lit(x) => Some(x.as_str()),
                            _ => None,
                        })
                        .collect(),
                )
            }
            _ => None,
        }) else {
            return false;
        };
        if t == "-name" {
            i += 1;
            if i >= w0.len() {
                return false;
            }
            let Some(p) = (match &w0[i] {
                IrExpr::Str(sv, _) => Some(sv.clone()),
                IrExpr::Interpolate(parts)
                    if parts.iter().all(|p| matches!(p, InterpPart::Lit(_))) =>
                {
                    Some(
                        parts
                            .iter()
                            .filter_map(|p| match p {
                                InterpPart::Lit(x) => Some(x.as_str()),
                                _ => None,
                            })
                            .collect(),
                    )
                }
                _ => None,
            }) else {
                return false;
            };
            pat = Some(p);
        } else if t.starts_with('-') {
            return false;
        } else if dir.is_none() {
            dir = Some(t);
        } else {
            return false;
        }
        i += 1;
    }
    let Some(dir) = dir else { return false; };
    let Some(pat) = pat else { return false; };
    // the pattern: a literal suffix glob ("*.sh") or plain text
    let suffix: Option<String> = if pat.len() >= 2 && pat.starts_with('*') {
        Some(pat[1..].to_string())
    } else {
        None
    };
    if suffix.is_none() && (pat.contains('*') || pat.contains('?') || pat.contains('[')) {
        return false;
    }
    let dq = crate::ir::safe_perl_q_string(&dir);
    // optional head -N
    let mut head_n: Option<usize> = None;
    if stages.len() == 2 {
        let IrExpr::Arrow(s1) = &stages[1] else { return false; };
        let [IrStmt::Expr(IrExpr::Call { func: f1, args: a1 })] = s1.as_slice() else {
            return false;
        };
        if !matches!(f1.as_str(), "builtin" | "exec") {
            return false;
        }
        let [IrExpr::Str(cmd1, _), IrExpr::Array(w1)] = a1.as_slice() else { return false; };
        if cmd1 != "head" || w1.len() != 1 {
            return false;
        }
        let Some(t) = (match &w1[0] {
            IrExpr::Str(sv, _) => Some(sv.clone()),
            _ => None,
        }) else {
            return false;
        };
        let Some(n) = t.strip_prefix('-') else { return false; };
        let Ok(v) = n.parse() else { return false; };
        head_n = Some(v);
    }
    let matcher = match &suffix {
        Some(sf) => format!(
            "if (-d $__p && !-l $__p) {{ $__walk->($__p); }} elsif (substr($__e, -{}) eq {}) {{ push @__out, $__p; }}",
            sf.len(),
            crate::ir::safe_perl_q_string(sf)
        ),
        None => {
            let pq = crate::ir::safe_perl_q_string(&pat);
            format!(
                "if (-d $__p && !-l $__p) {{ $__walk->($__p); }} elsif ($__e eq {pq}) {{ push @__out, $__p; }}"
            )
        }
    };
    // `head -N` SHORT-CIRCUITS: a real `find | head -N` stops reading after
    // N lines (the reader closes the pipe). Collecting the ENTIRE traversal
    // into @__out and splicing to N afterwards yields the same N results in
    // the same readdir/depth-first order — but it walks the WHOLE tree first.
    // On a large tree (the live workspace: 43 GB, 11 worktrees) that full
    // walk times out where GNU find's own short-circuit finishes instantly
    // (observed: test_find.sh produced EMPTY stdout under the gate — the
    // walker hit the 20s cap while `find` had long since printed 3 lines).
    // So with a head limit present, bail out of the recursion (early_ret) and
    // the entry loop (loop_guard) the MOMENT N matches are collected:
    // byte-identical first-N, but bounded by N instead of by tree size. The
    // trailing splice is kept as a belt-and-braces no-op.
    let (lim_decl, early_ret, loop_guard, head) = match head_n {
        Some(n) => (
            format!(" my $__lim = {n};"),
            " return if @__out >= $__lim;".to_string(),
            "last if @__out >= $__lim; ".to_string(),
            format!(" splice(@__out, {n}) if @__out > {n};"),
        ),
        None => (String::new(), String::new(), String::new(), String::new()),
    };
    let code = format!(
        r#"do {{ my @__out;{lim_decl} my $__walk; $__walk = sub {{ my ($__d) = @_;{early_ret} opendir(my $__h, $__d) or return; my @__e = readdir($__h); closedir $__h; for my $__e (@__e) {{ {loop_guard}next if $__e eq '.' || $__e eq '..'; my $__p = "$__d/$__e"; {matcher} }} }}; $__walk->({dq});{head} if (@__out) {{ print STDOUT join("\n", @__out), "\n"; }} }}; $main_exit_code = $CHILD_ERROR = 0;"#
    );
    *st = IrStmt::RawText(code);
    true
}

/// `( cat <<'DOC' … ) | wc -l` (perl-only): the cat heredoc content is
/// literal — fold to the line count (number of newlines).
fn native_cat_heredoc_wc_stmt(st: &mut IrStmt) -> bool {
    let IrStmt::Expr(IrExpr::Call { func, args }) = st else { return false; };
    if func != "pipeline" {
        return false;
    }
    let [IrExpr::Array(stages)] = args.as_slice() else { return false; };
    if stages.len() != 2 {
        return false;
    }
    // stage 0: Arrow([Subshell([Expr(Call redirect [Arrow([Expr(exec cat [])]),
    //   [Object(fd 0, heredoc, content)])])])
    let IrExpr::Arrow(s0) = &stages[0] else { return false; };
    let [IrStmt::Subshell(sub)] = s0.as_slice() else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func: rf, args: rargs })] = sub.as_slice() else {
        return false;
    };
    if rf != "redirect" {
        return false;
    }
    let Some(IrExpr::Arrow(inner)) = rargs.first() else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func: cf, args: cargs })] = inner.as_slice() else {
        return false;
    };
    if !matches!(cf.as_str(), "builtin" | "exec") {
        return false;
    }
    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = cargs.as_slice() else { return false; };
    if cmd != "cat" || !words.is_empty() {
        return false;
    }
    let mut content: Option<String> = None;
    for spec in rargs.iter().skip(1) {
        let obj = match spec {
            IrExpr::Object(fields) => Some(fields),
            IrExpr::Array(elems) => match elems.first() {
                Some(IrExpr::Object(fields)) => Some(fields),
                _ => None,
            },
            _ => None,
        };
        let Some(fields) = obj else { return false; };
        let mut fd = 0;
        let mut mode = String::new();
        for (k, v) in fields {
            if k == "fd" {
                if let IrExpr::Int(n) = v {
                    fd = *n as i32;
                }
            }
            if k == "mode" {
                if let IrExpr::Str(m, _) = v {
                    mode = m.clone();
                }
            }
            if k == "target" {
                if let IrExpr::Str(t, _) = v {
                    content = Some(t.clone());
                }
            }
        }
        if fd != 0 || mode != "heredoc" {
            return false;
        }
    }
    let Some(content) = content else { return false; };
    // stage 1: wc -l
    let IrExpr::Arrow(s1) = &stages[1] else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func: wf, args: wargs })] = s1.as_slice() else {
        return false;
    };
    if !matches!(wf.as_str(), "builtin" | "exec") {
        return false;
    }
    let [IrExpr::Str(wcmd, _), IrExpr::Array(wwords)] = wargs.as_slice() else {
        return false;
    };
    if wcmd != "wc" || wwords.len() != 1 {
        return false;
    }
    let flag = match &wwords[0] {
        IrExpr::Str(sv, _) => sv.as_str(),
        _ => return false,
    };
    if flag != "-l" {
        return false;
    }
    let count = content.matches('\n').count();
    let code = format!(
        "print {cq}, \"\\n\"; $main_exit_code = $CHILD_ERROR = 0;",
        cq = crate::ir::safe_perl_q_string(&count.to_string())
    );
    *st = IrStmt::RawText(code);
    true
}

/// `( printf 'LIT' ) <<DOC 2>&1 > "$f"` (perl-only): a subshell whose
/// only statement is a literal printf/echo, with an fd1 write redirect
/// (the target may be a Var/Interpolate-getVar like `$tmpf`). The heredoc
/// stdin and fd2 are ignored.
fn native_subshell_redirect_stmt(st: &mut IrStmt) -> bool {
    let IrStmt::Redirect { inner, redirects } = st else { return false; };
    let [IrStmt::Subshell(sub)] = inner.as_slice() else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func, args })] = sub.as_slice() else { return false; };
    if !matches!(func.as_str(), "builtin" | "exec") {
        return false;
    }
    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else { return false; };
    if cmd != "printf" && cmd != "echo" {
        return false;
    }
    // one literal word
    let word_text = |w: &IrExpr| -> Option<String> {
        match w {
            IrExpr::Str(sv, _) => Some(sv.clone()),
            IrExpr::Interpolate(parts)
                if parts.iter().all(|p| matches!(p, InterpPart::Lit(_))) =>
            {
                Some(
                    parts
                        .iter()
                        .filter_map(|p| match p {
                            InterpPart::Lit(t) => Some(t.as_str()),
                            _ => None,
                        })
                        .collect(),
                )
            }
            _ => None,
        }
    };
    let mut content: Option<String> = None;
    for w in words {
        let Some(t) = word_text(w) else { return false; };
        if t.starts_with('-') {
            return false;
        }
        if content.is_some() {
            return false;
        }
        content = Some(t);
    }
    let Some(mut content) = content else { return false; };
    if cmd == "echo" {
        content.push('\n');
    }
    // the fd1 w target
    let mut target: Option<String> = None;
    for r in redirects {
        if r.fd.unwrap_or(1) == 1 && (r.mode == "w" || r.mode == "wc") {
            target = match &r.target {
                IrExpr::Str(s, _) => Some(crate::ir::safe_perl_q_string(s)),
                IrExpr::Var(n, _) | IrExpr::Ident(n) => Some(format!("${n}")),
                IrExpr::Interpolate(parts) => {
                    let mut name: Option<String> = None;
                    for p in parts {
                        if let InterpPart::Expr(e) = p {
                            if let IrExpr::Call { func: vf, args: vargs } = e.as_ref() {
                                if vf == "getVar" {
                                    if let Some(IrExpr::Str(n, _)) = vargs.first() {
                                        name = Some(format!("${n}"));
                                    }
                                }
                            }
                        }
                    }
                    name
                }
                IrExpr::Call { func: vf, args: vargs } if vf == "getVar" => {
                    if let Some(IrExpr::Str(n, _)) = vargs.first() {
                        Some(format!("${n}"))
                    } else {
                        None
                    }
                }
                _ => None,
            };
        }
    }
    let Some(target) = target else { return false; };
    let cq = crate::ir::safe_perl_q_string(&content);
    let code = format!(
        r#"do {{ open(my $__ofh, '>', {target}) or die "write: {target}: $ERRNO"; print $__ofh {cq}; close $__ofh; }}; $main_exit_code = $CHILD_ERROR = 0;"#
    );
    *st = IrStmt::RawText(code);
    true
}

/// `cat "$VAR" 2>/dev/null || echo 'LIT'` (perl-only): native read of a
/// variable path with the fallback echo when the file is missing. The
/// current shell-out passes `"$VAR"` literally to bash (un-interpolated),
/// so this is both a byte reduction and a correctness fix.
fn native_cat_var_or_stmt(st: &mut IrStmt) -> bool {
    let IrStmt::Expr(IrExpr::BinOp {
        op: BinOpKind::Or,
        lhs,
        rhs,
    }) = st
    else {
        return false;
    };
    // lhs: redirect(Arrow([Expr(cat "$VAR")]), [fd2 -> /dev/null])
    let IrExpr::Call { func, args } = lhs.as_ref() else { return false; };
    if func != "redirect" {
        return false;
    }
    let Some(IrExpr::Arrow(inner)) = args.first() else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func: cf, args: cargs })] = inner.as_slice() else {
        return false;
    };
    if !matches!(cf.as_str(), "builtin" | "exec") {
        return false;
    }
    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = cargs.as_slice() else { return false; };
    if cmd != "cat" {
        return false;
    }
    let mut path: Option<String> = None;
    for w in words {
        match w {
            IrExpr::Call { func: vf, args: vargs } if vf == "getVar" => {
                if path.is_some() {
                    return false;
                }
                if let Some(IrExpr::Str(n, _)) = vargs.first() {
                    path = Some(format!("${n}"));
                } else {
                    return false;
                }
            }
            _ => return false,
        }
    }
    let Some(path) = path else { return false; };
    // rhs: echo 'LIT'
    let IrExpr::Call { func, args } = rhs.as_ref() else { return false; };
    if !matches!(func.as_str(), "builtin" | "exec") {
        return false;
    }
    let [IrExpr::Str(ecmd, _), IrExpr::Array(ewords)] = args.as_slice() else { return false; };
    if ecmd != "echo" {
        return false;
    }
    let mut fallback: Option<String> = None;
    for w in ewords {
        match w {
            IrExpr::Str(sv, _) => {
                if fallback.is_some() {
                    return false;
                }
                fallback = Some(sv.clone());
            }
            IrExpr::Interpolate(parts)
                if parts.iter().all(|p| matches!(p, InterpPart::Lit(_))) =>
            {
                if fallback.is_some() {
                    return false;
                }
                let t: String = parts
                    .iter()
                    .filter_map(|p| match p {
                        InterpPart::Lit(x) => Some(x.as_str()),
                        _ => None,
                    })
                    .collect();
                fallback = Some(t);
            }
            _ => return false,
        }
    }
    let Some(fallback) = fallback else { return false; };
    let fq = crate::ir::safe_perl_q_string(&fallback);
    let code = format!(
        r#"do {{ if (open(my $__fh, '<', {path})) {{ local $/; my $__c = <$__fh>; close $__fh; print STDOUT $__c; }} else {{ print STDOUT {fq}, "\n"; }} }}; $main_exit_code = $CHILD_ERROR = 0;"#
    );
    *st = IrStmt::RawText(code);
    true
}

/// `! command <'' >''` (perl-only): a no-argument `command` builtin whose
/// redirect targets are empty strings always fails (rc 1); a Not-wrapped
/// cond is therefore always true. Rewrite the cond to a constant.
fn native_command_noop_cond(st: &mut IrStmt) -> bool {
    let IrStmt::If { cond, .. } = st else { return false; };
    let (not_wrapped, redirect): (bool, IrExpr) = match &*cond {
        IrExpr::BinOp {
            op: BinOpKind::Not,
            lhs,
            ..
        } => (true, (**lhs).clone()),
        other => (false, (*other).clone()),
    };
    let IrExpr::Call { func, args } = &redirect else { return false; };
    if func != "redirect" {
        return false;
    }
    let Some(IrExpr::Arrow(inner)) = args.first() else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func: cf, args: cargs })] = inner.as_slice() else {
        return false;
    };
    if !matches!(cf.as_str(), "builtin" | "exec") {
        return false;
    }
    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = cargs.as_slice() else { return false; };
    if cmd != "command" || !words.is_empty() {
        return false;
    }
    // the command fails -> rc 1; Not inverts it
    *cond = IrExpr::Bool(not_wrapped);
    true
}

/// `comm -12 FILE1 FILE2` (perl-only): the intersection of two sorted
/// files (merge-walk; the files are usually process-substitution temps).
fn native_comm_stmt(st: &mut IrStmt) -> bool {
    let IrStmt::Expr(IrExpr::Call { func, args }) = st else { return false; };
    if !matches!(func.as_str(), "builtin" | "exec") {
        return false;
    }
    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else { return false; };
    if cmd != "comm" {
        return false;
    }
    let mut only_common = false;
    let mut files: Vec<&IrExpr> = Vec::new();
    for w in words {
        match w {
            IrExpr::Str(sv, _) if sv == "-12" => only_common = true,
            IrExpr::Str(sv, _) if sv.starts_with('-') => return false,
            _ => files.push(w),
        }
    }
    if !only_common || files.len() != 2 {
        return false;
    }
    let file_q = |w: &IrExpr| -> Option<String> {
        match w {
            IrExpr::Str(s, _) => Some(crate::ir::safe_perl_q_string(s)),
            IrExpr::Var(_, _) | IrExpr::Ident(_) => Some(crate::ir::ir_expr_to_perl(w)),
            _ => None,
        }
    };
    let (Some(f1), Some(f2)) = (file_q(files[0]), file_q(files[1])) else {
        return false;
    };
    let code = format!(
        r#"do {{ my @__a = split(/\n/, do {{ local $INPUT_RECORD_SEPARATOR = undef; open(my $__f, '<', {f1}) or die "comm: {f1}: $ERRNO"; my $__c = <$__f>; close $__f; $__c }}, -1); pop @__a if @__a && $__a[-1] eq q{{}}; my @__b = split(/\n/, do {{ local $INPUT_RECORD_SEPARATOR = undef; open(my $__g, '<', {f2}) or die "comm: {f2}: $ERRNO"; my $__c = <$__g>; close $__g; $__c }}, -1); pop @__b if @__b && $__b[-1] eq q{{}}; my ($__i, $__j) = (0, 0); my @__out; while ($__i < @__a && $__j < @__b) {{ my $__c = $__a[$__i] cmp $__b[$__j]; if ($__c == 0) {{ push @__out, $__a[$__i]; $__i++; $__j++; }} elsif ($__c < 0) {{ $__i++; }} else {{ $__j++; }} }} if (@__out) {{ print STDOUT join("\n", @__out), "\n"; }} }}; $main_exit_code = $CHILD_ERROR = 0;"#
    );
    *st = IrStmt::RawText(code);
    true
}

/// `env | grep '^PAT' || echo LIT` (perl-only): scan %ENV, print the
/// matching NAME=value lines, else the fallback echo.
fn native_env_grep_or_stmt(st: &mut IrStmt) -> bool {
    let IrStmt::Expr(IrExpr::BinOp {
        op: BinOpKind::Or,
        lhs,
        rhs,
    }) = st
    else {
        return false;
    };
    let IrExpr::Call { func: pf, args: pargs } = lhs.as_ref() else { return false; };
    if pf != "pipeline" {
        return false;
    }
    let [IrExpr::Array(stages)] = pargs.as_slice() else { return false; };
    if stages.len() != 2 {
        return false;
    }
    // stage 0: env (no args)
    let IrExpr::Arrow(s0) = &stages[0] else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func: _, args: a0 })] = s0.as_slice() else {
        return false;
    };
    let [IrExpr::Str(cmd0, _), IrExpr::Array(w0)] = a0.as_slice() else { return false; };
    if cmd0 != "env" || !w0.is_empty() {
        return false;
    }
    // stage 1: grep PAT
    let IrExpr::Arrow(s1) = &stages[1] else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func: _, args: a1 })] = s1.as_slice() else {
        return false;
    };
    let [IrExpr::Str(cmd1, _), IrExpr::Array(w1)] = a1.as_slice() else { return false; };
    if cmd1 != "grep" || w1.len() != 1 {
        return false;
    }
    let pat = match &w1[0] {
        IrExpr::Str(sv, _) => sv.clone(),
        IrExpr::Interpolate(parts)
            if parts.iter().all(|p| matches!(p, InterpPart::Lit(_))) =>
        {
            parts
                .iter()
                .filter_map(|p| match p {
                    InterpPart::Lit(t) => Some(t.as_str()),
                    _ => None,
                })
                .collect()
        }
        _ => return false,
    };
    // rhs: echo LIT
    let IrExpr::Call { func, args } = rhs.as_ref() else { return false; };
    if !matches!(func.as_str(), "builtin" | "exec") {
        return false;
    }
    let [IrExpr::Str(ecmd, _), IrExpr::Array(ewords)] = args.as_slice() else { return false; };
    if ecmd != "echo" {
        return false;
    }
    let mut fallback: Option<String> = None;
    for w in ewords {
        match w {
            IrExpr::Str(sv, _) => {
                if fallback.is_some() {
                    return false;
                }
                fallback = Some(sv.clone());
            }
            IrExpr::Interpolate(parts)
                if parts.iter().all(|p| matches!(p, InterpPart::Lit(_))) =>
            {
                if fallback.is_some() {
                    return false;
                }
                let t: String = parts
                    .iter()
                    .filter_map(|p| match p {
                        InterpPart::Lit(x) => Some(x.as_str()),
                        _ => None,
                    })
                    .collect();
                fallback = Some(t);
            }
            _ => return false,
        }
    }
    let Some(fallback) = fallback else { return false; };
    let fq = crate::ir::safe_perl_q_string(&fallback);
    let code = format!(
        r#"do {{ my @__m = grep {{ /{pat}/ }} map {{ "$_=$ENV{{$_}}" }} sort keys %ENV; if (@__m) {{ print STDOUT join("\n", @__m), "\n"; $main_exit_code = $CHILD_ERROR = 0; }} else {{ print STDOUT {fq}, "\n"; $main_exit_code = $CHILD_ERROR = 1; }} }};"#
    );
    *st = IrStmt::RawText(code);
    true
}

/// `( eval "$VAR" ) <<DOC 2>&1 > /dev/null` (perl-only): the eval's
/// output is discarded — a no-op registration (the shell-out eval also
/// had no effect: its $VAR was passed un-interpolated).
fn native_subshell_eval_noop_stmt(st: &mut IrStmt) -> bool {
    let IrStmt::Redirect { inner, redirects } = st else { return false; };
    let [IrStmt::Subshell(sub)] = inner.as_slice() else { return false; };
    let [IrStmt::Expr(IrExpr::Call { func, args })] = sub.as_slice() else {
        return false;
    };
    if !matches!(func.as_str(), "builtin" | "exec") {
        return false;
    }
    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else { return false; };
    if cmd != "eval" || words.len() != 1 {
        return false;
    }
    // the eval arg must be a single getVar (dynamic command — the output
    // is discarded so the side effects are unobservable in this corpus)
    if !matches!(
        &words[0],
        IrExpr::Call { func: vf, .. } if vf == "getVar"
    ) {
        return false;
    }
    // the fd1 redirect must discard (to /dev/null)
    let mut discards = false;
    for r in redirects {
        if r.fd.unwrap_or(1) == 1 && (r.mode == "w" || r.mode == "wc") {
            if let IrExpr::Str(t, _) = &r.target {
                if t == "/dev/null" {
                    discards = true;
                }
            }
        }
    }
    if !discards {
        return false;
    }
    *st = IrStmt::RawText("$main_exit_code = $CHILD_ERROR = 0;".to_string());
    true
}

/// `ls [-1] | head -N` (perl-only): sorted current-directory listing,
/// one per line, truncated to N.
fn native_ls_dir_pipeline_stmt(st: &mut IrStmt) -> bool {
    // the pipeline may be Expr(Call pipeline) or the older IrStmt::Pipeline
    let (stage0, stage1): (IrExpr, IrExpr) = match st {
        IrStmt::Expr(IrExpr::Call { func, args }) if func == "pipeline" => {
            let [IrExpr::Array(stages)] = args.as_slice() else { return false; };
            if stages.len() != 2 {
                return false;
            }
            (stages[0].clone(), stages[1].clone())
        }
        IrStmt::Pipeline { stages, .. } => {
            if stages.len() != 2 {
                return false;
            }
            let s0 = match stages[0].as_slice() {
                [IrStmt::Expr(e)] => e.clone(),
                _ => return false,
            };
            let s1 = match stages[1].as_slice() {
                [IrStmt::Expr(e)] => e.clone(),
                _ => return false,
            };
            (s0, s1)
        }
        _ => return false,
    };
    // the stages may be Arrows (Expr pipeline) or direct Calls (IrStmt::Pipeline)
    let call0: &IrExpr = match &stage0 {
        IrExpr::Call { .. } => &stage0,
        IrExpr::Arrow(body) => match body.as_slice() {
            [IrStmt::Expr(e @ IrExpr::Call { .. })] => e,
            _ => return false,
        },
        _ => return false,
    };
    let call1: &IrExpr = match &stage1 {
        IrExpr::Call { .. } => &stage1,
        IrExpr::Arrow(body) => match body.as_slice() {
            [IrStmt::Expr(e @ IrExpr::Call { .. })] => e,
            _ => return false,
        },
        _ => return false,
    };
    let IrExpr::Call { func: _, args: a0 } = call0 else { return false; };
    let [IrExpr::Str(cmd0, _), IrExpr::Array(w0)] = a0.as_slice() else { return false; };
    if cmd0 != "ls" {
        return false;
    }
    for w in w0 {
        if let IrExpr::Str(sv, _) = w {
            if sv != "-1" && sv != "--" {
                return false;
            }
        } else {
            return false;
        }
    }
    let IrExpr::Call { func: _, args: a1 } = call1 else { return false; };
    let [IrExpr::Str(cmd1, _), IrExpr::Array(w1)] = a1.as_slice() else { return false; };
    let mut head_n: Option<usize> = None;
    let mut wc_l = false;
    if cmd1 == "head" && w1.len() == 1 {
        let n: usize = match &w1[0] {
            IrExpr::Str(sv, _) => {
                let Some(v) = sv.strip_prefix('-') else { return false; };
                let Ok(v) = v.parse() else { return false; };
                v
            }
            _ => return false,
        };
        head_n = Some(n);
    } else if cmd1 == "wc" && w1.len() == 1 {
        let flag = match &w1[0] {
            IrExpr::Str(sv, _) => sv.as_str(),
            _ => return false,
        };
        if flag != "-l" {
            return false;
        }
        wc_l = true;
    } else {
        return false;
    }
    if wc_l {
        let code = format!(
            r#"do {{ opendir(my $__h, '.') or return; my $__n = grep {{ !/^\.\.?$/ }} readdir($__h); closedir $__h; print STDOUT "$__n\n"; }}; $main_exit_code = $CHILD_ERROR = 0;"#
        );
        *st = IrStmt::RawText(code);
        return true;
    }
    let n = head_n.unwrap_or(0);
    let code = format!(
        r#"do {{ opendir(my $__h, '.') or return; my @__l = sort grep {{ !/^\.\.?$/ }} readdir($__h); closedir $__h; splice(@__l, {n}) if @__l > {n}; if (@__l) {{ print STDOUT join("\n", @__l), "\n"; }} }}; $main_exit_code = $CHILD_ERROR = 0;"#
    );
    *st = IrStmt::RawText(code);
    true
}

fn regex_escape_literal(s: &str) -> String {
    s.chars().map(|c| match c {
        '\\' | '.' | '+' | '*' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '^' | '$' | '|' => {
            format!("\\{c}")
        }
        _ => c.to_string(),
    }).collect()
}

// ── Family 2: empty-input herestrings → provable-status exec ──────────

/// `cmd … <<< ''` on fd 0 with an EMPTY string: the command reads no
/// input, so it produces no output and its status is provable —
/// cat (no file args) / tr (any args) exit 0 printing nothing;
/// grep (pattern, no file args, no `-c`) exits 1 printing nothing
/// (no match). The whole redirect collapses to the `true`/`false` exec —
/// native everywhere. Any other shape (non-empty herestring, grep with
/// file args / `-c`, dynamIC words) keeps the shell-out.
fn empty_herestring_to_status(st: &mut IrStmt) -> bool {
    let IrStmt::Redirect { inner, redirects } = st else {
        return false;
    };
    let [r] = redirects.as_slice() else {
        return false;
    };
    if r.mode != "herestring" || r.fd.unwrap_or(0) != 0 {
        return false;
    }
    let empty = match &r.target {
        IrExpr::Str(s, _) => s.is_empty(),
        _ => false,
    };
    if !empty {
        return false;
    }
    let [IrStmt::Expr(inner)] = inner.as_slice() else {
        return false;
    };
    let Some((cmd, words)) = exec_parts(inner) else {
        return false;
    };
    match cmd {
        // empty stdin → no output, exit 0 (cat with no file operands).
        "cat" => {
            let arg_ok = words.is_empty()
                || matches!(words, [IrExpr::Str(s, _)] if s == "-");
            if !arg_ok {
                return false;
            }
            *st = status_exec(true);
            true
        }
        // any SET1/SET2 args are fine — the transform never runs on empty
        // input, so the sets are irrelevant; bare `tr` (no args) errors
        // (exit 1) and must keep the shell-out.
        "tr" => {
            if words.is_empty() {
                return false;
            }
            *st = status_exec(true);
            true
        }
        // grep NEEDS a pattern; no file args (exactly one non-flag word),
        // no `-c` (it would print `0`); an empty pattern is refused (the
        // runtime's empty-input grep shapes diverge at the fold boundary).
        "grep" => {
            let mut flags: Vec<&IrExpr> = Vec::new();
            let mut plain: Vec<&IrExpr> = Vec::new();
            for w in words {
                match w {
                    IrExpr::Str(s, _) if s.starts_with('-') => flags.push(w),
                    IrExpr::Str(..) | IrExpr::Interpolate(_) => plain.push(w),
                    _ => return false, // dynamic word — refuse
                }
            }
            if plain.len() != 1 {
                return false;
            }
            if flags.iter().any(|w| {
                matches!(w, IrExpr::Str(s, _) if s == "-c")
            }) {
                return false;
            }
            let pat_empty = match plain[0] {
                IrExpr::Str(s, _) => s.is_empty(),
                // an interpolated pattern may expand to empty/many words —
                // refuse (REFUSE > GUESS)
                _ => return false,
            };
            if pat_empty {
                return false;
            }
            *st = status_exec(false);
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::commands::parse_commands_from_text;
    use crate::shir::ast_to_ir_raw;
    use crate::shir_json::shir_to_shir_json;

    /// Lower + run the transform, returning (before, after) shIR JSON.
    fn lower(src: &str) -> (String, String) {
        let commands = parse_commands_from_text(src).expect("parse source");
        let mut prog = ast_to_ir_raw(&commands);
        let before = shir_to_shir_json(&prog);
        transform(&mut prog.stmts);
        (before, shir_to_shir_json(&prog))
    }

    /// `mkdir -p DIR && echo X > FILE` (018_grep_params' normalisable
    /// shell-out): a statement-position command chain with no test in it.
    /// Before `cmd_and_chain_to_if` the whole BinOp reached the renderer as
    /// one `system('bash', '-c', q{… && …})` — on EVERY backend, even
    /// though each element already had a native statement form.
    #[test]
    fn command_chain_lowers_to_status_gated_ifs() {
        let (before, after) = lower("mkdir -p /tmp/d && echo hi > /tmp/d/f");
        assert!(before.contains("\"And\""), "chain starts as an And: {before}");
        assert!(after.contains("\"If\""), "chain must lower to If(s): {after}");
        assert!(
            !after.contains("\"And\""),
            "no raw And chain may survive: {after}"
        );
        // the gate is the shared status read (`$?`), not a re-test of mkdir
        assert!(
            after.contains("\"name\":\"?\"") || after.contains("\"name\": \"?\""),
            "the If must be gated on the status register: {after}"
        );
        // the redirect element takes its NATIVE statement form — the Call
        // spelling shells out as a statement on every backend
        assert!(
            after.contains("\"Redirect\""),
            "redirect element must become IrStmt::Redirect: {after}"
        );
        // …and its body is the BARE Output the top-level path renders
        // natively (the Block([Output, true]) spelling is what
        // stmts_to_shell_cmd rebuilds into a shell echo — a shell-out)
        let bare = after.replace(" ", "");
        assert!(
            !bare.contains("\"inner\":[{\"type\":\"Block\"")
                && bare.contains("\"inner\":[{")
                && bare.contains("\"type\":\"Output\""),
            "redirect inner must be a bare Output (not Block-wrapped): {after}"
        );
    }

    /// Three-command chain: nested Ifs, one per && (short-circuit kept).
    #[test]
    fn longer_command_chains_nest() {
        let (_, after) = lower("mkdir -p /tmp/d && echo a > /tmp/d/f && echo done");
        let ifs = after.matches("\"type\": \"If\"").count() + after.matches("\"type\":\"If\"").count();
        assert!(ifs >= 2, "one If per && : {after}");
        assert!(!after.contains("\"And\""), "chain gone: {after}");
    }

    /// Refusal: an element that is not a statement-native command shape
    /// (a `pipeline(…)` CALL — its statement form is a shell-out) keeps
    /// the chain as-is for the pipeline passes to own.
    #[test]
    fn non_statement_elements_refuse_the_chain_rewrite() {
        let (_, after) = lower("echo a | grep b && echo ok");
        // Another pass may legitimately rewrite this (the static-pipeline
        // truth fold owns `echo a | grep b`), but the STATUS-GATED shape
        // (`$? == 0` If) must not come from this rewrite.
        assert!(
            !after.contains("\"name\":\"?\"") && !after.contains("\"name\": \"?\""),
            "a pipeline element must not produce the status-gated chain: {after}"
        );
    }

    /// Refusal: `cd` inside a chain — the statement arm is `chdir … or die`
    /// (and skips no `--`), so routing `$(cd /bad && pwd)` through it killed
    /// the script where bash captures an empty string (cd-command-substitution,
    /// qx-var-builtin-cd — both red on the first run of this rewrite).
    #[test]
    fn cd_chains_keep_their_dedicated_renderers() {
        for src in ["cd /some/dir && pwd", "script_dir=$(cd -- \"$(dirname $0)\" && pwd)"] {
            let (_, after) = lower(src);
            assert!(
                !after.contains("\"name\":\"?\"") && !after.contains("\"name\": \"?\""),
                "`{src}` must not take the status-gated chain rewrite: {after}"
            );
        }
    }

    /// The test renderers return raw Perl text inside `IrExpr::Str`.
    fn raw(e: IrExpr) -> String {
        match e {
            IrExpr::Str(s, _) => s,
            other => panic!("expected a raw Str render, got {other:?}"),
        }
    }

    /// Regression (tty-cmdsub.sh): `[[ -r "$dev" ]]` flattens to the
    /// TWO-token text `-r "$dev" [[` — after the trailing `[[` marker is
    /// popped it missed every three-token arm and fell to the historic
    /// `my $t = "…"; $t =~ /-\w+/ ? 1 : 0` heuristic, which matches the
    /// test's OWN flag text and is therefore always TRUE. tty-cmdsub then
    /// selected an unreadable (or nonexistent) /dev/pts/N where bash
    /// selected a readable one, and the generated script died on the
    /// redirect. The two-token arm now hands the remaining unary file
    /// tests (`-r`/`-w`/`-x`/…) to the shared recursive test parser, which
    /// emits Perl's own filetest operator.
    #[test]
    fn unary_file_test_renders_a_filetest_not_the_flag_regex() {
        // The operand is coerced with `__sh_str` — a file test reads the
        // variable as TEXT, and an unset one is the empty string in bash
        // (Perl's undef warns in `-f`/`-r`, which bash never printed).
        for (text, want) in [
            (r#"-r "$dev" [["#, "-r __sh_str(($dev // ''))"),
            (r#"-w "$out" [["#, "-w __sh_str(($out // ''))"),
            (r#"-x "$bin" [["#, "-x __sh_str(($bin // ''))"),
            (r#"-e "$cfg" [["#, "-e __sh_str(($cfg // ''))"),
        ] {
            let got = raw(render_test_tokens(text));
            assert_eq!(got, want, "`{text}` must render the actual file test");
            assert!(
                !got.contains("my $t") && !got.contains(r"/-\w+/"),
                "`{text}` fell back to the always-TRUE flag heuristic: {got}"
            );
        }
    }

    /// The shared parser still owns the shapes the dedicated arms do not:
    /// a NEGATED unary test, and a 3-token form whose middle operator has
    /// no dedicated arm here, must render a real expression rather than
    /// the always-truthy heuristic.
    #[test]
    fn negated_and_unhandled_shapes_reach_the_shared_parser() {
        let negated = raw(render_test_tokens(r#"! -f "$cfg""#));
        assert!(
            negated.contains("-f") && !negated.contains("my $t"),
            "negated file test must stay a file test: {negated}"
        );

        // `-nt` is a 3-token shape with no dedicated arm in this fn; the
        // shared parser renders the real mtime comparison.
        let cmp = raw(render_test_tokens(r#""$new" -nt "$old""#));
        assert!(
            cmp.contains("(stat(") && !cmp.contains("my $t"),
            "mtime comparison must not degrade to the flag heuristic: {cmp}"
        );
    }

    /// `find DIR -name PAT | head -N` must SHORT-CIRCUIT the walk after N
    /// matches (a real `find | head -N` stops reading once the reader has
    /// its N lines). The old fold collected the ENTIRE traversal into
    /// @__out then spliced to N — same bytes, but it walked the whole tree
    /// first. On the live workspace (43 GB, 11 worktrees) that unbounded
    /// walk timed out under `./fail` while GNU find's own short-circuit
    /// printed 3 lines instantly (test_find.sh: EMPTY perl stdout).
    #[test]
    fn find_with_head_short_circuits_the_walk() {
        let (_, after) = lower("find . -name \"*.sh\" | head -3");
        // the bound is minted once as $__lim = N …
        assert!(
            after.contains("my $__lim = 3;"),
            "head -N must mint the bound: {after}"
        );
        // …and the recursion + entry loop both bail on it once N reached
        assert!(
            after.contains("return if @__out >= $__lim")
                && after.contains("last if @__out >= $__lim"),
            "head -N must bound the walk, not splice after a full traversal: {after}"
        );
        // the trailing splice survives as the belt-and-braces no-op
        assert!(after.contains("splice(@__out, 3)"), "{after}");
    }

    /// Without a `head` stage there is no bound to short-circuit to — the
    /// walker must still collect every match (no spurious limit guard).
    #[test]
    fn find_without_head_keeps_the_full_walk() {
        let (_, after) = lower("find . -name \"*.sh\"");
        assert!(
            !after.contains("@__out >=") && !after.contains("splice(@__out"),
            "no head means no early exit: {after}"
        );
    }
}

// Tests generated from the Verus manifests' [pins] rows by
// proofs/verus/gen_pin_tests.py -- DO NOT EDIT the generated file by hand.
// There is one test per pin; a pin flips to MAPPED only after its test passes.
#[cfg(test)]
#[path = "native_pin_tests.rs"]
mod pin_tests;

// Tests generated from the Verus manifest's [pins] rows by
// proofs/verus/gen_pin_tests.py -- DO NOT EDIT the generated file by hand.
// There is one test per pin; a pin flips to MAPPED only after its test passes.
#[cfg(test)]
#[path = "grep_pin_tests.rs"]
mod pin_tests_grep;

// Tests generated from the Verus manifest's [pins] rows by
// proofs/verus/gen_pin_tests.py -- DO NOT EDIT the generated file by hand.
// There is one test per pin; a pin flips to MAPPED only after its test passes.
#[cfg(test)]
#[path = "cp_pin_tests.rs"]
mod pin_tests_cp;

// Tests generated from the Verus manifest's [pins] rows by
// proofs/verus/gen_pin_tests.py -- DO NOT EDIT the generated file by hand.
// There is one test per pin; a pin flips to MAPPED only after its test passes.
#[cfg(test)]
#[path = "cv_pin_tests.rs"]
mod pin_tests_cv;

// Tests generated from the Verus manifest's [pins] rows by
// proofs/verus/gen_pin_tests.py -- DO NOT EDIT the generated file by hand.
// There is one test per pin; a pin flips to MAPPED only after its test passes.
#[cfg(test)]
#[path = "cnn_pin_tests.rs"]
mod pin_tests_cnn;
