// REAL-CODE PROOF of `src/transforms/const_str_cmp_fold.rs` — the shipped
// transform file is compiled into this proof crate with `#[path = ...]` and
// its real `fold`, `plain_style` and `has_glob_metachar` bodies carry
// `#[cfg_attr(verus_only, verus_spec(...))]` contracts.
//
// PROVED (for every IrExpr / string):
//   * `plain_style(s)` is true exactly for `SingleQuoted` and `DoubleQuoted`.
//   * `has_glob_metachar(s)` is true iff `s` contains one of `* ? [ \`
//     (spec `spec_has_glob_metachar`).
//   * `fold(e)` returns `Some(truth)`-equivalent behavior exactly for the
//     source's fold table (`spec_fold_result`):
//       - `Eq/Ne(Str(a), Str(b))` with both styles plain and a glob-free
//         RHS folds to `a == b` / `a != b`;
//       - `Eq/Ne(Int(a), Int(b))` folds unconditionally;
//       - a duplicated-consistent `Not(Ne(Str(a), Str(b)))` with plain
//         styles and a glob-free RHS folds to `a == b`;
//       - `globMatch(Str(v), Str(pat))` with plain styles and a glob-free
//         pattern folds to `v == pat`;
//       - every other shape (mixed, non-literal, command style, glob
//         metacharacter RHS/pattern, single-sided `Not`, non-`globMatch`
//         call, non-Eq/Ne operator) is left unchanged (`None`).
//
// SOURCE EDITS (semantics-preserving):
//   * `has_glob_metachar` scans `s.chars()` with an explicit loop and a
//     `Vec<char>` instead of `str::contains(['*', '?', '[', '\\'])`,
//     which Verus does not model.
//   * `fold` computes its decision into an `Option<bool>` from an immutable
//     match on the node, then writes `Bool(truth)` when `Some`; the match
//     guard moved into the arm body, and string comparisons use `as_str()`
//     plus a `same_expr` helper for the single-sided `Not` guard. The
//     accepted/refused cases and the returned Bool are unchanged.
//   * or-patterns in the traversal arms were split, and `transform`/`stmt`/
//     `expr` (and the `Ext` arms' `children_mut` calls) are compiled only
//     under `cfg(not(verus_only))`; traversal is out of this proof slice.
//
// TRUSTED BOUNDARY (not proved here):
//   * the vstd specs for String/Vec/char primitives;
//   * `same_expr` is `external_body` under Verus: its contract
//     `spec_same_expr` is structural equality of the stub IR values (the
//     shipped body is `a == b`);
//   * the stub `ir` types stand for the real IR types;
//   * `spec_fold_result` is the denotation of the fold's result; soundness
//     of each rewrite (comparison/glob semantics) is the standalone model's
//     law in `proofs/verus/const_cmp_folds.rs`
//     (`const_cmp_sound_eq`/`const_cmp_sound_ne`, `wrapped_exact_sound`,
//     `globmatch_sound`);
//   * traversal (`stmt`/`expr` recursion) is out of scope.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/const_str_cmp_fold_real.rs

#![feature(proc_macro_hygiene)]
#![allow(unused, dead_code)]
#[cfg(verus_only)]
use vstd::prelude::*;
#[cfg(verus_only)]
use vstd::string::*;

