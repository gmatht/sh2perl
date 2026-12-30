//! hud-threadable — find functions that are PURE HUD PRODUCERS, i.e. whose
//! whole body is HUD-layer emissions plus computation over their own
//! arguments and function-private temporaries. These are the candidates a
//! renderer may move onto a worker thread that fills a double-buffered HUD
//! record list instead of drawing on the main thread.
//!
//! ## Need
//! MIMEcroft-style scripts spend most of a frame in the HUD (measured
//! ~76–85 ms/frame, ~90% of the frame, see `mimecroft-speedup.md`). The HUD
//! is a batch of `fb_*` primitives over data the main thread has already
//! computed (`fb_rect`, `fb_overlay`, `fb_cell_fill`, `fb_draw_char_5x3`,
//! the quad/span forms, …). A function that only turns its arguments into
//! HUD records can be produced concurrently with the world render, provided
//! it reads no live world state and writes nothing the world reads.
//!
//! The question this pass answers is exactly the one a human cannot
//! answer reliably: *is this function only a HUD producer?* In bash every
//! assignment is global, so an innocent-looking helper such as MIMEcroft's
//! `draw_char` clobbers `dpx`/`dpy` — variables the world render also reads
//! — and is therefore NOT safe to run concurrently. The pass refuses it
//! and says why.
//!
//! ## The classes
//! ```text
//! HudOnly    — the body emits at least one HUD primitive (directly or
//!              through a HudOnly callee), every exec command is a HUD
//!              primitive or a classified callee, every read resolves to a
//!              function parameter or a name the function itself writes,
//!              and every name it writes is read/written ONLY inside that
//!              function (no shared temporaries). Only assignments,
//!              declarations, expression statements, `if`/`for`/`while`/
//!              `case`/block/return/break/continue over such values.
//! PureHelper — no HUD emission and no commands at all: pure computation
//!              over parameters and private temporaries. A HudOnly function
//!              may call these (glyph lookup, formatting helpers).
//! Refused    — everything else, with the reasons (shared writes, live
//!              state reads, world/`fb_present` commands, output,
//!              redirections, subprocesses, …).
//! ```
//!
//! ## Refuse > guess
//! The checks are deliberately structural and conservative. A function is
//! only HudOnly when EVERY read and write is provably local. A loop with an
//! argument-derived bound is fine; a loop over a global array is not. A
//! call to an unclassified function is a refusal, not an assumption.
//!
//! ## Emission
//! Analysis is independent of emission. The C renderer consults
//! [`is_hud_only`] (or the pure [`analyze`] result) and, only under the
//! explicit `SH2_HUD_THREAD=1` opt-in, wraps a call to such a function in
//! the runtime's double-buffered HUD record cycle:
//!
//! ```c
//! ({ fb_hud_acquire(); fb_hud_back(); (void)(<call>); fb_hud_commit();
//!    _sh_rc == 0; })
//! ```
//!
//! `fb_hud_acquire` folds the previous committed set, `fb_hud_back` opens
//! a fresh back set, and `fb_hud_commit` publishes the producer's set as
//! complete — the producer/consumer split the fbdev header documents. The
//! three runtime entries are themselves no-ops unless the runtime's
//! `SH2_FB_HUD_THREAD` is set, so the transpiler flag alone changes only
//! the generated C (and that only when the C target renders). With
//! `SH2_HUD_THREAD` unset the emitted C is byte-identical to today's.
//!
//! Calls from INSIDE another HUD-only function are not wrapped again: the
//! emissions land in the same back set, which is what nesting means.
//!
//! ## Scope
//! Analysis-only. `transform` computes + caches verdicts and returns
//! `false`; it never mutates the tree.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Mutex;

use crate::ir::{ArithAst, IrExpr, IrStmt};

