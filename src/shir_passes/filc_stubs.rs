//! filc_stubs — shared shIR analysis of call-result use contexts for Fil-C.
//!
//! In the C backend's `--fil-c` mode an unimplemented Shell `sh2.*` call is
//! lowered to a small `sh2_<name>()` runtime stub. The stub reports the
//! unsupported construct and aborts; before it does, its C signature must be
//! safe for FIL-C's capability model and must not need a post-render text
//! scrub of casts. The backend knows which names are its stubs only after
//! rendering, so this shared analysis answers the language-neutral question
//! for **every** `IrExpr::Call` in the program:
//!
//! * is the call's RESULT consumed as **text** (`Output`, `echo`/`printf`
//!   arguments, string concatenation, interpolation, string tests, a copy
//!   into a string variable),
//! * consumed as a **number** (arithmetic, numeric test/comparison, a
//!   numeric variable, an array subscript, exit status), or
//! * consumed in a **neutral** context (bare expression statement, return,
//!   or an ambiguous position).
//!
//! The parent renderer intersects [`StubUses::numeric_names`] /
//! [`StubUses::text_names`] with its own stub set. A stub used in a numeric
//! position can return an integer (or the call site can coerce `atoll`), while
//! a stub used as text returns a `char *`; a neutral call uses the safe text
//! signature and never needs an integer-to-pointer cast. Nothing here mutates
//! the IR or emits C.
//!
//! # Conservatism
//!
//! Ambiguous uses are classified [`ResultContext::Neutral`] rather than
//! guessed. The analysis only descends into arguments when the callee's
//! argument contract is known (command words for `echo`, format-directed
//! printf conversions, `test` operators, arithmetic/text helpers); for an
//! unknown function the result context is still recorded, but its arguments
//! are traversed as neutral. A name used in both text and numeric contexts is
//! present in both sets, and `text_sites`/`numeric_sites` count the matching
//! call-use sites. `names` holds every call name observed, including neutral
//! ones, for deterministic diagnostics.

use crate::ir::{BinOpKind, InterpPart, IrExpr, IrProgram, IrStmt, IrType};
use std::collections::BTreeSet;

/// How a call expression's RESULT is consumed by its enclosing context.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResultContext {
    /// The value is used as text (string/char pointer representation).
    Text,
    /// The value is used as a number (status, arithmetic, numeric test).
    Numeric,
    /// The value is discarded or the use is ambiguous.
    Neutral,
}

/// Verdict for a whole program. All sets are sorted (`BTreeSet`) so the
/// result is deterministic across runs and HashMap seeds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StubUses {
    /// Every call function name observed anywhere in the program, including
    /// calls whose result is discarded (neutral).
    pub names: BTreeSet<String>,
    /// Call names that have at least one text-context use.
    pub text_names: BTreeSet<String>,
    /// Call names that have at least one numeric-context use.
    pub numeric_names: BTreeSet<String>,
    /// Number of call result sites consumed as text.
    pub text_sites: usize,
    /// Number of call result sites consumed as a number.
    pub numeric_sites: usize,
}

impl StubUses {
    /// True when `name` has at least one text-context call site.
    pub fn needs_text(&self, name: &str) -> bool {
        self.text_names.contains(name)
    }

    /// True when `name` has at least one numeric-context call site.
    pub fn needs_numeric(&self, name: &str) -> bool {
        self.numeric_names.contains(name)
    }

    /// True when `name` was observed only in neutral positions (no text or
    /// numeric consumer).
    pub fn is_neutral_only(&self, name: &str) -> bool {
        self.names.contains(name)
            && !self.text_names.contains(name)
            && !self.numeric_names.contains(name)
    }
}

/// Analysis entry point; also used by
/// [`crate::shir_passes::filc_stubs::FilCStubs`] in the canonical pipeline.
pub fn analyze(prog: &IrProgram) -> StubUses {
    let numeric_vars: BTreeSet<String> = prog
        .var_types
        .iter()
        .filter(|(_, ty)| is_numeric_type(ty))
        .map(|(name, _)| name.clone())
        .collect();
    let mut w = Walker {
        uses: StubUses::default(),
        numeric_vars: &numeric_vars,
    };
    w.walk_stmts(&prog.stmts);
    for sub in &prog.subs {
        for d in &sub.param_defaults {
            if let Some(e) = d {
                // A default parameter value is a shell word / text source.
                w.walk_expr(e, ResultContext::Text);
            }
        }
        w.walk_stmts(&sub.body);
    }
    w.uses
}

