//! process-subst — materialize process substitution (`<(...)` / `>(...)`)
//! redirects into POSIX temp-file form, at the IR level.
//!
//! ## Need
//!
//! POSIX sh has no process substitution: bash's `<(...)` passes the
//! producer's output via a `/dev/fd/N` path *argument*; a POSIX-targeting
//! renderer cannot express it as a redirect-string patch (the path must
//! exist as a file before the command runs and be cleaned up after — a
//! statement-level lowering). This transform lowers every
//! `process-in`/`process-out` redirect on an `IrStmt::Redirect` into the
//! canonical temp-file materialization:
//!
//! ```text
//! tmp=$(mktemp)
//! { producer; } > tmp          # process-in: capture the producer's stdout
//! cmd … "$tmp" …               # the path stands where bash put /dev/fd/N
//! { producer; } < tmp          # process-out: the producer consumes the file
//! rm -f "$tmp"
//! ```
//!
//! (represented as `Assign` + `capture`-call, `Redirect`-wrapped producer
//! stmts, appended exec args, and a trailing `rm` exec — every node is in
//! the A1 contract, so all backends inherit the lowering).
//!
//! ## Placement
//!
//! Registered in `transforms.rs` (gated by `SH2_TRANSFORMS` like the
//! rest of the registry) — it runs in `ast_to_ir`, i.e. the ESTree file
//! pipeline and the `--shir` export — and is ALSO run at the A1 ingress
//! (cli `--shir-in-estree` / `--shir-in-perl`), so frontend A1 JSON
//! carrying process-in/out is materialized the same way the file pipeline
//! is. The ESTree corpus never sees process-in modes (estree.rs
//! `transform_cmd` rewrites `<(...)` to here-string + materialized-path
//! args BEFORE `ast_to_ir`), so the transform is a no-op there.
//!
//! ## Semantics / limits
//!
//! - The producer's shell text (the redirect target, reconstructed by
//!   `command_to_shell_text`) is re-parsed into IR stmts; a producer that
//!   fails to parse (or an exec shape that cannot take appended args)
//!   leaves the whole redirect untouched — the renderer's existing
//!   behavior stays in charge (refuse > guess).
//! - Nested process substitution inside a producer is materialized
//!   recursively.
//! - `mapfile`/`readarray` (no path-argument form) get the temp file via
//!   a stdin `r` redirect instead of an appended arg; everything else
//!   gets the path arg, mirroring bash's `/dev/fd/N` argument passing.
//! - The path arg is appended at the END of the arg list (the parser
//!   drops the original token positions; the estree pre-pass has the same
//!   convention). Trailing-position process substitutions are the
//!   corpus-proven shape.
//! - The trailing `rm -f` clobbers the command's exit status for a
//!   following `$?` — the same accepted limitation as the sh renderer's
//!   single-PS lowering; the multi-PS / `$?`-sensitive renderers do their
//!   own rc preservation.

use crate::ast::Command;
use crate::ir::{AssignTarget, IrExpr, IrProgram, IrRedirect, IrStmt, StrStyle};
use crate::parser::commands::parse_commands_from_text;

/// Apply the transform to a statement list. Returns whether anything
/// changed.
pub fn transform(stmts: &mut Vec<IrStmt>) -> bool {
    let mut n = 0usize;
    materialize(stmts, &mut n)
}

/// Program-level entry for the A1 ingress: walks top-level stmts AND the
/// `subs` (frontend-emitted function bodies live there).
pub fn transform_program(prog: &mut IrProgram) -> bool {
    let mut n = 0usize;
    let mut c = materialize(&mut prog.stmts, &mut n);
    for sub in &mut prog.subs {
        c |= materialize(&mut sub.body, &mut n);
    }
    c
}

// ── helpers ─────────────────────────────────────────────────────────

fn st(s: &str) -> IrExpr {
    IrExpr::Str(s.to_string(), StrStyle::DoubleQuoted)
}
fn var(name: &str) -> IrExpr {
    IrExpr::Var(name.to_string(), None)
}

/// Commands with no path-argument form (they read stdin when given no
/// file args, and error on a stray path operand). Everything else accepts
/// a path argument, which is what bash actually passes for `<(...)`.
fn stdin_only_command(name: &str) -> bool {
    matches!(name, "mapfile" | "readarray")
}

/// `tmp=$(mktemp)` — the Assign+capture form so every renderer sees the
/// capture (the sh renderer: `tmp="$(mktemp)"`; the ESTree renderer:
/// `sh2.setVar(..., sh2.capture(...))` — the runtime strips the trailing
/// newline like bash).
fn mktemp_assign(tmp: &str) -> IrStmt {
    IrStmt::Assign {
        targets: vec![AssignTarget {
            var: tmp.to_string(),
            sigil: None,
            indices: vec![],
        }],
        expr: IrExpr::Call {
            func: "capture".to_string(),
            args: vec![IrExpr::Arrow(vec![IrStmt::Exec {
                cmd: st("mktemp"),
                args: vec![],
                capture: None,
                redirects: vec![],
                env: vec![],
            }])],
        },
        asm: None,
    }
}

/// `{ producer…; } <op> tmp` — run the producer IR with the temp file as
/// the redirect target (stdout for process-in, stdin for process-out).
///
/// The producer statements are re-parsed shell text (`parse_producer`), so
/// a pipeline producer arrives here as a statement-position `pipeline(…)`
/// CALL — the shape whose only Perl lowering is `system('bash', '-c', …)`.
/// `shir-pipeline-native` sits EARLIER in the registry than this transform
/// and therefore never sees these freshly created statements. Re-apply it
/// here so the producer carries the canonical `IrStmt::Pipeline` form every
/// renderer already lowers natively (Perl: the `Redirect` arm's native
/// stage emission — the same shape Fix 8 lifts a redirect INTO; ESTree:
/// `stmt_to_estree` rebuilds the identical pipeline Call, the transform's
/// byte-identity contract). Gated the same way the registry gates it, so
/// `SH2_TRANSFORMS` can still turn the lowering off end-to-end.
fn producer_redirect(producer: Vec<IrStmt>, tmp: &IrExpr, mode: &str, fd: Option<i32>) -> IrStmt {
    let mut producer = producer;
    if crate::transforms::transform_enabled("shir-pipeline-native") {
        crate::transforms::shir_pipeline_native::transform(&mut producer);
    }
    IrStmt::Redirect {
        inner: producer,
        redirects: vec![IrRedirect {
            fd,
            mode: mode.to_string(),
            target: tmp.clone(),
            interpolate: false,
        }],
    }
}

