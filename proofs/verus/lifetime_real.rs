// REAL-CODE PROOF of `src/shir_passes/lifetime.rs` — the shipped pass file
// is compiled into this proof crate with `#[path = ...]` and its real
// `span_first`, `span_last` and `classify_call` bodies carry
// `#[cfg_attr(verus_only, verus_spec(...))]` contracts.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs and `vstd` imports in the shipped file are erased under the
//     normal build.
//   * The `ir` module below is a STUB of `src/ir.rs` carrying only the node
//     surface this pass file touches. It abstracts the real IR types.
//   * The HashMap/HashSet walkers (`analyze_var_lifetimes`, `access`,
//     `walk_stmts`, `walk_stmt`, `walk_expr`, `walk_arith`,
//     `mark_vars_escape`, `mark_stmt_vars_escape`,
//     `mark_stmts_vars_escape`, `mark_arith_vars_escape`) and the
//     `VarLifetimes` analysis hook are not verified here. The proof covers
//     the pure decisions the walk feeds: the span-touch min/max update and
//     the special-call dispatch table.
//
// PROVED (for every option/position and call name):
//   * `span_first(old, pos)` is the minimum-style first touch: `pos` when
//     `old` is None, else `min(old, pos)` (spec `spec_span_first`); it never
//     moves the first position later (`r <= f` and `r <= pos`).
//   * `span_last(old, pos)` is the maximum-style last touch: `pos` when
//     `old` is None, else `max(old, pos)` (spec `spec_span_last`); it never
//     moves the last position earlier (`r >= l` and `r >= pos`).
//     Together these are the fix for the elsif/Arrow position-order defect:
//     a later walk at an earlier position cannot shrink the span.
//   * `classify_call(func)` matches the source's dispatch table exactly
//     (spec `spec_call_class`, tags 0..5): `getVar` -> GetVar, `setVar` -> SetVar,
//     `setArray`/`setArrayAppend` -> SetArray, `define`/`fnCall` -> Closure,
//     the fifteen subprocess-boundary names (`exec`, `pipeline`, `capture`,
//     `captureWords`, `redirect`, `subshell`, `background`, `forLoop`,
//     `whileLoop`, `whileLoopSync`, `cstyleFor`, `cstyleForSync`, `forIn`,
//     `forOf`, `commandSubstitution`) -> Subprocess, all other names ->
//     Ordinary. The memory-seam test stays before this table in `walk_expr`.
//   * Fidelity pins mirror the pass's span and dispatch shapes.
//
// SOURCE EDITS (semantics-preserving):
//   * `access` uses `span_first` / `span_last` with `HashMap::get(..).copied()`
//     and `insert` instead of `get_mut`; the stored min/max values and the
//     final map contents are unchanged.
//   * the `walk_expr` call dispatch is written as an `is_mem_seam_call` test
//     followed by `match classify_call(func.as_str())`; the arm order and
//     every early return are unchanged.
//
// TRUSTED BOUNDARY (not proved here):
//   * the vstd specs for String/str/Option/usize primitives;
//   * the stub `ir` types stand for the real `IrExpr`/`IrStmt`/`ArithAst`;
//   * the HashMap/HashSet mutation and the whole recursive walk (the proof
//     covers the pure span update and dispatch decisions, not the set
//     machinery or the traversal);
//   * semantic soundness of the walk (occurrence coverage, access-log
//     containment, escape retention) is the standalone model's theorem in
//     `proofs/verus/lifetime.rs`, not re-proved here.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/lifetime_real.rs

#![feature(proc_macro_hygiene)]
#![allow(unused, dead_code)]
#[cfg(verus_only)]
use vstd::prelude::*;

pub mod shir_nodes {
    use super::ir::{IrExpr, IrStmt};

    pub trait ExtNode {
        fn children(&self) -> Vec<&IrStmt>;
    }

    pub trait ExtExpr {
        fn children(&self) -> Vec<&IrExpr>;
    }
}

pub mod ir {
    use super::shir_nodes::{ExtExpr, ExtNode};

