//! W7 — when a child process needs the renderer's environment built for it.
//!
//! Every child this backend spawns inherits the python process's environment,
//! which is already the shell's: `export X=1` renders as
//! `os.environ["X"] = str(x)`, so an exported name is in `os.environ` before
//! any child starts. Building `__sh_env()` on top of that adds four things
//! `os.environ` does not have, and each one exists for exactly one reason:
//!
//! | extra                    | reader                                    |
//! |--------------------------|-------------------------------------------|
//! | every non-`__` scalar    | a `bash -c` seam whose TEXT is the original shell line (`$var`), rendered from `sh_arg` |
//! | `___tN` / `__ps_tmpN`    | the same seams (frontend temps, process-substitution paths) |
//! | `__SH_ARR_*`             | `__sh_bash`'s `IFS=… read -ra` prelude        |
//! | `__SH2_PID`              | a seam that reads `$$`                       |
//!
//! So when a program marks no names for its children, reads no name
//! dynamically and hands nothing over those channels, an ARGV child — an
//! actual program, not shell text — needs none of it: `subprocess.run(argv)`
//! inherits exactly what bash's `fork`+`exec` would give it. The renderer then
//! drops the `env=` argument at those sites (and, when no seam is left, the
//! `__sh_env` definition and `__sh_names` map with it).
//!
//! Deliberately conservative, because a wrong "inherits" changes a child's
//! view of the world:
//!
//! - any `export` (or `declare -x`/`typeset -x`/`readonly -x`/`local -x`)
//!   keeps the built environment — the program is deliberately shaping what
//!   its children see;
//! - any `${!…}` (indirect name read, `${!prefix*}`) keeps it: the set of
//!   names a child could need is no longer enumerable from the IR, and
//!   `__sh_names` is what that read consults;
//! - any handoff value (`___tN`/`__ps_tmpN` name, an array write, `$$`) keeps
//!   it — those travel ONLY through `__sh_env`, so a child that needs one
//!   would silently see nothing.
//!
//! Not covered here on purpose: a `bash -c` TEXT seam always keeps its
//! `__sh_env()` call site, whatever this verdict says — its text is the
//! original shell line and resolves the shell's own scalars. The verdict
//! answers the narrower question ("may an argv child inherit?"), and the
//! renderer applies it only there.

use crate::ir::{IrExpr, IrProgram, IrStmt};

/// Which channels force an explicitly built child environment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnvNeed {
    /// `export` / `declare -x` …: the program marks names for its children.
    pub exports: bool,
    /// `${!…}`: a name is read dynamically, so the name set is not
    /// enumerable from the IR (and `__sh_names` is its index).
    pub dynamic_names: bool,
    /// A value handed over only through `__sh_env`'s extras: a frontend
    /// temp name, an array (`__SH_ARR_*`) or `$$` (`__SH2_PID`).
    pub handoff: bool,
}

impl EnvNeed {
    /// Does a child need the built environment?
    pub fn needed(&self) -> bool {
        self.exports || self.dynamic_names || self.handoff
    }

    /// The reason, for a test or a debug print (empty when none).
    pub fn reason(&self) -> &'static str {
        if self.exports {
            "export"
        } else if self.dynamic_names {
            "dynamic name read"
        } else if self.handoff {
            "child handoff"
        } else {
            ""
        }
    }
}

/// The verdict for a whole program (every top-level statement and every
/// sub/definition body — a function runs before or after the caller, so a
/// veto anywhere is a veto for the render).
pub fn analyze(prog: &IrProgram) -> EnvNeed {
    let mut need = EnvNeed::default();
    for s in &prog.stmts {
        walk_stmt(s, &mut need);
    }
    for sub in &prog.subs {
        for s in &sub.body {
            walk_stmt(s, &mut need);
        }
    }
    need
}

/// `export` and the `-x` marking builtins. `export -n` un-marks, which also
/// leaves the program's intent in the child's view: keep the built env.
fn is_export_stmt(cmd: &str, args: &[IrExpr]) -> bool {
    match cmd {
        "export" => true,
        "declare" | "typeset" | "readonly" | "local" => args.iter().any(|a| match a {
            IrExpr::Str(s, _) => s.starts_with('-') && s.contains('x'),
            _ => false,
        }),
        _ => false,
    }
}

