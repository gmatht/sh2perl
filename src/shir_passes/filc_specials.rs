//! numeric shell-special analysis for the Fil-C port of the C backend.
//!
//! The shell numeric specials are `$?` (last status), `$#` (argument count),
//! `$$` (pid), and `$!` (last background pid) — names `?`, `#`, `$`, `!` in
//! shIR. The C backend renders these as integer runtime state (`_sh_rc`, an
//! argument counter, `getpid()`, …), not as `char *` strings. Any string
//! context that consumes one of them (output, interpolation, command words,
//! untyped assignment storage, string tests, replacement text) must therefore
//! coerce the integer to decimal text. Passing the raw integer where Fil-C
//! expects a `char *` is an integer-to-pointer conversion and Fil-C traps on
//! it; printing an uncoerced special can also silently lose the value.
//!
//! The parameter-expansion lowering is the subtle part. A plain `${?}` arrives
//! as `Call { func: "param", args: [Str(""), Str("?")] }` (some producers pad
//! this with the `@`/length slots, e.g. `param("", "?", "@", "")`), while
//! transformed forms use an operator in slot 0 (`param("/", "?", "1", "one")`)
//! and defaults may carry a double-quoted `"$?"` word in a later slot. The
//! name slot is the second argument; `param("slice", "#arr", …)` and
//! `${#var}` (`name == "#var"` or a `len` op) are *not* the special itself.
//!
//! This module is a shared shIR analysis: it classifies special occurrences and
//! the string-context coercion sites. It does not mutate the IR and does not
//! choose C runtime spellings; the backend owns the conversion (`num_temp`,
//! `_sh_rc`, …). `Specials::string_uses` is a deterministic count of sites
//! that need decimal text:
//!
//! * a special expression (`Var`/`Ident`, `getVar(special)`, or a value-like
//!   `param*` form) used in a `Text` context;
//! * a numeric-special token inside a double-quoted/heredoc/command `Str` in a
//!   `Text` context (single-quoted/raw strings never expand `$`);
//! * pure arithmetic (`Arith`, arithmetic `BinOp`s) and numeric-only tests are
//!   deliberately classified as `Numeric`, so their specials are recorded in
//!   `numeric_specials` but do not inflate `string_uses`.

use crate::ir::{ArithAst, BinOpKind, InterpPart, IrExpr, IrProgram, IrStmt, IrType, StrStyle};
use std::collections::{BTreeSet, HashSet};

/// The four numeric shell-special names, in canonical short form.
pub const NUMERIC_SPECIAL_NAMES: [&str; 4] = ["?", "#", "$", "!"];

/// Result of the numeric-special analysis.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Specials {
    /// Normalized special names observed (`?`, `#`, `$`, `!`) anywhere in
    /// top-level statements, subroutines, or expanding string literals.
    /// Sorted by `BTreeSet` for deterministic output.
    pub numeric_specials: BTreeSet<String>,
    /// Count of sites where a numeric special appears in a string context that
    /// must produce decimal text (see the module docs for the policy).
    pub string_uses: usize,
}

/// Is `name` exactly one of the numeric shell specials?
///
/// Leading/trailing whitespace is ignored, and the two common wrapped forms
/// `$?` and `${?}` are accepted; anything longer (`$?x`, `$$x`, `#var`,
/// `#arr[@]`, `${#var}`, empty, `PIPESTATUS[0]`, …) is rejected.
pub fn is_numeric_special_name(name: &str) -> bool {
    special_name(name).is_some()
}

/// Recognize a shIR expression that *is* a numeric shell special.
///
/// Conservative: only exact special names in `Var`/`Ident`, `getVar`'s first
/// string argument, and value-like `param` forms whose second string argument
/// is an exact special. `param` ops that observe the text's length/slice
/// (`len`, `slice`, `substr`, `substring`) are excluded because the result is
/// the length/substring, not the special value; they still count as string
/// uses of the subject when nested expressions carry it.
pub fn is_numeric_special(e: &IrExpr) -> bool {
    special_expr_name(e).is_some()
}

/// `FilCInts`-style pipeline entry point for the numeric-special analysis.
pub struct FilCSpecials;

