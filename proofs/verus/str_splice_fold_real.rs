// REAL-CODE PROOF of `src/transforms/str_splice_fold.rs` — the shipped
// transform file is compiled into this proof crate with `#[path = ...]` and
// its real `is_ident_start`, `is_ident_cont`, `is_ident`, `is_zero`,
// `is_end`, `str_is_all_quotes` and `splice_ok` bodies carry
// `#[cfg_attr(verus_only, verus_spec(...))]` contracts.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs, `proof!` blocks and `vstd` imports in the shipped file are
//     erased under the normal build.
//   * The `ir` module below is a STUB of `src/ir.rs` carrying only the node
//     surface this transform file touches. `shir_nodes::StrSplice` is a
//     stub re-export of the IR node shape (`base`, `start`, `end`, `repl`).
//   * The traversal (`transform`, `walk`, `stmt_bodies_mut`), the
//     `kill_switch` env read and the node construction (`slice_args`,
//     `unjoin`, `fold`) are not verified here; the proof covers the pure
//     string/shape decisions that gate the fold.
//
// PROVED (for every string / expression):
//   * `is_ident_start(c)` is true iff `c` is an ASCII letter or `_`.
//   * `is_ident_cont(c)` is true iff `c` is an ASCII letter, ASCII digit or `_`.
//   * `is_ident(s)` is true iff `s` is non-empty, starts with an identifier
//     start character, and every following character is an identifier
//     continuation character (spec `spec_is_ident`).
//   * `str_is_all_quotes(s)` is true iff every character of `s` is `"` or
//     `'` — equal to `s.trim_matches(|c| c == '"' || c == '\'').is_empty()`.
//   * `is_end(e)` accepts `None`, accepts `Str` with all-quote text, and
//     rejects every other shape (spec `spec_is_end`).
//   * `is_zero(e)` accepts `Int(0)`, accepts `Str` whose trimmed text is
//     `"0"` (trusted primitive), and rejects every other shape.
//   * `splice_ok(b_first, b_last, prefix_zero, suffix_open)` is true iff
//     the two base names are equal, the first is a plain identifier, the
//     prefix starts at zero and the suffix is open
//     (spec `spec_splice_ok`).
//   * Fidelity pins mirror the pass's unit shapes: a three-part splice
//     folds, different bases refuse, a non-identifier base refuses, a
//     non-zero prefix refuses, a bounded suffix refuses, and quote-only
//     text is open while `"$n"` is not.
//
// SOURCE EDITS (semantics-preserving):
//   * `is_ident` scans collected chars with an explicit loop and two char
//     class helpers (`is_ident_start`, `is_ident_cont`) instead of
//     `Chars::next`/`all` closures; the accepted character set is the same.
//   * `is_zero`'s string case goes through `str_trim_is_zero` (the same
//     `s.trim() == "0"` comparison, trusted with an uninterpreted spec).
//   * `is_end`'s string case goes through `str_is_all_quotes`, an explicit
//     char loop that is equivalent to trimming quote characters from both
//     ends and testing emptiness.
//   * the fold's base/prefix/suffix conjunction is extracted into
//     `splice_ok`; `fold` calls it with the same `is_zero` / `is_end` values.
//
// TRUSTED BOUNDARY (not proved here):
//   * `str_trim_is_zero` is `external_body` under Verus with the
//     uninterpreted spec `spec_str_trim_is_zero` (`str::trim` is not
//     modelled);
//   * the vstd specs for String/str/Vec/char/Box primitives;
//   * the stub `ir`/`shir_nodes` types stand for the real IR and node;
//   * the traversal and node construction (`fold`, `slice_args`, `unjoin`,
//     `walk`, `stmt_bodies_mut`, `transform`) are out of this proof slice;
//   * semantic soundness of the rewrite (`base[0..start] ++ repl ++
//     base[end..]`) is the standalone model's law in
//     `proofs/verus/str_splice_fold.rs` (`splice_sound`), not re-proved here.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/str_splice_fold_real.rs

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

pub enum StrStyle { DoubleQuoted, SingleQuoted, Raw }

pub struct StrSplice {
    pub base: IrExpr,
    pub start: IrExpr,
    pub end: IrExpr,
    pub repl: IrExpr,
}

pub enum InterpPart {
    Lit(String),
    Expr(Box<IrExpr>),
    Other,
}