/// Best-effort intrinsic result kind of a single call expression, by callee
/// name. This is only a convenience for diagnostics; [`analyze`] is the
/// authoritative use-site verdict because the same callee can be used as text
/// in one place and numerically in another.
pub fn context_for_call(e: &IrExpr) -> ResultContext {
    let IrExpr::Call { func, args } = e else {
        return ResultContext::Neutral;
    };
    match func.as_str() {
        "getVar" => {
            // `$?`, `$#`, `$$` are numeric shell specials; ordinary variables
            // are text unless the backend's type verdict says otherwise.
            match args.first() {
                Some(IrExpr::Str(name, _))
                    if matches!(name.as_str(), "?" | "#" | "$" | "!") =>
                {
                    ResultContext::Numeric
                }
                _ => ResultContext::Text,
            }
        }
        "param" | "split" | "join" | "capture" | "captureWords"
        | "commandSubstitution" | "brace" | "braceExpand" | "concat" | "strConcat"
        | "strcat" | "arrayIndex" | "arrayItems" | "listVar" => ResultContext::Text,
        "arith" | "test" | "testArith" | "arrayLen" | "isqrt" | "strlen" | "strLen" => {
            ResultContext::Numeric
        }
        // Command executors yield an exit status (numeric) when used as an
        // expression; their nested argument words are classified separately.
        "builtin" | "exec" => ResultContext::Numeric,
        _ => ResultContext::Neutral,
    }
}

/// The canonical-pipeline analysis wrapper.
pub struct FilCStubs;

impl super::Analysis for FilCStubs {
    fn name(&self) -> &'static str {
        "filc_stubs"
    }

    fn run(&self, prog: &IrProgram, ctx: &mut crate::shir_passes::PassContext) {
        ctx.filc_stubs = analyze(prog);
    }
}

fn is_numeric_type(ty: &IrType) -> bool {
    // Fixed-width C integer types and the widthless shell Int verdict. The
    // wildcard keeps this compatible with additive IrType variants.
    matches!(
        ty,
        IrType::Int | IrType::Int32 | IrType::Int64 | IrType::UInt32 | IrType::UInt64
    )
}

struct Walker<'a> {
    uses: StubUses,
    numeric_vars: &'a BTreeSet<String>,
}

impl<'a> Walker<'a> {
    fn record_call(&mut self, func: &str, ctx: ResultContext) {
        self.uses.names.insert(func.to_string());
        match ctx {
            ResultContext::Text => {
                self.uses.text_names.insert(func.to_string());
                self.uses.text_sites += 1;
            }
            ResultContext::Numeric => {
                self.uses.numeric_names.insert(func.to_string());
                self.uses.numeric_sites += 1;
            }
            ResultContext::Neutral => {}
        }
    }

    fn walk_stmts(&mut self, stmts: &[IrStmt]) {
        for st in stmts {
            self.walk_stmt(st);
        }
    }