impl super::Analysis for FilCSpecials {
    fn name(&self) -> &'static str {
        "filc_specials"
    }

    fn run(&self, prog: &IrProgram, ctx: &mut crate::shir_passes::PassContext) {
        ctx.filc_specials = analyze(prog);
    }
}

/// Walk the whole program and classify numeric specials and string uses.
pub fn analyze(prog: &IrProgram) -> Specials {
    let numeric_vars: HashSet<String> = prog
        .var_types
        .iter()
        .filter(|(_, ty)| is_numeric_type(ty))
        .map(|(name, _)| name.clone())
        .collect();
    let mut a = Analyzer {
        numeric_vars,
        specials: BTreeSet::new(),
        string_uses: 0,
    };
    a.stmts(&prog.stmts);
    for sub in &prog.subs {
        a.stmts(&sub.body);
        for default in &sub.param_defaults {
            if let Some(e) = default {
                a.expr(e, Ctx::Text);
            }
        }
    }
    Specials {
        numeric_specials: a.specials,
        string_uses: a.string_uses,
    }
}

// ── Name and expression predicates ───────────────────────────────────

fn exact_special(s: &str) -> Option<&'static str> {
    match s {
        "?" => Some("?"),
        "#" => Some("#"),
        "$" => Some("$"),
        "!" => Some("!"),
        _ => None,
    }
}

/// Normalize an exact special name with optional `$` / `${…}` wrapper.
fn special_name(raw: &str) -> Option<&'static str> {
    let s = raw.trim();
    if let Some(n) = exact_special(s) {
        return Some(n);
    }
    if let Some(inner) = s.strip_prefix("${").and_then(|r| r.strip_suffix('}')) {
        return exact_special(inner.trim());
    }
    if let Some(rest) = s.strip_prefix('$') {
        // `$?`, `$#`, `$$`, `$!`; never `$?x`, `$$x`, `#var`, etc.
        return exact_special(rest);
    }
    None
}

fn str_arg(args: &[IrExpr], idx: usize) -> Option<&str> {
    match args.get(idx) {
        Some(IrExpr::Str(s, _)) => Some(s.as_str()),
        _ => None,
    }
}

fn special_expr_name(e: &IrExpr) -> Option<&'static str> {
    match e {
        IrExpr::Var(n, _) | IrExpr::Ident(n) => special_name(n),
        IrExpr::Call { func, args } if func == "getVar" => {
            str_arg(args, 0).and_then(special_name)
        }
        IrExpr::Call { func, args } if func == "param" => {
            // param(op, name, …): the name slot is authoritative. Exclude the
            // text-measuring ops whose result is not the special value.
            let op = str_arg(args, 0)?;
            let name = str_arg(args, 1)?;
            if matches!(op, "len" | "slice" | "substr" | "substring") {
                return None;
            }
            special_name(name)
        }
        _ => None,
    }
}

fn is_numeric_type(ty: &IrType) -> bool {
    // Keep this list explicit and wildcard-free for future IrType additions.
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

/// Test descriptor text is numeric-only when it uses only integer comparison
/// ops and no string/file operator (same heuristic as numeric_observed).
fn test_is_numeric(text: &str) -> bool {
    const STR_OPS: [&str; 16] = [
        " -z ", "-n ", " = ", " != ", "=~", "-f ", "-d ", "-e ", "-s ", "-r ", "-w ", "-x ", "-L ",
        "-h ", "-v ", "-R ",
    ];
    let has_str = STR_OPS.iter().any(|op| text.contains(op));
    let has_num = ["-lt", "-le ", "-gt", "-ge ", "-eq", "-ne "]
        .iter()
        .any(|op| text.contains(op));
    !has_str && has_num
}

// ── Context classification ───────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ctx {
    /// The value becomes shell text (char * in Fil-C C) and needs decimal text.
    Text,
    /// The value is consumed as an integer; a special's integer form is fine.
    Numeric,
    /// Metadata (operator/name slots, asm operands, bare call structure).
    Neutral,
}

struct Analyzer {
    numeric_vars: HashSet<String>,
    specials: BTreeSet<String>,
    string_uses: usize,
}

impl Analyzer {
    fn var_is_numeric(&self, name: &str) -> bool {
        let base = name.split('[').next().unwrap_or(name);
        self.numeric_vars.contains(name) || self.numeric_vars.contains(base)
    }

