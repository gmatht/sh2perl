//! string-accumulator — identify the `v="$v$seg"` self-append pattern in
//! a loop and mark it the renderers can lower to a chunk-array + join
//! instead of re-concatenating a growing string, the shIR equivalent of
//! the stalled proposal estree-20260813-184909 (string-accumulator).
//!
//! ## Need
//! The game's render path builds the block list this way (4 A1
//! self-append sites; the two in `try_draw`/`draw_block` run 768×/
//! frame):
//!
//! ```text
//! blk_p=""
//! while …; do
//!   blk_p="$blk_p$td_a $td_b $td_c 1 1 1 …\n"
//!   …
//! done
//! echo "$blk_p" > /dev/webgl/…
//! ```
//!
//! The emitted code re-evaluates a growing template literal per append
//! (`blk_p = \`${blk_p}${td_a} …\n\``) — ~1500 appends/frame growing to
//! ~30KB. Analysis-only (like `sync-ok-loops`): the transform marks the
//! accumulator and the renderer lowers it — `__acc_v.push(seg)` per
//! append and ONE `__acc_v.join("")` per post-loop read.
//!
//! ## The verdict
//! A scalar var `v` is an ACCUMULATOR when ALL of:
//!   - it is initialized to a literal (usually `""`) before a loop,
//!   - every write inside the loop is a SELF-APPEND: `v` assigned an
//!     `Interpolate` that begins with `Var(v)` (the `"$v$seg"` shape),
//!   - `v` is not written outside the loop after the init, and
//!   - every read of `v` is AFTER the loop (its final value), except the
//!     self-append's own leading read.
//! The transform stores the verdict (var, the init statement index, the
//! loop statement index, the post-loop read indexes) in module statics;
//! the renderers emit the push/join lowering. `newline`/interpolation of
//! each `seg` is preserved exactly.
//!
//! ## Placement
//! Registered in `transforms.rs` (SH2_TRANSFORMS gated). Analysis
//! only, no structural mutation. Renderer hooks: estree.rs (the shrinking
//! `blk_p` cons-chain), and any backend with a mutable string builder.

#[cfg(verus_only)]
use vstd::prelude::*;
#[cfg(verus_only)]
use vstd::string::*;

use std::collections::HashMap;

use crate::ir::{
    is_mem_seam_call, mem_seam_matches, str_arg_at, ArithAst, AssignTarget, Decl, InterpPart,
    IrExpr, IrStmt, StrStyle,
};

#[derive(Debug, Clone, PartialEq)]
pub struct Accumulator {
    pub var: String,
    /// index into the top-level statement list of the loop stmt
    pub loop_idx: usize,
    /// index of the init statement (before the loop)
    pub init_idx: usize,
}

// THREAD-LOCAL, not a process-global: the verdict belongs to the render
// that just ran, and `cargo test` runs each test on its own thread, so a
// shared cache let one test's verdict overwrite another's between
// `transform` and `accumulators()`.
thread_local! {
    static VERDICTS: std::cell::RefCell<Option<Vec<Accumulator>>> = const { std::cell::RefCell::new(None) };
}

/// Drop the cached verdict — the out-of-band caller's reset (see
/// `transforms::reset_verdicts`). These transforms are analysis-only: they
/// return `false` from `run()` and a RENDERER reads the verdict, so without
/// a reset a second run observes the PREVIOUS input's verdict.
pub fn clear_verdicts() {
    VERDICTS.with(|v| *v.borrow_mut() = None);
}

pub fn accumulators() -> Vec<Accumulator> {
    VERDICTS.with(|v| v.borrow().clone().unwrap_or_default())
}

/// Apply the transform: compute + cache the verdicts, then (for the JS /
/// ESTree renderer only, which has the `concatItems` arm) structurally
/// lower the verifier's shape to a chunk array:
///
/// ```text
/// v="";  while …; do v="$v$seg"; …; done;  echo "$v"
///   ↓
/// v="";  setArray("__acc_v", []);  while …; do setArrayAppend("__acc_v", [seg]); …; done;
/// v = concatItems("__acc_v");  echo "$v"
/// ```
///
/// Materializing ONCE right after the loop (instead of rewriting every
/// read) is what keeps the lowering sound with no read-set walk: every
/// post-loop read already sees `v`, and a pre-loop read still sees the
/// init value because nothing before the loop changes. The two mid-loop
/// read positions (the loop CONDITION and the body) are guarded below.
pub fn transform(stmts: &mut Vec<IrStmt>) -> bool {
    let verdicts = analyze(stmts);
    VERDICTS.with(|v| *v.borrow_mut() = Some(verdicts.clone()));
    if !matches!(crate::transforms::target().as_deref(), Some("js") | Some("estree")) {
        return false; // analysis-only for every other renderer
    }
    lower(stmts, &verdicts)
}

fn analyze(stmts: &[IrStmt]) -> Vec<Accumulator> {
    let mut out = Vec::new();
    for (li, st) in stmts.iter().enumerate() {
        let body = match st {
            IrStmt::While { body, .. } | IrStmt::For { body, .. } => body,
            _ => continue,
        };
        for var in self_append_vars(body) {
            // The init is the LAST statement before the loop that writes
            // `var` — NOT necessarily `stmts[li - 1]`. The canonical shape
            // interleaves other initialisers (`blk=""; i=0; while …`), so
            // requiring adjacency (as this analysis did) missed the very
            // case the request is about. Scanning back for the last write
            // keeps the "no intervening write" guarantee: a later
            // non-literal rebind is found FIRST and refused by the literal
            // check below.
            let Some(ii) = (0..li).rev().find(|&k| writes_var(&stmts[k], &var)) else {
                continue;
            };
            if !init_is_literal(&stmts[ii], &var) {
                continue;
            }
            // A mid-loop read observes the growing string — the deferred
            // push/join lowering would change its value. Require the body
            // to read the accumulator only as the self-append's leader.
            if body_reads_var_nonleading(body, &var) {
                continue;
            }
            // The loop CONDITION is a mid-loop read too (`while [ -n "$v" ]`
            // observes the growing string) — the body scan above cannot see
            // it.
            if loop_reads_var(st, &var) {
                continue;
            }
            if reads_after_loop(&stmts[li + 1..], &var) {
                out.push(Accumulator { var, loop_idx: li, init_idx: ii });
            }
        }
    }
    out
}

/// Does the loop's own header (the `while` condition / the `for` iterable)
/// read `var`? That read runs once per iteration against the growing value.
fn loop_reads_var(st: &IrStmt, var: &str) -> bool {
    let mut found = false;
    match st {
        IrStmt::While { cond, .. } => expr_read_walk(cond, var, &mut found),
        IrStmt::For { iter, .. } => expr_read_walk(iter, var, &mut found),
        _ => {}
    }
    found
}