/// `rm -f tmp…` — the cleanup exec.
/// `rm -f tmp…` — the cleanup exec. LIFTED here, not by the registry:
/// `fs-cmd-lift` has already run by the time this statement is appended, so
/// the cleanup used to keep the bare `Exec` shape and every `<(…)` program
/// shelled out `bash -c "rm -f …"` to delete the scratch files this very
/// transform minted. Re-apply the lift to the single appended statement (the
/// same late-append pattern `producer_redirect` uses for
/// `shir-pipeline-native`); the lift's `__ps_tmp*` rule accepts our own
/// scratch reads and still refuses a user variable. When the target backend
/// does not declare `FsCommand`, `transform` is a no-op and the cleanup keeps
/// its previous `Exec` route.
fn rm_exec(tmps: &[IrExpr]) -> IrStmt {
    let mut args = vec![st("-f")];
    args.extend(tmps.iter().cloned());
    let mut stmts = vec![IrStmt::Exec {
        cmd: st("rm"),
        args,
        capture: None,
        redirects: vec![],
        env: vec![],
    }];
    if crate::transforms::transform_enabled("fs-cmd-lift") {
        crate::transforms::fs_cmd_lift::transform(&mut stmts);
    }
    stmts.pop().expect("rm_exec always pushes one statement")
}

/// Parse the producer's shell text (reconstructed by the core's
/// `command_to_shell_text`) back into IR stmts. `None` on any parse or
/// lowering failure — the caller leaves the redirect untouched then.
/// A control byte / Debug-string artifact in the text means the
/// reconstruction fell into a Debug leak (a producer command kind
/// `command_to_shell_text` cannot express): real shell text never
/// contains these, so refuse rather than emit a garbage producer.
fn parse_producer(text: &str) -> Option<Vec<IrStmt>> {
    if text.contains('\u{1}')
        || text.contains("Literal(")
        || text.contains("None)")
        || text.contains("commands: [")
        || text.contains("SimpleCommand { ")
    {
        return None;
    }
    let commands: Vec<Command> = parse_commands_from_text(text).ok()?;
    let mut out = Vec::new();
    for c in &commands {
        out.extend(crate::shir::stmt_for_command(c));
    }
    Some(out)
}

// ── walkers ─────────────────────────────────────────────────────────

/// Recursively materialize every process substitution in the statement
/// list. `n` is the fresh-name counter (deterministic: names are assigned
/// in scan order, unique within the program).
fn materialize(stmts: &mut Vec<IrStmt>, n: &mut usize) -> bool {
    let mut changed = false;
    for s in stmts.iter_mut() {
        changed |= materialize_stmt(s, n);
    }
    changed
}

fn materialize_stmt(st: &mut IrStmt, n: &mut usize) -> bool {
    // Process substitution on a PIPELINE STAGE hoists OUT of the pipeline
    // first (see `materialize_pipeline_procsub`): the temps and producer
    // writes become plain statements around the pipeline, leaving the
    // stage as the bare consumer every renderer already lowers natively.
    if is_pipeline_stmt(st) {
        if let Some((pre, post)) = hoist_pipeline_procsub(st, n) {
            let mut stmts = pre;
            let pipeline = std::mem::replace(st, IrStmt::Block(Vec::new()));
            stmts.push(pipeline);
            stmts.extend(post);
            *st = IrStmt::Block(stmts);
            // Recurse: any leftover (non-exact) stage shape still takes the
            // generic in-place path, and the hoisted statements walk
            // normally (they hold no process specs of their own).
            if let IrStmt::Block(b) = st {
                materialize(b, n);
            }
            return true;
        }
    }
    match st {
        IrStmt::If {
            cond,
            then,
            elsifs,
            else_,
        } => {
            let mut c = materialize_expr(cond, n);
            c |= materialize(then, n);
            for (ec, eb) in elsifs.iter_mut() {
                c |= materialize_expr(ec, n);
                c |= materialize(eb, n);
            }
            c |= materialize(else_, n);
            c
        }
        IrStmt::For { iter, body, .. } => {
            let mut c = materialize_expr(iter, n);
            c |= materialize(body, n);
            c
        }
        IrStmt::While { cond, body, .. } => {
            let mut c = materialize_expr(cond, n);
            c |= materialize(body, n);
            c
        }
        IrStmt::DoWhile { body, cond, .. } => {
            let mut c = materialize(body, n);
            c |= materialize_expr(cond, n);
            c
        }
        IrStmt::Case {
            discriminant,
            clauses,
        } => {
            let mut c = materialize_expr(discriminant, n);
            for cl in clauses.iter_mut() {
                c |= materialize(&mut cl.body, n);
            }
            c
        }
        IrStmt::Block(b) | IrStmt::Subshell(b) | IrStmt::Background(b) => materialize(b, n),
        IrStmt::Function { body, .. } => materialize(body, n),
        IrStmt::Pipeline { stages, .. } => {
            let mut c = false;
            for stg in stages.iter_mut() {
                c |= materialize(stg, n);
            }
            c
        }
        IrStmt::Expr(e) => materialize_expr(e, n),
        IrStmt::Assign { expr, .. } => materialize_expr(expr, n),
        IrStmt::Declare { init, .. } => init
            .as_mut()
            .map(|i| materialize_expr(i, n))
            .unwrap_or(false),
        IrStmt::Output { value, .. } => materialize_expr(value, n),
        IrStmt::WriteFile { path, content, .. } => {
            materialize_expr(path, n) | materialize_expr(content, n)
        }
        IrStmt::Exec { cmd, args, env, .. } => {
            let mut c = materialize_expr(cmd, n);
            for a in args.iter_mut() {
                c |= materialize_expr(a, n);
            }
            for (_, v) in env.iter_mut() {
                c |= materialize_expr(v, n);
            }
            c
        }
        IrStmt::Redirect { inner, redirects } => {
            let mut c = materialize(inner, n);
            if redirects
                .iter()
                .any(|r| r.mode == "process-in" || r.mode == "process-out")
            {
                if let Some(replacement) = materialize_redirect(inner, redirects, n) {
                    *st = replacement;
                    c = true;
                }
            }
            c
        }
        _ => false,
    }
}

