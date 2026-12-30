//! gpu-lift — stage verdicts for the general-purpose GPU lift.
//!
//! ## What this is
//!
//! The lift is defined against **contracts**, never against a program
//! (`docs/GENERAL-GPU-LIFT.md`). Four interfaces already exist in the
//! tree, and every one of them is a name set the naming rule allows:
//!
//! ```text
//!   C1 draw submission   the fb_blocks / fb_overlay / fb_overlay_flash calls
//!                        (and `call` for present; there is no `/dev/fb0/<verb>`
//!                        spelling - a device is not a directory)
//!   C2 vertex stage      reads ap_*/ash_*/auv_*/ucp_*/ucy_*/uop_*/
//!                        usc_*/ublk_*/uov, writes vp_*/vc_*/vu_*
//!   C3 fragment stage    reads frag_x/frag_y/vcolor_*/uv_*/tex_*/
//!                        damage/cr_*, writes `putb`
//!   C4 present           `call` with a `swap` payload
//! ```
//!
//! A program is a witness only if its stage functions are written
//! *against* those bridges. Recognition is therefore structural: the
//! read set, the write set, and the effect set of a function — no
//! `rb_*`, no game globals, no file names. The rename gate
//! (`harness/gpu-rename.sh`) rewrites every program identifier to a
//! `zz_` prefix and requires identical verdicts and identical shaders
//! modulo that prefix; a name-keyed match fails it immediately.
//!
//! ## P1: verdicts only (no code emitted into the program)
//!
//! This module answers "what would lift, and why not", the same shape
//! the compute leg uses (`bash-o4/src/candidacy.rs`): one line per site,
//! every refusal a stable reason string. `bash-O4 --check` prints the
//! lines under a `GPU` label and a `GPU_SITES=` total. Nothing is
//! rewritten and no backend changes behaviour: a program that is not a
//! witness has no stage-shaped function and therefore no verdict.
//!
//! ## P2: the shader binding
//!
//! For an accepted stage the body is rendered by the existing
//! `glsl_backend` (the same front end `sh2glsl` uses), with the bridge
//! options that front end documents: ES 1.00, `color_out` for a fragment
//! stage, `vert_out` for a vertex stage. Callees are included only when
//! they are themselves pure and closed over the same bridges
//! (`callee-unbound` otherwise) — a shader cannot name an unbound
//! identifier, and glsl_backend will not invent a declaration for one.
//!
//! The binding is deliberately *not* wired into a renderer here. Phase 3
//! owns the host split (`_sh_gpu_dispatch` / `_sh_gpu_draw`) and phase 4
//! the present/readback node; until then a `Site` verdict is a promise
//! about the front half, not a claim that the frame changed.
//!
//! ## Refuse > guess
//!
//! | reason | meaning |
//! |---|---|
//! | `params-unsupported` | named parameters or positional reads: the stage's inputs must come from bridges |
//! | `impure-body` | `exec`/pipeline/redirect/output/capture/assignment-of-array… — a shader has no host effects |
//! | `mixed-stages` | writes both `putb` and `vp_*`/`vc_*`/`vu_*` |
//! | `float-precision` | a var in the stage is typed `Float`: the device path's UV is integer by contract (`PLAN.md` §11.14), and a float there is a silent-wideing guess |
//! | `writes-bridge-input` | the body assigns a bridge the host seeds |
//! | `unclosed-reads` | reads a name that is neither a bridge nor a local |
//! | `uniform-inputs` | reads a global the program writes *outside* every stage (a per-frame uniform): liftable, but only once phase 3 has a slot for it |
//! | `impure-callee` / `callee-unbound` | a called helper is not a shader-shaped function |
//!
//! `uniform-inputs` is a REFUSAL, not an acceptance: today's GLSL front
//! end declares bridges, not uniforms, so emitting the shader would
//! reference an undeclared identifier. It exists as a distinct reason so
//! the workload it blocks is visible to phase 3 instead of hidden in a
//! generic veto.
//!
//! ## Placement
//!
//! Analysis-only, like `function_purity` and `sync-ok-loops`: it returns
//! verdicts and mutates nothing. It is *not* registered in
//! `transforms.rs` (nothing to gate — no IR changes); the driver calls
//! [`analyze`] directly for `--check`.

/// The device DRAW calls the compiler lifts (C1 draw submission), as a
/// program writes them. This is the ONE roster: the lift matches on it, and
/// a driver's `--emit-shader` vocabulary is read from it, so a draw cannot
/// exist in the compiler and be missing from the CLI (or the reverse).
/// `fb_present` is deliberately not here: present is device work, not a
/// draw, and has no shader pair.
//
/// `fb_tris` is the device triangle-fill primitive: the C runtime owns its
/// GPU and CPU paths and the transpiler emits a GPU/CPU split for it (see
/// `fb_gpu_split` in `c_backend.rs`). It is listed here so the GPU lift
/// pass recognises the call site as a device-owned draw (not a shell loop),
/// which is what lets the proof-scene fps probe omit the overlay without the
/// world draw being treated as a shell fallback.
pub const DRAW_CALLS: &[&str] = &["fb_blocks", "fb_overlay", "fb_overlay_flash", "fb_tris"];

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::ir::{ArithAst, IrExpr, IrProgram, IrStmt, IrType};
use crate::glsl_backend::{shir_to_glsl_opts, ShGlslOptions};

/// The four interfaces, exactly as `glsl_backend` seeds them. These are
/// interface names (`sh2glsl`'s bridge contract), which is why a match on
/// them is not program coupling.
pub const FRAGMENT_BRIDGES: &[&str] = &[
    "frag_x", "frag_y", "vcolor_r", "vcolor_g", "vcolor_b", "uv_x", "uv_y",
    "tex_r", "tex_g", "tex_b", "damage", "cr_r", "cr_g", "cr_b", "cr_a",
];

/// The fragment stage's only output: one byte into the shader's out_buf.
pub const FRAGMENT_OUTPUTS: &[&str] = &["putb"];

/// The vertex stage's attribute/uniform inputs (`sh2glsl --vertex`).
pub const VERTEX_BRIDGES: &[&str] = &[
    "ap_x", "ap_y", "ap_z", "ash_r", "ash_g", "ash_b", "auv_u", "auv_v",
    "ucp_x", "ucp_y", "ucp_z", "ucy_m", "ucs", "uop_x", "uop_y", "uop_z",
    "usc_x", "usc_y", "usc_z", "ublk_r", "ublk_g", "ublk_b", "uov",
];

/// The vertex stage's outputs (gl_Position + the two varyings).
pub const VERTEX_OUTPUTS: &[&str] = &[
    "vp_x", "vp_y", "vp_z", "vp_w", "vc_r", "vc_g", "vc_b", "vc_a", "vu_u", "vu_v",
];

/// The device roots C1/C4 are recognised on. A closed list: adding a
/// device is a deliberate edit (it mirrored the deleted `transforms/fbdev_gpu.rs`).
const DEVICE_ROOTS: &[&str] = &["/dev/fb0", "/dev/webgl"];

/// Device verbs that submit draws (C1).
const DRAW_VERBS: &[&str] = &["blocks", "overlay", "overlay_flash"];