    fn observe_name(&mut self, raw: &str) {
        if let Some(s) = special_name(raw) {
            self.specials.insert(s.to_string());
        }
    }

    /// Scan a double-quoted-style string for expanding numeric-special tokens.
    /// Single-quoted/raw literals never expand `$` and are skipped by caller.
    fn scan_expanding_text(&mut self, text: &str) {
        let b = text.as_bytes();
        let mut i = 0usize;
        while i < b.len() {
            if b[i] != b'$' {
                i += 1;
                continue;
            }
            if i + 1 >= b.len() {
                break;
            }
            if b[i + 1] == b'{' {
                let start = i + 2;
                let mut j = start;
                while j < b.len() && b[j] != b'}' {
                    j += 1;
                }
                if j < b.len() {
                    if let Some(n) = special_name(&text[start..j]) {
                        self.specials.insert(n.to_string());
                        self.string_uses += 1;
                    }
                    i = j + 1;
                    continue;
                }
                break;
            }
            match b[i + 1] {
                b'?' => {
                    self.specials.insert("?".to_string());
                    self.string_uses += 1;
                    i += 2;
                }
                b'#' => {
                    self.specials.insert("#".to_string());
                    self.string_uses += 1;
                    i += 2;
                }
                b'!' => {
                    self.specials.insert("!".to_string());
                    self.string_uses += 1;
                    i += 2;
                }
                b'$' => {
                    self.specials.insert("$".to_string());
                    self.string_uses += 1;
                    i += 2;
                }
                _ => i += 2,
            }
        }
    }

    fn stmts(&mut self, stmts: &[IrStmt]) {
        for s in stmts {
            self.stmt(s);
        }
    }

    fn stmt(&mut self, st: &IrStmt) {
        match st {
            IrStmt::Ext(x) => {
                for c in crate::shir_nodes::ExtNode::children(&**x) {
                    self.stmt(c);
                }
            }
            IrStmt::Output { value, .. } => self.expr(value, Ctx::Text),
            IrStmt::WriteFile { path, content, .. } => {
                self.expr(path, Ctx::Text);
                self.expr(content, Ctx::Text);
            }
            IrStmt::Assign { targets, expr, .. } => {
                for t in targets {
                    for k in &t.indices {
                        self.expr(k, Ctx::Numeric);
                    }
                }
                let ctx = if !targets.is_empty()
                    && targets.iter().all(|t| t.indices.is_empty())
                    && targets.iter().all(|t| self.var_is_numeric(&t.var))
                {
                    Ctx::Numeric
                } else {
                    Ctx::Text
                };
                self.expr(expr, ctx);
            }
            IrStmt::Declare { vars, init, .. } => {
                if let Some(e) = init {
                    let numeric = !vars.is_empty()
                        && vars.iter().all(|d| self.var_is_numeric(&d.name));
                    self.expr(e, if numeric { Ctx::Numeric } else { Ctx::Text });
                }
            }
            IrStmt::DeclareArray { elements, .. } => {
                for e in elements {
                    self.expr(e, Ctx::Text);
                }
            }
            IrStmt::If { cond, then, elsifs, else_ } => {
                self.expr(cond, Ctx::Text);
                self.stmts(then);
                for (c, b) in elsifs {
                    self.expr(c, Ctx::Text);
                    self.stmts(b);
                }
                self.stmts(else_);
            }
            IrStmt::Try { body, excepts, else_body, finally_body } => {
                self.stmts(body);
                for e in excepts {
                    if let Some(m) = &e.match_expr {
                        self.expr(m, Ctx::Text);
                    }
                    self.stmts(&e.body);
                }
                self.stmts(else_body);
                self.stmts(finally_body);
            }
            IrStmt::For { iter, body, .. } => {
                self.expr(iter, Ctx::Text);
                self.stmts(body);
            }
            IrStmt::ForInit { init, cond, step, body } => {
                self.stmts(init);
                self.expr(cond, Ctx::Text);
                self.stmts(step);
                self.stmts(body);
            }
            IrStmt::While { cond, body } | IrStmt::DoWhile { cond, body, .. } => {
                self.expr(cond, Ctx::Text);
                self.stmts(body);
            }
            IrStmt::Die { expr, .. } | IrStmt::Warn { expr, .. } => {
                self.expr(expr, Ctx::Text)
            }
            IrStmt::SetChildError(e) => self.expr(e, Ctx::Numeric),
            IrStmt::Exec { cmd, args, redirects, env, .. } => {
                self.expr(cmd, Ctx::Text);
                for a in args {
                    self.expr(a, Ctx::Text);
                }
                for r in redirects {
                    self.expr(r, Ctx::Text);
                }
                for (_, e) in env {
                    self.expr(e, Ctx::Text);
                }
            }
            IrStmt::Pipeline { stages, .. } => {
                for stage in stages {
                    self.stmts(stage);
                }
            }
            IrStmt::Return(e) => {
                if let Some(e) = e {
                    self.expr(e, Ctx::Text);
                }
            }
            IrStmt::Exit(e) => {
                if let Some(e) = e {
                    self.expr(e, Ctx::Numeric);
                }
            }
            IrStmt::Case { discriminant, clauses } => {
                self.expr(discriminant, Ctx::Text);
                for c in clauses {
                    self.stmts(&c.body);
                }
            }
            IrStmt::Redirect { inner, redirects } => {
                self.stmts(inner);
                for r in redirects {
                    self.expr(&r.target, Ctx::Text);
                }
            }
            IrStmt::Function { body, named_blocks, .. } => {
                self.stmts(body);
                for (_, b) in named_blocks {
                    self.stmts(b);
                }
            }
            IrStmt::Subshell(b) | IrStmt::Background(b) | IrStmt::Block(b) => {
                self.stmts(b)
            }
            IrStmt::Select { clauses } => {
                for c in clauses {
                    if let Some(ch) = &c.ch {
                        self.expr(ch, Ctx::Text);
                    }
                    if let Some(v) = &c.value {
                        self.expr(v, Ctx::Text);
                    }
                    self.stmts(&c.body);
                }
            }
            IrStmt::Asm { outputs, inputs, .. } => {
                for (_, e) in outputs {
                    self.expr(e, Ctx::Numeric);
                }
                for (_, e) in inputs {
                    self.expr(e, Ctx::Numeric);
                }
            }
            IrStmt::Expr(e) => self.expr(e, Ctx::Text),
            IrStmt::Shaderize { body, .. } => self.stmts(body),
            IrStmt::Continue
            | IrStmt::Break
            | IrStmt::Require(_)
            | IrStmt::RawText(_)
            | IrStmt::Label(_)
            | IrStmt::Goto(_) => {}
        }
    }

