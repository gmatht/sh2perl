//! Fil-C pointer-handle provenance over the sh2.mem address/memory seam.
//!
//! C source lowered to shIR uses named string handles for pointers:
//! `addrOf` returns `"\x01mem:<name>:<off>"`, `memAlloc` returns a heap
//! arena handle, and `memAdvance` moves a handle.  Under the C backend's
//! Fil-C mode every such handle must stay a pointer/string value: it must
//! not be numeric-coerced or passed through an integer arithmetic/Cast
//! round trip (Fil-C will trap that, and an integer conversion loses the
//! pointer capability).
//!
//! This module is a shared analysis (one verdict per program, no IO, no
//! mutation).  It computes:
//!
//! * [`Handles::vars`] — variables that carry a handle, by fixpoint over
//!   scalar assignments/declarations, copies, user-function parameters and
//!   handle-returning user functions, and conservative propagation through
//!   unresolved calls;
//! * [`Handles::dynamic`] — true when a handle has non-static provenance
//!   (`addrOf` of a non-literal/path, `memAlloc`, pointer-typed `memLoad`,
//!   or a handle that crosses a function call/parameter/return boundary),
//!   so the backend must not assume one literal target;
//! * [`Handles::hazards`] — handle variables that also have integer/numeric
//!   provenance, or that are referenced inside an `ArithAst` (including a
//!   `Cast`), where naive numeric coercion would destroy the capability.
//!
//! The skeleton API (`Handles`, `handle_call_name`, `is_handle_expr`,
//! `analyze`, `FilCHandles`) is preserved for the pipeline and the C
//! backend.

use crate::ir::{ArithAst, IrExpr, IrProgram, IrStmt, IrType};
use crate::shir_passes::PassContext;
use std::collections::{BTreeMap, BTreeSet};

/// Pointer-handle provenance verdicts for a whole program.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Handles {
    /// Variables proven to carry a memory-seam handle.
    pub vars: BTreeSet<String>,
    /// True when some handle has non-static provenance (non-literal
    /// `addrOf`, `memAlloc`, pointer-typed `memLoad`, or a handle that
    /// crosses a call/parameter/return boundary).  The backend must not
    /// assume a single literal target.
    pub dynamic: bool,
    /// Handle variables with mixed handle + integer/numeric provenance, or
    /// handle variables used inside arithmetic/Cast expressions.
    pub hazards: BTreeSet<String>,
}

/// The canonical name of a handle-producing memory-seam call, if `e` is
/// one.  Recognizes both bare (`addrOf`) and `sh2.`-prefixed forms.
///
/// `addrOf`, `memAlloc` and `memAdvance` always produce handles.  `memLoad`
/// produces a handle only when its third (type) argument is a pointer-like
/// type (`ptr`, `pointer`, `handle`, `void*`, or any `...*`), because the
/// stored value is then a prior handle; scalar loads (`int`, `char`, ...)
/// return data, not a handle.
pub fn handle_call_name(e: &IrExpr) -> Option<&'static str> {
    let IrExpr::Call { func, args } = e else {
        return None;
    };
    let base = func.strip_prefix("sh2.").unwrap_or(func.as_str());
    match base {
        "addrOf" => Some("addrOf"),
        "memAlloc" => Some("memAlloc"),
        "memAdvance" => Some("memAdvance"),
        "memLoad" => match args.get(2) {
            Some(IrExpr::Str(ty, _)) if is_pointer_mem_type(ty) => Some("memLoad"),
            _ => None,
        },
        _ => None,
    }
}

/// True for a `memLoad`/`memStore` type name that denotes a pointer/handle
/// slot rather than scalar data.
fn is_pointer_mem_type(ty: &str) -> bool {
    let t = ty.trim();
    t == "ptr"
        || t == "pointer"
        || t == "handle"
        || t == "void*"
        || t == "void *"
        || t.ends_with('*')
}