/// The HUD primitives this pass recognises as HUD-LAYER emissions.
///
/// These are `fb_*` device calls that paint the 2D HUD. World/scene
/// primitives (`fb_blocks`, `fb_world`, `fb_tris`, `fb_texture`, …) and the
/// frame boundary (`fb_present`, `fb_frame`) are deliberately absent: a
/// function that emits one of those is not a pure HUD producer. `fb_text`
/// is included by contract even though the current fbdev header spells its
/// glyph entry as `fb_draw_char_5x3`; an unknown name here only ever
/// REFUSES a caller, never wrongly accepts one.
pub const HUD_PRIMS: &[&str] = &[
    "fb_rect",
    "fb_text",
    "fb_text_ex",
    "fb_cell_fill",
    "fb_draw_char_5x3",
    "fb_overlay",
    "fb_overlay_flash",
    "fb_quad_fill",
    "fb_rot_quad_fill",
    "fb_span",
    "fb_blend_px",
];

/// Builtins that compute a value without emitting, spawning, or touching
/// program state. A HudOnly/PureHelper body may call these freely.
const PURE_BUILTINS: &[&str] = &[
    "getVar",
    "param",
    "split",
    "test",
    "arrayIndex",
    "arrayItems",
    "arrayKeys",
    "arrayLen",
    "len",
    "join",
    "min",
    "max",
    "sum",
    "sortedIntJoin",
    "ternary",
    "arith",
    "strHasPrefix",
    "strHasSuffix",
    "contains",
];