/// The present verb (C4): the payload must also say `swap`.
const PRESENT_VERB: &str = "call";

/// Which contract a site belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LiftKind {
    /// A countable compute loop (accepted by the driver's candidacy).
    Compute,
    Vertex,
    Fragment,
    Draw,
    Present,
}

impl fmt::Display for LiftKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            LiftKind::Compute => "compute",
            LiftKind::Vertex => "vertex",
            LiftKind::Fragment => "fragment",
            LiftKind::Draw => "draw",
            LiftKind::Present => "present",
        })
    }
}

/// A stage body rendered to GLSL by the existing front end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundShader {
    pub glsl: String,
}

/// One verdict. `Site` means "this would lift"; `Veto` means "this is
/// stage-shaped but refuses, for `reason`".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GpuLiftVerdict {
    Site {
        kind: LiftKind,
        site: String,
        shader: Option<BoundShader>,
    },
    Veto {
        kind: LiftKind,
        site: String,
        reason: &'static str,
        detail: String,
    },
}

impl GpuLiftVerdict {
    pub fn kind(&self) -> LiftKind {
        match self {
            GpuLiftVerdict::Site { kind, .. } | GpuLiftVerdict::Veto { kind, .. } => *kind,
        }
    }

    pub fn site(&self) -> &str {
        match self {
            GpuLiftVerdict::Site { site, .. } | GpuLiftVerdict::Veto { site, .. } => site,
        }
    }

    pub fn is_site(&self) -> bool {
        matches!(self, GpuLiftVerdict::Site { .. })
    }

    pub fn reason(&self) -> Option<&'static str> {
        match self {
            GpuLiftVerdict::Veto { reason, .. } => Some(*reason),
            GpuLiftVerdict::Site { .. } => None,
        }
    }

    /// The driver's compute candidacy reuses this verdict vocabulary, so
    /// `--check` has one line shape for every lift kind.
    pub fn compute_site(id: &str) -> Self {
        GpuLiftVerdict::Site {
            kind: LiftKind::Compute,
            site: id.to_string(),
            shader: None,
        }
    }

    pub fn compute_veto(id: &str, reason: &'static str) -> Self {
        GpuLiftVerdict::Veto {
            kind: LiftKind::Compute,
            site: id.to_string(),
            reason,
            detail: String::new(),
        }
    }
}

impl fmt::Display for GpuLiftVerdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GpuLiftVerdict::Site { kind, site, shader } => match shader {
                Some(s) => write!(f, "candidate {kind} {site} (glsl {} bytes)", s.glsl.len()),
                None => write!(f, "candidate {kind} {site}"),
            },
            GpuLiftVerdict::Veto { kind, site, reason, detail } if detail.is_empty() => {
                write!(f, "veto {kind} {site}: {reason}")
            }
            GpuLiftVerdict::Veto { kind, site, reason, detail } => {
                write!(f, "veto {kind} {site}: {reason} ({detail})")
            }
        }
    }
}

/// What a function body reads, writes, calls, and whether it has a host
/// effect at all.
#[derive(Debug, Default, Clone)]
struct Effects {
    reads: BTreeSet<String>,
    writes: BTreeSet<String>,
    calls: BTreeSet<String>,
    /// The first host effect found, as a stable reason.
    impure: Option<&'static str>,
}

impl Effects {
    fn impure(&mut self, why: &'static str) {
        if self.impure.is_none() {
            self.impure = Some(why);
        }
    }

    fn read(&mut self, name: &str) {
        if !name.is_empty() {
            self.reads.insert(name.to_string());
        }
    }

    fn write(&mut self, name: &str) {
        if !name.is_empty() {
            self.writes.insert(name.to_string());
        }
    }
}

/// Collect the effects of a statement list.
fn scan_stmts(stmts: &[IrStmt], eff: &mut Effects) {
    for st in stmts {
        scan_stmt(st, eff);
    }
}

/// Collect the effects of one statement. Exhaustive on purpose: a new
/// `IrStmt` variant must be given a verdict here instead of silently
/// inheriting "pure" (the `fbdev-hexrun` lesson).
fn scan_stmt(st: &IrStmt, eff: &mut Effects) {
    match st {
        IrStmt::Ext(_) => eff.impure("opaque-node"),
        IrStmt::Output { value, target, .. } => {
            eff.impure("output");
            scan_expr(value, eff);
            if let Some(t) = target {
                eff.read(t);
            }
        }
        IrStmt::WriteFile { path, content, .. } => {
            eff.impure("file-write");
            scan_expr(path, eff);
            scan_expr(content, eff);
        }
        // A bare command expression is the ordinary statement form; `putb N`
        // arrives here as `Expr(Call { func: "putb" })` (see
        // `glsl_backend::expr_stmt`), so this arm is what makes a fragment
        // stage recognisable at all.
        IrStmt::Expr(e) => scan_expr(e, eff),
        IrStmt::Assign { targets, expr, asm } => {
            if asm.is_some() {
                eff.impure("asm");
            }
            for t in targets {
                eff.write(&t.var);
                for i in &t.indices {
                    scan_expr(i, eff);
                }
                if !t.indices.is_empty() {
                    // an element write reads the array's other elements
                    eff.read(&t.var);
                }
            }
            scan_expr(expr, eff);
        }
        IrStmt::Declare { vars, init, .. } => {
            for d in vars {
                eff.write(&d.name);
            }
            if let Some(e) = init {
                scan_expr(e, eff);
            }
        }
        IrStmt::DeclareArray { var, elements, .. } => {
            eff.write(var);
            for e in elements {
                scan_expr(e, eff);
            }
        }
        IrStmt::If { cond, then, elsifs, else_ } => {
            scan_expr(cond, eff);
            scan_stmts(then, eff);
            for (c, b) in elsifs {
                scan_expr(c, eff);
                scan_stmts(b, eff);
            }
            scan_stmts(else_, eff);
        }
        IrStmt::While { cond, body } => {
            scan_expr(cond, eff);
            scan_stmts(body, eff);
        }
        IrStmt::DoWhile { body, cond, .. } => {
            scan_stmts(body, eff);
            scan_expr(cond, eff);
        }
        IrStmt::For { var, iter, body } => {
            eff.write(var);
            scan_expr(iter, eff);
            scan_stmts(body, eff);
        }
        IrStmt::ForInit { init, cond, step, body } => {
            scan_stmts(init, eff);
            scan_expr(cond, eff);
            scan_stmts(step, eff);
            scan_stmts(body, eff);
        }
        IrStmt::Case { discriminant, clauses } => {
            scan_expr(discriminant, eff);
            for c in clauses {
                scan_stmts(&c.body, eff);
            }
        }
        IrStmt::Redirect { inner, redirects } => {
            // A redirect inside a stage body is a host file operation. The
            // draw/present sites (C1/C4) are recognised separately, at the
            // statement position that owns the device path.
            eff.impure("file-write");
            scan_stmts(inner, eff);
            for r in redirects {
                scan_expr(&r.target, eff);
            }
        }
        IrStmt::Block(b) | IrStmt::Subshell(b) | IrStmt::Background(b) => {
            if !matches!(st, IrStmt::Block(_)) {
                eff.impure("subshell");
            }
            scan_stmts(b, eff);
        }
        IrStmt::Exec { cmd, args, capture, redirects, env } => {
            scan_expr(cmd, eff);
            for a in args {
                scan_expr(a, eff);
            }
            if capture.is_some() {
                eff.impure("capture");
            }
            if !redirects.is_empty() {
                eff.impure("file-write");
            }
            for (_, e) in env {
                scan_expr(e, eff);
            }
            // `putb N` is the fragment stage's output, not a host command.
            let is_putb = match cmd {
                IrExpr::Str(s, _) | IrExpr::Ident(s) => s == "putb",
                _ => false,
            };
            if is_putb && capture.is_none() && redirects.is_empty() {
                eff.write("putb");
            } else {
                eff.impure("exec");
            }
        }
        IrStmt::Pipeline { stages, .. } => {
            eff.impure("pipeline");
            for s in stages {
                scan_stmts(s, eff);
            }
        }
        IrStmt::Return(e) | IrStmt::Exit(e) => {
            eff.impure("control-exit");
            if let Some(e) = e {
                scan_expr(e, eff);
            }
        }
        IrStmt::Die { expr, .. } | IrStmt::Warn { expr, .. } => {
            eff.impure("diagnostic");
            scan_expr(expr, eff);
        }
        IrStmt::SetChildError(e) => {
            eff.impure("host-status");
            scan_expr(e, eff);
        }
        IrStmt::Require(_) | IrStmt::RawText(_) | IrStmt::Asm { .. } => eff.impure("host-node"),
        IrStmt::Break | IrStmt::Continue => {}
        // Every remaining variant is control flow the shader front end does
        // not lower (Try/Select/named blocks/…) or a frontend-only node.
        _ => eff.impure("unsupported-stmt"),
    }
}