/// Whether `e` is directly a handle expression under `h`: a
/// handle-producing seam call, a handle variable, or a transparent literal
/// `getVar`/`param` wrapper around one.  Conservative branch handling:
/// either arm of a ternary/defined-or that is a handle makes the whole
/// value handle-tainted.
pub fn is_handle_expr(e: &IrExpr, h: &Handles) -> bool {
    if handle_call_name(e).is_some() {
        return true;
    }
    match e {
        IrExpr::Var(name, _) | IrExpr::Ident(name) => h.vars.contains(name),
        IrExpr::Call { func, args } => {
            let base = func.strip_prefix("sh2.").unwrap_or(func.as_str());
            match base {
                "getVar" => matches!(
                    args.first(),
                    Some(IrExpr::Str(name, _)) if h.vars.contains(name)
                ),
                // `param(op, name, ...)` reading a positional/named handle
                // (`$1` / `${1}`) that a caller passed as a handle.
                "param" => matches!(
                    args.get(1),
                    Some(IrExpr::Str(name, _)) if h.vars.contains(name)
                ),
                _ => false,
            }
        }
        IrExpr::Ternary { then, else_, .. } => {
            is_handle_expr(then, h) || is_handle_expr(else_, h)
        }
        IrExpr::DefinedOr { expr, default, .. } => {
            is_handle_expr(expr, h) || is_handle_expr(default, h)
        }
        _ => false,
    }
}

/// Pipeline analysis wrapper: stores the verdict in
/// [`PassContext::filc_handles`].
pub struct FilCHandles;

impl super::Analysis for FilCHandles {
    fn name(&self) -> &'static str {
        "filc_handles"
    }

    fn run(&self, prog: &IrProgram, ctx: &mut PassContext) {
        ctx.filc_handles = analyze(prog);
    }
}

// ── Analysis ─────────────────────────────────────────────────────────

#[derive(Clone)]
struct CallSite {
    callee: String,
    args: Vec<IrExpr>,
}

/// Everything the fixpoint needs, collected in one deterministic walk.
#[derive(Default)]
struct Scan {
    /// Scalar assignments/declarations: (target var, RHS expr).
    assigns: Vec<(String, IrExpr)>,
    /// `return <expr>` inside a named function body.
    returns: Vec<(String, IrExpr)>,
    /// Calls that may flow handles across a function boundary.
    calls: Vec<CallSite>,
    /// User-defined function name -> parameter names (or empty for shell
    /// positional functions).
    funcs: BTreeMap<String, Vec<String>>,
    /// Every variable referenced inside an `ArithAst`.
    arith_refs: BTreeSet<String>,
    /// Every handle-producing seam call expression encountered.
    handle_call_exprs: Vec<IrExpr>,
}

/// Resolve `fnCall("f", [args...])` / `sh2.fnCall(...)` to its real
/// callee/argument list; leave ordinary calls untouched.
fn resolve_callee(func: &str, args: &[IrExpr]) -> (String, Vec<IrExpr>) {
    let bare = func.strip_prefix("sh2.").unwrap_or(func);
    if bare == "fnCall" {
        if let Some(IrExpr::Str(name, _)) = args.first() {
            let cargs = match args.get(1) {
                Some(IrExpr::Array(items)) => items.clone(),
                Some(_) if args.len() > 1 => args[1..].to_vec(),
                _ => Vec::new(),
            };
            return (name.clone(), cargs);
        }
    }
    (func.to_string(), args.to_vec())
}

/// True when `e` is a handle under the current fixpoint state, including
/// handles returned by a user function and conservative propagation
/// through an unresolved (unknown, non-sh2) call that receives a handle.
fn expr_is_handle(
    e: &IrExpr,
    h: &Handles,
    handle_returning: &BTreeSet<String>,
    funcs: &BTreeMap<String, Vec<String>>,
) -> bool {
    if is_handle_expr(e, h) {
        return true;
    }
    match e {
        IrExpr::Call { func, args } => {
            let (callee, cargs) = resolve_callee(func, args);
            if handle_returning.contains(&callee) {
                return true;
            }
            let is_known_user = funcs.contains_key(&callee);
            let is_known_runtime =
                PassContext::is_sh2_call(&callee) || crate::ir::is_mem_seam_call(&callee);
            if !is_known_user && !is_known_runtime {
                // An unresolved call that receives a handle may pass it
                // straight back out (pointer wrapper / identity helper).
                return cargs
                    .iter()
                    .any(|a| expr_is_handle(a, h, handle_returning, funcs));
            }
            false
        }
        IrExpr::Ternary { then, else_, .. } => {
            expr_is_handle(then, h, handle_returning, funcs)
                || expr_is_handle(else_, h, handle_returning, funcs)
        }
        IrExpr::DefinedOr { expr, default, .. } => {
            expr_is_handle(expr, h, handle_returning, funcs)
                || expr_is_handle(default, h, handle_returning, funcs)
        }
        _ => false,
    }
}