pub mod ir {
#[cfg(verus_only)]
use vstd::prelude::*;
verus! {

pub enum StrStyle { SingleQuoted, DoubleQuoted, Command, Heredoc, Raw }


pub enum BinOpKind {
    Add, Sub, Mul, Div, Mod, Pow, Concat, Eq, Ne, Lt, Gt, Le, Ge,
    And, Or, Not, BitAnd, BitOr, BitXor, ShiftL, ShiftR,
}

pub enum Sigil { S }

pub struct AssignTarget {
    pub var: String,
    pub indices: Vec<IrExpr>,
}

pub struct AsmSpec;

pub struct TryExcept {
    pub match_expr: Option<IrExpr>,
    pub body: Vec<IrStmt>,
}

pub struct IrCaseClause {
    pub ch: Vec<IrExpr>,
    pub value: Vec<IrExpr>,
    pub body: Vec<IrStmt>,
}

pub struct SelectClause {
    pub ch: Vec<IrExpr>,
    pub value: Vec<IrExpr>,
    pub body: Vec<IrStmt>,
}

pub struct IrRedirect {
    pub target: IrExpr,
}

pub enum InterpPart {
    Lit(String),
    Expr(Box<IrExpr>),
}

pub struct ExtNode;
pub struct ExtExpr;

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
    Arrow(Vec<IrStmt>),
    Array(Vec<IrExpr>),
    ArrayComp {
        var: String,
        iter: Box<IrExpr>,
        elem: Box<IrExpr>,
        cond: Option<Box<IrExpr>>,
    },
    Lambda { params: Vec<String>, body: Vec<IrStmt> },
    Bool(bool),
    Ident(String),
    Object(Vec<(String, IrExpr)>),
    Splice(Box<IrExpr>),
    Ext(Box<ExtExpr>),
}

pub enum IrStmt {
    Ext(Box<ExtNode>),
    Output { value: IrExpr, newline: bool, target: Option<String> },
    WriteFile { path: IrExpr, content: IrExpr, append: bool },
    Assign { targets: Vec<AssignTarget>, expr: IrExpr, asm: Option<AsmSpec> },
    Declare { vars: Vec<String>, init: Option<IrExpr>, local: bool },
    DeclareArray { var: String, sigil: Option<Sigil>, elements: Vec<IrExpr> },
    If { cond: IrExpr, then: Vec<IrStmt>, elsifs: Vec<(IrExpr, Vec<IrStmt>)>, else_: Vec<IrStmt> },
    Try {
        body: Vec<IrStmt>,
        excepts: Vec<TryExcept>,
        else_body: Vec<IrStmt>,
        finally_body: Vec<IrStmt>,
    },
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
    Function {
        name: String,
        params: Vec<String>,
        body: Vec<IrStmt>,
        named_blocks: Vec<(String, Vec<IrStmt>)>,
    },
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


} // verus!
}