fn materialize_expr(e: &mut IrExpr, n: &mut usize) -> bool {
    match e {
        IrExpr::Arrow(stmts) => materialize(stmts, n),
        IrExpr::Call { func, args } if func == "redirect" => {
            // Expression-context process substitution: the call-form
            // `redirect(Arrow([exec …]), [spec …])` (the A1 shape for
            // command-substitution / pipeline contexts; see
            // `command_arrow_stmts`). Materialize the process specs the
            // same way as the statement form.
            let mut c = false;
            for a in args.iter_mut() {
                c |= materialize_expr(a, n);
            }
            c |= materialize_redirect_call(args, n);
            c
        }
        IrExpr::Call { args, .. } => {
            let mut c = false;
            for a in args.iter_mut() {
                c |= materialize_expr(a, n);
            }
            c
        }
        IrExpr::BinOp { lhs, rhs, .. } => materialize_expr(lhs, n) | materialize_expr(rhs, n),
        IrExpr::Array(els) => {
            let mut c = false;
            for a in els.iter_mut() {
                c |= materialize_expr(a, n);
            }
            c
        }
        IrExpr::Object(pairs) => {
            let mut c = false;
            for (_, v) in pairs.iter_mut() {
                c |= materialize_expr(v, n);
            }
            c
        }
        IrExpr::Index { key, .. } => materialize_expr(key, n),
        // the first-class Capture node (core request
        // zsh-sh-go-20260814-230503): a process substitution inside a
        // command substitution (`x=$(diff <(a) <(b))`) lives under the
        // Capture's Arrow — materialize it like the Call-capture form.
        IrExpr::Capture { expr, .. } => materialize_expr(expr, n),
        _ => false,
    }
}

// ── the rewrite ─────────────────────────────────────────────────────

/// Materialize one redirect wrapper's process substitutions. Returns the
/// replacement statement (a `Block`: mktemp(s) + producer write(s), the
/// original exec with tmp-path args appended / stdin redirects, the
/// process-out producer read(s), the cleanup `rm`), or `None` when the
/// shape is not materializable — the redirect list is left untouched
/// then.
/// True for the two pipeline spellings: the call form
/// `Expr(Call { "pipeline", [Array([Arrow…])] })` (what the file pipeline
/// keeps when a stage is not natively renderable) and the statement form
/// `IrStmt::Pipeline`.
fn is_pipeline_stmt(st: &IrStmt) -> bool {
    matches!(st, IrStmt::Pipeline { .. })
        || matches!(
            st,
            IrStmt::Expr(IrExpr::Call { func, .. }) if func == "pipeline"
        )
}

/// A redirect spec carrying process substitution.
fn is_process_spec(s: &IrExpr) -> bool {
    matches!(s, IrExpr::Object(pairs) if pairs.iter().any(|(k, v)| {
        (k == "mode")
            && matches!(v, IrExpr::Str(m, _) if m == "process-in" || m == "process-out")
    }))
}

fn process_spec_mode(s: &IrExpr) -> Option<&'static str> {
    match s {
        IrExpr::Object(pairs) => pairs
            .iter()
            .find(|(k, _)| k == "mode")
            .and_then(|(_, v)| match v {
                IrExpr::Str(m, _) if m == "process-in" => Some("process-in"),
                IrExpr::Str(m, _) if m == "process-out" => Some("process-out"),
                _ => None,
            }),
        _ => None,
    }
}