    fn walk_stmt(&mut self, st: &IrStmt) {
        match st {
            IrStmt::Ext(n) => {
                for c in crate::shir_nodes::ExtNode::children(n.as_ref()) {
                    self.walk_stmt(c);
                }
            }
            IrStmt::Assign {
                targets, expr, asm, ..
            } => {
                for t in targets {
                    for k in &t.indices {
                        self.walk_expr(k, ResultContext::Numeric);
                    }
                }
                // A typed numeric target consumes the value numerically;
                // every other target stores text (C's char* runtime default).
                let ctx = if !targets.is_empty()
                    && targets
                        .iter()
                        .all(|t| self.numeric_vars.contains(&t.var))
                {
                    ResultContext::Numeric
                } else {
                    ResultContext::Text
                };
                self.walk_expr(expr, ctx);
                if let Some(spec) = asm {
                    for (_, e) in &spec.outputs {
                        self.walk_expr(e, ResultContext::Neutral);
                    }
                    for (_, e) in &spec.inputs {
                        self.walk_expr(e, ResultContext::Neutral);
                    }
                }
            }
            IrStmt::Declare { vars, init, .. } => {
                if let Some(e) = init {
                    let ctx = if !vars.is_empty()
                        && vars.iter().all(|d| self.numeric_vars.contains(&d.name))
                    {
                        ResultContext::Numeric
                    } else {
                        ResultContext::Text
                    };
                    self.walk_expr(e, ctx);
                }
            }
            IrStmt::DeclareArray { var, elements, .. } => {
                let ctx = if self.numeric_vars.contains(var) {
                    ResultContext::Numeric
                } else {
                    ResultContext::Text
                };
                for e in elements {
                    self.walk_expr(e, ctx);
                }
            }
            IrStmt::Output { value, .. } => self.walk_expr(value, ResultContext::Text),
            IrStmt::WriteFile { path, content, .. } => {
                self.walk_expr(path, ResultContext::Text);
                self.walk_expr(content, ResultContext::Text);
            }
            IrStmt::If {
                cond,
                then,
                elsifs,
                else_,
            } => {
                self.walk_expr(cond, ResultContext::Numeric);
                self.walk_stmts(then);
                for (c, b) in elsifs {
                    self.walk_expr(c, ResultContext::Numeric);
                    self.walk_stmts(b);
                }
                self.walk_stmts(else_);
            }
            IrStmt::Try {
                body,
                excepts,
                else_body,
                finally_body,
            } => {
                self.walk_stmts(body);
                for e in excepts {
                    if let Some(m) = &e.match_expr {
                        self.walk_expr(m, ResultContext::Neutral);
                    }
                    self.walk_stmts(&e.body);
                }
                self.walk_stmts(else_body);
                self.walk_stmts(finally_body);
            }
            IrStmt::For { iter, body, .. } => {
                self.walk_expr(iter, ResultContext::Text);
                self.walk_stmts(body);
            }
            IrStmt::ForInit {
                init,
                cond,
                step,
                body,
            } => {
                self.walk_stmts(init);
                self.walk_expr(cond, ResultContext::Numeric);
                self.walk_stmts(step);
                self.walk_stmts(body);
            }
            IrStmt::Continue | IrStmt::Break | IrStmt::Label(_) | IrStmt::Goto(_) => {}
            IrStmt::While { cond, body } | IrStmt::DoWhile { body, cond, .. } => {
                self.walk_expr(cond, ResultContext::Numeric);
                self.walk_stmts(body);
            }
            IrStmt::Die { expr, .. } | IrStmt::Warn { expr, .. } => {
                self.walk_expr(expr, ResultContext::Text)
            }
            IrStmt::Exec {
                cmd,
                args,
                redirects,
                env,
                ..
            } => {
                self.walk_expr(cmd, ResultContext::Text);
                for a in args {
                    self.walk_expr(a, ResultContext::Text);
                }
                for r in redirects {
                    self.walk_expr(r, ResultContext::Text);
                }
                for (_, v) in env {
                    self.walk_expr(v, ResultContext::Text);
                }
            }
            IrStmt::Pipeline { stages, .. } => {
                for s in stages {
                    self.walk_stmts(s);
                }
            }
            IrStmt::Return(e) => {
                // The caller's use is not known here: conservative neutral.
                if let Some(e) = e {
                    self.walk_expr(e, ResultContext::Neutral);
                }
            }
            IrStmt::Exit(e) => {
                if let Some(e) = e {
                    self.walk_expr(e, ResultContext::Numeric);
                }
            }
            IrStmt::SetChildError(e) => self.walk_expr(e, ResultContext::Numeric),
            IrStmt::Require(_) | IrStmt::RawText(_) => {}
            IrStmt::Case {
                discriminant,
                clauses,
            } => {
                self.walk_expr(discriminant, ResultContext::Text);
                for c in clauses {
                    self.walk_stmts(&c.body);
                }
            }
            IrStmt::Redirect { inner, redirects } => {
                self.walk_stmts(inner);
                for r in redirects {
                    self.walk_expr(&r.target, ResultContext::Text);
                }
            }
            IrStmt::Function { body, named_blocks, .. } => {
                self.walk_stmts(body);
                for (_, b) in named_blocks {
                    self.walk_stmts(b);
                }
            }
            IrStmt::Subshell(b) | IrStmt::Background(b) | IrStmt::Block(b) => {
                self.walk_stmts(b)
            }
            IrStmt::Select { clauses } => {
                for c in clauses {
                    if let Some(ch) = &c.ch {
                        self.walk_expr(ch, ResultContext::Neutral);
                    }
                    if let Some(v) = &c.value {
                        self.walk_expr(v, ResultContext::Neutral);
                    }
                    self.walk_stmts(&c.body);
                }
            }
            IrStmt::Asm { outputs, inputs, .. } => {
                for (_, e) in outputs {
                    self.walk_expr(e, ResultContext::Neutral);
                }
                for (_, e) in inputs {
                    self.walk_expr(e, ResultContext::Neutral);
                }
            }
            IrStmt::Expr(e) => self.walk_expr(e, ResultContext::Neutral),
            IrStmt::Shaderize { body, .. } => self.walk_stmts(body),
        }
    }

