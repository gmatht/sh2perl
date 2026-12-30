//! copy-propagation — fold single-def (SSA-style) constant and copy
//! variables into their reads, the shIR equivalent of the stalled
//! proposal estree-20260813-183713 (a1-ssa-const-copy-prop). The GLSL
//! backend's own fragment output shows the shape every backend has:
//!
//! ```text
//! g_fx = g_frag_x;                    // copy, never re-assigned
//! g_hash = ((g_fx) * (7)) + ((g_fy) * (13));
//! g_corrupt = ... g_hash ...;         // hash is a dead intermediate
//! ```
//!
//! ## Need
//! The renderers are literal statement→code translators with zero value
//! analysis; copy lines, constant re-assignments and never-read
//! intermediates survive into the emitted code. The shIR already
//! computes the metadata this needs (`analyze_var_const` / `var_lifetimes`
//! in shir.rs — a `Const` var = exactly one static assignment, not in a
//! loop/function body, no runtime-store/arith/index/eval writes) but no
//! backend consumes it. This pass is a consumer, not new analysis — one
//! A1 fold fixes all nine renderers.
//!
//! ## Scope — the sound (dominance) version
//! A variable is folded into its reads only when:
//!   - it is ASSIGNED EXACTLY ONCE in the whole program (a string
//!     read-before-write is the shell empty-string default — only a
//!     single static def makes the value unambiguous), AND
//!   - that def is a TOP-LEVEL `Assign`/`Declare` to a literal
//!     (`Int`/`Str`/`Bool`) or a copy (`Var` of an equally-foldable
//!     var) — no arith/index/capture, which the const check already
//!     rejects, AND
//!   - the def textually precedes every read in the same statement
//!     list (a read before the def observes the unset empty-string
//!     default, never the literal), with NO intervening
//!     `Capture`/`Subshell`/`Background` (those may execute before the
//!     def, out of program order).
//! Ordering within a straight-line block is preserved (def before read
//! in the same `Vec<IrStmt>`), so an early read refuses the fold.
//!
//! ## Placement
//! Registered in `transforms.rs` (SH2_TRANSFORMS gated). Composes
//! with dead-store-elim (a folded-away variable's def becomes a dead
//! store) and i32-provable (a folded literal becomes a constant leaf).
//!
//! ## param-const-fold (in this pass)
//! `param(OP, NAME, …)` is the parser's word-expansion form of `${v…}`:
//! when NAME is a foldable single-def literal (the SAME def-before-read
//! gate as every other fold here) every operator in the table in
//! `fold_param_const` is computable NOW, and the whole expansion
//! collapses to ONE literal for EVERY backend — no call, no helper, no
//! cast, no polyfill (measured: 116 of 299 corpus param calls are such
//! const reads; rust drags `__sh_case`/`__sh_substr` for them, C/JS/Java
//! a helper each). The evaluator mirrors the runtime helpers
//! byte-for-byte (case/len/slice/substitute) and uses GNU
//! dirname/basename semantics on the literal (exact where the runtime
//! `rfind` helper misses trailing slashes); everything else — a
//! glob-magic pattern (the engine is REQUIRED then), `&` in a
//! replacement (bash 5.2 patsub_replacement expands it, the runtime
//! helpers do not), an unknown op/arity — refuses. The AffixStrip NODE
//! (affix-strip-fold's output, which copy-propagation sees on the
//! rust/java targets) folds the same way when its text and pattern are
//! both literal: a literal strip is one `strip_prefix`/`strip_suffix`,
//! itself computable here.

use std::collections::HashMap;
use std::collections::HashSet;

use crate::ir::{ArithAst, IrExpr, IrStmt, StrStyle};
use crate::shir_nodes::AffixStrip;
use crate::transforms::affix_strip_fold::{is_literal_pattern, is_plain_ident};
use crate::transforms::const_capture_fold;

/// A foldable single-def literal value (`Int`/`Str`/`Bool`).
#[derive(Clone)]
enum Def {
    Literal(IrExpr),
}

/// Apply the transform. Returns whether anything changed.
pub fn transform(stmts: &mut Vec<IrStmt>) -> bool {
    transform_with_types(stmts, &HashSet::new())
}

/// Copy propagation with the A2 INT verdicts (`prog.var_types`) attached:
/// the ingress (`otranspilerl`'s `ingress_normalize`) calls THIS one, so a
/// frontend-emitted python literal (`Str("1")` whose name is `Int`-typed)
/// folds to the `Int` literal. The plain `transform` entry keeps the
/// historical shell reading (no numeric strings) so the bash pipeline's
/// output is unchanged.
pub fn transform_with_types(stmts: &mut Vec<IrStmt>, int_typed: &HashSet<String>) -> bool {
    // single-def table: var → its single def (if qualifies)
    let defs = collect_defs(stmts, int_typed);
    if defs.is_empty() {
        return false;
    }
    // resolve the fold set: every single-def literal var. A copy def
    // (x=y) isn't itself foldable, but its RHS read-of-y still folds in
    // place when y is a literal (handled by fold_expr's Var arm).
    let mut resolved: HashMap<String, IrExpr> = HashMap::new();
    for (v, d) in defs.iter() {
        let Def::Literal(e) = d;
        resolved.insert(v.clone(), e.clone());
    }
    // def statement index per var — a read folds only AFTER its def has
    // executed (a read before the def sees the unset empty-string
    // default, never the literal).
    let def_at: HashMap<String, usize> = defs
        .keys()
        .filter_map(|v| def_index(stmts, v).map(|i| (v.clone(), i)))
        .collect();
    let mut changed = false;
    for (i, st) in stmts.iter_mut().enumerate() {
        let foldable: HashSet<String> = def_at
            .iter()
            .filter(|(_, &di)| di < i)
            .map(|(v, _)| v.clone())
            .collect();
        // fold reads within each top-level statement; the def-before-read
        // ordering is enforced per statement list
        changed |= fold_stmt(st, &defs, &resolved, &foldable);
    }
    changed
}

/// Single-def scan — a var qualifies iff written exactly once anywhere
/// in the program (nested bodies, builtin writes, arith writes and index
/// writes included: any second write makes the value ambiguous) and that
/// single write is a top-level literal/copy `Assign`/`Declare`. A
/// dynamic `eval`/`source`/`.` anywhere disqualifies everything.
fn collect_defs(stmts: &[IrStmt], int_typed: &HashSet<String>) -> HashMap<String, Def> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut values: HashMap<String, (IrExpr, bool)> = HashMap::new();
    let mut dynamic = false;
    count_assigns(stmts, &mut counts, &mut values, &mut dynamic);
    if dynamic {
        return HashMap::new();
    }
    counts
        .into_iter()
        .filter(|(_, c)| *c == 1)
        .filter_map(|(v, _)| {
            let (e, top) = values.get(&v)?;
            if !*top {
                return None; // nested/conditional/builtin write — not foldable
            }
            match e {
                // A FRONTEND-NUMERIC literal. py-sh-go (and the other
                // imperative frontends) emit a python literal as the string
                // `"1"` with the A2 numeric verdict `var_types[x] = Int`.
                // The value is exact and constant, so an INT-typed name
                // folds to the `Int` literal: `x = 1 + 2; print(x)` becomes
                // `print(3)` instead of `let _ = 1i64 + 2i64; println!("{}",
                // x)` (a read of a name nothing declared). Only the INT
                // domain — a float or bigint verdict keeps the global home,
                // where the renderer's own arithmetic model decides the
                // type — and only a spelling that IS an integer (a padded
                // id, a date or a version string is left as text).
                IrExpr::Str(text, style) if int_typed.contains(v.as_str()) => match text.trim().parse::<i64>() {
                    Ok(n) => Some((v, Def::Literal(IrExpr::Int(n)))),
                    Err(_) => Some((v, Def::Literal(IrExpr::Str(text.clone(), style.clone())))),
                },
                IrExpr::Int(_) | IrExpr::Str(_, _) | IrExpr::Bool(_) => {
                    Some((v, Def::Literal(e.clone())))
                }
                // A QUOTED string assignment (`s="a b"`, `s='x$y'`, `s=""`)
                // lowers to an Interpolate whose parts are all literal text —
                // the same constant value, spelled one layer deeper. Refusing
                // it here left every quoted-literal assignment unfolded
                // (measured: 886 surviving getVar reads across the corpus
                // while the unquoted `s=abc` spelling of the same def folded
                // fine), so the fold is keyed on the DEF's own node and the
                // read is replaced by that node verbatim: the quoting style
                // (and any `$`/`@` text a SingleQuoted def protects from
                // Perl interpolation) travels with the value.
                IrExpr::Interpolate(parts)
                    if parts
                        .iter()
                        .all(|p| matches!(p, crate::ir::InterpPart::Lit(_))) =>
                {
                    Some((v, Def::Literal(e.clone())))
                }
                // A QUOTED string assignment (`s="a b"`, `s='x$y'`, `s=""`)
                // lowers to an Interpolate whose parts are all literal text —
                // the same constant value, spelled one layer deeper. Refusing
                // it here left every quoted-literal assignment unfolded
                // (measured: 886 surviving getVar reads across the corpus
                // while the unquoted `s=abc` spelling of the same def folded
                // fine), so the fold is keyed on the DEF's own node and the
                // read is replaced by that node verbatim: the quoting style
                // (and any `$`/`@` text a SingleQuoted def protects from
                // Perl interpolation) travels with the value.
                IrExpr::Interpolate(parts)
                    if parts
                        .iter()
                        .all(|p| matches!(p, crate::ir::InterpPart::Lit(_))) =>
                {
                    Some((v, Def::Literal(e.clone())))
                }
                // A CONSTANT COMMAND SUBSTITUTION — `out = {"capture": {arrow:
                // [exec(echo, [literal])]}}` is what every frontend emits for
                // `out = $(echo hello)` / python's `subprocess.run(...,
                // capture_output=True).stdout`; the frontends also spell it
                // as the `capture` CALL form, which arrives here as an
                // Interpolate/Arrow the earlier pass already folded. The
                // verdict is the EXISTING transform's (`const_capture_fold`:
                // one literal `echo` body, no flags/vars/redirects), applied
                // without rewriting the IR, so `out` reaches its readers as
                // the plain value and the renderer stops seeing a name whose
                // only writer is a capture (the global-home path).
                IrExpr::Capture { expr, native, .. } if !*native => {
                    const_capture_fold::fold_const_echo(expr)
                        .map(|t| (v, Def::Literal(IrExpr::Str(t, crate::ir::StrStyle::DoubleQuoted))))
                }
                // …and the CALL spelling the frontends actually emit:
                // `Call { func: "capture", args: [Arrow([…])] }` (py-sh-go
                // writes this for `subprocess.run(..., capture_output=True)`
                // and for `$(…)`). Same verdict, same rule.
                IrExpr::Call { func, args } if func == "capture" => {
                    args.first()
                        .and_then(const_capture_fold::fold_const_echo)
                        .map(|t| (v, Def::Literal(IrExpr::Str(t, crate::ir::StrStyle::DoubleQuoted))))
                }
                // a copy def (x=y) isn't itself a literal — its reads stay
                // unfolded (conservative; the RHS read-of-y still folds in
                // place when y is a literal); same for an Interpolate with a
                // live expansion part (its value depends on that read)
                _ => None,
            }
        })
        .collect()
}