/// Process substitution as a PIPELINE-STAGE ARGUMENT (`paste <(a) <(b) |
/// head`, `echo x | grep -f <(…)`): materialize the temps and producer
/// writes OUTSIDE the pipeline, leaving the stage as the bare consumer
/// with tmp-path args. Mutates the stage vectors in place; returns the
/// statements to place BEFORE and AFTER the whole pipeline, or `None`
/// when no exact stage carries a process spec (nothing is mutated then).
///
/// ## Why hoist
///
/// The in-place path (`materialize_redirect_call`) buries mktemp + the
/// producer writes INSIDE the stage, so stage 0 becomes
/// `redirect(and(…), [])` — a shape no renderer lowers natively. Perl's
/// fallback (`ir.rs procsub_materialization_to_cmd`) then REVERSES the
/// materialization back into `<(...)` text and shells the whole pipeline
/// out to `bash -c` — the fail-shir sites on 064_hard_to_generate,
/// 064_09_process_substitution_pipeline and 019_grep_regex. After the
/// hoist the stage is `paste $__ps_tmp0 $__ps_tmp1 | head -10`, which the
/// native pipeline paths already render, and the producers render as
/// plain `{ cut|sort } > $__ps_tmpN` redirect statements.
///
/// ## Semantics
///
/// bash starts `<(...)` producers before the consumer runs; hoisting them
/// to statements before the pipeline keeps that guarantee (the file is
/// filled before the pipeline starts) — what the in-place path already
/// assumed for the non-pipeline consumer. The trailing `rm` runs AFTER the
/// whole pipeline (the consumer's stdout may still be draining through
/// the pipe; the unlink does not disturb it). Non-process redirect specs
/// stay on the consumer; nested process substitution inside a producer is
/// materialized recursively (`materialize(&mut producer)`). Any
/// parse/shape failure returns `None` with NOTHING mutated — the generic
/// in-place path keeps charge (refuse > guess).
fn hoist_pipeline_procsub(st: &mut IrStmt, n: &mut usize) -> Option<(Vec<IrStmt>, Vec<IrStmt>)> {
    // Collect the stage vectors. The call form must be all-Arrows (any
    // other element shape is left to the generic path).
    let mut stages: Vec<&mut Vec<IrStmt>> = Vec::new();
    match st {
        IrStmt::Expr(IrExpr::Call { func, args }) if func == "pipeline" => {
            if args.len() != 1 {
                return None;
            }
            let Some(IrExpr::Array(els)) = args.first_mut() else {
                return None;
            };
            if !els.iter().all(|e| matches!(e, IrExpr::Arrow(_))) {
                return None;
            }
            for el in els.iter_mut() {
                if let IrExpr::Arrow(v) = el {
                    stages.push(v);
                }
            }
        }
        IrStmt::Pipeline { stages: stgs, .. } => stages.extend(stgs.iter_mut()),
        _ => return None,
    }

    // Pass 1 (clones only — atomic: a failure mutates nothing): build the
    // replacement consumer stage and the hoisted pre/post statements.
    let mut pre: Vec<IrStmt> = Vec::new();
    let mut post: Vec<IrStmt> = Vec::new();
    let mut cleanup: Vec<IrExpr> = Vec::new();
    let mut commits: Vec<(usize, Vec<IrStmt>)> = Vec::new();
    for (idx, stage) in stages.iter().enumerate() {
        // Exact shape with at least one process spec: the stage is a
        // single call-form redirect wrapping a single exec/builtin.
        let (inner_stmts, specs): (Vec<IrStmt>, Vec<IrExpr>) = match stage.as_slice() {
            [IrStmt::Expr(IrExpr::Call { func, args })] if func == "redirect" => {
                match args.as_slice() {
                    [IrExpr::Arrow(v), IrExpr::Array(sp)]
                        if matches!(
                            v.as_slice(),
                            [IrStmt::Expr(IrExpr::Call { func: f, .. })]
                                if matches!(f.as_str(), "exec" | "builtin")
                        ) =>
                    {
                        (v.clone(), sp.clone())
                    }
                    _ => continue,
                }
            }
            _ => continue,
        };
        if !specs.iter().any(is_process_spec) {
            continue;
        }
        let cmd_name = match inner_stmts.as_slice() {
            [IrStmt::Expr(IrExpr::Call { args, .. })] => match args.first() {
                Some(IrExpr::Str(s, _)) => Some(s.clone()),
                _ => None,
            },
            _ => None,
        };
        let stdin_only = cmd_name.as_deref().map(stdin_only_command).unwrap_or(false);

        let mut inner = inner_stmts;
        let mut arg_paths: Vec<IrExpr> = Vec::new();
        let mut kept: Vec<IrExpr> = Vec::new();
        let mut ok = true;
        for spec in &specs {
            let mode = process_spec_mode(spec);
            let Some(mode) = mode else {
                kept.push(spec.clone()); // a plain redirect stays on the consumer
                continue;
            };
            let IrExpr::Object(pairs) = spec else {
                ok = false;
                break;
            };
            let Some(text) = pairs
                .iter()
                .find(|(k, _)| k == "target")
                .and_then(|(_, v)| match v {
                    IrExpr::Str(s, _) => Some(s.clone()),
                    _ => None,
                })
            else {
                ok = false;
                break;
            };
            let Some(mut producer) = parse_producer(&text) else {
                ok = false;
                break;
            };
            materialize(&mut producer, n); // nested process substitution
            let tmp = format!("__ps_tmp{n}");
            *n += 1;
            let tmp_v = var(&tmp);
            pre.push(mktemp_assign(&tmp));
            cleanup.push(tmp_v.clone());
            if mode == "process-in" {
                pre.push(producer_redirect(producer, &tmp_v, "w", Some(1)));
                if stdin_only {
                    // mapfile/readarray cannot take a path arg: the kept
                    // spec becomes a stdin read of the temp (the
                    // materialize_redirect_call convention).
                    let mut pairs2: Vec<(String, IrExpr)> = Vec::new();
                    for (k, v) in pairs {
                        if k == "mode" {
                            pairs2.push((
                                k.clone(),
                                IrExpr::Str("r".to_string(), StrStyle::DoubleQuoted),
                            ));
                        } else if k == "target" {
                            pairs2.push((k.clone(), tmp_v.clone()));
                        } else {
                            pairs2.push((k.clone(), v.clone()));
                        }
                    }
                    kept.push(IrExpr::Object(pairs2));
                } else {
                    // bash passes the /dev/fd/N path as an argument
                    arg_paths.push(tmp_v);
                }
            } else {
                // process-out: the consumer writes the file; the producer
                // reads it afterwards (post, before the rm below)
                arg_paths.push(tmp_v.clone());
                post.push(producer_redirect(producer, &tmp_v, "r", Some(0)));
            }
        }
        if !ok {
            return None; // nothing was mutated — generic path keeps charge
        }
        // Commit the consumer: exec args gain the tmp paths (trailing
        // position — the same convention everywhere in this file).
        if !arg_paths.is_empty() {
            match inner.as_mut_slice() {
                [IrStmt::Expr(IrExpr::Call { args, .. })] => match args.get_mut(1) {
                    Some(IrExpr::Array(els)) => {
                        els.extend(arg_paths.iter().cloned());
                    }
                    _ => return None,
                },
                _ => return None,
            }
        }
        let consumer = if kept.is_empty() {
            match inner.into_iter().next() {
                Some(s) => vec![s],
                None => return None,
            }
        } else {
            vec![IrStmt::Expr(IrExpr::Call {
                func: "redirect".to_string(),
                args: vec![IrExpr::Arrow(inner), IrExpr::Array(kept)],
            })]
        };
        commits.push((idx, consumer));
    }
    if commits.is_empty() {
        return None; // no process spec on any exact stage
    }
    if !cleanup.is_empty() {
        post.push(rm_exec(&cleanup));
    }

    // Pass 2: commit.
    for (idx, consumer) in commits {
        *stages[idx] = consumer;
    }
    Some((pre, post))
}