    fn is_numeric_expr(&self, e: &IrExpr) -> bool {
        match e {
            IrExpr::Int(_) | IrExpr::Arith(_, _) => true,
            IrExpr::Var(name, _) | IrExpr::Ident(name) => self.numeric_vars.contains(name),
            IrExpr::Call { func, .. } => {
                matches!(func.as_str(), "arith" | "testArith" | "arrayLen" | "isqrt")
            }
            _ => false,
        }
    }

    fn walk_expr(&mut self, e: &IrExpr, ctx: ResultContext) {
        match e {
            IrExpr::Call { func, args } => {
                self.record_call(func, ctx);
                self.walk_call_args(func, args, ctx);
            }
            IrExpr::MethodCall { obj, args, .. } => {
                self.walk_expr(obj, ResultContext::Neutral);
                for a in args {
                    self.walk_expr(a, ResultContext::Neutral);
                }
            }
            IrExpr::BinOp { lhs, op, rhs } => match op {
                BinOpKind::Concat => {
                    self.walk_expr(lhs, ResultContext::Text);
                    self.walk_expr(rhs, ResultContext::Text);
                }
                BinOpKind::Add
                | BinOpKind::Sub
                | BinOpKind::Mul
                | BinOpKind::Div
                | BinOpKind::Mod
                | BinOpKind::Pow
                | BinOpKind::BitAnd
                | BinOpKind::BitOr
                | BinOpKind::BitXor
                | BinOpKind::ShiftL
                | BinOpKind::ShiftR => {
                    self.walk_expr(lhs, ResultContext::Numeric);
                    self.walk_expr(rhs, ResultContext::Numeric);
                }
                // Logical/boolean operands are truthiness/status values.
                BinOpKind::And | BinOpKind::Or | BinOpKind::Not => {
                    self.walk_expr(lhs, ResultContext::Numeric);
                    self.walk_expr(rhs, ResultContext::Numeric);
                }
                // A comparison is numeric when either side is provably
                // numeric; otherwise it is the shell's string comparison.
                BinOpKind::Eq
                | BinOpKind::Ne
                | BinOpKind::Lt
                | BinOpKind::Gt
                | BinOpKind::Le
                | BinOpKind::Ge => {
                    let c = if self.is_numeric_expr(lhs) || self.is_numeric_expr(rhs) {
                        ResultContext::Numeric
                    } else {
                        ResultContext::Text
                    };
                    self.walk_expr(lhs, c);
                    self.walk_expr(rhs, c);
                }
            },
            IrExpr::Index { key, .. } => self.walk_expr(key, ResultContext::Numeric),
            IrExpr::Ternary { cond, then, else_ } => {
                self.walk_expr(cond, ResultContext::Numeric);
                self.walk_expr(then, ctx);
                self.walk_expr(else_, ctx);
            }
            IrExpr::DefinedOr { expr, default } => {
                self.walk_expr(expr, ctx);
                self.walk_expr(default, ctx);
            }
            IrExpr::Interpolate(parts) => {
                for part in parts {
                    if let InterpPart::Expr(x) = part {
                        self.walk_expr(x, ResultContext::Text);
                    }
                }
            }
            IrExpr::Capture { expr, .. } => self.walk_expr(expr, ResultContext::Text),
            IrExpr::Arrow(body) => self.walk_stmts(body),
            IrExpr::Array(items) => {
                for i in items {
                    self.walk_expr(i, ctx);
                }
            }
            IrExpr::ArrayComp {
                iter,
                elem,
                cond,
                ..
            } => {
                self.walk_expr(iter, ResultContext::Text);
                self.walk_expr(elem, ctx);
                if let Some(c) = cond {
                    self.walk_expr(c, ResultContext::Numeric);
                }
            }
            IrExpr::Lambda { body, .. } => self.walk_stmts(body),
            IrExpr::Splice(inner) => self.walk_expr(inner, ctx),
            IrExpr::Object(props) => {
                for (_, v) in props {
                    self.walk_expr(v, ResultContext::Neutral);
                }
            }
            IrExpr::Ext(n) => {
                for c in crate::shir_nodes::ExtExpr::children(n.as_ref()) {
                    self.walk_expr(c, ctx);
                }
            }
            IrExpr::Var(_, _)
            | IrExpr::Ident(_)
            | IrExpr::Str(_, _)
            | IrExpr::Int(_)
            | IrExpr::Bool(_)
            | IrExpr::Json(_)
            | IrExpr::Regex { .. }
            | IrExpr::Range { .. }
            | IrExpr::RawExpr(_)
            | IrExpr::Arith(_, _) => {}
        }
    }