verus! {

pub open spec fn spec_plain_style(s: ir::StrStyle) -> bool {
    match s {
        ir::StrStyle::SingleQuoted => true,
        ir::StrStyle::DoubleQuoted => true,
        _ => false,
    }
}

pub open spec fn spec_is_glob_meta(ch: char) -> bool {
    ch == '*' || ch == '?' || ch == '[' || ch == '\\'
}

pub open spec fn spec_has_glob_metachar(s: Seq<char>) -> bool {
    exists|i: int| 0 <= i < s.len() && spec_is_glob_meta(s[i])
}

pub open spec fn spec_same_expr(a: ir::IrExpr, b: ir::IrExpr) -> bool {
    a == b
}

pub open spec fn spec_fold_result(e: ir::IrExpr) -> Option<bool> {
    match e {
        ir::IrExpr::Call { func, args } => {
            if func@ == "globMatch"@ && args@.len() == 2 {
                match (args@[0], args@[1]) {
                    (ir::IrExpr::Str(v, vs), ir::IrExpr::Str(pat, ps)) => {
                        if spec_plain_style(vs) && spec_plain_style(ps)
                            && !spec_has_glob_metachar(pat@)
                        {
                            Some(v@ == pat@)
                        } else {
                            None
                        }
                    }
                    _ => None,
                }
            } else {
                None
            }
        }
        ir::IrExpr::BinOp { op, lhs, rhs } => match op {
            ir::BinOpKind::Not => {
                if spec_same_expr(*lhs, *rhs) {
                    match *rhs {
                        ir::IrExpr::BinOp { op: ir::BinOpKind::Ne, lhs: i, rhs: r } => {
                            match (*i, *r) {
                                (ir::IrExpr::Str(a, sa), ir::IrExpr::Str(b, sb)) => {
                                    if spec_plain_style(sa) && spec_plain_style(sb)
                                        && !spec_has_glob_metachar(b@)
                                    {
                                        Some(a@ == b@)
                                    } else {
                                        None
                                    }
                                }
                                _ => None,
                            }
                        }
                        _ => None,
                    }
                } else {
                    None
                }
            }
            ir::BinOpKind::Eq => match (*lhs, *rhs) {
                (ir::IrExpr::Str(a, sa), ir::IrExpr::Str(b, sb)) => {
                    if !spec_plain_style(sa) || !spec_plain_style(sb)
                        || spec_has_glob_metachar(b@)
                    {
                        None
                    } else {
                        Some(a@ == b@)
                    }
                }
                (ir::IrExpr::Int(a), ir::IrExpr::Int(b)) => Some(a == b),
                _ => None,
            },
            ir::BinOpKind::Ne => match (*lhs, *rhs) {
                (ir::IrExpr::Str(a, sa), ir::IrExpr::Str(b, sb)) => {
                    if !spec_plain_style(sa) || !spec_plain_style(sb)
                        || spec_has_glob_metachar(b@)
                    {
                        None
                    } else {
                        Some(!(a@ == b@))
                    }
                }
                (ir::IrExpr::Int(a), ir::IrExpr::Int(b)) => Some(!(a == b)),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    }
}

pub open spec fn spec_fold_out(e: ir::IrExpr) -> ir::IrExpr {
    match spec_fold_result(e) {
        Some(t) => ir::IrExpr::Bool(t),
        None => e,
    }
}

pub open spec fn spec_fold_changed(e: ir::IrExpr) -> bool {
    spec_fold_result(e) is Some
}

// ---- Fidelity pins (mirror the source's own tests) ----------------------

proof fn pin_plain_styles()
    ensures
        spec_plain_style(ir::StrStyle::DoubleQuoted),
        spec_plain_style(ir::StrStyle::SingleQuoted),
        !spec_plain_style(ir::StrStyle::Command),
        !spec_plain_style(ir::StrStyle::Heredoc),
        !spec_plain_style(ir::StrStyle::Raw),
{
}

proof fn pin_glob_metachar(s: Seq<char>)
    requires s == seq!['a', '*'],
    ensures spec_has_glob_metachar(s),
{
    assert(spec_is_glob_meta(s[1]));
}

proof fn pin_glob_free(s: Seq<char>)
    requires s == seq!['D', 'a', 'r', 'w', 'i', 'n'],
    ensures !spec_has_glob_metachar(s),
{
    assert forall|i: int| 0 <= i < s.len()
        implies !spec_is_glob_meta(s[i]) by {
    };
}

proof fn pin_glob_free_linux(s: Seq<char>)
    requires s == seq!['L', 'i', 'n', 'u', 'x'],
    ensures !spec_has_glob_metachar(s),
{
    assert forall|i: int| 0 <= i < s.len()
        implies !spec_is_glob_meta(s[i]) by {
    };
}

proof fn pin_fold_equal_literals(a: String, b: String)
    requires
        a@ == seq!['D', 'a', 'r', 'w', 'i', 'n'],
        b@ == seq!['L', 'i', 'n', 'u', 'x'],
    ensures
        spec_fold_result(
            ir::IrExpr::BinOp {
                lhs: Box::new(ir::IrExpr::Str(a, ir::StrStyle::DoubleQuoted)),
                op: ir::BinOpKind::Eq,
                rhs: Box::new(ir::IrExpr::Str(b, ir::StrStyle::DoubleQuoted)),
            },
        ) == Some(false),
{
    pin_glob_free_linux(b@);
}

proof fn pin_fold_int_literals()
    ensures
        spec_fold_result(
            ir::IrExpr::BinOp {
                lhs: Box::new(ir::IrExpr::Int(2)),
                op: ir::BinOpKind::Eq,
                rhs: Box::new(ir::IrExpr::Int(2)),
            },
        ) == Some(true),
        spec_fold_result(
            ir::IrExpr::BinOp {
                lhs: Box::new(ir::IrExpr::Int(2)),
                op: ir::BinOpKind::Ne,
                rhs: Box::new(ir::IrExpr::Int(3)),
            },
        ) == Some(true),
{
}

proof fn pin_glob_rhs_refuses(a: String, b: String)
    requires a@ == seq!['a', 'b', 'c'], b@ == seq!['a', '*'],
    ensures
        spec_fold_result(
            ir::IrExpr::BinOp {
                lhs: Box::new(ir::IrExpr::Str(a, ir::StrStyle::DoubleQuoted)),
                op: ir::BinOpKind::Eq,
                rhs: Box::new(ir::IrExpr::Str(b, ir::StrStyle::DoubleQuoted)),
            },
        ) is None,
{
    assert(b@[1] == '*');
    assert(spec_is_glob_meta('*'));
    assert(spec_has_glob_metachar(b@));
}

proof fn pin_wrapped_exact(a: String, b: String)
    requires
        a@ == seq!['D', 'a', 'r', 'w', 'i', 'n'],
        b@ == seq!['L', 'i', 'n', 'u', 'x'],
    ensures
        spec_fold_result(
            ir::IrExpr::BinOp {
                lhs: Box::new(ir::IrExpr::BinOp {
                    lhs: Box::new(ir::IrExpr::Str(a, ir::StrStyle::DoubleQuoted)),
                    op: ir::BinOpKind::Ne,
                    rhs: Box::new(ir::IrExpr::Str(b, ir::StrStyle::SingleQuoted)),
                }),
                op: ir::BinOpKind::Not,
                rhs: Box::new(ir::IrExpr::BinOp {
                    lhs: Box::new(ir::IrExpr::Str(a, ir::StrStyle::DoubleQuoted)),
                    op: ir::BinOpKind::Ne,
                    rhs: Box::new(ir::IrExpr::Str(b, ir::StrStyle::SingleQuoted)),
                }),
            },
        ) == Some(false),
{
    pin_glob_free_linux(b@);
}

} // verus!

#[path = "../../src/transforms/const_str_cmp_fold.rs"]
mod real;

fn main() {}