fn materialize_redirect(
    inner: &mut Vec<IrStmt>,
    redirects: &mut Vec<IrRedirect>,
    n: &mut usize,
) -> Option<IrStmt> {
    // Two consumer shapes are materialized:
    //
    // 1. Single appendable exec (diff <(a) <(b)) — the temp path is
    //    appended as an argument (bash's /dev/fd/N argument passing).
    // 2. ANY other consumer shape (while … done < <(cmd), compound
    //    bodies) — the fd-0/fd-1 process redirect is REWRITTEN to a
    //    plain temp-file redirect on the same fd; the consumer keeps its
    //    original statements and reads the materialized file. Semantically
    //    equal unless producer and consumer interact through the stream.
    let appendable = matches!(
        inner.as_slice(),
        [IrStmt::Expr(IrExpr::Call { func, .. })] if func == "exec"
    ) || matches!(inner.as_slice(), [IrStmt::Exec { .. }]);
    let has_process = redirects
        .iter()
        .any(|r| r.mode == "process-in" || r.mode == "process-out");
    if !appendable {
        if !has_process {
            return None;
        }
        // Non-exec consumer: retarget each process redirect at a fresh
        // temp file, pre-run the producers, clean up after.
        let mut pre: Vec<IrStmt> = Vec::new();
        let mut post: Vec<IrStmt> = Vec::new();
        let mut cleanup: Vec<IrExpr> = Vec::new();
        let mut new_redirects: Vec<IrRedirect> = Vec::new();
        for r in redirects.iter_mut() {
            if r.mode != "process-in" && r.mode != "process-out" {
                new_redirects.push(r.clone());
                continue;
            }
            let text = match &r.target {
                IrExpr::Str(s, _) => s.clone(),
                _ => return None,
            };
            let mut producer = parse_producer(&text)?;
            materialize(&mut producer, n);
            let tmp = format!("__ps_tmp{n}");
            *n += 1;
            let tmp_v = var(&tmp);
            pre.push(mktemp_assign(&tmp));
            cleanup.push(tmp_v.clone());
            // The consumer's redirect, and the producer's, are INVERSES:
            // `done < <(P)`  ->  `P > tmp` (fd 1, write) ; `cmd > >(P)`  ->
            // `P < tmp` (fd 0, read). Reusing the consumer's pair made the
            // process-in producer a READ of the temp file — nothing ever
            // wrote it, so the consumer read an empty file and the real
            // producer output leaked to the program's stdout.
            let (fd, mode) = if r.mode == "process-in" {
                (Some(0), "r")
            } else {
                (Some(1), "w")
            };
            new_redirects.push(IrRedirect {
                fd,
                mode: mode.to_string(),
                target: tmp_v.clone(),
                interpolate: false,
            });
            let (pfd, pmode) = if r.mode == "process-in" {
                (Some(1), "w")
            } else {
                (Some(0), "r")
            };
            let prod = producer_redirect(producer, &tmp_v, pmode, pfd);
            if r.mode == "process-in" {
                // the producer must have filled the file before the consumer reads it
                pre.push(prod);
            } else {
                // process-out: the consumer writes the file, so the producer
                // can only read it afterwards (it runs in `post`, before the
                // cleanup `rm` appended below).
                post.push(prod);
            }
        }
        if !cleanup.is_empty() {
            post.push(rm_exec(&cleanup));
        }
        let mut out = pre;
        out.push(IrStmt::Redirect {
            inner: std::mem::take(inner),
            redirects: new_redirects,
        });
        out.extend(post);
        return Some(IrStmt::Block(out));
    }
    let cmd_name = exec_cmd_name(inner);
    let stdin_only = cmd_name.as_deref().map(stdin_only_command).unwrap_or(false);

    // Build everything BEFORE mutating the original stmt; any failure
    // leaves the redirect list intact.
    let mut pre: Vec<IrStmt> = Vec::new();
    let mut post: Vec<IrStmt> = Vec::new();
    let mut arg_paths: Vec<IrExpr> = Vec::new();
    let mut in_redirects: Vec<IrRedirect> = Vec::new();
    let mut cleanup: Vec<IrExpr> = Vec::new();
    for r in redirects.iter() {
        if r.mode != "process-in" && r.mode != "process-out" {
            continue;
        }
        let text = match &r.target {
            IrExpr::Str(s, _) => s.clone(),
            _ => return None, // non-string producer — leave untouched
        };
        let mut producer = parse_producer(&text)?;
        // nested process substitution inside the producer
        materialize(&mut producer, n);
        let tmp = format!("__ps_tmp{n}");
        *n += 1;
        let tmp_v = var(&tmp);
        pre.push(mktemp_assign(&tmp));
        cleanup.push(tmp_v.clone());
        if r.mode == "process-in" {
            // capture the producer's stdout into the temp file
            pre.push(producer_redirect(producer, &tmp_v, "w", Some(1)));
            if stdin_only {
                // mapfile/readarray cannot take a path arg — feed stdin
                in_redirects.push(IrRedirect {
                    fd: Some(0),
                    mode: "r".to_string(),
                    target: tmp_v,
                    interpolate: false,
                });
            } else {
                // bash passes the /dev/fd/N path as an argument
                arg_paths.push(tmp_v);
            }
        } else {
            // process-out: the exec writes the temp file; the producer
            // consumes it afterwards
            arg_paths.push(tmp_v.clone());
            post.push(producer_redirect(producer, &tmp_v, "r", Some(0)));
        }
    }
    if arg_paths.is_empty() && in_redirects.is_empty() {
        return None;
    }
    if !append_exec_args(inner, &arg_paths) {
        return None;
    }

    let mut exec_redirects: Vec<IrRedirect> = Vec::new();
    for r in redirects.drain(..) {
        if r.mode != "process-in" && r.mode != "process-out" {
            exec_redirects.push(r);
        }
    }
    exec_redirects.extend(in_redirects);
    let exec_stmt = if exec_redirects.is_empty() {
        let mut i = Vec::new();
        std::mem::swap(inner, &mut i);
        match i.len() {
            1 => i.pop().unwrap(),
            _ => IrStmt::Block(i),
        }
    } else {
        IrStmt::Redirect {
            inner: std::mem::take(inner),
            redirects: exec_redirects,
        }
    };

    let has_post = !post.is_empty();
    let mut out = pre;
    out.push(exec_stmt);
    out.extend(post);
    if cleanup.is_empty() {
        return Some(IrStmt::Block(out));
    }
    let rm = rm_exec(&cleanup);
    if !has_post {
        // process-in only: use a Block (sequential) instead of and().
        // The and() form renders as `{ …; exec; } && { rm …; }` which
        // breaks when the exec is part of a PIPELINE (`paste <(…) <(…)
        // | head -10`) — the `| head` would apply to the rm cleanup
        // instead of to paste, because | binds tighter than && in bash.
        // Sequential execution is correct: paste writes to stdout which
        // goes through head, and the rm cleans up after.
        out.push(rm);
        Some(IrStmt::Block(out))
    } else {
        // process-out present: the producer-read must run regardless of
        // the exec's status (it CONSUMES the file), so a plain sequence
        // stays; the trailing rm is the last status (accepted caveat).
        out.push(rm);
        Some(IrStmt::Block(out))
    }
}