    pub enum Sigil {
        Scalar,
    }

    pub enum StrStyle {
        DoubleQuoted,
    }

    pub enum BinOpKind {
        Add,
    }

    pub struct IrType;

    pub struct JsonValue;

    pub enum InterpPart {
        Lit(String),
        Expr(Box<IrExpr>),
    }

    pub enum ArithAst {
        Num(i64),
        Var(String),
        Ident(String),
        Index { var: String, key: Box<ArithAst> },
        Bin { op: String, lhs: Box<ArithAst>, rhs: Box<ArithAst> },
        Un { op: String, arg: Box<ArithAst> },
        Cond { test: Box<ArithAst>, then: Box<ArithAst>, else_: Box<ArithAst> },
        Assign { var: String, op: String, rhs: Box<ArithAst> },
        IncDec { var: String, delta: i64, prefix: bool },
        Sizeof(IrType),
        Cast { ty: IrType, arg: Box<ArithAst> },
    }

    pub enum IrExpr {
        Int(i64),
        Str(String, StrStyle),
        Var(String, Option<Sigil>),
        Index { var: String, key: Box<IrExpr> },
        BinOp { lhs: Box<IrExpr>, op: BinOpKind, rhs: Box<IrExpr> },
        Call { func: String, args: Vec<IrExpr> },
        MethodCall { obj: Box<IrExpr>, method: String, args: Vec<IrExpr> },
        Ternary { cond: Box<IrExpr>, then: Box<IrExpr>, else_: Box<IrExpr> },
        DefinedOr { expr: Box<IrExpr>, default: Box<IrExpr> },
        Interpolate(Vec<InterpPart>),
        Capture { expr: Box<IrExpr>, native: bool },
        Regex { pattern: String, flags: String },
        Range { start: i64, end: i64 },
        RawExpr(String),
        Arrow(Vec<IrStmt>),
        Array(Vec<IrExpr>),
        ArrayComp {
            var: String,
            iter: Box<IrExpr>,
            elem: Box<IrExpr>,
            cond: Option<Box<IrExpr>>,
        },
        Lambda { params: Vec<String>, body: Vec<IrStmt> },
        Arith(Box<ArithAst>, Option<String>),
        Bool(bool),
        Json(JsonValue),
        Ident(String),
        Object(Vec<(String, IrExpr)>),
        Splice(Box<IrExpr>),
        Ext(Box<dyn ExtExpr>),
    }

    pub struct AssignTarget {
        pub var: String,
        pub sigil: Option<Sigil>,
        pub indices: Vec<IrExpr>,
    }

    pub struct Decl {
        pub name: String,
        pub sigil: Option<Sigil>,
    }

    pub struct IrCaseClause {
        pub patterns: Vec<String>,
        pub body: Vec<IrStmt>,
    }

    pub struct TryExcept {
        pub match_expr: Option<IrExpr>,
        pub as_name: Option<String>,
        pub body: Vec<IrStmt>,
    }

    pub struct SelectClause {
        pub comm: String,
        pub target: Option<String>,
        pub ch: Option<IrExpr>,
        pub value: Option<IrExpr>,
        pub body: Vec<IrStmt>,
    }

    pub struct IrRedirect {
        pub fd: Option<i32>,
        pub mode: String,
        pub target: IrExpr,
        pub interpolate: bool,
    }

    pub struct AsmSpec {
        pub template: String,
        pub volatile: bool,
        pub outputs: Vec<(String, IrExpr)>,
        pub inputs: Vec<(String, IrExpr)>,
        pub clobbers: Vec<String>,
    }

