// REAL-CODE PROOF of `src/shir_passes/numstr.rs` — the shipped pass file is
// compiled into this proof crate with `#[path = ...]` and its real
// `is_special_name`, `all_ascii_digits`, `is_canonical_decimal`,
// `is_decl_keyword` and `valid_var_name` bodies carry
// `#[cfg_attr(verus_only, verus_spec(...))]` contracts.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs, `proof!` blocks and `vstd` imports in the shipped file are erased
//     under the normal build.
//   * The `ir` module below is a STUB of `src/ir.rs` carrying only the node
//     surface this pass file touches.
//   * The std-collection fixpoint (`seed`, `revalidate_params`) and the
//     recursive IR walkers (`walk`, `walk_expr`, `record_decl_local`) are not
//     verified here: Verus does not model `BTreeSet`/`HashMap`/`HashSet`.
//     The proof covers the pure string predicates that feed those loops.
//
// PROVED (for every string):
//   * `is_special_name(n)` is true iff `n` is one of `?`, `#`, `!`, `$`
//     (spec `spec_is_special_name`).
//   * `all_ascii_digits(s)` is true iff every character of `s` is `'0'..='9'`
//     (spec `spec_all_ascii_digits`); the empty string returns true, matching
//     the source's `all` over zero bytes.
//   * `is_canonical_decimal(s)` is true iff `s` is canonical decimal text:
//     an optional leading `-` followed by nonempty ASCII digits with no
//     leading zero when more than one digit (spec
//     `spec_is_canonical_decimal`). The source caller supplies `s.trim()`.
//   * `is_decl_keyword(head)` is true iff `head` is one of `local`, `declare`,
//     `typeset`, `readonly`, `export` (spec `spec_is_decl_keyword`).
//   * `valid_var_name(name)` is true iff `name` is nonempty and every
//     character is ASCII alphanumeric or `_` (spec `spec_valid_var_name`).
//
// SOURCE EDITS (semantics-preserving):
//   * the `Str` arm's canonical-decimal test is extracted into
//     `is_canonical_decimal`;
//   * the special-name `matches!` tests are extracted into `is_special_name`;
//   * the digit-only byte checks are extracted into `all_ascii_digits`;
//   * `record_decl_local`'s keyword and variable-name `matches!`/`chars().all`
//     tests are extracted into `is_decl_keyword` and `valid_var_name`;
//   * the character scans use explicit `Vec<char>` loops so Verus can prove
//     them; they accept the same character sets as the original closures.
//
// TRUSTED BOUNDARY (not proved here):
//   * the vstd specs for slice/String/Vec primitives;
//   * the stub `ir` types stand for the real `IrExpr`/`IrStmt`/`IrProgram`;
//   * `str::trim` is not modelled; `is_canonical_decimal` is proved over the
//     already-trimmed string the caller passes;
//   * the fixpoint iteration, `expr_int`'s verdict-set lookups, and the
//     walkers are outside this proof slice; the standalone model's laws in
//     `proofs/verus/numstr.rs` state the seeding-soundness contract.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/numstr_real.rs

#![feature(proc_macro_hygiene)]
#![allow(unused, dead_code)]
#[cfg(verus_only)]
use vstd::prelude::*;
#[cfg(verus_only)]
use vstd::string::*;