/// A name the renderer hands to a child through `__sh_env` only.
fn is_handoff_name(name: &str) -> bool {
    name.starts_with("___") || name.starts_with("__ps_tmp")
}

fn call_parts(func: &str, args: &[IrExpr], need: &mut EnvNeed) {
    // the frontend's statement-builtin dialect spells `export …` as a Call
    if func == "exec" || func == "builtin" {
        if let Some(IrExpr::Str(c, _)) = args.first() {
            if is_export_stmt(c, &args[1..]) {
                need.exports = true;
            }
        }
    }
    match func {
        // `${!prefix*}` / `${!prefix@}` arrive as a `param` whose name word
        // starts with `!`; `${!a[@]}` is the `keys` read.
        "param" => {
            if let Some(IrExpr::Str(n, _)) = args.get(1) {
                if n.starts_with('!') {
                    need.dynamic_names = true;
                }
            }
        }
        "keys" | "indirect" | "names_matching" => need.dynamic_names = true,
        // an array write is handed over as `__SH_ARR_*`
        "setArray" => need.handoff = true,
        // a name the child could read: `getVar`/`setVar` carry it as a word
        "getVar" | "setVar" => {
            if let Some(IrExpr::Str(n, _)) = args.first() {
                if n == "$" || is_handoff_name(n) {
                    need.handoff = true;
                }
            }
        }
        _ => {}
    }
}

fn walk_expr(e: &IrExpr, need: &mut EnvNeed) {
    match e {
        IrExpr::Call { func, args } => {
            call_parts(func, args, need);
            for a in args {
                walk_expr(a, need);
            }
            // `setArray(name, …)` / `arr_add(name, …)` word 1 is the name
            if func == "setArray" || func == "arr_add" {
                if let Some(IrExpr::Str(n, _)) = args.get(1) {
                    if is_handoff_name(n) {
                        need.handoff = true;
                    }
                }
            }
        }
        IrExpr::Var(n, _) => {
            if is_handoff_name(n) {
                need.handoff = true;
            }
        }
        IrExpr::Array(items) => {
            // NOT a handoff by itself: every command line's words are an
            // `Array` in this IR (`exec("basename", [word…])`). A real array
            // VALUE is an array WRITE (`DeclareArray`, `name=(…)`, …), which
            // the statement walker flags.
            for i in items {
                walk_expr(i, need);
            }
        }
        IrExpr::Interpolate(parts) => {
            for p in parts {
                if let crate::ir::InterpPart::Expr(x) = p {
                    walk_expr(x, need);
                }
            }
        }
        IrExpr::BinOp { lhs, rhs, .. } => {
            walk_expr(lhs, need);
            walk_expr(rhs, need);
        }
        IrExpr::Arrow(body) => {
            for s in body {
                walk_stmt(s, need);
            }
        }
        IrExpr::Lambda { body, .. } => {
            for s in body {
                walk_stmt(s, need);
            }
        }
        IrExpr::Object(props) => {
            for (_, v) in props {
                walk_expr(v, need);
            }
        }
        IrExpr::MethodCall { obj, args, .. } => {
            walk_expr(obj, need);
            for a in args {
                walk_expr(a, need);
            }
        }
        IrExpr::Index { key, .. } => walk_expr(key, need),
        IrExpr::Ternary { cond, then, else_ } => {
            walk_expr(cond, need);
            walk_expr(then, need);
            walk_expr(else_, need);
        }
        IrExpr::DefinedOr { expr, default } => {
            walk_expr(expr, need);
            walk_expr(default, need);
        }
        IrExpr::Capture { expr, .. } | IrExpr::Splice(expr) => walk_expr(expr, need),
        IrExpr::ArrayComp {
            iter, elem, cond, ..
        } => {
            walk_expr(iter, need);
            walk_expr(elem, need);
            if let Some(c) = cond {
                walk_expr(c, need);
            }
        }
        _ => {}
    }
}

