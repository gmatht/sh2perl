// REAL-CODE PROOF of `src/transforms/const_condition_elim.rs` — the shipped
// transform file is compiled into this proof crate with `#[path = ...]` and
// its real `eval_cond`, `const_i64`, `eval_test`, `is_bare_literal`, and
// `has_char` bodies carry `#[cfg_attr(verus_only, verus_spec(...))]`
// contracts, so Verus checks the real decision core on the shipped source.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs, `proof!` blocks and `vstd` imports in the shipped file are
//     erased under the normal build.
//   * The `ir` module below is a STUB of `src/ir.rs` carrying only the node
//     surface this transform file touches. It is an abstraction of the real
//     IR types.
//   * `transform` / `pass` (the structural walker/pruner) are not verified
//     here. This proof covers the condition evaluator: the boolean/integer/
//     `test` decisions and the bare-literal gate.
//
// PROVED (for every IrExpr / string):
//   * `has_char(w, ch)` is true iff `ch` occurs in `w` (spec `spec_has_char`).
//   * `is_bare_literal(w)` is true iff `w` has no `$`, `"` or `'`.
//   * `const_i64(e)` is `Some(n)` for an `Int(n)` literal, or the parsed
//     trimmed decimal of a `Str` literal, else `None` (spec `spec_const_i64`).
//   * `eval_test(e)` matches `spec_eval_test`: for a `Str` literal, trim,
//     split on whitespace, and accept only a 3-word numeric comparison of
//     two `$`-free integers (`-eq/-ne/-lt/-le/-gt/-ge`) or a 2-word
//     `-n`/`-z` test on a bare-literal word; everything else is `None`.
//   * `eval_cond(e)` matches `spec_eval_cond`: Bool/Int literals, a `test`
//     call over a literal first argument (`None` when args are empty), or a
//     constant binary comparison over two `const_i64` operands; anything
//     else is `None`.
//
// SOURCE EDITS (semantics-preserving):
//   * `is_bare_literal` uses `has_char` (a char scan) instead of
//     `str::contains(char)`.
//   * `eval_test` uses `trim_test` / `split_ws` / `parse_i64_opt` / index
//     checks instead of `str::trim` / `split_whitespace` / `parse` / slice
//     pattern matching; the word dispatch is the same order and conditions.
//   * `eval_cond`'s `test` arm compares `func.as_str() == "test"` and checks
//     `args.len() == 0` explicitly instead of a match guard with
//     `args.first()?`; the BinOp arm binds the two `const_i64` operands
//     before matching the operator.
//
// TRUSTED BOUNDARY (not proved here):
//   * `trim_test`, `split_ws`, `parse_i64_opt` are marked `external_body` in
//     the shipped file: Verus does not model `str::trim`,
//     `str::split_whitespace` or `str::parse::<i64>`, so their contracts
//     (`spec_trim`, `spec_split_ws`, `spec_parse_i64`) are assumed;
//   * the vstd specs for String/Vec/char primitives;
//   * the stub `ir` types stand for the real `IrExpr`/`IrStmt`;
//   * value equivalence of the pruning rewrite (that dropping the dead
//     branch preserves the run) is the standalone model's law in
//     `proofs/verus/elim_trio.rs` (`cce_if_sound`, `cce_while_false_sound`,
//     `cce_dowhile_sound`), not re-proved here.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/const_condition_elim_real.rs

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

pub enum BinOpKind { Add, Lt, Le, Eq, Ne, Gt, Ge, And, Or }

pub enum IrExpr {
    Int(i64),
    Str(String, StrStyle),
    Bool(bool),
    Call { func: String, args: Vec<IrExpr> },
    BinOp { lhs: Box<IrExpr>, op: BinOpKind, rhs: Box<IrExpr> },
}

pub enum IrStmt {
    If { cond: IrExpr, then: Vec<IrStmt>, elsifs: Vec<(IrExpr, Vec<IrStmt>)>, else_: Vec<IrStmt> },
    While { cond: IrExpr, body: Vec<IrStmt> },
    DoWhile { body: Vec<IrStmt>, cond: IrExpr, until: bool },
}

} // verus!
}