    fn expr(&mut self, e: &IrExpr, ctx: Ctx) {
        if let Some(name) = special_expr_name(e) {
            self.specials.insert(name.to_string());
            if ctx == Ctx::Text {
                self.string_uses += 1;
            }
        }
        match e {
            IrExpr::Int(_)
            | IrExpr::Bool(_)
            | IrExpr::Json(_)
            | IrExpr::Regex { .. }
            | IrExpr::Range { .. }
            | IrExpr::RawExpr(_)
            | IrExpr::Var(_, _)
            | IrExpr::Ident(_) => {}
            IrExpr::Str(s, style) => {
                if ctx == Ctx::Text
                    && matches!(
                        style,
                        StrStyle::DoubleQuoted | StrStyle::Heredoc | StrStyle::Command
                    )
                {
                    self.scan_expanding_text(s);
                }
            }
            IrExpr::Arith(a, _) => self.arith(a),
            IrExpr::Index { key, .. } => self.expr(key, Ctx::Numeric),
            IrExpr::Interpolate(parts) => {
                for p in parts {
                    if let InterpPart::Expr(x) = p {
                        self.expr(x, Ctx::Text);
                    }
                }
            }
            IrExpr::Capture { expr, .. } => self.expr(expr, Ctx::Text),
            IrExpr::Array(items) => {
                for it in items {
                    self.expr(it, ctx);
                }
            }
            IrExpr::Arrow(stmts) => self.stmts(stmts),
            IrExpr::Lambda { body, .. } => self.stmts(body),
            IrExpr::Call { func, args } => self.call(func, args),
            IrExpr::MethodCall { obj, args, .. } => {
                self.expr(obj, Ctx::Text);
                for a in args {
                    self.expr(a, Ctx::Text);
                }
            }
            IrExpr::Ternary { cond, then, else_ } => {
                self.expr(cond, Ctx::Text);
                self.expr(then, ctx);
                self.expr(else_, ctx);
            }
            IrExpr::DefinedOr { expr, default } => {
                self.expr(expr, ctx);
                self.expr(default, ctx);
            }
            IrExpr::BinOp { lhs, op, rhs } => {
                let child = match op {
                    BinOpKind::Concat
                    | BinOpKind::Eq
                    | BinOpKind::Ne
                    | BinOpKind::And
                    | BinOpKind::Or => Ctx::Text,
                    BinOpKind::Add
                    | BinOpKind::Sub
                    | BinOpKind::Mul
                    | BinOpKind::Div
                    | BinOpKind::Mod
                    | BinOpKind::Pow
                    | BinOpKind::Lt
                    | BinOpKind::Gt
                    | BinOpKind::Le
                    | BinOpKind::Ge
                    | BinOpKind::Not
                    | BinOpKind::BitAnd
                    | BinOpKind::BitOr
                    | BinOpKind::BitXor
                    | BinOpKind::ShiftL
                    | BinOpKind::ShiftR => Ctx::Numeric,
                };
                self.expr(lhs, child);
                self.expr(rhs, child);
            }
            IrExpr::ArrayComp { iter, elem, cond, .. } => {
                self.expr(iter, Ctx::Text);
                self.expr(elem, ctx);
                if let Some(c) = cond {
                    self.expr(c, Ctx::Text);
                }
            }
            IrExpr::Object(pairs) => {
                for (_, v) in pairs {
                    self.expr(v, ctx);
                }
            }
            IrExpr::Splice(inner) => self.expr(inner, ctx),
            IrExpr::Ext(x) => {
                for c in crate::shir_nodes::ExtExpr::children(&**x) {
                    self.expr(c, ctx);
                }
            }
        }
    }