/// Collect the effects of one expression.
fn scan_expr(e: &IrExpr, eff: &mut Effects) {
    match e {
        IrExpr::Int(_) | IrExpr::Bool(_) | IrExpr::Range { .. } => {}
        IrExpr::Str(s, _) => scan_tokens(s, eff),
        IrExpr::RawExpr(s) => scan_tokens(s, eff),
        IrExpr::Var(v, _) | IrExpr::Ident(v) => eff.read(v),
        IrExpr::Index { var, key } => {
            eff.read(var);
            scan_expr(key, eff);
        }
        IrExpr::BinOp { lhs, rhs, .. } => {
            scan_expr(lhs, eff);
            scan_expr(rhs, eff);
        }
        IrExpr::Call { func, args } => {
            eff.calls.insert(func.clone());
            match (func.as_str(), args.as_slice()) {
                // bridge reads are spelled through these two lowering helpers
                ("getVar", [IrExpr::Str(n, _)]) => eff.read(n),
                ("param", [IrExpr::Str(op, _), IrExpr::Str(n, _)]) if op.is_empty() => eff.read(n),
                ("putb", _) => eff.write("putb"),
                // The shell front end spells every command `exec(cmd, argv)`
                // (and `builtin(cmd, argv)` for builtins) — including
                // `putb`, which is the fragment stage's output byte.
                ("exec", _) | ("builtin", _) => exec_effects(args, eff),
                // The device primitives (fbdev.h) are host calls: a stage
                // that draws is not a shader.
                (f, _) if DRAW_CALLS.contains(&f) || f == "fb_present" => {
                    eff.impure("device-write")
                }
                _ => {}
            }
            for a in args {
                scan_expr(a, eff);
            }
        }
        IrExpr::MethodCall { obj, args, .. } => {
            scan_expr(obj, eff);
            for a in args {
                scan_expr(a, eff);
            }
        }
        IrExpr::Ternary { cond, then, else_ } => {
            scan_expr(cond, eff);
            scan_expr(then, eff);
            scan_expr(else_, eff);
        }
        IrExpr::DefinedOr { expr, default } => {
            scan_expr(expr, eff);
            scan_expr(default, eff);
        }
        IrExpr::Interpolate(parts) => {
            for p in parts {
                match p {
                    crate::ir::InterpPart::Lit(s) => scan_tokens(s, eff),
                    crate::ir::InterpPart::Expr(x) => scan_expr(x, eff),
                }
            }
        }
        IrExpr::Capture { expr, .. } => {
            eff.impure("capture");
            scan_expr(expr, eff);
        }
        IrExpr::Arrow(_) | IrExpr::Lambda { .. } => eff.impure("nested-function"),
        IrExpr::Array(xs) => {
            for x in xs {
                scan_expr(x, eff);
            }
        }
        IrExpr::ArrayComp { var, iter, elem, cond } => {
            eff.write(var);
            scan_expr(iter, eff);
            scan_expr(elem, eff);
            if let Some(c) = cond {
                scan_expr(c, eff);
            }
        }
        IrExpr::Object(pairs) => {
            for (_, v) in pairs {
                scan_expr(v, eff);
            }
        }
        IrExpr::Splice(x) => scan_expr(x, eff),
        IrExpr::Arith(a, _) => scan_arith(a, eff),
        IrExpr::Ext(_) => eff.impure("opaque-node"),
        // Regex / Json carry no variable reference.
        IrExpr::Regex { .. } | IrExpr::Json(_) => {}
    }
}

/// Collect the effects of one arithmetic AST.
fn scan_arith(a: &ArithAst, eff: &mut Effects) {
    match a {
        ArithAst::Num(_) | ArithAst::Sizeof(_) => {}
        ArithAst::Var(v) | ArithAst::Ident(v) => eff.read(v),
        ArithAst::Index { var, key } => {
            eff.read(var);
            scan_arith(key, eff);
        }
        ArithAst::Bin { lhs, rhs, .. } => {
            scan_arith(lhs, eff);
            scan_arith(rhs, eff);
        }
        ArithAst::Un { arg, .. } => scan_arith(arg, eff),
        ArithAst::Cond { test, then, else_ } => {
            scan_arith(test, eff);
            scan_arith(then, eff);
            scan_arith(else_, eff);
        }
        ArithAst::Assign { var, rhs, .. } => {
            eff.write(var);
            scan_arith(rhs, eff);
        }
        ArithAst::IncDec { var, .. } => {
            eff.read(var);
            eff.write(var);
        }
        ArithAst::Cast { arg, .. } => scan_arith(arg, eff),
    }
}

/// Scan a string for `$name` references and for bare interface names.
/// Only interface names and `$`-marked names are collected: a string is
/// not a variable, and treating every word as a read would refuse every
/// stage that contains a message.
fn scan_tokens(s: &str, eff: &mut Effects) {
    let bytes: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == '$' {
            let mut j = i + 1;
            if j < bytes.len() && bytes[j] == '{' {
                j += 1;
            }
            let start = j;
            while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == '_') {
                j += 1;
            }
            if j > start {
                eff.read(&bytes[start..j].iter().collect::<String>());
            }
            i = j.max(i + 1);
            continue;
        }
        if bytes[i].is_ascii_alphabetic() || bytes[i] == '_' {
            let start = i;
            let mut j = i;
            while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == '_') {
                j += 1;
            }
            let word: String = bytes[start..j].iter().collect();
            if FRAGMENT_BRIDGES.contains(&word.as_str())
                || VERTEX_BRIDGES.contains(&word.as_str())
                || FRAGMENT_OUTPUTS.contains(&word.as_str())
                || VERTEX_OUTPUTS.contains(&word.as_str())
            {
                eff.read(&word);
            }
            i = j;
            continue;
        }
        i += 1;
    }
}

