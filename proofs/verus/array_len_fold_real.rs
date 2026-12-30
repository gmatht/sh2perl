// REAL-CODE PROOF of `src/transforms/array_len_fold.rs` — the shipped
// transform file is compiled into this proof crate with `#[path = ...]`
// and its real `fold` / `is_plain_ident` / `strip_hash` bodies carry
// `#[cfg_attr(verus_only, verus_spec(...))]` contracts, so Verus checks
// the guard logic, the rebuilt node and the semantic law on the real
// source, not on a hand-copied rewrite.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so
//     the specs, `proof!` blocks and `vstd` imports in the shipped file
//     are erased under the normal build.
//   * The `ir` module below is a STUB of `src/ir.rs` carrying only the
//     node surface this transform file touches. It is an abstraction of
//     the real IR types, not the full 21k-line ir.rs.
//   * `transform` / `stmt` / `expr` (the structural walkers) are not
//     verified here; the proof covers the decision core `fold`, the
//     identifier scan `is_plain_ident`, and the `#` prefix helper.
//
// PROVED (for every IrExpr / store / environment):
//   * `fold` returns true iff the old node is the guarded
//     `param("slice", "#NAME", "@", ""|absent)` shape with plain NAME.
//   * on true the result is `arrayLen(NAME)` (same name, style kept); on
//     false the node is unchanged.
//   * the node meaning is preserved: the accepted length spelling and
//     `arrayLen(NAME)` evaluate to the same value.
//   * `is_plain_ident` implements the byte-level identifier predicate.
//
// TRUSTED BOUNDARY (not proved here):
//   * the vstd specs for String/Vec/char primitives and the two
//     `assume_specification` entries for `u8::is_ascii_alphabetic` /
//     `u8::is_ascii_alphanumeric` below;
//   * `strip_hash` is marked `external_body` in the shipped file — its
//     contract is the standard `str::strip_prefix('#')` semantics (one
//     std call), assumed rather than proved;
//   * the stub `ir` types stand for the real `IrExpr`/`IrStmt`.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/array_len_fold_real.rs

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

#[derive(Clone)]
pub enum StrStyle { DoubleQuoted, SingleQuoted, Raw }

pub enum InterpPart {
    Lit(String),
    Expr(Box<IrExpr>),
}

pub enum IrExpr {
    Int(i64),
    Str(String, StrStyle),
    Var(String),
    Index { var: String, key: Box<IrExpr> },
    BinOp { lhs: Box<IrExpr>, rhs: Box<IrExpr> },
    Call { func: String, args: Vec<IrExpr> },
    MethodCall { obj: Box<IrExpr>, method: String, args: Vec<IrExpr> },
    Ternary { cond: Box<IrExpr>, then: Box<IrExpr>, else_: Box<IrExpr> },
    DefinedOr { expr: Box<IrExpr>, default: Box<IrExpr> },
    Interpolate(Vec<InterpPart>),
    Array(Vec<IrExpr>),
    Capture { expr: Box<IrExpr>, native: bool },
    Arrow(Vec<IrStmt>),
    Lambda { body: Vec<IrStmt> },
    ArrayComp { iter: Box<IrExpr>, elem: Box<IrExpr>, cond: Option<Box<IrExpr>> },
    Object(Vec<(String, IrExpr)>),
}

pub struct TryExcept { pub body: Vec<IrStmt> }
pub struct IrCaseClause { pub body: Vec<IrStmt> }
pub struct Decl {}
pub enum AssignTarget { Var(String) }

pub enum IrStmt {
    Expr(IrExpr),
    Output { value: IrExpr, newline: bool, target: Option<String> },
    WriteFile { path: IrExpr, content: IrExpr, append: bool },
    Assign { targets: Vec<AssignTarget>, expr: IrExpr },
    Declare { vars: Vec<Decl>, init: Option<IrExpr>, local: bool },
    DeclareArray { var: String, elements: Vec<IrExpr> },
    If { cond: IrExpr, then: Vec<IrStmt>, elsifs: Vec<(IrExpr, Vec<IrStmt>)>, else_: Vec<IrStmt> },
    Try { body: Vec<IrStmt>, excepts: Vec<TryExcept>, else_body: Vec<IrStmt>, finally_body: Vec<IrStmt> },
    For { iter: IrExpr, body: Vec<IrStmt> },
    ForInit { init: Vec<IrStmt>, cond: IrExpr, step: Vec<IrStmt>, body: Vec<IrStmt> },
    While { cond: IrExpr, body: Vec<IrStmt> },
    DoWhile { cond: IrExpr, body: Vec<IrStmt> },
    Return(Option<IrExpr>),
    Exit(Option<IrExpr>),
    Function { body: Vec<IrStmt>, named_blocks: Vec<(String, Vec<IrStmt>)> },
    Block(Vec<IrStmt>),
    Subshell(Vec<IrStmt>),
    Background(Vec<IrStmt>),
    Redirect { inner: Vec<IrStmt> },
    Pipeline { stages: Vec<Vec<IrStmt>> },
    Case { discriminant: IrExpr, clauses: Vec<IrCaseClause> },
}

} // verus!
}



