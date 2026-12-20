//! counted-while-forinit — recover the language-neutral C-style loop
//! already present in the A1 contract from the shell frontend's canonical
//! counter-while shape.
//!
//! ```text
//! i=INIT
//! while [ CONDITION(i) ]; do
//!     BODY
//!     i=i+STEP
//! done
//! ```
//!
//! becomes one `IrStmt::ForInit { init, cond, step, body }`. This is the
//! shIR counterpart of lower.js::nativeForLoops: the transformation does
//! not emit JavaScript and does not assume `sh2.*` runtime wrappers. Each
//! backend can render ForInit as its native counted loop or reject it.
//!
//! The implementation is deliberately strict, but it accepts every spelling
//! of the shapes this corpus actually writes:
//!
//! * **the initialiser** is a plain scalar assignment (`i=0`), a `declare`/
//!   `local` with an initialiser (`local i=0`), and it need not be the
//!   statement immediately before the loop — any statement in between is
//!   allowed as long as it does not mention the counter (so moving the init
//!   into the loop header cannot change what it sees).
//! * **the step** is `v = v +/- K`, `v += K` / `v -= K`, `v++` / `v--`, as a
//!   statement or as `(( v++ ))`, and it does **not** have to be the body's
//!   last statement: any single statement of the body may carry it, provided
//!   no later statement reads the counter (a `for` runs the step after the
//!   whole body, so a statement after it would see a different value).
//! * **`continue`** anywhere in the body still vetoes: it skips the step in
//!   a `while` but not in a `for`. `break`/`return`/`exit` after the step are
//!   fine (they skip the step in both shapes).
//!
//! Any other nested write, an ambiguous second step, or a `$?` observation
//! keeps the original while form intact.

use crate::ir::{ArithAst, AssignTarget, BinOpKind, IrExpr, IrStmt};

pub fn transform(stmts: &mut Vec<IrStmt>) -> bool {
    let mut changed = false;
    for st in stmts.iter_mut() {
        changed |= recurse(st);
    }

    let mut i = 0;
    while i < stmts.len() {
        let Some(IrStmt::While { cond, body }) = stmts.get(i) else {
            i += 1;
            continue;
        };
        let (cond, body) = (cond.clone(), body.clone());
        let Some((step_at, counter, step)) = sole_step(&body, &cond) else {
            i += 1;
            continue;
        };
        let why = if body.iter().any(is_continue) {
            Some("body continues")
        } else if body[step_at + 1..].iter().any(|s| mentions(s, &counter)) {
            // a `for` runs the step after the body: a later statement would
            // see the pre-step value where the `while` saw the post-step one
            Some("a statement after the step mentions the counter")
        } else if body
            .iter()
            .enumerate()
            .any(|(k, s)| k != step_at && writes_counter(s, &counter))
        {
            Some("body writes the counter")
        } else if contains_status_read(&cond)
            || body.iter().any(contains_status_read_stmt)
        {
            Some("status read")
        } else {
            None
        };
        let Some((init_at, init)) = (if why.is_some() {
            None
        } else {
            find_init(&stmts, i, &counter)
        }) else {
            i += 1;
            continue;
        };
        if induction_guard(&cond, &init, &step) {
            i += 1;
            continue;
        }
        // Only mint a `ForInit` a native counted loop can actually consume.
        // A `while`→`ForInit` re-shaping that stays a `while` in every
        // renderer buys nothing and perturbs the passes that run later
        // (092's `for (( … ))` lost its echo-return bookkeeping that way),
        // so the shared range fact is the gate.
        if crate::shir_passes::loop_range::range_of(
            std::slice::from_ref(&init),
            &cond,
            std::slice::from_ref(&step),
        )
        .is_none()
            && !crate::shir_passes::arith_text::plain_test_cond(&cond)
        {
            i += 1;
            continue;
        }
        let mut body: Vec<IrStmt> = body;
        body.remove(step_at);
        // The `ForInit` takes the LOOP's place; the init statement moves into
        // the header (a `declare` keeps its declaration spelling there).
        let loop_at = { stmts.remove(init_at); i - 1 };
        stmts.remove(loop_at);
        stmts.insert(
            loop_at,
            IrStmt::ForInit {
                init: vec![init],
                cond,
                step: vec![step],
                body,
            },
        );
        changed = true;
        i = loop_at + 1;
    }
    changed
}

/// The body's single counter update: `(position, counter, normalized step)`.
///
/// A body may hold several `x = x + 1` statements (bench-count counts with
/// one and accumulates with another); only the one the CONDITION reads can
/// be the loop's induction, so the rest stay ordinary body writes. Two
/// condition counters, or none, are ambiguous and decline.
fn sole_step(body: &[IrStmt], cond: &IrExpr) -> Option<(usize, String, IrStmt)> {
    let mut found: Option<(usize, String, IrStmt)> = None;
    for (i, s) in body.iter().enumerate() {
        let Some((name, step)) = step_of(s) else {
            continue;
        };
        if !expr_mentions_text(cond, &name) {
            continue;
        }
        if found.is_some() {
            return None;
        }
        found = Some((i, name, step));
    }
    found
}