fn count_assigns(
    stmts: &[IrStmt],
    counts: &mut HashMap<String, usize>,
    values: &mut HashMap<String, (IrExpr, bool)>,
    dynamic: &mut bool,
) {
    for st in stmts {
        count_stmt_assigns(st, counts, values, true, dynamic);
    }
}

fn site(
    counts: &mut HashMap<String, usize>,
    values: &mut HashMap<String, (IrExpr, bool)>,
    var: &str,
    expr: &IrExpr,
    top: bool,
) {
    *counts.entry(var.to_string()).or_insert(0) += 1;
    values.insert(var.to_string(), (expr.clone(), top));
}

fn count_stmt_assigns(
    st: &IrStmt,
    counts: &mut HashMap<String, usize>,
    values: &mut HashMap<String, (IrExpr, bool)>,
    top: bool,
    dynamic: &mut bool,
) {
    match st {
        IrStmt::Assign { targets, expr, .. } => {
            for t in targets {
                if t.indices.is_empty() && !t.var.contains('[') {
                    site(counts, values, &t.var, expr, top);
                } else {
                    // array-element write — the base name is written
                    let base = t.var.split('[').next().unwrap_or(&t.var).to_string();
                    site(counts, values, &base, expr, false);
                }
            }
            if let IrExpr::Arith(a, _) = expr {
                for w in arith_written_vars(a) {
                    site(counts, values, &w, expr, false);
                }
            }
        }
        IrStmt::Declare { vars, init, .. } => {
            if let Some(i) = init {
                for v in vars {
                    site(counts, values, &v.name, i, top);
                }
            } else {
                for v in vars {
                    site(
                        counts,
                        values,
                        &v.name,
                        &IrExpr::Str(String::new(), crate::ir::StrStyle::DoubleQuoted),
                        top,
                    );
                }
            }
        }
        IrStmt::DeclareArray { var, elements, .. } => {
            site(counts, values, var, &IrExpr::Array(vec![]), top);
            for el in elements {
                count_expr_assigns(el, counts, values, top, dynamic);
            }
        }
        IrStmt::Expr(e) => count_expr_assigns(e, counts, values, top, dynamic),
        IrStmt::Exec { cmd, args, env, redirects, .. } => {
            classify_builtin_writes(cmd, args, counts, values, dynamic);
            count_expr_assigns(cmd, counts, values, top, dynamic);
            for a in args {
                count_expr_assigns(a, counts, values, top, dynamic);
            }
            for (_, e) in env {
                count_expr_assigns(e, counts, values, top, dynamic);
            }
            // Exec redirects are bare exprs (Vec<IrExpr>)
            for r in redirects {
                count_expr_assigns(r, counts, values, top, dynamic);
            }
        }
        // The CONDITION is a write site too: a branch/loop condition may
        // run zero times, so it is never a foldable top-level def (`top =
        // false`), but a write there (an `(( i++ ))` / `let i++`) makes the
        // variable multi-def. Dropping it kept `count == 1` and folded the
        // stale literal across the write (`i=0; if ((i++)); then :; fi;
        // echo "$i"` printed the folded 0 in every backend).
        IrStmt::If { cond, then, elsifs, else_ } => {
            count_expr_assigns(cond, counts, values, false, dynamic);
            for s in then {
                count_stmt_assigns(s, counts, values, false, dynamic);
            }
            for (c, b) in elsifs {
                count_expr_assigns(c, counts, values, false, dynamic);
                for s in b {
                    count_stmt_assigns(s, counts, values, false, dynamic);
                }
            }
            for s in else_ {
                count_stmt_assigns(s, counts, values, false, dynamic);
            }
        }
        IrStmt::While { cond, body } => {
            count_expr_assigns(cond, counts, values, false, dynamic);
            for s in body {
                count_stmt_assigns(s, counts, values, false, dynamic);
            }
        }
        IrStmt::DoWhile { body, cond, .. } => {
            for s in body {
                count_stmt_assigns(s, counts, values, false, dynamic);
            }
            count_expr_assigns(cond, counts, values, false, dynamic);
        }
        IrStmt::For { var, iter, body, .. } => {
            // the loop header WRITES var every iteration
            site(counts, values, var, &IrExpr::Bool(false), false);
            count_expr_assigns(iter, counts, values, false, dynamic);
            for s in body {
                count_stmt_assigns(s, counts, values, false, dynamic);
            }
        }
        IrStmt::Case { clauses, .. } => {
            for c in clauses {
                for s in &c.body {
                    count_stmt_assigns(s, counts, values, false, dynamic);
                }
            }
        }
        IrStmt::Function { body, .. } => {
            for s in body {
                count_stmt_assigns(s, counts, values, false, dynamic);
            }
        }
        IrStmt::Subshell(b) | IrStmt::Background(b) | IrStmt::Block(b) => {
            for s in b {
                count_stmt_assigns(s, counts, values, false, dynamic);
            }
        }
        IrStmt::Redirect { inner, redirects, .. } => {
            for s in inner {
                count_stmt_assigns(s, counts, values, false, dynamic);
            }
            for r in redirects {
                count_expr_assigns(&r.target, counts, values, top, dynamic);
            }
        }
        IrStmt::Pipeline { stages, .. } => {
            for s in stages {
                for st in s {
                    count_stmt_assigns(st, counts, values, false, dynamic);
                }
            }
        }
        IrStmt::ForInit { init, cond, step, body, .. } => {
            // init runs once, in order; cond/step/body repeat or branch
            for s in init {
                count_stmt_assigns(s, counts, values, top, dynamic);
            }
            count_expr_assigns(cond, counts, values, false, dynamic);
            for s in step {
                count_stmt_assigns(s, counts, values, false, dynamic);
            }
            for s in body {
                count_stmt_assigns(s, counts, values, false, dynamic);
            }
        }
        IrStmt::Select { clauses, .. } => {
            for c in clauses {
                // a recv target receives a value — a conditional write
                if let Some(t) = &c.target {
                    site(counts, values, t, &IrExpr::Bool(false), false);
                }
                if let Some(ch) = &c.ch {
                    count_expr_assigns(ch, counts, values, false, dynamic);
                }
                if let Some(v) = &c.value {
                    count_expr_assigns(v, counts, values, false, dynamic);
                }
                for s in &c.body {
                    count_stmt_assigns(s, counts, values, false, dynamic);
                }
            }
        }
        IrStmt::Try { body, excepts, else_body, finally_body, .. } => {
            for s in body {
                count_stmt_assigns(s, counts, values, false, dynamic);
            }
            for e in excepts {
                // the exception binding is a conditional write
                if let Some(n) = &e.as_name {
                    site(counts, values, n, &IrExpr::Bool(false), false);
                }
                if let Some(m) = &e.match_expr {
                    count_expr_assigns(m, counts, values, false, dynamic);
                }
                for s in &e.body {
                    count_stmt_assigns(s, counts, values, false, dynamic);
                }
            }
            for s in else_body {
                count_stmt_assigns(s, counts, values, false, dynamic);
            }
            for s in finally_body {
                count_stmt_assigns(s, counts, values, false, dynamic);
            }
        }
        // leaf statements with inline value exprs — scan for nested
        // writes (setVar calls, Arrow/Lambda bodies).
        IrStmt::Output { value, .. } => {
            count_expr_assigns(value, counts, values, top, dynamic);
        }
        IrStmt::WriteFile { path, content, .. } => {
            count_expr_assigns(path, counts, values, top, dynamic);
            count_expr_assigns(content, counts, values, top, dynamic);
        }
        IrStmt::Return(e) | IrStmt::Exit(e) => {
            if let Some(x) = e {
                count_expr_assigns(x, counts, values, top, dynamic);
            }
        }
        IrStmt::Die { expr, .. } | IrStmt::Warn { expr, .. } => {
            count_expr_assigns(expr, counts, values, top, dynamic);
        }
        IrStmt::SetChildError(e) => {
            count_expr_assigns(e, counts, values, top, dynamic);
        }
        _ => {}
    }
}

/// Write builtins: declaration-with-assignment (`typeset -i n=42`,
/// `declare -a arr=(…)`, `local x=5`, `export FOO=bar`, `readonly r=…`),
/// store writes (`read`/`readarray`/`mapfile`/`unset`), `let` arith
/// strings, and the dynamic `eval`/`source`/`.` (writes everything).
fn classify_builtin_writes(
    cmd: &IrExpr,
    args: &[IrExpr],
    counts: &mut HashMap<String, usize>,
    values: &mut HashMap<String, (IrExpr, bool)>,
    dynamic: &mut bool,
) {
    let cname = match cmd {
        IrExpr::Str(s, _) | IrExpr::Ident(s) => s.as_str(),
        _ => return,
    };
    if matches!(cname, "eval" | "source" | ".") {
        *dynamic = true;
        return;
    }
    if matches!(
        cname,
        "typeset" | "declare" | "local" | "export" | "readonly" | "read" | "readarray"
            | "mapfile" | "unset"
    ) {
        for a in args {
            if let IrExpr::Str(s, _) = a {
                // A flag is a word that actually carried a leading dash.
                // Testing the dash-stripped remainder made every bare 1-2
                // letter NAME (`unset x`, `read ab`, `local n`) look like a
                // flag, so the write was dropped and copy-propagation folded
                // a stale literal across it.
                let dashed = s.starts_with('-');
                let s = s.trim_start_matches('-');
                if s.is_empty() || (dashed && s.chars().all(|c| c.is_ascii_alphabetic()) && s.len() <= 2) {
                    continue; // a flag like -i/-r/-x/-v
                }
                let name = s.split('=').next().unwrap_or(s);
                if !name.is_empty() {
                    site(
                        counts,
                        values,
                        name,
                        &IrExpr::Str(s.to_string(), crate::ir::StrStyle::DoubleQuoted),
                        false,
                    );
                }
            }
        }
        return;
    }
    if cname == "let" {
        for a in args {
            if let IrExpr::Str(s, _) = a {
                for v in str_maybe_read_vars(s) {
                    site(
                        counts,
                        values,
                        &v,
                        &IrExpr::Str(s.clone(), crate::ir::StrStyle::DoubleQuoted),
                        false,
                    );
                }
                // `let` carries a BARE arithmetic string (`i++`, `i+=2`,
                // `i = i + 1`) — no `$`, so the `$name` scan above found
                // nothing and the write went uncounted. That is the write
                // the `(( i++ )) && true` / condition shapes take, so it
                // must register here or the read folds across it.
                for v in
                    crate::shir_passes::list_profile::scopes::arith_text_writes(s)
                {
                    site(
                        counts,
                        values,
                        &v,
                        &IrExpr::Str(s.clone(), crate::ir::StrStyle::DoubleQuoted),
                        false,
                    );
                }
            }
        }
    }
}

/// Variables written by a native-arith expression (`x++`, `((x=1))`,
/// `$((x+=1))`).
fn arith_written_vars(a: &ArithAst) -> Vec<String> {
    let mut out = Vec::new();
    arith_written_vars_into(a, &mut out);
    out
}

fn arith_written_vars_into(a: &ArithAst, out: &mut Vec<String>) {
    match a {
        ArithAst::Assign { var, .. } | ArithAst::IncDec { var, .. } => out.push(var.clone()),
        ArithAst::Bin { lhs, rhs, .. } => {
            arith_written_vars_into(lhs, out);
            arith_written_vars_into(rhs, out);
        }
        ArithAst::Un { arg, .. } => arith_written_vars_into(arg, out),
        ArithAst::Cond { test, then, else_, .. } => {
            arith_written_vars_into(test, out);
            arith_written_vars_into(then, out);
            arith_written_vars_into(else_, out);
        }
        ArithAst::Index { key, .. } => arith_written_vars_into(key, out),
        ArithAst::Cast { arg, .. } => arith_written_vars_into(arg, out),
        _ => {}
    }
}

