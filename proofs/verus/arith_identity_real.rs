// REAL-CODE PROOF of `src/transforms/arith_identity.rs` — the shipped
// transform file is compiled into this proof crate with `#[path = ...]`
// and its real `as_num`, `arith_no_err`, `simplify_in_pure` and
// `shell_arith_domain` bodies carry `#[cfg_attr(verus_only, verus_spec(...))]`
// contracts.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs and `vstd` imports in the shipped file are erased under the
//     normal build.
//   * The `ir` module below is a STUB of `src/ir.rs` carrying only the node
//     surface this transform file touches. `shir` is a stub for the source
//     language recorder (`crate::shir::source_lang`).
//   * The structural walker (`transform` / `rewrite_stmt` / `rewrite_expr`)
//     is not verified here. This proof covers the arithmetic identity
//     decision core.
//
// PROVED (for every ArithAst and `full` flag):
//   * `as_num(a)` is `Some(n)` exactly when `a` is `Num(n)`.
//   * `arith_no_err(a)` is true exactly when the tree has no `/` or `%`
//     binary node.
//   * `simplify_in_pure(a, full)` equals `spec_simplify_in(a, full)`, the
//     arm-for-arm rule table: `x - 0`, `x * 1`, `1 * x`, `x / 1` and
//     `0 / positive-literal` fold unconditionally; `x + 0` / `0 + x` fold
//     only when `full` (the integer domain) is true; every other shape is
//     rebuilt with simplified children (or returned unchanged).
//   * `shell_arith_domain(l)` accepts exactly the shell language names
//     after normalization (`""`, `sh`, `bash`, `dash`, `posix`, `posix-sh`,
//     `ksh`), given the `normalize_lang` string contract.
//
// SOURCE EDITS (semantics-preserving):
//   * `simplify_in` is split into a pure `simplify_in_pure` that returns the
//     rewritten tree, with the original in-place wrapper writing the result
//     back into its argument.
//   * `int_domain`'s trim/dot-strip/n matches table is extracted into
//     `shell_arith_domain` (with `normalize_lang` for the trim/dot strip)
//     and expressed as `||` comparisons instead of `matches!`.
//   * `simplify_in_pure` uses `if/else if` on `op.as_str() == "..."` and
//     the `as_num` helper instead of a `match` on `&str` and a local
//     closure; the arms, order, and conditions are unchanged.
//   * `rewrite_expr`'s Arith arm compares the cloned tree with `!=` instead
//     of `format!("{:?}")`; the change verdict is the same.
//
// TRUSTED BOUNDARY (not proved here):
//   * `normalize_lang` is marked `external_body` in the shipped file: Verus
//     does not model `str::trim` / `trim_start_matches`, so its contract
//     (`r@ == spec_normalize_lang(l@)`) is assumed;
//   * the stub `ir` / `shir` types stand for the real IR and source-language
//     recorder; `int_domain`'s wiring of `source_lang` to the proved
//     `shell_arith_domain` is not verified;
//   * value preservation of the rewrite (that each folded form denotes the
//     original expression) is the standalone model's law in
//     `proofs/verus/arith_identity.rs` (`the_registered_rewrite_is_sound`),
//     not re-proved here.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/arith_identity_real.rs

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

pub enum ArithAst {
    Num(i64),
    Var(String),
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
}

impl Clone for ArithAst {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

impl PartialEq for ArithAst {
    #[verifier::external_body]
    fn eq(&self, other: &Self) -> (r: bool) ensures r == (self == other) { unimplemented!() }
}

impl Eq for ArithAst {}

} // verus!

pub enum IrType {
    Dummy,
}

pub enum Sigil {
    Scalar,
    Array,
    Hash,
}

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

pub enum StrStyle {
    SingleQuoted,
    DoubleQuoted,
    Command,
    Heredoc,
    Raw,
}

pub enum InterpPart {
    Lit(String),
    Expr(Box<IrExpr>),
}

pub struct JsonValue;