/// The vars whose ONLY writes in this body are self-appends.
///
/// Statement kinds: `Assign` (the candidate writer — indexed writes mark
/// the var bad), `If` and nested loops (recurse — the branches only
/// narrow or repeat the same write surface, and `body_reads_var_nonleading`
/// already walks them for mid-loop reads), and the read-only statement
/// kinds (`Output`/`WriteFile`/`Die`/`Warn`/`Return`/`Exit` — they carry
/// expression reads, which the read checks classify, and cannot write a
/// shell variable). Everything else (Expr calls, Exec, Function defs,
/// for-loop VARS, unknown Ext nodes) can write state this walk cannot
/// name, so it refuses all candidates — same verdict as before for those
/// shapes; the If/nested-loop/read-only allowance is the only widening.
fn self_append_vars(body: &[IrStmt]) -> Vec<String> {
    let mut writes: Vec<String> = Vec::new();
    let mut bad: std::collections::HashSet<String> = std::collections::HashSet::new();
    fn visit(
        stmts: &[IrStmt],
        writes: &mut Vec<String>,
        bad: &mut std::collections::HashSet<String>,
    ) -> bool {
        for s in stmts {
            match s {
                IrStmt::Assign { targets, expr, .. } => {
                    for t in targets {
                        if t.indices.is_empty() && !writes.contains(&t.var) {
                            writes.push(t.var.clone());
                        }
                        if !is_self_append(t.var.as_str(), expr) {
                            bad.insert(t.var.clone());
                        }
                    }
                }
                IrStmt::If { then, elsifs, else_, .. } => {
                    if !visit(then, writes, bad) {
                        return false;
                    }
                    for (_, b) in elsifs {
                        if !visit(b, writes, bad) {
                            return false;
                        }
                    }
                    if !visit(else_, writes, bad) {
                        return false;
                    }
                }
                IrStmt::While { body, .. } | IrStmt::For { body, .. } => {
                    if !visit(body, writes, bad) {
                        return false;
                    }
                }
                IrStmt::Output { .. }
                | IrStmt::WriteFile { .. }
                | IrStmt::Die { .. }
                | IrStmt::Warn { .. }
                | IrStmt::Return(_)
                | IrStmt::Exit(_) => {}
                // `continue` SKIPS the rest of the iteration: it is not a
                // write surface, so it must not refuse the body.
                IrStmt::Continue => {}
                // Everything else can write state this walk cannot name —
                // `((v++))`/`((v = …))`, `read v`, `printf -v v`, `unset v`,
                // function calls, `eval` — so it refuses the whole body.
                _ => return false,
            }
        }
        true
    }
    if !visit(body, &mut writes, &mut bad) {
        return Vec::new();
    }
    writes.into_iter().filter(|v| !bad.contains(v)).collect()
}

/// Every accumulator candidate in a statement TREE: each statement list
/// (top level, If branches, loop bodies, Function bodies) has its loops
/// checked with the same `self_append_vars` rules, so a loop qualifies on
/// its OWN body's write surface alone — there is no requirement that the
/// literal init sit in the same list (the C renderer mirrors the buffer
/// length at every store, so where the init sits cannot desync it).
///
/// Candidates are then filtered by REFUSAL: a var named anywhere this
/// walk cannot classify as a direct read/write is dropped — a `for` LOOP
/// VAR (implicit per-iteration write), an Ext/Split target (tokeniser
/// stores), or a var named as DATA (a `Str` argument to Exec or to any
/// call that is not a `getVar`/`param` read — `read v`, `unset v`,
/// `printf -v v`, `setVar("v", …)` all hide a write behind a string).
/// The same name appearing in `Str` inside a read-only statement kind
/// (Output/Die/Warn — literal text) is not a reference.
pub fn acc_vars_tree(stmts: &[IrStmt]) -> Vec<String> {
    let mut candidates: Vec<String> = Vec::new();
    let mut refused: std::collections::HashSet<String> = std::collections::HashSet::new();

    fn walk(
        list: &[IrStmt],
        candidates: &mut Vec<String>,
        refused: &mut std::collections::HashSet<String>,
    ) {
        for s in list {
            // Refusal census: refs this walk cannot prove are direct.
            match s {
                IrStmt::For { var, .. } => {
                    refused.insert(var.clone());
                }
                IrStmt::Exec { cmd, args, .. } => {
                    for w in args.iter().chain(std::iter::once(cmd)) {
                        str_literals(w, refused);
                    }
                }
                // A `((x++))`/`((x = …))` side-effect statement writes its
                // target(s) through the numeric arith path (unhooked by the
                // C store funnels) — refuse everything it can touch.
                IrStmt::Assign {
                    expr: IrExpr::Arith(a, _),
                    ..
                } => {
                    crate::c_backend::nonnull_written_arith(a, refused);
                }
                IrStmt::Expr(e) => str_call_args(e, refused),
                _ => {}
            }
            match s {
                IrStmt::While { body, .. } | IrStmt::For { body, .. } => {
                    for v in self_append_vars(body) {
                        if !candidates.contains(&v) {
                            candidates.push(v);
                        }
                    }
                    walk(body, candidates, refused);
                }
                IrStmt::If {
                    then,
                    elsifs,
                    else_,
                    ..
                } => {
                    walk(then, candidates, refused);
                    for (_, b) in elsifs {
                        walk(b, candidates, refused);
                    }
                    walk(else_, candidates, refused);
                }
                IrStmt::Function { body, .. } => walk(body, candidates, refused),
                _ => {}
            }
        }
    }

    fn str_literals(e: &IrExpr, out: &mut std::collections::HashSet<String>) {
        if let IrExpr::Str(s, _) = e {
            out.insert(s.clone());
        }
    }

    /// A `Str` argument on a non-read call names a var as DATA (write or
    /// indirection). `getVar`/`param` hold the var name as a READ.
    fn str_call_args(e: &IrExpr, out: &mut std::collections::HashSet<String>) {
        match e {
            IrExpr::Call { func, args } => {
                if !matches!(func.as_str(), "getVar" | "param") {
                    for a in args {
                        str_literals(a, out);
                    }
                }
                for a in args {
                    str_call_args(a, out);
                }
            }
            IrExpr::Interpolate(parts) => {
                for p in parts {
                    if let InterpPart::Expr(e) = p {
                        str_call_args(e, out);
                    }
                }
            }
            IrExpr::BinOp { lhs, rhs, .. } => {
                str_call_args(lhs, out);
                str_call_args(rhs, out);
            }
            IrExpr::Arrow(stmts) => {
                for st in stmts {
                    if let IrStmt::Expr(e) = st {
                        str_call_args(e, out);
                    }
                }
            }
            _ => {}
        }
    }

    walk(stmts, &mut candidates, &mut refused);
    candidates
        .into_iter()
        .filter(|v| !refused.contains(v))
        .collect()
}

/// Exact string equality (the one trusted primitive the specs see as `@`).
#[cfg_attr(verus_only, verus_verify(external_body))]
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == (a@ == b@),
))]
fn str_eq(a: &str, b: &str) -> bool {
    a == b
}

/// Is `args[idx]` the string literal `var`?
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_arg_is_str(args@, idx as int, var@),
))]
fn arg_is_str(args: &[IrExpr], idx: usize, var: &str) -> bool {
    if idx >= args.len() {
        return false;
    }
    match &args[idx] {
        IrExpr::Str(n, _) => str_eq(n.as_str(), var),
        _ => false,
    }
}

/// Does any assignment target name `var` as a plain scalar?
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_targets_write_var(targets@, var@),
))]
fn targets_write_var(targets: &[AssignTarget], var: &str) -> bool {
    let mut i: usize = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        0 <= i <= targets@.len(),
        forall|j: int| 0 <= j < i
            ==> !(targets@[j].var@ == var@ && targets@[j].indices@.len() == 0),
        decreases targets@.len() - i,
    ))]
    while i < targets.len() {
        if str_eq(targets[i].var.as_str(), var) && targets[i].indices.is_empty() {
            #[cfg(verus_only)]
            proof! {
                assert(targets@[i as int].var@ == var@);
                assert(targets@[i as int].indices@.len() == 0);
                assert(crate::spec_targets_write_var(targets@, var@));
            }
            return true;
        }
        i += 1;
    }
    #[cfg(verus_only)]
    proof! {
        assert(i as int == targets@.len());
        assert forall|j: int| 0 <= j < targets@.len()
            implies !(targets@[j].var@ == var@ && targets@[j].indices@.len() == 0) by {
            assert(j < i as int);
        };
        assert(!crate::spec_targets_write_var(targets@, var@));
    }
    false
}