fn count_expr_assigns(
    e: &IrExpr,
    counts: &mut HashMap<String, usize>,
    values: &mut HashMap<String, (IrExpr, bool)>,
    top: bool,
    dynamic: &mut bool,
) {
    match e {
        IrExpr::Lambda { body, .. } => {
            // a lambda body may run zero or many times — never top-level
            for s in body {
                count_stmt_assigns(s, counts, values, false, dynamic);
            }
        }
        IrExpr::ArrayComp { var, iter, elem, cond, .. } => {
            // the comprehension var is written every iteration
            site(counts, values, var, &IrExpr::Bool(false), false);
            count_expr_assigns(iter, counts, values, false, dynamic);
            count_expr_assigns(elem, counts, values, false, dynamic);
            if let Some(c) = cond {
                count_expr_assigns(c, counts, values, false, dynamic);
            }
        }
        IrExpr::Splice(e) => count_expr_assigns(e, counts, values, top, dynamic),
        IrExpr::Arith(a, _) => {
            // native-arith writes (`x++`, `((x=1))`) nested in an
            // expression are real writes
            for w in arith_written_vars(a) {
                site(counts, values, &w, e, false);
            }
        }
        IrExpr::Arrow(body) => {
            for s in body {
                count_stmt_assigns(s, counts, values, top, dynamic);
            }
        }
        IrExpr::Call { func, args, .. } => {
            if matches!(func.as_str(), "setVar" | "setArray" | "setArrayAppend" | "assign") {
                if let Some(IrExpr::Str(n, _)) = args.first() {
                    site(counts, values, n, &IrExpr::Bool(false), false);
                }
            }
            // `${v=word}` / `${v:=word}` ASSIGN v when it is unset (or
            // empty), so it is a hidden second write. Uncounted, a name
            // with one ordinary literal def still looked like a constant:
            // `e=; echo "${e:=ET}"; echo "$e"` folded the trailing read to
            // the old empty literal and printed '' where bash prints ET.
            if func == "param"
                && matches!(
                    args.first().and_then(crate::ir::call_arg_str).as_deref(),
                    Some("=") | Some(":=")
                )
            {
                if let Some(n) = args.get(1).and_then(crate::ir::call_arg_str) {
                    site(counts, values, &n, &IrExpr::Bool(false), false);
                }
            }
            if matches!(func.as_str(), "exec" | "builtin") {
                // shape: [cmd, Array(arg_list)]
                if let Some(IrExpr::Array(arg_list)) = args.get(1) {
                    classify_builtin_writes(&args[0], arg_list, counts, values, dynamic);
                }
            }
            for a in args {
                count_expr_assigns(a, counts, values, top, dynamic);
            }
        }
        IrExpr::MethodCall { obj, args, .. } => {
            count_expr_assigns(obj, counts, values, top, dynamic);
            for a in args {
                count_expr_assigns(a, counts, values, top, dynamic);
            }
        }
        IrExpr::Array(elems) => {
            for el in elems {
                count_expr_assigns(el, counts, values, top, dynamic);
            }
        }
        IrExpr::Object(fields) => {
            for (_, v) in fields {
                count_expr_assigns(v, counts, values, top, dynamic);
            }
        }
        IrExpr::BinOp { lhs, rhs, .. } => {
            count_expr_assigns(lhs, counts, values, top, dynamic);
            count_expr_assigns(rhs, counts, values, top, dynamic);
        }
        IrExpr::Ternary { cond, then, else_, .. } => {
            count_expr_assigns(cond, counts, values, top, dynamic);
            count_expr_assigns(then, counts, values, top, dynamic);
            count_expr_assigns(else_, counts, values, top, dynamic);
        }
        IrExpr::DefinedOr { expr, default, .. } => {
            count_expr_assigns(expr, counts, values, top, dynamic);
            count_expr_assigns(default, counts, values, top, dynamic);
        }
        IrExpr::Index { key, .. } | IrExpr::Capture { expr: key, .. } => {
            count_expr_assigns(key, counts, values, top, dynamic);
        }
        // the frontends' CALL spelling of a command substitution —
        // `capture(Arrow([…]))` (py-sh-go: subprocess.run(capture_output=True),
        // `$(…)`). Left uncounted, `out = capture(…)` looked like a ZERO-write
        // name, which `collect_defs`' single-def test (`count == 1`) then
        // refused; the body is walked exactly like an `Arrow`'s.
        IrExpr::Call { func, args, .. } if func == "capture" => {
            for a in args {
                count_expr_assigns(a, counts, values, false, dynamic);
            }
        }
        IrExpr::Interpolate(parts) => {
            for p in parts {
                if let crate::ir::InterpPart::Expr(x) = p {
                    count_expr_assigns(x, counts, values, top, dynamic);
                }
            }
        }
        _ => {}
    }
}

/// Does the string reference `var` as a standalone token (bash arith/test
/// strings reference vars by bare name, `$i` or `i`)?
fn str_maybe_read_vars(s: &str) -> Vec<String> {
    // conservative: every `$name` / bare alphanumeric token is a
    // potential var read (the runtime evaluates the string)
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(pos) = rest.find('$') {
        let after = &rest[pos + 1..];
        let name: String = after
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        if !name.is_empty() {
            out.push(name);
        }
        rest = &rest[pos + 1..];
    }
    out
}

/// Index of the top-level statement that defines `var` (its single def).
fn def_index(stmts: &[IrStmt], var: &str) -> Option<usize> {
    stmts.iter().position(|st| match st {
        IrStmt::Assign { targets, .. } => {
            targets.iter().any(|t| t.var == var && t.indices.is_empty())
        }
        IrStmt::Declare { vars, .. } => vars.iter().any(|v| v.name == var),
        _ => false,
    })
}

fn fold_stmt(
    st: &mut IrStmt,
    defs: &HashMap<String, Def>,
    resolved: &HashMap<String, IrExpr>,
    foldable: &HashSet<String>,
) -> bool {
    match st {
        IrStmt::Assign { expr, .. } => fold_expr(expr, defs, resolved, foldable),
        IrStmt::Output { value, .. } => fold_expr(value, defs, resolved, foldable),
        IrStmt::WriteFile { path, content, .. } => {
            fold_expr(path, defs, resolved, foldable)
                | fold_expr(content, defs, resolved, foldable)
        }
        IrStmt::Declare { init, .. } => {
            init.as_mut().map(|i| fold_expr(i, defs, resolved, foldable)).unwrap_or(false)
        }
        IrStmt::DeclareArray { elements, .. } => {
            elements.iter_mut().any(|e| fold_expr(e, defs, resolved, foldable))
        }
        IrStmt::Expr(e) => fold_expr(e, defs, resolved, foldable),
        IrStmt::If { cond, then, elsifs, else_, .. } => {
            let mut c = fold_expr(cond, defs, resolved, foldable);
            for s in then.iter_mut() {
                c |= fold_stmt(s, defs, resolved, foldable);
            }
            for (ec, eb) in elsifs.iter_mut() {
                c |= fold_expr(ec, defs, resolved, foldable);
                for s in eb.iter_mut() {
                    c |= fold_stmt(s, defs, resolved, foldable);
                }
            }
            for s in else_.iter_mut() {
                c |= fold_stmt(s, defs, resolved, foldable);
            }
            c
        }
        IrStmt::While { cond, body } => {
            let mut c = fold_expr(cond, defs, resolved, foldable);
            for s in body.iter_mut() {
                c |= fold_stmt(s, defs, resolved, foldable);
            }
            c
        }
        IrStmt::DoWhile { body, cond, .. } => {
            let mut c = false;
            for s in body.iter_mut() {
                c |= fold_stmt(s, defs, resolved, foldable);
            }
            c |= fold_expr(cond, defs, resolved, foldable);
            c
        }
        IrStmt::For { iter, body, .. } => {
            let mut c = fold_expr(iter, defs, resolved, foldable);
            for s in body.iter_mut() {
                c |= fold_stmt(s, defs, resolved, foldable);
            }
            c
        }
        IrStmt::Exec { cmd, args, redirects, env, .. } => {
            let mut c = fold_expr(cmd, defs, resolved, foldable);
            for a in args.iter_mut() {
                c |= fold_expr(a, defs, resolved, foldable);
            }
            for r in redirects.iter_mut() {
                c |= fold_expr(r, defs, resolved, foldable);
            }
            for (_, e) in env.iter_mut() {
                c |= fold_expr(e, defs, resolved, foldable);
            }
            c
        }
        IrStmt::Pipeline { stages, .. } => {
            stages.iter_mut().any(|s| s.iter_mut().any(|st| fold_stmt(st, defs, resolved, foldable)))
        }
        IrStmt::Return(e) | IrStmt::Exit(e) => {
            e.as_mut().map(|e| fold_expr(e, defs, resolved, foldable)).unwrap_or(false)
        }
        IrStmt::Die { expr, .. } | IrStmt::Warn { expr, .. } | IrStmt::SetChildError(expr) => {
            fold_expr(expr, defs, resolved, foldable)
        }
        IrStmt::Case { discriminant, clauses, .. } => {
            let mut c = fold_expr(discriminant, defs, resolved, foldable);
            for cl in clauses.iter_mut() {
                for s in cl.body.iter_mut() {
                    c |= fold_stmt(s, defs, resolved, foldable);
                }
            }
            c
        }
        IrStmt::Redirect { inner, redirects, .. } => {
            let mut c = inner.iter_mut().any(|s| fold_stmt(s, defs, resolved, foldable));
            for r in redirects.iter_mut() {
                c |= fold_expr(&mut r.target, defs, resolved, foldable);
            }
            c
        }
        IrStmt::Function { body, .. } => {
            body.iter_mut().any(|s| fold_stmt(s, defs, resolved, foldable))
        }
        // Subshell/Background may execute out of program order (a
        // background job can run before the def) — never fold inside.
        IrStmt::Subshell(_) | IrStmt::Background(_) => false,
        IrStmt::Block(b) => b.iter_mut().any(|s| fold_stmt(s, defs, resolved, foldable)),
        _ => false,
    }
}

/// The length of the name a bare `$name` at the start of `after` reads, or
/// None when `after` starts with a different name, or with `name` followed
/// by another name character (one that can continue a shell name). The
/// boundary is the whole point: `TREASURE=7`
/// and `TREASURE_TOTAL=10` are both foldable, and a textual
/// `replace("$TREASURE", "7")` rewrote the guard
/// `[ "$pt_t" -lt "$TREASURE_TOTAL" ]` into `"$pt_t" -lt "7_TOTAL"`, which
/// the C emitter read as `atoll("7_TOTAL")` — 7 — so the level placed 7 of
/// its 10 treasures. That rode on `HashSet` iteration order, i.e. on the
/// process.
fn bare_ref_len(after: &str, name: &str) -> Option<usize> {
    let rest = after.strip_prefix(name)?;
    let longer = rest
        .chars()
        .next()
        .map_or(false, |c| c.is_ascii_alphanumeric() || c == '_');
    if longer {
        None
    } else {
        Some(name.len())
    }
}