pub struct AsmSpec {
    pub template: String,
    pub volatile: bool,
    pub outputs: Vec<(String, IrExpr)>,
    pub inputs: Vec<(String, IrExpr)>,
    pub clobbers: Vec<String>,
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

pub enum IrExpr {
    Int(i64),
    Str(String, StrStyle),
    Var(String, Option<Sigil>),
    Index { var: String, key: Box<IrExpr> },
    BinOp {
        lhs: Box<IrExpr>,
        op: BinOpKind,
        rhs: Box<IrExpr>,
    },
    Call { func: String, args: Vec<IrExpr> },
    MethodCall {
        obj: Box<IrExpr>,
        method: String,
        args: Vec<IrExpr>,
    },
    Ternary {
        cond: Box<IrExpr>,
        then: Box<IrExpr>,
        else_: Box<IrExpr>,
    },
    DefinedOr {
        expr: Box<IrExpr>,
        default: Box<IrExpr>,
    },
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

pub enum IrStmt {
    Ext(Box<dyn ExtNode>),
    Output {
        value: IrExpr,
        newline: bool,
        target: Option<String>,
    },
    WriteFile {
        path: IrExpr,
        content: IrExpr,
        append: bool,
    },
    Assign {
        targets: Vec<AssignTarget>,
        expr: IrExpr,
        asm: Option<AsmSpec>,
    },
    Declare {
        vars: Vec<Decl>,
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
    Continue,
    Break,
    While { cond: IrExpr, body: Vec<IrStmt> },
    DoWhile {
        body: Vec<IrStmt>,
        cond: IrExpr,
        until: bool,
    },
    Die {
        expr: IrExpr,
        carp: bool,
    },
    Warn {
        expr: IrExpr,
        carp: bool,
    },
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
    Case {
        discriminant: IrExpr,
        clauses: Vec<IrCaseClause>,
    },
    Redirect {
        inner: Vec<IrStmt>,
        redirects: Vec<IrRedirect>,
    },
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
    Shaderize {
        var: String,
        start: i64,
        end: i64,
        step: i64,
        op: String,
        body: Vec<IrStmt>,
    },
}

pub trait ExtNode: std::fmt::Debug + Send + Sync {
    fn children_mut(&mut self) -> Vec<&mut IrStmt>;
}

pub trait ExtExpr: std::fmt::Debug + Send + Sync {
    fn children_mut(&mut self) -> Vec<&mut IrExpr>;
}
} // ir

pub mod shir {
    pub fn source_lang() -> Option<String> {
        None
    }
}

verus! {

pub open spec fn spec_is_ws(c: char) -> bool {
    c == '\u{9}' || c == '\u{a}' || c == '\u{b}' || c == '\u{c}' || c == '\u{d}'
    || c == '\u{20}' || c == '\u{85}' || c == '\u{a0}' || c == '\u{1680}'
    || ('\u{2000}' <= c && c <= '\u{200a}')
    || c == '\u{2028}' || c == '\u{2029}' || c == '\u{202f}' || c == '\u{205f}'
    || c == '\u{3000}'
}

pub open spec fn spec_trim_left(s: Seq<char>, i: int) -> int
    decreases (s.len() - i) as nat,
{
    if i < s.len() && spec_is_ws(s[i]) {
        spec_trim_left(s, i + 1)
    } else {
        i
    }
}

pub open spec fn spec_trim_right(s: Seq<char>, a: int, b: int) -> int
    decreases (b - a) as nat,
{
    if b > a && spec_is_ws(s[b - 1]) {
        spec_trim_right(s, a, b - 1)
    } else {
        b
    }
}

pub open spec fn spec_strip_dots(s: Seq<char>, i: int, b: int) -> int
    decreases (b - i) as nat,
{
    if i < b && s[i] == '.' {
        spec_strip_dots(s, i + 1, b)
    } else {
        i
    }
}

pub open spec fn spec_normalize_lang(s: Seq<char>) -> Seq<char> {
    let a = spec_trim_left(s, 0);
    let b = spec_trim_right(s, a, s.len() as int);
    let lo = spec_strip_dots(s, a, b);
    s.subrange(lo, b)
}

pub open spec fn spec_shell_arith_domain(s: Seq<char>) -> bool {
    let l = spec_normalize_lang(s);
    l == ""@ || l == "sh"@ || l == "bash"@ || l == "dash"@ || l == "posix"@
        || l == "posix-sh"@ || l == "ksh"@
}

pub open spec fn spec_num_value(a: ir::ArithAst) -> Option<int> {
    match a {
        ir::ArithAst::Num(n) => Some(n as int),
        _ => None,
    }
}

pub open spec fn spec_map_num(r: Option<i64>) -> Option<int> {
    match r {
        Some(v) => Some(v as int),
        None => None,
    }
}

pub open spec fn spec_is_pos_num(a: ir::ArithAst) -> bool {
    match spec_num_value(a) {
        Some(n) => n > 0,
        None => false,
    }
}

pub open spec fn spec_arith_no_err(a: ir::ArithAst) -> bool
    decreases a,
{
    match a {
        ir::ArithAst::Num(_) | ir::ArithAst::Var(_) => true,
        ir::ArithAst::Bin { op, lhs, rhs } => {
            op@ != "/"@ && op@ != "%"@
                && spec_arith_no_err(*lhs) && spec_arith_no_err(*rhs)
        }
        ir::ArithAst::Un { arg, .. } => spec_arith_no_err(*arg),
        ir::ArithAst::Cond { test, then, else_, .. } => {
            spec_arith_no_err(*test)
                && spec_arith_no_err(*then)
                && spec_arith_no_err(*else_)
        }
        _ => false,
    }
}

pub open spec fn spec_simplify_in(a: ir::ArithAst, full: bool) -> ir::ArithAst
    decreases a,
{
    match a {
        ir::ArithAst::Bin { op, lhs, rhs } => {
            let l2 = spec_simplify_in(*lhs, full);
            let r2 = spec_simplify_in(*rhs, full);
            if op@ == "+"@ && full {
                if spec_num_value(r2) == Some(0) {
                    l2
                } else if spec_num_value(l2) == Some(0) {
                    r2
                } else {
                    ir::ArithAst::Bin { op, lhs: Box::new(l2), rhs: Box::new(r2) }
                }
            } else if op@ == "-"@ {
                if spec_num_value(r2) == Some(0) {
                    l2
                } else {
                    ir::ArithAst::Bin { op, lhs: Box::new(l2), rhs: Box::new(r2) }
                }
            } else if op@ == "*"@ {
                if spec_num_value(r2) == Some(1) {
                    l2
                } else if spec_num_value(l2) == Some(1) {
                    r2
                } else {
                    ir::ArithAst::Bin { op, lhs: Box::new(l2), rhs: Box::new(r2) }
                }
            } else if op@ == "/"@ {
                if spec_num_value(r2) == Some(1) {
                    l2
                } else if spec_num_value(l2) == Some(0)
                    && spec_is_pos_num(r2)
                    && spec_arith_no_err(r2)
                {
                    ir::ArithAst::Num(0)
                } else {
                    ir::ArithAst::Bin { op, lhs: Box::new(l2), rhs: Box::new(r2) }
                }
            } else {
                ir::ArithAst::Bin { op, lhs: Box::new(l2), rhs: Box::new(r2) }
            }
        }
        ir::ArithAst::Un { op, arg } => ir::ArithAst::Un {
            op,
            arg: Box::new(spec_simplify_in(*arg, full)),
        },
        ir::ArithAst::Cond { test, then, else_ } => ir::ArithAst::Cond {
            test: Box::new(spec_simplify_in(*test, full)),
            then: Box::new(spec_simplify_in(*then, full)),
            else_: Box::new(spec_simplify_in(*else_, full)),
        },
        _ => a,
    }
}

// ---- gate / rule pins over the spec -------------------------------------

proof fn pin_plus_zero_is_gated(i: String, op: String)
    requires op@ == "+"@,
{
    let b = ir::ArithAst::Bin {
        op,
        lhs: Box::new(ir::ArithAst::Var(i)),
        rhs: Box::new(ir::ArithAst::Num(0i64)),
    };
    assert(spec_simplify_in(b, true) == ir::ArithAst::Var(i)) by {
        reveal_with_fuel(spec_simplify_in, 2);
    };
    assert(spec_simplify_in(b, false) == b) by {
        reveal_with_fuel(spec_simplify_in, 2);
    };
}

proof fn pin_unconditional_identities(i: String, j: String, op: String)
    requires i@ == "x"@, j@ == "x"@, op@ == "*"@,
{
    let mul = ir::ArithAst::Bin {
        op,
        lhs: Box::new(ir::ArithAst::Var(i)),
        rhs: Box::new(ir::ArithAst::Num(1i64)),
    };
    assert(spec_arith_no_err(mul)) by {
        reveal_with_fuel(spec_arith_no_err, 2);
    };
    assert(spec_num_value(ir::ArithAst::Num(0i64)) == Some(0));
    assert(spec_num_value(ir::ArithAst::Num(1i64)) == Some(1));
    assert(spec_num_value(ir::ArithAst::Var(j)) is None);
}

} // verus!

#[path = "../../src/transforms/arith_identity.rs"]
mod real;

fn main() {}