/// Builtins whose FIRST string argument names an array/hash they read.
const CONTAINER_READERS: &[&str] = &[
    "arrayIndex",
    "arrayItems",
    "arrayKeys",
    "arrayLen",
    "len",
    "join",
    "min",
    "max",
    "sum",
    "sortedIntJoin",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HudVerdict {
    /// A pure HUD producer: safe to record on a worker HUD buffer.
    HudOnly,
    /// No emission, no commands: pure computation a HudOnly fn may call.
    PureHelper,
    /// Not a pure HUD producer. The strings are the reasons, in walk order.
    Refused(Vec<String>),
}

impl HudVerdict {
    pub fn is_hud_only(&self) -> bool {
        matches!(self, HudVerdict::HudOnly)
    }
}

/// Pure, side-effect-free analysis entry point: classify every top-level
/// function. Sorted by name for a deterministic report.
pub fn analyze(stmts: &[IrStmt]) -> Vec<(String, HudVerdict)> {
    let mut bodies: BTreeMap<String, Vec<IrStmt>> = BTreeMap::new();
    collect_functions(stmts, &mut bodies);
    if bodies.is_empty() {
        return Vec::new();
    }
    let mut facts: BTreeMap<String, Facts> = bodies
        .iter()
        .map(|(name, body)| (name.clone(), Facts::of(body)))
        .collect();
    // A value-position call to a name that is not a defined function is a
    // builtin this pass does not model — refuse it rather than treating it
    // as a callee the fixpoint can never classify.
    for f in facts.values_mut() {
        let unknown: Vec<String> = f
            .callees
            .iter()
            .filter(|c| !bodies.contains_key(*c))
            .cloned()
            .collect();
        for c in unknown {
            f.callees.remove(&c);
            f.bad_calls.insert(c);
        }
    }
    // Program-wide read/write census: a name is SHARED when anything
    // outside the function reads it, or any other function writes it.
    let mut reads_by_fn: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut writes_by_fn: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (name, f) in &facts {
        reads_by_fn.insert(name.clone(), f.reads.clone());
        writes_by_fn.insert(name.clone(), f.writes.clone());
    }
    // Top-level statements are their own "function" for the census.
    let mut outer = Facts::default();
    outer.walk_stmts(stmts, 0);
    reads_by_fn.insert("<top>".into(), outer.reads.clone());
    writes_by_fn.insert("<top>".into(), outer.writes.clone());

    let mut verdicts: BTreeMap<String, HudVerdict> = BTreeMap::new();
    // Pure-helper fixpoint (no emission at all).
    let mut helpers: BTreeSet<String> = BTreeSet::new();
    loop {
        let mut changed = false;
        for (name, f) in &facts {
            if helpers.contains(name) || f.hud_emits > 0 || !f.cmds.is_empty() {
                continue;
            }
            if !f.reasons(false, name, &writes_by_fn, &reads_by_fn, &BTreeSet::new(), &BTreeSet::new()).is_empty() {
                continue;
            }
            if f.callees.iter().all(|c| helpers.contains(c)) {
                helpers.insert(name.clone());
                changed = true;
            }        }
        if !changed {
            break;
        }
    }
    // HUD-producer fixpoint (at least one emission, direct or via a callee).
    let mut hud: BTreeSet<String> = BTreeSet::new();
    loop {
        let mut changed = false;
        for (name, f) in &facts {
            if hud.contains(name) || helpers.contains(name) {
                continue;
            }
            let emits = f.hud_emits > 0 || f.callees.iter().any(|c| hud.contains(c));
            if !emits {
                continue;
            }
            if !f
                .reasons(true, name, &writes_by_fn, &reads_by_fn, &hud, &helpers)
                .is_empty()
            {
                continue;
            }
            hud.insert(name.clone());
            changed = true;
        }
        if !changed {
            break;
        }
    }

    for name in facts.keys() {
        if hud.contains(name) {
            verdicts.insert(name.clone(), HudVerdict::HudOnly);
        } else if helpers.contains(name) {
            verdicts.insert(name.clone(), HudVerdict::PureHelper);
        } else {
            let f = &facts[name];
            let reasons = f.reasons(
                true,
                name,
                &writes_by_fn,
                &reads_by_fn,
                &hud,
                &helpers,
            );
            verdicts.insert(name.clone(), HudVerdict::Refused(reasons));
        }
    }
    verdicts.into_iter().collect()
}

/// The HudOnly names only — the renderer-facing convenience.
pub fn hud_only_names(stmts: &[IrStmt]) -> BTreeSet<String> {
    analyze(stmts)
        .into_iter()
        .filter(|(_, v)| v.is_hud_only())
        .map(|(n, _)| n)
        .collect()
}

fn collect_functions(stmts: &[IrStmt], out: &mut BTreeMap<String, Vec<IrStmt>>) {
    for st in stmts {
        match st {
            IrStmt::Function { name, body, .. } => {
                out.insert(name.clone(), body.clone());
            }
            IrStmt::If { then, elsifs, else_, .. } => {
                collect_functions(then, out);
                for (_, b) in elsifs {
                    collect_functions(b, out);
                }
                collect_functions(else_, out);
            }
            IrStmt::For { body, .. }
            | IrStmt::While { body, .. }
            | IrStmt::ForInit { body, .. }
            | IrStmt::DoWhile { body, .. }
            | IrStmt::Block(body)
            | IrStmt::Subshell(body)
            | IrStmt::Background(body) => collect_functions(body, out),
            IrStmt::Case { clauses, .. } => {
                for c in clauses {
                    collect_functions(&c.body, out);
                }
            }
            _ => {}
        }
    }
}

#[derive(Debug, Default)]
struct Facts {
    reads: BTreeSet<String>,
    writes: BTreeSet<String>,
    /// exec command names (a user-function call also appears here)
    cmds: BTreeSet<String>,
    /// Called user functions that are NOT exec commands (value calls).
    callees: BTreeSet<String>,
    /// Non-pure builtins called as expressions.
    bad_calls: BTreeSet<String>,
    hud_emits: usize,
    /// Set when a statement kind / expression cannot be a HUD producer.
    blockers: BTreeSet<String>,
}

impl Facts {
    fn of(body: &[IrStmt]) -> Facts {
        let mut f = Facts::default();
        f.walk_stmts(body, 0);
        f
    }

    fn block(&mut self, why: impl Into<String>) {
        self.blockers.insert(why.into());
    }

    fn walk_stmts(&mut self, stmts: &[IrStmt], depth: usize) {
        for st in stmts {
            self.walk_stmt(st, depth);
        }
    }

    fn walk_stmt(&mut self, st: &IrStmt, depth: usize) {
        match st {
            IrStmt::Assign { targets, expr, .. } => {
                for t in targets {
                    self.writes.insert(t.var.clone());
                    for i in &t.indices {
                        self.walk_expr(i);
                    }
                }
                self.walk_expr(expr);
            }
            IrStmt::Declare { vars, init, .. } => {
                for d in vars {
                    self.writes.insert(d.name.clone());
                }
                if let Some(i) = init {
                    self.walk_expr(i);
                }
            }
            IrStmt::DeclareArray { var, elements, .. } => {
                self.writes.insert(var.clone());
                for e in elements {
                    self.walk_expr(e);
                }
            }
            IrStmt::Expr(e) => self.walk_expr(e),
            IrStmt::If { cond, then, elsifs, else_, .. } => {
                self.walk_expr(cond);
                self.walk_stmts(then, depth);
                for (c, b) in elsifs {
                    self.walk_expr(c);
                    self.walk_stmts(b, depth);
                }
                self.walk_stmts(else_, depth);
            }
            IrStmt::For { var, iter, body } => {
                self.writes.insert(var.clone());
                self.walk_expr(iter);
                self.walk_stmts(body, depth + 1);
            }
            IrStmt::ForInit { init, cond, step, body } => {
                self.walk_stmts(init, depth);
                self.walk_expr(cond);
                self.walk_stmts(step, depth);
                self.walk_stmts(body, depth + 1);
            }
            IrStmt::While { cond, body } => {
                self.walk_expr(cond);
                self.walk_stmts(body, depth + 1);
            }
            IrStmt::DoWhile { body, cond, .. } => {
                self.walk_stmts(body, depth + 1);
                self.walk_expr(cond);
            }
            IrStmt::Block(body) => self.walk_stmts(body, depth),
            IrStmt::Case { discriminant, clauses } => {
                self.walk_expr(discriminant);
                for c in clauses {
                    self.walk_stmts(&c.body, depth);
                }
            }
            IrStmt::Return(v) => {
                if let Some(v) = v {
                    self.walk_expr(v);
                }
            }
            IrStmt::Continue | IrStmt::Break => {}
            IrStmt::Exec { cmd, args, capture, redirects, env } => {
                if capture.is_some() {
                    self.block("captures command output");
                }
                if !redirects.is_empty() {
                    self.block("uses a redirection");
                }
                if !env.is_empty() {
                    self.block("sets a command environment");
                }
                let name = static_name(cmd);
                if let Some(n) = &name {
                    self.cmds.insert(n.clone());
                    if HUD_PRIMS.contains(&n.as_str()) {
                        self.hud_emits += 1;
                    }
                } else {
                    self.block("executes a computed command");
                }
                for a in args {
                    self.walk_expr(a);
                }
            }
            IrStmt::Output { value, .. } => {
                self.block("writes to stdout");
                self.walk_expr(value);
            }
            // Everything else is a refusal: file writes, pipelines,
            // subshells, background jobs, exits, dies, raw text, nested
            // functions, labels/goto, …
            other => {
                self.block(format!("uses {}", stmt_kind(other)));
            }
        }
    }

    fn walk_expr(&mut self, e: &IrExpr) {
        match e {
            IrExpr::Int(_) | IrExpr::Str(..) | IrExpr::Bool(_) | IrExpr::Range { .. }
            | IrExpr::Regex { .. } => {}
            IrExpr::Var(n, _) | IrExpr::Ident(n) => {
                self.reads.insert(n.clone());
            }
            IrExpr::Index { var, key } => {
                self.reads.insert(var.clone());
                self.walk_expr(key);
            }
            IrExpr::BinOp { lhs, rhs, .. } => {
                self.walk_expr(lhs);
                self.walk_expr(rhs);
            }
            IrExpr::Ternary { cond, then, else_, .. } => {
                self.walk_expr(cond);
                self.walk_expr(then);
                self.walk_expr(else_);
            }
            IrExpr::DefinedOr { expr, default } => {
                self.walk_expr(expr);
                self.walk_expr(default);
            }
            IrExpr::Interpolate(parts) => {
                for p in parts {
                    if let crate::ir::InterpPart::Expr(x) = p {
                        self.walk_expr(x);
                    }
                }
            }
            IrExpr::Array(items) => {
                for i in items {
                    self.walk_expr(i);
                }
            }
            IrExpr::Object(pairs) => {
                for (_, v) in pairs {
                    self.walk_expr(v);
                }
            }
            IrExpr::Call { func, args } => {
                if func == "exec" {
                    // Expression-position command (capture form or plain
                    // call). Only a bare user-function/primitive call is
                    // acceptable; anything with a capture shape is not.
                    if let Some(n) = args.first().and_then(static_name) {
                        self.cmds.insert(n.clone());
                        if HUD_PRIMS.contains(&n.as_str()) {
                            self.hud_emits += 1;
                        }
                    } else {
                        self.block("executes a computed command");
                    }
                    for a in args.iter().skip(1) {
                        self.walk_expr(a);
                    }
                    return;
                }
                if PURE_BUILTINS.contains(&func.as_str()) {
                    if CONTAINER_READERS.contains(&func.as_str()) {
                        if let Some(n) = args.first().and_then(|a| match a {
                            IrExpr::Str(s, _) => Some(s.clone()),
                            _ => None,
                        }) {
                            self.reads.insert(n);
                        }
                    }
                    // `getVar("1")`/`param(...)` read a positional parameter;
                    // a named read is a real variable read.
                    if func == "getVar" {
                        if let Some(IrExpr::Str(n, _)) = args.first() {
                            if !is_positional(n) {
                                self.reads.insert(n.clone());
                            }
                        }
                    } else if func == "param" {
                        if let Some(IrExpr::Str(n, _)) = args.get(1) {
                            if !is_positional(n) {
                                self.reads.insert(n.clone());
                            }
                        }
                    }
                    for a in args {
                        self.walk_expr(a);
                    }
                    return;
                }
                if is_defined_fn_name(func) {
                    self.callees.insert(func.clone());
                    for a in args {
                        self.walk_expr(a);
                    }
                    return;
                }
                self.bad_calls.insert(func.clone());
                for a in args {
                    self.walk_expr(a);
                }
            }
            IrExpr::Arith(ast, _) => self.walk_arith(ast),
            IrExpr::Capture { .. } => self.block("captures a command"),
            IrExpr::MethodCall { .. } | IrExpr::Lambda { .. } | IrExpr::Arrow(_) => {
                self.block("uses a closure/method call");
            }
            other => self.block(format!("uses expression {}", expr_kind(other))),
        }
    }

    fn walk_arith(&mut self, a: &ArithAst) {
        match a {
            ArithAst::Num(_) | ArithAst::Sizeof(_) => {}
            ArithAst::Var(n) | ArithAst::Ident(n) => {
                self.reads.insert(n.clone());
            }
            ArithAst::Index { var, key } => {
                self.reads.insert(var.clone());
                self.walk_arith(key);
            }
            ArithAst::Bin { lhs, rhs, .. } => {
                self.walk_arith(lhs);
                self.walk_arith(rhs);
            }
            ArithAst::Un { arg, .. } | ArithAst::Cast { arg, .. } => self.walk_arith(arg),
            ArithAst::Cond { test, then, else_ } => {
                self.walk_arith(test);
                self.walk_arith(then);
                self.walk_arith(else_);
            }
            ArithAst::Assign { var, rhs, .. } => {
                self.writes.insert(var.clone());
                self.walk_arith(rhs);
            }
            ArithAst::IncDec { var, .. } => {
                self.writes.insert(var.clone());
                self.reads.insert(var.clone());
            }
        }
    }

    /// The refusal reasons for this function under the requested class.
    ///
    /// `want_hud` selects the HUD-producer rule (which also requires at
    /// least one emission); `false` is the pure-helper rule. `hud` and
    /// `helpers` are the already-classified callee sets.
    fn reasons(
        &self,
        want_hud: bool,
        name: &str,
        writes_by_fn: &BTreeMap<String, BTreeSet<String>>,
        reads_by_fn: &BTreeMap<String, BTreeSet<String>>,
        hud: &BTreeSet<String>,
        helpers: &BTreeSet<String>,
    ) -> Vec<String> {
        let mut out: Vec<String> = self.blockers.iter().cloned().collect();
        if !self.bad_calls.is_empty() {
            let mut v: Vec<String> = self.bad_calls.iter().cloned().collect();
            v.sort();
            out.push(format!("calls unpure builtin {}", v.join(",")));
        }
        // A read must resolve to a parameter or to a name this body writes.
        for r in &self.reads {
            if !self.writes.contains(r) {
                out.push(format!("reads live state {r}"));
            }
        }
        // A write must be private: nothing outside this function may read
        // the name, and no other function may write it either.
        for w in &self.writes {
            let read_outside = reads_by_fn
                .iter()
                .any(|(f, s)| f != name && s.contains(w));
            let others_write = writes_by_fn
                .iter()
                .any(|(f, s)| f != name && s.contains(w));
            if read_outside || others_write {
                out.push(format!("writes shared var {w}"));
            }
        }
        // Commands: HUD primitives only (or a classified callee).
        for c in &self.cmds {
            if HUD_PRIMS.contains(&c.as_str()) {
                continue;
            }
            if hud.contains(c) || helpers.contains(c) {
                continue;
            }
            if want_hud {
                out.push(format!("runs non-HUD command {c}"));
            } else {
                out.push(format!("runs command {c}"));
            }
        }
        // Callees must be classified (and, for a HUD producer, a HUD
        // producer or a pure helper).
        for c in &self.callees {
            if c == name {
                out.push("is recursive".to_string());
                continue;
            }
            let ok = if want_hud {
                hud.contains(c) || helpers.contains(c)
            } else {
                helpers.contains(c)
            };
            if !ok {
                out.push(format!("calls non-HUD function {c}"));
            }
        }
        if want_hud && self.hud_emits == 0 && !self.callees.iter().any(|c| hud.contains(c)) {
            out.push("emits no HUD primitive".to_string());
        }
        // Deduplicate while keeping walk order.
        let mut seen = BTreeSet::new();
        out.retain(|r| seen.insert(r.clone()));
        out
    }
}

fn static_name(e: &IrExpr) -> Option<String> {
    match e {
        IrExpr::Str(s, _) | IrExpr::Ident(s) => Some(s.clone()),
        _ => None,
    }
}

fn is_positional(n: &str) -> bool {
    !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())
}