/// `v = v +/- K`, `v += K`, `v -= K`, `v++`, `v--` — as an assignment, as a
/// bare `(( … ))` statement, or with the operands wrapped in casts.
/// Normalized to `Assign { v, Arith(Bin { op: "+"/"-", Var(v), Num(K) }) }`
/// so every consumer sees one spelling.
pub(crate) fn step_of(st: &IrStmt) -> Option<(String, IrStmt)> {
    match st {
        // `i = i + 1` / `i = i - 1` in the BinOp spelling
        IrStmt::Assign {
            targets,
            expr:
                IrExpr::BinOp {
                    lhs,
                    op: BinOpKind::Add | BinOpKind::Sub,
                    rhs,
                },
            asm: None,
        } if targets.len() == 1 && targets[0].indices.is_empty() => {
            let name = &targets[0].var;
            if !matches!(lhs.as_ref(), IrExpr::Var(v, _) if v == name) {
                return None;
            }
            let k = match rhs.as_ref() {
                IrExpr::Int(n) if *n != 0 => *n,
                _ => return None,
            };
            let op = match st {
                IrStmt::Assign {
                    expr: IrExpr::BinOp {
                        op: BinOpKind::Sub, ..
                    },
                    ..
                } => "-",
                _ => "+",
            };
            Some((name.clone(), normalized(name, op, k)))
        }
        IrStmt::Assign {
            targets,
            expr: IrExpr::Arith(a, _),
            asm: None,
        } if targets.len() == 1 && targets[0].indices.is_empty() => {
            arith_step(&targets[0].var, a)
        }
        // a bare `(( i++ ))` / `(( i += 2 ))` statement
        IrStmt::Expr(IrExpr::Arith(a, _)) => {
            let name = match a.as_ref() {
                ArithAst::IncDec { var, .. }
                | ArithAst::Assign { var, .. } => var.clone(),
                ArithAst::Bin { lhs, .. } => match lhs.as_ref() {
                    ArithAst::Var(v) | ArithAst::Ident(v) => v.clone(),
                    _ => return None,
                },
                _ => return None,
            };
            arith_step(&name, a)
        }
        _ => None,
    }
}

/// The arithmetic half of `step_of` for a known counter.
fn arith_step(name: &str, a: &ArithAst) -> Option<(String, IrStmt)> {
    let (op, k) = match a {
        ArithAst::IncDec { var, delta, .. } if var == name && (*delta == 1 || *delta == -1) => {
            (if *delta > 0 { "+" } else { "-" }, 1)
        }
        ArithAst::Assign { var, op, rhs } if var == name && (op == "+=" || op == "-=") => {
            let k = num_of(rhs)?;
            if k == 0 {
                return None;
            }
            (if op == "+=" { "+" } else { "-" }, k)
        }
        ArithAst::Bin { op, lhs, rhs } if op == "+" || op == "-" => {
            if !matches!(lhs.as_ref(), ArithAst::Var(v) | ArithAst::Ident(v) if v == name) {
                return None;
            }
            let k = num_of(rhs)?;
            if k == 0 {
                return None;
            }
            (op.as_str(), k)
        }
        _ => return None,
    };
    Some((name.to_string(), normalized(name, op, k)))
}

fn normalized(name: &str, op: &str, k: i64) -> IrStmt {
    IrStmt::Assign {
        targets: vec![AssignTarget {
            var: name.to_string(),
            sigil: None,
            indices: Vec::new(),
        }],
        expr: IrExpr::Arith(
            Box::new(ArithAst::Bin {
                op: op.to_string(),
                lhs: Box::new(ArithAst::Var(name.to_string())),
                rhs: Box::new(ArithAst::Num(k)),
            }),
            None,
        ),
        asm: None,
    }
}

/// Numeric literal under Cast/Assign(=) wrapping.
fn num_of(a: &ArithAst) -> Option<i64> {
    match a {
        ArithAst::Num(n) => Some(*n),
        ArithAst::Cast { arg, .. } => num_of(arg),
        ArithAst::Assign { op, rhs, .. } if op == "=" => num_of(rhs),
        _ => None,
    }
}

/// The statement immediately before the loop that initialises `counter`.
///
/// Adjacency is deliberate: moving an init across an unrelated statement
/// changes what the surrounding passes see (a folded `${#s}` no longer folds,
/// and the program grows helpers it had eliminated), so a separated init is
/// left to the later passes to bring together.
fn find_init(stmts: &[IrStmt], i: usize, counter: &str) -> Option<(usize, IrStmt)> {
    let at = i.checked_sub(1)?;
    as_init(&stmts[at], counter).map(|init| (at, init))
}

/// A statement that gives `counter` its starting value, as an `Assign`.
fn as_init(st: &IrStmt, counter: &str) -> Option<IrStmt> {
    match st {
        IrStmt::Assign {
            targets,
            asm: None,
            ..
        } if targets.len() == 1 && targets[0].indices.is_empty() && targets[0].var == counter => {
            Some(st.clone())
        }
        _ => None,
    }
}