    fn call(&mut self, func: &str, args: &[IrExpr]) {
        match func {
            "arith" | "min" | "max" | "sum" => {
                for a in args {
                    self.expr(a, Ctx::Numeric);
                }
            }
            "getVar" => {
                // The first arg is a variable name, not an expression value.
                for a in args {
                    self.expr(a, Ctx::Neutral);
                }
            }
            "param" => {
                // slots 0..2 are operator/name metadata; defaults, patterns,
                // and replacements are shell text.
                for (i, a) in args.iter().enumerate() {
                    self.expr(a, if i < 2 { Ctx::Neutral } else { Ctx::Text });
                }
            }
            "test" => {
                let numeric = args
                    .first()
                    .and_then(|a| match a {
                        IrExpr::Str(t, _) => Some(test_is_numeric(t)),
                        _ => None,
                    })
                    .unwrap_or(false);
                let c = if numeric { Ctx::Numeric } else { Ctx::Text };
                for a in args {
                    self.expr(a, c);
                }
            }
            "setVar" => {
                if let Some(name) = args.first() {
                    self.expr(name, Ctx::Neutral);
                }
                for a in args.iter().skip(1) {
                    self.expr(a, Ctx::Text);
                }
            }
            "setArray" | "setArrayAppend" => {
                if let Some(name) = args.first() {
                    self.expr(name, Ctx::Neutral);
                }
                for a in args.iter().skip(1) {
                    self.expr(a, Ctx::Text);
                }
            }
            "builtin" | "exec" => {
                if let Some(cmd) = args.first() {
                    self.expr(cmd, Ctx::Neutral);
                }
                for a in args.iter().skip(1) {
                    self.expr(a, Ctx::Text);
                }
            }
            "arrayIndex" | "arrayLen" => {
                for a in args {
                    self.expr(a, Ctx::Neutral);
                }
            }
            "echo" | "printf" | "sprintf" | "print" | "concat" | "join" | "format" => {
                for a in args {
                    self.expr(a, Ctx::Text);
                }
            }
            _ => {
                // Unknown calls receive shell text in the general case; a
                // nested numeric context (Arith/test) overrides this.
                for a in args {
                    self.expr(a, Ctx::Text);
                }
            }
        }
    }