fn walk_stmt(stmt: &IrStmt, need: &mut EnvNeed) {
    match stmt {
        IrStmt::Ext(n) => {
            for c in crate::shir_nodes::ExtNode::children(&**n) {
                walk_stmt(c, need);
            }
        }
        IrStmt::Label(_) | IrStmt::Goto(_) | IrStmt::RawText(_) => {}
        IrStmt::Expr(e) => walk_expr(e, need),
        IrStmt::Output { value, .. } => walk_expr(value, need),
        IrStmt::WriteFile { path, content, .. } => {
            walk_expr(path, need);
            walk_expr(content, need);
        }
        IrStmt::Assign { targets, expr, .. } => {
            for t in targets {
                if is_handoff_name(&t.var) {
                    need.handoff = true;
                }
                for i in &t.indices {
                    walk_expr(i, need);
                }
            }
            // `name=(a b)` is an ARRAY, and arrays travel as `__SH_ARR_*`
            if matches!(expr, IrExpr::Array(_)) {
                need.handoff = true;
            }
            walk_expr(expr, need);
        }
        IrStmt::Declare { vars, init, .. } => {
            for v in vars {
                if is_handoff_name(&v.name) {
                    need.handoff = true;
                }
            }
            if let Some(e) = init {
                // `local name=(a b)` — same array-value rule as `Assign`
                if matches!(e, IrExpr::Array(_)) {
                    need.handoff = true;
                }
                walk_expr(e, need);
            }
        }
        IrStmt::DeclareArray { var, elements, .. } => {
            // an array the program builds is itself an array value
            if !elements.is_empty() {
                need.handoff = true;
            }
            if is_handoff_name(var) {
                need.handoff = true;
            }
            for e in elements {
                walk_expr(e, need);
            }
        }
        IrStmt::If {
            cond,
            then,
            elsifs,
            else_,
        } => {
            walk_expr(cond, need);
            for s in then {
                walk_stmt(s, need);
            }
            for (c, body) in elsifs {
                walk_expr(c, need);
                for s in body {
                    walk_stmt(s, need);
                }
            }
            for s in else_ {
                walk_stmt(s, need);
            }
        }
        IrStmt::For { iter, body, .. } => {
            walk_expr(iter, need);
            for s in body {
                walk_stmt(s, need);
            }
        }
        IrStmt::While { cond, body, .. } | IrStmt::DoWhile { body, cond, .. } => {
            walk_expr(cond, need);
            for s in body {
                walk_stmt(s, need);
            }
        }
        IrStmt::ForInit {
            init,
            cond,
            step,
            body,
        } => {
            for i in init {
                walk_stmt(i, need);
            }
            walk_expr(cond, need);
            for st in step {
                walk_stmt(st, need);
            }
            for s in body {
                walk_stmt(s, need);
            }
        }
        IrStmt::Continue | IrStmt::Break => {}
        IrStmt::Die { expr, .. } | IrStmt::Warn { expr, .. } => walk_expr(expr, need),
        IrStmt::Exec { cmd, args, env, .. } => {
            if let IrExpr::Str(c, _) = cmd {
                if is_export_stmt(c, args) {
                    need.exports = true;
                }
            }
            walk_expr(cmd, need);
            for a in args {
                walk_expr(a, need);
            }
            for (_k, v) in env {
                walk_expr(v, need);
            }
        }
        IrStmt::Pipeline { stages, .. } => {
            for stage in stages {
                for s in stage {
                    walk_stmt(s, need);
                }
            }
        }
        IrStmt::Return(e) | IrStmt::Exit(e) => {
            if let Some(e) = e {
                walk_expr(e, need);
            }
        }
        IrStmt::SetChildError(e) => walk_expr(e, need),
        IrStmt::Case {
            discriminant,
            clauses,
        } => {
            walk_expr(discriminant, need);
            for clause in clauses {
                for s in &clause.body {
                    walk_stmt(s, need);
                }
            }
        }
        IrStmt::Redirect { inner, redirects } => {
            for r in redirects {
                walk_expr(&r.target, need);
            }
            for s in inner {
                walk_stmt(s, need);
            }
        }
        IrStmt::Function {
            body,
            named_blocks,
            ..
        } => {
            for s in body {
                walk_stmt(s, need);
            }
            for (_, b) in named_blocks {
                for s in b {
                    walk_stmt(s, need);
                }
            }
        }
        IrStmt::Subshell(body) | IrStmt::Background(body) => {
            for s in body {
                walk_stmt(s, need);
            }
        }
        IrStmt::Block(body) => {
            for s in body {
                walk_stmt(s, need);
            }
        }
        IrStmt::Try {
            body,
            excepts,
            else_body,
            finally_body,
        } => {
            for s in body {
                walk_stmt(s, need);
            }
            for e in excepts {
                if let Some(m) = &e.match_expr {
                    walk_expr(m, need);
                }
                for s in &e.body {
                    walk_stmt(s, need);
                }
            }
            for s in else_body {
                walk_stmt(s, need);
            }
            for s in finally_body {
                walk_stmt(s, need);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{StrStyle, AssignTarget};

    fn s(x: &str) -> IrExpr {
        IrExpr::Str(x.to_string(), StrStyle::SingleQuoted)
    }
    fn call(func: &str, args: Vec<IrExpr>) -> IrExpr {
        IrExpr::Call {
            func: func.to_string(),
            args,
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
    fn exec(words: &[&str]) -> IrStmt {
        IrStmt::Exec {
            cmd: s(words[0]),
            args: words[1..].iter().map(|w| s(w)).collect(),
            capture: None,
            redirects: vec![],
            env: vec![],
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

    #[test]
    fn an_export_free_program_needs_no_environment() {
        // `x=$(basename /usr/local/bin)` — an argv child and nothing else.
        let p = prog(vec![assign(
            "x",
            call("capture", vec![]),
        )]);
        assert_eq!(analyze(&p), EnvNeed::default());
        assert!(!analyze(&p).needed());
    }

    #[test]
    fn export_keeps_the_environment() {
        // both dialects: a `Call{exec, ["export", …]}` and an `Exec`
        let p = prog(vec![IrStmt::Expr(call(
            "exec",
            vec![s("export"), s("DEBUG=1")],
        ))]);
        assert!(analyze(&p).exports, "Call dialect");
        let p = prog(vec![exec(&["export", "DEBUG=1"])]);
        assert!(analyze(&p).exports, "Exec dialect");
        // `declare -x` marks too; a plain `declare` does not
        let p = prog(vec![exec(&["declare", "-x", "D=1"])]);
        assert!(analyze(&p).exports);
        let p = prog(vec![exec(&["declare", "-i", "N=1"])]);
        assert!(!analyze(&p).exports);
    }

    #[test]
    fn a_dynamic_name_read_keeps_the_environment() {
        // `${!prefix*}` — the names a child could need are not enumerable
        let p = prog(vec![IrStmt::Expr(call(
            "param",
            vec![s(""), s("!MY_*")],
        ))]);
        assert!(analyze(&p).dynamic_names);
        assert!(analyze(&p).needed());
    }

    #[test]
    fn handoff_channels_keep_the_environment() {
        // `$$` — the child must see the same pid the parent wrote
        let p = prog(vec![IrStmt::Expr(call(
            "getVar",
            vec![s("$")],
        ))]);
        assert!(analyze(&p).handoff, "$$");
        // a frontend temp the child reads from the text seam
        let p = prog(vec![IrStmt::Expr(IrExpr::Var(
            "___t1".to_string(),
            None,
        ))]);
        assert!(analyze(&p).handoff, "___t1");
        // an array write travels as `__SH_ARR_*`
        let p = prog(vec![exec(&["declare", "-a", "arr"]), IrStmt::DeclareArray {
            var: "arr".to_string(),
            sigil: None,
            elements: vec![s("a"), s("b")],
        }]);
        assert!(analyze(&p).handoff, "array");
        let p = prog(vec![assign("arr", IrExpr::Array(vec![s("a")]))]);
        assert!(analyze(&p).handoff, "array literal assign");
        let p = prog(vec![IrStmt::Declare {
            vars: vec![crate::ir::Decl {
                name: "arr".to_string(),
                sigil: None,
            }],
            init: Some(IrExpr::Array(vec![s("a")])),
            local: true,
        }]);
        assert!(analyze(&p).handoff, "array literal declare");
    }

    #[test]
    fn a_veto_inside_a_function_still_counts() {
        // the verdict is for the whole render, not the top level
        let p = prog(vec![IrStmt::Function {
            name: "f".to_string(),
            params: vec![],
            body: vec![exec(&["export", "X=1"])],
            named_blocks: vec![],
        }]);
        assert!(analyze(&p).exports);
    }
}
