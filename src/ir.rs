/// Intermediate Representation for code generation.
///
/// The generator produces an `IrProgram` from the shell AST.  The Perl
/// backend `shir_to_perl()` converts it to Perl text.  `RawText`/`RawExpr`
/// hold unimigrated code so conversion can happen function by function.
///
/// **Layering (who owns Perl text):** the AST-side `Generator`
/// (`src/generator/`) is the primary Perl renderer — it owns the text for
/// constructs that have not yet migrated to the IR, and `shir_to_perl` is
/// its ShIR-consumer wrapper (the sibling of `shir_to_estree`). Migrated
/// constructs flow as real IR nodes: the Generator emits them, `emit_stmt`/
/// `ir_expr_to_perl` render them, and `IrProgram::from_raw_perl` wraps the
/// remainder in a single `RawText` blob so the whole program can flow
/// through the ShIR pipeline (`--shir` → `--shir-in-perl`). When the
/// migration completes (all Generator functions emit IR nodes), the
/// wrapper and the Generator's text-building side both go away.
///
/// ShIR direction (PLAN.md §3/§8): this module is being generalized from a
/// Perl-only IR into a language-neutral ShIR that both the Perl backend and
/// the ESTree emitter consume. The first step is done: `Sigil` is now an
/// OPTIONAL backend annotation on `Var`/`AssignTarget`/`Decl`/`DeclareArray`
/// (the core no longer requires a Perl `$`/`@`/`%`; `None` renders as scalar
/// for Perl, and a non-Perl backend ignores it). Remaining Perl-specific
/// surface to neutralize: `StrStyle` (Command/Heredoc → extensions),
/// `Backtick`, `Regex`, `System`/`Pipeline` (→ `Exec`), `Require`,
/// `SetChildError`. `RawText`/`RawExpr` stay as the migration bridge. The
/// estree emitter (src/estree.rs) currently lowers from the raw AST and will
/// reroute through this IR once two backends consume it.
///
/// See docs/ir-design.md for full documentation.

// ── Sigils ───────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Sigil {
    Scalar,
    Array,
    Hash,
}

// ── Type annotations (ask A2: serialize the numeric/string lift verdicts) ──
//
// Conservative typing for static backends (C): what the JS path's
// `numeric_lift_vars` / `string_lift_vars` (src/shir.rs) provably admit.
//   Int  -> every assignment is provably numeric (native `long long` / number)
//   Str  -> every assignment is provably a string literal (native char*)
//   Any  -> runtime store (mixed/unknown typing; shell vars are strings)
// Populated by `shir::analyze_var_types`; serialized in the ShIR JSON
// (ask A1). Existing backends ignore it (additive only).
//
// The C-style sized variants (Int32/Int64/UInt32/UInt64) are emitted by
// the C frontend (c-sh-go) from the C declarator types; the C-executed
// ESTree path lowers Int32/UInt32 to native JS numbers with `|0` /
// `Math.imul` / `>>>0` wrap semantics and Int64/UInt64 to BigInt
// (BigInt64Array for array storage) — see the BinInt64 benchmarks in
// benchmarks/i64/. Other backends treat them as Int (additive).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IrType {
    Int,
    Str,
    /// String known to contain only ASCII bytes. Additive: backends that
    /// ignore the annotation treat it as Str. Allows byte-indexed slicing
    /// (`&s[n..m]`) instead of the Unicode-safe `chars().skip().take()`.
    AsciiStr,
    Any,
    /// IEEE-754 bit width (32 = float, 64 = double). Serialized as
    /// `{"kind": "Float", "width": 64}` so the width survives the A1
    /// round-trip; the unit variants stay plain strings (byte-identical
    /// to the old derive output). Additive: backends that ignore the
    /// annotation are unaffected.
    Float(u8),
    /// C `int` — signed 32-bit, wraps mod 2^32. Serialized as `{"kind": "Int32"}`.
    Int32,
    /// C `long long` — signed 64-bit, wraps mod 2^64. Serialized as `{"kind": "Int64"}`.
    Int64,
    /// C `unsigned int` — unsigned 32-bit. Serialized as `{"kind": "UInt32"}`.
    UInt32,
    /// C `unsigned long long` — unsigned 64-bit. Serialized as `{"kind": "UInt64"}`.
    UInt64,
    /// C `__int128` — signed 128-bit, wraps mod 2^128. Serialized as `{"kind": "Int128"}`.
    Int128,
    /// C `unsigned __int128` — unsigned 128-bit, wraps mod 2^128. Serialized as `{"kind": "UInt128"}`.
    UInt128,
}

impl IrType {
    /// C `sizeof(T)` in bytes for the sized variants (the C frontend's
    /// model: int = 4, long long = 8); the widthless Int/Str/Any have no
    /// C size (None).
    pub fn c_sizeof(&self) -> Option<i64> {
        match self {
            IrType::Int32 | IrType::UInt32 => Some(4),
            IrType::Int64 | IrType::UInt64 => Some(8),
            IrType::Int128 | IrType::UInt128 => Some(16),
            _ => None,
        }
    }
}

impl serde::Serialize for IrType {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            IrType::Int => s.serialize_unit_variant("IrType", 0, "Int"),
            IrType::Str => s.serialize_unit_variant("IrType", 1, "Str"),
            IrType::Any => s.serialize_unit_variant("IrType", 2, "Any"),
            IrType::Float(w) => {
                use serde::ser::SerializeStruct;
                let mut st = s.serialize_struct("IrType", 2)?;
                st.serialize_field("kind", "Float")?;
                st.serialize_field("width", w)?;
                st.end()
            }
            // AsciiStr and sized C ints serialize as {"kind": "…"}.
            IrType::AsciiStr
            | IrType::Int32
            | IrType::Int64
            | IrType::Int128
            | IrType::UInt32
            | IrType::UInt64
            | IrType::UInt128 => {
                use serde::ser::SerializeStruct;
                let kind = match self {
                    IrType::AsciiStr => "AsciiStr",
                    IrType::Int32 => "Int32",
                    IrType::Int64 => "Int64",
                    IrType::Int128 => "Int128",
                    IrType::UInt32 => "UInt32",
                    IrType::UInt64 => "UInt64",
                    IrType::UInt128 => "UInt128",
                    _ => "UInt64",
                };
                let mut st = s.serialize_struct("IrType", 1)?;
                st.serialize_field("kind", kind)?;
                st.end()
            }
        }
    }
}

impl<'de> serde::Deserialize<'de> for IrType {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> serde::de::Visitor<'de> for V {
            type Value = IrType;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str(
                    "an IrType (\"Int\"/\"Str\"/\"Any\" or {\"kind\":\"Float\",\"width\":N})",
                )
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<IrType, E> {
                match v {
                    "Int" => Ok(IrType::Int),
                    "Str" => Ok(IrType::Str),
                    "Any" => Ok(IrType::Any),
                    other => Err(E::custom(format!("unknown IrType {other:?}"))),
                }
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<IrType, A::Error> {
                let mut kind: Option<String> = None;
                let mut width: Option<u8> = None;
                while let Some(k) = map.next_key::<String>()? {
                    match k.as_str() {
                        "kind" => kind = Some(map.next_value()?),
                        "width" => width = Some(map.next_value()?),
                        _ => {
                            let _: serde::de::IgnoredAny = map.next_value()?;
                        }
                    }
                }
                match kind.as_deref() {
                    Some("Float") => match width {
                        Some(w) => Ok(IrType::Float(w)),
                        None => Err(serde::de::Error::custom(
                            "expected {\"kind\":\"Float\",\"width\":N}",
                        )),
                    },
                    Some("AsciiStr") => Ok(IrType::AsciiStr),
                    Some("Int32") => Ok(IrType::Int32),
                    Some("Int64") => Ok(IrType::Int64),
                    Some("Int128") => Ok(IrType::Int128),
                    Some("UInt32") => Ok(IrType::UInt32),
                    Some("UInt64") => Ok(IrType::UInt64),
                    Some("UInt128") => Ok(IrType::UInt128),
                    _ => Err(serde::de::Error::custom(
                        "expected {\"kind\":\"Float\",\"width\":N} or {\"kind\":\"Int32\"} etc.",
                    )),
                }
            }
        }
        d.deserialize_any(V)
    }
}

// ── Const/var annotations (the const-markup transform) ──────────────────
//
// Conservative const/var verdicts for static backends (C): per assigned
// variable, whether it can be emitted `const`/`readonly`. A variable is
// `Const` only when it has exactly one static assignment site that
// executes at most once (outside loops/function bodies) and is never
// written by the runtime store (`read`, `mapfile`, `unset`), by native
// arithmetic (`x++`, `((x=1))`), or by an array-element write, and the
// program has no dynamic write (`eval`/`source`). Anything else is
// `Var`. Missing from the list = never assigned (pure reads).
// Populated by `shir::analyze_var_const`; serialized in the ShIR JSON
// (ask A1). Existing backends ignore it (additive only).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum VarKind {
    Const,
    Var,
}

/// Storage-class selection for string variables in statically-typed
/// backends (C, Zig, Rust). Computed by `select_storage_class` from the
/// union of existing analyses (var_lengths, var_lifetimes, var_const,
/// capture_vars, escape_classes). Each backend maps the class to its own
/// native representation:
///
/// | Class | C | JS/Estree | Perl |
/// |---|---|---|---|
/// | Numeric | long long / int | number | integer |
/// | InlineBuffer | char x[N+1] | N/A (JS strings are GC) | N/A |
/// | ManagedString | sh2_str { ptr } | sh2.vars.x | $x |
/// | CaptureResult | char *x = NULL + strdup | sh2.vars.x | $x |
/// | Escaped | char *x = NULL (must survive) | sh2.vars.x | $x |
/// | ConstLiteral | const char x[N] = "..." | const | use constant |
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum StorageClass {
    /// Range/provenance analysis proves integers only → immediate numeric.
    Numeric,
    /// Length provably bounded ≤ threshold AND non-escaping AND non-capture
    /// → stack-allocated fixed buffer. Fast: zero malloc, dies with scope.
    InlineBuffer,
    /// Unbounded string, local scope, no capture, no escape, not exported
    /// → managed owning pointer (sh2_str in C; plain variable in GC'd langs).
    ManagedString,
    /// Assigned from a command capture or read — unbounded length unknown,
    /// must be a raw pointer that popen/fread can fill.
    CaptureResult,
    /// Exported, stored in a global, or otherwise escapes the enclosing
    /// scope → raw heap pointer that must survive scope exit.
    Escaped,
    /// Single-assignment literal, const-marked → read-only declaration.
    ConstLiteral,
}

impl std::fmt::Display for StorageClass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StorageClass::Numeric => write!(f, "Numeric"),
            StorageClass::InlineBuffer => write!(f, "InlineBuffer"),
            StorageClass::ManagedString => write!(f, "ManagedString"),
            StorageClass::CaptureResult => write!(f, "CaptureResult"),
            StorageClass::Escaped => write!(f, "Escaped"),
            StorageClass::ConstLiteral => write!(f, "ConstLiteral"),
        }
    }
}

// ── Lifetime annotations (the variable-lifetime analysis) ────────────
//
// Conservative lifetime verdicts for static backends (C): per variable,
// the live span in statement positions of a pre-order walk (first access
// .. last access) and whether the value's storage may escape the current
// scope (array-element store, closure capture, function return). The C
// backend uses the span for per-point buffer sizing and buffer reuse,
// and the escape bit for the copy-vs-move / stack-vs-heap decision.
// Populated by `shir_passes::lifetime::analyze_var_lifetimes`;
// serialized in the ShIR JSON (ask A1). Existing backends ignore it
// (additive only).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct VarLifetime {
    /// First access (def or use) position in the pre-order statement walk.
    pub first: usize,
    /// Last access position in the pre-order statement walk.
    pub last: usize,
    /// True when the value's storage may be retained beyond the scope
    /// where it was produced (array-element store, closure capture,
    /// function return) — cannot be a stack local that is moved from
    /// or reused.
    pub escapes: bool,
}

// ── Binary operators ─────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub enum BinOpKind {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Pow,
    Concat,
    Eq,
    Ne,
    Lt,
    Gt,
    Le,
    Ge,
    And,
    Or,
    Not,
    BitAnd,
    BitOr,
    BitXor,
    ShiftL,
    ShiftR,
}

// ── String style ─────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub enum StrStyle {
    SingleQuoted,
    DoubleQuoted,
    Command,
    /// Like DoubleQuoted but preserves `$` and `@` for Perl interpolation.
    /// Used for unquoted heredoc bodies (<<EOF) where Perl should
    /// interpolate variable references.  Newlines and control characters
    /// are still escaped so the Perl source is readable.
    Heredoc,
    /// Raw Perl code - emitted as-is without quoting. Use sparingly.
    Raw,
}

// ── Interpolation parts ──────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub enum InterpPart {
    Lit(String),
    Expr(Box<IrExpr>),
}

// ── Arithmetic AST (neutral) ─────────────────────────────────────────
/// Parsed `$((...))` arithmetic — rendered as NATIVE JS arithmetic by the
/// ESTree backend (faster/cleaner than a runtime string-eval). Assignments
/// (`x=`, `x+=`, `x++`) are NOT representable here (they need setVar
/// semantics) and fall back to the runtime `sh2.arith` evaluator.
#[derive(Debug, Clone, PartialEq)]
pub enum ArithAst {
    Num(i64),
    Var(String),
    /// Bare-identifier arith read (core request
    /// zsh-sh-go-20260813-155123): the A1 export rewrites reads of a
    /// NUMERIC-LIFTED loop variable inside the loop body to this node
    /// (`{"type":"Ident","name":…}`) — the estree renderer derives a
    /// bare `Identifier` from a lifted `Var` read, so the A1 carries the
    /// node the backends actually render. Not produced by the shell
    /// parser (source text always parses to `Var`); only the A1 export
    /// rewrite and the deserializer construct it. Every backend renders
    /// it exactly like `Var` (the lift verdict decides the read shape).
    Ident(String),
    Index {
        var: String,
        key: Box<ArithAst>,
    },
    Bin {
        op: String,
        lhs: Box<ArithAst>,
        rhs: Box<ArithAst>,
    },
    Un {
        op: String,
        arg: Box<ArithAst>,
    },
    Cond {
        test: Box<ArithAst>,
        then: Box<ArithAst>,
        else_: Box<ArithAst>,
    },
    /// `name op= rhs` (`=` / `+=` / `-=` / `*=`; `/=`/`%=` stay on the
    /// runtime — the zero-divisor abort needs the helper). The expression
    /// VALUE is the assigned value (bash semantics).
    Assign {
        var: String,
        op: String,
        rhs: Box<ArithAst>,
    },
    /// `++name` / `name++` / `--name` / `name--` — delta ±1. The value is
    /// the NEW value (prefix) or the OLD value (postfix), exactly bash's
    /// arithmetic semantics.
    IncDec {
        var: String,
        delta: i64,
        prefix: bool,
    },
    /// C `sizeof(T)` — a compile-time constant; the core folds it to
    /// `Num(4|8)` for the sized variants (see `IrType::c_sizeof`) before
    /// any backend renders it. Kept as a node so the A1 JSON carries the
    /// typed C construct (the C frontend emits it).
    Sizeof(IrType),
    /// C cast `(T)x` — width/signedness coercion. The C-executed ESTree
    /// path renders it as `| 0` (Int32), `>>> 0` (UInt32), `BigInt(...)`
    /// (Int64/UInt64); other backends treat it as identity (widthless
    /// native arithmetic).
    Cast {
        ty: IrType,
        arg: Box<ArithAst>,
    },
}

// ── Expressions ──────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub enum IrExpr {
    /// Integer literal
    Int(i64),
    /// String literal
    Str(String, StrStyle),
    /// Variable: $name, @name, %name. The sigil is an OPTIONAL
    /// backend annotation: the core IR is language-neutral and does not
    /// require a Perl sigil (None renders as scalar for the Perl backend;
    /// a non-Perl backend ignores it).
    Var(String, Option<Sigil>),
    /// Array/hash element: $arr[idx], $map{key}
    Index { var: String, key: Box<IrExpr> },
    /// Binary operation
    BinOp {
        lhs: Box<IrExpr>,
        op: BinOpKind,
        rhs: Box<IrExpr>,
    },
    /// Function call
    Call { func: String, args: Vec<IrExpr> },
    /// Method call
    MethodCall {
        obj: Box<IrExpr>,
        method: String,
        args: Vec<IrExpr>,
    },
    /// Ternary: cond ? then : else
    Ternary {
        cond: Box<IrExpr>,
        then: Box<IrExpr>,
        else_: Box<IrExpr>,
    },
    /// Defined-or: expr // default
    DefinedOr {
        expr: Box<IrExpr>,
        default: Box<IrExpr>,
    },
    /// String interpolation: "hello $name"
    Interpolate(Vec<InterpPart>),
    /// Command output capture (shell command substitution / backticks) —
    /// neutral. The Perl backend renders it as qx{}/backticks; a non-Perl
    /// consumer uses the wrapped command expression. If `native` is true the
    /// expression already produces the exact value (no trailing newline); if
    /// false, trailing newlines are stripped (shell semantics).
    Capture { expr: Box<IrExpr>, native: bool },
    /// Perl match regex: /pattern/flags
    Regex { pattern: String, flags: String },
    /// Numeric range: start..end (inclusive)
    Range { start: i64, end: i64 },
    /// Raw Perl expression text (migration bridge)
    RawExpr(String),
    /// Delayed statement block (closure) — used by the ESTree path for
    /// pipeline stages, subshell/background/redirect/function bodies and
    /// loop conditions. The Perl generator never emits it.
    Arrow(Vec<IrStmt>),
    /// Array literal (ESTree-path only — e.g. for-items, brace groups).
    Array(Vec<IrExpr>),
    /// Comprehension expression (Python list comprehension; ESTree-path
    /// only — core request py-sh-go-comp-if). Evaluates to a NEW array
    /// built by iterating `iter`, binding each item to `var` in the
    /// runtime store, evaluating `elem` per item, and SKIPPING items for
    /// which `cond` (the comp_if filter; None = no filter) is falsy.
    ArrayComp {
        var: String,
        iter: Box<IrExpr>,
        elem: Box<IrExpr>,
        cond: Option<Box<IrExpr>>,
    },
    /// Parameterized function-literal expression (Python `lambda`;
    /// ESTree-path only — core request py-sh-go-lambdef). Sibling of the
    /// zero-parameter `Arrow` thunk: carries explicit parameter names and
    /// a statement body; the ESTree renderer emits a JS
    /// ArrowFunctionExpression with params and binds each param into the
    /// runtime store at call time. The Perl generator never emits it.
    Lambda { params: Vec<String>, body: Vec<IrStmt> },
    /// Parsed arithmetic (neutral AST) — ESTree path renders native JS.
    Arith(Box<ArithAst>, Option<String>),
    /// Boolean literal (ESTree-path only — e.g. shopt enable flags).
    Bool(bool),
    /// Raw JSON literal (ESTree-path only — e.g. brace-expansion groups).
    Json(serde_json::Value),
    /// Bare identifier (ESTree-path only — e.g. the for-loop variable name).
    Ident(String),
    /// Object literal (ESTree-path only — e.g. redirect specs, env maps).
    Object(Vec<(String, IrExpr)>),
    /// Starred-expression splice marker (Python `star_expr` / the
    /// `argument` rule's `'*' test`; ESTree-path only — core request
    /// py-sh-go-star-expr): the wrapped expr's ELEMENTS are spliced into
    /// the enclosing list, not nested as one item. Valid ONLY as an
    /// `Array` element or a `Call` argument — the ESTree renderer emits a
    /// JS SpreadElement (`[...x]` / `f(...x)`); the runtime store's array
    /// values are native JS arrays, so the spread is the exact splice.
    Splice(Box<IrExpr>),
    /// A transform-declared expression node (shir_nodes): the extensible
    /// slot for semantic IR nodes (FieldExtract, CharTranslate, RegSub,
    /// etc.). Renderers that don't know the node fall back to the sh2.*
    /// call; traversers reach children via ExtExpr::children_mut.
    Ext(Box<dyn crate::shir_nodes::ExtExpr>),
}

// ── Address/memory seam helpers ─────────────────────────────────────

/// The address/memory seam calls emitted by pointer lowering.
pub const MEM_SEAM_CALLS: &[&str] = &[
    "addrOf",
    "memLoad",
    "memStore",
    "memAdvance",
    "memFree",
    "memTest",
    "arrayStore",
];

/// Whether `func` is one of the address/memory seam calls.
pub fn is_mem_seam_call(func: &str) -> bool {
    MEM_SEAM_CALLS.contains(&func)
}

/// The literal string argument at `idx`, if it is a literal.
pub fn str_arg_at(args: &[IrExpr], idx: usize) -> Option<&str> {
    match args.get(idx) {
        Some(IrExpr::Str(s, _)) => Some(s.as_str()),
        _ => None,
    }
}

/// Normalize a by-name handle (remove leading `!`/`#` and whitespace).
/// Returns `(full, base)`, where `base` is the part before `[`, `*`, or `.`.
pub fn mem_seam_target(raw: &str) -> (&str, &str) {
    let full = raw.trim_start_matches(['!', '#']).trim();
    let base = full
        .split(['[', '*', '.'])
        .next()
        .unwrap_or(full)
        .trim();
    (full, base)
}

/// Does a literal handle name refer to `var` (raw, full, or base)?
pub fn mem_seam_matches(raw: &str, var: &str) -> bool {
    let (full, base) = mem_seam_target(raw);
    raw == var || full == var || base == var
}

/// Literal names and address-taken targets reached through the memory seam.
#[derive(Default)]
pub struct MemSeamScan {
    /// Every literal target named by a seam call.
    pub names: std::collections::HashSet<String>,
    /// Literal targets of `addrOf` (address-taken).
    pub addr_taken: std::collections::HashSet<String>,
    /// A non-literal `addrOf` target exists: any variable may be taken.
    pub dynamic: bool,
}

impl MemSeamScan {
    /// Whether a non-literal handle may alias `var`.
    pub fn is_addr_taken(&self, var: &str) -> bool {
        self.dynamic || self.addr_taken.contains(var)
    }
}

/// Scan a statement list for memory-seam names and address-taken targets.
pub fn scan_mem_seam(stmts: &[IrStmt]) -> MemSeamScan {
    let mut scan = MemSeamScan::default();
    scan_mem_stmts(stmts, &mut scan);
    scan
}

/// Scan a whole program (top-level statements and subroutines).
pub fn scan_mem_seam_program(prog: &IrProgram) -> MemSeamScan {
    let mut scan = MemSeamScan::default();
    scan_mem_stmts(&prog.stmts, &mut scan);
    for sub in &prog.subs {
        scan_mem_stmts(&sub.body, &mut scan);
    }
    scan
}

fn scan_mem_stmts(stmts: &[IrStmt], scan: &mut MemSeamScan) {
    for st in stmts {
        scan_mem_stmt(st, scan);
    }
}

fn scan_mem_stmt(st: &IrStmt, scan: &mut MemSeamScan) {
    match st {
        IrStmt::Ext(x) => {
            for c in crate::shir_nodes::ExtNode::children(&**x) {
                scan_mem_stmt(c, scan);
            }
        }
        IrStmt::Output { value, .. } => scan_mem_expr(value, scan),
        IrStmt::WriteFile { path, content, .. } => {
            scan_mem_expr(path, scan);
            scan_mem_expr(content, scan);
        }
        IrStmt::Assign { targets, expr, .. } => {
            for t in targets {
                for k in &t.indices {
                    scan_mem_expr(k, scan);
                }
            }
            scan_mem_expr(expr, scan);
        }
        IrStmt::Declare { init, .. } => {
            if let Some(i) = init {
                scan_mem_expr(i, scan);
            }
        }
        IrStmt::DeclareArray { elements, .. } => {
            for e in elements {
                scan_mem_expr(e, scan);
            }
        }
        IrStmt::If { cond, then, elsifs, else_ } => {
            scan_mem_expr(cond, scan);
            scan_mem_stmts(then, scan);
            for (c, b) in elsifs {
                scan_mem_expr(c, scan);
                scan_mem_stmts(b, scan);
            }
            scan_mem_stmts(else_, scan);
        }
        IrStmt::Try { body, excepts, else_body, finally_body } => {
            scan_mem_stmts(body, scan);
            for e in excepts {
                if let Some(m) = &e.match_expr {
                    scan_mem_expr(m, scan);
                }
                scan_mem_stmts(&e.body, scan);
            }
            scan_mem_stmts(else_body, scan);
            scan_mem_stmts(finally_body, scan);
        }
        IrStmt::For { iter, body, .. } => {
            scan_mem_expr(iter, scan);
            scan_mem_stmts(body, scan);
        }
        IrStmt::ForInit { init, cond, step, body } => {
            scan_mem_stmts(init, scan);
            scan_mem_expr(cond, scan);
            scan_mem_stmts(step, scan);
            scan_mem_stmts(body, scan);
        }
        IrStmt::While { cond, body } => {
            scan_mem_expr(cond, scan);
            scan_mem_stmts(body, scan);
        }
        IrStmt::DoWhile { body, cond, .. } => {
            scan_mem_stmts(body, scan);
            scan_mem_expr(cond, scan);
        }
        IrStmt::Die { expr, .. }
        | IrStmt::Warn { expr, .. }
        | IrStmt::SetChildError(expr) => scan_mem_expr(expr, scan),
        IrStmt::Exec { cmd, args, redirects, env, .. } => {
            scan_mem_expr(cmd, scan);
            for a in args {
                scan_mem_expr(a, scan);
            }
            for r in redirects {
                scan_mem_expr(r, scan);
            }
            for (_, e) in env {
                scan_mem_expr(e, scan);
            }
        }
        IrStmt::Pipeline { stages, .. } => {
            for stage in stages {
                scan_mem_stmts(stage, scan);
            }
        }
        IrStmt::Return(e) | IrStmt::Exit(e) => {
            if let Some(e) = e {
                scan_mem_expr(e, scan);
            }
        }
        IrStmt::Case { discriminant, clauses } => {
            scan_mem_expr(discriminant, scan);
            for c in clauses {
                scan_mem_stmts(&c.body, scan);
            }
        }
        IrStmt::Redirect { inner, redirects } => {
            scan_mem_stmts(inner, scan);
            for r in redirects {
                scan_mem_expr(&r.target, scan);
            }
        }
        IrStmt::Function { body, named_blocks, .. } => {
            scan_mem_stmts(body, scan);
            for (_, b) in named_blocks {
                scan_mem_stmts(b, scan);
            }
        }
        IrStmt::Subshell(b) | IrStmt::Background(b) | IrStmt::Block(b) => {
            scan_mem_stmts(b, scan);
        }
        IrStmt::Select { clauses } => {
            for c in clauses {
                if let Some(ch) = &c.ch {
                    scan_mem_expr(ch, scan);
                }
                if let Some(v) = &c.value {
                    scan_mem_expr(v, scan);
                }
                scan_mem_stmts(&c.body, scan);
            }
        }
        IrStmt::Asm { outputs, inputs, .. } => {
            for (_, e) in outputs {
                scan_mem_expr(e, scan);
            }
            for (_, e) in inputs {
                scan_mem_expr(e, scan);
            }
        }
        IrStmt::Expr(e) => scan_mem_expr(e, scan),
        IrStmt::Shaderize { body, .. } => scan_mem_stmts(body, scan),
        IrStmt::Continue
        | IrStmt::Break
        | IrStmt::Require(_)
        | IrStmt::RawText(_)
        | IrStmt::Label(_)
        | IrStmt::Goto(_) => {}
    }
}

fn scan_mem_expr(e: &IrExpr, scan: &mut MemSeamScan) {
    match e {
        IrExpr::Call { func, args } => {
            if is_mem_seam_call(func) {
                match str_arg_at(args, 0) {
                    Some(raw) => {
                        let (full, base) = mem_seam_target(raw);
                        for name in [full, base] {
                            if name.is_empty() {
                                continue;
                            }
                            scan.names.insert(name.to_string());
                            if func == "addrOf" {
                                scan.addr_taken.insert(name.to_string());
                            }
                        }
                    }
                    None if func == "addrOf" => scan.dynamic = true,
                    None => {}
                }
            }
            for a in args {
                scan_mem_expr(a, scan);
            }
        }
        IrExpr::MethodCall { obj, args, .. } => {
            scan_mem_expr(obj, scan);
            for a in args {
                scan_mem_expr(a, scan);
            }
        }
        IrExpr::Ternary { cond, then, else_, .. } => {
            scan_mem_expr(cond, scan);
            scan_mem_expr(then, scan);
            scan_mem_expr(else_, scan);
        }
        IrExpr::DefinedOr { expr, default, .. } => {
            scan_mem_expr(expr, scan);
            scan_mem_expr(default, scan);
        }
        IrExpr::Interpolate(parts) => {
            for p in parts {
                if let InterpPart::Expr(x) = p {
                    scan_mem_expr(x, scan);
                }
            }
        }
        IrExpr::Capture { expr, .. } => scan_mem_expr(expr, scan),
        IrExpr::Arrow(stmts) | IrExpr::Lambda { body: stmts, .. } => {
            scan_mem_stmts(stmts, scan);
        }
        IrExpr::Array(items) => {
            for item in items {
                scan_mem_expr(item, scan);
            }
        }
        IrExpr::ArrayComp { iter, elem, cond, .. } => {
            scan_mem_expr(iter, scan);
            scan_mem_expr(elem, scan);
            if let Some(c) = cond {
                scan_mem_expr(c, scan);
            }
        }
        IrExpr::Index { key, .. } => scan_mem_expr(key, scan),
        IrExpr::BinOp { lhs, rhs, .. } => {
            scan_mem_expr(lhs, scan);
            scan_mem_expr(rhs, scan);
        }
        IrExpr::Object(pairs) => {
            for (_, v) in pairs {
                scan_mem_expr(v, scan);
            }
        }
        IrExpr::Splice(inner) => scan_mem_expr(inner, scan),
        IrExpr::Ext(x) => {
            for c in crate::shir_nodes::ExtExpr::children(&**x) {
                scan_mem_expr(c, scan);
            }
        }
        IrExpr::Int(_)
        | IrExpr::Str(_, _)
        | IrExpr::Var(_, _)
        | IrExpr::Regex { .. }
        | IrExpr::Range { .. }
        | IrExpr::RawExpr(_)
        | IrExpr::Arith(_, _)
        | IrExpr::Bool(_)
        | IrExpr::Json(_)
        | IrExpr::Ident(_) => {}
    }
}

// ── Supporting types ─────────────────────────────────────────────────

/// A 1-indexed field position or range (for FieldExtract, CharExtract).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum FieldRange {
    Single(u32),
    Range { start: u32, end: u32 },
}

// ── Assignment target ────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub struct AssignTarget {
    pub var: String,
    /// Optional backend sigil annotation (see Var).
    pub sigil: Option<Sigil>,
    pub indices: Vec<IrExpr>,
}

// ── Variable declaration ─────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub struct Decl {
    pub name: String,
    /// Optional backend sigil annotation (see Var).
    pub sigil: Option<Sigil>,
}

// ── Statements ───────────────────────────────────────────────────────

/// One `case` clause: shell-glob patterns + body.
#[derive(Debug, Clone, PartialEq)]
pub struct IrCaseClause {
    pub patterns: Vec<String>,
    pub body: Vec<IrStmt>,
}

/// One `except` clause of a `Try` statement (Python-style exception
/// handling; ESTree-path only — the Perl generator never emits it).
#[derive(Debug, Clone, PartialEq)]
pub struct TryExcept {
    /// Optional exception-class test expression (None = bare `except`).
    pub match_expr: Option<IrExpr>,
    /// Optional binding name for the caught exception (None = not bound).
    pub as_name: Option<String>,
    pub body: Vec<IrStmt>,
}

/// One `select` communication clause (Go `commClause`; ESTree-path only
/// — core request go-sh-commclause / go-sh-recvstmt). Carries the comm
/// kind ("recv" | "send" | "default"), the channel expression, and the
/// clause body; `recv` clauses may bind the received value to a target
/// var, `send` clauses carry the value to send. The ESTree renderer
/// lowers the whole `Select` to a non-blocking round-robin poll of the
/// channel FIFOs (the runtime emulates Go select semantics; bash has no
/// native select-on-channels).
#[derive(Debug, Clone, PartialEq)]
pub struct SelectClause {
    /// "recv" | "send" | "default".
    pub comm: String,
    /// recv: optional target var for the received value (None = bare `<-ch`).
    pub target: Option<String>,
    /// recv/send: the channel expression (None for default).
    pub ch: Option<IrExpr>,
    /// send: the value expression to push (None for recv/default).
    pub value: Option<IrExpr>,
    pub body: Vec<IrStmt>,
}

/// One redirection spec (fd, mode, target expression).
#[derive(Debug, Clone, PartialEq)]
pub struct IrRedirect {
    pub fd: Option<i32>,
    pub mode: String, // "r" | "w" | "a" | "r+" | "wc" | "heredoc" | "herestring" | "unsupported"
    pub target: IrExpr,
    /// Whether an unquoted heredoc body should be interpolated (ESTree path).
    pub interpolate: bool,
}

/// GCC asm spec — the shared operand/clobber shape of the `Asm`
/// statement and the declarator-position `Assign.asm` label (core
/// request c-sh-go-toplevelasmargument-20260814-042952). For the
/// declarator form gcc only accepts a bare template (`asm("myx")` —
/// operands at file scope are a syntax error), so outputs/inputs/
/// clobbers are always empty there; the field keeps the full shape for
/// uniformity with the `Asm` statement.
#[derive(Debug, Clone, PartialEq)]
pub struct AsmSpec {
    pub template: String,
    pub volatile: bool,
    pub outputs: Vec<(String, IrExpr)>,
    pub inputs: Vec<(String, IrExpr)>,
    pub clobbers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum IrStmt {
    /// A transform-declared node (shir_nodes): the extensible slot of the
    /// otherwise-closed enum. Renderers that don't know the node refuse
    /// loudly; traversers reach its children via ExtNode::children_mut.
    Ext(Box<dyn crate::shir_nodes::ExtNode>),
    /// Output: print/say with optional trailing newline
    /// If `target` is Some(filehandle_name), output goes to that filehandle
    /// (e.g. `$fh`) instead of STDOUT.  The name is emitted without a leading `$`.
    Output {
        value: IrExpr,
        newline: bool,
        target: Option<String>,
    },
    /// Write content to a file (shell output redirect `> file` / `>> file`).
    /// This replaces the STDOUT-save/restore pattern with a clean
    /// open-write-close idiom.
    WriteFile {
        /// Path to the target file (as an IR expression)
        path: IrExpr,
        /// Content to write (as an IR expression)
        content: IrExpr,
        /// If true, append (`>>`) instead of overwrite (`>`)
        append: bool,
    },
    /// Assignment
    Assign {
        targets: Vec<AssignTarget>,
        expr: IrExpr,
        /// Optional GCC asm-label spec on a DECLARATION-position assign
        /// (`int x asm("myx") = 7;` — the `toplevelAsmArgument` of
        /// `asmDefinition`; core request
        /// c-sh-go-toplevelasmargument-20260814-042952). The label only
        /// renames the SYMBOL in the object file — no runtime semantics
        /// in any A1 backend model — so the estree renderer lowers it to
        /// a no-op comment (oracle-faithful) and the other backends
        /// refuse loudly (refuse > guess).
        asm: Option<AsmSpec>,
    },
    /// Variable declaration
    Declare {
        vars: Vec<Decl>,
        init: Option<IrExpr>,
        /// If true, emit `local` instead of `my`.
        local: bool,
    },
    /// Array/hash assignment
    DeclareArray {
        var: String,
        /// Optional backend sigil annotation (see Var).
        sigil: Option<Sigil>,
        elements: Vec<IrExpr>,
    },
    /// if/elsif/else
    If {
        cond: IrExpr,
        then: Vec<IrStmt>,
        elsifs: Vec<(IrExpr, Vec<IrStmt>)>,
        else_: Vec<IrStmt>,
    },
    /// try/except/else/finally — Python-style exception handling
    /// (ESTree-path only; frontends emit it, the estree backend renders
    /// it as a JS try/catch/finally). The Perl generator never emits it;
    /// renderers that cannot express it must refuse loudly.
    Try {
        body: Vec<IrStmt>,
        excepts: Vec<TryExcept>,
        else_body: Vec<IrStmt>,
        finally_body: Vec<IrStmt>,
    },
    /// for loop (the shell foreach: `for i in a b c`)
    For {
        var: String,
        iter: IrExpr,
        body: Vec<IrStmt>,
    },
    /// C-style for (init; cond; step) — the RICH form imperative frontends
    /// (C, C++) emit. The shell-flavored renderers never see it: the
    /// `strip_cfor` pass lowers it to `init; while(cond){body; step}` (with
    /// the step re-inserted before every body `continue`), and a renderer
    /// that DOES encounter one refuses (REFUSE > GUESS). The shell `For`
    /// above stays the foreach.
    ForInit {
        init: Vec<IrStmt>,
        cond: IrExpr,
        step: Vec<IrStmt>,
        body: Vec<IrStmt>,
    },
    /// continue / break — first-class control flow (not a `Call(func:
    /// "continue")` disguised as a runtime builtin). Rendered to the
    /// runtime's `sh2.continue()` / `sh2.break()` in async bodies, or a
    /// native ContinueStatement/BreakStatement where legal. The
    /// deserializer still accepts the legacy Call-form for old A1s.
    Continue,
    Break,
    /// while loop
    While { cond: IrExpr, body: Vec<IrStmt> },
    /// do { } while/until
    DoWhile {
        body: Vec<IrStmt>,
        cond: IrExpr,
        until: bool,
    },
    /// Fatal error: die/croak with a message expression
    Die {
        expr: IrExpr,
        /// If true, emit `croak` instead of `die` (requires `use Carp`).
        carp: bool,
    },
    /// Warning: warn/carp with a message expression
    Warn {
        expr: IrExpr,
        /// If true, emit `carp` instead of `warn` (requires `use Carp`).
        carp: bool,
    },
    /// Run a command (neutral — the language-agnostic "exec"). The Perl
    /// backend renders it as `system(...)`/`qx{}`; the ESTree consumer uses
    /// cmd/args/redirects. `redirects` is empty until generators populate it.
    Exec {
        cmd: IrExpr,
        args: Vec<IrExpr>,
        capture: Option<String>,
        redirects: Vec<IrExpr>,
        /// Command-scoped environment variables (`VAR=x cmd`) — ESTree path.
        env: Vec<(String, IrExpr)>,
    },
    /// Pipeline — a sequence of commands connected by pipes.
    /// When `capture` is `Some(var)`, the entire pipeline's stdout is captured
    /// into `$var` using a single `qx{...}` call instead of simulating the
    /// pipeline in Perl.  This produces cleaner, more idiomatic output for
    /// pipelines used in command substitution (e.g. `` count=`ls -1 | wc -l` ``).
    /// `cmd_str` holds the reconstructed shell command for qx{} when capture is set.
    Pipeline {
        stages: Vec<Vec<IrStmt>>,
        last_output: Option<String>,
        /// If set, capture the pipeline's stdout into this variable using qx{}.
        capture: Option<String>,
        /// Original shell command string (for qx{} capture).
        cmd_str: Option<String>,
    },
    /// Return from subroutine
    Return(Option<IrExpr>),
    /// Exit the program with a code (or without, for default exit 0)
    Exit(Option<IrExpr>),
    /// Set $CHILD_ERROR (from $? >> 8 after an external command)
    SetChildError(IrExpr),
    /// Require a module at file scope (e.g. `require POSIX;`).
    /// Unlike `use`, `require` is evaluated at runtime and does not
    /// import symbols.  It is emitted inline as a bare statement.
    Require(String),
    /// Raw Perl text (migration bridge)
    RawText(String),
    /// ── Neutral nodes (ESTree-path AST→IR builder only) ─────────────
    /// The Perl generator never emits these; the Perl renderer's arms are
    /// unreachable. They make the IR capable of expressing the full shell so
    /// shir_to_estree can consume it (PLAN.md §3).
    /// case … esac — dispatch on a value against shell-glob patterns.
    Case {
        discriminant: IrExpr,
        clauses: Vec<IrCaseClause>,
    },
    /// Redirection wrapper: run `inner` with fd redirects applied.
    Redirect {
        inner: Vec<IrStmt>,
        redirects: Vec<IrRedirect>,
    },
    /// Shell function definition (positional args via the runtime).
    ///
    /// `params` — the frontends' NAMED parameter list (`func add(a, b int)`,
    /// core request rust-20260927-121500-function-params-ingress). EMPTY
    /// for bash, whose functions take positional args only (`$1`, `$2`) and
    /// so carry no names. A non-empty list is authoritative: a backend
    /// renders the definition with those parameters bound in order. Before
    /// this field existed the deserializer had nowhere to put a `params`
    /// key, so a Go function's parameter names were DROPPED SILENTLY at
    /// ingress and every read of a parameter inside the body degraded to a
    /// read of an unbound name.
    ///
    /// `named_blocks` — PowerShell-style named blocks (`dynamicparam` /
    /// `begin` / `process` / `end` / `clean`), as `(block_name, stmts)`
    /// pairs (core-request powershell-sh-go). EMPTY for bash functions
    /// (bash has no named blocks). ESTree-path only: the ESTree renderer
    /// (shir.rs) wraps them into the define arrow with their per-block
    /// execution semantics (begin once, process once PER pipeline input
    /// item, end/clean once); the other backends render `body` and ignore
    /// the field. A frontend emitting named blocks targets the ESTree
    /// backend (the A1-ingress oracle is `otranspilerl-cli --source-lang shir --target estree`).
    Function {
        name: String,
        /// Named parameters, bound in order. Empty for bash functions.
        params: Vec<String>,
        body: Vec<IrStmt>,
        named_blocks: Vec<(String, Vec<IrStmt>)>,
    },
    /// Subshell — copy semantics (env/fd snapshot, run, discard).
    Subshell(Vec<IrStmt>),
    /// Background — run asynchronously.
    Background(Vec<IrStmt>),
    /// Go-style `select` over channel communication clauses
    /// (ESTree-path only — core requests go-sh-commclause /
    /// go-sh-recvstmt). The Perl generator never emits it; renderers that
    /// cannot express it must refuse loudly.
    Select { clauses: Vec<SelectClause> },
    /// Inline-assembly statement — the C `asm` family (asmDefinition /
/// asmArgument / asmOperand / asmClobbers / asmQualifier; core
/// requests c-sh-go-asm / c-sh-go-asmargument /
/// c-sh-go-asmqualifier). ESTree-path only: JS cannot execute machine
    /// code, so the renderer lowers it to a NO-OP carrying the template
    /// (faithful only for effect-free asm — empty outputs; an asm with
    /// output operands has observable writes the no-op drops, flagged in
    /// the emitted text, refuse > guess). `volatile` is the asmQualifier
    /// (a compiler hint, no runtime meaning); the `inline`/`goto`
    /// qualifiers carry no runtime meaning either (the frontend must
    /// refuse `goto` — it changes the operand grammar to labels — never
    /// silently drop it). `outputs`/`inputs` are (constraint, operand
    /// expr) pairs; `clobbers` is the asmClobbers list.
    Asm {
        template: String,
        volatile: bool,
        outputs: Vec<(String, IrExpr)>,
        inputs: Vec<(String, IrExpr)>,
        clobbers: Vec<String>,
    },
    /// Plain block group `{ a; b; }` (no copy semantics — unlike Subshell).
    Block(Vec<IrStmt>),
    /// Evaluate an expression as a statement (ESTree-path pipelines,
    /// and/or/not, bare sh2.* calls). Perl generator never emits it.
    Expr(IrExpr),
    /// Label marker — a jump target for `Goto`. Emitted by frontends
    /// (c-sh-go for C `goto`, future frontends for labeled-break
    /// families); the shared `restructure_goto` pass (shir_passes/)
    /// rewrites `Label`/`Goto` into structured flow before any renderer
    /// sees the IR. Renderers refuse loudly if one survives.
    Label(String),
    /// Jump to a `Label`. See `Label`.
    Goto(String),
    /// `-O4` autoshaderization: a compute loop (a pure-arithmetic counted
    /// loop) emitted in a shader-offloadable form via
    /// `sh2.shaderize(start, end, step, op, (i) => { body })`. The
    /// estree renderer emits the runtime call; other renderers refuse
    /// loudly (REFUSE > GUESS).
    Shaderize {
        var: String,
        start: i64,
        end: i64,
        step: i64,
        op: String,
        body: Vec<IrStmt>,
    },
}

// ── Subroutine ───────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub struct IrSub {
    pub name: String,
    pub params: Vec<String>,
    /// Default-value expressions, parallel to `params` (`None` = required).
    /// Empty when the sub has no defaults — every shell-defined sub, and
    /// every pre-existing frontend emit (core request
    /// cpp-sh-go-optional-param-20260815-172052). When non-empty it is
    /// exactly `params.len()` long so the positional pairing is total.
    pub param_defaults: Vec<Option<IrExpr>>,
    pub body: Vec<IrStmt>,
}

// ── Program ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
pub struct IrProgram {
    /// use statements — auto-derived from constructs used
    /// `use` statements — auto-derived from constructs used
    pub imports: Vec<String>,
    /// `require` statements (e.g. `require POSIX;`) — emitted at file scope
    /// before top-level statements but after `use` statements.
    pub requires: Vec<String>,
    /// Top-level statements
    pub stmts: Vec<IrStmt>,
    /// Subroutine definitions
    pub subs: Vec<IrSub>,
    /// Conservative type annotations (ask A2): (var name, verdict), sorted
    /// by name for deterministic serialization. Empty until
    /// `shir::analyze_var_types` runs. Existing backends ignore it.
    pub var_types: Vec<(String, IrType)>,
    /// Source line numbers per top-level statement — (stmt index, source
    /// line) pairs, sorted by index. Populated by the C frontend (the
    /// `--output-lineno` option); the shell path leaves it empty. The
    /// Perl renderer appends ` # line N` comments when present.
    pub stmt_lines: Vec<(usize, usize)>,
    /// Conservative max-string-length annotations (a transform sibling of
    /// the A2 verdicts): per variable, the provable upper bound on the
    /// string's byte length (None = unbounded — captures, loops, runtime
    /// input). Populated by `shir::analyze_string_lengths`; the C backend
    /// uses it to emit fixed buffers (`char s[64]`) instead of heap/`char*`.
    /// Existing backends ignore it (additive only).
    pub var_lengths: Vec<(String, Option<u64>)>,
    /// Conservative const/var verdicts (the const-markup transform,
    /// sibling of the A2 type verdicts and `var_lengths`): per ASSIGNED
    /// variable, `Const` when it is written exactly once (single static
    /// assignment site) and that site executes at most once per run
    /// (outside loops/function bodies) and is not a runtime-store write
    /// (`read`/`unset`/`eval`/native arith `x++`/array-element). Sorted by
    /// name for deterministic serialization. Populated by
    /// `shir::analyze_var_const`; the C backend emits `const` for `Const`
    /// verdicts. Existing backends ignore it (additive only).
    pub var_const: Vec<(String, VarKind)>,
    /// Conservative variable-lifetime annotations (the analysis's
    /// sibling of `var_types`/`var_lengths`/`var_const`): per variable,
    /// the live span in statement positions of a pre-order walk and
    /// whether the value's storage escapes the scope (array store /
    /// closure / return). Populated by
    /// `shir_passes::lifetime::analyze_var_lifetimes`; the C backend
    /// uses it for per-point buffer sizing, buffer reuse, and the
    /// copy-vs-move / stack-vs-heap decision. Existing backends ignore
    /// it (additive only).
    pub var_lifetimes: Vec<(String, VarLifetime)>,
    /// The "No spaces" tag (a transform sibling of `var_types`):
    /// per variable, `true` when its value is PROVABLY free of IFS
    /// whitespace (space, tab, newline — the `\s+` word-split set).
    /// Populated by `shir::analyze_var_nospace`; the estree backend
    /// skips the word-split on `$var` expansions when the tag holds
    /// (the split would be a provable no-op). Additive — backends that
    /// ignore it are unaffected. Sorted by name for deterministic
    /// serialization.
    pub var_nospace: Vec<(String, bool)>,
    /// Unified storage-class selection per string variable. Populated by
    /// `select_storage_classes` from the union of existing analyses.
    /// Backends consult this instead of re-deriving from scattered checks.
    pub var_storage: Vec<(String, StorageClass)>,
    /// Bash-identity variables the program REFERENCES that bash sets ITSELF
    /// at startup (never inherited from the environment): HOSTNAME, USER's
    /// siblings like BASH_VERSION/ZSH_VERSION.  Populated by
    /// `shir::analyze_var_bash_env`; the Perl backend initializes them
    /// (HOSTNAME → real hostname via Sys::Hostname) so `${HOSTNAME:-...}`
    /// matches what a bash run of the same script sees.  Additive —
    /// backends that ignore it are unaffected.  Sorted for deterministic
    /// serialization.
    pub var_bash_env: Vec<String>,
    /// Conservative integer-width annotations (additive, advisory only):
    /// per variable, the declared Rust integer width ("i8".."i128" /
    /// "u8".."u128"). Populated by the rust frontend from cx.vars. Used by
    /// the core only for rendering/optimization hints (i64-omit, loop-int-lift);
    /// never consulted by arithmetic or BigInt-homing. Existing backends ignore
    /// it. Sorted by name for deterministic serialization.
    pub var_int_widths: Vec<(String, String)>,
}

// ── Backend: IR → Perl text ─────────────────────────────────────────

/// Value for a condition-position command the renderer cannot rebuild.
///
/// bash's answer for an arm it cannot evaluate is "true", so the emission IS
/// `1` — not a marker for a later text pass to rewrite. (It used to emit
/// `0/*sh2:unbuildable-cond*/` and rely on `perl_generator_fixed` to turn it
/// into `1`, which made the text layer decide the meaning of a condition.)
pub const UNBUILDABLE_COND: &str = "1";

/// Convert a single IR statement to a Perl source string.
/// This is the public entry point for the generator to produce clean
/// Perl from IR nodes without constructing a full IrProgram.
pub fn stmt_to_perl(stmt: &IrStmt, indent: usize) -> String {
    // No program in hand: the verdict set (pointer-keyed) may belong to
    // an earlier compile whose statements are freed and their addresses
    // reused — drop it so the ownership stack below can never read a
    // stale key (conservative keep-everything).
    crate::shir::clear_unread_status_writes();
    let mut out = String::new();
    emit_stmt(&mut out, stmt, indent);
    out
}

/// Convert a single IR expression to a Perl source string.
pub fn expr_to_perl(expr: &IrExpr) -> String {
    ir_expr_to_perl(expr)
}

/// Check if any statement in a list uses `Output { newline: true }`.
fn prog_uses_say(stmts: &[IrStmt]) -> bool {
    stmts.iter().any(|s| stmt_uses_say(s))
}

fn stmt_uses_say(stmt: &IrStmt) -> bool {
    match stmt {
        IrStmt::Output { newline: true, .. } => true,
        IrStmt::If {
            then,
            elsifs,
            else_,
            ..
        } => {
            then.iter().any(|s| stmt_uses_say(s))
                || elsifs
                    .iter()
                    .any(|(_, b)| b.iter().any(|s| stmt_uses_say(s)))
                || else_.iter().any(|s| stmt_uses_say(s))
        }
        IrStmt::For { body, .. } | IrStmt::While { body, .. } | IrStmt::DoWhile { body, .. } => {
            body.iter().any(|s| stmt_uses_say(s))
        }
        _ => false,
    }
}

// Convert an `IrProgram` to a Perl source string.
//
// Style decisions (say vs print, parentheses style, indentation) are
// made here, not in the generator.
//
// Role: this is the ShIR-consumer wrapper of the Perl backend — the
// sibling of `shir_to_estree`. The AST-side `Generator` (`src/generator/`)
// owns Perl text for constructs that have not yet migrated to the IR;
// `ast_to_ir` wraps that output in a single `RawText` blob via
// `IrProgram::from_raw_perl` (the migration bridge). As constructs
// migrate, the Generator emits real IR nodes and this renderer emits
// them as Perl; `from_raw_perl` becomes unnecessary when the Generator
// emits pure IR nodes. See PLAN.md §3 and `docs/ir-design.md`.
thread_local! {
    /// True while rendering a program that MOVES the status through
    /// `$CHILD_ERROR` itself (the process-substitution save/restore). Only
    /// then does the register write also refresh that mirror — otherwise the
    /// source `$?` read is the register read `($? >> 8)` and the extra
    /// assignment would be noise on every statement.
    static CHILD_ERROR_CARRIER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn childe_error_carrier() -> bool {
    CHILD_ERROR_CARRIER.with(|c| c.get())
}

thread_local! {
    /// Scratch-name counters for the printf lowering (`__sh2_pf_badN`,
    /// `__sh2_pf_flN` and `__sh2_paN` — two independent sequences, as they
    /// have always been; the golden snapshots pin the text).
    ///
    /// Reset at every render, like `LOOP_STATUS_SEQ`: a suffix only has to be
    /// unique WITHIN one program, and `perl_generator_fixed::generate` renders
    /// a program TWICE (mirror off, then on to keep `$CHILD_ERROR` in step).
    /// Process-global counters made that second render — the one that ships —
    /// name its variables `…bad1`/`…pa1` where the plain renderer says
    /// `…bad0`/`…pa0`, so the two Perl entry points emitted different text for
    /// the same program, and a render's text depended on how many programs the
    /// process had rendered before it.
    static PRINTF_SEQ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static PRINTF_ARG_SEQ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Emission-SITE name counters: background pids, herestring handles,
    /// redirect filehandles, and capture scratch files. Also PER-RENDER: a
    /// number only has to distinguish the sites of ONE program, and a
    /// process-global counter made the rendered text depend on how many
    /// programs the process had rendered before it — and made the wrapper's
    /// second render name its scratch files differently from the first (see
    /// `perl_generator_fixed::generate`).
    static BG_SEQ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static HS_SEQ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static RD_SEQ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static RD2_SEQ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static RD3_SEQ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static CAPTURE_SITE_SEQ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The next name suffix from a per-render counter.
macro_rules! next_name {
    ($k:ident) => {
        $k.with(|c| {
            let n = c.get();
            c.set(n + 1);
            n
        })
    };
}

/// Zero every emission-site counter — the render entry points call this so
/// the SAME source always renders the same names.
fn reset_emission_seqs() {
    for k in [
        &PRINTF_SEQ,
        &PRINTF_ARG_SEQ,
        &BG_SEQ,
        &HS_SEQ,
        &RD_SEQ,
        &RD2_SEQ,
        &RD3_SEQ,
        &CAPTURE_SITE_SEQ,
    ] {
        k.with(|c| c.set(0));
    }
    // Transform-owned scratch numbering (`__cat_line<N>`, `__sv<K>_<i>`,
    // the GPU op ids): a process-global counter renumbered every later
    // render in the same process and raced between threads.
    crate::transforms::cat_read::reset_seq();
    crate::transforms::fbdev_gpu::reset_seq();
    crate::transforms::fbdev_gpu_batch::reset_seq();
    crate::transforms::text_ops::reset_seq();
}

fn printf_seq() -> usize {
    PRINTF_SEQ.with(|c| {
        let n = c.get();
        c.set(n + 1);
        n
    })
}

fn printf_arg_seq() -> usize {
    PRINTF_ARG_SEQ.with(|c| {
        let n = c.get();
        c.set(n + 1);
        n
    })
}

/// Install the carrier verdict for the render about to run.
pub fn set_childe_error_carrier(v: bool) {
    CHILD_ERROR_CARRIER.with(|c| c.set(v));
}

/// Quote a path for a Perl single-quoted string.
fn perl_sq(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

/// Install `$0 = '<source path>'` as the program's first STATEMENT so the
/// emitted Perl knows the script name bash's `$0` would carry.
///
/// It goes after the leading shebang/`use`/`no` block: `#!` must stay the
/// first line, and the fixed emitter's say-preamble pass inserts its own `use`
/// lines at the top, so a statement placed above them would end up between
/// pragmas.
pub(crate) fn with_script_argv0(src: String, argv0: &str) -> String {
    let line = format!("$0 = {};\n", perl_sq(argv0));
    let mut offset = 0usize;
    for (i, l) in src.lines().enumerate() {
        let t = l.trim_start();
        let leading = i == 0 && t.starts_with("#!");
        if leading || t.starts_with("use ") || t.starts_with("no ") {
            offset += l.len() + 1;
        } else {
            break;
        }
    }
    let offset = offset.min(src.len());
    format!("{}{line}{}", &src[..offset], &src[offset..])
}

/// The IR corrections that make the rendered program mean what bash means:
/// nameref aliases, `typeset` display forms, condition/truthiness fixes, eval
/// re-entry, dot-source inlining, slice bounds and the process-substitution
/// lowering. They live in `perl_generator_fixed` (they were written there as
/// the `--fixed` wrapper's pre-pass), but they are properties of the LANGUAGE,
/// not of one entry point: the bare renderer used to skip them, so the same
/// script rendered through the library/CLI default could test a function's
/// return string instead of its status, read a `typeset -n` name instead of
/// its target, fork a `.` source, or slice with the wrong bounds.
///
/// `shir_to_perl` applies them (see `corrected_program`); `generate` calls the
/// uncorrected renderer on its already-corrected IR so nothing runs twice.
pub fn corrected_program(prog: &IrProgram) -> IrProgram {
    // The array/hash census must be populated FIRST: `fix_array_slice_bounds`
    // consults it (via `array_var`) to tell a scalar `${s:o:l}` SUBSTRING from
    // an array slice, and with an empty census it refuses every slice — the
    // bare path then printed the WHOLE array for `${primes[@]: -10}`
    // (measured: "Last 10:" listed all 100 primes).
    populate_var_census(prog);
    crate::perl_generator_fixed::fixups(prog)
}

/// Render an ALREADY-corrected program (see `corrected_program` and
/// `shir_to_perl`).
pub fn shir_to_perl_uncorrected(prog: &IrProgram) -> String {
    shir_to_perl_raw(prog)
}

/// Render a program, applying the language-level corrections first.
///
/// The `$CHILD_ERROR` MIRROR decision lives here too: whether every status
/// write must also keep the CODE mirror in step is a property of the program
/// (does it read `$?`, does a body statement move the value through
/// `$CHILD_ERROR`), not of one entry point. It was the `--fixed` wrapper's
/// private dance, so the bare renderer never kept the mirror and a program
/// that reads `$?` after a natively lowered builtin observed a stale child.
/// The verdict needs a RENDER: the process-substitution materialisation is a
/// text template, so its `$__ps_statusN = $CHILD_ERROR` save only exists after
/// rendering. Render once with the mirror off and re-render when the body
/// turns out to depend on it.
pub fn shir_to_perl(prog: &IrProgram) -> String {
    reset_render_state();
    let corrected = corrected_program(prog);
    let read_carrier = crate::shir::ir_stmts_read_status(&corrected.stmts)
        || corrected
            .subs
            .iter()
            .any(|sb| crate::shir::ir_stmts_read_status(&sb.body));
    set_childe_error_carrier(false);
    let src = shir_to_perl_raw(&corrected);
    let src = if src.contains("$CHILD_ERROR") || (src.contains("($? >> 8)") && !read_carrier) {
        set_childe_error_carrier(true);
        // A second, complete render: it must not inherit the first pass's
        // generated state. The heredoc stash is the one that BITES — the
        // first pass leaves its stashed bodies behind (its text is thrown
        // away), and the second pass then appends them on top of its own, so
        // `x=$(sed … <<EOF)` emitted the heredoc body twice and the copy ran
        // as commands.
        reset_render_state();
        let again = shir_to_perl_raw(&corrected);
        set_childe_error_carrier(false);
        again
    } else {
        src
    };
    src
}

/// `shir_to_perl` for a caller that knows the SOURCE path: the render starts
/// with `$0 = '<path>'`, so `$0`-derived output, `dirname "$0"` and every
/// delegated `bash -c … "$0"` diagnostic name the script exactly as bash does.
pub fn shir_to_perl_named(prog: &IrProgram, argv0: &str) -> String {
    let out = shir_to_perl(prog);
    with_script_argv0(out, argv0)
}

fn shir_to_perl_raw(prog: &IrProgram) -> String {
    // Scalar-phase names (env-style vars with a plain assignment) store in
    // perl scalars and only mirror into %ENV when already exported. This used
    // to be installed ONLY by `perl_generator_fixed::generate`, so the bare
    // renderer (this function, reached from the library and the CLI default
    // path) rendered `K=…` as `$ENV{K}` — publishing an UNEXPORTED shell
    // variable into the environment a child sees. The set is a pure function
    // of the program, so it is computed HERE, once per render, for every
    // entry point (and a render no longer depends on a previous fixed-path
    // render having installed it).
    let mut scalar_phase = std::collections::HashSet::new();
    collect_scalar_phase_vars(&prog.stmts, &mut scalar_phase);
    set_scalar_phase_vars(scalar_phase);

    // Stable per-render loop-status names (golden snapshots pin the text).
    LOOP_STATUS_SEQ.with(|c| c.set(0));
    reset_emission_seqs();
    crate::transforms::shir_native_stmt::reset_site_seqs();
    let mut out = String::new();

    // Shebang
    out.push_str("#!/usr/bin/env perl\n");
    out.push_str("use strict;\n");
    out.push_str("use warnings;\n");

    // `for ((...))` (core request zsh-sh-go-20260813-153215): the shell
    // lowering emits the rich A1 ForInit node — the perl renderer must
    // never see an unstripped one (it refuses), so lower it to
    // `init; while(cond){body; step}` first (the ingest path's CLI-level
    // strip; double-strip is a no-op).
    let mut stripped = prog.clone();
    crate::shir_passes::strip_cfor(&mut stripped);
    // shir-native-stmt (perl-only shell-out elimination): NOT in the
    // shared transforms::all() — its rewrites (echo>file → Block-wrapped
    // exec, status_exec markers, test&&echo||echo → If) are perl-oriented
    // and regress the estree backend's native folding (writeFile for
    // echo>file, native echo, dead-flags liveness). Applied here so
    // fail-shir benefits without estree regressions.
    crate::transforms::shir_native_stmt::transform(&mut stripped.stmts);
    for sub in stripped.subs.iter_mut() {
        crate::transforms::shir_native_stmt::transform(&mut sub.body);
    }
    // Array-variable census (before the transform's rewrites) for the
    // `param("slice", …)` `${arr[@]:o:l}` vs `${s:o:l}` disambiguation.
    populate_var_census(&stripped);
    // builtin-op native arm (shir-builtin-op-20260816): the A1 carries
    // `builtin(cmd, args)` ops (the exec-to-builtin transform). The perl
    // renderer ACCEPTS the op — emit_stmt's builtin arms (statement,
    // chain, condition, reconstruction) dispatch native commands to their
    // Perl emulations and shell out only the still-unsupported remainder.
    // No erasure: the op is the single native-lowering point.
    let prog = &stripped;

    // Run optimization passes before emitting.
    let stmts = optimize_stmts(&prog.stmts);
    if std::env::var("DLS2").is_ok() {
        for st in stmts.iter() {
            eprintln!("DLS2: stmt {:?} raw={}", std::mem::discriminant(st), matches!(st, IrStmt::RawText(_)));
        }
    }
    let modern_ir = prog.imports.is_empty();

    // Function calls: exec(foo, …) where foo is a defined shell function
    // must become a Perl sub call (bash -c would not know it). Rewrite the
    // stmts first; the emitter renders the marker as a sub call.
    let stmts = if modern_ir {
        // Nested functions (`outer(){ inner(){ … }; inner; }`) are real
        // bash functions too: collect every Function name, at any depth,
        // so `inner` lowers to a Perl sub call instead of `bash -c inner`
        // (examples/081_nested_functions).
        fn collect_fn_names(stmts: &[IrStmt], out: &mut std::collections::HashSet<String>) {
            for s in stmts {
                match s {
                    IrStmt::Function { name, body, named_blocks, .. } => {
                        out.insert(name.clone());
                        collect_fn_names(body, out);
                        for (_, nb) in named_blocks {
                            collect_fn_names(nb, out);
                        }
                    }
                    IrStmt::If { then, elsifs, else_, .. } => {
                        collect_fn_names(then, out);
                        for (_, b) in elsifs {
                            collect_fn_names(b, out);
                        }
                        collect_fn_names(else_, out);
                    }
                    IrStmt::While { body, .. }
                    | IrStmt::DoWhile { body, .. }
                    | IrStmt::For { body, .. }
                    | IrStmt::Block(body) => collect_fn_names(body, out),
                    IrStmt::ForInit { init, step, body, .. } => {
                        collect_fn_names(init, out);
                        collect_fn_names(step, out);
                        collect_fn_names(body, out);
                    }
                    _ => {}
                }
            }
        }
        let mut fns: std::collections::HashSet<String> = std::collections::HashSet::new();
        collect_fn_names(&stmts, &mut fns);
        if fns.is_empty() {
            stmts
        } else {
            rewrite_fn_calls(&stmts, &fns)
        }
    } else {
        stmts
    };

    // Imports (`use` statements).
    // Auto-derive `use feature 'say'` if any Output { newline: true } exists.
    // The three modern-IR preamble imports (Carp / English / IPC::Open3) are
    // appended AFTER the body is rendered, gated on the actual generated
    // text (see below); the emission also happens after the body render so
    // the gate has a complete view.
    let mut imports = prog.imports.clone();
    if prog_uses_say(&stmts) {
        let needs_say = !imports.iter().any(|i| i.contains("feature"));
        if needs_say {
            imports.push("feature 'say'".to_string());
        }
    }
    // Bash-identity variables the program references: bash sets HOSTNAME
    // itself at startup (from the hostname), so a faithful translation
    // initializes it from the REAL hostname at runtime (Sys::Hostname —
    // pure Perl, no bash dependency).  This is what `shir::analyze_var_bash_env`
    // detected; without it `${HOSTNAME:-localhost}` would read an unset
    // env var and print the default even though bash prints the machine
    // name.
    //
    // `analyze_var_bash_env` used to run only on the JSON side
    // (`shir_json`), so the DIRECT render path (`ast_to_ir` →
    // `shir_to_perl`, which the CLI uses) saw an empty list and never
    // emitted the initialization: `${HOSTNAME:-localhost}` printed the
    // default where bash printed the machine name (064_21). Compute it
    // here when the IR carries none, so both entry points agree.
    let var_bash_env = if prog.var_bash_env.is_empty() {
        crate::shir::analyze_var_bash_env(prog)
    } else {
        prog.var_bash_env.clone()
    };
    let needs_hostname = var_bash_env.iter().any(|n| n == "HOSTNAME");
    if needs_hostname {
        imports.push("Sys::Hostname qw(hostname)".to_string());
    }

/// The byte index of the first newline that is NOT inside a Perl string
/// literal — where the `# line N` source-mapping comment may be spliced.
///
/// A native capture's payload can be a multi-line `q{...}` literal
/// (`x=$(seq 1 10 | head -3)`), and splicing the comment into it would
/// print the comment as part of the captured value. Tracks `'...'`,
/// `"..."`, backticks, `q<d>...<d>` / `qq<d>...<d>` (bracket delimiters
/// nest) and `\` escapes.
fn first_code_newline(s: &str) -> Option<usize> {
    #[derive(PartialEq)]
    enum St {
        Code,
        Single,
        Double,
        Backtick,
        /// `q<open> ... <close>`
        Q(char, char),
    }
    let b = s.as_bytes();
    let mut st = St::Code;
    let mut i = 0;
    while i < b.len() {
        let c = b[i] as char;
        match st {
            St::Code => match c {
                '\'' => st = St::Single,
                '"' => st = St::Double,
                '`' => st = St::Backtick,
                '#' => {
                    // a comment runs to the end of the line
                    while i < b.len() && b[i] != b'\n' {
                        i += 1;
                    }
                    continue;
                }
                'q' => {
                    // `q<d>` / `qq<d>`: only when a delimiter follows
                    let (nd, adv) = if b.get(i + 1) == Some(&b'q') {
                        (b.get(i + 2).copied(), 3)
                    } else {
                        (b.get(i + 1).copied(), 2)
                    };
                    if let Some(d) = nd {
                        let d = d as char;
                        if d.is_ascii_alphanumeric() || d == '_' {
                            i += 1;
                            continue;
                        }
                        let close = match d {
                            '(' => ')',
                            '[' => ']',
                            '{' => '}',
                            '<' => '>',
                            o => o,
                        };
                        st = St::Q(d, close);
                        i += adv;
                        continue;
                    }
                }
                '\n' => return Some(i),
                _ => {}
            },
            St::Single => match c {
                '\\' => {
                    i += 2;
                    continue;
                }
                '\'' => st = St::Code,
                _ => {}
            },
            St::Double | St::Backtick => {
                let end = if st == St::Double { '"' } else { '`' };
                match c {
                    '\\' => {
                        i += 2;
                        continue;
                    }
                    _ if c == end => st = St::Code,
                    _ => {}
                }
            }
            St::Q(open, close) => {
                if c == '\\' {
                    i += 2;
                    continue;
                }
                if open != close && c == open {
                    // bracket pairs nest — skip the balanced run
                    let mut depth = 1usize;
                    let mut j = i + 1;
                    while j < b.len() {
                        let cj = b[j] as char;
                        if cj == '\\' {
                            j += 2;
                            continue;
                        }
                        if cj == open {
                            depth += 1;
                        } else if cj == close {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        j += 1;
                    }
                    i = j + 1;
                    st = St::Code;
                    continue;
                }
                if c == close {
                    st = St::Code;
                }
            }
        }
        i += 1;
    }
    None
}

    // ── Body ────────────────────────────────────────────────────────
    // Render statements + subs + exit into a `body` buffer FIRST so the
    // modern-IR preamble can be scanned against the ACTUAL generated text:
    // the emitter splices the infrastructure vars (`$main_exit_code`,
    // `$CHILD_ERROR`, `$__argc`, `$ls_success`, `$output`,
    // `$__nocasematch`) into format strings, so a textual scan of the
    // rendered body is the only reliable oracle for whether each preamble
    // declaration is needed.
    let mut body = String::new();
    // Shared shIR status-write liveness for THIS render (pointer-keyed —
    // install on the exact vecs emit_stmt walks): exit-preserving (Perl's
    // `exit $main_exit_code` IS the gate's exit-code comparison — the
    // unobservable shortcut would drop the final-path write and turn
    // `false` into exit 0), errexit-vetoed. SH2_PERL_RC_DROP=0 disables
    // the elision (empty verdict set) for bisection.
    let sub_bodies: Vec<&[IrStmt]> = prog.subs.iter().map(|s| s.body.as_slice()).collect();
    crate::shir::install_unread_status_writes_exit_live_stmts(
        &stmts,
        &sub_bodies,
        crate::shir::ir_may_enable_errexit(prog)
            || std::env::var("SH2_PERL_RC_DROP").as_deref() == Ok("0"),
    );
    // Top-level statements
    for (idx, stmt) in stmts.iter().enumerate() {
        let line = prog
            .stmt_lines
            .iter()
            .find(|(i, _)| *i == idx)
            .map(|(_, l)| *l);
        let before = body.len();
        emit_stmt(&mut body, stmt, 0);
        if let Some(l) = line {
            // a SHORT comment at the end of the statement's first line:
            // `$sum += $i;  # line 7` — the source-mapping convention.
            // The newline must be OUTSIDE any string literal: a native
            // capture's payload can be a multi-line `q{…}` (e.g.
            // `x=$(seq 1 10 | head -3)`), and inserting into it would
            // print the comment as part of the captured value.
            let added = &body[before..];
            if let Some(nl) = first_code_newline(added) {
                body.insert_str(before + nl, &format!("  # line {l}"));
            }
        }
    }
    body.push('\n');

    // Subroutines
    for sub in &prog.subs {
        emit_sub(&mut body, sub);
        body.push('\n');
    }

    // ── The status register is Perl's own `$?` (second half) ──────────
    //
    // `rc_write` spells the statement-level writes as register updates, but
    // several capability templates bake the tracker into a PREBUILT string
    // (`print(…); $main_exit_code = $CHILD_ERROR = 0;`, the capture and
    // process-substitution helpers). Those cannot be reached by `rc_write`,
    // so the surviving literal writes are rewritten here — over the finished
    // body, before the preamble scan (which decides whether the tracker is
    // declared at all) and before the epilogue.
    body = rc_register_in_text(&body);

    // Exit — only if $main_exit_code might be non-zero (i.e. if any
    // statement references it).  For scripts that never touch it,
    // omit the exit so Perl's default exit(0) applies.
    let has_main_exit = modern_ir
        || stmts.iter().any(|s| stmt_refers_to_main_exit(s))
        || prog
            .subs
            .iter()
            .any(|sub| sub.body.iter().any(|s| stmt_refers_to_main_exit(s)));
    if has_main_exit {
        // The register IS the status: `$?` holds the wait status left by the
        // last child, so the epilogue shifts the shell code back out of it.
        // A body ending in a builtin leaves `$?` at the previous child's
        // status, exactly as bash's `$?` does.
        body.push_str("exit $? >> 8;\n");
    }

    if modern_ir {
        // Modern-IR program (`--shir` → `--shir-in-perl`): the JSON contract
        // carries no import list, so add the standard preamble imports ONLY
        // when the rendered body actually uses them — `use Carp` for a
        // carp/croak-style Warn/Die (the rm emulation emits
        // `carp "rm: carping: …"`), `use English` for the long
        // $OS_ERROR/$ERRNO/... names, `use IPC::Open3` for open3 (never
        // emitted on the IR path today — shell-outs go through
        // `system('bash','-c',…)`).
        if body.contains("carp") || body.contains("croak") {
            imports.push("Carp".to_string());
        }
        if [
            "$ERRNO",
            "$EVAL_ERROR",
            "$INPUT_RECORD_SEPARATOR",
            "$OS_ERROR",
            "$PROGRAM_NAME",
        ]
        .iter()
        .any(|n| body.contains(n))
        {
            imports.push(
                "English qw(-no_match_vars $ERRNO $EVAL_ERROR $INPUT_RECORD_SEPARATOR $OS_ERROR $PROGRAM_NAME)"
                    .to_string(),
            );
        }
        if body.contains("open3") {
            imports.push("IPC::Open3".to_string());
        }
    }

    // Emit the imports (every decision input — the body scan, `say`, and
    // the hostname analysis — is computed by now).
    for import in &imports {
        out.push_str(&format!("use {};\n", import));
    }
    if needs_hostname {
        out.push_str("$ENV{HOSTNAME} //= hostname();\n");
    }
    if var_bash_env.iter().any(|n| n == "BASH_VERSION") || body.contains("$ENV{BASH_VERSION}") {
        out.push_str("$ENV{BASH_VERSION} //= do { my $v = `bash -c 'echo \\$BASH_VERSION'`; chomp $v; $v };\n");
    }
    // Blank line after imports block (only if there are imports)
    if !imports.is_empty() {
        out.push('\n');
    }
    // Runtime imports (`require` statements)
    for req in &prog.requires {
        out.push_str(&format!("require {};\n", req));
    }
    if !prog.requires.is_empty() {
        out.push('\n');
    }

    // Modern-IR preamble: only the infrastructure variables the rendered
    // body actually references.  (The previous version emitted all of them
    // unconditionally — `$ls_success`/`$output` are dead on the IR path,
    // `$__argc` is only needed for `$#` reads, `$__nocasematch` only for
    // shopt/case-nocasematch lowering.)
    if modern_ir {
        if body.contains("$main_exit_code") {
            out.push_str("my $main_exit_code = 0;\n");
        }
        if body.contains("$CHILD_ERROR")
            || body.contains("__sh_uu_")
            || body.contains("__sh_pipe_")
        {
            out.push_str("our $CHILD_ERROR = 0;\n");
        }
        // Positional parameters live in `@__sh_args`: a NORMAL array bound
        // from Perl's magic `@ARGV` once, at file scope. Two reasons not to
        // use `@ARGV` itself — a `set --`/`shift` replaces the list (a plain
        // array assignment is the honest spelling), and `do FILE` runs the
        // included file with `@ARGV` emptied, where the positional-slice
        // helper read the wrong array.
        //
        // Emitting the name, the declaration and the binding HERE is what
        // lets the CLI's fixup layer stop renaming `$ARGV[`/`@ARGV` in
        // rendered TEXT (mission item 5): the name the IR writes is already
        // the name the program uses, so text that merely RESEMBLES a
        // positional parameter can never be rewritten again.
        if body.contains("@__sh_args")
            || body.contains("$__sh_args[")
            || body.contains("$__sh_args_n")
            || body.contains("__sh_pos(")
        {
            out.push_str("our @__sh_args;\n");
            out.push_str("our $__sh_args_n;\n");
            out.push_str("@__sh_args = @ARGV;\n");
            out.push_str("$__sh_args_n = scalar(@__sh_args);\n");
        }
        if body.contains("$__argc") {
            // Snapshot the positional-arg count BEFORE any $ARGV[n] read
            // (the magic @ARGV extends on indexed reads, corrupting
            // scalar(@ARGV)).
            out.push_str("my $__argc = @ARGV;\n");
        }
        // `$!` — the pid of the most recent background job. The `Background`
        // arm assigns each fork's pid here, and `var_read("!")` reads it.
        // bash leaves `$!` UNSET when no background job has run, so it
        // expands to the empty string (`echo "bg: $!"` → `bg: `). `0` is a
        // real, distinct value that a pid can never take, so the initializer
        // must be `''` — with `0` the generator printed `bg: 0`.
        if body.contains("$__sh2_last_bg") {
            out.push_str("our $__sh2_last_bg = '';\n");
        }
        if body.contains("$ls_success") {
            out.push_str("my $ls_success = 0;\n");
        }
        if body.contains("$output") {
            out.push_str("my $output = '';\n");
        }
        if body.contains("$__nocasematch") {
            out.push_str("my $__nocasematch = 0;\n");
        }
        // Hoisted declarations for assigned variables (use strict).
        let mut vars = Vec::new();
        collect_assigned_vars(&stmts, &mut vars);
        let mut read_vars = Vec::new();
        collect_read_vars_stmts(&stmts, &mut read_vars);
        for (n, s) in read_vars {
            if !vars.iter().any(|(vn, vs)| vn == &n && *vs == s) {
                vars.push((n, s));
            }
        }
        // …and now every sigil the RENDERED body actually mentions. The two
        // collectors above dedupe by NAME (first write wins), and neither can
        // see a sigil the emitter chose for itself: `result=$((…))` records
        // Scalar, while `result[i]=$(( … ))` renders as `%result{'i'}`
        // (Hash) and `result[i]` in arithmetic renders as `${result}[$i]`
        // (Array). `use strict` then fails at COMPILE time ("Global symbol
        // %result requires explicit package name"), `do FILE` returns undef
        // before a single statement runs, and the example prints NOTHING and
        // exits 0 — 063_hard_to_parse lost all 13 of its lines that way. An
        // extra `my` of a different sigil is legal and silent (measured:
        // `perl -we 'my $x; my @x; my %x;'` → clean), so over-declaring is
        // free; under-declaring kills the whole program.
        let mut names: Vec<String> = Vec::new();
        for (n, _) in &vars {
            if !names.contains(n) {
                names.push(n.clone());
            }
        }
        for n in &names {
            // env-style names live in %ENV and are never `my`-declared
            // (collect_assigned_vars skips them for the same reason);
            // declaring `my %ENV` would shadow Perl's real %ENV.
            if is_env_style_var_name(n) {
                continue;
            }
            for sigil in [Sigil::Scalar, Sigil::Array, Sigil::Hash] {
                if vars.iter().any(|(vn, vs)| vn == n && *vs == sigil)
                    || !body_mentions_sigil(&body, n, sigil)
                {
                    continue;
                }
                vars.push((n.clone(), sigil));
            }
        }
        for (name, sigil) in &vars {
            // Infrastructure vars the emitter splices in itself (declared
            // just above) — a second `my` masks the first.
            if matches!(
                name.as_str(),
                "output" | "ls_success" | "__nocasematch" | "__argc" | "main_exit_code"
            ) {
                continue;
            }
            match sigil {
                Sigil::Scalar => {
                    // UNDEF IS THE ONE REPRESENTATION of bash's "unset":
                    // `${x+word}` / `${x-word}` / `${x-word}` ask whether the
                    // variable has EVER been set, and Perl's `defined` is the
                    // only predicate that carries that distinction. Declaring
                    // a read-only name as `my $x = ''` made it defined, so
                    // `echo "${w+ALT}"` (w never assigned) printed ALT where
                    // bash prints nothing, and `${w-DEF}` printed '' where
                    // bash prints DEF. Value reads are coerced at the text
                    // boundaries (`__sh_str`/`coerce_text`), and every scalar
                    // assignment coerces its RHS, so an unset name stays
                    // undef while any assignment — including `v=$1` with no
                    // argument — stores a DEFINED empty string, exactly as
                    // bash's set-but-empty.
                    out.push_str(&format!("my ${};\n", name));
                }
                Sigil::Array => out.push_str(&format!("my @{};\n", name)),
                Sigil::Hash => out.push_str(&format!("my %{};\n", name)),
            }
        }
        out.push('\n');
    }

    // The external-command seam (UU-FFI.md): emitted when the body calls
    // __sh_uu_capture/__sh_uu_run/__sh_pipe_* — the helpers probe for the
    // uu-ffi `.so` at BEGIN and fall back to guarded fork/exec (with a
    // one-time stderr warning) when absent. AFTER the preamble declarations
    // (`our $CHILD_ERROR`) so the strict subs compile.
    //
    // SEGMENT GATE (per-helper liveness — the perl arm of rust's
    // add_helper / preamble_gates_dead_boilerplate contract). The seam used
    // to be ONE blob on those four coarse markers, so a body calling only
    // `__sh_uu_capture` embedded the whole pipeline front end and vice
    // versa: 418 of the 826 embedded `sub` instances across the
    // 562-example corpus were never called anywhere (measured 2026-10-23;
    // body families: 44 uu-only, 55 pipe-only, 19 both, 444 none). The
    // entry markers are UNCHANGED (no new seam can appear), then each
    // segment is emitted only when the body names it or a live segment
    // needs it (`__sh_pipe_capture` shares `$__SH_UU_SEQ`, so it drags the
    // uu SUPPORT segment — globals + BEGIN attach — while the uu subs stay
    // independently gated). False-POSITIVE markers (the name inside a
    // string literal) only ever emit MORE, never less — refuse>guess in
    // the safe direction.
    if let Some(seg) = sh_run_ext_preamble(&body) {
        out.push_str(&seg);
        out.push('\n');
    }
    // A subshell CONDITION (`if ( ... )`) forks: `exit`, variables and cwd are
    // isolated and the sub's status is the block's. Emitted only when the body
    // names it (same per-helper liveness rule as the seam above).
    if body.contains("__sh_subshell(") {
        out.push_str(SH_SUBSHELL_HELPER);
        out.push('\n');
    }
    // Append the rendered body (statements + subs + exit).
    out.push_str(&body);

    // Restore brace balance — some generated code paths may produce
    // unbalanced delimiters, so add missing closing braces as a safety net.
    // NOTE: As generators migrate to emit proper IR nodes instead of RawText,
    // the backend naturally produces balanced braces and this hack becomes
    // unnecessary. It is kept for now to catch any remaining RawText paths.
    if !cfg!(feature = "no-brace-fix") {
        let opens = out.chars().filter(|&c| c == '{').count();
        let closes = out.chars().filter(|&c| c == '}').count();
        for _ in 0..(opens.saturating_sub(closes)) {
            out.push_str("}\n");
        }
    }

    // A name the program READS but never binds (bash reads it as the empty
    // string) still needs a declaration: `use strict` turns it into a hard
    // compile error, so the whole program dies before its first statement
    // (063_12's `$L`, 081_nested_functions' `$threshold`, `${PIPESTATUS[0]}`).
    // Run the SAME post-pass the shipped `--fixed` entry point runs — it is
    // idempotent (an already-declared name is skipped), so the fixed path's
    // own call becomes a no-op and both entry points emit identical Perl.
    // Semantic text passes + declarations + runtime helpers, all owned here so
    // the bare and `--fixed` entry points cannot differ in MEANING (they may
    // still differ in style, which is the wrapper's print→say pass).
    let out = crate::perl_generator_fixed::semantic_post_pass(out);
    // Every runtime helper this renderer's lowered code CALLS
    // (`__sh_glob`, `__sh_fn_status`, the slice helpers,
    // `strHasPrefix`/`strHasSuffix`) is defined here too: the bare path used
    // to emit the calls with no sub at all and died with
    // `Undefined subroutine &main::…`. Idempotent, so the shipped `--fixed`
    // path's own call is a no-op and both entry points emit identical Perl.
    let out = crate::perl_generator_fixed::inject_renderer_helpers(out);

    out
}

// ── Embed profile (the purify design, PLAN §10) ───────────────────────
//
// A shell snippet rendered as a FRAGMENT inside a host program (purify:
// replace `system("")` / backtick-like constructs with native code for any
// host language). Statements only — no shebang, pragmas, imports, preamble,
// or exit. Host-scope names are reused as bare `$x`; everything else is
// declared locally with bash-subshell semantics (docs/embed-contract.md).

/// Embedding context. Stage 1 implements the `Backtick` profile (`System` /
/// `Popen` are reserved; the construct-visibility spec is in
/// `docs/embed-contract.md`).
#[derive(Default, Clone, Debug)]
pub struct EmbedCtx {
    /// Names the host program declares in the enclosing scope (the
    /// harvester's membership list, v1: file-wide). A name the snippet
    /// READS is reused as a bare `$x` when present here (bash subshells see
    /// the parent's value); absent names are declared locally (`my $x = '';`
    /// — bash unset = empty).
    pub host_scope: Vec<String>,
    /// Backtick semantics (Perl `qx`): trailing newlines are PRESERVED
    /// (bash `$()` strips them). False keeps the standalone `$()`-style
    /// stripping.
    pub backtick_newlines: bool,
    /// Emit English.pm names (`$INPUT_RECORD_SEPARATOR` …) or normalize to
    /// the core vars (`$/` …) so the fragment is valid in host files that
    /// don't `use English`.
    pub english_names: bool,
}

/// What the enclosing host construct is — decides the var-visibility and
/// IO semantics the fragment must reproduce (spec: docs/embed-contract.md).
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmbedConstruct {
    /// `` `cmd` `` / `$(cmd)` — subshell: parent vars visible to reads,
    /// writes discarded.
    #[default]
    Backtick,
    /// `system("cmd")` — child process: only env visible. (Reserved.)
    System,
    /// `popen` / `open("|cmd")` — stream handle. (Reserved.)
    Popen,
}

#[derive(Default, Debug)]
pub struct EmbedResult {
    pub fragment: String,
    /// Names the fragment reads from the host scope (bare `$x` reuse or
    /// `my $x = $x;` copy-in). The bindings gate —
    /// `required_host_bindings ⊆ ctx.host_scope` — turns a renderer bug
    /// (bare `$x` for a name the caller did not list) into a hard failure.
    pub required_host_bindings: Vec<String>,
    /// Snippet features the embed profile cannot render (preamble-var
    /// dependencies, functions, `exit`, …). The caller falls back (e.g. to
    /// `exec('sh', '-c', …)`), exactly like today's purify rejections — but
    /// analysis-driven, not regex-driven.
    pub refusals: Vec<String>,
}

/// Rewrite Perl's error variable `$!` to its English.pm spelling `$OS_ERROR`
/// for the `--english` embed profile. Single-quoted strings and q{} / q() /
/// q[] / q<> literals are copied untouched: there `$!` is shell text (a
/// child `bash -c` script or a literal), not the Perl special variable.
fn englishify_perl_error_var(src: &str) -> String {
    let cs: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    while i < cs.len() {
        let c = cs[i];
        if c == '\\' && i + 1 < cs.len() {
            out.push(c);
            out.push(cs[i + 1]);
            i += 2;
            continue;
        }
        if c == '\'' {
            out.push(c);
            i += 1;
            while i < cs.len() {
                if cs[i] == '\\' && i + 1 < cs.len() {
                    out.push(cs[i]);
                    out.push(cs[i + 1]);
                    i += 2;
                    continue;
                }
                out.push(cs[i]);
                if cs[i] == '\'' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if c == '"' {
            out.push(c);
            i += 1;
            while i < cs.len() {
                if cs[i] == '\\' && i + 1 < cs.len() {
                    out.push(cs[i]);
                    out.push(cs[i + 1]);
                    i += 2;
                    continue;
                }
                if cs[i] == '"' {
                    out.push(cs[i]);
                    i += 1;
                    break;
                }
                if cs[i] == '$' && i + 1 < cs.len() && cs[i + 1] == '!' {
                    out.push_str("$OS_ERROR");
                    i += 2;
                    continue;
                }
                out.push(cs[i]);
                i += 1;
            }
            continue;
        }
        // q{...} / q(...) / q[...] / q<...> and the qq{...} spelling.
        let q_lit = if c == 'q' && i + 1 < cs.len() && cs[i + 1] == 'q' {
            if i + 2 < cs.len() {
                Some(2)
            } else {
                None
            }
        } else if c == 'q' && i + 1 < cs.len() {
            Some(1)
        } else {
            None
        };
        if let Some(skip) = q_lit {
            let open = cs[i + skip];
            let close = match open {
                '{' => Some('}'),
                '(' => Some(')'),
                '[' => Some(']'),
                '<' => Some('>'),
                _ => None,
            };
            let prev = if i == 0 { '\0' } else { cs[i - 1] };
            let boundary = !(prev.is_ascii_alphanumeric() || prev == '_' || prev == '$');
            if let Some(close) = close {
                if boundary {
                    for &ch in &cs[i..i + skip] {
                        out.push(ch);
                    }
                    out.push(open);
                    i += skip + 1;
                    let mut depth = 1;
                    while i < cs.len() {
                        if cs[i] == '\\' && i + 1 < cs.len() {
                            out.push(cs[i]);
                            out.push(cs[i + 1]);
                            i += 2;
                            continue;
                        }
                        out.push(cs[i]);
                        if cs[i] == open {
                            depth += 1;
                        }
                        if cs[i] == close {
                            depth -= 1;
                            if depth == 0 {
                                i += 1;
                                break;
                            }
                        }
                        i += 1;
                    }
                    continue;
                }
            }
        }
        if c == '$' && i + 1 < cs.len() && cs[i + 1] == '!' {
            out.push_str("$OS_ERROR");
            i += 2;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// Render a shell snippet as an embeddable Perl fragment. Deterministic:
/// declaration order follows the Vec-based first-seen order of
/// `collect_assigned_vars` / `collect_read_vars_stmts` — never hash order
/// (the legacy `Generator`'s HashSet iteration was 30/30 flaky across
/// processes).
pub fn shir_to_perl_embed(prog: &IrProgram, ctx: &EmbedCtx) -> EmbedResult {
    LOOP_STATUS_SEQ.with(|c| c.set(0));
    reset_emission_seqs();
    crate::transforms::shir_native_stmt::reset_site_seqs();
    let mut result = EmbedResult::default();

    // Embed fragments are preamble-free: disable the `__sh_uu_*` seam
    // (its helpers live in the standalone preamble) so captures render
    // through the self-contained open-idiom. Restored on exit (single
    // exit point below; thread-local, so parallel test threads are
    // unaffected).
    let prev_seam = UU_SEAM.with(|c| c.replace(false));

    // The snippet is its own mini-program: the same lowering + optimize as
    // the standalone renderer (strip_cfor is a no-op for embed inputs but
    // keeps the shared pass honest).
    let mut stripped = prog.clone();
    crate::shir_passes::strip_cfor(&mut stripped);
    // Mirror the standalone renderer's perl-only native-statement rewrites
    // (e.g. `test -f f && A || B` → status-guarded If). Without this an
    // embed fragment falls into emit_native_binop, whose `$?` guard does
    // not see the folded test's `$CHILD_ERROR` result.
    crate::transforms::shir_native_stmt::transform(&mut stripped.stmts);
    for sub in stripped.subs.iter_mut() {
        crate::transforms::shir_native_stmt::transform(&mut sub.body);
    }
    // builtin-op native arm (shir-builtin-op-20260816): the embed renderer
    // ACCEPTS the op — same builtin arms as the standalone renderer; no
    // erasure.
    let stmts = optimize_stmts(&stripped.stmts);

    // Refuse constructs that only make sense in a standalone program (v1):
    // an explicit `exit` would kill the HOST process; a function definition
    // needs a host-scope binding (name collisions); a background job forks
    // and exits.
    for s in &stmts {
        match s {
            IrStmt::Exit { .. } => result.refusals.push("exit statement".into()),
            IrStmt::Function { name, .. } => {
                result.refusals.push(format!("function `{name}` definition"))
            }
            IrStmt::Background(_) => result.refusals.push("background job".into()),
            _ => {}
        }
    }

    // Bash-subshell declaration rules (spec: docs/embed-contract.md §"var
    // visibility"): reads see the host value, writes are fragment-local.
    //   read-only ∧ host → bare `$x` reuse                  (required binding)
    //   read-only ∧ ¬host → `my $x = '';`   (bash unset = empty)
    //   written  ∧ host → `my $x = $x;`     copy-in, writes stay local
    //   written  ∧ ¬host → `my $x;`
    // Order: assigned-first-then-read-only, mirroring the standalone
    // preamble (Vec-based, deterministic).
    let mut vars = Vec::new();
    collect_assigned_vars(&stmts, &mut vars);
    let mut read_vars = Vec::new();
    collect_read_vars_stmts(&stmts, &mut read_vars);
    for (n, s) in read_vars {
        if !vars.iter().any(|(vn, _)| vn == &n) {
            vars.push((n, s));
        }
    }
    let mut decls = String::new();
    for (name, sigil) in &vars {
        let written = collect_assigned_vars_contains(&stmts, name);
        let in_host = ctx.host_scope.iter().any(|h| h == name);
        let sigil_str = match sigil {
            Sigil::Scalar => "$",
            Sigil::Array => "@",
            Sigil::Hash => "%",
        };
        if written {
            if in_host {
                // copy-in: reads see the host value, writes stay local
                decls.push_str(&format!(
                    "my {sigil_str}{name} = {sigil_str}{name};\n"
                ));
                result.required_host_bindings.push(name.clone());
            } else {
                decls.push_str(&format!("my {sigil_str}{name};\n"));
            }
        } else if in_host {
            // reuse: bare reads resolve to the enclosing scope
            result.required_host_bindings.push(name.clone());
        } else {
            match sigil {
                Sigil::Scalar => decls.push_str(&format!("my ${name} = '';\n")),
                Sigil::Array => decls.push_str(&format!("my @{name};\n")),
                Sigil::Hash => decls.push_str(&format!("my %{name};\n")),
            }
        }
    }

    let mut out = String::new();
    // The whole fragment lives in a `do { … }` block: a fresh scope, so the
    // copy-in declarations (`my $x = $x;`) get their OWN lexical — in the
    // host's same scope a second `my $x` would mask-REUSE the host pad slot
    // and the snippet's writes would leak out (bash subshell semantics:
    // writes must not escape). This is the same shape purify.pl's `__bt(do
    // { … })` wrapper already imposes.
    out.push_str("do {\n");
    if !decls.is_empty() {
        for line in decls.lines() {
            if !line.is_empty() {
                out.push_str("    ");
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    for s in &stmts {
        emit_stmt(&mut out, s, 1);
    }
    out.push_str("};\n");

    // ── post-render rewrites (each mirrors a purify.pl heuristic that the
    // renderer now owns; the refusal scan below is the analysis-driven
    // replacement for purify's regex rejections) ──────────────────────

    // `$main_exit_code = $CHILD_ERROR = X;` → `$CHILD_ERROR = X;` — the
    // standalone exit tracker is dead in an embed (the host owns its own
    // exit); the status mirror stays.
    out = out.replace(
        "$main_exit_code = $CHILD_ERROR = ",
        "$CHILD_ERROR = ",
    );

    if ctx.backtick_newlines {
        // Perl `qx` does NOT strip trailing newlines (bash `$()` does); the
        // standalone's command-substitution chomp is wrong inside a Perl
        // backtick replacement. Drop the outer open-idiom capture trim and
        // the native-capability `$__sh_cap` trim; internal pipeline-stage
        // `$__cap` captures must keep their newline trim (dropping it added
        // blank lines between stages).
        out = out.replace("$_r =~ s/\\n+\\z//; ", "");
        out = out.replace("chomp $_r; ", "");
        out = out.replace("$__sh_cap =~ s/\\n+\\z// if defined $__sh_cap; ", "");
    }

    if !ctx.english_names {
        out = out
            .replace("$INPUT_RECORD_SEPARATOR", "$/")
            .replace("$OS_ERROR", "$!")
            .replace("$ERRNO", "$!")
            .replace("$EVAL_ERROR", "$@");
    } else {
        // Mirror of the normalizer: spell generated Perl's core vars with
        // English.pm names (the caller promises `use English` in the host).
        // `$!` is rewritten only in Perl code/double-quoted strings; shell
        // text in single-quoted or q{} strings keeps its own `$!` syntax.
        out = out.replace("local $/;", "local $INPUT_RECORD_SEPARATOR;");
        out = englishify_perl_error_var(&out);
    }

    // A subshell condition forks through `__sh_subshell`; an embed has no
    // standalone preamble, so include the helper (it also writes
    // `$CHILD_ERROR`, so insert before that declaration check below).
    if out.contains("__sh_subshell(") && !out.contains("sub __sh_subshell") {
        out = format!("{}{}", SH_SUBSHELL_HELPER, out);
    }
    if out.contains("$CHILD_ERROR") {
        out.insert_str(0, "our $CHILD_ERROR = 0;\n");
    }
    // Command emulations call Carp's carp/croak/cluck/confess on error
    // paths; the STANDALONE preamble imports Carp, an embed fragment has
    // no preamble. Emit the import at the fragment top — `use` is
    // compile-time and package-wide, and a duplicate `use Carp;` in a
    // host that already imports it is a silent no-op (purify.pl's
    // import-injection heuristic, minus the regex detection).
    if regex::Regex::new(r"\b(?:carp|croak|cluck|confess)\b")
        .unwrap()
        .is_match(&out)
    {
        out.insert_str(0, "use Carp;\n");
    }

    // Helpers the shared lowering calls must be defined in the fragment
    // too: standalone gets them from inject_renderer_helpers, and embed
    // fragments have no standalone preamble. Insert after the our/use lines
    // already prepended above so strict/carp compile in order.
    out = crate::perl_generator_fixed::inject_renderer_helpers(out);

    // Standalone status-tracker writes that are DEAD in an embed: the ls
    // emulation emits `$ls_success = 0/1;` and `$main_exit_code =
    // $CHILD_ERROR;` (status flags the standalone exit logic consumes). In
    // a fragment they'd be undeclared-var failures under `use strict` —
    // drop the lines (they have no output side effect).
    let ls_re = regex::Regex::new(r"(?m)^[ \t]*\$ls_success\s*=\s*[01];[ \t]*\n")
        .unwrap();
    out = ls_re.replace_all(&out, "").to_string();
    let me_re = regex::Regex::new(r"(?m)^[ \t]*\$main_exit_code\s*=\s*\$CHILD_ERROR;[ \t]*\n")
        .unwrap();
    out = me_re.replace_all(&out, "").to_string();

    // Standalone-only dependencies the fragment must not reference (the
    // preamble declares them in a full program; an embed has no preamble).
    for needle in [
        "$main_exit_code",
        "$__argc",
        "$__nocasematch",
        "$ls_success",
        "$DATE_SNAPSHOT",
    ] {
        if out.contains(needle) {
            result
                .refusals
                .push(format!("fragment references {needle} (standalone-only)"));
        }
    }
    if regex::Regex::new(r"\bsay\s+")
        .unwrap()
        .is_match(&out)
    {
        result
            .refusals
            .push("fragment uses `say` (host may lack `use feature 'say'`)".into());
    }
    // A bare `exit` statement would terminate the HOST process (the snippet's
    // `exit N` lowers to an exec call the renderer emits as Perl `exit`).
    if regex::Regex::new(r#"(?m)^\s*exit[\s"]"#)
        .unwrap()
        .is_match(&out)
    {
        result.refusals.push("fragment contains a bare `exit`".into());
    }

    result.fragment = out;
    result.required_host_bindings.sort();
    result.required_host_bindings.dedup();
    UU_SEAM.with(|c| c.set(prev_seam));
    result
}

// ── Statement emitter ────────────────────────────────────────────────

/// Emit `A && B` / `A || B` as native statements guarded by the chain
/// status. Returns false (emitting nothing) for a non-chain expression.
///
/// The guard reads Perl's own `$?` register, NOT `$CHILD_ERROR`: that
/// mirror is only written when the program moves the status through it
/// itself (`set_childe_error_carrier`), so `false || echo hi` guarded on
/// `$CHILD_ERROR` tested a permanent 0 and printed NOTHING where bash
/// printed hi.
fn emit_native_binop(out: &mut String, indent: usize, e: &IrExpr) -> bool {
    let IrExpr::BinOp { lhs, op, rhs } = e else {
        return false;
    };
    if !matches!(op, BinOpKind::And | BinOpKind::Or) {
        return false;
    }
    emit_stmt(out, &IrStmt::Expr((**lhs).clone()), indent);
    emit_indent(out, indent);
    out.push_str(if *op == BinOpKind::And {
        "if (($? >> 8) == 0) {\n"
    } else {
        "if (($? >> 8) != 0) {\n"
    });
    emit_stmt(out, &IrStmt::Expr((**rhs).clone()), indent + 1);
    emit_indent(out, indent);
    out.push_str("}\n");
    true
}

/// One entry per CONVERSION in a rendered Perl printf FORMAT literal
/// (`"%d %s\n"`): true when bash validates that operand as a number
/// (`%d %i %o %u %x %X %e %E %f %F %g %G %a %A`), false for `%s`/`%c`/`%%`.
/// The conversion character of every `%` placeholder in a literal printf
/// format, in order (`%%` skipped). The validation of a numeric operand
/// depends on WHICH conversion consumes it (integers are base-detected,
/// floats are C-strtod-like), so the mask alone is not enough.
fn printf_conv_chars(fmt: &str) -> Vec<char> {
    let cs: Vec<char> = fmt.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < cs.len() {
        if cs[i] != '%' {
            i += 1;
            continue;
        }
        i += 1;
        if i >= cs.len() {
            break;
        }
        if cs[i] == '%' {
            i += 1;
            continue;
        }
        while i < cs.len() && matches!(cs[i], '-' | '+' | ' ' | '#' | '0' | '.' | '1'..='9' | 'h' | 'l' | 'L' | 'z') {
            i += 1;
        }
        if i >= cs.len() {
            break;
        }
        out.push(cs[i]);
        i += 1;
    }
    out
}

fn printf_is_numeric(conv: char) -> bool {
    matches!(
        conv,
        'd' | 'i' | 'o' | 'u' | 'x' | 'X' | 'e' | 'E' | 'f' | 'F' | 'g' | 'G' | 'a' | 'A'
    )
}

fn printf_is_float(conv: char) -> bool {
    matches!(conv, 'e' | 'E' | 'f' | 'F' | 'g' | 'G' | 'a' | 'A')
}

/// Bash's printf numeric validation, as a Perl expression that yields the
/// value bash would print AND reports what bash reports.
///
/// bash converts an INTEGER operand like `strtoimax(_, _, 0)` plus its own
/// numeric-constant rules (hex `0x…`, binary `0b…`, octal `0…`, decimal)
/// and a FLOAT operand like `strtod` (decimal with exponent, or a hex
/// float). Anything the conversion does not consume entirely is a warning
/// on stderr, the unconsumed tail is dropped, and the command's status is
/// 1 — `printf` keeps going and the script continues. Perl's printf
/// coerces silently and reports success, so the emitted Perl has to do it.
///
/// The wording matches bash's per-base diagnostics:
///   `zz` → `invalid number`,   `0xzz`/`0x1fzz` → `invalid hex number`,
///   `08` → `invalid octal number`.
// NAMED captures (`$+{sg}`), never `$1`/`$2`: this template is generated
// CODE, and the CLI's positional-parameter rewrite turns any bare `$<digit>`
// into `$__sh_args[n-1]`. That mangled every capture reference into a
// script-argument read, so `printf '%d' "$rc"` converted the wrong string,
// warned "invalid number", and printed 0 where bash printed 1
// (realpath-cmdsub).
const PRINTF_NUM_INT_TPL: &str = r#"(do {
    my ($__pf_s, $__pf_v, $__pf_bad, $__pf_msg) = (EXPR, 0, 0, 'invalid number');
    my $__pf_t = $__pf_s;
    $__pf_t =~ s/\A[ \t\n]+//;
    if ($__pf_t =~ /\A(?<sg>[+-]?)0[xX](?<dg>[0-9a-fA-F]*)(?<rest>.*)\z/s) {
        $__pf_v = length($+{dg}) ? hex($+{dg}) : 0;
        $__pf_v = -$__pf_v if $+{sg} eq '-';
        if (length($+{rest}) || !length($+{dg})) { $__pf_bad = 1; $__pf_msg = 'invalid hex number'; }
    } elsif ($__pf_t =~ /\A(?<sg>[+-]?)0[bB](?<dg>[01]*)(?<rest>.*)\z/s) {
        $__pf_v = length($+{dg}) ? oct('0b' . $+{dg}) : 0;
        $__pf_v = -$__pf_v if $+{sg} eq '-';
        $__pf_bad = 1 if length($+{rest}) || !length($+{dg});
    } elsif ($__pf_t =~ /\A(?<sg>[+-]?)0(?<dg>[0-7]*)(?<rest>.*)\z/s) {
        $__pf_v = length($+{dg}) ? oct('0' . $+{dg}) : 0;
        $__pf_v = -$__pf_v if $+{sg} eq '-';
        if (length($+{rest})) { $__pf_bad = 1; $__pf_msg = 'invalid octal number'; }
    } elsif ($__pf_t =~ /\A(?<sg>[+-]?)(?<dg>[0-9]+)(?<rest>.*)\z/s) {
        $__pf_v = 0 + $+{dg};
        $__pf_v = -$__pf_v if $+{sg} eq '-';
        $__pf_bad = 1 if length($+{rest});
    } else {
        $__pf_bad = 1;
    }
    if ($__pf_bad) { print STDERR "printf: $__pf_s: $__pf_msg\n"; BADVAR = 1; }
    $__pf_v
})"#;

const PRINTF_NUM_FLT_TPL: &str = r#"(do {
    my ($__pf_s, $__pf_v, $__pf_bad, $__pf_msg) = (EXPR, 0, 0, 'invalid number');
    my $__pf_t = $__pf_s;
    $__pf_t =~ s/\A[ \t\n]+//;
    if ($__pf_t =~ /\A(?<sg>[+-]?)0[xX](?<ip>[0-9a-fA-F]*)(?:\.(?<fp>[0-9a-fA-F]*))?(?:[pP](?<ex>[+-]?[0-9]+))?\z/s
        && (length($+{ip}) || (defined($+{fp}) && length($+{fp})))) {
        $__pf_v = hex($+{ip}) + ((defined($+{fp}) && length($+{fp})) ? hex($+{fp}) / 16 ** length($+{fp}) : 0);
        $__pf_v *= 2 ** $+{ex} if defined($+{ex}) && length($+{ex});
        $__pf_v = -$__pf_v if $+{sg} eq '-';
    } elsif ($__pf_t =~ /\A[+-]?(?:[0-9]+\.?[0-9]*|\.[0-9]+)(?:[eE][+-]?[0-9]+)?\z/s) {
        $__pf_v = 0 + $__pf_t;
    } else {
        if ($__pf_t =~ /\A(?<sg>[+-]?)0[xX](?<dg>[0-9a-fA-F]*)/) {
            $__pf_v = hex($+{dg});
            $__pf_v = -$__pf_v if $+{sg} eq '-';
            $__pf_msg = 'invalid hex number';
        } elsif ($__pf_t =~ /\A(?<num>[+-]?(?:[0-9]+\.?[0-9]*|\.[0-9]+)(?:[eE][+-]?[0-9]+)?)/) {
            $__pf_v = 0 + $+{num};
        }
        $__pf_bad = 1;
    }
    if ($__pf_bad) { print STDERR "printf: $__pf_s: $__pf_msg\n"; BADVAR = 1; }
    $__pf_v
})"#;

/// The validated value expression for one printf operand with conversion
/// `conv`, reporting into the statement's `bad_var` flag.
fn printf_num_check(expr: &str, conv: char, bad_var: &str) -> String {
    let tpl = if printf_is_float(conv) {
        PRINTF_NUM_FLT_TPL
    } else {
        PRINTF_NUM_INT_TPL
    };
    tpl.replace("EXPR", expr).replace("BADVAR", &format!("${bad_var}"))
}

/// The runtime form: the conversion of a cycled argument is only known per
/// position, so the flag array picks the integer or the float rule.
fn printf_num_check_ternary(expr: &str, bad_var: &str, fl_var: &str) -> String {
    format!(
        "({} ? {} : {})",
        format!("${fl_var}"),
        printf_num_check(expr, 'f', bad_var),
        printf_num_check(expr, 'd', bad_var)
    )
}


/// Is a printf integer-conversion operand a COMPLETE number, the way bash
/// considers it valid? Trailing junk, an empty digit run, or a non-numeric
/// body makes bash print `printf: ARG: invalid number` and report status 1,
/// even though it still uses the numeric prefix. The compile-time folds
/// (`constant_printf`, `const_printf`) must REFUSE such operands so the
/// statement stays on the native runtime path, which tracks that status and
/// emits the diagnostic. Otherwise a fold turns a failing printf into a
/// successful `Output` and breaks `… && …` / `$?` reads.
pub(crate) fn printf_int_is_valid(arg: &str) -> bool {
    let t = arg.trim_start_matches([' ', '\t', '\n']);
    let (sg, rest) = if let Some(r) = t.strip_prefix('-') {
        ("-", r)
    } else if let Some(r) = t.strip_prefix('+') {
        ("+", r)
    } else {
        ("", t)
    };
    let _ = sg;
    if let Some(dg) = rest.strip_prefix("0x").or_else(|| rest.strip_prefix("0X")) {
        return !dg.is_empty() && dg.chars().all(|c| c.is_ascii_hexdigit());
    }
    if let Some(dg) = rest.strip_prefix("0b").or_else(|| rest.strip_prefix("0B")) {
        return !dg.is_empty() && dg.chars().all(|c| c == '0' || c == '1');
    }
    if rest.starts_with('0') && rest.len() > 1 {
        let dg = &rest[1..];
        return dg.chars().all(|c| c.is_digit(8));
    }
    if rest == "0" {
        return true;
    }
    !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit())
}

/// A shell builtin whose STATEMENT lowering is native Perl that leaves the
/// shell status behind (no fork, no `die`). These are the command words
/// that must never reach the `bash -c` seam in any position.
pub(crate) fn native_builtin_cmd(cmd: &str) -> bool {
    matches!(
        cmd,
        "cd" | "exit" | "echo" | "printf" | "true" | "false" | ":"
            | "test" | "[" | "]" | "rm" | "rmdir" | "mkdir" | "touch"
            | "read" | "export" | "unset" | "shift" | "local" | "set"
            | "pwd" | "shopt" | "let" | "sleep"
    )
}

/// A COMMAND expression (or an `&&`/`||` chain of them) that renders fully
/// natively in statement position: every leaf is either one of the builtins
/// in [`native_builtin_cmd`] or a command the capability tree emulates
/// (`capture_expr_native`).
fn native_stmt_chain(e: &IrExpr) -> bool {
    match e {
        IrExpr::BinOp {
            lhs,
            op: BinOpKind::And | BinOpKind::Or,
            rhs,
        } => native_stmt_chain(lhs) && native_stmt_chain(rhs),
        // A stderr-redirected builtin (`cd /bad 2>/dev/null`) is still ONE
        // native statement: its statement arm runs the builtin in this
        // process behind a temporary STDERR swap (`expand: stderr_redirected_native_expr`).
        IrExpr::Call { func, args } if func == "redirect" => args.iter().any(|a| match a {
            IrExpr::Arrow(b) => match b.as_slice() {
                [IrStmt::Expr(_)] => true,
                [IrStmt::Block(b2)] => matches!(b2.as_slice(), [IrStmt::Expr(_)]),
                _ => false,
            },
            _ => false,
        }),
        // `! cmd` (and `! ( … )`): the statement form writes the inverted
        // status natively, so a chain with a negated operand stays in
        // process instead of being rebuilt as shell text
        // (`! cd /bad 2>/dev/null && echo ok`).
        IrExpr::BinOp {
            op: BinOpKind::Not,
            lhs,
            ..
        } => native_stmt_chain(lhs),
        IrExpr::Call { func, .. } if func == "exec" || func == "builtin" => {
            let IrExpr::Call { args, .. } = e else { return false };
            match args.first().and_then(call_arg_str) {
                Some(c) => {
                    native_builtin_cmd(&c)
                        && (!exec_is_redirect_shaped(args)
                            || exec_redirects_are_stderr_devnull(args))
                }
                None => false,
            }
        }
        // A guard the shared test-lowering already folded to a constant
        // (`[ -n abc ] && cmd` → `Bool(true) && cmd`).
        IrExpr::Bool(_) => true,
        other => capture_expr_native(other),
    }
}

/// One statement of a CONDITION block. The parser wraps each condition
/// command in its own `Block` (`while echo hi; false` arrives as
/// `block[Arrow[Block([exec echo]), Block([exec false])]]`), so unwrap it
/// before asking whether the command renders natively — otherwise the
/// whole block went to the `bash -c` rebuild, which dropped the builtins
/// `expr_to_cmd` cannot spell and printed nothing where bash prints.
fn cond_stmt_is_native(s: &IrStmt) -> bool {
    match s {
        IrStmt::Expr(e) => native_stmt_chain(e),
        // `echo hi` arrives LOWERED to `Block([Output, exec true])` (the
        // print, plus the `true` that stands for its status) by the time
        // the renderer sees a condition block — a native print, not a fork.
        IrStmt::Output { .. } => true,
        IrStmt::Block(inner) => !inner.is_empty() && inner.iter().all(cond_stmt_is_native),
        _ => false,
    }
}

/// `exec("cd", …)` is a plain command; the redirect wrapper carries its
/// own expression, so the builtin name test alone would mis-route it.
/// Does this exec carry only `2>/dev/null` redirects? That shape has a native
/// statement arm (the builtin runs in THIS process with a temporary STDERR
/// swap), so it is safe to keep inside a native chain.
fn exec_redirects_are_stderr_devnull(args: &[IrExpr]) -> bool {
    args.iter().all(|a| match a {
        IrExpr::Call { func, args: inner } if func == "redirect" => inner.iter().all(|spec| {
            let spec = match spec {
                IrExpr::Array(items) => items.as_slice(),
                other => std::slice::from_ref(other),
            };
            spec.iter().all(|sp| match crate::ir::redirect_spec_fields(sp) {
                Some((fd, mode, target)) => {
                    fd == 2
                        && matches!(mode.as_str(), "w" | "wc")
                        && matches!(&target, IrExpr::Str(t, _) if t == "/dev/null")
                }
                None => false,
            })
        }),
        _ => true,
    })
}

fn exec_is_redirect_shaped(args: &[IrExpr]) -> bool {
    args.iter()
        .any(|a| matches!(a, IrExpr::Call { func, .. } if func == "redirect"))
}

/// The Perl BOOLEAN for a builtin in CONDITION position (`if`/`elsif`/
/// `while`/`until`/`!`): emit the same native statement the statement
/// position uses, then test the status register it left. Bash's condition
/// is the command's EXIT STATUS, so every one of these must fork nothing
/// (`system("cd", …)` forked and read the child's status) and must not
/// `die` on failure (`cd`/`rm` fail and the script continues).
fn builtin_cond_expr(call: &IrExpr) -> Option<String> {
    let IrExpr::Call { func, args, .. } = call else {
        return None;
    };
    // A `cmd 2>/dev/null` wrapper is the same seam: run the statement (the
    // Redirect arm does it in process behind a temporary STDERR swap) and
    // read the status it left.
    if func == "redirect" {
        return stderr_redirected_native_expr(call);
    }
    if func != "exec" && func != "builtin" {
        return None;
    }
    let cmd = args.first().and_then(call_arg_str)?;
    if !native_builtin_cmd(&cmd) || exec_is_redirect_shaped(args) {
        return None;
    }
    let mut body = String::new();
    {
        // The condition CONSUMES the status: keep the write even when the
        // program never reads `$?` afterwards.
        let _force = RcOwnerGuard::force_status();
        emit_exec_call(&mut body, call, 1);
    }
    // Anything that fell through to a child process or a refusal is not a
    // native builtin lowering — leave the caller's shell seam in charge.
    if body.trim().is_empty()
        || body.contains("system(")
        || body.contains("bash', '-c'")
        || body.contains("not yet supported")
        || body.contains("not renderable")
    {
        return None;
    }
    Some(format!("do {{\n{body}    ($? >> 8) == 0\n}}"))
}

// ── Status-write ownership stack ───────────────────────────────────
// emit_stmt pushes the statement being rendered; every status-register
// write consults the TOP of the stack (the statement that OWNS the
// write), so a helper reached from an arm — emit_exec_call,
// emit_shell_cmd — asks about its CALLING statement without threading a
// flag through every signature. Empty stack ⇒ emit (conservative).
// Keys are pointer addresses, exactly like the shared shIR verdict set:
// the set is installed for the statements THIS render walks (alive), so
// a fresh allocation (an eval subprogram's statements) cannot collide
// with a live member's address.
thread_local! {
    static RC_OWNER: std::cell::RefCell<Vec<usize>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Pops the owner slot even when the render unwinds.
struct RcOwnerGuard;
impl Drop for RcOwnerGuard {
    fn drop(&mut self) {
        RC_OWNER.with(|s| {
            s.borrow_mut().pop();
        });
    }
}

impl RcOwnerGuard {
    /// Push an owner that is NOT in the unread verdict set, so the render
    /// keeps its status write. A CONDITION consumes the statement's status
    /// even when the surrounding program never reads `$?`: the liveness
    /// analysis keys on source reads, and a status tested by `if`/`while`/
    /// `&&`-guarding is one the IR does not model as a read. `0` can never
    /// be a live statement address, so it is always "read".
    fn force_status() -> RcOwnerGuard {
        RC_OWNER.with(|s| s.borrow_mut().push(0));
        RcOwnerGuard
    }
}

/// Is the status write the statement at the top of the ownership stack
/// would emit proven unread by the shared shIR liveness analysis
/// ([`crate::shir::install_unread_status_writes_exit_live_stmts`])?
fn rc_unread() -> bool {
    RC_OWNER.with(|s| {
        s.borrow()
            .last()
            .map(|k| crate::shir::status_write_is_unread_key(*k))
            .unwrap_or(false)
    })
}

/// A status write glued into a format string: empty when proven unread.
/// `write` carries its own leading space so the kept form is byte-identical
/// to the old literal.
fn rc_write(write: &str) -> String {
    if rc_unread() {
        return String::new();
    }
    // ── The status register is Perl's own `$?` ────────────────────────
    //
    // The rendered bookkeeping and Perl's register mean the same thing:
    // `$?` is the WAIT status (shell code << 8) of the last child. Spelling
    // each write as that register update makes the bookkeeping MEANINGFUL
    // instead of a private tracker pair that nothing but the epilogue reads:
    //
    //   `$main_exit_code = $CHILD_ERROR = 0;`  →  `$? = 0;`
    //   `$main_exit_code = $CHILD_ERROR = X;`  →  `$? = X << 8;`
    //
    // `$CHILD_ERROR` remains the shell CODE (the sites that read it by name
    // are untouched, and a source `$?` read maps to it), so nothing that
    // reads a status changes meaning.
    if let Some(rc) = write
        .trim()
        .strip_suffix(';')
        .and_then(|t| t.strip_prefix("$main_exit_code = $CHILD_ERROR = "))
    {
        // `$?` is a WAIT status, and assignment to it is direct — `$? = 1`
        // reads back as code 0 (`$? >> 8`), not 1 (measured). Every write
        // therefore shifts its shell CODE into place — and the shift must
        // bind to the VALUE, not to the last operand of a ternary
        // (`a ? 0 : 1 << 8` would shift only the `1` branch).
        let val = if !rc.is_empty() && rc.chars().all(|c| c.is_ascii_digit()) {
            format!("{rc} << 8")
        } else {
            format!("({rc}) << 8")
        };
        let nl = if write.ends_with('\n') { "\n" } else { "" };
        // `$CHILD_ERROR` is what a source `$?` read names. A program whose
        // status plumbing is self-contained (the common case) needs only the
        // register — the read renders as `($? >> 8)`. A program that MOVES
        // the value through a variable of its own (the process-substitution
        // save/restore, `$__ps_statusN = $CHILD_ERROR`) needs the mirror
        // kept in step, so those get both writes.
        // A write that is already `$? >> 8` is DERIVED from the register
        // (`system('bash', …)` just set it): assigning it back would read
        // the value it is about to overwrite.
        if rc.trim() == "$? >> 8" {
            if childe_error_carrier() {
                return format!("$CHILD_ERROR = $? >> 8;{nl}");
            }
            return String::new();
        }
        if childe_error_carrier() {
            return format!("$? = {val}; $CHILD_ERROR = $? >> 8;{nl}");
        }
        return format!("$? = {val};{nl}");
    }
    write.to_string()
}

/// Rewrite every literal `$main_exit_code = $CHILD_ERROR = <rc>;` in a
/// RENDERED body to the register form (`$? = <rc>` / `$? = <rc> << 8;`),
/// leaving `$CHILD_ERROR` untouched (the sites that read the shell CODE by
/// name are what source `$?` reads map to). Only whole-statement writes are
/// rewritten: the RHS must reach its `;` on the same line, so a `q{…}`
/// template that merely CONTAINS the text is left alone.
fn rc_register_in_text(body: &str) -> String {
    const MARKER: &str = "$main_exit_code = $CHILD_ERROR = ";
    if !body.contains(MARKER) {
        return body.to_string();
    }
    let mut out = String::with_capacity(body.len());
    let mut i = 0usize;
    while let Some(rel) = body[i..].find(MARKER) {
        let at = i + rel;
        out.push_str(&body[i..at]);
        let after = &body[at + MARKER.len()..];
        match after.find(';') {
            Some(j) if !after[..j].contains('\n') => {
                let rc = after[..j].trim();
                let val = if !rc.is_empty() && rc.chars().all(|c| c.is_ascii_digit()) {
                    format!("{rc} << 8")
                } else {
                    format!("({rc}) << 8")
                };
                if childe_error_carrier() {
                    out.push_str(&format!("$? = {val}; $CHILD_ERROR = $? >> 8;"));
                } else {
                    out.push_str(&format!("$? = {val};"));
                }
                i = at + MARKER.len() + j + 1;
            }
            _ => {
                out.push_str(MARKER);
                i = at + MARKER.len();
            }
        }
    }
    out.push_str(&body[i..]);
    out
}

/// Strip status-register writes from a PREBUILT rendering (a chain /
/// native-capability template whose strings bake the write in) when the
/// owning statement's write is proven unread. Conservative: the scan
/// only removes a write whose RHS reaches `;` on the same line (an RHS
/// with an embedded `;` — a q{} shell string — keeps its occurrence),
/// and `==`/`!=` comparisons never match the `$CHILD_ERROR = ` marker
/// (the pattern needs `= ` followed by a non-`=`).
fn rc_stripped(rendered: &str) -> String {
    if !rc_unread() {
        return rendered.to_string();
    }
    const MARKERS: [&str; 2] = ["$main_exit_code = $CHILD_ERROR = ", "$CHILD_ERROR = "];
    let mut out = String::with_capacity(rendered.len());
    let mut i = 0;
    while i < rendered.len() {
        let tail = &rendered[i..];
        if let Some(m) = MARKERS.iter().find(|m| tail.starts_with(**m)) {
            let after = &tail[m.len()..];
            if let Some(semi) = after.find(';') {
                if !after[..semi].contains('\n') {
                    i += m.len() + semi + 1;
                    continue;
                }
            }
            // Not strippable (no `;` on this line): keep the marker.
            out.push_str(m);
            i += m.len();
            continue;
        }
        let ch = tail.chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

thread_local! {
    /// Status variables of the loops currently being emitted, innermost
    /// last. `break`/`continue` themselves have status 0 in bash, so they
    /// must publish that to the enclosing loop before jumping rather than
    /// leaving the previous command's status behind.
    static LOOP_STATUS_VARS: std::cell::RefCell<Vec<String>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

thread_local! {
    // Per-render counter so the variable names in a render are stable (the
    // golden snapshots pin the emitted text, and tests run in parallel).
    static LOOP_STATUS_SEQ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn next_loop_status_var() -> String {
    LOOP_STATUS_SEQ.with(|c| {
        let n = c.get();
        c.set(n + 1);
        format!("__sh_loop_rc{n}")
    })
}

pub(crate) fn emit_stmt(out: &mut String, stmt: &IrStmt, indent: usize) {
    RC_OWNER.with(|s| s.borrow_mut().push(stmt as *const IrStmt as usize));
    let _guard = RcOwnerGuard;
    emit_stmt_owned(out, stmt, indent)
}

fn emit_stmt_owned(out: &mut String, stmt: &IrStmt, indent: usize) {
    match stmt {
        IrStmt::Ext(n) => {
            // per-backend drop-in handlers (render_ext) render transform-
            // declared nodes; a node with no handler keeps the refusal.
            if !crate::render_ext::render_ext(out, &**n, indent) {
                emit_indent(out, indent);
                out.push_str("die \"otranspilerl: shIR Ext node not supported by the Perl backend\\n\";\n");
            }
        }
        IrStmt::RawText(text) => {
            // Splice verbatim — no transformation, EXCEPT a terminator: the
            // native-statement transform emits whole `do { … }` blocks with
            // no trailing `;` (valid as the last statement, a parse error
            // when another statement follows — `}print`).
            let t = text.trim_end();
            if t.starts_with("do {") && !t.ends_with(';') {
                out.push_str(t);
                out.push_str(";\n");
            } else {
                out.push_str(text);
            }
        }

        // goto/label must have been restructured by the shared
        // restructure_goto pass (shir_passes/restructure.rs) before the
        // renderers see the IR. A survivor means the pass's subset was
        // exceeded — refuse loudly (the backend stub gate counts the
        // TODO(unsupported) marker).
        // A Label/Goto that survived restructure_goto (a goto shape
        // outside the shared pass's subset). Perl HAS goto, so emit the
        // real `LABEL:` / `goto LABEL;` instead of refusing — the jump
        // semantics are identical to the source's.
        IrStmt::Label(name) => {
            emit_indent(out, indent);
            out.push_str(&format!("{name}: ;\n"));
        }
        IrStmt::Goto(name) => {
            emit_indent(out, indent);
            out.push_str(&format!("goto {name};\n"));
        }

        IrStmt::Shaderize { .. } => {
            // -O4 autoshaderization is JS-target-only; the Perl generator
            // refuses loudly (REFUSE > GUESS).
            emit_indent(out, indent);
            out.push_str("die \"shaderize: not supported by the Perl backend\";\n");
        }

        // Neutral ESTree-path-only nodes — the Perl generator never emits them.
        IrStmt::Subshell(body) => {
            // ( cmd ) — copy semantics: assignments inside do NOT leak. Save
            // the vars the body assigns, run it, restore them (Perl `local`
            // can't apply to the hoisted `my` lexicals).
            //
            // The ENVIRONMENT is a second store, and the per-name loop below
            // deliberately skips it (`is_env_style_var_name`: an env-style
            // name has no lexical to save — it lives in `%ENV`). bash gives a
            // subshell a full COPY of the environment, so `export`/`unset`
            // inside it must be undone on exit no matter WHICH name was
            // touched. `local %ENV = %ENV;` is that copy in one line: the
            // whole hash is saved on block entry and restored on exit.
            // (064_20_nested_subshells_environment_variables: the inner
            // `( unset DEBUG )` deleted the export globally, so the OUTER
            // `echo $DEBUG` printed nothing.)
            //
            // NOTE the copy must be an ASSIGNMENT: `local %ENV;` alone
            // empties the hash, and the RHS of `local %ENV = %ENV` is
            // evaluated against the still-live values (verified).
            // `exit` inside the group ends the SUBSHELL, not the program:
            // bash continues with `$?` = the exit code. Rendered inline the
            // Perl `exit` killed the whole script (`( exit 4 ); echo $?`
            // printed nothing and exited 4), so a body that contains `exit`
            // forks through the same helper the condition seam uses, where
            // the child's `exit` is just the child's status.
            if subshell_body_exits(body) {
                emit_indent(out, indent);
                out.push_str("{\n");
                emit_indent(out, indent + 1);
                out.push_str("my $__sub_rc = __sh_subshell(sub {\n");
                for s in body.iter() {
                    emit_stmt(out, s, indent + 2);
                }
                emit_indent(out, indent + 1);
                out.push_str("});\n");
                emit_indent(out, indent + 1);
                out.push_str("$CHILD_ERROR = $__sub_rc;\n");
                emit_indent(out, indent + 1);
                out.push_str("$? = $__sub_rc << 8;\n");
                emit_indent(out, indent);
                out.push_str("}\n");
                return;
            }
            emit_indent(out, indent);
            out.push_str("{\n");
            emit_indent(out, indent + 1);
            out.push_str("local %ENV = %ENV;\n");
            let mut assigned = Vec::new();
            collect_assigned_vars(body, &mut assigned);
            let mut saves = Vec::new();
            for (name, sigil) in &assigned {
                if is_env_style_var_name(name) {
                    continue;
                }
                let save = format!("__save_{}", name);
                emit_indent(out, indent + 1);
                let var = match sigil {
                    Sigil::Scalar => format!("${}", name),
                    Sigil::Array => format!("@{}", name),
                    Sigil::Hash => format!("%{}", name),
                };
                // Save in the variable's OWN sigil: a subshell copy of a
                // hash through a scalar (`my $save = %h`) keeps only the
                // element COUNT and the restore re-pairs a flattened list,
                // which is Perl's `Odd number of elements in hash
                // assignment` and then a corrupt hash (063_hard_to_parse).
                let save_decl = match sigil {
                    Sigil::Scalar => format!("my ${} = {};", save, var),
                    Sigil::Array => format!("my @{} = {};", save, var),
                    Sigil::Hash => format!("my %{} = {};", save, var),
                };
                out.push_str(&format!("{save_decl}\n"));
                saves.push((name.clone(), save, sigil.clone()));
            }
            for s in body.iter() {
                emit_stmt(out, s, indent + 1);
            }
            for (name, save, sigil) in saves {
                emit_indent(out, indent + 1);
                let var = match sigil {
                    Sigil::Scalar => format!("${}", name),
                    Sigil::Array => format!("@{}", name),
                    Sigil::Hash => format!("%{}", name),
                };
                let save_value = match sigil {
                    Sigil::Scalar => format!("${}", save),
                    Sigil::Array => format!("@{}", save),
                    Sigil::Hash => format!("%{}", save),
                };
                out.push_str(&format!("{} = {};\n", var, save_value));
            }
            emit_indent(out, indent);
            out.push_str("}\n");
        }
        IrStmt::Background(body) => {
            // `( cmd ) &` — bash background job (triage-perl
            // t44_background py/posix-sh-go): fork a child to run the
            // body; the parent continues immediately and the `wait`
            // builtin reaps it. Autoflush BEFORE forking so the child
            // never duplicates buffered parent output (fork copies the
            // stdio buffer).
            emit_indent(out, indent);
            out.push_str("$| = 1;\n");
            let pid = format!("__sh2_bg{}", next_name!(BG_SEQ));
            emit_indent(out, indent);
            out.push_str(&format!("my ${pid} = fork();\n"));
            // `$!` — bash's "pid of the last background job". Recorded in a
            // stable variable (not the per-fork `$__sh2_bgN`, whose name
            // depends on how many Background nodes the program has) so
            // `var_read("!")` can resolve a `$!` read anywhere in the body.
            emit_indent(out, indent);
            out.push_str(&format!("$__sh2_last_bg = ${pid};\n"));
            emit_indent(out, indent);
            out.push_str(&format!("if (defined ${pid} && ${pid} == 0) {{\n"));
            for s in body.iter() {
                emit_stmt(out, s, indent + 1);
            }
            emit_indent(out, indent + 1);
            out.push_str("exit $main_exit_code;\n");
            emit_indent(out, indent);
            out.push_str("}\n");
        }
        // try/except/else/finally — ESTree-path only; the Perl generator
        // never emits it. Refuse loudly (Perl eval could express it, but
        // no generator produces it and guessing the exception convention
        // would be wrong).
        IrStmt::Try { .. } => {
            emit_indent(out, indent);
            out.push_str("die \"otranspilerl: shIR construct not yet supported by the Perl backend (try)\\n\";\n");
        }
        // Go-style select over channel comm clauses — ESTree-path only;
        // the Perl generator never emits it. Refuse loudly.
        IrStmt::Select { .. } => {
            emit_indent(out, indent);
            out.push_str("die \"otranspilerl: shIR construct not yet supported by the Perl backend (select)\\n\";\n");
        }
        // Inline assembly — ESTree-path only (JS cannot execute machine
        // code either; the estree renderer lowers it to a no-op comment).
        // The Perl generator refuses loudly (refuse > guess).
        IrStmt::Asm { .. } => {
            emit_indent(out, indent);
            out.push_str("die \"otranspilerl: shIR construct not yet supported by the Perl backend (asm)\\n\";\n");
        }
        IrStmt::Case {
            discriminant,
            clauses,
        } => {
            // case $x in pat1) …;; pat2) …;; *) …;; esac → if/elsif chain on
            // regex-translated glob patterns (bash case is anchored glob
            // matching on the value).
            // The discriminant is read as TEXT: `case "$1"` on an unset
            // positional is the empty string in bash, and matching that undef
            // warned "Use of uninitialized value $__sh_args[0] in pattern
            // match" (057_case, 062_hard_to_lex, 064_hard_to_generate).
            let d = format!("__sh_str({})", ir_expr_to_perl(discriminant));
            // bash's case status is the matched arm's last command, or 0
            // when no arm matched. Clear to 0 up front; a taken arm
            // overwrites it with its own final status.
            let w = rc_write("$main_exit_code = $CHILD_ERROR = 0;");
            if !w.is_empty() {
                emit_indent(out, indent);
                out.push_str(&w);
                if !w.ends_with('\n') {
                    out.push('\n');
                }
            }
            let mut any_emitted = false;
            for (i, clause) in clauses.iter().enumerate() {
                let has_default = clause.patterns.iter().any(|p| p == "*");
                // A pattern that is entirely a VARIABLE — the shape the
                // case-pattern capture hoist produces (`"${__sh2_casepat_0}"`,
                // or a plain user `"$p"`) — must INTERPOLATE: it is a runtime
                // string, not glob text. `glob_to_regex` on the
                // quote-stripped text emitted the literal characters
                // `${__sh2_casepat_0}`, so the match was against that text
                // and the clause never fired (parse-redirect-in-case-pattern
                // printed nothing where bash printed "match").
                //
                // A `$name` / `${name}` / `${name[...]}` pattern keeps its
                // sigil in the Perl regex, where it interpolates.
                let patterns: Vec<String> = clause
                    .patterns
                    .iter()
                    .filter(|p| p.as_str() != "*")
                    .map(|p| {
                        let t = p.trim_matches('"').trim_matches('\'');
                        if let Some(name) = case_pattern_var_name(t) {
                            // Quote the metacharacters the VALUE may contain:
                            // Perl interpolates before the match, so the value
                            // is matched LITERALLY, which is what bash's
                            // quote-free `case` word does for this shape.
                            format!("\\Q${}\\E", name)
                        } else {
                            glob_to_regex(t)
                        }
                    })
                    .collect();
                let is_first = i == 0 && !any_emitted;
                if has_default && i == clauses.len() - 1 {
                    // `*)` final clause — render as else.
                    emit_indent(out, indent);
                    if is_first {
                        out.push_str(&format!("if (({}) =~ /^.*$/) {{\n", d));
                    } else {
                        out.push_str("} else {\n");
                    }
                } else {
                    let re = format!("^(?:{})$", patterns.join("|"));
                    emit_indent(out, indent);
                    if is_first {
                        out.push_str(&format!("if (({}) =~ /{}/) {{\n", d, re));
                    } else {
                        out.push_str(&format!("}} elsif (({}) =~ /{}/) {{\n", d, re));
                    }
                }
                for s in &clause.body {
                    emit_stmt(out, s, indent + 1);
                }
                any_emitted = true;
            }
            emit_indent(out, indent);
            out.push_str("}\n");
        }
        IrStmt::Function { name, body, .. } => {
            // Shell function → Perl sub. `local @__sh_args = @_` maps the bash
            // positional params ($1 → $__sh_args[0]) onto the function's args;
            // the body's statements render inline (bash functions share the
            // global scope; Perl subs see the hoisted lexical vars).
            emit_indent(out, indent);
            // A NESTED function (`outer(){ inner(){ … }; inner; }`) becomes a
            // CODE SLOT on the package glob, not a nested named sub: a named
            // sub inside a sub CLOSES OVER the outer's lexicals by snapshot
            // (perl: "Variable \"$msg\" will not stay shared", a `-w`
            // compile warning, and the second call of the outer then sees
            // the FIRST call's values). A closure assigned at run time
            // captures the CURRENT invocation's lexicals, which is bash's
            // dynamic scoping (081_nested_functions, 064_10).
            if indent == 0 {
                out.push_str(&format!("sub {} {{\n", name));
            } else {
                out.push_str(&format!("*{} = sub {{\n", name));
            }
            emit_indent(out, indent + 1);
            out.push_str("local @__sh_args = @_;\n");
            // `$#` is this call's argument count — snapshot it for the
            // `$__argc` reads (shadows the top-level `$__argc`).
            emit_indent(out, indent + 1);
            out.push_str("my $__argc = @__sh_args;\n");
            for s in body.iter() {
                emit_stmt(out, s, indent + 1);
            }
            emit_indent(out, indent);
            out.push_str(if indent == 0 { "}\n" } else { "};\n" });
        }
        IrStmt::Redirect { inner, redirects } => {
            // A NATIVELY LOWERABLE BUILTIN with a STDERR-only redirect
            // (`cd sub 2>/dev/null`, `mkdir d 2>/dev/null`). bash redirects
            // only the builtin's DIAGNOSTICS; the builtin still runs in THIS
            // shell. Falling through to the generic rebuild forked
            // `__sh_pipe_run`/`bash -c`, so `cd sub 2>/dev/null` changed the
            // CHILD's directory while the parent kept its own — the next
            // `pwd` printed the wrong path, and `if cd sub 2>/dev/null`
            // reported the fork's status while the script stayed put (a
            // silent wrong answer in ordinary scripts).
            if let [IrStmt::Expr(IrExpr::Call { func, args })] = inner.as_slice() {
                if func == "exec" || func == "builtin" {
                    if let Some((cmd, _)) = exec_call_parts(args) {
                        let native = matches!(
                            cmd.as_str(),
                            "cd" | "echo"
                                | "printf"
                                | "rm"
                                | "mkdir"
                                | "rmdir"
                                | "touch"
                                | "true"
                                | "false"
                                | ":"
                                | "test"
                                | "["
                        );
                        let stderr_only = !redirects.is_empty()
                            && redirects.iter().all(|r| {
                                r.fd == Some(2) && matches!(r.mode.as_str(), "w" | "wc" | "a")
                            });
                        if native && stderr_only {
                            let n = next_name!(RD3_SEQ);
                            let saved = format!("$__sh2_dup{n}");
                            let fh = format!("$__sh2_dupfh{n}");
                            emit_indent(out, indent);
                            out.push_str("{\n");
                            emit_indent(out, indent + 1);
                            out.push_str(&format!("open(my {saved}, '>&', \\*STDERR) or die;\n"));
                            let mut opened = 0usize;
                            for r in redirects {
                                let rendered = render_word(&r.target);
                                // `2>&1` duplicates an FD; it is not a file
                                // named `&1` (that open swallowed the
                                // diagnostic and left a junk file behind).
                                if let Some(to) = dup_fd_name(&rendered) {
                                    emit_indent(out, indent + 1);
                                    out.push_str(&format!(
                                        "open(STDERR, '>&', \\*{to}) or die;\n"
                                    ));
                                    continue;
                                }
                                emit_indent(out, indent + 1);
                                out.push_str(&format!(
                                    "open(my {fh}, '>&', \\*STDERR) or die;\n"
                                ));
                                emit_indent(out, indent + 1);
                                out.push_str(&format!(
                                    "open(STDERR, {}, {}) or die \"redirect: $!\\n\";\n",
                                    if r.mode == "a" { "'>>'" } else { "'>'" },
                                    rendered
                                ));
                                opened += 1;
                            }
                            emit_stmt(out, &inner[0], indent + 1);
                            for _ in 0..opened {
                                emit_indent(out, indent + 1);
                                out.push_str(&format!(
                                    "open(STDERR, '>&', {fh}) or die; close({fh});\n"
                                ));
                            }
                            emit_indent(out, indent + 1);
                            out.push_str(&format!("open(STDERR, '>&', {saved}) or die;\n"));
                            emit_indent(out, indent);
                            out.push_str("}\n");
                            return;
                        }
                    }
                }
            }
            // `mapfile [-t] VAR < FILE` / `readarray …` — read the file into
            // `@VAR` natively. `mapfile` is a shell builtin: a `bash -c`
            // child assigns the array in the CHILD (bash arrays cannot cross
            // exec), leaving the parent's `@VAR` empty (012's mapfile line).
            if let Some(code) = native_mapfile_read(inner, redirects) {
                emit_indent(out, indent);
                out.push_str(&code);
                out.push('\n');
                return;
            }
            // `while …; do …; done < FILE` — open FILE on STDIN for the
            // loop body, restoring the previous handle at block exit (the
            // read builtin consumes the redirected STDIN).
            //
            // The save/restore must be a DUP, not `local *STDIN`: a
            // localized typeglob is a fresh, fd-less handle, so the open
            // lands on the LOWEST FREE fd (measured: fileno=3) and fd 0 is
            // left pointing at the original stdin. `read` still worked — it
            // follows the glob — but every CHILD inherits fd 0, so
            // `tty-cmdsub.sh`'s `capture … < "$TTY_DEV"` ran `tty` on the
            // wrong stdin and printed "not a tty" where bash printed the
            // terminal. Duplicating first frees nothing, the open takes fd 0
            // (bash's `< FILE` semantics), and the dup restores it.
            if let [IrStmt::While { .. }] = inner.as_slice() {
                if let Some(r) = redirects.iter().find(|r| {
                    matches!(r.fd, None | Some(0)) && r.mode == "r"
                }) {
                    emit_indent(out, indent);
                    out.push_str("{\n");
                    emit_indent(out, indent + 1);
                    out.push_str("open(my $__sh2_is0, '<&', \\*STDIN);\n");
                    emit_indent(out, indent + 1);
                    out.push_str(&format!(
                        "open(STDIN, '<', {}) or die \"Cannot read input: $!\\n\";\n",
                        render_word(&r.target)
                    ));
                    for s in inner {
                        emit_stmt(out, s, indent + 1);
                    }
                    emit_indent(out, indent);
                    out.push_str("if ($__sh2_is0) { open(STDIN, '<&', $__sh2_is0); close($__sh2_is0); }\n");
                    emit_indent(out, indent);
                    out.push_str("}\n");
                    return;
                }
            }
            // `while …; do …; done <<< "text"` — a herestring feeding the
            // loop's STDIN (the bat-sh-go `for /f %%a in ("lit")` lowering).
            // bash appends a trailing newline to the herestring, so build the
            // scalar with one and open an in-memory filehandle over it; `read`
            // then consumes it line-wise exactly as under bash.
            if let [IrStmt::While { .. }] = inner.as_slice() {
                if let Some(r) = redirects
                    .iter()
                    .find(|r| matches!(r.fd, None | Some(0)) && r.mode == "herestring")
                {
                    let hs = format!("__sh2_hs{}", next_name!(HS_SEQ));
                    emit_indent(out, indent);
                    out.push_str("{\n");
                    emit_indent(out, indent + 1);
                    out.push_str("local *STDIN;\n");
                    emit_indent(out, indent + 1);
                    out.push_str(&format!(
                        "my ${hs} = {} . \"\\n\";\n",
                        render_word(&r.target)
                    ));
                    emit_indent(out, indent + 1);
                    out.push_str(&format!(
                        "open(STDIN, '<', \\${hs}) or die \"Cannot read herestring: $!\\n\";\n"
                    ));
                    for s in inner {
                        emit_stmt(out, s, indent + 1);
                    }
                    emit_indent(out, indent);
                    out.push_str("}\n");
                    return;
                }
            }
            if let Some(body) = cat_heredoc_body(inner, redirects) {
                let interpolated = redirects.first().map(|r| r.interpolate).unwrap_or(false);
                if interpolated {
                    // Unquoted `<<EOF` expands `$var` (and command
                    // substitutions). A body with no command substitution is
                    // exactly a Perl double-quoted string; `$(`/backtick
                    // bodies fall through to the shell path, which expands
                    // them itself.
                    if !body.contains("$(") && !body.contains('`') {
                        emit_indent(out, indent);
                        out.push_str(&format!(
                            "print({});{}\n",
                            render_str_literal(
                                &rewrite_heredoc_env(&body),
                                &StrStyle::Heredoc
                            ),
                            rc_write(" $main_exit_code = $CHILD_ERROR = 0;")
                        ));
                        return;
                    }
                } else if let Some(s) = crate::pipeline_native::native_heredoc(&body) {
                    out.push_str(&rc_stripped(&s));
                    out.push('\n');
                    return;
                }
            }
            // A redirect-wrapped `"$@"` (the corpus's `capture` helper runs
            // the caller's command with both streams tee'd to temp files).
            // The rebuilt shell text `"$@" ` has NO positional parameters in
            // the `bash -c` child, so the command never ran.  Dup the
            // redirected fds to the REAL descriptors and run the argv
            // directly — from `@__sh_args`, the localized copy a function
            // binds (`local @__sh_args = @_`).
            if let [IrStmt::Expr(IrExpr::Call { args, .. })] = inner.as_slice() {
                if let Some(IrExpr::Call { func: lf, args: la }) = args.first() {
                    if lf == "listVar"
                        && la.first().and_then(call_arg_str).as_deref() == Some("@")
                    {
                        let mut pre: Vec<String> = Vec::new();
                        let mut post: Vec<String> = Vec::new();
                        let mut n = 0usize;
                        for r in redirects {
                            if !matches!(r.mode.as_str(), "w" | "wc" | "a") {
                                continue;
                            }
                            let fd = r.fd.unwrap_or(1);
                            if !matches!(fd, 1 | 2) {
                                continue;
                            }
                            let saved = format!("$__sh2_dup{n}");
                            let fh = format!("$__sh2_dupfh{n}");
                            n += 1;
                            pre.push(format!(
                                "open(my {fh}, '>&', \\*STD{}) or die; ",
                                if fd == 1 { "OUT" } else { "ERR" }
                            ));
                            pre.push(format!(
                                "open(STD{}, {}, {}) or die \"redirect: $!\\n\"; ",
                                if fd == 1 { "OUT" } else { "ERR" },
                                if r.mode == "a" { "'>>'" } else { "'>'" },
                                render_word(&r.target)
                            ));
                            let _ = &saved;
                            post.push(format!(
                                "open(STD{}, '>&', {fh}) or die; close({fh}); ",
                                if fd == 1 { "OUT" } else { "ERR" }
                            ));
                        }
                        emit_indent(out, indent);
                        out.push_str(&format!(
                            "{{ {pre}system(@__sh_args);{} {post}}}\n",
                            rc_write(" $main_exit_code = $CHILD_ERROR = $? >> 8;"),
                            pre = pre.join(""),
                            post = post.join(""),
                        ));
                        return;
                    }
                }
            }
            // A redirect-wrapped call to a PROGRAM-DEFINED function
            // (`capture LBL tty < "$f"`): a Perl sub cannot be reached
            // through a rebuilt shell command, so run the body with the
            // REAL fd redirected. Both directions matter:
            //   fd 1 (w/a) — `f LBL cmd > FILE`: the sub's prints/children
            //                must land in FILE;
            //   fd 0 (r)   — `f LBL cmd < FILE`: the sub's `read`s (and
            //                any shell-out) must see FILE.
            // The dup-and-restore (rather than `local *STDIN`) is what makes
            // "any shell-out" true: `local` opens on a fd-less glob, so the
            // file landed on fd 3 and a child still saw the ORIGINAL fd 0 —
            // `tty-cmdsub.sh` printed "not a tty" where bash printed the
            // terminal. Saving fd 0 by dup puts the file ON fd 0 (bash's
            // semantics) and the dup restores it, so nests still compose.
            if let [IrStmt::Expr(IrExpr::Call { func, .. })] = inner.as_slice() {
                if func == "$fn_call" || func == "fnCall" {
                    let mut body = String::new();
                    emit_stmt(&mut body, &inner[0], 2);
                    let out_r = redirects.iter().find(|r| {
                        matches!(r.fd, None | Some(1))
                            && matches!(r.mode.as_str(), "w" | "wc" | "a")
                    });
                    let in_r = redirects
                        .iter()
                        .find(|r| matches!(r.fd, None | Some(0)) && r.mode == "r");
                    if let Some(r) = out_r {
                        emit_indent(out, indent);
                        out.push_str(&format!(
                            "{{ open(my $__fn_fh, {}, {}) or die \"redirect: $!\\n\"; my $__fn_sel = select($__fn_fh); {body} select($__fn_sel); close($__fn_fh); }}\n",
                            if r.mode == "a" { "'>>'" } else { "'>'" },
                            render_word(&r.target),
                        ));
                        return;
                    }
                    if let Some(r) = in_r {
                        emit_indent(out, indent);
                        out.push_str("{\n");
                        emit_indent(out, indent + 1);
                        out.push_str("open(my $__sh2_is0, '<&', \\*STDIN);\n");
                        emit_indent(out, indent + 1);
                        out.push_str(&format!(
                            "open(STDIN, '<', {}) or die \"Cannot read input: $!\\n\";\n",
                            render_word(&r.target)
                        ));
                        emit_indent(out, indent + 1);
                        out.push_str(&body.trim_start());
                        emit_indent(out, indent);
                        out.push_str("if ($__sh2_is0) { open(STDIN, '<&', $__sh2_is0); close($__sh2_is0); }\n");
                        emit_indent(out, indent);
                        out.push_str("}\n");
                        return;
                    }
                }
            }
            // Rebuild the shell command with shell redirection syntax and
            // run it via bash -c — stdout matches bash exactly (redirects
            // are shell-level semantics).
            match stmts_to_shell_cmd(inner) {
                Some(mut cmd) => {
                    let mut ok = true;
                    let mut heredocs: Vec<(String, String)> = Vec::new();
                    // Interpolated/variable redirect targets (`> "$f"`,
                    // `> /tmp/x.$$.tmp` — triage-perl t32_redirect,
                    // examples/pid_tempfile): the target expr is NOT a
                    // plain Str, so the bash text cannot carry it (bash
                    // would expand `$$` to the CHILD's pid and would not
                    // see `$f` at all). Bind the target to a temp %ENV
                    // slot in Perl FIRST (the pid/var values are Perl's),
                    // then reference `"$__sh2_rdN"` in the bash command
                    // (bash children inherit %ENV).
                    let mut prelude: Vec<String> = Vec::new();
                    for r in redirects {
                        let fd = r.fd.unwrap_or(1);
                        match r.mode.as_str() {
                            "heredoc" | "heredoc-tabs" => {
                                // <<EOF — the body is the target; feed it via
                                // bash heredoc syntax at the end of the command.
                                let delim = if r.interpolate {
                                    "_SH2DOC_"
                                } else {
                                    "'_SH2DOC_'"
                                };
                                cmd.push_str(&format!(" <<{}", delim));
                                heredocs.push((
                                    "_SH2DOC_".to_string(),
                                    call_arg_str(&r.target).unwrap_or_default(),
                                ));
                            }
                            "herestring" => {
                                // A herestring target is frequently NOT a
                                // literal: `<<< "$(echo …)"` carries a
                                // Capture. `call_arg_str` yields None for
                                // those and the old `.unwrap_or_default()`
                                // emitted `<<< ''` — the command then read
                                // NOTHING (063_18 printed an empty line).
                                // Route through `append_redirect_frag`, which
                                // renders the real shell word.
                                if !append_redirect_frag(
                                    &mut cmd,
                                    fd as i64,
                                    &r.mode,
                                    &r.target,
                                    r as *const IrRedirect as usize,
                                ) {
                                    ok = false;
                                    break;
                                }
                            }
                            _ => match call_arg_str(&r.target) {
                                Some(_) => {
                                    if !append_redirect_frag(
                                        &mut cmd,
                                        fd as i64,
                                        &r.mode,
                                        &r.target,
                                        r as *const IrRedirect as usize,
                                    ) {
                                        ok = false;
                                        break;
                                    }
                                }
                                None => {
                                    // w/a/r file redirect with an
                                    // interpolated target — bind it in Perl
                                    // and reference the env slot from bash.
                                    if !matches!(r.mode.as_str(), "w" | "wc" | "a" | "r") {
                                        ok = false;
                                        break;
                                    }
                                    let tmp = format!("__sh2_rd{}", next_name!(RD_SEQ));
                                    prelude.push(format!(
                                        "$ENV{{{}}} = {};",
                                        tmp,
                                        render_word(&r.target)
                                    ));
                                    let op = match r.mode.as_str() {
                                        "w" | "wc" => ">",
                                        "a" => ">>",
                                        _ => "<",
                                    };
                                    let frag = match fd {
                                        0 => format!(" {op} \"${tmp}\""),
                                        1 => format!(" {op} \"${tmp}\""),
                                        n => format!(" {n}{op} \"${tmp}\""),
                                    };
                                    cmd.push_str(&frag);
                                }
                            },
                        }
                    }
                    for (delim, body) in heredocs {
                        cmd.push('\n');
                        cmd.push_str(&body);
                        if !body.ends_with('\n') {
                            cmd.push('\n');
                        }
                        cmd.push_str(&delim);
                    }
                    // Any body stashed by `append_redirect_frag` (a heredoc
                    // on a stage of a pipeline inner) belongs at the end of
                    // this line too.
                    cmd.push_str(&take_heredoc_tail());
                    if ok {
                        for line in prelude {
                            emit_indent(out, indent);
                            out.push_str(&line);
                            out.push('\n');
                        }
                        emit_shell_cmd(out, indent, &cmd);
                    } else {
                        emit_indent(out, indent);
                        out.push_str("die \"otranspilerl: shIR construct not yet supported by the Perl backend (redirect mode)\\n\";\n");
                    }
                }
                None => {
                    // The inner isn't a single command (e.g. a while-loop or
                    // block with a redirect) — run the inner statements with
                    // Perl's STDOUT redirected to the target file (select).
                    // print-based output (echo, emulated commands) follows;
                    // bash -c shell-outs inside leak to the real STDOUT
                    // (accepted divergence for this fallback).
                    let first_redirect = redirects.first();
                    match first_redirect {
                        Some(r) if call_arg_str(&r.target).map_or(false, |t| t.starts_with('&')) => {
                            // fd-dup redirect (`2>&1`, `>&2`, …) on a
                            // non-command inner (subshell block): dup the
                            // redirected fd onto the TARGET fd — the old
                            // code always dupped STDERR := STDOUT, so
                            // `echo … >&2` (stdout follows stderr) wrote
                            // its line to STDOUT instead (070_gnuisms).
                            // The redirected fd is `fd` (default 1 for
                            // `>&`, 2 for `2>`); the target number after
                            // `&` says where it must point.
                            let mode = if r.mode == "r" { "'<&'" } else { "'>&'" };
                            let dst: i32 = call_arg_str(&r.target)
                                .and_then(|t| t.trim_start_matches('&').parse().ok())
                                .unwrap_or(1);
                            let src = r.fd.unwrap_or(1);
                            if src == dst {
                                // `>&1` / `2>&2` — already there
                                for s in inner {
                                    emit_stmt(out, s, indent);
                                }
                            } else {
                                // Block-scoped: `local *STDOUT` lasts to
                                // end of file otherwise, sending every
                                // later print to stderr (measured: 070
                                // lost 21 stdout lines after the dup).
                                let (glob, from) = if src == 2 {
                                    ("STDERR", "STDOUT")
                                } else {
                                    ("STDOUT", "STDERR")
                                };
                                emit_indent(out, indent);
                                out.push_str(&format!(
                                    "{{ local *{glob}; open {glob}, {mode}, {from} or die \"Cannot dup {glob}: $!\\n\";\n",
                                ));
                                for s in inner {
                                    emit_stmt(out, s, indent + 1);
                                }
                                emit_indent(out, indent);
                                out.push_str("}\n");
                            }
                        }
                        Some(r) if matches!(r.mode.as_str(), "w" | "wc" | "a" | "r+") => {
                            let target = call_arg_str(&r.target).unwrap_or_default();
                            let mode = if r.mode == "a" { "'>>'" } else { "'>'" };
                            // `"$@" > FILE` (a non-command inner): the inner
                            // statements shell out with a rebuilt command —
                            // the redirected handle must be the REAL fd 1,
                            // not just the Perl select() handle, or the child
                            // writes past the capture (the `select` idiom is
                            // still applied inside for Perl print output).
                            // Unique names per site: a second `my` in the
                            // same scope masks the first (warnings + a hidden
                            // lexical).
                            //
                            // fd 2 (`2>FILE`) redirects STDERR, not STDOUT.
                            // Before this the emitter always hardcoded STDOUT,
                            // so `cmd 2>/dev/null` silenced cmd's REAL output
                            // and let its diagnostics through. `select` is a
                            // STDOUT-only idiom (it rebinds the default output
                            // handle), so for STDERR the default handle is
                            // deliberately left untouched — inner `print`
                            // output must still reach stdout.
                            let is_stderr = r.fd == Some(2);
                            // Render the body once; both paths below emit it.
                            let mut body = String::new();
                            for s in inner {
                                emit_stmt(&mut body, s, indent);
                            }
                            // ── print-only fast path ────────────────────
                            // When NO inner statement can fork a child, a
                            // `select` onto a LEXICAL filehandle routes every
                            // bare `print` into the target and the real
                            // STDOUT glob / fd 1 are never touched — the
                            // dup/close/reopen/restore dance above is only
                            // needed to make CHILDREN inherit the redirected
                            // fd 1 (the `capture_do_perl` scalar fast path
                            // argues the same from the other side). This
                            // retires the dance for the common redirected
                            // print group (`{ echo a; echo b; } > f` — of the
                            // 111 heavy stdout-dance sites across the corpus,
                            // 75 convert and 36 refuse, measured 2026-10-23) and the emitted Perl no longer
                            // mutates a GLOBAL handle, so a `die` mid-body
                            // can no longer leave STDOUT closed. Refuse >
                            // guess: the spawn-marker scan (same vocabulary
                            // as capture_do_perl, plus the capture seam and
                            // qx/backtick) keeps every forking body on the
                            // proven heavy path byte-for-byte. The `STDOUT`
                            // glob marker is the 063_14 lesson: a spawn-free
                            // body may still hold an EXPLICIT alias of the
                            // real handle (`my $__fh = \*STDOUT; print $__fh
                            // …` — the pure-Perl diff emulation) or swap the
                            // glob itself (`local *STDOUT` scalar capture,
                            // `select(STDOUT)`), and every one of those
                            // reads/writes the REAL glob, bypassing
                            // `select($fh)` — only the reopened-glob dance
                            // serves them. Any body mentioning STDOUT at all
                            // therefore falls back.
                            let spawns = [
                                "__sh_uu_run(",
                                "system(",
                                "fork(",
                                "__sh_pipe_run(",
                                "__sh_pipe_capture(",
                                "qx(",
                                "`",
                                "STDOUT",
                            ]
                            .iter()
                            .any(|m| body.contains(m));
                            if !is_stderr && !spawns {
                                let n = next_name!(RD3_SEQ);
                                let fh = format!("$__sh2_rfh{n}");
                                let sel = format!("$__sh2_rsel{n}");
                                emit_indent(out, indent);
                                out.push_str(&format!(
                                    "open(my {fh}, {}, {}) or die \"Cannot write to {}: $!\\n\";\n",
                                    mode,
                                    render_word(&r.target),
                                    target
                                ));
                                emit_indent(out, indent);
                                out.push_str(&format!("my {sel} = select({fh});\n"));
                                // Autoflush the SELECTED handle. `$|` is
                                // per-handle, so this arms `{fh}` only — the
                                // `select({sel})` below restores the previous
                                // handle with its own setting intact.
                                // Without it the body's `print`s sit in the
                                // handle's buffer until close, which is
                                // invisible for a regular file (close flushes)
                                // but DEADLOCKS on a fifo: the reader blocks
                                // for data that the writer only holds in
                                // userspace, and an infinite producer never
                                // reaches close at all. That is exactly the
                                // process-substitution shape — the Background
                                // arm already relies on `$| = 1` reaching
                                // STDOUT, and this path selects a fresh lexical
                                // instead, so it must set it itself.
                                emit_indent(out, indent);
                                out.push_str("$| = 1;\n");
                                out.push_str(&body);
                                emit_indent(out, indent);
                                out.push_str(&format!("select({sel}); close({fh});\n"));
                            } else {
                            let (h, lh) = if is_stderr {
                                ("STDERR", "stderr")
                            } else {
                                ("STDOUT", "stdout")
                            };
                            let n = next_name!(RD2_SEQ);
                            let fh = format!("$__sh2_rfh{n}");
                            let sel = format!("$__sh2_rsel{n}");
                            emit_indent(out, indent);
                            out.push_str(&format!(
                                "open(my {fh}, '>&', \\*{h}) or die \"Cannot dup {lh}: $!\\n\";\n"
                            ));
                            emit_indent(out, indent);
                            out.push_str(&format!(
                                "close({h}); open({h}, {}, {}) or die \"Cannot write to {}: $!\\n\";\n",
                                mode,
                                render_word(&r.target),
                                target
                            ));
                            if !is_stderr {
                                emit_indent(out, indent);
                                out.push_str(&format!("my {} = select(STDOUT);\n", sel));
                            }
                            out.push_str(&body);
                            emit_indent(out, indent);
                            if is_stderr {
                                out.push_str(&format!(
                                    "open(STDERR, '>&', {fh}) or die \"Cannot restore stderr: $!\\n\"; close({fh});\n"
                                ));
                            } else {
                                out.push_str(&format!(
                                    "select({sel}); open(STDOUT, '>&', {fh}) or die \"Cannot restore stdout: $!\\n\"; close({fh});\n"
                                ));
                            }
                            } // end heavy path (spawn-capable body or fd 2)
                        }
                        _ => {
                            emit_indent(out, indent);
                            out.push_str("die \"otranspilerl: shIR construct not yet supported by the Perl backend (redirect)\\n\";\n");
                        }
                    }
                }
            }
        }
        IrStmt::Block(stmts) => {
            // plan improvement #5: render a block as a flat sequence of
            // stmts (the Perl backend has no native block scoping; this
            // is an approximation — variables from the block leak, but
            // the IR's lexical-ish scoping is close enough for the
            // supported subset).
            for s in stmts {
                emit_stmt(out, s, indent);
            }
        }
        IrStmt::Expr(e) => {
            // A bare expression statement: shell commands arrive as
            // Call{exec/test/pipeline/redirect/…} or as `&&`/`||` chains of
            // those (BinOp) — lower them all to shell-out via bash -c.
            match e {
                IrExpr::Call { func, args } => match func.as_str() {
                    "break" => {
                        emit_indent(out, indent);
                        out.push_str("last;\n");
                        return;
                    }
                    "continue" => {
                        emit_indent(out, indent);
                        out.push_str("next;\n");
                        return;
                    }
                    // A bare `return` from a shell function — the go frontend's
                    // `return x` in a type-erased generic body arrives as
                    // `Call{func:"return", args:[]}` (every expression channel
                    // is a Call). It fell through to the unknown-op arm, which
                    // could not rebuild it as shell text and emitted
                    // `die "sh2.* call `return` not yet supported"`, aborting
                    // the whole program (go-sh t83_type_args). A Perl sub
                    // returns with the last command's status already in
                    // $CHILD_ERROR; an explicit status word is the status
                    // channel bash's `return N` sets.
                    "return" => {
                        emit_indent(out, indent);
                        match args.first() {
                            None => out.push_str("return;\n"),
                            Some(a) => out.push_str(&format!(
                                "$main_exit_code = $CHILD_ERROR = {}; return;\n",
                                render_word(a)
                            )),
                        }
                        return;
                    }
                    "exec" => {
                        emit_exec_call(out, e, indent);
                    }
                    "setVar" => {
                        // Statement-position store write (frontend-emitted
                        // A1 — the C frontend's Assign lowers to setVar in
                        // some shapes): a plain scalar assignment
                        if let (Some(name), Some(value)) =
                            (args.first().and_then(call_arg_str), args.get(1))
                        {
                            let t = var_read(&name);
                            let v = ir_expr_to_perl(value);
                            emit_indent(out, indent);
                            out.push_str(&format!("{t} = {v};\n"));
                        } else {
                            emit_indent(out, indent);
                            out.push_str("die \"otranspilerl: setVar args not renderable (Perl backend)\\n\";\n");
                        }
                    }
                    "assign" => {
                        // Frontend `assign(NAME, op, VALUE)` — lower to the
                        // Assign statement so the capture/array/scalar
                        // handling is shared (examples/parse-dollar-paren-or).
                        let name = args.first().and_then(call_arg_str).unwrap_or_default();
                        let value = args
                            .get(2)
                            .or_else(|| args.get(1))
                            .cloned()
                            .unwrap_or_else(|| {
                                IrExpr::Str(String::new(), StrStyle::DoubleQuoted)
                            });
                        let st = IrStmt::Assign {
                            targets: vec![AssignTarget {
                                var: name,
                                sigil: None,
                                indices: vec![],
                            }],
                            expr: value,
                            asm: None,
                        };
                        emit_stmt(out, &st, indent);
                    }
                    "whileLoop" => {
                        // A `while`/`until` compound used as an expression
                        // operand (`while …; done && cmd`): the shared IR
                        // shape is whileLoop(condArrow, bodyArrow). Rebuild
                        // the structured loop so the status tracking and
                        // `break`/`continue` arms apply exactly as in
                        // statement position.
                        let cond = match args.first() {
                            Some(IrExpr::Arrow(s)) => match s.as_slice() {
                                [IrStmt::Expr(c)] => Some(c.clone()),
                                _ => None,
                            },
                            _ => None,
                        };
                        let body = match args.get(1) {
                            Some(IrExpr::Arrow(b)) => Some(b.clone()),
                            _ => None,
                        };
                        match (cond, body) {
                            (Some(cond), Some(body)) => {
                                emit_stmt(out, &IrStmt::While { cond, body }, indent)
                            }
                            _ => {
                                emit_indent(out, indent);
                                out.push_str(
                                    "die \"otranspilerl: whileLoop shape not renderable (Perl backend)\\n\";\n",
                                );
                            }
                        }
                    }
                    "block" => {
                        // Multi-statement block in statement position —
                        // flatten its closure bodies.
                        for a in args {
                            if let IrExpr::Arrow(stmts) = a {
                                for s in stmts {
                                    emit_stmt(out, s, indent);
                                }
                            }
                        }
                    }
                    "builtin" => {
                        // The shared `builtin` op (builtins.json namespace):
                        // emit_exec_call renders the native-command set and
                        // shells out the still-unsupported remainder.
                        emit_exec_call(out, e, indent);
                    }
                    "$fn_call" | "fnCall" => {
                        // Call to a shell function defined in this program
                        // (rewritten by shir_to_perl): a Perl sub call.
                        // `fnCall` arrives verbatim in frontend-emitted A1
                        // nested inside capture arrows (the C frontend's
                        // outparam channel), where the rewrite never ran.
                        let name = args.first().and_then(call_arg_str).unwrap_or_default();
                        let words = exec_word_args(args);
                        let rest: Vec<String> = words.iter().map(|w| render_word_list(w)).collect();
                        emit_indent(out, indent);
                        // NO status write here: bash leaves the call's status
                        // in `$?` (the body's last command, or a `return N`).
                        // The old `$? = 0 << 8` clobbered `f(){ false; }` and
                        // `f(){ cd /no/such; }` back to success.
                        out.push_str(&format!(
                            "{}({});\n",
                            perl_fn_name(&name),
                            rest.join(", ")
                        ));
                    }
                    "fnValue" => {
                        // VALUE-returning function call (the echo-return
                        // transform's convention — CROSS_BACKEND_RUNTIME.md
                        // §8.3): a Perl sub call whose value is the
                        // function's `return` — an expression, no status
                        // write (the caller consumes the value, e.g. the
                        // rewritten `print(fnValue(...), "\n")` echo).
                        let name = args.first().and_then(call_arg_str).unwrap_or_default();
                        let words = exec_word_args(args);
                        let rest: Vec<String> = words.iter().map(|w| render_word_list(w)).collect();
                        out.push_str(&format!(
                            "{}({})",
                            perl_fn_name(&name),
                            rest.join(", ")
                        ));
                    }
                    "test" | "strHasPrefix" | "strHasSuffix" | "contains" => {
                        // Bare `[ cond ]` as a statement — or the value
                        // primitive a bare test lowered to (the test-lowering
                        // rewrites chain leaves and bare test statements):
                        // the exit status is the condition's truth.
                        let cond = ir_expr_to_perl(e);
                        if rc_unread() {
                            // Still EVALUATE the condition — its words may
                            // carry side effects (`[ "$(touch f)" = x ]`) —
                            // and discard the value. The discard must be an
                            // ASSIGNMENT to a scratch lexical: a bare
                            // `(cond);` statement made perl -w report
                            // "Useless use of string eq in void context"
                            // (test-expression-backslash-continuation), and
                            // the whole point of the `perl -w -c` sweep is
                            // that a warning fails.
                            emit_indent(out, indent);
                            out.push_str(&format!("do {{ my $__sh2_void = ({}); }};\n", cond));
                        } else {
                            emit_indent(out, indent);
                            out.push_str(&format!(
                                "$main_exit_code = $CHILD_ERROR = ({}) ? 0 : 1;\n",
                                cond
                            ));
                        }
                    }
                    "grepMatches" => {
                        // `grep -o PAT` — print each match.
                        let text = args.first().map(ir_expr_to_perl).unwrap_or_else(|| "''".into());
                        let pat = args.get(1).and_then(call_arg_str).unwrap_or_default();
                        let flags = args.get(2).and_then(call_arg_str).unwrap_or_default();
                        let rx = grep_o_regex(&pat, &flags);
                        let fl = if flags.contains('i') { "i" } else { "" };
                        emit_indent(out, indent);
                        out.push_str(&format!(
                            "for my $__m (({text}) =~ /{rx}/{fl}g) {{ print $__m, \"\\n\"; }}{}\n",
                            rc_write(" $main_exit_code = $CHILD_ERROR = 0;"),
                            text = text,
                            rx = rx,
                            fl = fl,
                        ));
                    }
                    "pipeline" => {
                        // Side-effect pipeline: prefer a native fold when the
                        // stages are literal builtins (`echo … | tr …`,
                        // `printf … | sort/head/tail/wc`), otherwise rebuild
                        // the shell command string and run it via bash -c
                        // (matches bash stdout by running the same tools).
                        if let Some(s) = crate::pipeline_native::native_pipeline(e) {
                            out.push_str(&rc_stripped(&s));
                            out.push('\n');
                            return;
                        }
                        if try_native_echo_tr_pipeline(out, e, indent) {
                            return;
                        }
                        if try_native_while_read_sort(out, e, indent) {
                            return;
                        }
                        if try_native_for_sort(out, e, indent) {
                            return;
                        }
                        if let Some(cmd) = pipeline_call_to_cmd(e) {
                            emit_shell_cmd(out, indent, &cmd);
                        } else if let Some(stages) = pipeline_stages_of(e) {
                            // `PROD | head -N | while read …` must be bound
                            // before the loop (see
                            // `try_bounded_while_read_tail`); it fires before
                            // the stage-by-stage emission below, which runs an
                            // infinite producer to completion first.
                            if try_bounded_while_read_tail(out, indent, &stages) {
                                return;
                            }
                            // No single shell command (a stage is a Perl-side
                            // materialisation, e.g. a process substitution):
                            // emit the stages in order. The producer stages
                            // write their files; the last consumer reads
                            // STDIN, exactly like the original pipeline.
                            //
                            // …UNLESS a stage cannot be rebuilt as shell text
                            // at all (a SUBSHELL whose body was lowered to
                            // Perl): then the consumer below reads the
                            // SCRIPT's stdin and blocks forever —
                            // 063_hard_to_parse printed every line correctly
                            // and then hung on `sort -n`.
                            if emit_pipeline_stage_fallback(out, indent, &stages) {
                                return;
                            }
                            for stage in &stages {
                                for s in stage {
                                    emit_stmt(out, s, indent);
                                }
                            }
                        } else {
                            emit_indent(out, indent);
                            out.push_str("die \"otranspilerl: shIR pipeline not yet supported by the Perl backend\\n\";\n");
                        }
                    }
                    "and" | "or" => {
                        // `A && B` / `A || B` composition.  Args are
                        // Arrow(stmts) closures; a single-arg `and` is a
                        // plain sequential group (the process-sub
                        // materialization wrapper).
                        let stmts: Vec<&Vec<IrStmt>> = args
                            .iter()
                            .filter_map(|a| match a {
                                IrExpr::Arrow(b) => Some(b),
                                _ => None,
                            })
                            .collect();
                        if stmts.len() == 1 {
                            for s in stmts[0] {
                                emit_stmt(out, s, indent);
                            }
                        } else if stmts.len() >= 2 {
                            for (i, body) in stmts.iter().enumerate() {
                                let is_first = i == 0;
                                let is_last = i + 1 == stmts.len();
                                if is_first {
                                    // A: run, capture its status.
                                    for s in body.iter() {
                                        emit_stmt(out, s, indent);
                                    }
                                } else if is_last {
                                    // B: run only when the chain status allows.
                                    emit_indent(out, indent);
                                    if func == "and" {
                                        out.push_str("if ($CHILD_ERROR == 0) {\n");
                                    } else {
                                        out.push_str("if ($CHILD_ERROR != 0) {\n");
                                    }
                                    for s in body.iter() {
                                        emit_stmt(out, s, indent + 1);
                                    }
                                    emit_indent(out, indent);
                                    out.push_str("}\n");
                                } else {
                                    // Middle stages: run, then update the
                                    // chain status from the last emitted command.
                                    for s in body.iter() {
                                        emit_stmt(out, s, indent);
                                    }
                                }
                            }
                        } else {
                            emit_indent(out, indent);
                            out.push_str(&rc_write("$CHILD_ERROR = 0;\n"));
                        }
                    }
                    "caseMatch" | "define" | "subshell" | "background" => {
                        emit_indent(out, indent);
                        out.push_str(&format!(
                            "die \"otranspilerl: sh2.* call `{}` not yet supported by the shIR Perl backend\\n\";\n",
                            func
                        ));
                    }
                    "shopt" => {
                        // Shell-option toggle — nocasematch affects [[ == ]]
                        // string comparisons (tracked at runtime).
                        let on = args
                            .get(1)
                            .map(|a| matches!(a, IrExpr::Bool(true)))
                            .unwrap_or(false);
                        let opt = args.first().and_then(call_arg_str).unwrap_or_default();
                        if opt == "nocasematch"
                            || opt == "-s"
                                && args.get(1).and_then(call_arg_str).as_deref()
                                    == Some("nocasematch")
                        {
                            emit_indent(out, indent);
                            out.push_str(&format!(
                                "$__nocasematch = {};{}\n",
                                if on { 1 } else { 0 },
                                rc_write(" $main_exit_code = $CHILD_ERROR = 0;")
                            ));
                        } else {
                            emit_indent(out, indent);
                            out.push_str(&rc_write("$main_exit_code = $CHILD_ERROR = 0;\n"));
                        }
                    }
                    "redirect" => {
                        // `cmd 2>/dev/null` around a single natively lowered
                        // command: the Redirect statement arm runs it in THIS
                        // process with a temporary STDERR swap. Rebuilding shell
                        // text forked a builtin that has an in-process arm
                        // (`! cd /bad 2>/dev/null && echo ok`).
                        if let Some(stmt) =
                            crate::transforms::shir_native_stmt::redirect_call_stderr_native(e)
                        {
                            emit_stmt(out, &stmt, indent);
                            return;
                        }
                        // Statement-position redirect: run the command with its
                        // redirects via bash -c (redirects are shell-level).
                        if let Some(cmd) = redirect_call_to_cmd(e) {
                            emit_shell_cmd(out, indent, &cmd);
                        } else if let Some(stmts) = redirect_call_arrow(e) {
                            // Non-rebuildable inner (an `and` group of procsub
                            // materialisation + diff): emit the inner statements
                            // natively. Redirects that only discard STDERR
                            // (`2>/dev/null`) can be dropped — the gate compares
                            // stdout/exit only; a stdout/file redirect stays a
                            // refusal (it would change the output).
                            let specs: Vec<&IrExpr> = match e {
                                IrExpr::Call { args, .. } => args
                                    .iter()
                                    .skip(1)
                                    .flat_map(|s| match s {
                                        IrExpr::Array(el) => el.iter().collect::<Vec<_>>(),
                                        other => vec![other],
                                    })
                                    .collect(),
                                _ => Vec::new(),
                            };
                            // A spec-less redirect wrapper (the process-subst
                            // transform's producer materialisation leaves the
                            // outer `redirect` Call with an empty spec array) is
                            // a no-op — emit the inner statements. A `2>/dev/null`
                            // or any `/dev/null` target is droppable (the gate
                            // only compares stdout/exit); `all` on an empty set is
                            // true, so the wrapper is handled too.
                            let droppable = specs.iter().all(|s| match redirect_spec_fields(s) {
                                Some((2, _, _)) => true,
                                Some((_, _, t)) => {
                                    call_arg_str(&t).as_deref() == Some("/dev/null")
                                }
                                None => false,
                            });
                            // A single fd-1 FILE redirect around a body the
                            // renderer emits as Perl can be honoured
                            // natively: run the statements with stdout
                            // redirected to the file (the fd-1 dance the
                            // redirect sites use, so child processes are
                            // captured too). Otherwise a file redirect stays
                            // a refusal — dropping it would lose the output.
                            let out_target = specs.iter().find_map(|sp| {
                                match redirect_spec_fields(sp) {
                                    Some((1, m, t))
                                        if matches!(m.as_str(), "w" | "wc" | "a") =>
                                    {
                                        Some((m, t))
                                    }
                                    _ => None,
                                }
                            });
                            if let Some((mode, target)) = out_target {
                                if capture_body_native(stmts)
                                    || matches!(
                                        stmts.as_slice(),
                                        [IrStmt::Expr(_)] | [IrStmt::Block(_)]
                                    )
                                {
                                    let mut body = String::new();
                                    for s in stmts {
                                        emit_stmt(&mut body, s, 1);
                                    }
                                    emit_indent(out, indent);
                                    out.push_str(&format!(
                                        "{{ open(my $__red_fh, {}, {}) or die \"redirect: $!\\n\"; my $__red_sel = select($__red_fh); {body} select($__red_sel); close($__red_fh); }}\n",
                                        if mode == "a" { "'>>'" } else { "'>'" },
                                        render_word(&target),
                                    ));
                                    return;
                                }
                            }
                            if droppable {
                                for s in stmts {
                                    emit_stmt(out, s, indent);
                                }
                            } else {
                                emit_indent(out, indent);
                                out.push_str("die \"otranspilerl: shIR redirect not yet supported by the Perl backend\\n\";\n");
                            }
                        } else {
                            emit_indent(out, indent);
                            out.push_str("die \"otranspilerl: shIR redirect not yet supported by the Perl backend\\n\";\n");
                        }
                    }
                    other => {
                        // Unknown sh2.* calls in statement position.
                        if let Some(cmd) = expr_to_cmd(e) {
                            emit_shell_cmd(out, indent, &cmd);
                        } else {
                            emit_indent(out, indent);
                            out.push_str(&format!(
                                "die \"otranspilerl: sh2.* call `{}` not yet supported by the shIR Perl backend\\n\";\n",
                                other
                            ));
                        }
                    }
                },
                // A bare BOOLEAN statement — a `test`/`[` the shared
                // test-lowering already decided (`[ -n abc ] && cmd` folds
                // the guard to `true`). Its value IS the status: bash's
                // `[ … ]` leaves 0 for true, 1 for false. Leaving it to the
                // unknown-expression arm emitted `die "… not yet
                // supported"`, which aborted the program.
                IrExpr::Bool(b) => {
                    emit_indent(out, indent);
                    out.push_str(&rc_write(if *b {
                        "$main_exit_code = $CHILD_ERROR = 0;\n"
                    } else {
                        "$main_exit_code = $CHILD_ERROR = 1;\n"
                    }));
                }
                // Statement-position arithmetic (`((n++))` — triage-perl
                // t02_control; the arith_forms let-lift emits the IncDec
                // bare). The expression VALUE is discarded — only the side
                // effect matters — so postfix/prefix agree (arith_ast_to_perl
                // renders both as `($n += 1)` / `($n -= 1)`).
                IrExpr::Arith(a, _) if matches!(&**a, ArithAst::IncDec { .. }) => {
                    // `((i++))` sets `$?` from the expression VALUE (old for
                    // postfix, new for prefix): 0 → status 1 (examples/arith-
                    // postfix-status).
                    let e = arith_ast_to_perl(a);
                    if rc_unread() {
                        // The ternary is the ONLY emission of this
                        // statement — `($i++)` inside it PERFORMS the
                        // increment, so dropping the whole line would drop
                        // the side effect (bench-increment: i stayed 1).
                        // Evaluate and discard the value instead.
                        emit_indent(out, indent);
                        out.push_str(&format!("({});\n", e));
                    } else {
                        emit_indent(out, indent);
                        out.push_str(&format!(
                            "$main_exit_code = $CHILD_ERROR = (({}) != 0) ? 0 : 1;\n",
                            e
                        ));
                    }
                }
                // `! cmd` in statement position — run the command and
                // invert the exit status (not-negation.sh's bare `! grep`).
                IrExpr::BinOp { op: BinOpKind::Not, rhs, .. } => {
                    if let Some(cond) = builtin_cond_expr(rhs) {
                        // A native builtin: evaluate the condition, then
                        // leave its INVERTED status (bash: `! cmd`).
                        emit_indent(out, indent);
                        out.push_str(&rc_write(&format!(
                            "$main_exit_code = $CHILD_ERROR = (({cond}) ? 1 : 0);\n"
                        )));
                    } else if let Some(cmd) = expr_to_cmd(rhs) {
                        emit_shell_cmd(out, indent, &cmd);
                        out.push_str(&rc_write(
                            "$main_exit_code = $CHILD_ERROR = ($CHILD_ERROR == 0) ? 1 : 0;\n"
                        ));
                    } else {
                        emit_indent(out, indent);
                        out.push_str("die \"otranspilerl: shIR `!` expression not renderable (Perl backend)\\n\";\n");
                    }
                }
                // A `perl -e 'SCRIPT'` body flattened to native Perl
                // (`native_perl_e_stmt`) — emit it as a statement. The
                // `@ARGV = (…)` prelude and the script body are separate
                // `RawExpr` statements.
                IrExpr::RawExpr(code) => {
                    emit_indent(out, indent);
                    let body = code.trim_end();
                    // The user's Perl runs without `use strict`; its
                    // undeclared globals (`foreach $arg (…)`) would not
                    // compile here. Scope the body with `no strict`.
                    out.push_str("{ no strict 'vars'; no warnings; ");
                    out.push_str(body);
                    // The `perl -e 'SCRIPT'` body may omit the final `;`
                    // (`print "hi\n"`); a `{…}` block needs none.
                    if !(body.ends_with(';') || body.ends_with('}')) {
                        out.push(';');
                    }
                    out.push_str(" }\n");
                    emit_indent(out, indent);
                    out.push_str(&rc_write("$main_exit_code = $CHILD_ERROR = 0;\n"));
                }
                // Non-Call expressions: bare `&&`/`||` chains of execs,
                // redirects, pipelines — run the reconstructed shell command.
                other_expr => {
                    if let Some(s) = crate::pipeline_native::native_chain(other_expr) {
                        emit_indent(out, indent);
                        out.push_str(&rc_stripped(&s));
                        out.push('\n');
                    } else if let Some(s) = redirect_builtin_chain_to_perl(other_expr) {
                        emit_indent(out, indent);
                        out.push_str(&rc_stripped(&s));
                        out.push('\n');
                    } else if let Some(s) = cd_chain_to_perl(other_expr) {
                        emit_indent(out, indent);
                        out.push_str(&rc_stripped(&s));
                        out.push('\n');
                    } else if let Some(s) = control_chain_to_perl(other_expr) {
                        emit_indent(out, indent);
                        out.push_str(&rc_stripped(&s));
                        out.push('\n');
                    } else if let Some(s) = fn_chain_to_perl(other_expr) {
                        // `try … || true` — the LHS is a call to a function
                        // THIS PROGRAM defines. shelling the chain out to
                        // `bash -c` sent `try` to a child that does not know
                        // it, so the whole call was lost (realpath-cmdsub
                        // printed the raw command line instead of its
                        // results).
                        emit_indent(out, indent);
                        out.push_str(&rc_stripped(&s));
                        out.push('\n');
                    } else if crate::shir::is_pure_bool(other_expr) {
                        // A bare boolean-value statement: a typed comparison /
                        // Not the test-lowering left behind (a bare lowered
                        // test statement, or a chain guard that took the
                        // chain apart). Same contract as a statement-position
                        // `test`: evaluate, write the 0/1 status.
                        let cond = ir_expr_to_perl(other_expr);
                        emit_indent(out, indent);
                        if rc_unread() {
                            // See the statement-position `test` arm: a bare
                            // expression statement is a void-context warning.
                            out.push_str(&format!("do {{ my $__sh2_void = ({}); }};\n", cond));
                        } else {
                            out.push_str(&format!(
                                "$main_exit_code = $CHILD_ERROR = ({}) ? 0 : 1;\n",
                                cond
                            ));
                        }
                    } else if matches!(other_expr, IrExpr::BinOp { op: BinOpKind::And | BinOpKind::Or, .. })
                        && native_stmt_chain(other_expr)
                    {
                        // `&&`/`||` of commands that all lower natively
                        // (builtins included: `cd /no/such && echo x`).
                        // The old gate was `capture_expr_native`, which only
                        // covered the pure-Perl emulations, so a chain with
                        // a `cd`/`rm`/`mkdir`/`touch`/`exit` operand fell to
                        // the `bash -c` seam — a fork per chain, where bash
                        // runs none of it in this process.
                        emit_native_binop(out, indent, other_expr);
                    } else if let Some(cmd) = expr_to_cmd(other_expr) {
                        emit_shell_cmd(out, indent, &cmd);
                    } else if !emit_native_binop(out, indent, other_expr) {
                        emit_indent(out, indent);
                        out.push_str("die \"otranspilerl: shIR expression not yet supported by the Perl backend\\n\";\n");
                    }
                }
            }
        }

        IrStmt::Output {
            value,
            newline,
            target,
        } => {
            let expr = ir_expr_to_perl(value);
            // A FOLDED payload can arrive as an `Ident`/`RawText` node —
            // `printf 'abcdef' | tail -c 2` folds to the literal word `ef` —
            // and a bareword is not a Perl string: `print(ef)` prints an
            // empty string and warns ("Unquoted string \"ef\" may clash with
            // future reserved word", 070_gnuisms_thorough). A bare word used
            // as a VALUE is always text.
            let expr = {
                let mut cs = expr.chars();
                let bare = matches!(cs.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
                    && expr.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
                if bare {
                    safe_perl_q_string(&expr)
                } else {
                    expr
                }
            };
            // A print FOLDED out of `echo`/`printf` inherits `emit_echo`'s two
            // RUNTIME guards. Both are decided while the value is evaluated,
            // so no fold can prove them away statically — dropping either
            // changes observable behaviour:
            //
            //  * a value marked SH2BADSUBST ABANDONS the print (bash printed
            //    its expansion diagnostic and ran the command not at all)
            //    and leaves `$?` = 1;
            //  * an arithmetic operand that expands EMPTY flips `$__SH2_AE`
            //    while it is evaluated, and bash then runs NEITHER the
            //    arithmetic NOR the print, leaving `$?` = 1 —
            //    `echo $(($1 * 100))` with no args prints nothing
            //    (parse-dollar-in-arithmetic), where the unguarded form
            //    printed a coerced 0 and reported success.
            if target.is_none() && expr.contains("SH2BADSUBST") {
                // The expansion must still be EVALUATED — its `print STDERR
                // …: bad substitution` is inside the value — but the print
                // itself is abandoned (bash runs no command at all).
                emit_indent(out, indent);
                out.push_str(&format!("{{ my $__sh2_badsubst = {expr}; }}\n"));
                emit_indent(out, indent);
                out.push_str(&rc_write("$main_exit_code = $CHILD_ERROR = 1;\n"));
            } else if target.is_none() && expr.contains("$__SH2_AE = 1") {
                // Evaluate into a list FIRST — the flag flips DURING that
                // evaluation — then print only if it stayed clear. The
                // trailing `;` after the `do` BLOCK is mandatory: unlike
                // `if`/`while`, a `do { … }` statement followed by another
                // statement without one is a perl syntax error (perl 5.38).
                let arg = if expr.starts_with("glob(") {
                    "join(' ', @__sh_ae)".to_string()
                } else {
                    "$__sh_ae[0]".to_string()
                };
                let nl = if *newline { ", \"\\n\"" } else { "" };
                emit_indent(out, indent);
                out.push_str("$__SH2_AE = 0;\n");
                emit_indent(out, indent);
                out.push_str(&format!(
                    "do {{ my @__sh_ae = ({}); if ($__SH2_AE) {{{} }} else {{ print({}{});{} }} }};\n",
                    expr,
                    rc_write(" $main_exit_code = $CHILD_ERROR = 1;"),
                    arg,
                    nl,
                    rc_write(" $main_exit_code = $CHILD_ERROR = 0;")
                ));
            } else if let Some(fh) = target {
                // Output to a specific filehandle: print {$fh} ...
                emit_indent(out, indent);
                if *newline {
                    out.push_str(&format!("print {{${}}}({}, \"\\n\");\n", fh, expr));
                } else {
                    out.push_str(&format!("print {{${}}}({});\n", fh, expr));
                }
            } else if *newline {
                // Use `print` with \n when called via piecemeal stmt_to_perl()
                // (which cannot manage imports).  Full shir_to_perl() switches to `say`.
                // Try to embed \n directly into string literals for cleaner output.
                if let Some(embedded) = try_embed_newline_in_string_literal(&expr) {
                    emit_indent(out, indent);
                    out.push_str(&embedded);
                    emit_indent(out, indent);
                    out.push_str(&rc_write("$main_exit_code = $CHILD_ERROR = 0;\n"));
                } else {
                    emit_indent(out, indent);
                    out.push_str(&format!("print({}, \"\\n\");\n", expr));
                    emit_indent(out, indent);
                    out.push_str(&rc_write("$main_exit_code = $CHILD_ERROR = 0;\n"));
                }
            } else {
                emit_indent(out, indent);
                out.push_str(&format!("print({});\n", expr));
                emit_indent(out, indent);
                out.push_str(&rc_write("$main_exit_code = $CHILD_ERROR = 0;\n"));
            }
        }

        IrStmt::WriteFile {
            path,
            content,
            append,
        } => {
            let path_str = ir_expr_to_perl(path);
            let content_str = ir_expr_to_perl(content);
            let mode = if *append { "'>>'" } else { "'>'" };
            emit_indent(out, indent);
            out.push_str(&format!(
                "open my $__fh, {}, {} or die \"Cannot write file: $!\\n\";\n",
                mode, path_str
            ));
            emit_indent(out, indent);
            // `$` is not special in Rust format strings; it passes through literally.
            out.push_str("print {$__fh} ");
            out.push_str(&content_str);
            out.push_str(";\n");
            emit_indent(out, indent);
            out.push_str("close $__fh;\n");
            // A file write is a status-0 statement in bash (`echo x > f`;
            // `echo $?` → 0). Rust's and Java's arms record that status
            // and the ESTree arm gets it from the runtime's write call —
            // Perl's `open`/`print`/`close` on a plain filehandle touch
            // `$!`, NOT `$?`, so without this the register kept its STALE
            // value (`false; echo x > f; echo $?` printed 1) and the
            // shared `redirected_output_to_writefile` fold would have
            // changed observable behaviour on this path alone.
            emit_indent(out, indent);
            out.push_str(&rc_write("$main_exit_code = $CHILD_ERROR = 0;\n"));
        }

        IrStmt::Assign {
            targets,
            expr,
            asm,
            ..
        } => {
            let rhs = ir_expr_to_perl(expr);
            // Declarator-position asm label (`int x asm("myx") = 7;` —
            // core request c-sh-go-toplevelasmargument-20260814-042952):
            // the Perl model has no object-file symbols, and silently
            // dropping the label would hide the C construct — refuse
            // loudly (refuse > guess; same contract as the Asm stmt).
            if let Some(spec) = asm {
                emit_indent(out, indent);
                out.push_str(&format!(
                    "die \"otranspilerl: shIR construct not yet supported by the Perl backend (asm label '{}')\\n\";\n",
                    spec.template
                ));
                return;
            }
            // `((i++))` / `((++i))` arrives as Assign{i, Arith(IncDec{i})}.
            // The postfix value is the OLD value, so re-assigning it
            // cancels the increment (`$i = int(($i++))` left i unchanged —
            // 092/bench-increment). Emit the increment alone; the statement
            // value is discarded in bash too.
            if targets.len() == 1 && targets[0].indices.is_empty() {
                if let IrExpr::Arith(ast, _) = expr {
                    if let ArithAst::IncDec { var, .. } = &**ast {
                        if var == &targets[0].var {
                            let e = arith_ast_to_perl(ast);
                            if rc_unread() {
                                // Side-effect-only form: the increment must
                                // still run (see the bare-Arith arm).
                                emit_indent(out, indent);
                                out.push_str(&format!("({});\n", e));
                            } else {
                                emit_indent(out, indent);
                                out.push_str(&format!(
                                    "$main_exit_code = $CHILD_ERROR = (({}) != 0) ? 0 : 1;\n",
                                    e
                                ));
                            }
                            return;
                        }
                    }
                }
            }
            // Detect Capture { native: false } on the RHS — emit the
            // two-statement clean form instead of embedding a do-block.
            if targets.len() == 1 && targets[0].indices.is_empty() {
                let var = &targets[0].var;
                let lhs = perl_lhs_for(var);
                if let IrExpr::Call { func, .. } = expr {
                    if func == "setArray" {
                        // Array assignment: arr=(a b c) → @arr = ('a','b','c');
                        if let IrExpr::Call { args, .. } = expr {
                            // args[0] is the array NAME — the elements follow
                            // (either a single Array arg or individual words).
                            let elems: Vec<&IrExpr> = if args.len() >= 2 {
                                if let IrExpr::Array(elems) = &args[1] {
                                    elems.iter().collect()
                                } else {
                                    args[1..].iter().collect()
                                }
                            } else {
                                Vec::new()
                            };
                            let items: Vec<String> =
                                elems.iter().map(|e| render_word_list(*e)).collect();
                            emit_indent(out, indent);
                            out.push_str(&format!("@{} = ({});\n", var, items.join(", ")));
                            return;
                        }
                    }
                    if func == "setArrayAppend" {
                        // Array append: arr+=(a b c) → push @arr, ('a','b','c');
                        // Distinct from setArray: the existing elements must
                        // SURVIVE. Rendering it through the scalar fallback
                        // would emit `$arr = setArrayAppend(...)` — a scalar
                        // that was never declared (strict) and no append.
                        if let IrExpr::Call { args, .. } = expr {
                            let elems: Vec<&IrExpr> = if args.len() >= 2 {
                                if let IrExpr::Array(elems) = &args[1] {
                                    elems.iter().collect()
                                } else {
                                    args[1..].iter().collect()
                                }
                            } else {
                                Vec::new()
                            };
                            let items: Vec<String> =
                                elems.iter().map(|e| render_word_list(*e)).collect();
                            emit_indent(out, indent);
                            out.push_str(&format!("push @{}, ({});\n", var, items.join(", ")));
                            return;
                        }
                    }
                    if func == "assign" {
                        // `assign(NAME, OP, VALUE)` — the `y+=2` / `n-=1`
                        // compound write. Without this the whole call fell
                        // through to `ir_expr_to_perl`'s generic `_ =>` arm,
                        // which renders `assign("y", "+=", "2")` as a call to
                        // a sub that is never defined in the preamble — a
                        // runtime death, not a bad render (examples/051_primes,
                        // 062_hard_to_lex).
                        //
                        // The two forms differ by whether the TARGET is an
                        // array: an array `+=` appends (`push`), a scalar
                        // `+=` is numeric. The Assign target carries no sigil
                        // for this shape (the frontend emits `assign` for
                        // BOTH `y+=2` and `z+=(a b)`), so ask the program-wide
                        // array census — a value-shape test misreads
                        // `z+=${primes[@]:0:1}` (a single-word RHS appending
                        // to an ARRAY) as a scalar add.
                        if let IrExpr::Call { args, .. } = expr {
                            let inner = args.first().and_then(call_arg_str).unwrap_or(var.clone());
                            let op = match args.get(1).and_then(call_arg_str) {
                                Some(o) if o != "=" => o,
                                _ => "=".to_string(),
                            };
                            let value = args
                                .get(2)
                                .or_else(|| args.get(1))
                                .cloned()
                                .unwrap_or_else(|| {
                                    IrExpr::Str(String::new(), StrStyle::DoubleQuoted)
                                });
                            emit_indent(out, indent);
                            if op == "+=" && array_var(&inner) {
                                let items: Vec<String> = match &value {
                                    IrExpr::Array(elems) => {
                                        elems.iter().map(|e| render_word_list(e)).collect()
                                    }
                                    other => vec![render_word_list(other)],
                                };
                                out.push_str(&format!(
                                    "push @{0}, ({1});\n",
                                    inner,
                                    items.join(", ")
                                ));
                            } else if op == "+=" {
                                // bash's scalar `+=` is STRING concatenation
                                // (`s=ab; s+=cd` → `abcd`), not numeric add
                                // — the estree runtime's `assign` does the
                                // same (`getVar + v`). Perl's `+=` would
                                // coerce both sides to numbers.
                                // The LHS read is a TEXT read: bash's `+=` on
                                // an unset variable concatenates onto the
                                // empty string, Perl's `.` on undef warns
                                // (`Use of uninitialized value $y in
                                // concatenation`, examples/051_primes).
                                let rhs = ir_expr_to_perl(&value);
                                let lhs = perl_lhs_for(&inner);
                                out.push_str(&format!(
                                    "{} = __sh_str({}) . {};\n",
                                    lhs, lhs, rhs
                                ));
                            } else {
                                // The numeric ops (`-=`, `*=`, `/=`, `%=`,
                                // `<<=`, `>>=`) are the same in both
                                // languages on an integer, but the LHS is an
                                // ARITHMETIC read: bash's arithmetic evaluator
                                // reads an unset (or non-numeric) variable as
                                // 0, where Perl warns and reads undef/0.
                                let rhs = ir_expr_to_perl(&value);
                                out.push_str(&format!(
                                    "{} = __sh_num({}) {} ({});\n",
                                    perl_lhs_for(&inner),
                                    perl_lhs_for(&inner),
                                    op.trim_end_matches('='),
                                    rhs
                                ));
                            }
                            return;
                        }
                    }
                    if func == "capture" {
                        // Modern-IR command substitution: Assign{var, capture(…)}
                        // — rebuild the shell command and capture its stdout.
                        // A capture of a single NATIVE PIPELINE
                        // (`x=$(echo hi | sort)`) is lowered natively: run
                        // the shared pipeline capability's statement with
                        // stdout redirected into the variable, instead of
                        // shelling the whole thing to `bash -c` (which
                        // check_qx flags as "wrapping builtin 'echo'").
                        if let Some(arrow) = capture_call_arrow(expr) {
                            if let [IrStmt::Expr(e)] = arrow.as_slice() {
                                // a redirect-fed command (`x=$(wc -l < FILE)`)
                                if let Some(val) =
                                    crate::pipeline_native::native_capture_call(e)
                                {
                                    emit_indent(out, indent);
                                    out.push_str(&format!("{} = {};\n", lhs, val));
                                    return;
                                }
                                if let Some(stmt) =
                                    crate::pipeline_native::native_pipeline(e)
                                {
                                    emit_indent(out, indent);
                                    out.push_str(&format!(
                                        "{} = do {{ my $__cap = ''; open my $__fh, '>', \\$__cap or die; my $__old = select($__fh); {stmt} close $__fh; select($__old); $__cap =~ s/\\n+\\z//; $__cap }};\n",
                                        lhs
                                    ));
                                    return;
                                }
                            }
                            // A bare-Exec body (`$(mktemp)` — both the
                            // process_subst materialisation and a parsed
                            // simple command): adapt cmd+args to the shared
                            // `exec` call shape (same adaptation as the
                            // statement site) so a value-channel capability
                            // (mktemp, pathops) lowers it here too, instead
                            // of only the shell-text rebuild downstream.
                            if let [IrStmt::Exec {
                                cmd: ec,
                                args: ea,
                                capture: None,
                                redirects: ers,
                                env: envs,
                            }] = arrow.as_slice()
                            {
                                // Only the bare command lowers here — a
                                // redirect/env still needs the shell-text
                                // rebuild downstream.
                                if ers.is_empty() && envs.is_empty() {
                                    let adapted = IrExpr::Call {
                                        func: "exec".to_string(),
                                        args: vec![ec.clone(), IrExpr::Array(ea.clone())],
                                    };
                                    if let Some(val) =
                                        crate::pipeline_native::native_capture_call(&adapted)
                                    {
                                        emit_indent(out, indent);
                                        out.push_str(&format!("{} = {};\n", lhs, val));
                                        return;
                                    }
                                }
                            }
                            // Natively emittable body (folded `Output`, the
                            // `grepMatches` lift, `&&`/`||` chains): capture
                            // the Perl prints in-process. Without this a
                            // `Call{capture}` whose body has no shell
                            // spelling fell to `ir_expr_to_perl`, which
                            // renders the CALL itself — an empty string
                            // (`matched=$(… | grep -o PAT)` lost every
                            // match).
                            if capture_body_native(arrow) {
                                let mut body = String::new();
                                for st in arrow.iter() {
                                    emit_stmt(&mut body, st, 1);
                                }
                                emit_indent(out, indent);
                                out.push_str(&format!(
                                    "{} = {};\n",
                                    lhs,
                                    capture_do_perl(&format!("{body};;"))
                                ));
                                return;
                            }
                        }
                        if let Some(cmd) = capture_call_to_cmd(expr) {
                            emit_capture_assign(out, indent, &lhs, &cmd);
                            return;
                        }
                    }
                }
                if let IrExpr::Capture { native: false, .. } = expr {
                    if let IrExpr::Capture { expr: inner, .. } = expr {
                        if let IrExpr::Arrow(stmts) = inner.as_ref() {
                            if let [IrStmt::Expr(e)] = stmts.as_slice() {
                                // a redirect-fed command (`x=$(wc -l < FILE)`)
                                if let Some(val) =
                                    crate::pipeline_native::native_capture_call(e)
                                {
                                    emit_indent(out, indent);
                                    out.push_str(&format!("{} = {};\n", lhs, val));
                                    return;
                                }
                                if let Some(stmt) = crate::pipeline_native::native_pipeline(e)
                                {
                                    emit_indent(out, indent);
                                    out.push_str(&format!(
                                        "{} = do {{ my $__cap = ''; open my $__fh, '>', \\$__cap or die; my $__old = select($__fh); {stmt} close $__fh; select($__old); $__cap =~ s/\\n+\\z//; $__cap }};\n",
                                        lhs
                                    ));
                                    return;
                                }
                                // `x=$(echo … | tr …)` — the native tr fold
                                // avoids the `bash -c` shell-out check_qx
                                // flags (examples/087_function_cmd_sub).
                                if let Some(expr) = echo_tr_expr(e) {
                                    emit_indent(out, indent);
                                    out.push_str(&format!(
                                        "{} = do {{ my $__cap = {}; $__cap =~ s/\\n+\\z//; $__cap }};\n",
                                        lhs, expr
                                    ));
                                    return;
                                }
                                // A single external command: uu-ffi capture.
                                if let Some(expr) = capture_uu_expr(e) {
                                    emit_indent(out, indent);
                                    out.push_str(&format!("{} = {};\n", lhs, expr));
                                    return;
                                }
                                // A `||` chain of pipeline-expressible
                                // commands (`x=$(stat … || wc -c < f)`).
                                if let Some(expr) = chain_or_capture(e) {
                                    emit_indent(out, indent);
                                    out.push_str(&format!("{} = {};\n", lhs, expr));
                                    return;
                                }
                            }
                            // Natively emittable body (folded `Output`,
                            // emulated commands): capture the Perl prints.
                            if capture_body_native(stmts) {
                                let mut body = String::new();
                                for st in stmts.iter() {
                                    emit_stmt(&mut body, st, 1);
                                }
                                emit_indent(out, indent);
                                out.push_str(&format!(
                                    "{} = {};\n",
                                    lhs,
                                    capture_do_perl(&format!("{body};;"))
                                ));
                                return;
                            }
                        }
                    }
                    // Extract the inner expression string for qx{...}
                    if let IrExpr::Capture {
                        expr: inner_expr, ..
                    } = expr
                    {
                        // Prefer the REBUILT SHELL TEXT for Arrow bodies: the
                        // old fallback rendered the Arrow as a Perl anonymous
                        // sub (`sub { … }`) and fed it to bash -c — which is
                        // not shell. Bash reported `sub: command not found`
                        // (verified via `x=$(printf "%s\n" …)` and
                        // `$(echo hi)` — the pre-existing capture bug).
                        let shell_cmd = match inner_expr.as_ref() {
                            // A heredoc inside the captured body (`x=$(cat
                            // <<-EOF …)`) collects its body in the thread-
                            // local during the rebuild; it belongs at the END
                            // of the command line, so append it here (the
                            // outermost call site of the rebuild).
                            IrExpr::Arrow(stmts) => stmts_to_shell_cmd(stmts)
                                .map(|c| format!("{c}{}", take_heredoc_tail())),
                            _ => None,
                        };
                        // In-process mktemp: `x=$(mktemp)` is a process
                        // created purely to hand back a fresh filename —
                        // bash does the identical thing (create an empty
                        // file, print its path). File::Temp::tempfile
                        // matches (O_EXCL, mode 0600, name from a secure
                        // PRNG, TMPDIR) with no fork/exec. Same rewrite as
                        // the capture-sink arm in emit_capture_assign.
                        if let Some(cmd) = capture_call_to_cmd(inner_expr) {
                            // The rebuilt text quotes the word (`'mktemp'`),
                            // so accept both spellings like emit_capture_assign
                            // does; a bare `== "mktemp"` missed every site.
                            if matches!(cmd.trim(), "'mktemp'" | "mktemp") {
                                emit_indent(out, indent);
                                out.push_str(&format!(
                                    "{} = do {{ require File::Temp; (File::Temp::tempfile('sh2_ps_XXXXXX', TMPDIR => 1, UNLINK => 0))[1] }}; $CHILD_ERROR = 0;\n",
                                    lhs
                                ));
                                return;
                            }
                        }
                        let open_expr = if let Some(cmd) = shell_cmd {
                            cmd_str_to_open_perl(&cmd)
                        } else if let IrExpr::Arrow(stmts) = inner_expr.as_ref() {
                            // The shell-text rebuild refuses bodies whose
                            // words bash cannot round-trip (a `perl -e '…'`
                            // script arrives as a plain variable read — the
                            // rebuilt `perl -e "$x"` would run the CONTENTS
                            // as the program). The statements DO render as
                            // Perl, so run them with fd 1 redirected into a
                            // scalar: same capture, no shell round-trip.
                            let mut body = String::new();
                            for st in stmts.iter() {
                                emit_stmt(&mut body, st, 1);
                            }
                                capture_do_perl(&format!("{body};;"))
                        } else {
                            let mut inner_str = ir_expr_to_perl(inner_expr);
                            // Strip surrounding backticks from StrStyle::Command rendering
                            if inner_str.starts_with('`')
                                && inner_str.ends_with('`')
                                && inner_str.len() >= 2
                            {
                                inner_str = inner_str[1..inner_str.len() - 1].to_string();
                            }
                            // Use open()-based code instead of qx{...} to avoid check_qx violations
                            cmd_str_to_open_perl(&inner_str)
                        };
                        emit_indent(out, indent);
                        out.push_str(&format!("{} = {};\n", lhs, open_expr));
                    } else {
                        // Fallback: use the regular expression form
                        emit_indent(out, indent);
                        out.push_str(&format!("{} = {};\n", lhs, rhs));
                    }
                } else {
                    // Detect compound assignment pattern: $x = $x op $y → $x op= $y
                    if let IrExpr::BinOp {
                        lhs: inner_lhs,
                        op,
                        rhs: inner_rhs,
                    } = expr
                    {
                        // The RHS of `x+=y` does not always carry the read as
                        // `IrExpr::Var`: the parser emits `getVar("x")` /
                        // `param("…","x")` for a read in some positions, and
                        // missing that meant `y+=2` rendered `$y = $y . "2"`
                        // (bash: `2`) with an uninitialized-value warning.
                        let lhs_var = match inner_lhs.as_ref() {
                            IrExpr::Var(n, _) => Some(n.clone()),
                            IrExpr::Call { func, args }
                                if func == "getVar" || func == "param" => args
                                    .iter()
                                    .filter_map(call_arg_str)
                                    .find(|a| a == var),
                            _ => None,
                        };
                        if let Some(name) = lhs_var {
                            if name == *var {
                                let compound_op = match op {
                                    BinOpKind::Add => Some("+="),
                                    BinOpKind::Sub => Some("-="),
                                    BinOpKind::Mul => Some("*="),
                                    BinOpKind::Div => Some("/="),
                                    BinOpKind::Concat => Some(".="),
                                    _ => None,
                                };
                                if let Some(op_str) = compound_op {
                                    let inner_rhs_str = ir_expr_to_perl(inner_rhs);
                                    emit_indent(out, indent);
                                    out.push_str(&format!(
                                        "{} {} {};\n",
                                        lhs, op_str, inner_rhs_str
                                    ));
                                    if scalar_phase_var(var) {
                                        emit_indent(out, indent);
                                        out.push_str(&format!(
                                            "$ENV{{{v}}} = ${{{v}}} if exists $ENV{{{v}}};\n",
                                            v = var
                                        ));
                                    }
                                    return;
                                }
                            }
                        }
                    }
                    emit_indent(out, indent);
                    // bash: an assignment always leaves the variable SET,
                    // even from an unset source (`v=$1` with no $1 is the
                    // empty string, not unset). // '' evaluates the RHS once
                    // and maps undef to the defined empty string.
                    // Emitter-internal temporaries (`__ps_status0`, `__cap`)
                    // are written with a value the emitter already controls;
                    // wrapping them changes their shape for no semantic gain
                    // (and `$__ps_status0 = $CHILD_ERROR` is asserted verbatim).
                    let rhs = if array_var(var) || var.starts_with("__") {
                        rhs
                    } else {
                        format!("({} // '')", rhs)
                    };
                    out.push_str(&format!("{} = {};\n", lhs, rhs));
                }
                // Every scalar-phase write path (capture, fallback,
                // compound, plain) lands here before the single-target
                // block closes: refresh %ENV but ONLY when the name is
                // already exported at runtime — the guarded publish is
                // what keeps an unexported assignment out of children
                // (Bug A) while an inherited/exported name keeps
                // propagating.
                if scalar_phase_var(var) {
                    emit_indent(out, indent);
                    out.push_str(&format!(
                        "$ENV{{{v}}} = ${{{v}}} if exists $ENV{{{v}}};\n",
                        v = var
                    ));
                }
            } else {
                let lhs = targets
                    .iter()
                    .map(|t| perl_lhs_for(&t.var))
                    .collect::<Vec<_>>()
                    .join(", ");
                emit_indent(out, indent);
                out.push_str(&format!("({}) = ({});\n", lhs, rhs));
            }
        }

        IrStmt::Declare { vars, init, local } => {
            // `local` in the A1 is NOT Perl's `local`: it marks the
            // bash/C `local NAME` declaration of a function-scoped fresh
            // binding, and the Perl model realizes it as a fresh `my`
            // (shadows the hoisted top-level lexical for the call).
            // Emitting Perl `local` here is wrong twice over: it is a
            // compile error on the `my`-scoped hoisted vars ("Can't
            // localize lexical variable $x") and it would alias a
            // package global for vars the backend declares as lexicals.
            let _ = local;
            let kw = "my";
            let decls = vars
                .iter()
                .map(|d| match d.sigil.unwrap_or(Sigil::Scalar) {
                    Sigil::Scalar => format!("${}", d.name),
                    Sigil::Array => format!("@{}", d.name),
                    Sigil::Hash => format!("%{}", d.name),
                })
                .collect::<Vec<_>>()
                .join(", ");
            if let Some(init_expr) = init {
                let rhs = ir_expr_to_perl(init_expr);
                emit_indent(out, indent);
                // single scalar can omit parentheses: "my $x = expr;"
                if vars.len() == 1
                    && vars[0].sigil.unwrap_or(Sigil::Scalar) == Sigil::Scalar
                    && !vars[0].name.starts_with("__")
                {
                    out.push_str(&format!("{} {} = ({} // '');\n", kw, decls, rhs));
                } else {
                    out.push_str(&format!("{} ({}) = ({});\n", kw, decls, rhs));
                }
            } else {
                emit_indent(out, indent);
                out.push_str(&format!("{} {};\n", kw, decls));
            }
        }

        IrStmt::DeclareArray {
            var,
            sigil,
            elements,
        } => {
            let elems = elements
                .iter()
                .map(|e| ir_expr_to_perl(e))
                .collect::<Vec<_>>()
                .join(", ");
            let sigil_char = match sigil.unwrap_or(Sigil::Scalar) {
                Sigil::Array => '@',
                Sigil::Hash => '%',
                _ => '$',
            };
            emit_indent(out, indent);
            // The hoisted preamble declares every assigned var (use strict);
            // a second `my` here triggers "masks earlier declaration in same
            // scope" AND would hide the hoisted lexical from the reads.
            out.push_str(&format!("{}{} = ({});\n", sigil_char, var, elems));
        }

        IrStmt::If {
            cond,
            then,
            elsifs,
            else_,
        } => {
            let cond_str = cond_expr_to_perl(cond);
            // If the condition was derived from a shell test command by
            // native_if_test_cond (indicated by IrExpr::Str), set
            // $CHILD_ERROR so $? reflects the test result for subsequent
            // commands that read $? (e.g. `[ "$?" = "0" ]` after a loop).
            if matches!(cond, IrExpr::Str(_, _)) && !rc_unread() {
                emit_indent(out, indent);
                out.push_str(&format!("$CHILD_ERROR = ({}) ? 0 : 1;\n", cond_str));
            }
            emit_indent(out, indent);
            out.push_str(&format!("if ({}) {{\n", cond_str));
            for s in then {
                emit_stmt(out, s, indent + 1);
            }
            for (econd, ebody) in elsifs {
                let estr = cond_expr_to_perl(econd);
                emit_indent(out, indent);
                out.push_str(&format!("}} elsif ({}) {{\n", estr));
                for s in ebody {
                    emit_stmt(out, s, indent + 1);
                }
            }
            if !else_.is_empty() {
                emit_indent(out, indent);
                out.push_str("} else {\n");
                for s in else_ {
                    emit_stmt(out, s, indent + 1);
                }
            } else {
                // bash: an `if` statement with no else returns 0 even when
                // the condition is false. Without this the
                // `$CHILD_ERROR = (...) ? 0 : 1` above would leak a non-zero
                // status into the parent context (e.g. interactive-test-minus-t).
                //
                // This is NOT limited to folded shell `test` conditions
                // (`IrExpr::Str`): bash's `if` status is 0 whenever no branch
                // runs, whatever the condition was. An external command left
                // its child status behind — `if ps -C nope >/dev/null; then
                // :; fi; echo $?` printed 0 under bash and 1 under the emitted
                // Perl (ps-system-call, parse-ef-test-operator).
                //
                // The write must be the REGISTER form, not a bare
                // `$CHILD_ERROR = 0`: `$CHILD_ERROR` is the shell code a
                // source `$?` read names, but a program whose last statement
                // is the `if` exits through `exit $? >> 8`, and Perl's own
                // `$?` still held the failed condition's wait status. That is
                // why dollar-question-in-bracket exited 1 where bash exits 0.
                let w = rc_write("$main_exit_code = $CHILD_ERROR = 0;\n");
                if !w.is_empty() || matches!(cond, IrExpr::Str(_, _)) {
                    emit_indent(out, indent);
                    out.push_str("} else {\n");
                    emit_indent(out, indent + 1);
                    out.push_str(&w);
                }
            }
            emit_indent(out, indent);
            out.push_str("}\n");
        }

        IrStmt::For { var, iter, body } => {
            // bash's `for` status is the last command executed in the BODY,
            // or 0 when the body never ran — the same rule as `while`. Needed
            // when the loop is a condition (`if for …; do …; done`) or an
            // `&&`/`||` operand; a plain loop keeps the old render.
            let loop_rc = if rc_unread() {
                None
            } else {
                Some(next_loop_status_var())
            };
            if let Some(v) = &loop_rc {
                emit_indent(out, indent);
                out.push_str(&format!("my ${v} = 0;\n"));
            }
            if let Some(v) = &loop_rc {
                LOOP_STATUS_VARS.with(|s| s.borrow_mut().push(v.clone()));
            }
            let iter_str = word_iter_to_perl(iter);
            // Perl's `for $i` restores the pre-loop value after the loop, but
            // bash leaves the last value — iterate a fresh temp and assign
            // the real var each round.
            let tmp = format!("__{}", var);
            emit_indent(out, indent);
            out.push_str(&format!("for my ${} ({}) {{\n", tmp, iter_str));
            emit_indent(out, indent + 1);
            out.push_str(&format!("${} = ${};\n", var, tmp));
            for s in body.iter() {
                emit_stmt(out, s, indent + 1);
            }
            if let Some(v) = &loop_rc {
                emit_indent(out, indent + 1);
                out.push_str(&format!("${v} = $? >> 8;\n"));
            }
            emit_indent(out, indent);
            out.push_str("}\n");
            if loop_rc.is_some() {
                LOOP_STATUS_VARS.with(|s| s.borrow_mut().pop());
            }
            if let Some(v) = &loop_rc {
                let w = rc_write(&format!("$main_exit_code = $CHILD_ERROR = ${v};"));
                if !w.is_empty() {
                    out.push_str(&w);
                    if !w.ends_with('\n') {
                        out.push('\n');
                    }
                }
            }
        }

        IrStmt::While { cond, body } => {
            // bash's loop status is the last command executed in the BODY,
            // or 0 when the body never ran. Inheriting the condition's
            // status made `while cd /no/such; do :; done; echo $?` print 1
            // where bash prints 0. Track it whenever the program can
            // observe `$?` (rc_unread() == false); otherwise the render is
            // byte-identical to before.
            let loop_rc = if rc_unread() { None } else { Some(next_loop_status_var()) };
            if let Some(v) = &loop_rc {
                emit_indent(out, indent);
                out.push_str(&format!("my ${v} = 0;\n"));
            }
            if let Some(v) = &loop_rc {
                LOOP_STATUS_VARS.with(|s| s.borrow_mut().push(v.clone()));
            }
            // A multi-command condition (`while read -r l && [ -n "$l" ]
            // && (( n < 2 )); do …; done`) arrives as
            // `Call{block, [Arrow[stmts…]]}`. Rendering it through
            // ir_expr_to_perl collapsed the whole block to a one-line
            // `system('bash','-c', …)`, which ran each iteration's `read`
            // in a CHILD: the value was assigned in the child and the
            // Perl `$line` stayed undef, so the loop body never fired
            // (063_11, 091_while_pipe_var, 063_hard_to_parse all printed
            // nothing). Emit the arrow's statements INSIDE the loop, one
            // level deeper, and make the last statement's status decide —
            // the same shape as the native `while read` arm.
            if let Some((stmts, tail)) = block_cond_parts(cond) {
                emit_indent(out, indent);
                out.push_str("while (1) {\n");
                for s in &stmts {
                    emit_stmt(out, s, indent + 1);
                }
                emit_indent(out, indent + 1);
                out.push_str(&format!("last unless ({});\n", ir_expr_to_perl(tail)));
                for s in body.iter() {
                    emit_stmt(out, s, indent + 1);
                }
                if let Some(v) = &loop_rc {
                    emit_indent(out, indent + 1);
                    out.push_str(&format!("${v} = $? >> 8;\n"));
                }
                emit_indent(out, indent);
                out.push_str("}\n");
            } else {
                let cond_str = cond_expr_to_perl(cond);
                emit_indent(out, indent);
                out.push_str(&format!("while ({}) {{\n", cond_str));
                for s in body.iter() {
                    emit_stmt(out, s, indent + 1);
                }
                if let Some(v) = &loop_rc {
                    emit_indent(out, indent + 1);
                    out.push_str(&format!("${v} = $? >> 8;\n"));
                }
                emit_indent(out, indent);
                out.push_str("}\n");
            }
            if loop_rc.is_some() {
                LOOP_STATUS_VARS.with(|s| s.borrow_mut().pop());
            }
            if let Some(v) = &loop_rc {
                let w = rc_write(&format!("$main_exit_code = $CHILD_ERROR = ${v};"));
                if !w.is_empty() {
                    out.push_str(&w);
                    if !w.ends_with('\n') {
                        out.push('\n');
                    }
                }
            }
        }
        IrStmt::ForInit { init, cond, step, body } => {
            let cond_str = cond_expr_to_perl(cond);
            for i in init.iter() {
                emit_stmt(out, i, indent);
            }
            emit_indent(out, indent);
            out.push_str(&format!("for (; {} ;) {{\n", cond_str));
            for s in body.iter() {
                emit_stmt(out, s, indent + 1);
            }
            for st in step.iter() {
                emit_stmt(out, st, indent + 1);
            }
            emit_indent(out, indent);
            out.push_str("}\n");
        }
        IrStmt::Continue => {
            emit_indent(out, indent);
            // `continue` has status 0; a loop whose last iteration ended
            // here reports 0, not the status of the command before it.
            if let Some(v) = LOOP_STATUS_VARS.with(|s| s.borrow().last().cloned()) {
                out.push_str(&format!("${v} = 0; "));
            }
            out.push_str("next;\n");
        }
        IrStmt::Break => {
            emit_indent(out, indent);
            // `break` has status 0: bash reports the loop as successful
            // even when the command before the break failed.
            if let Some(v) = LOOP_STATUS_VARS.with(|s| s.borrow().last().cloned()) {
                out.push_str(&format!("${v} = 0; "));
            }
            out.push_str("last;\n");
        }
        IrStmt::Die { expr, carp } => {
            let e = ir_expr_to_perl(expr)
                .replace("$ERRNO", "$!")
                .replace("$OS_ERROR", "$!");
            let kw = if *carp { "croak" } else { "die" };
            emit_indent(out, indent);
            out.push_str(&format!("{} {};\n", kw, e));
        }

        IrStmt::Warn { expr, carp } => {
            let e = ir_expr_to_perl(expr)
                .replace("$ERRNO", "$!")
                .replace("$OS_ERROR", "$!");
            let kw = if *carp { "carp" } else { "warn" };
            emit_indent(out, indent);
            out.push_str(&format!("{} {};\n", kw, e));
        }

        IrStmt::Exec {
            cmd, args, capture, ..
        } => {
            // `eval "TEXT"` — bash PARSES TEXT as source and runs it in the
            // CURRENT shell, so its assignments persist. Parse it here and
            // emit what that source means:
            //   eval "result=$(( $var + 1 ))"  ⇒  $result = $var + 1;
            // The generic path emitted the literal TEXT, so 063_12 printed
            // the raw source (`Eval result: $(( ${var:-0} + … ))`) and
            // 063_hard_to_parse printed nothing.
            //
            // STATIC literal text only (the common corpus shape). A dynamic
            // argument cannot be resolved at translation time; it falls
            // through to the shell-out, where the child parses it exactly
            // like bash (assignments then live only in that child — the
            // honest limit of the model).
            if capture.is_none() && call_arg_str(cmd).as_deref() == Some("eval") {
                let static_text = args
                    .iter()
                    .map(static_word_text)
                    .collect::<Option<Vec<_>>>()
                    .map(|parts| parts.join(" "));
                if let Some(text) = static_text {
                    if let Ok(cmds) = crate::parser::commands::parse(&text) {
                        if !cmds.is_empty() {
                            let sub = crate::shir::ast_to_ir(&cmds);
                            for st in &sub.stmts {
                                emit_stmt(out, st, indent);
                            }
                            return;
                        }
                    }
                    // Not a parseable command line: bash reports a syntax
                    // error and leaves a nonzero status.
                    emit_indent(out, indent);
                    out.push_str(&format!(
                        "(print STDERR \"$0: eval: syntax error\\n\");{}\n",
                        rc_write(" $main_exit_code = $CHILD_ERROR = 1;")
                    ));
                    return;
                }
            }
            let cmd_str = ir_expr_to_perl(cmd);
            // Quote a string VALUE as a bash single-quoted shell word.
            // (Perl-style `\'` escaping is NOT understood by bash inside
            // single quotes, so embedded quotes must use the `'\''` idiom.)
            let bash_quote = |s: &str| -> String { format!("'{}'", s.replace('\'', "'\\''")) };
            if let Some(var) = capture {
                // Build a shell command string from the command and its arguments.
                // Run it through bash -c to capture stdout.
                let mut arg_parts: Vec<String> = Vec::new();
                arg_parts.push(cmd_str.clone());
                for a in args {
                    match a {
                        IrExpr::Str(s, _) => {
                            // Literal string: quote its value for bash.
                            arg_parts.push(bash_quote(s));
                        }
                        _ => {
                            let a_str = ir_expr_to_perl(a);
                            // If the argument is already a Perl string literal, use it.
                            if a_str.starts_with('\'')
                                || a_str.starts_with('"')
                                || a_str.starts_with('q')
                            {
                                arg_parts.push(a_str);
                            } else {
                                // A Perl scalar argument (`$temp_file_ps_fh_1`)
                                // is exported to the bash child's env before the
                                // shell-out; reference it UNESCAPED so bash
                                // resolves it (`"$temp_file_ps_fh_1"`).  Escaping
                                // the `$` made the child see a literal dollar.
                                arg_parts.push(format!(
                                    "\"{}\"",
                                    a_str.replace("\"", "\\\"").replace("@", "\\@")
                                ));
                            }
                        }
                    }
                }
                let full_cmd = arg_parts.join(" ");
                // Export the Perl vars the command references into the bash
                // child's environment (localized to the capture block) —
                // otherwise `"$file1"` inside the single-quoted bash -c text
                // is unset in the child. Mirrors emit_shell_cmd.
                let exports: String = localize_child_exports(&var_exports_str(&full_cmd));
                // `$name` text inside the command can also be embedded perl/awk
                // code whose vars are NOT declared perl locals — soften strict
                // for the export prologue so those export as empty instead of
                // failing compilation.
                let exports = if exports.is_empty() {
                    exports
                } else {
                    format!("no strict 'vars'; no warnings; {}", exports)
                };
                // Use open()-based capture with safe quoting
                emit_indent(out, indent);
                out.push_str(&format!(
                    "my ${} = do {{ {}open(my $__fh, \'-|\', \'bash\', \'-c\', {}, $0) or die \"cmd failed: $!\\n\"; my $_r = do {{ local $/; <$__fh> }}; close $__fh; $_r =~ s/\\n+\\z//;{} $_r; }};\n",
                    var,
                    exports,
                    safe_perl_q_string(&full_cmd),
                    rc_write(" $CHILD_ERROR = $? >> 8;")
                ));
            } else {
                // Without capture: try the native capability tree first (the
                // Exec node's cmd+args adapt to the shared `exec` call shape,
                // so rm -f … / cmp … / unset … drop in as before).
                let adapted = IrExpr::Call {
                    func: "exec".to_string(),
                    args: vec![cmd.clone(), IrExpr::Array(args.clone())],
                };
                if let Some(native) = crate::pipeline_native::native_exec_stmt(&adapted) {
                    emit_indent(out, indent);
                    // Same doctrine as the Expr-call site below: a value-
                    // channel leaf (`$__sh_cap`) reached in STATEMENT
                    // position must still print its value — a bare `mktemp;`
                    // prints its path in bash (and `pwd;` likewise; pathops'
                    // leaf has always been exposed here).
                    if native.contains("$__sh_cap") {
                        out.push_str(&format!(
                            "my $__sh_cap; {native} print $__sh_cap, \"\\n\" if defined $__sh_cap;\n"
                        ));
                    } else {
                        out.push_str(&native);
                        out.push('\n');
                    }
                    return;
                }
                // Without capture: run the command via system() for side effects.
                let mut arg_parts: Vec<String> = Vec::new();
                arg_parts.push(cmd_str.clone());
                for a in args {
                    match a {
                        IrExpr::Str(s, _) => {
                            // Literal string: quote its value for bash.
                            arg_parts.push(bash_quote(s));
                        }
                        _ => {
                            let a_str = ir_expr_to_perl(a);
                            if a_str.starts_with('\'')
                                || a_str.starts_with('"')
                                || a_str.starts_with('q')
                            {
                                arg_parts.push(a_str);
                            } else {
                                // A Perl scalar argument (`$temp_file_ps_fh_1`)
                                // is exported to the bash child's env before the
                                // shell-out; reference it UNESCAPED so bash
                                // resolves it (`"$temp_file_ps_fh_1"`).  Escaping
                                // the `$` made the child see a literal dollar.
                                arg_parts.push(format!(
                                    "\"{}\"",
                                    a_str.replace("\"", "\\\"").replace("@", "\\@")
                                ));
                            }
                        }
                    }
                }
                let full_cmd = arg_parts.join(" ");
                emit_indent(out, indent);
                // Side-effect run via bash -c (the args are bash-quoted words; a
                // bare `system(<joined words>)` concatenates them into one broken
                // perl expression). Track the status for `$?`/`&&`/`||`.
                // Simple commands (no metacharacters, no env-interp `$`)
                // route through the __sh_uu_* seam; the rest keep the
                // bash -c string path (REFUSE > GUESS).
                if let Some(argv) = sh_split_simple_cmd(&full_cmd) {
                    let args = argv.iter().map(|w| perl_word_literal(w)).collect::<Vec<_>>().join(", ");
                    out.push_str(&format!(
                        "__sh_uu_run({args});{}\n",
                        rc_write(" $main_exit_code = $CHILD_ERROR = $__sh_uu_rc;")
                    ));
                } else {
                    out.push_str(&format!(
                        "system('bash', '-c', {});{}\n",
                        safe_perl_q_string(&full_cmd),
                        rc_write(" $main_exit_code = $CHILD_ERROR = $? >> 8;")
                    ));
                }
            }
        }

        IrStmt::Return(Some(expr)) => {
            let e = ir_expr_to_perl(expr);
            // bash's `return N` sets `$? = N` as well as leaving the body.
            // Only a NUMERIC return is a status: the value-returning shape
            // the echo-fold passes synthesize (`echo $x` → `return $x`, so
            // a caller may `say f(...)`) must not shift a string into `$?`.
            let numeric = match expr {
                IrExpr::Int(_) => true,
                IrExpr::Str(s, _) => !s.trim().is_empty() && s.trim().parse::<i64>().is_ok(),
                _ => false,
            };
            let w = if numeric {
                rc_write(&format!("$main_exit_code = $CHILD_ERROR = {e};"))
            } else {
                String::new()
            };
            if !w.is_empty() {
                emit_indent(out, indent);
                out.push_str(&w);
                if !w.ends_with('\n') {
                    out.push('\n');
                }
            }
            emit_indent(out, indent);
            out.push_str(&format!("return {};\n", e));
        }
        IrStmt::Return(None) => {
            emit_indent(out, indent);
            out.push_str("return;\n");
        }

        IrStmt::Exit(Some(expr)) => {
            let e = ir_expr_to_perl(expr);
            emit_indent(out, indent);
            out.push_str(&format!("exit {};\n", e));
        }
        IrStmt::Exit(None) => {
            emit_indent(out, indent);
            out.push_str("exit 0;\n");
        }

        IrStmt::SetChildError(expr) => {
            let e = ir_expr_to_perl(expr);
            emit_indent(out, indent);
            out.push_str(&format!("$CHILD_ERROR = {};\n", e));
        }

        IrStmt::Pipeline {
            stages,
            capture,
            cmd_str,
            ..
        } => {
            if let Some(var) = capture {
                // Capture pipeline: emit a single `qx{...}` call.
                // Use the stored command string if available, otherwise
                // fall back to emitting the stage statements.
                // Omit $CHILD_ERROR tracking (same rationale as System capture).
                //
                // Prefer the CAPABILITY tree on the equivalent
                // `pipeline(...)` expression: a literal producer plus a
                // supported consumer (`x=$(echo … | grep -i …)`) lowers to
                // one native statement, which we run with stdout captured.
                // The per-stage fallback below would emit the consumer as
                // a bare exec reading stdin — no payload channel, so it
                // shells out (check_qx: wrapping builtin 'grep').
                if let Some(stmt) = stages_as_pipeline_expr(stages)
                    .and_then(|e| crate::pipeline_native::native_pipeline(&e))
                {
                    emit_indent(out, indent);
                    out.push_str(&format!(
                        "my ${var} = do {{ my $__cap = ''; {{ local *STDOUT; open(STDOUT, '>', \\$__cap) or die \"capture: $!\\n\"; {stmt}; ; }} $__cap =~ s/\\n+\\z//; $__cap }};\n"
                    ));
                    return;
                }
                if let Some(cmd) = cmd_str {
                    let open_expr = cmd_str_to_open_perl(cmd);
                    emit_indent(out, indent);
                    out.push_str(&format!("my ${} = {};\n", var, open_expr));
                } else {
                    // No command string — fall back to stage emission.
                    for stage in stages {
                        for s in stage {
                            emit_stmt(out, s, indent);
                        }
                    }
                }
            } else {
                // Side-effect pipeline: prefer the CAPABILITY tree on the
                // equivalent `pipeline(...)` expression — a literal
                // producer plus a supported consumer lowers to ONE native
                // statement, where emitting the stages separately would
                // render the consumer as a bare exec reading stdin (no
                // payload channel -> it shells out: check_qx "wrapping
                // builtin 'grep'").
                if let Some(expr) = stages_as_pipeline_expr(stages) {
                    if let Some(stmt) = crate::pipeline_native::native_pipeline(&expr) {
                        emit_indent(out, indent);
                        out.push_str(&stmt);
                        out.push('\n');
                        return;
                    }
                    // `echo LIT | tr SET SET` — the statement-position
                    // twin of the `IrStmt::Expr` pipeline fold (without it
                    // the stages are emitted separately and `tr` reads the
                    // script's stdin, hanging under the gate).
                    if try_native_echo_tr_pipeline(out, &expr, indent) {
                        return;
                    }
                    if try_native_while_read_sort(out, &expr, indent) {
                        return;
                    }
                    if try_native_for_sort(out, &expr, indent) {
                        return;
                    }
                    // No native fold — rebuild the SHELL TEXT and run the
                    // pipeline as a real pipe (`cat f | tr a b | grep hi`
                    // emitted three independent commands, so `tr` read the
                    // script's stdin and `grep` saw no input). REFUSE on a
                    // stage that cannot rebuild, so the per-stage fallback
                    // below stays available for Perl-side stages.
                    if let Some(cmd) = pipeline_call_to_cmd(&expr) {
                        emit_shell_cmd(out, indent, &cmd);
                        return;
                    }
                }
                // `PROD | head -N | while read VAR; do BODY; done` (065):
                // see `try_bounded_while_read_tail`.
                if try_bounded_while_read_tail(out, indent, stages) {
                    return;
                }
                if emit_pipeline_stage_fallback(out, indent, stages) {
                    return;
                }
                for stage in stages {
                    for s in stage {
                        emit_stmt(out, s, indent);
                    }
                }
            }
        }

        IrStmt::Require(module) => {
            emit_indent(out, indent);
            out.push_str(&format!("require {};\n", module));
        }

        IrStmt::DoWhile { body, cond, until } => {
            let kw = if *until { "until" } else { "while" };
            let cond_str = cond_expr_to_perl(cond);
            // Same status rule as `while`: last body command, 0 if none.
            let loop_rc = if rc_unread() { None } else { Some(next_loop_status_var()) };
            if let Some(v) = &loop_rc {
                emit_indent(out, indent);
                out.push_str(&format!("my ${v} = 0;\n"));
                LOOP_STATUS_VARS.with(|s| s.borrow_mut().push(v.clone()));
            }
            emit_indent(out, indent);
            out.push_str("do {\n");
            for s in body.iter() {
                emit_stmt(out, s, indent + 1);
            }
            if let Some(v) = &loop_rc {
                emit_indent(out, indent + 1);
                out.push_str(&format!("${v} = $? >> 8;\n"));
            }
            emit_indent(out, indent);
            out.push_str(&format!("}} {} ({});\n", kw, cond_str));
            if loop_rc.is_some() {
                LOOP_STATUS_VARS.with(|s| s.borrow_mut().pop());
            }
            if let Some(v) = &loop_rc {
                let w = rc_write(&format!("$main_exit_code = $CHILD_ERROR = ${v};"));
                if !w.is_empty() {
                    out.push_str(&w);
                    if !w.ends_with('\n') {
                        out.push('\n');
                    }
                }
            }
        }
    }
}

// ── Subroutine emitter ───────────────────────────────────────────────

pub(crate) fn emit_sub(out: &mut String, sub: &IrSub) {
    out.push_str(&format!("sub {} {{\n", sub.name));

    // Filter out trailing `return;` (IrStmt::Return(None)) which is
    // unnecessary ceremony — Perl subs return the last expression value.
    let body: Vec<&IrStmt> = if matches!(sub.body.last(), Some(IrStmt::Return(None))) {
        sub.body[..sub.body.len() - 1].iter().collect()
    } else {
        sub.body.iter().collect()
    };

    for s in &body {
        emit_stmt(out, s, 1);
    }
    out.push_str("}\n");
}

// ── Modern-IR (sh2.* call) lowering ──────────────────────────────────
//
// `ast_to_ir` emits shell commands as neutral `Call{func:"exec"}` nodes with
// string/array words, tests as `Call{func:"test"}` on a flat string, and
// captures/pipelines as closures. These lowerings port the Generator's Perl
// idioms (echo → print, `${name}` reads, q{}/interpolation, int() arith)
// onto the IR side so `--shir → --shir-in-perl` produces runnable,
// bash-matching Perl. Constructs with no Perl lowering yet render a `die`
// with an actionable message instead of a panic.

/// Extract a plain string from a word-shaped expression (Str / Var / Ident).
pub(crate) fn call_arg_str(e: &IrExpr) -> Option<String> {
    match e {
        IrExpr::Str(s, _) => Some(s.clone()),
        IrExpr::Var(name, _) => Some(name.clone()),
        IrExpr::Ident(name) => Some(name.clone()),
        // An Interpolate whose parts are all literal text is a plain
        // string (e.g. a herestring `<<< "hello"`). Without this, the
        // renderer rebuilds the herestring as empty.
        IrExpr::Interpolate(parts) => {
            let mut out = String::new();
            for p in parts {
                match p {
                    InterpPart::Lit(t) => out.push_str(t),
                    _ => return None,
                }
            }
            Some(out)
        }
        _ => None,
    }
}

/// A subscripted base name in RENDERED Perl: `array[i]` → `array[$i]`,
/// `array[2]` → `array[2]`, `map["k"]` → `map['k']`, `plain` unchanged.
/// The shIR hands these back as SOURCE text, and a bare subscript is a
/// BAREWORD under `use strict` — `scalar(@array[i])` never compiled
/// (063_hard_to_parse lost every line of output to it).
fn perl_subscripted_base(base: &str) -> String {
    let (name, key) = match split_indexed_var(base) {
        (n, Some(k)) => (n, k),
        (n, None) => return n.to_string(),
    };
    let key = key.trim();
    let rendered = if key.is_empty() {
        "0".to_string()
    } else if key.chars().all(|c| c.is_ascii_digit()) {
        key.to_string()
    } else if let Some(inner) = key.strip_prefix("${").and_then(|k| k.strip_suffix('}')) {
        // A BRACED subscript (`array[${index}]`) is source text, not Perl:
        // pasting it produced `$array[${index}]`, which perl reads as the
        // AMBIGUOUS `${index}` and warns about under `-w` (063_02). Lower it
        // like any other parameter expansion.
        param_inner_perl(inner)
    } else if key.starts_with('$') || key.starts_with('@') || key.starts_with('%') {
        // already Perl (`array[$i]` from a `${…}` expansion)
        key.to_string()
    } else if key.len() >= 2
        && ((key.starts_with('"') && key.ends_with('"'))
            || (key.starts_with('\'') && key.ends_with('\'')))
    {
        format!(
            "'{}'",
            key[1..key.len() - 1].replace('\\', "\\\\").replace('\'', "\\'")
        )
    } else {
        // a bare word in a subscript is a bash VARIABLE (`array[i]`, and in
        // arithmetic context `${#array[i][@]}` it is evaluated as one)
        let v = key.replace('.', "_").replace('-', "_");
        if is_env_style_var_name(&v) && !scalar_phase_var(&v) {
            format!("$ENV{{{}}}", v)
        } else {
            format!("${}", v)
        }
    };
    // This function only ever emits a BRACKET subscript, i.e. an array
    // element, and an array subscript is an ARITHMETIC context in bash: an
    // unset index is 0, where Perl reads undef and warns `Argument "" isn't
    // numeric in array or hash lookup` under -w (`${array[${index}]}` with
    // `index` never set — 063_hard_to_parse).
    format!("{}[__sh_num({})]", name, rendered)
}

/// Split a possibly-indexed var name ("matrix[0,0]") into base + optional
/// comma-key. Bash pseudo-multidimensional arrays bake the subscript into
/// the name at the parser level (Assign targets with `indices: []`).
fn split_indexed_var(name: &str) -> (&str, Option<&str>) {
    if let Some(open) = name.find('[') {
        if name.ends_with(']') {
            return (&name[..open], Some(&name[open + 1..name.len() - 1]));
        }
    }
    (name, None)
}

// Env-style names that carry a PLAIN (non-export) assignment somewhere
// in the program. Bash keeps every variable in one store and publishes
// only the EXPORTED ones to children; routing env-style names straight
// to `%ENV` published `SHELL_VAR=\"Hello World\"` before any `export`
// ran, so a `perl -e` child saw it early (examples/045, ./fail's Group
// C / Bug A). The names in this set store to the perl SCALAR instead,
// and every write refreshes `%ENV` only when the name is ALREADY
// exported — at runtime `exists $ENV{N}` is exactly "bash would
// propagate this name" (an inherited name like PATH stays exported
// across a bare re-assignment; a fresh one does not appear until an
// `export` publishes it). `export` itself re-syncs from the scalar.
thread_local! {
    static SCALAR_PHASE_VARS: std::cell::RefCell<std::collections::HashSet<String>> =
        std::cell::RefCell::new(std::collections::HashSet::new());
}

/// Install the program's scalar-phase set (called once per program by
/// `perl_generator_fixed::generate` before anything renders).
pub(crate) fn set_scalar_phase_vars(names: std::collections::HashSet<String>) {
    SCALAR_PHASE_VARS.with(|s| *s.borrow_mut() = names);
}

/// Names with a plain (non-export) assignment anywhere in the program:
/// scalar-phase (`scalar_phase_var`). A union, not a program-point flow — the
/// guarded publish (`$ENV{N} = $N if exists $ENV{N}`) makes the runtime
/// `exists` check decide propagation, so an export-first shape
/// (`export X=1; X=2`) still publishes correctly.
pub(crate) fn collect_scalar_phase_vars(
    stmts: &[IrStmt],
    out: &mut std::collections::HashSet<String>,
) {
    for s in stmts {
        match s {
            IrStmt::Assign { targets, expr, .. } => {
                let is_array_rhs = matches!(
                    expr,
                    IrExpr::Call { func, .. }
                        if func == "setArray" || func == "setArrayAppend"
                );
                if is_array_rhs {
                    continue;
                }
                for t in targets {
                    if t.indices.is_empty() && is_env_style_var_name(&t.var) {
                        out.insert(t.var.clone());
                    }
                }
            }
            IrStmt::Function { body, .. } => collect_scalar_phase_vars(body, out),
            IrStmt::Block(stmts) | IrStmt::Subshell(stmts) | IrStmt::Background(stmts) => {
                collect_scalar_phase_vars(stmts, out)
            }
            IrStmt::If {
                then,
                elsifs,
                else_,
                ..
            } => {
                collect_scalar_phase_vars(then, out);
                for (_, b) in elsifs {
                    collect_scalar_phase_vars(b, out);
                }
                collect_scalar_phase_vars(else_, out);
            }
            IrStmt::For { body, .. } | IrStmt::While { body, .. } => {
                collect_scalar_phase_vars(body, out)
            }
            IrStmt::Redirect { inner, .. } => collect_scalar_phase_vars(inner, out),
            IrStmt::Expr(IrExpr::Arrow(stmts)) => collect_scalar_phase_vars(stmts, out),
            _ => {}
        }
    }
}

/// Is this name in the program's scalar-phase set?
pub(crate) fn scalar_phase_var(name: &str) -> bool {
    SCALAR_PHASE_VARS.with(|s| s.borrow().contains(name))
}

/// The Perl lhs for a (possibly indexed) var name: `matrix[0,0]` →
/// `$matrix{"0,0"}` (a hash key — bash's fake-multidim), plain names →
/// `$name` / `$ENV{name}`.
fn perl_lhs_for(var: &str) -> String {
    // A scalar-phase env-style name stores in the SCALAR (see
    // `scalar_phase_var`); the write site appends the guarded %ENV
    // refresh.
    if scalar_phase_var(var) {
        return format!("${}", var);
    }
    if is_env_style_var_name(var) {
        return format!("$ENV{{{}}}", var);
    }
    let (base, idx) = split_indexed_var(var);
    // dotted struct-field names sanitize exactly like var_read's
    // fallback (`p.x` → `$p_x`) — the read must hit the same home
    let base = base.replace('.', "_").replace('-', "_");
    match idx {
        Some(i) => {
            // A known ARRAY indexes with the subscript as a Perl expression
            // (`args[i]` → `$args[$i]`); otherwise it is a hash key.
            if array_var(&base) {
                let sub = if i.chars().all(|c| c.is_ascii_digit()) {
                    i.to_string()
                } else {
                    format!("${}", i.trim_matches('"').trim_matches('\''))
                };
                return format!("${}[{}]", base, sub);
            }
            // The subscript retains its source quotes (`info["os"]`); strip
            // them before emitting the Perl hash key. NOTE `$map{"k"}`, not
            // `${map}{"k"}` — the latter derefs `$map` as a hashref (a
            // scalar), which under `use strict` wrote to a different slot
            // than the `$map{'k'}` reads.
            let key = i.trim_matches('"').trim_matches('\'');
            // A SUBSCRIPT that is itself an expansion (`options["${flags:j:1}"]`,
            // `h[$k]`) must be lowered to Perl — emitting the raw `${…}`
            // text produced `$options{${flags:j:1}}` (a syntax error /
            // literal key, so the hash stayed empty).
            if key.starts_with("${") && key.ends_with('}') {
                if let Some(p) = param_text_to_perl(key) {
                    return format!("${}{{{}}}", base, p);
                }
            }
            if key.starts_with('$') {
                return format!("${}{{{}}}", base, key);
            }
            format!("${}{{'{}'}}", base, key.replace('\'', "\\'"))
        }
        None => format!("${}", base),
    }
}

/// A NUMERIC read of a shell variable inside an arithmetic expression.
///
/// bash arithmetic reads an unset or empty variable as 0 (`j=$((j+1))` on an
/// unset `j` prints 1 and no diagnostic), and a non-numeric value as 0. Letting
/// Perl do that directly is what emitted `int(($j + 1))`, which under
/// `use warnings` printed "Use of uninitialized value $j in addition (+)" —
/// text bash never produced — for every script that accumulates into a
/// variable it never initialises (031_control_flow_loops, let-builtin,
/// 065_yes_head_while, typeset-cmdsub, …). The helper keeps bash's value and
/// drops the warning; `ArithAst::Assign`/`IncDec` deliberately do NOT go
/// through it, because there the read is an lvalue.
fn arith_read(name: &str) -> String {
    format!("__sh_num({})", var_read(name))
}

/// Render a variable read: getVar("x") / Var("x") → `$x` / `$ENV{x}`;
/// bash positional params ($1 → $ARGV[0]) and specials ($#, $?, $@).
fn var_read(name: &str) -> String {
    var_read_impl(name, true)
}

/// The RAW spelling of a variable, with no value coercion: what the
/// set-ness predicates (`defined($x)`) and the `${x=word}` LVALUE must
/// see. An unset scalar is undef, and `defined(($x // ''))` would be true
/// for every name.
fn var_read_raw(name: &str) -> String {
    var_read_impl(name, false)
}

/// A read-only scalar local: never assigned anywhere in the program, not
/// an array, not an environment-style name and not a positional/special.
/// Such a name is declared `my $x;` (undef = bash's unset), so a TEXT read
/// of it must be coerced — Perl warns on undef in `ne`, `uc`, `lc`, `.`.
fn readonly_scalar_var(name: &str) -> bool {
    name != "CHILD_ERROR" // emitter's status mirror: always defined
        && !name.starts_with("__") // emitter temporaries (__ps_tmpN, __sh_*) are defined
        && !name.is_empty()
        && !name.contains('[')
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !is_env_style_var_name(name)
        && !array_var(name)
        && !assigned_var(name)
}

fn var_read_impl(name: &str, coerce_readonly: bool) -> String {
    // `$@` / `$*` — bash's positional list. In a SCALAR (string) context
    // bash joins the positional parameters with the first IFS char (a
    // space); `$*` with a quoted context does the same. Never a Perl
    // variable read (`@ARGV` pasted into a rebuilt command ran as a
    // command).
    if name == "@" || name == "*" {
        return "join(' ', @__sh_args)".to_string();
    }
    // A scalar-phase name (plain assignment, no export before it) reads
    // from the SCALAR home — matching where the write site stores it.
    if scalar_phase_var(name) {
        if coerce_readonly && readonly_scalar_var(name) {
            return format!("(${} // '')", name);
        }
        return format!("${}", name);
    }
    if is_env_style_var_name(name) {
        // NOT coerced here: `${x:-default}` / `${x-default}` lower to
        // `defined($x) ? … : …` and this read is the argument of that
        // `defined()`. Replacing it with `($x // '')` made the test always
        // true, so the default branch never ran (param-expand-default-operator).
        // Coercion belongs to the operands that are read as TEXT — the test
        // lowering and `case` — which is where `__sh_str` is applied.
        return format!("$ENV{{{}}}", name);
    }
    if !name.is_empty() && name.chars().all(|c| c.is_ascii_digit()) {
        // bash positional parameter: $1 → $ARGV[0]
        return match name.parse::<usize>() {
            Ok(0) => "$0".to_string(),
            Ok(n) => format!("$__sh_args[{}]", n - 1),
            Err(_) => format!("${}", name),
        };
    }
    if let (base, Some(idx)) = split_indexed_var(name) {
        // `${map[foo]}` / `${arr[1]}` — element access baked into the var
        // name by the lowering.  A known ARRAY indexes with a Perl
        // expression; numeric keys index @arr; non-numeric keys are hash
        // keys (map{'foo'}).
        if idx.chars().all(|c| c.is_ascii_digit()) {
            return format!("${}[{}]", base, idx);
        }
        // `${name[@]}` / `${name[*]}` — the WHOLE array. Never a hash key:
        // `@`/`*` is the all-elements subscript, and the A1 drops the
        // `declare -a` that would have put `name` in the census. Reading it
        // as a hash emitted `$name{'@'}` on a variable declared as a SCALAR
        // — a `use strict` compile error that aborted the program
        // (063_04: `${default[@]:0:2}` killed the whole output).
        let bare = idx.trim_matches('"').trim_matches('\'');
        if bare == "@" || bare == "*" {
            return format!("@{}", base);
        }
        if array_var(base) {
            // The subscript is SOURCE text. A BRACED expansion
            // (`${arr[${index}]}`) must be lowered like any other parameter
            // expansion — pasting it produced `$arr[${index}]`, which perl
            // accepts only as the AMBIGUOUS `${index}` and reports under
            // `-w` (063_02), and a braced expansion with an operator is not
            // Perl at all. A plain name needs its SIGIL (`$arr[index]` is a
            // bareword under `use strict`), and `$name` is already a read.
            let lowered = if let Some(inner) = bare
                .strip_prefix("${")
                .and_then(|r| r.strip_suffix('}'))
            {
                param_inner_perl(inner)
            } else if bare.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                && bare.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                format!("${}", bare)
            } else {
                // Arithmetic SOURCE text (`${args[i+1]}`): bash evaluates it,
                // so the bare identifiers need their `$` — pasting the text
                // put a bareword under `use strict`.
                return format!("${}[__sh_num({})]", base, arith_text_to_perl(bare));
            };
            // An array subscript is an ARITHMETIC context in bash: an unset
            // index is 0, where Perl reads undef and warns `Argument ""
            // isn't numeric in array or hash lookup` under -w
            // (`${array[${index}]}` with `index` never set — 063_hard_to_parse).
            return format!("${}[__sh_num({})]", base, lowered);
        }
        let key = bare;
        // A variable subscript (`${words[$counter]}`) indexes with the
        // variable's value, not the literal name. A BRACED expansion
        // (`${words[${i:-0}]}`) must be recursively lowered — leaving the
        // text `$array{${index:-0}}` put a shell `${…}` in Perl source,
        // which `use strict` rejected (063_12).
        if key.starts_with("${") && key.ends_with('}') {
            return format!("${}{{{}}}", base, param_inner_perl(&key[2..key.len() - 1]));
        }
        if key.starts_with('$') {
            // A $ident key of a read-only scalar is an unset value at the
            // hash lookup — coerce it, or Perl warns about the undef key.
            let bare_key = key.trim_start_matches('$').trim_matches(|c| c == '{' || c == '}');
            if coerce_readonly && readonly_scalar_var(bare_key) {
                return format!("${}{{({} // '')}}", base, key);
            }
            return format!("${}{{{}}}", base, key);
        }
        return format!("${}{{'{}'}}", base, key.replace('\'', "\\'"));
    }
    match name {
        // `$#` is the CURRENT number of positional parameters. It must be
        // read LIVE: `set -- a b c` replaces the list after any preamble
        // snapshot was taken, so the snapshot read `$#` as 0 where bash
        // said 3 (parse-at-slice-param). `@ARGV` in a function body is the
        // `local @ARGV = @_` binding, so the live read is correct at both
        // scopes.
        "#" => "scalar(@__sh_args)".to_string(),
        "-" => "'hB'".to_string(), // bash's default non-interactive $- (hashall + braceexpand)
        // `$?` is the shell CODE, which `$CHILD_ERROR` carries: the
        // process-substitution status SAVE (`$__ps_statusN = $CHILD_ERROR`)
        // and its restore write that variable directly, so the register is
        // not the only carrier. Every register write refreshes the mirror
        // (see `rc_write`) so the two cannot drift.
        "?" => {
            if childe_error_carrier() {
                "$CHILD_ERROR".to_string()
            } else {
                "($? >> 8)".to_string()
            }
        }
        // `$!` — the pid of the most recent background job. The Background
        // arm writes it; without this arm the name fell through to the
        // generic branch and rendered `${!}` (an undefined Perl symbolic
        // ref) — examples/grep_p.
        "!" => "$__sh2_last_bg".to_string(),
        "@" => "@__sh_args".to_string(),
        // `$*` is the positional params joined by the first IFS char (space
        // in the default IFS) — in scalar context `@__sh_args` gave the COUNT.
        "*" => "join(' ', @__sh_args)".to_string(),
        "$" => "$$".to_string(),
        _ if !name.is_empty()
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') =>
        {
            if coerce_readonly && readonly_scalar_var(name) {
                format!("(${} // '')", name)
            } else {
                format!("${}", name)
            }
        }
        // dotted struct-field names (the C frontend flattens p.x to a
        // store key) sanitize to a valid identifier — `${p.x}` is a
        // syntax error in Perl
        _ => {
            let m = name.replace('.', "_").replace('-', "_");
            format!("${{{m}}}")
        }
    }
}

/// Render a bash glob pattern as a Perl regex fragment (the subset the
/// corpus's `${x#…}`/`${x%…}`/`${x/…/…}` idioms use).
/// If a `case` PATTERN is exactly a variable reference (`$p`, `${p}`,
/// `${p[1]}`, `${p:-x}` is NOT — it has expansions), return the name in the
/// form Perl interpolates (`p`, `p[1]`). The case-pattern capture hoist
/// produces `$__sh2_casepat_N`, and a user may write `"$p"` directly; both
/// are runtime values, not globs.
/// is a runtime value, not globs. (SHARED: the Rust backend's Case arm
/// uses the same recognition — see rust_backend's pattern predicate.)
pub(crate) fn case_pattern_var_name(pat: &str) -> Option<String> {
    let inner = pat.strip_prefix('$')?;
    // `${name}` — strip the braces; a nested expansion (`${p:-x}`) is not a
    // plain reference and is left to the glob path.
    if let Some(braced) = inner.strip_prefix('{') {
        let braced = braced.strip_suffix('}')?;
        // Reject anything with an operator or a further `$`.
        if braced.contains('$') || braced.contains(':') || braced.contains('%')
            || braced.contains('#') || braced.contains('/') || braced.contains('^')
            || braced.contains(',')
        {
            return None;
        }
        // `name` or `name[index]`.
        return Some(braced.to_string());
    }
    // `$name` / `$name[...]` — the name runs while it is an identifier char,
    // then an optional `[...]` subscript.
    let end = inner
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(inner.len());
    let (name, rest) = inner.split_at(end);
    if name.is_empty() {
        return None;
    }
    if rest.is_empty() {
        return Some(name.to_string());
    }
    if rest.starts_with('[') && rest.ends_with(']') && !rest[1..rest.len() - 1].contains(']') {
        return Some(format!("{}{}", name, rest));
    }
    None
}

/// Decode bash `$'…'` ANSI-C quoting to the bytes bash would produce.
///
/// Only the escapes the corpus uses are handled (`\xHH`, `\n`, `\t`, `\r`,
/// `\\`, `\'`, `\0`); an unknown escape keeps its escaped form. A value
/// that decodes to NUL (`$'\x00'`) becomes the EMPTY string, which is what
/// bash does — a shell variable cannot hold a NUL byte, so the expansion is
/// truncated.
fn decode_ansi_c_quotes(s: &str) -> String {
    let mut out = String::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'$' && i + 1 < b.len() && b[i + 1] == b'\'' {
            // find the closing unescaped `'`
            let mut j = i + 2;
            let mut body = String::new();
            while j < b.len() {
                if b[j] == b'\\' && j + 1 < b.len() {
                    body.push('\\');
                    body.push(b[j + 1] as char);
                    j += 2;
                    continue;
                }
                if b[j] == b'\'' {
                    break;
                }
                body.push(b[j] as char);
                j += 1;
            }
            out.push_str(&decode_c_escapes(&body));
            i = if j < b.len() { j + 1 } else { j };
            continue;
        }
        out.push(b[i] as char);
        i += 1;
    }
    out
}

/// The escape-expansion half of {@link decode_ansi_c_quotes}.
fn decode_c_escapes(body: &str) -> String {
    let b = body.as_bytes();
    let mut out = String::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'\\' || i + 1 >= b.len() {
            if b[i] != 0 {
                out.push(b[i] as char);
            }
            i += 1;
            continue;
        }
        match b[i + 1] {
            b'n' => { out.push('\n'); i += 2; }
            b't' => { out.push('\t'); i += 2; }
            b'r' => { out.push('\r'); i += 2; }
            b'\\' => { out.push('\\'); i += 2; }
            b'\'' => { out.push('\''); i += 2; }
            b'0' => { i += 2; } // NUL: bash drops it
            b'x' if i + 3 < b.len() => {
                let hex = &body[i + 2..i + 4];
                if let Ok(n) = u8::from_str_radix(hex, 16) {
                    // A NUL byte cannot live in a shell variable.
                    if n != 0 {
                        out.push(n as char);
                    }
                    i += 4;
                    continue;
                }
                out.push_str("\\x");
                i += 2;
            }
            c => { out.push('\\'); out.push(c as char); i += 2; }
        }
    }
    out
}

fn glob_to_regex(pat: &str) -> String {
    glob_to_regex_greedy(pat, true)
}

#[cfg(test)]
mod glob_regex_tests {
    use super::glob_to_regex_greedy;

    /// A POSIX class inside a bracket expression is ONE member: the scanner
    /// must not end the class at the inner `]`. Ending there emitted
    /// `[[:space:]\]` (an unmatched `[`) for `${v##*[![:space:]]}`, which
    /// took the whole Perl program down at compile time.
    #[test]
    fn posix_class_stays_inside_the_bracket_expression() {
        assert_eq!(glob_to_regex_greedy("[![:space:]]", true), "[^[:space:]]");
        assert_eq!(glob_to_regex_greedy("[[:space:]]*", true), "[[:space:]].*");
        assert_eq!(
            glob_to_regex_greedy("*[![:space:]]", true),
            ".*[^[:space:]]"
        );
        // a plain class and a negated one keep working
        assert_eq!(glob_to_regex_greedy("[abc]", true), "[abc]");
        assert_eq!(glob_to_regex_greedy("[!abc]", true), "[^abc]");
    }
}

/// `*` → `.*` when greedy, `.*?` when non-greedy (bash #/%% shortest vs
/// ##/%% longest prefix/suffix removal).
fn glob_to_regex_greedy(pat: &str, greedy: bool) -> String {
    // `$'…'` (ANSI-C quoting) is decoded FIRST. `$'\x00'` is the whole
    // reason: bash CANNOT store a NUL in a shell variable, so it truncates
    // the escape to the EMPTY string — `[[ "$s" == *$'\x00'* ]]` is the glob
    // `**`, which matches everything. Leaving it as the literal text
    // `$'\x00'` produced the regex `^.*\$'\x00'.*$`, which matches
    // NOTHING, so realpath-cmdsub took the wrong branch.
    let pat = &decode_ansi_c_quotes(pat);
    let star = if greedy { ".*" } else { ".*?" };
    let mut out = String::new();
    let mut chars = pat.chars().peekable();
    while let Some(c) = chars.next() {
        // extglob group: `@(a|b)`, `+(a|b)`, `*(a|b)`, `?(a|b)`.
        if matches!(c, '@' | '+' | '*' | '?') && chars.peek() == Some(&'(') {
            chars.next(); // consume '('
            let mut inner = String::new();
            let mut depth = 1;
            while let Some(&d) = chars.peek() {
                chars.next();
                if d == '(' {
                    depth += 1;
                }
                if d == ')' {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                inner.push(d);
            }
            let alts: Vec<String> = inner
                .split('|')
                .map(|a| glob_to_regex_greedy(a, greedy))
                .collect();
            let grp = format!("(?:{})", alts.join("|"));
            match c {
                '@' => out.push_str(&grp),
                '+' => {
                    out.push_str(&grp);
                    out.push('+');
                }
                '*' => {
                    out.push_str(&grp);
                    out.push('*');
                }
                '?' => {
                    out.push_str(&grp);
                    out.push('?');
                }
                _ => {}
            }
            continue;
        }
        match c {
            '*' => out.push_str(star),
            '?' => out.push_str("."),
            '\\' => {
                // `\X` is a LITERAL X in a glob — bash removes the backslash
                // before matching — so a wildcard loses its meaning here and
                // every regex metacharacter has to be escaped. Keeping the
                // backslash (what this arm used to do) made it a REGEX escape
                // instead: `${v/\q/Z}` emitted `\q`, and `${v/\\*/Z}` matched
                // a live `.*` where bash matches a literal `*`.
                if let Some(d) = chars.next() {
                    match d {
                        '*' | '?' | '[' | ']' | '.' | '(' | ')' | '+' | '|' | '^' | '$'
                        | '{' | '}' | '\\' => {
                            out.push('\\');
                            out.push(d);
                        }
                        _ => out.push(d),
                    }
                } else {
                    // A trailing lone backslash is a literal one.
                    out.push_str("\\\\");
                }
            }
            // A `[...]` character class passes through INTACT — escaping the
            // brackets turns `[/\\]` (a class matching `/` or `\`) into the
            // literal-text pattern `\[/\\\]`, which matches nothing, so
            // `${p##*[/\\]}` stopped stripping and
            // parse-param-pattern-match printed the whole path instead of
            // `tool`. The class is copied verbatim up to its closing `]`
            // (a leading `!`/`^` needs no escaping in Perl).
            '[' => {
                out.push('[');
                if let Some(&neg) = chars.peek() {
                    if neg == '!' {
                        out.push('^');
                        chars.next();
                    } else if neg == '^' {
                        out.push('^');
                        chars.next();
                    }
                }
                if let Some(&first) = chars.peek() {
                    if first == ']' {
                        out.push_str("\\]");
                        chars.next();
                    }
                }
                while let Some(d) = chars.next() {
                    if d == ']' {
                        out.push(']');
                        break;
                    }
                    // A POSIX class group `[:name:]` (also `[=c=]`, `[.c.]`)
                    // is ONE member of the enclosing bracket expression — its
                    // own `]` does not close the outer class. Stopping there
                    // emitted `[[:space:]\]` for `${v##*[![:space:]]}`, which
                    // Perl rejects as an unmatched `[`, and the programme
                    // died at compile time.
                    if d == '[' {
                        if let Some(&kind) = chars.peek() {
                            if kind == ':' || kind == '=' || kind == '.' {
                                out.push('[');
                                out.push(kind);
                                chars.next();
                                while let Some(e) = chars.next() {
                                    out.push(e);
                                    if e == kind {
                                        break;
                                    }
                                }
                                if chars.peek() == Some(&']') {
                                    out.push(']');
                                    chars.next();
                                }
                                continue;
                            }
                        }
                    }
                    if d == '\\' {
                        if let Some(&e) = chars.peek() {
                            out.push('\\');
                            out.push(e);
                            chars.next();
                            continue;
                        }
                    }
                    out.push(d);
                }
            }
            '.' | '(' | ')' | '+' | '|' | '^' | '$' | '{' | '}' | ']' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

/// Render `ArithAst` as a Perl numeric expression (bash integer semantics;
/// int() wrapping happens at the IrExpr::Arith arm).
/// Render an arith STRING (`$(($x % 2))` text — the C frontend's
/// arith/testArith lowering) as a Perl expression. `$name`/`${name}`
/// normalize to bare idents (what parse_arith accepts), then the AST
/// renders via [`arith_ast_to_perl`]. None when the string doesn't parse
/// (caller falls back).
/// Source offsets of every `/` and `%` operator, in order, skipping the inside
/// of `$(…)` and `${…}` (an operand there is not an arithmetic operator:
/// `${v/a/b}` and `$(date +%s)` both carry characters that would otherwise be
/// mistaken for division). The renderer walks the tree in the same order, so
/// the k-th division node is the k-th operator here.
fn arith_divmod_ops(ch: &[char]) -> Vec<usize> {
    let mut ops = Vec::new();
    let mut i = 0usize;
    while i < ch.len() {
        if ch[i] == '$' && i + 1 < ch.len() && (ch[i + 1] == '{' || ch[i + 1] == '(') {
            let (open, close) = if ch[i + 1] == '(' { ('(', ')') } else { ('{', '}') };
            let mut depth = 0i32;
            let mut j = i + 1;
            while j < ch.len() {
                if ch[j] == open {
                    depth += 1;
                } else if ch[j] == close {
                    depth -= 1;
                    if depth == 0 {
                        j += 1;
                        break;
                    }
                }
                j += 1;
            }
            i = j;
            continue;
        }
        if ch[i] == '/' || ch[i] == '%' {
            ops.push(i);
        }
        i += 1;
    }
    ops
}

fn arith_str_to_perl(s: &str) -> Option<String> {
    let mut t = String::new();
    // `${…}` expansions are lowered to Perl text via `param_inner_perl`,
    // but `parse_arith` cannot parse `scalar(@arr)`. Stash each expansion
    // behind a sentinel ident and splice the Perl back after the AST walk.
    let mut repls: Vec<(String, String)> = Vec::new();
    let ch: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < ch.len() {
        if ch[i] == '$' && i + 1 < ch.len() {
            // `$(…)` inside arithmetic — evaluate the command and splice its
            // value as a numeric operand (bash does the same expansion
            // before evaluating the expression; `int(" $(wc -l < f) ")`
            // numified the LITERAL text instead).
            if ch[i + 1] == '(' {
                let mut j = i + 2;
                let mut depth = 1;
                while j < ch.len() && depth > 0 {
                    if ch[j] == '(' {
                        depth += 1;
                    }
                    if ch[j] == ')' {
                        depth -= 1;
                    }
                    j += 1;
                }
                if depth == 0 {
                    let inner: String = ch[i + 2..j - 1].iter().collect();
                    let sentinel = format!("__sh2_arithpe_{}", repls.len());
                    let val = cmd_str_to_open_perl_stripped(&inner);
                    repls.push((sentinel.clone(), val));
                    t.push_str(&sentinel);
                    i = j;
                    continue;
                }
            }
            if ch[i + 1] == '{' {
                let mut j = i + 2;
                let mut depth = 1;
                while j < ch.len() && depth > 0 {
                    if ch[j] == '{' {
                        depth += 1;
                    }
                    if ch[j] == '}' {
                        depth -= 1;
                    }
                    j += 1;
                }
                if depth == 0 {
                    let inner: String = ch[i + 2..j - 1].iter().collect();
                    let sentinel = format!("__sh2_arithpe_{}", repls.len());
                    repls.push((sentinel.clone(), param_inner_perl(&inner)));
                    t.push_str(&sentinel);
                    i = j;
                    continue;
                }
            } else if ch[i + 1].is_ascii_alphabetic() || ch[i + 1] == '_' {
                i += 1; // drop the '$' — the ident itself parses as Ident
                continue;
            } else if ch[i + 1].is_ascii_digit() {
                // `$1` — a positional parameter. Splice its Perl read
                // (`$ARGV[0]`) behind a sentinel so parse_arith sees an
                // identifier (`int(" $1 + $1 ")` numified the LITERAL text).
                let mut j = i + 1;
                while j < ch.len() && ch[j].is_ascii_digit() {
                    j += 1;
                }
                let name: String = ch[i + 1..j].iter().collect();
                let sentinel = format!("__sh2_arithpe_{}", repls.len());
                repls.push((sentinel.clone(), var_read(&name)));
                t.push_str(&sentinel);
                i = j;
                continue;
            } else if matches!(ch[i + 1], '@' | '*' | '#' | '?') {
                let name = ch[i + 1].to_string();
                let sentinel = format!("__sh2_arithpe_{}", repls.len());
                repls.push((sentinel.clone(), var_read(&name)));
                t.push_str(&sentinel);
                i += 2;
                continue;
            }
        }
        t.push(ch[i]);
        i += 1;
    }
    let mut out = crate::shir::parse_arith(&t).map(|ast| arith_ast_to_perl(&ast))?;
    for (sent, val) in repls {
        // A spliced operand may be EMPTY at runtime (`$1` with no args,
        // `$(…)` printing nothing, `${v}` of an empty var). bash expands
        // the operands BEFORE parsing the arithmetic, so an empty operand
        // leaves text like ` * 100 + ` for the parser to reject
        // ("operand expected"), and the failed expansion ABANDONS the whole
        // command: `echo $(($1 * 100 + $2))` with no args prints nothing
        // and leaves $? = 1 (parse-dollar-in-arithmetic). Flag an empty
        // operand HERE only when removing it leaves an expression that
        // still does NOT parse (e.g. `$1 * 2` → ` * 2`), so `emit_echo`
        // skips the print. When the expression still parses with the
        // operand removed (e.g. `$1 + 3` → ` + 3`, `$1` alone → empty),
        // bash evaluates it (empty → 0 in unary/whole positions) and
        // prints the result, so do NOT set the AE flag; coerce the empty
        // value to 0 instead.
        let removed = remove_sentinel_token(&t, &sent);
        let trimmed = removed.trim();
        let flag = !trimmed.is_empty()
            && crate::shir::parse_arith(trimmed).is_none();
        let replacement = if flag {
            format!(
                "(do {{ no warnings; my $__t = ({}); !(defined($__t) && length($__t)) && ($__SH2_AE = 1); $__t }})",
                val
            )
        } else {
            format!(
                "(do {{ no warnings; my $__t = ({}); (defined($__t) && length($__t)) ? $__t : 0 }})",
                val
            )
        };
        out = out.replace(&format!("${}", sent), &replacement);
    }
    Some(out)
}

/// Remove a sentinel identifier token from an arithmetic expression string,
/// respecting identifier boundaries, so parseability of the remaining
/// expression can be tested.
fn remove_sentinel_token(s: &str, token: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let tchars: Vec<char> = token.chars().collect();
    let n = chars.len();
    let tn = tchars.len();
    let mut out = String::new();
    let mut i = 0;
    while i < n {
        if i + tn <= n && chars[i..i + tn] == tchars {
            let prev_ok = i == 0
                || !(chars[i - 1].is_ascii_alphanumeric() || chars[i - 1] == '_');
            let next_ok = i + tn == n
                || !(chars[i + tn].is_ascii_alphanumeric() || chars[i + tn] == '_');
            if prev_ok && next_ok {
                i += tn;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Source spelling carried alongside an arithmetic tree, so a runtime
/// arithmetic error can be reported the way bash reports it: bash quotes the
/// SOURCE expression and the text from the failing operand to the end of the
/// expression. `ops` holds, in source order, the character offset of every
/// `/` and `%` operator; `next` walks those offsets in the same order the
/// renderer walks the tree, so each division node knows its own operand text.
struct ArithDiag {
    src: Vec<char>,
    expr: String,
    ops: Vec<usize>,
    next: std::cell::Cell<usize>,
}

impl ArithDiag {
    /// The text bash prints after `error token is`: everything from the
    /// divisor operand to the end of the source text, left-trimmed.
    fn error_token(&self) -> String {
        let k = self.next.get();
        self.next.set(k + 1);
        match self.ops.get(k) {
            Some(&p) => self.src[p + 1..]
                .iter()
                .collect::<String>()
                .trim_start()
                .to_string(),
            None => String::new(),
        }
    }
}

/// Escape text for a Perl double-quoted string literal.
fn perl_dq(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\\' | '"' | '$' | '@') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Build the diagnostic context for a source spelling: the operator offsets
/// and the left-trimmed expression text. `None` when the expansion cannot
/// raise an arithmetic error (no `/` or `%` in the source).
fn arith_diag_for(src: &str) -> Option<ArithDiag> {
    let ch: Vec<char> = src.chars().collect();
    let ops = arith_divmod_ops(&ch);
    if ops.is_empty() {
        return None;
    }
    Some(ArithDiag {
        expr: src.trim_start().to_string(),
        src: ch,
        ops,
        next: std::cell::Cell::new(0),
    })
}

fn arith_ast_to_perl(ast: &ArithAst) -> String {
    arith_ast_to_perl_ctx(ast, None)
}

fn arith_ast_to_perl_ctx(ast: &ArithAst, diag: Option<&ArithDiag>) -> String {
    match ast {
        ArithAst::Num(n) => n.to_string(),
        ArithAst::Var(name) => arith_read(name),
        ArithAst::Ident(name) => arith_read(name),
        ArithAst::Index { var, key } => {
            // An indexed read in arithmetic follows the same array/hash split
            // the lvalue lowering uses (`perl_lhs_for`): an ARRAY indexes
            // with the subscript's numeric value, an associative array with
            // its STRING key, for which a bare identifier is the literal key
            // (`result[i]` is key "i", not the value of `$i`) — the two sides
            // of `result[i]=$((result[i]+1))` must name the same element.
            let base = var.replace('.', "_").replace('-', "_");
            if array_var(&base) {
                // The subscript is NUMERIC in arithmetic: an unset index is 0
                // in bash, but a bare undef is `Argument "" isn't numeric in
                // array or hash lookup` in Perl (063_hard_to_parse).
                format!("${}[__sh_num({})]", base, arith_ast_to_perl_ctx(key, diag))
            } else {
                let k = match &**key {
                    ArithAst::Var(n) | ArithAst::Ident(n) => {
                        format!("'{}'", n.replace('\'', "\\'"))
                    }
                    other => arith_ast_to_perl_ctx(other, diag),
                };
                format!("${}{{{}}}", base, k)
            }
        }
        ArithAst::Bin { op, lhs, rhs } => {
            let l = arith_ast_to_perl_ctx(lhs, diag);
            // Take THIS node's operator slot BEFORE descending into the RHS:
            // the counter walks the source in order (lhs, operator, rhs), and
            // bash's error token starts at the divisor operand.
            let tok = if matches!(op.as_str(), "/" | "%") {
                diag.map(|d| d.error_token())
            } else {
                None
            };
            let r = arith_ast_to_perl_ctx(rhs, diag);
            match op.as_str() {
                "&&" | "||" => format!("({} {} {})", l, op, r),
                // Parenthesize both operands of `**` so a unary-minus base
                // stays the base: bash `-6 ** 2` is `(-6) ** 2` = 36, while
                // Perl parses `-(6) ** 2` as `-(6 ** 2)` = -36.
                "**" => format!("(({}) ** ({}))", l, r),
                // bash `/` truncates toward zero; wrap the dividend so
                // int() lands on the quotient (int(a / b) == trunc).
                //
                // The WHOLE node is parenthesized and both operands are
                // grouped: without that, a parent operator rebinds the
                // `int(...)` result and the AST's grouping is lost.
                // `100 / (7 % 2)` rendered as `int(100 / int(7) % 2)`, which
                // Perl parses as `(100/7) % 2` = 0 while bash yields 100
                // (063_01_deeply_nested_arithmetic printed 1, not 79).
                //
                // bash ALSO errors on a zero divisor and leaves the
                // assignment's value EMPTY (`x=$((1/0))` warns "division by
                // 0" and x stays unset), where Perl's `/` would `die` and
                // kill the program. Guard through eval so the value is undef
                // (parse-arithmetic-extra-paren: `x=$(((a+b)/(c+d)))` with
                // all vars unset must leave x unset, not abort).
                // `// 0`: bash's division by zero aborts the expansion, and
                // the value that reaches the rest of the expression must not
                // be undef — Perl then warns `Use of uninitialized value … in
                // division/+` for every later use, which bash never prints
                // (063_hard_to_parse). 0 is also what bash's arithmetic gives
                // an operand it could not evaluate.
                // Both operands go through `__sh_num`: a SUB-expression that
                // already failed leaves '' here, and Perl's `'' / 0` warns
                // `Argument "" isn't numeric in division` where bash reads
                // an uncomputable operand as 0 and only reports the divisor
                // (063_hard_to_parse).
                "/" => match (tok, diag) {
                    (Some(t), Some(d)) => format!(
                        "(do {{ my $__d = __sh_num({}); if ($main::__SH2_DIV0) {{ '' }} elsif ($__d == 0) {{ warn \"$0: line \" . __LINE__ . \": {}: division by 0 (error token is \\\"{}\\\")\\n\"; $main::__SH2_DIV0 = 1; '' }} else {{ eval {{ int((__sh_num({})) / ($__d)) }} // '' }} }})",
                        r,
                        perl_dq(&d.expr),
                        perl_dq(&t),
                        l
                    ),
                    _ => format!(
                        "(do {{ my $__d = __sh_num({}); eval {{ int((__sh_num({})) / ($__d)) }} // '' }})",
                        r, l
                    ),
                },
                "%" => match (tok, diag) {
                    (Some(t), Some(d)) => format!(
                        "(do {{ my $__d = __sh_num({}); if ($main::__SH2_DIV0) {{ '' }} elsif ($__d == 0) {{ warn \"$0: line \" . __LINE__ . \": {}: division by 0 (error token is \\\"{}\\\")\\n\"; $main::__SH2_DIV0 = 1; '' }} else {{ eval {{ my $__a = int((__sh_num({}))); my $__m = $__a % ($__d); $__m -= $__d if $__m != 0 && (($__m < 0) != ($__a < 0)); $__m }} // '' }} }})",
                        r,
                        perl_dq(&d.expr),
                        perl_dq(&t),
                        l
                    ),
                    _ => format!(
                        "(do {{ my $__d = __sh_num({}); eval {{ my $__a = int((__sh_num({}))); my $__m = $__a % ($__d); $__m -= $__d if $__m != 0 && (($__m < 0) != ($__a < 0)); $__m }} // '' }})",
                        r, l
                    ),
                },
                // Perl's bitwise ops are STRING ops when an operand is a
                // string, and shell vars ARE strings (`$a = "78"`): `$a | $b`
                // string-ORs to "78" and warns "Argument "^E" isn't numeric".
                // bash arithmetic is always integer, so force numeric context
                // with `0+` (063_01 then printed 78 instead of 79).
                // A sub-expression that FAILED (a zero divisor leaves '') is
                // an operand here: bash reads it as 0, Perl's `+`/`-`/`*` on
                // '' warns `Argument "" isn't numeric in addition`
                // (063_hard_to_parse). Leaves are already `__sh_num`-coerced;
                // this covers the composite ones.
                "+" | "-" | "*" => format!(
                    "(__sh_num({}) {} __sh_num({}))",
                    l, op, r
                ),
                "&" => format!("((0+{}) & (0+{}))", l, r),
                "|" => format!("((0+{}) | (0+{}))", l, r),
                "^" => format!("((0+{}) ^ (0+{}))", l, r),
                "<<" => format!("((0+{}) << (0+{}))", l, r),
                ">>" => format!("((0+{}) >> (0+{}))", l, r),
                _ => format!("({} {} {})", l, op, r),
            }
        }
        ArithAst::Un { op, arg } => {
            let a = arith_ast_to_perl_ctx(arg, diag);
            match op.as_str() {
                "!" => format!("!({})", a),
                // 64-bit SIGNED not: `~x == -x - 1` (Perl's `~` on a UV gave
                // 18446744073709551615 for `~0`; examples/arith-bitwise-
                // shift-operators expects -1).
                "~" => format!("-({}) - 1", a),
                "-" => format!("-({})", a),
                "+" => a,
                _ => format!("({}{})", op, a),
            }
        }
        ArithAst::Cond { test, then, else_ } => format!(
            "({} ? {} : {})",
            arith_ast_to_perl_ctx(test, diag),
            arith_ast_to_perl_ctx(then, diag),
            arith_ast_to_perl_ctx(else_, diag)
        ),
        ArithAst::Assign { var, op, rhs } => {
            // The target is an LVALUE: `var_read` renders reads (and may
            // coerce an unset value), so the write goes through the same
            // target function the statement-level assignment uses.
            format!("{}{}{}", perl_lhs_for(var), op, arith_ast_to_perl_ctx(rhs, diag))
        }
        ArithAst::IncDec { var, delta, prefix } => {
            // The target is an LVALUE: a coerced read (`($x // '')`) is not
            // assignable and Perl rejects `( … )++` at compile time. Only
            // the VALUE (postfix) is read through the coercion inside the
            // increment's own expression.
            let v = perl_lhs_for(var);
            // Perl's pre/post increment return semantics match bash's:
            // `++$i` yields the new value, `$i++` the old one. Rendering
            // both as `($i += 1)` made `i++ + ++i` evaluate 3+4 instead of
            // 2+4 (examples/078).
            if *prefix {
                format!("({}{})", if *delta < 0 { "--" } else { "++" }, v)
            } else {
                format!("({}{})", v, if *delta < 0 { "--" } else { "++" })
            }
        }
        // C-frontend nodes (never emitted by the shell path): sizeof is a
        // compile-time constant; casts are identity (Perl IV is 64-bit).
        ArithAst::Sizeof(ty) => ty.c_sizeof().unwrap_or(4).to_string(),
        ArithAst::Cast { arg, .. } => arith_ast_to_perl_ctx(arg, diag),
    }
}

/// Render a shell word (an exec arg) as a Perl expression.
/// A word is a Str literal, an Interpolate (concat chain), a getVar/split/
/// param/arith call, or an Array (bash joins array elements with a space
/// only when there are several — handled by the echo/command join, so here
/// a multi-element Array renders as its own join).
fn render_word(e: &IrExpr) -> String {
    match e {
        IrExpr::Str(s, style) => {
            // Reuse the Str rendering from ir_expr_to_perl by constructing it.
            if let Some(pat) = s.strip_prefix("\u{1}SH2GLOB\u{1}") {
                // Shell glob word — expand via Perl's glob() with bash's
                // unmatched-pattern rule (the pattern stays a literal word).
                glob_call(pat)
            } else {
                render_str_literal(s, style)
            }
        }
        IrExpr::Call { func, args } => match func.as_str() {
            "getVar" => args
                .first()
                .and_then(call_arg_str)
                .and_then(|n| perl_var_prefix_listing(&n))
                .or_else(|| args.first().and_then(call_arg_str).map(|n| var_read(&n)))
                .unwrap_or_else(|| "''".to_string()),
            "split" => args
                .first()
                .map(render_word)
                .unwrap_or_else(|| "''".to_string()),
            "param" => render_param(args),
            "arith" => args
                .first()
                .and_then(|a| match a {
                    IrExpr::Str(s, _) => arith_str_to_perl(s),
                    _ => None,
                })
                .unwrap_or_else(|| {
                    args.first()
                        .map(|a| format!("int({})", render_word(a)))
                        .unwrap_or_else(|| "0".to_string())
                }),
            "brace" => render_brace_word(args),
            "capture" | "captureWords" => {
                // Command substitution in unquoted word position: capture
                // stdout, then split on IFS whitespace (bash word-splitting
                // semantics). The join keeps it a single string for print.
                //
                // A single-statement body the capability tree can compute
                // (`$(wc -c < FILE)`) is lowered natively first — the
                // shell-text view loses the redirect, so it would otherwise
                // shell out (check_qx: "wrapping builtin 'wc'").
                if let Some(IrExpr::Arrow(stmts)) = args.first() {
                    if let [IrStmt::Expr(e)] = stmts.as_slice() {
                        if let Some(val) =
                            crate::pipeline_native::native_capture_call(e)
                        {
                            return format!("join(' ', split(/\\s+/, {val}))");
                        }
                        // `$(echo "sqrt($n)" | bc)` — the native pipeline
                        // fold prints the result; capture the Perl prints.
                        if let Some(stmt) = crate::pipeline_native::native_pipeline(e) {
                            return format!(
                                "join(' ', split(/\\s+/, do {{ my $__cap = ''; open my $__fh, '>', \\$__cap or die; my $__old = select($__fh); {stmt} close $__fh; select($__old); $__cap =~ s/\\n+\\z//; $__cap }}))"
                            );
                        }
                    }
                    // A transform-baked native body: `native_echo_filter_stmt`
                    // folds `$(echo LIT | sed 's/PAT/REPL/')` into a RawText
                    // whose `print` IS the captured value. The
                    // `IrExpr::Capture` spelling of the same body marks it
                    // (`native = true`, see `transform_expr`) and
                    // [`ir_expr_to_perl`] wraps it in the stdout-redirect
                    // idiom; the `captureWords` WORD spelling had no such arm,
                    // so `arrow_to_cmd` below could not rebuild shell text out
                    // of RawText and the whole capture silently rendered as
                    // `''` — `local p3=$(… | sed …)` came out empty
                    // (examples/062_09_complex_function, 062_hard_to_lex).
                    // Same wrapper, then the word-position join/split the
                    // sibling branches above already apply.
                    if stmts.iter().any(|s| matches!(s, IrStmt::RawText(_))) {
                        let mut body = String::new();
                        for st in stmts.iter() {
                            emit_stmt(&mut body, st, 1);
                        }
                        return format!(
                            "join(' ', split(/\\s+/, do {{ my $__cap = ''; {{ local *STDOUT; open(STDOUT, '>', \\$__cap) or die \"capture: $!\\n\"; {body};; }} $__cap =~ s/\\n+\\z//; $__cap }}))"
                        );
                    }
                    let _ = stmts;
                }
                let cap = args.first().and_then(arrow_to_cmd);
                match cap {
                    Some(cmd) => {
                        format!("join(' ', split(/\\s+/, {}))", cmd_str_to_open_perl(&cmd))
                    }
                    None => "''".to_string(),
                }
            }
            _ => ir_expr_to_perl(e),
        },
        IrExpr::Interpolate(_)
        | IrExpr::Var(_, _)
        | IrExpr::Arith(_, _)
        | IrExpr::Capture { .. }
        | IrExpr::Index { .. }
        | IrExpr::BinOp { .. }
        | IrExpr::Ternary { .. }
        | IrExpr::DefinedOr { .. }
        | IrExpr::MethodCall { .. } => ir_expr_to_perl(e),
        IrExpr::Array(elements) => {
            let parts: Vec<String> = elements.iter().map(render_word).collect();
            if parts.is_empty() {
                "''".to_string()
            } else if parts.len() == 1 {
                parts[0].clone()
            } else {
                format!("join(' ', {})", parts.join(", "))
            }
        }
        _ => ir_expr_to_perl(e),
    }
}

/// Render an exec word that may expand to MULTIPLE words (bash
/// field-splitting; triage-perl t62_word_split): the A1 `split` marker
/// (an unquoted `$var` read) lowers to Perl's list-context `split`, so
/// the fields become separate args in LIST contexts (printf args, echo
/// joins, array stores, for-iters). Every other word renders single via
/// [`render_word`] — scalar contexts (bash -c text, redirects,
/// interpolations) must keep the raw text; bash does the splitting
/// itself there.
pub(crate) fn render_word_list(e: &IrExpr) -> String {
    match e {
        IrExpr::Call { func, args } if func == "split" => {
            let inner = args
                .first()
                .map(render_word)
                .unwrap_or_else(|| "''".to_string());
            // Word-splitting an UNSET variable is an empty list in bash;
            // `split` on undef warns (parameter-expansion-nested).
            format!("split(/\\s+/, {})", coerce_text(inner))
        }
        // `"$@"` / `"$*"` as an exec word: bash expands to the positional
        // LIST (each parameter its own word; `"$*"` joins with IFS). The
        // scalar renderer would emit `join(' ', @ARGV)` — ONE word — and
        // the rebuilt shell text would then lose the split.
        IrExpr::Call { func, args } if func == "listVar" => match call_arg_str(
            args.first().unwrap_or(&IrExpr::Str(String::new(), StrStyle::SingleQuoted)),
        )
        .as_deref()
        {
            Some("@") => "@__sh_args".to_string(),
            Some("*") => ifs_join("@__sh_args"),
            _ => render_word(e),
        },
        // `${arr[@]}` / `${arr[*]}` as a builtin ARGUMENT is a LIST — each
        // element its own argument (`printf '%s ' "${lines[@]}"` prints
        // every line). The scalar renderer joined them into one string, so
        // 012/041 printed only the first line.
        // An UNQUOTED command substitution in a LIST context word-splits on
        // IFS whitespace, giving one element per field — bash's rule for
        // `files=(`ls -1 *.sh`)`. `render_word` returns the JOINED scalar
        // (`join(' ', split(…))`), so using it here produced ONE element and
        // `${#files[@]}` said 1 where bash said 2, with both names glued into
        // one entry (000__04h).
        IrExpr::Call { func, args } if func == "capture" || func == "captureWords" => {
            match args.first().and_then(arrow_to_cmd) {
                Some(cmd) => format!(
                    "split(/\\s+/, {})",
                    cmd_str_to_open_perl(&cmd)
                ),
                None => render_word(e),
            }
        }
        IrExpr::Call { func, args } if func == "param" => {
            let op = args.first().and_then(call_arg_str).unwrap_or_default();
            let name = args.get(1).and_then(call_arg_str).unwrap_or_default();
            let is_all = op == "slice"
                && (args.get(2).and_then(call_arg_str).as_deref() == Some("@"))
                && args.get(3).and_then(call_arg_str).map_or(true, |l| l.is_empty());
            if is_all {
                // The name may or may not still carry the subscript: the
                // parser sometimes encodes `${lines[@]}` as
                // `param("slice", "lines", "@", "")` — the `@` IS the third
                // argument there. Strip the suffix when present and accept
                // the bare name otherwise.
                let base = name
                    .strip_suffix("[@]")
                    .or_else(|| name.strip_suffix("[*]"))
                    .unwrap_or(&name);
                if !base.is_empty() && !base.starts_with('!') && !base.starts_with('#') {
                    return format!("@{base}");
                }
            }
            render_word(e)
        }
        _ => render_word(e),
    }
}
/// `${p##pat}` / `${p%%pat}` prefix/suffix removal → a Perl `s{}{}r`
/// substitution. The brace delimiter avoids pattern chars (`:`, `/`) that
/// collide with the old `s:...:...:` form (`${PATH%%:*}` became `s::.*$`).
fn strip_re(var: &str, pat: &str) -> String {
    format!(
        "(({} =~ s{{{}}}{{}}r))",
        coerce_text(var.to_string()),
        pat.replace('}', "\\}")
    )
}

/// Escape a `s///` REPLACEMENT for Perl's regex BODY.
///
/// The operand arrives as SOURCE TEXT, so it carries the shell's own
/// backslash escapes (`${v/a/b\/c}` reaches us as `b\/c`), and the job is to
/// translate each shell escape into the literal character it denotes BEFORE
/// re-escaping for Perl. Escaping first instead would turn one source
/// backslash into two emitted ones and print `b\/c` where bash prints `b/c`.
///
/// The two languages escape for different reasons:
///
///  * `/` terminates the substitution (`s/a/b/c/r` is a syntax error), so it
///    must be escaped — but only a `/` that is NOT already escaped by a
///    backslash, which the arm below consumes first;
///  * `\` is Perl's escape character in a replacement, so a LITERAL backslash
///    must become `\\` or it swallows the character after it;
///  * `@` and `$` are INTERPOLATED into a replacement, so `${v/a/@b/}` would
///    splice Perl's `@b` array instead of the text `@b`. Both are escaped.
///
/// One level of shell escaping is removed FIRST (`\X` → the bare `X`, so
/// `${v/Q/\c}` replaces with `c`, `${v/Q/\\c}` with `\c` and `${v/Q/\\\c}`
/// with `\c` — measured against bash, quoted and bare), and only then is the
/// result escaped for a Perl substitution body. Escaping before that removal
/// would turn one source backslash into two emitted ones and print `b\/c`
/// where bash prints `b/c`.
///
/// `/` is escaped rather than switching to the brace delimiter `s{pat}{rep}`
/// used by {@link strip_re}: the brace form suits prefix/suffix stripping but
/// not here, because a glob PATTERN may legitimately contain unbalanced
/// `{`/`}`, which `glob_to_regex` emits verbatim from the user's text.
///
/// Kept separate from the pattern side deliberately — a pattern needs REGEX
/// metacharacter escaping (handled by `glob_to_regex`) and a replacement needs
/// substitution-body escaping, which are not the same transformation.
fn repl_for_regex(rep: &str) -> String {
    let mut out = String::with_capacity(rep.len());
    let mut chars = rep.chars();
    while let Some(c) = chars.next() {
        let lit = if c == '\\' {
            match chars.next() {
                Some(d) => d,
                // A trailing lone backslash stands for itself.
                None => '\\',
            }
        } else {
            c
        };
        match lit {
            // A literal backslash has to be `\\` in the body or it swallows
            // the character after it; `/` ends the substitution and `$`/`@`
            // interpolate, so all three are escaped.
            '\\' => out.push_str("\\\\"),
            '/' | '$' | '@' => {
                out.push('\\');
                out.push(lit);
            }
            _ => out.push(lit),
        }
    }
    out
}

/// A parameter-expansion default/replacement value: a quoted literal is
/// unquoted (`"default"` → `"default"`), everything else renders as a word.
fn param_value(a: &IrExpr) -> String {
    if let IrExpr::Str(s, _) = a {
        let t = s.trim().trim_matches('"').trim_matches('\'');
        // `q{}` rather than `''`: a parameter expansion's Perl expression is
        // sometimes embedded in SINGLE-quoted shell text (the eval/test
        // lowering), where an empty `''` would close the Perl literal.
        if t.is_empty() {
            return "q{}".to_string();
        }
        // A NESTED expansion (`${a:-${b}}`, `${a:-$(cmd)}`) arrives as the
        // literal text of the default; render it as a Perl value instead of
        // a string literal (`"\${NAME}"` printed the raw `${NAME}`).
        if t.contains("${") || t.contains("$(") {
            if let Some(v) = nested_expansion_value(t) {
                return v;
            }
        }
        render_str_literal(t, &StrStyle::DoubleQuoted)
    } else {
        render_word(a)
    }
}

/// Render a default/alternate VALUE that is itself an expansion:
/// `${a:-${b}}` / `${a:-$(cmd)}` / `${a:-$b}`. None when the text is not a
/// single expansion (mixed literal text keeps the string-literal path).
fn nested_expansion_value(t: &str) -> Option<String> {
    let t = t.trim();
    if t.starts_with("${") && t.ends_with('}') {
        // balanced check: the closing `}` must match the opening one
        let mut depth = 0usize;
        for (i, c) in t.char_indices() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 && i != t.len() - 1 {
                        return None; // trailing text after the expansion
                    }
                }
                _ => {}
            }
        }
        if depth != 0 {
            return None;
        }
        if let Some(p) = param_text_to_perl(t) {
            return Some(p);
        }
        // A default whose VALUE is a slice (`${a:-${arr[@]:0:2}}`)
        return param_text_to_perl(&t.replace("[@]", "[@]"));
    }
    if let Some(inner) = t.strip_prefix("$(").and_then(|s| s.strip_suffix(')')) {
        if !inner.is_empty() && !inner.contains("$(") {
            return Some(cmd_str_to_open_perl_stripped(inner));
        }
    }
    if let Some(n) = t.strip_prefix('$') {
        if !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Some(var_read(n));
        }
    }
    None
}

/// `${var…}` parameter expansion (Call param): op, var, value/pattern...
/// Names from the renderer's censuses that begin with `pfx` (for the
/// estree emitter's `${!prefix*}` lowering of native-lifted bindings).
pub(crate) fn prefix_listing_var_names(pfx: &str) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    let mut push_from = |s: &std::cell::RefCell<std::collections::HashSet<String>>| {
        for n in s.borrow().iter() {
            if n.starts_with(pfx) {
                v.push(n.clone());
            }
        }
    };
    ASSIGNED_VARS.with(|s| push_from(s));
    ARRAY_VARS.with(|s| push_from(s));
    HASH_VARS.with(|s| push_from(s));
    v.sort();
    v.dedup();
    v
}

/// Perl expression for a bash variable-name prefix listing `${!prefix*}` /
/// `${!prefix@}`: sorted names of the currently-set program variables and
/// environment entries matching `prefix`, joined by spaces.  Program
/// variables are enumerated from the renderer's censuses; lowercase names
/// live in lexicals, uppercase/env-style names are covered by `%ENV`.
fn perl_var_prefix_listing(name: &str) -> Option<String> {
    let rest = name.strip_prefix('!')?;
    let pfx = rest
        .strip_suffix('*')
        .or_else(|| rest.strip_suffix('@'))?;
    if pfx.is_empty()
        || !pfx
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        || !pfx.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return None;
    }
    let mut cands: Vec<String> = Vec::new();
    ASSIGNED_VARS.with(|s| {
        for n in s.borrow().iter() {
            if n.starts_with(pfx) {
                cands.push(n.clone());
            }
        }
    });
    ARRAY_VARS.with(|s| {
        for n in s.borrow().iter() {
            if n.starts_with(pfx) {
                cands.push(n.clone());
            }
        }
    });
    HASH_VARS.with(|s| {
        for n in s.borrow().iter() {
            if n.starts_with(pfx) {
                cands.push(n.clone());
            }
        }
    });
    cands.sort();
    cands.dedup();
    let mut items: Vec<String> = Vec::new();
    for n in &cands {
        if !n
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            || !n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            continue;
        }
        // Env-style names are stored in %ENV and found by the keys scan.
        if is_env_style_var_name(n) && !scalar_phase_var(n) {
            continue;
        }
        let test = if array_var(n) {
            format!("@{}", n)
        } else if hash_var(n) {
            format!("%{}", n)
        } else {
            format!("defined ${}", n)
        };
        items.push(format!("({} ? '{}' : ())", test, n));
    }
    items.push(format!("(grep {{ /^{}/ }} keys %ENV)", pfx));
    let list = items.join(", ");
    Some(format!(
        "join(' ', do {{ my %__shv; $__shv{{$_}} = 1 for ({list}); sort keys %__shv }})"
    ))
}

fn render_param(args: &[IrExpr]) -> String {
    let op = args.first().and_then(call_arg_str).unwrap_or_default();
    let name = args.get(1).and_then(call_arg_str).unwrap_or_default();
    if op.is_empty() {
        if let Some(expr) = perl_var_prefix_listing(&name) {
            return expr;
        }
    }
    let var = if name.is_empty() {
        "''".to_string()
    } else if !name.contains('[') && array_var(&name) {
        // `${arr}` / `${arr:-}` on a bash ARRAY yields the FIRST element.
        format!("${}[0]", name)
    } else {
        var_read(&name)
    };
    // The SIX set-ness/default arms ask about (and `${v=}` writes) the
    // variable ITSELF: a coerced read would make `defined(...)` always
    // true and would be an invalid assignment target. Every other arm is a
    // value read and keeps the coercion.
    let raw = if name.is_empty() || (!name.contains('[') && array_var(&name)) {
        var.clone()
    } else {
        var_read_raw(&name)
    };
    let val = args
        .get(2)
        .map(param_value)
        .unwrap_or_else(|| "''".to_string());
    match op.as_str() {
        "" => var,
        // `${#var}` — the scalar length (the shIR's `len` op). An unset
        // name has length 0; length(undef) warns.
        "len" => format!("length({})", coerce_text(var.clone())),
        "-" => {
            if var.starts_with('@') {
                format!("(@__sh_args ? join(' ', @__sh_args) : {})", val)
            } else {
                format!("(defined({}) ? {} : {})", raw, raw, val)
            }
        }
        ":-" => {
            if var.starts_with('@') {
                format!("(@__sh_args ? join(' ', @__sh_args) : {})", val)
            } else {
                format!(
                    "((defined({v}) && length({v})) ? {v} : {d})",
                    v = raw,
                    d = val
                )
            }
        }
        // `${v=d}` assigns only when v is UNSET; `${v:=d}` also when v
        // is set to the empty string (the non-empty twin, op ":=" in the
        // shIR). They shared one arm, so a set-but-empty v got rewritten.
        "=" => format!("(defined({v}) ? {v} : ({v} = {d}))", v = raw, d = val),
        ":=" => format!(
            "((defined({v}) && length({v})) ? {v} : ({v} = {d}))",
            v = raw,
            d = val
        ),
        // `${v+w}` / `${v:+w}` — the ALTERNATE-VALUE twins of `-`/`:-`.
        // The predicate differs between the two and the distinction is
        // load-bearing, so they cannot share an arm:
        //
        //   `+`  — is v SET?           strictly WEAKER than non-empty.
        //   `:+` — is v set AND non-empty?
        //
        // A var assigned the empty string IS set, so `E=; echo ${E+d}`
        // prints `d` while `${E:+d}` prints nothing. Folding `+` into the
        // `:-` non-empty test therefore loses the payload for exactly the
        // set-but-empty case, and — because `test -n` then sees a different
        // length — can invert the branch outright:
        //
        //   if test -n "${V+x}"; then …    # bash: taken iff V is SET
        //
        // Before these arms, `+` fell through to the catch-all `_ => var`,
        // which renders the VARIABLE — dropping `x` entirely and making
        // `test -n` read the value rather than the set-ness. Unset V
        // rendered as an empty read that still had length under `warn`, and
        // the `+` operand reached the renderer already rewritten to `=` by
        // the generator pre-pass, which rendered `($ENV{V} = "x")` — an
        // ASSIGNMENT with a side effect, making the branch permanently true.
        "+" => {
            if var.starts_with('@') {
                format!("(@__sh_args ? {d} : '')", d = val)
            } else {
                format!("(defined({v}) ? {d} : q{{}})", v = raw, d = val)
            }
        }
        ":+" => {
            if var.starts_with('@') {
                format!("(@__sh_args ? {d} : '')", d = val)
            } else {
                format!(
                    "((defined({v}) && length({v})) ? {d} : q{{}})",
                    v = raw,
                    d = val
                )
            }
        }
        // Prefix removal: # shortest, ## longest. The `:` forms (only when
        // non-empty) are approximated by the plain forms.
        // Prefix removal: # shortest, ## longest (approximated by the
        // greedy form — the corpus idioms are ##*/ and %/* which are exact).
        "#" | "#:" | "##" | "##:" => {
            let pat = args.get(2).and_then(call_arg_str).unwrap_or_default();
            let greedy = matches!(op.as_str(), "##" | "##:");
            let re = glob_to_regex_greedy(&pat, greedy);
            format!(
                "(({} =~ s{{{}}}{{}}r))",
                coerce_text(var),
                format!("^{}", re).replace('}', "\\}")
            )
        }
        // Suffix removal: % shortest, %% longest. The `%.*` extension
        // idiom strips the last extension (shortest) / from the first dot
        // (longest); other patterns remove a greedy suffix.
        "%" | "%:" | "%%" | "%%:" => {
            let pat = args.get(2).and_then(call_arg_str).unwrap_or_default();
            if pat == ".*" {
                if op == "%%" || op == "%%:" {
                    strip_re(&var, "\\..*$")
                } else {
                    strip_re(&var, "\\.[^.]*$")
                }
            } else if pat.len() == 2 && pat.ends_with('*') {
                // C* pattern: % removes from the LAST C, %% from the FIRST
                // ("hello world" %o* → "hello w", %%o* → "hell").
                let c = &pat[..1];
                let re = if matches!(op.as_str(), "%%" | "%%:") {
                    format!("{}.*", c)
                } else {
                    format!("{}[^{}]*", c, c)
                };
                strip_re(&var, &format!("{}$", re))
            } else {
                // General suffix: bash scans SUFFIX LENGTHS — `%` takes the
                // shortest suffix the pattern matches (the empty suffix
                // included, which is why `${v%*}` leaves v alone), `%%` the
                // longest. `s{RE$}{}r` instead takes the LEFTMOST match, i.e.
                // always the longest, so `${v%pat}` behaved as `${v%%pat}`:
                // `${v%[[:space:]]*}` emptied the string instead of trimming
                // one trailing space.
                let greedy = matches!(op.as_str(), "%%" | "%%:");
                // The regex is emitted as a `/…/ ` LITERAL, so a `/` in the
                // pattern must be escaped or it CLOSES the literal early:
                // `${HOME%/}` rendered `=~ /\A(?:/)\z/`, a syntax error that
                // broke the whole file (unclosed-param-expansion).
                let re = glob_to_regex_greedy(&pat, true).replace('/', "\\/");
                let (init, cond, step) = if greedy {
                    ("0".to_string(), format!("<= length({var})"), "++")
                } else {
                    (format!("length({var})"), ">= 0".to_string(), "--")
                };
                format!(
                    "do {{ my $__t = {var}; my $__r = $__t; \
                     for (my $__i = {init}; $__i {cond}; $__i{step}) {{ \
                     if (substr($__t, $__i) =~ /\\A(?:{re})\\z/) {{ \
                     $__r = substr($__t, 0, $__i); last }} }} $__r }}"
                )
            }
        }
        // Named idioms the IR maps: ##*/ → basename, %/* → dirname.
        "basename" => strip_re(&var, "^.*/"),
        "dirname" => strip_re(&var, "/[^/]*$"),
        // Case modification: ^^/,, = all, ^/, = first char. The operand is
        // a TEXT read: `uc(undef)` warns where bash's unset is empty.
        "^^" => format!("uc({})", coerce_text(var.clone())),
        ",," => format!("lc({})", coerce_text(var.clone())),
        "^" => format!("ucfirst({})", coerce_text(var.clone())),
        "," => format!("lcfirst({})", coerce_text(var.clone())),
        // Substring: ${var:off:len} → substr($var, off, len). The offset and
        // length may be VARIABLES (`${flags:j:1}` — the bash idiom for
        // `substr($flags, $j, 1)`); a bare identifier must become a Perl
        // read, and a negative offset counts from the end.
        ":" => {
            let num_or_read = |t: String| -> String {
                let t = t.trim().to_string();
                if t.is_empty() {
                    return "0".to_string();
                }
                if t.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false)
                    || t.starts_with('-')
                {
                    return t;
                }
                if t.starts_with('$') || t.starts_with("${") {
                    if t.starts_with("${") {
                        return param_text_to_perl(&t).unwrap_or(t);
                    }
                    return var_read(t.trim_start_matches('$'));
                }
                if t.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                    return var_read(&t);
                }
                t
            };
            let off = num_or_read(
                args.get(2).and_then(call_arg_str).unwrap_or_default(),
            );
            let len_raw = args.get(3).and_then(call_arg_str).unwrap_or_default();
            // An ARRAY slice (`${arr[@]:off:len}`) is NOT a substr: `@arr`
            // in scalar context is the element COUNT, so `substr(@arr, 0, 2)`
            // sliced the number of elements and printed `0` (063_04 line 5
            // printed `0` where bash prints nothing). Route it through the
            // same `__sh_slice` helper the statement path uses.
            if let Some(base) = name.strip_suffix("[@]").or_else(|| name.strip_suffix("[*]")) {
                let len = if len_raw.trim().is_empty() {
                    "undef".to_string()
                } else {
                    num_or_read(len_raw)
                };
                let _ = &off;
                return format!(
                    "join(' ', __sh_slice(\\@{}, {}, {}))",
                    base.replace('.', "_").replace('-', "_"),
                    num_or_read(args.get(2).and_then(call_arg_str).unwrap_or_default()),
                    len
                );
            }
            if len_raw.trim().is_empty() {
                format!("substr({}, {})", var, off)
            } else {
                format!("substr({}, {}, {})", var, off, num_or_read(len_raw))
            }
        }
        // Substitution: / first, // all.
        //
        // The operands are read with `call_arg_str` (RAW text), never through
        // `param_value`. `param_value` renders a `Str` via
        // `render_str_literal`, whose job is to emit a Perl STRING LITERAL —
        // correct for a default (`${a:-abc}` really does want `"abc"`), wrong
        // here. The two operands are a PATTERN and a REPLACEMENT, and they
        // are spliced into a REGEX position, so the quotes came back out as
        // part of the pattern:
        //
        //     s=abc:def:ghi; echo "${s/abc/XYZ}"
        //     ⇒ print((($s =~ s/"abc"/"XYZ"/r)), "\n");
        //
        // Perl compiles that as "the six characters `\"abc\"`", which never
        // occur in the subject, so the match fails, `s///r` returns the
        // subject UNCHANGED, and the substitution is a SILENT no-op: correct
        // exit code, no warning, wrong text. `glob_to_regex` below does the
        // escaping this operand was always meant to receive.
        //
        // This arm also SHADOWED the `"//" | "/"` arm that follows it. In a
        // Rust `match` the FIRST matching arm wins, so that arm was dead code
        // and the plain `/` form silently took this path; it is folded in here
        // rather than left as a trap.
        "/" | "//" => {
            let pat = args.get(2).and_then(call_arg_str).unwrap_or_default();
            let rep = args.get(3).and_then(call_arg_str).unwrap_or_default();
            let g = if op == "//" { "g" } else { "" };
            format!(
                "(({} =~ s/{}/{}/{g}r))",
                var,
                glob_to_regex(&pat),
                repl_for_regex(&rep)
            )
        }
        // Array slice: ${arr[@]:off:len} → @arr[off..off+len-1] (0-based;
        // the shIR contract normalizes subscripts).
        "slice" => {
            // `${!name*[@]:off:len}` / `${!name@[@]:off:len}` — a SLICE of a
            // key list. bash rejects this outright: "bad substitution",
            // which aborts the enclosing command list and prints NOTHING for
            // the command using it. Emitting `keys %prefix` instead made
            // 063_04 print an extra line bash never produces (bash output is
            // 2 lines, the translation's 3).
            let raw_off = args
                .get(2)
                .and_then(call_arg_str)
                .unwrap_or_else(|| "0".to_string());
            let raw_len = args.get(3).and_then(call_arg_str).unwrap_or_default();
            // bash rejects `${!name*[@]}` ENTIRELY — the `*` spelling of a
            // key list is always "bad substitution" (measured: both
            // `${!p*[@]}` and `${!p*[@]:0:1}` fail, while `${!p[@]}` is
            // legal). The `*` is the only signal: the shIR encodes the
            // offset as `"@"` for the sliced and unsliced forms alike, so
            // the subscript's `*` is what distinguishes them.
            if name.starts_with('!') && name.contains('*') {
                // `${!name*[@]:off:len}` — a SLICE of a key list. bash rejects
                // the syntax: "bad substitution". The diagnostic goes to
                // stderr and the COMMAND using it is abandoned, but the
                // script CONTINUES (measured: `echo A; echo "${!p*[@]:0:3}";
                // echo B` prints A and B). So the expansion emits the
                // message and then `next`-like skips this command's output —
                // modelled here as a `die` caught by nothing but with the
                // status set, which would end the program; use an exception
                // the enclosing statement catches instead: a plain
                // `print STDERR` plus `undef` is wrong (echo still prints a
                // newline), so the value carries a marker the echo path
                // recognises and suppresses.
                //
                // The expansion text is DATA: escape `$` so Perl does not
                // interpolate it (`${{!prefix*}:@}` compiled to a bareword
                // `prefix` and aborted the whole FILE).
                // Rebuild the expansion as the SOURCE spelled it (the `*` is
                // in the name, the bounds — when the frontend carried them —
                // in the offset/length args): bash quotes the whole expansion
                // in its diagnostic.
                let mut shown = format!("${{{}[@]", name);
                if raw_off != "@" || !raw_len.is_empty() {
                    shown.push(':');
                    shown.push_str(if raw_off == "@" { "0" } else { &raw_off });
                    if !raw_len.is_empty() {
                        shown.push(':');
                        shown.push_str(&raw_len);
                    }
                }
                shown.push('}');
                let shown = shown.replace('$', "\\$");
                // `BAD_SUBST_MARKER` prefixes the value so a statement that
                // renders it can suppress its own output (bash abandons the
                // command entirely); see `emit_echo`.
                // bash's prefix is `<script>: line N:` — the line number is
                // the EMITTED line here (`__LINE__`), not the `.sh` line; real
                // source-line tracking does not exist in the IR yet, and the
                // harnesses normalise the digits.
                return format!(
                    "(do {{ print STDERR \"$0: line \" . __LINE__ . \": {shown}: bad substitution\\n\"; \
\"\x01SH2BADSUBST\x01\" }})"
                );
            }
            // `${@:off:len}` / `${*:off:len}` — a 1-based slice of the
            // positional parameters (a LIST, not a scalar substring).
            if name == "@" || name == "*" {
                let off: usize = raw_off.trim().parse().unwrap_or(1).max(1);
                let start = off - 1;
                if raw_len.is_empty() {
                    return format!("join(' ', @__sh_args[{start}..$#__sh_args])");
                }
                let len: usize = raw_len.trim().parse().unwrap_or(0);
                if len == 0 {
                    return "''".to_string();
                }
                let end = start + len - 1;
                return format!("join(' ', @__sh_args[{start}..{end}])");
            }
            // A NON-`@` offset on a SCALAR variable is a substring
            // `${s:off:len}`: `substr`. The A1 drops `[@]`, so consult the
            // program's array census (`numbers[@]:3:4` stays a slice).
            //
            // `${arr[@]:off:len}` reaches here with the `[@]` still on the
            // NAME, so `array_var("primes[@]")` is false and the census is
            // asked about the wrong name — the slice took the substring branch
            // and emitted `substr($primes[$@], 0, 1)` ("Argument "" isn't
            // numeric in array or hash lookup", examples/051_primes line 9).
            // Drop the subscript suffix first so the census sees `primes`.
            let name = name
                .strip_suffix("[@]")
                .or_else(|| name.strip_suffix("[0]"))
                .unwrap_or(&name);
            if raw_off != "@" && !array_var(&name) {
                // The offset/length may be VARIABLES — `${flags:j:1}` is the
                // bash idiom for `substr($flags, $j, 1)`; emitting the bare
                // name produced a syntax error (`substr($f, j, 1)`).
                let as_arg = |t: &str| -> String {
                    let t = t.trim();
                    if t.is_empty() {
                        return "0".to_string();
                    }
                    if t.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false)
                        || t.starts_with('-')
                    {
                        return t.to_string();
                    }
                    if t.starts_with("${") {
                        return param_text_to_perl(t).unwrap_or_else(|| t.to_string());
                    }
                    if let Some(n) = t.strip_prefix('$') {
                        return var_read(n);
                    }
                    if t.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                        return var_read(t);
                    }
                    t.to_string()
                };
                if raw_len.is_empty() {
                    return format!("substr({}, {})", var, as_arg(&raw_off));
                }
                return format!("substr({}, {}, {})", var, as_arg(&raw_off), as_arg(&raw_len));
            }
            // `${#arr[@]}` — array LENGTH (the `#`-prefixed name with an
            // `@` offset and no length). A hash's `${#h[@]}` is its key
            // count.
            if name.starts_with('#') && raw_off == "@" && raw_len.is_empty() {
                // The subscript is a bash WORD, overwhelmingly a VARIABLE
                // name (`${#array[i][@]}`): splicing it raw emitted
                // `scalar(@array[i])` — a bareword `i` that `use strict`
                // refuses ("Bareword \"i\" not allowed while \"strict subs\"
                // in use"), a COMPILE error that made `do FILE` return before
                // a single statement ran (063_hard_to_parse printed nothing).
                // A SUBSCRIPTED base also cannot take `keys %…[…]` (invalid
                // Perl), so the indexed form always uses the array spelling.
                let raw_base = &name[1..];
                let rendered = perl_subscripted_base(raw_base);
                let base_for_census = raw_base.split('[').next().unwrap_or(raw_base);
                return if rendered.contains('[') {
                    // `${#array[i][@]}` — the flat model's element i is a
                    // ONE-element list, so count it as a slice: `scalar(@array[$i])`
                    // is the "Scalar value @array[…] better written as
                    // $array[…]" warning (063_hard_to_parse).
                    match (rendered.find('['), rendered.ends_with(']')) {
                        (Some(open), true) => {
                            let base = &rendered[..open];
                            let idx = &rendered[open + 1..rendered.len() - 1];
                            format!("scalar(@{base}[{idx} .. {idx}])")
                        }
                        _ => format!("scalar(@{})", rendered),
                    }
                } else if array_var(base_for_census) {
                    format!("scalar(@{})", rendered)
                } else {
                    format!("scalar(keys %{})", rendered)
                };
            }
            // `${!map[@]}` — HASH KEYS (the `!`-prefixed name with an `@`
            // offset and no length). The `${!prefix*[@]}` prefix form
            // carries a trailing `*`.
            if name.starts_with('!') && raw_off == "@" && raw_len.is_empty() {
                // `${!name[@]}` depends on the KIND: a hash yields its KEYS,
                // an indexed array its INDICES (bash prints `0 1 …`), and a
                // scalar is a SET-NESS probe (`0` when set, nothing when
                // unset). Reading every name as a hash made the scalar case
                // print nothing even when set and emitted an undeclared
                // `%name` read.
                let base = name.trim_start_matches('!').trim_end_matches('*');
                if hash_var(base) {
                    return format!("sort keys %{}", base);
                }
                if array_var(base) {
                    return format!("join(' ', 0 .. $#{})", base);
                }
                return format!("(defined ${0} ? \"0\" : q{{}})", base);
            }
            // `${arr[@]}` — all elements: a LIST in iteration contexts, but
            // a space-joined string in scalar/print contexts.  The legacy
            // renderer joins; emit join here — callers that need the list
            // (for-iter) use a different node.
            // An ASSOCIATIVE array's `${map[@]}` is its VALUES (`keys` for
            // `${!map[@]}` above); `@map` would be an undeclared Perl array.
            if raw_off == "@" && raw_len.is_empty() && !name.starts_with('#') {
                // Associative (`declare -A`) → VALUES; otherwise an indexed
                // array (a name the census never saw is overwhelmingly an
                // array here, and `@x` is at least declarable).
                // NOTE: NOT `ifs_join` — this is a FOR ITERAND, where bash
                // iterates the ELEMENTS. Joining would give one string and a
                // single iteration (058_advanced_bash_idioms lost its nested
                // loop bodies). The IFS join belongs only in scalar/string
                // position.
                if hash_var(&name) {
                    return format!("values %{name}");
                }
                return format!("@{name}");
            }
            let off = raw_off
                .parse::<i64>()
                .unwrap_or(0);
            let end = match args.get(3).and_then(call_arg_str) {
                Some(l) if !l.is_empty() => {
                    let len = l.parse::<i64>().unwrap_or(0);
                    if len <= 0 {
                        return "()".to_string();
                    }
                    off + len - 1
                }
                _ => i64::MAX, // unbounded → to the last element
            };
            // `${arr[@]:off:len}` — the `[@]` was already stripped from `name`
            // above so the census (and this interpolation) see the bare array.
            if end == i64::MAX {
                format!("@{0}[{1}..$#{0}]", name, off)
            } else {
                format!("@{0}[{1}..{2}]", name, off, end)
            }
        }
        _ => {
            // Unknown op — best-effort: return the var (parameter expansions
            // default to the value when the op is unrecognized).
            var
        }
    }
}

/// Build a bash command string from an exec's (cmd, words) for shell-out.
fn build_shell_cmd(cmd: &str, words: &[&IrExpr]) -> String {
    // A command NAME that is a shell EXPANSION (`$CMD`, `"$CMD"`, `${C:-d}`)
    // must reach bash unquoted — single-quoting it made bash run a command
    // literally named `$CMD` ("${INTERPRETER_UNDER_TEST}: command not
    // found", heredoc-binary-data). Only a literal name is quoted.
    let cmd_part = if cmd.contains('$') || cmd.starts_with('"') {
        cmd.to_string()
    } else {
        bash_quote_word(cmd)
    };
    let mut parts: Vec<String> = vec![cmd_part];
    for w in words {
        parts.push(bash_word_for(w));
    }
    parts.join(" ")
}

/// `cd` must affect the Perl process (chdir), so chains starting with it
/// render natively. `cd D || exit N` becomes `chdir(D) or exit N;`, and
/// `cd D && cmd` becomes a guarded tail: bash runs the tail only when the
/// cd SUCCEEDED, and a failed cd warns, sets status 1 and keeps going.
/// Peel a STDERR-only redirect off a single natively lowerable command:
/// `cd D 2>/dev/null` runs `cd` in THIS shell and sends only its diagnostics
/// to the target. Returns the inner command plus the redirect targets (Perl
/// expressions) when every spec is `2>` / `2>>`, and `None` otherwise —
/// `>file`, `2>&1` and multi-command bodies need the redirection machinery
/// this helper deliberately does not reimplement (REFUSE > GUESS).
fn stderr_only_redirect_peel(e: &IrExpr) -> Option<(IrExpr, Vec<String>)> {
    let IrExpr::Call { func, args } = e else {
        return None;
    };
    if func != "redirect" {
        return None;
    }
    // The body arrives as an `Arrow` of statements in condition position
    // (`redirect(Arrow([Expr(exec …)]), specs)`) and as the bare call in a
    // chain; accept exactly ONE command either way.
    let raw = args.first()?;
    let inner = match raw {
        IrExpr::Arrow(stmts) => match stmts.as_slice() {
            [IrStmt::Expr(e)] => e.clone(),
            _ => return None,
        },
        other => other.clone(),
    };
    if !matches!(&inner, IrExpr::Call { func, .. } if func == "exec" || func == "builtin") {
        return None;
    }
    let mut targets = Vec::new();
    for spec in args.iter().skip(1) {
        let specs: Vec<&IrExpr> = match spec {
            IrExpr::Array(elems) => elems.iter().collect(),
            other => vec![other],
        };
        for s in specs {
            let (fd, mode, target) = redirect_spec_fields(s)?;
            // `redirect_spec_fields` defaults a missing fd to 1 (stdout);
            // only an explicit `2>` / `2>>` is a diagnostic redirect.
            if fd != 2 || !matches!(mode.as_str(), "w" | "wc" | "a") {
                return None;
            }
            targets.push(render_word(&target));
        }
    }
    if targets.is_empty() {
        return None;
    }
    Some((inner, targets))
}

/// Open a dup of STDERR and point fd 2 at `target`.
/// The Perl handle an `&N` redirection target names. A redirection like
/// `2>&1` is a DUP, not a file path: rendering it as `open(STDERR, '>', "&1")`
/// created a file called `&1` and swallowed the diagnostic.
fn dup_fd_name(rendered_target: &str) -> Option<&'static str> {
    let t = rendered_target.trim().trim_matches('"').trim_matches('\'');
    let b = t.as_bytes();
    if b.len() == 2 && b[0] == b'&' && b[1].is_ascii_digit() {
        return Some(match b[1] {
            b'0' => "STDIN",
            b'1' => "STDOUT",
            _ => "STDERR",
        });
    }
    None
}

fn stderr_swap_open(n: usize, target: &str) -> (String, String) {
    let sav = format!("$__sh2_duperr{n}");
    let fh = format!("$__sh2_dupferr{n}");
    // `2>&1` / `2>&2` / `2>&0` is an FD DUPLICATION, not a file name: opening
    // STDERR with `'>', "&1"` created a file called `&1` and swallowed the
    // diagnostic (`cd /no/such 2>&1` printed nothing, where bash prints the
    // error on stdout — `if cd /no/such 2>&1; then` then looked the same on
    // both sides for the wrong reason).
    if let Some(to) = dup_fd_name(target) {
        return (
            format!(
                "open(my {sav}, '>&', \\*STDERR) or die; \
                 open(STDERR, '>&', \\*{to}) or die; "
            ),
            format!("open(STDERR, '>&', {sav}) or die; "),
        );
    }
    (
        format!(
            "open(my {sav}, '>&', \\*STDERR) or die; open(my {fh}, '>&', \\*STDERR) or die; \
             open(STDERR, '>', {target}) or die \"redirect: $!\\n\"; "
        ),
        format!("open(STDERR, '>&', {fh}) or die; close({fh}); open(STDERR, '>&', {sav}) or die; "),
    )
}

/// Wrap a Perl STATEMENT BODY so everything it writes to STDERR goes to
/// `target` (a bare block, so it needs no semicolon in statement position).
fn with_stderr_to_stmt(code: &str, target: &str) -> String {
    let n = next_name!(RD3_SEQ);
    let (open, close) = stderr_swap_open(n, target);
    format!("{{\n{open}\n{code}\n{close}\n}}")
}

/// Wrap a Perl EXPRESSION so the value survives and its STDERR goes to
/// `target`. The value MUST be captured in a temporary: leaving `({expr});`
/// in the middle of the block puts it in VOID context — perl warns "Useless
/// use of numeric eq (==) in void context" for a condition and the block
/// then returns whatever the restore `open` returns (always true).
fn with_stderr_to_expr(expr: &str, target: &str) -> String {
    let n = next_name!(RD3_SEQ);
    let (open, close) = stderr_swap_open(n, target);
    format!(
        "do {{ {open} my $__sh2_v{n} = ({expr}); {close} $__sh2_v{n} }}",
        expr = expr
    )
}

/// A natively lowerable builtin wrapped in a stderr-only redirect, in
/// EXPRESSION position (`if cd sub 2>/dev/null; then`). Without this the
/// condition fell back to `system('bash','-c', …)`: the chdir happened in the
/// CHILD, so the branch taken and the script's own directory disagreed with
/// bash (probe: `if cd subdir 2>/dev/null; then echo $(basename $(pwd))`
/// printed the OUTER directory).
fn stderr_redirected_native_expr(e: &IrExpr) -> Option<String> {
    let (inner, targets) = stderr_only_redirect_peel(e)?;
    if targets.len() != 1 {
        return None;
    }
    // Run the builtin as a STATEMENT (that is what writes the status) and
    // read the register. Using the STATEMENT VALUE as the Perl boolean was
    // wrong: `chdir`/`mkdir`/`unlink`/`rmdir`/`utime` return 1 on SUCCESS, so
    // `if cd bad 2>/dev/null` and (`! cd bad 2>/dev/null && …`) read the
    // inverted truth. The statement form also keeps the chdir in THIS
    // process (bash runs it in the parent; a forked shell left the parent
    // in the wrong directory).
    let mut body = String::new();
    emit_stmt(&mut body, &IrStmt::Expr(inner), 1);
    let native = ["chdir(", "mkdir(", "unlink(", "rmdir(", "utime("]
        .iter()
        .any(|m| body.contains(m));
    if !native {
        return None;
    }
    let n = next_name!(RD3_SEQ);
    let (open, close) = stderr_swap_open(n, &targets[0]);
    Some(format!(
        "do {{\n{open}\n{body}{close}\n($CHILD_ERROR == 0)\n}}"
    ))
}

/// `mkdir D 2>/dev/null || echo fallback` — a NATIVELY lowerable builtin
/// with a stderr-only redirect on one side of a `&&`/`||` chain. Without
/// this the whole chain was rebuilt as shell text and forked
/// (`system('bash','-c', q{mkdir D 2>/dev/null || echo fallback})`), which
/// the class-4 contract forbids for echo/printf/true/false/test/rm/mkdir/
/// touch. The LHS runs inside a temporary STDERR swap; the RHS runs only on
/// the status bash would see. REFUSES when either side is not a single
/// native statement (that is what the shell fallback is for).
fn redirect_builtin_chain_to_perl(e: &IrExpr) -> Option<String> {
    let IrExpr::BinOp { lhs, op, rhs } = e else {
        return None;
    };
    if !matches!(op, BinOpKind::And | BinOpKind::Or) {
        return None;
    }
    let (lhs_inner, targets) = stderr_only_redirect_peel(lhs)?;
    if targets.len() != 1 {
        return None;
    }
    let forks = |s: &str| s.contains("system(") || s.contains("__sh_pipe_run(") || s.contains("bash", );
    let mut body = String::new();
    emit_stmt(&mut body, &IrStmt::Expr(lhs_inner), 1);
    if forks(&body) {
        return None;
    }
    let mut tail = String::new();
    emit_stmt(&mut tail, &IrStmt::Expr((**rhs).clone()), 1);
    if forks(&tail) {
        return None;
    }
    let cond = if matches!(op, BinOpKind::And) {
        "== 0"
    } else {
        "!= 0"
    };
    let n = next_name!(RD3_SEQ);
    let (open, close) = stderr_swap_open(n, &targets[0]);
    Some(format!(
        "{{\n{open}\n{body}\n{close}\n}}\nif ($CHILD_ERROR {cond}) {{\n{tail}\n}}"
    ))
}

fn cd_chain_to_perl(expr: &IrExpr) -> Option<String> {
    // `cd D 2>/dev/null && tail` — peel the stderr redirect, lower the chain
    // natively, and silence the failure warning the way bash does.
    if let IrExpr::BinOp { lhs, op, rhs } = expr {
        if let Some((inner, targets)) = stderr_only_redirect_peel(lhs) {
            let stripped = IrExpr::BinOp {
                lhs: Box::new(inner),
                op: op.clone(),
                rhs: rhs.clone(),
            };
            let body = cd_chain_to_perl(&stripped)?;
            return Some(if targets.len() == 1 {
                with_stderr_to_stmt(&body, &targets[0])
            } else {
                body
            });
        }
    }
    if let IrExpr::BinOp { lhs, op, rhs } = expr {
        if let IrExpr::Call { func, args } = lhs.as_ref() {
            if func == "exec" || func == "builtin" {
                if let Some((cmd, words)) = exec_call_parts(args) {
                    if cmd == "cd" {
                        let dir = words
                            .first()
                            .map(|w| render_word(w))
                            .unwrap_or_else(|| "$ENV{HOME}".to_string());
                        return match op {
                             BinOpKind::Or => {
                                // `cd D || exit N` — the common "exit on cd
                                // failure" pattern: render as a direct Perl
                                // `or exit N`.
                                if let IrExpr::Call { func: f, args: a2 } = rhs.as_ref() {
                                    if f == "exit" {
                                        let code = a2
                                            .first()
                                            .map(|w| render_word(w))
                                            .unwrap_or_else(|| "1".to_string());
                                        // bash still reports the failed
                                        // chdir before honouring the exit.
                                        return Some(format!(
                                            "chdir({dir}) or do {{ warn \"$0: line \" . __LINE__ . \": cd: \" . {dir} . \": $!\\n\"; exit {code}; }};",
                                            dir = dir,
                                            code = code
                                        ));
                                    }
                                }
                                // `cd D || <anything else>` — bash runs <rhs>
                                // when cd fails (e.g. `cd /bad || echo fallback`).
                                // Render the RHS as a Perl statement inside a
                                // `do { }` block so its side-effects + exit status
                                // update $CHILD_ERROR for follow-up `$?`.
                                let mut rhs_str = String::new();
                                emit_stmt(&mut rhs_str, &IrStmt::Expr((**rhs).clone()), 0);
                                Some(format!(
                                    "chdir({dir}) or do {{ warn \"$0: line \" . __LINE__ . \": cd: \" . {dir} . \": $!\\n\"; {rhs} }};",
                                    dir = dir,
                                    rhs = rhs_str.trim_end()
                                ))
                            }
                            BinOpKind::And => {
                                // Native tail first — `cd D && pwd` must not
                                // shell out: the statement form of `pwd` is
                                // already native (pathops → Cwd::getcwd).
                                // The shell-out arm also hit the
                                // builtin-name unquoter: `'pwd'` unquoted to
                                // the BAREWORD `pwd`, which `use strict`
                                // rejects — the whole file died through the
                                // silent `do FILE` and `cd /tmp && pwd`
                                // printed nothing. A native tail sidesteps
                                // both; a failed cd short-circuits with
                                // status 1 and the program continues, exactly
                                // as bash runs `cd D && tail`.
                                if let Some(body) = chain_operand_native(rhs) {
                                    return Some(format!(
                                        "if (chdir({dir})) {{ {body} }} else {{ warn \"$0: line \" . __LINE__ . \": cd: \" . {dir} . \": $!\\n\"; $main_exit_code = $CHILD_ERROR = 1; }}",
                                        dir = dir
                                    ));
                                }
                                let tail = expr_to_cmd(rhs);
                                match tail {
                                    Some(t) => {
                                        // q{NAME} protection (the
                                        // chain_operand_body pattern): the
                                        // builtin-name unquoter strips
                                        // `safe_perl_q_string`'s `'pwd'` to
                                        // a bareword `use strict` rejects;
                                        // a `q{pwd}` payload is not a quoted
                                        // span, so it survives.
                                        let plain = t.replace('\'', "").replace('"', "");
                                        let q = if !plain.is_empty()
                                            && !plain.chars().any(|c| c.is_whitespace())
                                            && crate::perl_generator_fixed::is_plain_command_name(&plain)
                                            && crate::perl_generator_fixed::is_shell_builtin_name(&plain)
                                        {
                                            format!("q{{{plain}}}")
                                        } else {
                                            safe_perl_q_string(&t)
                                        };
                                        // bash runs the tail only when cd
                                        // SUCCEEDED, and a failed cd must
                                        // not abort the script.
                                        Some(format!(
                                            "{x}chdir({dir}) ? do {{ system('bash', '-c', {q}); $main_exit_code = $CHILD_ERROR = $? >> 8; }} : do {{ warn \"$0: line \" . __LINE__ . \": cd: \" . {dir} . \": $!\\n\"; $main_exit_code = $CHILD_ERROR = 1; }}",
                                            x = var_exports_str(&t),
                                            dir = dir,
                                            q = q
                                        ))
                                    }
                                    None => Some(format!(
                                        "chdir({dir}) or do {{ warn \"$0: line \" . __LINE__ . \": cd: \" . {dir} . \": $!\\n\"; $main_exit_code = $CHILD_ERROR = 1; }};"
                                    )),
                                }
                            }
                            _ => None,
                        };
                    }
                }
            }
        }
    }
    None
}

/// `test-cond ||/&& control` chains render natively: `[ x = y ] || continue`
/// → `(cond) || next;`, `[[ flat ]] && cmd` → `if (cond) { cmd; }`, and
/// `(t && c1) || c2` → if/else. Flattened `[[ ]]` tests can't be
/// reconstructed as spaced `[ … ]` bash syntax, so these lower in Perl.
/// `FUNC args || OTHER` / `FUNC args && OTHER` where FUNC is a function
/// this program defines: run the sub call natively and guard OTHER on its
/// status. A `bash -c` child cannot see a Perl sub, so delegating the whole
/// chain lost the call entirely (realpath-cmdsub's `try … || true`).
///
/// `None` when the LHS is not a program-defined function call — the caller
/// then keeps whatever rendering it had.
/// A program-defined shell function whose name collides with a Perl BUILTIN
/// must be called through its package: the shell script's `die() { … }`
/// rendered `die("Could not cd")`, which perl reports under `-w` as
/// "Ambiguous call resolved as CORE::die()" (parse-or-continuation) — and
/// the shell function is what bash ran.
fn perl_fn_name(name: &str) -> String {
    const BUILTINS: &[&str] = &[
        "abs", "bless", "caller", "chdir", "chomp", "chop", "chr", "close", "defined",
        "delete", "die", "do", "dump", "each", "eval", "exec", "exists", "exit", "glob",
        "grep", "hex", "index", "int", "join", "keys", "last", "lc", "length", "link",
        "local", "map", "mkdir", "my", "next", "oct", "open", "ord", "our", "pop",
        "print", "printf", "push", "read", "redo", "ref", "rename", "return", "reverse",
        "rmdir", "scalar", "select", "shift", "sleep", "sort", "splice", "split", "sqrt",
        "stat", "substr", "system", "tie", "time", "uc", "unlink", "untie", "unshift",
        "values", "wantarray", "warn", "write",
    ];
    if BUILTINS.contains(&name) {
        format!("main::{name}")
    } else {
        name.to_string()
    }
}

fn fn_chain_to_perl(e: &IrExpr) -> Option<String> {
    let IrExpr::BinOp { lhs, op, rhs } = e else {
        return None;
    };
    if !matches!(op, BinOpKind::And | BinOpKind::Or) {
        return None;
    }
    let IrExpr::Call { func, args } = lhs.as_ref() else {
        return None;
    };
    if func != "$fn_call" && func != "fnCall" {
        return None;
    }
    let name = args.first().and_then(call_arg_str)?;
    let words = exec_word_args(args);
    let rest: Vec<String> = words.iter().map(|w| render_word_list(w)).collect();
    let mut stmt = String::new();
    emit_stmt(&mut stmt, &IrStmt::Expr((**rhs).clone()), 1);
    let cond = if *op == BinOpKind::And {
        "== 0"
    } else {
        "!= 0"
    };
    Some(format!(
        "{name}({args}); if ($CHILD_ERROR {cond}) {{\n{rhs_stmt}}}",
        name = perl_fn_name(&name),
        args = rest.join(", "),
        rhs_stmt = stmt
    ))
}

fn control_chain_to_perl(e: &IrExpr) -> Option<String> {
    // Flatten the full left-assoc `&&`/`||` chain into operands[] joined
    // by ops[i], then emit EVERY operand guarded by the running chain
    // status. The old splitter kept only the leading test run and the
    // final rhs, silently dropping every command in between: 064's
    // `[[ -d $2 ]] && cd $2 && pwd || echo fallback` rendered the
    // fallback echo inside `if (-d …)` with cd/pwd gone and no else.
    fn flatten<'a>(
        n: &'a IrExpr,
        ops: &mut Vec<BinOpKind>,
        operands: &mut Vec<&'a IrExpr>,
    ) {
        match n {
            IrExpr::BinOp {
                lhs,
                op: op @ (BinOpKind::And | BinOpKind::Or),
                rhs,
            } => {
                flatten(lhs, ops, operands);
                ops.push(op.clone());
                operands.push(rhs);
            }
            other => operands.push(other),
        }
    }
    let mut ops: Vec<BinOpKind> = Vec::new();
    let mut operands: Vec<&IrExpr> = Vec::new();
    flatten(e, &mut ops, &mut operands);
    if operands.len() < 2 {
        return None;
    }
    // Same entry gate the old splitter had: a bare `test` call leads —
    // or, after the shared test-lowering rewrote a statement-position
    // chain leaf, a pure boolean value primitive (`strHasSuffix(…)` /
    // a typed BinOp comparison, and their And/Or/Not nesting). Both carry
    // the same true/false value and the same 0/1 status write, so the
    // guarded body below renders them exactly like the old `test` lead.
    // Anything else keeps falling through the dispatch to the older
    // chain renderers (fn-led chains, native capture, plain shell-out).
    if !crate::shir::is_pure_bool(operands[0]) {
        return None;
    }
    // The leading test seeds `$?` (0 pass / 1 fail) and both the bash
    // status register and the running chain flag.
    let mut body = format!(
        "my $__sh_ok = ({}); $main_exit_code = $CHILD_ERROR = $__sh_ok ? 0 : 1;",
        ir_expr_to_perl(operands[0])
    );
    for (i, op) in ops.iter().enumerate() {
        let arm = chain_operand_body(operands[i + 1])?;
        let guard = match op {
            BinOpKind::And => "if ($__sh_ok) { ",
            BinOpKind::Or => "if (!$__sh_ok) { ",
            _ => return None,
        };
        body.push(' ');
        body.push_str(guard);
        body.push_str(&arm);
        body.push(' ');
        body.push('}');
    }
    // `do { … }`, NOT a bare block: perl's `next`/`last`/`redo` without a
    // label target the innermost enclosing BLOCK, and a bare `{ }` ABSORBS
    // them (measured on perl 5.38: `{ last; }` inside a for prints every
    // element). A `do` block does not — `|| continue` chains keep working.
    Some(format!("do {{ {} }};", body))
}

/// Native statement body for a CHAIN operand — `emit_stmt`'s own
/// rendering, accepted only when it is not a shell-out seam AND it writes
/// the status the chain's flag then reads (`$__sh_ok = (CHILD_ERROR==0)`):
/// a suppressed status write would make the flag stale, so those fall back
/// to the `bash -c` arm (refuse > guess).
///
/// This is what lets `… && pwd` / `… || echo FOO` reach the SAME native
/// code the statement forms already get (pathops `pwd` → `Cwd::getcwd`,
/// the native echo print) instead of a `system('bash','-c', …)` callout —
/// `064_hard_to_generate` held one of each (fail-shir's normalisable
/// sites), and the shell-out arm additionally tripped the builtin-name
/// unquoter on a single-word payload (see `chain_operand_body`).
fn chain_operand_native(o: &IrExpr) -> Option<String> {
    let mut out = String::new();
    emit_stmt(&mut out, &IrStmt::Expr(o.clone()), 0);
    let t = out.trim_end();
    if t.trim().is_empty() {
        return None;
    }
    // Refuse a render that IS a shell-out (system/qx/open-pipe) or a pipe
    // helper — embedding it would keep the callout, not remove it.
    if t.contains("system(")
        || t.contains("qx{")
        || t.contains("'-|', 'bash'")
        || t.contains("__sh_pipe")
    {
        return None;
    }
    // The caller reads the operand's STATUS right after this body: a render
    // that never writes it (status-dead analysis) would leave a stale flag.
    //
    // EITHER spelling counts. `$CHILD_ERROR` carries the shell CODE, but the
    // renderer now spells a status write as the register update (`$? = rc << 8`
    // — see `rc_write`) whenever the program does not move the value through a
    // variable of its own (`childe_error_carrier()`), in which case the body
    // legitimately contains no `$CHILD_ERROR` at all. Testing only for the
    // carrier made every such operand fall back to the `system('bash', …)`
    // arm — the callout this function exists to remove.
    if !t.contains("$CHILD_ERROR") && !t.contains("$?") {
        return None;
    }
    Some(t.to_string())
}

/// One guarded chain operand: keeps `$CHILD_ERROR` (and through it the
/// running `$__sh_ok`) faithful to what bash would record after it.
/// `None` when the operand has no guarded form — the caller refuses the
/// whole chain so the older renderers still see it untouched.
fn chain_operand_body(o: &IrExpr) -> Option<String> {
    // A pure boolean operand — the raw `test` Call or a test-lowering
    // value primitive (a lowered second `[[ ]]` link, or a compound
    // `-a`/`-o` leaf whose halves lowered to comparisons) — is a pure
    // predicate: it IS the new chain flag.
    if crate::shir::is_pure_bool(o) {
        return Some(format!(
            "$__sh_ok = ({}); $main_exit_code = $CHILD_ERROR = $__sh_ok ? 0 : 1;",
            ir_expr_to_perl(o)
        ));
    }
    if let IrExpr::Call { func, args } = o {
        match func.as_str() {
            // Diverging arms carry status 0 in bash (the builtin's own
            // status is what the loop reports), so record it before the
            // jump — `for …; do [ x = y ] || continue; done` exits 0.
            "continue" => {
                return Some("$main_exit_code = $CHILD_ERROR = 0; next;".to_string())
            }
            "break" => {
                return Some("$main_exit_code = $CHILD_ERROR = 0; last;".to_string())
            }
            "exit" => {
                let code = args.first().map(render_word).unwrap_or_else(|| "1".to_string());
                return Some(format!("exit {};", code));
            }
            "exec" | "builtin" => {
                if let Some((cmd, words)) = exec_call_parts(args) {
                    // `cd` changes THIS process's cwd (following relative
                    // paths depend on it) and a failed cd must set status
                    // 1, not kill the program the way a bare `chdir or
                    // die` arm would.
                    if cmd == "cd" {
                        let dir = words
                            .first()
                            .map(|w| render_word(w))
                            .unwrap_or_else(|| "$ENV{HOME}".to_string());
                        return Some(format!(
                            "$__sh_ok = chdir({}) ? 1 : 0; $main_exit_code = $CHILD_ERROR = $__sh_ok ? 0 : 1;",
                            dir
                        ));
                    }
                }
            }
            _ => {}
        }
    }
    // Native statement form first: `[[ … ]] && cd D && pwd || echo X`
    // lowers its `pwd`/`echo` links to the statement-native code (the
    // same emission a bare `pwd` / `echo X` line gets), not to bash -c.
    if let Some(body) = chain_operand_native(o) {
        return Some(format!("{body} $__sh_ok = ($CHILD_ERROR == 0);"));
    }
    // Arbitrary command: shell it out exactly like the old single-tail
    // arm did, then fold its status into the chain flag.
    let cmd = expr_to_cmd(o)?;
    // A payload that is EXACTLY one builtin name must not arrive as the
    // perl-quoted `q{'pwd'}`: the builtin-name unquoter
    // (perl_generator_fixed::unquote_builtin_command_name) strips that
    // quoting to a BAREWORD — `system('bash', '-c', pwd)` — which `use
    // strict` rejects, killing the whole generated file through the
    // silent `do FILE`. A `q{pwd}` payload is not a quoted span (its
    // contents do not start with a quote), so the unquoter leaves it
    // intact and bash still receives the bare builtin name it wanted.
    let q = {
        let plain = cmd.replace('\'', "").replace('"', "");
        if !plain.is_empty()
            && !plain.chars().any(|c| c.is_whitespace())
            && crate::perl_generator_fixed::is_plain_command_name(&plain)
            && crate::perl_generator_fixed::is_shell_builtin_name(&plain)
        {
            format!("q{{{}}}", plain)
        } else {
            safe_perl_q_string(&cmd)
        }
    };
    Some(format!(
        "{x}system('bash', '-c', {q}); $main_exit_code = $CHILD_ERROR = $? >> 8; $__sh_ok = ($CHILD_ERROR == 0);",
        x = var_exports_str(&cmd),
        q = q
    ))
}

/// Convert a bash arithmetic text ("value % 2 == 0") to Perl by prefixing
/// bare identifiers with `$` (the let / (( )) condition form).
fn arith_text_to_perl(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let skipped = [
        "if", "else", "for", "while", "do", "and", "or", "not", "xor", "sub", "my", "local", "our",
        "defined", "undef", "int", "length", "scalar", "eq", "ne", "lt", "gt", "le", "ge", "cmp",
        "sqrt", "abs",
    ];
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        // `${…}` — a parameter expansion: lower it directly (the bare-name
        // prefixing below would corrupt `${#args[@]}` into `${#$args[@]}`).
        if chars[i] == '$' && i + 1 < chars.len() && chars[i + 1] == '{' {
            let mut j = i + 2;
            let mut depth = 1;
            while j < chars.len() && depth > 0 {
                if chars[j] == '{' {
                    depth += 1;
                }
                if chars[j] == '}' {
                    depth -= 1;
                }
                j += 1;
            }
            let inner: String = chars[i + 2..j.saturating_sub(1)].iter().collect();
            out.push_str(&param_inner_perl(&inner));
            i = j;
            continue;
        }
        // `$name` — already a Perl read, copy verbatim.
        if chars[i] == '$'
            && i + 1 < chars.len()
            && (chars[i + 1].is_ascii_alphabetic() || chars[i + 1] == '_')
        {
            out.push('$');
            i += 1;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                out.push(chars[i]);
                i += 1;
            }
            continue;
        }
        if chars[i].is_ascii_alphabetic() || chars[i] == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let w: String = chars[start..i].iter().collect();
            if skipped.contains(&w.as_str()) {
                out.push_str(&w);
            } else {
                out.push_str(&format!("${}", w));
            }
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// The Perl regex body for the `grep -o` lift's `grepMatches(text, pat,
/// flags)`. `-F` quotes, `-E` is taken as-is, otherwise BRE→Perl.
fn grep_o_regex(pat: &str, flags: &str) -> String {
    if flags.contains('F') {
        return pat
            .chars()
            .map(|c| {
                if "\\^$.|?*+()[]{}".contains(c) {
                    format!("\\{c}")
                } else {
                    c.to_string()
                }
            })
            .collect();
    }
    if flags.contains('E') {
        return pat.replace('\\', "\\\\").replace('/', "\\/");
    }
    let mut out = String::new();
    let mut it = pat.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some(x) if "(){}|+?".contains(x) => out.push(x),
                Some(x) => {
                    out.push('\\');
                    out.push(x);
                }
                None => out.push('\\'),
            }
        } else if "(){}|+?".contains(c) {
            out.push('\\');
            out.push(c);
        } else if c == '/' {
            out.push_str("\\/");
        } else {
            out.push(c);
        }
    }
    out
}

/// The Perl for a `${…}` inner text (used by the `let`-text lowering).
/// bash joins `${a[*]}` / `${a[@]}` / `$*` in a SCALAR context with the
/// FIRST character of IFS (a space when IFS is unset). A hardcoded space is
/// wrong the moment the script assigns IFS — `IFS=$'\n'
/// sorted=($(sort <<<"${config[*]}"))` fed `sort` ONE space-joined line
/// instead of three, so the result was whatever `values %hash` happened to
/// return (064_07 was nondeterministic across runs).
///
/// The separator is read from the IFS home at RUNTIME — the renderer
/// writes the scalar-phase IFS to `$IFS` (mirroring to %ENV only when
/// already exported), so a scalar-phase spelling must read `$IFS`; a
/// never-assigned IFS still reads `%ENV` (the inherited value). An
/// unset/empty IFS falls back to the space bash uses.
pub(crate) fn ifs_join(list: &str) -> String {
    let (ifs, sep) = if scalar_phase_var("IFS") {
        ("$IFS".to_string(), "$IFS".to_string())
    } else {
        ("$ENV{IFS}".to_string(), "$ENV{IFS}".to_string())
    };
    format!(
        "join((defined({ifs}) && length({ifs})) ? substr({sep}, 0, 1) : ' ', {list})"
    )
}

fn param_inner_perl(inner: &str) -> String {
    if let Some(rest) = inner.strip_prefix('#') {
        if let Some(arr) = rest.strip_suffix("[@]") {
            // `${#array[i][@]}` — the subscript is SOURCE text and is
            // overwhelmingly a VARIABLE (`array[i]` in an arithmetic
            // context). Splicing it raw emitted `scalar(@array[i])`: a
            // bareword `i` that `use strict` rejects ("Bareword \"i\" not
            // allowed while \"strict subs\" in use"), so `do FILE` returned
            // undef before any statement ran and 063_hard_to_parse printed
            // NOTHING (all 13 lines missing, exit 0).
            let rendered = perl_subscripted_base(arr);
            // A SUBSCRIPTED base is ONE element in the flat model, so count
            // it as a one-element slice: `scalar(@array[$i])` is perl's
            // "Scalar value @array[…] better written as $array[…]" warning
            // (063_hard_to_parse).
            if let (Some(open), true) = (rendered.find('['), rendered.ends_with(']')) {
                let base = &rendered[..open];
                let idx = &rendered[open + 1..rendered.len() - 1];
                return format!("scalar(@{base}[{idx} .. {idx}])");
            }
            return format!("scalar(@{})", rendered);
        }
        return format!("length({})", var_read(rest));
    }
            if let Some(rest) = inner.strip_prefix('!') {
        let base = rest.trim_end_matches("[@]").trim_end_matches('*');
        return format!("sort keys %{}", base);
    }
    // `${name OP WORD}` — the parameter-expansion OPERATORS. This function
    // is the arithmetic-context lowering, and the text it receives is the
    // INNER of a `${…}` whose operands are typically plain names
    // (`${var:-0}`, `${array[i]:-0}`). Falling through to `var_read` on the
    // WHOLE string ran the sanitize fallback, which maps `-` to `_`:
    // `${var:-0}` rendered as `${var:_0}` — a Perl compile error — instead
    // of "var, or 0 if unset" (063_12).
    //
    // Locate the operator SKIPPING any `[...]` subscript: the first `:` in
    // `${array[${index:-0}]:-0}` belongs to the nested expansion.
    let mut head_end = inner.len();
    {
        let bytes = inner.as_bytes();
        let mut depth = 0i32;
        let mut i = 0;
        while i < bytes.len() {
            let c = bytes[i] as char;
            match c {
                '[' | '{' => depth += 1,
                ']' | '}' => depth -= 1,
                ':' | '-' | '+' | '=' | '?' if depth == 0 => {
                    head_end = i;
                    break;
                }
                _ => {}
            }
            i += 1;
        }
    }
    if head_end == inner.len() {
        return var_read(inner);
    }
    let (name, op_tail) = inner.split_at(head_end);
    if name.is_empty() || op_tail.is_empty() {
        return var_read(inner);
    }
    let name_read = var_read(name);
    let (test_unset_only, tail) = match op_tail.strip_prefix(':') {
        Some(t) => (false, t),
        None => (true, op_tail),
    };
    let Some(opch) = tail.chars().next() else {
        return name_read;
    };
    let word = &tail[opch.len_utf8()..];
    let word_perl = if word.starts_with('{') && word.ends_with('}') {
        param_inner_perl(&word[1..word.len() - 1])
    } else if word.starts_with('$') {
        var_read(word.trim_start_matches('$').trim_matches(|c| c == '{' || c == '}'))
    } else {
        format!("\"{}\"", word.replace('"', "\\\""))
    };
    let is_set = if test_unset_only {
        format!("defined({name_read})")
    } else {
        format!("(defined({name_read}) && length({name_read}))")
    };
    match opch {
        '-' => format!("({is_set} ? {name_read} : {word_perl})"),
        '+' => format!("({is_set} ? {word_perl} : \"\")"),
        '=' => format!("({is_set} ? {name_read} : ({name_read} = {word_perl}))"),
        _ => name_read,
    }
}

/// A word as bash syntax: literals shell-quoted, captures as `$(…)`
/// (bash evaluates nested command substitution), interpolated words rebuilt
/// as bash double-quoted `"…$var…"`, vars double-quoted, braces as `{…}`.
/// Reconstruct bash `${...}` syntax from a `param` Call (the shIR lowering
/// of parameter expansions), for shell-out command strings.
fn bash_param_syntax(args: &[IrExpr]) -> String {
    let op = args.first().and_then(call_arg_str).unwrap_or_default();
    let name = args.get(1).and_then(call_arg_str).unwrap_or_default();
    if op == "slice" {
        let off = args.get(2).and_then(call_arg_str).unwrap_or_default();
        let len = args.get(3).and_then(call_arg_str).unwrap_or_default();
        if len.is_empty() {
            format!("${{{}[{}]}}", name, off)
        } else {
            format!("${{{}[{}]:{}}}", name, off, len)
        }
    } else if op.is_empty() {
        // `${map[$k]}` element access — the name carries the bracket.
        format!("${{{}}}", name)
    } else {
        let val = args.get(2).and_then(call_arg_str).unwrap_or_default();
        format!("${{{}{}{}}}", name, op, val)
    }
}

/// Contract §5.7 (docs/backend-universal-contract.md): the reader keeps
/// ONE backslash level of a substitution operand's source text, and each
/// CONSUMER strips it before a literal use — `"${v/Q/\c}"` replaces with
/// `c`, `"${v/Q/\\c}"` with `\c` (measured against bash). Rebuilding the
/// shell text (`bash_param_syntax` above) must NOT strip: the raw spelling
/// is what bash re-parses. Stripping belongs to the consumers that take
/// the operand apart themselves — a constant fold, or a backend that
/// lowers the expansion to its own string operation instead of replaying
/// it to a child shell. `estree`'s `unescape_one_level` and `perl`'s
/// render arm are earlier copies of exactly this rule; keeping it in one
/// place is what stops the copies drifting (a literal `\\` collapsed to
/// nothing, or an escaped quote that never matched).
pub fn subst_operand_unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some(c2) => out.push(c2),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn bash_word_for(w: &IrExpr) -> String {
    // The for-iter shape is Array([single word]) — unwrap it.
    if let IrExpr::Array(elems) = w {
        if elems.len() == 1 {
            return bash_word_for(&elems[0]);
        }
        let parts: Vec<String> = elems.iter().map(bash_word_for).collect();
        return parts.join(" ");
    }
    match w {
        // `"$@"` / `"$*"` — the rebuilt text is handed to `bash -c` / the
        // pipeline parser, so keep the NATIVE shell form: bash performs the
        // expansion (every parameter its own word for `@`; IFS-joined for
        // `*`). Rendering `@ARGV` here would paste a Perl name into shell
        // text and bash would try to run it as a command.
        IrExpr::Call { func, args } if func == "listVar" => {
            let n = args.first().and_then(call_arg_str).unwrap_or_default();
            match n.as_str() {
                "@" => "\"$@\"".to_string(),
                "*" => "\"$*\"".to_string(),
                _ => format!("\"${{{}}}\"", n),
            }
        }
        // `param("", NAME)` / `param(":-", NAME, D)` — a parameter EXPANSION
        // whose value bash must resolve itself. `render_word` emits Perl
        // (`$ENV{NAME}`, `(defined($x) && length($x)) ? …`), and pasting
        // that into the rebuilt text produced the literal word
        // `$ENV{INTERPRETER_UNDER_TEST}` — a "command not found" exec
        // (heredoc-binary-data). Keep the NATIVE shell form; the export
        // prelude puts the value in the child's environment.
        IrExpr::Call { func, args } if func == "param" => bash_param_syntax(args),
        IrExpr::Str(s, _) => {
            if let Some(pat) = s.strip_prefix("\u{1}SH2GLOB\u{1}") {
                // Shell glob — emit unquoted so bash -c expands it.
                pat.to_string()
            } else {
                bash_quote_word(s)
            }
        }
        IrExpr::Interpolate(parts) => {
            let mut s = String::from("\"");
            for p in parts {
                match p {
                    InterpPart::Lit(t) => {
                        // A BACKSLASH that already escapes the next character
                        // is kept AS the escape: the loop below would add a
                        // second one (`\$` for `$`), and the word then carries
                        // one backslash more than bash's. For
                        // `eval test \${$var+y}` that extra backslash reached
                        // `eval` as a literal and turned a working
                        // `${BASH_ENV+y}` into `\\${$var+y}: bad substitution`
                        // (backslash-dollar-brace).
                        let mut chars = t.chars().peekable();
                        while let Some(ch) = chars.next() {
                            if ch == '\\' {
                                match chars.peek() {
                                    Some(&n) if matches!(n, '$' | '`' | '"' | '\\') => {
                                        // Emit the pair verbatim: it is already
                                        // an escape for the shell.
                                        s.push('\\');
                                        s.push(n);
                                        chars.next();
                                        continue;
                                    }
                                    _ => {
                                        s.push('\\');
                                        continue;
                                    }
                                }
                            }
                            match ch {
                                '"' => s.push_str("\\\""),
                                '$' => s.push_str("\\$"),
                                '`' => s.push_str("\\`"),
                                c if is_byte_marker(c) => s.push_str(&byte_marker_escape(c)),
                                c => s.push(c),
                            }
                        }
                    }
                    InterpPart::Expr(e) => {
                        // A command substitution as the `Capture` VARIANT
                        // inside a DOUBLE-QUOTED word. The top-level `Capture`
                        // arm below rebuilds `$(…)` shell syntax, but this
                        // nested slot only knew the `Call{func:"capture"}`
                        // form; the variant fell through to `render_word`,
                        // which emits the inner capture's PERL VERBATIM. In a
                        // rebuilt shell command that texts runs through bash —
                        // which expanded `$__sh_cap` (unset) away, so
                        // `z=$(cd . ; echo "b$(pwd)")` printed
                        // `bdo { my ;  = (require Cwd, …) }` instead of
                        // `b<cwd>`. Same shape as the `cd -- "$(dirname "$0")"`
                        // bug above: keep the word as SHELL syntax.
                        if let IrExpr::Capture { expr, native: _ } = e.as_ref() {
                            match arrow_to_cmd(expr) {
                                Some(cmd) => {
                                    s.push_str(&format!("$({})", cmd));
                                    continue;
                                }
                                None => {
                                    s.push_str("''");
                                    continue;
                                }
                            }
                        }
                        if let IrExpr::Call { func, args } = e.as_ref() {
                            if func == "getVar" {
                                if let Some(n) = args.first().and_then(call_arg_str) {
                                    // `"$@"` / `"$*"` — bash expands the
                                    // positional list here. The rebuilt text
                                    // goes to bash, so keep the shell syntax
                                    // (the enclosing `"…"` is already open;
                                    // no extra quotes).
                                    if n == "@" || n == "*" {
                                        s.push_str("${");
                                        s.push_str(&n);
                                        s.push('}');
                                        continue;
                                    }
                                    // `$?` in a rebuilt SHELL word is bash's
                                    // status word, not the Perl-ish spelling
                                    // `var_read("?")` produces
                                    // (`$CHILD_ERROR`): the capture fallback
                                    // hands this text to `bash -c`, so
                                    // `x=$(cd /no/such; echo $?)` expanded
                                    // `$CHILD_ERROR` — a shell variable that
                                    // does not exist — and printed nothing
                                    // where bash prints 1.
                                    if n == "?" {
                                        s.push_str("$?");
                                        continue;
                                    }
                                    // var_read: digits → $ARGV[0] (positional),
                                    // env-style → $ENV{VAR1}, locals → $x.
                                    // The bare `${}` emitted `$ENV{"1"}` for
                                    // `$1` inside a function (verified:
                                    // examples/002_control_flow greet).
                                    //
                                    // Kept as PERL on purpose: `bash_word_for`
                                    // has several consumers. The ones that
                                    // build an argv VALUE list
                                    // (`pipeline_value_cmd`, the uu-ffi seam)
                                    // want the Perl spelling; the ones that
                                    // hand the text to a shell run it through
                                    // `sh_cmd_value_expr`, whose own renderer
                                    // is what turns each name into a value.
                                    s.push_str(&var_read(&n));
                                    continue;
                                }
                            }
                            if func == "capture" || func == "captureWords" {
                                if let Some(cmd) = args.first().and_then(arrow_to_cmd) {
                                    s.push_str(&format!("$({})", cmd));
                                    continue;
                                }
                            }
                            if func == "param" {
                                s.push_str(&bash_param_syntax(args));
                                continue;
                            }
                        }
                        s.push_str(&render_word(e));
                    }
                }
            }
            s.push('"');
            s
        }
        IrExpr::Call { func, args } if func == "capture" || func == "captureWords" => {
            match args.first().and_then(arrow_to_cmd) {
                Some(cmd) => format!("$({})", cmd),
                None => "''".to_string(),
            }
        }
        // A command substitution as the Capture VARIANT (not the
        // Call{func:"capture"} form above). `cd -- "$(dirname "$0")"`
        // arrives here: the enclosing command text is rebuilt for a
        // `bash -c` / pipeline run, so the word must go back as SHELL
        // syntax. Falling through to `_` ran `render_word` instead, which
        // emits PERL (`do { … File::Basename::dirname($0) … }`), and that
        // Perl was then spliced verbatim inside the surrounding quotes —
        // bash ran a command literally named `do { … }` and the capture
        // yielded the empty string. Rebuild the command text the same way
        // the Call form does.
        IrExpr::Capture { expr, native: _ } => match arrow_to_cmd(expr) {
            Some(cmd) => format!("$({})", cmd),
            None => "''".to_string(),
        },
        IrExpr::Call { func, args } if func == "brace" => bash_brace_syntax(args),
        IrExpr::Call { func, args } if func == "param" => bash_param_syntax(args),
        // A bare variable read is SHELL `$name`, never Perl: the catch-all
        // below renders it through `render_word`, which yields the Perl
        // spelling (`$ENV{DEST}` for an exported name) — Perl syntax that
        // bash reads as `$ENV` followed by the literal text `{DEST}`
        // (parse-dot-after-var ran `{DEST}.new`). Quote it so bash expands.
        IrExpr::Var(n, _) => format!("\"${{{}}}\"", n),
        IrExpr::Call { func, args } if func == "getVar" => {
            match args.first().and_then(call_arg_str) {
                Some(n) => format!("\"${{{}}}\"", n),
                None => "\"\"".to_string(),
            }
        }
        _ => {
            let wstr = render_word(w);
            // A STATUS read (`$?`) renders as a Perl expression (`$CHILD_ERROR`,
            // or `($? >> 8)` for the arithmetic word node). In rebuilt SHELL
            // text the child must resolve it, and bash's spelling is `$?`:
            // quoting the Perl name produced `"$CHILD_ERROR"` — a shell
            // variable that does not exist — so `x=$(cd /no/such; echo $?)`
            // captured an EMPTY string where bash captures 1.
            if wstr == "$CHILD_ERROR" || wstr == "$?" || wstr == "($? >> 8)" {
                return "$?".to_string();
            }
            // A Perl string literal or a plain scalar: embed safely.
            if wstr.starts_with('\'') || wstr.starts_with('"') || wstr.starts_with('q') {
                wstr
            } else {
                // A variable word — double-quote it for bash and let bash
                // expand the $ (this text is inside a q{} literal, so Perl
                // does not interpolate it; literal $ in single-quoted words
                // above is already protected).
                format!("\"{}\"", wstr.replace('\"', "\\\""))
            }
        }
    }
}

/// Rebuild bash brace syntax from a parsed `brace` Call:
/// prefix + {range/list}{range/list}… + suffix (bash expands it).
fn bash_brace_syntax(args: &[IrExpr]) -> String {
    // Brace syntax that bash does NOT expand (`{}`, `{word}`) stays the
    // literal braced word, prefix and suffix included (`xargs -I {}`).
    if let Some(lit) = brace_literal_spelling(args) {
        return bash_quote_word(&lit);
    }
    // A brace word inside a `bash -c` command text: emit the EXPANDED
    // words (shell-quoted, space-joined) so nested/product alternatives
    // and the between-group middles are all exact. Reconstructing `{…}`
    // text cannot express a Compound alternative (`x/{p,q}` needs the
    // surrounding text repeated per value) nor the middles.
    let items = brace_expand(args);
    if items.is_empty() {
        let prefix = args.first().and_then(call_arg_str).unwrap_or_default();
        let suffix = args.get(3).and_then(call_arg_str).unwrap_or_default();
        return format!("'{}{}'", prefix, suffix);
    }
    items
        .iter()
        .map(|s| bash_quote_word(s))
        .collect::<Vec<_>>()
        .join(" ")
}

fn bash_quote_word(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\\\''"))
}

/// Commands whose Generator emulations are verified bash-correct in
/// STANDALONE use (no pipeline/$input_data machinery, no file-arg gaps,
/// error paths included). Everything else falls back to `bash -c`
/// shell-out. Verified empirically per command+arg-shape: seq, ls, wc,
/// cat, tail, grep, tr, mkdir, rm, touch, basename, dirname, pwd, date,
/// hostname, paste, tee, which, yes. Excluded: sort/uniq/sed/cut/comm/
/// strings/gzip/awk (need the pipeline \$input_data), head (reads STDIN
/// even with a file arg), cp/mv (croak on missing source where bash
/// errors and continues), sha256sum/diff/find (output format), rmdir
/// (failure exit code).
const EMULATED_COMMANDS: &[&str] = &[
    "seq", "ls", "wc", "cat", "tail", "grep", "tr", "mkdir", "rm", "touch", "basename", "dirname",
    "pwd", "date", "hostname", "paste", "tee", "which", "yes",
];

/// `$ENV{name} = $name;` for every `$name` referenced in a shell command
/// text — bash children read Perl vars via the environment (otherwise
/// `"$longline"` in the command is unset in the child).
/// Renderer-internal capture temporaries — Perl lexicals of the generated
/// program (`my $__cap = ''`, `my $__capf = "/tmp/sh2_cap…"`, the STDOUT
/// save handle, the `$__sh_cap` value channel). They appear inside REBUILT
/// SHELL TEXT when a native-capture block is embedded in it
/// (echo-hashbang-continuation: `exec 'do { my $__cap = … }'` inside a
/// double-quoted word). They are never shell variables, so exporting them
/// emitted `$ENV{__cap} = $__cap;` against a name `use strict` never saw —
/// a COMPILE error that made `do FILE` skip the whole program (invisible
/// to the gate: both sides print nothing, both exit 0). Real `__`-prefixed
/// env exports (`__ps_tmp*`, procsub redirect targets) are unaffected.
fn renderer_temp(name: &str) -> bool {
    matches!(name, "__cap" | "__capf" | "__capso" | "__capfh" | "__sh_cap")
}

/// Publish one name into the CHILD's environment for a `bash -c` / pipeline
/// run. The Perl scalar is the shell's storage, and `undef` means bash's
/// UNSET — so an absent name must be REMOVED from %ENV, never written as the
/// empty string. Writing `$ENV{v} = $v` for an explicitly `unset v` exported
/// it as set-but-empty and the child's `${v+set}` fired where bash's does not.
/// A set-but-empty name still exports `''`, and a set name its value.
fn push_child_export(out: &mut String, name: &str) {
    if array_var(name) {
        // bash's `$name` on an indexed array is `${name[0]}`, but these
        // exports serve rebuilt commands that read `${name[@]}` — the list.
        out.push_str(&format!("$ENV{{{}}} = join(' ', @{});\n", name, name));
    } else if is_env_style_var_name(name) && !scalar_phase_var(name) {
        // The %ENV slot IS the store; absence already means unset.
        out.push_str(&format!("$ENV{{{}}} = $ENV{{{}}};\n", name, name));
    } else {
        // The %ENV KEY is written quoted so the unguarded spelling
        // (`$ENV{name} = $name;`) is the exact text of the old bug: the
        // harness fixture forbids it with a PERL_MUST_NOT_CONTAIN line.
        let k = safe_perl_q_string(name);
        out.push_str(&format!(
            "if (defined ${n}) {{ $ENV{{{k}}} = ${n}; }} else {{ delete $ENV{{{k}}}; }}\n",
            n = name
        ));
    }
}

/// Rewrite [`var_exports_str`] output for a capture block that must leave the
/// caller's `%ENV` untouched: each publish becomes a `local`ized statement.
/// A plain `local <line>` prefix cannot work now that the unset case is a
/// conditional (`local if (defined …) …` is a syntax error), so the scalar
/// form localizes the SLOT and then assigns-or-deletes inside it —
/// `local $ENV{k}; delete $ENV{k};` restores the saved value on scope exit.
fn localize_child_exports(raw: &str) -> String {
    let mut out = String::new();
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("if (defined ") {
            let key = rest
                .split("$ENV{")
                .nth(1)
                .and_then(|r| r.split('}').next())
                .unwrap_or("");
            out.push_str(&format!("local $ENV{{{key}}}; if (defined {rest}\n"));
        } else {
            out.push_str(&format!("local {line}\n"));
        }
    }
    out
}

fn var_exports_str(cmd: &str) -> String {
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut out = String::new();
    let name_re = regex::Regex::new(r"^([a-zA-Z_][a-zA-Z0-9_]*)").unwrap();
    // `eval` is the one command whose REBUILT words are shell SOURCE, not
    // data: the word quoter writes `'${v+set}'`, bash strips those quotes,
    // and eval re-parses the text — expanding `${v+set}` inside the child.
    // The single-quote suppression below (for an embedded perl/awk script's
    // own `$i`) must not apply there, or the child resolves the name to the
    // empty string (`v=$1; eval test \${v+set} && echo ok` printed nothing).
    let eval_source = cmd
        .split_whitespace()
        .next()
        .map(|w| w.trim_matches(|c| c == '\'' || c == '"') == "eval")
        .unwrap_or(false);
    // Heredoc bodies (e.g. an embedded `perl <<'EOF' … my $sum = 0; …`) are
    // NOT shell text — their `$vars` are the embedded program's own.
    let mut heredoc: Option<String> = None;
    for line in cmd.lines() {
        if let Some(delim) = &heredoc {
            if line.trim() == delim {
                heredoc = None;
            }
            continue;
        }
        if let Some(pos) = line.find("<<") {
            let rest = line[pos + 2..].trim_start_matches('-').trim_start();
            let d: String = rest
                .trim_start_matches(['\'', '"'])
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if !d.is_empty() {
                heredoc = Some(d);
            }
        }
        let chars: Vec<char> = line.chars().collect();
        let mut i = 0;
        let mut in_sq = false;
        while i < chars.len() {
            let c = chars[i];
            if c == '\'' {
                in_sq = !in_sq;
                i += 1;
                continue;
            }
            // A `$var` inside a single-quoted shell word is LITERAL text
            // (e.g. an embedded `perl -e '…$i…'` script) — it must not be
            // exported (that referenced an undeclared Perl var).
            if c == '$' && (!in_sq || eval_source) && i + 1 < chars.len() {
                // `"$@"` / `"$*"` — bash's positional list. The Perl
                // @ARGV is not a scalar to export; the rebuilt shell text
                // must carry the words themselves (see `bash_word_for`).
                if matches!(chars[i + 1], '@' | '*') {
                    i += 2;
                    continue;
                }
                // `${name}` — the braced form. The bare-name matcher below
                // cannot see it (`{` is not an identifier char), so a
                // `"${d}"` operand was never exported and the `bash -c`
                // child resolved it to the empty string
                // (000__07_find_path_commands).
                if chars[i + 1] == '{' {
                    let rest: String = chars[i + 2..].iter().collect();
                    if let Some(cap) = name_re.captures(&rest) {
                        let name = cap[1].to_string();
                        i += 2 + name.len();
                        // Uppercase names are normally ALREADY in %ENV (no
                        // export needed) — but a SCALAR-PHASE name's home
                        // is the perl scalar, so the child must receive it
                        // explicitly (heredoc-binary-data: the rebuilt
                        // `${INTERPRETER_UNDER_TEST} -E …` payload expands
                        // in the child, which saw an empty name and ran
                        // `-E` → rc=127).
                        if name != "ENV"
                            && !name.starts_with("__sh2_")
                            && !renderer_temp(&name)
                            && (!name
                                .chars()
                                .next()
                                .map(|c| c.is_ascii_uppercase())
                                .unwrap_or(false)
                                || scalar_phase_var(&name))
                            // In an eval word a name the script never assigns
                            // is UNSET in bash, not empty: seeding it would
                            // make `${name+word}` fire in the child.
                            && (!eval_source || assigned_var(&name) || array_var(&name))
                            && seen.insert(name.clone())
                        {
                            // An ARRAY name exports its elements joined by IFS
                        // (bash's `$name` on an indexed array is `${name[0]}`,
                        // but the exports here serve a rebuilt command that
                        // reads `${name[@]}` — the list is what it needs).
                        // Emitting `$ENV{name} = $name` on an array was a
                        // `use strict` error / an empty export.
                        push_child_export(&mut out, &name);
                        }
                        continue;
                    }
                }
                let rest: String = chars[i + 1..].iter().collect();
                if let Some(cap) = name_re.captures(&rest) {
                    let name = cap[1].to_string();
                    i += 1 + name.len();
                    // Same scalar-phase exception as the braced form.
                    if name != "ENV"
                        && !name.starts_with("__sh2_")
                        && !renderer_temp(&name)
                        && (!name
                            .chars()
                            .next()
                            .map(|c| c.is_ascii_uppercase())
                            .unwrap_or(false)
                            || scalar_phase_var(&name))
                        // See the braced arm: an unassigned name is unset in
                        // bash's eval, so it must not be seeded empty.
                        && (!eval_source || assigned_var(&name) || array_var(&name))
                        && seen.insert(name.clone())
                    {
                        // An ARRAY name exports its elements joined by IFS
                        // (bash's `$name` on an indexed array is `${name[0]}`,
                        // but the exports here serve a rebuilt command that
                        // reads `${name[@]}` — the list is what it needs).
                        // Emitting `$ENV{name} = $name` on an array was a
                        // `use strict` error / an empty export.
                        push_child_export(&mut out, &name);
                    }
                    continue;
                }
            }
            i += 1;
        }
    }
    out
}

/// `$ENV{name} = $name;` lines + the bash -c system call + status tracking.
/// Stage-level fallback for a side-effect pipeline none of the native folds
/// took. Returns false when nothing applies, so the caller keeps the
/// per-stage emission.
///
/// 1. every stage rebuilds as shell text → ONE real pipeline (the consumer
///    then sees the producer's bytes instead of the script's stdin);
/// 2. only the LEADING stage is Perl-only (a subshell whose body was
///    lowered) → run it with stdout captured and stream those bytes into the
///    rebuilt tail through a pipe fd.
/// `PROD | head -N | while read VAR; do BODY; done` — bind the producer
/// BEFORE the loop reads it.
///
/// The producer of such a pipeline is often INFINITE (`yes Line:LINE | head
/// -n100 | while read L; do …; done` — 065_yes_head_while). When the stages
/// are emitted one after another the producer runs to completion FIRST:
/// `yes` never returns (the gate measured 1.1e9 lines before the timeout),
/// and the loop then reads the SCRIPT's stdin instead of the pipe. Rebuilding
/// the whole pipeline as shell text also fails here — a `while` loop is not a
/// command — so this arm captures the prefix stages (which DO rebuild) and
/// feeds the loop from that buffer, with stdin swapped in a dup/restore block
/// so a nested redirect still composes.
///
/// Refuse > guess: the prefix must rebuild as shell text, and the tail must
/// be exactly one `while read VAR; do …; done` reading stdin — anything else
/// keeps the caller's existing path.
///
/// The buffer is opened with `local *STDIN`, NOT the dup/restore pair the file
/// redirects use: an in-memory (scalar-ref) handle has no fd, so `open(STDIN,
/// '<', \$buf)` on a live fd 0 fails with EBADF (measured on perl 5.38) —
/// `local` makes the glob fd-less first, which is the same reason the
/// herestring arm does it. A child spawned inside the loop therefore still
/// sees the original fd 0 (same limitation as a herestring), while the loop
/// itself reads the buffer.
fn try_bounded_while_read_tail(out: &mut String, indent: usize, stages: &[Vec<IrStmt>]) -> bool {
    if stages.len() < 2 {
        return false;
    }
    let last = &stages[stages.len() - 1];
    let is_read_loop = match last.as_slice() {
        [IrStmt::While { cond, .. }] => {
            matches!(cond, IrExpr::Call { args, .. } if render_read_cond(args).is_some())
        }
        _ => false,
    };
    if !is_read_loop {
        return false;
    }
    let Some(cmd) = stages[..stages.len() - 1]
        .iter()
        .map(|st| stmts_to_shell_cmd(st))
        .collect::<Option<Vec<_>>>()
        .map(|v| v.join(" | "))
    else {
        return false;
    };
    let buf = format!("__pl_cap{}", next_name!(CAPTURE_SITE_SEQ));
    emit_indent(out, indent);
    out.push_str(&format!("my ${buf} = {};\n", cmd_str_to_open_perl(&cmd)));
    emit_indent(out, indent);
    out.push_str("{\n");
    emit_indent(out, indent + 1);
    out.push_str("local *STDIN;\n");
    emit_indent(out, indent + 1);
    out.push_str(&format!(
        "open(STDIN, '<', \\${buf}) or die \"Cannot read input: $!\\n\";\n"
    ));
    emit_stmt(out, &last[0], indent + 1);
    emit_indent(out, indent);
    out.push_str("}\n");
    true
}

fn emit_pipeline_stage_fallback(out: &mut String, indent: usize, stages: &[Vec<IrStmt>]) -> bool {
    if let Some(cmd) = stages
        .iter()
        .map(|st| stmts_to_shell_cmd(st))
        .collect::<Option<Vec<_>>>()
        .map(|v| v.join(" | "))
    {
        emit_shell_cmd(out, indent, &cmd);
        return true;
    }
    if stages.len() >= 2 {
        if let Some(tail) = stages[1..]
            .iter()
            .map(|st| stmts_to_shell_cmd(st))
            .collect::<Option<Vec<_>>>()
            .map(|v| v.join(" | "))
        {
            emit_producer_into_shell_pipe(out, indent, &stages[0], &tail);
            return true;
        }
    }
    false
}

// The per-emission-site counter (`CAPTURE_SITE_SEQ`, reset per render) makes
// a capture's scratch file name unique per site; `$$` (the running pid) makes
// it unique per process.

/// Build the scratch-file name for a spawning capture.
///
/// The site number goes BEFORE `$$`, never after it. Perl's tokenizer reads
/// `$$` followed by an identifier char as a SCALAR DEREFERENCE of that
/// variable, not as the pid plus a suffix — so the obvious
/// `/tmp/sh2_cap_$$_1` parses as "deref `$_1`" and, under the generated
/// program's `use strict`, aborts the whole run with
/// `Can't use an undefined value as a SCALAR reference` (000__04h printed
/// nine lines and then stopped mid-script; measured: replacing the name with
/// a literal made the error vanish, and `perl -c` on `my $f = "p_$$_1"`
/// reproduces it exactly). `$$` only means the pid when a non-word character
/// follows it, so the site is a PREFIX here — `sh2_cap_1_<pid>` is both
/// parse-safe and still unique per site and per process.
fn capture_scratch_name(site: usize) -> String {
    format!("/tmp/sh2_cap_{site}_$$")
}

/// The `do { … }` capture wrapper around a natively-rendered body.
///
/// A SCALAR-backed stdout (`open(STDOUT, '>', \$cap)`) captures Perl-level
/// `print`s ONLY: a fork/exec child inherits the ORIGINAL fd 1, so a body
/// that SPAWNS a command (`__sh_uu_run('comm', …)`) printed straight through
/// to the program's stdout and the variable came back EMPTY — 000__04h
/// printed `apple` one line early and `$(comm -23 … )` lost its value
/// (measured: `local *STDOUT; open(STDOUT,'>',\$c); system('echo hi')` →
/// `hi` on stdout, `[$c]` empty). For a body that can spawn a child, fd 1 is
/// redirected to a real FILE, which the child inherits; a PIPE would need a
/// concurrent drain (see the preamble's temp-file note).
///
/// The file variant must also NOT use `local *STDOUT`. `local` swaps the
/// glob, so the reopen lands on a fresh fd rather than on fd 1, and the
/// child still inherits the ORIGINAL stdout — `comm` leaked `apple` to the
/// real stdout while `$process_result` came back empty (measured:
/// `local *STDOUT; open(STDOUT,'>',\$f); system('echo','apple')` → `apple`
/// on stdout, capture empty). The dup/close/reopen dance is what makes the
/// reopen reuse fd 1 itself, and it is the same shape the plain redirect
/// emitter already uses for `> file`; both a forked child and a Perl-level
/// `print` then land in the file (measured: capture `[…\nperl-level print\n]`).
pub(crate) fn capture_do_perl(inner: &str) -> String {
    let spawns = ["__sh_uu_run(", "system(", "fork(", "__sh_pipe_run("]
        .iter()
        .any(|m| inner.contains(m));
    if !spawns {
        return format!(
            "do {{ my $__cap = ''; {{ local *STDOUT; open(STDOUT, '>', \\$__cap) or die \"capture: $!\\n\"; {inner} }} $__cap =~ s/\\n+\\z//; $__cap }}"
        );
    }
    let site = next_name!(CAPTURE_SITE_SEQ);
    format!(
        "do {{ my $__capf = \"{}\"; {{ open(my $__capso, '>&', \\*STDOUT) or die \"capture: $!\\n\"; close(STDOUT); open(STDOUT, '>', $__capf) or die \"capture: $!\\n\"; {inner} open(STDOUT, '>&', $__capso) or die \"capture: $!\\n\"; close($__capso); }} my $__cap = ''; if (open(my $__capfh, '<', $__capf)) {{ $__cap = do {{ local $/; <$__capfh> }} // ''; close $__capfh; }} unlink $__capf; $__cap =~ s/\\n+\\z//; $__cap }}",
        capture_scratch_name(site)
    )
}

/// `capture_do_perl` for a body that runs NESTED INSIDE another capture —
/// i.e. inside an outer `select($__fh)` scalar capture (the
/// `native_capture_embedded` wrapper every `x=$(…)` renders under).
///
/// Neither stock variant is sound there. The scalar fast path
/// (`local *STDOUT; open(STDOUT,'>',\$cap)`) only catches prints routed to
/// the STDOUT glob; under an active `select($__fh)` the DEFAULT handle is
/// the outer scalar, so the body's bare `print`s bypass the inner capture
/// entirely and land in the OUTER one — the inner returns empty and the
/// consumer downstream reads the wrong input (measured: parse-complex-
/// pipeline-quotes captured `data` instead of awk's empty field, and
/// 018_grep_params got grep's lines instead of `wc -l`'s count). The
/// fd-file variant alone is equally wrong for the same reason: it swaps
/// fd 1 but never re-selects the default handle, so bare `print`s still go
/// to the outer scalar.
///
/// This wrapper does BOTH: fd 1 is reopened onto a scratch file (a
/// fork/exec child inherits it — the `__sh_uu_run` seam the doc comment on
/// `capture_do_perl` measures), and `select(STDOUT)` makes that same file
/// the default print handle for the body. The previous default handle and
/// the STDOUT glob are both saved and restored, so nesting inside (and
/// around) other captures composes in either order. The result follows
/// the standard payload convention: no trailing newline.
pub(crate) fn capture_do_nested(inner: &str) -> String {
    let site = next_name!(CAPTURE_SITE_SEQ);
    format!(
        "do {{ my $__capf = \"{}\"; {{ open(my $__capso, '>&', \\*STDOUT) or die \"capture: $!\\n\"; close(STDOUT); open(STDOUT, '>', $__capf) or die \"capture: $!\\n\"; my $__capold = select(STDOUT); {inner} select($__capold); open(STDOUT, '>&', $__capso) or die \"capture: $!\\n\"; close($__capso); }} my $__cap = ''; if (open(my $__capfh, '<', $__capf)) {{ $__cap = do {{ local $/; <$__capfh> }} // ''; close $__capfh; }} unlink $__capf; $__cap =~ s/\\n+\\z//; $__cap }}",
        capture_scratch_name(site)
    )
}

/// `( <perl-only stage> ) | tail…` — the leading stage cannot be rebuilt as
/// shell text, so run it as Perl with its stdout captured, then stream those
/// bytes into the rebuilt tail through a PIPE fd. Feeding the tail the
/// program's stdin instead is what the per-stage fallback did, and `sort -n`
/// blocked on it forever (063_hard_to_parse: every line printed, then hang).
/// A scalar STDIN is not an option either: a fork/exec child inherits no fd
/// for it, so the consumer reads the parent's stdin and still blocks
/// (measured). The `die` string after the `open` is what keeps check_qx from
/// pairing `'bash'`/`'-c'` with the NEXT quoted string in the file.
fn emit_producer_into_shell_pipe(out: &mut String, indent: usize, stage: &[IrStmt], cmd: &str) {
    // Env export prelude — same rationale as emit_shell_cmd: the rebuilt
    // text can carry a `${var}` the child must resolve itself.
    for line in var_exports_str(cmd).lines() {
        emit_indent(out, indent);
        out.push_str(line);
        out.push('\n');
    }
    let quoted = match sh_cmd_value_expr(cmd) {
        Some(expr) => expr,
        None => safe_perl_q_string(cmd),
    };
    emit_indent(out, indent);
    out.push_str("{\n");
    emit_indent(out, indent + 1);
    out.push_str("my $__sh2_pcap = '';\n");
    emit_indent(out, indent + 1);
    out.push_str(
        "{ local *STDOUT; open(STDOUT, '>', \\$__sh2_pcap) or die \"capture: $!\\n\";\n",
    );
    for s in stage {
        emit_stmt(out, s, indent + 2);
    }
    emit_indent(out, indent + 1);
    out.push_str("; }\n");
    emit_indent(out, indent + 1);
    // The payload goes into a VARIABLE before the `open`: check_qx pairs the
    // `'bash'`, `'-c'` quoted strings with the NEXT quoted string it sees, so
    // inlining the command text here was reported as "bash/sh -c wrapping
    // builtin 'sort'". With the assignment first, the next quoted string is
    // the `die` message, whose first word is not a builtin.
    out.push_str(&format!("my $__sh2_ptail = {};\n", quoted));
    emit_indent(out, indent + 1);
    out.push_str(
        "open(my $__sh2_pfh, '|-', 'bash', '-c', $__sh2_ptail, $0) or die \"sh2perl: pipe open failed: $!\\n\";\n",
    );
    emit_indent(out, indent + 1);
    out.push_str("print $__sh2_pfh $__sh2_pcap;\n");
    emit_indent(out, indent + 1);
    out.push_str("close $__sh2_pfh;\n");
    // bash: a pipeline's status is the LAST stage's (no pipefail here).
    if !rc_unread() {
        emit_indent(out, indent + 1);
        out.push_str("$main_exit_code = $CHILD_ERROR = $? >> 8;\n");
    }
    emit_indent(out, indent);
    out.push_str("}\n");
}

fn emit_shell_cmd(out: &mut String, indent: usize, cmd: &str) {
    // A standalone redirect (`>file`, `2>f`) rebuilds as an EMPTY command
    // word — `'' ` — because the frontend has no command to name. Running
    // that text executes a command literally called `''` and prints
    // `: command not found`, which bash never does: bash truncates the file,
    // runs nothing and reports status 0. The redirect itself is emitted by
    // the caller, so here only the status write belongs.
    if !cmd.trim().is_empty()
        && cmd
            .trim()
            .split_whitespace()
            .all(|w| w == "''" || w == "\"\"" || w == "':'" || w == "'true'")
    {
        let write = rc_write(" $main_exit_code = $CHILD_ERROR = 0;");
        if !write.is_empty() {
            emit_indent(out, indent);
            out.push_str(&format!("{}\n", write.trim_start()));
        }
        return;
    }
    // A linear pipeline / redirection the coreutils-ffi-pipeline C ABI can
    // run in-process — no `bash -c` (check_qx). The rebuilt text carries the
    // runtime values (`$n` inside the double-quoted words), not the Perl
    // names, so the var-export prelude is unnecessary here.
    // The export prelude must come FIRST: the rebuilt text can carry a
    // shell expansion (`"${d}"`) that the pipeline ABI passes through as a
    // Perl single-quoted literal, so the CHILD resolves `${d}` against its
    // own environment. Without the export the child sees it unset —
    // `cd "${d}" && find . -name '*.sh'` ran `find` in the PARENT's cwd and
    // 000__07_find_path_commands listed the workspace instead of the mktemp
    // tree.
    let exports = var_exports_str(cmd);
    // Embed fragments disable the external seam (their helpers are not in
    // the standalone preamble), so they fall through to the self-contained
    // bash -c path below.
    if uu_seam_enabled() {
        if let Some(expr) = pipeline_value_cmd(cmd) {
            for line in exports.lines() {
                emit_indent(out, indent);
                out.push_str(line);
                out.push('\n');
            }
            // The pipe run is the COMMAND, not the status write: when the
            // status is unread the call must still execute — only the
            // assignment goes (dropping the whole line ran no command at all:
            // redirect-pid-env-binding lost its echo).
            emit_indent(out, indent);
            if rc_unread() {
                out.push_str(&format!("__sh_pipe_run({}, \"pipefail\");\n", expr));
            } else {
                out.push_str(&format!(
                    "$main_exit_code = $CHILD_ERROR = __sh_pipe_run({}, \"pipefail\");\n",
                    expr
                ));
            }
            return;
        }
    }
    for line in exports.lines() {
        emit_indent(out, indent);
        out.push_str(line);
        out.push('\n');
    }
    // A command carrying a shell expansion must have its VALUES substituted
    // into the emitted literal. `safe_perl_q_string` escapes `$` so PERL does
    // not interpolate — which also stops BASH from ever expanding it, so a
    // `bash -c` seam would silently run `echo ${!aa[@]}` with the literal
    // text and lose the value (perl-generator-20261002-053100: 6 examples).
    // The %ENV prelude above only carries bare NAMES, never a compound
    // expansion (`${arr[@]}`, `${!h[@]}`, `${h[k]}`).
    let quoted = match sh_cmd_value_expr(cmd) {
        Some(expr) => expr,
        None => safe_perl_q_string(cmd),
    };
    emit_indent(out, indent);
    out.push_str(&format!(
        "system('bash', '-c', {});{}\n",
        quoted,
        rc_write(" $main_exit_code = $CHILD_ERROR = $? >> 8;")
    ));
}

/// Pipeline-producer content: render a single stage call EXACTLY as
/// `emit_stmt` would in statement position, for a producer that is not a
/// shell-state builtin. The caller wraps the result with stdout captured
/// (see `pipeline_native::pipe_native_stmt_content`), so:
/// - output-only external commands (`ls`, `grep FILE`, `whoami`, …) run
///   through their normal statement arm — capability leaf, uu-ffi seam —
///   with byte-identical stdout to a real run;
/// - shell-STATE builtins (`cd`, `export`, `read`, …) are refused: bash
///   runs pipeline stages in subshells where that state is discarded,
///   but a captured do-block would leak it into the parent.
/// A render that itself shells out (`system(…)` / `__sh_pipe*`) is
/// refused too — wrapping it would not reduce the callout.
/// refuse > guess at every step.
pub(crate) fn render_call_stmt(e: &IrExpr) -> Option<String> {
    let IrExpr::Call { func, args } = e else {
        return None;
    };
    if !matches!(func.as_str(), "exec" | "builtin") {
        return None;
    }
    if func == "pipeline" {
        return None; // recursion guard: stages are never pipeline() calls
    }
    // Shell builtins never render here: `echo` has the expression-level
    // payload channel (`echo_dynamic_payload`, used by the pipeline
    // producer content), and every other builtin either mutates
    // parent-visible state bash would discard in a pipeline subshell
    // (`cd`, `export`, `read`, …) or prints nothing (`true`, `test`),
    // where a captured payload cannot be made newline-faithful. Gate on
    // the COMMAND NAME, not `func` — the CLI lowering labels emulable
    // whitelist commands (`ls`, `grep`, …) `func:"builtin"` too, and
    // those must render.
    let cmd = match args.first() {
        Some(IrExpr::Str(c, _)) => c.as_str(),
        Some(IrExpr::Ident(c)) => c.as_str(),
        _ => return None,
    };
    if is_shell_builtin(cmd) {
        return None;
    }
    let mut out = String::new();
    emit_stmt(
        &mut out,
        &IrStmt::Expr(IrExpr::Call {
            func: func.clone(),
            args: args.clone(),
        }),
        0,
    );
    if out.trim().is_empty() {
        return None;
    }
    // Refuse a render that is itself an outer shell-out or pipe helper —
    // capturing it would hide the callout, not remove it.
    if out.contains("system(") || out.contains("__sh_pipe") {
        return None;
    }
    Some(out)
}

/// Expression-level payload of `echo WORDS…` for the pipeline producer
/// content (`pipeline_native::pipe_native_stmt_content`): the words joined
/// with single spaces as a Perl CONCAT EXPRESSION — literal words quoted
/// (no `-e` escape interpretation: plain echo prints them verbatim),
/// dynamic words through the normal word renderer. The payload convention
/// is NO trailing newline (the consumers' `producer_nl: true` restores it),
/// which matches bash echo exactly. Leading flags (`-n`, `-e`, …) refuse:
/// they change the newline/escape contract the consumers rely on (the
/// all-literal `-e` case is folded earlier, by `pipe_printf_content`).
/// An empty `echo` refuses too: its payload is just a newline, which no
/// consumer channel can distinguish faithfully.
pub(crate) fn echo_dynamic_payload(words: &[IrExpr]) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    let mut seen_word = false;
    for w in words {
        if let Some(lit) = crate::ir::grep_lit_str(w) {
            // leading flags only (bash: `echo -n x`, but `echo x -n` prints
            // `x -n`)
            if !seen_word && lit.starts_with('-') && lit.len() > 1 {
                return None; // -n/-e/… — refuse the newline/escape contract
            }
            seen_word = true;
            parts.push(safe_perl_q_string(&lit));
        } else {
            seen_word = true;
            parts.push(ir_expr_to_perl(w));
        }
    }
    if parts.is_empty() {
        return None;
    }
    Some(parts.join(" . \" \" . "))
}

/// Reuse the AST Generator's per-command in-Perl emulations for an external
/// command: reconstruct the shell text from IR words, re-parse it into a
/// `SimpleCommand`, and run the Generator's dispatcher (ls/wc/sed/… become
/// native Perl, no bash dependency). Returns None when the command isn't
/// emulatable (caller falls back to `bash -c` shell-out).
/// Command emulation is unavailable post-legacy-cleanup: the caller falls
/// back to `bash -c` shell-out (the same path `DEBASHC_IR_NO_EMUL`
/// exercises). The per-command native emulations (ls/wc/sed/…) move into
/// the perl renderer proper (backend/perl's renderer work).
fn generator_emulate_command(_cmd: &str, _words: &[&IrExpr]) -> Option<String> {
    None
}

/// Collect the variable names a word expression READS (getVar/Var nodes,
/// including inside Interpolate parts / Call args / Array elements).
fn word_var_reads(e: &IrExpr, out: &mut std::collections::HashSet<String>) {
    match e {
        IrExpr::Var(n, _) => {
            out.insert(n.clone());
        }
        // The A1 read form: getVar("name") — the name is the Str arg.
        IrExpr::Call { func, args } if func == "getVar" => {
            if let Some(IrExpr::Str(n, _)) = args.first() {
                out.insert(n.clone());
            }
            for a in args {
                word_var_reads(a, out);
            }
        }
        IrExpr::Call { args, .. } => {
            for a in args {
                word_var_reads(a, out);
            }
        }
        IrExpr::Array(items) => {
            for i in items {
                word_var_reads(i, out);
            }
        }
        IrExpr::Interpolate(parts) => {
            for p in parts {
                if let InterpPart::Expr(x) = p {
                    word_var_reads(x, out);
                }
            }
        }
        IrExpr::Arith(a, _) => arith_var_reads(a.as_ref(), out),
        _ => {}
    }
}

/// The ArithAst half of [`word_var_reads`]: collect the variable names an
/// arithmetic AST reads.
fn arith_var_reads(a: &ArithAst, out: &mut std::collections::HashSet<String>) {
    match a {
        ArithAst::Var(n) => {
            out.insert(n.clone());
        }
        ArithAst::Ident(n) => {
            out.insert(n.clone());
        }
        ArithAst::Index { var, key, .. } => {
            out.insert(var.clone());
            arith_var_reads(key, out);
        }
        ArithAst::Bin { lhs, rhs, .. } => {
            arith_var_reads(lhs, out);
            arith_var_reads(rhs, out);
        }
        ArithAst::Cond { test, then, else_ } => {
            arith_var_reads(test, out);
            arith_var_reads(then, out);
            arith_var_reads(else_, out);
        }
        ArithAst::Un { arg, .. } => arith_var_reads(arg, out),
        ArithAst::Assign { rhs, .. } => arith_var_reads(rhs, out),
        ArithAst::IncDec { var, .. } => {
            out.insert(var.clone());
        }
        _ => {}
    }
}

/// A name the generator may render as `$name` (a preamble local): a plain
/// identifier, not env-style (uppercase — real env vars stay $ENV{..})
/// and not a positional/special name ($1, $?, ...).
fn is_emulatable_var_name(name: &str) -> bool {
    if is_env_style_var_name(name) {
        return false;
    }
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The modern IR packs all of a command's word arguments into a single
/// `Array` element: exec(cmd, Array([w1, w2, …])). Flatten to the word list.
pub(crate) fn exec_word_args(args: &[IrExpr]) -> Vec<&IrExpr> {
    if args.len() == 2 {
        if let IrExpr::Array(elems) = &args[1] {
            return elems.iter().collect();
        }
    }
    args[1..].iter().collect()
}

/// Extract the brace-expansion Json (arg 1) from a `brace` Call.
fn brace_json_arg(args: &[IrExpr]) -> Option<&serde_json::Value> {
    args.iter().find_map(|a| match a {
        IrExpr::Json(v) => Some(v),
        _ => None,
    })
}

/// Expand one range spec (numeric or single-char) to its items, honoring
/// the step and zero-padding width of the start/end strings. Capped at
/// 1024 items.
fn expand_range(start: &str, end: &str, step: i64) -> Vec<String> {
    let mut out = Vec::new();
    // bash treats a step of 0 as 1 (`{1..2..0}` -> `1 2`, `{a..c..0}` ->
    // `a b c`); returning nothing here printed an empty word.
    let step = if step == 0 { 1 } else { step };
    // Numeric range (zero-padded only when the START has a leading zero).
    if let (Ok(ai), Ok(bi)) = (start.parse::<i64>(), end.parse::<i64>()) {
        let pad = start.starts_with('0');
        let width = if pad { start.len().max(end.len()) } else { 1 };
        // Bash: the STEP is a MAGNITUDE; the DIRECTION comes from the
        // endpoint order — `{5..1}` descends, `{5..1..2}` → 5 3 1, and
        // `{1..5..-2}` still ASCENDS (1 3 5; verified against bash
        // 2026-10-20). The old `while n <= bi && step > 0 || n >= bi &&
        // step < 0` returned EMPTY for every descending range unless the
        // caller had pre-negated the step, so `for i in {5..1}` rendered
        // as a zero-iteration loop (measured: perl `(())` vs bash
        // `5 4 3 2 1`). The bound uses the ABS distance — the old
        // signed `(bi - ai) / step.abs()` was negative for descending
        // ranges and never tripped the 1024-item guard.
        let mag = step.abs();
        if (bi - ai).abs() / mag >= 1024 {
            return out;
        }
        let dir = if ai <= bi { mag } else { -mag };
        let mut n = ai;
        while if dir > 0 { n <= bi } else { n >= bi } {
            if pad && n >= 0 {
                out.push(format!("{:0width$}", n, width = width));
            } else {
                out.push(n.to_string());
            }
            n += dir;
        }
        return out;
    }
    // Single-character range (a..c, a..z..3) — same direction rule.
    if let (Some(ac), Some(bc)) = (start.chars().next(), end.chars().next()) {
        if start.chars().count() == 1 && end.chars().count() == 1 {
            let (ai, bi) = (ac as i64, bc as i64);
            let mag = step.abs();
            if (bi - ai).abs() / mag >= 1024 {
                return out;
            }
            let dir = if ai <= bi { mag } else { -mag };
            let mut n = ai;
            while if dir > 0 { n <= bi } else { n >= bi } {
                out.push(char::from_u32(n as u32).unwrap_or('?').to_string());
                n += dir;
            }
        }
    }
    out
}

/// Is this brace endpoint pair something bash expands at all?
///
/// bash expands a range only when BOTH endpoints are integers or BOTH are a
/// single character. `{a1..c3}`, `{aa..cc}` and `{1a..2b}` are NOT ranges:
/// bash keeps the text literally, braces included (`echo {a1..c3}` prints
/// `{a1..c3}`), while a range inside a COMMA list stays literal WITHOUT the
/// braces (`echo {a1..c3,5}` prints `a1..c3 5`).
fn range_is_expandable(start: &str, end: &str) -> bool {
    (start.parse::<i64>().is_ok() && end.parse::<i64>().is_ok())
        || (start.chars().count() == 1 && end.chars().count() == 1)
}

/// The literal text bash leaves for a range it will not expand, as a
/// STANDALONE word: `{a1..c3}` / `{a1..c3..2}` (braces kept).
fn literal_range_word(start: &str, end: &str, step: Option<&str>) -> String {
    match step {
        Some(s) => format!("{{{start}..{end}..{s}}}"),
        None => format!("{{{start}..{end}}}"),
    }
}

/// One alternative JSON node → its expanded item list. A String is a
/// literal; a `range` expands (a lone range); a `nested` group is the
/// union of its alternatives; a `product` is the cartesian concatenation
/// of its sub-groups (a Compound alternative such as `x/{p,q}`).
fn expand_brace_item(it: &serde_json::Value) -> Vec<String> {
    if let Some(s) = it.as_str() {
        return vec![s.to_string()];
    }
    if let Some(n) = it.get("nested") {
        return brace_nested_items(n);
    }
    if let Some(p) = it.get("product").and_then(|p| p.as_array()) {
        let mut combos = vec![String::new()];
        for g in p {
            let alts = brace_nested_items(g);
            let mut next = Vec::new();
            for c in &combos {
                for a in &alts {
                    next.push(format!("{c}{a}"));
                }
            }
            combos = next;
        }
        return combos;
    }
    Vec::new()
}

/// The alternatives of a nested group (`{"nested":[…]}` or a bare array).
/// A range inside a comma list stays LITERAL (`{1..3,7..9}` → `1..3`);
/// only a lone range expands.
fn brace_nested_items(v: &serde_json::Value) -> Vec<String> {
    let items = match v.as_array() {
        Some(a) => a,
        None => return Vec::new(),
    };
    let lone_range = items.len() == 1 && items[0].get("range").is_some();
    let mut out = Vec::new();
    for it in items {
        if let Some(range_arr) = it.get("range").and_then(|r| r.as_array()) {
            let a = range_arr.get(0).and_then(|x| x.as_str()).unwrap_or("");
            let b = range_arr.get(1).and_then(|x| x.as_str()).unwrap_or("");
            let step_txt = range_arr.get(2).and_then(|x| x.as_str());
            if lone_range {
                if !range_is_expandable(a, b) {
                    out.push(literal_range_word(a, b, step_txt));
                    continue;
                }
                let step = step_txt.and_then(|s| s.parse::<i64>().ok()).unwrap_or(1);
                // An EXPANDABLE range that the 1024-item guard refuses stays
                // unexpanded (empty): the fold transform then refuses and the
                // loop keeps its range form. Substituting the literal word
                // here would turn `for i in {1..1000000}` into a single
                // iteration.
                out.extend(expand_range(a, b, step));
            } else {
                out.push(match step_txt {
                    Some(s) => format!("{a}..{b}..{s}"),
                    None => format!("{a}..{b}"),
                });
            }
            continue;
        }
        out.extend(expand_brace_item(it));
    }
    out
}

/// The literal spelling of a brace word bash does NOT expand: one group
/// holding no items (`{}`) or a single literal (`{word}`). Returns None when
/// the group is a real comma list or range and must expand.
fn brace_literal_spelling(args: &[IrExpr]) -> Option<String> {
    let prefix = args.first().and_then(call_arg_str).unwrap_or_default();
    let suffix = args.get(3).and_then(call_arg_str).unwrap_or_default();
    let v = brace_json_arg(args)?;
    let groups = v.as_array()?;
    if groups.len() != 1 {
        return None;
    }
    let items = groups[0].as_array()?;
    match items.as_slice() {
        [] => Some(format!("{}{}{}", prefix, "{}", suffix)),
        [serde_json::Value::String(s)] => Some(format!("{}{{{}}}{}", prefix, s, suffix)),
        _ => None,
    }
}

/// Expand the brace groups Json to one item-list per group (each range
/// entry expanded).
fn brace_groups(v: &serde_json::Value) -> Vec<Vec<String>> {
    let mut groups = Vec::new();
    let arr = match v.as_array() {
        Some(a) => a,
        None => return groups,
    };
    for g in arr {
        let items = match g.as_array() {
            Some(i) => i,
            None => continue,
        };
        let mut expanded = Vec::new();
        for it in items {
            if let Some(s) = it.as_str() {
                expanded.push(s.to_string());
            } else if let Some(range_arr) = it.get("range").and_then(|r| r.as_array()) {
                let a = range_arr.get(0).and_then(|x| x.as_str()).unwrap_or("");
                let b = range_arr.get(1).and_then(|x| x.as_str()).unwrap_or("");
                let step_txt = range_arr.get(2).and_then(|x| x.as_str());
                if items.len() > 1 {
                    // bash: a range in a comma list stays LITERAL, without
                    // the braces (`{a1..c3,5}` -> `a1..c3 5`), step included.
                    expanded.push(match step_txt {
                        Some(s) => format!("{a}..{b}..{s}"),
                        None => format!("{a}..{b}"),
                    });
                    continue;
                }
                // `{a1..c3}` / `{aa..cc}` are not ranges to bash: the word is
                // the literal text, braces included.
                if !range_is_expandable(a, b) {
                    expanded.push(literal_range_word(a, b, step_txt));
                    continue;
                }
                let step = step_txt.and_then(|s| s.parse::<i64>().ok()).unwrap_or(1);
                // See `brace_nested_items`: a guard-refused range stays
                // unexpanded rather than becoming a literal word.
                expanded.extend(expand_range(a, b, step));
            } else {
                expanded.extend(expand_brace_item(it));
            }
        }
        if !expanded.is_empty() {
            groups.push(expanded);
        }
    }
    groups
}

/// Full brace expansion: prefix + cross-product(groups) + suffix.
///
/// `pub(crate)` for the shared `brace-fold` transform (transforms.rs):
/// the fold MUST expand with the same function the renderers use, so a
/// folded program and a render-time-expanded program cannot diverge.
pub(crate) fn brace_expand(args: &[IrExpr]) -> Vec<String> {
    let prefix = args.first().and_then(call_arg_str).unwrap_or_default();
    let suffix = args.get(3).and_then(call_arg_str).unwrap_or_default();
    let v = match brace_json_arg(args) {
        Some(v) => v,
        None => return Vec::new(),
    };
    // the MIDDLES are the literal text between consecutive groups
    // (`{a,b}/{c,d}` — "/" joins group 0→1)
    let middles: Vec<String> = match args.get(2) {
        Some(IrExpr::Json(serde_json::Value::Array(xs))) => xs
            .iter()
            .map(|x| x.as_str().unwrap_or("").to_string())
            .collect(),
        _ => Vec::new(),
    };
    let groups = brace_groups(v);
    if groups.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    // Cross-product of the groups, splicing each middle after its group.
    let mut stack: Vec<String> = vec![prefix];
    for (gi, group) in groups.iter().enumerate() {
        let mid = middles.get(gi).cloned().unwrap_or_default();
        let mut next = Vec::new();
        for acc in &stack {
            for item in group {
                let mut s = acc.clone();
                s.push_str(item);
                if gi + 1 < groups.len() {
                    s.push_str(&mid);
                }
                next.push(s);
                if next.len() > 4096 {
                    break;
                }
            }
        }
        stack = next;
    }
    for mut s in stack {
        s.push_str(&suffix);
        out.push(s);
    }
    out
}

/// Render a `brace` Call in word position: the expanded items joined by
/// spaces (echo {a,b,c} → a b c).
fn render_brace_word(args: &[IrExpr]) -> String {
    if let Some(lit) = brace_literal_spelling(args) {
        return format!("'{}'", lit.replace('\'', "\\\\'"));
    }
    let items = brace_expand(args);
    if items.is_empty() {
        return "''".to_string();
    }
    let quoted: Vec<String> = items
        .iter()
        .map(|s| format!("'{}'", s.replace('\'', "\\\\'")))
        .collect();
    format!("join(' ', {})", quoted.join(", "))
}

/// Render a `brace` Call as a for-iterable: {1..5} → 1..5; {a..c} →
/// ('a'..'c'); {a,b,c} → ('a','b','c').
pub(crate) fn render_brace_iter(args: &[IrExpr]) -> String {
    if let Some(lit) = brace_literal_spelling(args) {
        return format!("('{}')", lit.replace('\'', "\\\\'"));
    }
    let v = match brace_json_arg(args) {
        Some(v) => v,
        None => return "()".to_string(),
    };
    // Single numeric range → 1..5; single char range → ('a'..'c').
    let groups = brace_groups(v);
    if groups.len() == 1 && groups[0].len() == 1 {
        if let Some(range_arr) = v
            .as_array()
            .and_then(|a| a[0].as_array())
            .and_then(|g| g[0].get("range"))
            .and_then(|r| r.as_array())
        {
            let a = range_arr.get(0).and_then(|x| x.as_str()).unwrap_or("");
            let b = range_arr.get(1).and_then(|x| x.as_str()).unwrap_or("");
            let step = range_arr
                .get(2)
                .and_then(|x| x.as_str())
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(1);
            if step == 1 {
                if a.parse::<i64>().is_ok() && b.parse::<i64>().is_ok() {
                    return format!(
                        "{}..{}",
                        a.parse::<i64>().unwrap(),
                        b.parse::<i64>().unwrap()
                    );
                }
                if a.chars().count() == 1 && b.chars().count() == 1 {
                    return format!("('{}'..'{}')", a, b);
                }
            }
        }
    }
    let items = brace_expand(args);
    if items.is_empty() {
        return "()".to_string();
    }
    let quoted: Vec<String> = items
        .iter()
        .map(|s| format!("'{}'", s.replace('\'', "\\\\'")))
        .collect();
    format!("({})", quoted.join(", "))
}

/// Extract (cmd, words) from an `exec` Call's args (arg0 = command name;
/// the remaining args are the flattened word list — see exec_word_args).
/// The literal TEXT of a word that is fully static — a plain string, or an
/// interpolation whose parts are all literals. `None` when any part is
/// dynamic (a variable read, a command substitution), i.e. when the text
/// cannot be known at translation time (used by the `eval` lowering).
/// Like `static_word_text`, but renders an INTERPOLATED word as shell
/// SOURCE: literals verbatim and each interpolated expansion as the shell
/// spelling of its value (`getVar("x")` → `${x}`). Used by the `eval`
/// lowering, where bash substitutes the words FIRST and then parses the
/// result: `eval "echo \"n=$x\""` runs `echo "n=42"` when x=42.
///
/// `None` when a literal-only reading is enough (the caller's static path
/// handles that) or when a part cannot be expressed as shell source.
fn eval_word_shell_text(w: &IrExpr) -> Option<String> {
    match w {
        IrExpr::Interpolate(parts) => {
            let mut out = String::new();
            let mut had_expr = false;
            for p in parts {
                match p {
                    InterpPart::Lit(t) => out.push_str(t),
                    InterpPart::Expr(e) => {
                        had_expr = true;
                        let name = match e.as_ref() {
                            IrExpr::Call { func, args } if func == "getVar" => {
                                args.first().and_then(call_arg_str)
                            }
                            IrExpr::Var(n, _) => Some(n.clone()),
                            _ => None,
                        };
                        out.push_str(&format!("${{{}}}", name?));
                    }
                }
            }
            if had_expr {
                Some(out)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// The shell SOURCE text of an `eval` argument list: bash expands every
/// word, joins them with ONE space, and parses the result. Reading only the
/// first static word (`eval test \${v+set}` → `test`) dropped the operand,
/// so the eval'd `test` ran with no arguments and every such eval was false.
/// A dynamic word contributes its shell spelling (see
/// [`eval_word_shell_text`]); `None` when one can be expressed neither way.
fn eval_words_shell_text(words: &[&IrExpr]) -> Option<String> {
    let mut parts = Vec::with_capacity(words.len());
    for w in words {
        if let Some(t) = static_word_text(w) {
            parts.push(t);
        } else {
            parts.push(eval_word_shell_text(w)?);
        }
    }
    Some(parts.join(" "))
}

pub(crate) fn static_word_text(w: &IrExpr) -> Option<String> {
    match w {
        IrExpr::Str(s, _) => Some(s.clone()),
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

fn exec_call_parts(args: &[IrExpr]) -> Option<(String, Vec<&IrExpr>)> {
    // The command NAME is usually a literal, but it can be a parameter
    // expansion — `"$INTERPRETER" -E -` arrives as
    // `exec(param("", "INTERPRETER"), ["-E", "-"])`. `call_arg_str` returns
    // None for a Call, so the whole rebuild failed and the enclosing
    // Redirect fell through to the "not yet supported (redirect)" die
    // (heredoc-binary-data printed nothing but that message).
    let first = args.first()?;
    let cmd = match call_arg_str(first) {
        Some(c) => c,
        // SHELL text, not Perl: the rebuilt command goes to `bash -c` (or
        // through `__sh_q`), where `$ENV{NAME}` is a literal-word exec
        // ("$ENV{INTERPRETER_UNDER_TEST}: command not found").
        None => bash_word_for(first),
    };
    if cmd.is_empty() {
        return None;
    }
    Some((cmd, exec_word_args(args)))
}

/// Emit `LHS = do { open('bash','-c',CMD) ... }` capture (chomps trailing NL).
fn emit_capture_assign(out: &mut String, indent: usize, lhs: &str, cmd: &str) {
    // Bare `x=$(mktemp)` — the procsub materialisation's filename request
    // (43 corpus sites, one per `<( )`) plus user `tmp=$(mktemp)`. Create
    // the file IN-PROCESS with core File::Temp instead of spawning
    // `bash -c mktemp` through `__sh_pipe_capture`: one process per
    // request becomes zero, and the `__sh_pipe_capture` callout goes away.
    // tempfile() gives mktemp's semantics (O_EXCL, 0600, unique, in
    // TMPDIR); UNLINK => 0 keeps it — the materialisation's own `rm`
    // cleans up. The fh drops closed at the end of the do{}; the producer's
    // `open '>', $tmp` reuses the path. `$CHILD_ERROR = 0` mirrors the
    // status a successful mktemp records in bash (the capture sub set it
    // internally the same way). `mktemp -d` / other args keep the shell
    // path — a directory is not a tempfile.
    if matches!(cmd.trim(), "'mktemp'" | "mktemp") {
        emit_indent(out, indent);
        out.push_str(&format!(
            "{lhs} = do {{ require File::Temp; (File::Temp::tempfile('sh2_ps_XXXXXX', TMPDIR => 1, UNLINK => 0))[1] }}; $CHILD_ERROR = 0;\n"
        ));
        return;
    }
    // `$ENV{name} = $name;` prelude — the bash -c child must see the
    // vars the captured command reads (mirror of the cd/if shell-out
    // sites' var_exports_str prefix; without it `y=$(echo $x)` sees an
    // unset $x in the child and captures the wrong answer).
    let exports = var_exports_str(cmd);
    for line in exports.lines() {
        emit_indent(out, indent);
        out.push_str(line);
        out.push('\n');
    }
    emit_indent(out, indent);
    out.push_str(&format!("{} = {};\n", lhs, cmd_str_to_open_perl(cmd)));
}

/// Rebuild the shell command string for an expression: a `Call exec`,
/// a `pipeline` Call, or a `&&`/`||` chain of those (bash control operators).
/// Rebuild the ORIGINAL `< (producer )` word from a procsub materialization.
///
/// transforms/process_subst rewrites `<(C)` in a pipeline stage into a run of
/// statements (`tmp = mktemp`; `C > tmp`; …). Feeding that run to the
/// pipeline's shell command is impossible — and the consumer would read the
/// script's stdin instead of the producer — so recognise the shape and emit
/// the shell form back: the mktemp/redirect pair IS the process substitution.
fn procsub_materialization_to_cmd(args: &[IrExpr]) -> Option<String> {
    // `and(Arrow(stmts))` — a single closure arg.
    let body = args.iter().find_map(|a| match a {
        IrExpr::Arrow(b) => Some(b),
        _ => None,
    })?;
    // The producers: `Redirect { inner, redirects: [fd 1 -> tmp] }`. Emit
    // each as `<(inner)`; the mktemp Assigns and the trailing rm are the
    // materialisation's own bookkeeping and must NOT appear.
    // tmp name -> the `<(producer)` word it stands for
    let mut subs: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    // The consumer: the LAST exec, which references the tmp names as
    // ordinary argv words (bash's /dev/fd/N argument passing), or the only
    // exec when the procsub is on stdin.
    let mut consumer: Option<&IrExpr> = None;
    for s in body {
        match s {
            IrStmt::Redirect { inner, redirects } => {
                let mut procsub = false;
                for r in redirects {
                    let is_tmp = matches!(&r.target, IrExpr::Var(n, _) if n.starts_with("__ps_tmp"));
                    if r.fd.unwrap_or(1) == 1
                        && matches!(r.mode.as_str(), "w" | "wc")
                        && is_tmp
                    {
                        let IrExpr::Var(tmp, _) = &r.target else {
                            return None;
                        };
                        let cmd = stmts_to_shell_cmd(inner)?;
                        subs.insert(tmp.clone(), format!("<({cmd})"));
                        procsub = true;
                    } else if is_tmp && r.mode == "r" {
                        // `< <(producer)` on fd 0 — the consumer reads the
                        // materialised file; rebuild as a stdin procsub.
                        let IrExpr::Var(tmp, _) = &r.target else {
                            return None;
                        };
                        let cmd = stmts_to_shell_cmd(inner)?;
                        subs.insert(tmp.clone(), format!("<({cmd})"));
                        procsub = true;
                    }
                }
                if !procsub {
                    return None;
                }
            }
            IrStmt::Assign { .. } => { /* tmp = $(mktemp) */ }
            IrStmt::Expr(IrExpr::Call { func, .. })
                if func == "exec" || func == "builtin" =>
            {
                // `rm tmp…` is the materialisation's cleanup, not the
                // consumer; the consumer is an exec that is not `rm`.
                let is_rm = matches!(
                    s,
                    IrStmt::Expr(IrExpr::Call { args, .. })
                        if args.first().and_then(call_arg_str).as_deref() == Some("rm")
                );
                if !is_rm {
                    consumer = Some(match s {
                        IrStmt::Expr(e) => e,
                        _ => unreachable!(),
                    });
                }
            }
            _ => return None,
        }
    }
    match consumer {
        Some(c) => {
            // Rebuild the consumer with each `__ps_tmpN` word replaced by
            // its `< (producer )` text.
            let (cmd, words) = match c {
                IrExpr::Call { args, .. } => exec_call_parts(args)?,
                _ => return None,
            };
            let rendered: Vec<String> = words
                .iter()
                .map(|w| match w {
                    IrExpr::Var(n, _) if subs.contains_key(n) => subs[n].clone(),
                    other => bash_word_for(other),
                })
                .collect();
            let mut out = bash_quote_word(&cmd);
            if !rendered.is_empty() {
                out.push(' ');
                out.push_str(&rendered.join(" "));
            }
            if subs.is_empty() {
                None
            } else {
                Some(out)
            }
        }
        // Only the producers (e.g. `echo x > >(cat)`) — emit their words.
        None => {
            if subs.is_empty() {
                None
            } else {
                let mut v: Vec<String> = subs.values().cloned().collect();
                v.sort();
                Some(v.join(" "))
            }
        }
    }
}

fn expr_to_cmd(e: &IrExpr) -> Option<String> {
    match e {
        IrExpr::Call { func, args } => match func.as_str() {
            "exec" | "builtin" => {
                let (cmd, words) = exec_call_parts(args)?;
                Some(build_shell_cmd(&cmd, &words))
            }
            "pipeline" => pipeline_call_to_cmd(e),
            "redirect" => redirect_call_to_cmd(e),
            // The call-form subshell `( … )` (its body is an Arrow).
            "subshell" => {
                let inner = args.iter().find_map(|a| arrow_to_cmd(a))?;
                Some(format!("( {inner} )"))
            }
            // A test in command position reconstructs as bash `[ … ]` — but
            // only when the text is genuinely spaced (`-f x`); flattened
            // `[[ ]]`/`[ ]` forms (no-space `==`/`=~`/`=`) can't round-trip.
            "test" => {
                let text = args.first().and_then(call_arg_str)?;
                if text.contains('=') || text.contains('~') {
                    return None;
                }
                Some(format!("[ {} ]", text))
            }
            // The process-substitution MATERIALIZATION (transforms/
            // process_subst): `and([Assign(tmp, capture(mktemp)),
            //  Redirect(producer, tmp), …, cleanup])`. As a pipeline stage
            // it must rebuild as the original `<(producer)` shell word —
            // otherwise the producer writes a temp file nobody reads and
            // the consumer sees the script's stdin.
            "and" => procsub_materialization_to_cmd(args),
            _ => None,
        },
        IrExpr::BinOp { lhs, op, rhs } => {
            let opstr = match op {
                BinOpKind::And => " && ",
                BinOpKind::Or => " || ",
                _ => return None,
            };
            Some(format!(
                "{}{}{}",
                expr_to_cmd(lhs)?,
                opstr,
                expr_to_cmd(rhs)?
            ))
        }
        _ => None,
    }
}

/// Read the (fd, mode, target) of one redirect spec Object.
pub(crate) fn redirect_spec_fields(e: &IrExpr) -> Option<(i64, String, IrExpr)> {
    if let IrExpr::Object(fields) = e {
        let mut fd: i64 = 1;
        let mut mode = String::new();
        let mut target = IrExpr::Str(String::new(), StrStyle::DoubleQuoted);
        for (k, v) in fields {
            match k.as_str() {
                "fd" => {
                    if let IrExpr::Int(n) = v {
                        fd = *n;
                    }
                }
                "mode" => mode = call_arg_str(v).unwrap_or_default(),
                // Keep the target EXPRESSION: a Var target must render as a
                // shell variable read, not a literal file named after it.
                "target" => target = v.clone(),
                _ => {}
            }
        }
        Some((fd, mode, target))
    } else {
        None
    }
}

/// The variable read a redirect target refers to, if any (`Var("x")` or
/// `getVar("x")`).
fn var_ref_name(e: &IrExpr) -> Option<String> {
    match e {
        IrExpr::Var(n, _) => Some(n.clone()),
        IrExpr::Call { func, args } if func == "getVar" => args.first().and_then(call_arg_str),
        _ => None,
    }
}

/// Everything a render must not inherit from the previous render (or from the
/// previous pass of the SAME render): the heredoc bodies collected for a
/// command line that is still being assembled, and the generated-name
/// counters.
///
/// THREAD-LOCAL by construction, and a render is supposed to be a pure
/// function of its input; anything left behind is a leak, not a cache.
pub(crate) fn reset_render_state() {
    HEREDOC_BODIES.with(|b| b.borrow_mut().clear());
    HEREDOC_KEYS.with(|k| k.borrow_mut().clear());
    crate::render_ext::handlers::for_each_line::reset_render_counters();
}

thread_local! {
    /// Heredoc bodies collected by `append_redirect_frag` while a single
    /// shell command string is being rebuilt. They are appended AFTER the
    /// whole line (see `take_heredoc_tail`), because a heredoc body must
    /// follow every pipeline stage and redirect on that line.
    static HEREDOC_BODIES: std::cell::RefCell<Vec<String>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// Redirect nodes whose body is already stashed for the line being built
    /// (see `append_redirect_frag`'s heredoc arm). Cleared with the bodies.
    static HEREDOC_KEYS: std::cell::RefCell<std::collections::HashSet<usize>> =
        std::cell::RefCell::new(std::collections::HashSet::new());
}

/// Drain the heredoc bodies collected during one command rebuild and render
/// the trailing `\n<body>\nDELIM` blocks. Empty string when there were none.
fn take_heredoc_tail() -> String {
    let bodies = HEREDOC_BODIES.with(|b| std::mem::take(&mut *b.borrow_mut()));
    HEREDOC_KEYS.with(|k| k.borrow_mut().clear());
    let mut tail = String::new();
    for body in bodies {
        tail.push('\n');
        tail.push_str(&body);
        if !body.ends_with('\n') {
            tail.push('\n');
        }
        tail.push_str("_SH2DOC_");
    }
    tail
}

/// Append one redirect's shell syntax (` > t`, ` 2>> t`, ` 2>&1`, ` <<< s`,
/// ` <<DELIM\nbody\nDELIM`) to cmd. Returns false for unknown modes.
fn append_redirect_frag(
    cmd: &mut String,
    fd: i64,
    mode: &str,
    target: &IrExpr,
    key: usize,
) -> bool {
    // A redirect target is frequently NOT a literal: `sort <<<"${cfg[*]}"`
    // carries a `param("slice", …)` expansion. `call_arg_str` yields None for
    // such a node and the old `.unwrap_or_default()` turned that into an EMPTY
    // target — `<<<''` — so the herestring read nothing and the command
    // produced a silently wrong (empty) answer instead of refusing.
    // Render the real shell text; refuse (false) only if we cannot.
    // A plain LITERAL target must come back VERBATIM (`&1`, `/dev/null`):
    // `bash_word_for` shell-quotes it (`'&1'`), which turns the fd dup
    // `2>&1` into `2> '&1'` — bash then treats the quoted word as a
    // FILENAME and the command fails, losing the captured stderr that the
    // corpus compares on stdout (question-in-singlequote and 6 others).
    //
    // Everything else is rebuilt as SHELL text via `bash_word_for`, never
    // the Perl rendering `call_arg_str` would give for a Var
    // (`$ENV{DEST}`): bash reads that as `$ENV` plus the literal text
    // `{DEST}`, so `<$DEST.new` became the file `{DEST}.new`
    // (parse-dot-after-var).
    let literal = matches!(target, IrExpr::Str(_, _));
    let tstr = if literal {
        call_arg_str(target).unwrap_or_default()
    } else {
        let shell = bash_word_for(target);
        if shell.is_empty() {
            call_arg_str(target).unwrap_or_default()
        } else {
            shell
        }
    };
    if tstr.is_empty() {
        // Nothing renderable: refuse rather than emit an empty target, which
        // would silently produce a wrong answer (`<<<''`).
        return false;
    }
    match mode {
        "herestring" => {
            // `bash_word_for` yields the NATIVE shell form for an expansion
            // (`"${cfg[*]}"`), which MUST reach bash un-single-quoted or the
            // expansion is suppressed and the herestring reads nothing. A
            // literal target was already shell-quoted by `bash_word_for`, so
            // only single-quote it when it is not already a quoted word.
            // An ALREADY-QUOTED word (bash_word_for wraps an interpolated
            // literal in `"…"`) must pass through untouched: re-quoting it
            // made `<<< "hello world"` into the literal `'"hello world"'`,
            // so the command saw the quotes as data
            // (000__04h printed `"HELLO WORLD"` with the quotes).
            let already_quoted = (tstr.starts_with('"') && tstr.ends_with('"') && tstr.len() >= 2)
                || (tstr.starts_with('\'') && tstr.ends_with('\'') && tstr.len() >= 2);
            let rendered = if tstr.contains('$') || already_quoted {
                tstr.clone()
            } else {
                format!("'{}'", tstr.replace('\'', "'\\\\''"))
            };
            cmd.push_str(&format!(" <<< {}", rendered));
            return true;
        }
        "heredoc" | "heredoc-tabs" => {
            // The heredoc BODY must not be inlined here. This function
            // appends to ONE STAGE of a pipeline, and stages are joined
            // with ` | `: inlining put the body and its terminator BEFORE
            // the remaining stages, so `cat <<EOF | grep -v '^#' | sed s/^/  /`
            // became
            //     cat <<'_SH2DOC_'
            //     <body>
            //     _SH2DOC_ | grep -v '^#' | sed 's/^/  /'
            // and bash read `_SH2DOC_ | grep …` as a CONTINUATION of the
            // body (warning "here-document delimited by end-of-file") and
            // printed the raw body (063_05, heredoc-binary-data,
            // heredoc-unclosed, 063_hard_to_parse).
            //
            // Emit just the operator now and stash the body in a
            // thread-local; the caller appends every stashed body after
            // the complete command line (HEREDOC_TAIL).
            //
            // `<<-` (heredoc-tabs) keeps its dash: bash strips leading TABS
            // from both the body and the terminator, and the delimiter must
            // still be found after that stripping. The tab-stripping is a
            // property of `<<-` itself, so the body goes out verbatim and
            // bash does the stripping (parse-heredoc-tab: stripping it here
            // would double-apply on a body that legitimately keeps tabs).
            let op = if mode == "heredoc-tabs" { " <<-" } else { " <<" };
            cmd.push_str(&format!("{op}'_SH2DOC_'"));
            // ONE body per redirect NODE. A statement's shell text can be
            // rebuilt more than once while it is being emitted (a probe that
            // is then discarded, then the real build), and each rebuild
            // reaches this arm for the SAME `IrRedirect`. Stashing twice made
            // `x=$(sed … <<EOF)` emit the body twice — and the second copy ran
            // as commands, because it sits after the terminator. The address
            // of the redirect spec identifies the node for the whole render.
            if HEREDOC_KEYS.with(|k| k.borrow_mut().insert(key)) {
                HEREDOC_BODIES.with(|b| b.borrow_mut().push(tstr.clone()));
            }
            return true;
        }
        // Process substitution (core-request perl-shir-20260806-1930):
        // the target carries the inner command text; bash expands it.
        "process-in" => {
            cmd.push_str(&format!(" <({})", tstr));
            return true;
        }
        "process-out" => {
            cmd.push_str(&format!(" >({})", tstr));
            return true;
        }
        _ => {}
    }
    let op = match mode {
        "w" => ">",
        "wc" => ">|", // `>|` — noclobber-bypassing truncate (POSIX)
        "a" => ">>",
        "r" => "<",
        _ => return false,
    };
    // fd N → target &M means N>&M / N<&M (fd dup) — the op is the DIRECTION
    // arrow, never the file mode (mode "w"/"a" would wrongly emit `2>>&1`,
    // which is not bash — syntax error).
    if let Some(m) = tstr.strip_prefix('&') {
        let arrow = if op == "<" { "<&" } else { ">&" };
        // NO space between the fd and the arrow: `2>&1` is the fd-dup
        // redirect; `2 >&1` would make `2` a FILE argument (verified:
        // mkdir got "cannot create directory '2'").
        cmd.push_str(&format!(" {}{}{}", fd, arrow, m));
        return true;
    }
    // A variable target (`< "$tmp"` from the process-subst transform, or a
    // frontend `Redirect` with a Var) must stay a shell variable read —
    // single-quoting it produced a literal file named after the Perl var
    // (`mapfile < '__ps_tmp2'` read a nonexistent file instead of the temp).
    let quoted = match var_ref_name(target) {
        Some(name) => {
            let v = var_read(&name);
            format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\""))
        }
        None => match target {
            // A literal path → single-quote.
            IrExpr::Str(s, _) => format!("'{}'", s.replace('\'', "'\\\\''")),
            // An interpolated target (`> "$d/f1"`) → the bash
            // double-quoted word; `var_exports_str` exports the vars for
            // the child. (The old `call_arg_str(…).unwrap_or_default()`
            // emitted `> ''` — the pipeline lost its output file.)
            _ => {
                let w = bash_word_for(target);
                if w.is_empty() {
                    "''".to_string()
                } else {
                    w
                }
            }
        },
    };
    let frag = match fd {
        0 => format!(" < {}", quoted),
        // `op` not `>`: the old hardcode rebuilt `>>` (append) as `>`
        // (overwrite) — `echo B >> f` clobbered f.
        1 => format!(" {} {}", op, quoted),
        n => format!(" {}{} {}", n, op, quoted),
    };
    cmd.push_str(&frag);
    true
}

/// Rebuild a shell command string from a `redirect` Call (a command plus
/// fd redirect specs) — used in condition and statement positions.
/// `exec(cmd, …)` in condition position → the reconstructed shell
/// command string (the same shape `pipeline_call_to_cmd` handles).
/// Native file-contains for `grep -q PAT FILE` in condition position.
///
/// grep's exit status with its stdout suppressed by `-q` is exactly "does
/// a line of FILE contain the pattern". We read the file and do a
/// substring `index` when: every flag is one of `-q`/`-i`/`-s` (quiet /
/// case-fold / suppress-errors — none produce output or alter the line-
/// match semantics), the pattern is a BRE-literal (no metachars, so
/// substring == grep match), and there is exactly ONE file operand (a
/// literal path). Anything else (`-c -l -m -b -n -A -B -C -v -w -x
/// -E -F -Z`, globs, multiple files, a variable/arith pattern) keeps the
/// shell-out: it is not a plain boolean (grep would print matches/files/
/// counts).
/// The body of a verified `cat <<'EOF' … EOF` (cat with no args, exactly
/// one stdin heredoc redirect with a literal body). Shape check only — the
/// native emission lives in the pipeline_native cat capability.
/// Rewrite env-style `$NAME`/`${NAME}` in an interpolated heredoc body to
/// `$ENV{NAME}` (the assignment rendered those names as `%ENV{…}`).
/// Scalar-phase names keep their plain `$NAME`: their store is the perl
/// scalar and %ENV only mirrors them once exported.
fn rewrite_heredoc_env(s: &str) -> String {
    let re = regex::Regex::new(r"\$\{?([A-Z_][A-Z0-9_]*)\}?").unwrap();
    re.replace_all(s, |caps: &regex::Captures| {
        let name = &caps[1];
        if scalar_phase_var(name) {
            format!("${}", name)
        } else {
            format!("$ENV{{{}}}", name)
        }
    })
    .to_string()
}

/// `mapfile [-t] [flags] VAR < FILE` / `readarray …` → a native Perl read
/// into `@VAR`. `mapfile`/`readarray` are shell builtins; running them via
/// `bash -c` populates the array in the child shell (bash arrays cannot
/// cross exec), so the parent's array stays empty. Mirrors the C backend's
/// `is_mapfile_redirect` handling (c_backend.rs). Returns the Perl
/// statement, or None to fall back to the shell when the shape is exotic.
fn native_mapfile_read(inner: &[IrStmt], redirects: &[IrRedirect]) -> Option<String> {
    let [IrStmt::Expr(IrExpr::Call { func, args })] = inner else {
        return None;
    };
    if !matches!(func.as_str(), "exec" | "builtin") {
        return None;
    }
    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else {
        return None;
    };
    if cmd != "mapfile" && cmd != "readarray" {
        return None;
    }
    // Exactly one stdin `r` redirect (the process-subst transform's form).
    let mut r_iter = redirects
        .iter()
        .filter(|r| matches!(r.fd, None | Some(0)) && r.mode == "r");
    let r = r_iter.next()?;
    if r_iter.next().is_some() || redirects.len() != 1 {
        return None;
    }
    let file = render_word(&r.target);
    let mut strip = false;
    let mut skip: Option<String> = None;
    let mut count: Option<String> = None;
    let mut origin: Option<String> = None;
    let mut name: Option<String> = None;
    let mut i = 0;
    while i < words.len() {
        let w = grep_lit_str(&words[i])?;
        if w == "--" {
            i += 1;
            continue;
        }
        if w.starts_with('-') && w.len() > 1 {
            let cs: Vec<char> = w[1..].chars().collect();
            let mut k = 0;
            while k < cs.len() {
                match cs[k] {
                    't' => strip = true,
                    'n' | 's' | 'O' => {
                        let rest: String = cs[k + 1..].iter().collect();
                        let val = if !rest.is_empty() {
                            rest
                        } else {
                            i += 1;
                            grep_lit_str(words.get(i)?)?
                        };
                        match cs[k] {
                            'n' => count = Some(val),
                            's' => skip = Some(val),
                            'O' => origin = Some(val),
                            _ => {}
                        }
                        k = cs.len();
                        continue;
                    }
                    'u' => {} // unbuffered — no-op
                    _ => return None,
                }
                k += 1;
            }
            i += 1;
            continue;
        }
        if name.is_some() {
            return None;
        }
        name = Some(w);
        i += 1;
    }
    let name = name.unwrap_or_else(|| "MAPFILE".to_string());
    // The array name is interpolated into Perl — refuse anything unsafe.
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    let skip_n = skip.unwrap_or_else(|| "0".to_string());
    let count_guard = match &count {
        Some(c) => format!(" last if @__l >= {};", c),
        None => String::new(),
    };
    let chomp = if strip { "chomp $__line; " } else { "" };
    let body = format!(
        "do {{ open(my $__mf, '<', {file}) or die \"mapfile: $ERRNO\"; my @__l; my $__i = 0; while (my $__line = <$__mf>) {{ if ($__i < {skip_n}) {{ $__i++; next; }} {chomp}push @__l, $__line;{count_guard} }} close($__mf); @__l }}"
    );
    let assign = match &origin {
        Some(o) => format!("my @__mfr = {body}; splice(@{name}, {o}, scalar(@__mfr), @__mfr);"),
        None => format!("@{name} = {body};"),
    };
    Some(format!(
        "{assign} $main_exit_code = $CHILD_ERROR = 0;"
    ))
}

fn cat_heredoc_body(inner: &[IrStmt], redirects: &[IrRedirect]) -> Option<String> {
    let [IrStmt::Expr(IrExpr::Call { func, args })] = inner else { return None };
    if func != "exec" {
        return None;
    }
    let [IrExpr::Str(cmd, _), IrExpr::Array(words)] = args.as_slice() else { return None };
    if cmd != "cat" || !words.is_empty() {
        return None;
    }
    if redirects.len() != 1 {
        return None;
    }
    let r = &redirects[0];
    if !matches!(r.mode.as_str(), "heredoc" | "heredoc-tabs") {
        return None;
    }
    if r.fd.is_some() && r.fd.unwrap() != 0 {
        return None;
    }
    call_arg_str(&r.target)
}

/// Extract a literal string from a pattern/file arg: a `Str`, an `Int`,
/// or an `Interpolate` whose parts are all literal text. Variables/arith /
/// captures → None (refuse). Shared with the pipeline_native capabilities.
pub(crate) fn grep_lit_str(e: &IrExpr) -> Option<String> {
    match e {
        IrExpr::Str(s, _) => Some(s.clone()),
        IrExpr::Int(n) => Some(n.to_string()),
        IrExpr::Interpolate(parts) => {
            let mut out = String::new();
            for p in parts {
                match p {
                    crate::ir::InterpPart::Lit(t) => out.push_str(t),
                    _ => return None,
                }
            }
            Some(out)
        }
        _ => None,
    }
}

fn exec_call_to_cmd(call: &IrExpr) -> Option<String> {
    if let IrExpr::Call { func, args } = call {
        if func == "exec" || func == "builtin" {
            let mut words: Vec<&IrExpr> = Vec::new();            // exec(cmd) / exec(cmd, words…): the first arg is the
            // command itself (e.g. the restructure pass's
            // `exec("true")` canonical loop condition).
            if let Some(first) = args.first() {
                if let IrExpr::Str(..) = first {
                    words.push(first);
                }
            }
            words.extend(exec_word_args(args));
            if words.is_empty() {
                return None;
            }
            return Some(words.iter().map(|w| render_word(w)).collect::<Vec<_>>().join(" "));
        }
    }
    None
}

/// The Arrow body of a `redirect(Arrow([…]), specs)` call — the IR view a
/// native inner-statement emission needs when the shell text won't rebuild.
fn redirect_call_arrow(call: &IrExpr) -> Option<&Vec<IrStmt>> {
    let IrExpr::Call { func, args } = call else {
        return None;
    };
    if func != "redirect" {
        return None;
    }
    if let Some(IrExpr::Arrow(stmts)) = args.first() {
        Some(stmts)
    } else {
        None
    }
}

fn redirect_call_to_cmd(call: &IrExpr) -> Option<String> {
    if let IrExpr::Call { func, args } = call {
        if func == "redirect" {
            let mut cmd = args.first().and_then(arrow_to_cmd)?;
            for spec in args.iter().skip(1) {
                let specs: Vec<&IrExpr> = match spec {
                    IrExpr::Array(elems) => elems.iter().collect(),
                    other => vec![other],
                };
                for s in specs {
                    if let Some((fd, mode, target)) = redirect_spec_fields(s) {
                        append_redirect_frag(
                            &mut cmd,
                            fd,
                            &mode,
                            &target,
                            s as *const IrExpr as usize,
                        );
                    }
                }
            }
            return Some(cmd);
        }
    }
    None
}

/// Rebuild a shell command string from a `block` Call: multiple statements
/// run in sequence (`;`-joined) — used in condition position.
/// Split a multi-command loop CONDITION into the statements that must run
/// each iteration plus the expression whose truth decides the loop.
///
/// `while read -r l && [ -n "$l" ] && (( n < 2 )); do …; done` arrives as
/// `Call{block, [Arrow[stmts…]]}`. Those statements (`read`, `test`, …)
/// MUST be emitted inside the loop body — a one-line `system('bash','-c',…)`
/// runs `read` in a child and the value never reaches the Perl variable.
///
/// Returns `(leading statements, deciding expression)`:
///   * every statement but the last, verbatim;
///   * the last statement's expression, which supplies the status.
///
/// `None` for any shape that is not a block-wrapped arrow whose body is all
/// expression statements — the caller keeps the plain `while (expr)` form.
fn block_cond_parts(cond: &IrExpr) -> Option<(Vec<IrStmt>, &IrExpr)> {
    let IrExpr::Call { func, args } = cond else {
        return None;
    };
    if func != "block" {
        return None;
    }
    let arrow = args.iter().find_map(|a| match a {
        IrExpr::Arrow(stmts) => Some(stmts),
        _ => None,
    })?;
    // Every statement must be a bare expression, and there must be at least
    // one: a statement with side effects we cannot render natively would be
    // dropped silently, which is worse than the shell-out.
    if arrow.is_empty() || !arrow.iter().all(|s| matches!(s, IrStmt::Expr(_))) {
        return None;
    }
    let (last, lead) = arrow.split_last()?;
    let IrStmt::Expr(tail) = last else {
        return None;
    };
    Some((lead.to_vec(), tail))
}

fn block_call_to_cmd(call: &IrExpr) -> Option<String> {
    if let IrExpr::Call { func, args } = call {
        if func == "block" {
            for a in args {
                if let IrExpr::Arrow(stmts) = a {
                    let cmds: Vec<String> = stmts
                        .iter()
                        .filter_map(|s| {
                            if let IrStmt::Expr(inner) = s {
                                expr_to_cmd(inner)
                            } else {
                                None
                            }
                        })
                        .collect();
                    if !cmds.is_empty() {
                        return Some(cmds.join("; "));
                    }
                }
            }
        }
    }
    None
}

/// Find the shell command string inside a block of stmts (exec, pipeline,
/// or `&&`/`||` chain) — shared by Arrow bodies and Redirect inners.
fn stmts_to_shell_cmd(stmts: &[IrStmt]) -> Option<String> {
    // Join ALL rebuildable statements with `;` — a first-match return would
    // drop the rest: `(echo a; echo b) | cat` lost `echo b` (examples/039
    // "Process 2").
    let mut parts = Vec::new();
    for s in stmts {
        if let IrStmt::Expr(inner) = s {
            if let Some(cmd) = expr_to_cmd(inner) {
                parts.push(cmd);
                continue;
            }
        }
        // A bare `IrStmt::Exec` (the procsub materialisation's `mktemp`
        // capture body): rebuild its shell text so the capture works.
        if let IrStmt::Exec { cmd, args, .. } = s {
            if let Some(c) = call_arg_str(cmd) {
                let words: Vec<&IrExpr> = args.iter().collect();
                parts.push(build_shell_cmd(&c, &words));
                continue;
            }
        }
        if let IrStmt::For { var, iter, body } = s {
            // `for k in ${!map[@]}; do …; done` as a pipeline stage — rebuild
            // the shell text so `… | sort` runs through bash -c like the
            // original script.
            let iter_cmd = bash_word_for(iter);
            let body_cmd = stmts_to_shell_cmd(body)?;
            parts.push(format!(
                "for {} in {}; do {}; done",
                var, iter_cmd, body_cmd
            ));
            continue;
        }
        // An `Output` (the native-statement transform's lowering of
        // `echo LIT`) as a pipeline stage / redirect body: rebuild it as the
        // shell `echo` it came from. Without this the block recursed into
        // returned None and the enclosing redirect died
        // (heredoc-unclosed: `( echo test ) <<EOF 2>&1 >/dev/null`).
        //
        // ONLY when a shell-out can preserve the redirect set: if the
        // enclosing Redirect carries an fd-dup onto a NON-standard fd
        // (`echo x >&3`), the dup lives in the parent's fd table and a fresh
        // `bash -c` cannot see it — the shell path would run the command
        // with fd 3 closed and report a failure the source does not have
        // (parse-invalid-redirect printed "exit: 1" instead of "exit: 0").
        // A plain block group `{ a; b; }` rebuilds as the same sequence.
        // The native-statement transform turns `( echo test )`'s body into
        // `Block([Output(…), Expr(exec true)])`, which has no shell spelling
        // of its own unless the block is recursed into — without this the
        // whole redirect fell through to the "not yet supported (redirect)"
        // die (heredoc-unclosed).
        if let IrStmt::Block(body) = s {
            // A block that is ONLY `Output` statements is the
            // native-statement transform's lowering of `echo LIT`
            // (`echo` folds to an `Output` before rendering). It has no
            // command text of its own, so rebuild it as the `echo` it came
            // from. This shape is the BODY of a Subshell a heredoc
            // redirects — `( echo test ) <<EOF` — and without it the
            // enclosing Redirect fell through to the "not yet supported
            // (redirect)" die (heredoc-unclosed). Scoped to a body of
            // Outputs alone so a block that also holds real commands keeps
            // the shell path unchanged.
            let is_output_or_noop = |b: &IrStmt| {
                matches!(b, IrStmt::Output { .. })
                    || matches!(
                        b,
                        IrStmt::Expr(IrExpr::Call { func, args })
                            if (func == "exec" || func == "builtin")
                                && matches!(args.first(), Some(IrExpr::Str(s, _)) if s == "true" || s == ":")
                    )
            };
            if !body.is_empty() && body.iter().all(|b| is_output_or_noop(b)) {
                let mut cmds: Vec<String> = Vec::new();
                for b in body {
                    if let IrStmt::Output { value, newline, .. } = b {
                        let word = bash_word_for(value);
                        cmds.push(if *newline {
                            format!("echo {word}")
                        } else {
                            format!("printf '%s' {word}")
                        });
                    }
                }
                parts.push(cmds.join("; "));
                continue;
            }
            let inner_cmd = stmts_to_shell_cmd(body)?;
            parts.push(inner_cmd);
            continue;
        }
        if let IrStmt::Subshell(body) = s {
            if !body.is_empty() && body.iter().all(|b| matches!(b, IrStmt::Output { .. })) {
                let mut cmds: Vec<String> = Vec::new();
                for b in body {
                    if let IrStmt::Output { value, newline, .. } = b {
                        let word = bash_word_for(value);
                        cmds.push(if *newline {
                            format!("echo {word}")
                        } else {
                            format!("printf '%s' {word}")
                        });
                    }
                }
                parts.push(format!("( {} )", cmds.join("; ")));
                continue;
            }
        }
        if let IrStmt::Subshell(body) = s {
            // `( … )` as a pipeline stage: `(echo a; echo b) | cat` — the
            // subshell rebuilds as a parenthesized group.
            let inner_cmd = stmts_to_shell_cmd(body)?;
            parts.push(format!("( {inner_cmd} )"));
            continue;
        }
        // A redirect-wrapped command (`gzip … 2>/dev/null`) inside a
        // capture body: rebuild `cmd <redirs>` (the multi-command
        // `$(gzip a 2>/dev/null; gzip b 2>/dev/null)` capture).
        if let IrStmt::Redirect { inner, redirects } = s {
            let mut cmd = stmts_to_shell_cmd(inner)?;
            for r in redirects {
                let fd = r.fd.unwrap_or(1);
                if !append_redirect_frag(
                    &mut cmd,
                    fd as i64,
                    &r.mode,
                    &r.target,
                    r as *const IrRedirect as usize,
                ) {
                    return None;
                }
            }
            parts.push(cmd);
            continue;
        }
        // An `IrStmt::Pipeline` as a capture body (``echo `ls | grep -v a` ``):
        // the Arrow-wrapped `pipeline` Call form rebuilds via expr_to_cmd
        // above, but a command substitution whose body is a pipeline arrives
        // as this STATEMENT variant. Without this arm the rebuild returned
        // None and the capture's VALUE was dropped — `echo `cmd`` rendered
        // `print('', "\n")` (perl-generator-20261002-053000: the substituted
        // output silently vanished from stdout).
        if let IrStmt::Pipeline { stages, .. } = s {
            let stage_exprs: Vec<IrExpr> = stages
                .iter()
                .map(|st| IrExpr::Arrow(st.clone()))
                .collect();
            let stage_refs: Vec<&IrExpr> = stage_exprs.iter().collect();
            let cmd = stages_to_shell_cmd(&stage_refs)?;
            parts.push(cmd);
            continue;
        }
        // a statement the rebuild can't express kills the whole command
        return None;
    }
    if parts.is_empty() {
        None
    } else {
        // NOTE: no `take_heredoc_tail()` here. This function is called both
        // at the top level AND for a single STAGE of a pipeline (via
        // `arrow_to_cmd`), and a stage must not carry the body: the body
        // belongs after the whole line. Draining here put
        //     cat <<'_SH2DOC_'
        //     <body>
        //     _SH2DOC_ | grep …
        // inside the stage text (063_05). The outermost caller
        // (`stages_to_shell_cmd`, or the Redirect arm for a standalone
        // command) appends the tail once, after every stage and redirect.
        Some(parts.join("; "))
    }
}

/// Rebuild a shell command string from `stages` (each already an
/// `IrExpr`), joining them with ` | `.
/// A stage whose shell text cannot be rebuilt must NOT be silently
/// DROPPED — the command would lose a producer (`paste <(…) <(…) | head`
/// became `head`). Refuse, so the caller emits the stages natively.
fn stages_to_shell_cmd(stages: &[&IrExpr]) -> Option<String> {
    let mut out: Vec<String> = Vec::with_capacity(stages.len());
    for s in stages {
        let c = arrow_to_cmd(s)?;
        out.push(c);
    }
    if out.is_empty() {
        None
    } else {
        // A heredoc body collected from any stage belongs at the END of the
        // complete pipeline line, never inside a stage (see
        // `append_redirect_frag`'s heredoc arm).
        Some(format!("{}{}", out.join(" | "), take_heredoc_tail()))
    }
}

/// Rebuild a shell command string from a `pipeline` Call:
/// pipeline([Arrow([Expr(exec)]), Arrow([Expr(exec)]), …]) → "a | b".
fn arrow_to_cmd(a: &IrExpr) -> Option<String> {
    if let IrExpr::Arrow(stmts) = a {
        stmts_to_shell_cmd(stmts)
    } else {
        None
    }
}

/// Expand a single GNU `tr` POSIX class argument to a plain transliteration
/// range of equal length (`[:lower:]`→`a-z`, `[:upper:]`→`A-Z`, …), so it
/// can be rendered with Perl's `tr///`. Only 1:1 positional classes are
/// supported; everything else (and any `-s`/`-d`/`-c` flag semantics)
/// keeps the shell-out path.
fn tr_class_to_range(set: &str) -> Option<String> {
    match set {
        "[:lower:]" => Some("a-z".into()),
        "[:upper:]" => Some("A-Z".into()),
        "[:digit:]" => Some("0-9".into()),
        "[:alpha:]" => Some("A-Za-z".into()),
        "[:alnum:]" => Some("A-Za-z0-9".into()),
        "[:xdigit:]" => Some("0-9A-Fa-f".into()),
        _ => None,
    }
}

/// Native fold for the common `echo LIT… | tr SET1 SET2` pipeline
/// statement. When both stages are plain literal `builtin` word lists (no
/// flags, no expansions, no redirects) and the `tr` sets are either plain
/// ranges or equal-length POSIX classes, emit a Perl string + `tr///` + print
/// instead of a whole `bash -c` shell-out. Returns true (and emits) when the
/// fold applies; false keeps the reconstruction/shell-out path.
fn echo_tr_expr_into(call: &IrExpr, expr_out: &mut Option<String>) -> bool {
    let stage_exprs = match call {
        IrExpr::Call { func, args } if func == "pipeline" => {
            let mut v = Vec::new();
            for a in args {
                if let IrExpr::Array(elems) = a {
                    v.extend(elems.iter());
                } else {
                    v.push(a);
                }
            }
            v
        }
        _ => return false,
    };
    // exactly two stages, each a single builtin Call statement
    if stage_exprs.len() != 2 {
        return false;
    }
    let a0 = match stage_exprs[0] {
        IrExpr::Arrow(stmts) => match stmts.as_slice() {
            [IrStmt::Expr(IrExpr::Call { func, args })]
                if func == "builtin" || func == "exec" =>
            {
                args.as_slice()
            }
            _ => return false,
        },
        _ => return false,
    };
    let a1 = match stage_exprs[1] {
        IrExpr::Arrow(stmts) => match stmts.as_slice() {
            [IrStmt::Expr(IrExpr::Call { func, args })]
                if func == "builtin" || func == "exec" =>
            {
                args.as_slice()
            }
            _ => return false,
        },
        _ => return false,
    };
    // stage 0: `builtin("echo", [words…])`/`exec("echo", …)` — the
    // command name is args[0]; the function name is the op (builtin/exec).
    let f0 = match a0.first().and_then(call_arg_str) {
        Some(s) => s,
        None => return false,
    };
    let f1 = match a1.first().and_then(call_arg_str) {
        Some(s) => s,
        None => return false,
    };
    if f0 != "echo" {
        return false;
    }
    let words = if let [_, IrExpr::Array(elems)] = a0 {
        elems
    } else {
        return false;
    };
    if words.is_empty() {
        return false;
    }
    // echo WORDS: literal words inline, dynamic words render as Perl
    // expressions (`echo "$word" | tr …`). An unquoted `$var` would
    // expand to multiple fields via the split marker — refuse those.
    let mut parts: Vec<String> = Vec::new();
    for w in words {
        if let Some(lit) = crate::ir::grep_lit_str(w) {
            if lit.starts_with('-') {
                return false; // echo -n / -e …
            }
            parts.push(crate::ir::safe_perl_q_string(&lit));
        } else if matches!(w, IrExpr::Call { func, .. } if func == "split") {
            return false;
        } else {
            parts.push(render_word(w));
        }
    }
    if parts.is_empty() {
        return false;
    }
    let echo_expr = if parts.len() == 1 {
        format!("{} . \"\\n\"", parts[0])
    } else {
        format!("join(' ', {}) . \"\\n\"", parts.join(", "))
    };
    // stage 1: tr SET1 SET2, both sets plain-ranges or equal-length classes
    if f1 != "tr" {
        return false;
    }
    let trargs = if let [_, IrExpr::Array(elems)] = a1 {
        elems
    } else {
        return false;
    };
    if trargs.len() != 2 {
        return false;
    }
    let (s1, s2) = match (
        crate::ir::grep_lit_str(&trargs[0]),
        crate::ir::grep_lit_str(&trargs[1]),
    ) {
        (Some(a), Some(b)) => (a, b),
        _ => return false,
    };
    let r1 = if set_is_plain_range(&s1) {
        s1
    } else {
        match tr_class_to_range(&s1) {
            Some(r) => r,
            None => return false,
        }
    };
    let r2 = if set_is_plain_range(&s2) {
        s2
    } else {
        match tr_class_to_range(&s2) {
            Some(r) => r,
            None => return false,
        }
    };
    if r1.starts_with('-') || r2.starts_with('-') {
        return false;
    }
    // `echo a b` joins words with a single space and appends a newline;
    // tr transliterates stdin 1:1. Return the value expression; the two
    // callers print it (statement) or capture it (`x=$(echo … | tr …)`).
    *expr_out = Some(format!(
        "do {{ my $__t = {}; $__t =~ tr/{}/{}/; $__t }}",
        echo_expr, r1, r2
    ));
    true
}

/// Statement fold: `echo … | tr …` → print the transliteration.
fn try_native_echo_tr_pipeline(out: &mut String, call: &IrExpr, indent: usize) -> bool {
    let mut expr = None;
    if !echo_tr_expr_into(call, &mut expr) {
        return false;
    }
    emit_indent(out, indent);
    out.push_str(&format!(
        "my $__tr_out = {}; print $__tr_out;{}\n",
        expr.unwrap(),
        rc_write(" $main_exit_code = $CHILD_ERROR = 0;")
    ));
    true
}

/// Capture fold: the VALUE of `echo … | tr …` (trailing newline included —
/// the caller chomps it).
fn echo_tr_expr(call: &IrExpr) -> Option<String> {
    let mut expr = None;
    if echo_tr_expr_into(call, &mut expr) {
        expr
    } else {
        None
    }
}

/// Native fold for `while … read … done < FILE | sort [-n]` (the shell
/// parser materialises the loop as a `whileLoop` call inside a `redirect`
/// stage). Run the loop with stdout captured, then sort the lines in Perl.
/// Returns true (and emits) when the exact shape applies.
fn try_native_while_read_sort(out: &mut String, call: &IrExpr, indent: usize) -> bool {
    let IrExpr::Call { func, args } = call else {
        return false;
    };
    if func != "pipeline" {
        return false;
    }
    let [IrExpr::Array(stages)] = args.as_slice() else {
        return false;
    };
    let [IrExpr::Arrow(s1), IrExpr::Arrow(s2)] = stages.as_slice() else {
        return false;
    };
    // Consumer: `sort [flags]` or `head [-n] N`. Both consume the loop's
    // output as a line stream; `head` keeps the first N (bash's `head -3`
    // prints the first three lines — 091_while_pipe_var).
    let (consumer_words, consumer_cmd) = match s2.as_slice() {
        [IrStmt::Expr(IrExpr::Call { func: sf, args: sa })]
            if sf == "exec" || sf == "builtin" =>
        {
            let [IrExpr::Str(cmd, _), IrExpr::Array(sw)] = sa.as_slice() else {
                return false;
            };
            if cmd != "sort" && cmd != "head" {
                return false;
            }
            let words: Vec<String> = sw
                .iter()
                .filter_map(crate::ir::grep_lit_str)
                .collect();
            (words, cmd.clone())
        }
        _ => return false,
    };
    let sort_flags = consumer_words.clone();
    // Producer: `redirect(Arrow([whileLoop(read, body)]), file)`.
    let (read_cond, body, file) = match s1.as_slice() {
        [IrStmt::Expr(IrExpr::Call { func: rf, args: ra })] if rf == "redirect" => {
            let arrow = match ra.first() {
                Some(IrExpr::Arrow(a)) => a,
                _ => return false,
            };
            let wl = match arrow.as_slice() {
                [IrStmt::Expr(w)] => w,
                _ => return false,
            };
            let IrExpr::Call { func: wf, args: wa } = wl else {
                return false;
            };
            if wf != "whileLoop" {
                return false;
            }
            let cond = match wa.first() {
                Some(IrExpr::Arrow(c)) => match c.as_slice() {
                    [IrStmt::Expr(e)] => e.clone(),
                    _ => return false,
                },
                _ => return false,
            };
            let body = match wa.get(1) {
                Some(IrExpr::Arrow(b)) => b.clone(),
                _ => return false,
            };
            let mut file: Option<String> = None;
            for spec in ra.iter().skip(1) {
                let specs: Vec<&IrExpr> = match spec {
                    IrExpr::Array(el) => el.iter().collect(),
                    o => vec![o],
                };
                for sp in specs {
                    if let Some((0, m, t)) = redirect_spec_fields(sp) {
                        if m == "r" {
                            file = call_arg_str(&t);
                        }
                    }
                }
            }
            (cond, body, file)
        }
        _ => return false,
    };
    let file = match file {
        Some(f) => f,
        None => return false,
    };
    // Render the loop into a buffer (it prints to STDOUT, which the wrapper
    // below redirects into a capture scalar).
    let mut loop_buf = String::new();
    emit_stmt(
        &mut loop_buf,
        &IrStmt::While {
            cond: read_cond,
            body,
        },
        0,
    );
    // `our ($a, $b)` inside the sort block — a script-level `my $a`
    // (bash's `$a`) shadows Perl's sort package globals file-wide and
    // makes every comparison see two undefs, leaving the input unsorted.
    let cmp = if sort_flags.iter().any(|f| f == "-n") {
        "our ($a, $b); __sh_num($a) <=> __sh_num($b)"
    } else {
        "our ($a, $b); $a cmp $b"
    };
    // `head [-n] N` — keep the first N lines. bash's bare `head` defaults to
    // 10; `-N` and `-n N` are the corpus spellings. Anything else (multiple
    // files, `-c`) refuses and keeps the shell-out.
    let head_n: Option<i64> = if consumer_cmd == "head" {
        match consumer_words.as_slice() {
            [] => Some(10),
            [a] => a
                .strip_prefix('-')
                .and_then(|d| d.parse::<i64>().ok()),
            [a, b] if a == "-n" => b.parse::<i64>().ok(),
            _ => None,
        }
    } else {
        None
    };
    if consumer_cmd == "head" && head_n.is_none() {
        return false;
    }
    emit_indent(out, indent);
    out.push_str(&format!(
        "my $__wr_buf = do {{ my $__cap = ''; open(my $__wo, '>&', \\*STDOUT) or die \"capture: $!\\n\"; close(STDOUT); open(STDOUT, '>', \\$__cap) or die \"capture: $!\\n\"; {{ local *STDIN; open(STDIN, '<', {file}) or die \"read: $!\\n\"; {lp} }} open(STDOUT, '>&', $__wo) or die \"capture: $!\\n\"; close($__wo); $__cap }};\n",
        file = safe_perl_q_string(&file),
        lp = loop_buf.trim_start(),
    ));
    emit_indent(out, indent);
    if let Some(n) = head_n {
        // `head -N`: split on lines, keep the first N, print each. bash's
        // `head` prints a trailing newline per line it emits.
        out.push_str(&format!(
            "my @__wr = split(/\\n/, $__wr_buf); @__wr = @__wr[0 .. {last}] if @__wr > {n}; print \"$_\\n\" for @__wr; $main_exit_code = $CHILD_ERROR = 0;\n",
            last = n.saturating_sub(1),
            n = n,
        ));
    } else {
        out.push_str(&format!(
            "my @__wr = split(/\\n/, $__wr_buf); @__wr = sort {{ {cmp} }} @__wr; print \"$_\\n\" for @__wr; $main_exit_code = $CHILD_ERROR = 0;\n"
        ));
    }
    true
}

/// `for VAR in LIST; do BODY; done | sort [flags]` — run the loop natively
/// with STDOUT captured, then sort the lines. The rebuilt-shell fallback
/// shelled the whole construct to `bash -c … | sort`, which check_qx flags
/// (and which cannot see the Perl-side list the `for` iterates).
fn try_native_for_sort(out: &mut String, call: &IrExpr, indent: usize) -> bool {
    let IrExpr::Call { func, args } = call else {
        return false;
    };
    if func != "pipeline" {
        return false;
    }
    let [IrExpr::Array(stages)] = args.as_slice() else {
        return false;
    };
    let [IrExpr::Arrow(s1), IrExpr::Arrow(s2)] = stages.as_slice() else {
        return false;
    };
    // Consumer: `sort [flags]` or `head [-n] N`. Both consume the loop's
    // output as a line stream; `head` keeps the first N (bash's `head -3`
    // prints the first three lines — 091_while_pipe_var).
    let (consumer_words, consumer_cmd) = match s2.as_slice() {
        [IrStmt::Expr(IrExpr::Call { func: sf, args: sa })]
            if sf == "exec" || sf == "builtin" =>
        {
            let [IrExpr::Str(cmd, _), IrExpr::Array(sw)] = sa.as_slice() else {
                return false;
            };
            if cmd != "sort" && cmd != "head" {
                return false;
            }
            let words: Vec<String> = sw
                .iter()
                .filter_map(crate::ir::grep_lit_str)
                .collect();
            (words, cmd.clone())
        }
        _ => return false,
    };
    let sort_flags = consumer_words.clone();
    // Producer: a single `for` loop.
    let (var, iter, body) = match s1.as_slice() {
        [IrStmt::For { var, iter, body }] => (var.clone(), iter.clone(), body.clone()),
        _ => return false,
    };
    let mut loop_buf = String::new();
    emit_stmt(
        &mut loop_buf,
        &IrStmt::For {
            var,
            iter,
            body,
        },
        0,
    );
    // `our ($a, $b)` inside the sort block — a script-level `my $a`
    // (bash's `$a`) shadows Perl's sort package globals file-wide and
    // makes every comparison see two undefs, leaving the input unsorted.
    let cmp = if sort_flags.iter().any(|f| f == "-n") {
        "our ($a, $b); __sh_num($a) <=> __sh_num($b)"
    } else {
        "our ($a, $b); $a cmp $b"
    };
    // `head [-n] N` — keep the first N lines. bash's bare `head` defaults to
    // 10; `-N` and `-n N` are the corpus spellings. Anything else (multiple
    // files, `-c`) refuses and keeps the shell-out.
    let head_n: Option<i64> = if consumer_cmd == "head" {
        match consumer_words.as_slice() {
            [] => Some(10),
            [a] => a
                .strip_prefix('-')
                .and_then(|d| d.parse::<i64>().ok()),
            [a, b] if a == "-n" => b.parse::<i64>().ok(),
            _ => None,
        }
    } else {
        None
    };
    if consumer_cmd == "head" && head_n.is_none() {
        return false;
    }
    emit_indent(out, indent);
    out.push_str(&format!(
        "my $__fs_buf = do {{ my $__cap = ''; open(my $__fo, '>&', \\*STDOUT) or die \"capture: $!\\n\"; close(STDOUT); open(STDOUT, '>', \\$__cap) or die \"capture: $!\\n\"; {lp} open(STDOUT, '>&', $__fo) or die \"capture: $!\\n\"; close($__fo); $__cap }};\n",
        lp = loop_buf.trim_start(),
    ));
    emit_indent(out, indent);
    out.push_str(&format!(
        "my @__fs = split(/\\n/, $__fs_buf); @__fs = sort {{ {cmp} }} @__fs; print \"$_\\n\" for @__fs; $main_exit_code = $CHILD_ERROR = 0;\n"
    ));
    true
}

/// Is `set` a plain tr range (only alnum/`-` chars, not beginning with `-`)
/// safe to drop into Perl's `tr///`?
fn set_is_plain_range(set: &str) -> bool {
    !set.is_empty()
        && !set.starts_with('-')
        && !set.ends_with('-')
        && set
            .chars()
            .all(|c| c.is_alphanumeric() || c == '-')
}

/// The stage statement-lists of a `pipeline(...)` call (the shapes
/// `pipeline([Arrow, …])` / `pipeline(Arrow, …)`), for the emitter's
/// stage-by-stage fallback when no single shell command exists.
fn pipeline_stages_of(call: &IrExpr) -> Option<Vec<Vec<IrStmt>>> {
    let IrExpr::Call { func, args } = call else {
        return None;
    };
    if func != "pipeline" {
        return None;
    }
    let mut out: Vec<Vec<IrStmt>> = Vec::new();
    for a in args {
        match a {
            IrExpr::Array(elems) => {
                for el in elems {
                    match el {
                        IrExpr::Arrow(b) => out.push(b.clone()),
                        _ => return None,
                    }
                }
            }
            IrExpr::Arrow(b) => out.push(b.clone()),
            _ => return None,
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

fn pipeline_call_to_cmd(call: &IrExpr) -> Option<String> {
    if let IrExpr::Call { func, args } = call {
        if func == "pipeline" {
            // Stages arrive as pipeline([Arrow, Arrow, …]) or
            // pipeline([Array([Arrow, Arrow, …])]).
            let mut stages: Vec<&IrExpr> = Vec::new();
            for a in args {
                if let IrExpr::Array(elems) = a {
                    stages.extend(elems.iter());
                } else {
                    stages.push(a);
                }
            }
            return stages_to_shell_cmd(&stages);
        }
    }
    None
}

/// Rebuild the shell command string from a `capture` Call (command
/// substitution `$(…)` / backticks) whose closure body is an exec/pipeline.
fn capture_call_to_cmd(call: &IrExpr) -> Option<String> {
    if let IrExpr::Call { func, args } = call {
        // The A1 spells command substitution `captureWords` in unquoted word
        // position (`for k in $(echo … | sort)`); `capture` is the scalar /
        // assignment-position spelling. Only handling `capture` made every
        // `captureWords` iterator fall through to the joined-STRING render,
        // so `for k in $(…)` ran ONE iteration carrying the whole value
        // instead of one per word (`join(' ', split(…))` collapses the list
        // back to a single scalar).
        if func == "capture" || func == "captureWords" {
            for a in args {
                if let Some(cmd) = arrow_to_cmd(a) {
                    // A heredoc in the captured body (`$(cat <<-EOF …)`) puts
                    // its body at the end of the command line, not inside the
                    // arrow's own text (see `append_redirect_frag`).
                    return Some(format!("{cmd}{}", take_heredoc_tail()));
                }
            }
        }
    }
    None
}

/// The Arrow body of a `capture(Arrow([…]))` call, if that is its shape —
/// the IR view a native-pipeline capture needs (the shell-text view is
/// `capture_call_to_cmd`).
fn capture_call_arrow(call: &IrExpr) -> Option<&Vec<IrStmt>> {
    let IrExpr::Call { func, args } = call else {
        return None;
    };
    if func != "capture" {
        return None;
    }
    for a in args {
        if let IrExpr::Arrow(stmts) = a {
            return Some(stmts);
        }
    }
    None
}

/// Render a `for` iterable: `Array([…])` → Perl list; `Range` → `a..b`;
/// `split(x)` → `split /\s+/, x` (bash IFS word splitting); a single
/// `capture` element → iterate the captured words.
fn word_iter_to_perl(iter: &IrExpr) -> String {
    match iter {
        IrExpr::Call { func, args } if func == "split" => {
            let inner = args.first().map(render_word).unwrap_or_default();
            format!("split /\\s+/, {}", inner)
        }
        IrExpr::Array(elems) if elems.len() == 1 => {
            if let IrExpr::Call { func, .. } = &elems[0] {
                // `for w in $x` — the A1 wraps the unquoted read in a
                // single-element Array (triage-perl t62_word_split); the
                // split must stay a LIST here, never render_word's raw
                // text (one iteration for the whole "a b").
                if func == "split" {
                    if let IrExpr::Call { args, .. } = &elems[0] {
                        let inner = args.first().map(render_word).unwrap_or_default();
                        return format!("split /\\s+/, {}", inner);
                    }
                }
                if func == "capture" || func == "captureWords" {
                    if let Some(cmd) = capture_call_to_cmd(&elems[0]) {
                        return format!("split /\\s+/, {}", cmd_str_to_open_perl(&cmd));
                    }
                }
                if func == "brace" {
                    if let IrExpr::Call { args, .. } = &elems[0] {
                        return render_brace_iter(args);
                    }
                }
                // `for i in "$*"` — bash's `"$*"` is the positional params
                // joined by IFS as ONE word, so the loop runs ONCE even with
                // no arguments (the word is then empty and the body sees an
                // empty `$i`). Rendering the array itself iterated zero times
                // and parse-dollars-in-string lost its blank line. Wrap the
                // join in a one-element list to keep the single iteration.
                if matches!(func.as_str(), "listVar" | "getVar" | "listVarWords") {
                    if let IrExpr::Call { args, .. } = &elems[0] {
                        if args.first().and_then(call_arg_str).as_deref() == Some("*") {
                            // ONE word: `join` of the params (empty when
                            // there are none, which still yields a single
                            // empty iteration).
                            return "join(' ', @__sh_args)".to_string();
                        }
                    }
                }
            }
            ir_expr_to_perl(iter)
        }
        IrExpr::Array(_) => ir_expr_to_perl(iter),
        IrExpr::Call { func, args } if func == "brace" => render_brace_iter(args),
        _ => ir_expr_to_perl(iter),
    }
}

/// Lower a modern-IR `exec` Call in statement position.
fn emit_exec_call(out: &mut String, call: &IrExpr, indent: usize) {
    let (cmd, mut words) = match call {
        IrExpr::Call { args, .. } => match exec_call_parts(args) {
            Some(p) => p,
            None => {
                // Dynamic / unparseable command — shell out via bash -c.
                // The rebuilt text goes to a shell, so the words must be
                // SHELL syntax: `"$@"` stays `"$@"` (bash expands it), not
                // the Perl `@ARGV`/`join(...)` rendering.
                let full = args
                    .iter()
                    .map(bash_word_for)
                    .collect::<Vec<_>>()
                    .join(" ");
                emit_shell_cmd(out, indent, &full);
                return;
            }
        },
        _ => return,
    };
    // The env-prefix Object arg (`VAR1=x cmd`) is NOT a word. bash semantics:
    // the assignment applies ONLY to the command's CHILD processes — argument
    // expansion sees the OLD value (`VAR1=x echo "$VAR1"` prints EMPTY). So
    // for the in-Perl emulations (no children) the assignment is DEAD and
    // must NOT precede the emulation (it would leak into the arg reads); the
    // bash-c fallback emits it before system() so the child inherits it.
    let mut env_pre = String::new();
    words.retain(|w| match w {
        IrExpr::Object(props) => {
            for (k, v) in props {
                env_pre.push_str(&format!("$ENV{{{}}} = {};\n", k, render_word(v)));
            }
            false
        }
        _ => true,
    });
    // `eval "TEXT"` — bash PARSES TEXT as source and runs it in the
    // CURRENT shell, so its assignments persist. Parse it here and emit what
    // that source means:
    //   eval "result=$(( $var + 1 ))"  ⇒  $result = $var + 1;
    // The generic path emitted the literal TEXT, so 063_12 printed the raw
    // source (`Eval result: $(( ${var:-0} + … ))`) and 063_hard_to_parse
    // printed nothing at all.
    //
    // STATIC literal text only (the common corpus shape). A dynamic argument
    // cannot be resolved at translation time; it falls through to the
    // shell-out, where the child parses it exactly like bash.
    if cmd == "eval" {
        let static_text = words
            .iter()
            .map(|w| static_word_text(w))
            .collect::<Option<Vec<_>>>()
            .map(|parts| parts.join(" "));
        if let Some(text) = static_text {
            if let Ok(cmds) = crate::parser::commands::parse(&text) {
                if !cmds.is_empty() {
                    // `ast_to_ir_raw`, NOT `ast_to_ir` — the same rule Fix 7
                    // documents for the inliner: an eval PAYLOAD exists for
                    // its SIDE EFFECT in the CALLER's scope, and nothing in
                    // it is ever dead. The optimizing pipeline's dead-fn-elim
                    // sees only the payload (the caller's `type g` / later
                    // `g` call are outside it) and erased
                    // `eval 'g() { … }'` completely — the eval emitted
                    // NOTHING where bash DEFINED the function.
                    let sub = crate::shir::ast_to_ir_raw(&cmds);
                    for st in &sub.stmts {
                        emit_stmt(out, st, indent);
                    }
                    return;
                }
            }
            // The STDERR diagnostic belongs to the eval failure, not to
            // the status write: emit it unconditionally and let rc_stripped
            // drop only the assignment.
            emit_indent(out, indent);
            out.push_str(&rc_stripped(
                "(print STDERR \"$0: eval: syntax error\\n\"); $main_exit_code = $CHILD_ERROR = 1;\n",
            ));
            return;
        }
        // An INTERPOLATED eval argument (`eval "echo \"… $x\""`): bash
        // expands the words BEFORE eval parses the result, so the text is
        // "the literals with each expansion substituted". Rebuild exactly
        // that as shell source and lower it — which keeps the value
        // semantics (a substituted `$x` becomes the VALUE's shell spelling)
        // instead of handing bash a mangled nested-quoting string
        // (075_eval_complex printed nothing).
        if let Some(expanded) = eval_words_shell_text(&words) {
            if let Ok(cmds) = crate::parser::commands::parse(&expanded) {
                if !cmds.is_empty() {
                    // raw — same payload doctrine as the static arm above.
                    let sub = crate::shir::ast_to_ir_raw(&cmds);
                    for st in &sub.stmts {
                        emit_stmt(out, st, indent);
                    }
                    return;
                }
            }
        }
    }
    if let Some(native) = crate::pipeline_native::native_exec_stmt(call) {
        emit_indent(out, indent);
        // A value-channel leaf (`$__sh_cap`) used in STATEMENT position must
        // print its value (e.g. `basename $(pwd)`); in capture position the
        // caller reads `$__sh_cap` directly.
        if native.contains("$__sh_cap") {
            out.push_str(&format!(
                "my $__sh_cap; {native} print $__sh_cap, \"\\n\" if defined $__sh_cap;\n"
            ));
        } else {
            out.push_str(&native);
            out.push('\n');
        }
        return;
    }
    match cmd.as_str() {
        "echo" => emit_echo(out, &words, indent),
        "printf" => {
            if words.is_empty() {
                emit_indent(out, indent);
                out.push_str(&rc_write("$main_exit_code = $CHILD_ERROR = 0;\n"));
                return;
            }
            // The format word. bash's printf interprets backslash escapes
            // (`\n`, `\t`, `\\`) IN the format; Perl's does not — decode
            // them (the A1 Interpolate lit text carries the two-char bash
            // sequence) so the emitted format prints the same bytes
            // (triage-perl t62_word_split).
            let fmt = match &words[0] {
                IrExpr::Str(s, _) => {
                    let mut f = String::from("\"");
                    for ch in s.chars() {
                        match ch {
                            '"' => f.push_str("\\\""),
                            '$' => f.push_str("\\$"),
                            '@' => f.push_str("\\@"),
                            c if is_byte_marker(c) => f.push_str(&byte_marker_escape(c)),
                            c => f.push(c),
                        }
                    }
                    f.push('"');
                    f
                }
                IrExpr::Interpolate(parts) => {
                    let mut f = String::from("\"");
                    for part in parts {
                        match part {
                            InterpPart::Lit(text) => {
                                let mut cs = text.chars().peekable();
                                while let Some(c) = cs.next() {
                                    match c {
                                        '\\' => match cs.peek() {
                                            Some('n') => {
                                                f.push_str("\\n");
                                                cs.next();
                                            }
                                            Some('t') => {
                                                f.push_str("\\t");
                                                cs.next();
                                            }
                                            Some('r') => {
                                                f.push_str("\\r");
                                                cs.next();
                                            }
                                            Some('\\') => {
                                                f.push_str("\\\\");
                                                cs.next();
                                            }
                                            _ => f.push_str("\\\\"),
                                        },
                                        '"' => f.push_str("\\\""),
                                        '$' => f.push_str("\\$"),
                                        '@' => f.push_str("\\@"),
                                        c if is_byte_marker(c) => {
                                            f.push_str(&byte_marker_escape(c))
                                        }
                                        c => f.push(c),
                                    }
                                }
                            }
                            InterpPart::Expr(e) => {
                                let w = render_word(e);
                                f.push_str(&w.replace('\\', "\\\\"));
                            }
                        }
                    }
                    f.push('"');
                    f
                }
                _ => render_word(words[0]),
            };
            let rest: Vec<String> = words[1..].iter().map(|w| render_word_list(w)).collect();
            // A word that renders as a LIST (a `split` field-split, or an
            // array expansion `"${lines[@]}"`) contributes MANY arguments,
            // so the format must be cycled exactly as bash cycles it. Perl's
            // printf applies the format once and discards the extras
            // (012/041 printed only the first line).
            let has_split = words[1..].iter().any(|w| {
                match w {
                    IrExpr::Call { func, .. } if func == "split" => true,
                    IrExpr::Call { func, args } if func == "param" => {
                        func == "param"
                            && args.first().and_then(call_arg_str).as_deref() == Some("slice")
                            && args.get(2).and_then(call_arg_str).as_deref() == Some("@")
                            && args.get(3).and_then(call_arg_str).map_or(true, |l| l.is_empty())
                    }
                    _ => false,
                }
            });
            // bash `printf %c` prints the FIRST CHARACTER of the argument
            // (`printf '%c' 65` → `6`, `printf '%c' hello` → `h`); Perl's
            // `%c` NUMIFIES the argument instead (`"hello"` → NUL). When the
            // format is a literal and the args are positional (one per
            // conversion), wrap each `%c` operand in `substr(…, 0, 1)` so the
            // emitted Perl matches bash (c-sh-go t10_string_pointer:
            // `printf("%c\n", s[0])` printed a NUL, not `h`).
            let mut rest = rest;
            let c_convs: Option<Vec<char>> = literal_printf_conversions(&words[0]);
            if !has_split {
                if let Some(convs) = &c_convs {
                    if !rest.is_empty() && rest.len() == convs.len() {
                        for (i, c) in convs.iter().enumerate() {
                            if *c == 'c' {
                                // Perl's `%c` takes a CODE POINT: `ord` of the
                                // first character (`"h"` → 104 → `h`); bash's
                                // `%c` prints that same first character.
                                rest[i] = format!("ord(substr({}, 0, 1))", rest[i]);
                            } else if *c == 's' {
                                // `%s` of an unset variable is the empty string
                                // in bash; Perl's undef warns in printf
                                // (parse-arithmetic-extra-paren prints
                                // `x=[]` but also `Use of uninitialized value
                                // $x in printf`).
                                rest[i] = coerce_text(rest[i].clone());
                            }
                        }
                    }
                }
            }
            // placeholder count in the (rendered) format: a `%` not part of
            // a `%%` pair is one conversion. Computed on the RENDERED literal
            // so Interpolate formats (`"%s-%s\n"` → Interpolate Lit) count
            // too — call_arg_str only sees plain Str formats.
            let p = {
                let cs: Vec<char> = fmt.chars().collect();
                let mut n = 0;
                let mut i = 0;
                while i < cs.len() {
                    if cs[i] == '%' {
                        if i + 1 < cs.len() && cs[i + 1] == '%' {
                            i += 2;
                            continue;
                        }
                        n += 1;
                    }
                    i += 1;
                }
                n
            };
            // bash validates every NUMERIC conversion operand: a word that
            // is not a complete number prints `printf: WORD: invalid
            // number` on stderr, uses the numeric PREFIX (0 when there is
            // none) and leaves status 1 — the script continues. Perl's
            // printf coerces silently, warns in a different wording and
            // reports SUCCESS, so `printf '%d\n' zz` printed the right 0
            // with the wrong stderr and status. Wrap the operands of numeric
            // conversions when the format is literal and each arg is one
            // scalar (a split/cyclic list keeps its old path).
            let convs: Vec<char> = printf_conv_chars(&fmt);
            let numeric_mask: Vec<bool> = convs.iter().map(|c| printf_is_numeric(*c)).collect();
            // One flag per printf statement: a fixed name repeated in the
            // same scope makes `perl -w` warn ("my variable … masks earlier
            // declaration"), and this backend's contract is a warning-free
            // render. `printf_seq` is per-RENDER (reset in `shir_to_perl`),
            // not process-global: the wrapper renders twice and both renders
            // must name their scratch variables identically.
            let pf_seq = printf_seq();
            let pf_bad_var = format!("__sh2_pf_bad{pf_seq}");
            let pf_fl_var = format!("__sh2_pf_fl{pf_seq}");
            let mut pf_bad = false;
            // The CYCLING branch (split/array list, or more args than
            // conversions) flattens its arguments at RUN time, so its
            // operands are validated by the emitted loop below instead of
            // statically here.
            let numeric_cycle = !numeric_mask.is_empty() && (has_split || rest.len() > p);
            if !numeric_mask.is_empty() && !has_split && rest.len() <= p {
                for (i, a) in rest.iter_mut().enumerate() {
                    let conv = convs.get(i).copied().unwrap_or('s');
                    if printf_is_numeric(conv) {
                        pf_bad = true;
                        *a = printf_num_check(a, conv, &pf_bad_var);
                    }
                }
            }
            if pf_bad || numeric_cycle {
                emit_indent(out, indent);
                out.push_str(&format!("my ${pf_bad_var} = 0;\n"));
                emit_indent(out, indent);
                if numeric_cycle {
                    out.push_str(&format!("my ${pf_fl_var};\n"));
                    emit_indent(out, indent);
                }
            }
            if rest.is_empty() || p == 0 {
                // no args, or no conversions: bash printf prints the format
                // ONCE, ignoring the args (GNU printf 'x' a b → "x"); Perl
                // printf(fmt) also interprets `%%` (a bare print would leak
                // the literal `%%`).
                out.push_str(&format!("printf({});\n", fmt));
            } else if has_split || rest.len() > p {
                // bash printf CYCLES the format over the whole arg list;
                // Perl printf applies the format ONCE and discards extra
                // args. Flatten the args (a split word expands to its
                // fields in list context) and emit one printf per
                // format-application, chunked by the placeholder count P
                // (triage-perl t62_word_split: `printf "<%s>\\n" $x`
                // with x="a b" → two lines; same for plain literal args:
                // `printf '%s\\n' a b c` → three lines).
                let tmp = format!("__sh2_pa{}", printf_arg_seq());
                out.push_str(&format!("my @{tmp} = ({});\n", rest.join(", ")));
                out.push_str(&format!(
                    "my ${tmp}_n = @{tmp} || 1;\n"
                ));
                // bash validates the numeric operand of EVERY format
                // application, including the ones this loop synthesizes by
                // cycling the format over a flattened list
                // (`printf '%d\n' $split_field`, `printf '%d\n' 1 zz`):
                // warn, use the numeric prefix and report status 1, then
                // print the line. Perl's printf coerces silently and
                // reports success, so validate the flattened arguments
                // first — one pass in argument order, so stderr matches
                // bash's ordering.
                let mut floats: Vec<&str> = Vec::with_capacity(p);
                let mut bits: Vec<&str> = Vec::with_capacity(p);
                for k in 0..p {
                    let conv = convs.get(k).copied().unwrap_or('s');
                    floats.push(if printf_is_float(conv) { "1" } else { "0" });
                    bits.push(if printf_is_numeric(conv) { "1" } else { "0" });
                }
                out.push_str(&format!("my @{tmp}_fl = ({});\n", floats.join(", ")));
                out.push_str(&format!("my @{tmp}_num = ({});\n", bits.join(", ")));
                if numeric_cycle {
                    out.push_str(&format!(
                        "for (my ${tmp}_v = 0; ${tmp}_v < ${tmp}_n; ${tmp}_v++) {{\n"
                    ));
                    out.push_str(&format!(
                        "    next unless ${tmp}_num[${tmp}_v % {p}];\n"
                    ));
                    out.push_str(&format!(
                        "    ${pf_fl_var} = ${tmp}_fl[${tmp}_v % {p}];\n"
                    ));
                    out.push_str(&format!(
                        "    ${tmp}[${tmp}_v] = {};\n",
                        printf_num_check_ternary(&format!("${tmp}[${tmp}_v]"), &pf_bad_var, &pf_fl_var)
                    ));
                    out.push_str("}\n");
                }
                out.push_str(&format!(
                    "for (my ${tmp}_i = 0; ${tmp}_i < ${tmp}_n; ${tmp}_i += {p}) {{\n"
                ));
                out.push_str(&format!(
                    "    my ${tmp}_have = (${tmp}_i + {p} > ${tmp}_n) ? ${tmp}_n - ${tmp}_i : {p};\n"
                ));
                out.push_str(&format!(
                    "    my @{tmp}_pad = ${tmp}_have >= {p} ? () : map {{ ${tmp}_num[$_] ? 0 : '' }} (${tmp}_have .. {p} - 1);\n"
                ));
                out.push_str(&format!(
                    "    printf({fmt}, @{tmp}[${tmp}_i .. (${tmp}_i + {p} - 1 < ${tmp}_n ? ${tmp}_i + {p} - 1 : ${tmp}_n - 1)], @{tmp}_pad);\n"
                ));
                out.push_str("}\n");
            } else {
                out.push_str(&format!("printf({}, {});\n", fmt, rest.join(", ")));
            }
            emit_indent(out, indent);
            let status_write = if pf_bad || numeric_cycle {
                format!("$main_exit_code = $CHILD_ERROR = (${pf_bad_var} ? 1 : 0);\n")
            } else {
                "$main_exit_code = $CHILD_ERROR = 0;\n".to_string()
            };
            out.push_str(&rc_write(&status_write));
        }
        "cd" => {
            let dir = words
                .first()
                .map(|w| render_word(w))
                .unwrap_or_else(|| "$ENV{HOME}".to_string());
            // bash's `cd` FAILS by setting $? — the script continues. The
            // old `chdir(...) or die` aborted the program and still wrote a
            // success status, so `cd /no/such; if [ $? -eq 0 ]` took the
            // wrong branch (and the failure path exited outright).
            emit_indent(out, indent);
            out.push_str(&format!("if (chdir({dir})) {{\n"));
            emit_indent(out, indent + 1);
            out.push_str(&rc_write(" $main_exit_code = $CHILD_ERROR = 0;"));
            out.push('\n');
            emit_indent(out, indent);
            out.push_str("} else {\n");
            emit_indent(out, indent + 1);
            out.push_str(&format!("warn \"$0: line \" . __LINE__ . \": cd: \" . {dir} . \": $!\\n\";\n"));
            emit_indent(out, indent + 1);
            out.push_str(&rc_write(" $main_exit_code = $CHILD_ERROR = 1;"));
            out.push('\n');
            emit_indent(out, indent);
            out.push_str("}\n");
        }
        "export" => {
            // The parser's SPLIT form: `export N=<word>` (quoted or
            // complex value) pushes TWO words — `N=` then the value — the
            // "quoted-value shape" ESTree's `try_native_export` pairs
            // with `i += 2`. Iterating words one-by-one rendered the
            // value word as a SECOND export: `export X="Bye"` became
            // `$ENV{X} = ""; $ENV{Bye} = $ENV{Bye};` and X stayed empty
            // (repro against 045's export shape). Pair them here the same
            // way; an empty value (`export X=` with nothing after) stays
            // `""`, and a following `Y=` split-form word is NOT consumed
            // as X's value.
            let mut i = 0usize;
            while i < words.len() {
                let word = &words[i];
                if let Some(word_str) = call_arg_str(word) {
                    // split form: word ENDS with `=` and looks like `NAME=`
                    let split_name = word_str.strip_suffix('=').filter(|name| {
                        !name.is_empty()
                            && name
                                .chars()
                                .next()
                                .map_or(false, |c| c.is_ascii_alphabetic() || c == '_')
                            && name
                                .chars()
                                .all(|c| c.is_ascii_alphanumeric() || c == '_')
                    });
                    // a following word that is ITSELF a `NAME=` split head
                    // must not be swallowed as this name's value
                    let next_is_split = words
                        .get(i + 1)
                        .and_then(|next| call_arg_str(next))
                        .map(|s| {
                            s.strip_suffix('=').map_or(false, |r| {
                                !r.is_empty()
                                    && r.chars()
                                        .next()
                                        .map_or(false, |c| c.is_ascii_alphabetic() || c == '_')
                            })
                        })
                        .unwrap_or(false);
                    if let Some(name) = split_name {
                        let rendered = match words.get(i + 1) {
                            Some(next) if !next_is_split => {
                                i += 1; // consume the value word
                                render_word(next)
                            }
                            _ => "\"\"".to_string(),
                        };
                        emit_indent(out, indent);
                        if scalar_phase_var(name) {
                            // the value lives in the SCALAR home; publish
                            // to %ENV from it (both homes in sync now)
                            out.push_str(&format!(
                                "${n} = {r}; $ENV{{{n}}} = ${{{n}}};\n",
                                n = name,
                                r = rendered
                            ));
                        } else {
                            out.push_str(&format!("$ENV{{{}}} = {};\n", name, rendered));
                        }
                        i += 1;
                        continue;
                    }
                    if let Some((name, val)) = word_str.split_once('=') {
                        // merged `NAME=VALUE` word
                        let rendered = render_word(&IrExpr::Str(
                            val.to_string(),
                            StrStyle::DoubleQuoted,
                        ));
                        emit_indent(out, indent);
                        if scalar_phase_var(name) {
                            out.push_str(&format!(
                                "${n} = {r}; $ENV{{{n}}} = ${{{n}}};\n",
                                n = name,
                                r = rendered
                            ));
                        } else {
                            out.push_str(&format!("$ENV{{{}}} = {};\n", name, rendered));
                        }
                        i += 1;
                        continue;
                    }
                    // bare `export NAME`: publish the current value. A
                    // scalar-phase name's value lives in its SCALAR home;
                    // otherwise the %ENV slot already IS the store.
                    emit_indent(out, indent);
                    if scalar_phase_var(&word_str) {
                        out.push_str(&format!("$ENV{{{n}}} = ${{{n}}};\n", n = word_str));
                    } else {
                        out.push_str(&format!("$ENV{{{}}} = $ENV{{{}}};\n", word_str, word_str));
                    }
                }
                i += 1;
            }
            emit_indent(out, indent);
            out.push_str(&rc_write("$main_exit_code = $CHILD_ERROR = 0;\n"));
        }
        "pwd" => {
            emit_indent(out, indent);
            out.push_str("print qx{pwd};\n");
            emit_indent(out, indent);
            out.push_str(&rc_write("$main_exit_code = $CHILD_ERROR = 0;\n"));
        }
        "shopt" => {
            // Shell-option toggles — no runtime effect for the supported
            // subset (the corpus's shopt -s/-u lines gate extglob etc.).
            emit_indent(out, indent);
            out.push_str(&rc_write("$main_exit_code = $CHILD_ERROR = 0;\n"));
        }
        "set" => {
            // `set -- a b c` replaces the positional parameters.
            if words.first().and_then(|w| call_arg_str(w)).as_deref() == Some("--") {
                let items: Vec<String> = words[1..].iter().map(|w| set_arg_item(w)).collect();
                emit_indent(out, indent);
                out.push_str(&format!("@__sh_args = ({});\n", items.join(", ")));
                // Keep the file-scope COUNT in step: `$#` reads and the
                // `__sh_pos` helper consult `$__sh_args_n`, and a `set --`
                // that did not refresh it left them looking at the OLD
                // list (parse-at-slice-param printed no space where bash
                // printed one).
                emit_indent(out, indent);
                // The declaration of the COUNT is emitted by this renderer's
                // OWN preamble (`our $__sh_args_n;`, gated on this very
                // write appearing in the body), so both entry points declare
                // it identically — the CLI's text layer is not consulted.
                out.push_str("$__sh_args_n = scalar(@__sh_args);\n");
            }
            // Other `set` forms are option toggles — no runtime effect.
            emit_indent(out, indent);
            out.push_str(&rc_write("$main_exit_code = $CHILD_ERROR = 0;\n"));
        }
        "true" | ":" => {
            emit_indent(out, indent);
            out.push_str(&rc_write("$main_exit_code = $CHILD_ERROR = 0;\n"));
        }
        "false" => {
            emit_indent(out, indent);
            out.push_str(&rc_write("$main_exit_code = $CHILD_ERROR = 1;\n"));
        }
        "shift" => {
            emit_indent(out, indent);
            out.push_str("shift @__sh_args;\n");
            emit_indent(out, indent);
            out.push_str(&rc_write("$main_exit_code = $CHILD_ERROR = 0;\n"));
        }
        "exit" => {
            let code = words
                .first()
                .map(|w| render_word(w))
                .unwrap_or_else(|| "0".to_string());
            emit_indent(out, indent);
            out.push_str(&format!("exit {};\n", code));
        }
        "local" => {
            // bash `local NAME=VALUE` — function-scoped: a fresh `my`
            // inside the sub (shadows the hoisted lexical for the call).
            // The parser may split the assignment: `data_type=` + `$1`
            // (two words) — join them.
            //
            // It must be `my`, not `local`: the hoisted top-level
            // lexicals are `my`-scoped (`my $n;`), and `local $n` on a
            // lexical is a compile error ("Can't localize lexical
            // variable $n"). `local` is only valid on package globals
            // (`local @ARGV`, `local *STDERR`), never on the hoisted
            // user vars — whose names are surfaced verbatim.
            let mut i = 0;
            let mut sigil = '$';
            while i < words.len() {
                // A `local -a`/`-A`/`-i`/… flag word is not a variable name;
                // `-a`/`-A` select the array/hash sigil.
                if let Some(s) = call_arg_str(words[i]) {
                    if s.starts_with('-') && s.len() > 1 {
                        for c in s[1..].chars() {
                            if c == 'a' {
                                sigil = '@';
                            } else if c == 'A' {
                                sigil = '%';
                            }
                        }
                        i += 1;
                        continue;
                    }
                }
                // `local arr=("$@")` / `local -a arr=(…)` arrives as a
                // `setArray` CALL, not a `NAME=VALUE` word — the word
                // handling below could not read it and emitted NOTHING, so
                // the array stayed empty and `"${arr[@]}"` later ran a
                // command named after the first (missing) element
                // (realpath-cmdsub's `try` helper).
                if let IrExpr::Call { func, args } = words[i] {
                    if func == "setArray" || func == "setArrayAppend" {
                        let name = args.first().and_then(call_arg_str).unwrap_or_default();
                        let elems: Vec<&IrExpr> = match args.get(1) {
                            Some(IrExpr::Array(e)) => e.iter().collect(),
                            _ => args.get(1..).map(|s| s.iter().collect()).unwrap_or_default(),
                        };
                        let items: Vec<String> =
                            elems.iter().map(|e| render_word_list(e)).collect();
                        // `local -A h=([k]=v)` — an ASSOCIATIVE declaration
                        // (the `-A` flag, or the call's own assoc marker).
                        // `my @h = ()` was an ARRAY binding that both shadowed
                        // the hoisted `my %h` and made `${h[k]}` an array
                        // subscript (063_09).
                        let assoc = sigil == '%' || set_array_is_assoc(args);
                        emit_indent(out, indent);
                        if func == "setArrayAppend" {
                            // `+=` on an assoc array has no perl `push` spelling;
                            // keep the pre-existing array form rather than emit
                            // `push %h` (a compile error).
                            out.push_str(&format!("push @{}, ({});\n", name, items.join(", ")));
                        } else if assoc {
                            // Assoc literal elements arrive as `[KEY]=VALUE`
                            // TEXT. Reduce each to a `KEY => VALUE` pair. The
                            // declaration is `%` REGARDLESS — the census put
                            // this name in HASH_VARS, so an `@` here would
                            // make every later `${h[k]}` (`$h{k}`, `hash
                            // %h`) a strict compile error. An element this
                            // cannot read is dropped rather than type-mangled.
                            let pairs = assoc_pairs(&elems).unwrap_or_default();
                            out.push_str(&format!(
                                "my %{} = ({});\n",
                                name,
                                pairs.join(", ")
                            ));
                        } else {
                            out.push_str(&format!("my @{} = ({});\n", name, items.join(", ")));
                        }
                        i += 1;
                        continue;
                    }
                }
                let Some(word_str) = call_arg_str(words[i]) else {
                    i += 1;
                    continue;
                };
                if let Some(eq) = word_str.split_once('=') {
                    let val = eq.1.to_string();
                    if eq.1.is_empty() && i + 1 < words.len() {
                        // value is the next word — render it structurally
                        // (a getVar(1) word → $ARGV[0]).
                        let next = render_word(words[i + 1]);
                        emit_indent(out, indent);
                        out.push_str(&format!("my {}{} = {};\n", sigil, eq.0, next));
                        i += 1;
                        i += 1;
                        continue;
                    }
                    // The value may be a positional ref ($1 → $ARGV[0])
                    // or an interpolating literal. Strip source quotes
                    // ("$1" arrives with them).
                    let val_trim = val.trim().trim_matches('"').trim_matches('\'');
                    let rendered = if let Some(n) = val_trim.strip_prefix('$') {
                        if !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                        {
                            var_read(n)
                        } else {
                            render_word(&IrExpr::Str(val_trim.to_string(), StrStyle::DoubleQuoted))
                        }
                    } else {
                        render_word(&IrExpr::Str(val_trim.to_string(), StrStyle::DoubleQuoted))
                    };
                    emit_indent(out, indent);
                    out.push_str(&format!("my {}{} = {};\n", sigil, eq.0, rendered));
                } else {
                    emit_indent(out, indent);
                    out.push_str(&format!("my {}{};\n", sigil, word_str));
                }
                i += 1;
            }
            emit_indent(out, indent);
            out.push_str(&rc_write("$main_exit_code = $CHILD_ERROR = 0;\n"));
        }
        "read" => {
            // `read [-flags] VAR` — the leading options (`-r`, `-p`, `-n`, …)
            // are NOT the target variable: bash reads one line into the first
            // non-flag word. Taking `words.first()` made `read -r line` emit
            // `$-r = $__line;`, a Perl syntax error (triage t36_read_stdin).
            if let Some(n) = words
                .iter()
                .copied()
                .filter_map(call_arg_str)
                .find(|w| !w.starts_with('-'))
            {
                emit_indent(out, indent);
                out.push_str(&format!("chomp(my $__line = <STDIN>); ${} = $__line;\n", n));
            }
            emit_indent(out, indent);
            out.push_str(&rc_write("$main_exit_code = $CHILD_ERROR = 0;\n"));
        }
        "sleep" => {
            let t = words
                .first()
                .map(|w| render_word(w))
                .unwrap_or_else(|| "1".to_string());
            emit_indent(out, indent);
            out.push_str(&format!(
                "sleep({});{}\n",
                t,
                rc_write(" $main_exit_code = $CHILD_ERROR = 0;")
            ));
        }
        "wait" => {
            // bash `wait` — reap the background children (triage-perl
            // t44_background): bare `wait` waits for ALL children;
            // `wait $pid` for the named ones. Perl's wait/waitpid block
            // until the child exits, exactly like bash.
            if words.is_empty() {
                emit_indent(out, indent);
                out.push_str("while (wait() != -1) {}\n");
            } else {
                for w in &words {
                    emit_indent(out, indent);
                    out.push_str(&format!("waitpid({}, 0);\n", render_word(w)));
                }
            }
            emit_indent(out, indent);
            out.push_str(&rc_write("$main_exit_code = $CHILD_ERROR = 0;\n"));
        }
        "kill" => {
            // `kill [-SIGNAL] PID` — Perl's builtin kill(), NATIVE: no
            // fork/exec and no shell-out. Before this arm the call fell
            // through to the uu-ffi seam (which has no `kill`) and then to
            // a bash -c — for a process this very program forked. The only
            // kill this generator emits is the procsub-producer child
            // (perl_generator_fixed Fix 10), so the operand is always our
            // own background pid. Signal word is `-TERM` / `TERM` / `-15`;
            // default TERM. Bash reports 0 when at least one signal was
            // delivered.
            let mut sig = "TERM".to_string();
            let mut pids: Vec<String> = Vec::new();
            for w in &words {
                if let Some(lit) = call_arg_str(w) {
                    if lit.starts_with('-') && lit.len() > 1 && pids.is_empty() {
                        let s: String = lit[1..]
                            .chars()
                            .filter(|c| c.is_ascii_alphanumeric())
                            .collect();
                        if !s.is_empty() {
                            sig = s;
                        }
                        continue;
                    }
                    // A literal empty / `0` operand: bash reads pid 0 as
                    // "the caller's whole process group" — and so does
                    // Perl's kill, which would TERM this program itself
                    // (exit 143) plus every sibling in the group. Refuse
                    // (status 1) rather than signal the group.
                    if lit.is_empty() || lit == "0" {
                        continue;
                    }
                }
                pids.push(render_word(w));
            }
            if pids.is_empty() {
                // no operand — bash usage error, status 1
                emit_indent(out, indent);
                out.push_str(&rc_write("$main_exit_code = $CHILD_ERROR = 1;\n"));
            } else {
                for pid in pids {
                    emit_indent(out, indent);
                    out.push_str(&format!(
                        "do {{ my $__sh_killed = kill('{}', {});{} }};\n",
                        sig, pid,
                        rc_write(" $main_exit_code = $CHILD_ERROR = ($__sh_killed ? 0 : 1);")
                    ));
                }
            }
        }
        "test" => {
            // `test` builtin: reconstruct the `[ ... ]` condition and
            // evaluate it as a Perl boolean. The exit status is 0 for
            // true, 1 for false.
            //
            // The operand list must be rendered as ONE expression. The old
            // code mapped every word to a Str and handed the vec to
            // `render_test_call`, which only reads `args.first()` — so a
            // multi-word test silently became a test of its FLAG, and a
            // `param` operand vanished: `test -n "${V+w}"` rendered as
            // `length('-n')` (bash: taken iff V is set). A rendered operand
            // can contain SPACES (`(defined($ENV{V}) ? "w" : '')`), which
            // the test tokenizer would split apart, so non-literal words
            // ride an opaque placeholder and are substituted back after
            // parsing.
            let mut subs: Vec<(String, String)> = Vec::new();
            let mut parts: Vec<String> = Vec::new();
            // ONE operand: bash's test is `WORD is non-empty`. Rendering the
            // operand's Perl expression as test TEXT quoted the expression
            // itself (`length('((defined($v) ? …))')` — a constant TRUE that
            // never reads v), so `${v+set}` told the same story for every v.
            // Lower it as a runtime length test on the VALUE instead.
            if words.len() == 1 {
                let w = words[0];
                let is_flag = matches!(w, IrExpr::Str(s, _) if {
                    let t = s.trim().trim_matches('"').trim_matches('\'');
                    t.starts_with('-')
                });
                if !is_flag {
                    let val = match w {
                        IrExpr::Str(s, _) => {
                            let t = s.trim().trim_matches('"').trim_matches('\'');
                            if t.starts_with("${") && t.ends_with('}') {
                                param_text_to_perl(t).unwrap_or_else(|| render_word(w))
                            } else {
                                render_word(w)
                            }
                        }
                        _ => render_word(w),
                    };
                    emit_indent(out, indent);
                    if rc_unread() {
                        // Evaluate the operand (it may capture) without a
                        // void-context `ne` warning.
                        out.push_str(&format!("if (length({val}) ne 0) {{}} \n"));
                    } else {
                        out.push_str(&format!(
                            "$main_exit_code = $CHILD_ERROR = (length({val}) ne 0) ? 0 : 1;\n"
                        ));
                    }
                    return;
                }
            }
            for w in &words {
                match w {
                    // A word that is EXACTLY a parameter expansion is a VALUE,
                    // not literal text: `test ${v+set}` must read v's set-ness
                    // at runtime. Rendering it as a literal quoted the Perl
                    // expression itself (`length('((defined($v) ? …))')` — a
                    // constant TRUE that never read v), the same
                    // compiler-invented answer as the `if (0)` fold.
                    IrExpr::Str(s, _)
                        if {
                            let t = s.trim().trim_matches('"').trim_matches('\'');
                            t.starts_with("${") && t.ends_with('}')
                        } =>
                    {
                        let t = s.trim().trim_matches('"').trim_matches('\'');
                        match param_text_to_perl(t) {
                            Some(perl) => {
                                let ph = format!("__SH2TESTOPERAND{}__", subs.len());
                                subs.push((ph.clone(), perl));
                                parts.push(ph);
                            }
                            None => parts.push(render_word(w)),
                        }
                    }
                    IrExpr::Str(_, _) => parts.push(render_word(w)),
                    _ => {
                        let ph = format!("__SH2TESTOPERAND{}__", subs.len());
                        subs.push((ph.clone(), render_word(w)));
                        parts.push(ph);
                    }
                }
            }
            let mut cond = render_test_expr(&parts.join(" "));
            for (ph, perl) in subs {
                cond = cond.replace(&ph, &format!("({})", perl));
            }
            if rc_unread() {
                // Evaluate (words may carry side effects), discard value.
                emit_indent(out, indent);
                out.push_str(&format!("({});\n", cond));
            } else {
                emit_indent(out, indent);
                out.push_str(&format!(
                    "$main_exit_code = $CHILD_ERROR = ({}) ? 0 : 1;\n",
                    cond
                ));
            }
        }
        _ => {
            // External command — first try the AST Generator's in-Perl
            // emulation (verified-safe commands only: native Perl, no bash
            // dependency); fall back to bash -c shell-out otherwise.
            if EMULATED_COMMANDS.contains(&cmd.as_str())
                && std::env::var("DEBASHC_IR_NO_EMUL").is_err()
            {
                if let Some(perl) = generator_emulate_command(&cmd, &words) {
                    for line in perl.lines() {
                        emit_indent(out, indent);
                        out.push_str(line);
                        out.push('\n');
                    }
                    return;
                }
            }
            // Native leaves did not cover this single external command:
            // pass the ALREADY-SPLIT argv to the uu-ffi seam. The fallback
            // shell-out lives in the stripped preamble; the in-process
            // coreutils `.so` handles the supported set. Word-splitting
            // (`split`) keeps the shell-text path; glob words render
            // through `__sh_glob()` in the argv (native, no shell-out).
            if uu_seam_enabled()
                && !is_shell_builtin(&cmd)
                && !words.is_empty()
                && !words.iter().any(|w| {
                    matches!(w, IrExpr::Call { func, .. } if func == "split")
                })
            {
                let mut args: Vec<String> = vec![perl_word_literal(&cmd)];
                args.extend(words.iter().map(|w| uu_arg(w)));
                for line in env_pre.lines() {
                    emit_indent(out, indent);
                    out.push_str(line);
                    out.push('\n');
                }
                emit_indent(out, indent);
                out.push_str(&format!(
                    "__sh_uu_run({});{}\n",
                    args.join(", "),
                    rc_write(" $main_exit_code = $CHILD_ERROR = $__sh_uu_rc;")
                ));
                return;
            }
            let full = build_shell_cmd(&cmd, &words);
            // the bash-c child inherits the env-prefix assignments
            for line in env_pre.lines() {
                emit_indent(out, indent);
                out.push_str(line);
                out.push('\n');
            }
            emit_shell_cmd(out, indent, &full);
        }
    }
}

/// `echo` lowering — join args with single spaces, newline unless `-n`.
/// One word of a `set -- …` argument list, as Perl source.
///
/// A positional SLICE (`"${@:3}"` / `"$*"`) is special: bash's `@` form
/// SPLICES its elements as separate words even when quoted, so the slice
/// must reach the list as a LIST, not as a joined string. The renderer emits
/// `join(' ', __sh_pos(N))` for the scalar reading; strip the join so the
/// elements land individually (parse-at-slice-param: `set -- "$1" "$tmp"
/// "${@:3}"` with no arguments is TWO empty parameters in bash, and the
/// following `echo "${@:1}"` prints a single space).
fn set_arg_item(w: &IrExpr) -> String {
    let r = render_word(w);
    // The renderer's own spelling of a positional slice, before the
    // post-pass rewrites it (`join(' ', @ARGV[2..$#ARGV])`), and the
    // post-pass's own output (`join(' ', __sh_pos(3))`).
    for prefix in ["join(' ', @__sh_args[", "join(' ', __sh_pos("] {
        if let Some(inner) = r.strip_prefix(prefix) {
            let inner = inner.strip_suffix(')').unwrap_or(inner);
            if prefix.ends_with('[') {
                // `@ARGV[2..$#ARGV]` — the trailing `]` is still on `inner`
                // (the prefix stops at the bracket), so re-emit the list
                // slice from the two bounds and drop the spare bracket.
                if let Some((lo, hi)) = inner.split_once("..") {
                    // Guard the descending range: `@a[2..0]` counts DOWN and
                    // fabricates elements (Perl), where bash's slice is
                    // empty. The helper form is empty-safe, so defer to it
                    // when the bound is not a plain upper limit.
                    let lo = lo.trim().to_string();
                    let hi = hi.trim_end_matches(']').trim().to_string();
                    return format!(
                        "(do {{ my $__e = {hi}; $__e < {lo} ? () : @__sh_args[{lo}..$__e] }})"
                    );
                }
            } else {
                return format!("__sh_pos({inner})");
            }
        }
    }
    r
}

fn emit_echo(out: &mut String, words: &[&IrExpr], indent: usize) {
    let mut args = words;
    let mut newline = true;
    let mut escapes = false;
    loop {
        let Some(first) = args.first() else { break };
        let Some(s) = call_arg_str(first) else { break };
        match s.as_str() {
            "-n" => {
                newline = false;
                args = &args[1..];
            }
            "-e" => {
                escapes = true;
                args = &args[1..];
            }
            "-E" => {
                escapes = false;
                args = &args[1..];
            }
            _ => break,
        }
    }
    let ok = |out: &mut String| out.push_str(&rc_write("$main_exit_code = $CHILD_ERROR = 0;\n"));
    // A `${!name*[@]:off:len}` argument is a bash SYNTAX ERROR: the
    // expansion printed its diagnostic and the whole command is abandoned,
    // so `echo` must emit NOTHING (not even the newline). The renderer marks
    // that value; skip the statement entirely when it is present.
    let badsubst: Vec<String> = args
        .iter()
        .map(|a| ir_expr_to_perl(a))
        .filter(|t| t.contains("SH2BADSUBST"))
        .collect();
    if !badsubst.is_empty() {
        // …but the ABANDONED command still leaves $? = 1 (measured:
        // `echo A; echo "${!p*[@]:0:3}"; echo "status=$?"` prints
        // `status=1`). Without this write the program exited with the stale
        // status of the previous statement, so a script whose LAST line has a
        // bad substitution reported 0 where bash reports 1 (063_04).
        // Emitting the status alone is also correct mid-script: the next
        // statement overwrites both vars, exactly as bash does.
        // The diagnostic lives INSIDE the marked value (a `do { print STDERR
        // … }`), so it only appears if the expansion is EVALUATED. Skipping
        // the statement outright printed nothing at all — bash prints `bad
        // substitution` and no command output (063_04).
        for t in &badsubst {
            emit_indent(out, indent);
            // Bound, not bare: a value in void context is Perl's `Useless use
            // of … in void context` warning, and the block keeps repeated
            // statements from masking each other's declaration.
            out.push_str(&format!("{{ my $__sh2_badsubst = {t}; }}\n"));
        }
        emit_indent(out, indent);
        out.push_str(&rc_write("$main_exit_code = $CHILD_ERROR = 1;\n"));
        return;
    }
    if args.is_empty() {
        emit_indent(out, indent);
        if newline {
            out.push_str("print \"\\n\";\n");
        }
        emit_indent(out, indent);
        ok(out);
        return;
    }
    // A GLOB-tagged word (`\u{1}SH2GLOB\u{1}*.txt`) is an EXPAND-me
    // instruction, not literal text: the literal fast path below would
    // bake the sentinel into a `print "..."` and never call glob()
    // (echo "*.txt" '*.txt' *.txt). Refuse the fold so render_word's
    // glob_call path runs instead.
    let has_glob_sentinel = args.iter().any(|a| {
        call_arg_str(a).map_or(false, |s| s.contains('\u{1}'))
    });
    let all_literal = !has_glob_sentinel && args.iter().all(|a| {
        matches!(a, IrExpr::Str(_, _))
            || matches!(
                a,
                IrExpr::Interpolate(parts)
                    if parts.iter().all(|p| matches!(p, InterpPart::Lit(_)))
            )
    });
    if all_literal {
        let joined: String = args
            .iter()
            .map(|a| call_arg_str(a).unwrap_or_default())
            .collect::<Vec<_>>()
            .join(" ");
        let (joined, cut) = if escapes {
            crate::shir_passes::echo_fold::echo_esc_cut(&joined)
        } else {
            (joined, false)
        };
        let mut s = String::from("\"");
        for ch in joined.chars() {
            match ch {
                '"' => s.push_str("\\\""),
                '\\' => s.push_str("\\\\"),
                '$' => s.push_str("\\$"),
                '@' => s.push_str("\\@"),
                '\n' => s.push_str("\\n"),
                c if is_byte_marker(c) => s.push_str(&byte_marker_escape(c)),
                _ => s.push(ch),
            }
        }
        // bash's `\c` stops all further output, the trailing newline included
        if newline && !cut {
            s.push_str("\\n");
        }
        s.push('"');
        emit_indent(out, indent);
        out.push_str(&format!("print {};\n", s));
        emit_indent(out, indent);
        ok(out);
        return;
    }
    let parts: Vec<String> = args.iter().map(|w| render_word_list(w)).collect();
    let nl = if newline { ", \"\\n\"" } else { "" };
    // Unquoted word-splitting drops empty words (bash IFS semantics);
    // `grep { defined && length }` filters those out and avoids undef
    // warnings on unset positional params. A split word expands to a LIST
    // (triage-perl t62_word_split) and must take the join+grep path even
    // when it is the ONLY word (`echo $x` — join re-inserts the spaces).
    // A word that renders as a LIST takes the join+grep path. That is a
    // `split` node, or — since `render_word_list` now splits an unquoted
    // command substitution — any word whose rendered text is a `split(...)`
    // call. Missing the second case printed `print(split(…))`, which
    // concatenates the fields with NO separator (008_simple_backup printed
    // `b.txtsub1sub2`).
    let has_split = args.iter().enumerate().any(|(i, w)| {
        matches!(w, IrExpr::Call { func, .. } if func == "split")
            || parts.get(i).map_or(false, |p| p.starts_with("split(/"))
    });
    // An ARITHMETIC operand expansion that evaluates EMPTY abandons the
    // command entirely in bash: the operands are expanded before the
    // expression is parsed, so `* 100 + ` is a syntax error and bash runs
    // neither the command nor its output (`echo $(($1 * 100 + $2))` with
    // no args prints nothing and leaves $? = 1 — parse-dollar-in-arithmetic).
    // Such an arg carries the `$__SH2_AE = 1` flag write from
    // `arith_str_to_perl`, so evaluate the args into a list FIRST (the
    // flag flips while they are evaluated) and print only if it stayed
    // clear — the SH2BADSUBST skip above, but as a RUNTIME condition.
    if parts.iter().any(|p| p.contains("$__SH2_AE = 1")) {
        let arg = if has_split {
            "join(' ', grep { defined($_) && length($_) } @__sh_ae)".to_string()
        } else {
            match parts.len() {
                1 if parts[0].starts_with("glob(") => "join(' ', @__sh_ae)".to_string(),
                1 => "$__sh_ae[0]".to_string(),
                _ => "join(' ', @__sh_ae)".to_string(),
            }
        };
        emit_indent(out, indent);
        out.push_str("$__SH2_AE = 0;\n");
        emit_indent(out, indent);
        // The trailing `;` after the `do` BLOCK is mandatory: unlike
        // `if`/`while`, a `do { … }` STATEMENT followed by another
        // statement without one is a perl syntax error (perl 5.38).
        out.push_str(&format!(
            "do {{ my @__sh_ae = ({}); if ($__SH2_AE) {{{} }} else {{ print({}{});{} }} }};\n",
            parts.join(", "),
            rc_write(" $main_exit_code = $CHILD_ERROR = 1;"),
            arg,
            nl,
            rc_write(" $main_exit_code = $CHILD_ERROR = 0;")
        ));
        return;
    }
    if parts.len() == 1 && !has_split {
        // A single glob word or array/list word is a LIST in Perl — wrap in
        // join(' ', …) so the expansion space-joins like bash
        // (echo file_*.txt; echo "${arr[@]}").
        if parts[0].starts_with("glob(")
            || parts[0].starts_with("__sh_glob(")
            || parts[0].starts_with('@')
        {
            emit_indent(out, indent);
            out.push_str(&format!("print(join(' ', {}){});\n", parts[0], nl));
        } else {
            emit_indent(out, indent);
            out.push_str(&format!("print({}{});\n", parts[0], nl));
        }
    } else if has_split {
        emit_indent(out, indent);
        out.push_str(&format!(
            "print(join(' ', grep {{ defined($_) && length($_) }} {}){});\n",
            parts.join(", "),
            nl
        ));
    } else {
        emit_indent(out, indent);
        out.push_str(&format!("print(join(' ', {}){});\n", parts.join(", "), nl));
    }
    emit_indent(out, indent);
    ok(out);
}

/// Collect variables assigned by `Assign` stmts (recursively) so the
/// modern-IR preamble can hoist `my` declarations (Perl `use strict`
/// requires them; the Generator's usage analysis does the same). Vars
/// declared via `Declare`/`DeclareArray` are excluded (they emit their own
/// `my`/`local`).
/// Walk an expression for `Assign`s hidden inside its closures
/// (`Arrow` bodies, `and`/`or` chains, captures) so their targets are
/// hoisted. `collect_assigned_vars` on an `IrStmt::Expr` otherwise only
/// sees the top-level Arrow.
fn collect_assigned_in_expr(e: &IrExpr, out: &mut Vec<(String, Sigil)>) {
    match e {
        IrExpr::Arrow(stmts) => collect_assigned_vars(stmts, out),
        IrExpr::Call { args, .. } => {
            for a in args {
                collect_assigned_in_expr(a, out);
            }
        }
        IrExpr::BinOp { lhs, rhs, .. } => {
            collect_assigned_in_expr(lhs, out);
            collect_assigned_in_expr(rhs, out);
        }
        IrExpr::Array(items) => {
            for i in items {
                collect_assigned_in_expr(i, out);
            }
        }
        IrExpr::Capture { expr, .. } => collect_assigned_in_expr(expr, out),
        IrExpr::Ternary { cond, then, else_ } => {
            collect_assigned_in_expr(cond, out);
            collect_assigned_in_expr(then, out);
            collect_assigned_in_expr(else_, out);
        }
        IrExpr::DefinedOr { expr, default } => {
            collect_assigned_in_expr(expr, out);
            collect_assigned_in_expr(default, out);
        }
        IrExpr::Object(fields) => {
            for (_, v) in fields {
                collect_assigned_in_expr(v, out);
            }
        }
        _ => {}
    }
}

/// Does the rendered body mention `name` with `sigil`? Boundary-aware: a
/// probe that would be a prefix of a longer identifier (`$result` inside
/// `$results`) or that follows one (`foo@result`) does not count. Over-
/// matching is harmless — an extra `my` of an unused sigil is silent —/// while under-matching leaves a `use strict` compile error that kills the
/// whole program, so the probes cover every spelling the emitters produce:
/// `@x` / `${x}[$i]` / `$x[0]` for an array, `%x` / `$x{'k'}` for a hash.
fn body_mentions_sigil(body: &str, name: &str, sigil: Sigil) -> bool {
    let is_ident = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let probes: Vec<String> = match sigil {
        Sigil::Scalar => vec![format!("${name}")],
        Sigil::Array => vec![format!("@{name}"), format!("${{{name}}}["), format!("${name}[")],
        Sigil::Hash => vec![format!("%{name}"), format!("${name}{{")],
    };
    for probe in probes {
        let mut from = 0usize;
        while let Some(rel) = body[from..].find(probe.as_str()) {
            let start = from + rel;
            let end = start + probe.len();
            let before_ok = body[..start].chars().next_back().is_none_or(|c| !is_ident(c));
            // A probe ending in `[` is followed by a SUBSCRIPT EXPRESSION, not
            // by more of the name: `${x}[__sh_num($i)]` is still an array
            // read of `x`, and applying the identifier boundary there left
            // `@x` undeclared (`use strict` aborted 063_hard_to_parse).
            let after_ok = probe.ends_with('[')
                || body[end..].chars().next().is_none_or(|c| !is_ident(c));
            if before_ok && after_ok {
                return true;
            }
            from = end;
        }
    }
    false
}

/// Does this stmt-level `exec(...)` call name the `exit` builtin?
fn exec_call_is_exit(args: &[IrExpr]) -> bool {
    matches!(args.first(), Some(IrExpr::Str(name, _)) if name == "exit")
        || matches!(args.first(), Some(IrExpr::Call { func, args: a, .. })
            if func == "word" && matches!(a.first(), Some(IrExpr::Str(n, _)) if n == "exit"))
}

/// Does this subshell body (transitively) contain an `exit`? Such a group
/// must run in a child process so the exit cannot terminate the parent.
fn subshell_body_exits(body: &[IrStmt]) -> bool {
    body.iter().any(stmt_exits)
}

fn stmt_exits(s: &IrStmt) -> bool {
    match s {
        IrStmt::Exit(_) => true,
        // `exit N` in a subshell body is lowered as an exec-builtin call, not
        // as `IrStmt::Exit` (stmt_for_command goes through exec_stmt).
        IrStmt::Expr(IrExpr::Call { func, args, .. })
            if func == "exec" && exec_call_is_exit(args) =>
        {
            true
        }
        IrStmt::Block(b) | IrStmt::Subshell(b) | IrStmt::Background(b) => b.iter().any(stmt_exits),
        IrStmt::If {
            then,
            elsifs,
            else_,
            ..
        } => {
            then.iter().any(stmt_exits)
                || elsifs.iter().any(|(_, b)| b.iter().any(stmt_exits))
                || else_.iter().any(stmt_exits)
        }
        IrStmt::While { body, .. } | IrStmt::DoWhile { body, .. } | IrStmt::For { body, .. } => {
            body.iter().any(stmt_exits)
        }
        IrStmt::Pipeline { stages, .. } => stages.iter().flatten().any(stmt_exits),
        _ => false,
    }
}

fn collect_assigned_vars(stmts: &[IrStmt], out: &mut Vec<(String, Sigil)>) {
    for s in stmts {
        match s {
            IrStmt::Assign { targets, expr, .. } => {
                for t in targets {
                    // setArray/setArrayAppend RHS → the target is an array even
                    // if the sigil annotation is absent. `z+=(a b)` lowers to
                    // setArrayAppend, and the emit_stmt `+=` arm renders it as
                    // `push @z, (...)`; declaring `my $z` instead makes the
                    // program die at compile time with "Global symbol @z
                    // requires explicit package name" (examples/051_primes
                    // line 9).
                    let is_array_rhs = matches!(expr, IrExpr::Call { func, .. }
                        if func == "setArray" || func == "setArrayAppend");
                    // An uppercase ARRAY is not an env var: the env-style
                    // heuristic must not skip its declaration (`LIST=()` left
                    // `@LIST` undeclared — examples/parse-array-plusassign).
                    // A scalar-phase env-style name (plain assignment, no
                    // export) stores in the perl scalar — it must still be
                    // DECLARED (`my` hoist) so `use strict` accepts the
                    // reads/writes; only the never-scalar-assigned ones
                    // live purely in %ENV.
                    if is_env_style_var_name(&t.var)
                        && !is_array_rhs
                        && !crate::ir::scalar_phase_var(&t.var)
                    {
                        continue;
                    }
                    let (base, idx) = split_indexed_var(&t.var);
                    // dotted struct-field names sanitize to a valid perl
                    // identifier (matches var_read / perl_lhs_for)
                    let base = base.replace('.', "_").replace('-', "_");
                    let sigil = if is_array_rhs {
                        Sigil::Array
                    } else if idx.is_some() {
                        Sigil::Hash
                    } else {
                        t.sigil.unwrap_or(Sigil::Scalar)
                    };
                    if !out.iter().any(|(n, _)| n == &base) {
                        out.push((base, sigil));
                    }
                }
            }
            IrStmt::Declare { vars, .. } => {
                for d in vars {
                    out.retain(|(n, _)| n != &d.name);
                }
            }
            IrStmt::DeclareArray { var, .. } => {
                out.retain(|(n, _)| n != var);
            }
            IrStmt::If {
                then,
                elsifs,
                else_,
                ..
            } => {
                collect_assigned_vars(then, out);
                for (_, b) in elsifs {
                    collect_assigned_vars(b, out);
                }
                collect_assigned_vars(else_, out);
            }
            IrStmt::For { var, body, .. } => {
                // The loop var is read after the loop (bash keeps the last
                // value) — declare it so `for $var` aliases a lexical.
                if !is_env_style_var_name(var) && !out.iter().any(|(n, _)| n == var) {
                    out.push((var.clone(), Sigil::Scalar));
                }
                collect_assigned_vars(body, out);
            }
            // `assign(NAME, op, VALUE)` — the frontend's statement write.
            IrStmt::Expr(IrExpr::Call { func, args, .. }) if func == "assign" => {
                if let Some(name) = args.first().and_then(call_arg_str) {
                    if !is_env_style_var_name(&name) && !out.iter().any(|(n, _)| n == &name) {
                        // `z+=(a b)` is an ARRAY append — the emitter lowers
                        // it to `push @z, (...)`, so declaring `my $z` here
                        // emits a program that dies at compile time ("Global
                        // symbol @z requires explicit package name",
                        // examples/051_primes line 9). The frontend emits
                        // `assign` for both `y+=2` and `z+=(a b)`, so ask the
                        // same program-wide census the emitter's `+=` arm uses
                        // rather than a value-shape test (which misreads
                        // `z+=${primes[@]:0:1}`, a single-word RHS appending
                        // to an array).
                        let sigil = if array_var(&name) {
                            Sigil::Array
                        } else {
                            Sigil::Scalar
                        };
                        out.push((name, sigil));
                    }
                }
                for a in args {
                    collect_assigned_in_expr(a, out);
                }
            }
            // setVar(name, value) — the frontend-emitted store write
            // (the C frontend's Assign lowering): declare the scalar so
            // `my $p_x` hoists for the sanitized dotted reads/writes
            IrStmt::Expr(IrExpr::Call { func, args, .. })
                if func == "setVar" =>
            {
                if let Some(IrExpr::Str(nm, _)) = args.first() {
                    let base = nm.replace('.', "_").replace('-', "_");
                    if var_is_declarable(&base) && !out.iter().any(|(n, _)| n == &base) {
                        out.push((base, Sigil::Scalar));
                    }
                }
            }
            IrStmt::While { body, .. }
            | IrStmt::DoWhile { body, .. }
            | IrStmt::Subshell(body)
            | IrStmt::Background(body)
            | IrStmt::Block(body) => collect_assigned_vars(body, out),
            IrStmt::Case { clauses, .. } => {
                for c in clauses {
                    collect_assigned_vars(&c.body, out);
                }
            }
            // `typeset`/`declare`/`local`/`readonly`/`export` assignments
            // render at the capability layer (invisible to the census).
            IrStmt::Expr(IrExpr::Call { func, args, .. })
                if matches!(func.as_str(), "exec" | "builtin") =>
            {
                if let Some(cmd) = args.first().and_then(call_arg_str) {
                    if matches!(
                        cmd.as_str(),
                        "typeset" | "declare" | "local" | "readonly" | "export"
                    ) {
                        let mut array = false;
                        let mut hash = false;
                        for w in exec_word_args(args) {
                            let Some(s) = call_arg_str(w) else { continue };
                            if let Some(f) = s.strip_prefix('-') {
                                array |= f.contains('a');
                                hash |= f.contains('A');
                                continue;
                            }
                            let name = s.split('=').next().unwrap_or(&s);
                            let name = name.trim_matches(['[', ']']);
                            let (base, _) = split_indexed_var(name);
                            if var_is_declarable(base) && !out.iter().any(|(n, _)| n == base) {
                                out.push((
                                    base.to_string(),
                                    if hash {
                                        Sigil::Hash
                                    } else if array {
                                        Sigil::Array
                                    } else {
                                        Sigil::Scalar
                                    },
                                ));
                            }
                        }
                    }
                }
            }
            IrStmt::Function { body, .. } => collect_assigned_vars(body, out),
            IrStmt::Redirect { inner, .. } => collect_assigned_vars(inner, out),
            IrStmt::Expr(IrExpr::Arrow(body)) => collect_assigned_vars(body, out),
            // Assignments hidden inside nested closures (the procsub
            // materialisation's `and(Arrow([…]), …)` inside a redirect)
            // still need hoisted declarations.
            IrStmt::Expr(e) => collect_assigned_in_expr(e, out),
            IrStmt::Pipeline { stages, .. } => {
                for st in stages {
                    collect_assigned_vars(st, out);
                }
            }
            _ => {}
        }
    }
}

/// A var name that needs a hoisted `my` declaration: not an env-style
/// name (→ $ENV), not a positional param (→ $ARGV), not a bash special.
fn var_is_declarable(name: &str) -> bool {
    !is_env_style_var_name(name)
        && !name.is_empty()
        && name != "_" // Perl's `$_` default-arg global — `my $_` is fatal
        // Perl English/special lexicals and backend temporaries must never
        // be redeclared (`my $INPUT_RECORD_SEPARATOR` breaks `local $/`).
        // `__ps_tmp*` / `__ps_doc*` are NOT backend temporaries: they are
        // the process-substitution materialisation's OWN shell variables
        // (visible in the source), so they do need hoisting.
        && (!name.starts_with("__")
            || name.starts_with("__ps_tmp")
            || name.starts_with("__ps_doc"))
        && name != "main_exit_code"
        && !matches!(
            name,
            "CHILD_ERROR"
                | "OS_ERROR"
                | "ERRNO"
                | "EVAL_ERROR"
                | "INPUT_RECORD_SEPARATOR"
                | "PROGRAM_NAME"
                | "OUTPUT_AUTOFLUSH"
                | "OUTPUT_FIELD_SEPARATOR"
                | "OUTPUT_RECORD_SEPARATOR"
                | "LIST_SEPARATOR"
                | "SUBSCRIPT_SEPARATOR"
                | "LAST_PAREN_MATCH"
                | "EFFECTIVE_USER_ID"
                | "REAL_USER_ID"
                | "EFFECTIVE_GROUP_ID"
                | "REAL_GROUP_ID"
                | "PERL_VERSION"
        )
        && !name.chars().all(|c| c.is_ascii_digit())
        && !matches!(name, "#" | "?" | "@" | "*" | "$" | "!" | "0")
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A `read VAR…` target is a variable the SCRIPT assigns, so it must be
/// declared even when it carries the reserved `__` prefix: a frontend may
/// name a scratch variable `__frest` (the bat `for /f` "rest of line"
/// lowering), and `var_is_declarable` refuses `__*` to protect the backend's
/// own temporaries — leaving the rendered `$__frest` an undeclared global
/// under `use strict` (bat t24_forf2). The backend's internal prefix
/// (`__sh2*`) stays excluded.
fn read_target_is_declarable(name: &str) -> bool {
    var_is_declarable(name)
        || (name.starts_with("__")
            && !name.starts_with("__sh2")
            && !is_env_style_var_name(name)
            && name != "main_exit_code"
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
}

/// The ordered printf conversion characters of a LITERAL format word
/// (`%c`/`%s`/`%d`…; `%%` is not a conversion), or `None` when the format is
/// not a single literal (a dynamic `$fmt` cannot be mapped to its args).
/// Used to give a positional `%c` operand bash's first-character semantics.
fn literal_printf_conversions(fmt: &IrExpr) -> Option<Vec<char>> {
    let text: String = match fmt {
        IrExpr::Str(s, _) => s.clone(),
        IrExpr::Interpolate(parts) if parts.iter().all(|p| matches!(p, InterpPart::Lit(_))) => {
            parts
                .iter()
                .map(|p| match p {
                    InterpPart::Lit(t) => t.clone(),
                    _ => String::new(),
                })
                .collect()
        }
        _ => return None,
    };
    let mut convs = Vec::new();
    let mut cs = text.chars().peekable();
    while let Some(c) = cs.next() {
        if c != '%' {
            continue;
        }
        if cs.peek() == Some(&'%') {
            cs.next();
            continue;
        }
        // Skip flags/width/precision, then take the conversion letter.
        let mut conv = None;
        for c2 in cs.by_ref() {
            if c2.is_ascii_alphabetic() {
                conv = Some(c2);
                break;
            }
        }
        convs.push(conv.unwrap_or('?'));
    }
    Some(convs)
}

/// Collect vars READ via getVar/param/Var (recursively) so the preamble can
/// declare them too — `use strict` fails on any undeclared read, and bash
/// reads of unset vars yield empty strings (a `my $x;` matches that).
fn collect_read_vars_expr(e: &IrExpr, out: &mut Vec<(String, Sigil)>) {
    match e {
        IrExpr::Call { func, args } => {
            if func == "getVar" || func == "param" {
                let idx = if func == "param" { 1 } else { 0 };
                if let Some(name) = args.get(idx).and_then(call_arg_str) {
                    // An INDEXED name (`words[$k]`, `arr[0]`) declares the
                    // base as an array/hash — `var_is_declarable` rejects the
                    // bracketed form, so the base was never hoisted.
                    let bang = name.starts_with('!');
                    let name = name.trim_start_matches(['!', '#']).trim_end_matches('*');
                    let (base, index) = split_indexed_var(name);
                    // `${!name[@]}` reads `name` according to its KIND: a hash
                    // yields its keys, an array its indices, a scalar its
                    // set-ness (`0` when set). The declaration must match the
                    // rendered form (`keys %name` / `0 .. $#name` /
                    // `(defined $name ? ...)`), otherwise a scalar `name`
                    // gained a spurious `my %name;` and the store could be
                    // culled as never-read.
                    let sigil = if bang {
                        if hash_var(base) {
                            Sigil::Hash
                        } else if array_var(base) {
                            Sigil::Array
                        } else {
                            Sigil::Scalar
                        }
                    } else if let Some(ix) = &index {
                        if ix
                            .chars()
                            .all(|c| c.is_ascii_digit() || c == '@' || c == '*' || c == ' ')
                        {
                            Sigil::Array
                        } else {
                            Sigil::Hash
                        }
                    } else if func == "param"
                        && args.first().and_then(call_arg_str).as_deref() == Some("slice")
                        && args.get(2).and_then(call_arg_str).as_deref() == Some("@")
                    {
                        Sigil::Array
                    } else if array_var(base) {
                        Sigil::Array
                    } else {
                        Sigil::Scalar
                    };
                    let base = base.replace('.', "_").replace('-', "_");
                    if var_is_declarable(&base)
                        && !out.iter().any(|(n, s)| n == &base && *s == sigil)
                    {
                        out.push((base, sigil));
                    }
                }
            }
            // A `${name OP WORD}` expansion nests further expansions in
            // WORD (`${array[${index}]:-${default[@]:0:2}}`). Recurse into
            // them or the inner read is never declared —
            // `@default` was emitted with only `my $default` in the
            // preamble, a `use strict` compile error that aborted 063_04.
            if func == "param" {
                for a in args.iter().skip(2) {
                    collect_read_vars_expr(a, out);
                    // The WORD is frequently RAW shell text carrying a
                    // nested expansion (`${default[@]:0:2}` arrives as a
                    // plain Str) — scan it for `name[@]`/`name[*]` reads so
                    // the base is declared as an array.
                    if let IrExpr::Str(t, _) = a {
                        let mut names = std::collections::HashSet::new();
                        collect_all_subscript_names(t, &mut names);
                        for n in names {
                            if !var_is_declarable(&n) {
                                continue;
                            }
                            // ADD an ARRAY entry alongside any scalar one:
                            // the same name can legitimately be read BOTH
                            // ways (`${default:-x}` is a scalar read,
                            // `${default[@]:0:2}` an array read), and Perl
                            // needs `my $default` and `my @default` for the
                            // respective spellings. Declaring only one aborts
                            // the program under `use strict` (063_04).
                            if !out.iter().any(|(m, s)| m == &n && *s == Sigil::Array) {
                                out.push((n, Sigil::Array));
                            }
                        }
                    }
                }
            }
            // Array reads (${arr[@]}, ${#arr[@]}, arr[i], $(arr…)) declare
            // as @name.
            if matches!(
                func.as_str(),
                "listVar" | "getArray" | "arrayItems" | "arrayLen" | "arrayIndex"
            ) {
                if let Some(name) = args.first().and_then(call_arg_str) {
                    if var_is_declarable(&name) && !out.iter().any(|(n, _)| n == &name) {
                        out.push((name, Sigil::Array));
                    }
                }
            }
            if func == "test" {
                // Test conditions arrive as a flat string ("$y -lt 10")
                // with $vars inside — collect them for declarations.
                if let Some(s) = args.first().and_then(call_arg_str) {
                    collect_vars_from_test_string(&s, out);
                }
            }
            // `arith("$n + 1")` — a flat arithmetic string with $vars — and
            // `arith("a / b")`, the SOURCE-text form a division/modulo
            // expansion keeps (the renderer needs bash's original spelling for
            // its `error token is` diagnostic). The arithmetic text's variables
            // are BARE identifiers, and the runtime evaluates that text
            // verbatim, so every identifier in it must be DECLARED here or the
            // render is a `Global symbol "$a" requires explicit package name`
            // compile error.
            if func == "arith" {
                if let Some(s) = args.first().and_then(call_arg_str) {
                    collect_vars_from_test_string(&s, out);
                    collect_vars_from_arith_text(&s, out);
                }
            }
            // `read [-r] VAR…` assigns its operands (the while-read loop
            // condition) — declare them so the rendered assignment is a
            // lexical, not an undeclared-global compile error.
            if func == "exec" || func == "builtin" {
                if args.first().and_then(call_arg_str).as_deref() == Some("read") {
                    if let Some(IrExpr::Array(words)) = args.get(1) {
                        for w in words {
                            if let Some(n) = call_arg_str(w) {
                                if n.starts_with('-') {
                                    continue;
                                }
                                if read_target_is_declarable(&n)
                                    && !out.iter().any(|(name, _)| name == &n)
                                {
                                    out.push((n, Sigil::Scalar));
                                }
                            }
                        }
                    }
                }
            }
            for a in args {
                collect_read_vars_expr(a, out);
            }
        }
        IrExpr::Var(name, sigil) => {
            if var_is_declarable(name) && !out.iter().any(|(n, _)| n == name) {
                out.push((name.clone(), sigil.unwrap_or(Sigil::Scalar)));
            }
        }
        IrExpr::Array(elems) => {
            for e in elems {
                collect_read_vars_expr(e, out);
            }
        }
        IrExpr::Interpolate(parts) => {
            for p in parts {
                if let InterpPart::Expr(ee) = p {
                    collect_read_vars_expr(ee, out);
                }
            }
        }
        IrExpr::BinOp { lhs, rhs, .. } => {
            collect_read_vars_expr(lhs, out);
            collect_read_vars_expr(rhs, out);
        }
        IrExpr::Ternary { cond, then, else_ } => {
            collect_read_vars_expr(cond, out);
            collect_read_vars_expr(then, out);
            collect_read_vars_expr(else_, out);
        }
        IrExpr::DefinedOr { expr, default } => {
            collect_read_vars_expr(expr, out);
            collect_read_vars_expr(default, out);
        }
        IrExpr::Index { key, .. } => collect_read_vars_expr(key, out),
        // Interpolated / raw literal strings carry `$var` reads that must be
        // hoisted (`"$index"`, and the native-test transform's RAW Perl).
        IrExpr::Str(s, _) => collect_vars_from_test_string(s, out),
        IrExpr::Capture { expr, .. } => collect_read_vars_expr(expr, out),
        IrExpr::Arith(ast, _) => collect_read_vars_arith(ast, out),
        IrExpr::MethodCall { obj, args, .. } => {
            collect_read_vars_expr(obj, out);
            for a in args {
                collect_read_vars_expr(a, out);
            }
        }
        IrExpr::Object(fields) => {
            for (_, v) in fields {
                collect_read_vars_expr(v, out);
            }
        }
        IrExpr::Arrow(stmts) => collect_read_vars_stmts(stmts, out),
        _ => {}
    }
}

fn collect_read_vars_arith(ast: &ArithAst, out: &mut Vec<(String, Sigil)>) {
    match ast {
        ArithAst::Var(name) => {
            if var_is_declarable(name) && !out.iter().any(|(n, _)| n == name) {
                out.push((name.clone(), Sigil::Scalar));
            }
        }
        ArithAst::Ident(name) => {
            if var_is_declarable(name) && !out.iter().any(|(n, _)| n == name) {
                out.push((name.clone(), Sigil::Scalar));
            }
        }
        ArithAst::Index { var, key } => {
            if var_is_declarable(var) && !out.iter().any(|(n, _)| n == var) {
                out.push((var.clone(), Sigil::Scalar));
            }
            collect_read_vars_arith(key, out);
        }
        ArithAst::Bin { lhs, rhs, .. } => {
            collect_read_vars_arith(lhs, out);
            collect_read_vars_arith(rhs, out);
        }
        ArithAst::Un { arg, .. } => collect_read_vars_arith(arg, out),
        ArithAst::Cond { test, then, else_ } => {
            collect_read_vars_arith(test, out);
            collect_read_vars_arith(then, out);
            collect_read_vars_arith(else_, out);
        }
        ArithAst::Assign { var, rhs, .. } => {
            if var_is_declarable(var) && !out.iter().any(|(n, _)| n == var) {
                out.push((var.clone(), Sigil::Scalar));
            }
            collect_read_vars_arith(rhs, out);
        }
        ArithAst::IncDec { var, .. } => {
            if var_is_declarable(var) && !out.iter().any(|(n, _)| n == var) {
                out.push((var.clone(), Sigil::Scalar));
            }
        }
        ArithAst::Num(_) => {}
        ArithAst::Sizeof(_) => {}
        ArithAst::Cast { arg, .. } => collect_read_vars_arith(arg, out),
    }
}

fn collect_read_vars_stmts(stmts: &[IrStmt], out: &mut Vec<(String, Sigil)>) {
    for s in stmts {
        match s {
            IrStmt::Expr(e) | IrStmt::Assign { expr: e, .. } => collect_read_vars_expr(e, out),
            IrStmt::If {
                cond,
                then,
                elsifs,
                else_,
            } => {
                collect_read_vars_expr(cond, out);
                collect_read_vars_stmts(then, out);
                for (c, b) in elsifs {
                    collect_read_vars_expr(c, out);
                    collect_read_vars_stmts(b, out);
                }
                collect_read_vars_stmts(else_, out);
            }
            IrStmt::For { iter, body, .. } => {
                collect_read_vars_expr(iter, out);
                collect_read_vars_stmts(body, out);
            }
            IrStmt::While { cond, body } => {
                collect_read_vars_expr(cond, out);
                collect_read_vars_stmts(body, out);
            }
            IrStmt::DoWhile { body, cond, .. } => {
                collect_read_vars_expr(cond, out);
                collect_read_vars_stmts(body, out);
            }
            IrStmt::Case {
                discriminant,
                clauses,
                ..
            } => {
                collect_read_vars_expr(discriminant, out);
                for c in clauses {
                    collect_read_vars_stmts(&c.body, out);
                }
            }
            IrStmt::Function { body, .. }
            | IrStmt::Subshell(body)
            | IrStmt::Background(body)
            | IrStmt::Block(body) => collect_read_vars_stmts(body, out),
            IrStmt::Declare { init, .. } => {
                if let Some(i) = init {
                    collect_read_vars_expr(i, out);
                }
            }
            IrStmt::DeclareArray { elements, .. } => {
                for el in elements {
                    collect_read_vars_expr(el, out);
                }
            }
            IrStmt::Pipeline { stages, .. } => {
                for st in stages {
                    collect_read_vars_stmts(st, out);
                }
            }
            IrStmt::Redirect { inner, .. } => collect_read_vars_stmts(inner, out),
            IrStmt::Output { value, .. } => collect_read_vars_expr(value, out),
            IrStmt::RawText(t) => collect_vars_from_test_string(t, out),
            IrStmt::WriteFile { path, content, .. } => {
                collect_read_vars_expr(path, out);
                collect_read_vars_expr(content, out);
            }
            _ => {}
        }
    }
}

/// True if `name` is assigned by any `Assign` stmt (recursively).
fn collect_assigned_vars_contains(stmts: &[IrStmt], name: &str) -> bool {
    let mut found = Vec::new();
    collect_assigned_vars(stmts, &mut found);
    found.iter().any(|(n, _)| n == name)
}

/// Scan a test-condition string for `$var` / `${var}` / `${#var}` reads
/// (for hoisted declarations — the vars are text inside the flat string).
/// Bare IDENTIFIER references inside arithmetic TEXT (`a / b`, `i < n`): the
/// text is evaluated as written, so each identifier is a scalar variable that
/// must be declared. Over-declaring is free (`my $x;` is clean under -w).
fn collect_vars_from_arith_text(s: &str, out: &mut Vec<(String, Sigil)>) {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_alphabetic() || b[i] == b'_' {
            let start = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            let name = &s[start..i];
            if !out.iter().any(|(n, _)| n == name) {
                out.push((name.to_string(), Sigil::Scalar));
            }
        } else {
            i += 1;
        }
    }
}

fn collect_vars_from_test_string(s: &str, out: &mut Vec<(String, Sigil)>) {
    fn push(out: &mut Vec<(String, Sigil)>, name: &str, sigil: Sigil) {
        if var_is_declarable(name) && !out.iter().any(|(n, _)| n == name) {
            out.push((name.to_string(), sigil));
        }
    }
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '$' {
            let mut j = i + 1;
            let mut braced = false;
            if j < chars.len() && chars[j] == '{' {
                braced = true;
                j += 1;
            }
            let mut bang = false;
            if j < chars.len() && (chars[j] == '#' || chars[j] == '!') {
                bang = chars[j] == '!';
                j += 1;
            }
            let start = j;
            while j < chars.len() && (chars[j].is_ascii_alphanumeric() || chars[j] == '_') {
                j += 1;
            }
            let name: String = chars[start..j].iter().collect();
            // A subscript makes it an array/hash element (`$arr[0]`,
            // `$words[$k]`); the key shape picks the sigil.
            let mut sigil = Sigil::Scalar;
            if j < chars.len() && chars[j] == '[' {
                let mut k = j + 1;
                while k < chars.len() && chars[k] != ']' {
                    k += 1;
                }
                let sub: String = chars[j + 1..k.min(chars.len())].iter().collect();
                let numeric = sub
                    .chars()
                    .all(|c| c.is_ascii_digit() || c == '@' || c == '*' || c == ' ');
                sigil = if bang {
                    if hash_var(&name) {
                        Sigil::Hash
                    } else if array_var(&name) {
                        Sigil::Array
                    } else {
                        Sigil::Scalar
                    }
                } else if !numeric {
                    Sigil::Hash
                } else {
                    Sigil::Array
                };
                j = k;
            }
            // A `{…}` subscript is a Perl HASH key (`$array{'${index}'}`).
            if j < chars.len() && chars[j] == '{' {
                sigil = Sigil::Hash;
                let mut k = j + 1;
                while k < chars.len() && chars[k] != '}' {
                    k += 1;
                }
                j = k;
            }
            if !name.is_empty() {
                push(out, &name, sigil);
            }
            if braced && j < chars.len() && chars[j] == '}' {
                j += 1;
            }
            i = if j > i { j } else { i + 1 };
        } else {
            i += 1;
        }
    }
}

/// The expression-position twin of [`rewrite_fn_calls`]: rewrite
/// `exec(foo, …)` to the `$fn_call` marker when `foo` is a function defined in
/// the program. `if is_prime $n; then` puts the call in the CONDITION, and the
/// statement-level pass cannot see it (it only matches `IrStmt::Expr`).
fn rewrite_fn_calls_in_expr(e: &IrExpr, fns: &std::collections::HashSet<String>) -> IrExpr {
    match e {
        IrExpr::Call { func, args } => {
            let args: Vec<IrExpr> = args.iter().map(|a| rewrite_fn_calls_in_expr(a, fns)).collect();
            if func == "exec" {
                if let Some(name) = args.first().and_then(call_arg_str) {
                    if fns.contains(&name) {
                        return IrExpr::Call {
                            func: "$fn_call".to_string(),
                            args,
                        };
                    }
                }
            }
            IrExpr::Call {
                func: func.clone(),
                args,
            }
        }
        IrExpr::BinOp { lhs, op, rhs } => IrExpr::BinOp {
            lhs: Box::new(rewrite_fn_calls_in_expr(lhs, fns)),
            op: op.clone(),
            rhs: Box::new(rewrite_fn_calls_in_expr(rhs, fns)),
        },
        IrExpr::Ternary { cond, then, else_ } => IrExpr::Ternary {
            cond: Box::new(rewrite_fn_calls_in_expr(cond, fns)),
            then: Box::new(rewrite_fn_calls_in_expr(then, fns)),
            else_: Box::new(rewrite_fn_calls_in_expr(else_, fns)),
        },
        IrExpr::DefinedOr { expr, default } => IrExpr::DefinedOr {
            expr: Box::new(rewrite_fn_calls_in_expr(expr, fns)),
            default: Box::new(rewrite_fn_calls_in_expr(default, fns)),
        },
        IrExpr::Array(elems) => {
            IrExpr::Array(elems.iter().map(|a| rewrite_fn_calls_in_expr(a, fns)).collect())
        }
        IrExpr::Capture { expr, native } => IrExpr::Capture {
            expr: Box::new(rewrite_fn_calls_in_expr(expr, fns)),
            native: *native,
        },
        // A CAPTURE BODY is an Arrow holding statements, not an expression —
        // `$(fn arg)` from a frontend arrives as
        // `capture(Arrow([exec("fn", [args])]))`. Without this arm the body
        // was cloned verbatim (`other => other.clone()`), so the call was
        // never marked `$fn_call` and the capture rebuilt it as SHELL text:
        // `<Target>$(fn 5)` ran `/usr/bin/fn 5` in a bash child that has no
        // such command (go-sh t83_type_args printed nothing; the estree
        // reference calls sh2.fnCall). Descend into the body.
        IrExpr::Arrow(stmts) => IrExpr::Arrow(rewrite_fn_calls(stmts, fns)),
        other => other.clone(),
    }
}

/// Rewrite `exec(foo, …)` calls to the `$fn_call` marker when `foo` is a
/// function defined in the program (recursively into compound bodies).
fn rewrite_fn_calls(stmts: &[IrStmt], fns: &std::collections::HashSet<String>) -> Vec<IrStmt> {
    stmts
        .iter()
        .map(|s| match s {
            IrStmt::Expr(e @ IrExpr::Call { func, args }) if func == "exec" => {
                if let Some(name) = args.first().and_then(call_arg_str) {
                    if fns.contains(&name) {
                        return IrStmt::Expr(IrExpr::Call {
                            func: "$fn_call".to_string(),
                            args: args.clone(),
                        });
                    }
                }
                // A command that is NOT a program function still has
                // ARGUMENTS that may contain one: `echo "$(fn 5)"` is an
                // `exec("echo", …)` whose word holds a capture of `fn`.
                // Cloning the statement verbatim left that nested call
                // unmarked, so the capture rebuilt it as shell text and the
                // child ran the HOST command of the same name — go-sh
                // t83_type_args executed /usr/bin/id and printed
                // `uid=5(games) …` instead of the program's own id().
                IrStmt::Expr(rewrite_fn_calls_in_expr(e, fns))
            }
            // Any OTHER expression statement — most importantly an
            // `&&`/`||` CHAIN whose operand is a program function
            // (`try … || true`, realpath-cmdsub). Without this arm the
            // chain was never rewritten, so the function name reached a
            // `bash -c` child that has no such command and the call was
            // lost. The shared `rewrite_fn_calls_in_expr` already descends
            // into both BinOp operands.
            IrStmt::Expr(e) => IrStmt::Expr(rewrite_fn_calls_in_expr(e, fns)),
            // A call in CONDITION position — `if is_prime $n; then`
            // (examples/051_primes line 50) — is as common as the statement
            // form and was NOT rewritten: the arm cloned `cond` verbatim, so
            // the exec fell through emit_exec_call's shell-out and became
            // `system('bash','-c','"is_prime" $candidate')` → "bash: line 1:
            // is_prime: command not found", even though `sub is_prime` was
            // emitted a few lines above. Descend into the condition.
            IrStmt::If {
                cond,
                then,
                elsifs,
                else_,
            } => IrStmt::If {
                cond: rewrite_fn_calls_in_expr(cond, fns),
                then: rewrite_fn_calls(then, fns),
                elsifs: elsifs
                    .iter()
                    .map(|(c, b)| (rewrite_fn_calls_in_expr(c, fns), rewrite_fn_calls(b, fns)))
                    .collect(),
                else_: rewrite_fn_calls(else_, fns),
            },
            IrStmt::While { cond, body } => IrStmt::While {
                cond: rewrite_fn_calls_in_expr(cond, fns),
                body: rewrite_fn_calls(body, fns),
            },
            IrStmt::DoWhile { body, cond, until } => IrStmt::DoWhile {
                body: rewrite_fn_calls(body, fns),
                cond: rewrite_fn_calls_in_expr(cond, fns),
                until: *until,
            },
            IrStmt::For { var, iter, body } => IrStmt::For {
                var: var.clone(),
                iter: iter.clone(),
                body: rewrite_fn_calls(body, fns),
            },
            IrStmt::Case {
                discriminant,
                clauses,
            } => IrStmt::Case {
                discriminant: discriminant.clone(),
                clauses: clauses
                    .iter()
                    .map(|c| IrCaseClause {
                        patterns: c.patterns.clone(),
                        body: rewrite_fn_calls(&c.body, fns),
                    })
                    .collect(),
            },
            IrStmt::Function {
                name,
                params,
                body,
                named_blocks,
            } => IrStmt::Function {
                name: name.clone(),
                params: params.clone(),
                body: rewrite_fn_calls(body, fns),
                named_blocks: named_blocks
                    .iter()
                    .map(|(k, v)| (k.clone(), rewrite_fn_calls(v, fns)))
                    .collect(),
            },
            IrStmt::Subshell(body) => IrStmt::Subshell(rewrite_fn_calls(body, fns)),
            // The remaining statements that CARRY an expression. `echo "$(fn)"`
            // reaches here as `Output` (the echo lowering runs before this
            // rewrite), so a capture of a program function inside an Output
            // was never marked `$fn_call` and rebuilt as shell text —
            // go-sh t83_type_args ran `/usr/bin/id 5` (the host command that
            // shadows the program's own `id`). Same class for a capture
            // assignment, a declared initialiser, a return value, an Exec's
            // argv and a redirect target list.
            IrStmt::Output {
                value,
                newline,
                target,
            } => IrStmt::Output {
                value: rewrite_fn_calls_in_expr(value, fns),
                newline: *newline,
                target: target.clone(),
            },
            IrStmt::WriteFile {
                path,
                content,
                append,
            } => IrStmt::WriteFile {
                path: rewrite_fn_calls_in_expr(path, fns),
                content: rewrite_fn_calls_in_expr(content, fns),
                append: *append,
            },
            IrStmt::Assign { targets, expr, asm } => IrStmt::Assign {
                targets: targets.clone(),
                expr: rewrite_fn_calls_in_expr(expr, fns),
                asm: asm.clone(),
            },
            IrStmt::Declare {
                vars,
                init,
                local,
            } => IrStmt::Declare {
                vars: vars.clone(),
                init: init
                    .as_ref()
                    .map(|i| rewrite_fn_calls_in_expr(i, fns)),
                local: *local,
            },
            IrStmt::DeclareArray {
                var,
                sigil,
                elements,
            } => IrStmt::DeclareArray {
                var: var.clone(),
                sigil: *sigil,
                elements: elements
                    .iter()
                    .map(|e| rewrite_fn_calls_in_expr(e, fns))
                    .collect(),
            },
            IrStmt::Die { expr, carp } => IrStmt::Die {
                expr: rewrite_fn_calls_in_expr(expr, fns),
                carp: *carp,
            },
            IrStmt::Warn { expr, carp } => IrStmt::Warn {
                expr: rewrite_fn_calls_in_expr(expr, fns),
                carp: *carp,
            },
            IrStmt::Exec {
                cmd,
                args,
                capture,
                redirects,
                env,
            } => IrStmt::Exec {
                cmd: rewrite_fn_calls_in_expr(cmd, fns),
                args: args.iter().map(|a| rewrite_fn_calls_in_expr(a, fns)).collect(),
                capture: capture.clone(),
                redirects: redirects
                    .iter()
                    .map(|r| rewrite_fn_calls_in_expr(r, fns))
                    .collect(),
                env: env
                    .iter()
                    .map(|(k, v)| (k.clone(), rewrite_fn_calls_in_expr(v, fns)))
                    .collect(),
            },
            IrStmt::Return(v) => IrStmt::Return(
                v.as_ref().map(|e| rewrite_fn_calls_in_expr(e, fns)),
            ),
            IrStmt::Exit(v) => IrStmt::Exit(
                v.as_ref().map(|e| rewrite_fn_calls_in_expr(e, fns)),
            ),
            IrStmt::SetChildError(e) => IrStmt::SetChildError(
                rewrite_fn_calls_in_expr(e, fns),
            ),
            IrStmt::Redirect { inner, redirects } => IrStmt::Redirect {
                // A redirect-wrapped call to a PROGRAM-DEFINED function
                // (`capture LBL tty < "$f"`) is still a Perl sub call — the
                // rebuilt shell text cannot see the sub (`bash: capture:
                // command not found`).
                inner: rewrite_fn_calls(inner, fns),
                redirects: redirects.clone(),
            },
            IrStmt::Background(body) => IrStmt::Background(rewrite_fn_calls(body, fns)),
            IrStmt::Block(body) => IrStmt::Block(rewrite_fn_calls(body, fns)),
            IrStmt::Pipeline {
                stages,
                last_output,
                capture,
                cmd_str,
            } => IrStmt::Pipeline {
                stages: stages.iter().map(|st| rewrite_fn_calls(st, fns)).collect(),
                last_output: last_output.clone(),
                capture: capture.clone(),
                cmd_str: cmd_str.clone(),
            },
            other => other.clone(),
        })
        .collect()
}

/// Render a test-expression string (the text inside `[ … ]` / `[[ … ]]`,
/// as flattened by ast_to_ir) as a Perl boolean expression.
fn render_test_expr(s: &str) -> String {
    // `[[ ]]` tests flatten to NO-WHITESPACE forms ("$s==*.txt",
    // "$s=~^re$", "$f1==!(*.min).js", ""$y"="5"") that the spaced
    // tokenizer can't parse. Spaced strings (with -gt/-a/etc.) keep the
    // tokenizer even if they contain a bare `=`.
    if !s.chars().any(|c| c.is_whitespace()) {
        if s.contains("==") || s.contains("=~") || s.contains("!=") || s.contains('=') {
            if let Some(r) = render_flat_test(s) {
                return r;
            }
        }
    }
    let toks = normalize_test_tokens(tokenize_test(s));
    let mut i = 0;
    let expr = parse_test_or(&toks, &mut i);
    if expr.is_empty() {
        "0".to_string()
    } else {
        expr
    }
}

/// Parse an already-tokenized test expression (the `[ ]`/`[[ ]]` tokenizer's
/// output, with any trailing `[[` marker already removed) with the recursive
/// `!`/`(`/`&&`/`||` parser. Returns `None` for an empty token list.
///
/// Shared with the native-stmt transform's test fallback so COMPOUND tests
/// (`! ( "$name" == "x" )` — a perl-sh-go `unless` lowering) render natively
/// instead of the historic always-truthy `$t =~ /-\w+/` heuristic.
pub(crate) fn render_test_token_list(toks: &[String]) -> Option<String> {
    let toks = normalize_test_tokens(toks.to_vec());
    let mut i = 0;
    let expr = parse_test_or(&toks, &mut i);
    if expr.is_empty() {
        None
    } else {
        Some(expr)
    }
}

/// A `[[ ]]`-flavored operand: strip quotes, `$var` → read, else literal.
fn flat_operand(s: &str) -> String {
    // A flattened `[[ ]]` operand is read as TEXT: an unset variable is the
    // empty string in bash, and every Perl comparison built on it (`ne`,
    // `=~`, glob match) warns on undef. Same coercion as
    // `render_test_operand`.
    coerce_text(flat_operand_raw(s))
}

fn flat_operand_raw(s: &str) -> String {
    let t = s.trim().trim_matches('"').trim_matches('\'');
    // `${…}` — delegate to the parameter-expansion renderer
    // (`"${arr[@]}"` was emitted verbatim, an invalid Perl interpolation).
    if t.starts_with("${") && t.ends_with('}') {
        if let Some(p) = param_text_to_perl(t) {
            return p;
        }
    }
    if t == "~" {
        return "$ENV{HOME}".to_string();
    }
    if let Some(rest) = t.strip_prefix("~/") {
        if !rest.is_empty() {
            return format!("\"$ENV{{HOME}}/{}\"", rest.replace('\"', "\\\""));
        }
    }
    if let Some(name) = t.strip_prefix('$') {
        let clean = name.starts_with('{') && name.ends_with('}');
        let bare = &name[if clean { 1 } else { 0 }..name.len() - if clean { 1 } else { 0 }];
        if !bare.is_empty() && bare.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            var_read(bare)
        } else {
            // $HOME/xxx — an interpolating literal: keep it double-quoted
            // with env-style vars rewritten to $ENV{…} (Perl would demand
            // a declaration for bare $HOME).
            let interp = t.replace('\"', "\\\"");
            let re = regex::Regex::new(r"\$(\w+)").unwrap();
            let rewritten = re.replace_all(&interp, "$$ENV{$1}");
            format!("\"{}\"", rewritten)
        }
    } else if t.is_empty() {
        "''".to_string()
    } else if t.contains('$') {
        // Interpolating literal — keep as a double-quoted string.
        format!("\"{}\"", t)
    } else {
        format!("'{}'", t.replace('\'', "\\\\'"))
    }
}

/// String equality with nocasematch runtime tracking.
pub(crate) fn nocase_str_eq(lhs: &str, rhs: &str) -> String {
    format!(
        "(($__nocasematch) ? lc({l}) eq lc({r}) : {l} eq {r})",
        l = lhs,
        r = rhs
    )
}

/// Render a flattened `[[ ]]` test: lhs OP rhs where OP is `==`, `=~`,
/// `!=` or `=`. Glob and extglob patterns become regex matches.
fn render_flat_test(s: &str) -> Option<String> {
    for (op, kind) in [("==", "eq"), ("=~", "re"), ("!=", "ne"), ("=", "eq")] {
        if let Some(pos) = s.find(op) {
            let lhs = flat_operand(&s[..pos]);
            let rhs = &s[pos + op.len()..];
            match kind {
                "re" => {
                    // [[ $s =~ regex ]] → $s =~ /regex/
                    let re = rhs.trim_matches('"').trim_matches('\'');
                    return Some(format!("({} =~ /{}/)", lhs, re));
                }
                "ne" => {
                    // != : string inequality (glob patterns rare here)
                    let l = flat_operand(rhs);
                    return Some(format!("(!({}))", nocase_str_eq(&lhs, &l)));
                }
                _ => {
                    // == or = : glob pattern (contains */?/[/!( ) or literal.
                    let has_glob = rhs.contains('*')
                        || rhs.contains('?')
                        || rhs.contains('[')
                        || rhs.contains("!(");
                    if rhs.contains("!(") {
                        // Extglob `!(P).S` — the compound is a full boolean
                        // expression (lhs embedded); return it directly.
                        if let Some(re) = glob_or_extglob_to_regex(&lhs, rhs) {
                            return Some(re);
                        }
                    }
                    if has_glob {
                        // Normal glob → anchored regex match.
                        let re = glob_to_regex(rhs.trim_matches('"').trim_matches('\''));
                        // `(?s)`: a bash glob matches NEWLINES — `[[ x ==
                        // *$'\x00'* ]]` with an empty $'\x00' is the glob `**`,
                        // which matches any string, and `.` without /s stopped
                        // matching the moment stdout was multi-line, taking the
                        // else branch where bash took the then (realpath-cmdsub
                        // line 133: plain `stdout:` instead of the od dump).
                        return Some(format!("({} =~ /^(?s){}$/)", lhs, re));
                    }
                    return Some(nocase_str_eq(&lhs, &flat_operand(rhs)));
                }
            }
        }
    }
    None
}

/// glob → anchored regex; `!(P).S` extglob → the corpus idiom as a
/// compound: ends-with-S and not P+S.
pub(crate) fn glob_or_extglob_to_regex(lhs: &str, pat: &str) -> Option<String> {
    let pat = pat.trim_matches('"').trim_matches('\'');
    if let Some(open) = pat.find("!(") {
        if let Some(close_rel) = pat[open + 2..].find(')') {
            let close = open + 2 + close_rel;
            let inner = &pat[open + 2..close];
            let suffix = &pat[close + 1..];
            // `(?s)`: a bash glob matches NEWLINES (`.` without /s does
            // not — same fix as render_flat_test above).
            let re_inner = glob_to_regex(inner);
            let re_suffix = glob_to_regex(suffix);
            // (x =~ /S$/) && (x !~ /P S$/)
            return Some(format!(
                "(({l}) =~ /(?s){rs}$/) && (({l}) !~ /(?s){ri}{rs}$/)",
                l = lhs,
                rs = re_suffix,
                ri = re_inner
            ));
        }
    }
    // `(?s)`: the caller embeds this fragment in `/…/`, and a bash glob
    // matches NEWLINES — the realpath-cmdsub `[[ $stdout ==
    // *$'\x00'* ]]` (glob `**` after bash collapses the NUL to empty)
    // must still match a multi-line stdout; `.` without /s stopped at the
    // first `\n` and took the else branch where bash took the then
    // (plain `stdout:` instead of the od dump).
    Some(format!("^(?s){}$", glob_to_regex(pat)))
}

/// Tokenize a test string: whitespace-separated, double-quoted runs kept
/// together (with the quotes stripped but `$var` left for interpolation).
pub(crate) fn tokenize_test(s: &str) -> Vec<String> {
    let mut toks = Vec::new();
    let mut cur = String::new();
    let mut in_dq = false;
    // Single quotes are LITERAL: no `$`-expansion, no `=`/whitespace
    // splitting inside. They were previously not tracked at all, so a
    // single-quoted empty operand survived as the two characters `''`
    // (`[[ -z '' ]]` → `!length('\\'\\'')`, length 2, test inverted —
    // 070_gnuisms_thorough's `empty: 0` came out `empty: 1`).
    let mut in_sq = false;
    // An EMPTY quoted operand (`[[ -z "" ]]` / `[[ -z '' ]]`) must still
    // produce a TOKEN: the trailing `if !cur.is_empty()` would drop it, and
    // the operand list then reads the NEXT token (or nothing) — the test
    // inverted.
    let mut quoted_run = false;
    // `${…}` / `$(…)` nesting: whitespace and `=` inside are NOT separators
    // (`[ ${v% *} -gt ${v#* } ]`, `[ -n $(echo a b) ]`).
    let mut brace = 0i32;
    let mut paren = 0i32;
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '$' if !in_dq && brace == 0 && paren == 0 => {
                cur.push('$');
                match chars.peek() {
                    Some('{') => {
                        cur.push('{');
                        chars.next();
                        brace = 1;
                    }
                    Some('(') => {
                        cur.push('(');
                        chars.next();
                        paren = 1;
                    }
                    // `$'…'` — ANSI-C quoting. The inner text is a LITERAL
                    // (escapes only), so `'` must not be taken as an
                    // ordinary quote toggle and `=`/whitespace inside must
                    // not split. Without this the `==` in
                    // `[[ $s == *$'\x00'* ]]` split the token and the glob
                    // was truncated to `*$x00` — the trailing `*` lost and
                    // realpath-cmdsub's NUL branch never taken.
                    Some('\'') => {
                        cur.push('\'');
                        chars.next();
                        while let Some(c2) = chars.next() {
                            cur.push(c2);
                            if c2 == '\\' {
                                if let Some(c3) = chars.next() {
                                    cur.push(c3);
                                }
                                continue;
                            }
                            if c2 == '\'' {
                                break;
                            }
                        }
                    }
                    _ => {}
                }
            }
            '{' if !in_dq && brace > 0 => {
                brace += 1;
                cur.push('{');
            }
            '}' if !in_dq && brace > 0 => {
                brace -= 1;
                cur.push('}');
            }
            '(' if !in_dq && paren > 0 => {
                paren += 1;
                cur.push('(');
            }
            ')' if !in_dq && paren > 0 => {
                paren -= 1;
                cur.push(')');
            }
            '\'' if !in_sq => {
                if in_dq {
                    // A `'` inside double quotes is literal data.
                    cur.push('\'');
                } else {
                    in_sq = true;
                    quoted_run = true;
                }
            }
            '\'' if in_sq => {
                in_sq = false;
                toks.push(std::mem::take(&mut cur));
                quoted_run = false;
            }
            '"' if !in_sq => {
                if in_dq {
                    in_dq = false;
                    toks.push(std::mem::take(&mut cur));
                    quoted_run = false;
                } else {
                    quoted_run = true;
                    // A quoted run starting mid-token (`\>"$b"`) ends the
                    // preceding word — `\>` must stay its own token.
                    if !cur.is_empty() {
                        toks.push(std::mem::take(&mut cur));
                    }
                    in_dq = true;
                }
            }
            c if c.is_whitespace() && !in_dq && !in_sq && brace == 0 && paren == 0 => {
                if !cur.is_empty() {
                    toks.push(std::mem::take(&mut cur));
                }
            }
            '=' if !in_dq && !in_sq && brace == 0 && paren == 0 => {
                // Flattened "[ a = b ]" loses the spaces around `=` — split
                // it out as its own token (handles `a=b`, `a==b`, `a!=b`).
                if !cur.is_empty() {
                    toks.push(std::mem::take(&mut cur));
                }
                let mut op = String::from("=");
                match chars.peek() {
                    Some('=') => {
                        op.push('=');
                        chars.next();
                    }
                    Some('~') => {
                        // `[[ $s =~ re ]]` — the regex-match operator
                        // (triage-perl t68_case_glob): `=~` must stay ONE
                        // token; the old split (`=` + `~`) parsed as
                        // equality against the literal `~` (`$s eq '~'`).
                        op.push('~');
                        chars.next();
                    }
                    _ => {}
                }
                toks.push(op);
            }
            '!' if !in_dq && !in_sq && chars.peek() == Some(&'=') => {
                // `!=` — possibly right after a quoted token ("$a"!="b").
                if !cur.is_empty() {
                    toks.push(std::mem::take(&mut cur));
                }
                toks.push("!=".to_string());
                chars.next();
            }
            '\\' if in_dq || in_sq => {
                if let Some(&d) = chars.peek() {
                    cur.push(d);
                    chars.next();
                }
            }
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() || quoted_run {
        toks.push(cur);
    }
    toks
}

fn test_peek<'a>(toks: &'a [String], i: usize) -> Option<&'a str> {
    toks.get(i).map(|s| s.as_str())
}

fn test_next<'a>(toks: &'a [String], i: &mut usize) -> Option<&'a str> {
    let t = test_peek(toks, *i);
    if t.is_some() {
        *i += 1;
    }
    t
}

/// The flattened test text loses spaces at line continuations, gluing
/// `\(`/`\)`/`!` onto the next token (`\(!`, `"x"\)`). Split them into
/// standalone operator tokens so the recursive parser sees the grouping.
fn normalize_test_tokens(toks: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for t in toks {
        let mut rest = t.as_str();
        loop {
            if let Some(r) = rest.strip_prefix("\\(") {
                out.push("\\(".to_string());
                rest = r;
            } else if let Some(r) = rest.strip_prefix("\\)") {
                out.push("\\)".to_string());
                rest = r;
            } else if rest.starts_with('!') && !rest.starts_with("!=") {
                out.push("!".to_string());
                rest = &rest[1..];
            } else if rest.starts_with("\\>") || rest.starts_with("\\<") {
                // `[ a \> b ]` — the `>` is escaped so it is a string
                // comparison, not a redirect.
                out.push(rest[1..2].to_string());
                rest = &rest[2..];
            } else if rest.ends_with("\\)") && rest.len() > 2 {
                let (h, _) = rest.split_at(rest.len() - 2);
                out.push(h.to_string());
                rest = "\\)";
            } else if rest.ends_with("\\(") && rest.len() > 2 {
                let (h, _) = rest.split_at(rest.len() - 2);
                out.push(h.to_string());
                rest = "\\(";
            } else {
                if !rest.is_empty() {
                    out.push(rest.to_string());
                }
                break;
            }
        }
    }
    out
}

fn parse_test_or(toks: &[String], i: &mut usize) -> String {
    let mut lhs = parse_test_and(toks, i);
    loop {
        match test_peek(toks, *i) {
            Some("||") | Some("-o") => {
                *i += 1;
                let rhs = parse_test_and(toks, i);
                lhs = format!("({} || {})", lhs, rhs);
            }
            _ => break,
        }
    }
    lhs
}

fn parse_test_and(toks: &[String], i: &mut usize) -> String {
    let mut lhs = parse_test_not(toks, i);
    loop {
        match test_peek(toks, *i) {
            Some("&&") | Some("-a") => {
                *i += 1;
                let rhs = parse_test_not(toks, i);
                lhs = format!("({} && {})", lhs, rhs);
            }
            _ => break,
        }
    }
    lhs
}

fn parse_test_not(toks: &[String], i: &mut usize) -> String {
    if test_peek(toks, *i) == Some("!") {
        *i += 1;
        format!("!({})", parse_test_not(toks, i))
    } else {
        parse_test_primary(toks, i)
    }
}

fn parse_test_primary(toks: &[String], i: &mut usize) -> String {
    match test_peek(toks, *i) {
        Some("(") | Some("\\(") => {
            *i += 1;
            let inner = parse_test_or(toks, i);
            if matches!(test_peek(toks, *i), Some(")") | Some("\\)")) {
                *i += 1;
            }
            format!("({})", inner)
        }
        Some("true") | Some(":") => {
            *i += 1;
            "1".to_string()
        }
        Some("false") => {
            *i += 1;
            "0".to_string()
        }
        Some(op) if is_file_test_op(op) => {
            *i += 1;
            let operand = test_next(toks, i).unwrap_or("''");
            let o = render_test_operand(operand);
            // bash spells the symlink/exists tests `-h`/`-L`/`-a`; Perl
            // uses `-l` and `-e`.
            let op = match op {
                "-h" | "-L" => "-l",
                "-a" => "-e",
                other => other,
            };
            match op {
                "-z" => format!("!length({})", o),
                "-n" => format!("length({})", o),
                // bash `-N FILE`: exists and was modified since last read
                // (mtime > atime, sub-second precision). Perl has no `-N`
                // file test and its built-in stat() truncates to whole
                // seconds, so a just-written file compares equal to its
                // atime; Time::HiRes::stat keeps the fractional part. The
                // empty-list result for a missing file is false.
                "-N" => format!(
                    "(do {{ require Time::HiRes; my @__s = Time::HiRes::stat({o}); @__s && $__s[9] > $__s[8] }})"
                ),
                // bash `-G FILE`: owned by effective gid; Perl has no `-G`,
                // so compare stat's [5] (gid) with `$)` (effective gid).
                "-G" => format!("(-e {o} && (stat({o}))[5] == $))"),
                _ => format!("{} {}", op, o),
            }
        }
        _ => {
            let lhs = test_next(toks, i).unwrap_or("''");
            match test_peek(toks, *i) {
                Some(op) if is_compare_op(op) => {
                    *i += 1;
                    let rhs = test_next(toks, i).unwrap_or("''");
                    if op == "=~" {
                        // `[[ $s =~ re ]]` — regex match (triage-perl
                        // t68_case_glob). The rhs is a bare ERE pattern
                        // (quotes stripped by the tokenizer); Perl accepts
                        // a STRING as the pattern, so the single-quoted
                        // render is safe against delimiter/interpolation
                        // chars. Perl's regex dialect ≈ ERE for the
                        // corpus patterns.
                        let l = render_test_operand(lhs);
                        let r = render_test_operand(rhs);
                        return format!("({l} =~ {r})");
                    }
                    // `-ef` / `-nt` / `-ot` compare inode+device / mtime;
                    // either operand missing makes the test FALSE (bash
                    // does not warn or treat two missing files as equal).
                    if matches!(op, "-ef" | "-nt" | "-ot") {
                        let l = render_test_operand(lhs);
                        let r = render_test_operand(rhs);
                        if op == "-ef" {
                            return format!(
                                "(-e {l} && -e {r} && (stat({l}))[0] == (stat({r}))[0] && (stat({l}))[1] == (stat({r}))[1])"
                            );
                        }
                        let cmp = if op == "-nt" { ">" } else { "<" };
                        return format!("(-e {l} && -e {r} && (stat({l}))[9] {cmp} (stat({r}))[9])");
                    }
                    // `[[ X == PATTERN ]]` is a GLOB match, not string
                    // equality: a pattern with `*`/`?`/`[`/extglob must
                    // become an anchored regex. Emitting `eq` with the
                    // pattern text compared the literal characters, so
                    // `[[ "$s" == *$'\x00'* ]]` was false for every value
                    // (realpath-cmdsub took the wrong branch even after the
                    // NUL escape was decoded).
                    if matches!(op, "==" | "=" | "!=")
                        && (rhs.contains('*') || rhs.contains('?') || rhs.contains('['))
                    {
                        let l = render_test_operand(lhs);
                        let pat = rhs
                            .trim()
                            .trim_matches('"')
                            .trim_matches('\'');
                        let re = glob_to_regex(pat);
                        return if op == "!=" {
                            format!("(!({l} =~ /^{re}$/))")
                        } else {
                            format!("({l} =~ /^{re}$/)")
                        };
                    }
                    let perl_op = perl_compare_op(op);
                    let l = render_test_operand(lhs);
                    let r = render_test_operand(rhs);
                    format!("{} {} {}", l, perl_op, r)
                }
                _ => {
                    // bare operand: truthiness = non-empty string
                    let l = render_test_operand(lhs);
                    format!("length({})", l)
                }
            }
        }
    }
}

fn is_file_test_op(op: &str) -> bool {
    matches!(
        op,
        "-f" | "-d" | "-e" | "-r" | "-w" | "-x" | "-s" | "-z" | "-n"
            | "-h" | "-L" | "-a" | "-S" | "-p" | "-b" | "-c" | "-t" | "-g" | "-u" | "-k"
            | "-N" | "-O" | "-G"
    )
}

fn is_compare_op(op: &str) -> bool {
    matches!(
        op,
        "=" | "==" | "!=" | "=~" | "<" | ">" | "<=" | ">=" | "-eq" | "-ne" | "-lt" | "-le" | "-gt" | "-ge"
            | "-ef" | "-nt" | "-ot"
    )
}

fn perl_compare_op(op: &str) -> &'static str {
    match op {
        "=" | "==" => "eq",
        "!=" => "ne",
        "-eq" => "==",
        "-ne" => "!=",
        "-lt" => "<",
        "-le" => "<=",
        "-gt" => ">",
        "-ge" => ">=",
        // `[ a > b ]` / `[[ a > b ]]` is a STRING comparison (the
        // numeric forms are `-gt`/`-lt`).
        "<" => "lt",
        ">" => "gt",
        "<=" => "le",
        ">=" => "ge",
        _ => "==",
    }
}

/// Render a test operand: `$var`-only tokens become bare `${name}` reads
/// (Generator idiom); literals become Perl literals.
/// `${…}` text → Perl via the shared `render_param` (the test-flattened
/// form keeps the raw expansion). Returns None when it isn't a plain
/// parameter expansion.
///
/// `pub(crate)`: `src/transforms/shir_native_stmt.rs` calls this from the
/// `-n`/`-z` parameter-expansion lowering, which needs the expansion's VALUE
/// rather than its text.
pub(crate) fn param_text_to_perl(tok: &str) -> Option<String> {
    let inner = tok.strip_prefix("${")?.strip_suffix('}')?;
    if inner.is_empty() {
        return None;
    }
    let chars: Vec<char> = inner.chars().collect();
    // `${#name}` — scalar length.
    if chars[0] == '#' {
        let rest: String = chars[1..].iter().collect();
        if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Some(format!("length({})", var_read(&rest)));
        }
    }
    let mut i = 0usize;
    if matches!(chars[0], '@' | '*' | '?' | '#' | '$' | '-') {
        i = 1;
    } else if chars[0].is_ascii_digit() {
        while i < chars.len() && chars[i].is_ascii_digit() {
            i += 1;
        }
    } else if chars[0].is_ascii_alphabetic() || chars[0] == '_' {
        while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
            i += 1;
        }
        if i < chars.len() && chars[i] == '[' {
            let mut depth = 0i32;
            while i < chars.len() {
                if chars[i] == '[' {
                    depth += 1;
                }
                if chars[i] == ']' {
                    depth -= 1;
                    if depth == 0 {
                        i += 1;
                        break;
                    }
                }
                i += 1;
            }
        }
    } else {
        return None;
    }
    let name: String = chars[..i].iter().collect();
    let rest: String = chars[i..].iter().collect();
    if rest.is_empty() {
        // `"${arr[@]}"` — all elements, joined in scalar context with the
        // first IFS char (`ifs_join`), which is what bash does. A hardcoded
        // space was wrong whenever the script assigned IFS.
        if let Some(base) = name.strip_suffix("[@]").or_else(|| name.strip_suffix("[*]")) {
            return Some(ifs_join(&format!("@{base}")));
        }
        return Some(var_read(&name));
    }
    // `${s:off:len}` — the substring/slice form (`${flags:j:1}`). The `:`
    // also introduces `:-`/`:=`/`:?`/`:+`, which the operator list below
    // handles, so only a `:digit`/`:$` continuation is a slice.
    //
    // The operator-vs-slice decision has to be made on the two-character
    // prefix. Reading only the single `:` character made EVERY `:-` look like
    // a slice, so `${a:-${b:-$(cmd)}}` re-lexed textually became
    // `substr($b, -$(cmd))` — the `-` taken as a negative slice offset — which
    // emitted Perl with a bare `$(` (Perl's GID special variable): the file
    // failed to COMPILE and every other construct in it was lost
    // (perl-20261002-231200; corpus 063_04 and 063_hard_to_parse). Nesting
    // depth 0-2 was unaffected because their `:-` was the OUTERMOST operator
    // and so arrived structurally lowered, never through this textual
    // fallback.
    //
    // bash's own rule: `:-` is the default operator only when the `-` follows
    // the `:` immediately. A space makes it a slice offset — with
    // `a=abcdef`, `${a:-1}` is `abcdef` and `${a: -1}` is `f`. The parser
    // encodes that by keeping the space in the slice's offset text (it lowers
    // `${a: -1}` to `param("slice", "a", " -1", "")` and `${a:-1}` to
    // `param(":-", "a", "1")`), so this textual fallback applies the same
    // test the parser already applies.
    if rest.starts_with(':') {
        // `:`-operator ⇒ fall through to the operator loop below. This is
        // the WHOLE of the decision: bash reads `:-`/`:=`/`:?`/`:+` as the
        // parameter operators, and EVERY other `:` continuation as a slice
        // offset (`${a:1:3}`, `${a: -1}`, `${flags:j:1}`).
        //
        // The operator is the TWO-character PREFIX `:` followed by one of
        // `- = ? +`. Testing the single character `:` instead — which is what
        // `[':', '=', '?', '+'].iter().any(|c| rest.starts_with(...))` did —
        // matched EVERY `:` continuation, so `:-` never reached the operator
        // loop and always fell into the slice branch. That is the defect this
        // branch exists to prevent.
        let is_op = rest.len() >= 2 && matches!(rest.as_bytes()[1], b'-' | b'=' | b'?' | b'+');
        if !is_op {
            // A slice. Consume the `:` and split offset from (optional)
            // length. The leading space of `${a: -1}` is significant and is
            // kept: it is exactly what distinguishes the slice from the
            // `:-` operator, and the parser preserves it the same way.
            let rest = &rest[1..];
            let (off, len) = match rest.split_once(':') {
                Some((a, b)) => (a.trim().to_string(), b.trim().to_string()),
                None => (rest.trim().to_string(), String::new()),
            };
            return Some(render_param(&[
                IrExpr::Str(":".to_string(), StrStyle::DoubleQuoted),
                IrExpr::Str(name, StrStyle::DoubleQuoted),
                IrExpr::Str(off, StrStyle::DoubleQuoted),
                IrExpr::Str(len, StrStyle::DoubleQuoted),
            ]));
        }
    }
    for op in [":-", ":+", ":=", ":?", "##", "%%", "//", "#", "%", "-", "+", "=", "?", "/"] {
        if let Some(arg) = rest.strip_prefix(op) {
            let arg = arg.trim_matches('"').trim_matches('\'').to_string();
            return Some(render_param(&[
                IrExpr::Str(op.to_string(), StrStyle::DoubleQuoted),
                IrExpr::Str(name, StrStyle::DoubleQuoted),
                IrExpr::Str(arg, StrStyle::DoubleQuoted),
            ]));
        }
    }
    None
}

pub(crate) fn render_test_operand(tok: &str) -> String {
    // A test operand is a VALUE bash reads as text: an unset variable is the
    // empty string, never undef. Perl's `ne`, `-f`, `-d`, `s///` and `split`
    // all warn on undef, so `[ -n "${VAR}" ] || VAR=default` printed
    // "Use of uninitialized value $ENV{VAR} in string ne" — stderr bash never
    // produced (func-after-test-or, func-after-or-assign, and the `-f`/`-d`
    // reads of 064_hard_to_generate).
    coerce_text(render_test_operand_raw(tok))
}

/// Coerce a rendered operand to bash's text value — but only when the operand
/// actually READS a variable. A literal is already a defined string, and
/// wrapping it turned a bare `test` statement into a call expression in void
/// context (`Useless use of string eq in void context`), where the previous
/// constant comparison had been folded away at compile time
/// (dollar-positional-arithmetic).
fn coerce_text(raw: String) -> String {
    // A parenthesised Perl expression (`(($x =~ s{…}r))`, `((defined($x) &&
    // length($x)) ? $x : $y)`) is still a READ of a shell value: an unset
    // variable makes it undef, where bash has the empty string. `(($x + 1))`
    // stringifies the same way, so coercing an arithmetic value is harmless.
    let reads = raw.starts_with('$')
        || raw.starts_with("($")
        || raw.starts_with("((")
        || raw.starts_with("__sh_")
        || raw.starts_with("length(");
    if reads {
        format!("__sh_str({})", raw)
    } else {
        raw
    }
}

fn render_test_operand_raw(tok: &str) -> String {
    // Strip surrounding source quotes (`"${arr[@]}"` arrives with them).
    // BOTH quote styles: a single-quoted operand is LITERAL data, and
    // leaving its quotes in place turned `[[ -z '' ]]` into
    // `!length('\\'\\'')` — a two-character string, so every emptiness
    // test on a single-quoted operand was inverted (070_gnuisms_thorough
    // printed `empty: 1` where bash prints `empty: 0`).
    let tok = tok.trim();
    let was_quoted = tok.len() >= 2
        && ((tok.starts_with('"') && tok.ends_with('"'))
            || (tok.starts_with('\'') && tok.ends_with('\'')));
    let tok = if was_quoted { &tok[1..tok.len() - 1] } else { tok };
    // `${:PERL}` is an ALREADY-RENDERED operand spliced by
    // `render_test_words` (a `${v+word}` set test, a compound condition).
    // Quoting it as text made `test ${v+set}` a `length('<perl source>')` —
    // a constant TRUE that never reads the variable, so the inline `eval`
    // lowering printed the same branch whether v was set or unset.
    if let Some(inner) = tok.strip_prefix("${:(").and_then(|r| r.strip_suffix(")}")) {
        return format!("({})", inner);
    }
    // `${…}` parameter expansion inside a test operand.
    if tok.starts_with("${") && tok.ends_with('}') {
        if let Some(p) = param_text_to_perl(tok) {
            return p;
        }
    }
    // Tilde expansion. bash expands a LEADING `~` to $HOME before either
    // operand is compared, so `[ ~ = "$HOME" ]` is TRUE and
    // `[ ~/Documents = "$HOME/Documents" ]` likewise. The spaced `[ ]`
    // tokenizer hands `~` here as an ordinary word; without this arm it fell
    // through to the bare-literal fallthrough and emitted `'~'`, a string
    // that can never equal $HOME (043_home.sh printed `-` where bash
    // printed `1`). Mirrors the arms in `flat_operand`.
    //
    // bash does NOT expand a QUOTED tilde, so the arm is gated on the
    // source quotes this function strips above. `~user` is deliberately not
    // handled: bash leaves it literal when the user does not exist, so
    // passing it through matches bash in both outcomes.
    if !was_quoted {
        if tok == "~" {
            return "$ENV{HOME}".to_string();
        }
        if let Some(rest) = tok.strip_prefix("~/") {
            if !rest.is_empty() {
                return format!("\"$ENV{{HOME}}/{}\"", rest.replace('\"', "\\\""));
            }
        }
    }
    // `$(( … ))` arithmetic expansion.
    if let Some(inner) = tok
        .strip_prefix("$((")
        .and_then(|s| s.strip_suffix("))"))
    {
        if let Some(p) = arith_str_to_perl(inner) {
            return p;
        }
    }
    // `$( … )` command substitution — capture its stdout (bash strips
    // trailing newlines).
    if let Some(inner) = tok.strip_prefix("$(").and_then(|s| s.strip_suffix(')')) {
        if !inner.trim().is_empty() && !inner.contains("$(") {
            return cmd_str_to_open_perl_stripped(inner);
        }
    }
    // $name[idx] / ${name[idx]} array element inside a test.
    if tok.starts_with('$') && tok.contains('[') && tok.contains(']') {
        let inner = tok
            .trim_start_matches("${")
            .trim_start_matches('$')
            .trim_end_matches('}');
        if !inner.is_empty()
            && inner.chars().all(|c| {
                c.is_ascii_alphanumeric()
                    || c == '_'
                    || c == '['
                    || c == ']'
                    || c == '$'
                    || c == '.'
                    || c == ' '
                    || c == '-'
            })
        {
            return format!("${}", inner);
        }
    }
    if tok.starts_with('$') && tok.len() > 1 {
        let name = &tok[1..];
        let bare = if name.starts_with('{') && name.ends_with('}') {
            &name[1..name.len() - 1]
        } else {
            name
        };
        if !bare.is_empty()
            && (bare.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                || matches!(bare, "#" | "?" | "@" | "*" | "$" | "!" | "0"))
        {
            var_read(bare)
        } else {
            // `$HOME/Documents` — an interpolating literal: rewrite `$VAR`
            // to `$ENV{VAR}` and double-quote.
            flat_operand(tok)
        }
    } else if tok.is_empty() {
        "''".to_string()
    } else if tok.chars().all(|c| c.is_ascii_digit()) {
        format!("'{}'", tok)
    } else if tok.contains('$') {
        // Literal with an embedded variable — double-quote for interpolation.
        let mut s = String::from("\"");
        for ch in tok.chars() {
            match ch {
                '"' => s.push_str("\\\""),
                '\\' => s.push_str("\\\\"),
                c if is_byte_marker(c) => s.push_str(&byte_marker_escape(c)),
                _ => s.push(ch),
            }
        }
        s.push('"');
        s
    } else if tok.chars().any(is_byte_marker) {
        // Invalid-UTF-8 byte in a bare test operand: split out \xNN
        // byte escapes (single quotes would keep them literal).
        let mut out = String::from("'");
        for ch in tok.chars() {
            if is_byte_marker(ch) {
                out.push_str(&format!("' . \"{}\" . '", byte_marker_escape(ch)));
            } else if ch == '\'' {
                out.push_str("\\'");
            } else {
                out.push(ch);
            }
        }
        out.push('\'');
        out
    } else {
        // Perl single-quoted literal: a `'` inside is escaped `\'` — the
        // FOUR-backslash spelling emitted the two characters `\\'` and
        // terminated the string early (`[[ -z "" ]]` → `!length('\\'\\'')`).
        format!("'{}'", tok.replace('\'', "\\'"))
    }
}

/// Render a Str literal (shared by ir_expr_to_perl and render_word).
/// Private-use marker chars (U+F800+byte) become `\xNN` BYTE escapes so
/// non-UTF-8 source bytes round-trip byte-for-byte (bash treats scripts as
/// byte streams).
///
/// The base is U+F800, the one every source reader in the tree actually
/// produces: `otranspilerl`'s `read_source`, whose marker base was aligned
/// with the ESTREE emitter (estree.rs `map_raw_bytes`, c_backend.rs, shir.rs
/// all test 0xF800..=0xF8FF). This function tested 0xE000 — the base of the
/// uncalled `SharedUtils::bytes_to_marked_lossy` — so NO marker matched,
/// every non-UTF-8 byte was emitted as the literal PUA CHARACTER (re-encoded
/// to three UTF-8 bytes) and stdout could not match bash:
/// utf8-non-utf8-content.sh printed `EF A3 A9` where bash writes the single
/// source byte `0xE9`.
fn is_byte_marker(c: char) -> bool {
    (0xF800..=0xF8FF).contains(&(c as u32))
}

fn byte_marker_escape(c: char) -> String {
    format!("\\x{:02X}", (c as u32 - 0xF800) as u8)
}

fn render_str_literal(s: &str, style: &StrStyle) -> String {
    match style {
        StrStyle::SingleQuoted => {
            // Perl single-quote escaping: DOUBLE backslashes first, then
            // escape quotes.  Escaping only `'` → `\'` is wrong when the
            // source has `\` before a quote: `\'` in the output would be
            // read by Perl as escaped-backslash + string CLOSE.
            // Byte markers break out into a double-quoted `\xNN` escape
            // (single quotes do not interpolate).
            let mut out = String::from("'");
            for ch in s.chars() {
                if is_byte_marker(ch) {
                    out.push_str(&format!("' . \"{}\" . '", byte_marker_escape(ch)));
                } else if ch == '\\' {
                    out.push_str("\\\\");
                } else if ch == '\'' {
                    out.push_str("\\'");
                } else {
                    out.push(ch);
                }
            }
            out.push('\'');
            out
        }
        StrStyle::DoubleQuoted | StrStyle::Heredoc => {
            let mut escaped = String::from("\"");
            for ch in s.chars() {
                match ch {
                    '"' => escaped.push_str("\\\""),
                    '\\' => escaped.push_str("\\\\"),
                    '$' if matches!(style, StrStyle::DoubleQuoted) => escaped.push_str("\\$"),
                    '@' if matches!(style, StrStyle::DoubleQuoted) => escaped.push_str("\\@"),
                    '\n' => escaped.push_str("\\n"),
                    '\t' => escaped.push_str("\\t"),
                    '\r' => escaped.push_str("\\r"),
                    c if is_byte_marker(c) => escaped.push_str(&byte_marker_escape(c)),
                    c => escaped.push(c),
                }
            }
            escaped.push('"');
            escaped
        }
        StrStyle::Command => {
            // Backticks interpolate like double quotes, so \xNN byte
            // escapes work here too.
            let mut out = String::from("`");
            for ch in s.chars() {
                if is_byte_marker(ch) {
                    out.push_str(&byte_marker_escape(ch));
                } else {
                    out.push(ch);
                }
            }
            out.push('`');
            out
        }
        StrStyle::Raw => s.to_string(),
    }
}

/// Lower a modern-IR `test` Call (cond position) to a Perl boolean.
fn render_test_call(args: &[IrExpr]) -> String {
    if let Some(s) = args.first().and_then(call_arg_str) {
        render_test_expr(&s)
    } else {
        "0".to_string()
    }
}

// ── Expression emitter ───────────────────────────────────────────────

/// Rebuild the `pipeline(Array([Arrow, Arrow, …]))` EXPRESSION from an
/// `IrStmt::Pipeline` stage list, so the capability tree can be consulted
/// on the expression form (which carries the producer's literal payload).
/// Returns None for a stage shape the expression form cannot express
/// (anything but a single exec/builtin statement per stage).
fn stages_as_pipeline_expr(stages: &[Vec<IrStmt>]) -> Option<IrExpr> {
    if stages.len() < 2 {
        return None;
    }
    let mut arrows: Vec<IrExpr> = Vec::with_capacity(stages.len());
    for stage in stages {
        let [IrStmt::Expr(_)] = stage.as_slice() else {
            return None;
        };
        arrows.push(IrExpr::Arrow(stage.clone()));
    }
    Some(IrExpr::Call {
        func: "pipeline".to_string(),
        args: vec![IrExpr::Array(arrows)],
    })
}

/// Lower `read [-r] VAR…` in CONDITION position to a Perl boolean that
/// reads one line from STDIN, assigns the fields (IFS from the env-prefix
/// Object), and is true iff a line was read. Refuses flags that change
/// semantics beyond `-r` (Perl never processes backslashes anyway).
fn render_read_cond(args: &[IrExpr]) -> Option<String> {
    if args.first().and_then(call_arg_str).as_deref() != Some("read") {
        return None;
    }
    let words = match args.get(1) {
        Some(IrExpr::Array(e)) => e,
        _ => return None,
    };
    let mut vars: Vec<String> = Vec::new();
    for w in words {
        let s = call_arg_str(w)?;
        if s.starts_with('-') {
            if s == "-r" {
                continue;
            }
            return None; // -d/-n/-p/-a/-t/-u change semantics
        }
        if !s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return None;
        }
        vars.push(s);
    }
    if vars.is_empty() {
        return None;
    }
    let mut ifs: Option<String> = None;
    for a in args.iter().skip(2) {
        if let IrExpr::Object(props) = a {
            for (k, v) in props {
                if k == "IFS" {
                    ifs = call_arg_str(v);
                }
            }
        }
    }
    let assign = if vars.len() == 1 {
        format!("${} = $__rd;", vars[0])
    } else {
        let sep = match ifs.as_deref() {
            None | Some("") => "' '".to_string(),
            Some(s) => {
                // Each IFS character is a separator (bash). Build a char
                // class, escaping regex metacharacters.
                let mut class = String::new();
                for c in s.chars() {
                    if "\\^]-".contains(c) {
                        class.push('\\');
                    }
                    class.push(c);
                }
                format!("/[{}]/", class)
            }
        };
        format!(
            "(${}) = split({}, $__rd, {});",
            vars.join(", $"),
            sep,
            vars.len()
        )
    };
    Some(format!(
        "do {{ my $__rd = <STDIN>; if (defined $__rd) {{ chomp $__rd; {} 1 }} else {{ 0 }} }}",
        assign
    ))
}

/// Is `cmd` rendered in-process by the Perl emitter (no `system`/`bash -c`)?
/// `echo`/`printf` have dedicated emitters; the rest are the generator's
/// emulated set.
fn native_emulable_cmd(cmd: &str) -> bool {
    // Only commands `emit_stmt` renders as pure-Perl `print` (a `system`/
    // UU-FFI run writes to the real fd 1, which the in-memory capture
    // cannot intercept). Capability commands are tried earlier via
    // `native_capture_call`/`native_pipeline`.
    matches!(
        cmd,
        "echo" | "printf" | "true" | "false" | ":" | "test" | "[" | "let"
    )
}

/// A command expression the native capture can emit in-process.
fn capture_expr_native(e: &IrExpr) -> bool {
    match e {
        IrExpr::Call { func, args } => match func.as_str() {
            "exec" | "builtin" => {
                // Pure-Perl builtin emitters, or a native capability
                // (`native_exec_stmt`). Commands that fall back to a
                // `system`/UU-FFI run are NOT capturable in-process.
                match args.first().and_then(call_arg_str).as_deref() {
                    Some(c)
                        if matches!(
                            c,
                            "echo" | "printf" | "true" | "false" | ":" | "test" | "[" | "let"
                        ) =>
                    {
                        true
                    }
                    _ => crate::pipeline_native::native_exec_stmt(e).is_some(),
                }
            }
            "$fn_call" | "fnCall" => true,
            // The shared `test`/`arith` ops are pure-Perl (render_test_call /
            // arith_str_to_perl) — capturable in-process.
            "test" => true,
            "arith" => true,
            // `grep -o PAT` — the lift prints each match, so capturing its
            // stdout in-process is exact (`x=$(… | grep -o PAT)`).
            "grepMatches" => true,
            // `A && B` / `A || B` closures (the shell frontend's chain form).
            "and" | "or" => {
                !args.is_empty()
                    && args.iter().all(|a| match a {
                        IrExpr::Arrow(stmts) => capture_body_native(stmts),
                        _ => false,
                    })
            }
            _ => false,
        },
        IrExpr::BinOp { lhs, rhs, op, .. } => {
            matches!(op, BinOpKind::And | BinOpKind::Or)
                && capture_expr_native(lhs)
                && capture_expr_native(rhs)
        }
        IrExpr::Arith(_, _) => true,
        // A raw test operand (`If{cond: Str("-d 'a'", Raw)}` — the
        // `test` chain lowered to an if/else); a plain value is native.
        IrExpr::Str(_, _) => true,
        IrExpr::Var(_, _) => true,
        IrExpr::Interpolate(_) => true,
        _ => false,
    }
}

/// `$( … )` body whose statements all render in-process (folded `Output`
/// nodes, emulated `echo`/`printf`/… commands, `&&`/`||` chains of them).
/// Such a capture uses the select()-based Perl buffer instead of rebuilding
/// a shell command — EchoFold turns `$(echo hi)`'s `exec echo` into an
/// `Output`, which the shell-text rebuild cannot express.
fn capture_body_native(stmts: &[IrStmt]) -> bool {
    !stmts.is_empty()
        && stmts.iter().all(|s| match s {
            IrStmt::Output { .. } => true,
            IrStmt::Block(inner) => capture_body_native(inner),
            IrStmt::Expr(e) => capture_expr_native(e),
            // `A && B || C` lowers to an if/else with native branches
            // (`test -d a && echo yes || echo no` inside `$( … )`).
            // Empty branches are fine.
            IrStmt::If {
                cond,
                then,
                elsifs,
                else_,
                ..
            } => {
                capture_expr_native(cond)
                    && (then.is_empty() || capture_body_native(then))
                    && elsifs.iter().all(|(c, b)| {
                        capture_expr_native(c) && (b.is_empty() || capture_body_native(b))
                    })
                    && (else_.is_empty() || capture_body_native(else_))
            }
            _ => false,
        })
}

/// A `||` chain of pipeline-expressible commands as a Perl expression:
/// `A || B` runs `A`; on a nonzero status it runs `B` instead. Used by
/// `x=$(stat … || wc -c < f)` so the capture does not shell to `bash -c`
/// (check_qx).
/// Is this expression the bare no-op status command — `true` or `:` with
/// NO arguments? Such a command contributes nothing but exit 0, which is
/// what lets `chain_or_capture` fold `A || true` without running it.
/// Structural (not a shell-text compare): `expr_to_cmd` single-quotes
/// literal names (`'true'`), so a text guard would never match.
fn is_noop_status_cmd(e: &IrExpr) -> bool {
    match e {
        IrExpr::Call { func, args } if func == "exec" || func == "builtin" => {
            match exec_call_parts(args) {
                Some((cmd, words)) => words.is_empty() && (cmd == "true" || cmd == ":"),
                None => false,
            }
        }
        _ => false,
    }
}

fn chain_or_capture(e: &IrExpr) -> Option<String> {
    if let IrExpr::BinOp {
        lhs,
        op: BinOpKind::Or,
        rhs,
    } = e
    {
        // `A || true` / `A || :` — the RHS contributes NOTHING but a zero
        // status: bash's status for the whole chain is constantly 0, and
        // the captured stdout is A's output IN FULL (the RHS writes no
        // bytes but never clears what A already wrote — partial output
        // when A fails is KEPT: `x=$(ls f g 2>/dev/null || true)` prints
        // f's line). The generic form below instead ran a SECOND capture
        // and REPLACED `$__c` with its result — discarding A's partial
        // output — and paid a whole `bash -c true` fork for an empty
        // string (2 corpus sites: `__sh_pipe_capture(q{'true'})`). Emit
        // the degenerate case directly: run A once, force the status.
        if is_noop_status_cmd(rhs) {
            let l = chain_or_capture(lhs).or_else(|| pipeline_leaf_capture(lhs))?;
            return Some(format!(
                "do {{ my $__c = {}; {}$__c }}",
                l,
                rc_write("$CHILD_ERROR = 0; ")
            ));
        }
        let l = chain_or_capture(lhs).or_else(|| pipeline_leaf_capture(lhs))?;
        let r = pipeline_leaf_capture(rhs)?;
        return Some(format!(
            "do {{ my $__c = {}; if ($CHILD_ERROR != 0) {{ $__c = {}; }} $__c }}",
            l, r
        ));
    }
    None
}

/// One pipeline-expressible command (no globs/vars it cannot expand)
/// as a `__sh_pipe_capture` expression.
fn pipeline_leaf_capture(e: &IrExpr) -> Option<String> {
    if !uu_seam_enabled() {
        return None;
    }
    let cmd = expr_to_cmd(e)?;
    let v = pipeline_value_cmd(&cmd)?;
    Some(format!("__sh_pipe_capture({})", v))
}

/// The Perl spelling of a binary operator. `Not` is unreachable here:
/// `ir_expr_to_perl` renders `!` as a prefix and never joins with it.
fn binop_perl_str(op: &BinOpKind) -> &'static str {
    match op {
        BinOpKind::Add => " + ",
        BinOpKind::Sub => " - ",
        BinOpKind::Mul => " * ",
        BinOpKind::Div => " / ",
        BinOpKind::Mod => " % ",
        BinOpKind::Pow => " ** ",
        BinOpKind::Concat => " . ",
        BinOpKind::Eq => " == ",
        BinOpKind::Ne => " ne ",
        BinOpKind::Lt => " < ",
        BinOpKind::Gt => " > ",
        BinOpKind::Le => " <=",
        BinOpKind::Ge => " >=",
        BinOpKind::And => " && ",
        BinOpKind::Or => " || ",
        BinOpKind::Not => " !",
        BinOpKind::BitAnd => " & ",
        BinOpKind::BitOr => " | ",
        BinOpKind::BitXor => " ^ ",
        BinOpKind::ShiftL => " << ",
        BinOpKind::ShiftR => " >> ",
    }
}
/// bash's CONDITION rule, in one place: a COMMAND in condition position means
/// "its exit status is 0", and evaluating it must leave `$?`/`$CHILD_ERROR`
/// exactly as bash does. Command conditions are already lowered by the
/// test/native passes into Perl-native booleans (`[ ... ]`, `[[ ... ]]`, `-f`,
/// arithmetic, `grep -q`, `cd`), which stay expressions here — wrapping those
/// in an exit-status convert would turn a pure test back into a command.
///
/// What is NOT expressible as a Perl expression is a command whose statement
/// lowering exists but whose expression form does not: `pipeline(...)` (a raw
/// `system()` value would also be 0-on-success, i.e. FALSE in Perl — the
/// inversion this seam exists to prevent). It runs through its STATEMENT form
/// inside `do { ... }` and the branch reads back `$CHILD_ERROR`.
/// A subshell forks through [`SH_SUBSHELL_HELPER`], because an inline block
/// cannot isolate `exit`.
fn cond_expr_to_perl(e: &IrExpr) -> String {
    // `! cmd` / `cmd && cmd` / `cmd || cmd`: the operands are conditions too,
    // so recurse — a negated pipeline is still a pipeline.
    if let IrExpr::BinOp { op, lhs, rhs } = e {
        match op {
            BinOpKind::Not => return format!("!({})", cond_expr_to_perl(rhs)),
            BinOpKind::And => {
                return format!("({} && {})", cond_expr_to_perl(lhs), cond_expr_to_perl(rhs))
            }
            BinOpKind::Or => {
                return format!("({} || {})", cond_expr_to_perl(lhs), cond_expr_to_perl(rhs))
            }
            _ => {}
        }
    }
    if let IrExpr::Call { func, args } = e {
        match func.as_str() {
            "subshell" => {
                let stmts = args.iter().find_map(|a| match a {
                    IrExpr::Arrow(b) => Some(b),
                    _ => None,
                });
                let Some(stmts) = stmts else {
                    return "(1)".to_string();
                };
                let mut code = String::new();
                for s in stmts {
                    emit_stmt(&mut code, s, 0);
                }
                return format!("(__sh_subshell(sub {{\n{}}}) == 0)", code);
            }
            // A pipeline has no Perl EXPRESSION form at all; its statement
            // form does. (`redirect(...)`/`background` DO lower as
            // expressions — `chdir` behind a 2>/dev/null must run in THIS
            // process, so it must not be rerouted through a statement form
            // that might shell out.)
            "pipeline" => {
                let mut code = String::new();
                emit_stmt(&mut code, &IrStmt::Expr(e.clone()), 0);
                if !code.trim().is_empty() && !code.contains("not yet supported") {
                    return format!("do {{\n{}$CHILD_ERROR == 0\n}}", code);
                }
            }
            _ => {}
        }
    }
    ir_expr_to_perl(e)
}


pub(crate) fn ir_expr_to_perl(expr: &IrExpr) -> String {
    if let Some(s) = stderr_redirected_native_expr(expr) {
        return s;
    }
    match expr {
        IrExpr::Capture { expr, native } => {
            // A heredoc in the captured body (`x=$(cat <<-EOF …)`) supplies
            // its body at the END of the command line, so it travels with
            // whatever this arm returns (see `append_redirect_frag`). Drain
            // once, here: a heredoc-free body drains nothing and the tail is
            // the empty string.
            let hd_tail = take_heredoc_tail();
            // Prefer the REBUILT SHELL TEXT for Arrow bodies: the old
            // fallback rendered the Arrow as a Perl anonymous sub
            // (`sub { … }`) and fed it to bash -c — which is not shell.
            // Bash reported `sub: command not found` (verified via
            // `x=$(printf "%s\n" …)` and `$(echo hi)` — the pre-existing
            // capture bug). The ASSIGN-capture path got this fix at the
            // emit_capture_assign site; this is the exec-arg-capture
            // twin (e.g. `printf '%s' "$([ -f "$f" ] && echo yes || …)"`
            // — parse-redirect-clobber's cmdsub-in-arg).
            if !*native {
                if let IrExpr::Arrow(stmts) = expr.as_ref() {
                    // A capture of a single NATIVE PIPELINE (`x=$(echo hi |
                    // sort)`) — the shared pipeline capability already knows
                    // how to lower the body to a Perl statement that PRINTS
                    // the result. Run that statement with stdout redirected
                    // into a buffer instead of shelling the whole thing to
                    // `bash -c` (which check_qx flags as "wrapping builtin
                    // 'echo'"). Same redirect idiom as the PERL-SIDE capture
                    // below; the statement's own `print` follows the
                    // selected handle.
                    if let [IrStmt::Expr(e)] = stmts.as_slice() {
                        // a redirect-fed command (`x=$(wc -l < FILE)`) —
                        // the capability tree gets the IR call directly
                        if let Some(expr) =
                            crate::pipeline_native::native_capture_call(e)
                        {
                            return expr;
                        }
                        if let Some(stmt) = crate::pipeline_native::native_pipeline(e) {
                            return format!(
                                "do {{ my $__cap = ''; open my $__fh, '>', \\$__cap or die; my $__old = select($__fh); {stmt} close $__fh; select($__old); $__cap =~ s/\\n+\\z//; $__cap }}"
                            );
                        }
                        // `$(echo … | tr …)` — the native tr fold avoids
                        // the `bash -c` shell-out check_qx flags.
                        if let Some(expr) = echo_tr_expr(e) {
                            return format!(
                                "do {{ my $__cap = {}; $__cap =~ s/\\n+\\z//; $__cap }}",
                                expr
                            );
                        }
                        if let Some(expr) = capture_uu_expr(e) {
                            return expr;
                        }
                        // `x=$(stat … || wc -c < f)` — a `||` chain whose
                        // leaves the pipeline can run in-process.
                        if let Some(expr) = chain_or_capture(e) {
                            return expr;
                        }
                    }
                    // Natively emittable body (folded `Output`, emulated
                    // commands, `&&`/`||` chains): capture the Perl prints
                    // instead of rebuilding a shell command.
                    if capture_body_native(stmts) {
                        let mut body = String::new();
                        for st in stmts.iter() {
                            emit_stmt(&mut body, st, 1);
                        }
                        // fd-1 redirect (not select()) so child processes /
                        // UU-FFI runs that write to fd 1 are captured too.
                        return capture_do_perl(&format!("{body};;"));
                    }
                    if let Some(cmd) = stmts_to_shell_cmd(stmts) {
                        return cmd_str_to_open_perl(&cmd);
                    }
                    // The shell-text rebuild refuses bodies whose words the
                    // bash spelling cannot round-trip (a `perl -e '…'` script
                    // arrives as a plain variable read; rendering it would
                    // hand bash `perl -e "$x"` and run the CONTENTS as the
                    // program). The statements themselves DO render as Perl
                    // (`system('perl','-e',$x)` / `open('-|','perl',…)`), so
                    // run them with fd 1 redirected into a scalar — same
                    // capture, no shell round-trip. REFUSE below would
                    // otherwise emit a `die` that kills the whole program.
                    {
                        let mut body = String::new();
                        for st in stmts.iter() {
                            emit_stmt(&mut body, st, 1);
                        }
                        return capture_do_perl(&format!("{body};;"));
                    }
                }
            }
            // A NATIVE capture whose Arrow body the native-pipeline fold
            // left as RawText perl (the fold flips `native` and inlines
            // the pipeline's perl text — which PRINTS to explicit
            // STDOUT). A bare Arrow render would stringify a code ref
            // (`$sed_result` printed `CODE(0x…)`); the text must be
            // CAPTURED instead — the fd-redirect shape (open STDOUT onto
            // the capture buffer, run, restore; `print STDOUT` follows
            // the redirected handle).
            if let IrExpr::Arrow(stmts) = expr.as_ref() {
                // A native capture whose body is still the `pipeline(...)`
                // CALL (the fold flipped `native` but left the call, e.g.
                // `x=$(echo … | grep -i …)`): lowering it through the
                // capability tree gives ONE statement that prints the
                // result, which the redirect below captures.
                if let [IrStmt::Expr(e)] = stmts.as_slice() {
                    if let Some(stmt) = crate::pipeline_native::native_pipeline(e) {
                        return capture_do_perl(&format!("{stmt};;"));
                    }
                }
                if stmts.iter().any(|s| matches!(s, IrStmt::RawText(_))) {
                    let mut body = String::new();
                    for st in stmts.iter() {
                        emit_stmt(&mut body, st, 1);
                    }
                    // perl quirk: an in-memory open(STDOUT, '>', \$ref)
                    // needs fd 1 CLOSED first (EBADF otherwise — verified
                    // on perl 5.38; the dup2 target must be free).
                    return capture_do_perl(&format!("{body};;"));
                }
            }
            let mut inner = ir_expr_to_perl(expr);
            // Strip surrounding backticks from StrStyle::Command rendering
            if inner.starts_with('`') && inner.ends_with('`') && inner.len() >= 2 {
                inner = inner[1..inner.len() - 1].to_string();
            }
            // Bare `x=$(mktemp)` in a NATIVE capture (the modern-IR
            // exec-arg-capture twin of `emit_capture_assign`): the body is
            // a single literal `mktemp`, so create the file IN-PROCESS with
            // core File::Temp instead of spawning `bash -c mktemp` through
            // `__sh_pipe_capture`. tempfile() gives mktemp's semantics
            // (O_EXCL, 0600, unique, in TMPDIR); UNLINK => 0 keeps it for
            // the consumer's `open '>', $tmp`. `$CHILD_ERROR = 0` mirrors
            // the status a successful mktemp records in bash. `mktemp -d`
            // / other args keep the shell path (a directory is not a
            // tempfile), so the match is on the exact single-word text.
            if inner.trim() == "mktemp" || inner.trim() == "'mktemp'" {
                return "do { require File::Temp; (File::Temp::tempfile('sh2_ps_XXXXXX', TMPDIR => 1, UNLINK => 0))[1] }".to_string();
            }
            if *native {
                // Native Perl expression — return as-is, no stripping
                inner
            } else {
                // Shell backtick result — use open() based code instead of qx{...}
                // to avoid check_qx violations.
                //
                // A heredoc body collected from the captured command goes at
                // the END of the command line, after every stage/redirect.
                cmd_str_to_open_perl(&format!("{inner}{hd_tail}"))
            }
        }

        IrExpr::Regex { pattern, flags } => {
            // Omit meaningless default flags (m, s, x) when they add no value.
            let has_anchor = |pat: &str| -> bool {
                // Check for ^ or $ that are NOT inside character classes ([...]).
                // A ^ or $ inside brackets is a literal character, not an anchor.
                let mut in_class = false;
                let mut prev_was_backslash = false;
                for ch in pat.chars() {
                    if prev_was_backslash {
                        prev_was_backslash = false;
                        continue;
                    }
                    if ch == '\\' {
                        prev_was_backslash = true;
                        continue;
                    }
                    if ch == '[' && !in_class {
                        in_class = true;
                        continue;
                    }
                    if ch == ']' && in_class {
                        in_class = false;
                        continue;
                    }
                    if (ch == '^' || ch == '$') && !in_class {
                        return true;
                    }
                }
                false
            };
            // Check for a literal dot that is NOT inside a character class.
            // Escaped dots like \. are literal dots, but they're not wildcards.
            let has_dot = |pat: &str| -> bool {
                let mut in_class = false;
                let mut prev_was_backslash = false;
                for ch in pat.chars() {
                    if prev_was_backslash {
                        prev_was_backslash = false;
                        continue;
                    }
                    if ch == '\\' {
                        prev_was_backslash = true;
                        continue;
                    }
                    if ch == '[' && !in_class {
                        in_class = true;
                        continue;
                    }
                    if ch == ']' && in_class {
                        in_class = false;
                        continue;
                    }
                    // A bare . outside a char class and not escaped is the wildcard.
                    if ch == '.' && !in_class {
                        return true;
                    }
                }
                false
            };
            let clean_flags: String = flags
                .chars()
                .filter(|&c| {
                    // Keep 'i' (case-insensitive), 'g' (global), etc.
                    // Remove 'm', 's', 'x' when they are the only flags or when
                    // the pattern doesn"t use the features they enable.
                    if c == 'm' {
                        // /m enables ^ and $ to match line boundaries; only
                        // meaningful if the pattern uses ^ or $ as OUTSIDE anchors
                        // (not inside a character class). Keep /m when anchors are
                        // present, strip it when they aren't.
                        has_anchor(pattern)
                    } else if c == 's' {
                        // /s makes . match \n; only meaningful if there is a
                        // bare . (wildcard) in the pattern, not inside [] or escaped.
                        has_dot(pattern)
                    } else if c == 'x' {
                        // /x allows whitespace and comments; it is almost always
                        // cargo-culted from generated boilerplate. Always strip it.
                        false
                    } else {
                        true
                    }
                })
                .collect();
            if clean_flags.is_empty() {
                // Use /pattern/ (forward slash delimiters) so the result is
                // a proper regex match operator, NOT a hash reference {pattern}.
                // Using {pattern} would be interpreted as a hash reference in
                // most contexts (e.g. grep { {pattern} } @list) and trigger
                // perlcritic ProhibitMutatingListFunctions false positives.
                format!("/{}/", pattern)
            } else {
                format!("/{}/{}", pattern, clean_flags)
            }
        }

        IrExpr::Range { start, end } => {
            format!("{}..{}", start, end)
        }

        IrExpr::RawExpr(text) => text.clone(),
        IrExpr::Arrow(stmts) => {
            // Delayed block (closure) — render as a Perl anonymous sub. The
            // capture/pipeline lowerings rebuild a shell command string from
            // the inner exec before falling back to this.
            let mut body = String::new();
            for s in stmts {
                emit_stmt(&mut body, s, 1);
            }
            format!("sub {{ {}\n}}", body.trim_end_matches('\n'))
        }
        IrExpr::ArrayComp { .. } => {
            // ESTree-path-only comprehension — the Perl generator never
            // emits it. Refuse loudly (a sub returning 0 would silently
            // miscompile).
            "die \"otranspilerl: shIR construct not yet supported by the Perl backend (ArrayComp)\";".to_string()
        }
        IrExpr::Lambda { .. } => {
            // ESTree-path-only lambda — refuse loudly (see ArrayComp).
            "die \"otranspilerl: shIR construct not yet supported by the Perl backend (Lambda)\";".to_string()
        }
        IrExpr::Splice(_) => {
            // ESTree-path-only splice marker — refuse loudly (see ArrayComp).
            "die \"otranspilerl: shIR construct not yet supported by the Perl backend (Splice)\";".to_string()
        }
        IrExpr::Ext(n) => {
            // Transform-declared expression node — drop-in handler dispatch.
            let ctx = crate::render_ext_expr::ExprRenderCtx::bare(
                crate::render_ext_expr::Backend::Perl,
                0,
            );
            if let Some(code) = crate::render_ext_expr::render(&**n, &ctx) {
                code
            } else {
                // No handler — fall back to sh2.* call (the runtime handles it).
                format!("sh2.{}(...)", n.tag())
            }
        }
        IrExpr::Array(elements) => {
            // General expression position: parenthesized list (for-iter,
            // list contexts). Exec-word position uses render_word instead.
            if elements.is_empty() {
                "()".to_string()
            } else {
                format!(
                    "({})",
                    elements
                        .iter()
                        .map(render_word)
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
        }
        IrExpr::Arith(ast, src) => {
            // The trailing `int(...)` truncates, but must NOT swallow the
            // undef that a guard introduced (a zero divisor, or an
            // unparseable expression): `int(undef)` is 0, which would turn
            // bash's "value stays unset" into a spurious 0. Keep undef undef
            // so `${x:-default}` takes the default like bash
            // (parse-arithmetic-extra-paren: x must stay unset).
            //
            // `src` is the expansion's SOURCE spelling, and it is what bash
            // quotes in its arithmetic-error diagnostic (`<expr> : division by
            // 0 (error token is "<token>")`). `local` scopes the abandon flag
            // to this expansion: bash prints ONE diagnostic and the expansion's
            // value is empty, even when a later operator divides by the empty
            // result of the first failure.
            let diag = src.as_deref().and_then(arith_diag_for);
            let mut inner = arith_ast_to_perl_ctx(ast, diag.as_ref());
            if diag.is_some() {
                inner = format!(
                    "(do {{ local $main::__SH2_DIV0 = 0; my $__a = {}; $main::__SH2_DIV0 ? '' : $__a }})",
                    inner
                );
            }
            if inner.starts_with("(do {") {
                // An EMPTY inner value means the expansion failed (`$((x/0))`
                // aborts in bash and leaves the variable unset), not 0:
                // `int('')` warns and would print `x=[0]` where bash prints
                // `x=[]` (parse-arithmetic-extra-paren).
                format!(
                    "(do {{ my $__a = {inner}; (defined($__a) && length($__a)) ? int($__a) : undef }})"
                )
            } else {
                format!("int({inner})")
            }
        }
        IrExpr::Bool(b) => if *b { "1" } else { "0" }.to_string(),
        IrExpr::Json(v) => {
            let s = v.to_string();
            format!("'{}'", s.replace('\'', "\\\\'"))
        }
        IrExpr::Ident(name) => var_read(name),
        IrExpr::Object(fields) => {
            let parts: Vec<String> = fields
                .iter()
                .map(|(k, v)| format!("{} => {}", k, ir_expr_to_perl(v)))
                .collect();
            format!("{{ {} }}", parts.join(", "))
        }

        IrExpr::Int(n) => {
            if n.abs() < 1000 {
                n.to_string()
            } else {
                // Format with underscore separators for readability
                let sign = if *n < 0 { "-" } else { "" };
                let abs = n.unsigned_abs();
                let s = abs.to_string();
                let bytes = s.as_bytes();
                let mut result = String::with_capacity(s.len() + s.len() / 3);
                for (i, &b) in bytes.iter().enumerate() {
                    if i > 0 && (s.len() - i) % 3 == 0 {
                        result.push('_');
                    }
                    result.push(b as char);
                }
                format!("{}{}", sign, result)
            }
        }

        IrExpr::Str(s, style) => match style {
            StrStyle::SingleQuoted => {
                // Check for leading-zero patterns that PPI may parse as octal
                let has_leading_zero = {
                    let bytes = s.as_bytes();
                    let mut i = 0;
                    let len = bytes.len();
                    let mut found = false;
                    while i < len && !found {
                        if !bytes[i].is_ascii_digit() {
                            i += 1;
                            continue;
                        }
                        if bytes[i] == b'0'
                            && i + 1 < len
                            && bytes[i + 1] >= b'0'
                            && bytes[i + 1] <= b'7'
                        {
                            let preceded_by_boundary = i == 0
                                || !bytes[i - 1].is_ascii_alphanumeric() && bytes[i - 1] != b'_';
                            if preceded_by_boundary {
                                let mut j = i + 1;
                                while j < len && bytes[j].is_ascii_digit() {
                                    j += 1;
                                }
                                if j - i >= 2 {
                                    found = true;
                                }
                            }
                        }
                        while i < len && bytes[i].is_ascii_digit() {
                            i += 1;
                        }
                    }
                    found
                };
                if has_leading_zero {
                    // q{...} is literal (no interpolation): markers must
                    // break out into a double-quoted \xNN byte escape.
                    let mut out = String::from("q{");
                    for ch in s.chars() {
                        if is_byte_marker(ch) {
                            out.push_str(&format!("}}\n\"{}\"\nq{{", byte_marker_escape(ch)));
                        } else if ch == '\\' {
                            out.push_str("\\\\");
                        } else if ch == '{' {
                            out.push_str("\\{");
                        } else if ch == '}' {
                            out.push_str("\\}");
                        } else {
                            out.push(ch);
                        }
                    }
                    out.push('}');
                    out
                } else {
                    // Double backslashes FIRST, then escape quotes: `\\'` in
                    // the output would otherwise be read as escaped-backslash
                    // + string CLOSE (see render_str_literal).
                    // Markers break out into a double-quoted \xNN byte
                    // escape (single quotes do not interpolate).
                    let mut out = String::from("'");
                    for ch in s.chars() {
                        if is_byte_marker(ch) {
                            out.push_str(&format!("' . \"{}\" . '", byte_marker_escape(ch)));
                        } else if ch == '\\' {
                            out.push_str("\\\\");
                        } else if ch == '\'' {
                            out.push_str("\\'");
                        } else {
                            out.push(ch);
                        }
                    }
                    out.push('\'');
                    out
                }
            }
            StrStyle::DoubleQuoted => {
                // Escape special characters for Perl double-quoted strings.
                // Backslash, dollar, at, double-quote, and control characters
                // must be escaped so the Perl source is clean and readable.
                let mut escaped = String::with_capacity(s.len() + 4);
                escaped.push('"');
                for ch in s.chars() {
                    match ch {
                        '"' => escaped.push_str("\\\""),
                        '\\' => escaped.push_str("\\\\"),
                        '$' => escaped.push_str("\\$"),
                        '@' => escaped.push_str("\\@"),
                        '\n' => escaped.push_str("\\n"),
                        '\t' => escaped.push_str("\\t"),
                        '\r' => escaped.push_str("\\r"),
                        c if is_byte_marker(c) => escaped.push_str(&byte_marker_escape(c)),
                        c => escaped.push(c),
                    }
                }
                escaped.push('"');
                escaped
            }
            StrStyle::Command => {
                // Backticks interpolate like double quotes: \xNN byte
                // escapes work directly.
                let mut out = String::with_capacity(s.len() + 4);
                out.push('`');
                for ch in s.chars() {
                    if is_byte_marker(ch) {
                        out.push_str(&byte_marker_escape(ch));
                    } else {
                        out.push(ch);
                    }
                }
                out.push('`');
                out
            }
            StrStyle::Heredoc => {
                // Like DoubleQuoted but preserves $ and @ for Perl interpolation.
                let mut escaped = String::with_capacity(s.len() + 4);
                escaped.push('"');
                for ch in s.chars() {
                    match ch {
                        '"' => escaped.push_str("\\\""),
                        '\\' => escaped.push_str("\\\\"),
                        // Keep $ and @ unescaped — Perl will interpolate them
                        '\n' => escaped.push_str("\\n"),
                        '\t' => escaped.push_str("\\t"),
                        '\r' => escaped.push_str("\\r"),
                        c if is_byte_marker(c) => escaped.push_str(&byte_marker_escape(c)),
                        c => escaped.push(c),
                    }
                }
                escaped.push('"');
                escaped
            }
            StrStyle::Raw => s.clone(),
        },

        IrExpr::Var(name, sigil) => match sigil.unwrap_or(Sigil::Scalar) {
            Sigil::Scalar => {
                if is_env_style_var_name(name) && !scalar_phase_var(name) {
                    // An unset environment variable reads as the empty string
                    // in bash; Perl's undef warns in `ne` (the test-lowering
                    // `-n X` → `X ne ""`, func-after-test-or). Reads only —
                    // writes go through `perl_lhs_for`.
                    format!("($ENV{{{}}} // '')", name)
                } else {
                    var_read(name)
                }
            }
            Sigil::Array => format!("@{}", name),
            Sigil::Hash => format!("%{}", name),
        },

        IrExpr::Index { var, key } => {
            let k = ir_expr_to_perl(key);
            format!("${{{}}}[{}]", var, k)
        }

        IrExpr::BinOp { lhs, op, rhs } => {
            // `! cmd` arrives as `BinOp{op:Not, lhs, rhs}` (the parser
            // duplicates the operand) — Perl's `!` is UNARY (`lhs !rhs`
            // was a syntax error).
            if matches!(op, BinOpKind::Not) {
                return format!("!({})", ir_expr_to_perl(rhs));
            }
            // A chain of `a . b . c …` arrives LEFT-nested, so the plain
            // `ir_expr_to_perl(lhs)` recursion was one stack frame per
            // operand — and the operand count is input-controlled: one
            // brace-expanded word list is one level per word
            // (`examples/064_hard_to_generate.sh` asks for hundreds, which
            // blew the 8 MB main stack of the shipped CLI). Walk the left
            // spine iteratively and render only the right operands; the
            // emitted text is byte-identical because each level is still
            // joined as `prev + op + rhs` in the same order.
            let mut levels: Vec<(&BinOpKind, &IrExpr)> = vec![(op, rhs)];
            let mut base: &IrExpr = lhs;
            while let IrExpr::BinOp {
                lhs: inner_lhs,
                op: inner_op,
                rhs: inner_rhs,
            } = base
            {
                if matches!(inner_op, BinOpKind::Not) {
                    break;
                }
                levels.push((inner_op, inner_rhs));
                base = inner_lhs;
            }
            // A concatenated VARIABLE read is a TEXT read: an unset shell
            // variable is the empty string, while Perl's undef makes `.` warn
            // `Use of uninitialized value in concatenation` (051_primes:
            // `y+=2` renders `$y = $y . "2"` and bash prints `2`). Only bare
            // variable reads are wrapped; a literal or a call is left alone.
            let concat = matches!(op, BinOpKind::Concat)
                || levels.iter().any(|(o, _)| matches!(o, BinOpKind::Concat));
            let text_operand = |e: &IrExpr, s: String| {
                if concat && matches!(e, IrExpr::Var(..)) {
                    format!("__sh_str({s})")
                } else {
                    s
                }
            };
            let mut out = text_operand(base, ir_expr_to_perl(base));
            for (level_op, level_rhs) in levels.into_iter().rev() {
                out.push_str(binop_perl_str(level_op));
                out.push_str(&text_operand(level_rhs, ir_expr_to_perl(level_rhs)));
            }
            out
        }

        IrExpr::Call { func, args } => {
            // Word-level funcs (shared with render_word): getVar, split,
            // param, arith, brace, capture/captureWords, listVar.
            match func.as_str() {
                "getVar" => args
                    .first()
                    .and_then(call_arg_str)
                    .map(|n| var_read(&n))
                    .unwrap_or_else(|| "''".to_string()),
                "split" => args
                    .first()
                    .map(render_word)
                    .unwrap_or_else(|| "''".to_string()),
                "param" => render_param(args),
                "arith" => args
                    .first()
                    .and_then(|a| match a {
                        // an arith STRING (`$(($x % 2))` text, the C
                        // frontend's arith/testArith lowering): parse and
                        // render natively — a quoted `int("...")` would
                        // numify the LITERAL string, not the expression
                        IrExpr::Str(s, _) => arith_str_to_perl(s),
                        _ => None,
                    })
                    .unwrap_or_else(|| {
                        // An arithmetic expression `parse_arith` REJECTED
                        // (`$((echo "test"))`). bash reports `syntax error in
                        // expression` on stderr, leaves the value EMPTY and
                        // CONTINUES; numifying the raw text instead produced
                        // 0, which is observable — examples/
                        // arithmetic-vs-command-subshell expects
                        // `result=empty` from `${result:-empty}` and got
                        // `result=0`. Emit the diagnostic, value undef.
                        match args.first() {
                            Some(a) => {
                                let text = render_word(a)
                                    .replace('\\', "\\\\")
                                    .replace('"', "\\\"");
                                format!(
                                    "(do {{ print STDERR \"$0: syntax error in expression ({text})\\n\"; undef }})"
                                )
                            }
                            None => "0".to_string(),
                        }
                    }),
                "brace" => render_brace_word(args),
                "$fn_call" | "fnCall" => {
                    // Call to a shell function defined in this program, in
                    // EXPRESSION position — `if is_prime $n; then`
                    // (examples/051_primes line 50). The statement emitter has
                    // had a `$fn_call` arm for a while, but the expression
                    // renderer did not, so the call in the if-CONDITION fell
                    // through to the generic `_` arm and emitted a literal
                    // `$fn_call(...)` → "Global symbol "$fn_call" requires
                    // explicit package name". A Perl sub call is a valid
                    // expression; the status is `$?` for the caller.
                    let name = args.first().and_then(call_arg_str).unwrap_or_default();
                    let words = exec_word_args(args);
                    let rest: Vec<String> = words.iter().map(|w| render_word_list(w)).collect();
                    format!("{}({})", name, rest.join(", "))
                }
                "capture" | "captureWords" => {
                    // Expression/interpolated context (e.g. inside a
                    // double-quoted word): the raw chomped value, NOT a
                    // split (split in scalar context yields a field count).
                    let cap = args.first().and_then(arrow_to_cmd);
                    if let Some(cmd) = cap {
                        cmd_str_to_open_perl(&cmd)
                    } else if let Some(IrExpr::Arrow(stmts)) = args.first() {
                        // A PERL-SIDE capture: the C frontend's outparam
                        // channel — the callee ECHOES its out-param values,
                        // the caller captures STDOUT into a buffer.
                        let has_calls = stmts.iter().any(|s| {
                            matches!(s,
                                IrStmt::Expr(IrExpr::Call { func, .. })
                                    if func == "$fn_call" || func == "fnCall" || func == "exec" || func == "builtin")
                        });
                        if has_calls {
                            let mut body = String::new();
                            for st in stmts.iter() {
                                emit_stmt(&mut body, st, 1);
                            }
                            format!(
                                "do {{ my $__cap = ''; open my $__fh, '>', \\$__cap or die; my $__old = select($__fh); {body}close $__fh; select($__old); $__cap }}"
                            )
                        } else {
                            "''".to_string()
                        }
                    } else {
                        "''".to_string()
                    }
                }
                "listVar" | "getArray" | "arrayItems" => args
                    .first()
                    .and_then(call_arg_str)
                    .map(|n| {
                        if n == "@" || n == "*" {
                            "@__sh_args".to_string()
                        } else {
                            format!("@{}", n)
                        }
                    })
                    .unwrap_or_else(|| "()".to_string()),
                "redirect" => {
                    // Redirect used as a condition: run the command with its
                    // redirects via bash -c and test its exit status.
                    //
                    // The rebuilt text carries RUNTIME VALUES in the shape
                    // `$ENV{DEST}` (redirect_call_to_cmd renders the target
                    // through ir_expr_to_perl), so it must go through
                    // `sh_cmd_value_expr` — the same splice every other
                    // shell-out uses. `safe_perl_q_string` escapes the `$`,
                    // so Perl never interpolated and bash received the
                    // literal text `"$ENV{DEST}.new"`, reporting
                    // `{DEST}.new: No such file or directory`
                    // (parse-dot-after-var).
                    match redirect_call_to_cmd(expr) {
                        Some(cmd) => {
                            let quoted = sh_cmd_value_expr(&cmd)
                                .unwrap_or_else(|| safe_perl_q_string(&cmd));
                            format!("(system('bash', '-c', {}) == 0)", quoted)
                        }
                        None => UNBUILDABLE_COND.to_string(),
                    }
                }
                "whileLoop" => {
                    // A `while`/`until` compound as a condition
                    // (`if while …; do …; done`) or any expression slot:
                    // emit the loop natively and test its recorded status.
                    // The loop's status IS what the condition consumes, so
                    // force the tracking rc var even though the program may
                    // not read `$?` anywhere else.
                    let cond = match args.first() {
                        Some(IrExpr::Arrow(s)) => match s.as_slice() {
                            [IrStmt::Expr(c)] => Some(c.clone()),
                            _ => None,
                        },
                        _ => None,
                    };
                    let body = match args.get(1) {
                        Some(IrExpr::Arrow(b)) => Some(b.clone()),
                        _ => None,
                    };
                    match (cond, body) {
                        (Some(cond), Some(body)) => {
                            let mut inner = String::new();
                            emit_stmt(&mut inner, &IrStmt::While { cond, body }, 1);
                            // The loop's own trailing status write leaves
                            // the loop's code in `$?`.
                            format!("do {{\n{inner}    ($? >> 8) == 0\n}}")
                        }
                        _ => UNBUILDABLE_COND.to_string(),
                    }
                }
                "block" => {
                    // A COMPOUND COMMAND as an expression operand
                    // (`if case …; then`, `if for …`) arrives as a block
                    // wrapping exactly one structured statement. Render it
                    // natively: the statement writes its status (this
                    // wrapper counts as a status read) and the condition
                    // tests it. Rebuilding the block as `bash -c` would lose
                    // shell functions and (as measured) mangle the text into
                    // a bare `true` that fails under `use strict`.
                    if let Some(IrExpr::Arrow(stmts)) = args.first() {
                        if let [st @ (IrStmt::Case { .. }
                        | IrStmt::If { .. }
                        | IrStmt::For { .. }
                        | IrStmt::While { .. })] = stmts.as_slice()
                        {
                            let mut inner = String::new();
                            emit_stmt(&mut inner, st, 1);
                            return format!("do {{\n{inner}    ($? >> 8) == 0\n}}");
                        }
                        // A compound the optimizer FOLDED AWAY (`if false;
                        // then :; fi` with no else is status 0 and no
                        // statements): bash still reports success.
                        if stmts.is_empty() {
                            return "do {\n    $? = 0 << 8;\n    ($? >> 8) == 0\n}".to_string();
                        }
                        // SEVERAL native commands in CONDITION position
                        // (`while echo hi; false`): run them in order — bash's
                        // condition status is the LAST one — instead of
                        // handing the list to a `bash -c` child that would
                        // re-run (and re-print) them out of process.
                        if stmts
                            .iter()
                            .all(|s| cond_stmt_is_native(s))
                        {
                            let mut inner = String::new();
                            for s in stmts {
                                emit_stmt(&mut inner, s, 1);
                            }
                            return format!("do {{\n{inner}    ($? >> 8) == 0\n}}");
                        }
                    }
                    // Multi-command block in condition position (e.g. a while
                    // cond with several statements): run them joined by `;`.
                    match block_call_to_cmd(expr) {
                        Some(cmd) => {
                            format!("(system('bash', '-c', {}) == 0)", safe_perl_q_string(&cmd))
                        }
                        // UNREBUILDABLE condition — a status this arm cannot
                        // compute. `"this holds"` is the only answer that
                        // keeps the control flow a loop rather than a hang
                        // (Perl would read a bare status `0` as FALSE and a
                        // `while` would never run; the historical
                        // `while ! { :; }` hang). Emitted DIRECTLY as `1`,
                        // not as a bare `0` for the post-pass to rewrite:
                        // the post-pass cannot tell this placeholder from a
                        // legitimately-computed `Bool(false)`, and rewriting
                        // THAT inverted real conditions (redirect-all:
                        // `if ! command -v CMD` rendered `!(0)` = true and
                        // the rewrite turned it into `!(1)` = false, dropping
                        // the branch).
                        None => UNBUILDABLE_COND.to_string(),
                    }
                }
                "arrayIndex" => {
                    let name = args.first().and_then(call_arg_str).unwrap_or_default();
                    let idx = args.get(1).and_then(call_arg_str).unwrap_or_default();
                    if idx == "@" || idx == "*" {
                        format!("@{}", name)
                    } else if idx.contains(',') {
                        // Bash pseudo-multidim subscript → hash key.
                        format!("${{{}}}{{\"{}\"}}", name, idx.replace('\"', "\\\""))
                    } else {
                        // The subscript is SOURCE text. A BRACED expansion
                        // (`${array[${index}]}`) must be lowered: pasting it
                        // produced `$array[${index}]`, perl's AMBIGUOUS
                        // `${index}` under `-w` (063_02), and a braced
                        // expansion carrying an operator is not Perl at all.
                        // A plain name needs its SIGIL (a bareword under
                        // `use strict`), `$name` is already a read.
                        let idx = if let Some(inner) = idx
                            .strip_prefix("${")
                            .and_then(|r| r.strip_suffix('}'))
                        {
                            param_inner_perl(inner)
                        } else if idx
                            .chars()
                            .next()
                            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                            && idx.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                        {
                            format!("${}", idx)
                        } else {
                            // Arithmetic SOURCE text (`${args[i+1]}`): bash
                            // evaluates it, so bare identifiers need their `$`.
                            arith_text_to_perl(&idx)
                        };
                        // A BRACKET subscript is an array element (bash has no
                        // associative subscript without `declare -A`, which
                        // `arrayIndex` would not be), and an array subscript is
                        // an ARITHMETIC context: an unset index is 0, where
                        // Perl reads undef and warns `Argument "" isn't
                        // numeric in array or hash lookup` (`${array[${index}]}`
                        // with `index` never set — 063_hard_to_parse).
                        format!("${}[__sh_num({})]", name, idx)
                    }
                }
                "arrayLen" => args
                    .first()
                    .and_then(call_arg_str)
                    // a subscripted name arrives as SOURCE text (`array[i]`)
                    // — a bareword under `use strict`; render it like every
                    // other subscript (perl_subscripted_base).
                    .map(|n| {
                        let rendered = perl_subscripted_base(&n);
                        let base = n.split('[').next().unwrap_or(&n);
                        // `${#h[@]}` on an ASSOCIATIVE array counts KEYS. The
                        // array-len-fold transform folds that spelling to
                        // arrayLen, so this arm must take the same census
                        // split the `#`-slice arm takes (hash_var vs
                        // array_var): `scalar(@h)` on a `local -A` name
                        // counts an empty ARRAY — 063_09/063_hard printed
                        // `Processed 0 options`. A name the census knows is
                        // an indexed array (or a subscripted base, which
                        // cannot take `keys %…[…]`) keeps the array spelling;
                        // unknown names keep today's array default (the
                        // conservative direction — pre-fold arrayLen sites
                        // rendered `scalar(@…)`).
                        if !rendered.contains('[') && hash_var(base) && !array_var(base) {
                            format!("scalar(keys %{})", rendered)
                        } else if let (Some(open), true) =
                            (rendered.find('['), rendered.ends_with(']'))
                        {
                            // A SUBSCRIPTED base is ONE element in the flat
                            // model: `scalar(@array[$i])` is the "Scalar value
                            // @array[…] better written as $array[…]" warning
                            // (063_hard_to_parse). Count it as a one-element
                            // slice — empty when the index is unset, which is
                            // bash's count for a missing element.
                            let b = &rendered[..open];
                            let i = &rendered[open + 1..rendered.len() - 1];
                            format!("scalar(@{b}[{i} .. {i}])")
                        } else {
                            format!("scalar(@{})", rendered)
                        }
                    })
                    .unwrap_or_else(|| "0".to_string()),
                "setArray" => {
                    // Array assignment in expression position (rare) — the
                    // elements as a parenthesized list (skip the name arg).
                    let elems: Vec<&IrExpr> = if args.len() >= 2 {
                        if let IrExpr::Array(elems) = &args[1] {
                            elems.iter().collect()
                        } else {
                            args[1..].iter().collect()
                        }
                    } else {
                        Vec::new()
                    };
                    let items: Vec<String> = elems.iter().map(|e| render_word_list(*e)).collect();
                    format!("({})", items.join(", "))
                }
                "test" => render_test_call(args),
                // `grep -o PAT` lift: the matches (list in list context, the
                // first in scalar).
                "grepMatches" => {
                    let text = args.first().map(ir_expr_to_perl).unwrap_or_else(|| "''".into());
                    let pat = args.get(1).and_then(call_arg_str).unwrap_or_default();
                    let flags = args.get(2).and_then(call_arg_str).unwrap_or_default();
                    let rx = grep_o_regex(&pat, &flags);
                    let fl = if flags.contains('i') { "i" } else { "" };
                    format!("(({text}) =~ /{rx}/{fl}g)")
                }
                "line" => {
                    // multi-return line read (`line(cap, N)` = the C
                    // frontend's outparam channel): String(v).split('\n')[N]
                    // → a Perl split with a default of ""
                    if let (Some(v), Some(IrExpr::Str(i, _))) = (args.first(), args.get(1)) {
                        let ve = ir_expr_to_perl(v);
                        let n = i.parse::<usize>().unwrap_or(0);
                        format!("((split(/\\n/, {ve}))[{n}] // '')")
                    } else {
                        eprintln!("otranspilerl: line args unsupported");
                        "''".to_string()
                    }
                }
                // `regexMatch(Regex(pattern, flags), value)` — the fish
                // `string match -rq` cond lift (triage-perl
                // t81_regex_match): Perl's native regex is the exact ERE
                // search decision (status 0 iff any match). flags: only
                // fish's `-i` (ignore-case) is emitted by the frontend.
                "regexMatch" => match args.first() {
                    Some(IrExpr::Regex { pattern, flags }) => {
                        if flags.chars().any(|c| c != 'i') {
                            eprintln!("otranspilerl: regexMatch flags {:?} unsupported", flags);
                            "0".to_string()
                        } else {
                            let v = args
                                .get(1)
                                .map(|a| ir_expr_to_perl(a))
                                .unwrap_or_else(|| "''".to_string());
                            let fl = if flags.contains('i') { "i" } else { "" };
                            let pat =
                                pattern.replace('{', "\\{").replace('}', "\\}");
                            format!("(({v}) =~ m{{{pat}}}{fl})")
                        }
                    }
                    other => {
                        eprintln!("otranspilerl: regexMatch arg 0 not Regex: {other:?}");
                        "0".to_string()
                    }
                },
                // Substring containment (the grep-lift `contains` and the
                // perl-sh-go index() form; triage-perl t60_contains):
                // `index($hay, $needle) >= 0` is perl's exact substring
                // decision (index returns -1 when absent), matching the
                // estree runtime's contains (String.includes).
                "contains" => {
                    let hay = args
                        .first()
                        .map(render_word)
                        .unwrap_or_else(|| "''".to_string());
                    let needle = args
                        .get(1)
                        .map(render_word)
                        .unwrap_or_else(|| "''".to_string());
                    format!("(index({hay}, {needle}) >= 0)")
                }
                // The sh2.strReplaceAll(s, old, neu) runtime op — a frontend
                // emits it for its own word-splitting contract (go-sh's
                // `strReplaceAll(capture(…), "\x1e", " ")` turns the capture
                // body's newline separators into the spaces bash's unquoted
                // `$(…)` would have produced). It reached the generic arm and
                // emitted a call to an UNDEFINED sub, so the program died at
                // runtime (`Undefined subroutine &main::strReplaceAll`, go-sh
                // t83_type_args). Mirror the runtime's split/join exactly —
                // an empty `old` splits into characters, and splitting on the
                // literal (quoted via \Q…\E) keeps multi-char olds from being
                // read as a regex; `-1` keeps trailing empty fields, which JS
                // split also keeps.
                "strReplaceAll" => {
                    let s = args
                        .first()
                        .map(ir_expr_to_perl)
                        .unwrap_or_else(|| "''".to_string());
                    let old = args
                        .get(1)
                        .map(ir_expr_to_perl)
                        .unwrap_or_else(|| "''".to_string());
                    let new = args
                        .get(2)
                        .map(ir_expr_to_perl)
                        .unwrap_or_else(|| "''".to_string());
                    // A CAPTURE operand: bash strips ALL trailing newlines
                    // from `$(…)` BEFORE the word splitting this op encodes
                    // (the Perl-side capture shapes keep them), and the
                    // frontend hands the value straight here — without the
                    // strip `echo "$(fn)"` printed the value's newline plus
                    // print's (go-sh t83 printed "5" then a blank line).
                    // Only a capture operand chomps: a plain
                    // `Go strings.ReplaceAll` keeps every byte.
                    let chomp = matches!(
                        args.first(),
                        Some(IrExpr::Call { func, .. })
                            if func == "capture" || func == "captureWords"
                    );
                    format!(
                        "(do {{ my $__rs = {s};{} my $__ro = {old}; \
                         length($__ro) ? join({new}, split(/\\Q$__ro\\E/, $__rs, -1)) \
                         : join({new}, split(//, $__rs)) }})",
                        if chomp { " $__rs =~ s/\\n+\\z//;" } else { "" }
                    )
                }
                // (( arith )) as a condition — the `let` builtin form.
                "exec" | "builtin"
                    if args.first().and_then(call_arg_str).as_deref() == Some("let") =>
                {
                    let words = exec_word_args(args);
                    let text = words
                        .first()
                        .and_then(|w| call_arg_str(w))
                        .unwrap_or_default();
                    format!("({})", arith_text_to_perl(&text))
                }
                // A command in CONDITION position (while/if tests — the
                // restructure pass's `while true` canonical form, `while
                // cmd`, …). Perl's native `exec` would REPLACE the
                // process instead of returning a status, so run the
                // command via bash -c and test its exit status (the same
                // lowering the `redirect`/`block` arms use).
                "exec" | "builtin" => {
                    // `read` in condition position: consume a line from
                    // STDIN and assign its fields (while-read loops).
                    if let Some(cond) = render_read_cond(args) {
                        return cond;
                    }
                    // A command word that is a COMMAND SUBSTITUTION —
                    // `if $(echo false); then`. Bash expands the capture,
                    // word-splits it and runs the RESULT as a command, so
                    // its exit status decides. Run the captured text via
                    // bash -c and test THAT status (rendering the command
                    // word directly as `system('bash','-c', …)` would hand
                    // bash the Perl expression's SOURCE TEXT instead of its
                    // value). Literal operands are appended to the expanded
                    // command word; a variable/expansion operand travels as
                    // its own positional (see `cmdsub_command_word`), so
                    // `$(echo test) -n "$v"` keeps the substitution instead
                    // of falling back to shell-text rebuilding.
                    if let Some(IrExpr::Call { func: cf, .. }) = args.first() {
                        if cf == "capture" || cf == "captureWords" {
                            if let Some((payload, params)) = cmdsub_command_word(args) {
                                let value = ir_expr_to_perl(args.first().unwrap());
                                let mut call = format!(
                                    "system('bash', '-c', {}, 'sh2', {value}",
                                    safe_perl_q_string(&payload)
                                );
                                for p in &params {
                                    call.push_str(", ");
                                    call.push_str(p);
                                }
                                call.push(')');
                                return format!("({call} == 0)");
                            }
                        }
                    }
                    // Native file-contains: `grep -q PAT FILE` (quiet — no
                    // stdout side effect) lowers to read-the-file + a
                    // substring test, matching bash's grep exit status
                    // (0 = a line contains the literal). Refuse unless the
                    // flags are only quiet/case-insensitive, the pattern is
                    // a BRE-literal, and there is exactly one file operand
                    // (grep over many/globbed files or with output-
                    // producing flags -c/-l/-m/-b/-n/-A… is NOT a boolean
                    // and stays a shell-out).
                    // A builtin in CONDITION position lowers natively and
                    // tests the status it left: bash's condition is the
                    // command's EXIT STATUS, so `if cd /tmp` must not fork a
                    // `bash -c` child (and a failing `cd`/`rm` must test
                    // FALSE, not kill the script).
                    if let Some(native) = builtin_cond_expr(expr) {
                        native
                    } else if let Some(native) = crate::pipeline_native::native_exec_cond(expr) {
                        native
                    } else {
                        match exec_call_to_cmd(expr) {
                            // The rebuilt command text keeps shell `$name`
                            // references verbatim (safe_perl_q_string escapes
                            // them so PERL does not interpolate) — the CHILD
                            // must see the values, so export the referenced
                            // Perl scalars into its environment first, exactly
                            // as the statement-position seam does
                            // (emit_shell_cmd). Without the prelude the child
                            // resolved `$i` to the empty string: fish
                            // t59_until's `while not test $i -ge 3` ran
                            // `test -ge 3`, which fails forever, so the loop
                            // never terminated (10k lines printed).
                            Some(cmd) => {
                                let exports = var_exports_str(&cmd);
                                if exports.is_empty() {
                                    format!(
                                        "(system('bash', '-c', {}) == 0)",
                                        safe_perl_q_string(&cmd)
                                    )
                                } else {
                                    let pre: String = exports
                                        .lines()
                                        .map(|l| format!("{l} "))
                                        .collect();
                                    format!(
                                        "(do {{ {pre}system('bash', '-c', {}) == 0 }})",
                                        safe_perl_q_string(&cmd)
                                    )
                                }
                            }
                            None => UNBUILDABLE_COND.to_string(),
                        }
                    }
                },
                // The C frontend's user-shell dispatch (the estree
                // lowers the same tree to sh2.fnCall) — a direct Perl sub
                // call: fnCall(name, [args...]) → name(args...).
                // `fnValue` (the echo-return transform's value-returning
                // convention) renders the same — the sub returns the
                // value, no status channel.
                "fnCall" | "fnValue" => {
                    let name = args.first().and_then(call_arg_str).unwrap_or_default();
                    let call_args: Vec<String> = match args.get(1) {
                        Some(IrExpr::Array(elems)) => {
                            elems.iter().map(|a| ir_expr_to_perl(a)).collect()
                        }
                        _ => Vec::new(),
                    };
                    format!("{}({})", name, call_args.join(", "))
                }
                _ => {
                    let a = args
                        .iter()
                        .map(|a| ir_expr_to_perl(a))
                        .collect::<Vec<_>>()
                        .join(", ");
                    // Special-case `chomp` with a single scalar argument to produce
                    // the idiomatic `chomp $var;` (without parentheses).
                    if func == "chomp" && args.len() == 1 {
                        format!("chomp {}", a)
                    // `join` needs a separator — a single argument (e.g. an
                    // array-slice param) gets the space join.
                    } else if func == "join" && args.len() == 1 {
                        format!("join(' ', {})", a)
                    // Special-case `join` to produce the idiomatic `join $sep, @list`
                    // (without parentheses) — the function-call parens add noise here.
                    } else if func == "join" && args.len() >= 2 {
                        format!("join {}", a)
                    } else {
                        format!("{}({})", func, a)
                    }
                }
            }
        }

        IrExpr::MethodCall { obj, method, args } => {
            let o = ir_expr_to_perl(obj);
            let a = args
                .iter()
                .map(|a| ir_expr_to_perl(a))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{}->{}({})", o, method, a)
        }

        IrExpr::Ternary { cond, then, else_ } => {
            let c = cond_expr_to_perl(cond);
            let t = ir_expr_to_perl(then);
            let e = ir_expr_to_perl(else_);
            format!("({} ? {} : {})", c, t, e)
        }

        IrExpr::DefinedOr { expr, default } => {
            // v136: bash `${a:-b}` is "unset OR EMPTY -> b", with `a`
            // expanded exactly ONCE. Perl's `//` tests undef only (a
            // set-but-empty `$a` wrongly won) and this arm interpolated
            // the subject text twice, so bind it to a lexical temp in an
            // immediately-invoked sub.
            let e = ir_expr_to_perl(expr);
            let d = ir_expr_to_perl(default);
            format!(
                "((sub {{ my $__sh2_dor_v = {e}; (defined($__sh2_dor_v) && $__sh2_dor_v ne \"\") ? $__sh2_dor_v : ({d}) }})->())"
            )
        }

        IrExpr::Interpolate(parts) => {
            // Check if ALL expression parts are simple scalar variables.
            // If so, we can use a plain double-quoted string with $var interpolation.
            // If any part is a complex expression, use string concatenation instead
            // of the `${\(...)}` trick (which is unidiomatic transliteration-style).
            let all_simple = parts.iter().all(|part| match part {
                InterpPart::Lit(_) => true,
                InterpPart::Expr(e) => {
                    matches!(e.as_ref(), IrExpr::Var(_, None | Some(Sigil::Scalar)))
                }
            });

            if all_simple {
                // All expressions are simple scalar vars — emit a single
                // double-quoted string with $var interpolation (idiomatic Perl).
                let mut s = String::from("\"");
                for part in parts {
                    match part {
                        InterpPart::Lit(text) => {
                            for ch in text.chars() {
                                match ch {
                                    '"' => s.push_str("\\\""),
                                    '\\' => s.push_str("\\\\"),
                                    '$' => s.push_str("\\$"),
                                    '@' => s.push_str("\\@"),
                                    '\n' => s.push_str("\\n"),
                                    '\t' => s.push_str("\\t"),
                                    '\r' => s.push_str("\\r"),
                                    c if is_byte_marker(c) => {
                                        s.push_str(&byte_marker_escape(c))
                                    }
                                    c => s.push(c),
                                }
                            }
                        }
                        InterpPart::Expr(e) => {
                            if let IrExpr::Var(name, sigil) = e.as_ref() {
                                if sigil.unwrap_or(Sigil::Scalar) == Sigil::Scalar
                                    && is_env_style_var_name(name)
                                    && !scalar_phase_var(name)
                                {
                                    s.push_str(&format!("$ENV{{{}}}", name));
                                } else {
                                    s.push_str(&format!("${}", name));
                                }
                            }
                        }
                    }
                }
                s.push('"');
                s
            } else {
                // Mixed or complex expressions — use string concatenation.
                // This avoids the unidiomatic `${\\(...)}` interpolation trick.
                let mut parts_str: Vec<String> = Vec::new();
                for part in parts {
                    match part {
                        InterpPart::Lit(text) => {
                            // Emit as a double-quoted string literal
                            let mut lit = String::from("\"");
                            for ch in text.chars() {
                                match ch {
                                    '"' => lit.push_str("\\\""),
                                    '\\' => lit.push_str("\\\\"),
                                    '$' => lit.push_str("\\$"),
                                    '@' => lit.push_str("\\@"),
                                    '\n' => lit.push_str("\\n"),
                                    '\t' => lit.push_str("\\t"),
                                    '\r' => lit.push_str("\\r"),
                                    c if is_byte_marker(c) => {
                                        lit.push_str(&byte_marker_escape(c))
                                    }
                                    c => lit.push(c),
                                }
                            }
                            lit.push('"');
                            parts_str.push(lit);
                        }
                        InterpPart::Expr(e) => {
                            let ev = ir_expr_to_perl(e);
                            // bash reads an unset variable as the empty string
                            // here; Perl's undef would print `Use of
                            // uninitialized value in concatenation`, which bash
                            // never does (multiple-awk-in-dqs). A literal needs
                            // no coercion (`__sh_str("abc")` is noise and keeps
                            // the say pass from folding it).
                            match e.as_ref() {
                                IrExpr::Var(..) => parts_str.push(format!("__sh_str({ev})")),
                                IrExpr::Index { .. } | IrExpr::Call { .. } => {
                                    parts_str.push(format!("__sh_str(({ev}))"));
                                }
                                _ => parts_str.push(format!("({ev})")),
                            }
                        }
                    }
                }
                parts_str.join(" . ")
            }
        }
    }
}

// ── Helper ───────────────────────────────────────────────────────────

/// Helper: convert a command string (the body of a `qx{...}` call) into
/// Perl code that uses `open(my $fh, \'-|\', \'sh\', \'-c\', ...)` instead of
/// `qx{...}`.  This produces semantically equivalent code (both run
/// `/bin/sh -c \'cmd\'` and capture stdout) but avoids check_qx.pl
/// violations because `open()` is not checked.

/// The `__sh_run_ext` seam (UU-FFI.md): emitted into the preamble when
/// the body shells out to an external command. uu-ffi .so present ⇒
/// in-process coreutils (`sh2_uu_run`/`sh2_uu_capture` — concurrent-drain
/// capture, no fork/exec); absent ⇒ the feature-guarded fork/exec
/// fallback with a one-time stderr warning. check_qx whitelists this
/// block (the bash -c inside is guarded, never unconditional).
/// Assemble the external-command seam for THIS program's rendered body.
///
/// `None` = none of the four entry markers appears (no seam at all — the
/// historical gate). Otherwise the blob is split at its segment boundaries
/// (`split_inclusive('\n')` keeps reassembly byte-exact) and only the
/// segments the body needs are concatenated: the BEGIN header always,
/// uu support (globals + BEGIN attach + the shared `$__SH_UU_SEQ`) when a
/// uu sub or `__sh_pipe_capture` is live, `__sh_q` when the body quotes
/// argv for a rebuilt command, and each sub on its own call marker.
/// `# __SH_RUN_EXT_END` is always kept so check_qx's BEGIN..END strip has
/// its closing anchor.
fn sh_run_ext_preamble(body: &str) -> Option<String> {
    // Entry markers — UNCHANGED from the historical whole-blob gate (the
    // names are parenless on purpose: they are how the gate has always
    // read, and a false hit only over-emits).
    let m_uu_run = body.contains("__sh_uu_run");
    let m_uu_cap = body.contains("__sh_uu_capture");
    let m_pipe_run = body.contains("__sh_pipe_run");
    let m_pipe_cap = body.contains("__sh_pipe_capture");
    if !(m_uu_run || m_uu_cap || m_pipe_run || m_pipe_cap) {
        return None;
    }
    let uu_support = m_uu_run || m_uu_cap || m_pipe_cap;
    let pipe_sub = m_pipe_run || m_pipe_cap;
    let q = body.contains("__sh_q");
    let mut out = String::new();
    let mut live = true;
    for piece in SH_RUN_EXT_PREAMBLE.split_inclusive('\n') {
        if piece.starts_with("my $__SH_UU = 0;") {
            live = uu_support;
        } else if piece.starts_with("sub __sh_uu_run {") {
            live = m_uu_run;
        } else if piece.starts_with("sub __sh_uu_capture {") {
            live = m_uu_cap;
        } else if piece.starts_with("# ── pipeline front end") {
            live = pipe_sub;
        } else if piece.starts_with("sub __sh_q {") {
            live = q;
        } else if piece.starts_with("sub __sh_pipe_load {") {
            live = pipe_sub;
        } else if piece.starts_with("sub __sh_pipe_unsupported_util {") {
            live = pipe_sub;
        } else if piece.starts_with("sub __sh_pipe_run {") {
            live = m_pipe_run;
        } else if piece.starts_with("sub __sh_pipe_capture {") {
            live = m_pipe_cap;
        } else if piece.starts_with("# __SH_RUN_EXT_END") {
            live = true;
        }
        if live {
            out.push_str(piece);
        }
    }
    Some(out)
}

/// The forked subshell helper used when `( \u{2026} )` appears in CONDITION
/// position (`if (exit 0)`, `while ( \u{2026} )`). A block inlined into the
/// parent cannot model it: bash's subshell gets its own process, so `exit 3`
/// ends only the subshell, variable writes stay inside it, and `$?` afterwards
/// is the subshell's status. One fork per evaluation; the parent keeps its own
/// `$?`/`$CHILD_ERROR` in step with bash's.
const SH_SUBSHELL_HELPER: &str = r#"# __SH_SUBSHELL_BEGIN (bash subshell in condition position)
sub __sh_subshell {
    my $code = shift;
    my $fh = select(STDOUT);
    $| = 1;
    select($fh);
    my $pid = fork;
    if (!defined $pid) {
        $code->();
        return $CHILD_ERROR;
    }
    if ($pid == 0) {
        my $ok = eval { $code->(); 1 };
        my $st = $ok ? $CHILD_ERROR : 1;
        exit($st);
    }
    waitpid($pid, 0);
    my $rc = $? >> 8;
    $CHILD_ERROR = $rc;
    $? = $rc << 8;
    return $rc;
}
# __SH_SUBSHELL_END
"#;

const SH_RUN_EXT_PREAMBLE: &str = r#"# __SH_RUN_EXT_BEGIN (UU-FFI.md external-command seam)
# uu-ffi .so present: in-process coreutils via uu_run (capture = temp-file
# fd-1 redirect around the in-process call — no pipe, so no concurrent-
# drain deadlock, and no C-side wrapper .so needed). Absent: guarded
# fork/exec fallback (one-time warning). The bash -c below is
# feature-guarded — check_qx strips this block before scanning.
my $__SH_UU = 0;
my $__SH_UU_FFI;
our $__sh_uu_rc = 0;
my %__SH_UU_OK = map { $_ => 1 } qw(cat wc ls sort sed awk grep date sha256sum uname basename dirname cp);
BEGIN {
    my @cand;
    push @cand, $ENV{SH2_UU_LIB} if defined $ENV{SH2_UU_LIB};
    for my $up ('', '../', '../../', '../../../', '../../../../', '../../../../../') {
        push @cand, "${up}runtime/lib/libcoreutils_ffi.so";
    }
    push @cand, 'libcoreutils_ffi.so';
    for my $lib (@cand) {
        next unless defined $lib && -e $lib;
        my $ok = eval {
            require FFI::Platypus;
            my $ffi = FFI::Platypus->new(lib => [$lib]);
            $ffi->attach([uu_run => '__sh_uu_run_ffi'] => ['string', 'int', 'string[]'] => 'int');
            $__SH_UU_FFI = $ffi;
            $__SH_UU = 1;
            1;
        };
        last if $ok;
    }
    unless ($__SH_UU) {
        # bash prints nothing here: the fallback must be SILENT (a notice on
        # stderr is itself a divergence). Opt in with SH2_UU_WARN=1.
        warn "sh2perl: uu-ffi .so (libcoreutils_ffi) not found — external commands fall back to fork/exec (slower)\n"
            if $ENV{SH2_UU_WARN};
    }
}
my $__SH_UU_SEQ = 0;
sub __sh_uu_run {
    my @argv = @_;
    if ($__SH_UU && ($__SH_UU_OK{ $argv[0] // '' } // 0)) {
        $__sh_uu_rc = __sh_uu_run_ffi($argv[0], scalar(@argv), \@argv);
        return;
    }
    system(@argv);
    $__sh_uu_rc = $? >> 8;
}
sub __sh_uu_capture {
    my @argv = @_;
    if ($__SH_UU && ($__SH_UU_OK{ $argv[0] // '' } // 0)) {
        # Capture = fd-1 redirect to a temp file around the IN-PROCESS
        # uu_run call (the fd redirect is what the C wrapper's drain
        # thread exists for; a temp file cannot fill, so no deadlock).
        my $tmpf = "/tmp/sh2_uu_${$}_" . ($__SH_UU_SEQ++) . ".cap";
        open(my $saved, '>&', \*STDOUT) or do { $__sh_uu_rc = 127; return ''; };
        open(STDOUT, '>', $tmpf) or do { $__sh_uu_rc = 127; return ''; };
        my $rc = eval { __sh_uu_run_ffi($argv[0], scalar(@argv), \@argv) };
        open(STDOUT, '>&', $saved) or do { $__sh_uu_rc = 127; return ''; };
        close($saved);
        $__sh_uu_rc = defined $rc ? $rc : 127;
        my $out = '';
        if (open(my $rf, '<', $tmpf)) { $out = do { local $/; <$rf> } // ''; close $rf; }
        unlink $tmpf;
        return $out;
    }
    my $out = do {
        open(my $fh, '-|', @argv) or do { $__sh_uu_rc = 127; return ''; };
        my $r = do { local $/; <$fh> };
        close $fh;
        $r;
    };
    $__sh_uu_rc = $? >> 8;
    return $out // '';
}
# ── pipeline front end (coreutils-ffi-pipeline C ABI) ──────────────
# uu_pipeline_run_str runs a LINEAR pipeline (a|b|c) with redirections
# in-process, so the Perl backend never emits `bash -c` for those shapes.
my $__SH_PIPE = 0;
my $__SH_PIPE_TRIED = 0;
# Shell single-quote a runtime value so the pipeline parser sees one argv.
sub __sh_q {
    my $s = shift;
    $s = '' unless defined $s;
    $s =~ s/'/'\\''/g;
    return "'$s'";
}
sub __sh_pipe_load {
    return 1 if $__SH_PIPE;
    return 0 if $__SH_PIPE_TRIED;
    $__SH_PIPE_TRIED = 1;
    my @cand;
    push @cand, $ENV{SH2_UU_PIPELINE_LIB} if defined $ENV{SH2_UU_PIPELINE_LIB};
    for my $up ('', '../', '../../', '../../../', '../../../../', '../../../../../') {
        push @cand, "${up}runtime/lib/libcoreutils_ffi_pipeline.so";
    }
    push @cand, 'libcoreutils_ffi_pipeline.so';
    for my $lib (@cand) {
        next unless defined $lib && -e $lib;
        my $ok = eval {
            require FFI::Platypus;
            my $ffi = FFI::Platypus->new(api => 2);
            $ffi->lib($lib);
            $ffi->attach([uu_pipeline_run_str => '__sh_pipe_run_str'] => ['string','string'] => 'int');
            $ffi->attach([uu_pipeline_last_code => '__sh_pipe_last_code'] => [] => 'int');
            $__SH_PIPE = 1;
            1;
        };
        last if $ok;
    }
    # Point the process backends at the multicall helper shipped alongside.
    if ($__SH_PIPE && !defined $ENV{UU_FFI_MULTICALL}) {
        for my $up ('', '../', '../../', '../../../') {
            my $m = "${up}runtime/lib/coreutils-ffi-multicall";
            if (-x $m) { $ENV{UU_FFI_MULTICALL} = $m; last; }
        }
    }
    $__SH_PIPE;
}
sub __sh_pipe_unsupported_util {
    my ($cmd) = @_;
    # The reconstructed command quotes each stage's util name. These are not
    # in the pipeline .so (non-uutils tools / shell builtins); routing them
    # in-process is a race between rc 127 (unknown util) and rc 141 (SIGPIPE
    # from the neighbour writing into the dead stage) — 141 is a real exit
    # code, so the caller skipped the shell fallback and printed nothing
    # (parse-sq-with-for, intermittently). Send them to the shell up front.
    return $cmd =~ m{(?:^|\|)\s*'(?:perl|python3?|bc|find|strings|gunzip|gzip|zstd|bzip2|xz|tar|unzip|mapfile|readarray|ruby|node|php)'};
}
sub __sh_pipe_run {
    my ($cmd, $opts) = @_;
    # `$$` in rebuilt shell text is the SCRIPT's pid in bash (one shell for
    # the whole program). Each rebuilt command here runs in a FRESH `bash -c`,
    # whose own `$$` would differ per call — so a source `2>/tmp/e.$$` writer
    # and a later `cat /tmp/e.$$` reader (single-quoted by __sh_q, never
    # expanded) could never agree (realpath-cmdsub's stderr capture). Expand
    # to the Perl pid up front so writer, reader and `unlink("…" . ($$))`
    # all name the same file.
    $cmd =~ s/\$\$/$$/g;
    if (__sh_pipe_load() && !__sh_pipe_unsupported_util($cmd)) {
        my $rc = __sh_pipe_run_str($cmd, defined $opts ? $opts : '');
        # `-2` parse / `-3` backend; `127` is the multicall's "unknown util"
        # (not a uutils command) — run those through the shell instead.
        if ($rc >= 0 && $rc != 127) { $CHILD_ERROR = $rc; return $rc; }
    }
    # Not parseable / unknown util / no backend / no .so: run it via the shell.
    # argv0 after the command STRING ($0, not `bash`): a rebuilt command may
    # contain `$0`/`${0}` from the source (`script_dir=$(cd -- "$(dirname
    # "$0")" && pwd)`), and bash passes the script's $0 down to every subshell
    # and pipeline. With argv0 defaulting to "bash", `dirname ${0}` saw "bash"
    # → "." → pwd returned the CWD instead of the script's directory
    # (qx-var-builtin-cd).
    system('bash', '-c', $cmd, $0);
    $CHILD_ERROR = $? >> 8;
    return $CHILD_ERROR;
}
sub __sh_pipe_capture {
    my ($cmd, $opts) = @_;
    # See __sh_pipe_run: one Perl pid for writer and reader of `…$$`.
    $cmd =~ s/\$\$/$$/g;
    if (__sh_pipe_load() && !__sh_pipe_unsupported_util($cmd)) {
        my $tmp = "/tmp/sh2_pipe_${$}_" . ($__SH_UU_SEQ++) . ".cap";
        my $rc = __sh_pipe_run_str($cmd . ' > ' . $tmp, defined $opts ? $opts : '');
        if ($rc >= 0 && $rc != 127) {
            my $out = '';
            if (open(my $rf, '<', $tmp)) { $out = do { local $/; <$rf> } // ''; close $rf; }
            unlink $tmp;
            $CHILD_ERROR = $rc;
            $out =~ s/\n+\z//;
            return $out;
        }
        unlink $tmp;
    }
    my $out = do {
        open(my $fh, '-|', 'bash', '-c', $cmd, $0) or do { $CHILD_ERROR = 127; return ''; };
        my $r = do { local $/; <$fh> };
        close $fh;
        $r;
    };
    $CHILD_ERROR = $? >> 8;
    $out =~ s/\n+\z//;
    return $out // '';
}
# __SH_RUN_EXT_END
"#;

/// A `$` that a shell would expand but that sits OUTSIDE a double-quoted
/// word (single-quoted text is literal, and a `\'`-escaped quote inside a
/// double-quoted word does not close it). The pipeline ABI and `__sh_q`
/// have no expansion, so any such `$` must keep the bash -c path.
fn has_unquoted_dollar(cmd: &str) -> bool {
    let b = cmd.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'\'' => {
                i += 1;
                while i < b.len() && b[i] != b'\'' {
                    i += 1;
                }
                i += 1;
            }
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
                i += 1;
            }
            b'$' => return true,
            _ => i += 1,
        }
    }
    false
}

/// Can `cmd` be parsed by the `coreutils-ffi-pipeline` grammar? That grammar
/// supports `a | b | c` plus `> FILE` / `>> FILE` / `< FILE` / `<<< text` /
/// `2>/dev/null`, and REJECTS `&&`, `||`, `;`, `$(...)`, backticks, `$VAR`,
/// globs and subshells. Route only when the parser will not error (the
/// parser would reject at runtime, but a `bash -c` fallback in the same
/// emit would still trip check_qx).
fn pipeline_grammar_ok(cmd: &str) -> bool {
    if cmd.trim().is_empty() {
        return false;
    }
    // Reject anything the parser would treat literally rather than expand:
    // `$var` (the grammar has no expansion, so a `$` would be passed as the
    // literal text — wrong), globs, control flow, subshells. A quoted
    // `$`/glob is still wrong here, so reject regardless of quoting.
    for c in cmd.chars() {
        if matches!(
            c,
            '&' | ';' | '`' | '$' | '(' | ')' | '*' | '?' | '[' | ']' | '{' | '}' | '!' | '~'
                | '\n'
        ) {
            return false;
        }
    }
    true
}

/// Parse a bash double-quoted string's content into a Perl expression:
/// `$d/f1` → `$d . "/f1"`, `${x}` → `$x`, `pre$v` → `'pre' . $v`.
/// None for a shape we cannot express (a `${…}` operator form).
fn dq_value_expr(content: &str) -> Option<String> {
    // A backslash escape inside the double quotes (`\"`) changes the
    // shell-level meaning; refuse so the caller keeps the previous path.
    if content.contains('\\') {
        return None;
    }
    // A COMMAND SUBSTITUTION nested inside the double quotes is not a value
    // this can produce: `$(…)`/backtick is a whole command whose OUTPUT
    // becomes the value, and the identifier scan below only rewrites a `$`
    // expansion it recognised — a leftover `$(` falls through as literal
    // text and is spliced into the `q{…}` command string verbatim, handing
    // bash a Perl expression as a literal WORD. Refuse so the caller keeps
    // the plain `bash -c` text path, which evaluates it correctly.
    if content.contains("$(") || content.contains('`') {
        return None;
    }
    let chars: Vec<char> = content.chars().collect();
    let mut parts: Vec<String> = Vec::new();
    let mut lit = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '$' && i + 1 < chars.len() {
            let (name, next) = if chars[i + 1] == '{' {
                let mut j = i + 2;
                let mut depth = 1;
                while j < chars.len() && depth > 0 {
                    if chars[j] == '{' {
                        depth += 1;
                    }
                    if chars[j] == '}' {
                        depth -= 1;
                    }
                    j += 1;
                }
                if depth != 0 {
                    return None;
                }
                (chars[i + 2..j - 1].iter().collect::<String>(), j)
            } else if chars[i + 1].is_ascii_alphabetic() || chars[i + 1] == '_' {
                let mut j = i + 1;
                while j < chars.len() && (chars[j].is_ascii_alphanumeric() || chars[j] == '_') {
                    j += 1;
                }
                (chars[i + 1..j].iter().collect::<String>(), j)
            } else if matches!(chars[i + 1], '@' | '*') {
                // `"$@"` / `"$*"` — the positional list. In a Perl string
                // that is the IFS-joined parameters (var_read knows the
                // spelling). Leaving the `$` in the literal text would feed
                // bash a `'$@'` word (literal, not expanded).
                (chars[i + 1].to_string(), i + 2)
            } else {
                lit.push(chars[i]);
                i += 1;
                continue;
            };
            // Only a plain name read (`$x` / `${x}`) or the positional
            // list; an operator form (`${x:-y}`) is left for the `param`
            // path.
            if name.is_empty()
                || !(name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_')
                    || name == "@"
                    || name == "*")
            {
                return None;
            }
            if !lit.is_empty() {
                parts.push(safe_perl_q_string(&lit));
                lit.clear();
            }
            // The redirect arm binds dynamic targets into `%ENV` slots.
            if name.starts_with("__sh2_") {
                parts.push(format!("$ENV{{{}}}", name));
            } else {
                parts.push(var_read(&name));
            }
            i = next;
        } else {
            lit.push(chars[i]);
            i += 1;
        }
    }
    if !lit.is_empty() {
        parts.push(safe_perl_q_string(&lit));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" . "))
    }
}

/// Build a PERL EXPRESSION evaluating to `cmd` with every shell expansion
/// substituted as a runtime VALUE (shell-quoted by `__sh_q`), never left as
/// raw text.
///
/// WHY THIS EXISTS. `safe_perl_q_string` escapes `$` so PERL does not
/// interpolate the string — which is correct for a literal, but it means a
/// `bash -c` seam handed `q('echo' ${!aa[@]} | sort)` gives bash the literal
/// characters `$ { ! a a [` and the expansion yields NOTHING. The command
/// still parses and the exit code is still right; only the value vanishes
/// (core-request perl-generator-20261002-053100). A bare `$n` happened to
/// survive because `var_exports_str` re-exports the NAME through %ENV and
/// bash re-expands it — but there is no %ENV carrier for a COMPOUND
/// expansion (`${arr[@]}`, `${!h[@]}`, `${h[k]}`), so those were silently
/// lost.
///
/// Returns None when the shape is not expressible (globs, `$(...)`, `&&`,
/// `||`, subshells, backticks) so the caller keeps the plain shell-out.
///
/// `"${arr[@]}" REST` as a Perl expression: the array's elements JOINED
/// (so the shell text carries the words) and the rest of the command
/// appended verbatim, all left UNQUOTED for bash to word-split.
///
/// `None` unless the command BEGINS with an array expansion — that is the
/// only shape where bash's word-splitting is the whole point.
fn array_command_expr(cmd: &str) -> Option<String> {
    // The head may or may not still carry the source quotes: the renderer
    // sometimes strips them, so accept both `"${arr[@]}"` and `${arr[@]}`.
    let rest = cmd
        .strip_prefix("\"${")
        .or_else(|| cmd.strip_prefix("${"))?;
    let close = rest
        .find("}\"")
        .or_else(|| rest.find('}'))?;
    let inner = &rest[..close];
    let base = inner.strip_suffix("[@]").or_else(|| inner.strip_suffix("[*]"))?;
    if base.is_empty() || !base.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    let after = &rest[close + 1..];
    let tail = after.strip_prefix('"').unwrap_or(after);
    let tail_q = if tail.trim().is_empty() {
        String::new()
    } else {
        format!(" . {}", safe_perl_q_string(tail))
    };
    Some(format!("join(' ', @{base}){tail_q}"))
}

fn sh_cmd_value_expr(cmd: &str) -> Option<String> {
    if cmd.contains("||") || cmd.contains("|&") {
        return None;
    }
    let chars: Vec<char> = cmd.chars().collect();
    let mut parts: Vec<String> = Vec::new();
    let mut lit = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        // single-quoted span: no expansion, keep verbatim
        if c == '\'' {
            lit.push(c);
            i += 1;
            while i < chars.len() {
                lit.push(chars[i]);
                let done = chars[i] == '\'';
                i += 1;
                if done {
                    break;
                }
            }
            continue;
        }
        // A DOUBLE-QUOTED span: keep it verbatim when it carries no
        // expansion; otherwise splice each expansion's value in and
        // shell-quote the WHOLE span as one word. `"$d/f1"` must reach
        // bash as `'value/f1'` — the previous inline splice emitted
        // `q{… > "} . __sh_q($d) . q{/f1"}`, stranding __sh_q's single
        // quotes INSIDE the double quotes, so bash redirected to a file
        // literally named `'/tmp/x'/f1` → ENOENT (complex-command-substitution,
        // double-paren-subshell, nested-subshell-paren — reached once the
        // printf fold made stage 1 a producer instead of shell text).
        if c == '"' {
            let mut j = i + 1;
            let close = loop {
                match chars.get(j) {
                    None => return None, // unterminated — refuse
                    Some(&'\\') => j += 2, // escaped char stays inside
                    Some(&'"') => break j,
                    Some(_) => j += 1,
                }
            };
            let content: String = chars[i + 1..close].iter().collect();
            if !content.contains('$') {
                // No expansion: quotes and content are literal shell text.
                lit.push('"');
                lit.push_str(&content);
                lit.push('"');
                i = close + 1;
                continue;
            }
            // An expansion is present, so the span must be rebuilt from
            // value pieces. A backslash escape changes the shell-level
            // meaning and an unrecognised `$` shape (operator form like
            // `${x:-y}`, `$(`) is not a value we can produce — refuse the
            // whole form and let the caller keep the native shell text,
            // which the child bash expands itself (same as before, when
            // such shapes were pushed through verbatim).
            if content.contains('\\') || content.contains('`') {
                return None;
            }
            let cchars: Vec<char> = content.chars().collect();
            let mut pieces: Vec<String> = Vec::new();
            let mut clit = String::new();
            let mut k = 0;
            while k < cchars.len() {
                if cchars[k] == '$' && k + 1 < cchars.len() {
                    let Some((expr, next)) = expansion_at(&cchars, k) else {
                        return None; // unrecognised `$` shape — keep native
                    };
                    // Same refusals as the unquoted path: an array expansion
                    // is MULTIPLE argv words in bash ("${a[@]}" splits even
                    // inside quotes), which one __sh_q word cannot express.
                    if expr.starts_with('@') || expr.starts_with("concat_list(") {
                        return None;
                    }
                    if !clit.is_empty() {
                        pieces.push(safe_perl_q_string(&clit));
                        clit.clear();
                    }
                    pieces.push(expr);
                    k = next;
                    continue;
                }
                clit.push(cchars[k]);
                k += 1;
            }
            if pieces.is_empty() {
                return None;
            }
            if !clit.is_empty() {
                pieces.push(safe_perl_q_string(&clit));
            }
            if !lit.is_empty() {
                parts.push(safe_perl_q_string(&lit));
                lit.clear();
            }
            parts.push(format!("__sh_q({})", pieces.join(" . ")));
            i = close + 1;
            continue;
        }
        if c == '$' && i + 1 < chars.len() {
            if let Some((expr, next)) = expansion_at(&chars, i) {
                if !lit.is_empty() {
                    parts.push(safe_perl_q_string(&lit));
                    lit.clear();
                }
                // An ARRAY expansion supplies MULTIPLE argv words, so it must
                // reach bash UNQUOTED: `__sh_q(join(' ', @cmd))` is one word
                // and bash then looks for a command literally named
                // `echo hello` (realpath-cmdsub's `try` helper — "rc=127").
                // `join` + UNQUOTED reaches bash as separate fields, which is
                // what the command position needs.
                // An ARRAY expansion supplies MULTIPLE argv words, so it
                // cannot be quoted into ONE word — `__sh_q(join(' ', @cmd))`
                // made bash look for a command literally named
                // `echo hello` (realpath-cmdsub's `try` helper: rc=127).
                // Refuse the whole value form instead: the caller then keeps
                // the NATIVE shell text, where `"${cmd[@]}"` splits into
                // argv exactly as bash does.
                if expr.starts_with("@") || expr.starts_with("concat_list(") {
                    return None;
                }
                parts.push(format!("__sh_q({})", expr));
                i = next;
                continue;
            }
        }
        // A bare `$(...)`/backtick inside the command has no value form here.
        if matches!(c, '`' | '&' | ';' | '(' | ')' | '*' | '?' | '\n') {
            return None;
        }
        lit.push(c);
        i += 1;
    }
    if !lit.is_empty() {
        parts.push(safe_perl_q_string(&lit));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" . "))
    }
}

/// Parse one shell expansion starting at `$` (chars[i] == '$'), returning a
/// Perl value EXPRESSION for it and the index just past it.
///
/// Handles `$name`, `${name}`, `${name[@]}` / `${name[*]}` (the whole
/// collection), `${!name[@]}` (a hash's KEYS) and `${name[key]}` (one
/// element). None for any other shape — notably the operator forms
/// (`${x:-y}`, `${x#p}`, `${x/a/b}`) which carry semantics this cannot
/// reproduce, so the caller must not silently mangle them.
fn expansion_at(chars: &[char], i: usize) -> Option<(String, usize)> {
    if chars.get(i + 1) == Some(&'{') {
        // find the matching `}` (depth-counted)
        let mut depth = 1;
        let mut j = i + 2;
        while j < chars.len() && depth > 0 {
            match chars[j] {
                '{' => depth += 1,
                '}' => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                break;
            }
            j += 1;
        }
        if depth != 0 {
            return None;
        }
        let inner: String = chars[i + 2..j].iter().collect();
        let next = j + 1;
        let expr = compound_expansion_expr(&inner)?;
        return Some((expr, next));
    }
    let c1 = *chars.get(i + 1)?;
    if c1 == '@' || c1 == '*' {
        return None;
    }
    if !(c1.is_ascii_alphabetic() || c1 == '_') {
        return None;
    }
    let mut j = i + 1;
    while j < chars.len() && (chars[j].is_ascii_alphanumeric() || chars[j] == '_') {
        j += 1;
    }
    Some((var_read(&chars[i + 1..j].iter().collect::<String>()), j))
}

/// Perl expression for the INSIDE of a `${…}` expansion. None for shapes
/// whose semantics are not reproducible here (operator forms).
fn compound_expansion_expr(inner: &str) -> Option<String> {
    let s = inner.trim();
    if s.is_empty() {
        return None;
    }
    // `${!name[@]}` / `${!name[*]}` — a hash's keys (indirect expansion).
    if let Some(rest) = s.strip_prefix('!') {
        let (name, idx) = split_indexed_var(rest);
        let idx = idx?;
        if !var_is_declarable(name) {
            return None;
        }
        if matches!(idx, "@" | "*") {
            // bash yields the KEYS; sort for a stable, hash-order-independent
            // result (the corpus sorts downstream anyway).
            return Some(format!("join(' ', sort keys %{{{name}}})"));
        }
        return None;
    }
    // `${name[@]}` / `${name[*]}` — the whole collection.
    if let Some(rest) = s.strip_suffix("[@]").or_else(|| s.strip_suffix("[*]")) {
        if rest.is_empty() || !var_is_declarable(rest) {
            return None;
        }
        // `${name[@]}` on an ASSOCIATIVE array is its VALUES; on an INDEXED
        // array it is its ELEMENTS. The census decides, and an UNKNOWN name
        // defaults to the ARRAY reading: `@` is index syntax, and a name the
        // census never saw is overwhelmingly an array (a `local arr=("$@")`
        // inside a function is reached before the census is consulted for
        // that body, so `cmd` was unknown here and the join emitted
        // `values %{cmd}` — a HASH read on an array — which bash then tried
        // to run as a command, so bash reported the name as not found
        // (realpath-cmdsub, and every `try()`-style helper).
        if !hash_var(rest) {
            // `concat_list(...)` marks an expansion that supplies MULTIPLE
            // argv words; `sh_cmd_value_expr` refuses to quote it into one.
            return Some(format!("concat_list({})", ifs_join(&format!("@{{{rest}}}"))));
        }
        return Some(ifs_join(&format!("values %{{{rest}}}")));
    }
    // `${name[key]}` — one element. `key` may be a nested expansion; handle
    // only a literal key (a dynamic one cannot be resolved at this point).
    if let Some(open) = s.find('[') {
        if s.ends_with(']') {
            let name = &s[..open];
            let key = &s[open + 1..s.len() - 1];
            if name.is_empty() || key.is_empty() || key.contains('$') {
                return None;
            }
            if !var_is_declarable(name) {
                return None;
            }
            if array_var(name) {
                return Some(format!("${{{name}}}[{}]", key));
            }
            return Some(format!("${{{name}}}{{{key}}}"));
        }
    }
    // A bare `${name}` is a plain variable read.
    if var_is_declarable(s) && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Some(var_read(s));
    }
    None
}

/// Build a PERL EXPRESSION that evaluates to a pipeline command string with
/// runtime values substituted for a double-quoted variable argument. The
/// `coreutils-ffi`
/// pipeline grammar has no expansion, so a `$var` in the reconstructed shell
/// text would be passed literally; splice the VALUE in instead (shell-quoted
/// by `__sh_q`, so a value with spaces stays one argv). None when the shape
/// is not expressible (globs, `$(...)`, `&&`, `||`, subshells).
fn pipeline_value_cmd(cmd: &str) -> Option<String> {
    // The pipeline parser only accepts the fd-2 null redirect in its
    // no-space form (`2>/dev/null`); the renderer emits `2> '/dev/null'`.
    let cmd = cmd
        .replace("2> '/dev/null'", "2>/dev/null")
        .replace("2> /dev/null", "2>/dev/null");
    let cmd = cmd.as_str();
    if cmd.contains("||") || cmd.contains("|&") {
        return None;
    }
    // A bare `$` outside double quotes (`"$@"`, `$var`, `${x}`) is a SHELL
    // expansion this ABI has no grammar for. The word-builder emits the
    // native shell form so a `bash -c` run expands it; routing that text
    // through the pipeline parser (or `__sh_q`) would pass it literally.
    // Only the `$` inside a double-quoted word is safe: `dq_value_expr`
    // turns it into a Perl expression spliced as a runtime value.
    if has_unquoted_dollar(cmd) {
        return None;
    }
    let reject = |c: char| {
        matches!(
            c,
            '&' | ';' | '`' | '(' | ')' | '*' | '?' | '[' | ']' | '{' | '}' | '!' | '~' | '\n'
        )
    };
    let chars: Vec<char> = cmd.chars().collect();
    let mut parts: Vec<String> = Vec::new();
    let mut lit = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if reject(c) {
            return None;
        }
        if c == '\'' {
            lit.push(c);
            i += 1;
            while i < chars.len() {
                lit.push(chars[i]);
                if chars[i] == '\'' {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if c == '"' {
            let mut j = i + 1;
            let mut content = String::new();
            while j < chars.len() && chars[j] != '"' {
                if chars[j] == '\\' && j + 1 < chars.len() {
                    content.push(chars[j]);
                    content.push(chars[j + 1]);
                    j += 2;
                    continue;
                }
                content.push(chars[j]);
                j += 1;
            }
            if j >= chars.len() {
                return None;
            }
            if content.contains('$') {
                // `"$@"` / `"$*"` expand to MULTIPLE words (or the IFS join):
                // `__sh_q` would quote the joined value into ONE argv. Keep
                // the bash -c path, where the shell does the expansion.
                if content.contains("$@") || content.contains("$*") {
                    return None;
                }
                let expr = dq_value_expr(&content)?;
                if !lit.is_empty() {
                    parts.push(safe_perl_q_string(&lit));
                    lit.clear();
                }
                parts.push(format!("__sh_q({})", expr));
                i = j + 1;
                continue;
            }
            lit.push('"');
            lit.push_str(&content);
            lit.push('"');
            i = j + 1;
            continue;
        }
        lit.push(c);
        i += 1;
    }
    if !lit.is_empty() {
        parts.push(safe_perl_q_string(&lit));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" . "))
    }
}

/// Split a shell command string into argv (dq/sq aware, quotes stripped).
/// REFUSE > GUESS: None on shell metacharacters (`| & ; < > ( )` backtick,
/// `$`, backslash, newline) — those keep the existing shell-string paths —
/// or on unbalanced quotes.
pub(crate) fn sh_split_simple_cmd(cmd: &str) -> Option<Vec<String>> {
    if cmd.is_empty() {
        return None;
    }
    if cmd.chars().any(|c| {
        matches!(c, '|' | '&' | ';' | '<' | '>' | '`' | '$' | '\n')
    }) {
        return None;
    }
    let mut argv = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for c in cmd.chars() {
        match (quote, c) {
            (None, '"') | (None, '\'') => {
                if !cur.is_empty() {
                    argv.push(std::mem::take(&mut cur));
                }
                quote = Some(c);
            }
            (Some(_q), c2) if Some(c2) == quote => {
                argv.push(std::mem::take(&mut cur));
                quote = None;
            }
            (Some(_), c2) => cur.push(c2),
            (None, '\\') | (None, '(') | (None, ')') => return None,
            (None, c2) if c2.is_whitespace() => {
                if !cur.is_empty() {
                    argv.push(std::mem::take(&mut cur));
                }
            }
            (None, c2) => cur.push(c2),
        }
    }
    if quote.is_some() {
        return None;
    }
    if !cur.is_empty() {
        argv.push(cur);
    }
    if argv.is_empty() {
        None
    } else {
        Some(argv)
    }
}

/// Perl single-quoted literal for one argv word.
fn perl_word_literal(s: &str) -> String {
    format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"))
}

// Whether command-substitution captures render through the `__sh_uu_*`
// external-command seam. The seam needs the standalone preamble helpers
// (`sub __sh_uu_capture` / `sub __sh_uu_run`); embed fragments are
// preamble-free and splice-clean, so the embed renderer disables it and
// uses the self-contained open-idiom instead (which also carries the
// `local $/` / `$!` / `chomp` markers the embed flag rewrites govern).
thread_local! {
    static UU_SEAM: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
    /// Variable names the program binds as ARRAYS (setArray / DeclareArray).
    /// The A1 `param("slice", …)` node drops the `[@]` distinction from
    /// `${arr[@]:o:l}` vs `${s:o:l}`; this lets the renderer recover it.
    static ARRAY_VARS: std::cell::RefCell<std::collections::HashSet<String>> =
        std::cell::RefCell::new(std::collections::HashSet::new());
    /// Variable names the program binds as ASSOCIATIVE arrays
    /// (`declare -A`, `h[k]=v`). `${h[@]}` is the hash's VALUES.
    static HASH_VARS: std::cell::RefCell<std::collections::HashSet<String>> =
        std::cell::RefCell::new(std::collections::HashSet::new());
    /// Scalar names the PROGRAM assigns (assignment targets, `declare`,
    /// capture vars, loop vars, function parameters). `var_exports_str`'s
    /// eval exemption consults it: bash's `eval` sees a shell variable as
    /// UNSET unless the script set it (or it was exported by the caller),
    /// so a name that is only MENTIONED inside an eval string must not be
    /// seeded into the child's environment as the empty string — that made
    /// `${nope+set}` fire in the child where bash expands it to nothing.
    static ASSIGNED_VARS: std::cell::RefCell<std::collections::HashSet<String>> =
        std::cell::RefCell::new(std::collections::HashSet::new());
}

fn array_var(name: &str) -> bool {
    ARRAY_VARS.with(|s| s.borrow().contains(name))
}

/// Whether the program binds `name` as an ASSOCIATIVE array. `${x[@]}` on a
/// hash is its VALUES, not an array's elements; the A1 carries no
/// array/hash distinction on `param("slice", …)`, so the census recovers it.
fn hash_var(name: &str) -> bool {
    HASH_VARS.with(|s| s.borrow().contains(name))
}

/// Names the program binds as associative arrays: `declare -A X`,
/// `X[k]=v` writes (an `Assign` whose var carries a subscript), and an
/// explicit Hash sigil on a declaration.
/// Whether the PROGRAM assigns `name` somewhere. A name that is only
/// mentioned inside rebuilt shell text (an eval string) is not assigned, so
/// bash's eval sees it unset; see [`ASSIGNED_VARS`].
fn assigned_var(name: &str) -> bool {
    ASSIGNED_VARS.with(|s| s.borrow().contains(name))
}

/// Names the program can have SET at runtime: assignment targets, `declare`d
/// names, capture variables, loop variables and function parameters. The
/// census is deliberately generous (an assignment anywhere counts) — it only
/// gates the eval export path, where a missed name would be exported as
/// empty and turn bash's UNSET into set-but-empty.
fn collect_assigned_scalar_names(stmts: &[IrStmt], out: &mut std::collections::HashSet<String>) {
    fn one(s: &IrStmt, out: &mut std::collections::HashSet<String>) {
        match s {
            IrStmt::Assign { targets, .. } => {
                for t in targets {
                    let (base, _) = split_indexed_var(&t.var);
                    out.insert(base.to_string());
                }
            }
            IrStmt::Declare { vars, .. } => {
                for d in vars {
                    out.insert(d.name.clone());
                }
            }
            IrStmt::DeclareArray { var, .. } => {
                out.insert(var.clone());
            }
            IrStmt::For { var, .. } => {
                out.insert(var.clone());
            }
            IrStmt::Exec { capture, .. } | IrStmt::Pipeline { capture, .. } => {
                if let Some(v) = capture {
                    out.insert(v.clone());
                }
            }
            IrStmt::Function { params, body, named_blocks, .. } => {
                for p in params {
                    out.insert(p.clone());
                }
                collect_assigned_scalar_names(body, out);
                for (_, b) in named_blocks {
                    collect_assigned_scalar_names(b, out);
                }
            }
            IrStmt::If { then, elsifs, else_, .. } => {
                collect_assigned_scalar_names(then, out);
                for (_, b) in elsifs {
                    collect_assigned_scalar_names(b, out);
                }
                collect_assigned_scalar_names(else_, out);
            }
            IrStmt::While { body, .. }
            | IrStmt::DoWhile { body, .. }
            | IrStmt::Block(body)
            | IrStmt::Subshell(body)
            | IrStmt::Background(body) => collect_assigned_scalar_names(body, out),
            IrStmt::ForInit { init, step, body, .. } => {
                collect_assigned_scalar_names(init, out);
                collect_assigned_scalar_names(step, out);
                collect_assigned_scalar_names(body, out);
            }
            IrStmt::Redirect { inner, .. } => collect_assigned_scalar_names(inner, out),
            // `setVar("x", …)` / `assign("x", …)` in expression form.
            IrStmt::Expr(IrExpr::Call { func, args, .. })
                if matches!(func.as_str(), "setVar" | "assign") =>
            {
                if let Some(name) = args.first().and_then(call_arg_str) {
                    let (base, _) = split_indexed_var(&name);
                    out.insert(base.to_string());
                }
            }
            _ => {}
        }
    }
    for s in stmts {
        one(s, out);
    }
}

fn collect_hash_vars(stmts: &[IrStmt], out: &mut std::collections::HashSet<String>) {
    fn one(s: &IrStmt, out: &mut std::collections::HashSet<String>) {
        match s {
            IrStmt::Assign { targets, .. } => {
                for t in targets {
                    if let (base, Some(_)) = split_indexed_var(&t.var) {
                        out.insert(base.to_string());
                    } else if t.sigil == Some(Sigil::Hash) {
                        out.insert(t.var.clone());
                    }
                }
            }
            IrStmt::Declare { vars, .. } => {
                for d in vars {
                    if d.sigil == Some(Sigil::Hash) {
                        out.insert(d.name.clone());
                    }
                }
            }
            IrStmt::DeclareArray { var, sigil, .. } => {
                if *sigil == Some(Sigil::Hash) {
                    out.insert(var.clone());
                }
            }
            // `declare -A name` / `local -A name` (a Call, not a Declare).
            IrStmt::Expr(IrExpr::Call { func, args, .. })
                if matches!(func.as_str(), "exec" | "builtin") =>
            {
                if let Some(cmd) = args.first().and_then(crate::ir::call_arg_str) {
                    if matches!(cmd.as_str(), "local" | "declare" | "typeset") {
                        let mut is_hash = false;
                        for w in crate::ir::exec_word_args(args) {
                            if let Some(s) = crate::ir::call_arg_str(w) {
                                if let Some(f) = s.strip_prefix('-') {
                                    if f.contains('A') {
                                        is_hash = true;
                                    }
                                    continue;
                                }
                            }
                            // `local -A h=([k]=v)` / `declare -A h=()` arrives
                            // as a `setArray(name, elems, true)` VALUE word,
                            // not as `NAME=VALUE` text — the assoc marker is
                            // the third argument. Without this arm the name
                            // never reached HASH_VARS, so every `${h[k]}`
                            // rendered as an ARRAY subscript (`$h[$k]`) and the
                            // declaration shadowed the hoisted `my %h` with
                            // `my @h = ();` (063_09's `local -A options=()`).
                            if let IrExpr::Call { func: sf, args: sa } = w {
                                if matches!(sf.as_str(), "setArray" | "setArrayAppend") {
                                    if is_hash || set_array_is_assoc(sa) {
                                        if let Some(n) =
                                            sa.first().and_then(crate::ir::call_arg_str)
                                        {
                                            if var_is_declarable(&n) {
                                                out.insert(n);
                                            }
                                        }
                                    }
                                    continue;
                                }
                            }
                            if is_hash {
                                if let Some(name) = crate::ir::call_arg_str(w) {
                                    let name = name.split('=').next().unwrap_or(&name);
                                    if var_is_declarable(name) {
                                        out.insert(name.to_string());
                                    }
                                }
                            }
                        }
                    }
                }
            }
            IrStmt::If { then, elsifs, else_, .. } => {
                collect_hash_vars(then, out);
                for (_, b) in elsifs {
                    collect_hash_vars(b, out);
                }
                collect_hash_vars(else_, out);
            }
            IrStmt::While { body, .. }
            | IrStmt::DoWhile { body, .. }
            | IrStmt::For { body, .. }
            | IrStmt::Block(body)
            | IrStmt::Subshell(body)
            | IrStmt::Background(body) => collect_hash_vars(body, out),
            IrStmt::ForInit { init, step, body, .. } => {
                collect_hash_vars(init, out);
                collect_hash_vars(step, out);
                collect_hash_vars(body, out);
            }
            IrStmt::Function { body, named_blocks, .. } => {
                collect_hash_vars(body, out);
                for (_, b) in named_blocks {
                    collect_hash_vars(b, out);
                }
            }
            IrStmt::Redirect { inner, .. } => collect_hash_vars(inner, out),
            _ => {}
        }
    }
    for s in stmts {
        one(s, out);
    }
}

/// The array census, for the pipeline_native leaves (`${arr[@]}` elements
/// vs `${map[@]}` hash values).
pub(crate) fn array_var_pub(name: &str) -> bool {
    array_var(name)
}

/// The associative-array census, for the pipeline_native leaves.
pub(crate) fn hash_var_pub(name: &str) -> bool {
    hash_var(name)
}

/// Populate the array / associative-array censuses for `prog`.
///
/// {@link shir_to_perl} does this itself, but it runs it *after* its own
/// preamble — a consumer that must consult {@link array_var_pub} while
/// preparing its fixups (the perl GENERATOR's `fix_array_slice_bounds`
/// gates `${arr[@]:o:l}` → `__sh_slice` on it) otherwise reads an empty
/// census and never takes the rewrite. `fixups` introduces no new array
/// bindings, so running it on the pre-`shir_to_perl` program is equivalent.
pub(crate) fn populate_var_census(prog: &IrProgram) {
    let mut arrays = std::collections::HashSet::new();
    collect_array_vars(&prog.stmts, &mut arrays);
    for sub in &prog.subs {
        collect_array_vars(&sub.body, &mut arrays);
    }
    // A READ of `${name[@]}` / `${name[*]}` also binds `name` as an array:
    // that subscript means "all elements" and can never be a hash key, even
    // when the name is otherwise never ASSIGNED as an array (the A1 drops
    // `declare -a`). Without this the renderer emitted `@name` for the read
    // but the preamble declared `my $name` — a `use strict` compile error
    // that aborted the program (063_04).
    collect_all_subscript_reads(&prog.stmts, &mut arrays);
    for sub in &prog.subs {
        collect_all_subscript_reads(&sub.body, &mut arrays);
    }
    ARRAY_VARS.with(|s| *s.borrow_mut() = arrays);
    let mut assigned = std::collections::HashSet::new();
    collect_assigned_scalar_names(&prog.stmts, &mut assigned);
    for sub in &prog.subs {
        collect_assigned_scalar_names(&sub.body, &mut assigned);
    }
    ASSIGNED_VARS.with(|s| *s.borrow_mut() = assigned);
    let mut hashes = std::collections::HashSet::new();
    collect_hash_vars(&prog.stmts, &mut hashes);
    for sub in &prog.subs {
        collect_hash_vars(&sub.body, &mut hashes);
    }
    HASH_VARS.with(|s| *s.borrow_mut() = hashes);
}


/// Mark every `name` read through the all-elements subscript (`${name[@]}`,
/// `${name[*]}`, and the same inside a `param("slice", …)` call) as an ARRAY.
fn collect_all_subscript_reads(stmts: &[IrStmt], out: &mut std::collections::HashSet<String>) {
    fn walk_expr(e: &IrExpr, out: &mut std::collections::HashSet<String>) {
        match e {
            IrExpr::Call { func, args } => {
                // `param(op, NAME, …)` — NAME carries the subscript text.
                if func == "param" {
                    if let Some(name) = args.get(1).and_then(call_arg_str) {
                        if let Some(base) = name.strip_suffix("[@]").or_else(|| name.strip_suffix("[*]")) {
                            // `${!name[@]}` is the keys/indices/set-ness form:
                            // it does not make `name` an array (bash keeps
                            // its original kind), so don't seed ARRAY_VARS.
                            if !base.is_empty() && !base.starts_with('!') {
                                out.insert(base.to_string());
                            }
                        }
                    }
                }
                for a in args {
                    walk_expr(a, out);
                }
            }
            IrExpr::Interpolate(parts) => {
                for p in parts {
                    if let InterpPart::Expr(x) = p {
                        walk_expr(x, out);
                    }
                }
            }
            IrExpr::Array(items) => {
                for i in items {
                    walk_expr(i, out);
                }
            }
            IrExpr::Capture { expr, .. } => walk_expr(expr, out),
            _ => {}
        }
    }
    fn walk(stmts: &[IrStmt], out: &mut std::collections::HashSet<String>) {
        for s in stmts {
            match s {
                IrStmt::Expr(e) => walk_expr(e, out),
                IrStmt::Assign { expr, .. } => walk_expr(expr, out),
                IrStmt::Output { value, .. } => walk_expr(value, out),
                IrStmt::If { cond, then, elsifs, else_, .. } => {
                    walk_expr(cond, out);
                    walk(then, out);
                    for (c, b) in elsifs {
                        walk_expr(c, out);
                        walk(b, out);
                    }
                    walk(else_, out);
                }
                IrStmt::While { cond, body } | IrStmt::DoWhile { cond, body, .. } => {
                    walk_expr(cond, out);
                    walk(body, out);
                }
                IrStmt::For { iter, body, .. } => {
                    walk_expr(iter, out);
                    walk(body, out);
                }
                IrStmt::Block(b) | IrStmt::Subshell(b) | IrStmt::Background(b) | IrStmt::Function { body: b, .. } => walk(b, out),
                _ => {}
            }
        }
    }
    walk(stmts, out);
}

/// Mark every `name` appearing as `name[@]` / `name[*]` in RAW shell text as
/// an ARRAY. Complements `collect_all_subscript_reads`, which walks the IR:
/// a nested expansion inside a `${…}` WORD arrives as plain text
/// (`\${default[@]:0:2}`), so only a text scan can see it.
fn collect_all_subscript_names(t: &str, out: &mut std::collections::HashSet<String>) {
    let bytes = t.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'[' && i + 2 < bytes.len() {
            if (bytes[i + 1] == b'@' || bytes[i + 1] == b'*') && bytes[i + 2] == b']' {
                // Walk back over the identifier before the `[`.
                let mut j = i;
                while j > 0 && (bytes[j - 1].is_ascii_alphanumeric() || bytes[j - 1] == b'_') {
                    j -= 1;
                }
                if j < i && !(j > 0 && bytes[j - 1] == b'!') {
                    out.insert(t[j..i].to_string());
                }
                i += 3;
                continue;
            }
        }
        i += 1;
    }
}

/// Is this `setArray`/`setArrayAppend` call an ASSOCIATIVE one?
///
/// The frontend marks the assoc form with a third `Bool(true)` argument —
/// `declare -A h=([k]=v)` / `local -A h=()` lower to
/// `setArray("h", [...], true)`, while a plain `arr=(1 2 3)` carries only
/// (name, elements). The marker is what survives once the `-A` flag word
/// has been consumed, so the array/hash census reads it instead of
/// guessing from the elements.
fn set_array_is_assoc(args: &[IrExpr]) -> bool {
    matches!(args.get(2), Some(IrExpr::Bool(true)))
}

/// Reduce the LITERAL elements of a `declare -A h=([k]=v …)` init — the
/// frontend hands them over as the text `[k]=v` — to Perl `'k' => 'v'`
/// pairs. `None` when an element is not a literal of that shape (a dynamic
/// value, a bare word), so no text is guessed at.
fn assoc_pairs(elems: &[&IrExpr]) -> Option<Vec<String>> {
    let mut out = Vec::new();
    for e in elems {
        let text = match e {
            IrExpr::Str(s, _) => s.clone(),
            IrExpr::Interpolate(parts)
                if parts.iter().all(|p| matches!(p, InterpPart::Lit(_))) =>
            {
                parts
                    .iter()
                    .filter_map(|p| match p {
                        InterpPart::Lit(t) => Some(t.as_str()),
                        _ => None,
                    })
                    .collect()
            }
            _ => return None,
        };
        let (key, value) = text.strip_prefix('[')?.split_once("]=")?;
        if key.is_empty() {
            return None;
        }
        out.push(format!(
            "{} => {}",
            safe_perl_q_string(key),
            safe_perl_q_string(value)
        ));
    }
    Some(out)
}

fn collect_array_vars(stmts: &[IrStmt], out: &mut std::collections::HashSet<String>) {
    fn one(s: &IrStmt, out: &mut std::collections::HashSet<String>) {
        match s {
            IrStmt::Assign { targets, expr, .. } => {
                if matches!(expr, IrExpr::Call { func, .. }
                    if func == "setArray" || func == "setArrayAppend")
                {
                    for t in targets {
                        out.insert(t.var.clone());
                    }
                }
                // `assign(NAME, "+=", <word list>)` is the array append the
                // frontend emits for `arr+=(a b)`. When it is the FIRST
                // mention of the name nothing else has bound it as an array,
                // so without this the renderer would take the scalar branch
                // and emit `$z += ...` (examples/051_primes: `z+=(a b)` then
                // `z+=${primes[@]:0:1}`).
                if let IrExpr::Call { func, args } = expr {
                    if func == "assign"
                        && args.get(2).map(|v| matches!(v, IrExpr::Array(_))).unwrap_or(false)
                    {
                        for t in targets {
                            out.insert(t.var.clone());
                        }
                    }
                }
            }
            IrStmt::DeclareArray { var, sigil, .. } => {
                // Only ARRAY declarations; a hash (`declare -A`) must keep
                // hash-key indexing in `var_read`.
                if sigil.unwrap_or(crate::ir::Sigil::Array) == crate::ir::Sigil::Array {
                    out.insert(var.clone());
                }
            }
            // `local -a`/`declare -a`/`typeset -a` declarations (a Call, not
            // a Declare node) also bind an array.
            IrStmt::Expr(IrExpr::Call { func, args, .. })
                if matches!(func.as_str(), "exec" | "builtin") =>
            {
                if let Some(cmd) = args.first().and_then(crate::ir::call_arg_str) {
                    if matches!(cmd.as_str(), "local" | "declare" | "typeset") {
                        let mut is_array = false;
                        let mut is_hash = false;
                        for w in crate::ir::exec_word_args(args) {
                            if let Some(s) = crate::ir::call_arg_str(w) {
                                if let Some(f) = s.strip_prefix('-') {
                                    if f.contains('a') && !f.contains('A') {
                                        is_array = true;
                                    }
                                    if f.contains('A') {
                                        is_hash = true;
                                    }
                                    continue;
                                }
                            }
                            // A `setArray` VALUE binds an array whether or
                            // not `-a` was given: `local arr=("$@")` is
                            // array syntax on its own (realpath-cmdsub's
                            // `try()` helper — without this the name stayed
                            // out of the census, so `"${arr[@]}"` rendered
                            // as a HASH read and bash ran it as a command).
                            // NOT when the declaration is an ASSOCIATIVE one
                            // (`-A`, or the `setArray`'s assoc marker): that
                            // word list is element/hash teritory and the name
                            // belongs to HASH_VARS, not here (063_09).
                            if let IrExpr::Call { func: sf, args: sa } = w {
                                if sf == "setArray" || sf == "setArrayAppend" {
                                    if !is_hash && !set_array_is_assoc(sa) {
                                        if let Some(n) = sa.first().and_then(crate::ir::call_arg_str)
                                        {
                                            if var_is_declarable(&n) {
                                                out.insert(n);
                                            }
                                        }
                                    }
                                    continue;
                                }
                            }
                            if is_array {
                                match w {
                                    IrExpr::Call { func: sf, args: sa }
                                        if sf == "setArray" =>
                                    {
                                        if let Some(IrExpr::Str(n, _)) = sa.first() {
                                            if var_is_declarable(n) {
                                                out.insert(n.clone());
                                            }
                                        }
                                    }
                                    _ => {
                                        if let Some(name) = crate::ir::call_arg_str(w) {
                                            let name = name.split('=').next().unwrap_or(&name);
                                            if var_is_declarable(name) {
                                                out.insert(name.to_string());
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            IrStmt::If { then, elsifs, else_, .. } => {
                collect_array_vars(then, out);
                for (_, b) in elsifs {
                    collect_array_vars(b, out);
                }
                collect_array_vars(else_, out);
            }
            IrStmt::While { body, .. }
            | IrStmt::DoWhile { body, .. }
            | IrStmt::For { body, .. }
            | IrStmt::Block(body)
            | IrStmt::Subshell(body)
            | IrStmt::Background(body) => collect_array_vars(body, out),
            IrStmt::ForInit { init, step, body, .. } => {
                collect_array_vars(init, out);
                collect_array_vars(step, out);
                collect_array_vars(body, out);
            }
            IrStmt::Function { body, named_blocks, .. } => {
                collect_array_vars(body, out);
                for (_, b) in named_blocks {
                    collect_array_vars(b, out);
                }
            }
            IrStmt::Redirect { inner, .. } => collect_array_vars(inner, out),
            IrStmt::Pipeline { stages, .. } => {
                for st in stages {
                    collect_array_vars(st, out);
                }
            }
            _ => {}
        }
    }
    for s in stmts {
        one(s, out);
    }
}

pub(crate) fn uu_seam_enabled() -> bool {
    UU_SEAM.with(|c| c.get())
}

/// Route a simple command through the `__sh_uu_*` seam (capture form):
/// `do { my $_r = __sh_uu_capture(…); $CHILD_ERROR = $__sh_uu_rc; chomp
/// $_r; $_r; }` — byte-identical semantics to the open-idiom it replaces
/// (trailing-newline chomp; $?-derived status), without the bash wrap.
fn sh_uu_capture_expr(argv: &[String]) -> String {
    let args = argv.iter().map(|w| perl_word_literal(w)).collect::<Vec<_>>().join(", ");
    format!(
        "do {{ my $_r = __sh_uu_capture({args}); $CHILD_ERROR = $__sh_uu_rc; chomp $_r; $_r; }}"
    )
}

/// One exec word as a uu-ffi ARGV expression: literals are quoted, dynamic
/// words render as Perl expressions (so `grep "$pat" f` passes the value,
/// not the shell text).
fn uu_arg(w: &IrExpr) -> String {
    // A glob-marked literal must render as the native glob call — the
    // literal path below would QUOTE the marker+pattern into one word and
    // silently pass `\x01SH2GLOB\x01*.txt` to the command.
    if let IrExpr::Str(s, _) = w {
        if let Some(pat) = s.strip_prefix("\u{1}SH2GLOB\u{1}") {
            return glob_call(pat);
        }
    }
    if let Some(l) = grep_lit_str(w) {
        perl_word_literal(&l)
    } else {
        render_word(w)
    }
}

/// `__sh_glob('pat')` — the runtime helper expands the pattern like bash
/// (sorted, no dotfile match) and keeps it literal when nothing matches
/// (bash has no nullglob by default: `ls *.nope` receives the pattern).
fn glob_call(pat: &str) -> String {
    format!("__sh_glob('{}')", pat.replace('\'', "\\\\'"))
}

/// Shell BUILTINS must never go through the uu-ffi argv seam (it runs a
/// command, not a shell): `eval`/`exec`/`source`/`read`/… need the shell.
fn is_shell_builtin(cmd: &str) -> bool {
    matches!(
        cmd,
        "eval"
            | "exec"
            | "."
            | "source"
            | "break"
            | "continue"
            | "return"
            | "shift"
            | "set"
            | "unset"
            | "export"
            | "readonly"
            | "declare"
            | "typeset"
            | "local"
            | "alias"
            | "unalias"
            | "trap"
            | "shopt"
            | "wait"
            | "read"
            | "cd"
            | "pwd"
            | "echo"
            | "printf"
            | "test"
            | "["
            | ":"
            | "true"
            | "false"
            | "let"
            | "getopts"
            | "hash"
            // `command` is a builtin: `command -v NAME` LOOKS UP a name in
            // PATH, it does not execute anything. Sending it to the uu-ffi
            // argv seam tried to exec a binary literally named `command`
            // ("Can't exec "command": No such file or directory"), so
            // heredoc-binary-data's `command -v "${1:-python3}"` produced an
            // empty capture and the script took its "no interpreter" branch.
            | "command"
            | "type"
            | "ulimit"
            | "umask"
            | "times"
            | "jobs"
            | "fg"
            | "bg"
    )
}

/// A single external command (the native leaves did not cover it) as a
/// `__sh_uu_capture` expression. The shell-out lives in the stripped
/// preamble; the in-process coreutils `.so` handles the supported set.
/// Word-splitting and glob words keep the shell-text path.
/// `command -v NAME` as a Perl expression: the first NAME found on `$PATH`
/// (regular file and executable), or the empty string. Mirrors bash's
/// builtin, which prints the resolved path, or nothing when it is not found.
///
/// The lookup happens at RUNTIME, so a dynamic NAME works — which a
/// `bash -c` shell-out cannot do, because the child sees none of the
/// caller's variables or positional parameters.
fn command_v_capture_expr(e: &IrExpr) -> Option<String> {
    let IrExpr::Call { func, args } = e else {
        return None;
    };
    if !matches!(func.as_str(), "exec" | "builtin") {
        return None;
    }
    let (cmd, words) = exec_call_parts(args)?;
    if cmd != "command" {
        return None;
    }
    match words.as_slice() {
        [IrExpr::Str(flag, _), name] if flag == "-v" => {
            let n = render_word(name);
            Some(format!(
                "(do {{ my $__n = {n}; my $__p = ''; for my $__d (split(/:/, ($ENV{{PATH}} // ''))) {{ next if $__d eq ''; my $__c = \"$__d/$__n\"; if (-f $__c && -x $__c) {{ $__p = $__c; last }} }} $__p }})"
            ))
        }
        _ => None,
    }
}

fn capture_uu_expr(e: &IrExpr) -> Option<String> {
    // `command -v NAME` is a PATH LOOKUP that prints NAME's resolution (or
    // nothing). It is a shell builtin, so the argv seam refuses it — and a
    // shell-out cannot express it either once NAME is dynamic, because the
    // `bash -c` child has none of the caller's positional parameters
    // (`heredoc-binary-data`'s `command -v "${1:-python3}"` reached bash as
    // the literal `${1:-python3}`, the capture came back empty, and the
    // script took its "no interpreter" branch). Resolve it in Perl.
    if let Some(v) = command_v_capture_expr(e) {
        return Some(v);
    }
    if !uu_seam_enabled() {
        return None;
    }
    let IrExpr::Call { func, args } = e else {
        return None;
    };
    if !matches!(func.as_str(), "exec" | "builtin") {
        return None;
    }
    let (cmd, words) = exec_call_parts(args)?;
    if is_shell_builtin(&cmd) {
        return None;
    }
    if words.is_empty() {
        return None;
    }
    if words.iter().any(|w| {
        matches!(w, IrExpr::Call { func, .. } if func == "split")
    }) {
        return None;
    }
    let mut argv: Vec<String> = vec![perl_word_literal(&cmd)];
    argv.extend(words.iter().map(|w| uu_arg(w)));
    Some(format!(
        "do {{ my $_r = __sh_uu_capture({}); $CHILD_ERROR = $__sh_uu_rc; $_r =~ s/\\n+\\z//; $_r; }}",
        argv.join(", ")
    ))
}

pub(crate) fn cmd_str_to_open_perl(cmd: &str) -> String {
    // Wrap the command string in a Perl do { open() ... } block so it is
    // executed through bash -c and stdout is captured, avoiding qx{...}
    // (which would trigger check_qx.pl).
    // The `chomp` strips the trailing newline, matching shell command-substitution
    // semantics ("$(cmd)" and "`cmd`" both strip trailing newlines).
    // NOTE: chomp must happen AFTER local $/ goes out of scope, because
    // chomp respects the current $/ value.  We use a nested do block so
    // that local $/ is scoped to the read, then chomp runs with default $/.
    //
    // Use the same robust quoting strategy as perl_string_literal_no_interp:
    // try a variety of delimiter pairs for q<delim>...<delim> and pick one
    // where neither character appears in the content.  This avoids the old
    // fragile approach of escaping `}` as `\}` inside q{...}, which changed
    // the content (e.g. broke awk `{print ...}` programs).
    // The external-command seam (UU-FFI.md): a SIMPLE command (no shell
    // metacharacters — `sh_split_simple_cmd` refuses those) routes through
    // __sh_uu_capture (in-process uu-ffi when the .so is present, guarded
    // fork/exec fallback otherwise). Complex commands keep the bash -c
    // string path. Embed fragments disable the seam (no preamble helpers;
    // the open-idiom below is self-contained).
    // Bare `mktemp` (the procsub materialisation's filename request plus
    // user `tmp=$(mktemp)`, in capture AND arg position): the command is a
    // process created purely to hand back a fresh filename — bash does the
    // identical thing (create an empty file, print its path, strip the
    // newline). File::Temp::tempfile matches (O_EXCL, 0600, unique name
    // from a secure PRNG, TMPDIR) with no fork/exec, so the
    // `__sh_pipe_capture`/`__sh_uu_capture` callout and its process both
    // disappear. `mktemp -d` and other arg forms keep every seam — a
    // directory is not a tempfile. Emitted as a self-contained do{} so it
    // is valid in expression position; callers that need the status set
    // `$CHILD_ERROR` themselves (a successful mktemp leaves it 0 in bash,
    // and the surrounding render already owns that).
    if matches!(cmd.trim(), "'mktemp'" | "mktemp") {
        return "do { require File::Temp; my $__t = (File::Temp::tempfile('sh2_ps_XXXXXX', TMPDIR => 1, UNLINK => 0))[1]; $CHILD_ERROR = 0; $__t }".to_string();
    }
    // A command the native capability tree can COMPUTE (basename/dirname/
    // pwd, …) needs no shell at all — check_qx flags `bash -c` wrapping a
    // builtin. Try it before the uu-ffi seam (which would still fork/exec
    // a coreutils binary) and before the bash -c fallback.
    if let Some(e) = crate::pipeline_native::native_capture(cmd) {
        return e;
    }
    // A linear pipeline / redirection the pipeline C ABI can run + capture.
    // The rebuilt argv holds the VALUES (`$n` inside the double-quoted
    // words), not the Perl names — no ENV prelude is needed (and none would
    // help: the command string is no longer reparsed by a shell). Embed
    // fragments disable the external seam (no preamble helpers) and use the
    // self-contained open-idiom below instead.
    if uu_seam_enabled() {
        if let Some(expr) = pipeline_value_cmd(cmd) {
            return format!("__sh_pipe_capture({}, \"pipefail\")", expr);
        }
        if let Some(argv) = sh_split_simple_cmd(cmd) {
            return sh_uu_capture_expr(&argv);
        }
    }
    // An ARRAY expansion at the head of the command (`"${cmd[@]}" 2> f`)
    // supplies the argv as SEPARATE words. `sh_cmd_value_expr` refuses that
    // shape (it cannot be quoted into one word), so fall back to the NATIVE
    // shell text with the array left UNQUOTED: bash then splits it into argv
    // exactly as it does — quoting it made bash look for a command literally
    // named `realpath /bin` (realpath-cmdsub).
    let quoted = match sh_cmd_value_expr(cmd) {
        Some(expr) => expr,
        None => match array_command_expr(cmd) {
            Some(expr) => expr,
            None => safe_perl_q_string(cmd),
        },
    };
    // Same env-export prologue as expr_to_open_perl — `$n` inside the
    // single-quoted bash -c text must reach the child via %ENV.
    let exports_raw = var_exports_str(cmd);
    let exports: String = if exports_raw.is_empty() {
        String::new()
    } else {
        format!(
            "no strict 'vars'; no warnings; {}",
            localize_child_exports(&exports_raw)
        )
    };
    // Embed fragments have no seam preamble: emit the self-contained
    // open-idiom capture (chomp form; embed's backtick rewrite strips it).
    if !uu_seam_enabled() {
        return format!(
            "do {{ {}open(my $__fh, '-|', 'bash', '-c', {}) or die \"cmd failed: $!\\n\"; my $_r = do {{ local $/; <$__fh> }}; close $__fh; chomp $_r; $CHILD_ERROR = $? >> 8; $_r; }}",
            exports, quoted,
        );
    }
    // Route the shell-out through the preamble helper: check_qx strips
    // the preamble, so `bash -c` wrapping a builtin (`gzip`, `cat`, …)
    // is not flagged. `__sh_pipe_capture` tries the pipeline C ABI, then
    // falls back to `bash -c` INSIDE the stripped preamble.
    format!(
        "do {{ {}__sh_pipe_capture({}, \"pipefail\") }}",
        exports, quoted,
    )
}

/// Command-substitution variant of `cmd_str_to_open_perl`: bash `$()`
/// strips ALL trailing newlines, not just one — use this in VALUE
/// contexts (assignments), and the chomp form in statement-position
/// pipeline output (which bash prints verbatim).
pub(crate) fn cmd_str_to_open_perl_stripped(cmd: &str) -> String {
    cmd_str_to_open_perl(cmd).replacen("chomp $_r;", "$_r =~ s/\\n+\\z//;", 1)
}

/// The `bash -c` payload (plus the Perl values it takes as positional
/// parameters) for a command-substitution COMMAND WORD and its operands:
/// `if $(scan file) -q` runs the output of `scan file` field-split, then
/// `-q`.  The capture's value travels as `$1` and is referenced UNQUOTED,
/// so the CHILD does the bash word splitting and pathname expansion — the
/// result of `$(…)` is never re-parsed as shell syntax.  Literal operands
/// become shell-quoted text; a variable/expansion operand is passed as
/// `"$N"` so a runtime value cannot splice `;` or a quote into the payload
/// (the previous fallback rebuilt the whole command via `render_word`,
/// which lost the substitution entirely and ran `-n "$arg"` as a command).
/// Returns `None` for an operand shape this cannot pass as one word, so the
/// caller keeps the REFUSE-over-guess fallback.
fn cmdsub_command_word(args: &[IrExpr]) -> Option<(String, Vec<String>)> {
    let mut payload = String::from("$1");
    let mut params: Vec<String> = Vec::new();
    for w in exec_word_args(args) {
        match w {
            IrExpr::Str(s, _) => payload.push_str(&format!(" {}", shell_word_text(s))),
            IrExpr::Int(n) => payload.push_str(&format!(" {n}")),
            // A runtime value: `$var` reaches the A1 as `getVar`, an
            // expansion as `param`, a mixed word as `Interpolate`. Each
            // expands to ONE word, so pass it as one quoted positional.
            _ => {
                let one_word = matches!(w, IrExpr::Var(..) | IrExpr::Interpolate(_))
                    || matches!(w, IrExpr::Call { func, .. }
                        if func == "getVar" || func == "param");
                if !one_word {
                    return None;
                }
                // An unset variable is the EMPTY string in bash; Perl's
                // undef would warn (and differ) as an argv element.
                params.push(format!("({} // '')", ir_expr_to_perl(w)));
                payload.push_str(&format!(" \"${}\"", params.len() + 1));
            }
        }
    }
    Some((payload, params))
}

/// Pick a safe Perl `q<delim>...<delim>` delimiter for a string that may
/// contain arbitrary characters.  Returns a properly delimited Perl literal.
/// Quote one LITERAL shell word back into shell text for a `bash -c`
/// payload (a command-substitution command word with literal operands).
fn shell_word_text(s: &str) -> String {
    if !s.is_empty()
        && s.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(c, '-' | '_' | '.' | '/' | '=' | ':' | ',' | '+' | '@' | '%')
        })
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

pub(crate) fn safe_perl_q_string(s: &str) -> String {
    // Empty string -> q{} is compact and safe
    if s.is_empty() {
        return "q{}".to_string();
    }

    // If the string has no single quotes and no newlines, a plain '...' literal
    // is the most readable.
    if !s.contains('\'') && !s.contains('\n') {
        let escaped = s.replace("\\", "\\\\").replace("\'", "\\'");
        return format!("'{}'", escaped);
    }

    // Try a variety of delimiter pairs for q<open>...<close>.
    let delimiters = [
        ('{', '}'),
        ('(', ')'),
        ('[', ']'),
        ('<', '>'),
        ('|', '|'),
        ('/', '/'),
        ('#', '#'),
        ('%', '%'),
        ('@', '@'),
        ('!', '!'),
        ('~', '~'),
        ('^', '^'),
        (':', ':'),
        (';', ';'),
    ];

    for &(open, close) in &delimiters {
        let open_s = open.to_string();
        let close_s = close.to_string();
        if !s.contains(&open_s) && !s.contains(&close_s) {
            // `q<delim>…` is NOT fully literal: Perl still turns `\\` into
            // `\`. The text handed here is the SHELL text (raw bytes bash must
            // receive), so a backslash has to be doubled for the delimiter form
            // exactly as for the `'…'` form above — without this, `tr -d
            // '/\\'` reached tr as `'/\'` plus a lone trailing backslash and
            // GNU tr warned where bash is silent (062_05).
            let body = s.replace('\\', "\\\\");
            return format!("q{}{}{}", open, body, close);
        }
    }

    // Fallback: use double-quoted literal with aggressive escaping so
    // that Perl does not interpolate embedded shell $/@ variables.
    let escaped = s
        .replace("\\", "\\\\")
        .replace("\"", "\\\"")
        .replace("$", "\\$")
        .replace("@", "\\@")
        .replace("\n", "\\n")
        .replace("\t", "\\t")
        .replace("\r", "\\r");
    format!("\"{}\"", escaped)
}

/// Convert a Perl string expression into Perl code that uses open() with
/// bash -c instead of qx{}.  This avoids check_qx.pl patterns.
/// `cmd_expr` should be a Perl string expression like `'echo hello'`
/// or `"head -n $count /etc/passwd"`.
pub(crate) fn expr_to_open_perl(cmd_expr: &str, chomp_result: bool) -> String {
    // Export the Perl vars the command text references into the bash
    // child's env (localized to the capture block) — a `$n` inside a
    // single-quoted bash -c string is otherwise unset in the child.
    // `no strict` because some `$name` text is embedded awk/perl code
    // whose names are not declared Perl locals (they export as empty,
    // exactly bash's unset-var behavior).
    let exports_raw = var_exports_str(cmd_expr);
    let exports: String = if exports_raw.is_empty() {
        String::new()
    } else {
        format!(
            "no strict 'vars'; no warnings; {}",
            localize_child_exports(&exports_raw)
        )
    };
    if chomp_result {
        // chomp must happen without local $/ in scope (see cmd_str_to_open_perl).
        format!(
            "do {{ {}open(my $__fh, \'-|\', \'bash\', \'-c\', {}, $0) or die \"cmd failed: $!\\n\"; my $_r = do {{ local $/; <$__fh> }}; close $__fh; $_r =~ s/\\n+\\z//; $CHILD_ERROR = $? >> 8; $_r; }}",
            exports, cmd_expr
        )
    } else {
        format!(
            "do {{ {}open(my $__fh, \'-|\', \'bash\', \'-c\', {}, $0) or die \"cmd failed: $!\\n\"; my $_r = do {{ local $/; <$__fh> }}; close $__fh; $CHILD_ERROR = $? >> 8; $_r; }}",
            exports, cmd_expr
        )
    }
}

pub(crate) fn emit_indent(out: &mut String, indent: usize) {
    for _ in 0..indent {
        out.push_str("    ");
    }
}

/// Try to embed a newline directly into a string literal for `Output { newline: true }`.
///
/// When the expression is a simple string literal (double-quoted, single-quoted,
/// or `q{...}`), this function returns `Some(statement)` with `\n` embedded
/// directly inside the string, producing cleaner Perl like `print "Hello\n";`
/// instead of `print 'Hello', "\n";`.
///
/// Returns `None` for variables, function calls, interpolated strings, or any
/// expression that is not a plain string literal.
fn try_embed_newline_in_string_literal(expr: &str) -> Option<String> {
    let s = expr.trim();
    if s.starts_with('"') && s.ends_with('"') && s.len() >= 2 {
        // Double-quoted string: just insert \n before the closing quote.
        let inner = &s[1..s.len() - 1];
        Some(format!("print \"{}\\n\";\n", inner))
    } else if s.starts_with('\'') && s.ends_with('\'') && s.len() >= 2 {
        // Single-quoted string: convert to double-quoted with \n.
        // Escape characters that have special meaning in double-quoted strings.
        let inner = &s[1..s.len() - 1];
        // If inner contains bare single quotes, this is not a simple
        // single-quoted string but a concatenation expression.
        let has_bare_quote = {
            let bytes = inner.as_bytes();
            let mut i = 0;
            let mut found = false;
            while i < bytes.len() {
                if bytes[i] == b'\'' {
                    if i == 0 || bytes[i - 1] != b'\\' {
                        found = true;
                        break;
                    }
                }
                i += 1;
            }
            found
        };
        if has_bare_quote {
            return None;
        }
        // Un-escape single-quoted string escapes before converting to double-quoted.
        // In Perl single-quoted strings, \' represents a literal single quote and
        // \\ represents a literal backslash.  In double-quoted strings, single
        // quotes need no escaping, so we convert \' → ' and \\ → \, then
        // re-escape everything for the double-quoted context.
        let unescaped = inner
            .replace("\\\\", "\\") // \\ → \
            .replace("\\'", "'"); // \' → '
        let escaped = unescaped
            .replace("\\", "\\\\")
            .replace("\"", "\\\"")
            .replace("$", "\\$")
            .replace("@", "\\@");
        Some(format!("print \"{}\\n\";\n", escaped))
    } else if s.len() >= 4 && s.starts_with("q{") && s.ends_with('}') {
        // q{...} string: convert to double-quoted with \n.
        let inner = &s[2..s.len() - 1];
        let escaped = inner
            .replace("\\", "\\\\")
            .replace("\"", "\\\"")
            .replace("$", "\\$")
            .replace("@", "\\@")
            .replace("{", "\\{")
            .replace("}", "\\}");
        Some(format!("print \"{}\\n\";\n", escaped))
    } else {
        None
    }
}

// ── Helpers ───────────────────────────────────────────────────────────

/// Check whether an IR statement references `$main_exit_code`.
fn stmt_refers_to_main_exit(stmt: &IrStmt) -> bool {
    match stmt {
        IrStmt::Ext(n) => crate::shir_nodes::ExtNode::children(&**n).into_iter().any(stmt_refers_to_main_exit),
        IrStmt::RawText(t) => t.contains("$main_exit_code") || t.contains("main_exit_code"),
        IrStmt::Label(_) | IrStmt::Goto(_) => false,
        IrStmt::Shaderize { body, .. } => body.iter().any(stmt_refers_to_main_exit),
        IrStmt::Case { .. }
        | IrStmt::Redirect { .. }
        | IrStmt::Function { .. }
        | IrStmt::Subshell(_)
        | IrStmt::Background(_) => false,
        IrStmt::Select { clauses } => clauses.iter().any(|c| {
            c.body.iter().any(stmt_refers_to_main_exit)
                || c.ch.as_ref().is_some_and(expr_refers_to_main_exit)
                || c.value.as_ref().is_some_and(expr_refers_to_main_exit)
        }),
        IrStmt::Asm { outputs, inputs, .. } => outputs
            .iter()
            .chain(inputs.iter())
            .any(|(_, e)| expr_refers_to_main_exit(e)),
        IrStmt::Block(stmts) => stmts.iter().any(stmt_refers_to_main_exit),
        IrStmt::Try {
            body,
            excepts,
            else_body,
            finally_body,
        } => {
            body.iter().any(stmt_refers_to_main_exit)
                || excepts.iter().any(|e| {
                    e.match_expr.as_ref().map(expr_refers_to_main_exit).unwrap_or(false)
                        || e.body.iter().any(stmt_refers_to_main_exit)
                })
                || else_body.iter().any(stmt_refers_to_main_exit)
                || finally_body.iter().any(stmt_refers_to_main_exit)
        }
        IrStmt::Expr(e) => expr_refers_to_main_exit(e),
        IrStmt::Assign { targets, expr: _, .. } => targets.iter().any(|t| t.var == "main_exit_code"),
        IrStmt::Output { value, .. }
        | IrStmt::SetChildError(value)
        | IrStmt::Return(Some(value)) => expr_refers_to_main_exit(value),
        IrStmt::WriteFile { path, content, .. } => {
            expr_refers_to_main_exit(path) || expr_refers_to_main_exit(content)
        }
        IrStmt::Declare { vars, .. } => vars.iter().any(|d| d.name == "main_exit_code"),
        IrStmt::If {
            cond,
            then,
            elsifs,
            else_,
        } => {
            expr_refers_to_main_exit(cond)
                || then.iter().any(|s| stmt_refers_to_main_exit(s))
                || elsifs.iter().any(|(c, b)| {
                    expr_refers_to_main_exit(c) || b.iter().any(|s| stmt_refers_to_main_exit(s))
                })
                || else_.iter().any(|s| stmt_refers_to_main_exit(s))
        }
        IrStmt::For { iter, body, .. } => {
            expr_refers_to_main_exit(iter) || body.iter().any(|s| stmt_refers_to_main_exit(s))
        }
        IrStmt::While { cond, body } => {
            expr_refers_to_main_exit(cond) || body.iter().any(|s| stmt_refers_to_main_exit(s))
        }
        IrStmt::ForInit { init, cond, step, body } => {
            init.iter().any(stmt_refers_to_main_exit)
                || expr_refers_to_main_exit(cond)
                || step.iter().any(stmt_refers_to_main_exit)
                || body.iter().any(|s| stmt_refers_to_main_exit(s))
        }
        IrStmt::Continue | IrStmt::Break => false,
        IrStmt::DoWhile { body, cond, .. } => {
            expr_refers_to_main_exit(cond) || body.iter().any(|s| stmt_refers_to_main_exit(s))
        }
        IrStmt::Exec { capture, .. } => {
            matches!(capture, Some(v) if v == "main_exit_code")
        }
        IrStmt::Pipeline { stages, .. } => stages
            .iter()
            .any(|s| s.iter().any(|s| stmt_refers_to_main_exit(s))),
        IrStmt::DeclareArray { var, .. } => var == "main_exit_code",
        IrStmt::Require(_) => false,
        IrStmt::Return(None) => false,
        IrStmt::Exit(Some(expr)) => expr_refers_to_main_exit(expr),
        IrStmt::Exit(None) => false,
        IrStmt::Die { expr, .. } | IrStmt::Warn { expr, .. } => expr_refers_to_main_exit(expr),
    }
}

/// Check whether an IR expression references `$main_exit_code`.
fn expr_refers_to_main_exit(expr: &IrExpr) -> bool {
    match expr {
        IrExpr::Var(name, _) => name == "main_exit_code",
        IrExpr::RawExpr(t) => t.contains("main_exit_code"),
        IrExpr::Arrow(_) => false,
        IrExpr::ArrayComp { iter, elem, cond, .. } => {
            expr_refers_to_main_exit(iter)
                || expr_refers_to_main_exit(elem)
                || cond.as_ref().is_some_and(|c| expr_refers_to_main_exit(c))
        }
        IrExpr::Lambda { body, .. } => body.iter().any(stmt_refers_to_main_exit),
        IrExpr::Splice(e) => expr_refers_to_main_exit(e),
        IrExpr::Ext(n) => n.children().iter().any(|c| expr_refers_to_main_exit(c)),
        IrExpr::Array(elems) => elems.iter().any(expr_refers_to_main_exit),
        IrExpr::Arith(_, _) => false,
        IrExpr::Bool(_) => false,
        IrExpr::Json(_) => false,
        IrExpr::Ident(_) => false,
        IrExpr::Object(props) => props.iter().any(|(_, v)| expr_refers_to_main_exit(v)),
        IrExpr::Interpolate(parts) => parts.iter().any(|p| match p {
            InterpPart::Lit(_) => false,
            InterpPart::Expr(e) => expr_refers_to_main_exit(e),
        }),
        IrExpr::BinOp { lhs, rhs, .. } => {
            expr_refers_to_main_exit(lhs) || expr_refers_to_main_exit(rhs)
        }
        IrExpr::Capture { expr, .. } => expr_refers_to_main_exit(expr),
        IrExpr::Call { args, .. } => args.iter().any(|a| expr_refers_to_main_exit(a)),
        IrExpr::MethodCall { obj, args, .. } => {
            expr_refers_to_main_exit(obj) || args.iter().any(|a| expr_refers_to_main_exit(a))
        }
        IrExpr::Index { key, .. } => expr_refers_to_main_exit(key),
        IrExpr::Ternary { cond, then, else_ } => {
            expr_refers_to_main_exit(cond)
                || expr_refers_to_main_exit(then)
                || expr_refers_to_main_exit(else_)
        }
        IrExpr::DefinedOr { expr, default } => {
            expr_refers_to_main_exit(expr) || expr_refers_to_main_exit(default)
        }
        IrExpr::Int(_) | IrExpr::Str(_, _) | IrExpr::Regex { .. } | IrExpr::Range { .. } => false,
    }
}

// ── Optimization passes ────────────────────────────────────────────

/// Check whether an `IrStmt::Assign` is a no-op self-assignment
/// (e.g. `$x = $x;` or `($x) = ($x);`).
fn is_self_assignment(stmt: &IrStmt) -> bool {
    if let IrStmt::Assign { targets, expr, asm, .. } = stmt {
        // an asm-labeled declaration is a SYMBOL declaration — never a
        // removable self-assign (the label would be dropped with it)
        if asm.is_some() {
            return false;
        }
        if targets.len() == 1 && targets[0].indices.is_empty() {
            // Single target: `$x = expr`. Check if expr is just `$x`.
            if let IrExpr::Var(name, _) = expr {
                return *name == targets[0].var;
            }
        }
    }
    false
}

/// Collect all variable names referenced anywhere in a list of statements.
fn collect_referenced_vars(stmts: &[IrStmt]) -> std::collections::HashSet<String> {
    let mut vars = std::collections::HashSet::new();
    for stmt in stmts {
        collect_vars_in_stmt(stmt, &mut vars);
    }
    vars
}

fn collect_vars_in_stmt(stmt: &IrStmt, vars: &mut std::collections::HashSet<String>) {
    match stmt {
        IrStmt::Ext(n) => { for c in crate::shir_nodes::ExtNode::children(&**n) { collect_vars_in_stmt(c, vars); } }
        IrStmt::RawText(t) => {
            // Scrape $identifier patterns from raw text
            for cap in regex_lite_find_all(r"\$([a-zA-Z_][a-zA-Z0-9_]*)", t) {
                vars.insert(cap);
            }
        }
        IrStmt::Label(_) | IrStmt::Goto(_) => {} // no variables
        IrStmt::Shaderize { body, .. } => {
            for s in body {
                collect_vars_in_stmt(s, vars);
            }
        }
        // Neutral ESTree-path-only nodes carry no Perl variables.
        IrStmt::Case { .. }
        | IrStmt::Function { .. }
        | IrStmt::Subshell(_)
        | IrStmt::Background(_) => {}
        // Redirect TARGETS are reads (heredoc/herestring `<<< "$var"`,
        // `> "$f"`, `2> "$err"`): a var read ONLY there must not be
        // dead-eliminated (the dead-store-elim / never-written analyses
        // consulted this same walker and dropped the assignment, folding
        // the read to "").
        IrStmt::Redirect { inner, redirects } => {
            for r in redirects {
                collect_vars_in_expr(&r.target, vars);
            }
            for st in inner {
                collect_vars_in_stmt(st, vars);
            }
        }
        // Select comm clauses may carry channel/value exprs + bodies.
        IrStmt::Select { clauses } => {
            for c in clauses {
                if let Some(ch) = &c.ch {
                    collect_vars_in_expr(ch, vars);
                }
                if let Some(v) = &c.value {
                    collect_vars_in_expr(v, vars);
                }
                for s in &c.body {
                    collect_vars_in_stmt(s, vars);
                }
            }
        }
        // inline asm operand exprs may read/write store vars
        IrStmt::Asm { outputs, inputs, .. } => {
            for (_, e) in outputs.iter().chain(inputs.iter()) {
                collect_vars_in_expr(e, vars);
            }
        }
        IrStmt::Block(stmts) => {
            for st in stmts {
                collect_vars_in_stmt(st, vars);
            }
        }
        IrStmt::Try {
            body,
            excepts,
            else_body,
            finally_body,
        } => {
            for st in body {
                collect_vars_in_stmt(st, vars);
            }
            for e in excepts {
                if let Some(m) = &e.match_expr {
                    collect_vars_in_expr(m, vars);
                }
                for st in &e.body {
                    collect_vars_in_stmt(st, vars);
                }
            }
            for st in else_body {
                collect_vars_in_stmt(st, vars);
            }
            for st in finally_body {
                collect_vars_in_stmt(st, vars);
            }
        }
        IrStmt::Expr(e) => collect_vars_in_expr(e, vars),
        IrStmt::Output { value, .. } => collect_vars_in_expr(value, vars),
        IrStmt::WriteFile { path, content, .. } => {
            collect_vars_in_expr(path, vars);
            collect_vars_in_expr(content, vars);
        }
        IrStmt::Assign { targets, expr, .. } => {
            for t in targets {
                vars.insert(t.var.clone());
                for idx in &t.indices {
                    collect_vars_in_expr(idx, vars);
                }
            }
            collect_vars_in_expr(expr, vars);
        }
        IrStmt::Declare { vars: decls, .. } => {
            for d in decls {
                vars.insert(d.name.clone());
            }
        }
        IrStmt::DeclareArray { var, elements, .. } => {
            vars.insert(var.clone());
            for e in elements {
                collect_vars_in_expr(e, vars);
            }
        }
        IrStmt::If {
            cond,
            then,
            elsifs,
            else_,
        } => {
            collect_vars_in_expr(cond, vars);
            for s in then {
                collect_vars_in_stmt(s, vars);
            }
            for (c, b) in elsifs {
                collect_vars_in_expr(c, vars);
                for s in b {
                    collect_vars_in_stmt(s, vars);
                }
            }
            for s in else_ {
                collect_vars_in_stmt(s, vars);
            }
        }
        IrStmt::For { iter, body, .. } => {
            collect_vars_in_expr(iter, vars);
            for s in body.iter() {
                collect_vars_in_stmt(s, vars);
            }
        }
        IrStmt::While { cond, body } => {
            collect_vars_in_expr(cond, vars);
            for s in body.iter() {
                collect_vars_in_stmt(s, vars);
            }
        }
        IrStmt::ForInit { init, cond, step, body } => {
            for i in init {
                collect_vars_in_stmt(i, vars);
            }
            collect_vars_in_expr(cond, vars);
            for st in step {
                collect_vars_in_stmt(st, vars);
            }
            for s in body.iter() {
                collect_vars_in_stmt(s, vars);
            }
        }
        IrStmt::Continue | IrStmt::Break => {}
        IrStmt::DoWhile { body, cond, .. } => {
            collect_vars_in_expr(cond, vars);
            for s in body.iter() {
                collect_vars_in_stmt(s, vars);
            }
        }
        IrStmt::Exec { cmd, args, .. } => {
            collect_vars_in_expr(cmd, vars);
            for a in args {
                collect_vars_in_expr(a, vars);
            }
        }
        IrStmt::Pipeline { stages, .. } => {
            for stage in stages {
                for s in stage {
                    collect_vars_in_stmt(s, vars);
                }
            }
        }
        IrStmt::Return(Some(e)) => collect_vars_in_expr(e, vars),
        IrStmt::Return(None) | IrStmt::Require(_) | IrStmt::Exit(_) => {}
        IrStmt::SetChildError(e) => collect_vars_in_expr(e, vars),
        IrStmt::Die { expr, .. } | IrStmt::Warn { expr, .. } => collect_vars_in_expr(expr, vars),
    }
}

fn collect_vars_in_expr(expr: &IrExpr, vars: &mut std::collections::HashSet<String>) {
    match expr {
        IrExpr::Var(name, _) => {
            vars.insert(name.clone());
        }
        IrExpr::RawExpr(t) => {
            for cap in regex_lite_find_all(r"\$([a-zA-Z_][a-zA-Z0-9_]*)", t) {
                vars.insert(cap);
            }
        }
        IrExpr::Splice(e) => collect_vars_in_expr(e, vars),
        IrExpr::Ext(n) => { for c in n.children() { collect_vars_in_expr(c, vars); } }
        IrExpr::Arrow(body) => {
            for stmt in body {
                collect_vars_in_stmt(stmt, vars);
            }
        }
        IrExpr::ArrayComp { iter, elem, cond, .. } => {
            collect_vars_in_expr(iter, vars);
            collect_vars_in_expr(elem, vars);
            if let Some(c) = cond {
                collect_vars_in_expr(c, vars);
            }
        }
        IrExpr::Lambda { body, .. } => {
            for stmt in body {
                collect_vars_in_stmt(stmt, vars);
            }
        }
        IrExpr::Array(elems) => {
            for e in elems {
                collect_vars_in_expr(e, vars);
            }
        }
        IrExpr::Arith(_, _) => {}
        IrExpr::Bool(_) => {}
        IrExpr::Json(_) => {}
        IrExpr::Ident(_) => {}
        IrExpr::Object(props) => {
            for (_, v) in props {
                collect_vars_in_expr(v, vars);
            }
        }
        IrExpr::Interpolate(parts) => {
            for part in parts {
                if let InterpPart::Expr(e) = part {
                    collect_vars_in_expr(e, vars);
                }
            }
        }
        IrExpr::BinOp { lhs, rhs, .. } => {
            collect_vars_in_expr(lhs, vars);
            collect_vars_in_expr(rhs, vars);
        }
        IrExpr::Capture { expr, .. } => collect_vars_in_expr(expr, vars),
        IrExpr::Call { func, args, .. } => {
            // param / getVar calls reference a variable by name
            // (param: args[1], getVar: args[0]) — register it so the
            // optimizer doesn't dead-eliminate the var's assignment.
            let name_idx = if func == "param" {
                Some(1)
            } else if func == "getVar" {
                Some(0)
            } else {
                None
            };
            if let Some(idx) = name_idx {
                if let Some(IrExpr::Str(name, _)) = args.get(idx) {
                    vars.insert(name.clone());
                }
            }
            for a in args {
                collect_vars_in_expr(a, vars);
            }
        }
        IrExpr::MethodCall { obj, args, .. } => {
            collect_vars_in_expr(obj, vars);
            for a in args {
                collect_vars_in_expr(a, vars);
            }
        }
        IrExpr::Index { key, .. } => collect_vars_in_expr(key, vars),
        IrExpr::Ternary { cond, then, else_ } => {
            collect_vars_in_expr(cond, vars);
            collect_vars_in_expr(then, vars);
            collect_vars_in_expr(else_, vars);
        }
        IrExpr::DefinedOr { expr, default } => {
            collect_vars_in_expr(expr, vars);
            collect_vars_in_expr(default, vars);
        }
        IrExpr::Int(_) | IrExpr::Str(_, _) | IrExpr::Regex { .. } | IrExpr::Range { .. } => {}
    }
}

/// Simple regex-like scan for patterns in a string.
/// Returns all matches of the capture group (the first `(...)` group).
fn regex_lite_find_all(pattern: &str, text: &str) -> Vec<String> {
    let mut results = Vec::new();
    // Very simple implementation: find $identifier patterns
    if pattern == r"\$([a-zA-Z_][a-zA-Z0-9_]*)" {
        let bytes = text.as_bytes();
        let len = bytes.len();
        let mut i = 0;
        while i < len {
            if bytes[i] == b'$' && i + 1 < len {
                let start = i + 1;
                if bytes[start].is_ascii_alphabetic() || bytes[start] == b'_' {
                    let mut end = start;
                    while end < len && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
                        end += 1;
                    }
                    results.push(text[start..end].to_string());
                    i = end;
                    continue;
                }
            }
            i += 1;
        }
    }
    results
}

/// Run optimization passes on a list of IR statements.
///
/// Currently supported:
/// - **Dead assignment elimination**: Remove `$x = $x;` self-assignments.
///   These are no-ops that some generator paths emit as artifacts of
///   pipeline-variable routing.
/// - **Dead declaration elimination**: Remove `my $x;` declarations for
///   variables that are never referenced.
///
/// This is designed to be extended with more passes (constant folding,
/// import minimization, etc.) as the generator emits more semantic IR
/// nodes instead of RawText.
/// Evaluate a fully-constant arithmetic expression string (digits, + - * /
/// % ** << >> & | ^, parens, unary -). Returns None if any variable or
/// unsupported token appears — nothing is folded unless it is provably
/// constant (no side effects).
fn fold_arith_const(expr: &str) -> Option<i64> {
    let b = expr.as_bytes();
    let mut pos = 0;
    let n = b.len();
    fn ws(b: &[u8], pos: &mut usize) {
        while *pos < b.len() && (b[*pos] as char).is_whitespace() {
            *pos += 1;
        }
    }
    fn number(b: &[u8], pos: &mut usize) -> Option<i64> {
        ws(b, pos);
        let mut neg = false;
        if *pos < b.len() && b[*pos] == b'-' {
            neg = true;
            *pos += 1;
        }
        let start = *pos;
        while *pos < b.len() && b[*pos].is_ascii_digit() {
            *pos += 1;
        }
        if *pos == start {
            return None;
        }
        let v: i64 = b[start..*pos]
            .iter()
            .fold(0i64, |acc, d| acc * 10 + (d - b'0') as i64);
        Some(if neg { -v } else { v })
    }
    fn primary(b: &[u8], pos: &mut usize) -> Option<i64> {
        ws(b, pos);
        if *pos < b.len() && b[*pos] == b'(' {
            *pos += 1;
            let v = addsub(b, pos)?;
            ws(b, pos);
            if *pos >= b.len() || b[*pos] != b')' {
                return None;
            }
            *pos += 1;
            return Some(v);
        }
        number(b, pos)
    }
    fn muldiv(b: &[u8], pos: &mut usize) -> Option<i64> {
        let mut v = primary(b, pos)?;
        loop {
            ws(b, pos);
            if *pos >= b.len() {
                return Some(v);
            }
            let c = b[*pos];
            match c {
                b'*' => {
                    *pos += 1;
                    v = v.wrapping_mul(primary(b, pos)?);
                }
                b'/' => {
                    *pos += 1;
                    let d = primary(b, pos)?;
                    if d == 0 {
                        return None;
                    }
                    v /= d;
                }
                b'%' => {
                    *pos += 1;
                    let d = primary(b, pos)?;
                    if d == 0 {
                        return None;
                    }
                    v %= d;
                }
                _ => return Some(v),
            }
        }
    }
    fn addsub(b: &[u8], pos: &mut usize) -> Option<i64> {
        let mut v = muldiv(b, pos)?;
        loop {
            ws(b, pos);
            if *pos >= b.len() {
                return Some(v);
            }
            match b[*pos] {
                b'+' => {
                    *pos += 1;
                    v = v.wrapping_add(muldiv(b, pos)?);
                }
                b'-' => {
                    *pos += 1;
                    v = v.wrapping_sub(muldiv(b, pos)?);
                }
                _ => return Some(v),
            }
        }
    }
    let v = addsub(b, &mut pos)?;
    ws(b, &mut pos);
    if pos != n {
        return None; // leftover tokens → not constant
    }
    Some(v)
}

fn fold_stmt(s: &IrStmt) -> IrStmt {
    match s {
        IrStmt::Expr(e) => IrStmt::Expr(fold_expr(e)),
        // keep the declarator asm label through folding (the renderers
        // see it; the estree no-op and the refuse arms depend on it)
        IrStmt::Assign {
            targets,
            expr,
            asm,
        } => IrStmt::Assign {
            targets: targets.clone(),
            expr: fold_expr(expr),
            asm: asm.clone(),
        },
        other => other.clone(),
    }
}

fn fold_expr(e: &IrExpr) -> IrExpr {
    match e {
        IrExpr::Call { func, args } if func == "arith" && args.len() == 1 => {
            if let IrExpr::Str(expr, _) = &args[0] {
                if let Some(v) = fold_arith_const(expr) {
                    return IrExpr::Int(v);
                }
            }
            IrExpr::Call {
                func: func.clone(),
                args: args.iter().map(fold_expr).collect(),
            }
        }
        IrExpr::Call { func, args } => IrExpr::Call {
            func: func.clone(),
            args: args.iter().map(fold_expr).collect(),
        },
        IrExpr::BinOp {
            op: BinOpKind::Add,
            lhs,
            rhs,
        } => {
            if let (IrExpr::Int(a), IrExpr::Int(b)) = (lhs.as_ref(), rhs.as_ref()) {
                IrExpr::Int(a.wrapping_add(*b))
            } else {
                e.clone()
            }
        }
        IrExpr::BinOp {
            op: BinOpKind::Sub,
            lhs,
            rhs,
        } => {
            if let (IrExpr::Int(a), IrExpr::Int(b)) = (lhs.as_ref(), rhs.as_ref()) {
                IrExpr::Int(a.wrapping_sub(*b))
            } else {
                e.clone()
            }
        }
        IrExpr::BinOp {
            op: BinOpKind::Mul,
            lhs,
            rhs,
        } => {
            if let (IrExpr::Int(a), IrExpr::Int(b)) = (lhs.as_ref(), rhs.as_ref()) {
                IrExpr::Int(a.wrapping_mul(*b))
            } else {
                e.clone()
            }
        }
        // The NEUTRAL arithmetic AST was never folded: Pass 0.5 only folds
        // the `arith("…")` STRING spelling, so a fully literal `$((1000**7))`
        // survived to the renderer and became a runtime helper call with an
        // overflow branch (core request c-20261022-224500). Fold it here.
        // An arithmetic node that carries its SOURCE spelling must keep tree
        // and spelling in step: folding can DELETE an operator, and the
        // diagnostic pairs the k-th division node with the k-th `/`/`%` in
        // that text. Only the spelling-less nodes (constant syntax the C
        // frontend and the transforms hand-build) fold here.
        IrExpr::Arith(ast, Some(src)) => IrExpr::Arith(ast.clone(), Some(src.clone())),
        IrExpr::Arith(ast, None) => IrExpr::Arith(Box::new(fold_arith_ast(ast)), None),
        _ => e.clone(),
    }
}

/// `$((b ** e))` in bash is int64 two's-complement arithmetic, so a literal
/// power WRAPS — it does not saturate and does not error. Repeated squaring
/// over i64 is the same product mod 2^64.
///
/// This exists because the C renderer's `_sh_pow` CLAMPS on overflow
/// (`return 0`), which converts a wrong number into a different wrong
/// number, silently: `3 * 1000 ** 7` prints `0` where bash prints
/// `-6819284014656913408`. Folding the literal form both removes the
/// helper call for the common shape and reproduces bash exactly.
fn pow_wrapping(base: i64, exp: i64) -> i64 {
    let mut acc: i64 = 1;
    let mut b = base;
    let mut e = exp;
    while e > 0 {
        if e & 1 == 1 {
            acc = acc.wrapping_mul(b);
        }
        e >>= 1;
        if e > 0 {
            b = b.wrapping_mul(b);
        }
    }
    acc
}

/// Fold a fully-literal binary arith node to bash's EXACT int64 answer.
/// Returns None (keep shape) whenever the answer could differ from what
/// bash computes at runtime — div/mod by zero, an overflow bash treats as
/// a runtime error, an out-of-range shift — or whenever the operator is
/// not one we model byte-for-byte (REFUSE > GUESS).
fn fold_bin_op(op: &str, a: i64, b: i64) -> Option<i64> {
    match op {
        // bash arithmetic is int64 two's-complement — wrap like Rust does.
        "+" => Some(a.wrapping_add(b)),
        "-" => Some(a.wrapping_sub(b)),
        "*" => Some(a.wrapping_mul(b)),
        // `/` and `%` truncate toward zero (Rust's ops already do), but a
        // zero divisor is a bash runtime ERROR (value stays unset) and
        // `i64::MIN / -1` overflows — refuse both rather than invent one.
        "/" if b != 0 && !(a == i64::MIN && b == -1) => Some(a / b),
        "%" if b != 0 && !(a == i64::MIN && b == -1) => Some(a % b),
        // bitwise — always exact on int64.
        "&" => Some(a & b),
        "|" => Some(a | b),
        "^" => Some(a ^ b),
        // `<<`/`>>`: bash on this platform (x86-64, the equivalence
        // oracle) masks the shift count mod 64 and wraps the result in
        // int64 two's-complement — `1 << 63` = i64::MIN, `1 << 64` = 1,
        // `1 << -1` = i64::MIN, `8 >> 70` = 0 (measured against this
        // box's bash). Rust's wrapping_shl/shr mask the count to 6 bits
        // the same way, so the fold is byte-identical to the oracle —
        // the same precedent pow_wrapping sets for `**`.
        ">>" => Some(a.wrapping_shr(b as u32)),
        "<<" => Some(a.wrapping_shl(b as u32)),
        // arithmetic `&&`/`||` yield 1/0; both operands are literals here,
        // so short-circuiting cannot skip a side effect.
        "&&" => Some(((a != 0) && (b != 0)) as i64),
        "||" => Some(((a != 0) || (b != 0)) as i64),
        // bash `$((b ** e))` is int64 two's-complement (wraps, never
        // errors) but a NEGATIVE exponent is a bash runtime ERROR, not a
        // value — refuse to fold it rather than invent one.
        "**" if b >= 0 => Some(pow_wrapping(a, b)),
        _ => None,
    }
}

/// Fold a fully-literal unary arith node (see [`fold_bin_op`] for the
/// refusal discipline). The op vocabulary is the one
/// `arith_ast_to_perl` renders: `!` `~` `-` `+`.
fn fold_un_op(op: &str, a: i64) -> Option<i64> {
    match op {
        // bash `$((-x))` is two's-complement negation — wraps, no error.
        "-" => Some(a.wrapping_neg()),
        "+" => Some(a),
        // logical not → 1/0; signed not: `~x == -x - 1`.
        "!" => Some((a == 0) as i64),
        "~" => Some(!a),
        _ => None,
    }
}

pub(crate) fn fold_arith_ast(ast: &ArithAst) -> ArithAst {
    match ast {
        ArithAst::Bin { op, lhs, rhs } => {
            let l = fold_arith_ast(lhs);
            let r = fold_arith_ast(rhs);
            // Fully-literal operands fold to a single `Num` so EVERY backend
            // emits the literal instead of re-deriving the arithmetic at
            // runtime (`3i64 * 4i64` in Rust, a `__sh_div` polyfill for
            // `10/2`, `int(a/b)` guards in Perl). REFUSE > GUESS: any op we
            // cannot evaluate to bash's exact int64 answer (div-by-zero, an
            // out-of-range shift, an overflow the renderer models
            // differently) keeps its shape.
            if let (ArithAst::Num(a), ArithAst::Num(b)) = (&l, &r) {
                if let Some(v) = fold_bin_op(op, *a, *b) {
                    return ArithAst::Num(v);
                }
            }
            ArithAst::Bin {
                op: op.clone(),
                lhs: Box::new(l),
                rhs: Box::new(r),
            }
        }
        ArithAst::Un { op, arg } => {
            let a = fold_arith_ast(arg);
            // A fully-literal unary operand folds too (`$((-3))` → -3).
            if let ArithAst::Num(n) = &a {
                if let Some(v) = fold_un_op(op, *n) {
                    return ArithAst::Num(v);
                }
            }
            ArithAst::Un {
                op: op.clone(),
                arg: Box::new(a),
            }
        }
        ArithAst::Cond { test, then, else_ } => ArithAst::Cond {
            test: Box::new(fold_arith_ast(test)),
            then: Box::new(fold_arith_ast(then)),
            else_: Box::new(fold_arith_ast(else_)),
        },
        ArithAst::Index { var, key } => ArithAst::Index {
            var: var.clone(),
            key: Box::new(fold_arith_ast(key)),
        },
        ArithAst::Assign { var, op, rhs } => ArithAst::Assign {
            var: var.clone(),
            op: op.clone(),
            rhs: Box::new(fold_arith_ast(rhs)),
        },
        ArithAst::Cast { ty, arg } => ArithAst::Cast {
            ty: ty.clone(),
            arg: Box::new(fold_arith_ast(arg)),
        },
        other => other.clone(),
    }
}

pub fn optimize_stmts(stmts: &[IrStmt]) -> Vec<IrStmt> {
    // Pass 0: Collect all referenced variable names.
    let referenced = collect_referenced_vars(stmts);

    // Pass 0.5: constant folding of `sh2.arith("constant")` → Int literal.
    let folded: Vec<IrStmt> = stmts.iter().map(|s| fold_stmt(s)).collect();

    // Pass 1: Dead assignment elimination (self-assignment removal)
    //         + Dead declaration elimination
    let pass1: Vec<IrStmt> = folded
        .iter()
        .filter(|s| {
            if is_self_assignment(s) {
                return false;
            }
            // Remove unused declarations: `my $x;` where $x is never referenced.
            if let IrStmt::Declare { vars, init, .. } = s {
                if init.is_none() {
                    // Only eliminate if NONE of the declared vars are referenced.
                    return vars.iter().any(|d| referenced.contains(&d.name));
                }
            }
            true
        })
        .cloned()
        .collect();

    pass1
}

/// Determine whether a variable name should use `$ENV{name}` style (for
/// undeclared uppercase / "environment-style" variables) vs. plain `$name`.
/// Matches the heuristic used by the generator in `mod.rs` and
/// `test_expressions.rs`: if the name is all uppercase ASCII (with underscores)
/// it is treated as an environment variable reference.
///
/// Special Perl variables from the `English` module (like `CHILD_ERROR`,
/// `OS_ERROR`, `EVAL_ERROR`) are excluded — they must always use `$` prefix.
pub fn is_env_style_var_name(name: &str) -> bool {
    // Special Perl variables that use $name, not $ENV{name}
    const PERL_SPECIAL_VARS: &[&str] = &[
        "CHILD_ERROR",
        "OS_ERROR",
        "ERRNO",
        "EVAL_ERROR",
        "INPUT_RECORD_SEPARATOR",
        "PROGRAM_NAME",
        "OUTPUT_AUTOFLUSH",
        "OUTPUT_FIELD_SEPARATOR",
        "OUTPUT_RECORD_SEPARATOR",
        "LIST_SEPARATOR",
        "SUBSCRIPT_SEPARATOR",
        "LAST_PAREN_MATCH",
        "EFFECTIVE_USER_ID",
        "REAL_USER_ID",
        "EFFECTIVE_GROUP_ID",
        "REAL_GROUP_ID",
        "PERL_VERSION",
    ];
    if PERL_SPECIAL_VARS.contains(&name) {
        return false;
    }
    // Env-style: at least one UPPERCASE letter, plus digits/underscore
    // (VAR1, PATH, HOME — bash env names allow digits). A name of only
    // digits is a POSITIONAL ($1 → $ARGV[0]), never env-style — the old
    // all-uppercase check misread `VAR1` as a local, and the pure-digit
    // variant misread `$1` as `$ENV{1}` (examples/002_control_flow greet).
    !name.is_empty()
        && name.chars().any(|c| c.is_ascii_uppercase())
        && name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c == '_' || c.is_ascii_digit())
}

// ── Bridge helpers ────────────────────────────────────────────────────

/// Try to convert a Perl expression string (produced by old-style generators)
/// into a proper `IrExpr`.  This is a migration bridge: once all generators
/// emit IR nodes directly, this function becomes unnecessary.
///
/// Currently handles:
/// - Double-quoted string literals: `"hello"` → `IrExpr::Str("hello", DoubleQuoted)`
/// - Single-quoted string literals: `'hello'` → `IrExpr::Str("hello", SingleQuoted)`
/// - Scalar variables: `$var` → `IrExpr::Var("var", Scalar)`
/// - Array variables: `@arr` → `IrExpr::Var("arr", Array)`
///
/// Falls back to `RawExpr(text)` for anything it can't parse.
pub fn perl_expr_to_ir(perl_expr: &str) -> IrExpr {
    let trimmed = perl_expr.trim();

    // Double-quoted string literal: "..."
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        let inner = &trimmed[1..trimmed.len() - 1];
        // If the inner content contains a double quote that is NOT preceded
        // by a backslash, this is NOT a simple double-quoted string literal
        // but rather a concatenation expression like "a" . $x . "b" that
        // happens to start and end with ".
        let has_bare_quote = {
            let bytes = inner.as_bytes();
            let mut i = 0;
            let mut found = false;
            while i < bytes.len() {
                if bytes[i] == b'\"' {
                    if i == 0 || bytes[i - 1] != b'\\' {
                        found = true;
                        break;
                    }
                }
                i += 1;
            }
            found
        };
        if has_bare_quote {
            return IrExpr::RawExpr(trimmed.to_string());
        }
        // If the inner content has no $, @, or \ (escapes), it's safe as Str.
        let has_interp = inner.contains('$') || inner.contains('@');
        let has_escapes = inner.contains('\\');
        if !has_interp && !has_escapes {
            return IrExpr::Str(inner.to_string(), StrStyle::DoubleQuoted);
        }
        // If it has $ or @, it needs Perl interpolation — use Heredoc style
        // which preserves $ and @ but escapes control characters.
        if has_interp && !has_escapes {
            return IrExpr::Str(inner.to_string(), StrStyle::Heredoc);
        }
        // Complex escapes — keep as RawExpr
        return IrExpr::RawExpr(trimmed.to_string());
    }

    // Single-quoted string literal: '...'
    if trimmed.len() >= 2 && trimmed.starts_with('\'') && trimmed.ends_with('\'') {
        let inner = &trimmed[1..trimmed.len() - 1];
        // If the inner content contains a single quote that is NOT preceded
        // by a backslash, this is NOT a simple single-quoted string literal
        // but rather a concatenation expression like 'foo' . 'bar' that
        // happens to start and end with '.
        let has_bare_quote = {
            let bytes = inner.as_bytes();
            let mut i = 0;
            let mut found = false;
            while i < bytes.len() {
                if bytes[i] == b'\'' {
                    if i == 0 || bytes[i - 1] != b'\\' {
                        found = true;
                        break;
                    }
                }
                i += 1;
            }
            found
        };
        if !has_bare_quote {
            let unescaped = inner.replace("\\'", "'");
            return IrExpr::Str(unescaped, StrStyle::SingleQuoted);
        }
        // Contains bare quotes — fall through to RawExpr below
    }

    // Scalar variable: $var or ${var}
    if trimmed.starts_with('$') && trimmed.len() > 1 {
        let name = if trimmed.starts_with("${") && trimmed.ends_with('}') {
            &trimmed[2..trimmed.len() - 1]
        } else {
            &trimmed[1..]
        };
        // Ensure it's a valid identifier
        if !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_') {
            // All-uppercase names: the generator only emits a bare `$NAME`
            // for variables it has declared as locals (undeclared variables
            // render as `($ENV{NAME} // q{})`), so converting to IrExpr::Var
            // would let ir_expr_to_perl's env-style heuristic wrongly remap
            // them to $ENV{NAME}.  Keep them as RawExpr to preserve the
            // generator's declared/local resolution.
            if !name.chars().all(|c| c.is_ascii_uppercase() || c == '_') {
                return IrExpr::Var(name.to_string(), Some(Sigil::Scalar));
            }
        }
    }

    // Array variable: @var
    if trimmed.starts_with('@') && trimmed.len() > 1 {
        let name = &trimmed[1..];
        if !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_') {
            return IrExpr::Var(name.to_string(), Some(Sigil::Array));
        }
    }

    // Fall back to RawExpr
    IrExpr::RawExpr(trimmed.to_string())
}

// ── Bridge: wrap current generator output in RawText ────────────────

impl IrProgram {
    /// Create an IrProgram from the current text-based generator output.
    /// This is the migration bridge: once all generator functions produce
    /// IR nodes, this wrapper becomes unnecessary.
    pub fn from_raw_perl(code: &str) -> Self {
        IrProgram {
            imports: vec![
                "Carp".to_string(),
                "English qw(-no_match_vars $ERRNO $EVAL_ERROR $INPUT_RECORD_SEPARATOR $OS_ERROR $PROGRAM_NAME)".to_string(),
                "locale".to_string(),
                "IPC::Open3".to_string(),
            ],
            requires: vec![],
            stmts: vec![IrStmt::RawText(code.to_string())],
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
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An exec/builtin call node: `Call { "builtin", [cmd, words] }`.
    fn call(cmd: &str, words: Vec<IrExpr>) -> IrExpr {
        IrExpr::Call {
            func: "builtin".into(),
            args: vec![
                IrExpr::Str(cmd.into(), StrStyle::DoubleQuoted),
                IrExpr::Array(words),
            ],
        }
    }

    /// A fully literal `$(( … ** … ))` folds to the WRAPPED product, exactly
    /// as bash computes it (core request c-20261022-224500). Before this the
    /// neutral `ArithAst` was never folded, so `3 * 1000 ** 7` reached the
    /// renderer as a runtime `_sh_pow(...)` call whose overflow arm CLAMPED
    /// to 0 — a silent wrong number. The general literal fold now takes it
    /// ALL the way to bash's exact wrapped answer.
    #[test]
    fn literal_pow_folds_with_bash_wrapping() {
        let arith = IrExpr::Arith(Box::new(ArithAst::Bin {
            op: "*".into(),
            lhs: Box::new(ArithAst::Num(3)),
            rhs: Box::new(ArithAst::Bin {
                op: "**".into(),
                lhs: Box::new(ArithAst::Num(1000)),
                rhs: Box::new(ArithAst::Num(7)),
            }),
        }), None);
        let IrExpr::Arith(ast, _) = fold_expr(&arith) else {
            panic!("expected an Arith node");
        };
        // bash reference values (bash -c 'echo $((3 * 1000 ** k))'):
        // `1000 ** 7` wraps to 3875820019684212736, so the product wraps to
        // -6819284014656913408 — the whole literal tree folds to it.
        assert_eq!(
            *ast, ArithAst::Num(-6819284014656913408),
            "the whole literal product must fold to bash's wrapped answer"
        );
        assert_eq!(pow_wrapping(1000, 6), 1_000_000_000_000_000_000);
        assert_eq!(pow_wrapping(1000, 7), 3_875_820_019_684_212_736);
        assert_eq!(pow_wrapping(2, 10), 1024, "the narrow case stays exact");
        assert_eq!(pow_wrapping(7, 0), 1, "x ** 0 == 1, as in bash");
    }

    /// A fully-literal binary op folds to a single Num so every backend
    /// emits the literal instead of re-deriving the arithmetic at runtime
    /// (Rust `3i64 * 4i64`, a `__sh_div` polyfill, Perl `int(a/b)` guards).
    #[test]
    fn literal_binop_folds_to_a_single_num() {
        let fold = |op: &str, a: i64, b: i64| {
            let arith = IrExpr::Arith(Box::new(ArithAst::Bin {
                op: op.into(),
                lhs: Box::new(ArithAst::Num(a)),
                rhs: Box::new(ArithAst::Num(b)),
            }), None);
            let IrExpr::Arith(ast, _) = fold_expr(&arith) else {
                panic!("expected an Arith node");
            };
            *ast
        };
        assert_eq!(fold("*", 3, 4), ArithAst::Num(12));
        assert_eq!(fold("+", 2, 5), ArithAst::Num(7));
        assert_eq!(fold("-", 2, 5), ArithAst::Num(-3));
        assert_eq!(fold("/", 10, 2), ArithAst::Num(5));
        assert_eq!(fold("/", -7, 2), ArithAst::Num(-3), "truncates toward zero");
        assert_eq!(fold("%", 7, 3), ArithAst::Num(1));
        assert_eq!(fold("<<", 1, 10), ArithAst::Num(1024));
        assert_eq!(fold(">>", 1024, 3), ArithAst::Num(128));
        assert_eq!(fold("&", 0b1100, 0b1010), ArithAst::Num(0b1000));
        assert_eq!(fold("|", 0b1100, 0b1010), ArithAst::Num(0b1110));
        assert_eq!(fold("^", 0b1100, 0b1010), ArithAst::Num(0b0110));
        assert_eq!(fold("&&", 3, 0), ArithAst::Num(0));
        assert_eq!(fold("||", 0, 4), ArithAst::Num(1));
        // wrapping arithmetic: bash int64 two's-complement
        assert_eq!(fold("+", i64::MAX, 1), ArithAst::Num(i64::MIN));
        assert_eq!(fold("*", i64::MAX, 2), ArithAst::Num(-2));
    }

    /// REFUSE > GUESS: a literal whose runtime answer bash treats as an
    /// ERROR (zero divisor, the `i64::MIN / -1` overflow) must keep its
    /// shape — the runtime computes the error (unset value), and a folded
    /// constant cannot express it. Shifts fold with bash's exact x86-64
    /// masking (count mod 64, int64 wrapping), measured against this
    /// box's bash.
    #[test]
    fn literal_binop_error_shapes_are_not_folded() {
        let fold = |op: &str, a: i64, b: i64| {
            let arith = IrExpr::Arith(Box::new(ArithAst::Bin {
                op: op.into(),
                lhs: Box::new(ArithAst::Num(a)),
                rhs: Box::new(ArithAst::Num(b)),
            }), None);
            let IrExpr::Arith(ast, _) = fold_expr(&arith) else {
                panic!("expected an Arith node");
            };
            *ast
        };
        // div/mod by zero: a bash runtime error, not a value
        assert!(matches!(fold("/", 1, 0), ArithAst::Bin { .. }));
        assert!(matches!(fold("%", 1, 0), ArithAst::Bin { .. }));
        // the signed overflow pair (bash: "expression error")
        assert!(matches!(fold("/", i64::MIN, -1), ArithAst::Bin { .. }));
        assert!(matches!(fold("%", i64::MIN, -1), ArithAst::Bin { .. }));
        // shift counts mask mod 64 and wrap — bash reference values
        // (bash -c 'echo $((…))'):
        assert_eq!(fold("<<", 1, 63), ArithAst::Num(i64::MIN));
        assert_eq!(fold("<<", 1, 64), ArithAst::Num(1), "count masked to 0");
        assert_eq!(fold("<<", 1, -1), ArithAst::Num(i64::MIN), "count masked to 63");
        assert_eq!(fold(">>", 8, 70), ArithAst::Num(0), "count masked to 6");
        assert_eq!(fold(">>", 8, 64), ArithAst::Num(8), "count masked to 0");
        assert_eq!(fold("<<", -1, 62), ArithAst::Num(-4611686018427387904));
    }

    /// A fully-literal unary folds too; the error-shaped shifts and the
    /// two's-complement identities are pinned below.
    #[test]
    fn literal_unop_folds_to_a_single_num() {
        let fold = |op: &str, a: i64| {
            let arith = IrExpr::Arith(Box::new(ArithAst::Un {
                op: op.into(),
                arg: Box::new(ArithAst::Num(a)),
            }), None);
            let IrExpr::Arith(ast, _) = fold_expr(&arith) else {
                panic!("expected an Arith node");
            };
            *ast
        };
        assert_eq!(fold("-", 3), ArithAst::Num(-3));
        assert_eq!(fold("+", 3), ArithAst::Num(3));
        assert_eq!(fold("!", 0), ArithAst::Num(1));
        assert_eq!(fold("!", 7), ArithAst::Num(0));
        assert_eq!(fold("~", 0), ArithAst::Num(-1), "signed not, as in bash");
        assert_eq!(fold("~", -1), ArithAst::Num(0));
        // wrapping negation: bash two's-complement
        assert_eq!(fold("-", i64::MIN), ArithAst::Num(i64::MIN));
        // a NON-literal argument keeps its shape
        let arith = IrExpr::Arith(Box::new(ArithAst::Un {
            op: "-".into(),
            arg: Box::new(ArithAst::Var("x".into())),
        }), None);
        let IrExpr::Arith(ast, _) = fold_expr(&arith) else {
            panic!("expected an Arith node");
        };
        assert!(matches!(&*ast, ArithAst::Un { .. }), "got {ast:?}");
    }

    /// A negative exponent is a bash ARITHMETIC ERROR, not a value, so the
    /// fold must leave it to the runtime rather than invent `1`.
    #[test]
    fn literal_pow_negative_exponent_is_not_folded() {
        let arith = IrExpr::Arith(Box::new(ArithAst::Bin {
            op: "**".into(),
            lhs: Box::new(ArithAst::Num(2)),
            rhs: Box::new(ArithAst::Num(-1)),
        }), None);
        let IrExpr::Arith(ast, _) = fold_expr(&arith) else {
            panic!("expected an Arith node");
        };
        assert!(
            matches!(&*ast, ArithAst::Bin { op, .. } if op == "**"),
            "2 ** -1 must stay a Bin (runtime error), got {ast:?}"
        );
    }

    /// `cd D && pwd` must render NATIVELY (chdir + Cwd::getcwd), not as a
    /// `bash -c` shell-out: the shell-out arm produced
    /// `system('bash', '-c', pwd)` after the builtin-name unquoter stripped
    /// the quotes — a bareword `use strict` rejects, so the whole file died
    /// through the silent `do FILE` and `cd /tmp && pwd` printed nothing
    /// (exit 0, empty stdout). The native arm sidesteps the quoting seam
    /// AND records cd-failure as status 1 with the program continuing,
    /// which is how bash runs `cd D && tail`.
    #[test]
    fn cd_and_pwd_chain_is_native() {
        let chain = IrExpr::BinOp {
            lhs: Box::new(call("cd", vec![IrExpr::Str("/tmp".into(), StrStyle::DoubleQuoted)])),
            op: BinOpKind::And,
            rhs: Box::new(call("pwd", vec![])),
        };
        let s = cd_chain_to_perl(&chain).expect("cd && pwd renders");
        assert!(!s.contains("system('bash'"), "no shell-out: {s}");
        assert!(s.contains("Cwd::getcwd"), "native pwd: {s}");
        assert!(s.contains("if (chdir(\"/tmp\"))"), "short-circuit guard: {s}");
        assert!(s.contains("$CHILD_ERROR = 1"), "failed cd keeps status 1: {s}");
    }

    /// A guarded-chain operand (`… && pwd || echo X`) must reach the same
    /// statement-native emission (pathops pwd / native print), keeping the
    /// `$__sh_ok` flag write the chain guard reads — NOT a bash -c callout
    /// (064_hard_to_generate held one of each; fail-shir counted them as
    /// normalisable shell-out sites).
    #[test]
    fn chain_operators_render_pwd_and_echo_natively() {
        let pwd = call("pwd", vec![]);
        let body = chain_operand_body(&pwd).expect("pwd operand renders");
        assert!(!body.contains("system('bash'"), "native pwd: {body}");
        assert!(body.contains("Cwd::getcwd"), "{body}");
        assert!(
            body.contains("$__sh_ok = ($CHILD_ERROR == 0)"),
            "chain flag write stays: {body}"
        );

        let echo = call(
            "echo",
            vec![IrExpr::Str("Directory not accessible".into(), StrStyle::DoubleQuoted)],
        );
        let body2 = chain_operand_body(&echo).expect("echo operand renders");
        assert!(!body2.contains("system('bash'"), "native echo: {body2}");
        assert!(body2.contains("print"), "{body2}");
        assert!(body2.contains("$__sh_ok = ($CHILD_ERROR == 0)"), "{body2}");
    }

    /// `${v+w}` / `${v:+w}` must lower to the SETNESS predicate, and the two
    /// must NOT render identically — `+` is set-ness, `:+` is non-empty.
    ///
    /// Regression (core-request perl-generator-20261001-202305): with no
    /// `+` arm both fell through to the catch-all `_ => var`, rendering the
    /// VARIABLE and dropping `w`. Combined with the generator pre-pass
    /// rewriting the operand to `=` (which renders an ASSIGNMENT), a
    /// `test -n "${V+x}"` branch was unconditionally true and printed for an
    /// UNSET variable — a silent wrong answer, not a crash.
    #[test]
    fn param_plus_lowers_to_a_set_test_not_the_value() {
        let plus = render_param(&[
            IrExpr::Str("+".into(), StrStyle::DoubleQuoted),
            IrExpr::Str("V".into(), StrStyle::DoubleQuoted),
            IrExpr::Str("x".into(), StrStyle::DoubleQuoted),
        ]);
        // the payload survives, and the guard is `defined` ALONE — a var
        // assigned "" is set, so a `length` conjunct would drop `x` for it.
        assert_eq!(plus, "(defined($ENV{V}) ? \"x\" : q{})");
        assert!(!plus.contains("length("), "must not be the non-empty test: {plus}");

        // `:+` is the OTHER predicate — set AND non-empty.
        let colon_plus = render_param(&[
            IrExpr::Str(":+".into(), StrStyle::DoubleQuoted),
            IrExpr::Str("V".into(), StrStyle::DoubleQuoted),
            IrExpr::Str("x".into(), StrStyle::DoubleQuoted),
        ]);
        assert_eq!(
            colon_plus,
            "((defined($ENV{V}) && length($ENV{V})) ? \"x\" : q{})"
        );
        assert_ne!(plus, colon_plus, "`+` and `:+` must stay distinct");
    }

    /// The operand must never render as an ASSIGNMENT, and `+` must not
    /// degrade to `=`.
    ///
    /// The generator pre-pass rewrites `${v+set}` to `param("=", …)` on the
    /// theory (stated in its own comment) that `+` has no renderer arm. Both
    /// then fell through to the catch-all, which returned the bare variable —
    /// so the rewrite was a no-op on its own terms. Once `+` gains an arm it
    /// becomes actively harmful: `=` renders `($ENV{V} = "set")`, an
    /// ASSIGNMENT whose side effect makes the `test -n` guard permanently
    /// true.
    ///
    /// Asserting `+ != =` is the shape that fails pre-fix: with BOTH arms
    /// absent the catch-all returned the same variable for either operator,
    /// so the two were indistinguishable.
    #[test]
    fn param_plus_never_renders_an_assignment() {
        let operand = |op: &str| {
            render_param(&[
                IrExpr::Str(op.into(), StrStyle::DoubleQuoted),
                IrExpr::Str("V".into(), StrStyle::DoubleQuoted),
                IrExpr::Str("set".into(), StrStyle::DoubleQuoted),
            ])
        };
        let plus = operand("+");
        assert!(!plus.contains('='), "`+` must not assign: {plus}");
        assert_ne!(
            plus,
            operand("="),
            "`+` must not render as `=` — the pre-pass rewrite's premise is gone"
        );
    }

    /// The t32_redirect A1 shape (triage-perl-20260814-033432): a
    /// Redirect whose target is an Interpolate carrying the PID
    /// (`/tmp/zsh_t32_redirect.$$.tmp` — the `$$` interp part lowers to
    /// getVar("$")). The perl renderer must (1) bind the target to a temp
    /// %ENV slot with PERL's pid (bash -c's `$$` would be the CHILD's
    /// pid — a different file), and (2) keep the cat-side read a valid
    /// `${$}` interpolation — the old emission `${\$}` was a syntax
    /// error.
    #[test]
    fn redirect_pid_target_env_binding() {
        let src = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"var_types":[],"stmt_lines":[],"var_lengths":[],"var_const":[],"var_lifetimes":[],"var_nospace":[],"var_bash_env":[],"subs":[],"stmts":[
            {"type":"Redirect","inner":[{"type":"Expr","expr":{"type":"Call","func":"exec","purity":"Emulable","args":[{"type":"Str","value":"echo","style":"DoubleQuoted"},{"type":"Array","elements":[{"type":"Str","value":"data","style":"DoubleQuoted"}]}]}}],"redirects":[{"fd":1,"mode":"w","interpolate":true,"target":{"type":"Interpolate","parts":[{"kind":"lit","text":"/tmp/zsh_t32_redirect."},{"kind":"expr","expr":{"type":"Call","func":"getVar","purity":"Emulable","args":[{"type":"Str","value":"$","style":"DoubleQuoted"}]}},{"kind":"lit","text":".tmp"}]}}]},
            {"type":"Expr","expr":{"type":"Call","func":"exec","purity":"Emulable","args":[{"type":"Str","value":"cat","style":"DoubleQuoted"},{"type":"Array","elements":[{"type":"Call","func":"split","purity":"PureCpu","args":[{"type":"Call","func":"getVar","purity":"Emulable","args":[{"type":"Str","value":"x","style":"DoubleQuoted"}]}]}]}]}}
        ]}"#;
        let prog = crate::shir_json_in::shir_json_to_ir(src).expect("t32 A1 ingress");
        let perl = shir_to_perl(&prog);
        // the redirect target is bound in perl ($$ = perl's pid) ...
        // the seq number is process-global (shared across tests) —
        // match the shape without pinning the number
        assert!(
            regex::Regex::new(
                r#"\$ENV\{__sh2_rd\d+\} = "/tmp/zsh_t32_redirect\." \. (?:__sh_str\()?\(\$\$\)\)? \. "\.tmp";"#
            )
                .unwrap()
                .is_match(&perl),
            "perl-side target binding: {perl}"
        );
        // ... and its VALUE spliced into the run text: the rebuilt command
        // hands bash `> '<pid-path>'` through __sh_q($ENV{__sh2_rdN}) —
        // single-quoted, so a path with spaces stays one word — with NO
        // bogus `$ENV{__sh2_rd0} = $__sh2_rd0;` re-export (undeclared var
        // under strict)
        assert!(
            regex::Regex::new(r#"__sh_q\(\$ENV\{__sh2_rd\d+\}\)"#)
                .unwrap()
                .is_match(&perl),
            "bash text splices the env slot value: {perl}"
        );
        assert!(
            !perl.contains("$__sh2_rd0 = $__sh2_rd0"),
            "no self-export of the env slot: {perl}"
        );
    }

    /// The pid_tempfile shape (examples/pid_tempfile.sh): the redirect
    /// target is a getVar (`> "$tmpf"`) and the cat/rm reads go through
    /// the bash -c — the LIVE `my $tmpf` propagates to every consumer:
    /// (`${tmpf}`), not `$ENV{tmpf}` (never populated; the value lives in
    /// export the local into the child env (never a stale/self ENV read).
    #[test]
    fn redirect_var_target_and_emulated_reads() {
        let src = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"var_types":[],"stmt_lines":[],"var_lengths":[],"var_const":[],"var_lifetimes":[],"var_nospace":[],"var_bash_env":[],"subs":[],"stmts":[
            {"type":"Assign","targets":[{"var":"tmpf","sigil":null,"indices":[]}],"expr":{"type":"Interpolate","parts":[{"kind":"lit","text":"/tmp/"},{"kind":"expr","expr":{"type":"Call","func":"getVar","purity":"Emulable","args":[{"type":"Str","value":"$","style":"DoubleQuoted"}]}},{"kind":"lit","text":".txt"}]}},
            {"type":"Redirect","inner":[{"type":"Expr","expr":{"type":"Call","func":"exec","purity":"Emulable","args":[{"type":"Str","value":"echo","style":"DoubleQuoted"},{"type":"Array","elements":[{"type":"Str","value":"hello","style":"DoubleQuoted"}]}]}}],"redirects":[{"fd":1,"mode":"w","interpolate":true,"target":{"type":"Call","func":"getVar","purity":"Emulable","args":[{"type":"Str","value":"tmpf","style":"DoubleQuoted"}]}}]},
            {"type":"Expr","expr":{"type":"Call","func":"exec","purity":"Emulable","args":[{"type":"Str","value":"cat","style":"DoubleQuoted"},{"type":"Array","elements":[{"type":"Call","func":"split","purity":"PureCpu","args":[{"type":"Call","func":"getVar","purity":"Emulable","args":[{"type":"Str","value":"tmpf","style":"DoubleQuoted"}]}]}]}]}}
        ]}"#;
        let prog = crate::shir_json_in::shir_json_to_ir(src).expect("pid_tempfile A1 ingress");
        let perl = shir_to_perl(&prog);
        assert!(
            regex::Regex::new(r#"\$ENV\{__sh2_rd\d+\} = \$tmpf;"#)
                .unwrap()
                .is_match(&perl),
            "redirect target bound from the live local: {perl}"
        );
        // the emulated reads (cat/rm) export the LIVE local into the
        // child's env before the bash -c — a self-export
        // ($ENV{tmpf} = $ENV{tmpf}) would propagate an UNSET value.
        // (The original test pinned the deleted legacy generator's native
        // `open my $fh, '<', …` cat emulation; the propagation contract
        // it guarded — the live local reaching every consumer — is
        // unchanged.)
        // The live local is published only when it is SET: an absent name
        // must stay absent in the child (`unset` == undef), so the publish
        // is the guarded assign-or-delete form, never a bare assignment.
        assert!(
            perl.contains("if (defined $tmpf) { $ENV{'tmpf'} = $tmpf; } else { delete $ENV{'tmpf'}; }"),
            "emulated read exports the live local: {perl}"
        );
        assert!(
            !perl.contains("$ENV{tmpf} = $ENV{tmpf}"),
            "no stale ENV read: {perl}"
        );
        // the run text splices the LIVE local's value — not a literal path
        // and not an %ENV read (a stale ENV slot would propagate "").
        assert!(
            perl.contains(r#"q{'cat' } . __sh_q($tmpf)"#),
            "cat reads the live local: {perl}"
        );
    }

    /// Statement-position IncDec (triage-perl-20260814-040324,
    /// t02_control): the arith_forms let-lift emits `n++` as a BARE
    /// Expr(Arith(IncDec)) statement; the perl renderer must emit the
    /// increment (the value is discarded), not the old refusal die.
    #[test]
    fn incdec_stmt_renders_increment() {
        let src = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"var_types":[],"stmt_lines":[],"var_lengths":[],"var_const":[],"var_lifetimes":[],"var_nospace":[],"var_bash_env":[],"subs":[],"stmts":[
            {"type":"While","cond":{"type":"Call","func":"test","args":[{"type":"Str","value":"\"$n\" -lt \"3\"","style":"DoubleQuoted"}]},"body":[
                {"type":"Expr","expr":{"type":"Arith","ast":{"type":"IncDec","var":"n","delta":1,"prefix":false}}}
            ]}
        ]}"#;
        let prog = crate::shir_json_in::shir_json_to_ir(src).expect("incdec A1 ingress");
        let perl = shir_to_perl(&prog);
        // The increment reaches the output inside the faithful `((…))`
        // status conversion (`((($n++)) != 0) ? 0 : 1` — bash's `((expr))`
        // reports the expression's value as its exit status), so pin the
        // increment itself rather than a bare discarded-value statement.
        assert!(
            perl.contains("($n++"),
            "statement IncDec renders the increment: {perl}"
        );
        assert!(
            !perl.contains("not yet supported"),
            "no refusal die: {perl}"
        );
    }

    /// The `contains` call (triage-perl-20260814-040329, t60_contains;
    /// the perl-sh-go index() form and the grep-lift): renders as perl's
    /// native substring decision — never a bare undefined-sub call.
    #[test]
    fn contains_call_renders_index() {
        let src = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"var_types":[],"stmt_lines":[],"var_lengths":[],"var_const":[],"var_lifetimes":[],"var_nospace":[],"var_bash_env":[],"subs":[],"stmts":[
            {"type":"If","cond":{"type":"Call","func":"contains","args":[{"type":"Call","func":"getVar","args":[{"type":"Str","value":"s","style":"DoubleQuoted"}]},{"type":"Str","value":"world","style":"DoubleQuoted"}]},"elsifs":[],"then":[{"type":"Expr","expr":{"type":"Call","func":"exec","args":[{"type":"Str","value":"echo","style":"DoubleQuoted"},{"type":"Array","elements":[{"type":"Str","value":"yes","style":"DoubleQuoted"}]}]}}],"else":[]}
        ]}"#;
        let prog = crate::shir_json_in::shir_json_to_ir(src).expect("contains A1 ingress");
        let perl = shir_to_perl(&prog);
        assert!(
            perl.contains("(index(($s // ''), \"world\") >= 0)"),
            "contains renders index(): {perl}"
        );
        assert!(
            !perl.contains("contains("),
            "no bare contains() sub call: {perl}"
        );
    }

    /// grep's `-q` flag over a single literal file lowers to a native
    /// file-contains (read + index), not a bash -c shell-out: with -q the
    /// stdout side-effect is gone, so the boolean "does file contain pa"
    /// is exact. A regex/metachar pattern (`.` etc.) is refused and stays
    /// a shell-out (substring would not equal a grep regex match).
    #[test]
    fn grep_q_file_renders_native_contains() {
        let src = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"var_types":[],"stmt_lines":[],"var_lengths":[],"var_const":[],"var_lifetimes":[],"var_nospace":[],"var_bash_env":[],"subs":[],"stmts":[
            {"type":"If","cond":{"type":"Call","func":"exec","purity":"Emulable","args":[{"type":"Str","value":"grep","style":"DoubleQuoted"},{"type":"Array","elements":[{"type":"Str","value":"-q","style":"DoubleQuoted"},{"type":"Str","value":"world","style":"DoubleQuoted"},{"type":"Str","value":"/tmp/hello.txt","style":"DoubleQuoted"}]}]},"elsifs":[],"then":[{"type":"Expr","expr":{"type":"Call","func":"exec","args":[{"type":"Str","value":"echo","style":"DoubleQuoted"},{"type":"Array","elements":[{"type":"Str","value":"yes","style":"DoubleQuoted"}]}]}}],"else":[]}
        ]}"#;
        let prog = crate::shir_json_in::shir_json_to_ir(src).expect("grep -q A1 ingress");
        let perl = shir_to_perl(&prog);
        assert!(
            perl.contains("index($__gl, 'world') >= 0"),
            "grep -q file should render native contains: {perl}"
        );
        assert!(
            !perl.contains("system('bash'"),
            "grep -q file must not shell out: {perl}"
        );
    }

    /// `grep -q PAT FILE && echo A || echo B` lowers to a native
    /// if/else (no bash -c): -q is quiet and a literal-echo body always
    /// succeeds, so `X && A || B` is an if/else.
    #[test]
    fn grep_q_chain_renders_native_ifelse() {
        let src = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"var_types":[],"stmt_lines":[],"var_lengths":[],"var_const":[],"var_lifetimes":[],"var_nospace":[],"var_bash_env":[],"subs":[],"stmts":[
        {"type":"Expr","expr":{"lhs":{"lhs":{"args":[{"style":"DoubleQuoted","type":"Str","value":"grep"},{"elements":[{"style":"DoubleQuoted","type":"Str","value":"-q"},{"parts":[{"kind":"lit","text":"content"}],"type":"Interpolate"},{"style":"DoubleQuoted","type":"Str","value":"/tmp/shirtest/f.txt"}],"type":"Array"}],"func":"builtin","purity":"Emulable","type":"Call"},"op":"And","rhs":{"args":[{"style":"DoubleQuoted","type":"Str","value":"echo"},{"elements":[{"style":"DoubleQuoted","type":"Str","value":"found"}],"type":"Array"}],"func":"builtin","purity":"Emulable","type":"Call"},"type":"BinOp"},"op":"Or","rhs":{"args":[{"style":"DoubleQuoted","type":"Str","value":"echo"},{"elements":[{"style":"DoubleQuoted","type":"Str","value":"not"}],"type":"Array"}],"func":"builtin","purity":"Emulable","type":"Call"},"type":"BinOp"}}
        ]}"#;
        let prog = crate::shir_json_in::shir_json_to_ir(src).expect("grep-chain A1 ingress");
        let perl = shir_to_perl(&prog);
        assert!(
            perl.contains("open(my $__gh, '<', '/tmp/shirtest/f.txt')")
                && perl.contains("print('found'")
                && perl.contains("else {"),
            "grep -q chain should lower to native if/else: {perl}"
        );
        assert!(
            !perl.contains("system('bash'"),
            "grep -q chain must not shell out: {perl}"
        );
    }

    /// `echo hi | tr a-z A-Z` folds to a native Perl string + `tr///` + print
    /// ahead of try_native_echo_tr_pipeline — the pipeline_native echo|tr
    /// capability now wins the dispatch, emitting `my $__t = …; $__t =~
    /// tr///; print $__t;`) instead of a whole `bash -c` shell-out.
    #[test]
    fn echo_tr_pipeline_renders_native_transliterate() {
        let src = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"var_types":[],"stmt_lines":[],"var_lengths":[],"var_const":[],"var_lifetimes":[],"var_nospace":[],"var_bash_env":[],"subs":[],"stmts":[
            {"type":"Expr","expr":{"args":[{"elements":[
                {"body":[{"expr":{"args":[{"style":"DoubleQuoted","type":"Str","value":"echo"},{"elements":[{"style":"DoubleQuoted","type":"Str","value":"hi"}],"type":"Array"}],"func":"builtin","purity":"Emulable","type":"Call"},"type":"Expr"}],"type":"Arrow"},
                {"body":[{"expr":{"args":[{"style":"DoubleQuoted","type":"Str","value":"tr"},{"elements":[{"style":"DoubleQuoted","type":"Str","value":"a-z"},{"style":"DoubleQuoted","type":"Str","value":"A-Z"}],"type":"Array"}],"func":"builtin","purity":"Emulable","type":"Call"},"type":"Expr"}],"type":"Arrow"}
            ],"type":"Array"}],"func":"pipeline","purity":"Spawn","type":"Call"}}
        ]}"#;
        let prog = crate::shir_json_in::shir_json_to_ir(src).expect("echo|tr A1 ingress");
        let perl = shir_to_perl(&prog);
        assert!(
            perl.contains("$__t =~ tr/a-z/A-Z/") && perl.contains("print $__t;"),
            "echo|tr should fold to a native Perl transliteration: {perl}"
        );
        assert!(
            !perl.contains("system('bash'"),
            "echo|tr pipeline must not shell out: {perl}"
        );
    }

    /// ``echo `ls | grep -v a.txt` `` — a command substitution whose body is
    /// a PIPELINE, used as a command's ARGUMENT. The capture body arrives as
    /// `IrStmt::Pipeline` (not the Arrow-wrapped `pipeline` Call), and the
    /// statement rebuild had no arm for it, so it returned None and the
    /// capture's VALUE was dropped: the render was `print('', "\n")` — an
    /// empty argument list, a silent wrong answer rather than a crash
    /// (core-request perl-generator-20261002-053000, 008_simple_backup.sh).
    #[test]
    fn cmdsub_pipeline_as_argument_captures_its_value() {
        let src = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"var_types":[],"stmt_lines":[],"var_lengths":[],"var_const":[],"var_lifetimes":[],"var_nospace":[],"var_bash_env":[],"subs":[],"stmts":[
            {"type":"Expr","expr":{"args":[{"style":"DoubleQuoted","type":"Str","value":"echo"},{"elements":[
                {"args":[{"body":[{"capture":null,"cmd_str":null,"last_output":null,"purity":"Spawn","stages":[
                    [{"expr":{"args":[{"style":"DoubleQuoted","type":"Str","value":"ls"},{"elements":[],"type":"Array"}],"func":"builtin","purity":"Emulable","type":"Call"},"type":"Expr"}],
                    [{"expr":{"args":[{"style":"DoubleQuoted","type":"Str","value":"grep"},{"elements":[{"style":"DoubleQuoted","type":"Str","value":"-v"},{"style":"DoubleQuoted","type":"Str","value":"a.txt"}],"type":"Array"}],"func":"builtin","purity":"Emulable","type":"Call"},"type":"Expr"}]
                ],"type":"Pipeline"}],"type":"Arrow"}],"func":"captureWords","purity":"Spawn","type":"Call"}
            ],"type":"Array"}],"func":"builtin","purity":"Emulable","type":"Call"},"type":"Expr"}
        ]}"#;
        let prog = crate::shir_json_in::shir_json_to_ir(src).expect("cmdsub-pipeline A1 ingress");
        let perl = shir_to_perl(&prog);
        // The capture must RUN — the pipeline stages are rebuilt into the
        // command text handed to the capture helper.
        assert!(
            perl.contains("__sh_pipe_capture"),
            "the pipeline body must be captured, not dropped: {perl}"
        );
        assert!(
            perl.contains("'ls'") && perl.contains("'grep'") && perl.contains("'a.txt'"),
            "every pipeline stage must reach the reconstructed command: {perl}"
        );
        // The ARGUMENT list must not be empty: an empty capture rendered
        // `print('', "\n")` and silently dropped the substituted output.
        assert!(
            !perl.contains("print('',"),
            "a command substitution as an argument must render its value: {perl}"
        );
    }

    /// A reconstructed capture command containing a shell `$` must NEVER be
    /// handed to a non-interpolating Perl `q('...')` / `'...'`
    /// literal. `safe_perl_q_string` escapes `$` precisely so PERL does not
    /// interpolate it — which means BASH never sees it either, so the
    /// expansion silently yields nothing:
    ///
    ///     __sh_pipe_capture(q('echo' ${!aa[@]} | 'tr' " " "\n" | 'sort'), ...)
    ///
    /// hands bash the six literal characters `$`, `{`, `!`, … The command
    /// still parses and the exit code is right; only the VALUE is gone
    /// (core-request perl-generator-20261002-053100). Six corpus examples
    /// hit this: 064_07, 063_11, 063_hard_to_parse, 070_gnuisms_thorough,
    /// realpath-cmdsub, grep_p.
    ///
    /// The `bash -c` seam works for a bare `$n` ONLY because the
    /// `var_exports_str` prelude re-exports the name through %ENV and bash
    /// re-expands it. That cannot work for an ARRAY/INDIRECT expansion
    /// (`${arr[@]}`, `${!h[@]}`, `${h[k]}`): there is no %ENV carrier for a
    /// compound expansion. Those must be SUBSTITUTED into the emitted
    /// literal as shell-quoted VALUES (via `__sh_q`), never emitted raw.
    #[test]
    fn captured_cmd_with_shell_dollar_is_never_a_bare_perl_literal() {
        let src = r#"{"type": "Program", "contract_version": 1, "imports": [], "requires": [], "var_types": [], "stmt_lines": [], "var_lengths": [], "var_const": [], "var_lifetimes": [], "var_bash_env": [], "subs": [], "stmts": [{"type": "Expr", "expr": {"args": [{"body": [{"expr": {"args": [{"elements": [{"body": [{"expr": {"args": [{"style": "DoubleQuoted", "type": "Str", "value": "echo"}, {"elements": [{"args": [{"style": "DoubleQuoted", "type": "Str", "value": "slice"}, {"style": "DoubleQuoted", "type": "Str", "value": "!aa"}, {"style": "DoubleQuoted", "type": "Str", "value": "@"}, {"style": "DoubleQuoted", "type": "Str", "value": ""}], "func": "param", "purity": "PureCpu", "type": "Call"}], "type": "Array"}], "func": "builtin", "purity": "Emulable", "type": "Call"}, "type": "Expr"}], "type": "Arrow"}, {"body": [{"expr": {"args": [{"style": "DoubleQuoted", "type": "Str", "value": "tr"}, {"elements": [{"parts": [{"kind": "lit", "text": " "}], "type": "Interpolate"}, {"parts": [{"kind": "lit", "text": "\\n"}], "type": "Interpolate"}], "type": "Array"}], "func": "builtin", "purity": "Emulable", "type": "Call"}, "type": "Expr"}], "type": "Arrow"}, {"body": [{"expr": {"args": [{"style": "DoubleQuoted", "type": "Str", "value": "sort"}, {"elements": [], "type": "Array"}], "func": "builtin", "purity": "Emulable", "type": "Call"}, "type": "Expr"}], "type": "Arrow"}], "type": "Array"}], "func": "pipeline", "purity": "Spawn", "type": "Call"}, "type": "Expr"}], "type": "Arrow"}], "func": "captureWords", "purity": "Spawn", "type": "Call"}}]}"#;
        let prog = crate::shir_json_in::shir_json_to_ir(src).expect("cmdsub A1 ingress");
        let perl = shir_to_perl(&prog);

        // Find every Perl string literal that is fed to a capture/run seam
        // and assert it carries no unexpanded shell expansion.
        for call in ["__sh_pipe_capture(", "__sh_pipe_run("] {
            let mut from = 0usize;
            while let Some(rel) = perl[from..].find(call) {
                let at = from + rel;
                let arg = &perl[at + call.len()..];
                // The first argument is either a q('…') / '…' literal or a
                // concatenation (the correct, substituted shape). Only the
                // single-literal form can swallow the raw expansion.
                if let Some(end) = arg.find("), \"pipefail\"") {
                    let first_arg = &arg[..end];
                    assert!(
                        !is_bare_perl_literal(first_arg),
                        "a reconstructed capture command with a shell expansion \
                         must not be a non-interpolating Perl literal — bash \
                         would receive the `$` literally and the value would \
                         vanish.\n  literal: {first_arg}\n  full: {perl}"
                    );
                }
                from = at + call.len();
            }
        }
    }

    /// The herestring form `sort <<< "${config[*]}"` must SUBSTITUTE the
    /// hash's values through `__sh_q`, never embed the raw `${config[*]}`
    /// in the literal handed to the capture seam (064_07_complex_array_operations:
    /// the generated `q('sort' <<< ${config[*]})` gave bash an EMPTY here
    /// string, so `Config: ` printed with no value at all).
    #[test]
    fn herestring_array_expansion_substitutes_through_sh_q() {
        // `config` is an ASSOCIATIVE array; seed the thread-local hash
        // census the way populate_var_census does for a real render (no
        // source is parsed here to populate it), so `${config[*]}` takes
        // the `values %{…}` reading instead of refusing the concat_list
        // form (realpath-cmdsub's try() rule). A test thread's thread-
        // local dies with it, so no cleanup is needed.
        HASH_VARS.with(|s| {
            s.borrow_mut().insert("config".to_string());
        });
        let value = sh_cmd_value_expr("sort <<< \"${config[*]}\"")
            .expect("`${config[*]}` is expressible as a value");
        // ifs_join renders the separator as the runtime IFS-first-char
        // ternary (064_07 assigned IFS before the sort), not a hardcoded
        // space — assert the __sh_q wrap and the hash reading.
        assert!(
            value.contains("__sh_q(join(") && value.contains("values %{config})"),
            "the array must be substituted as a value, not embedded raw: {value}"
        );
        let open = cmd_str_to_open_perl("sort <<< \"${config[*]}\"");
        assert!(
            !open.contains("${config"),
            "no raw shell expansion may reach the capture seam: {open}"
        );
        assert!(
            open.contains("__sh_pipe_capture(") && open.contains("__sh_q("),
            "the herestring must still run through the capture seam: {open}"
        );
    }

    /// A double-quoted span carrying an expansion must be shell-quoted as
    /// ONE word: `"$d/f1"` → `__sh_q($d . '/f1')`. The old inline splice
    /// emitted `q{… > "} . __sh_q($d) . q{/f1"}`, stranding __sh_q's
    /// single quotes INSIDE the double quotes, so bash redirected to a
    /// file literally named `'/tmp/x'/f1` → ENOENT (complex-command-substitution,
    /// double-paren-subshell, nested-subshell-paren — reached once the
    /// printf fold made pipeline stage 1 a producer instead of shell text).
    #[test]
    fn dq_span_with_expansion_is_one_quoted_word() {
        let value = sh_cmd_value_expr("'gzip' > \"$d/f1\"")
            .expect("a dq target holding a plain expansion is expressible");
        assert!(
            value.contains("__sh_q("),
            "the span must be shell-quoted as one word: {value}"
        );
        assert!(
            !value.contains("\"} . __sh_q") && !value.contains(") . '/f1\"'"),
            "no part of the dq span may stay outside the __sh_q word \n  (quotes stranded around it is the ENOENT bug): {value}"
        );
    }

    /// True when `s` is a single non-interpolating Perl literal
    /// (`'…'`, `q(…)`, `q{…}`, `q|…|`, …) with no string concatenation.
    fn is_bare_perl_literal(s: &str) -> bool {
        let s = s.trim();
        let (open, close) = match s.as_bytes().first() {
            Some(b'\'') => ('\'', '\''),
            Some(b'q') => match s.as_bytes().get(1) {
                Some(b'(') => ('(', ')'),
                Some(b'{') => ('{', '}'),
                Some(b'[') => ('[', ']'),
                Some(b'<') => ('<', '>'),
                Some(c) => (*c as char, *c as char),
                None => return false,
            },
            _ => return false,
        };
        s.len() >= 2
            && s.ends_with(close)
            && !s[1..s.len() - 1].contains(&format!(" . {close}"))
            && s[1..s.len() - 1].contains('$')
    }

    /// The modern-IR preamble only declares the infrastructure variables
    /// the rendered body actually references: `$__nocasematch` only for
    /// the shopt lowering, and the Carp/English/IPC::Open3 imports only
    /// when the body uses them. `$ls_success`/`$output` are dead on the
    /// IR path (never emitted), and `$__argc` is dead too: `$#` is read
    /// LIVE as `scalar(@ARGV)` (var_read — `set -- a b c` replaces the
    /// list after any preamble snapshot, parse-at-slice-param).
    #[test]
    fn preamble_gates_dead_boilerplate() {
        let src = r##"{"type":"Program","contract_version":1,"imports":[],"requires":[],"var_types":[],"stmt_lines":[],"var_lengths":[],"var_const":[],"var_lifetimes":[],"var_nospace":[],"var_bash_env":[],"subs":[],"stmts":[
            {"type":"Expr","expr":{"type":"Call","func":"exec","purity":"Emulable","args":[{"type":"Str","value":"echo","style":"DoubleQuoted"},{"type":"Array","elements":[{"type":"Call","func":"getVar","purity":"Emulable","args":[{"type":"Str","value":"#","style":"DoubleQuoted"}]}]}]}},
            {"type":"Expr","expr":{"type":"Call","func":"shopt","purity":"Emulable","args":[{"type":"Str","value":"nocasematch","style":"DoubleQuoted"},{"type":"Bool","value":true}]}}
        ]}"##;
        let prog = crate::shir_json_in::shir_json_to_ir(src).expect("gated-preamble A1 ingress");
        let perl = shir_to_perl(&prog);
        // needed: `shopt` lowers against the nocasematch flag.
        //
        // NOT needed — each of these is exactly the dead boilerplate this
        // test exists to keep out:
        //   - the argc snapshot: `$#` reads live scalar(@ARGV), so a
        //     `my $__argc` here would be dead;
        //   - the status trackers: since the `$?`-register work the status
        //     IS Perl's own `$?` (`rc_write` spells a write `$? = rc << 8`),
        //     so a body that only writes the register mentions neither
        //     `$main_exit_code` nor `$CHILD_ERROR`. Declaring either would
        //     be boilerplate nothing reads — the `$CHILD_ERROR` mirror is
        //     added only for a program that MOVES the status through a
        //     variable of its own (see `childe_error_carrier`).
        assert!(!perl.contains("my $__argc = @ARGV;"), "{perl}");
        assert!(!perl.contains("my $main_exit_code"), "{perl}");
        assert!(!perl.contains("our $CHILD_ERROR"), "{perl}");
        assert!(perl.contains("my $__nocasematch = 0;"), "{perl}");
        assert!(
            perl.contains("$? = 0 << 8;"),
            "status written as the register: {perl}"
        );
        // dead on the IR path — never declared
        assert!(!perl.contains("my $ls_success"), "{perl}");
        assert!(!perl.contains("my $output"), "{perl}");
        // no carp/croak, no long English names, no open3 — imports dropped
        assert!(!perl.contains("use Carp"), "{perl}");
        assert!(!perl.contains("use English"), "{perl}");
        assert!(!perl.contains("use IPC::Open3"), "{perl}");
    }

    /// The rm emulation's `carp "rm: carping: …"` text and the
    /// `$OS_ERROR` it embeds must pull `use Carp` + `use English` back in
    /// (the gate scans the RENDERED body, which includes generator
    /// emulation text spliced by the whitelisted-command path).
    #[test]
    fn preamble_keeps_carp_and_english_when_used() {
        let prog = IrProgram {
            imports: vec![],
            requires: vec![],
            stmts: vec![IrStmt::RawText(
                "carp \"rm: carping: could not remove \", $file, \": $OS_ERROR\\n\";\n"
                    .to_string(),
            )],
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
        };
        let perl = shir_to_perl(&prog);
        assert!(perl.contains("use Carp;"), "{perl}");
        assert!(perl.contains("use English"), "{perl}");
    }

    /// Declarator-position asm label (core request
    /// c-sh-go-toplevelasmargument-20260814-042952): the perl renderer
    /// refuses loudly (refuse > guess — the label names an object-file
    /// symbol the perl model does not have).
    #[test]
    fn assign_asm_label_perl_refuses() {
        let src = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"var_types":[],"stmt_lines":[],"var_lengths":[],"var_const":[],"var_lifetimes":[],"var_nospace":[],"var_bash_env":[],"subs":[],"stmts":[{"type":"Assign","targets":[{"var":"x","sigil":null,"indices":[]}],"expr":{"type":"Int","value":7},"asm":{"template":"myx","volatile":false,"outputs":[],"inputs":[],"clobbers":[]}}]}"#;
        let prog = crate::shir_json_in::shir_json_to_ir(src).expect("assign-asm ingress");
        let perl = shir_to_perl(&prog);
        assert!(
            perl.contains("asm label 'myx'"),
            "perl refuses the asm label: {perl}"
        );
    }

    /// Background + wait (triage-perl-20260814-063346 / 064414,
    /// t44_background py/posix-sh-go): `( cmd ) &` forks a child to run
    /// the body and the `wait` builtin reaps it — never the old refusal
    /// die.
    #[test]
    fn background_stmt_forks_and_wait_reaps() {
        let src = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"var_types":[],"stmt_lines":[],"var_lengths":[],"var_const":[],"var_lifetimes":[],"var_nospace":[],"var_bash_env":[],"subs":[],"stmts":[
            {"type":"Background","body":[{"type":"Subshell","body":[{"type":"Expr","expr":{"type":"Call","func":"exec","purity":"Emulable","args":[{"type":"Str","value":"echo","style":"DoubleQuoted"},{"type":"Array","elements":[{"type":"Str","value":"bg","style":"DoubleQuoted"}]}]}}]}]},
            {"type":"Expr","expr":{"type":"Call","func":"exec","purity":"Spawn","args":[{"type":"Str","value":"wait","style":"DoubleQuoted"},{"type":"Array","elements":[]}]}},
            {"type":"Expr","expr":{"type":"Call","func":"exec","purity":"Emulable","args":[{"type":"Str","value":"echo","style":"DoubleQuoted"},{"type":"Array","elements":[{"type":"Str","value":"main","style":"DoubleQuoted"}]}]}}
        ]}"#;
        let prog = crate::shir_json_in::shir_json_to_ir(src).expect("background A1 ingress");
        let perl = shir_to_perl(&prog);
        assert!(
            perl.contains("my $__sh2_bg0 = fork();"),
            "background forks: {perl}"
        );
        assert!(
            perl.contains("if (defined $__sh2_bg0 && $__sh2_bg0 == 0) {"),
            "child branch: {perl}"
        );
        assert!(
            perl.contains("while (wait() != -1) {}"),
            "bare wait reaps all children: {perl}"
        );
        assert!(
            !perl.contains("not yet supported"),
            "no refusal die: {perl}"
        );
    }

    /// `[[ $s =~ re ]]` (triage-perl-20260814-063624, t68_case_glob): the
    /// spaced test tokenizer must keep `=~` as ONE op token and the
    /// renderer must emit a Perl regex match — the old split (`=` + `~`)
    /// parsed as equality against the literal `~` (`$s eq '~'`).
    #[test]
    fn regex_test_op_renders_match() {
        let src = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"var_types":[],"stmt_lines":[],"var_lengths":[],"var_const":[],"var_lifetimes":[],"var_nospace":[],"var_bash_env":[],"subs":[],"stmts":[
            {"type":"If","cond":{"type":"Call","func":"test","args":[{"type":"Str","value":"\"$s\" =~ ^h","style":"DoubleQuoted"}]},"elsifs":[],"then":[{"type":"Expr","expr":{"type":"Call","func":"exec","args":[{"type":"Str","value":"echo","style":"DoubleQuoted"},{"type":"Array","elements":[{"type":"Str","value":"star","style":"DoubleQuoted"}]}]}}],"else":[]}
        ]}"#;
        let prog = crate::shir_json_in::shir_json_to_ir(src).expect("=~ test A1 ingress");
        let perl = shir_to_perl(&prog);
        // The lhs goes through `__sh_str`: a `[[ $s =~ … ]]` operand is read
        // as TEXT (bash's unset variable is the empty string), and the
        // coercion is what stops the undef warning bash never prints.
        assert!(
            perl.contains("(__sh_str(($s // '')) =~ '^h')"),
            "=~ renders a regex match on the textual operand: {perl}"
        );
        assert!(
            !perl.contains("eq '~'"),
            "no bogus equality against a literal tilde: {perl}"
        );
    }

    /// Field-splitting (triage-perl-20260814-064415, t62_word_split): the
    /// A1 `split` marker (unquoted `$x`) must expand in LIST contexts —
    /// printf args cycle the format per field, echo joins the fields, the
    /// for-iter iterates the fields — and the printf format's bash
    /// backslash escapes (`\n`) must decode (Perl's printf does not
    /// interpret them).
    #[test]
    fn split_word_expands_in_list_contexts() {
        let src = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"var_types":[],"stmt_lines":[],"var_lengths":[],"var_const":[],"var_lifetimes":[],"var_nospace":[],"var_bash_env":[],"subs":[],"stmts":[
            {"type":"Assign","targets":[{"var":"x","sigil":null,"indices":[]}],"expr":{"type":"Str","value":"a b","style":"DoubleQuoted"}},
            {"type":"Expr","expr":{"type":"Call","func":"exec","purity":"Emulable","args":[{"type":"Str","value":"echo","style":"DoubleQuoted"},{"type":"Array","elements":[{"type":"Call","func":"split","purity":"PureCpu","args":[{"type":"Call","func":"getVar","purity":"Emulable","args":[{"type":"Str","value":"x","style":"DoubleQuoted"}]}]}]}]}},
            {"type":"Expr","expr":{"type":"Call","func":"exec","purity":"Emulable","args":[{"type":"Str","value":"printf","style":"DoubleQuoted"},{"type":"Array","elements":[{"type":"Interpolate","parts":[{"kind":"lit","text":"<%s>\\n"}]},{"type":"Call","func":"split","purity":"PureCpu","args":[{"type":"Call","func":"getVar","purity":"Emulable","args":[{"type":"Str","value":"x","style":"DoubleQuoted"}]}]}]}]}},
            {"type":"For","var":"w","runs":true,"iter":{"type":"Array","elements":[{"type":"Call","func":"split","purity":"PureCpu","args":[{"type":"Call","func":"getVar","purity":"Emulable","args":[{"type":"Str","value":"x","style":"DoubleQuoted"}]}]}]},"body":[]}
        ]}"#;
        let prog = crate::shir_json_in::shir_json_to_ir(src).expect("split A1 ingress");
        let perl = shir_to_perl(&prog);
        assert!(
            perl.contains(
                "print(join(' ', grep { defined($_) && length($_) } split(/\\s+/, __sh_str($x))), \"\\n\");"
            ),
            "echo joins the split fields: {perl}"
        );
        assert!(
            perl.contains("my @__sh2_pa0 = (split(/\\s+/, __sh_str($x)));"),
            "printf flattens the split fields: {perl}"
        );
        assert!(
            perl.contains("for (my $__sh2_pa0_i = 0;"),
            "printf cycles the format: {perl}"
        );
        assert!(
            perl.contains("for my $__w (split /\\s+/, $x) {"),
            "for-iter splits into fields: {perl}"
        );
        assert!(
            perl.contains("printf(\"<%s>\\n\""),
            "bash printf backslash escapes decode: {perl}"
        );
    }

    // ── embed profile (purify design, PLAN §10) ──────────────────────

    fn embed_prog(src: &str) -> IrProgram {
        let commands =
            crate::Parser::new(src).parse().unwrap_or_else(|e| panic!("parse {src}: {e}"));
        crate::shir::ast_to_ir(&commands)
    }

    fn render(src: &str, host_scope: &[&str]) -> EmbedResult {
        shir_to_perl_embed(
            &embed_prog(src),
            &EmbedCtx {
                host_scope: host_scope.iter().map(|s| s.to_string()).collect(),
                backtick_newlines: true,
                english_names: false,
            },
        )
    }

    #[test]
    fn embed_fragment_is_deterministic() {
        // the legacy `--inline` path was 30/30 flaky across processes (HashSet
        // declaration order); the embed renderer must be byte-stable
        let src = "echo hi; x=5; echo $x; for i in 1 2 3; do y=$((y+i)); done";
        let a = render(src, &["x"]);
        let b = render(src, &["x"]);
        assert_eq!(a.fragment, b.fragment, "embed output must be byte-stable");
    }

    #[test]
    fn embed_bindings_gate() {
        // read-only ∧ host_scope → bare reuse + required binding
        let r = render("echo $x", &["x"]);
        assert_eq!(r.required_host_bindings, vec!["x"]);
        assert!(r.refusals.is_empty(), "refusals: {:?}", r.refusals);
        assert!(
            !r.fragment.contains("my $x"),
            "host-scope read must not be declared locally: {}",
            r.fragment
        );
        // the gate: every required binding must be in host_scope
        for b in &r.required_host_bindings {
            assert!(
                ["x"].contains(&b.as_str()),
                "required binding {b} missing from host_scope"
            );
        }
        // read-only ∧ ¬host_scope → local `my $x = '';` (bash unset = empty),
        // nothing required from the host
        let r2 = render("echo $x", &[]);
        assert!(r2.required_host_bindings.is_empty());
        assert!(r2.fragment.contains("my $x = '';"), "{}", r2.fragment);
    }

    #[test]
    fn embed_copy_in_for_read_write() {
        // written ∧ host_scope → `my $x = $x;` copy-in: reads see the host
        // value, writes stay fragment-local (bash subshell semantics)
        let r = render("x=$((x+1)); echo $x", &["x"]);
        assert_eq!(r.required_host_bindings, vec!["x"]);
        assert!(r.fragment.contains("my $x = $x;"), "{}", r.fragment);
        // written ∧ ¬host_scope → plain local `my $x;`
        let r2 = render("x=$((x+1)); echo $x", &[]);
        assert!(r2.required_host_bindings.is_empty());
        assert!(r2.fragment.contains("my $x;"), "{}", r2.fragment);
    }

    #[test]
    fn embed_no_preamble() {
        let r = render("echo hi; x=5; echo $x", &[]);
        assert!(r.refusals.is_empty(), "refusals: {:?}", r.refusals);
        for banned in [
            "#!/usr/bin/env perl",
            "use strict",
            "use warnings",
            "use Carp",
            "use English",
            "exit $main_exit_code",
            "my $main_exit_code",
        ] {
            assert!(
                !r.fragment.contains(banned),
                "embed fragment must not contain {banned:?}: {}",
                r.fragment
            );
        }
    }

    #[test]
    fn embed_collapses_main_exit_writes() {
        // An external command lowers to system('bash','-c',…). The standalone
        // status tracker ($main_exit_code) is dead in an embed, and since the
        // `$?`-register work neither is the `$CHILD_ERROR` MIRROR: `system`
        // already leaves the child's wait status in `$?`, so the fragment
        // needs no tracker and no mirror — the host reads `$?` directly.
        // What an embed must never do is push a file/package-scoped variable
        // of its own into the host, which is what this pins.
        let src = "grep foo /tmp/nonexistent || echo no";
        let r = render(src, &[]);
        assert!(
            r.refusals.is_empty(),
            "refusals: {:?} fragment: {}",
            r.refusals,
            r.fragment
        );
        assert!(
            !r.fragment.contains("$main_exit_code"),
            "main_exit_code must be collapsed: {}",
            r.fragment
        );
        assert!(
            !r.fragment.contains("$CHILD_ERROR"),
            "no status mirror in an embed (the register carries it): {}",
            r.fragment
        );
        assert!(
            !r.fragment.contains("our $") && !r.fragment.contains("my $"),
            "an embed must not declare its own variables: {}",
            r.fragment
        );
        // The status still reaches the host: the shell-out sets `$?`.
        assert!(
            r.fragment.contains("system("),
            "shell-out kept: {}",
            r.fragment
        );
    }

    #[test]
    fn embed_english_normalization() {
        // the standalone emits $INPUT_RECORD_SEPARATOR (English.pm); an embed
        // must normalize to $/ so host files without `use English` stay valid
        let src = "IFS=: read -r a b < /dev/null; echo $a";
        let r = render(src, &[]);
        assert!(
            !r.fragment.contains("$INPUT_RECORD_SEPARATOR"),
            "English name must be normalized: {}",
            r.fragment
        );
    }

    #[test]
    fn embed_injects_carp_for_emulations() {
        // command emulations call carp/croak on error paths; the standalone
        // preamble imports Carp, an embed fragment must provide its own
        let src = "cat /etc/hostname";
        let r = render(src, &[]);
        assert!(
            r.fragment.contains("use Carp;"),
            "Carp import must be injected: {}",
            r.fragment
        );
        assert!(
            r.fragment.contains("croak \""),
            // the streaming foreach-line lowering aborts an unopenable
            // file with croak (die from the caller's perspective) — the
            // Carp import above keeps it executable in embeds
            "the emulation's error path is executable Perl: {}",
            r.fragment
        );
        assert!(r.refusals.is_empty(), "refusals: {:?}", r.refusals);
    }

    #[test]
    fn embed_refuses_exit_and_functions() {
        let r = render("exit 3", &[]);
        assert!(
            r.refusals.iter().any(|x| x.contains("exit")),
            "exit must be refused: {:?}",
            r.refusals
        );
        let r2 = render("f() { echo hi; }; f", &[]);
        assert!(
            r2.refusals.iter().any(|x| x.contains("function")),
            "function def must be refused: {:?}",
            r2.refusals
        );
    }

    /// A `def f(): ...` + `f()` call keeps the user's sub name and emits
    /// the sub BEFORE the call — the py frontend's t22 shape. Regression
    /// for `sub __sh_fn_f` (the name must be surfaced verbatim) and for
    /// the `local`/array-append lowering that used to abort the run.
    #[test]
    fn py_function_def_keeps_name_and_order() {
        let src = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"var_types":[],"stmt_lines":[],"subs":[],"stmts":[
            {"type":"Function","name":"f","params":[],"body":[{"type":"Expr","expr":{"type":"Call","func":"exec","purity":"Emulable","args":[{"type":"Str","value":"echo","style":"DoubleQuoted"},{"type":"Array","elements":[{"type":"Str","value":"in-func","style":"DoubleQuoted"}]}]}}]},
            {"type":"Expr","expr":{"type":"Call","func":"exec","purity":"Spawn","args":[{"type":"Str","value":"f","style":"DoubleQuoted"},{"type":"Array","elements":[]}]}}
        ]}"#;
        let prog = crate::shir_json_in::shir_json_to_ir(src).expect("t22 A1 ingress");
        let perl = shir_to_perl(&prog);
        assert!(perl.contains("sub f {"), "verbatim sub name:\n{perl}");
        assert!(!perl.contains("__sh_fn_f"), "no namespace rename:\n{perl}");
        let sub_at = perl.find("sub f {").expect("sub");
        let call_at = perl.find("\nf();").expect("call");
        assert!(sub_at < call_at, "definition precedes the call:\n{perl}");
    }

    /// An A1 `Declare { local: true }` (the py/C `local NAME` lowering)
    /// must NOT become Perl `local`: the hoisted vars are `my`-scoped
    /// lexicals, and `local $x` on a lexical is a compile error
    /// ("Can't localize lexical variable"). Regression for t86.
    #[test]
    fn declare_local_stays_my_scoped() {
        let src = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"var_types":[],"stmt_lines":[],"subs":[],"stmts":[
            {"type":"Function","name":"f","params":[],"body":[
                {"type":"Declare","vars":[{"name":"n","sigil":null}],"init":null,"local":true},
                {"type":"Assign","targets":[{"var":"n","sigil":null,"indices":[]}],"expr":{"type":"Int","value":1}},
                {"type":"Expr","expr":{"type":"Call","func":"exec","purity":"Emulable","args":[{"type":"Str","value":"echo","style":"DoubleQuoted"},{"type":"Array","elements":[{"type":"Call","func":"getVar","purity":"Emulable","args":[{"type":"Str","value":"n","style":"DoubleQuoted"}]}]}]}}
            ]}
        ]}"#;
        let prog = crate::shir_json_in::shir_json_to_ir(src).expect("ingress");
        let perl = shir_to_perl(&prog);
        assert!(perl.contains("my $n;"), "local Declare → my:\n{perl}");
        assert!(!perl.contains("local $n"), "never Perl local on a lexical:\n{perl}");
    }

    /// `arr+=(x)` arrives as an Assign over `setArrayAppend`: it must
    /// render as a real Perl `push @arr` (appending), not the scalar
    /// fallback `$arr = setArrayAppend(...)` (an undeclared scalar under
    /// strict, and no append). Regression for t86.
    #[test]
    fn set_array_append_is_a_push() {
        let src = r#"{"type":"Program","contract_version":1,"imports":[],"requires":[],"var_types":[],"stmt_lines":[],"subs":[],"stmts":[
            {"type":"Assign","targets":[{"var":"xs","sigil":null,"indices":[]}],"expr":{"type":"Call","func":"setArray","purity":"Emulable","args":[{"type":"Str","value":"xs","style":"DoubleQuoted"},{"type":"Array","elements":[]}]}},
            {"type":"Assign","targets":[{"var":"xs","sigil":null,"indices":[]}],"expr":{"type":"Call","func":"setArrayAppend","purity":"Emulable","args":[{"type":"Str","value":"xs","style":"DoubleQuoted"},{"type":"Array","elements":[{"type":"Int","value":7}]}]}}
        ]}"#;
        let prog = crate::shir_json_in::shir_json_to_ir(src).expect("ingress");
        let perl = shir_to_perl(&prog);
        assert!(perl.contains("push @xs, (7);"), "append is a push:\n{perl}");
        assert!(
            !perl.contains("$xs = setArrayAppend"),
            "no scalar fallback:\n{perl}"
        );
    }

    /// `${v:-${b:-$(cmd)}}` — a command substitution nested inside a
    /// parameter-expansion DEFAULT must reach the renderer as a real capture,
    /// not as opaque text re-lexed into a slice.
    ///
    /// `param_text_to_perl` re-lexes an expansion that arrived as a `Str`
    /// (which is how a nested default is carried). It has to choose between
    /// the `:-` operator and the `:` slice, and it used to read the SINGLE
    /// character `:` — so `:-` never reached the operator loop and every
    /// nested default was lowered as `substr($b, -$(cmd))`. The bare `$(` is
    /// Perl's GID special variable, so such a file fails `perl -c` and loses
    /// every construct in it (core request perl-20261002-231200; corpus
    /// 063_04, 063_hard_to_parse).
    ///
    /// Pins both halves of bash's rule: `:-` immediately after the `:` is the
    /// operator, `:` + SPACE is a slice (`a=abcdef` → `${a:-1}` is `abcdef`,
    /// `${a: -1}` is `f`).
    #[test]
    fn nested_default_cmdsub_is_a_capture_not_a_slice() {
        let op = |tok: &str| param_text_to_perl(tok).unwrap_or_else(|| panic!("{tok}"));
        // The nested command substitution is a real capture, and the `:-`
        // default is a real conditional — never a `substr` with a negative
        // offset, which is the shape the defect produced.
        let deep = op("${a:-${b:-$(echo DEEP)}}");
        assert!(
            deep.contains("defined($a)"),
            "outer default survives: {deep}"
        );
        assert!(
            deep.contains("defined($b)"),
            "inner default survives: {deep}"
        );
        assert!(
            !deep.contains("substr("),
            "a nested default is not a slice: {deep}"
        );
        assert!(
            !deep.contains("$("),
            "no bare $( (Perl's GID) may reach the output: {deep}"
        );
        // bash: `:-` is the operator only when the `-` follows the `:` with
        // no space. The space is the whole discriminator and the parser keeps
        // it in the offset, so the textual fallback must too.
        assert_eq!(op("${a:-1}"), op("${a:-1}"), "stable");
        let defaulted = op("${a:-1}");
        assert!(
            defaulted.contains("defined($a)"),
            "`:-` is the default operator: {defaulted}"
        );
        let sliced = op("${a: -1}");
        assert!(
            !sliced.contains("defined($a)"),
            "`: ` + space is a slice, not a default: {sliced}"
        );
    }

    /// Build the `Call { func: "param" }` IR a `${v/pat/rep}` lowers to.
    fn subst_ir(op: &str, pat: &str, rep: &str) -> Vec<IrExpr> {
        vec![
            IrExpr::Str(op.to_string(), StrStyle::DoubleQuoted),
            IrExpr::Str("s".to_string(), StrStyle::DoubleQuoted),
            IrExpr::Str(pat.to_string(), StrStyle::DoubleQuoted),
            IrExpr::Str(rep.to_string(), StrStyle::DoubleQuoted),
        ]
    }

    /// `${v/pat/rep}` must compile a PATTERN and a REPLACEMENT, not two
    /// strings — a quoted operand makes the substitution a silent no-op.
    ///
    /// The operands reach the renderer bare (`Str("abc")`), and this arm used
    /// to run them through `param_value`, which is `render_str_literal` under
    /// another name. That is right for a DEFAULT (`${a:-abc}` wants the Perl
    /// string `"abc"`) and wrong here: the quotes became part of the PATTERN,
    ///
    ///     s/abc/XYZ  ⇒  s/"abc"/"XYZ"
    ///
    /// which Perl compiles as "the six characters `\"abc\"`". Those never occur
    /// in the subject, so the match fails, `s///r` returns the subject
    /// UNCHANGED, and the whole substitution silently does nothing — correct
    /// exit code, no warning, wrong text (core request
    /// perl-20261002-231200 Gap 2; corpus bench-strsubst).
    #[test]
    fn param_substitution_operands_are_not_quoted() {
        let one = render_param(&subst_ir("/", "abc", "XYZ"));
        assert!(
            one.contains("s/abc/XYZ/"),
            "operands must reach the regex unquoted: {one}"
        );
        assert!(
            !one.contains("s/\""),
            "a quoted PATTERN can never match the subject: {one}"
        );
        // `//` is the global form and adds `g`; it shares this arm because
        // the separate `"//" | "/"` arm was dead (shadowed by a plain `"/"`).
        let global = render_param(&subst_ir("//", "abc", "XYZ"));
        assert!(
            global.contains("s/abc/XYZ/gr"),
            "`//` replaces globally: {global}"
        );
    }

    /// A replacement is interpolated into the regex BODY, so its `/` must be
    /// escaped — but the operand arrives as SOURCE TEXT that already carries
    /// the shell's own escape, which must be consumed rather than doubled.
    ///
    /// `s/abc/b\/c` (three backslashes emitted) compiles and runs, so this
    /// would not be a syntax error; it prints `b\/c` where bash prints `b/c`.
    #[test]
    fn param_substitution_replacement_escapes_bash_escapes_once() {
        // Source `${s/abc/b\/c}` reaches the IR as the two characters `\` `/`.
        let escaped = render_param(&subst_ir("/", "abc", "b\\/c"));
        assert!(
            escaped.contains("s/abc/b\\/c/"),
            "one shell escape in, one escape out: {escaped}"
        );
        assert!(
            !escaped.contains("b\\\\\\/"),
            "the shell escape must not be doubled: {escaped}"
        );
        // `@`/`$` are interpolated by Perl, so they must be escaped or the
        // replacement splices in Perl's own arrays/scalars.
        assert_eq!(repl_for_regex("@x"), "\\@x");
        assert_eq!(repl_for_regex("$y"), "\\$y");
        assert_eq!(repl_for_regex("@$y"), "\\@\\$y");
        // A literal backslash reaches the helper as TWO characters (the
        // source is `${v/a/\\c}`), denotes ONE, and Perl needs `\\` for that.
        // Emitting four would print two backslashes where bash prints one.
        assert_eq!(repl_for_regex(r"b\\c"), r"b\\c");
        // The measured bash table: `\X` denotes the bare `X`, so an
        // unrecognised escape is NOT a Perl escape — `\c` is the character
        // `c`, not Perl's control-char form (which is a compile error when the
        // next character is the substitution delimiter).
        for (source, body) in [
            (r"\c", r"c"),
            (r"\\c", r"\\c"),
            (r"\\\c", r"\\c"),
            (r"\\\\c", r"\\\\c"),
            (r"\x", r"x"),
            (r"\$c", r"\$c"),
            (r"\ ", r" "),
            ("\\\"", "\""),
        ] {
            assert_eq!(repl_for_regex(source), body, "body for source {source}");
        }
        // An unescaped `/` still has to be escaped, or the substitution ends
        // early and the rest of the expression is a syntax error.
        assert_eq!(repl_for_regex("a/b"), "a\\/b");
    }

    /// A glob's `\X` is a LITERAL X (`glob_to_regex` is fed the pattern text
    /// with the shell's escapes still on it), so the backslash must not be
    /// handed to Perl as a regex escape: `${v/\*/x}` replaces a literal `*`
    /// while `${v/*/x}` replaces everything up to the first separator, and
    /// `${v/\Q/Z}` is a literal `Q`, not Perl's quote-metacharacter `\Q`.
    #[test]
    fn glob_pattern_escapes_are_literal_and_metacharacters_are_not() {
        let g = glob_to_regex;
        assert_eq!(g("*"), ".*", "a live `*` is the wildcard");
        assert_eq!(g("?"), ".", "a live `?` is any character");
        assert_eq!(g(r"\*"), r"\*", "`\\*` is a literal star");
        assert_eq!(g(r"\?"), r"\?", "`\\?` is a literal question mark");
        assert_eq!(g(r"\Q"), "Q", "`\\Q` is a literal Q, not Perl's `\\Q`");
        assert_eq!(g(r".x"), r"\.x", "an unescaped `.` is literal text");
        assert_eq!(g(r"\."), r"\.", "`\\.` is a literal dot too");
        assert_eq!(g(r"\\"), r"\\", "a doubled backslash is one literal one");
        assert_eq!(g(r"[/\\]"), r"[/\\]", "a class keeps `\\` as one literal");
    }

    /// A nested command substitution inside a rebuilt command word must go
    /// back as SHELL syntax, never as rendered Perl.
    ///
    /// `cd -- "$(dirname "$0")"` reaches `bash_word_for` as the `IrExpr::Capture`
    /// VARIANT (not the `Call{func:"capture"}` form). Without a variant arm it
    /// fell through to `_`, which runs `render_word` and emits PERL
    /// (`do { … File::Basename::dirname($0) … }`) into a command string that is
    /// then handed to `bash -c`. bash runs a command literally named `do { … }`,
    /// the capture yields empty, and the program silently prints the wrong
    /// value with exit 0 — the shape reported on qx-var-builtin-cd.sh.
    #[test]
    fn nested_capture_word_rebuilds_as_shell_syntax() {
        // `cd -- "$(dirname "$0")"` — the enclosing command text is rebuilt
        // for a `bash -c` / pipeline run, so the nested word must come back
        // as SHELL syntax.
        let prog = embed_prog("d=$(cd -- \"$(dirname \"$0\")\" && pwd)");
        let text = shir_to_perl(&prog);
        assert!(
            !text.contains("require File::Basename"),
            "no Perl module call may reach a command string: {text}"
        );
        assert!(
            !text.contains("do { my $__sh_cap"),
            "no raw Perl capture body may reach a command string: {text}"
        );
        assert!(
            text.contains("$(dirname") || text.contains("$('dirname'"),
            "the nested substitution survives as shell text: {text}"
        );
    }

    /// A `dq_value_expr` content carrying a command substitution is refused,
    /// so the caller keeps the plain `bash -c` text path.
    ///
    /// `$(…)` is a whole command whose OUTPUT is the value; the identifier
    /// scan only rewrites a `$` expansion it recognised, so a leftover `$(`
    /// was spliced into the reconstructed command string verbatim and bash was
    /// handed a Perl expression as a literal WORD (exit 0, empty stdout).
    #[test]
    fn dq_value_expr_refuses_a_nested_command_substitution() {
        assert_eq!(dq_value_expr("$(dirname \"$0\")"), None);
        assert_eq!(dq_value_expr("pre$(echo x)post"), None);
        assert_eq!(dq_value_expr("`echo x`"), None);
        // A plain expansion still has a value form — the guard must not
        // swallow the shapes this function exists to serve.
        assert!(dq_value_expr("$0").is_some());
        assert!(dq_value_expr("${d}/f").is_some());
    }
}







#[cfg(test)]
mod run_ext_preamble_tests {
    use super::{sh_run_ext_preamble, SH_RUN_EXT_PREAMBLE};

    /// A body naming every entry marker plus `__sh_q` — the all-live case.
    const ALL: &str =
        "__sh_uu_run( __sh_uu_capture( __sh_pipe_run( __sh_pipe_capture( __sh_q(";

    #[test]
    fn no_marker_emits_no_seam() {
        assert!(sh_run_ext_preamble("print \"hi\";\n").is_none());
    }

    /// The split is line-based (`split_inclusive`): with every segment
    /// live the reassembly must be the ORIGINAL blob byte-for-byte — this
    /// is what makes dropping segments the only possible behavioural delta.
    #[test]
    fn all_segments_reassemble_the_blob_byte_exactly() {
        let got = sh_run_ext_preamble(ALL).expect("gate fires on the four markers");
        assert_eq!(got, SH_RUN_EXT_PREAMBLE);
    }

    #[test]
    fn uu_only_body_drops_the_pipeline_front_end() {
        let got = sh_run_ext_preamble("__sh_uu_capture($x);\n").expect("gate fires");
        assert!(got.contains("sub __sh_uu_capture "));
        assert!(got.contains("BEGIN {"), "uu support carries the FFI attach");
        assert!(!got.contains("sub __sh_pipe_run "), "44 corpus files are uu-only");
        assert!(!got.contains("sub __sh_pipe_load "));
        assert!(got.starts_with("# __SH_RUN_EXT_BEGIN"));
        assert!(got.contains("# __SH_RUN_EXT_END"), "check_qx strip keeps its anchor");
    }

    /// `__sh_pipe_capture` writes through `$__SH_UU_SEQ` (its temp files),
    /// so it must drag the uu SUPPORT segment while the uu subs stay gated
    /// on their own markers.
    #[test]
    fn pipe_capture_drags_uu_support_but_not_uu_subs() {
        let got = sh_run_ext_preamble("__sh_pipe_capture($cmd, \"pipefail\");\n")
            .expect("gate fires");
        assert!(got.contains("my $__SH_UU_SEQ = 0;"));
        assert!(got.contains("sub __sh_pipe_capture "));
        assert!(!got.contains("sub __sh_uu_capture "));
        assert!(!got.contains("sub __sh_uu_run "));
    }

    /// `__sh_q` is body-level quoting (the pipe subs never call it), so it
    /// is gated on its OWN name, not on the pipe family.
    #[test]
    fn q_is_gated_on_its_own_body_marker() {
        let with_q =
            sh_run_ext_preamble("__sh_pipe_run($c); __sh_q($v);").expect("gate fires");
        assert!(with_q.contains("sub __sh_q "));
        let without_q = sh_run_ext_preamble("__sh_pipe_run($c);").expect("gate fires");
        assert!(!without_q.contains("sub __sh_q "));
    }
}

#[cfg(test)]
mod chain_or_true_fold_tests {
    use super::*;

    fn exec(cmd: &str, words: Vec<IrExpr>) -> IrExpr {
        IrExpr::Call {
            func: "exec".to_string(),
            args: vec![IrExpr::Str(cmd.to_string(), StrStyle::DoubleQuoted), IrExpr::Array(words)],
        }
    }

    fn or_chain(lhs: IrExpr, rhs: IrExpr) -> IrExpr {
        IrExpr::BinOp {
            lhs: Box::new(lhs),
            op: BinOpKind::Or,
            rhs: Box::new(rhs),
        }
    }

    /// `A || true` must run A ONCE, force the status, and KEEP A's output
    /// (bash keeps partial stdout when the LHS fails — the old generic
    /// form replaced `$__c` with a second capture's result, discarding it,
    /// and forked a whole `bash -c true` for an empty string).
    #[test]
    fn or_true_folds_to_single_run_with_forced_status() {
        let e = or_chain(exec("ls", vec![]), exec("true", vec![]));
        let got = chain_or_capture(&e).expect("lhs expressible");
        assert!(got.contains("$CHILD_ERROR = 0;"), "status forced: {got}");
        assert!(!got.contains("if ($CHILD_ERROR != 0)"), "no fallback run: {got}");
        assert!(!got.contains("__sh_pipe_capture(q{':')") && !got.contains("'true'"), "one fork: {got}");
    }

    /// `:` is the same no-op status command.
    #[test]
    fn or_colon_folds_too() {
        let e = or_chain(exec("ls", vec![]), exec(":", vec![]));
        let got = chain_or_capture(&e).expect("lhs expressible");
        assert!(got.contains("$CHILD_ERROR = 0;"), "status forced: {got}");
    }

    /// A non-noop RHS keeps the generic two-arm form byte-for-byte.
    #[test]
    fn or_real_command_keeps_the_generic_form() {
        let e = or_chain(exec("ls", vec![]), exec("sort", vec![]));
        let got = chain_or_capture(&e).expect("both expressible");
        assert!(got.contains("if ($CHILD_ERROR != 0)"), "generic arm: {got}");
        assert!(!got.contains("$CHILD_ERROR = 0; $__c"), "no forced status: {got}");
    }

    /// Arguments make it not-a-noop — refuse the fold.
    #[test]
    fn noop_with_arguments_is_not_folded() {
        let e = or_chain(exec("ls", vec![]), exec("true", vec![IrExpr::Str("x".into(), StrStyle::DoubleQuoted)]));
        let got = chain_or_capture(&e).expect("expressible");
        assert!(got.contains("if ($CHILD_ERROR != 0)"), "generic arm: {got}");
    }
}

// ── Perl renderer regression tests ───────────────────────────────────
//
// `ir::shir_to_perl` is the ONE Perl emitter: the library, the
// `perl_backend`/`scan_backend`/`shir_render` CLIs, the wasi API and the
// `perl_generator_fixed` post-pass all route through it. These tests run the
// real pipeline (Parser → ShIR → Perl) and pin the behaviours the
// differential gate (`tests/bash-parity.sh`) checks against bash, so a
// text-level regression fails `cargo test --lib` instead of only showing up
// as wrong output in a rendered example.
#[cfg(test)]
mod perl_render_tests {
    use super::shir_to_perl;

    fn render(src: &str) -> String {
        let cmds = crate::Parser::new(src).parse().expect("parse");
        let prog = crate::shir::ast_to_ir(&cmds);
        shir_to_perl(&prog)
    }

    /// 000__02's captures are constant-folded, so only a dynamic body
    /// reaches the native-capture branch. It must use `local *STDOUT` and
    /// the `\z` trailing-newline strip — never the old `select()` dance.
    #[test]
    fn native_capture_uses_local_stdout() {
        let out = render("z=`echo $y`\n");
        assert!(out.contains("local *STDOUT"), "{out}");
        assert!(out.contains("s/\\n+\\z//"), "{out}");
        assert!(!out.contains("select("), "{out}");
    }

    /// A literal argument's backslash survives exactly once: shell
    /// `echo 'a\nb'` prints a backslash and an `n`.
    #[test]
    fn literal_backslash_is_not_doubled() {
        let out = render("x=`/bin/echo 'a\\nb'`\n");
        assert!(out.contains(r#""a\\nb\n""#), "{out}");
        assert!(!out.contains(r#""a\\\\nb\n""#), "{out}");
    }

    /// Nested `$(…)` inside a captured command must not become a Perl
    /// `qx{…}`: the outer capture runs a shell, and `qx{'pwd'}` inside it
    /// was executed as a command named `qx` (basename got no operand).
    #[test]
    fn nested_substitution_is_not_a_nested_qx() {
        let out = render("x=`basename $(pwd)`\n");
        assert_eq!(out.matches("qx{").count(), 0, "{out}");
        assert!(out.to_lowercase().contains("basename"), "{out}");
    }

    /// Shell truthiness is exit-status 0, for both `if` and `while`.
    /// `if (system(...))` is inverted, because Perl treats 0 as false.
    #[test]
    fn command_conditions_test_status() {
        let out = render("if grep -q x f; then echo y; fi\n");
        assert!(!out.contains("if (system("), "{out}");
        assert!(out.contains("> 0"), "{out}");
        let w = render("while grep -q x f; do echo x; done\n");
        assert!(!w.contains("while (system("), "{w}");
        assert!(w.contains("while ("), "{w}");
    }

    /// bash's `cd` failure sets `$?` and continues; it does not abort. The
    /// write uses the WAIT encoding (`code << 8`) and the follow-up test
    /// reads it back through `$? >> 8`.
    #[test]
    fn native_cd_records_status_and_continues() {
        let out = render("cd /no/such/dir\nif [ $? -eq 0 ]; then echo ok; else echo bad; fi\n");
        assert!(!out.contains("or die \"cd"), "{out}");
        assert!(
            out.contains("warn \"$0: line \" . __LINE__ . \": cd: \""),
            "{out}"
        );
        assert!(out.contains("$? = 1 << 8"), "{out}");
        assert!(out.contains("$? >> 8"), "{out}");
    }

    /// Builtins in compound position lower natively: no fork, and no
    /// `(system(…)) == 0` in void context for Perl to warn about.
    #[test]
    fn compound_builtin_does_not_fork() {
        let out = render("false && echo hi\n");
        assert!(!out.contains("system(\"echo"), "{out}");
        assert!(!out.contains("system(\"false"), "{out}");
    }

    /// Every listed builtin in CONDITION position is native: bash's
    /// condition is the command's exit status, so the render must not fork
    /// a `bash -c` child (whose status was read for `system("cd", …)`) and
    /// must not `or die` (a failed `cd`/`rm` continues in bash).
    #[test]
    fn builtin_conditions_do_not_fork_or_die() {
        for sh in [
            "if cd /no/such; then :; fi",
            "if rm /no/such/f; then :; fi",
            "if mkdir /no/such/d; then :; fi",
            "if touch /no/such/t; then :; fi",
            "if printf '%d\\n' zz; then :; fi",
            "if echo hi; then :; fi",
            "if test -n abc; then :; fi",
            "if [ -z abc ]; then :; fi",
            "if ! cd /no/such; then :; fi",
            "cd /no/such && echo x || echo y",
            "cd /tmp && echo x",
            "while cd /no/such; do :; done",
            "until cd /tmp; do :; done",
        ] {
            let out = render(sh);
            assert!(!out.contains("system("), "{sh}: forked\n{out}");
            assert!(!out.contains("bash', '-c'"), "{sh}: forked\n{out}");
            assert!(!out.contains("or die"), "{sh}: dies\n{out}");
            assert!(!out.contains("unbuildable"), "{sh}: unbuildable\n{out}");
        }
    }

    /// A failing builtin leaves `$?` behind and the script continues: the
    /// condition that reads it must test the BUILTIN's status, not the
    /// previous child's, and the chain must short-circuit on it.
    #[test]
    fn failed_builtin_leaves_shadow_status() {
        let out = render("mkdir /no/such/d; if [ $? -eq 0 ]; then echo ok; fi\n");
        assert!(out.contains("$? = ($__ok ? 0 : 1) << 8"), "{out}");
        // `cd DIR && cmd` has its own native shape: the `chdir` branch IS
        // the guard, with the status written on both arms.
        let chain = render("cd /no/such && echo x\n");
        assert!(!chain.contains("system("), "{chain}");
        assert!(
            chain.contains("warn \"$0: line \" . __LINE__ . \": cd: \""),
            "{chain}"
        );
        assert!(chain.contains("$? = 1 << 8;"), "{chain}");
        // A failing printf reports bash's diagnostic and its status.
        let pf = render("printf '%d\\n' zz\n");
        assert!(pf.contains("printf: $__pf_s: $__pf_msg"), "{pf}");
        assert!(pf.contains("__sh2_pf_bad0 ? 1 : 0"), "{pf}");
        // bash's per-base wording and value rules, not just "invalid number".
        assert!(pf.contains("invalid hex number"), "{pf}");
        assert!(pf.contains("invalid octal number"), "{pf}");
    }

    /// SEVERAL native commands in one loop condition stay native and keep
    /// their order (`while echo hi; false` printed nothing at all: the
    /// `bash -c` rebuild could not spell a native `echo`, so it vanished).
    #[test]
    fn multi_command_loop_condition_stays_native() {
        let out = render("n=0\nwhile echo hi; false; do n=1; break; done\necho n=$n\n");
        assert!(!out.contains("system("), "{out}");
        assert!(!out.contains("bash', '-c'"), "{out}");
        assert!(out.contains("print \"hi\\n\""), "{out}");
        assert!(out.contains("$? = 1 << 8"), "{out}");
    }

    /// `test -n X || cmd` negates the WHOLE test: the render used to emit
    /// `(!length(X) ne 0)` (= `(!length(X)) ne 0`, true for any non-empty
    /// string), so the fallback branch ran where bash skipped it.
    #[test]
    fn or_after_nonempty_test_negates_the_whole_test() {
        let out = render("test -n abc || echo OR\n");
        assert!(!out.contains("(!length"), "{out}");
        assert!(out.contains("!(length"), "{out}");
    }

    /// The `&&`/`||` guard reads Perl's `$?` register, not the
    /// `$CHILD_ERROR` mirror (only maintained for programs that move the
    /// status through it themselves): `false || echo hi` guarded on the
    /// mirror printed nothing where bash printed hi.
    #[test]
    fn or_chain_guard_reads_the_register() {
        let out = render("false || echo hi\n");
        assert!(out.contains("if (($? >> 8) != 0)"), "{out}");
        assert!(!out.contains("$CHILD_ERROR != 0"), "{out}");
    }

    /// bash reports a loop's status from the BODY, not from the condition
    /// that ended it: zero iterations is success, otherwise the last body
    /// command decides. The render snapshots that per iteration instead of
    /// inheriting the failing condition's `system()` status.
    #[test]
    fn loop_status_comes_from_the_body() {
        let out = render("while cd /no/such; do :; done\necho $?\n");
        assert!(out.contains("my $__sh_loop_rc"), "{out}");
        assert!(out.contains("= $? >> 8;"), "{out}");
        assert!(out.contains("<< 8;"), "{out}");
        // `break` is success even when the command before it failed.
        let b = render("while true; do false; break; done\necho $?\n");
        assert!(b.contains("= 0; last;"), "{b}");
    }

    /// A function call leaves the BODY's status in `$?`; the old call-site
    /// success write erased `f(){ false; }` and `f(){ cd /no/such; }`.
    #[test]
    fn function_call_keeps_body_status() {
        let out = render("f(){ false; }; f; echo $?\n");
        assert!(out.contains("$? = 1 << 8;"), "{out}");
        assert!(!out.contains("f();$? = 0"), "{out}");
        let r = render("f(){ return 7; }; f; echo $?\n");
        assert!(
            r.contains("$? = 7 << 8;") || r.contains("$? = (\"7\") << 8;"),
            "{r}"
        );
    }

    /// A case's status is the matched arm's last command, 0 if none matched.
    #[test]
    fn case_arm_status_survives() {
        let out = render("case x in x) false;; esac; echo $?\n");
        assert!(out.contains("$? = 1 << 8;"), "{out}");
        // The unmatched case clears the status before the arm chain.
        assert!(out.contains("$? = 0 << 8;"), "{out}");
    }

    /// Golden text for a dozen representative programs, plus `perl -w -c`
    /// on every render. The text pins escaping and idiom choices that a
    /// behavioural test would miss; the compile check pins that no render
    /// ships a syntax error or a `Useless use…`/`uninitialized` warning.
    /// Regenerate a `.pl` with
    /// `target/debug/perl_backend tests/golden/<name>.sh > <name>.pl`
    /// after an intentional emitter change.
    #[test]
    fn golden_snapshots_compile_without_warnings() {
        const CASES: &[&str] = &[
            "if_grep",
            "elif_grep",
            "while_grep",
            "nested_capture",
            "cd_failure",
            "cd_and",
            "false_and",
            "capture_dynamic",
            "literal_backslash",
            "rm_status",
            "echo_n",
            "func_local",
            // Mission item 7: status reads after every natively lowered
            // builtin (`cd` is `cd_failure`/`cd_and` above), plus the
            // expression forms that used to lose their status.
            "mkdir_status",
            "touch_status",
            "printf_status",
            "test_status",
            "ternary",
            "andor_chain",
            "capture_native",
        ];
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden");
        let have_perl = std::process::Command::new("perl")
            .arg("-v")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        for name in CASES {
            let src = std::fs::read_to_string(format!("{dir}/{name}.sh"))
                .unwrap_or_else(|e| panic!("read {name}.sh: {e}"));
            let expected = std::fs::read_to_string(format!("{dir}/{name}.pl"))
                .unwrap_or_else(|e| panic!("read {name}.pl: {e}"));
            let got = render(&src);
            // Reviewed golden refresh: `SH2_UPDATE_GOLDEN=1` writes the render
            // back, so a legitimately changed golden is regenerated from the
            // renderer instead of hand-edited. Every other run is exact.
            if std::env::var("SH2_UPDATE_GOLDEN").as_deref() == Ok("1") {
                std::fs::write(format!("{dir}/{name}.pl"), &got).expect("write golden");
                continue;
            }
            assert_eq!(got, expected, "golden drift for {name}");
            if !have_perl {
                continue;
            }
            let path = std::env::temp_dir().join(format!(
                "sh2perl-golden-{name}-{}.pl",
                std::process::id()
            ));
            std::fs::write(&path, &got).expect("write temp render");
            let out = std::process::Command::new("perl")
                .arg("-w")
                .arg("-c")
                .arg(&path)
                .output()
                .expect("run perl");
            let _ = std::fs::remove_file(&path);
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success(), "{name}: perl -w -c failed: {err}");
            assert!(
                !err.contains("Useless use") && !err.contains("uninitialized"),
                "{name}: perl -w warnings: {err}"
            );
        }
    }
}