/// The offset of the `$` in the first bare `$name` in `text`. This is the
/// fold's trigger, and it stays a BARE read: `${name}` alone does not fire it
/// (an interpolated heredoc body's `"${V} m ${W} t"` is the backend's brace
/// rewrite to make — fish turns it into `$V` — and a `"${V}"` body still
/// folds once a bare read fires the arm, exactly as before).
fn find_bare_ref(text: &str, name: &str) -> Option<usize> {
    text.match_indices('$')
        .map(|(at, _)| at)
        .find(|&at| bare_ref_len(&text[at + 1..], name).is_some())
}

/// Replace the `$name` / `${name}` reads in `text` with `esc`, in one pass.
/// `esc` is never rescanned, so a value that reads a variable of its own
/// cannot expand twice, and nothing is allocated per name.
fn subst_var_refs(text: &str, name: &str, esc: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        if let Some(r) = after
            .strip_prefix('{')
            .and_then(|t| t.strip_prefix(name))
            .and_then(|t| t.strip_prefix('}'))
        {
            out.push_str(esc);
            rest = r;
        } else if let Some(n) = bare_ref_len(after, name) {
            out.push_str(esc);
            rest = &after[n..];
        } else {
            out.push('$');
            rest = after;
        }
    }
        out.push_str(rest);
    out
}

fn fold_expr(
    e: &mut IrExpr,
    defs: &HashMap<String, Def>,
    resolved: &HashMap<String, IrExpr>,
    foldable: &HashSet<String>,
) -> bool {
    let mut c = false;
    match e {
        IrExpr::Var(_, _) => {
            // peek the name without holding a borrow across the write
            let name = if let IrExpr::Var(v, _) = e { v.clone() } else { unreachable!() };
            if foldable.contains(&name) {
                if let Some(rep) = resolved.get(&name) {
                    *e = rep.clone();
                    c = true;
                }
            }
            let _ = defs;
        }
        IrExpr::Ident(_) => {}
        IrExpr::Index { var, key } => {
            c |= fold_expr(key, defs, resolved, foldable);
            let _ = var;
        }
        IrExpr::BinOp { lhs, rhs, .. } => {
            c |= fold_expr(lhs, defs, resolved, foldable);
            c |= fold_expr(rhs, defs, resolved, foldable);
        }
        // The frontends' shell TEST spelling: `test("-z \"$x\"")` — the
        // operand is a `$`-reference inside the literal, so the generic
        // string rule below (which only folds TEXTUAL literals) never saw
        // it and a `test "-z \"$x\""` kept reading a name nothing
        // declared. The quoted word is a shell double-quoted word: fold the
        // whole variable reference to the literal, quoting the VALUE the
        // way the word would (a `"` or `\` in the value is escaped, a
        // glob-active value stays inside the quotes).
        // `SingleQuoted` / `Raw` text never expands (a quoted heredoc body,
        // a `'…'` literal): folding a known value into it would print the
        // value where bash prints the text (058_advanced_bash_idioms).
        IrExpr::Str(t, style)
            if !matches!(
                style,
                crate::ir::StrStyle::SingleQuoted | crate::ir::StrStyle::Raw
            ) && foldable.iter().any(|n| find_bare_ref(t, n).is_some())
        => {
            let mut text = t.clone();
            for n in foldable.iter() {
                if let Some(rep) = resolved.get(n) {
                    let lit = match rep {
                        IrExpr::Str(v, _) => v.clone(),
                        IrExpr::Int(i) => i.to_string(),
                        IrExpr::Bool(b) => b.to_string(),
                        _ => continue,
                    };
                    let esc = lit.replace('\\', "\\\\").replace('"', "\\\"");
                    text = subst_var_refs(&text, n, &esc);
                }
            }
            if text != *t {
                *t = text;
                let _ = style;
                c = true;
            }
        }
        IrExpr::Arith(a, _) => {
            c |= fold_arith(a, defs, resolved, foldable);
            if c {
                // Pass 0.5's const fold runs PRE-transforms (optimize_stmts
                // → transforms::apply — see ast_to_ir_pre_transforms), so
                // once fold_arith has substituted a constant Var the
                // now-literal tree needs its own fold right here. The
                // cascade `x=5; y=$((x+1))` → `y=6` completes in THIS
                // pass, for every backend.
                let folded = crate::ir::fold_arith_ast(a);
                if folded != **a {
                    *a = Box::new(folded);
                }
            }
        }
        IrExpr::Call { func, args } => {
            // `${v…}` word-expansion on a foldable const: the operator and
            // every operand are literal, so the whole expansion folds to
            // one Str here — for every backend, no helper.
            if func == "param" {
                if let Some(rep) = fold_param_const(args, resolved, foldable) {
                    *e = rep;
                    return true;
                }
            }
            if matches!(func.as_str(), "getVar" | "arrayIndex") {
                if let Some(IrExpr::Str(n, _)) = args.first() {
                    if foldable.contains(n) {
                        if let Some(rep) = resolved.get(n) {
                            // replace getVar("x") with the literal — the name
                            // string goes away entirely
                            *e = rep.clone();
                            c = true;
                            return c;
                        }
                    }
                }
            }
            for a in args.iter_mut() {
                c |= fold_expr(a, defs, resolved, foldable);
            }
        }
        IrExpr::MethodCall { obj, args, .. } => {
            c |= fold_expr(obj, defs, resolved, foldable);
            for a in args.iter_mut() {
                c |= fold_expr(a, defs, resolved, foldable);
            }
        }
        IrExpr::Ternary { cond, then, else_, .. } => {
            c |= fold_expr(cond, defs, resolved, foldable);
            c |= fold_expr(then, defs, resolved, foldable);
            c |= fold_expr(else_, defs, resolved, foldable);
        }
        IrExpr::DefinedOr { expr, default, .. } => {
            c |= fold_expr(expr, defs, resolved, foldable);
            c |= fold_expr(default, defs, resolved, foldable);
        }
        IrExpr::Interpolate(parts) => {
            for p in parts.iter_mut() {
                if let crate::ir::InterpPart::Expr(x) = p {
                    c |= fold_expr(x, defs, resolved, foldable);
                }
            }
        }
        IrExpr::Capture { expr, .. } => {
            // a capture may run before the def — refuse to fold inside
            c |= false;
            let _ = expr;
        }
        IrExpr::Arrow(body) => {
            for s in body.iter_mut() {
                c |= fold_stmt(s, defs, resolved, foldable);
            }
        }
        IrExpr::Array(elems) => {
            for e in elems.iter_mut() {
                c |= fold_expr(e, defs, resolved, foldable);
            }
        }
        IrExpr::Object(fields) => {
            for (_, e) in fields.iter_mut() {
                c |= fold_expr(e, defs, resolved, foldable);
            }
        }
        IrExpr::Ext(n) => {
            // AffixStrip(text, pattern, prefix) — affix-strip-fold's node
            // (rust/java targets see it here, its .text still the
            // param("", NAME) read). Fold the sub-expressions first; when
            // text AND pattern are literal with a magic-free pattern, the
            // single affix strip is computable: one Str replaces the node.
            if n.tag() != "AffixStrip" {
                return false;
            }
            let Some(aff) = n.as_any().downcast_ref::<AffixStrip>() else {
                return false;
            };
            let mut text = aff.text.clone();
            let mut pattern = aff.pattern.clone();
            let prefix = aff.prefix;
            c |= fold_expr(&mut text, defs, resolved, foldable);
            c |= fold_expr(&mut pattern, defs, resolved, foldable);
            if let (Some(t), Some(p)) = (literal_text(&text), literal_text(&pattern)) {
                if is_literal_pattern(&p) {
                    *e = IrExpr::Str(strip_affix(&t, &p, prefix), StrStyle::DoubleQuoted);
                    return true;
                }
            }
            // `c` is false at arm entry (one arm runs per node); true means
            // a sub-expression folded — rebuild the node with the folded
            // text/pattern so the change is reported and kept.
            if c {
                *e = IrExpr::Ext(Box::new(AffixStrip { text, pattern, prefix }));
            }
        }
        _ => {}
    }
    c
}

fn fold_arith(
    a: &mut ArithAst,
    defs: &HashMap<String, Def>,
    resolved: &HashMap<String, IrExpr>,
    foldable: &HashSet<String>,
) -> bool {
    match a {
        ArithAst::Var(v) => {
            if foldable.contains(v) {
                if let Some(rep) = resolved.get(v) {
                    // An `Int` def is the direct constant. A STRING def
                    // (`x=5` — the parser's usual spelling of a numeric
                    // assignment) folds too when its value is an
                    // unambiguous decimal arith literal: bash reads the
                    // VALUE as arithmetic, so the fold is exact and the
                    // runtime `.trim().parse::<i64>().unwrap_or(0)` chain
                    // disappears for every backend.
                    if let IrExpr::Int(n) = rep {
                        *a = ArithAst::Num(*n);
                        return true;
                    }
                    if let Some(n) = arith_lit_int(rep) {
                        *a = ArithAst::Num(n);
                        return true;
                    }
                }
            }
            let _ = (defs, foldable);
            false
        }
        ArithAst::Bin { lhs, rhs, .. } => {
            fold_arith(lhs, defs, resolved, foldable) | fold_arith(rhs, defs, resolved, foldable)
        }
        ArithAst::Un { arg, .. } => fold_arith(arg, defs, resolved, foldable),
        ArithAst::Cond { test, then, else_, .. } => {
            fold_arith(test, defs, resolved, foldable)
                | fold_arith(then, defs, resolved, foldable)
                | fold_arith(else_, defs, resolved, foldable)
        }
        _ => false,
    }
}

/// The exact runtime text of a literal node — what bash reads from the
/// variable at the def site. `Str`/`Int` fold directly; an all-literal
/// `Interpolate` (a quoted def, `s="a b"`) is its concatenated text. A
/// `Bool` or anything with a live part refuses (no guessing).
fn literal_text(e: &IrExpr) -> Option<String> {
    match e {
        IrExpr::Str(s, _) => Some(s.clone()),
        IrExpr::Int(n) => Some(n.to_string()),
        IrExpr::Interpolate(parts) => {
            let mut out = String::new();
            for p in parts {
                match p {
                    crate::ir::InterpPart::Lit(s) => out.push_str(s),
                    _ => return None,
                }
            }
            Some(out)
        }
        _ => None,
    }
}

/// First-char case transform, mirroring __sh_case's `^`/`,` arms exactly
/// (first char upper/lowercased, the rest untouched).
fn first_char_case(s: &str, upper: bool) -> String {
    let mut cs = s.chars();
    match cs.next() {
        None => String::new(),
        Some(c) => {
            let head: String =
                if upper { c.to_uppercase().collect() } else { c.to_lowercase().collect() };
            format!("{}{}", head, cs.as_str())
        }
    }
}

/// Strip at most ONE leading (prefix) / trailing (suffix) occurrence —
/// AffixStrip's and bash-literal-pattern `${v#p}`/`${v%p}` semantics
/// (a magic-free pattern matches exactly once, so shortest ≡ longest).
fn strip_affix(text: &str, pat: &str, prefix: bool) -> String {
    if prefix {
        text.strip_prefix(pat).unwrap_or(text).to_string()
    } else {
        text.strip_suffix(pat).unwrap_or(text).to_string()
    }
}