/// Run the handle fixpoint and the follow-up hazard/staticness passes.
pub fn analyze(prog: &IrProgram) -> Handles {
    let mut scan = Scan::default();
    walk_stmts(&prog.stmts, &mut scan, None);
    for sub in &prog.subs {
        record_func(&mut scan, &sub.name, &sub.params);
        for (i, default) in sub.param_defaults.iter().enumerate() {
            if let Some(expr) = default {
                walk_expr(expr, &mut scan, Some(&sub.name));
                if let Some(param) = sub.params.get(i) {
                    scan.assigns.push((param.clone(), expr.clone()));
                }
            }
        }
        walk_stmts(&sub.body, &mut scan, Some(&sub.name));
    }

    let mut h = Handles::default();
    let mut handle_returning: BTreeSet<String> = BTreeSet::new();
    let mut cross_call = false;

    // Fixpoint: assignments/copies + function params + returns.
    loop {
        let mut changed = false;

        // A named function whose `return` yields a handle is handle-returning.
        for (fname, expr) in &scan.returns {
            if expr_is_handle(expr, &h, &handle_returning, &scan.funcs)
                && handle_returning.insert(fname.clone())
            {
                changed = true;
                cross_call = true;
            }
        }

        // Propagate handle arguments into user-function parameters, and
        // note every call/parameter/return boundary as dynamic provenance.
        for cs in &scan.calls {
            let arg_handles: Vec<bool> = cs
                .args
                .iter()
                .map(|a| expr_is_handle(a, &h, &handle_returning, &scan.funcs))
                .collect();
            let any_handle_arg = arg_handles.iter().any(|&b| b);

            if let Some(params) = scan.funcs.get(&cs.callee).cloned() {
                if any_handle_arg {
                    cross_call = true;
                    for (i, &is_handle) in arg_handles.iter().enumerate() {
                        if !is_handle {
                            continue;
                        }
                        let pname = params
                            .get(i)
                            .cloned()
                            .unwrap_or_else(|| (i + 1).to_string());
                        if h.vars.insert(pname) {
                            changed = true;
                        }
                    }
                }
            } else if !PassContext::is_sh2_call(&cs.callee)
                && !crate::ir::is_mem_seam_call(&cs.callee)
                && any_handle_arg
            {
                // Unresolved call with a handle argument: provenance is
                // dynamic and the call may return the handle.
                cross_call = true;
            }

            if handle_returning.contains(&cs.callee) {
                cross_call = true;
            }
        }

        // Scalar assignment/copy propagation.
        for (lhs, rhs) in &scan.assigns {
            if expr_is_handle(rhs, &h, &handle_returning, &scan.funcs)
                && h.vars.insert(lhs.clone())
            {
                changed = true;
            }
        }

        if !changed {
            break;
        }
    }

    // Hazards: mixed handle + numeric provenance, or handle variables used
    // inside arithmetic/Cast expressions.
    let mut numeric_vars: BTreeSet<String> = BTreeSet::new();
    for (var, ty) in &prog.var_types {
        if is_numeric_type(ty) {
            numeric_vars.insert(var.clone());
        }
    }
    loop {
        let mut changed = false;
        for (lhs, rhs) in &scan.assigns {
            if !h.vars.contains(lhs) {
                continue;
            }
            if expr_is_handle(rhs, &h, &handle_returning, &scan.funcs) {
                continue;
            }
            if rhs_is_numeric(rhs, &numeric_vars) && numeric_vars.insert(lhs.clone()) {
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    for var in &h.vars {
        if numeric_vars.contains(var) || scan.arith_refs.contains(var) {
            h.hazards.insert(var.clone());
        }
    }

    // Staticness/dynamic provenance: a handle var is static only when every
    // assignment to it is a literal-targeted static handle expression.
    let mut static_vars = h.vars.clone();
    loop {
        let mut next = static_vars.clone();
        for var in &static_vars {
            let mut has_assign = false;
            let mut all_static = true;
            for (lhs, rhs) in &scan.assigns {
                if lhs != var {
                    continue;
                }
                has_assign = true;
                if !is_static_handle_rhs(rhs, &static_vars) {
                    all_static = false;
                    break;
                }
            }
            if !has_assign || !all_static {
                next.remove(var);
            }
        }
        if next == static_vars {
            break;
        }
        static_vars = next;
    }
    let nonstatic_handle_expr = scan
        .handle_call_exprs
        .iter()
        .any(|e| !is_static_handle_rhs(e, &static_vars));
    let nonstatic_var = h.vars.iter().any(|v| !static_vars.contains(v));
    h.dynamic = cross_call || nonstatic_handle_expr || nonstatic_var;

    h
}

fn record_func(scan: &mut Scan, name: &str, params: &[String]) {
    let entry = scan.funcs.entry(name.to_string()).or_default();
    if entry.is_empty() && !params.is_empty() {
        *entry = params.to_vec();
    }
}

fn is_numeric_type(ty: &IrType) -> bool {
    matches!(
        ty,
        IrType::Int
            | IrType::Int32
            | IrType::Int64
            | IrType::UInt32
            | IrType::UInt64
            | IrType::Float(_)
    )
}

/// Conservative syntactic numeric RHS test used for hazard detection.
fn rhs_is_numeric(e: &IrExpr, numeric_vars: &BTreeSet<String>) -> bool {
    match e {
        IrExpr::Int(_) | IrExpr::Arith(_, _) => true,
        IrExpr::Var(name, _) | IrExpr::Ident(name) => numeric_vars.contains(name),
        IrExpr::Call { func, args } => {
            let base = func.strip_prefix("sh2.").unwrap_or(func.as_str());
            match base {
                "memLoad" => match args.get(2) {
                    Some(IrExpr::Str(ty, _)) => !is_pointer_mem_type(ty),
                    _ => false,
                },
                "atoi" | "atol" | "atoll" | "strtol" | "strtoll" | "int" | "integer"
                | "float" => true,
                _ => false,
            }
        }
        IrExpr::Ternary { then, else_, .. } => {
            rhs_is_numeric(then, numeric_vars) || rhs_is_numeric(else_, numeric_vars)
        }
        IrExpr::DefinedOr { expr, default, .. } => {
            rhs_is_numeric(expr, numeric_vars) || rhs_is_numeric(default, numeric_vars)
        }
        _ => false,
    }
}

fn literal_offset(e: &IrExpr) -> bool {
    match e {
        IrExpr::Int(_) => true,
        IrExpr::Str(s, _) => s.trim().parse::<i64>().is_ok(),
        _ => false,
    }
}

fn literal_mem_target(raw: &str) -> bool {
    let t = raw.trim();
    !t.is_empty() && !t.chars().all(|c| c.is_ascii_digit())
}

fn addr_of_is_static(args: &[IrExpr]) -> bool {
    let Some(first) = args.first() else {
        return false;
    };
    let target_static = match first {
        IrExpr::Str(raw, _) => literal_mem_target(raw),
        IrExpr::Call { func, args: ga } => {
            let base = func.strip_prefix("sh2.").unwrap_or(func.as_str());
            base == "getVar"
                && matches!(
                    ga.first(),
                    Some(IrExpr::Str(raw, _)) if literal_mem_target(raw)
                )
        }
        _ => false,
    };
    if !target_static {
        return false;
    }
    if let Some(idx) = args.get(1) {
        if !literal_offset(idx) {
            return false;
        }
    }
    true
}

/// Whether `e` is a statically-targeted handle expression: literal-target
/// `addrOf` (and `memAdvance` of one by a literal offset), or a copy of a
/// variable in `statics`.  `memAlloc`, pointer `memLoad`, function calls
/// and computed offsets are non-static.
fn is_static_handle_rhs(e: &IrExpr, statics: &BTreeSet<String>) -> bool {
    if let Some(name) = handle_call_name(e) {
        if let IrExpr::Call { args, .. } = e {
            return match name {
                "addrOf" => addr_of_is_static(args),
                "memAdvance" => {
                    args.first()
                        .map(|base| is_static_handle_rhs(base, statics))
                        .unwrap_or(false)
                        && args.get(1).map(literal_offset).unwrap_or(true)
                }
                "memAlloc" | "memLoad" => false,
                _ => false,
            };
        }
    }
    match e {
        IrExpr::Var(name, _) | IrExpr::Ident(name) => statics.contains(name),
        IrExpr::Call { func, args } => {
            let base = func.strip_prefix("sh2.").unwrap_or(func.as_str());
            match base {
                "getVar" => matches!(
                    args.first(),
                    Some(IrExpr::Str(name, _)) if statics.contains(name)
                ),
                "param" => matches!(
                    args.get(1),
                    Some(IrExpr::Str(name, _)) if statics.contains(name)
                ),
                _ => false,
            }
        }
        IrExpr::Ternary { then, else_, .. } => {
            is_static_handle_rhs(then, statics) && is_static_handle_rhs(else_, statics)
        }
        IrExpr::DefinedOr { expr, default, .. } => {
            is_static_handle_rhs(expr, statics) && is_static_handle_rhs(default, statics)
        }
        _ => false,
    }
}

// ── Statement / expression traversal ─────────────────────────────────

fn walk_stmts(stmts: &[IrStmt], scan: &mut Scan, current_fn: Option<&str>) {
    for st in stmts {
        walk_stmt(st, scan, current_fn);
    }
}

fn walk_stmt(st: &IrStmt, scan: &mut Scan, current_fn: Option<&str>) {
    match st {
        IrStmt::Ext(x) => {
            for c in crate::shir_nodes::ExtNode::children(&**x) {
                walk_stmt(c, scan, current_fn);
            }
        }
        IrStmt::Output { value, .. } => walk_expr(value, scan, current_fn),
        IrStmt::WriteFile { path, content, .. } => {
            walk_expr(path, scan, current_fn);
            walk_expr(content, scan, current_fn);
        }
        IrStmt::Assign {
            targets,
            expr,
            asm,
        } => {
            for t in targets {
                for k in &t.indices {
                    walk_expr(k, scan, current_fn);
                }
            }
            walk_expr(expr, scan, current_fn);
            if let Some(spec) = asm {
                for (_, e) in &spec.outputs {
                    walk_expr(e, scan, current_fn);
                }
                for (_, e) in &spec.inputs {
                    walk_expr(e, scan, current_fn);
                }
            }
            for t in targets {
                if t.indices.is_empty() {
                    scan.assigns.push((t.var.clone(), expr.clone()));
                }
            }
        }
        IrStmt::Declare { vars, init, .. } => {
            if let Some(i) = init {
                walk_expr(i, scan, current_fn);
                for d in vars {
                    scan.assigns.push((d.name.clone(), i.clone()));
                }
            }
        }
        IrStmt::DeclareArray { elements, .. } => {
            for e in elements {
                walk_expr(e, scan, current_fn);
            }
        }
        IrStmt::If {
            cond,
            then,
            elsifs,
            else_,
        } => {
            walk_expr(cond, scan, current_fn);
            walk_stmts(then, scan, current_fn);
            for (c, b) in elsifs {
                walk_expr(c, scan, current_fn);
                walk_stmts(b, scan, current_fn);
            }
            walk_stmts(else_, scan, current_fn);
        }
        IrStmt::Try {
            body,
            excepts,
            else_body,
            finally_body,
        } => {
            walk_stmts(body, scan, current_fn);
            for e in excepts {
                if let Some(m) = &e.match_expr {
                    walk_expr(m, scan, current_fn);
                }
                walk_stmts(&e.body, scan, current_fn);
            }
            walk_stmts(else_body, scan, current_fn);
            walk_stmts(finally_body, scan, current_fn);
        }
        IrStmt::For { iter, body, .. } => {
            walk_expr(iter, scan, current_fn);
            walk_stmts(body, scan, current_fn);
        }
        IrStmt::ForInit {
            init,
            cond,
            step,
            body,
        } => {
            walk_stmts(init, scan, current_fn);
            walk_expr(cond, scan, current_fn);
            walk_stmts(step, scan, current_fn);
            walk_stmts(body, scan, current_fn);
        }
        IrStmt::While { cond, body } => {
            walk_expr(cond, scan, current_fn);
            walk_stmts(body, scan, current_fn);
        }
        IrStmt::DoWhile { body, cond, .. } => {
            walk_stmts(body, scan, current_fn);
            walk_expr(cond, scan, current_fn);
        }
        IrStmt::Die { expr, .. }
        | IrStmt::Warn { expr, .. }
        | IrStmt::SetChildError(expr) => walk_expr(expr, scan, current_fn),
        IrStmt::Exec {
            cmd,
            args,
            redirects,
            env,
            ..
        } => {
            walk_expr(cmd, scan, current_fn);
            for a in args {
                walk_expr(a, scan, current_fn);
            }
            for r in redirects {
                walk_expr(r, scan, current_fn);
            }
            for (_, e) in env {
                walk_expr(e, scan, current_fn);
            }
        }
        IrStmt::Pipeline { stages, .. } => {
            for stage in stages {
                walk_stmts(stage, scan, current_fn);
            }
        }
        IrStmt::Return(e) => {
            if let Some(e) = e {
                walk_expr(e, scan, current_fn);
                if let Some(fname) = current_fn {
                    scan.returns.push((fname.to_string(), e.clone()));
                }
            }
        }
        IrStmt::Exit(e) => {
            if let Some(e) = e {
                walk_expr(e, scan, current_fn);
            }
        }
        IrStmt::Case {
            discriminant,
            clauses,
        } => {
            walk_expr(discriminant, scan, current_fn);
            for c in clauses {
                walk_stmts(&c.body, scan, current_fn);
            }
        }
        IrStmt::Redirect { inner, redirects } => {
            walk_stmts(inner, scan, current_fn);
            for r in redirects {
                walk_expr(&r.target, scan, current_fn);
            }
        }
        IrStmt::Function {
            name,
            params,
            body,
            named_blocks,
        } => {
            record_func(scan, name, params);
            walk_stmts(body, scan, Some(name));
            for (_, b) in named_blocks {
                walk_stmts(b, scan, Some(name));
            }
        }
        IrStmt::Subshell(b) | IrStmt::Background(b) | IrStmt::Block(b) => {
            walk_stmts(b, scan, current_fn);
        }
        IrStmt::Select { clauses } => {
            for c in clauses {
                if let Some(ch) = &c.ch {
                    walk_expr(ch, scan, current_fn);
                }
                if let Some(v) = &c.value {
                    walk_expr(v, scan, current_fn);
                }
                walk_stmts(&c.body, scan, current_fn);
            }
        }
        IrStmt::Asm { outputs, inputs, .. } => {
            for (_, e) in outputs {
                walk_expr(e, scan, current_fn);
            }
            for (_, e) in inputs {
                walk_expr(e, scan, current_fn);
            }
        }
        IrStmt::Expr(e) => walk_expr(e, scan, current_fn),
        IrStmt::Shaderize { body, .. } => walk_stmts(body, scan, current_fn),
        IrStmt::Continue
        | IrStmt::Break
        | IrStmt::Require(_)
        | IrStmt::RawText(_)
        | IrStmt::Label(_)
        | IrStmt::Goto(_) => {}
    }
}

fn walk_expr(e: &IrExpr, scan: &mut Scan, current_fn: Option<&str>) {
    match e {
        IrExpr::Call { func, args } => {
            if handle_call_name(e).is_some() {
                scan.handle_call_exprs.push(e.clone());
            } else {
                let (callee, cargs) = resolve_callee(func, args);
                scan.calls.push(CallSite { callee, args: cargs });
            }
            for a in args {
                walk_expr(a, scan, current_fn);
            }
        }
        IrExpr::MethodCall { obj, args, .. } => {
            walk_expr(obj, scan, current_fn);
            for a in args {
                walk_expr(a, scan, current_fn);
            }
        }
        IrExpr::Ternary { cond, then, else_ } => {
            walk_expr(cond, scan, current_fn);
            walk_expr(then, scan, current_fn);
            walk_expr(else_, scan, current_fn);
        }
        IrExpr::DefinedOr { expr, default } => {
            walk_expr(expr, scan, current_fn);
            walk_expr(default, scan, current_fn);
        }
        IrExpr::Interpolate(parts) => {
            for p in parts {
                if let crate::ir::InterpPart::Expr(x) = p {
                    walk_expr(x, scan, current_fn);
                }
            }
        }
        IrExpr::Capture { expr, .. } => walk_expr(expr, scan, current_fn),
        IrExpr::Arrow(stmts) => walk_stmts(stmts, scan, None),
        IrExpr::Lambda { body, .. } => walk_stmts(body, scan, None),
        IrExpr::Array(items) => {
            for item in items {
                walk_expr(item, scan, current_fn);
            }
        }
        IrExpr::ArrayComp {
            iter, elem, cond, ..
        } => {
            walk_expr(iter, scan, current_fn);
            walk_expr(elem, scan, current_fn);
            if let Some(c) = cond {
                walk_expr(c, scan, current_fn);
            }
        }
        IrExpr::Index { key, .. } => walk_expr(key, scan, current_fn),
        IrExpr::BinOp { lhs, rhs, .. } => {
            walk_expr(lhs, scan, current_fn);
            walk_expr(rhs, scan, current_fn);
        }
        IrExpr::Object(pairs) => {
            for (_, v) in pairs {
                walk_expr(v, scan, current_fn);
            }
        }
        IrExpr::Splice(inner) => walk_expr(inner, scan, current_fn),
        IrExpr::Ext(x) => {
            for c in crate::shir_nodes::ExtExpr::children(&**x) {
                walk_expr(c, scan, current_fn);
            }
        }
        IrExpr::Arith(a, _) => collect_arith_refs(a, &mut scan.arith_refs),
        IrExpr::Int(_)
        | IrExpr::Str(_, _)
        | IrExpr::Var(_, _)
        | IrExpr::Regex { .. }
        | IrExpr::Range { .. }
        | IrExpr::RawExpr(_)
        | IrExpr::Bool(_)
        | IrExpr::Json(_)
        | IrExpr::Ident(_) => {}
    }
}

fn collect_arith_refs(a: &ArithAst, out: &mut BTreeSet<String>) {
    match a {
        ArithAst::Num(_) | ArithAst::Sizeof(_) => {}
        ArithAst::Var(name) | ArithAst::Ident(name) => {
            out.insert(name.clone());
        }
        ArithAst::Index { var, key } => {
            out.insert(var.clone());
            collect_arith_refs(key, out);
        }
        ArithAst::Bin { lhs, rhs, .. } => {
            collect_arith_refs(lhs, out);
            collect_arith_refs(rhs, out);
        }
        ArithAst::Un { arg, .. } => collect_arith_refs(arg, out),
        ArithAst::Cond { test, then, else_ } => {
            collect_arith_refs(test, out);
            collect_arith_refs(then, out);
            collect_arith_refs(else_, out);
        }
        ArithAst::Assign { var, rhs, .. } => {
            out.insert(var.clone());
            collect_arith_refs(rhs, out);
        }
        ArithAst::IncDec { var, .. } => {
            out.insert(var.clone());
        }
        ArithAst::Cast { arg, .. } => collect_arith_refs(arg, out),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{AssignTarget, IrSub, StrStyle};

    fn s(x: &str) -> IrExpr {
        IrExpr::Str(x.to_string(), StrStyle::SingleQuoted)
    }

    fn var(x: &str) -> IrExpr {
        IrExpr::Var(x.to_string(), None)
    }

    fn call(func: &str, args: Vec<IrExpr>) -> IrExpr {
        IrExpr::Call {
            func: func.to_string(),
            args,
        }
    }

    fn assign(name: &str, expr: IrExpr) -> IrStmt {
        IrStmt::Assign {
            targets: vec![AssignTarget {
                var: name.to_string(),
                sigil: None,
                indices: vec![],
            }],
            expr,
            asm: None,
        }
    }

    fn prog(stmts: Vec<IrStmt>) -> IrProgram {
        IrProgram {
            imports: vec![],
            requires: vec![],
            stmts,
            subs: vec![],
            var_types: vec![],
            stmt_lines: vec![],
            var_lengths: vec![],
            var_const: vec![],
            var_lifetimes: vec![],
            var_nospace: vec![],
            var_storage: vec![],
            var_bash_env: vec![],
            var_int_widths: vec![],
        }
    }

    #[test]
    fn addr_of_marks_static_handle() {
        let p = prog(vec![assign("p", call("addrOf", vec![s("x")]))]);
        let h = analyze(&p);
        assert!(h.vars.contains("p"), "p should be a handle: {h:?}");
        assert!(!h.dynamic, "literal addrOf should be static: {h:?}");
        assert!(h.hazards.is_empty(), "no hazard expected: {h:?}");
        assert!(is_handle_expr(&var("p"), &h));
        assert!(is_handle_expr(&call("addrOf", vec![s("x")]), &h));
        assert_eq!(handle_call_name(&call("addrOf", vec![s("x")])), Some("addrOf"));
        assert_eq!(
            handle_call_name(&call("sh2.addrOf", vec![s("x")])),
            Some("addrOf")
        );
        assert_eq!(handle_call_name(&var("p")), None);
    }

    #[test]
    fn handle_copy_propagates() {
        let p = prog(vec![
            assign("p", call("addrOf", vec![s("x")])),
            assign("q", var("p")),
        ]);
        let h = analyze(&p);
        assert!(h.vars.contains("p"));
        assert!(h.vars.contains("q"), "copy should propagate: {h:?}");
        assert!(!h.dynamic);
        assert!(h.hazards.is_empty());
        assert!(is_handle_expr(&var("q"), &h));
        assert!(is_handle_expr(
            &call("getVar", vec![s("q")]),
            &h
        ));
    }

    #[test]
    fn mem_alloc_and_advance_recognized() {
        assert_eq!(
            handle_call_name(&call("memAlloc", vec![s("8")])),
            Some("memAlloc")
        );
        assert_eq!(
            handle_call_name(&call("memAdvance", vec![s("p"), s("1")])),
            Some("memAdvance")
        );
        // Scalar memLoad is data, not a handle; a pointer-typed load is.
        assert_eq!(
            handle_call_name(&call("memLoad", vec![s("p"), s("0"), s("int")])),
            None
        );
        assert_eq!(
            handle_call_name(&call("memLoad", vec![s("p"), s("0"), s("ptr")])),
            Some("memLoad")
        );

        let p = prog(vec![
            assign("h", call("memAlloc", vec![s("8")])),
            assign("adv", call("memAdvance", vec![var("h"), IrExpr::Int(1)])),
        ]);
        let h = analyze(&p);
        assert!(h.vars.contains("h"), "memAlloc result is a handle: {h:?}");
        assert!(h.vars.contains("adv"), "memAdvance of a handle: {h:?}");
        assert!(h.dynamic, "memAlloc has non-static provenance");

        let p2 = prog(vec![
            assign("base", call("addrOf", vec![s("x")])),
            assign("adv", call("memAdvance", vec![var("base"), s("1")])),
        ]);
        let h2 = analyze(&p2);
        assert!(h2.vars.contains("base") && h2.vars.contains("adv"));
        assert!(!h2.dynamic, "literal addrOf + literal advance stays static: {h2:?}");
    }

    #[test]
    fn mixed_numeric_handle_is_hazard() {
        let p = prog(vec![
            assign("p", call("addrOf", vec![s("x")])),
            assign("p", IrExpr::Int(5)),
        ]);
        let h = analyze(&p);
        assert!(h.vars.contains("p"));
        assert!(h.hazards.contains("p"), "mixed handle/int is a hazard: {h:?}");

        let q = prog(vec![
            assign("q", call("addrOf", vec![s("y")])),
            IrStmt::Expr(IrExpr::Arith(
                Box::new(ArithAst::Cast {
                    ty: IrType::Int64,
                    arg: Box::new(ArithAst::Var("q".to_string())),
                }),
                None,
            )),
        ]);
        let hq = analyze(&q);
        assert!(hq.vars.contains("q"));
        assert!(
            hq.hazards.contains("q"),
            "handle used in a Cast/arith must be a hazard: {hq:?}"
        );
    }

    #[test]
    fn dynamic_for_non_literal_and_call_flow() {
        let p = prog(vec![assign("p", call("addrOf", vec![var("target")]))]);
        let h = analyze(&p);
        assert!(h.vars.contains("p"));
        assert!(h.dynamic, "non-literal addrOf is dynamic: {h:?}");

        // Passing a handle into an unresolved call is dynamic and the call
        // result is conservatively treated as a handle as well.
        let p2 = prog(vec![
            assign("p", call("addrOf", vec![s("x")])),
            assign("q", call("wrap", vec![var("p")])),
        ]);
        let h2 = analyze(&p2);
        assert!(h2.vars.contains("p"));
        assert!(h2.vars.contains("q"), "unresolved call propagates: {h2:?}");
        assert!(h2.dynamic, "handle through unresolved call is dynamic: {h2:?}");
    }

    #[test]
    fn handle_through_function_param_and_return_is_dynamic() {
        let func = IrStmt::Function {
            name: "id".to_string(),
            params: vec!["arg".to_string()],
            body: vec![IrStmt::Return(Some(var("arg")))],
            named_blocks: vec![],
        };
        let p = prog(vec![
            func,
            assign("p", call("addrOf", vec![s("x")])),
            assign("q", call("id", vec![var("p")])),
        ]);
        let h = analyze(&p);
        assert!(h.vars.contains("arg"), "param receives handle: {h:?}");
        assert!(h.vars.contains("q"), "handle-returning call: {h:?}");
        assert!(h.dynamic, "call/param/return boundary is dynamic: {h:?}");

        // Subroutine (IrSub) form with named param and return.
        let mut p2 = prog(vec![
            assign("p", call("addrOf", vec![s("x")])),
            assign("q", call("ident", vec![var("p")])),
        ]);
        p2.subs.push(IrSub {
            name: "ident".to_string(),
            params: vec!["arg".to_string()],
            param_defaults: vec![None],
            body: vec![IrStmt::Return(Some(var("arg")))],
        });
        let h2 = analyze(&p2);
        assert!(h2.vars.contains("arg"));
        assert!(h2.vars.contains("q"));
        assert!(h2.dynamic);
    }
}