/// Does this statement WRITE `name` (at any depth)? Escape statements are
/// not writes: a `break` after the step skips the step in both shapes.
fn writes_counter(st: &IrStmt, name: &str) -> bool {
    match st {
        IrStmt::Assign { targets, .. } => targets.iter().any(|t| t.var == name),
        IrStmt::Declare { vars, .. } => vars.iter().any(|v| v.name == name),
        IrStmt::DeclareArray { var, .. } => var == name,
        IrStmt::Break | IrStmt::Continue | IrStmt::Return(_) | IrStmt::Exit(_) => false,
        IrStmt::If {
            then,
            elsifs,
            else_,
            ..
        } => {
            then.iter().any(|s| writes_counter(s, name))
                || elsifs
                    .iter()
                    .any(|(_, b)| b.iter().any(|s| writes_counter(s, name)))
                || else_.iter().any(|s| writes_counter(s, name))
        }
        IrStmt::For { body, .. }
        | IrStmt::While { body, .. }
        | IrStmt::DoWhile { body, .. }
        | IrStmt::Block(body)
        | IrStmt::Subshell(body)
        | IrStmt::Background(body)
        | IrStmt::Redirect { inner: body, .. } => body.iter().any(|s| writes_counter(s, name)),
        IrStmt::ForInit {
            init, step, body, ..
        } => init
            .iter()
            .chain(step)
            .chain(body)
            .any(|s| writes_counter(s, name)),
        IrStmt::Function {
            body, named_blocks, ..
        } => {
            body.iter().any(|s| writes_counter(s, name))
                || named_blocks
                    .iter()
                    .any(|(_, b)| b.iter().any(|s| writes_counter(s, name)))
        }
        IrStmt::Try {
            body,
            else_body,
            finally_body,
            excepts,
        } => {
            body.iter()
                .chain(else_body)
                .chain(finally_body)
                .any(|s| writes_counter(s, name))
                || excepts
                    .iter()
                    .any(|e| e.body.iter().any(|s| writes_counter(s, name)))
        }
        IrStmt::Case { clauses, .. } => clauses
            .iter()
            .any(|c| c.body.iter().any(|s| writes_counter(s, name))),
        IrStmt::Select { clauses } => clauses
            .iter()
            .any(|c| c.body.iter().any(|s| writes_counter(s, name))),
        _ => false,
    }
}

/// Does this statement/expression text name `name` as a whole identifier?
/// Text-based on purpose: every way the IR can name a variable puts the
/// identifier in the debug text, so the only error is an extra hit, and an
/// extra hit only declines a conversion.
fn mentions(st: &IrStmt, name: &str) -> bool {
    let text = format!("{st:?}");
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    text.match_indices(name).any(|(i, _)| {
        let before = text[..i].chars().next_back();
        let after = text[i + name.len()..].chars().next();
        !before.is_some_and(is_word) && !after.is_some_and(is_word)
    })
}

/// A `continue` anywhere in the body: a `while` skips the rest of the body,
/// a `for` still runs its step, so the two shapes disagree.
fn is_continue(st: &IrStmt) -> bool {
    let text = format!("{st:?}");
    text.contains("Continue") || text.contains("continue")
}

/// Past the loop's init and step: `while BODY; i=i+1; done` runs BODY's own
/// updates on the final, failing iteration; a `for` does not. For a
/// loop-carried *induction* variable that difference is unobservable, but not
/// when the "counter" is also the body's accumulator:
///
/// ```text
/// s=0
/// while ((v>1)); do ...; s=s+1; done   // s counts chain iterations
/// ```
///
/// Accepting that would make `ForInit{init:s=0, step:s=s+1}` — the header of
/// a degenerate `for`, not an induction variable. Consumers read `ForInit`'s
/// counter as induction: `lane_private::classify_seq_chain` then sees a chain
/// whose inits write the accumulated var, so collatz-style lane-nests stop
/// classifying (`non-seq-body`), and `ForInit` candidacy would infer
/// induction from an accumulator. A genuine counted loop's condition READS
/// its counter (`i < N`), while here it reads the chain's `v`; so decline
/// (refuse > guess) when the init and step share a variable the condition
/// never mentions.
fn induction_guard(cond: &IrExpr, init: &IrStmt, step: &IrStmt) -> bool {
    let name = |s: &IrStmt| match s {
        IrStmt::Assign { targets, .. } if targets.len() == 1 => Some(targets[0].var.clone()),
        _ => None,
    };
    let (Some(a), Some(b)) = (name(init), name(step)) else {
        return false;
    };
    // Same var, and the condition does not read it: an accumulator tally,
    // not an induction variable.
    a == b && !expr_mentions_text(cond, &a)
}