    fn arith(&mut self, a: &ArithAst) {
        match a {
            ArithAst::Num(_) | ArithAst::Sizeof(_) => {}
            ArithAst::Var(n) | ArithAst::Ident(n) => self.observe_name(n),
            ArithAst::Index { key, .. } => self.arith(key),
            ArithAst::Bin { lhs, rhs, .. } => {
                self.arith(lhs);
                self.arith(rhs);
            }
            ArithAst::Un { arg, .. } => self.arith(arg),
            ArithAst::Cond { test, then, else_ } => {
                self.arith(test);
                self.arith(then);
                self.arith(else_);
            }
            ArithAst::Assign { var, rhs, .. } => {
                self.observe_name(var);
                self.arith(rhs);
            }
            ArithAst::IncDec { var, .. } => self.observe_name(var),
            ArithAst::Cast { arg, .. } => self.arith(arg),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{AssignTarget, Decl, IrCaseClause, IrSub, TryExcept};

    fn s(x: &str) -> IrExpr {
        IrExpr::Str(x.to_string(), StrStyle::DoubleQuoted)
    }
    fn sq(x: &str) -> IrExpr {
        IrExpr::Str(x.to_string(), StrStyle::SingleQuoted)
    }
    fn call(func: &str, args: Vec<IrExpr>) -> IrExpr {
        IrExpr::Call {
            func: func.to_string(),
            args,
        }
    }
    fn get_var(name: &str) -> IrExpr {
        call("getVar", vec![s(name)])
    }
    fn param(name_op: &str, name: &str) -> IrExpr {
        call("param", vec![s(name_op), s(name)])
    }
    fn prog(stmts: Vec<IrStmt>) -> IrProgram {
        // Avoid a struct literal: IrProgram has grown additive fields between
        // branches, while from_raw_perl exists on every revision.
        let mut p = IrProgram::from_raw_perl("");
        p.imports.clear();
        p.requires.clear();
        p.stmts = stmts;
        p.subs.clear();
        p.var_types.clear();
        p
    }
    fn out(value: IrExpr) -> IrStmt {
        IrStmt::Output {
            value,
            newline: true,
            target: None,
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
    fn var(name: &str) -> IrExpr {
        IrExpr::Var(name.to_string(), None)
    }
    fn ident(name: &str) -> IrExpr {
        IrExpr::Ident(name.to_string())
    }
    fn arith_var(name: &str) -> IrExpr {
        IrExpr::Arith(Box::new(ArithAst::Var(name.to_string())), None)
    }

    #[test]
    fn names_accept_exact_specials_and_reject_lookalikes() {
        for name in NUMERIC_SPECIAL_NAMES {
            assert!(is_numeric_special_name(name), "{name}");
            assert!(is_numeric_special_name(&format!("${name}")), "${name}");
            assert!(is_numeric_special_name(&format!("${{{name}}}")));
        }
        assert!(is_numeric_special_name(" ? "));
        for bad in [
            "",
            "#var",
            "#arr[@]",
            "?foo",
            "$?x",
            "$$x",
            "${#var}",
            "${#arr[@]}",
            "PIPESTATUS[0]",
            "??",
            "!x",
        ] {
            assert!(!is_numeric_special_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn expressions_recognize_var_ident_getvar_and_param_shapes() {
        for name in NUMERIC_SPECIAL_NAMES {
            assert!(is_numeric_special(&var(name)));
            assert!(is_numeric_special(&ident(name)));
            assert!(is_numeric_special(&var(&format!("${name}"))));
            assert!(is_numeric_special(&get_var(name)));
            assert!(is_numeric_special(&param("", name)));
            assert!(is_numeric_special(&param("/", name)));
            // Padded parenthesised shape (`param("", "?", "@", "")`).
            assert!(is_numeric_special(&call(
                "param",
                vec![s(""), s(name), s("@"), s("")]
            )));
        }
        for bad in [
            var("?x"),
            ident("#var"),
            get_var("#var"),
            get_var("PIPESTATUS[0]"),
            param("", "?x"),
            param("len", "?"),
            param("slice", "#arr"),
            call("param", vec![s("slice"), s("#arr"), s("0"), s("1")]),
            call("param", vec![s(":-"), s("u"), s("$?")]),
            s("?"),
            IrExpr::Int(1),
        ] {
            assert!(!is_numeric_special(&bad), "{bad:?}");
        }
    }

    #[test]
    fn output_and_param_string_uses_are_counted() {
        let p = prog(vec![
            out(param("", "?")),
            out(call("param", vec![s(""), s("#"), s("@"), s("")])),
            out(get_var("$")),
            out(var("!")),
        ]);
        let v = analyze(&p);
        assert_eq!(
            v.numeric_specials,
            ["?", "#", "$", "!"].iter().map(|x| x.to_string()).collect()
        );
        assert_eq!(v.string_uses, 4);
    }

    #[test]
    fn arithmetic_and_numeric_assignments_are_not_string_uses() {
        let mut p = prog(vec![
            out(arith_var("?")),
            assign("n", get_var("#")),
            assign(
                "m",
                IrExpr::Arith(
                    Box::new(ArithAst::Bin {
                        op: "+".to_string(),
                        lhs: Box::new(ArithAst::Var("?".to_string())),
                        rhs: Box::new(ArithAst::Num(1)),
                    }),
                    None,
                ),
            ),
        ]);
        p.var_types = vec![
            ("n".to_string(), IrType::Int64),
            ("m".to_string(), IrType::UInt64),
        ];
        let v = analyze(&p);
        assert_eq!(
            v.numeric_specials,
            ["?", "#"].iter().map(|x| x.to_string()).collect()
        );
        assert_eq!(v.string_uses, 0, "numeric-only uses must not count");
    }

    #[test]
    fn untyped_assignment_interpolation_default_and_compare_are_string_uses() {
        let p = prog(vec![
            assign("x", get_var("?")), // untyped scalar -> text
            IrStmt::Expr(IrExpr::Interpolate(vec![
                InterpPart::Lit("v=".to_string()),
                InterpPart::Expr(Box::new(get_var("#"))),
            ])),
            IrStmt::Expr(call(
                "param",
                vec![s(":-"), s("u"), get_var("$")],
            )),
            out(IrExpr::BinOp {
                lhs: Box::new(get_var("!")),
                op: BinOpKind::Eq,
                rhs: Box::new(s("1")),
            }),
            out(sq("$?")), // single quotes never expand
            out(s("$?")),  // double-quoted token expands
        ]);
        let v = analyze(&p);
        assert_eq!(
            v.numeric_specials,
            ["?", "#", "$", "!"].iter().map(|x| x.to_string()).collect()
        );
        assert_eq!(v.string_uses, 5);
    }

    #[test]
    fn nested_blocks_and_sub_param_defaults_are_walked() {
        let cond = IrStmt::If {
            cond: IrExpr::Bool(true),
            then: vec![out(get_var("?"))],
            elsifs: vec![],
            else_: vec![],
        };
        let mut p = prog(vec![cond]);
        p.subs.push(IrSub {
            name: "f".to_string(),
            params: vec!["x".to_string()],
            param_defaults: vec![Some(get_var("#"))],
            body: vec![out(param("/", "!"))],
        });
        let v = analyze(&p);
        assert_eq!(
            v.numeric_specials,
            ["?", "#", "!"].iter().map(|x| x.to_string()).collect()
        );
        assert_eq!(v.string_uses, 3);
    }

    #[test]
    fn rejecting_lookalikes_yields_no_specials_or_uses() {
        let p = prog(vec![
            out(param("slice", "#arr")),
            out(param("len", "?")),
            out(get_var("#var")),
            out(var("?x")),
        ]);
        let v = analyze(&p);
        assert!(v.numeric_specials.is_empty());
        assert_eq!(v.string_uses, 0);
    }

    #[test]
    fn unused_ir_types_are_not_mentioned() {
        // Compile-time guard: tests should not depend on frontend-only fields.
        let _ = IrType::Str;
        let _ = IrStmt::Try {
            body: vec![],
            excepts: vec![TryExcept {
                match_expr: None,
                as_name: None,
                body: vec![],
            }],
            else_body: vec![],
            finally_body: vec![],
        };
        let _ = IrStmt::Case {
            discriminant: var("?"),
            clauses: vec![IrCaseClause {
                patterns: vec!["0".to_string()],
                body: vec![],
            }],
        };
        let _ = IrStmt::Declare {
            vars: vec![Decl {
                name: "x".to_string(),
                sigil: None,
            }],
            init: None,
            local: true,
        };
    }
}