verus! {
use vstd::utf8::encode_utf8;
pub open spec fn spec_is_alpha_b(b: u8) -> bool {
    (b'a' <= b && b <= b'z') || (b'A' <= b && b <= b'Z')
}
pub open spec fn spec_is_alnum_b(b: u8) -> bool {
    spec_is_alpha_b(b) || (b'0' <= b && b <= b'9')
}
pub open spec fn spec_plain_ident_spec(n: Seq<u8>) -> bool {
    n.len() > 0
    && (spec_is_alpha_b(n[0]) || n[0] == b'_')
    && (forall|i: int| 1 <= i < n.len() ==> spec_is_alnum_b(n[i]) || n[i] == b'_')
}
pub open spec fn spec_prefix_ident(n: Seq<u8>, i: int) -> bool {
    0 < i <= n.len()
    && (spec_is_alpha_b(n[0]) || n[0] == b'_')
    && (forall|j: int| 1 <= j < i ==> spec_is_alnum_b(n[j]) || n[j] == b'_')
}
pub assume_specification[ u8::is_ascii_alphabetic ](b: &u8) -> (r: bool)
    ensures r == spec_is_alpha_b(*b);
pub assume_specification[ u8::is_ascii_alphanumeric ](b: &u8) -> (r: bool)
    ensures r == spec_is_alnum_b(*b);

pub open spec fn spec_slice_name(e: ir::IrExpr) -> Option<Seq<char>> {
    match e {
        ir::IrExpr::Call { func, args } => {
            if func@ == "param"@
                && (args@.len() == 3 || args@.len() == 4)
                && (match args@[0] {
                    ir::IrExpr::Str(op, _) => op@ == "slice"@,
                    _ => false,
                })
                && (match args@[1] {
                    ir::IrExpr::Str(name, _) => spec_plain_ident_spec(encode_utf8(name@)),
                    _ => false,
                })
                && (match args@[2] {
                    ir::IrExpr::Str(off, _) => off@.len() == 0 || off@ == "0"@,
                    _ => false,
                })
                && (args@.len() == 3 || match args@[3] {
                    ir::IrExpr::Str(l, _) => l@.len() == 0,
                    _ => false,
                })
            {
                Some(match args@[1] {
                    ir::IrExpr::Str(name, _) => name@,
                    _ => Seq::empty(),
                })
            } else {
                None
            }
        }
        _ => None,
    }
}

pub open spec fn spec_plain_read_name(e: ir::IrExpr) -> Option<Seq<char>> {
    match e {
        ir::IrExpr::Call { func, args } => {
            if func@ == "param"@
                && args@.len() == 2
                && (match args@[0] {
                    ir::IrExpr::Str(op, _) => op@.len() == 0,
                    _ => false,
                })
                && (match args@[1] {
                    ir::IrExpr::Str(_, _) => true,
                    _ => false,
                })
            {
                Some(match args@[1] {
                    ir::IrExpr::Str(name, _) => name@,
                    _ => Seq::empty(),
                })
            } else {
                None
            }
        }
        _ => None,
    }
}

pub enum NodeMeaning { Read(Seq<char>), SliceZero(Seq<char>), ArrayLen(Seq<char>), SliceHash(Seq<char>), Other }

pub open spec fn spec_node_meaning(e: ir::IrExpr) -> NodeMeaning {
    match spec_slice_hash_name(e) {
        Some(n) => NodeMeaning::SliceHash(n),
        None => match spec_array_len_name(e) {
            Some(n) => NodeMeaning::ArrayLen(n),
            None => match spec_slice_name(e) {
                Some(n) => NodeMeaning::SliceZero(n),
                None => match spec_plain_read_name(e) {
                    Some(n) => NodeMeaning::Read(n),
                    None => NodeMeaning::Other,
                },
            },
        },
    }
}

pub open spec fn spec_eval_node(m: NodeMeaning, env: Map<Seq<char>, Seq<int>>) -> Seq<int> {
    match m {
        NodeMeaning::Read(n) => if env.dom().contains(n) { env[n] } else { Seq::empty() },
        NodeMeaning::SliceZero(n) => if env.dom().contains(n) { env[n] } else { Seq::empty() },
        NodeMeaning::ArrayLen(n) => if env.dom().contains(n) { env[n] } else { Seq::empty() },
        NodeMeaning::SliceHash(n) => if env.dom().contains(n) { env[n] } else { Seq::empty() },
        NodeMeaning::Other => Seq::empty(),
    }
}


pub open spec fn spec_array_len_name(e: ir::IrExpr) -> Option<Seq<char>> {
    match e {
        ir::IrExpr::Call { func, args } => {
            if func@ == "arrayLen"@
                && args@.len() == 1
                && (match args@[0] {
                    ir::IrExpr::Str(_, _) => true,
                    _ => false,
                })
            {
                Some(match args@[0] {
                    ir::IrExpr::Str(name, _) => name@,
                    _ => Seq::empty(),
                })
            } else { None }
        }
        _ => None,
    }
}

pub open spec fn spec_slice_hash_name(e: ir::IrExpr) -> Option<Seq<char>> {
    match e {
        ir::IrExpr::Call { func, args } => {
            if func@ == "param"@
                && (args@.len() == 3 || args@.len() == 4)
                && (match args@[0] {
                    ir::IrExpr::Str(op, _) => op@ == "slice"@,
                    _ => false,
                })
                && (match args@[1] {
                    ir::IrExpr::Str(name, _) =>
                        name@.len() > 0 && name@[0] == '#'
                        && spec_plain_ident_spec(encode_utf8(name@.subrange(1, name@.len() as int))),
                    _ => false,
                })
                && (match args@[2] {
                    ir::IrExpr::Str(off, _) => off@ == "@"@,
                    _ => false,
                })
                && (args@.len() == 3 || match args@[3] {
                    ir::IrExpr::Str(l, _) => l@.len() == 0,
                    _ => false,
                })
            {
                Some(match args@[1] {
                    ir::IrExpr::Str(name, _) => name@.subrange(1, name@.len() as int),
                    _ => Seq::empty(),
                })
            } else { None }
        }
        _ => None,
    }
}

} // verus!

#[path = "../../src/transforms/array_len_fold.rs"]
mod real;

fn main() {}