/// Does any declaration name `var`?
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_decls_contain(vars@, var@),
))]
fn decls_contain(vars: &[Decl], var: &str) -> bool {
    let mut i: usize = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        0 <= i <= vars@.len(),
        forall|j: int| 0 <= j < i ==> vars@[j].name@ != var@,
        decreases vars@.len() - i,
    ))]
    while i < vars.len() {
        if str_eq(vars[i].name.as_str(), var) {
            #[cfg(verus_only)]
            proof! {
                assert(vars@[i as int].name@ == var@);
                assert(crate::spec_decls_contain(vars@, var@));
            }
            return true;
        }
        i += 1;
    }
    #[cfg(verus_only)]
    proof! {
        assert(i as int == vars@.len());
        assert forall|j: int| 0 <= j < vars@.len() implies vars@[j].name@ != var@ by {
            assert(j < i as int);
        };
        assert(!crate::spec_decls_contain(vars@, var@));
    }
    false
}

/// Is every interpolation part a literal?
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_parts_all_lit(parts@),
))]
fn parts_all_lit(parts: &[InterpPart]) -> bool {
    let mut i: usize = 0;
    #[cfg_attr(verus_only, verus_spec(invariant
        0 <= i <= parts@.len(),
        forall|j: int| 0 <= j < i ==> crate::spec_part_is_lit(parts@[j]),
        decreases parts@.len() - i,
    ))]
    while i < parts.len() {
        match &parts[i] {
            InterpPart::Lit(_) => {
                #[cfg(verus_only)]
                proof! {
                    assert(crate::spec_part_is_lit(parts@[i as int]));
                }
            }
            _ => {
                #[cfg(verus_only)]
                proof! {
                    assert(!crate::spec_part_is_lit(parts@[i as int]));
                    assert(!crate::spec_parts_all_lit(parts@));
                }
                return false;
            }
        }
        i += 1;
    }
    #[cfg(verus_only)]
    proof! {
        assert(i as int == parts@.len());
        assert forall|j: int| 0 <= j < parts@.len()
            implies crate::spec_part_is_lit(parts@[j]) by {
            assert(j < i as int);
        };
        assert(crate::spec_parts_all_lit(parts@));
    }
    true
}

/// Is this expression a READ of `var`? The real A1 carries reads three ways:
/// a bare `Var`/`Ident`, a `getVar("v")` call, or `param("", "v")` — the
/// last two hold the name as a STRING argument, so a walk that only matches
/// `IrExpr::Var` sees nothing at all (`echo "$blk"` lowers to
/// `getVar("blk")`).
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_is_var_read(*e, var@),
))]
fn is_var_read(e: &IrExpr, var: &str) -> bool {
    match e {
        IrExpr::Var(v, _) | IrExpr::Ident(v) => str_eq(v.as_str(), var),
        IrExpr::Call { func, args } => {
            let idx = if str_eq(func.as_str(), "param") { 1 } else { 0 };
            (str_eq(func.as_str(), "getVar") || str_eq(func.as_str(), "param"))
                && arg_is_str(args, idx, var)
        }
        _ => false,
    }
}

/// `v` assigned an Interpolate starting with a read of `v` (the `"$v$seg"`
/// shape).
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_is_self_append(var@, *expr),
))]
fn is_self_append(var: &str, expr: &IrExpr) -> bool {
    match expr {
        IrExpr::Interpolate(parts) => {
            if parts.len() == 0 {
                return false;
            }
            match &parts[0] {
                InterpPart::Expr(e) => is_var_read(e, var),
                _ => false,
            }
        }
        _ => false,
    }
}

/// Does this statement WRITE `var`? (assign target / declare / setVar)
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_writes_var(*st, var@),
))]
fn writes_var(st: &IrStmt, var: &str) -> bool {
    match st {
        IrStmt::Assign { targets, .. } => targets_write_var(targets, var),
        IrStmt::Declare { vars, .. } => decls_contain(vars, var),
        IrStmt::Expr(IrExpr::Call { func, args })
            if str_eq(func.as_str(), "setVar") =>
        {
            arg_is_str(args, 0, var)
        }
        _ => false,
    }
}

/// Assigned to a CONSTANT string (the `blk_p=""` init). The parser lowers
/// `v=""` to `Interpolate([Lit("")])`, not `Str`, so both forms qualify —
/// an interpolation qualifies only when every part is a literal (no read at
/// all, so seeding a chunk array with it cannot change evaluation order).
#[cfg_attr(verus_only, verus_spec(r =>
    ensures r == crate::spec_init_is_literal(*st, var@),
))]
fn init_is_literal(st: &IrStmt, var: &str) -> bool {
    let expr = match st {
        IrStmt::Assign { targets, expr, .. } if targets_write_var(targets, var) => expr,
        IrStmt::Declare { vars, init: Some(init), .. } if decls_contain(vars, var) => init,
        _ => return false,
    };
    match expr {
        IrExpr::Str(_, _) => true,
        IrExpr::Interpolate(parts) => parts_all_lit(parts),
        _ => false,
    }
}

/// `var` is read after the loop (its final value is observed) — this is
/// what makes the join-at-read lowering valid (there are no mid-loop
/// reads besides the self-append's own leading `Var(v)`).
fn reads_after_loop(after: &[IrStmt], var: &str) -> bool {
    let mut found = false;
    for st in after {
        read_walk(st, var, &mut found);
    }
    found
}