impl Clone for InterpPart {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

pub enum IrExpr {
    Str(String, StrStyle),
    Int(i64),
    Var(String, Option<String>),
    Call { func: String, args: Vec<IrExpr> },
    Interpolate(Vec<InterpPart>),
    Ext(Box<StrSplice>),
    Other,
}

impl Clone for IrExpr {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

pub struct TryExcept {
    pub body: Vec<IrStmt>,
}

pub struct IrCaseClause {
    pub body: Vec<IrStmt>,
}


pub enum IrStmt {
    Assign { expr: IrExpr },
    If {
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
    Function { body: Vec<IrStmt> },
    For { body: Vec<IrStmt> },
    ForInit { body: Vec<IrStmt> },
    While { body: Vec<IrStmt> },
    DoWhile { body: Vec<IrStmt> },
    Case { clauses: Vec<IrCaseClause> },
    Select { clauses: Vec<IrCaseClause> },
    Subshell(Vec<IrStmt>),
    Block(Vec<IrStmt>),
    Background(Vec<IrStmt>),
    Redirect { inner: Vec<IrStmt> },
    Pipeline { stages: Vec<Vec<IrStmt>> },
    Other,
}

} // verus!
}

pub mod shir_nodes {
    pub use crate::ir::StrSplice;
}

verus! {

pub open spec fn spec_is_ident_start(c: char) -> bool {
    ('a' <= c && c <= 'z') || ('A' <= c && c <= 'Z') || c == '_'
}

pub open spec fn spec_is_ident_cont(c: char) -> bool {
    spec_is_ident_start(c) || ('0' <= c && c <= '9')
}

pub open spec fn spec_is_ident(s: Seq<char>) -> bool {
    s.len() > 0
        && spec_is_ident_start(s[0])
        && forall|j: int| 1 <= j < s.len() ==> spec_is_ident_cont(s[j])
}

pub open spec fn spec_is_quote(c: char) -> bool {
    c == '"' || c == '\''
}

pub open spec fn spec_all_quotes(s: Seq<char>) -> bool {
    forall|j: int| 0 <= j < s.len() ==> spec_is_quote(s[j])
}

pub uninterp spec fn spec_str_trim_is_zero(s: Seq<char>) -> bool;

pub open spec fn spec_is_zero(e: ir::IrExpr) -> bool {
    match e {
        ir::IrExpr::Str(s, _) => spec_str_trim_is_zero(s@),
        ir::IrExpr::Int(n) => n == 0,
        _ => false,
    }
}

pub open spec fn spec_is_end_expr(e: ir::IrExpr) -> bool {
    match e {
        ir::IrExpr::Str(s, _) => spec_all_quotes(s@),
        _ => false,
    }
}

pub open spec fn spec_is_end(e: Option<&ir::IrExpr>) -> bool {
    match e {
        None => true,
        Some(x) => spec_is_end_expr(*x),
    }
}

pub open spec fn spec_splice_ok(
    b_first: Seq<char>,
    b_last: Seq<char>,
    prefix_zero: bool,
    suffix_open: bool,
) -> bool {
    b_first == b_last && spec_is_ident(b_first) && prefix_zero && suffix_open
}

// THE FOLD GATE CARRIES THE SAME-BASE + IDENT + PREFIX-ZERO + OPEN-SUFFIX
// LICENCE. (The value identity is the standalone model's `splice_sound`.)
proof fn splice_ok_implies_gate(
    b_first: Seq<char>,
    b_last: Seq<char>,
    prefix_zero: bool,
    suffix_open: bool,
)
    requires spec_splice_ok(b_first, b_last, prefix_zero, suffix_open),
    ensures
        b_first == b_last,
        spec_is_ident(b_first),
        prefix_zero,
        suffix_open,
{
}

// ---- fidelity pins (mirror the real pass's unit shapes) -------------------

proof fn lemma_ident3(s: Seq<char>)
    requires
        s.len() == 3,
        spec_is_ident_start(s[0]),
        spec_is_ident_cont(s[1]),
        spec_is_ident_cont(s[2]),
    ensures spec_is_ident(s),
{
    assert forall|j: int| 1 <= j < s.len()
        implies spec_is_ident_cont(s[j]) by {
        if j == 1 {
        } else {
            assert(j == 2);
        }
    };
}

proof fn lemma_all_quotes_le2(s: Seq<char>)
    requires
        s.len() <= 2,
        forall|j: int| 0 <= j < s.len() ==> spec_is_quote(s[j]),
    ensures spec_all_quotes(s),
{
}

proof fn pin_ident_base(
    row: Seq<char>,
    y7: Seq<char>,
    x: Seq<char>,
    d: Seq<char>,
)
    requires
        row.len() == 3 && row[0] == 'r' && row[1] == 'o' && row[2] == 'w',
        y7.len() == 3 && y7[0] == '_' && y7[1] == 'y' && y7[2] == '7',
        x.len() >= 1 && x[0] == '$',
        d.len() >= 1 && d[0] == '7',
    ensures
        spec_is_ident(row),
        spec_is_ident(y7),
        !spec_is_ident(x),
        !spec_is_ident(d),
        !spec_is_ident(Seq::empty()),
{
    lemma_ident3(row);
    lemma_ident3(y7);
    assert(!spec_is_ident_start('$'));
    assert(!spec_is_ident_start('7'));
    assert(!spec_is_ident(x));
    assert(!spec_is_ident(d));
    assert(!spec_is_ident(Seq::empty()));
}

proof fn pin_splice_folds(row: Seq<char>)
    requires
        row.len() == 3 && row[0] == 'r' && row[1] == 'o' && row[2] == 'w',
    ensures spec_splice_ok(row, row, true, true),
{
    lemma_ident3(row);
    assert(spec_splice_ok(row, row, true, true));
}

proof fn pin_bases_must_match(a: Seq<char>, b: Seq<char>)
    requires
        a.len() >= 1 && a[0] == 'a',
        b.len() >= 1 && b[0] == 'b',
    ensures !spec_splice_ok(a, b, true, true),
{
    assert(a[0] != b[0]);
    assert(a != b);
    assert(!spec_splice_ok(a, b, true, true));
}

proof fn pin_prefix_zero(row: Seq<char>)
    requires
        row.len() == 3 && row[0] == 'r' && row[1] == 'o' && row[2] == 'w',
    ensures !spec_splice_ok(row, row, false, true),
{
    lemma_ident3(row);
    assert(!spec_splice_ok(row, row, false, true));
}

proof fn pin_suffix_open(
    q2: Seq<char>,
    q1: Seq<char>,
    q0: Seq<char>,
    bounded: Seq<char>,
    row: Seq<char>,
)
    requires
        q2.len() == 2 && q2[0] == '"' && q2[1] == '"',
        q1.len() == 1 && q1[0] == '\'',
        q0.len() == 0,
        bounded.len() == 4 && bounded[1] == '$',
        row.len() == 3 && row[0] == 'r' && row[1] == 'o' && row[2] == 'w',
    ensures
        spec_all_quotes(q1),
        spec_all_quotes(q0),
        spec_all_quotes(q2),
        !spec_all_quotes(bounded),
        !spec_splice_ok(row, row, true, false),
{
    assert(spec_is_quote(q2[0]));
    assert(spec_is_quote(q2[1]));
    assert forall|j: int| 0 <= j < q2.len() implies spec_is_quote(q2[j]) by {
        if j == 0 {
        } else {
            assert(j == 1);
        }
    };
    lemma_all_quotes_le2(q2);
    assert(spec_is_quote(q1[0]));
    assert forall|j: int| 0 <= j < q1.len() implies spec_is_quote(q1[j]) by {
        assert(j == 0);
    };
    lemma_all_quotes_le2(q1);
    assert forall|j: int| 0 <= j < q0.len() implies spec_is_quote(q0[j]) by {
    };
    lemma_all_quotes_le2(q0);
    assert(!spec_is_quote(bounded[1]));
    assert(!spec_all_quotes(bounded));
    lemma_ident3(row);
    assert(!spec_splice_ok(row, row, true, false));
}

proof fn pin_zero_literal() {
    assert(spec_is_zero(ir::IrExpr::Int(0)));
    assert(!spec_is_zero(ir::IrExpr::Int(1)));
}

proof fn pin_end_shapes() {
    assert(spec_is_end(None));
}

} // verus!

#[path = "../../src/transforms/str_splice_fold.rs"]
mod real;

fn main() {}