fn is_defined_fn_name(func: &str) -> bool {
    // A value-position call to an unknown name is indistinguishable from a
    // shell function call in the IR; treat it as a callee and let the
    // fixpoint refuse it when it is not in the function table.
    !func.is_empty()
        && func
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !matches!(func, "echo" | "printf" | "read" | "eval" | "exit" | "die")
}

fn stmt_kind(s: &IrStmt) -> &'static str {
    match s {
        IrStmt::Output { .. } => "output",
        IrStmt::WriteFile { .. } => "a file write",
        IrStmt::Die { .. } => "die",
        IrStmt::Warn { .. } => "warn",
        IrStmt::Exec { .. } => "an exec",
        IrStmt::Pipeline { .. } => "a pipeline",
        IrStmt::Exit(_) => "exit",
        IrStmt::SetChildError(_) => "set-child-error",
        IrStmt::Require(_) => "require",
        IrStmt::RawText(_) => "raw text",
        IrStmt::Try { .. } => "try",
        IrStmt::Redirect { .. } => "a redirection",
        IrStmt::Function { .. } => "a nested function",
        IrStmt::Subshell(_) => "a subshell",
        IrStmt::Background(_) => "a background job",
        IrStmt::Select { .. } => "select",
        IrStmt::Asm { .. } => "asm",
        IrStmt::Label(_) | IrStmt::Goto(_) => "label/goto",
        IrStmt::Shaderize { .. } => "shaderize",
        IrStmt::Ext(_) => "an extension node",
        _ => "an unsupported statement",
    }
}