fn read_walk(st: &IrStmt, var: &str, found: &mut bool) {
    if *found {
        return;
    }
    // EVERY statement list is visited, so a read cannot hide behind a block,
    // a subshell, a background job, a pipeline stage, a redirect region, a
    // case clause or a function body. No wildcard arm: a new `IrStmt` form is
    // a compile error here, not a silently invisible read.
    let mut lists: Vec<&Vec<IrStmt>> = Vec::new();
    match st {
        IrStmt::Output { value, .. } => expr_read_walk(value, var, found),
        IrStmt::WriteFile { path, content, .. } => {
            expr_read_walk(path, var, found);
            expr_read_walk(content, var, found);
        }
        IrStmt::Assign { targets, expr, .. } => {
            for t in targets {
                for i in &t.indices {
                    expr_read_walk(i, var, found);
                }
            }
            expr_read_walk(expr, var, found);
        }
        IrStmt::Declare { init, .. } => {
            if let Some(i) = init {
                expr_read_walk(i, var, found);
            }
        }
        IrStmt::DeclareArray { elements, .. } => {
            for e in elements {
                expr_read_walk(e, var, found);
            }
        }
        IrStmt::If { cond, then, elsifs, else_, .. } => {
            expr_read_walk(cond, var, found);
            for (c, b) in elsifs {
                expr_read_walk(c, var, found);
                lists.push(b);
            }
            lists.push(then);
            lists.push(else_);
        }
        IrStmt::Exec { cmd, args, .. } => {
            expr_read_walk(cmd, var, found);
            for a in args {
                expr_read_walk(a, var, found);
            }
        }
        IrStmt::While { cond, body } => {
            expr_read_walk(cond, var, found);
            lists.push(body);
        }
        IrStmt::For { iter, body, .. } => {
            expr_read_walk(iter, var, found);
            lists.push(body);
        }
        IrStmt::ForInit { init, cond, step, body } => {
            for s in init.iter().chain(step.iter()) {
                read_walk(s, var, found);
            }
            expr_read_walk(cond, var, found);
            lists.push(body);
        }
        IrStmt::DoWhile { body, cond, .. } => {
            expr_read_walk(cond, var, found);
            lists.push(body);
        }
        IrStmt::Die { expr, .. } | IrStmt::Warn { expr, .. } => expr_read_walk(expr, var, found),
        IrStmt::Pipeline { stages, .. } => {
            for stage in stages {
                lists.push(stage);
            }
        }
        IrStmt::Return(e) | IrStmt::Exit(e) => {
            if let Some(x) = e {
                expr_read_walk(x, var, found);
            }
        }
        IrStmt::SetChildError(e) => expr_read_walk(e, var, found),
        IrStmt::Case { discriminant, clauses } => {
            expr_read_walk(discriminant, var, found);
            for c in clauses {
                for p in &c.patterns {
                    if text_mentions_var(p, var) {
                        *found = true;
                    }
                }
                lists.push(&c.body);
            }
        }
        IrStmt::Redirect { inner, redirects } => {
            for r in redirects {
                expr_read_walk(&r.target, var, found);
            }
            lists.push(inner);
        }
        IrStmt::Function { body, named_blocks, .. } => {
            lists.push(body);
            for (_, b) in named_blocks {
                lists.push(b);
            }
        }
        IrStmt::Try { body, excepts, else_body, finally_body } => {
            for e in excepts {
                if let Some(m) = &e.match_expr {
                    expr_read_walk(m, var, found);
                }
                lists.push(&e.body);
            }
            lists.push(body);
            lists.push(else_body);
            lists.push(finally_body);
        }
        IrStmt::Select { clauses } => {
            for c in clauses {
                if let Some(ch) = &c.ch {
                    expr_read_walk(ch, var, found);
                }
                if let Some(v) = &c.value {
                    expr_read_walk(v, var, found);
                }
                lists.push(&c.body);
            }
        }
        IrStmt::Asm { outputs, inputs, .. } => {
            for (_, e) in outputs.iter().chain(inputs.iter()) {
                expr_read_walk(e, var, found);
            }
        }
        IrStmt::Shaderize { var: v, body, .. } => {
            if v == var {
                *found = true;
            }
            expr_read_walk(&IrExpr::Arrow(body.clone()), var, found);
        }
        IrStmt::Block(b) | IrStmt::Subshell(b) | IrStmt::Background(b) => lists.push(b),
        IrStmt::Expr(e) => expr_read_walk(e, var, found),
        IrStmt::RawText(t) => {
            if text_mentions_var(t, var) {
                *found = true;
            }
        }
        IrStmt::Continue
        | IrStmt::Break
        | IrStmt::Label(_)
        | IrStmt::Goto(_)
        | IrStmt::Require(_) => {}
        IrStmt::Ext(_) => *found = true,
    }
    for l in lists {
        for s in l {
            read_walk(s, var, found);
        }
    }
}

/// A `$var` / `${var…}` reference (or a bare word) inside a command/test/
/// arith TEXT. The A1 keeps those as strings — `test("-n $blk")`, `arith` —
/// so an operand walk alone cannot see the read.
fn text_mentions_var(s: &str, var: &str) -> bool {
    let (bytes, vb) = (s.as_bytes(), var.as_bytes());
    if vb.is_empty() || vb.len() > bytes.len() {
        return false;
    }
    let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    for i in 0..=bytes.len() - vb.len() {
        if &bytes[i..i + vb.len()] == vb {
            let before_ok = i == 0 || !ident(bytes[i - 1]);
            let after = i + vb.len();
            let after_ok = after == bytes.len() || !ident(bytes[after]);
            if before_ok && after_ok {
                return true;
            }
        }
    }
    false
}

/// The arithmetic reader: `ArithAst::Var` is a read, `Index`'s key is a read,
/// and `Assign`/`IncDec` name their target as data (a mention). Pre-fix this
/// arm did not exist at all, so `n=$(( tsv + 0 ))` was invisible to the
/// verdict — BUGS_FOUND.md #11.
fn arith_read_walk(a: &ArithAst, var: &str, found: &mut bool) {
    if *found {
        return;
    }
    match a {
        ArithAst::Num(_) | ArithAst::Sizeof(_) => {}
        ArithAst::Var(v) | ArithAst::Ident(v) => {
            if v == var {
                *found = true;
            }
        }
        ArithAst::Index { var: v, key } => {
            if v == var {
                *found = true;
            }
            arith_read_walk(key, var, found);
        }
        ArithAst::Bin { lhs, rhs, .. } => {
            arith_read_walk(lhs, var, found);
            arith_read_walk(rhs, var, found);
        }
        ArithAst::Un { arg, .. } | ArithAst::Cast { arg, .. } => arith_read_walk(arg, var, found),
        ArithAst::Cond { test, then, else_ } => {
            arith_read_walk(test, var, found);
            arith_read_walk(then, var, found);
            arith_read_walk(else_, var, found);
        }
        ArithAst::Assign { var: v, rhs, .. } => {
            if v == var {
                *found = true;
            }
            arith_read_walk(rhs, var, found);
        }
        ArithAst::IncDec { var: v, .. } => {
            if v == var {
                *found = true;
            }
        }
    }
}

fn expr_read_walk(e: &IrExpr, var: &str, found: &mut bool) {
    if *found {
        return;
    }
    match e {
        IrExpr::Int(_) | IrExpr::Bool(_) | IrExpr::Range { .. } | IrExpr::Json(_) => {}
        IrExpr::Str(s, _) | IrExpr::RawExpr(s) => {
            if text_mentions_var(s, var) {
                *found = true;
            }
        }
        IrExpr::Regex { pattern, flags } => {
            if text_mentions_var(pattern, var) || text_mentions_var(flags, var) {
                *found = true;
            }
        }
        IrExpr::Var(v, _) | IrExpr::Ident(v) => {
            if v == var {
                *found = true;
            }
        }
        IrExpr::Index { var: v, key } => {
            if v == var {
                *found = true;
            }
            expr_read_walk(key, var, found);
        }
        IrExpr::BinOp { lhs, rhs, .. } => {
            expr_read_walk(lhs, var, found);
            expr_read_walk(rhs, var, found);
        }
        IrExpr::Interpolate(parts) => {
            for p in parts {
                if let InterpPart::Expr(x) = p {
                    expr_read_walk(x, var, found);
                }
            }
        }
        // A command's argv / an array literal / an object value carries the
        // operand in a CHILD list — walking only scalar operands missed
        // `echo "$blk"` (its read sits inside the `builtin` argv Array), so
        // the verdict never fired on the canonical shape.
        IrExpr::Array(items) => {
            for i in items {
                expr_read_walk(i, var, found);
            }
        }
        IrExpr::Object(props) => {
            for (_, v) in props {
                expr_read_walk(v, var, found);
            }
        }
        IrExpr::Splice(inner) => expr_read_walk(inner, var, found),
        IrExpr::Ternary { cond, then, else_, .. } => {
            expr_read_walk(cond, var, found);
            expr_read_walk(then, var, found);
            expr_read_walk(else_, var, found);
        }
        IrExpr::DefinedOr { expr, default } => {
            expr_read_walk(expr, var, found);
            expr_read_walk(default, var, found);
        }
        IrExpr::MethodCall { obj, args, .. } => {
            expr_read_walk(obj, var, found);
            for a in args {
                expr_read_walk(a, var, found);
            }
        }
        IrExpr::Capture { expr, .. } => expr_read_walk(expr, var, found),
        IrExpr::Arrow(stmts) | IrExpr::Lambda { body: stmts, .. } => {
            for s in stmts {
                read_walk(s, var, found);
            }
        }
        IrExpr::Call { func, args } => {
            // `getVar("v")` / `param("", "v")` / the addr/mem seam — the
            // name is a STRING arg, so the operand walk below cannot see
            // the reference.
            let idx = if func == "param" { 1 } else { 0 };
            if is_mem_seam_call(func) || func == "getVar" || func == "param" {
                if let Some(raw) = str_arg_at(args, idx) {
                    if mem_seam_matches(raw, var) {
                        *found = true;
                    }
                }
            }
            for a in args {
                expr_read_walk(a, var, found);
            }
        }
        IrExpr::Arith(a, _) => arith_read_walk(a, var, found),
        IrExpr::ArrayComp { iter, elem, cond, .. } => {
            expr_read_walk(iter, var, found);
            expr_read_walk(elem, var, found);
            if let Some(c) = cond {
                expr_read_walk(c, var, found);
            }
        }
        // An extension node's payload is outside the model — refuse rather
        // than assume it is inert.
        IrExpr::Ext(_) => *found = true,
    }
}