pub mod ir {
#[derive(Debug, Clone)]
pub enum StrStyle {
    SingleQuoted,
    DoubleQuoted,
    Command,
    Heredoc,
    Raw,
}

#[derive(Debug, Clone)]
pub enum InterpPart {
    Lit(String),
    Expr(Box<IrExpr>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IrType {
    Int,
    Str,
    Other,
}

#[derive(Debug, Clone)]
pub enum ArithAst {
    Other,
}

#[derive(Debug, Clone)]
pub struct AssignTarget {
    pub var: String,
    pub indices: Vec<IrExpr>,
}

#[derive(Debug, Clone)]
pub struct Decl {
    pub name: String,
}

#[derive(Debug, Clone)]
pub struct IrCaseClause {
    pub body: Vec<IrStmt>,
}

#[derive(Debug, Clone)]
pub struct SelectClause {
    pub body: Vec<IrStmt>,
}

#[derive(Debug, Clone)]
pub struct TryExcept {
    pub body: Vec<IrStmt>,
}

#[derive(Debug, Clone)]
pub struct IrRedirect {
    pub target: IrExpr,
}

#[derive(Debug, Clone)]
pub struct IrSub {
    pub body: Vec<IrStmt>,
}

#[derive(Debug, Clone)]
pub enum IrExpr {
    Int(i64),
    Str(String, StrStyle),
    Var(String, Option<String>),
    Ident(String),
    Arith(Box<ArithAst>, Option<String>),
    Call { func: String, args: Vec<IrExpr> },
    Array(Vec<IrExpr>),
    BinOp { lhs: Box<IrExpr>, rhs: Box<IrExpr> },
    Interpolate(Vec<InterpPart>),
    Arrow(Vec<IrStmt>),
    Index { var: String, key: Box<IrExpr> },
    ArrayComp {
        var: String,
        iter: Box<IrExpr>,
        elem: Box<IrExpr>,
        cond: Option<Box<IrExpr>>,
    },
    Ext(Box<dyn crate::shir_nodes::ExtExpr>),
    Other,
}

#[derive(Debug, Clone)]
pub enum IrStmt {
    Function { name: String, body: Vec<IrStmt> },
    Assign { targets: Vec<AssignTarget>, expr: IrExpr },
    Declare { vars: Vec<Decl>, init: Option<IrExpr> },
    DeclareArray { var: String, elements: Vec<IrExpr> },
    Output { value: IrExpr },
    If {
        cond: IrExpr,
        then: Vec<IrStmt>,
        elsifs: Vec<(IrExpr, Vec<IrStmt>)>,
        else_: Vec<IrStmt>,
    },
    While { cond: IrExpr, body: Vec<IrStmt> },
    DoWhile { cond: IrExpr, body: Vec<IrStmt> },
    For { var: String, iter: IrExpr, body: Vec<IrStmt> },
    ForInit { init: Vec<IrStmt>, cond: IrExpr, step: Vec<IrStmt>, body: Vec<IrStmt> },
    Block(Vec<IrStmt>),
    Subshell(Vec<IrStmt>),
    Background(Vec<IrStmt>),
    Expr(IrExpr),
    Exec {
        cmd: IrExpr,
        args: Vec<IrExpr>,
        capture: Option<String>,
        redirects: Vec<IrExpr>,
        env: Vec<(String, IrExpr)>,
    },
    Pipeline { stages: Vec<Vec<IrStmt>>, capture: Option<String> },
    WriteFile { path: IrExpr, content: IrExpr },
    Return(Option<IrExpr>),
    Exit(Option<IrExpr>),
    Die { expr: IrExpr },
    Warn { expr: IrExpr },
    SetChildError(IrExpr),
    Case { discriminant: IrExpr, clauses: Vec<IrCaseClause> },
    Select { clauses: Vec<SelectClause> },
    Redirect { inner: Vec<IrStmt>, redirects: Vec<IrRedirect> },
    Try {
        body: Vec<IrStmt>,
        excepts: Vec<TryExcept>,
        else_body: Vec<IrStmt>,
        finally_body: Vec<IrStmt>,
    },
    Asm { inputs: Vec<(String, IrExpr)>, outputs: Vec<(String, IrExpr)> },
    Shaderize { body: Vec<IrStmt> },
    Ext(Box<dyn crate::shir_nodes::ExtNode>),
    Other,
}

#[derive(Debug, Clone)]
pub struct IrProgram {
    pub stmts: Vec<IrStmt>,
    pub subs: Vec<IrSub>,
    pub var_bash_env: Vec<String>,
    pub var_types: Vec<(String, IrType)>,
}
}

pub mod shir_nodes {
use crate::ir::*;

pub trait ExtExpr: std::fmt::Debug + Send + Sync {
    fn tag(&self) -> &'static str;
    fn children(&self) -> Vec<&IrExpr>;
    fn children_mut(&mut self) -> Vec<&mut IrExpr>;
    fn clone_box(&self) -> Box<dyn ExtExpr>;
    fn as_any(&self) -> &dyn std::any::Any;
}

impl Clone for Box<dyn ExtExpr> {
    fn clone(&self) -> Self { self.clone_box() }
}

pub trait ExtNode: std::fmt::Debug + Send + Sync {
    fn tag(&self) -> &'static str;
    fn children(&self) -> Vec<&IrExpr>;
    fn children_mut(&mut self) -> Vec<&mut IrStmt>;
    fn clone_box(&self) -> Box<dyn ExtNode>;
    fn as_any(&self) -> &dyn std::any::Any;
}

impl Clone for Box<dyn ExtNode> {
    fn clone(&self) -> Self { self.clone_box() }
}

#[derive(Debug, Clone)]
pub struct GpuOp {
    pub payload: IrExpr,
}
impl ExtNode for GpuOp {
    fn tag(&self) -> &'static str { "GpuOp" }
    fn children(&self) -> Vec<&IrExpr> { Vec::new() }
    fn children_mut(&mut self) -> Vec<&mut IrStmt> { Vec::new() }
    fn clone_box(&self) -> Box<dyn ExtNode> { unimplemented!() }
    fn as_any(&self) -> &dyn std::any::Any { self }
}
}

pub mod shir_passes {
pub mod numeric_observed {
use crate::ir::IrProgram;
pub struct Obs;
impl Obs {
    pub fn scalar(&self, _n: &str) -> bool { false }
}
pub fn analyze(_prog: &IrProgram) -> Obs { Obs }
}
}

verus! {

// ---- string predicate specs ------------------------------------------------

pub open spec fn spec_is_ascii_digit_char(c: char) -> bool {
    '0' <= c && c <= '9'
}

pub open spec fn spec_is_special_name(s: Seq<char>) -> bool {
    s == "?"@ || s == "#"@ || s == "!"@ || s == "$"@
}

pub open spec fn spec_all_ascii_digits(s: Seq<char>) -> bool {
    forall|j: int| 0 <= j < s.len() ==> spec_is_ascii_digit_char(s[j])
}

pub open spec fn spec_canon_start(s: Seq<char>) -> int {
    if s.len() > 0 && s[0] == '-' { 1 } else { 0 }
}

pub open spec fn spec_is_canonical_decimal(s: Seq<char>) -> bool {
    let start = spec_canon_start(s);
    s.len() > start
        && (forall|j: int| start <= j < s.len() ==> spec_is_ascii_digit_char(s[j]))
        && !(s.len() - start > 1 && s[start] == '0')
}

pub open spec fn spec_is_decl_keyword(s: Seq<char>) -> bool {
    s == "local"@ || s == "declare"@ || s == "typeset"@
        || s == "readonly"@ || s == "export"@
}

pub open spec fn spec_is_name_char(c: char) -> bool {
    ('a' <= c && c <= 'z')
        || ('A' <= c && c <= 'Z')
        || ('0' <= c && c <= '9')
        || c == '_'
}

pub open spec fn spec_valid_var_name(s: Seq<char>) -> bool {
    s.len() > 0 && forall|j: int| 0 <= j < s.len() ==> spec_is_name_char(s[j])
}

// ---- fidelity pins ---------------------------------------------------------

proof fn pin_special_names() {
    assert(spec_is_special_name("?"@));
    assert(spec_is_special_name("#"@));
    assert(spec_is_special_name("!"@));
    assert(spec_is_special_name("$"@));
    assert(!spec_is_special_name("x"@));
    assert(!spec_is_special_name(""@));
    assert(!spec_is_special_name("??"@));
}

proof fn pin_all_ascii_digits() {
    let e: Seq<char> = Seq::empty();
    assert(spec_all_ascii_digits(e)) by {
        assert forall|j: int| 0 <= j < e.len()
            implies spec_is_ascii_digit_char(e[j]) by {}
    };
    let z: Seq<char> = seq!['0'];
    assert(spec_all_ascii_digits(z)) by {
        assert forall|j: int| 0 <= j < z.len()
            implies spec_is_ascii_digit_char(z[j]) by {
            assert(j == 0);
        };
    };
    let n: Seq<char> = seq!['1', '2', '3'];
    assert(spec_all_ascii_digits(n)) by {
        assert forall|j: int| 0 <= j < n.len()
            implies spec_is_ascii_digit_char(n[j]) by {
            assert(j == 0 || j == 1 || j == 2);
        };
    };
    let a: Seq<char> = seq!['1', '2', 'a'];
    assert(!spec_all_ascii_digits(a)) by {
        assert(!spec_is_ascii_digit_char(a[2]));
    };
    let sp: Seq<char> = seq![' ', '1'];
    assert(!spec_all_ascii_digits(sp)) by {
        assert(!spec_is_ascii_digit_char(sp[0]));
    };
    let mi: Seq<char> = seq!['-', '1'];
    assert(!spec_all_ascii_digits(mi)) by {
        assert(!spec_is_ascii_digit_char(mi[0]));
    };
}

proof fn pin_canonical_decimal() {
    let z: Seq<char> = seq!['0'];
    assert(spec_is_canonical_decimal(z)) by {
        assert(spec_canon_start(z) == 0);
        assert forall|j: int| spec_canon_start(z) <= j < z.len()
            implies spec_is_ascii_digit_char(z[j]) by {
            assert(j == 0);
        };
    };
    let sev: Seq<char> = seq!['7'];
    assert(spec_is_canonical_decimal(sev)) by {
        assert(spec_canon_start(sev) == 0);
        assert forall|j: int| spec_canon_start(sev) <= j < sev.len()
            implies spec_is_ascii_digit_char(sev[j]) by {
            assert(j == 0);
        };
    };
    let f2: Seq<char> = seq!['4', '2'];
    assert(spec_is_canonical_decimal(f2)) by {
        assert(spec_canon_start(f2) == 0);
        assert forall|j: int| spec_canon_start(f2) <= j < f2.len()
            implies spec_is_ascii_digit_char(f2[j]) by {
            assert(j == 0 || j == 1);
        };
    };
    let mz: Seq<char> = seq!['-', '0'];
    assert(spec_is_canonical_decimal(mz)) by {
        assert(spec_canon_start(mz) == 1);
        assert forall|j: int| spec_canon_start(mz) <= j < mz.len()
            implies spec_is_ascii_digit_char(mz[j]) by {
            assert(j == 1);
        };
    };
    let m42: Seq<char> = seq!['-', '4', '2'];
    assert(spec_is_canonical_decimal(m42)) by {
        assert(spec_canon_start(m42) == 1);
        assert forall|j: int| spec_canon_start(m42) <= j < m42.len()
            implies spec_is_ascii_digit_char(m42[j]) by {
            assert(j == 1 || j == 2);
        };
    };
    let e: Seq<char> = Seq::empty();
    assert(!spec_is_canonical_decimal(e));
    let dash: Seq<char> = seq!['-'];
    assert(!spec_is_canonical_decimal(dash)) by {
        assert(spec_canon_start(dash) == 1);
    };
    let z07: Seq<char> = seq!['0', '0', '7'];
    assert(!spec_is_canonical_decimal(z07)) by {
        assert(spec_canon_start(z07) == 0);
        assert(z07[0] == '0');
    };
    let mz07: Seq<char> = seq!['-', '0', '0', '7'];
    assert(!spec_is_canonical_decimal(mz07)) by {
        assert(spec_canon_start(mz07) == 1);
        assert(mz07[1] == '0');
    };
    let plus: Seq<char> = seq!['+', '1'];
    assert(!spec_is_canonical_decimal(plus)) by {
        assert(spec_canon_start(plus) == 0);
        assert(!spec_is_ascii_digit_char(plus[0]));
    };
    let dot: Seq<char> = seq!['1', '.', '5'];
    assert(!spec_is_canonical_decimal(dot)) by {
        assert(spec_canon_start(dot) == 0);
        assert(!spec_is_ascii_digit_char(dot[1]));
    };
    let trail: Seq<char> = seq!['1', '2', ' '];
    assert(!spec_is_canonical_decimal(trail)) by {
        assert(spec_canon_start(trail) == 0);
        assert(!spec_is_ascii_digit_char(trail[2]));
    };
    let mm: Seq<char> = seq!['-', '-', '1'];
    assert(!spec_is_canonical_decimal(mm)) by {
        assert(spec_canon_start(mm) == 1);
        assert(!spec_is_ascii_digit_char(mm[1]));
    };
}

proof fn pin_decl_keywords() {
    assert(spec_is_decl_keyword("local"@));
    assert(spec_is_decl_keyword("declare"@));
    assert(spec_is_decl_keyword("typeset"@));
    assert(spec_is_decl_keyword("readonly"@));
    assert(spec_is_decl_keyword("export"@));
    assert(!spec_is_decl_keyword("read"@));
    assert(!spec_is_decl_keyword(""@));
}

proof fn pin_valid_var_names() {
    let x: Seq<char> = seq!['x'];
    assert(spec_valid_var_name(x)) by {
        assert forall|j: int| 0 <= j < x.len()
            implies spec_is_name_char(x[j]) by {
            assert(j == 0);
        };
    };
    let x1: Seq<char> = seq!['x', '1'];
    assert(spec_valid_var_name(x1)) by {
        assert forall|j: int| 0 <= j < x1.len()
            implies spec_is_name_char(x1[j]) by {
            assert(j == 0 || j == 1);
        };
    };
    let ua: Seq<char> = seq!['_', 'a'];
    assert(spec_valid_var_name(ua)) by {
        assert forall|j: int| 0 <= j < ua.len()
            implies spec_is_name_char(ua[j]) by {
            assert(j == 0 || j == 1);
        };
    };
    let d1: Seq<char> = seq!['1', 'a'];
    assert(spec_valid_var_name(d1)) by {
        assert forall|j: int| 0 <= j < d1.len()
            implies spec_is_name_char(d1[j]) by {
            assert(j == 0 || j == 1);
        };
    };
    let e: Seq<char> = Seq::empty();
    assert(!spec_valid_var_name(e));
    let hy: Seq<char> = seq!['a', '-', 'b'];
    assert(!spec_valid_var_name(hy)) by {
        assert(!spec_is_name_char(hy[1]));
    };
    let sp: Seq<char> = seq!['a', ' ', 'b'];
    assert(!spec_valid_var_name(sp)) by {
        assert(!spec_is_name_char(sp[1]));
    };
}

} // verus!

#[path = "../../src/shir_passes/numstr.rs"]
mod real;

fn main() {}