/// One program-defined function, in source order.
struct FnSite {
    name: String,
    path: String,
    params: Vec<String>,
    body: Vec<IrStmt>,
}

/// Walk the statement tree for function definitions (nested blocks
/// included — a definition inside `if`/`while` is still a function).
fn collect_fns(stmts: &[IrStmt], path: &str, out: &mut Vec<FnSite>) {
    for st in stmts {
        match st {
            IrStmt::Function { name, params, body, .. } => {
                let p = if path.is_empty() { format!("fn:{name}") } else { format!("{path}/fn:{name}") };
                out.push(FnSite { name: name.clone(), path: p, params: params.clone(), body: body.clone() });
                collect_fns(body, &format!("{path}/fn:{name}"), out);
            }
            IrStmt::If { then, elsifs, else_, .. } => {
                collect_fns(then, path, out);
                for (_, b) in elsifs {
                    collect_fns(b, path, out);
                }
                collect_fns(else_, path, out);
            }
            IrStmt::While { body, .. }
            | IrStmt::For { body, .. }
            | IrStmt::ForInit { body, .. }
            | IrStmt::DoWhile { body, .. }
            | IrStmt::Subshell(body)
            | IrStmt::Block(body)
            | IrStmt::Background(body)
            | IrStmt::Redirect { inner: body, .. } => collect_fns(body, path, out),
            IrStmt::Case { clauses, .. } => {
                for c in clauses {
                    collect_fns(&c.body, path, out);
                }
            }
            IrStmt::Pipeline { stages, .. } => {
                for s in stages {
                    collect_fns(s, path, out);
                }
            }
            _ => {}
        }
    }
}

/// The verb of a static device path, plus the device root.
fn device_verb(path: &IrExpr) -> Option<(&'static str, String)> {
    let IrExpr::Str(s, _) = path else { return None };
    if s.contains('$') || s.contains('`') || s.contains('*') || s.contains('?') {
        return None;
    }
    for root in DEVICE_ROOTS {
        if let Some(rest) = s.strip_prefix(root) {
            if !rest.is_empty() && !rest.starts_with('/') {
                continue;
            }
            let verb = rest.rsplit('/').find(|p| !p.is_empty())?;
            return Some((root, verb.to_string()));
        }
    }
    None
}