/// Does the condition mention `name` anywhere? Precise over the expression
/// forms the frontends build (`test`/`let` text, `BinOp`, `Arith`, …) and
/// conservative (`true`) only for a node this walker does not model, which
/// keeps the callers on the declining side.
fn expr_mentions_text(e: &IrExpr, name: &str) -> bool {
    match e {
        IrExpr::Var(v, _) | IrExpr::Ident(v) => v == name,
        IrExpr::Str(s, _) => word_contains(s, name),
        IrExpr::Int(_) | IrExpr::Bool(_) => false,
        IrExpr::Array(items) => items.iter().any(|i| expr_mentions_text(i, name)),
        IrExpr::Call { func, args } => {
            word_contains(func, name) || args.iter().any(|a| expr_mentions_text(a, name))
        }
        IrExpr::BinOp { lhs, rhs, .. } => {
            expr_mentions_text(lhs, name) || expr_mentions_text(rhs, name)
        }
        IrExpr::Ternary { cond, then, else_ } => {
            expr_mentions_text(cond, name)
                || expr_mentions_text(then, name)
                || expr_mentions_text(else_, name)
        }
        IrExpr::Splice(inner) => expr_mentions_text(inner, name),
        IrExpr::Capture { expr, .. } => expr_mentions_text(expr, name),
        IrExpr::DefinedOr { expr, default } => {
            expr_mentions_text(expr, name) || expr_mentions_text(default, name)
        }
        IrExpr::Arith(a, _) => arith_text_mentions(a, name),
        IrExpr::Index { var, key } => var == name || expr_mentions_text(key, name),
        IrExpr::Interpolate(parts) => parts.iter().any(|p| match p {
            crate::ir::InterpPart::Lit(t) => word_contains(t, name),
            crate::ir::InterpPart::Expr(x) => expr_mentions_text(x, name),
        }),
        _ => true,
    }
}

fn word_contains(s: &str, name: &str) -> bool {
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    s.match_indices(name).any(|(i, _)| {
        let before = s[..i].chars().next_back();
        let after = s[i + name.len()..].chars().next();
        !before.is_some_and(is_word) && !after.is_some_and(is_word)
    })
}

fn arith_text_mentions(a: &ArithAst, name: &str) -> bool {
    match a {
        ArithAst::Var(v) | ArithAst::Ident(v) => v == name,
        ArithAst::Num(_) => false,
        ArithAst::Bin { lhs, rhs, .. } => {
            arith_text_mentions(lhs, name) || arith_text_mentions(rhs, name)
        }
        ArithAst::Un { arg, .. } | ArithAst::Cast { arg, .. } => arith_text_mentions(arg, name),
        ArithAst::Cond { test, then, else_ } => {
            arith_text_mentions(test, name)
                || arith_text_mentions(then, name)
                || arith_text_mentions(else_, name)
        }
        ArithAst::Assign { var, rhs, .. } => var == name || arith_text_mentions(rhs, name),
        ArithAst::IncDec { var, .. } => var == name,
        ArithAst::Index { var, key } => var == name || arith_text_mentions(key, name),
        // `sizeof` and anything the walker does not model: keep the caller
        // on the declining side.
        _ => true,
    }
}

fn writes_or_escapes(st: &IrStmt, name: &str) -> bool {
    match st {
        IrStmt::Assign { targets, .. } => targets.iter().any(|t| t.var == name),
        IrStmt::Declare { vars, .. } => vars.iter().any(|v| v.name == name),
        IrStmt::DeclareArray { var, .. } => var == name,
        IrStmt::Break
        | IrStmt::Continue
        | IrStmt::Return(_)
        | IrStmt::Exit(_)
        | IrStmt::Goto(_)
        | IrStmt::Label(_) => true,
        IrStmt::If {
            then,
            elsifs,
            else_,
            ..
        } => {
            then.iter().any(|s| writes_or_escapes(s, name))
                || elsifs
                    .iter()
                    .any(|(_, b)| b.iter().any(|s| writes_or_escapes(s, name)))
                || else_.iter().any(|s| writes_or_escapes(s, name))
        }
        IrStmt::For { body, .. }
        | IrStmt::While { body, .. }
        | IrStmt::DoWhile { body, .. }
        | IrStmt::Block(body)
        | IrStmt::Subshell(body)
        | IrStmt::Background(body)
        | IrStmt::Redirect { inner: body, .. } => body.iter().any(|s| writes_or_escapes(s, name)),
        IrStmt::ForInit {
            init, step, body, ..
        } => init
            .iter()
            .chain(step)
            .chain(body)
            .any(|s| writes_or_escapes(s, name)),
        IrStmt::Function {
            body, named_blocks, ..
        } => {
            body.iter().any(|s| writes_or_escapes(s, name))
                || named_blocks
                    .iter()
                    .any(|(_, b)| b.iter().any(|s| writes_or_escapes(s, name)))
        }
        IrStmt::Try {
            body,
            else_body,
            finally_body,
            excepts,
        } => {
            body.iter()
                .chain(else_body)
                .chain(finally_body)
                .any(|s| writes_or_escapes(s, name))
                || excepts
                    .iter()
                    .any(|e| e.body.iter().any(|s| writes_or_escapes(s, name)))
        }
        IrStmt::Case { clauses, .. } => clauses
            .iter()
            .any(|c| c.body.iter().any(|s| writes_or_escapes(s, name))),
        IrStmt::Select { clauses } => clauses
            .iter()
            .any(|c| c.body.iter().any(|s| writes_or_escapes(s, name))),
        _ => false,
    }
}