/// Is `var` read ANYWHERE in the loop body outside a self-append's leading
/// self-read? A mid-loop read observes the growing string, so deferring the
/// concatenation to a `join` at the post-loop read sites would change its
/// value — the lowering must be refused.
fn body_reads_var_nonleading(body: &[IrStmt], var: &str) -> bool {
    let mut found = false;
    for s in body {
        match s {
            // The ONE shape the structural lowering rewrites: a single
            // scalar target named `var`. The exemption must use exactly this
            // predicate — `lower` skips a multi-target or indexed assignment
            // (it cannot express it), so exempting one here would accept an
            // append that survives the lowering, and the single post-loop
            // `concatItems` would then OVERWRITE its work (the segment is
            // lost, and an array store through `v[i]=` is clobbered too).
            IrStmt::Assign { targets, expr, .. }
                if targets.len() == 1
                    && targets[0].var == var
                    && targets[0].indices.is_empty()
                    && is_self_append(var, expr) =>
            {
                if let IrExpr::Interpolate(parts) = expr {
                    for p in parts.iter().skip(1) {
                        if let InterpPart::Expr(e) = p {
                            expr_read_walk(e, var, &mut found);
                        }
                    }
                }
            }
            other => read_walk(other, var, &mut found),
        }
        if found {
            return true;
        }
    }
    false
}


/// The literal text of the accumulator's init (`v=""`). The analysis
/// already refused a non-literal init; the lowering re-derives the text
/// because a non-empty init must SEED the chunk array.
fn literal_init_text(st: &IrStmt, var: &str) -> Option<String> {
    let expr = match st {
        IrStmt::Assign { targets, expr, .. }
            if targets.iter().any(|t| t.var == var && t.indices.is_empty()) =>
        {
            expr
        }
        IrStmt::Declare { vars, init: Some(init), .. }
            if vars.iter().any(|d| d.name == var) =>
        {
            init
        }
        _ => return None,
    };
    match expr {
        IrExpr::Str(s, _) => Some(s.clone()),
        IrExpr::Interpolate(parts) => {
            let mut out = String::new();
            for p in parts {
                match p {
                    InterpPart::Lit(s) => out.push_str(s),
                    InterpPart::Expr(_) => return None,
                }
            }
            Some(out)
        }
        _ => None,
    }
}

/// The appended segment: the interpolation's parts AFTER the leading
/// self-read (`"$v$seg"` → `seg`).
fn appended_segment(parts: &[InterpPart]) -> IrExpr {
    let rest = parts.get(1..).unwrap_or(&[]);
    match rest {
        [] => IrExpr::Str(String::new(), StrStyle::DoubleQuoted),
        [InterpPart::Lit(s)] => IrExpr::Str(s.clone(), StrStyle::DoubleQuoted),
        [InterpPart::Expr(e)] => (**e).clone(),
        _ => IrExpr::Interpolate(rest.to_vec()),
    }
}

fn chunk_assign(target: &str, expr: IrExpr) -> IrStmt {
    IrStmt::Assign {
        targets: vec![AssignTarget {
            var: target.to_string(),
            sigil: None,
            indices: vec![],
        }],
        expr,
        asm: None,
    }
}

fn array_call(func: &str, name: &str, items: Vec<IrExpr>) -> IrExpr {
    IrExpr::Call {
        func: func.to_string(),
        args: vec![
            IrExpr::Str(name.to_string(), StrStyle::DoubleQuoted),
            IrExpr::Array(items),
        ],
    }
}

fn loop_body_mut(st: &mut IrStmt) -> Option<&mut Vec<IrStmt>> {
    match st {
        IrStmt::While { body, .. } | IrStmt::For { body, .. } => Some(body),
        _ => None,
    }
}