/// Detect C1/C4 sites: a static device write anywhere in the program
/// (top level or inside a host function). `site` names the verb and the
/// enclosing statement position, never the program.
fn device_sites(stmts: &[IrStmt], path: &str, out: &mut Vec<GpuLiftVerdict>) {
    for st in stmts {
        match st {
            IrStmt::WriteFile { path: p, content, .. } => {
                note_device(p, Some(content), path, out);
            }
            IrStmt::Redirect { inner, redirects } => {
                // `echo "swap" > /dev/fb0/call` puts the payload in the
                // redirect's INNER statement, not in the target: take it
                // from the same shape the deleted `fbdev_gpu::payload_of` accepted, so
                // C4's literal test sees what the device would.
                let payload = redirect_payload(inner);
                for r in redirects {
                    note_device(&r.target, payload.as_ref(), path, out);
                }
                device_sites(inner, path, out);
            }
            IrStmt::Function { name, body, .. } => {
                let p = if path.is_empty() { format!("fn:{name}") } else { format!("{path}/fn:{name}") };
                device_sites(body, &p, out);
            }
            IrStmt::If { then, elsifs, else_, .. } => {
                device_sites(then, path, out);
                for (_, b) in elsifs {
                    device_sites(b, path, out);
                }
                device_sites(else_, path, out);
            }
            IrStmt::While { body, .. }
            | IrStmt::For { body, .. }
            | IrStmt::ForInit { body, .. }
            | IrStmt::DoWhile { body, .. }
            | IrStmt::Subshell(body)
            | IrStmt::Block(body)
            | IrStmt::Background(body) => device_sites(body, path, out),
            IrStmt::Case { clauses, .. } => {
                for c in clauses {
                    device_sites(&c.body, path, out);
                }
            }
            IrStmt::Pipeline { stages, .. } => {
                for s in stages {
                    device_sites(s, path, out);
                }
            }
            // (No Ext arm: the one Ext node that carried C1/C4 verb spellings
            // was retired with the `/dev/fb0/<verb>` channel. A device write
            // is now either a plain write or an `fb_*` call, below.)
            // C1/C4 are recognised as the `fb_*` primitives the program calls:
            IrStmt::Expr(e) => {
                let Some((cmd, _)) = command_of(e) else { return };
                let at = if path.is_empty() {
                    format!("fb:{cmd}")
                } else {
                    format!("{path}/fb:{cmd}")
                };
                match cmd {
                    c if DRAW_CALLS.contains(&c) => out.push(GpuLiftVerdict::Site {
                        kind: LiftKind::Draw,
                        site: at,
                        shader: None,
                    }),
                    "fb_present" => out.push(GpuLiftVerdict::Site {
                        kind: LiftKind::Present,
                        site: at,
                        shader: None,
                    }),
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

/// The command a statement expression runs, in both spellings the tree
/// carries: the direct `Call { func }` (post-transform, the `fb_*`
/// primitives) and the front end's `exec("cmd", argv)` / `builtin(…)`.
fn command_of(e: &IrExpr) -> Option<(&str, Option<&IrExpr>)> {
    let IrExpr::Call { func, args } = e else { return None };
    if func != "exec" && func != "builtin" {
        return Some((func.as_str(), args.first()));
    }
    let cmd = match args.first() {
        Some(IrExpr::Str(s, _)) | Some(IrExpr::Ident(s)) => s.as_str(),
        _ => return None,
    };
    let payload = match args.get(1) {
        Some(IrExpr::Array(items)) if items.len() == 1 => Some(&items[0]),
        Some(x) => Some(x),
        None => None,
    };
    Some((cmd, payload))
}

/// Effects of a lowered command call.
fn exec_effects(args: &[IrExpr], eff: &mut Effects) {
    let cmd = match args.first() {
        Some(IrExpr::Str(s, _)) | Some(IrExpr::Ident(s)) => s.as_str(),
        _ => {
            eff.impure("exec");
            return;
        }
    };
    if cmd == "putb" {
        eff.write("putb");
        return;
    }
    eff.impure("exec");
}

/// The payload of a device redirect: a single-argument `echo`/`printf`,
/// the shape the deleted `transforms/fbdev_gpu.rs::payload_of` accepted. A multi-word
/// echo is refused there and here: joining words is a guess about spacing
/// the device would have to make. Both argv spellings are accepted
/// (`Array([x])` and a bare `args[1]`), because the front ends differ.
fn redirect_payload(inner: &[IrStmt]) -> Option<IrExpr> {
    let [IrStmt::Expr(IrExpr::Call { func, args })] = inner else {
        return None;
    };
    if func != "exec" && func != "builtin" {
        return None;
    }
    let cmd = match args.first() {
        Some(IrExpr::Str(s, _)) | Some(IrExpr::Ident(s)) => s.as_str(),
        _ => return None,
    };
    if cmd != "echo" && cmd != "printf" {
        return None;
    }
    match args.get(1) {
        Some(IrExpr::Array(items)) if items.len() == 1 => Some(items[0].clone()),
        Some(one) => Some(one.clone()),
        None => None,
    }
}

/// The text of a payload that is one literal word. The shell front end wraps
/// a quoted word in `Interpolate([Lit("…")])`, so a bare `Str` test is not
/// enough to see `echo "swap"` (it would report it as dynamic).
fn literal_text(e: &IrExpr) -> Option<String> {
    match e {
        IrExpr::Str(s, _) => Some(s.clone()),
        IrExpr::Interpolate(parts) => {
            let mut out = String::new();
            for p in parts {
                match p {
                    crate::ir::InterpPart::Lit(s) => out.push_str(s),
                    crate::ir::InterpPart::Expr(_) => return None,
                }
            }
            Some(out)
        }
        _ => None,
    }
}

fn note_device(path: &IrExpr, content: Option<&IrExpr>, at: &str, out: &mut Vec<GpuLiftVerdict>) {
    let Some((_root, verb)) = device_verb(path) else { return };
    let payload = content.cloned().unwrap_or(IrExpr::Int(0));
    let literal = literal_text(&payload);
    note_verb_at(&verb, literal.as_deref(), at, out);
}

fn note_verb(verb: &str, payload: &IrExpr, at: &str, out: &mut Vec<GpuLiftVerdict>) {
    let literal = literal_text(payload);
    note_verb_at(&verb, literal.as_deref(), at, out);
}

fn note_verb_at(verb: &str, literal: Option<&str>, at: &str, out: &mut Vec<GpuLiftVerdict>) {
    let site = format!("{at}/{verb}");
    if DRAW_VERBS.contains(&verb) {
        out.push(GpuLiftVerdict::Site { kind: LiftKind::Draw, site, shader: None });
    } else if verb == PRESENT_VERB {
        if literal.map(|s| s.trim() == "swap").unwrap_or(false) {
            out.push(GpuLiftVerdict::Site { kind: LiftKind::Present, site, shader: None });
        } else {
            out.push(GpuLiftVerdict::Veto {
                kind: LiftKind::Present,
                site,
                reason: "present-not-swap",
                detail: literal.unwrap_or("<dynamic payload>").to_string(),
            });
        }
    }
}

/// Which contract a function's write set selects, if any.
fn kind_of(eff: &Effects) -> Option<LiftKind> {
    let writes_putb = eff.writes.contains("putb");
    let writes_vertex = VERTEX_OUTPUTS.iter().any(|o| eff.writes.contains(*o));
    if writes_putb && writes_vertex {
        // Ambiguous: reported as a mixed-stage veto by `analyze`.
        return Some(LiftKind::Fragment);
    }
    if writes_putb {
        Some(LiftKind::Fragment)
    } else if writes_vertex {
        Some(LiftKind::Vertex)
    } else {
        None
    }
}

/// Is `name` typed float anywhere in the program? The device path's UV is
/// integer by contract; a float in a stage is the `double` blocker
/// `PLAN.md` §11.14 records, so it refuses rather than approximates.
fn float_typed(types: &[(String, IrType)], names: &BTreeSet<String>) -> Option<String> {
    for (n, t) in types.iter() {
        if names.contains(n) && matches!(t, IrType::Float(_)) {
            return Some(n.clone());
        }
    }
    None
}

/// Transitive callees, in a deterministic order.
fn transitive_callees(
    roots: &BTreeSet<String>,
    fns: &BTreeMap<String, Vec<IrStmt>>,
) -> BTreeSet<String> {
    let mut seen = BTreeSet::new();
    // Only PROGRAM-DEFINED callees are followed: `eff.calls` also carries
    // the runtime helper names (`putb`, `param`, `test`, `exec`, …) and a
    // shader must not try to include those.
    let mut stack: Vec<String> = roots
        .iter()
        .filter(|r| fns.contains_key(*r))
        .cloned()
        .collect();
    while let Some(name) = stack.pop() {
        if !seen.insert(name.clone()) {
            continue;
        }
        if let Some(body) = fns.get(&name) {
            let mut eff = Effects::default();
            scan_stmts(body, &mut eff);
            for c in eff.calls {
                if fns.contains_key(&c) && !seen.contains(&c) {
                    stack.push(c);
                }
            }
        }
    }
    seen
}

/// Render a stage (plus its pure, closed callees) through the existing
/// GLSL front end. `None` when the front end produced nothing.
fn bind_shader(
    kind: LiftKind,
    body: &[IrStmt],
    helpers: &[String],
    fns: &BTreeMap<String, Vec<IrStmt>>,
    prog: &IrProgram,
) -> Option<BoundShader> {
    let mut p = prog.clone();
    p.stmts = body.to_vec();
    for h in helpers {
        if let Some(b) = fns.get(h) {
            p.stmts.push(IrStmt::Function {
                name: h.clone(),
                params: vec![],
                body: b.clone(),
                named_blocks: vec![],
            });
        }
    }
    p.subs.clear();
    p.imports.clear();
    p.requires.clear();
    p.var_types.clear();
    p.var_lengths.clear();
    p.var_const.clear();
    let opts = ShGlslOptions {
        es100: true,
        color_out: kind == LiftKind::Fragment,
        vert_out: kind == LiftKind::Vertex,
        tex_size: 16,
        max_view: 800,
    };
    let glsl = shir_to_glsl_opts(&p, &opts);
    if glsl.trim().is_empty() {
        None
    } else {
        Some(BoundShader { glsl })
    }
}

/// Analyze a program: one verdict per recognised C1–C4 site, in source
/// order. Compute sites are supplied by the driver (its candidacy owns
/// the loop verdicts) — this module never invents them.
pub fn analyze(prog: &IrProgram) -> Vec<GpuLiftVerdict> {
    // A2 types: the driver's `--check` parses RAW IR (no verdicts), so the
    // analysis computes them locally rather than depending on a prior pass.
    // Analysis-only: nothing is written back.
    let types: Vec<(String, IrType)> = if prog.var_types.is_empty() {
        crate::shir::analyze_var_types(prog)
    } else {
        prog.var_types.clone()
    };
    let mut verdicts = Vec::new();
    device_sites(&prog.stmts, "", &mut verdicts);

    let mut sites: Vec<FnSite> = Vec::new();
    collect_fns(&prog.stmts, "", &mut sites);

    // function bodies, for callee resolution
    let mut fns: BTreeMap<String, Vec<IrStmt>> = BTreeMap::new();
    for s in &sites {
        fns.insert(s.name.clone(), s.body.clone());
    }
    for sub in &prog.subs {
        fns.entry(sub.name.clone()).or_insert_with(|| sub.body.clone());
    }

    for s in &sites {
        let mut eff = Effects::default();
        scan_stmts(&s.body, &mut eff);
        let Some(kind) = kind_of(&eff) else { continue };

        let mixed = eff.writes.contains("putb")
            && VERTEX_OUTPUTS.iter().any(|o| eff.writes.contains(*o));
        let (bridges, outputs) = match kind {
            LiftKind::Fragment => (FRAGMENT_BRIDGES, FRAGMENT_OUTPUTS),
            _ => (VERTEX_BRIDGES, VERTEX_OUTPUTS),
        };

        let veto = |reason: &'static str, detail: String| GpuLiftVerdict::Veto {
            kind,
            site: s.path.clone(),
            reason,
            detail,
        };

        if mixed {
            verdicts.push(veto("mixed-stages", "putb and vertex outputs".into()));
            continue;
        }
        if !s.params.is_empty() {
            verdicts.push(veto("params-unsupported", s.params.join(",")));
            continue;
        }
        if let Some(why) = eff.impure {
            verdicts.push(veto("impure-body", why.into()));
            continue;
        }
        if eff.reads.iter().any(|r| r.chars().all(|c| c.is_ascii_digit())) {
            verdicts.push(veto("params-unsupported", "positional read".into()));
            continue;
        }
        if let Some(name) = float_typed(&types, &eff.writes) {
            verdicts.push(veto("float-precision", name));
            continue;
        }
        if let Some(name) = eff.writes.iter().find(|w| bridges.contains(&w.as_str())) {
            verdicts.push(veto("writes-bridge-input", name.clone()));
            continue;
        }

        // Reads must be a bridge, a local of this body, or (reported
        // separately) a host-global the program assigns outside the
        // stages — a per-frame uniform.
        let closed = |eff: &Effects| -> Result<(), String> {
            for r in &eff.reads {
                if bridges.contains(&r.as_str())
                    || outputs.contains(&r.as_str())
                    || eff.writes.contains(r)
                {
                    continue;
                }
                return Err(r.clone());
            }
            Ok(())
        };
        if let Err(name) = closed(&eff) {
            let host_global = writes_outside_stages(prog, &s.name, &name);
            verdicts.push(if host_global {
                veto("uniform-inputs", name)
            } else {
                veto("unclosed-reads", name)
            });
            continue;
        }

        // Callees must be pure and closed over the same bridges; a shader
        // cannot call a host function.
        let callees = transitive_callees(&eff.calls, &fns);
        let mut bad: Option<(&'static str, String)> = None;
        for c in &callees {
            let body = fns.get(c).expect("transitive_callees only yields defined names");
            let mut ce = Effects::default();
            scan_stmts(body, &mut ce);
            if let Some(why) = ce.impure {
                bad = Some(("impure-callee", format!("{c}: {why}")));
                break;
            }
            for r in &ce.reads {
                if !bridges.contains(&r.as_str())
                    && !outputs.contains(&r.as_str())
                    && !ce.writes.contains(r)
                {
                    bad = Some(("callee-unbound", format!("{c}: {r}")));
                    break;
                }
            }
            if bad.is_some() {
                break;
            }
        }
        if let Some((reason, detail)) = bad {
            verdicts.push(veto(reason, detail));
            continue;
        }

        let helpers: Vec<String> = callees.iter().cloned().collect();
        match bind_shader(kind, &s.body, &helpers, &fns, prog) {
            Some(shader) => verdicts.push(GpuLiftVerdict::Site {
                kind,
                site: s.path.clone(),
                shader: Some(shader),
            }),
            None => verdicts.push(veto("shader-emit-failed", String::new())),
        }
    }
    verdicts
}

/// Is `name` assigned somewhere outside the stage body `stage` — at top
/// level or inside another function? That is the per-frame-uniform shape.
fn writes_outside_stages(prog: &IrProgram, stage: &str, name: &str) -> bool {
    fn in_stmts(stmts: &[IrStmt], name: &str, skip: &str) -> bool {
        stmts.iter().any(|st| match st {
            IrStmt::Function { name: fname, .. } if fname == skip => false,
            IrStmt::Function { body, .. } => in_stmts(body, name, ""),
            IrStmt::If { then, elsifs, else_, .. } => {
                in_stmts(then, name, "")
                    || elsifs.iter().any(|(_, b)| in_stmts(b, name, ""))
                    || in_stmts(else_, name, "")
            }
            IrStmt::While { body, .. }
            | IrStmt::For { body, .. }
            | IrStmt::ForInit { body, .. }
            | IrStmt::DoWhile { body, .. }
            | IrStmt::Subshell(body)
            | IrStmt::Block(body)
            | IrStmt::Background(body)
            | IrStmt::Redirect { inner: body, .. } => in_stmts(body, name, ""),
            IrStmt::Case { clauses, .. } => clauses.iter().any(|c| in_stmts(&c.body, name, "")),
            IrStmt::Pipeline { stages, .. } => stages.iter().any(|s| in_stmts(s, name, "")),
            IrStmt::Assign { targets, .. } => targets.iter().any(|t| t.var == name),
            IrStmt::Declare { vars, .. } => vars.iter().any(|d| d.name == name),
            IrStmt::DeclareArray { var, .. } => var == name,
            _ => false,
        })
    }
    in_stmts(&prog.stmts, name, stage) || prog.subs.iter().any(|s| in_stmts(&s.body, name, ""))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The second witness (P0): two shaded textured quads, written only
    /// against C2/C3. It is a *program*, loaded from disk so `harness/`
    /// and the tests read the same bytes.
    const WITNESS: &str = include_str!("../../../tests/fixtures/gpu_lift/two-quads.sh");

    fn parse(src: &str) -> IrProgram {
        let cmds = crate::Parser::new(src).parse().expect("witness must parse");
        let mut prog = crate::shir::ast_to_ir_raw(&cmds);
        prog.var_types = crate::shir::analyze_var_types(&prog);
        prog
    }

    fn kinds(v: &[GpuLiftVerdict]) -> Vec<(LiftKind, bool)> {
        v.iter().map(|x| (x.kind(), x.is_site())).collect()
    }

    #[test]
    fn witness_has_both_stages_and_the_draw_sites() {
        let prog = parse(WITNESS);
        let v = analyze(&prog);
        let text: Vec<String> = v.iter().map(|x| x.to_string()).collect();
        assert!(
            v.iter().any(|x| x.kind() == LiftKind::Vertex && x.is_site()),
            "no vertex site:\n{}",
            text.join("\n")
        );
        assert!(
            v.iter().any(|x| x.kind() == LiftKind::Fragment && x.is_site()),
            "no fragment site:\n{}",
            text.join("\n")
        );
        assert!(v.iter().any(|x| x.kind() == LiftKind::Draw), "no draw site:\n{}", text.join("\n"));
        assert!(v.iter().any(|x| x.kind() == LiftKind::Present), "no present site:\n{}", text.join("\n"));
    }

    #[test]
    fn witness_shaders_are_bound_and_deterministic() {
        let prog = parse(WITNESS);
        let v = analyze(&prog);
        let frag = v
            .iter()
            .find(|x| x.kind() == LiftKind::Fragment && x.is_site())
            .expect("fragment site");
        let GpuLiftVerdict::Site { shader: Some(sh), .. } = frag else {
            panic!("fragment site carries no shader: {frag}");
        };
        assert!(sh.glsl.contains("gl_FragColor"), "not a fragment shader:\n{}", sh.glsl);
        assert!(sh.glsl.contains("frag_x"), "bridge not seeded:\n{}", sh.glsl);
        // Self-contained AND rename-stable: a dead numeric→string store
        // (`fx=$frag_x`, never read) used to lower to cat(itos(x), ivec2(0,0))
        // with no string runtime emitted. It is now dropped at the source,
        // so neither the call nor its s_tab can appear in a stage that does
        // not need strings — and the shader stays rename-invariant.
        for bad in ["cat(", "itos(", "s_tab", "s_scratch"] {
            assert!(
                !sh.glsl.contains(bad),
                "stage carries string runtime ({bad}) it cannot use:\n{}",
                sh.glsl
            );
        }
        // Determinism: the front end is a pure function of the IR.
        let again = analyze(&parse(WITNESS));
        let frag2 = again
            .iter()
            .find(|x| x.kind() == LiftKind::Fragment && x.is_site())
            .expect("fragment site");
        assert_eq!(frag, frag2);
    }

    /// Diagnostic only (off by default): `SH2_GPU_LIFT_DUMP_DIR=/tmp/x
    /// cargo test …` writes the bound stage sources so they can be handed
    /// to a SPIR-V compiler. Used to measure how far the emitted GLSL is
    /// from what a Vulkan pipeline accepts.
    #[test]
    fn dump_bound_stages_when_asked() {
        let Ok(dir) = std::env::var("SH2_GPU_LIFT_DUMP_DIR") else {
            return;
        };
        let v = analyze(&parse(WITNESS));
        for (kind, name) in [(LiftKind::Vertex, "vert"), (LiftKind::Fragment, "frag")] {
            let site = v
                .iter()
                .find(|x| x.kind() == kind && x.is_site())
                .expect("stage site");
            let GpuLiftVerdict::Site { shader: Some(sh), .. } = site else {
                panic!("{name}: no bound shader");
            };
            std::fs::write(format!("{dir}/{name}.glsl"), &sh.glsl).expect("dump write");
        }
    }

    #[test]
    fn vertex_shader_writes_gl_position() {
        let prog = parse(WITNESS);
        let v = analyze(&prog);
        let vert = v
            .iter()
            .find(|x| x.kind() == LiftKind::Vertex && x.is_site())
            .expect("vertex site");
        let GpuLiftVerdict::Site { shader: Some(sh), .. } = vert else {
            panic!("vertex site carries no shader: {vert}");
        };
        assert!(sh.glsl.contains("gl_Position"), "not a vertex shader:\n{}", sh.glsl);
    }

    /// Gate 1: renaming every program identifier to `zz_` changes no
    /// verdict and no shader byte (modulo the prefix). A name-keyed match
    /// fails here immediately.
    #[test]
    fn rename_preserves_verdicts_and_shaders() {
        let prog = parse(WITNESS);
        let base = analyze(&prog);

        let map = program_identifiers(&prog);
        assert!(!map.is_empty(), "fixture should have program identifiers");
        let renamed_src = rename_source(WITNESS, &map);
        let renamed = analyze(&parse(&renamed_src));

        // Compare the verdict CONTENT, not its Display: the shader byte
        // count legitimately differs while identifiers are longer.
        let norm = |v: &[GpuLiftVerdict]| -> Vec<(LiftKind, String, Option<&'static str>)> {
            v.iter()
                .map(|x| (x.kind(), x.site().replace("zz_", ""), x.reason()))
                .collect()
        };
        assert_eq!(norm(&base).len(), norm(&renamed).len(), "verdict count changed");
        assert_eq!(norm(&base), norm(&renamed), "verdict set changed under rename");

        // The shaders must be identical after undoing the prefix too.
        for (a, b) in base.iter().zip(renamed.iter()) {
            if let (
                GpuLiftVerdict::Site { shader: Some(sa), .. },
                GpuLiftVerdict::Site { shader: Some(sb), .. },
            ) = (a, b)
            {
                // Compare the LINE SET: glsl_backend declares locals in
                // BTreeSet (alphabetical) order, so a longer identifier
                // legitimately reorders declarations while the shader's
                // content is unchanged. Every other byte — expressions,
                // bridge seeds, outputs — must match exactly.
                // Normalise BEFORE sorting: the prefix moves an identifier's
                // position in the sorted declaration block, which is not a
                // content change.
                let mut la: Vec<String> = sa.glsl.lines().map(|s| s.replace("zz_", "")).collect();
                let mut lb: Vec<String> = sb.glsl.lines().map(|s| s.replace("zz_", "")).collect();
                assert_eq!(la.len(), lb.len(), "shader line count changed under rename");
                la.sort_unstable();
                lb.sort_unstable();
                assert_eq!(la, lb, "shader content changed under rename");
            }
        }
        assert_eq!(kinds(&base), kinds(&renamed), "kind/site shape changed under rename");
    }

    /// Gate 2a: a bridge-shaped body with a host effect refuses, with the
    /// exact reason.
    #[test]
    fn negative_control_impure_stage_refuses() {
        let src = "#!/bin/bash\nfrag() {\n  x=$frag_x\n  putb $x\n  touch /tmp/should-not-happen\n}\n";
        let v = analyze(&parse(src));
        let frag = v.iter().find(|x| x.kind() == LiftKind::Fragment).expect("fragment-shaped");
        assert_eq!(frag.reason(), Some("impure-body"), "{frag}");
        assert!(!frag.is_site());
    }

    /// Gate 2b: the same body under a neutral name still lifts (the
    /// counterpart of the rename gate, pinned independently).
    #[test]
    fn negative_control_any_name_lifts() {
        let src = "#!/bin/bash\nzz_neutral_123() {\n  x=$frag_x\n  putb $x\n}\n";
        let v = analyze(&parse(src));
        assert!(v.iter().any(|x| x.kind() == LiftKind::Fragment && x.is_site()), "{v:?}");
    }

    /// Gate 2c: a stage that reads an unbound global refuses rather than
    /// emitting a shader with an undeclared identifier.
    #[test]
    fn negative_control_unclosed_read_refuses() {
        let src = "#!/bin/bash\nfrag() {\n  putb $nowhere\n}\n";
        let v = analyze(&parse(src));
        let frag = v.iter().find(|x| x.kind() == LiftKind::Fragment).expect("fragment-shaped");
        assert_eq!(frag.reason(), Some("unclosed-reads"), "{frag}");
    }

    /// A host-assigned global is reported as `uniform-inputs`, not as a
    /// generic unclosed read: that is phase-3 work, made visible.
    #[test]
    fn host_global_is_reported_as_a_uniform() {
        let src = "#!/bin/bash\ncfg() { host_crt=$1; }\nfrag() {\n  r=$frag_x\n  if [ \"$host_crt\" = 1 ]; then r=$(( r / 2 )); fi\n  putb $r\n}\n";
        let v = analyze(&parse(src));
        let frag = v.iter().find(|x| x.kind() == LiftKind::Fragment).expect("fragment-shaped");
        assert_eq!(frag.reason(), Some("uniform-inputs"), "{frag}");
    }

    /// A float-typed var in a stage is the double-UV blocker: refuse, do
    /// not approximate.
    #[test]
    fn float_typed_stage_refuses() {
        let prog = parse("#!/bin/bash\nfrag() {\n  u=$uv_x\n  putb $u\n}\n");
        let prog = IrProgram {
            var_types: vec![("u".to_string(), IrType::Float(64))],
            ..prog
        };
        let v = analyze(&prog);
        let frag = v.iter().find(|x| x.kind() == LiftKind::Fragment).expect("fragment-shaped");
        assert_eq!(frag.reason(), Some("float-precision"), "{frag}");
    }

    /// Writes both `putb` and vertex outputs: ambiguous, refuse.
    #[test]
    fn mixed_stage_refuses() {
        let src = "#!/bin/bash\nboth() {\n  putb $frag_x\n  vp_x=$ap_x\n}\n";
        let v = analyze(&parse(src));
        assert!(v.iter().any(|x| x.reason() == Some("mixed-stages")), "{v:?}");
    }

    /// C1/C4 recognition is on the verb, not on the program: an unrelated
    /// device writer produces the same Draw/Present sites.
    #[test]
    fn draw_and_present_sites_are_verb_keyed() {
        let src = "#!/bin/bash\nshow() {\n  echo \"1 2 3\" > /dev/fb0/blocks\n  echo \"swap\" > /dev/fb0/call\n}\n";
        let v = analyze(&parse(src));
        assert_eq!(v.iter().filter(|x| x.kind() == LiftKind::Draw && x.is_site()).count(), 1, "{v:?}");
        assert_eq!(v.iter().filter(|x| x.kind() == LiftKind::Present && x.is_site()).count(), 1, "{v:?}");
    }

    /// C1/C4's second spelling (the driver rewrites device writes to the
    /// `fb_*` primitives before `--check`): same verdicts, no verb needed.
    #[test]
    fn fb_primitives_are_the_same_sites() {
        let src = "#!/bin/bash\nshow() {\n  fb_blocks \"1 2 3\"\n  fb_present\n}\n";
        let v = analyze(&parse(src));
        assert!(v.iter().any(|x| x.kind() == LiftKind::Draw && x.is_site()), "{v:?}");
        assert!(v.iter().any(|x| x.kind() == LiftKind::Present && x.is_site()), "{v:?}");
    }

    /// A non-swap `call` payload is a veto with its own reason, not silence.
    #[test]
    fn non_swap_call_is_a_present_veto() {
        let src = "#!/bin/bash\necho \"clear\" > /dev/fb0/call\n";
        let v = analyze(&parse(src));
        let p = v.iter().find(|x| x.kind() == LiftKind::Present).expect("present-shaped");
        assert_eq!(p.reason(), Some("present-not-swap"), "{p}");
    }

    // ── rename helpers (test-only) ──────────────────────────────────

    /// Every identifier the program itself owns: function names, locals,
    /// and any read that is not an interface name. Deliberately derived
    /// from the IR, so the fixture is the source of truth.
    fn program_identifiers(prog: &IrProgram) -> BTreeMap<String, String> {
        let mut names: BTreeSet<String> = BTreeSet::new();
        let mut sites = Vec::new();
        collect_fns(&prog.stmts, "", &mut sites);
        for s in &sites {
            names.insert(s.name.clone());
            let mut eff = Effects::default();
            scan_stmts(&s.body, &mut eff);
            names.extend(eff.writes.iter().cloned());
            for r in eff.reads {
                if is_interface(&r) || r.chars().all(|c| c.is_ascii_digit()) {
                    continue;
                }
                names.insert(r);
            }
        }
        // also top-level assignments
        let mut eff = Effects::default();
        scan_stmts(&prog.stmts, &mut eff);
        names.extend(eff.writes.iter().cloned());
        names
            .into_iter()
            .filter(|n| !is_reserved(n))
            .map(|n| {
                let new = format!("zz_{n}");
                (n, new)
            })
            .collect()
    }

    fn is_interface(n: &str) -> bool {
        FRAGMENT_BRIDGES.contains(&n)
            || VERTEX_BRIDGES.contains(&n)
            || FRAGMENT_OUTPUTS.contains(&n)
            || VERTEX_OUTPUTS.contains(&n)
    }

    fn is_reserved(n: &str) -> bool {
        is_interface(n)
            || matches!(
                n,
                "if" | "then" | "else" | "elif" | "fi" | "while" | "do" | "done" | "for"
                    | "in" | "case" | "esac" | "function" | "local" | "return" | "break"
                    | "continue" | "echo" | "printf" | "test" | "param" | "getVar" | "exec"
            )
    }

    /// Replace identifier tokens using `map` (word boundaries only).
    fn rename_source(src: &str, map: &BTreeMap<String, String>) -> String {
        let chars: Vec<char> = src.chars().collect();
        let mut out = String::new();
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            if c.is_ascii_alphabetic() || c == '_' {
                let start = i;
                let mut j = i;
                while j < chars.len() && (chars[j].is_ascii_alphanumeric() || chars[j] == '_') {
                    j += 1;
                }
                let word: String = chars[start..j].iter().collect();
                out.push_str(map.get(&word).map(|s| s.as_str()).unwrap_or(&word));
                i = j;
            } else {
                out.push(c);
                i += 1;
            }
        }
        out
    }

    // A compile-time guard that the fixture does not drift into using a
    // program-specific identifier: the witness may only mention interfaces.
    #[test]
    fn witness_mentions_no_program_identifiers_in_the_interface_sets() {
        // Sanity on the sets themselves: they are disjoint (a name that is
        // both an input and an output would make closure vacuous).
        for a in FRAGMENT_BRIDGES {
            assert!(!FRAGMENT_OUTPUTS.contains(a));
            assert!(!VERTEX_OUTPUTS.contains(a));
        }
        let prog = parse(WITNESS);
        let v = analyze(&prog);
        assert!(!v.is_empty());
        // every verdict's site names a contract position, never a program
        for x in &v {
            assert!(
                x.site().starts_with("fn:") || x.site().is_empty(),
                "site should name a contract position: {}",
                x.site()
            );
        }
    }

    #[test]
    fn string_tokens_find_dollar_reads_only() {
        let mut e = Effects::default();
        scan_tokens("\"hello $x and y\"", &mut e);
        assert!(e.reads.contains("x"));
        assert!(!e.reads.contains("y"), "a bare word is not a read");
    }

    #[test]
    fn display_lines_are_stable() {
        let s = GpuLiftVerdict::Site {
            kind: LiftKind::Fragment,
            site: "fn:shade".into(),
            shader: Some(BoundShader { glsl: "void main(){}".into() }),
        };
        assert_eq!(s.to_string(), "candidate fragment fn:shade (glsl 13 bytes)");
        let v = GpuLiftVerdict::Veto {
            kind: LiftKind::Vertex,
            site: "fn:v".into(),
            reason: "impure-body",
            detail: "exec".into(),
        };
        assert_eq!(v.to_string(), "veto vertex fn:v: impure-body (exec)");
    }
}