/// A literal non-negative index operand (`${v:1:2}` — the parser spells
/// offsets as digit strings; Int accepted too).
fn lit_index(e: &IrExpr) -> Option<usize> {
    match e {
        IrExpr::Str(s, _) => s.parse().ok(),
        IrExpr::Int(n) if *n >= 0 => Some(*n as usize),
        _ => None,
    }
}

/// A var def usable as an arithmetic constant: the value itself, read the
/// way bash reads it. Only an unambiguous DECIMAL literal folds — a
/// leading zero means OCTAL in bash arithmetic (`010` = 8), hex/binary
/// have their own spellings, and a non-numeric value is the runtime
/// zero-or-name-recursion evaluation the backends already implement
/// exactly. Refuse-on-doubt, i64 range included (parse fails → None).
///
/// The value must also be a SAFE JS INTEGER (|n| ≤ 2^53−1): the estree
/// backend's BigInt escalation (analyze_big_i53) keys on VAR RANGES, so
/// folding a bigger constant away would leave the literal on the plain
/// Number path, where JS rounds it at parse time. Keeping big values as
/// runtime var reads leaves that machinery (and bash's int64 result)
/// exactly as it is; every counted corpus def fits comfortably in range.
fn arith_lit_int(e: &IrExpr) -> Option<i64> {
    let text = literal_text(e)?;
    let digits = text.trim_start_matches(['-', '+']);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if digits.len() > 1 && digits.starts_with('0') {
        return None; // bash: leading zero = octal
    }
    let n = text.parse::<i64>().ok()?;
    const JS_SAFE_MAX: i64 = (1 << 53) - 1; // 9_007_199_254_740_991
    if !(-JS_SAFE_MAX..=JS_SAFE_MAX).contains(&n) {
        return None;
    }
    Some(n)
}