    pub enum IrStmt {
        Ext(Box<dyn ExtNode>),
        Output { value: IrExpr, newline: bool, target: Option<String> },
        WriteFile { path: IrExpr, content: IrExpr, append: bool },
        Assign { targets: Vec<AssignTarget>, expr: IrExpr, asm: Option<AsmSpec> },
        Declare { vars: Vec<Decl>, init: Option<IrExpr>, local: bool },
        DeclareArray { var: String, sigil: Option<Sigil>, elements: Vec<IrExpr> },
        If { cond: IrExpr, then: Vec<IrStmt>, elsifs: Vec<(IrExpr, Vec<IrStmt>)>, else_: Vec<IrStmt> },
        Try { body: Vec<IrStmt>, excepts: Vec<TryExcept>, else_body: Vec<IrStmt>, finally_body: Vec<IrStmt> },
        For { var: String, iter: IrExpr, body: Vec<IrStmt> },
        ForInit { init: Vec<IrStmt>, cond: IrExpr, step: Vec<IrStmt>, body: Vec<IrStmt> },
        Continue,
        Break,
        While { cond: IrExpr, body: Vec<IrStmt> },
        DoWhile { body: Vec<IrStmt>, cond: IrExpr, until: bool },
        Die { expr: IrExpr, carp: bool },
        Warn { expr: IrExpr, carp: bool },
        Exec {
            cmd: IrExpr,
            args: Vec<IrExpr>,
            capture: Option<String>,
            redirects: Vec<IrExpr>,
            env: Vec<(String, IrExpr)>,
        },
        Pipeline {
            stages: Vec<Vec<IrStmt>>,
            last_output: Option<String>,
            capture: Option<String>,
            cmd_str: Option<String>,
        },
        Return(Option<IrExpr>),
        Exit(Option<IrExpr>),
        SetChildError(IrExpr),
        Require(String),
        RawText(String),
        Case { discriminant: IrExpr, clauses: Vec<IrCaseClause> },
        Redirect { inner: Vec<IrStmt>, redirects: Vec<IrRedirect> },
        Function { name: String, params: Vec<String>, body: Vec<IrStmt>, named_blocks: Vec<(String, Vec<IrStmt>)> },
        Subshell(Vec<IrStmt>),
        Background(Vec<IrStmt>),
        Select { clauses: Vec<SelectClause> },
        Asm {
            template: String,
            volatile: bool,
            outputs: Vec<(String, IrExpr)>,
            inputs: Vec<(String, IrExpr)>,
            clobbers: Vec<String>,
        },
        Block(Vec<IrStmt>),
        Expr(IrExpr),
        Label(String),
        Goto(String),
        Shaderize { var: String, start: i64, end: i64, step: i64, op: String, body: Vec<IrStmt> },
    }

    pub struct IrSub {
        pub name: String,
        pub params: Vec<String>,
        pub param_defaults: Vec<Option<IrExpr>>,
        pub body: Vec<IrStmt>,
    }

    pub struct IrProgram {
        pub stmts: Vec<IrStmt>,
        pub subs: Vec<IrSub>,
    }

    pub struct VarLifetime {
        pub first: usize,
        pub last: usize,
        pub escapes: bool,
    }

    pub fn is_mem_seam_call(_func: &str) -> bool {
        false
    }

    pub fn str_arg_at(_args: &[IrExpr], _idx: usize) -> Option<&str> {
        None
    }

    pub fn mem_seam_target(raw: &str) -> (&str, &str) {
        (raw, raw)
    }
}

pub mod shir_passes {
    use super::ir::IrProgram;
    use std::collections::{HashMap, HashSet};

    pub struct PassContext {
        pub var_live_ranges: HashMap<String, (usize, usize)>,
        pub var_escapes: HashSet<String>,
    }

    pub trait Analysis {
        fn name(&self) -> &'static str;
        fn run(&self, prog: &IrProgram, ctx: &mut PassContext);
    }
}

pub trait Analysis {
    fn name(&self) -> &'static str;
    fn run(&self, prog: &ir::IrProgram, ctx: &mut shir_passes::PassContext);
}

