// REAL-CODE PROOF of pure text-decision helpers in `src/transforms/text_ops.rs`.
//
// The shipped transform file is compiled into this proof crate with
// `#[path = ...]` and the real helper bodies carry
// `#[cfg_attr(verus_only, verus_spec(...))]` contracts, so Verus checks the
// shipped source, not a hand-copied rewrite.
//
// PROVED HERE (real bodies):
//   * `tr_class_members` — only [:lower:], [:upper:], [:digit:] map to their
//     exact ASCII member strings; every other class returns None.
//   * `decode_echo_escapes` — the full echo -e decoder: fixed escapes, up to
//     three octal digits (NUL refuses), `\x` with up to two hex digits (no
//     digit emits literal backslash-x), unknown escapes pass through, and
//     `\c`/`\u`/`\U` refuse; the result equals `decode_echo_escapes_spec(s@)`.
//
// NOT PROVED HERE (still only the hand-model proofs in text_ops_field_spec.rs
// and text_ops_decisions_spec.rs): `parse_field_spec`, `head_count`,
// `seq_text`. They use std iterators / `str::parse` / `split` that Verus does
// not model; a real proof needs a source rewrite plus generator anchor updates.
//
// SOURCE EDITS (semantics-preserving):
//   * tr_class_members: `match s { "..." => ... }` -> if/else string equality
//     (Verus cannot pattern-match &str literals).
//   * decode_echo_escapes: `chars().all(...)`-free; the two inner octal/hex
//     loops use explicit `match cs.get(i)` instead of `and_then` and a
//     sentinel stop (`n = 2`) instead of `break`; `if n == 0` becomes
//     `if i == start`; the literal `\x` push becomes two `push(char)` calls;
//     the decoded char is bound before `out.push(ch)`.
//   These changed the anchor text checked by gen_text_ops_decisions_spec.py
//   and gen_try_lower_tr_spec.py; both anchor lists are updated to match.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs, `proof!` blocks and `vstd` imports in the shipped file are
//     erased under the normal build.
//   * The `ir`, `shir_nodes`, `transforms`, `parser` and `shir` modules below
//     are STUBS carrying only the surface that text_ops.rs needs to compile.
//     They abstract the real IR/node/registry types; the proof covers the pure
//     helper decisions, not the structural walkers. Node stub `children_mut` /
//     `children` return empty vectors.
//
// TRUSTED BOUNDARY:
//   * `assume_specification` entries for `char::to_digit` and
//     `char::from_u32` below (standard library behaviour, not proved here);
//   * vstd specs for String/Vec/char/Seq primitives;
//   * the stub IR/node/registry modules.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/text_ops_helpers_real.rs

#![feature(proc_macro_hygiene)]
#![allow(unused, dead_code)]
#[cfg(verus_only)]
use vstd::prelude::*;
#[cfg(verus_only)]
use vstd::string::*;