fn expr_reads(e: &IrExpr, name: &str) -> bool {
    match e {
        IrExpr::Var(v, _) | IrExpr::Ident(v) => v == name,
        IrExpr::Index { var, key } => var == name || expr_reads(key, name),
        IrExpr::BinOp { lhs, rhs, .. } => expr_reads(lhs, name) || expr_reads(rhs, name),
        IrExpr::Ternary { cond, then, else_ } => {
            expr_reads(cond, name) || expr_reads(then, name) || expr_reads(else_, name)
        }
        IrExpr::DefinedOr { expr, default } => expr_reads(expr, name) || expr_reads(default, name),
        IrExpr::Call { args, .. } | IrExpr::Array(args) => args.iter().any(|e| expr_reads(e, name)),
        IrExpr::Interpolate(parts) => parts.iter().any(|p| match p {
            crate::ir::InterpPart::Lit(s) => s.contains("$?") && name == "?",
            crate::ir::InterpPart::Expr(e) => expr_reads(e, name),
        }),
        IrExpr::Arrow(body) => body.iter().any(|s| writes_or_escapes(s, name)),
        IrExpr::Lambda { body, .. } => body.iter().any(|s| writes_or_escapes(s, name)),
        _ => false,
    }
}

fn contains_status_read(e: &IrExpr) -> bool {
    expr_reads(e, "?")
}

fn contains_status_read_stmt(st: &IrStmt) -> bool {
    match st {
        IrStmt::Assign { expr, .. }
        | IrStmt::Expr(expr)
        | IrStmt::SetChildError(expr)
        | IrStmt::Return(Some(expr))
        | IrStmt::Exit(Some(expr))
        | IrStmt::Die { expr, .. }
        | IrStmt::Warn { expr, .. } => contains_status_read(expr),
        IrStmt::Declare { init, .. } => init.as_ref().is_some_and(contains_status_read),
        IrStmt::DeclareArray { elements, .. } => elements.iter().any(contains_status_read),
        IrStmt::Output { value, .. } => contains_status_read(value),
        IrStmt::WriteFile { path, content, .. } => {
            contains_status_read(path) || contains_status_read(content)
        }
        IrStmt::Exec {
            cmd,
            args,
            redirects,
            env,
            ..
        } => {
            contains_status_read(cmd)
                || args.iter().any(contains_status_read)
                || redirects.iter().any(contains_status_read)
                || env.iter().any(|(_, e)| contains_status_read(e))
        }
        IrStmt::Pipeline { stages, .. } => stages
            .iter()
            .flat_map(|stage| stage.iter())
            .any(contains_status_read_stmt),
        IrStmt::If {
            cond,
            then,
            elsifs,
            else_,
        } => {
            contains_status_read(cond)
                || then.iter().any(contains_status_read_stmt)
                || elsifs.iter().any(|(c, b)| {
                    contains_status_read(c) || b.iter().any(contains_status_read_stmt)
                })
                || else_.iter().any(contains_status_read_stmt)
        }
        IrStmt::For { iter, body, .. } => {
            contains_status_read(iter) || body.iter().any(contains_status_read_stmt)
        }
        IrStmt::ForInit {
            init,
            cond,
            step,
            body,
        } => {
            init.iter().any(contains_status_read_stmt)
                || contains_status_read(cond)
                || step.iter().any(contains_status_read_stmt)
                || body.iter().any(contains_status_read_stmt)
        }
        IrStmt::While { cond, body } => {
            contains_status_read(cond) || body.iter().any(contains_status_read_stmt)
        }
        IrStmt::DoWhile { body, cond, .. } => {
            body.iter().any(contains_status_read_stmt) || contains_status_read(cond)
        }
        IrStmt::Case {
            discriminant,
            clauses,
        } => {
            contains_status_read(discriminant)
                || clauses
                    .iter()
                    .any(|c| c.body.iter().any(contains_status_read_stmt))
        }
        IrStmt::Redirect { inner, redirects } => {
            inner.iter().any(contains_status_read_stmt)
                || redirects.iter().any(|r| contains_status_read(&r.target))
        }
        IrStmt::Function {
            body, named_blocks, ..
        } => {
            body.iter().any(contains_status_read_stmt)
                || named_blocks
                    .iter()
                    .any(|(_, b)| b.iter().any(contains_status_read_stmt))
        }
        IrStmt::Subshell(body) | IrStmt::Background(body) | IrStmt::Block(body) => {
            body.iter().any(contains_status_read_stmt)
        }
        IrStmt::Try {
            body,
            excepts,
            else_body,
            finally_body,
        } => {
            body.iter().any(contains_status_read_stmt)
                || excepts
                    .iter()
                    .any(|e| e.body.iter().any(contains_status_read_stmt))
                || else_body.iter().any(contains_status_read_stmt)
                || finally_body.iter().any(contains_status_read_stmt)
        }
        IrStmt::Select { clauses } => clauses
            .iter()
            .any(|c| c.body.iter().any(contains_status_read_stmt)),
        IrStmt::Asm {
            inputs, outputs, ..
        } => {
            inputs.iter().any(|(_, e)| contains_status_read(e))
                || outputs.iter().any(|(_, e)| contains_status_read(e))
        }
        _ => false,
    }
}