verus! {

// ---- span-touch updates ---------------------------------------------------

pub open spec fn spec_span_first(old: Option<usize>, pos: usize) -> usize {
    match old {
        Some(f) => if pos < f { pos } else { f },
        None => pos,
    }
}

pub open spec fn spec_span_last(old: Option<usize>, pos: usize) -> usize {
    match old {
        Some(l) => if pos > l { pos } else { l },
        None => pos,
    }
}

// ---- special-call dispatch table ------------------------------------------

pub open spec fn spec_call_class(func: Seq<char>) -> nat {
    if func == "getVar"@ {
        0
    } else if func == "setVar"@ {
        1
    } else if func == "setArray"@ || func == "setArrayAppend"@ {
        2
    } else if func == "define"@ || func == "fnCall"@ {
        3
    } else if func == "exec"@
        || func == "pipeline"@
        || func == "capture"@
        || func == "captureWords"@
        || func == "redirect"@
        || func == "subshell"@
        || func == "background"@
        || func == "forLoop"@
        || func == "whileLoop"@
        || func == "whileLoopSync"@
        || func == "cstyleFor"@
        || func == "cstyleForSync"@
        || func == "forIn"@
        || func == "forOf"@
        || func == "commandSubstitution"@
    {
        4
    } else {
        5
    }
}

// ---- fidelity pins --------------------------------------------------------

proof fn pin_span_first_is_min() {
    assert(spec_span_first(None, 4) == 4);
    assert(spec_span_first(Some(5), 2) == 2);
    assert(spec_span_first(Some(5), 7) == 5);
    assert(spec_span_first(Some(5), 5) == 5);
}

proof fn pin_span_last_is_max() {
    assert(spec_span_last(None, 4) == 4);
    assert(spec_span_last(Some(5), 7) == 7);
    assert(spec_span_last(Some(5), 2) == 5);
    assert(spec_span_last(Some(5), 5) == 5);
}

// The elsif/Arrow witness: touch 3, then touch 2 at the enclosing If's
// position. The span stays [1, 3] instead of shrinking to [1, 2].
proof fn pin_out_of_order_touch_does_not_shrink_span() {
    let first = spec_span_first(Some(1), 3);
    let last = spec_span_last(Some(1), 3);
    assert(first == 1);
    assert(last == 3);
    assert(spec_span_first(Some(first), 2) == 1);
    assert(spec_span_last(Some(last), 2) == 3);
}

proof fn pin_call_table_special() {
    assert(spec_call_class("getVar"@) == 0);
    assert(spec_call_class("setVar"@) == 1);
    assert(spec_call_class("setArray"@) == 2);
    assert(spec_call_class("setArrayAppend"@) == 2);
    assert(spec_call_class("define"@) == 3);
    assert(spec_call_class("fnCall"@) == 3);
}

proof fn pin_call_table_subprocess() {
    assert(spec_call_class("exec"@) == 4);
    assert(spec_call_class("pipeline"@) == 4);
    assert(spec_call_class("capture"@) == 4);
    assert(spec_call_class("captureWords"@) == 4);
    assert(spec_call_class("redirect"@) == 4);
    assert(spec_call_class("subshell"@) == 4);
    assert(spec_call_class("background"@) == 4);
    assert(spec_call_class("forLoop"@) == 4);
    assert(spec_call_class("whileLoop"@) == 4);
    assert(spec_call_class("whileLoopSync"@) == 4);
    assert(spec_call_class("cstyleFor"@) == 4);
    assert(spec_call_class("cstyleForSync"@) == 4);
    assert(spec_call_class("forIn"@) == 4);
    assert(spec_call_class("forOf"@) == 4);
    assert(spec_call_class("commandSubstitution"@) == 4);
}

proof fn pin_call_table_ordinary(f: String) {
    assert(spec_call_class("echo"@) == 5);
    assert(spec_call_class("param"@) == 5);
    assert(spec_call_class("brace"@) == 5);
    assert(spec_call_class(f@) == 0 || spec_call_class(f@) == 1
        || spec_call_class(f@) == 2 || spec_call_class(f@) == 3
        || spec_call_class(f@) == 4 || spec_call_class(f@) == 5);
}

} // verus!

#[path = "../../src/shir_passes/lifetime.rs"]
mod real;

fn main() {}
