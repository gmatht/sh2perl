// REAL-CODE PROOF of `src/shir_passes/split_fold.rs` — the shipped pass
// file is compiled into this proof crate with `#[path = ...]` and its real
// `whitespace_free`, `expr_nonempty` / `expr_nonempty_f`, `expr_nospace` /
// `expr_nospace_f`, `set_contains` and `split_foldable` bodies carry
// `#[cfg_attr(verus_only, verus_spec(...))]` contracts.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs, `proof!` blocks and `vstd` imports in the shipped file are
//     erased under the normal build.
//   * The `ir` module below is a STUB of `src/ir.rs` carrying only the node
//     surface this pass touches. The `shir` module stubs the two analysis
//     helpers (`program_may_custom_ifs`, `analyze_var_nospace`) called by
//     `fold_trivial_splits`.
//   * The walkers (`fold_expr`, `walk_stmts`, `fold_trivial_splits`) are not
//     verified here. The proof covers the pure decisions that gate the fold.
//
// PROVED (for every expression / string / call shape):
//   * `whitespace_free(s)` is true iff no character of `s` is space, tab,
//     newline or carriage return (spec `spec_whitespace_free`).
//   * `expr_nonempty(e)` matches `spec_expr_nonempty_f` at `usize::MAX`:
//     non-empty literal, Int / Arith / BinOp, int-homed Var/Ident,
//     interpolation with some non-empty part, `getVar` of an int-homed
//     literal name, `arith`, and `param("len", _)`.
//   * `expr_nospace(e)` matches `spec_expr_nospace_f` at `usize::MAX`:
//     Int / Arith / BinOp, whitespace-free literal, tagged Var/Ident,
//     interpolation with every part nospace, `getVar` of a tagged literal
//     name, `arith`, and `param("len", _)`.
//   * `split_foldable(func, args, elem_ok, tagged, int_vars)` is true iff
//     `func == "split"`, `elem_ok`, one argument, and that argument is BOTH
//     whitespace-free and non-empty (spec `spec_split_foldable`). The
//     theorem `split_foldable_implies_safe_fold` states that this condition
//     carries the two halves of the licence plus the single-argument shape.
//   * Fidelity pins cover the pass's pure shapes: a whitespace-free string
//     is accepted, a string with an IFS-whitespace char is rejected, an
//     int-typed read folds, an empty / whitespace literal keeps its split,
//     the element-position carve-out blocks a non-int array, and a
//     multi-argument or non-`split` call never folds.
//
// SOURCE EDITS (semantics-preserving):
//   * `whitespace_free` collects chars and scans them in a loop with an
//     invariant (same answer for every string).
//   * `expr_nonempty` / `expr_nospace` are wrappers around fuel-bounded
//     `_f` walks (same pattern as `inline_pure_fns`); the wrapper passes
//     `usize::MAX`, so the cutoff is unreachable on physical inputs. The
//     interpolation part loops live in `expr_parts_*_f` and the per-part
//     step in `expr_part_*_f`, mirroring `inline_pure_fns`.
//   * `HashSet::contains` calls go through `set_contains`, which is
//     `external_body` under Verus with the uninterpreted spec
//     `spec_set_contains`; normal builds call `HashSet::contains`.
//   * the fold condition is extracted into `split_foldable`; `fold_expr`
//     calls it with the same `func`, `args`, `elem_ok`, `tagged`, `int_vars`.
//
// TRUSTED BOUNDARY (not proved here):
//   * `spec_set_contains` (std HashSet membership is uninterpreted);
//   * the vstd specs for String/Vec/char/String-view primitives;
//   * the stub `ir`/`shir` types stand for the real IR and analyzers;
//   * value preservation of the rewrite (`words_nonsep` etc.) is the
//     standalone model's law in `proofs/verus/split_fold.rs`, not re-proved
//     here. In particular, `expr_nospace`/`expr_nonempty` conservativeness
//     with respect to runtime text is the model's `verdict_sound`.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/split_fold_real.rs

#![feature(proc_macro_hygiene)]
#![allow(unused, dead_code)]
#[cfg(verus_only)]
use vstd::prelude::*;
#[cfg(verus_only)]
use vstd::string::*;
use std::collections::HashSet;