/// param(OP, NAME, …) on a foldable single-def literal NAME: OP and every
/// operand are computable here, so the expansion folds to one literal
/// for EVERY backend (a plain Str — no call, no helper, no cast). The
/// gate is the pass's own: NAME plain-identifier, in `foldable` (single
/// top-level literal def, def-before-read, no dynamic eval/source).
///
/// The evaluator mirrors the runtime helpers byte-for-byte where one
/// exists (case→__sh_case, len→__sh_len, slice→__sh_substr's char
/// skip/take, substitute→literal replace) and GNU dirname/basename
/// semantics on the literal (exact where the runtime rfind helper
/// diverges on trailing slashes). Refuse-on-doubt: a glob-magic pattern
/// (the engine is REQUIRED then), an empty pattern, `&` in a
/// replacement (bash 5.2 patsub_replacement expands it to the match;
/// the runtime helpers replace literally — the fold must not pick a
/// side), a non-literal pattern/offset, an unset-error shape (`${v:?}`
/// on an empty literal), and any op/arity not in the table — the call
/// survives and renders exactly as before.
fn fold_param_const(
    args: &[IrExpr],
    resolved: &HashMap<String, IrExpr>,
    foldable: &HashSet<String>,
) -> Option<IrExpr> {
    let (op, name) = match (args.first()?, args.get(1)?) {
        (IrExpr::Str(op, _), IrExpr::Str(name, _)) => (op.as_str(), name.as_str()),
        _ => return None,
    };
    if !is_plain_ident(name) || !foldable.contains(name) {
        return None;
    }
    let text = literal_text(resolved.get(name)?)?;
    let lit = |s: String| Some(IrExpr::Str(s, StrStyle::DoubleQuoted));
    match (op, args.len()) {
        // `${v}` — the plain read itself (the parser's word-expansion
        // spelling of a bare `$v`/`${v}`).
        ("", 2) => lit(text),
        // `${#v}` — character count, matching __sh_len.
        ("len", 2) => lit(text.chars().count().to_string()),
        // case ops — byte-identical to __sh_case's whole-string and
        // first-char arms (per-char to_uppercase/to_lowercase).
        ("^^", 2) => lit(text.to_uppercase()),
        (",,", 2) => lit(text.to_lowercase()),
        ("^", 2) => lit(first_char_case(&text, true)),
        (",", 2) => lit(first_char_case(&text, false)),
        // literal-pattern affix strips — a magic-free pattern matches
        // exactly once, so # ≡ ## and % ≡ %% (affix_strip_fold's proof).
        ("#" | "##", 3) => {
            let p = literal_text(&args[2])?;
            if !is_literal_pattern(&p) {
                return None;
            }
            lit(text.strip_prefix(&p)?.to_string())
        }
        ("%" | "%%", 3) => {
            let p = literal_text(&args[2])?;
            if !is_literal_pattern(&p) {
                return None;
            }
            lit(text.strip_suffix(&p)?.to_string())
        }
        // pattern substitution on a magic-free literal pattern: `/`
        // replaces the FIRST occurrence, `//` every occurrence.
        ("/" | "//", 4) => {
            let p = literal_text(&args[2])?;
            let r = literal_text(&args[3])?;
            if !is_literal_pattern(&p) || r.contains('&') {
                return None;
            }
            // AN ANCHORED PATTERN IS NOT A PLAIN REPLACE: a leading `#`
            // anchors the match at the start and a leading `%` at the end
            // (both anchors are leading — verified against bash:
            // `${s/%c/X}`, s=a-b-c, gives a-b-X; `${s/x%c/X}` is
            // unchanged). `#`/`%` are then not pattern text, so
            // `text.find("#pat")` misses and this fold would emit the
            // value UNCHANGED — a silent wrong answer for every backend.
            // Refuse; the anchor belongs to the renderer.
            if p.starts_with('#') || p.starts_with('%') {
                return None;
            }
            if op == "/" {
                if let Some(i) = text.find(&p) {
                    let mut out = text.clone();
                    out.replace_range(i..i + p.len(), &r);
                    return lit(out);
                }
                lit(text)
            } else {
                lit(text.replace(&p, &r))
            }
        }
        // `${v:off:len}` on literal non-negative offsets — char-based,
        // matching __sh_substr's chars().skip().take().
        ("slice", 4) => {
            let off = lit_index(&args[2])?;
            let len = lit_index(&args[3])?;
            lit(text.chars().skip(off).take(len).collect())
        }
        // `${v:-word}` / `${v:?word}` — the def SET the var, so a
        // non-empty literal never consults word (and never errors).
        (":-" | ":?", 3) if !text.is_empty() => lit(text),
        // `${v:-word}` with an EMPTY literal v: the default word is used
        // — fold it when the word is itself literal (a live word keeps
        // the call so its expansion still runs).
        (":-", 3) => literal_text(&args[2]).and_then(lit),
        // `${v##*/}` / `${v%/*}` on a literal. These are AFFIX trims, NOT
        // the GNU utilities (`shir_nodes/path_name.node`
        // `TextOps#shell_strip_is_not_gnu_basename`): a slash-free value
        // passes through UNCHANGED, the trailing slash of `/a/b/` survives
        // into the dirname, and the basename of `/a/b/` is the EMPTY
        // string. Folding through gnu_dirname turned `${v%%/*}` on
        // "hello" into "." — and the `v = hello` assignment then vanished
        // as dead, so the Perl render printed a bare "." (silent wrong
        // answer; bash prints "hello").
        ("basename", 2) => lit(match text.rfind('/') {
            Some(i) => text[i + 1..].to_string(),
            None => text.clone(),
        }),
        ("dirname", 2) => lit(match text.rfind('/') {
            Some(i) => text[..i].to_string(),
            None => text.clone(),
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{AssignTarget, StrStyle};

    fn assign(var: &str, expr: IrExpr) -> IrStmt {
        IrStmt::Assign {
            targets: vec![AssignTarget {
                var: var.to_string(),
                sigil: None,
                indices: vec![],
            }],
            expr,
            asm: None,
        }
    }

    fn getvar(var: &str) -> IrExpr {
        IrExpr::Call {
            func: "getVar".to_string(),
            args: vec![IrExpr::Str(var.to_string(), StrStyle::DoubleQuoted)],
        }
    }

    fn str_lit(s: &str) -> IrExpr {
        IrExpr::Str(s.to_string(), StrStyle::DoubleQuoted)
    }

    fn int_lit(n: i64) -> IrExpr {
        IrExpr::Int(n)
    }

    fn expr_stmt(e: IrExpr) -> IrStmt {
        IrStmt::Expr(e)
    }

    /// `x=5; echo $x` → the read folds to the literal.
    #[test]
    fn folds_read_after_def() {
        let mut stmts = vec![
            assign("x", int_lit(5)),
            expr_stmt(getvar("x")),
        ];
        assert!(transform(&mut stmts));
        assert_eq!(stmts[1], expr_stmt(int_lit(5)));
    }

    /// `x=5; unset x; echo $x` — the builtin write disqualifies the fold.
    /// Pinned with a 1-letter name: `classify_builtin_writes` read a bare
    /// `x` as the flag `-x` and dropped the write, so the stale literal was
    /// substituted across the `unset`.
    #[test]
    fn unset_invalidates_single_def() {
        let unset_x = IrStmt::Expr(IrExpr::Call {
            func: "builtin".to_string(),
            args: vec![str_lit("unset"), IrExpr::Array(vec![str_lit("x")])],
        });
        let mut stmts = vec![assign("x", int_lit(5)), unset_x, expr_stmt(getvar("x"))];
        assert!(!transform(&mut stmts));
        assert_eq!(stmts[2], expr_stmt(getvar("x")));
    }

    /// `ab=5; read ab; echo $ab` — same hole, 2-letter name.
    #[test]
    fn read_invalidates_single_def() {
        let read_ab = IrStmt::Expr(IrExpr::Call {
            func: "builtin".to_string(),
            args: vec![str_lit("read"), IrExpr::Array(vec![str_lit("ab")])],
        });
        let mut stmts = vec![
            assign("ab", int_lit(1)),
            read_ab,
            expr_stmt(getvar("ab")),
        ];
        assert!(!transform(&mut stmts));
        assert_eq!(stmts[2], expr_stmt(getvar("ab")));
    }

    /// Flags are still skipped: `unset -v x` counts `x`, not `v`.
    #[test]
    fn dashed_flag_is_still_skipped() {
        let unset_v_x = IrStmt::Expr(IrExpr::Call {
            func: "builtin".to_string(),
            args: vec![
                str_lit("unset"),
                IrExpr::Array(vec![str_lit("-v"), str_lit("x")]),
            ],
        });
        let mut stmts = vec![
            assign("x", int_lit(5)),
            unset_v_x,
            expr_stmt(getvar("x")),
        ];
        assert!(!transform(&mut stmts));
        assert_eq!(stmts[2], expr_stmt(getvar("x")));
    }

    /// control: without the builtin the same program still folds.
    #[test]
    fn folds_without_unset() {
        let mut stmts = vec![assign("x", int_lit(5)), expr_stmt(getvar("x"))];
        assert!(transform(&mut stmts));
        assert_eq!(stmts[1], expr_stmt(int_lit(5)));
    }

    /// `TREASURE=7` next to `TREASURE_TOTAL=10`: a guard reading the LONGER
    /// name folds to 10 and never to `7_TOTAL`. The bare `$TREASURE`
    /// replace took the prefix whenever the `HashSet` came out with the
    /// shorter name first, so the same source placed 10 treasures in one
    /// build and 7 in the next.
    #[test]
    fn prefix_name_does_not_eat_longer_read() {
        let mut stmts = vec![
            assign("TREASURE", int_lit(7)),
            assign("TREASURE_TOTAL", int_lit(10)),
            expr_stmt(IrExpr::Call {
                func: "test".to_string(),
                args: vec![str_lit("\"$pt_t\" -lt \"$TREASURE_TOTAL\"")],
            }),
        ];
        assert!(transform(&mut stmts));
        assert_eq!(
            stmts[2],
            expr_stmt(IrExpr::Call {
                func: "test".to_string(),
                args: vec![str_lit("\"$pt_t\" -lt \"10\"")],
            })
        );
    }

    /// `${V}` alone is NOT what makes the arm fire — an interpolated heredoc
    /// body keeps its braces for the backend (the fish brace rewrite).
    #[test]
    fn braced_read_alone_does_not_trigger_the_fold() {
        let mut stmts = vec![
            assign("V", str_lit("a")),
            expr_stmt(str_lit("${V} m t")),
        ];
        assert!(!transform(&mut stmts));
        assert_eq!(stmts[1], expr_stmt(str_lit("${V} m t")));
    }

    /// `echo $x; x=5` — the read BEFORE the def must NOT fold (it sees
    /// the unset empty-string default).
    #[test]
    fn refuses_read_before_def() {
        let mut stmts = vec![
            expr_stmt(getvar("x")),
            assign("x", int_lit(5)),
        ];
        assert!(!transform(&mut stmts));
        assert_eq!(stmts[0], expr_stmt(getvar("x")));
    }

    /// `x=5; for i in …; do a=$x; done` — the loop-body read folds (x is
    /// never reassigned anywhere, nested bodies included).
    #[test]
    fn folds_loop_body_read() {
        let mut stmts = vec![
            assign("x", int_lit(5)),
            IrStmt::For {
                var: "i".to_string(),
                iter: IrExpr::Array(vec![]),
                body: vec![assign("a", getvar("x"))],
            },
        ];
        assert!(transform(&mut stmts));
        if let IrStmt::For { body, .. } = &stmts[1] {
            assert_eq!(body[0], assign("a", int_lit(5)));
        } else {
            panic!("expected For");
        }
    }

    /// `x=5; for i in …; do x=$i; done` — the loop-body WRITE makes x
    /// multi-def; the read must NOT fold.
    #[test]
    fn refuses_loop_body_write() {
        let mut stmts = vec![
            assign("x", int_lit(5)),
            IrStmt::For {
                var: "i".to_string(),
                iter: IrExpr::Array(vec![]),
                body: vec![assign("x", getvar("i"))],
            },
        ];
        assert!(!transform(&mut stmts));
        if let IrStmt::For { body, .. } = &stmts[1] {
            assert_eq!(body[0], assign("x", getvar("i")));
        } else {
            panic!("expected For");
        }
    }

    /// `x=5; for x in a b; do echo $x; done` — the loop-HEADER write
    /// makes x multi-def; the body read must NOT fold (it observes a,
    /// b — never the pre-loop literal).
    #[test]
    fn refuses_loop_header_write() {
        let mut stmts = vec![
            assign("x", int_lit(5)),
            IrStmt::For {
                var: "x".to_string(),
                iter: IrExpr::Array(vec![]),
                body: vec![expr_stmt(getvar("x"))],
            },
        ];
        assert!(!transform(&mut stmts));
        if let IrStmt::For { body, .. } = &stmts[1] {
            assert_eq!(body[0], expr_stmt(getvar("x")));
        } else {
            panic!("expected For");
        }
    }

    /// `x=5; echo $x $x` — both reads fold (the foldable set is not a
    /// one-shot seen set).
    #[test]
    fn folds_both_reads_in_one_stmt() {
        let mut stmts = vec![
            assign("x", int_lit(5)),
            expr_stmt(IrExpr::Call {
                func: "echo".to_string(),
                args: vec![getvar("x"), getvar("x")],
            }),
        ];
        assert!(transform(&mut stmts));
        assert_eq!(
            stmts[1],
            expr_stmt(IrExpr::Call {
                func: "echo".to_string(),
                args: vec![int_lit(5), int_lit(5)],
            })
        );
    }

    /// `x=5; (echo $x) &` — a background job may run before the def;
    /// reads inside it must NOT fold.
    #[test]
    fn refuses_background_read() {
        let mut stmts = vec![
            assign("x", int_lit(5)),
            IrStmt::Background(vec![expr_stmt(getvar("x"))]),
        ];
        assert!(!transform(&mut stmts));
        if let IrStmt::Background(b) = &stmts[1] {
            assert_eq!(b[0], expr_stmt(getvar("x")));
        } else {
            panic!("expected Background");
        }
    }

    /// `x=5; y=$x; echo $y` — the copy `y=$x` folds to `y=5`; `echo $y`
    /// stays (y's def is a copy, not a literal — conservative).
    #[test]
    fn folds_copy_rhs() {
        let mut stmts = vec![
            assign("x", int_lit(5)),
            assign("y", IrExpr::Var("x".to_string(), None)),
            expr_stmt(getvar("y")),
        ];
        assert!(transform(&mut stmts));
        // the copy `y = x` folds to `y = 5` (its RHS read of literal x)
        assert_eq!(stmts[1], assign("y", int_lit(5)));
        // y is a copy def — not a foldable literal — so its read stays
        assert_eq!(stmts[2], expr_stmt(getvar("y")));
    }

    /// `x=5; x=6; echo $x` — two defs → not foldable.
    #[test]
    fn refuses_multi_def() {
        let mut stmts = vec![
            assign("x", int_lit(5)),
            assign("x", int_lit(6)),
            expr_stmt(getvar("x")),
        ];
        assert!(!transform(&mut stmts));
        assert_eq!(stmts[2], expr_stmt(getvar("x")));
    }

    /// `x=5; if c; then x=6; fi; echo $x` — the nested write makes x
    /// multi-def → not foldable.
    #[test]
    fn refuses_nested_write() {
        let mut stmts = vec![
            assign("x", int_lit(5)),
            IrStmt::If {
                cond: getvar("c"),
                then: vec![assign("x", int_lit(6))],
                elsifs: vec![],
                else_: vec![],
            },
            expr_stmt(getvar("x")),
        ];
        assert!(!transform(&mut stmts));
        assert_eq!(stmts[2], expr_stmt(getvar("x")));
    }

    /// `x=5; echo $x` with a string literal def — folds.
    #[test]
    fn folds_string_def() {
        let mut stmts = vec![
            assign("x", str_lit("hello")),
            expr_stmt(getvar("x")),
        ];
        assert!(transform(&mut stmts));
        assert_eq!(stmts[1], expr_stmt(str_lit("hello")));
    }

    /// `s="a b"; echo "$s"` — a quoted assignment lowers to an
    /// all-literal `Interpolate`. It is the same constant value as the
    /// bare spelling and must fold identically; the def node is cloned
    /// verbatim so its quoting style travels with the value.
    #[test]
    fn folds_quoted_interpolate_def() {
        let quoted = IrExpr::Interpolate(vec![crate::ir::InterpPart::Lit("a b".to_string())]);
        let mut stmts = vec![assign("s", quoted.clone()), expr_stmt(getvar("s"))];
        assert!(transform(&mut stmts));
        assert_eq!(stmts[1], expr_stmt(quoted));
    }

    /// `s=""; echo "$s"` — the empty quoted string is an Interpolate
    /// with no parts: still a constant, still foldable.
    #[test]
    fn folds_empty_quoted_def() {
        let mut stmts = vec![
            assign("s", IrExpr::Interpolate(vec![])),
            expr_stmt(getvar("s")),
        ];
        assert!(transform(&mut stmts));
        assert_eq!(stmts[1], expr_stmt(IrExpr::Interpolate(vec![])));
    }

    /// `s="a $x b"; echo "$s"` — an Interpolate with a LIVE expansion
    /// part is not a constant: the read must stay unfolded.
    #[test]
    fn refuses_mixed_interpolate_def() {
        let mixed = IrExpr::Interpolate(vec![
            crate::ir::InterpPart::Lit("a ".to_string()),
            crate::ir::InterpPart::Expr(Box::new(getvar("x"))),
        ]);
        let mut stmts = vec![assign("s", mixed), expr_stmt(getvar("s"))];
        assert!(!transform(&mut stmts));
        assert_eq!(stmts[1], expr_stmt(getvar("s")));
    }

    /// `typeset -l lc="HELLO WORLD"; lc="ANOTHER TEST"; echo $lc` — the
    /// typeset builtin WRITES lc (with a transformation), so lc is
    /// multi-write; the read must NOT fold to the literal (the actual
    /// value is lowercased by the attribute).
    #[test]
    fn refuses_builtin_write() {
        let mut stmts = vec![
            expr_stmt(IrExpr::Call {
                func: "builtin".to_string(),
                args: vec![
                    str_lit("typeset"),
                    IrExpr::Array(vec![str_lit("-l"), str_lit("lc=HELLO WORLD")]),
                ],
            }),
            assign("lc", str_lit("ANOTHER TEST")),
            expr_stmt(getvar("lc")),
        ];
        assert!(!transform(&mut stmts));
        assert_eq!(stmts[2], expr_stmt(getvar("lc")));
    }

    /// `count=0; pipeline(Arrow([count=$((count+1))])); echo $count` — a
    /// write inside a pipeline Arrow body is a real assignment site; the
    /// read must NOT fold (091_while_pipe_var shape).
    #[test]
    fn refuses_arrow_body_write() {
        let mut stmts = vec![
            assign("count", int_lit(0)),
            expr_stmt(IrExpr::Call {
                func: "pipeline".to_string(),
                args: vec![IrExpr::Array(vec![IrExpr::Arrow(vec![assign(
                    "count",
                    IrExpr::Arith(Box::new(ArithAst::Bin {
                        op: "+".to_string(),
                        lhs: Box::new(ArithAst::Var("count".to_string())),
                        rhs: Box::new(ArithAst::Num(1)),
                    }), None),
                )])])],
            }),
            expr_stmt(getvar("count")),
        ];
        assert!(!transform(&mut stmts));
        assert_eq!(stmts[2], expr_stmt(getvar("count")));
    }

    /// `x=5; eval "y=1"; echo $x` — a dynamic eval disqualifies
    /// everything.
    #[test]
    fn refuses_dynamic_eval() {
        let mut stmts = vec![
            assign("x", int_lit(5)),
            expr_stmt(IrExpr::Call {
                func: "builtin".to_string(),
                args: vec![str_lit("eval"), IrExpr::Array(vec![str_lit("y=1")])],
            }),
            expr_stmt(getvar("x")),
        ];
        assert!(!transform(&mut stmts));
        assert_eq!(stmts[2], expr_stmt(getvar("x")));
    }

    /// The parser spells `(( i++ ))` in a CONDITION as
    /// `builtin("let", ["i++"])` — a bare arithmetic string, no `$`.
    fn let_builtin(expr: &str) -> IrExpr {
        IrExpr::Call {
            func: "builtin".to_string(),
            args: vec![str_lit("let"), IrExpr::Array(vec![str_lit(expr)])],
        }
    }

    /// `i=0; if (( i++ )); then :; fi; echo $i` — the arith write sits in
    /// the CONDITION, which `count_stmt_assigns` used to drop; the read
    /// folded to the stale `0` and every backend printed `i=0`.
    #[test]
    fn refuses_arith_write_in_if_condition() {
        let mut stmts = vec![
            assign("i", int_lit(0)),
            IrStmt::If {
                cond: let_builtin("i++"),
                then: vec![],
                elsifs: vec![],
                else_: vec![],
            },
            expr_stmt(getvar("i")),
        ];
        assert!(!transform(&mut stmts));
        assert_eq!(stmts[2], expr_stmt(getvar("i")));
    }

    /// The same write in an ELSIF condition is a write site too.
    #[test]
    fn refuses_arith_write_in_elsif_condition() {
        let mut stmts = vec![
            assign("i", int_lit(0)),
            IrStmt::If {
                cond: getvar("c"),
                then: vec![],
                elsifs: vec![(let_builtin("i++"), vec![])],
                else_: vec![],
            },
            expr_stmt(getvar("i")),
        ];
        assert!(!transform(&mut stmts));
        assert_eq!(stmts[2], expr_stmt(getvar("i")));
    }

    /// `i=0; while (( i++ )); do :; done; echo $i` — a While condition
    /// may run zero times, so it is a write site but never a top-level
    /// def.
    #[test]
    fn refuses_arith_write_in_while_condition() {
        let mut stmts = vec![
            assign("i", int_lit(0)),
            IrStmt::While { cond: let_builtin("i++"), body: vec![] },
            expr_stmt(getvar("i")),
        ];
        assert!(!transform(&mut stmts));
        assert_eq!(stmts[2], expr_stmt(getvar("i")));
    }

    /// `i=0; do :; while (( i++ )); done; echo $i` — DoWhile's condition
    /// was dropped by the same `..` pattern.
    #[test]
    fn refuses_arith_write_in_dowhile_condition() {
        let mut stmts = vec![
            assign("i", int_lit(0)),
            IrStmt::DoWhile { body: vec![], cond: let_builtin("i++"), until: false },
            expr_stmt(getvar("i")),
        ];
        assert!(!transform(&mut stmts));
        assert_eq!(stmts[2], expr_stmt(getvar("i")));
    }

    /// `i=0; (( i++ )) && true; echo $i` — the chain's lhs is the same
    /// `builtin("let", ["i++"])`; it must count in EITHER operand position.
    #[test]
    fn refuses_arith_write_in_and_chain() {
        let mut stmts = vec![
            assign("i", int_lit(0)),
            expr_stmt(IrExpr::BinOp {
                op: crate::ir::BinOpKind::And,
                lhs: Box::new(let_builtin("i++")),
                rhs: Box::new(getvar("true")),
            }),
            expr_stmt(getvar("i")),
        ];
        assert!(!transform(&mut stmts));
        assert_eq!(stmts[2], expr_stmt(getvar("i")));
    }

    /// `i=0; let 'i++'; echo $i` — the same write as a STATEMENT: the
    /// `$name` scan found no `$` in `i++`, so the write was invisible
    /// even here.
    #[test]
    fn refuses_let_arith_statement_write() {
        let mut stmts = vec![
            assign("i", int_lit(0)),
            expr_stmt(let_builtin("i++")),
            expr_stmt(getvar("i")),
        ];
        assert!(!transform(&mut stmts));
        assert_eq!(stmts[2], expr_stmt(getvar("i")));
    }

    /// `i=0; let 'i = i + 1'; echo $i` — assignment spelling.
    #[test]
    fn refuses_let_arith_assign_write() {
        let mut stmts = vec![
            assign("i", int_lit(0)),
            expr_stmt(let_builtin("i = i + 1")),
            expr_stmt(getvar("i")),
        ];
        assert!(!transform(&mut stmts));
        assert_eq!(stmts[2], expr_stmt(getvar("i")));
    }

    /// control: a condition writing an UNRELATED var does not stop the
    /// fold of a single-def literal read.
    #[test]
    fn folds_through_unrelated_condition_write() {
        let mut stmts = vec![
            assign("i", int_lit(0)),
            IrStmt::If {
                cond: let_builtin("j++"),
                then: vec![],
                elsifs: vec![],
                else_: vec![],
            },
            expr_stmt(getvar("i")),
        ];
        assert!(transform(&mut stmts));
        assert_eq!(stmts[2], expr_stmt(int_lit(0)));
    }

    /// `x=5; y=$((x+1))` — the parser spells `x=5` as a STRING literal.
    /// The arith read folds to the constant and the tree cascades (Pass
    /// 0.5 already ran pre-transforms), so y's def becomes the literal 6:
    /// no runtime `.parse::<i64>().unwrap_or(0)` chain, in any backend.
    #[test]
    fn folds_string_digit_def_into_arith_and_cascades() {
        let mut stmts = vec![
            assign("x", str_lit("5")),
            assign(
                "y",
                IrExpr::Arith(Box::new(ArithAst::Bin {
                    op: "+".to_string(),
                    lhs: Box::new(ArithAst::Var("x".to_string())),
                    rhs: Box::new(ArithAst::Num(1)),
                }), None),
            ),
            expr_stmt(getvar("y")),
        ];
        assert!(transform(&mut stmts));
        match &stmts[1] {
            IrStmt::Assign { expr: IrExpr::Arith(a, _), .. } => {
                assert_eq!(**a, ArithAst::Num(6));
            }
            other => panic!("expected folded arith def, got {:?}", other),
        }
    }

    /// `x=010; y=$((x+1))` — a leading zero is OCTAL in bash arithmetic
    /// (010 = 8), so the string value is not an unambiguous decimal
    /// constant: the read must NOT fold (the runtime parse chain decides).
    #[test]
    fn refuses_leading_zero_arith_def() {
        let mut stmts = vec![
            assign("x", str_lit("010")),
            assign(
                "y",
                IrExpr::Arith(Box::new(ArithAst::Bin {
                    op: "+".to_string(),
                    lhs: Box::new(ArithAst::Var("x".to_string())),
                    rhs: Box::new(ArithAst::Num(1)),
                }), None),
            ),
        ];
        assert!(!transform(&mut stmts));
        match &stmts[1] {
            IrStmt::Assign { expr: IrExpr::Arith(a, _), .. } => {
                assert_eq!(**a, ArithAst::Bin {
                    op: "+".to_string(),
                    lhs: Box::new(ArithAst::Var("x".to_string())),
                    rhs: Box::new(ArithAst::Num(1)),
                });
            }
            other => panic!("expected unfolded arith def, got {:?}", other),
        }
    }

    /// `x=abc; y=$((x+1))` — a non-numeric value is bash's runtime
    /// zero evaluation; never a compile-time constant.
    #[test]
    fn refuses_non_numeric_arith_def() {
        let mut stmts = vec![
            assign("x", str_lit("abc")),
            assign(
                "y",
                IrExpr::Arith(Box::new(ArithAst::Bin {
                    op: "+".to_string(),
                    lhs: Box::new(ArithAst::Var("x".to_string())),
                    rhs: Box::new(ArithAst::Num(1)),
                }), None),
            ),
        ];
        assert!(!transform(&mut stmts));
    }

    /// `x=9007199254740993; y=$((x+1))` — a value beyond 2^53−1 must NOT
    /// fold: the estree BigInt escalation keys on the VAR's range, and a
    /// folded constant would land on the plain Number path where JS
    /// rounds it. The runtime var read stays (exact on every backend).
    #[test]
    fn refuses_beyond_js_safe_arith_def() {
        let mut stmts = vec![
            assign("x", str_lit("9007199254740993")),
            assign(
                "y",
                IrExpr::Arith(Box::new(ArithAst::Bin {
                    op: "+".to_string(),
                    lhs: Box::new(ArithAst::Var("x".to_string())),
                    rhs: Box::new(ArithAst::Num(1)),
                }), None),
            ),
        ];
        assert!(!transform(&mut stmts));
    }

    /// `x=5; x++` (arith IncDec write) — the second write disqualifies.
    #[test]
    fn refuses_arith_incdec_write() {
        let mut stmts = vec![
            assign("x", int_lit(5)),
            assign("x", IrExpr::Arith(Box::new(ArithAst::IncDec {
                var: "x".to_string(),
                delta: 1,
                prefix: true,
            }), None)),
            expr_stmt(getvar("x")),
        ];
        assert!(!transform(&mut stmts));
        assert_eq!(stmts[2], expr_stmt(getvar("x")));
    }

    // ── param-const-fold ──────────────────────────────────────────────

    /// The parser's `${v…}` spelling: param(OP, NAME, …) with string ops.
    fn param(op: &str, name: &str, extra: &[IrExpr]) -> IrExpr {
        let mut args = vec![str_lit(op), str_lit(name)];
        args.extend_from_slice(extra);
        IrExpr::Call { func: "param".to_string(), args }
    }

    /// `x=abc; echo "${x}"` — the plain param read folds to the literal.
    #[test]
    fn folds_param_plain_read() {
        let mut stmts =
            vec![assign("x", str_lit("abc")), expr_stmt(param("", "x", &[]))];
        assert!(transform(&mut stmts));
        assert_eq!(stmts[1], expr_stmt(str_lit("abc")));
    }

    /// `x="a b"; echo "${x}"` — a quoted (all-literal Interpolate) def
    /// folds too; the result is the concatenated literal text.
    #[test]
    fn folds_param_quoted_def() {
        let quoted = IrExpr::Interpolate(vec![crate::ir::InterpPart::Lit("a b".to_string())]);
        let mut stmts = vec![assign("x", quoted), expr_stmt(param("", "x", &[]))];
        assert!(transform(&mut stmts));
        assert_eq!(stmts[1], expr_stmt(str_lit("a b")));
    }

    /// `${#x}` on a const folds to the digit string (chars, matching
    /// __sh_len).
    #[test]
    fn folds_param_len() {
        let mut stmts =
            vec![assign("x", str_lit("abc")), expr_stmt(param("len", "x", &[]))];
        assert!(transform(&mut stmts));
        assert_eq!(stmts[1], expr_stmt(str_lit("3")));
    }

    /// `${x^^}` / `${x,,}` on consts fold to the case-transformed literal
    /// (byte-identical to __sh_case's whole-string arms).
    #[test]
    fn folds_param_case() {
        let mut stmts = vec![
            assign("x", str_lit("ab-c")),
            expr_stmt(param("^^", "x", &[])),
            expr_stmt(param(",,", "x", &[])),
            expr_stmt(param("^", "x", &[])),
            expr_stmt(param(",", "x", &[])),
        ];
        assert!(transform(&mut stmts));
        assert_eq!(stmts[1], expr_stmt(str_lit("AB-C")));
        assert_eq!(stmts[2], expr_stmt(str_lit("ab-c")));
        assert_eq!(stmts[3], expr_stmt(str_lit("Ab-c")));
        assert_eq!(stmts[4], expr_stmt(str_lit("ab-c")));
    }

    /// `${x##p}` / `${x#p}` on a const path folds — one literal strip,
    /// both longest and shortest spellings (a magic-free pattern matches
    /// once, so # ≡ ## on a literal — see affix_strip_fold).
    #[test]
    fn folds_param_affix_strip() {
        let mut stmts = vec![
            assign("x", str_lit("/usr/bin")),
            expr_stmt(param("##", "x", &[str_lit("/usr/")])),
            expr_stmt(param("#", "x", &[str_lit("/usr")])),
            expr_stmt(param("%", "x", &[str_lit("bin")])),
        ];
        assert!(transform(&mut stmts));
        assert_eq!(stmts[1], expr_stmt(str_lit("bin")));
        assert_eq!(stmts[2], expr_stmt(str_lit("/bin")));
        assert_eq!(stmts[3], expr_stmt(str_lit("/usr/")));
    }

    /// `${x#p}` with a glob-magic pattern must NOT fold — the glob engine
    /// is required at runtime.
    #[test]
    fn refuses_param_glob_pattern() {
        let mut stmts = vec![
            assign("x", str_lit("/usr/bin")),
            expr_stmt(param("#", "x", &[str_lit("*/")])),
        ];
        let pat = param("#", "x", &[str_lit("*/")]);
        assert!(!transform(&mut stmts));
        assert_eq!(stmts[1], expr_stmt(pat));
    }

    /// `${x/bc/X}` (first) and `${x//a/Y}` (all) on consts fold.
    #[test]
    fn folds_param_substitute() {
        let mut stmts = vec![
            assign("x", str_lit("abcabc")),
            expr_stmt(param("/", "x", &[str_lit("bc"), str_lit("X")])),
            expr_stmt(param("//", "x", &[str_lit("a"), str_lit("Y")])),
        ];
        assert!(transform(&mut stmts));
        assert_eq!(stmts[1], expr_stmt(str_lit("aXabc")));
        assert_eq!(stmts[2], expr_stmt(str_lit("YbcYbc")));
    }

    /// A replacement containing `&` must NOT fold — bash 5.2's
    /// patsub_replacement expands it to the match while the runtime
    /// helpers replace literally.
    #[test]
    fn refuses_param_amp_replacement() {
        let mut stmts = vec![
            assign("x", str_lit("abc")),
            expr_stmt(param("//", "x", &[str_lit("a"), str_lit("&")])),
        ];
        let call = param("//", "x", &[str_lit("a"), str_lit("&")]);
        assert!(!transform(&mut stmts));
        assert_eq!(stmts[1], expr_stmt(call));
    }

    /// `${x:1:2}` on a const folds (char-based, matching __sh_substr).
    #[test]
    fn folds_param_slice() {
        let mut stmts = vec![
            assign("x", str_lit("abcdef")),
            expr_stmt(param("slice", "x", &[str_lit("1"), str_lit("2")])),
        ];
        assert!(transform(&mut stmts));
        assert_eq!(stmts[1], expr_stmt(str_lit("bc")));
    }

    /// basename/dirname on a const path fold to the literal result with
    /// BASH AFFIX semantics (not GNU helper semantics): the trailing slash
    /// belongs to the dirname and a slash-free value is unchanged.
    /// `${x##*/}` on `/a/b/` is empty in bash, `${x%/*}` is `/a/b`.
    #[test]
    fn folds_param_name_helpers() {
        let mut stmts = vec![
            assign("x", str_lit("/a/b/")),
            expr_stmt(param("basename", "x", &[])),
            expr_stmt(param("dirname", "x", &[])),
        ];
        assert!(transform(&mut stmts));
        assert_eq!(stmts[1], expr_stmt(str_lit("")));
        assert_eq!(stmts[2], expr_stmt(str_lit("/a/b")));
        // no slash at all: BOTH leave the value alone (GNU `dirname hello`
        // prints `.`, which is why this used to be wrong)
        let mut stmts = vec![
            assign("y", str_lit("hello")),
            expr_stmt(param("basename", "y", &[])),
            expr_stmt(param("dirname", "y", &[])),
        ];
        assert!(transform(&mut stmts));
        assert_eq!(stmts[1], expr_stmt(str_lit("hello")));
        assert_eq!(stmts[2], expr_stmt(str_lit("hello")));
    }

    /// `${x:-word}` with a NON-EMPTY const never consults the word — folds
    /// to the const (the word is not evaluated either way).
    #[test]
    fn folds_param_default_nonempty() {
        let mut stmts = vec![
            assign("x", str_lit("v")),
            expr_stmt(param(":-", "x", &[str_lit("fallback")])),
        ];
        assert!(transform(&mut stmts));
        assert_eq!(stmts[1], expr_stmt(str_lit("v")));
    }

    /// `${x:?msg}` with a non-empty const can never error — folds.
    #[test]
    fn folds_param_err_nonempty() {
        let mut stmts = vec![
            assign("x", str_lit("v")),
            expr_stmt(param(":?", "x", &[str_lit("msg")])),
        ];
        assert!(transform(&mut stmts));
        assert_eq!(stmts[1], expr_stmt(str_lit("v")));
    }

    /// A multi-def var is not foldable — the param call survives intact.
    #[test]
    fn refuses_param_multidef() {
        let mut stmts = vec![
            assign("x", str_lit("a")),
            assign("x", str_lit("b")),
            expr_stmt(param("", "x", &[])),
        ];
        assert!(!transform(&mut stmts));
        let call = param("", "x", &[]);
        assert_eq!(stmts[2], expr_stmt(call));
    }

    /// A read BEFORE the def must NOT fold (unset empty-string default).
    #[test]
    fn refuses_param_read_before_def() {
        let mut stmts =
            vec![expr_stmt(param("", "x", &[])), assign("x", str_lit("a"))];
        assert!(!transform(&mut stmts));
        let call = param("", "x", &[]);
        assert_eq!(stmts[0], expr_stmt(call));
    }

    // ── AffixStrip-literal fold (the Ext arm) ───────────────────────────

    /// affix-strip-fold's node with a const operand: text = param("",x)
    /// folds, then the whole literal strip folds to one Str.
    #[test]
    fn folds_affix_strip_node_literal() {
        let mut stmts = vec![
            assign("x", str_lit("/usr/bin")),
            expr_stmt(IrExpr::Ext(Box::new(AffixStrip {
                text: param("", "x", &[]),
                pattern: str_lit("/usr/"),
                prefix: true,
            }))),
        ];
        assert!(transform(&mut stmts));
        assert_eq!(stmts[1], expr_stmt(str_lit("bin")));
    }

    /// With a glob-magic pattern the node cannot fold entirely, but its
    /// const text still folds inside the rebuilt node.
    #[test]
    fn folds_affix_strip_text_only() {
        let mut stmts = vec![
            assign("x", str_lit("hello")),
            expr_stmt(IrExpr::Ext(Box::new(AffixStrip {
                text: param("", "x", &[]),
                pattern: str_lit("l*"),
                prefix: false,
            }))),
        ];
        assert!(transform(&mut stmts));
        match &stmts[1] {
            IrStmt::Expr(IrExpr::Ext(n)) => {
                assert_eq!(n.tag(), "AffixStrip");
                let aff = n.as_any().downcast_ref::<AffixStrip>().unwrap();
                assert_eq!(aff.text, str_lit("hello"));
                assert_eq!(aff.pattern, str_lit("l*"));
                assert!(!aff.prefix);
            }
            other => panic!("expected rebuilt AffixStrip node, got {:?}", other),
        }
    }

    /// The frontend (py-sh-go) spelling: a numeric literal arrives as a
    /// STRING and the domain only in the A2 verdict — `x = "42"` with
    /// `var_types[x] = Int`. With the verdict attached the read folds to
    /// the INT literal (the plain `transform` keeps the shell reading).
    #[test]
    fn folds_an_int_typed_string_literal() {
        let mut stmts = vec![assign("x", str_lit("42")), expr_stmt(getvar("x"))];
        let ints: HashSet<String> = ["x".to_string()].into_iter().collect();
        assert!(transform_with_types(&mut stmts, &ints));
        assert_eq!(stmts[1], expr_stmt(int_lit(42)));
    }

    /// …and WITHOUT the verdict the same program keeps its string value:
    /// a shell `x=42` is a string, and the renderers' own numeric homes
    /// decide what an unquoted use means.
    #[test]
    fn a_string_literal_without_the_int_verdict_stays_a_string() {
        let mut stmts = vec![assign("x", str_lit("42")), expr_stmt(getvar("x"))];
        let ints: HashSet<String> = HashSet::new();
        transform_with_types(&mut stmts, &ints);
        assert_eq!(stmts[1], expr_stmt(str_lit("42")));
    }

    /// An INT-typed name whose value is not an integer spelling (a padded
    /// id, a version) keeps its text: the verdict says the domain, not the
    /// text.
    #[test]
    fn an_int_typed_name_with_a_non_numeric_value_keeps_text() {
        let mut stmts = vec![assign("x", str_lit("0x10")), expr_stmt(getvar("x"))];
        let ints: HashSet<String> = ["x".to_string()].into_iter().collect();
        transform_with_types(&mut stmts, &ints);
        assert_eq!(stmts[1], expr_stmt(str_lit("0x10")));
    }

    /// `test("-z \"$x\"")` — the frontends' shell-test spelling carries the
    /// reference INSIDE the literal; the fold rewrites the reference to the
    /// value, quoted the way the shell word quotes it.
    #[test]
    fn folds_a_dollar_reference_inside_a_test_word() {
        let mut stmts = vec![
            assign("x", str_lit("")),
            expr_stmt(IrExpr::Call {
                func: "test".to_string(),
                args: vec![str_lit("-z \"$x\"")],
            }),
        ];
        assert!(transform(&mut stmts));
        assert_eq!(
            stmts[1],
            expr_stmt(IrExpr::Call {
                func: "test".to_string(),
                args: vec![str_lit("-z \"\"")],
            })
        );
    }

    /// …and a value that would break the word's quoting is escaped, so the
    /// folded word parses to the same shell word the runtime read produced.
    #[test]
    fn folds_a_reference_with_quotes_in_the_value() {
        let mut stmts = vec![
            assign("x", str_lit("a\"b")),
            expr_stmt(IrExpr::Call {
                func: "test".to_string(),
                args: vec![str_lit("-n \"$x\"")],
            }),
        ];
        assert!(transform(&mut stmts));
        assert_eq!(
            stmts[1],
            expr_stmt(IrExpr::Call {
                func: "test".to_string(),
                args: vec![str_lit("-n \"a\\\"b\"")],
            })
        );
    }

    /// A constant `echo` command substitution (the frontends' `capture`
    /// CALL spelling) folds to the text the shell would capture —
    /// `const_capture_fold`'s verdict, used without rewriting the IR.
    #[test]
    fn folds_a_constant_capture_call() {
        let cap = IrExpr::Call {
            func: "capture".to_string(),
            args: vec![IrExpr::Arrow(vec![IrStmt::Expr(IrExpr::Call {
                func: "exec".to_string(),
                args: vec![
                    str_lit("echo"),
                    IrExpr::Array(vec![str_lit("hello")]),
                ],
            })])],
        };
        let mut stmts = vec![assign("out", cap), expr_stmt(getvar("out"))];
        assert!(transform(&mut stmts));
        assert_eq!(stmts[1], expr_stmt(str_lit("hello")));
    }

    /// A capture of a REAL command is not a constant: nothing folds.
    #[test]
    fn a_non_constant_capture_does_not_fold() {
        let cap = IrExpr::Call {
            func: "capture".to_string(),
            args: vec![IrExpr::Arrow(vec![IrStmt::Expr(IrExpr::Call {
                func: "exec".to_string(),
                args: vec![str_lit("date"), IrExpr::Array(vec![])],
            })])],
        };
        let mut stmts = vec![assign("out", cap), expr_stmt(getvar("out"))];
        transform(&mut stmts);
        assert!(matches!(&stmts[1], IrStmt::Expr(IrExpr::Call { func, .. }) if func == "getVar"));
    }
}