    fn walk_call_args(&mut self, func: &str, args: &[IrExpr], ctx: ResultContext) {
        match func {
            "builtin" | "exec" => self.walk_command_args(args),
            "test" | "[" => self.walk_test_args(args),
            "arith" | "testArith" => {
                for a in args {
                    self.walk_expr(a, ResultContext::Numeric);
                }
            }
            "getVar" => {
                for a in args {
                    self.walk_expr(a, ResultContext::Neutral);
                }
            }
            "setVar" | "setArray" | "setArrayAppend" | "setArrayIndex" => {
                // First arg is the target name; stored values are text unless
                // the caller's target typing says otherwise.
                for a in args.iter().skip(1) {
                    let c = if ctx == ResultContext::Numeric {
                        ResultContext::Numeric
                    } else {
                        ResultContext::Text
                    };
                    self.walk_expr(a, c);
                }
            }
            "param" => self.walk_param_args(args),
            "split" | "capture" | "captureWords" | "commandSubstitution" | "brace"
            | "braceExpand" | "join" | "concat" | "strConcat" | "strcat"
            | "strlen" | "strLen" => {
                for a in args {
                    self.walk_expr(a, ResultContext::Text);
                }
            }
            "isqrt" => {
                for a in args {
                    self.walk_expr(a, ResultContext::Numeric);
                }
            }
            "arrayIndex" => {
                for (i, a) in args.iter().enumerate() {
                    let c = if i == 0 {
                        ResultContext::Neutral
                    } else {
                        ResultContext::Numeric
                    };
                    self.walk_expr(a, c);
                }
            }
            _ => {
                // Unknown callee: do not guess how it interprets arguments.
                for a in args {
                    self.walk_expr(a, ResultContext::Neutral);
                }
            }
        }
    }

    /// Command-call arguments: recognize the word/format shape of the common
    /// emulable commands; anything else is neutral.
    fn walk_command_args(&mut self, args: &[IrExpr]) {
        let cmd = args.first().and_then(|a| match a {
            IrExpr::Str(s, _) => Some(s.as_str()),
            _ => None,
        });
        // Walk the command word itself (it is usually a literal; if it is a
        // compound expression it is a command-name string).
        if let Some(first) = args.first() {
            self.walk_expr(first, ResultContext::Text);
        }
        let rest = args.get(1..).unwrap_or(&[]);
        match cmd {
            Some("echo") => {
                for a in rest {
                    self.walk_expr(a, ResultContext::Text);
                }
            }
            Some("printf") => self.walk_printf_args(rest),
            Some("test") | Some("[") => self.walk_test_args(rest),
            _ => {
                for a in rest {
                    self.walk_expr(a, ResultContext::Neutral);
                }
            }
        }
    }

    fn walk_printf_args(&mut self, rest: &[IrExpr]) {
        // The common A1 shape is an Array of words:
        //   Call{builtin, [Str("printf"), Array([Str(fmt), arg, ...])]}
        // The flat shape (`printf fmt arg...`) is handled too.
        if let Some(IrExpr::Array(items)) = rest.first() {
            if matches!(items.first(), Some(IrExpr::Str(_, _))) {
                let fmt = match &items[0] {
                    IrExpr::Str(s, _) => s.as_str(),
                    _ => unreachable!(),
                };
                self.walk_expr(&items[0], ResultContext::Text);
                self.walk_printf_values(fmt, &items[1..]);
                return;
            }
        }
        if let Some(IrExpr::Str(fmt, _)) = rest.first() {
            let fmt = fmt.clone();
            self.walk_expr(&rest[0], ResultContext::Text);
            self.walk_printf_values(&fmt, &rest[1..]);
            return;
        }
        for a in rest {
            self.walk_expr(a, ResultContext::Neutral);
        }
    }

    fn walk_printf_values(&mut self, fmt: &str, vals: &[IrExpr]) {
        let contexts = printf_contexts(fmt);
        for (i, v) in vals.iter().enumerate() {
            let c = if contexts.is_empty() {
                ResultContext::Neutral
            } else {
                contexts[i % contexts.len()]
            };
            self.walk_expr(v, c);
        }
    }