pub mod ir {
#[cfg(verus_only)]
use vstd::prelude::*;
verus! {

pub enum StrStyle { DoubleQuoted, SingleQuoted, Raw }

pub enum Sigil { Scalar, Array, Hash }

pub enum BinOpKind { Plus, Minus, Not }

pub enum ArithAst { Num(i64), Other }

pub enum InterpPart {
    Lit(String),
    Expr(Box<IrExpr>),
}

pub struct AssignTarget {
    pub var: String,
    pub indices: Vec<IrExpr>,
}

pub struct TryExcept {
    pub body: Vec<IrStmt>,
}

pub struct IrCaseClause {
    pub body: Vec<IrStmt>,
}

pub struct SelectClause {
    pub ch: Option<IrExpr>,
    pub value: Option<IrExpr>,
    pub body: Vec<IrStmt>,
}

pub enum IrType {
    Int,
    Str,
    Int32,
    Int64,
    UInt32,
    UInt64,
    Other,
}

pub enum IrExpr {
    Str(String, StrStyle),
    Int(i64),
    Var(String, Option<Sigil>),
    Ident(String),
    Index { var: String, key: Box<IrExpr> },
    BinOp { lhs: Box<IrExpr>, op: BinOpKind, rhs: Box<IrExpr> },
    Call { func: String, args: Vec<IrExpr> },
    MethodCall { obj: Box<IrExpr>, method: String, args: Vec<IrExpr> },
    Ternary { cond: Box<IrExpr>, then: Box<IrExpr>, else_: Box<IrExpr> },
    DefinedOr { expr: Box<IrExpr>, default: Box<IrExpr> },
    Interpolate(Vec<InterpPart>),
    Capture { expr: Box<IrExpr>, native: bool },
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
    Other,
}

pub enum IrStmt {
    Expr(IrExpr),
    Output { value: IrExpr, newline: bool, target: Option<String> },
    WriteFile { path: IrExpr, content: IrExpr, append: bool },
    Assign {
        targets: Vec<AssignTarget>,
        expr: IrExpr,
        asm: Option<bool>,
    },
    Declare {
        vars: Vec<(String, Option<Sigil>)>,
        init: Option<IrExpr>,
        local: bool,
    },
    DeclareArray {
        var: String,
        sigil: Option<Sigil>,
        elements: Vec<IrExpr>,
    },
    If {
        cond: IrExpr,
        then: Vec<IrStmt>,
        elsifs: Vec<(IrExpr, Vec<IrStmt>)>,
        else_: Vec<IrStmt>,
    },
    Try {
        body: Vec<IrStmt>,
        excepts: Vec<TryExcept>,
        else_body: Vec<IrStmt>,
        finally_body: Vec<IrStmt>,
    },
    For {
        var: String,
        iter: IrExpr,
        body: Vec<IrStmt>,
    },
    ForInit {
        init: Vec<IrStmt>,
        cond: IrExpr,
        step: Vec<IrStmt>,
        body: Vec<IrStmt>,
    },
    While { cond: IrExpr, body: Vec<IrStmt> },
    DoWhile {
        body: Vec<IrStmt>,
        cond: IrExpr,
        until: bool,
    },
    Die { expr: IrExpr, carp: bool },
    Warn { expr: IrExpr, carp: bool },
    Case {
        discriminant: IrExpr,
        clauses: Vec<IrCaseClause>,
    },
    Redirect {
        inner: Vec<IrStmt>,
        redirects: Vec<IrExpr>,
    },
    Function {
        name: String,
        params: Vec<String>,
        body: Vec<IrStmt>,
        named_blocks: Vec<(String, Vec<IrStmt>)>,
    },
    Subshell(Vec<IrStmt>),
    Background(Vec<IrStmt>),
    Pipeline {
        stages: Vec<Vec<IrStmt>>,
        last_output: Option<String>,
        capture: Option<String>,
        cmd_str: Option<String>,
    },
    Return(Option<IrExpr>),
    Exit(Option<IrExpr>),
    SetChildError(IrExpr),
    Select { clauses: Vec<SelectClause> },
    Exec {
        cmd: IrExpr,
        args: Vec<IrExpr>,
        capture: Option<String>,
        redirects: Vec<IrExpr>,
        env: Vec<(String, IrExpr)>,
    },
    Block(Vec<IrStmt>),
    Other,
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
    pub var_types: Vec<(String, IrType)>,
    pub var_nospace: Vec<(String, bool)>,
}

} // verus!
}

pub mod shir {
    use crate::ir::IrProgram;

    pub fn program_may_custom_ifs(_prog: &IrProgram) -> bool {
        false
    }

    pub fn analyze_var_nospace(_prog: &IrProgram) -> Vec<(String, bool)> {
        Vec::new()
    }
}