/// Materialize process substitutions in the call-form redirect
/// (`redirect(Arrow([exec …]), [spec …])` — command-substitution and
/// pipeline contexts, see `command_arrow_stmts`). Rewrites the arrow in
/// place: mktemp + producer-write stmts are PREPENDED, the exec gains the
/// tmp-path args, process specs are dropped (or turned into a stdin `r`
/// spec for mapfile/readarray), process-out producer-reads and the `rm`
/// cleanup are APPENDED. Returns false (leaves everything untouched)
/// when any producer fails to parse or the exec shape is not found.
fn materialize_redirect_call(call_args: &mut [IrExpr], n: &mut usize) -> bool {
    let [IrExpr::Arrow(stmts), IrExpr::Array(specs)] = call_args else {
        return false;
    };
    // the redirect wraps a single exec call inside the arrow
    let exec_ok = matches!(
        stmts.as_slice(),
        [IrStmt::Expr(IrExpr::Call { func, args })]
            if func == "exec"
                && matches!(args.get(1), Some(IrExpr::Array(_)))
    );
    if !exec_ok {
        return false;
    }
    let cmd_name = match stmts.as_slice() {
        [IrStmt::Expr(IrExpr::Call { args, .. })] => match args.first() {
            Some(IrExpr::Str(s, _)) => Some(s.clone()),
            _ => None,
        },
        _ => None,
    };
    let stdin_only = cmd_name.as_deref().map(stdin_only_command).unwrap_or(false);

    // build everything BEFORE mutating; any failure leaves it untouched
    let mut pre: Vec<IrStmt> = Vec::new();
    let mut post: Vec<IrStmt> = Vec::new();
    let mut arg_paths: Vec<IrExpr> = Vec::new();
    let mut kept_specs: Vec<IrExpr> = Vec::new();
    let mut cleanup: Vec<IrExpr> = Vec::new();
    let mut materialized = false;
    for spec in specs.iter() {
        let IrExpr::Object(pairs) = spec else {
            kept_specs.push(spec.clone());
            continue;
        };
        let mode = pairs
            .iter()
            .find(|(k, _)| k == "mode")
            .and_then(|(_, v)| match v {
                IrExpr::Str(s, _) => Some(s.clone()),
                _ => None,
            });
        if !matches!(mode.as_deref(), Some("process-in" | "process-out")) {
            kept_specs.push(spec.clone());
            continue;
        }
        materialized = true;
        let text = pairs
            .iter()
            .find(|(k, _)| k == "target")
            .and_then(|(_, v)| match v {
                IrExpr::Str(s, _) => Some(s.clone()),
                _ => None,
            });
        let text = match text {
            Some(t) => t,
            None => return false,
        };
        let mut producer = match parse_producer(&text) {
            Some(p) => p,
            None => return false,
        };
        materialize(&mut producer, n);
        let tmp = format!("__ps_tmp{n}");
        *n += 1;
        let tmp_v = var(&tmp);
        pre.push(mktemp_assign(&tmp));
        cleanup.push(tmp_v.clone());
        if mode.as_deref() == Some("process-in") {
            pre.push(producer_redirect(producer, &tmp_v, "w", Some(1)));
            if stdin_only {
                // mapfile/readarray cannot take a path arg — feed stdin
                let mut pairs2: Vec<(String, IrExpr)> = Vec::new();
                for (k, v) in pairs {
                    if k == "mode" {
                        pairs2.push((k.clone(), st("r")));
                    } else if k == "target" {
                        pairs2.push((k.clone(), tmp_v.clone()));
                    } else {
                        pairs2.push((k.clone(), v.clone()));
                    }
                }
                kept_specs.push(IrExpr::Object(pairs2));
            } else {
                arg_paths.push(tmp_v);
            }
        } else {
            // process-out: the exec writes tmp; the producer reads it after
            arg_paths.push(tmp_v.clone());
            post.push(producer_redirect(producer, &tmp_v, "r", Some(0)));
        }
    }
    if !materialized {
        return false;
    }
    // commit: exec args gain the tmp paths
    if let [IrStmt::Expr(IrExpr::Call {
        args: call_args2, ..
    })] = stmts.as_mut_slice()
    {
        if let Some(IrExpr::Array(els)) = call_args2.get_mut(1) {
            els.extend(arg_paths.iter().cloned());
        }
    }
    *specs = kept_specs;
    let has_post = !post.is_empty();
    let mut seq = pre;
    seq.extend(stmts.drain(..));
    seq.extend(post);
    if cleanup.is_empty() {
        *stmts = seq;
        return true;
    }
    let rm = rm_exec(&cleanup);
    if has_post {
        // process-out present: the producer-read runs regardless of the
        // exec's status — plain sequence, rm last (status caveat).
        seq.push(rm);
        *stmts = seq;
    } else {
        // process-in only: `and(Arrow([mktemp, writes, exec]),
        // Arrow([rm]))` — the rm runs only on the exec's success, so the
        // enclosing status dispatch sees the exec's code either way.
        *stmts = vec![IrStmt::Expr(IrExpr::Call {
            func: "and".to_string(),
            args: vec![IrExpr::Arrow(seq), IrExpr::Arrow(vec![rm])],
        })];
    }
    true
}