fn expr_kind(e: &IrExpr) -> &'static str {
    match e {
        IrExpr::Capture { .. } => "capture",
        IrExpr::RawExpr(_) => "raw expression",
        IrExpr::Json(_) => "json",
        IrExpr::ArrayComp { .. } => "array comprehension",
        IrExpr::Splice(_) => "splice",
        IrExpr::Ext(_) => "extension node",
        _ => "an unsupported expression",
    }
}

// ── Cached verdicts (the registry / renderer-hook form) ──────────────

static VERDICTS: Mutex<Option<HashMap<String, HudVerdict>>> = Mutex::new(None);

/// Drop the cached verdict — the out-of-band caller's reset (see
/// `transforms::reset_verdicts`).
pub fn clear_verdicts() {
    *VERDICTS.lock().unwrap() = None;
}

/// The cached verdict for a function name (None when the pass has not run).
pub fn verdict(name: &str) -> Option<HudVerdict> {
    VERDICTS
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|m| m.get(name).cloned())
}

/// True only for a cached HudOnly verdict. The conservative default is
/// false (an un-analysed function is never marked threadable).
pub fn is_hud_only(name: &str) -> bool {
    verdict(name).map(|v| v.is_hud_only()).unwrap_or(false)
}

/// The full cached report, sorted by function name. Empty until the
/// transform has run.
pub fn cached_report() -> Vec<(String, HudVerdict)> {
    VERDICTS
        .lock()
        .unwrap()
        .as_ref()
        .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
        .unwrap_or_default()
}