#[allow(unused, dead_code)]
pub mod ir {
#[derive(Debug, Clone, PartialEq)]
pub struct JsonValue;
impl JsonValue {
    pub fn as_array(&self) -> Option<&Vec<JsonValue>> { None }
    pub fn get(&self, _k: &str) -> Option<&JsonValue> { None }
    pub fn as_str(&self) -> Option<&str> { None }
    pub fn is_null(&self) -> bool { true }
}
#[derive(Debug, Clone, PartialEq)]
pub enum IrType { Dummy }
#[derive(Debug, Clone, PartialEq)]
pub enum Sigil { Scalar, Array, Hash }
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

#[derive(Debug, Clone, PartialEq)]
pub enum InterpPart {
    Lit(String),
    Expr(Box<IrExpr>),
}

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
    Json(JsonValue),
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

#[derive(Debug, Clone, PartialEq)]
pub enum FieldRange {
    Single(u32),
    Range { start: u32, end: u32 },
}

#[derive(Debug, Clone, PartialEq)]
pub struct AssignTarget {
    pub var: String,
    /// Optional backend sigil annotation (see Var).
    pub sigil: Option<Sigil>,
    pub indices: Vec<IrExpr>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Decl {
    pub name: String,
    /// Optional backend sigil annotation (see Var).
    pub sigil: Option<Sigil>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IrCaseClause {
    pub patterns: Vec<String>,
    pub body: Vec<IrStmt>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TryExcept {
    /// Optional exception-class test expression (None = bare `except`).
    pub match_expr: Option<Box<IrExpr>>,
    /// Optional binding name for the caught exception (None = not bound).
    pub as_name: Option<String>,
    pub body: Vec<IrStmt>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SelectClause {
    /// "recv" | "send" | "default".
    pub comm: String,
    /// recv: optional target var for the received value (None = bare `<-ch`).
    pub target: Option<String>,
    /// recv/send: the channel expression (None for default).
    pub ch: Option<Box<IrExpr>>,
    /// send: the value expression to push (None for recv/default).
    pub value: Option<Box<IrExpr>>,
    pub body: Vec<IrStmt>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IrRedirect {
    pub fd: Option<i32>,
    pub mode: String, // "r" | "w" | "a" | "r+" | "wc" | "heredoc" | "herestring" | "unsupported"
    pub target: IrExpr,
    /// Whether an unquoted heredoc body should be interpolated (ESTree path).
    pub interpolate: bool,
}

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
}
#[allow(unused, dead_code)]
pub mod shir_nodes {
use crate::ir::*;
pub trait ExtNode: std::fmt::Debug + Send + Sync {
    fn tag(&self) -> &'static str;
    fn children_mut(&mut self) -> Vec<&mut IrStmt>;
    fn children(&self) -> Vec<&IrStmt>;
    fn clone_box(&self) -> Box<dyn ExtNode>;
    fn as_any(&self) -> &dyn std::any::Any;
}
impl Clone for Box<dyn ExtNode> { fn clone(&self) -> Self { self.clone_box() } }
impl PartialEq for Box<dyn ExtNode> { fn eq(&self, other: &Self) -> bool { self.tag() == other.tag() } }
pub trait ExtExpr: std::fmt::Debug + Send + Sync {
    fn tag(&self) -> &'static str;
    fn children_mut(&mut self) -> Vec<&mut IrExpr>;
    fn children(&self) -> Vec<&IrExpr>;
    fn clone_box(&self) -> Box<dyn ExtExpr>;
    fn as_any(&self) -> &dyn std::any::Any;
}
impl Clone for Box<dyn ExtExpr> { fn clone(&self) -> Self { self.clone_box() } }
impl PartialEq for Box<dyn ExtExpr> { fn eq(&self, other: &Self) -> bool { self.tag() == other.tag() } }
#[derive(Debug, Clone, PartialEq)]
pub struct AddressOf {
    pub operand: IrExpr,
}
impl ExtExpr for AddressOf {
    fn tag(&self) -> &'static str { "AddressOf" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct AffixStrip {
    pub text: IrExpr,
    pub pattern: IrExpr,
    pub prefix: bool,
}
impl ExtExpr for AffixStrip {
    fn tag(&self) -> &'static str { "AffixStrip" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct ArrayLen {
    pub array: IrExpr,
}
impl ExtExpr for ArrayLen {
    fn tag(&self) -> &'static str { "ArrayLen" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct CaseTransform {
    pub text: IrExpr,
    pub upper: bool,
}
impl ExtExpr for CaseTransform {
    fn tag(&self) -> &'static str { "CaseTransform" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct CgoCall {
    pub target: String,
    pub args: Vec<IrExpr>,
}
impl ExtExpr for CgoCall {
    fn tag(&self) -> &'static str { "CgoCall" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct CharExtract {
    pub text: IrExpr,
    pub byte_mode: bool,
}
impl ExtExpr for CharExtract {
    fn tag(&self) -> &'static str { "CharExtract" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct CharTranslate {
    pub text: IrExpr,
    pub from: String,
    pub to: String,
    pub delete: bool,
    pub squeeze: bool,
}
impl ExtExpr for CharTranslate {
    fn tag(&self) -> &'static str { "CharTranslate" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct CloneDeep {
    pub value: IrExpr,
}
impl ExtExpr for CloneDeep {
    fn tag(&self) -> &'static str { "CloneDeep" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct CountedFor {
    pub var: String,
    pub init: i64,
    pub step: i64,
    pub cond: IrExpr,
    pub body: Vec<IrStmt>,
}
impl ExtNode for CountedFor {
    fn tag(&self) -> &'static str { "CountedFor" }
    fn children_mut(&mut self) -> Vec<&mut IrStmt> { Vec::new() }
    fn children(&self) -> Vec<&IrStmt> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtNode> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct CutAt {
    pub text: IrExpr,
    pub delim: String,
    pub head: bool,
    pub first: bool,
}
impl ExtExpr for CutAt {
    fn tag(&self) -> &'static str { "CutAt" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct CutsetTrim {
    pub text: IrExpr,
    pub cutset: IrExpr,
    pub side: Option<String>,
}
impl ExtExpr for CutsetTrim {
    fn tag(&self) -> &'static str { "CutsetTrim" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct Deref {
    pub pointer: IrExpr,
}
impl ExtExpr for Deref {
    fn tag(&self) -> &'static str { "Deref" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct ElementRead {
    pub coll: IrExpr,
    pub key: IrExpr,
}
impl ExtExpr for ElementRead {
    fn tag(&self) -> &'static str { "ElementRead" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct FieldExtract {
    pub text: IrExpr,
    pub delimiter: String,
    pub fields: Vec<FieldRange>,
    pub suppress_no_delim: bool,
    pub output_delimiter: Option<String>,
}
impl ExtExpr for FieldExtract {
    fn tag(&self) -> &'static str { "FieldExtract" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct FieldGrab {
    pub text: IrExpr,
    pub off: IrExpr,
    pub delim: String,
}
impl ExtExpr for FieldGrab {
    fn tag(&self) -> &'static str { "FieldGrab" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct FieldRead {
    pub object: IrExpr,
    pub name: String,
}
impl ExtExpr for FieldRead {
    fn tag(&self) -> &'static str { "FieldRead" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct FieldStrip {
    pub text: IrExpr,
    pub off: IrExpr,
    pub delim: String,
}
impl ExtExpr for FieldStrip {
    fn tag(&self) -> &'static str { "FieldStrip" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct FieldStripEnd {
    pub text: IrExpr,
    pub off: IrExpr,
    pub delim: String,
}
impl ExtExpr for FieldStripEnd {
    fn tag(&self) -> &'static str { "FieldStripEnd" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct ForEachLine {
    pub source: IrExpr,
    pub var: String,
    pub body: Vec<IrStmt>,
    pub limit: Option<Box<IrExpr>>,
}
impl ExtNode for ForEachLine {
    fn tag(&self) -> &'static str { "ForEachLine" }
    fn children_mut(&mut self) -> Vec<&mut IrStmt> { Vec::new() }
    fn children(&self) -> Vec<&IrStmt> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtNode> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct FsCommand {
    pub cmd: String,
    pub argv: IrExpr,
}
impl ExtExpr for FsCommand {
    fn tag(&self) -> &'static str { "FsCommand" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct FsModifiedSinceRead {
    pub path: IrExpr,
}
impl ExtExpr for FsModifiedSinceRead {
    fn tag(&self) -> &'static str { "FsModifiedSinceRead" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct FsNewerThan {
    pub left: IrExpr,
    pub right: IrExpr,
    pub newer: bool,
}
impl ExtExpr for FsNewerThan {
    fn tag(&self) -> &'static str { "FsNewerThan" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct FsSameFile {
    pub left: IrExpr,
    pub right: IrExpr,
}
impl ExtExpr for FsSameFile {
    fn tag(&self) -> &'static str { "FsSameFile" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct GpuOp {
    pub device: String,
    pub verb: String,
    pub slot: String,
    pub payload: IrExpr,
    pub id: String,
}
impl ExtNode for GpuOp {
    fn tag(&self) -> &'static str { "GpuOp" }
    fn children_mut(&mut self) -> Vec<&mut IrStmt> { Vec::new() }
    fn children(&self) -> Vec<&IrStmt> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtNode> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct MapLiteral {
    pub keys: Vec<IrExpr>,
    pub values: Vec<IrExpr>,
}
impl ExtExpr for MapLiteral {
    fn tag(&self) -> &'static str { "MapLiteral" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct NewlineStrip {
    pub text: IrExpr,
}
impl ExtExpr for NewlineStrip {
    fn tag(&self) -> &'static str { "NewlineStrip" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct PathName {
    pub text: IrExpr,
    pub which: String,
}
impl ExtExpr for PathName {
    fn tag(&self) -> &'static str { "PathName" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct ReadLine {

}
impl ExtExpr for ReadLine {
    fn tag(&self) -> &'static str { "ReadLine" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct RegCount {
    pub text: IrExpr,
    pub pattern: String,
}
impl ExtExpr for RegCount {
    fn tag(&self) -> &'static str { "RegCount" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct RegSub {
    pub text: IrExpr,
    pub pattern: String,
    pub replacement: String,
    pub global: bool,
    pub line_mode: bool,
}
impl ExtExpr for RegSub {
    fn tag(&self) -> &'static str { "RegSub" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct RegexpFind {
    pub text: IrExpr,
    pub pattern: IrExpr,
}
impl ExtExpr for RegexpFind {
    fn tag(&self) -> &'static str { "RegexpFind" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct RepeatStr {
    pub text: IrExpr,
    pub count: IrExpr,
}
impl ExtExpr for RepeatStr {
    fn tag(&self) -> &'static str { "RepeatStr" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct SortLines {
    pub text: IrExpr,
    pub source: Option<String>,
    pub key: String,
    pub numeric: bool,
    pub reverse: bool,
    pub unique: bool,
    pub ignore_case: bool,
}
impl ExtExpr for SortLines {
    fn tag(&self) -> &'static str { "SortLines" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct Split {
    pub text: IrExpr,
    pub delim: String,
    pub is_regex: bool,
    pub in_place: Option<bool>,
}
impl ExtExpr for Split {
    fn tag(&self) -> &'static str { "Split" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct Spread {
    pub expr: IrExpr,
}
impl ExtExpr for Spread {
    fn tag(&self) -> &'static str { "Spread" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct StrLen {
    pub text: IrExpr,
}
impl ExtExpr for StrLen {
    fn tag(&self) -> &'static str { "StrLen" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct StrSplice {
    pub base: IrExpr,
    pub start: IrExpr,
    pub end: IrExpr,
    pub repl: IrExpr,
}
impl ExtExpr for StrSplice {
    fn tag(&self) -> &'static str { "StrSplice" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct StringAffix {
    pub text: IrExpr,
    pub pattern: IrExpr,
    pub prefix: bool,
}
impl ExtExpr for StringAffix {
    fn tag(&self) -> &'static str { "StringAffix" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct StringContains {
    pub text: IrExpr,
    pub pattern: IrExpr,
}
impl ExtExpr for StringContains {
    fn tag(&self) -> &'static str { "StringContains" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct StringTrim {
    pub text: IrExpr,
    pub leading: bool,
    pub trailing: bool,
}
impl ExtExpr for StringTrim {
    fn tag(&self) -> &'static str { "StringTrim" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct Substitute {
    pub text: IrExpr,
    pub pattern: String,
    pub replacement: String,
    pub global: bool,
    pub ignore_case: bool,
}
impl ExtExpr for Substitute {
    fn tag(&self) -> &'static str { "Substitute" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct SubStrExtract {
    pub text: IrExpr,
    pub offset: IrExpr,
    pub length: Option<Box<IrExpr>>,
}
impl ExtExpr for SubStrExtract {
    fn tag(&self) -> &'static str { "SubStrExtract" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct TakeLines {
    pub text: IrExpr,
    pub count: IrExpr,
    pub from_end: bool,
    pub bytes: bool,
}
impl ExtExpr for TakeLines {
    fn tag(&self) -> &'static str { "TakeLines" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct TextFilter {
    pub src: IrExpr,
    pub ops: String,
}
impl ExtExpr for TextFilter {
    fn tag(&self) -> &'static str { "TextFilter" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct TypeAssert {
    pub expr: IrExpr,
    pub kind: String,
}
impl ExtExpr for TypeAssert {
    fn tag(&self) -> &'static str { "TypeAssert" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct UniqLines {
    pub text: IrExpr,
    pub source: Option<String>,
    pub skip: i64,
    pub count: bool,
}
impl ExtExpr for UniqLines {
    fn tag(&self) -> &'static str { "UniqLines" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct WalkDir {
    pub source: IrExpr,
    pub var: String,
    pub body: Vec<IrStmt>,
    pub type_filter: Option<String>,
    pub name_filter: Option<String>,
    pub maxdepth: Option<Box<IrExpr>>,
}
impl ExtNode for WalkDir {
    fn tag(&self) -> &'static str { "WalkDir" }
    fn children_mut(&mut self) -> Vec<&mut IrStmt> { Vec::new() }
    fn children(&self) -> Vec<&IrStmt> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtNode> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct WordCount {
    pub text: IrExpr,
}
impl ExtExpr for WordCount {
    fn tag(&self) -> &'static str { "WordCount" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct Argv {

}
impl ExtExpr for Argv {
    fn tag(&self) -> &'static str { "Argv" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct ErrLine {
    pub value: IrExpr,
}
impl ExtExpr for ErrLine {
    fn tag(&self) -> &'static str { "ErrLine" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
#[derive(Debug, Clone, PartialEq)]
pub struct FieldWrite {
    pub object: IrExpr,
    pub name: String,
    pub value: IrExpr,
}
impl ExtExpr for FieldWrite {
    fn tag(&self) -> &'static str { "FieldWrite" }
    fn children_mut(&mut self) -> Vec<&mut IrExpr> { Vec::new() }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtExpr> { Box::new(self.clone()) }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
}
#[allow(unused, dead_code)]
pub mod transforms {
    pub fn target() -> Option<String> { None }
    pub fn set_target(_t: Option<&str>) {}
    pub mod planner { pub fn node_manifest(_t: &str) -> Vec<&'static str> { Vec::new() } }
    pub mod arith_forms { use crate::ir::*; pub fn transform(_stmts: &mut Vec<IrStmt>) -> bool { false } }
    pub mod const_capture_fold { use crate::ir::*; pub fn const_printf_output(_e: &IrExpr) -> Option<String> { None } }
    pub mod shir_pipeline_native { use crate::ir::*; pub fn transform(_stmts: &mut Vec<IrStmt>) -> bool { false } }
}
#[allow(unused, dead_code)]
pub mod parser { pub mod commands { pub struct Cmds; pub fn parse_commands_from_text(_s: &str) -> Option<Cmds> { None } } }
#[allow(unused, dead_code)]
pub mod shir {
    use crate::ir::*;
    pub struct Prog { pub stmts: Vec<IrStmt> }
    pub fn ast_to_ir_raw(_c: &crate::parser::commands::Cmds) -> Prog { Prog { stmts: Vec::new() } }
    pub fn parse_arith(_s: &str) -> Option<ArithAst> { None }
}


verus! {
pub open spec fn tr_class_members_spec(s: Seq<char>) -> Option<Seq<char>> {
    if s == "[:lower:]"@ { Some("abcdefghijklmnopqrstuvwxyz"@) }
    else if s == "[:upper:]"@ { Some("ABCDEFGHIJKLMNOPQRSTUVWXYZ"@) }
    else if s == "[:digit:]"@ { Some("0123456789"@) }
    else { None }
}
} // verus!

verus! {
// ── shared ASCII / integer primitives ────────────────────────────────

pub open spec fn digit(c: char) -> bool {
    '0' <= c && c <= '9'
}

pub open spec fn digit_val(c: char) -> nat {
    ((c as nat) - ('0' as nat)) as nat
}

/// Rust `i64::parse` magnitude: one or more decimal digits that fit the
/// requested bound. `parse_i64` checks the sign and the bound.
pub open spec fn parse_mag(s: Seq<char>, i: int, acc: nat) -> Option<nat>
    decreases (s.len() - i) as nat,
{
    if i >= s.len() {
        Some(acc)
    } else if !digit(s[i]) {
        None
    } else {
        let a: nat = (acc * 10 + digit_val(s[i])) as nat;
        if a > 9223372036854775808 {
            None
        } else {
            parse_mag(s, i + 1, a)
        }
    }
}

/// `s.parse::<i64>().ok()` over the slice starting at `start`: optional
/// '+'/'-', at least one ASCII digit, and the value in i64 range.
pub open spec fn parse_i64_from(s: Seq<char>, start: int) -> Option<int> {
    if start >= s.len() {
        None
    } else if s[start] == '+' {
        if start + 1 >= s.len() {
            None
        } else {
            match parse_mag(s, start + 1, 0) {
                Some(m) => if m <= 9223372036854775807 { Some(m as int) } else { None },
                None => None,
            }
        }
    } else if s[start] == '-' {
        if start + 1 >= s.len() {
            None
        } else {
            match parse_mag(s, start + 1, 0) {
                Some(m) => if m <= 9223372036854775808 { Some(-(m as int)) } else { None },
                None => None,
            }
        }
    } else {
        match parse_mag(s, start, 0) {
            Some(m) => if m <= 9223372036854775807 { Some(m as int) } else { None },
            None => None,
        }
    }
}

pub open spec fn parse_i64(s: Seq<char>) -> Option<int> {
    parse_i64_from(s, 0)
}

pub open spec fn prepend(c: char, tail: Option<Seq<char>>) -> Option<Seq<char>> {
    match tail {
        Some(r) => Some(seq![c].add(r)),
        None => None,
    }
}

pub open spec fn prepend2(a: char, b: char, tail: Option<Seq<char>>) -> Option<Seq<char>> {
    match tail {
        Some(r) => Some(seq![a, b].add(r)),
        None => None,
    }
}

// ── decode_tr_escapes ────────────────────────────────────────────────

/// The escape table POSIX `tr` owns: `\n \t \r \a \b \f \v \\`.
pub open spec fn tr_escape(c: char) -> Option<char> {
    if c == 'n' { Some('\n') }
    else if c == 't' { Some('\t') }
    else if c == 'r' { Some('\r') }
    else if c == 'a' { Some('\u{7}') }
    else if c == 'b' { Some('\u{8}') }
    else if c == 'f' { Some('\u{c}') }
    else if c == 'v' { Some('\u{b}') }
    else if c == '\\' { Some('\\') }
    else { None }
}

pub open spec fn tr_decode(s: Seq<char>, i: int) -> Option<Seq<char>>
    decreases (s.len() - i) as nat,
{
    if i >= s.len() {
        Some(Seq::empty())
    } else if s[i] != '\\' {
        prepend(s[i], tr_decode(s, i + 1))
    } else if i + 1 >= s.len() {
        None
    } else {
        match tr_escape(s[i + 1]) {
            Some(d) => prepend(d, tr_decode(s, i + 2)),
            None => None,
        }
    }
}

pub open spec fn decode_tr_escapes_spec(s: Seq<char>) -> Option<Seq<char>> {
    tr_decode(s, 0)
}

// ── decode_echo_escapes ──────────────────────────────────────────────

pub open spec fn is_oct(c: char) -> bool {
    '0' <= c && c <= '7'
}

pub open spec fn oct_digit(c: char) -> nat {
    ((c as nat) - ('0' as nat)) as nat
}

pub open spec fn is_hex_digit(c: char) -> bool {
    digit(c) || ('a' <= c && c <= 'f') || ('A' <= c && c <= 'F')
}

pub open spec fn hex_digit(c: char) -> nat {
    if digit(c) {
        digit_val(c)
    } else if 'a' <= c && c <= 'f' {
        ((c as nat) - ('a' as nat) + 10) as nat
    } else {
        ((c as nat) - ('A' as nat) + 10) as nat
    }
}

/// Fixed single-character escapes of `echo -e`.
pub open spec fn fixed_echo(c: char) -> Option<char> {
    if c == 'a' { Some('\u{7}') }
    else if c == 'b' { Some('\u{8}') }
    else if c == 'e' || c == 'E' { Some('\u{1b}') }
    else if c == 'f' { Some('\u{c}') }
    else if c == 'n' { Some('\n') }
    else if c == 'r' { Some('\r') }
    else if c == 't' { Some('\t') }
    else if c == 'v' { Some('\u{b}') }
    else if c == '\\' { Some('\\') }
    else { None }
}

/// The octal loop consumes at most two more digits at `i`.
pub open spec fn oct_consumed(s: Seq<char>, i: int) -> int {
    if i < s.len() && is_oct(s[i]) {
        if i + 1 < s.len() && is_oct(s[i + 1]) { 2 } else { 1 }
    } else {
        0
    }
}

pub open spec fn oct_value(s: Seq<char>, i: int, first: nat) -> nat {
    if i < s.len() && is_oct(s[i]) {
        if i + 1 < s.len() && is_oct(s[i + 1]) {
            first * 64 + oct_digit(s[i]) * 8 + oct_digit(s[i + 1])
        } else {
            first * 8 + oct_digit(s[i])
        }
    } else {
        first
    }
}

/// The `\x` loop consumes at most two hex digits at `i`.
pub open spec fn hex_consumed(s: Seq<char>, i: int) -> int {
    if i < s.len() && is_hex_digit(s[i]) {
        if i + 1 < s.len() && is_hex_digit(s[i + 1]) { 2 } else { 1 }
    } else {
        0
    }
}

pub open spec fn hex_value(s: Seq<char>, i: int) -> nat {
    if i < s.len() && is_hex_digit(s[i]) {
        if i + 1 < s.len() && is_hex_digit(s[i + 1]) {
            hex_digit(s[i]) * 16 + hex_digit(s[i + 1])
        } else {
            hex_digit(s[i])
        }
    } else {
        0
    }
}

pub open spec fn echo_next_oct(s: Seq<char>, i: int) -> int {
    i + 2 + oct_consumed(s, i + 2)
}

pub open spec fn echo_next_hex(s: Seq<char>, i: int) -> int {
    i + 2 + hex_consumed(s, i + 2)
}

pub open spec fn echo_decode(s: Seq<char>, i: int) -> Option<Seq<char>>
    decreases (s.len() - i) as nat,
{
    if i >= s.len() {
        Some(Seq::empty())
    } else if s[i] != '\\' {
        prepend(s[i], echo_decode(s, i + 1))
    } else if i + 1 >= s.len() {
        None
    } else {
        match fixed_echo(s[i + 1]) {
            Some(d) => prepend(d, echo_decode(s, i + 2)),
            None => if is_oct(s[i + 1]) {
                if oct_value(s, i + 2, oct_digit(s[i + 1])) == 0 {
                    None
                } else {
                    prepend((oct_value(s, i + 2, oct_digit(s[i + 1])) as int) as char,
                        echo_decode(s, echo_next_oct(s, i)))
                }
            } else if s[i + 1] == 'x' {
                if hex_consumed(s, i + 2) == 0 {
                    prepend2('\\', 'x', echo_decode(s, i + 2))
                } else if hex_value(s, i + 2) == 0 {
                    None
                } else {
                    prepend((hex_value(s, i + 2) as int) as char,
                        echo_decode(s, echo_next_hex(s, i)))
                }
            } else if s[i + 1] == 'c' || s[i + 1] == 'u' || s[i + 1] == 'U' {
                None
            } else {
                prepend2('\\', s[i + 1], echo_decode(s, i + 2))
            }
        }
    }
}

pub open spec fn decode_echo_escapes_spec(s: Seq<char>) -> Option<Seq<char>> {
    echo_decode(s, 0)
}

// ── real-code loop helper specs ──────────────────────────────────────

/// Apply an accumulator prefix to a suffix result.
pub open spec fn add_opt(out: Seq<char>, o: Option<Seq<char>>) -> Option<Seq<char>> {
    match o {
        Some(x) => Some(out.add(x)),
        None => None,
    }
}

pub open spec fn oct_val_n(s: Seq<char>, start: int, m: int, first: nat) -> nat
    decreases m,
{
    if m <= 0 { first }
    else { oct_val_n(s, start, m - 1, first) * 8 + oct_digit(s[start + m - 1]) }
}

pub open spec fn hex_val_n(s: Seq<char>, start: int, m: int) -> nat
    decreases m,
{
    if m <= 0 { 0 }
    else { hex_val_n(s, start, m - 1) * 16 + hex_digit(s[start + m - 1]) }
}

#[verifier::allow(broadcast_without_trigger)]
broadcast proof fn lemma_add_opt_empty(o: Option<Seq<char>>)
    ensures add_opt(Seq::empty(), o) == o
{
    match o {
        Some(x) => { assert(Seq::empty().add(x) == x); }
        None => {}
    }
}

#[verifier::allow(broadcast_without_trigger)]
broadcast proof fn lemma_add_opt_push(out: Seq<char>, c: char, tail: Option<Seq<char>>)
    ensures add_opt(out.push(c), tail) == add_opt(out, prepend(c, tail))
{
    match tail {
        Some(x) => {
            assert(out.push(c).add(x) == out.add(seq![c]).add(x));
            assert(out.add(seq![c].add(x)) == out.add(seq![c]).add(x));
        }
        None => {}
    }
}

#[verifier::allow(broadcast_without_trigger)]
broadcast proof fn lemma_add_opt_push2(out: Seq<char>, a: char, b: char, tail: Option<Seq<char>>)
    ensures add_opt(out.push(a).push(b), tail) == add_opt(out, prepend2(a, b, tail))
{
    match tail {
        Some(x) => {
            assert(out.push(a).push(b).add(x) == out.add(seq![a, b]).add(x));
            assert(out.add(seq![a, b].add(x)) == out.add(seq![a, b]).add(x));
        }
        None => {}
    }
}

pub assume_specification[ char::to_digit ](c: char, radix: u32) -> (r: Option<u32>)
    ensures
        radix == 8 ==> (r is Some <==> '0' <= c && c <= '7'),
        radix == 8 && r is Some ==> r->Some_0 as nat == (c as nat) - ('0' as nat),
        radix == 16 ==> (r is Some <==> ('0' <= c && c <= '9') || ('a' <= c && c <= 'f') || ('A' <= c && c <= 'F')),
        radix == 16 && r is Some ==> r->Some_0 as nat == (
            if '0' <= c && c <= '9' { (c as nat) - ('0' as nat) }
            else if 'a' <= c && c <= 'f' { (c as nat) - ('a' as nat) + 10 }
            else { (c as nat) - ('A' as nat) + 10 });

pub assume_specification[ char::from_u32 ](n: u32) -> (r: Option<char>)
    ensures
        r is Some ==> r->Some_0 as nat == n as nat,
        r is Some <==> (n <= 0xD7FF || (0xE000 <= n && n <= 0x10FFFF));

pub open spec fn oct_state_ok(s: Seq<char>, start: int, i: int, n: int) -> bool {
    i == start + n
    && (n == oct_consumed(s, start)
        || (n < 2 && i < s.len() && is_oct(s[i]) && n < oct_consumed(s, start)))
}

pub open spec fn hex_state_ok(s: Seq<char>, start: int, i: int, n: int) -> bool {
    i == start + n
    && (n == hex_consumed(s, start)
        || (n < 2 && i < s.len() && is_hex_digit(s[i]) && n < hex_consumed(s, start)))
}

proof fn lemma_oct_val_n_le(s: Seq<char>, start: int, m: int, first: nat)
    requires
        start >= 0,
        start + m <= s.len(),
        0 <= m <= 2,
        first <= 7,
        m >= 1 ==> is_oct(s[start]),
        m >= 2 ==> is_oct(s[start + 1]),
    ensures
        m == 0 ==> oct_val_n(s, start, m, first) <= 7,
        m == 1 ==> oct_val_n(s, start, m, first) <= 63,
        m == 2 ==> oct_val_n(s, start, m, first) <= 511,
{
    reveal_with_fuel(oct_val_n, 3);
    if m == 0 {
        assert(oct_val_n(s, start, 0, first) == first);
    } else if m == 1 {
        assert(oct_val_n(s, start, 1, first) == first * 8 + oct_digit(s[start]));
        assert(is_oct(s[start]));
        assert(oct_digit(s[start]) <= 7);
    } else {
        assert(oct_val_n(s, start, 2, first)
            == (first * 8 + oct_digit(s[start])) * 8 + oct_digit(s[start + 1]));
        assert(is_oct(s[start]));
        assert(is_oct(s[start + 1]));
        assert(oct_digit(s[start]) <= 7);
        assert(oct_digit(s[start + 1]) <= 7);
    }
}

proof fn lemma_hex_val_n_le(s: Seq<char>, start: int, m: int)
    requires
        start >= 0,
        start + m <= s.len(),
        0 <= m <= 2,
        m >= 1 ==> is_hex_digit(s[start]),
        m >= 2 ==> is_hex_digit(s[start + 1]),
    ensures
        m == 0 ==> hex_val_n(s, start, m) <= 0,
        m == 1 ==> hex_val_n(s, start, m) <= 15,
        m == 2 ==> hex_val_n(s, start, m) <= 255,
{
    reveal_with_fuel(hex_val_n, 3);
    if m == 0 {
        assert(hex_val_n(s, start, 0) == 0);
    } else if m == 1 {
        assert(hex_val_n(s, start, 1) == hex_digit(s[start]));
        assert(is_hex_digit(s[start]));
        assert(hex_digit(s[start]) <= 15);
    } else {
        assert(hex_val_n(s, start, 2) == hex_digit(s[start]) * 16 + hex_digit(s[start + 1]));
        assert(is_hex_digit(s[start]));
        assert(is_hex_digit(s[start + 1]));
        assert(hex_digit(s[start]) <= 15);
        assert(hex_digit(s[start + 1]) <= 15);
    }
}

} // verus!


#[path = "../../src/transforms/text_ops.rs"]
mod real;

fn main() {}