/// The command name of the wrapped exec (for the stdin-only decision).
fn exec_cmd_name(inner: &[IrStmt]) -> Option<String> {
    match inner {
        [IrStmt::Expr(IrExpr::Call { func, args })] if func == "exec" => match args.first() {
            Some(IrExpr::Str(s, _)) => Some(s.clone()),
            _ => None,
        },
        [IrStmt::Exec { cmd, .. }] => match cmd {
            IrExpr::Str(s, _) => Some(s.clone()),
            _ => None,
        },
        _ => None,
    }
}

/// Append the materialized temp-file paths to the exec's argument list
/// (bash's `/dev/fd/N` argument position; trailing position — the same
/// convention as the estree pre-pass). Returns false when the arg list
/// cannot be found (aborts the rewrite).
fn append_exec_args(inner: &mut [IrStmt], args: &[IrExpr]) -> bool {
    match inner {
        [IrStmt::Expr(IrExpr::Call {
            func,
            args: call_args,
        })] if func == "exec" => match call_args.get_mut(1) {
            Some(IrExpr::Array(els)) => {
                els.extend(args.iter().cloned());
                true
            }
            _ => false,
        },
        [IrStmt::Exec {
            args: exec_args, ..
        }] => {
            exec_args.extend(args.iter().cloned());
            true
        }
        _ => false,
    }
}