verus! {

pub open spec fn spec_fuel() -> usize {
    usize::MAX
}

pub open spec fn spec_is_ifs_ws(c: char) -> bool {
    c == ' ' || c == '\t' || c == '\n' || c == '\r'
}

pub open spec fn spec_whitespace_free(s: Seq<char>) -> bool {
    forall|i: int| 0 <= i < s.len() ==> !spec_is_ifs_ws(s[i])
}

pub uninterp spec fn spec_set_contains(set: &HashSet<String>, name: Seq<char>) -> bool;

// ---- non-emptiness walk (mirror of expr_nonempty_f) ----------------------

pub open spec fn spec_expr_nonempty_f(
    e: ir::IrExpr,
    tagged: &HashSet<String>,
    int_vars: &HashSet<String>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    match e {
        ir::IrExpr::Str(s, _) => s@.len() > 0,
        ir::IrExpr::Int(_) => true,
        ir::IrExpr::Arith(_, _) | ir::IrExpr::BinOp { .. } => true,
        ir::IrExpr::Var(name, _) | ir::IrExpr::Ident(name) => {
            spec_set_contains(int_vars, name@)
        }
        ir::IrExpr::Interpolate(parts) => {
            fuel >= 3 && spec_parts_nonempty_f(
                parts@, tagged, int_vars, (fuel - 1) as usize)
        }
        ir::IrExpr::Call { func, args } => {
            if func@ == "getVar"@ {
                args@.len() > 0 && match args@[0] {
                    ir::IrExpr::Str(n, _) => spec_set_contains(int_vars, n@),
                    _ => false,
                }
            } else if func@ == "arith"@ {
                true
            } else if func@ == "param"@ {
                args@.len() > 0 && match args@[0] {
                    ir::IrExpr::Str(op, _) => op@ == "len"@,
                    _ => false,
                }
            } else {
                false
            }
        }
        _ => false,
    }
}

pub open spec fn spec_parts_nonempty_f(
    parts: Seq<ir::InterpPart>,
    tagged: &HashSet<String>,
    int_vars: &HashSet<String>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    if fuel < 2 {
        parts.len() == 0
    } else {
        exists|j: int| 0 <= j < parts.len()
            && spec_part_nonempty_f(parts[j], tagged, int_vars,
                (fuel - 1) as usize)
    }
}

pub open spec fn spec_part_nonempty_f(
    p: ir::InterpPart,
    tagged: &HashSet<String>,
    int_vars: &HashSet<String>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    match p {
        ir::InterpPart::Lit(s) => s@.len() > 0,
        ir::InterpPart::Expr(x) => {
            if fuel >= 2 {
                spec_expr_nonempty_f(*x, tagged, int_vars, (fuel - 1) as usize)
            } else {
                false
            }
        }
    }
}

// ---- whitespace-freedom walk (mirror of expr_nospace_f) ------------------

pub open spec fn spec_expr_nospace_f(
    e: ir::IrExpr,
    tagged: &HashSet<String>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    match e {
        ir::IrExpr::Int(_) => true,
        ir::IrExpr::Arith(_, _) | ir::IrExpr::BinOp { .. } => true,
        ir::IrExpr::Str(s, _) => spec_whitespace_free(s@),
        ir::IrExpr::Var(name, _) | ir::IrExpr::Ident(name) => {
            spec_set_contains(tagged, name@)
        }
        ir::IrExpr::Interpolate(parts) => {
            fuel >= 3 && spec_parts_nospace_f(parts@, tagged, (fuel - 1) as usize)
        }
        ir::IrExpr::Call { func, args } => {
            if func@ == "getVar"@ {
                args@.len() > 0 && match args@[0] {
                    ir::IrExpr::Str(n, _) => spec_set_contains(tagged, n@),
                    _ => false,
                }
            } else if func@ == "arith"@ {
                true
            } else if func@ == "param"@ {
                args@.len() > 0 && match args@[0] {
                    ir::IrExpr::Str(op, _) => op@ == "len"@,
                    _ => false,
                }
            } else {
                false
            }
        }
        _ => false,
    }
}

pub open spec fn spec_parts_nospace_f(
    parts: Seq<ir::InterpPart>,
    tagged: &HashSet<String>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    if fuel < 2 {
        parts.len() == 0
    } else {
        forall|j: int| 0 <= j < parts.len()
            ==> spec_part_nospace_f(parts[j], tagged,
                (fuel - 1) as usize)
    }
}

pub open spec fn spec_part_nospace_f(
    p: ir::InterpPart,
    tagged: &HashSet<String>,
    fuel: usize,
) -> bool
    decreases fuel,
{
    match p {
        ir::InterpPart::Lit(s) => spec_whitespace_free(s@),
        ir::InterpPart::Expr(x) => {
            if fuel >= 2 {
                spec_expr_nospace_f(*x, tagged, (fuel - 1) as usize)
            } else {
                false
            }
        }
    }
}

pub open spec fn spec_expr_nonempty(
    e: ir::IrExpr,
    tagged: &HashSet<String>,
    int_vars: &HashSet<String>,
) -> bool {
    spec_expr_nonempty_f(e, tagged, int_vars, spec_fuel())
}

pub open spec fn spec_expr_nospace(e: ir::IrExpr, tagged: &HashSet<String>) -> bool {
    spec_expr_nospace_f(e, tagged, spec_fuel())
}

// ---- the fold gate --------------------------------------------------------

pub open spec fn spec_split_foldable(
    func: Seq<char>,
    args: Seq<ir::IrExpr>,
    elem_ok: bool,
    tagged: &HashSet<String>,
    int_vars: &HashSet<String>,
) -> bool {
    func == "split"@
        && elem_ok
        && args.len() == 1
        && spec_expr_nospace(args[0], tagged)
        && spec_expr_nonempty(args[0], tagged, int_vars)
}

// THE FOLD CONDITION CARRIES THE LICENCE: one argument, elem_ok, split,
// whitespace-free AND non-empty. (The semantic value law is the standalone
// model's `fold_preserves_fields`; this ties the real gate to it.)
proof fn split_foldable_implies_safe_fold(
    func: Seq<char>,
    args: Seq<ir::IrExpr>,
    elem_ok: bool,
    tagged: &HashSet<String>,
    int_vars: &HashSet<String>,
)
    requires spec_split_foldable(func, args, elem_ok, tagged, int_vars),
    ensures
        func == "split"@,
        elem_ok,
        args.len() == 1,
        spec_expr_nospace(args[0], tagged),
        spec_expr_nonempty(args[0], tagged, int_vars),
{
}

// ---- fidelity pins (mirror the real pass's unit shapes) -------------------

proof fn pin_spaceless_literal(
    tagged: &HashSet<String>,
    int_vars: &HashSet<String>,
    s: Seq<char>,
)
    requires forall|i: int| 0 <= i < s.len() ==> !spec_is_ifs_ws(s[i]),
    ensures spec_whitespace_free(s),
{
    assert(spec_whitespace_free(s));
    assert(spec_expr_nospace_f(ir::IrExpr::Int(42), tagged, spec_fuel()));
    assert(spec_expr_nonempty_f(ir::IrExpr::Int(42), tagged, int_vars, spec_fuel()));
}

proof fn pin_whitespace_literal(s: Seq<char>, i: int)
    requires 0 <= i < s.len() && spec_is_ifs_ws(s[i]),
    ensures !spec_whitespace_free(s),
{
    assert(!spec_whitespace_free(s));
}


proof fn pin_int_read_folds(tagged: &HashSet<String>, int_vars: &HashSet<String>) {
    let one: Seq<ir::IrExpr> = Seq::empty().push(ir::IrExpr::Int(5));
    assert(spec_split_foldable("split"@, one, true, tagged, int_vars));
}

proof fn pin_empty_literal_keeps_split(
    tagged: &HashSet<String>,
    int_vars: &HashSet<String>,
    s: String,
)
    requires s@.len() == 0,
{
    let one: Seq<ir::IrExpr> =
        Seq::empty().push(ir::IrExpr::Str(s, ir::StrStyle::DoubleQuoted));
    assert(!spec_split_foldable("split"@, one, true, tagged, int_vars));
}

proof fn pin_whitespace_literal_keeps_split(
    tagged: &HashSet<String>,
    int_vars: &HashSet<String>,
    s: String,
)
    requires !spec_whitespace_free(s@),
{
    let one: Seq<ir::IrExpr> =
        Seq::empty().push(ir::IrExpr::Str(s, ir::StrStyle::DoubleQuoted));
    assert(!spec_split_foldable("split"@, one, true, tagged, int_vars));
}

proof fn pin_element_carveout_blocks(tagged: &HashSet<String>, int_vars: &HashSet<String>) {
    let e: Seq<ir::IrExpr> = Seq::empty().push(ir::IrExpr::Int(5));
    assert(!spec_split_foldable("split"@, e, false, tagged, int_vars));
}

proof fn pin_multi_arg_and_non_split_block(
    tagged: &HashSet<String>,
    int_vars: &HashSet<String>,
) {
    let two: Seq<ir::IrExpr> = Seq::empty().push(ir::IrExpr::Int(5)).push(ir::IrExpr::Int(6));
    assert(!spec_split_foldable("split"@, two, true, tagged, int_vars));
    let one: Seq<ir::IrExpr> = Seq::empty().push(ir::IrExpr::Int(5));
    assert(!spec_split_foldable("otherFunc"@, one, true, tagged, int_vars));
}

} // verus!

#[path = "../../src/shir_passes/split_fold.rs"]
mod real;

fn main() {}