verus! {

// ---- characters and whitespace ------------------------------------------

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

pub open spec fn spec_trim(s: Seq<char>) -> Seq<char> {
    let a = spec_trim_left(s, 0);
    let b = spec_trim_right(s, a, s.len() as int);
    s.subrange(a, b)
}

pub open spec fn spec_split_go(s: Seq<char>, i: int, cur: Seq<char>) -> Seq<Seq<char>>
    decreases (s.len() - i) as nat,
{
    if i >= s.len() {
        if cur.len() == 0 { Seq::empty() } else { seq![cur] }
    } else if spec_is_ws(s[i]) {
        if cur.len() == 0 {
            spec_split_go(s, i + 1, Seq::empty())
        } else {
            seq![cur].add(spec_split_go(s, i + 1, Seq::empty()))
        }
    } else {
        spec_split_go(s, i + 1, cur.push(s[i]))
    }
}

pub open spec fn spec_split_ws(s: Seq<char>) -> Seq<Seq<char>> {
    spec_split_go(s, 0, Seq::empty())
}

pub open spec fn spec_has_char(s: Seq<char>, ch: char) -> bool {
    exists|i: int| 0 <= i < s.len() && s[i] == ch
}

pub open spec fn spec_is_bare_literal(s: Seq<char>) -> bool {
    !spec_has_char(s, '$') && !spec_has_char(s, '"') && !spec_has_char(s, '\'')
}

// ---- decimal integer parse (std `str::parse::<i64>`) ---------------------

pub open spec fn digit(c: char) -> bool {
    '0' <= c && c <= '9'
}

pub open spec fn digit_val(c: char) -> nat {
    ((c as nat) - ('0' as nat)) as nat
}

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

pub open spec fn spec_parse_i64(s: Seq<char>) -> Option<int> {
    parse_i64_from(s, 0)
}

// ---- condition evaluation ------------------------------------------------

pub open spec fn spec_const_i64(e: ir::IrExpr) -> Option<int> {
    match e {
        ir::IrExpr::Int(n) => Some(n as int),
        ir::IrExpr::Str(s, _) => spec_parse_i64(spec_trim(s@)),
        _ => None,
    }
}

pub open spec fn spec_eval_test(s: Seq<char>) -> Option<bool> {
    let ws = spec_split_ws(spec_trim(s));
    if ws.len() == 3 {
        let a = ws[0];
        let op = ws[1];
        let b = ws[2];
        if spec_has_char(a, '$') || spec_has_char(b, '$') {
            None
        } else {
            match spec_parse_i64(a) {
                Some(x) => match spec_parse_i64(b) {
                    Some(y) => {
                        if op == "-eq"@ { Some(x == y) }
                        else if op == "-ne"@ { Some(x != y) }
                        else if op == "-lt"@ { Some(x < y) }
                        else if op == "-le"@ { Some(x <= y) }
                        else if op == "-gt"@ { Some(x > y) }
                        else if op == "-ge"@ { Some(x >= y) }
                        else { None }
                    }
                    None => None,
                },
                None => None,
            }
        }
    } else if ws.len() == 2 && ws[0] == "-n"@ && spec_is_bare_literal(ws[1]) {
        Some(ws[1].len() != 0)
    } else if ws.len() == 2 && ws[0] == "-z"@ && spec_is_bare_literal(ws[1]) {
        Some(ws[1].len() == 0)
    } else {
        None
    }
}

pub open spec fn spec_eval_test_expr(e: ir::IrExpr) -> Option<bool> {
    match e {
        ir::IrExpr::Str(s, _) => spec_eval_test(s@),
        _ => None,
    }
}

pub open spec fn spec_eval_cond(e: ir::IrExpr) -> Option<bool> {
    match e {
        ir::IrExpr::Bool(b) => Some(b),
        ir::IrExpr::Int(n) => Some(n != 0),
        ir::IrExpr::Call { func, args } => {
            if func@ == "test"@ {
                if args@.len() == 0 {
                    None
                } else {
                    spec_eval_test_expr(args@[0])
                }
            } else {
                None
            }
        }
        ir::IrExpr::BinOp { op, lhs, rhs } => {
            match spec_const_i64(*lhs) {
                Some(a) => match spec_const_i64(*rhs) {
                    Some(b) => match op {
                        ir::BinOpKind::Lt => Some(a < b),
                        ir::BinOpKind::Le => Some(a <= b),
                        ir::BinOpKind::Eq => Some(a == b),
                        ir::BinOpKind::Ne => Some(a != b),
                        ir::BinOpKind::Gt => Some(a > b),
                        ir::BinOpKind::Ge => Some(a >= b),
                        ir::BinOpKind::And => Some(a != 0 && b != 0),
                        ir::BinOpKind::Or => Some(a != 0 || b != 0),
                        _ => None,
                    },
                    None => None,
                },
                None => None,
            }
        }
        _ => None,
    }
}

} // verus!

#[path = "../../src/transforms/const_condition_elim.rs"]
mod real;

fn main() {}