/// The DIAGNOSTIC candidate report: every HudOnly function plus every
/// REFUSED function that directly emits a HUD primitive (the functions a
/// reader would ask about). Pure helpers and functions with no HUD
/// involvement are omitted — they are not candidates.
pub fn candidate_report(stmts: &[IrStmt]) -> Vec<(String, HudVerdict)> {
    let mut bodies: BTreeMap<String, Vec<IrStmt>> = BTreeMap::new();
    collect_functions(stmts, &mut bodies);
    let emitted: BTreeSet<String> = bodies
        .iter()
        .filter(|(_, body)| Facts::of(body).hud_emits > 0)
        .map(|(n, _)| n.clone())
        .collect();
    analyze(stmts)
        .into_iter()
        .filter(|(n, v)| v.is_hud_only() || (emitted.contains(n) && matches!(v, HudVerdict::Refused(_))))
        .collect()
}

/// Apply the transform (analysis-only — computes + caches the verdicts).
pub fn transform(stmts: &mut Vec<IrStmt>) -> bool {
    let v = analyze(stmts);
    *VERDICTS.lock().unwrap() = Some(v.into_iter().collect());
    false
}

// name: hud-threadable
// prereqs: [none — self-contained structural analysis]
// invariant: analysis-only; no mutation. HudOnly requires (a) a HUD
//   emission directly or through a HudOnly callee, (b) every read either
//   a parameter or a name the body writes, (c) every written name private
//   to the body (unread/unwritten by any other function or top level),
//   and (d) every command a HUD primitive or classified callee. Anything
//   else is Refused with reasons.
// scope: offered to c (emission under SH2_HUD_THREAD), every backend may
//   read the report
// updates: none (first offer)

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{AssignTarget, StrStyle};

    fn s(x: &str) -> IrExpr {
        IrExpr::Str(x.to_string(), StrStyle::DoubleQuoted)
    }

    fn assign(var: &str, expr: IrExpr) -> IrStmt {
        IrStmt::Assign {
            targets: vec![AssignTarget { var: var.into(), sigil: None, indices: vec![] }],
            expr,
            asm: None,
        }
    }

    fn param_var(var: &str, n: &str) -> IrStmt {
        assign(var, IrExpr::Call { func: "getVar".into(), args: vec![s(n)] })
    }

    fn exec(cmd: &str, args: Vec<IrExpr>) -> IrStmt {
        IrStmt::Expr(IrExpr::Call {
            func: "exec".into(),
            args: vec![s(cmd), IrExpr::Array(args)],
        })
    }

    fn hud_fn(name: &str, extra: Vec<IrStmt>, cmd: &str) -> IrStmt {
        let mut body = vec![param_var("hud_x", "1"), param_var("hud_y", "2")];
        body.extend(extra);
        body.push(exec(cmd, vec![
            IrExpr::Call { func: "split".into(), args: vec![s("hud_x")] },
            IrExpr::Call { func: "split".into(), args: vec![s("hud_y")] },
        ]));
        IrStmt::Function { name: name.into(), params: vec![], body, named_blocks: vec![] }
    }

    fn find<'a>(r: &'a [(String, HudVerdict)], n: &str) -> &'a HudVerdict {
        &r.iter().find(|(k, _)| k == n).expect("verdict").1
    }

    #[test]
    fn a_private_hud_producer_is_hud_only() {
        let prog = vec![hud_fn("draw_rect", vec![], "fb_rect")];
        let r = analyze(&prog);
        assert_eq!(find(&r, "draw_rect"), &HudVerdict::HudOnly);
        assert_eq!(hud_only_names(&prog).iter().cloned().collect::<Vec<_>>(), vec!["draw_rect"]);
    }

    #[test]
    fn a_shared_temp_write_refuses_the_producer() {
        // hud_x is also read by another function: MIMEcroft's draw_char
        // writing the world's dpx is exactly this shape.
        let prog = vec![
            hud_fn("draw_char", vec![], "fb_draw_char_5x3"),
            IrStmt::Function {
                name: "render".into(),
                params: vec![],
                body: vec![assign("out", IrExpr::Var("hud_x".into(), None))],
                named_blocks: vec![],
            },
        ];
        let r = analyze(&prog);
        match find(&r, "draw_char") {
            HudVerdict::Refused(why) => {
                assert!(why.iter().any(|w| w.contains("writes shared var hud_x")), "{why:?}");
            }
            other => panic!("expected Refused, got {other:?}"),
        }
    }

    #[test]
    fn a_live_state_read_refuses_the_producer() {
        let prog = vec![hud_fn("draw_flash", vec![], "fb_overlay_flash"), IrStmt::Function {
            name: "mainish".into(),
            params: vec![],
            body: vec![assign("muzzle", IrExpr::Int(1))],
            named_blocks: vec![],
        }];
        // Make draw_flash read the global by adding a condition on it.
        let mut prog = prog;
        if let IrStmt::Function { body, .. } = &mut prog[0] {
            body.insert(0, IrStmt::If {
                cond: IrExpr::BinOp {
                    lhs: Box::new(IrExpr::Arith(Box::new(ArithAst::Var("muzzle".into())), None)),
                    op: crate::ir::BinOpKind::Gt,
                    rhs: Box::new(IrExpr::Arith(Box::new(ArithAst::Num(0)), None)),
                },
                then: vec![],
                elsifs: vec![],
                else_: vec![],
            });
        }
        let r = analyze(&prog);
        match find(&r, "draw_flash") {
            HudVerdict::Refused(why) => {
                assert!(why.iter().any(|w| w.contains("reads live state muzzle")), "{why:?}");
            }
            other => panic!("expected Refused, got {other:?}"),
        }
    }

    #[test]
    fn a_pure_helper_is_callable_from_a_producer() {
        let prog = vec![
            IrStmt::Function {
                name: "glyph_index".into(),
                params: vec![],
                body: vec![
                    param_var("gi_ch", "1"),
                    assign("gi_v", IrExpr::Arith(Box::new(ArithAst::Var("gi_ch".into())), None)),
                ],
                named_blocks: vec![],
            },
            hud_fn(
                "draw_text",
                vec![exec("glyph_index", vec![])],
                "fb_text",
            ),
        ];
        let r = analyze(&prog);
        assert_eq!(find(&r, "glyph_index"), &HudVerdict::PureHelper);
        assert_eq!(find(&r, "draw_text"), &HudVerdict::HudOnly);
    }

    #[test]
    fn a_world_command_refuses_the_producer() {
        let prog = vec![hud_fn("draw", vec![exec("fb_present", vec![])], "fb_rect")];
        let r = analyze(&prog);
        match find(&r, "draw") {
            HudVerdict::Refused(why) => {
                assert!(why.iter().any(|w| w.contains("non-HUD command fb_present")), "{why:?}");
            }
            other => panic!("expected Refused, got {other:?}"),
        }
    }

    #[test]
    fn a_callee_that_writes_shared_state_refuses_the_caller() {
        let prog = vec![
            hud_fn("draw_char", vec![], "fb_draw_char_5x3"),
            IrStmt::Function {
                name: "world".into(),
                params: vec![],
                body: vec![assign("w", IrExpr::Var("hud_x".into(), None))],
                named_blocks: vec![],
            },
            hud_fn("draw_text", vec![exec("draw_char", vec![])], "fb_text"),
        ];
        let r = analyze(&prog);
        assert!(matches!(find(&r, "draw_text"), HudVerdict::Refused(_)));
        assert!(!hud_only_names(&prog).contains("draw_text"));
    }
}