    fn walk_test_args(&mut self, args: &[IrExpr]) {
        let mut numeric = false;
        let mut text = false;
        for a in args {
            if let IrExpr::Str(tok, _) = a {
                match tok.trim() {
                    "-eq" | "-ne" | "-lt" | "-le" | "-gt" | "-ge" | "-nt" | "-ot"
                    | "-ef" => numeric = true,
                    "-z" | "-n" | "=" | "==" | "!=" | "<" | ">" | "=~" => text = true,
                    _ => {}
                }
            }
        }
        let ctx = if numeric && !text {
            ResultContext::Numeric
        } else if text && !numeric {
            ResultContext::Text
        } else {
            ResultContext::Neutral
        };
        for a in args {
            if matches!(a, IrExpr::Str(_, _)) {
                self.walk_expr(a, ResultContext::Neutral);
            } else {
                self.walk_expr(a, ctx);
            }
        }
    }

    fn walk_param_args(&mut self, args: &[IrExpr]) {
        let op = match args.first() {
            Some(IrExpr::Str(s, _)) => s.as_str(),
            _ => "",
        };
        for (i, a) in args.iter().enumerate() {
            if i < 2 && matches!(a, IrExpr::Str(_, _)) {
                self.walk_expr(a, ResultContext::Neutral);
                continue;
            }
            let c = match op {
                // Slice offsets/lengths are arithmetic.
                ":" | "slice" => ResultContext::Numeric,
                // Default/alternate/error words are text.
                "-" | "+" | "=" | "?" | ":?" | "default" => ResultContext::Text,
                // `${#v}` length is numeric; but a length of a text value
                // still reads text for its argument.
                "#" => ResultContext::Text,
                _ => ResultContext::Neutral,
            };
            self.walk_expr(a, c);
        }
    }
}