/// The structural lowering (JS/ESTree only): chunk init after the `v` init,
/// `setArrayAppend` for each self-append, one `concatItems` materialization
/// immediately after the loop.
fn lower(stmts: &mut Vec<IrStmt>, accs: &[Accumulator]) -> bool {
    // init_idx -> [(chunk name, seed text)]; loop_idx -> [(var, chunk name)]
    let mut seeds: HashMap<usize, Vec<(String, String)>> = HashMap::new();
    let mut at_loop: HashMap<usize, Vec<(String, String)>> = HashMap::new();
    for a in accs {
        // A reserved/special var (IFS, PATH, …) is read implicitly by the
        // runtime between iterations; its growing value must stay visible.
        if crate::shir::is_reserved_var(&a.var) {
            continue;
        }
        let Some(seed) = literal_init_text(&stmts[a.init_idx], &a.var) else {
            continue;
        };
        let acc = format!("__acc_{}", a.var);
        seeds.entry(a.init_idx).or_default().push((acc.clone(), seed));
        at_loop
            .entry(a.loop_idx)
            .or_default()
            .push((a.var.clone(), acc));
    }
    if at_loop.is_empty() {
        return false;
    }
    let mut out: Vec<IrStmt> = Vec::with_capacity(stmts.len() + at_loop.len() * 2);
    let mut changed = false;
    for (i, mut st) in stmts.drain(..).enumerate() {
        if let Some(names) = at_loop.get(&i) {
            if let Some(body) = loop_body_mut(&mut st) {
                for (var, acc) in names {
                    for b in body.iter_mut() {
                        let seg = match b {
                            IrStmt::Assign { targets, expr, .. }
                                if targets.len() == 1
                                    && targets[0].var == *var
                                    && targets[0].indices.is_empty()
                                    && is_self_append(var, expr) =>
                            {
                                match expr {
                                    IrExpr::Interpolate(parts) => Some(appended_segment(parts)),
                                    _ => None,
                                }
                            }
                            _ => None,
                        };
                        if let Some(seg) = seg {
                            *b = chunk_assign(acc, array_call("setArrayAppend", acc, vec![seg]));
                            changed = true;
                        }
                    }
                }
            }
        }
        out.push(st);
        if let Some(list) = seeds.get(&i) {
            for (acc, seed) in list {
                let items = if seed.is_empty() {
                    vec![]
                } else {
                    vec![IrExpr::Str(seed.clone(), StrStyle::DoubleQuoted)]
                };
                out.push(chunk_assign(acc, array_call("setArray", acc, items)));
            }
        }
        if let Some(names) = at_loop.get(&i) {
            for (var, acc) in names {
                out.push(chunk_assign(
                    var,
                    IrExpr::Call {
                        func: "concatItems".to_string(),
                        args: vec![IrExpr::Str(acc.clone(), StrStyle::DoubleQuoted)],
                    },
                ));
                changed = true;
            }
        }
    }
    *stmts = out;
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{AssignTarget, IrExpr, IrStmt, StrStyle};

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

    fn get(var: &str) -> IrExpr {
        IrExpr::Call {
            func: "getVar".to_string(),
            args: vec![IrExpr::Str(var.to_string(), StrStyle::DoubleQuoted)],
        }
    }

    fn echo(var: &str) -> IrStmt {
        IrStmt::Expr(IrExpr::Call {
            func: "builtin".to_string(),
            args: vec![
                IrExpr::Str("echo".to_string(), StrStyle::DoubleQuoted),
                IrExpr::Array(vec![get(var)]),
            ],
        })
    }

    /// The request's own repro — `blk=""; i=0; while …; done; echo "$blk"` —
    /// must be recognized. Every shape here is the one the REAL A1 carries:
    /// the init is an `Interpolate` of literals (not a bare `Str`), the
    /// self-read is `getVar("blk")` (not `Var`), the init is not adjacent to
    /// the loop, and the post-loop read is another `getVar`.
    #[test]
    fn recognizes_canonical_accumulator() {
        let init = assign(
            "blk",
            IrExpr::Interpolate(vec![InterpPart::Lit(String::new())]),
        );
        let i_init = assign("i", IrExpr::Str("0".into(), StrStyle::DoubleQuoted));
        let body = vec![
            assign(
                "blk",
                IrExpr::Interpolate(vec![
                    InterpPart::Expr(Box::new(get("blk"))),
                    InterpPart::Lit(" x ".into()),
                    InterpPart::Expr(Box::new(get("i"))),
                ]),
            ),
            assign("i", IrExpr::Str("1".into(), StrStyle::DoubleQuoted)),
        ];
        let mut stmts = vec![
            init,
            i_init,
            IrStmt::While {
                cond: IrExpr::Bool(true),
                body,
            },
            echo("blk"),
        ];
        transform(&mut stmts);
        let acc = accumulators();
        assert_eq!(
            acc,
            vec![Accumulator {
                var: "blk".to_string(),
                loop_idx: 2,
                init_idx: 0,
            }],
            "canonical self-append accumulator must be recognized"
        );
    }

    /// A mid-loop read observes the growing string, so the verdict must be
    /// refused (a deferred join would return a different value).
    #[test]
    fn refuses_mid_loop_read() {
        let init = assign(
            "blk",
            IrExpr::Interpolate(vec![InterpPart::Lit(String::new())]),
        );
        let body = vec![
            echo("blk"),
            assign(
                "blk",
                IrExpr::Interpolate(vec![
                    InterpPart::Expr(Box::new(get("blk"))),
                    InterpPart::Lit("x".into()),
                ]),
            ),
        ];
        let mut stmts = vec![
            init,
            IrStmt::While {
                cond: IrExpr::Bool(true),
                body,
            },
            echo("blk"),
        ];
        transform(&mut stmts);
        assert!(
            accumulators().is_empty(),
            "a mid-loop read must refuse the verdict"
        );
    }

    /// A read in the loop HEADER observes the growing value just like a
    /// body read, so it must refuse the verdict.
    #[test]
    fn refuses_loop_condition_read() {
        let init = assign(
            "blk",
            IrExpr::Interpolate(vec![InterpPart::Lit(String::new())]),
        );
        let body = vec![assign(
            "blk",
            IrExpr::Interpolate(vec![
                InterpPart::Expr(Box::new(get("blk"))),
                InterpPart::Lit("x".into()),
            ]),
        )];
        let mut stmts = vec![
            init,
            IrStmt::While {
                cond: IrExpr::Call {
                    func: "test".to_string(),
                    args: vec![IrExpr::Str("-n $blk".into(), StrStyle::DoubleQuoted)],
                },
                body,
            },
            echo("blk"),
        ];
        transform(&mut stmts);
        assert!(
            accumulators().is_empty(),
            "a loop-condition read must refuse the verdict"
        );
    }

    /// Find a statement by shape: `Assign` whose single target is `target`
    /// and whose expr is a call to `func` (searching nested loop bodies).
    fn has_call(stmts: &[IrStmt], target: &str, func: &str) -> bool {
        stmts.iter().any(|s| match s {
            IrStmt::Assign { targets, expr, .. }
                if targets.len() == 1 && targets[0].var == target =>
            {
                matches!(expr, IrExpr::Call { func: f, .. } if f == func)
            }
            IrStmt::While { body, .. } | IrStmt::For { body, .. } => {
                has_call(body, target, func)
            }
            IrStmt::If { then, else_, .. } => {
                has_call(then, target, func) || has_call(else_, target, func)
            }
            _ => false,
        })
    }

    /// The verdict's read walks used to have `_ => {}` arms: no
    /// `IrExpr::Arith` arm, so `n=$(( tsv + 0 ))` was invisible, and no
    /// Redirect/Block/Subshell/Pipeline/Function/Case arms. A mid-loop read
    /// of the accumulator means the join-at-read lowering would change what
    /// the rest of the body sees, so the verdict must refuse.
    #[test]
    fn an_arith_read_of_the_accumulator_refuses_the_verdict() {
        let body = vec![
            assign(
                "tsv",
                IrExpr::Interpolate(vec![
                    InterpPart::Expr(Box::new(get("tsv"))),
                    InterpPart::Expr(Box::new(get("x"))),
                ]),
            ),
            assign("n", IrExpr::Arith(Box::new(ArithAst::Var("tsv".into())), None)),
        ];
        assert!(body_reads_var_nonleading(&body, "tsv"), "arith read is a mid-loop read");
        let mut stmts = vec![
            assign("tsv", IrExpr::Str(String::new(), StrStyle::DoubleQuoted)),
            IrStmt::While { cond: IrExpr::Bool(true), body },
            echo("tsv"),
        ];
        transform(&mut stmts);
        assert!(accumulators().is_empty(), "the arith read must refuse the verdict");
    }

    /// The control: the same program WITHOUT the arith read still fires, so
    /// the test above fails for the right reason.
    #[test]
    fn the_same_loop_without_the_arith_read_still_fires() {
        let body = vec![assign(
            "tsv",
            IrExpr::Interpolate(vec![
                InterpPart::Expr(Box::new(get("tsv"))),
                InterpPart::Expr(Box::new(get("x"))),
            ]),
        )];
        let mut stmts = vec![
            assign("tsv", IrExpr::Str(String::new(), StrStyle::DoubleQuoted)),
            IrStmt::While { cond: IrExpr::Bool(true), body },
            echo("tsv"),
        ];
        transform(&mut stmts);
        assert_eq!(accumulators().len(), 1, "the control program is an accumulator");
    }

    /// `(( tsv++ ))` is a WRITE through the arith path, so the body's write
    /// surface is no longer "self-appends only".
    #[test]
    fn an_arith_write_through_incdec_refuses_the_body() {
        let body = vec![
            assign(
                "tsv",
                IrExpr::Interpolate(vec![
                    InterpPart::Expr(Box::new(get("tsv"))),
                    InterpPart::Expr(Box::new(get("x"))),
                ]),
            ),
            IrStmt::Expr(IrExpr::Arith(Box::new(ArithAst::IncDec {
                var: "tsv".into(),
                delta: 1,
                prefix: false,
            }), None)),
        ];
        assert!(self_append_vars(&body).is_empty(), "((tsv++)) is a second write");
    }

    /// A read hidden in a redirect target, a subshell, a block, a background
    /// job, a pipeline stage, a case clause/pattern, a function body or a
    /// for-body is still a read.
    #[test]
    fn carriers_do_not_hide_reads() {
        let carriers: Vec<IrStmt> = vec![
            IrStmt::Redirect {
                inner: vec![echo("tsv")],
                redirects: vec![crate::ir::IrRedirect {
                    fd: Some(1),
                    mode: "w".into(),
                    target: get("tsv"),
                    interpolate: false,
                }],
            },
            IrStmt::Subshell(vec![echo("tsv")]),
            IrStmt::Block(vec![echo("tsv")]),
            IrStmt::Background(vec![echo("tsv")]),
            IrStmt::Pipeline { stages: vec![vec![echo("tsv")]], last_output: None, capture: None, cmd_str: None },
            IrStmt::Function { name: "f".into(), params: vec![], body: vec![echo("tsv")], named_blocks: vec![] },
            IrStmt::For { var: "i".into(), iter: IrExpr::Int(1), body: vec![echo("tsv")] },
            IrStmt::Case {
                discriminant: IrExpr::Str("a".into(), StrStyle::DoubleQuoted),
                clauses: vec![crate::ir::IrCaseClause { patterns: vec!["$tsv".into()], body: vec![] }],
            },
        ];
        for c in &carriers {
            let mut found = false;
            read_walk(c, "tsv", &mut found);
            assert!(found, "carrier hid the read: {c:?}");
        }
    }

    /// `continue` skips the rest of the iteration; it must not refuse the
    /// body (it is not a write surface).
    #[test]
    fn continue_does_not_refuse_the_body() {
        let body = vec![
            IrStmt::If {
                cond: IrExpr::Bool(true),
                then: vec![IrStmt::Continue],
                elsifs: vec![],
                else_: vec![],
            },
            assign(
                "tsv",
                IrExpr::Interpolate(vec![
                    InterpPart::Expr(Box::new(get("tsv"))),
                    InterpPart::Expr(Box::new(get("x"))),
                ]),
            ),
        ];
        assert_eq!(self_append_vars(&body), vec!["tsv".to_string()]);
    }

    /// The canonical shape lowers to `setArray` (chunk init) + a body
    /// `setArrayAppend` + ONE post-loop `concatItems` materialization, and
    /// leaves no self-append assignment behind.
    #[test]
    fn lowers_self_append_to_chunks() {
        crate::transforms::set_target(Some("js"));
        let init = assign(
            "blk",
            IrExpr::Interpolate(vec![InterpPart::Lit(String::new())]),
        );
        let i_init = assign("i", IrExpr::Str("0".into(), StrStyle::DoubleQuoted));
        let loop_body = vec![
            assign(
                "blk",
                IrExpr::Interpolate(vec![
                    InterpPart::Expr(Box::new(get("blk"))),
                    InterpPart::Lit(" x ".into()),
                    InterpPart::Expr(Box::new(get("i"))),
                ]),
            ),
            assign("i", IrExpr::Str("1".into(), StrStyle::DoubleQuoted)),
        ];
        let mut stmts = vec![
            init,
            i_init,
            IrStmt::While {
                cond: IrExpr::Bool(true),
                body: loop_body,
            },
            echo("blk"),
        ];
        assert!(transform(&mut stmts), "the lowering must report a change");
        assert!(
            has_call(&stmts, "__acc_blk", "setArray"),
            "chunk init after the v init: {stmts:?}"
        );
        assert!(
            has_call(&stmts, "__acc_blk", "setArrayAppend"),
            "the self-append becomes a chunk push: {stmts:?}"
        );
        assert!(
            has_call(&stmts, "blk", "concatItems"),
            "one post-loop materialization: {stmts:?}"
        );
        // The materialization must sit AFTER the loop, not before it.
        let loop_at = stmts
            .iter()
            .position(|s| matches!(s, IrStmt::While { .. }))
            .expect("loop kept");
        let mat_at = stmts
            .iter()
            .position(|s| match s {
                IrStmt::Assign { targets, expr, .. } => {
                    targets.len() == 1
                        && targets[0].var == "blk"
                        && matches!(expr, IrExpr::Call { func, .. } if func == "concatItems")
                }
                _ => false,
            })
            .expect("materialization emitted");
        assert!(mat_at > loop_at, "materialization must follow the loop");
        // The growing-template assignment must be gone.
        assert!(
            !stmts.iter().any(|s| match s {
                IrStmt::Assign { targets, expr, .. } =>
                    targets.iter().any(|t| t.var == "blk") && is_self_append("blk", expr),
                _ => false,
            }),
            "no self-append assignment survives: {stmts:?}"
        );
        crate::transforms::set_target(None);
    }

    /// Recursively: does any self-append of `var` survive in this tree?
    fn any_self_append(stmts: &[IrStmt], var: &str) -> bool {
        stmts.iter().any(|s| match s {
            IrStmt::Assign { targets, expr, .. } =>
                targets.iter().any(|t| t.var == var) && is_self_append(var, expr),
            IrStmt::While { body, .. } | IrStmt::For { body, .. } => any_self_append(body, var),
            IrStmt::If { then, elsifs, else_, .. } => {
                any_self_append(then, var)
                    || elsifs.iter().any(|(_, b)| any_self_append(b, var))
                    || any_self_append(else_, var)
            }
            _ => false,
        })
    }

    fn append(var: &str, seg: &str) -> IrStmt {
        assign(
            var,
            IrExpr::Interpolate(vec![
                InterpPart::Expr(Box::new(get(var))),
                InterpPart::Lit(seg.to_string()),
            ]),
        )
    }

    /// A self-append nested in an `if` branch is refused: the structural
    /// lowering rewrites only the loop body's TOP-LEVEL appends, and
    /// `body_reads_var_nonleading` sees the nested append's own leading read.
    /// The dangerous pair is (accepted AND not rewritten) — the acceptance
    /// side is the load-bearing one, so it must be empty.
    #[test]
    fn a_nested_self_append_refuses_the_verdict() {
        let init = assign(
            "blk",
            IrExpr::Interpolate(vec![InterpPart::Lit(String::new())]),
        );
        let body = vec![
            IrStmt::If {
                cond: get("c"),
                then: vec![append("blk", "A")],
                elsifs: vec![],
                else_: vec![],
            },
            append("blk", "B"),
        ];
        let stmts = vec![
            init,
            IrStmt::While { cond: IrExpr::Bool(true), body },
            echo("blk"),
        ];
        assert!(
            analyze(&stmts).is_empty(),
            "a nested self-append must refuse the verdict (the lowering cannot rewrite it)"
        );
    }

    /// `analyze` exempts a self-append from the mid-loop-read check whenever
    /// the assignment has a target named `var`, but `lower` only rewrites an
    /// assignment with EXACTLY ONE target and no indices. An
    /// exempted-but-unrewritten append keeps re-concatenating `v`, and the
    /// single post-loop `concatItems` then overwrites that work — the segment
    /// is dropped. So the exemption must use the lowering's exact predicate.
    #[test]
    fn a_multi_target_self_append_refuses_the_verdict() {
        let init = assign(
            "blk",
            IrExpr::Interpolate(vec![InterpPart::Lit(String::new())]),
        );
        let target = |var: &str| AssignTarget {
            var: var.to_string(),
            sigil: None,
            indices: vec![],
        };
        let multi = IrStmt::Assign {
            targets: vec![target("blk"), target("w")],
            expr: IrExpr::Interpolate(vec![
                InterpPart::Expr(Box::new(get("blk"))),
                InterpPart::Lit("A".into()),
            ]),
            asm: None,
        };
        let stmts = vec![
            init,
            IrStmt::While { cond: IrExpr::Bool(true), body: vec![multi, append("blk", "B")] },
            echo("blk"),
        ];
        assert!(
            analyze(&stmts).is_empty(),
            "a multi-target self-append must refuse the verdict (the lowering skips it)"
        );
    }

    /// An INDEXED target (`v[i]="$v$x"`) writes the array `v`, not the scalar
    /// the chunk array stands in for; the exemption must not treat it as a
    /// rewritable append (the lowering requires empty indices).
    #[test]
    fn an_indexed_self_append_refuses_the_verdict() {
        let init = assign(
            "blk",
            IrExpr::Interpolate(vec![InterpPart::Lit(String::new())]),
        );
        let indexed = IrStmt::Assign {
            targets: vec![AssignTarget {
                var: "blk".to_string(),
                sigil: None,
                indices: vec![IrExpr::Int(0)],
            }],
            expr: IrExpr::Interpolate(vec![
                InterpPart::Expr(Box::new(get("blk"))),
                InterpPart::Lit("A".into()),
            ]),
            asm: None,
        };
        let stmts = vec![
            init,
            IrStmt::While { cond: IrExpr::Bool(true), body: vec![indexed, append("blk", "B")] },
            echo("blk"),
        ];
        assert!(
            analyze(&stmts).is_empty(),
            "an indexed self-append must refuse the verdict (the lowering skips it)"
        );
    }

    /// The literal text of a segment expression (the shapes the lowering
    /// leaves behind: `Str`, or an `Interpolate` of literals).
    fn seg_text(e: &IrExpr) -> Option<String> {
        match e {
            IrExpr::Str(t, _) => Some(t.clone()),
            IrExpr::Interpolate(parts) => {
                let mut out = String::new();
                for p in parts {
                    match p {
                        InterpPart::Lit(t) => out.push_str(t),
                        InterpPart::Expr(_) => return None,
                    }
                }
                Some(out)
            }
            _ => None,
        }
    }

    /// Concatenate every chunk the lowered program pushes, in PROGRAM ORDER
    /// (the seed's `setArray` items then each `setArrayAppend`), descending
    /// into loop bodies.
    fn lowered_chunks(stmts: &[IrStmt]) -> Option<String> {
        let mut out = String::new();
        for s in stmts {
            match s {
                IrStmt::Assign { expr: IrExpr::Call { func, args }, .. }
                    if func == "setArray" || func == "setArrayAppend" =>
                {
                    match args.get(1) {
                        Some(IrExpr::Array(items)) => {
                            for i in items {
                                out.push_str(&seg_text(i)?);
                            }
                        }
                        _ => return None,
                    }
                }
                IrStmt::While { body, .. } | IrStmt::For { body, .. } => {
                    out.push_str(&lowered_chunks(body)?);
                }
                _ => {}
            }
        }
        Some(out)
    }

    /// The reference semantics of the accepted shape: `init` followed by each
    /// self-append's trailing parts, in order. This is what the deferred
    /// chunk array must reproduce (associativity of concatenation, on the real
    /// transform output rather than on the model).
    #[test]
    fn the_lowered_chunks_concatenate_to_the_eager_concatenation() {
        let cases: Vec<(&str, Vec<&str>)> = vec![
            ("", vec!["A", "B"]),
            ("pre", vec!["-x-"]),
            ("<", vec!["a\n", "b", ">"]),
            ("", vec!["one"]),
        ];
        for (init, segs) in cases {
            let mut body: Vec<IrStmt> = segs.iter().map(|seg| append("blk", seg)).collect();
            body.push(assign("i", get("i"))); // a non-append statement in the loop
            let mut stmts = vec![
                assign(
                    "blk",
                    IrExpr::Interpolate(vec![InterpPart::Lit(init.to_string())]),
                ),
                IrStmt::While { cond: IrExpr::Bool(true), body },
                echo("blk"),
            ];
            let accs = analyze(&stmts);
            assert_eq!(accs.len(), 1, "shape accepted: {init:?} {segs:?}");
            let eager: String = init.to_string() + &segs.concat();
            assert!(lower(&mut stmts, &accs), "lowering fires: {init:?} {segs:?}");
            assert_eq!(
                lowered_chunks(&stmts),
                Some(eager.clone()),
                "the chunks concatenate to the eager concatenation: {init:?} {segs:?} in {stmts:?}"
            );
            // and the join assigns exactly that text to the accumulator
            let mat = stmts.iter().find_map(|s| match s {
                IrStmt::Assign { targets, expr: IrExpr::Call { func, .. }, .. }
                    if targets.len() == 1
                        && targets[0].var == "blk"
                        && func == "concatItems" =>
                {
                    Some(())
                }
                _ => None,
            });
            assert!(mat.is_some(), "one materialization per accumulator");
        }
    }

    /// A NON-JS renderer keeps the analysis verdict but never sees the
    /// chunk lowering (its `concatItems` op has no arm).
    #[test]
    fn does_not_lower_for_perl() {
        crate::transforms::set_target(Some("perl"));
        let init = assign(
            "blk",
            IrExpr::Interpolate(vec![InterpPart::Lit(String::new())]),
        );
        let body = vec![assign(
            "blk",
            IrExpr::Interpolate(vec![
                InterpPart::Expr(Box::new(get("blk"))),
                InterpPart::Lit("x".into()),
            ]),
        )];
        let mut stmts = vec![
            init,
            IrStmt::While {
                cond: IrExpr::Bool(true),
                body,
            },
            echo("blk"),
        ];
        let before = format!("{stmts:?}");
        assert!(!transform(&mut stmts), "perl target must not lower");
        assert_eq!(format!("{stmts:?}"), before, "perl shape is unchanged");
        assert_eq!(accumulators().len(), 1, "the verdict still fires");
        crate::transforms::set_target(None);
    }

    /// A non-literal re-init before the loop poisons the verdict.
    #[test]
    fn refuses_nonliteral_init() {
        let body = vec![assign(
            "blk",
            IrExpr::Interpolate(vec![
                InterpPart::Expr(Box::new(get("blk"))),
                InterpPart::Lit("x".into()),
            ]),
        )];
        let mut stmts = vec![
            assign("blk", get("seed")),
            IrStmt::While {
                cond: IrExpr::Bool(true),
                body,
            },
            echo("blk"),
        ];
        transform(&mut stmts);
        assert!(accumulators().is_empty(), "non-literal init must refuse");
    }

    fn seam_expr(func: &str, name: &str) -> IrExpr {
        IrExpr::Call {
            func: func.to_string(),
            args: vec![IrExpr::Str(name.to_string(), StrStyle::DoubleQuoted)],
        }
    }

    #[test]
    fn addr_of_and_mem_calls_are_reads_of_the_accumulator() {
        let mut found = false;
        expr_read_walk(&seam_expr("addrOf", "blk"), "blk", &mut found);
        assert!(found, "addrOf(\"blk\") must read blk");

        for func in [
            "addrOf", "memLoad", "memStore", "memAdvance", "memFree", "memTest",
            "arrayStore",
        ] {
            for raw in ["blk", "blk.tail", "blk[0]"] {
                let mut found = false;
                expr_read_walk(&seam_expr(func, raw), "blk", &mut found);
                assert!(found, "{func}({raw:?}) must read blk");
            }
            let mut found = false;
            expr_read_walk(&seam_expr(func, "other"), "blk", &mut found);
            assert!(!found, "{func}(\"other\") must not read blk");
        }
    }

    #[test]
    fn body_mid_loop_seam_read_blocks_verdict() {
        let body = vec![
            append("blk", "x"),
            IrStmt::Return(Some(seam_expr("memLoad", "blk"))),
        ];
        assert!(
            body_reads_var_nonleading(&body, "blk"),
            "a mid-loop memLoad(\"blk\") must count as a non-leading read"
        );
    }
}