// ── tests ───────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shir::ast_to_ir_raw;
    use crate::shir_json::shir_to_shir_json;

    fn lower(src: &str) -> String {
        let commands = parse_commands_from_text(src).expect("parse");
        let mut prog = ast_to_ir_raw(&commands);
        assert!(transform(&mut prog.stmts), "transform changed nothing");
        crate::shir_json::shir_to_shir_json(&prog)
    }

    fn lower_untouched(src: &str) -> String {
        let commands = parse_commands_from_text(src).expect("parse");
        let mut prog = ast_to_ir_raw(&commands);
        assert!(!transform(&mut prog.stmts), "transform should be a no-op");
        crate::shir_json::shir_to_shir_json(&prog)
    }

    /// The (fd, mode) of every redirect node in the lowered program, in
    /// emission order — the observable shape a renderer consumes.
    fn redirect_pairs(json: &str) -> Vec<(i64, String)> {
        let mut out = Vec::new();
        // `{"fd":N,...,"mode":"X","target":{"name":"__ps_tmpY"…`
        let bytes: Vec<char> = json.chars().collect();
        let mut i = 0;
        while let Some(p) = json[i..].find("\"fd\":").map(|p| p + i) {
            let rest: String = bytes[p + 5..].iter().take(64).collect();
            let fd: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            let mode = rest
                .split_once("\"mode\":\"")
                .and_then(|(_, m)| m.split_once('"'))
                .map(|(m, _)| m.to_string());
            out.push((fd.parse().unwrap_or(-1), mode.unwrap_or_default()));
            i = p + 5;
        }
        out
    }

    /// `done < <(P)` is NOT an exec consumer, so it takes the
    /// `!appendable` branch. There the producer's redirect must be the
    /// INVERSE of the consumer's: producer writes fd 1, consumer reads fd 0.
    /// Reusing the consumer's pair made the producer a READ of the temp
    /// file — nothing wrote it, so the consumer read an empty file while the
    /// real producer output leaked to the program's stdout.
    #[test]
    fn while_done_process_in_producer_writes_and_consumer_reads() {
        let json = lower("while read -r line; do echo \"$line\"; done < <(printf 'a\\n')");
        let pairs = redirect_pairs(&json);
        assert_eq!(
            pairs,
            vec![(1, "w".to_string()), (0, "r".to_string())],
            "producer must be fd 1 mode w, consumer fd 0 mode r: {json}"
        );
    }

    /// The mirror: `cmd > >(P)` on a non-exec consumer. The consumer's
    /// redirect is a WRITE on fd 1 and the producer READS fd 0 afterwards.
    #[test]
    fn process_out_consumer_writes_and_producer_reads() {
        let json = lower("if true; then echo hi; fi > >(cat)");
        let pairs = redirect_pairs(&json);
        assert_eq!(
            pairs,
            vec![(1, "w".to_string()), (0, "r".to_string())],
            "consumer must be fd 1 mode w, producer fd 0 mode r: {json}"
        );
    }

    /// `paste <(a) <(b) | head` must hoist the materialization OUT of the
    /// pipeline: mktemp + producer writes are plain statements BEFORE the
    /// pipeline, the stage is the bare consumer with tmp-path args, and the
    /// rm comes AFTER. In place, the stage became `redirect(and(…), [])` —
    /// the shape perl's renderer reverses back into `<(...)` text and
    /// shells out to `bash -c` (the fail-shir sites on 064 / 064_09).
    #[test]
    fn pipeline_process_ins_hoist_outside_the_pipeline() {
        let json = lower("paste <(echo a) <(echo b) | head -2");
        assert!(!json.contains("process-in"), "{json}");
        assert!(
            json.contains("__ps_tmp0") && json.contains("__ps_tmp1"),
            "{json}"
        );
        let pipeline_at = json.find("\"func\":\"pipeline\"").expect("pipeline call");
        let tmp_at = json.find("__ps_tmp0").expect("mktemp assign");
        assert!(
            tmp_at < pipeline_at,
            "mktemp + producer writes hoisted BEFORE the pipeline: {json}"
        );
        let rm_at = json.rfind("\"rm\"").expect("cleanup rm");
        assert!(rm_at > pipeline_at, "cleanup after the pipeline: {json}");
        // the stage is the bare consumer: `paste` carries the tmp args
        let paste_at = json.find("\"paste\"").expect("paste stage");
        let tmp_arg = json[paste_at..].find("__ps_tmp0").expect("tmp arg on paste");
        assert!(paste_at + tmp_arg < rm_at, "{json}");
    }

    /// A grep `-f` producer feeding a PIPELINE consumer hoists the same way
    /// (019_grep_regex's `echo … | grep -f <(…)`).
    #[test]
    fn pipeline_consumer_grep_f_hoists_its_producer() {
        let json = lower("echo x | grep -f <(echo y)");
        assert!(!json.contains("process-in"), "{json}");
        assert!(json.contains("\"grep\"") && json.contains("__ps_tmp0"), "{json}");
        let pipeline_at = json.find("\"func\":\"pipeline\"").expect("pipeline call");
        let tmp_at = json.find("__ps_tmp0").expect("mktemp assign");
        assert!(tmp_at < pipeline_at, "hoisted before the pipeline: {json}");
    }

    #[test]
    fn process_in_materializes_to_temp_file() {
        let json = lower("grep -f <(echo hi)");
        // mktemp capture assign
        assert!(json.contains("\"__ps_tmp0\""), "{json}");
        assert!(json.contains("\"mktemp\""), "{json}");
        // producer write: `echo hi` with stdout -> tmp
        assert!(json.contains("\"echo\""), "{json}");
        assert!(json.contains("\"w\""), "{json}");
        // the exec keeps its args and gains the tmp path arg
        assert!(json.contains("\"grep\""), "{json}");
        assert!(json.contains("\"-f\""), "{json}");
        // cleanup
        assert!(json.contains("\"rm\""), "{json}");
        // no process-in mode survives
        assert!(!json.contains("process-in"), "{json}");
    }

    #[test]
    fn two_process_ins_get_two_temps() {
        let json = lower("diff <(a) <(b)");
        assert!(json.contains("\"__ps_tmp0\""), "{json}");
        assert!(json.contains("\"__ps_tmp1\""), "{json}");
        assert!(!json.contains("process-in"), "{json}");
    }

    #[test]
    fn process_out_runs_producer_after() {
        let json = lower("tee > >(cat)");
        assert!(json.contains("\"__ps_tmp0\""), "{json}");
        // the producer reads the temp file after the exec
        assert!(json.contains("\"cat\""), "{json}");
        assert!(json.contains("\"mode\":\"r\""), "{json}");
        assert!(!json.contains("process-out"), "{json}");
    }

    #[test]
    fn mapfile_gets_stdin_redirect_not_arg() {
        let json = lower("mapfile -t arr < <(echo x)");
        // stdin redirect form: mode "r" on the temp file, NO appended arg
        assert!(json.contains("\"mode\":\"r\""), "{json}");
        assert!(!json.contains("process-in"), "{json}");
    }

    #[test]
    fn nested_producer_is_materialized() {
        let json = lower("diff <(sort <(echo y)) z");
        assert!(json.contains("\"__ps_tmp0\""), "{json}");
        assert!(json.contains("\"__ps_tmp1\""), "{json}");
        assert!(!json.contains("process-in"), "{json}");
    }

    #[test]
    fn no_process_substitution_is_noop() {
        lower_untouched("echo hello world");
        lower_untouched("grep -f file < input");
        lower_untouched("for i in 1 2 3; do echo $i; done");
    }

    #[test]
    fn deterministic_across_runs() {
        let src = "diff <(a) <(b)";
        let j1 = lower(src);
        let j2 = lower(src);
        assert_eq!(j1, j2);
    }

    #[test]
    fn producer_debug_leak_leaves_redirect() {
        // a producer command kind `command_to_shell_text` cannot express
        // (a For loop) leaks a Debug string with the SH2GLOB magic byte —
        // the transform refuses it and the redirect survives untouched
        let commands =
            parse_commands_from_text("grep -f <(for i in 1; do echo $i; done)").expect("parse");
        let mut prog = ast_to_ir_raw(&commands);
        let before = crate::shir_json::shir_to_shir_json(&prog);
        let changed = transform(&mut prog.stmts);
        let after = crate::shir_json::shir_to_shir_json(&prog);
        assert_eq!(
            before, after,
            "unmaterializable producer must not be touched"
        );
        assert!(!changed);
    }

    #[test]
    fn capture_context_is_materialized() {
        // `x=$(diff <(a) <(b))` — the capture arrow's stmts
        let json = lower("x=$(diff <(a) <(b))");
        assert!(json.contains("\"__ps_tmp0\""), "{json}");
        assert!(!json.contains("process-in"), "{json}");
    }
}
/* Tests generated from the Verus manifest's [pins] rows by
 * proofs/verus/gen_pin_tests.py -- DO NOT EDIT the generated file by hand.
 * There is one test per pin; a pin flips to MAPPED only after its test passes. */
#[cfg(test)]
#[path = "process_subst_pin_tests.rs"]
mod pin_tests;