/// Derive the argument context of each printf conversion in `fmt`.
/// `%%` consumes no argument; flags/width/precision/length modifiers are
/// skipped; `*` width/precision consumes a numeric argument. Extra shell
/// values reuse the format conversions, matching `printf`'s format reuse.
fn printf_contexts(fmt: &str) -> Vec<ResultContext> {
    let b = fmt.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < b.len() {
        if b[i] != b'%' {
            i += 1;
            continue;
        }
        i += 1;
        if i < b.len() && b[i] == b'%' {
            i += 1;
            continue;
        }
        // Flags.
        while i < b.len() && matches!(b[i], b'#' | b'0' | b'-' | b' ' | b'+' | b'\'') {
            i += 1;
        }
        // Width.
        if i < b.len() && b[i] == b'*' {
            out.push(ResultContext::Numeric);
            i += 1;
        } else {
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
        }
        // Precision.
        if i < b.len() && b[i] == b'.' {
            i += 1;
            if i < b.len() && b[i] == b'*' {
                out.push(ResultContext::Numeric);
                i += 1;
            } else {
                while i < b.len() && b[i].is_ascii_digit() {
                    i += 1;
                }
            }
        }
        // Length modifiers.
        while i < b.len() && matches!(b[i], b'h' | b'l' | b'j' | b'z' | b't' | b'L') {
            i += 1;
        }
        if i < b.len() {
            let conv = b[i];
            i += 1;
            let ctx = match conv {
                b's' | b'b' | b'q' => ResultContext::Text,
                b'd' | b'i' | b'u' | b'o' | b'x' | b'X' | b'e' | b'E' | b'f' | b'F'
                | b'g' | b'G' | b'a' | b'A' | b'c' => ResultContext::Numeric,
                _ => ResultContext::Neutral,
            };
            out.push(ctx);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{AssignTarget, Decl, IrSub, StrStyle};

    fn s(v: &str) -> IrExpr {
        IrExpr::Str(v.to_string(), StrStyle::DoubleQuoted)
    }

    fn call(func: &str) -> IrExpr {
        IrExpr::Call {
            func: func.to_string(),
            args: vec![],
        }
    }

    fn call_args(func: &str, args: Vec<IrExpr>) -> IrExpr {
        IrExpr::Call {
            func: func.to_string(),
            args,
        }
    }

    fn output(e: IrExpr) -> IrStmt {
        IrStmt::Output {
            value: e,
            newline: true,
            target: None,
        }
    }

    fn expr_stmt(e: IrExpr) -> IrStmt {
        IrStmt::Expr(e)
    }

    fn assign(var: &str, e: IrExpr) -> IrStmt {
        IrStmt::Assign {
            targets: vec![AssignTarget {
                var: var.to_string(),
                sigil: None,
                indices: vec![],
            }],
            expr: e,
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
    fn output_call_is_text() {
        let p = prog(vec![output(call("mystery"))]);
        let u = analyze(&p);
        assert!(u.names.contains("mystery"));
        assert!(u.needs_text("mystery"));
        assert!(!u.needs_numeric("mystery"));
        assert_eq!(u.text_sites, 1);
        assert_eq!(u.numeric_sites, 0);
    }

    #[test]
    fn arithmetic_operand_is_numeric() {
        let p = prog(vec![output(IrExpr::BinOp {
            lhs: Box::new(call("mystery")),
            op: BinOpKind::Add,
            rhs: Box::new(IrExpr::Int(1)),
        })]);
        let u = analyze(&p);
        assert!(u.needs_numeric("mystery"));
        assert!(!u.needs_text("mystery"));
        assert_eq!(u.numeric_sites, 1);
        assert_eq!(u.text_sites, 0);
    }

    #[test]
    fn bare_call_stmt_is_neutral_and_uncounted() {
        let p = prog(vec![expr_stmt(call("mystery"))]);
        let u = analyze(&p);
        assert!(u.names.contains("mystery"));
        assert!(u.is_neutral_only("mystery"));
        assert_eq!(u.text_sites, 0);
        assert_eq!(u.numeric_sites, 0);
    }

    #[test]
    fn same_name_in_text_and_numeric_sets() {
        let p = prog(vec![
            output(call("mystery")),
            output(IrExpr::BinOp {
                lhs: Box::new(call("mystery")),
                op: BinOpKind::Sub,
                rhs: Box::new(IrExpr::Int(2)),
            }),
        ]);
        let u = analyze(&p);
        assert!(u.needs_text("mystery"));
        assert!(u.needs_numeric("mystery"));
        assert_eq!(u.text_sites, 1);
        assert_eq!(u.numeric_sites, 1);
        // names is a set: one entry despite two sites.
        assert_eq!(u.names.iter().filter(|n| n.as_str() == "mystery").count(), 1);
    }

    #[test]
    fn nested_calls_are_traversed_once() {
        let p = prog(vec![output(call_args(
            "param",
            vec![s("-"), s("v"), call("inner")],
        ))]);
        let u = analyze(&p);
        assert!(u.needs_text("param"));
        assert!(u.needs_text("inner"));
        assert_eq!(u.text_sites, 2);
        assert_eq!(u.names.len(), 2);
    }

    #[test]
    fn unknown_call_args_are_neutral_but_result_is_recorded() {
        let p = prog(vec![output(call_args("wrapper", vec![call("inner")]))]);
        let u = analyze(&p);
        assert!(u.needs_text("wrapper"));
        assert!(u.names.contains("inner"));
        assert!(u.is_neutral_only("inner"));
    }

    #[test]
    fn printf_format_selects_text_and_numeric_args() {
        let p = prog(vec![expr_stmt(call_args(
            "builtin",
            vec![
                s("printf"),
                IrExpr::Array(vec![
                    s("n=%lld s=%s\\n"),
                    call("num"),
                    call("txt"),
                ]),
            ],
        ))]);
        let u = analyze(&p);
        assert!(u.is_neutral_only("builtin"));
        assert!(u.needs_numeric("num"));
        assert!(!u.needs_text("num"));
        assert!(u.needs_text("txt"));
        assert!(!u.needs_numeric("txt"));
    }

    #[test]
    fn printf_flat_and_percent_and_star() {
        let p = prog(vec![expr_stmt(call_args(
            "exec",
            vec![s("printf"), s("%*s%%"), call("width"), call("word")],
        ))]);
        let u = analyze(&p);
        // `*` consumes numeric width; `%s` consumes text word.
        assert!(u.needs_numeric("width"));
        assert!(u.needs_text("word"));
        // `%%` does not consume an argument, and format reuse does not invent
        // a numeric use for a missing arg.
        assert!(!u.needs_numeric("word"));
        assert_eq!(printf_contexts("%%"), Vec::<ResultContext>::new());
        assert_eq!(
            printf_contexts("%*s%lld"),
            vec![ResultContext::Numeric, ResultContext::Text, ResultContext::Numeric]
        );
    }

    #[test]
    fn echo_array_words_are_text() {
        let p = prog(vec![expr_stmt(call_args(
            "builtin",
            vec![
                s("echo"),
                IrExpr::Array(vec![call("mystery"), s("tail")]),
            ],
        ))]);
        let u = analyze(&p);
        assert!(u.is_neutral_only("builtin"));
        assert!(u.needs_text("mystery"));
        assert_eq!(u.text_sites, 1);
    }

    #[test]
    fn test_operator_distinguishes_numeric_and_string() {
        let numeric = prog(vec![IrStmt::If {
            cond: call_args("test", vec![s("-eq"), call("mystery")]),
            then: vec![],
            elsifs: vec![],
            else_: vec![],
        }]);
        let u = analyze(&numeric);
        assert!(u.needs_numeric("test"));
        assert!(u.needs_numeric("mystery"));
        assert!(!u.needs_text("mystery"));

        let string = prog(vec![IrStmt::If {
            cond: call_args("test", vec![s("-n"), call("mystery")]),
            then: vec![],
            elsifs: vec![],
            else_: vec![],
        }]);
        let u = analyze(&string);
        assert!(u.needs_text("mystery"));
        assert!(!u.needs_numeric("mystery"));

        let ambiguous = prog(vec![expr_stmt(call_args(
            "test",
            vec![call("mystery")],
        ))]);
        let u = analyze(&ambiguous);
        assert!(u.is_neutral_only("mystery"));
    }

    #[test]
    fn typed_assignment_is_numeric_untyped_is_text() {
        let mut p = prog(vec![assign("n", call("mystery"))]);
        p.var_types.push(("n".to_string(), IrType::Int));
        let u = analyze(&p);
        assert!(u.needs_numeric("mystery"));
        assert!(!u.needs_text("mystery"));

        let p = prog(vec![assign("x", call("mystery"))]);
        let u = analyze(&p);
        assert!(u.needs_text("mystery"));
        assert!(!u.needs_numeric("mystery"));
    }

    #[test]
    fn declare_init_and_array_elements_use_target_type() {
        let p = prog(vec![
            IrStmt::Declare {
                vars: vec![Decl {
                    name: "x".to_string(),
                    sigil: None,
                }],
                init: Some(call("mystery")),
                local: true,
            },
            IrStmt::DeclareArray {
                var: "arr".to_string(),
                sigil: None,
                elements: vec![call("elem")],
            },
        ]);
        let u = analyze(&p);
        assert!(u.needs_text("mystery"));
        assert!(u.needs_text("elem"));
    }

    #[test]
    fn top_level_and_subs_are_both_walked() {
        let mut p = prog(vec![output(call("top"))]);
        p.subs.push(IrSub {
            name: "f".to_string(),
            params: vec![],
            param_defaults: vec![Some(call("default"))],
            body: vec![output(call("subcall"))],
        });
        let u = analyze(&p);
        assert!(u.needs_text("top"));
        assert!(u.needs_text("subcall"));
        assert!(u.needs_text("default"));
    }

    #[test]
    fn comparisons_choose_context_by_operand_kind() {
        // Call compared with a string literal is text.
        let p = prog(vec![IrStmt::If {
            cond: IrExpr::BinOp {
                lhs: Box::new(call("mystery")),
                op: BinOpKind::Eq,
                rhs: Box::new(s("foo")),
            },
            then: vec![],
            elsifs: vec![],
            else_: vec![],
        }]);
        let u = analyze(&p);
        assert!(u.needs_text("mystery"));
        assert!(!u.needs_numeric("mystery"));

        // Call compared with an Arith expression is numeric.
        let p = prog(vec![IrStmt::If {
            cond: IrExpr::BinOp {
                lhs: Box::new(call("mystery")),
                op: BinOpKind::Eq,
                rhs: Box::new(IrExpr::Arith(
                    Box::new(crate::ir::ArithAst::Num(1)),
                    None,
                )),
            },
            then: vec![],
            elsifs: vec![],
            else_: vec![],
        }]);
        let u = analyze(&p);
        assert!(u.needs_numeric("mystery"));
        assert!(!u.needs_text("mystery"));
    }

    #[test]
    fn deterministic_repeatable_and_sorted() {
        let p = prog(vec![
            output(call("zeta")),
            expr_stmt(call("alpha")),
            output(call("zeta")),
        ]);
        let a = analyze(&p);
        let b = analyze(&p);
        assert_eq!(a, b);
        let names: Vec<&str> = a.names.iter().map(|s| s.as_str()).collect();
        assert_eq!(names, vec!["alpha", "zeta"]);
        assert_eq!(a.text_sites, 2);
    }

    #[test]
    fn intrinsic_context_helper() {
        assert_eq!(context_for_call(&call("getVar")), ResultContext::Text);
        assert_eq!(
            context_for_call(&call_args("getVar", vec![s("?")])),
            ResultContext::Numeric
        );
        assert_eq!(context_for_call(&call("arith")), ResultContext::Numeric);
        assert_eq!(context_for_call(&call("param")), ResultContext::Text);
        assert_eq!(context_for_call(&call("mystery")), ResultContext::Neutral);
    }
}