fn recurse(st: &mut IrStmt) -> bool {
    match st {
        IrStmt::If {
            then,
            elsifs,
            else_,
            ..
        } => {
            let mut c = transform(then) | transform(else_);
            for (_, b) in elsifs {
                c |= transform(b);
            }
            c
        }
        IrStmt::For { body, .. }
        | IrStmt::While { body, .. }
        | IrStmt::DoWhile { body, .. }
        | IrStmt::Block(body)
        | IrStmt::Subshell(body)
        | IrStmt::Background(body)
        | IrStmt::Redirect { inner: body, .. } => transform(body),
        IrStmt::ForInit {
            init, step, body, ..
        } => transform(init) | transform(step) | transform(body),
        IrStmt::Function {
            body, named_blocks, ..
        } => {
            let mut c = transform(body);
            for (_, b) in named_blocks {
                c |= transform(b);
            }
            c
        }
        IrStmt::Try {
            body,
            else_body,
            finally_body,
            excepts,
        } => {
            let mut c = transform(body) | transform(else_body) | transform(finally_body);
            for e in excepts {
                c |= transform(&mut e.body);
            }
            c
        }
        IrStmt::Case { clauses, .. } => clauses
            .iter_mut()
            .map(|c| transform(&mut c.body))
            .any(|x| x),
        IrStmt::Select { clauses } => clauses
            .iter_mut()
            .map(|c| transform(&mut c.body))
            .any(|x| x),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{ArithAst, AssignTarget, Decl};

    fn target(var: &str) -> AssignTarget {
        AssignTarget { var: var.to_string(), sigil: None, indices: vec![] }
    }

    fn init(var: &str) -> IrStmt {
        IrStmt::Assign {
            targets: vec![target(var)],
            expr: IrExpr::Int(0),
            asm: None,
        }
    }

    fn arith_step(var: &str, op: &str, n: i64) -> IrStmt {
        IrStmt::Assign {
            targets: vec![target(var)],
            expr: IrExpr::Arith(Box::new(ArithAst::Bin {
                op: op.to_string(),
                lhs: Box::new(ArithAst::Var(var.to_string())),
                rhs: Box::new(ArithAst::Num(n)),
            }), None),
            asm: None,
        }
    }

    fn binop_step(var: &str, n: i64) -> IrStmt {
        IrStmt::Assign {
            targets: vec![target(var)],
            expr: IrExpr::BinOp {
                op: BinOpKind::Add,
                lhs: Box::new(IrExpr::Var(var.to_string(), None)),
                rhs: Box::new(IrExpr::Int(n)),
            },
            asm: None,
        }
    }

    fn incdec_step(var: &str) -> IrStmt {
        IrStmt::Assign {
            targets: vec![target(var)],
            expr: IrExpr::Arith(Box::new(ArithAst::IncDec {
                var: var.to_string(),
                delta: 1,
                prefix: false,
            }), None),
            asm: None,
        }
    }

    /// `(( i++ ))` as a statement (no assignment target).
    fn postfix_expr_step(var: &str) -> IrStmt {
        IrStmt::Expr(IrExpr::Arith(Box::new(ArithAst::IncDec {
            var: var.to_string(),
            delta: 1,
            prefix: false,
        }), None))
    }

    fn cond(var: &str) -> IrExpr {
        IrExpr::Call {
            func: "test".to_string(),
            args: vec![IrExpr::Str(format!("${var} -lt 10"), crate::ir::StrStyle::DoubleQuoted)],
        }
    }

    /// `(( i < 10 ))` — the `let` text spelling the corpus writes.
    fn let_cond(text: &str) -> IrExpr {
        IrExpr::Call {
            func: "exec".to_string(),
            args: vec![
                IrExpr::Str("let".to_string(), crate::ir::StrStyle::DoubleQuoted),
                IrExpr::Array(vec![IrExpr::Str(
                    text.to_string(),
                    crate::ir::StrStyle::DoubleQuoted,
                )]),
            ],
        }
    }

    /// A local declaration with an initialiser (`local i=0`).
    fn declare_init(var: &str, value: i64) -> IrStmt {
        IrStmt::Declare {
            vars: vec![Decl { name: var.to_string(), sigil: None }],
            init: Some(IrExpr::Int(value)),
            local: true,
        }
    }

    fn body(var: &str, step: IrStmt) -> Vec<IrStmt> {
        vec![
            IrStmt::Expr(IrExpr::Var(var.to_string(), None)),
            step,
        ]
    }

    fn while_loop(var: &str, step: IrStmt) -> Vec<IrStmt> {
        vec![
            init(var),
            IrStmt::While { cond: cond(var), body: body(var, step) },
        ]
    }

    fn is_forinit(stmts: &[IrStmt]) -> bool {
        matches!(stmts.get(0), Some(IrStmt::ForInit { .. }))
    }

    /// `i=$((i+1))` — the shell-lowered Arith step folds (031 shape).
    #[test]
    fn arith_wrapped_step_folds() {
        let mut stmts = while_loop("i", arith_step("i", "+", 1));
        assert!(transform(&mut stmts));
        assert!(is_forinit(&stmts), "Arith step should lift: {stmts:?}");
    }

    /// `pin_trace_agrees`: the fold keeps the counter's walk. The header
    /// carries the same start, the same condition and the same step, and the
    /// counter update has left the body, so iteration k sees exactly the value
    /// the `while` loop gave it.
    #[test]
    fn the_folded_header_walks_the_same_counter_values() {
        let mut stmts = while_loop("i", arith_step("i", "+", 1));
        let before_cond = match &stmts[1] {
            IrStmt::While { cond, .. } => format!("{cond:?}"),
            _ => unreachable!(),
        };
        assert!(transform(&mut stmts));
        match &stmts[0] {
            IrStmt::ForInit {
                init,
                cond,
                step,
                body,
            } => {
                assert_eq!(init.len(), 1, "the init moves into the header");
                assert_eq!(format!("{cond:?}"), before_cond, "same condition");
                assert_eq!(step.len(), 1, "the step moves into the header");
                assert_eq!(body.len(), 1, "the counter update has left the body");
            }
            other => panic!("expected ForInit, got {other:?}"),
        }
    }

    /// The pre-existing BinOp arm keeps working.
    #[test]
    fn binop_step_still_folds() {
        let mut stmts = while_loop("i", binop_step("i", 1));
        assert!(transform(&mut stmts));
        assert!(is_forinit(&stmts), "BinOp step should lift: {stmts:?}");
    }

    /// A zero step (`i=$((i+0))`) never advances — refuse, like the BinOp arm.
    /// Isolates `pin_step_gate_load_bearing`: the nonzero gate is what rejects
    /// this step (and the accepted half is `arith_wrapped_step_folds`).
    #[test]
    fn zero_arith_step_refuses() {
        let mut stmts = while_loop("i", arith_step("i", "+", 0));
        assert!(!transform(&mut stmts));
    }

    /// A dynamic rhs (`i=$((i+n))`) is not a literal step — refuse.
    #[test]
    fn dynamic_arith_step_refuses() {
        let step = IrStmt::Assign {
            targets: vec![target("i")],
            expr: IrExpr::Arith(Box::new(ArithAst::Bin {
                op: "+".to_string(),
                lhs: Box::new(ArithAst::Var("i".to_string())),
                rhs: Box::new(ArithAst::Var("n".to_string())),
            }), None),
            asm: None,
        };
        let mut stmts = while_loop("i", step);
        assert!(!transform(&mut stmts));
    }

    /// `i++` / `(( i++ ))` are the same step as `i=i+1` (the 063/092 shape
    /// `counted_arith_forinit` used to own alone).
    #[test]
    fn incdec_and_bare_increment_steps_fold() {
        for step in [incdec_step("i"), postfix_expr_step("i")] {
            let mut stmts = while_loop("i", step.clone());
            assert!(transform(&mut stmts), "step {step:?} should lift: {stmts:?}");
            let IrStmt::ForInit { step: got, .. } = &stmts[0] else { panic!() };
            assert!(
                matches!(got.as_slice(), [IrStmt::Assign { expr: IrExpr::Arith(a, _), .. }]
                    if matches!(a.as_ref(), ArithAst::Bin { op, .. } if op == "+")),
                "normalized to one spelling: {got:?}"
            );
        }
    }

    /// A `(( i < 10 ))` guard does not stop the recovery; the condition is
    /// carried through unchanged.
    #[test]
    fn let_text_condition_folds() {
        let mut stmts = vec![
            init("i"),
            IrStmt::While {
                cond: let_cond("i < 10"),
                body: body("i", incdec_step("i")),
            },
        ];
        assert!(transform(&mut stmts));
        assert!(is_forinit(&stmts), "{stmts:?}");
    }

    #[test]
    fn a_separated_init_is_left_alone() {
        let between = IrStmt::Assign {
            targets: vec![target("len")],
            expr: IrExpr::Str("10".to_string(), crate::ir::StrStyle::DoubleQuoted),
            asm: None,
        };
        let mut stmts = vec![
            init("i"),
            between,
            IrStmt::While { cond: cond("i"), body: body("i", arith_step("i", "+", 1)) },
        ];
        assert!(!transform(&mut stmts), "stays a while: {stmts:?}");
    }

    /// ... and an intervening read is not even considered.
    #[test]
    fn intervening_counter_read_refuses() {
        let between = IrStmt::Expr(IrExpr::Var("i".to_string(), None));
        let mut stmts = vec![
            init("i"),
            between,
            IrStmt::While { cond: cond("i"), body: body("i", arith_step("i", "+", 1)) },
        ];
        assert!(!transform(&mut stmts));
    }

    /// The step does not have to be the body's last statement, as long as
    /// nothing after it looks at the counter.
    #[test]
    fn mid_body_step_folds() {
        let mut stmts = vec![
            init("i"),
            IrStmt::While {
                cond: cond("i"),
                body: vec![
                    arith_step("i", "+", 1),
                    IrStmt::Expr(IrExpr::Var("s".to_string(), None)),
                ],
            },
        ];
        assert!(transform(&mut stmts));
        let IrStmt::ForInit { step, body, .. } = &stmts[0] else { panic!() };
        assert_eq!(step.len(), 1);
        assert_eq!(body.len(), 1, "the step moved into the header: {body:?}");
    }

    /// ... but not when a later statement reads it: a `for` runs the step
    /// after the whole body, so that read would see the old value.
    #[test]
    fn statement_after_a_mid_body_step_that_reads_the_counter_refuses() {
        let mut stmts = vec![
            init("i"),
            IrStmt::While {
                cond: cond("i"),
                body: vec![
                    arith_step("i", "+", 1),
                    IrStmt::Expr(IrExpr::Var("i".to_string(), None)),
                ],
            },
        ];
        assert!(!transform(&mut stmts));
    }

    /// `break` after the step is fine (it skips the step in both shapes).
    #[test]
    fn break_after_a_mid_body_step_folds() {
        let mut stmts = vec![
            init("i"),
            IrStmt::While {
                cond: cond("i"),
                body: vec![arith_step("i", "+", 1), IrStmt::Break],
            },
        ];
        assert!(transform(&mut stmts));
    }

    /// `continue` before the step is not: a `while` skips the step, a `for`
    /// does not.
    #[test]
    fn continue_before_a_mid_body_step_refuses() {
        let mut stmts = vec![
            init("i"),
            IrStmt::While {
                cond: cond("i"),
                body: vec![IrStmt::Continue, arith_step("i", "+", 1)],
            },
        ];
        assert!(!transform(&mut stmts));
    }

    /// A body that writes the counter derails the sequence — refuse.
    #[test]
    fn body_write_refuses() {
        let mut stmts = vec![
            init("i"),
            IrStmt::While {
                cond: cond("i"),
                body: vec![
                    IrStmt::Assign {
                        targets: vec![target("i")],
                        expr: IrExpr::Int(9),
                        asm: None,
                    },
                    arith_step("i", "+", 1),
                ],
            },
        ];
        assert!(!transform(&mut stmts));
    }

    /// No matching shape — the transform reports false.
    #[test]
    fn plain_while_is_untouched() {
        let mut stmts = vec![IrStmt::While {
            cond: cond("i"),
            body: vec![IrStmt::Expr(IrExpr::Var("i".to_string(), None))],
        }];
        assert!(!transform(&mut stmts));
    }

    /// `pin_counter_cond_accepted`: a condition that reads the counter passes
    /// the mentions guard, so the loop folds.
    #[test]
    fn a_condition_reading_the_counter_folds() {
        assert!(
            !induction_guard(&cond("i"), &init("i"), &arith_step("i", "+", 1)),
            "a condition that reads the counter is not a tally"
        );
        let mut stmts = vec![
            init("i"),
            IrStmt::While {
                cond: cond("i"),
                body: vec![
                    IrStmt::Expr(IrExpr::Var("n".to_string(), None)),
                    arith_step("i", "+", 1),
                ],
            },
        ];
        assert!(transform(&mut stmts));
        assert!(is_forinit(&stmts), "{stmts:?}");
    }

    /// A condition that never names the counter.
    fn cond_on_n() -> IrExpr {
        IrExpr::Call {
            func: "test".to_string(),
            args: vec![IrExpr::Str(
                "$n -gt 0".to_string(),
                crate::ir::StrStyle::DoubleQuoted,
            )],
        }
    }

    /// `pin_accumulator_refuses`: the init and the step name one variable, but
    /// the condition never reads it — an accumulator, so the mentions guard
    /// refuses. The guard is called directly: the `for`-minting gate further
    /// down would mask a guard-only refusal.
    #[test]
    fn the_mentions_guard_refuses_a_condition_that_never_reads_the_counter() {
        assert!(
            induction_guard(&cond_on_n(), &init("i"), &arith_step("i", "+", 1)),
            "a tally step must be refused"
        );
    }

    /// `pin_guard_is_the_mentions_test`: the guard with a step on another
    /// variable passes — the shape match, not the guard, rejects that loop — so
    /// the guard cannot be a second copy of the same-variable check.
    #[test]
    fn differing_variables_never_trip_the_mentions_guard() {
        assert!(
            !induction_guard(&cond_on_n(), &init("i"), &arith_step("j", "+", 1)),
            "the guard must not re-check that init and step agree"
        );
        let mut stmts = vec![
            init("i"),
            IrStmt::While {
                cond: cond("i"),
                body: vec![
                    IrStmt::Expr(IrExpr::Var("j".to_string(), None)),
                    arith_step("j", "+", 1),
                ],
            },
        ];
        assert!(
            !transform(&mut stmts),
            "a j-step cannot fold an i-loop: {stmts:?}"
        );
    }

    /// `declare`d counters disqualify the same way (writes_or_escapes).
    #[test]
    fn declare_in_body_refuses() {
        let mut stmts = vec![
            init("i"),
            IrStmt::While {
                cond: cond("i"),
                body: vec![
                    IrStmt::Declare {
                        vars: vec![Decl { name: "i".to_string(), sigil: None }],
                        init: None,
                        local: false,
                    },
                    arith_step("i", "+", 1),
                ],
            },
        ];
        assert!(!transform(&mut stmts));
    }
}
