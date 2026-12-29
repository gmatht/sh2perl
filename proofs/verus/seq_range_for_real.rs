// REAL-CODE PROOF of `src/transforms/seq_range_for.rs` — the shipped
// transform file is compiled into this proof crate with `#[path = ...]` and
// its real decision helpers (`seq_range_bounds`, `bounds`, `seq_int_in_range`,
// `seq_arg_int` and the trusted `parse_seq_literal`) carry
// `#[cfg_attr(verus_only, verus_spec(...))]` contracts, so Verus checks the
// seq-range recognition and the literal/span gates on the shipped source.
//
// PROVED (for every IrExpr / iterable):
//   * `seq_range_bounds(iter)` returns `Some((lo, hi))` exactly when `iter`
//     is the `Array([captureWords(Arrow([Expr(exec("seq", args))]))])` (or
//     the bare call) capture shape, `args` is the bare two-argument
//     `["seq", [...]]` exec, every seq argument passes `seq_arg_int`, there
//     are one or two arguments (`seq LAST` starts at 1), and `bounds`
//     accepts the span.
//   * `seq_arg_int(a)` returns the safe-integer literal value exactly for
//     `Int(i)` with `|i| <= 2^53`, and for a `Str` that is nonempty, not
//     leading-zero, not `-0…` beyond two chars, parses as a decimal i64,
//     and is within `|v| <= 2^53`; everything else refuses (`None`).
//   * `seq_int_in_range(v)` is exactly `|v| <= 2^53`.
//   * `bounds(start, end)` accepts exactly `|end - start| <= 1_000_000` and
//     returns the identity pair.
//   * SOUNDNESS: whenever `seq_range_bounds(iter)` accepts `(lo, hi)`, the
//     `Range{lo, hi}` word list equals the seq-capture word list for the
//     same args.
//
// TRUSTED BOUNDARY (not proved here):
//   * `parse_seq_literal` is `external_body` in the shipped file — its
//     contract is the decimal-integer spec `spec_parse_i64`.
//   * `bounds` is also `external_body` in this proof because its shipped
//     body calls `i64::abs_diff`/`bool::then_some`; the same real body is
//     separately tied to `spec_bounds` by `proofs/verus/seq_range_bounds.rs`
//     and its regeneration guard `gen_seq_range_bounds.py`.
//   * the stub `ir` module stands for the real `IrExpr`/`IrStmt` surface.
//   * traversal (`transform`, `transform_stmt`, `transform_expr`) and the
//     body-write scan (`stmts_write_var`) are outside this proof slice.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/seq_range_for_real.rs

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

pub enum StrStyle {
    SingleQuoted,
    DoubleQuoted,
    Command,
    Heredoc,
    Raw,
}

pub enum Sigil {
    Scalar,
    Array,
    Hash,
}

pub struct AsmSpec {}

pub struct IrRedirect {}

pub struct IrCaseClause {
    pub patterns: Vec<String>,
    pub body: Vec<IrStmt>,
}

pub struct Decl {
    pub name: String,
    pub sigil: Option<Sigil>,
}

pub struct AssignTarget {
    pub var: String,
    pub sigil: Option<Sigil>,
    pub indices: Vec<IrExpr>,
}

pub enum IrExpr {
    Int(i64),
    Str(String, StrStyle),
    Call { func: String, args: Vec<IrExpr> },
    Range { start: i64, end: i64 },
    Arrow(Vec<IrStmt>),
    Array(Vec<IrExpr>),
    Object(Vec<(String, IrExpr)>),
}

pub enum IrStmt {
    For { var: String, iter: IrExpr, body: Vec<IrStmt> },
    While { cond: IrExpr, body: Vec<IrStmt> },
    DoWhile { body: Vec<IrStmt>, cond: IrExpr, until: bool },
    Block(Vec<IrStmt>),
    Subshell(Vec<IrStmt>),
    Background(Vec<IrStmt>),
    Function {
        name: String,
        params: Vec<String>,
        body: Vec<IrStmt>,
        named_blocks: Vec<(String, Vec<IrStmt>)>,
    },
    If {
        cond: IrExpr,
        then: Vec<IrStmt>,
        elsifs: Vec<(IrExpr, Vec<IrStmt>)>,
        else_: Vec<IrStmt>,
    },
    Pipeline {
        stages: Vec<Vec<IrStmt>>,
        last_output: Option<String>,
        capture: Option<String>,
        cmd_str: Option<String>,
    },
    Redirect { inner: Vec<IrStmt>, redirects: Vec<IrRedirect> },
    Case { discriminant: IrExpr, clauses: Vec<IrCaseClause> },
    Expr(IrExpr),
    Output { value: IrExpr, newline: bool, target: Option<String> },
    Assign { targets: Vec<AssignTarget>, expr: IrExpr, asm: Option<AsmSpec> },
    Declare { vars: Vec<Decl>, init: Option<IrExpr>, local: bool },
    DeclareArray { var: String, sigil: Option<Sigil>, elements: Vec<IrExpr> },
}

} // verus!
}

verus! {

// ---- small mapping/arithmetic specs --------------------------------------

pub open spec fn spec_map_opt_i64(r: Option<i64>) -> Option<int> {
    match r {
        Some(v) => Some(v as int),
        None => None,
    }
}

pub open spec fn spec_map_pair_i64(r: Option<(i64, i64)>) -> Option<(int, int)> {
    match r {
        Some((a, b)) => Some((a as int, b as int)),
        None => None,
    }
}

pub open spec fn spec_abs_diff(a: int, b: int) -> int {
    if a >= b { a - b } else { b - a }
}

pub open spec fn spec_int_in_range(v: int) -> bool {
    -9007199254740992 <= v && v <= 9007199254740992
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

// ---- the real helpers' specs ---------------------------------------------

pub open spec fn spec_seq_arg_str(s: Seq<char>) -> Option<int> {
    if s.len() == 0 || (s.len() > 1 && s[0] == '0')
        || (s.len() > 2 && s[0] == '-' && s[1] == '0')
    {
        None
    } else {
        match spec_parse_i64(s) {
            Some(v) => if spec_int_in_range(v) { Some(v) } else { None },
            None => None,
        }
    }
}

pub open spec fn spec_seq_arg_int(a: ir::IrExpr) -> Option<int> {
    match a {
        ir::IrExpr::Str(s, _) => spec_seq_arg_str(s@),
        ir::IrExpr::Int(i) => {
            if spec_int_in_range(i as int) { Some(i as int) } else { None }
        }
        _ => None,
    }
}

pub open spec fn spec_bounds_out(start: int, end: int) -> Option<(int, int)> {
    if spec_abs_diff(start, end) <= 1000000 {
        Some((start, end))
    } else {
        None
    }
}

pub open spec fn spec_seq_range_bounds_args(seq_args: Seq<ir::IrExpr>) -> Option<(int, int)> {
    if seq_args.len() == 1 {
        match spec_seq_arg_int(seq_args[0]) {
            Some(last) => spec_bounds_out(1, last),
            None => None,
        }
    } else if seq_args.len() == 2 {
        match (
            spec_seq_arg_int(seq_args[0]),
            spec_seq_arg_int(seq_args[1]),
        ) {
            (Some(first), Some(last)) => spec_bounds_out(first, last),
            _ => None,
        }
    } else {
        None
    }
}

pub open spec fn spec_seq_range_bounds_exec(e: ir::IrExpr) -> Option<(int, int)> {
    match e {
        ir::IrExpr::Call { func, args } => {
            if func@ == "exec"@ && args@.len() == 2 {
                match (args@[0], args@[1]) {
                    (ir::IrExpr::Str(name, _), ir::IrExpr::Array(seq_args)) => {
                        if name@ == "seq"@ {
                            spec_seq_range_bounds_args(seq_args@)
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
        _ => None,
    }
}

pub open spec fn spec_seq_range_bounds_stmts(stmts: Vec<ir::IrStmt>) -> Option<(int, int)> {
    if stmts@.len() == 1 {
        match stmts@[0] {
            ir::IrStmt::Expr(e) => spec_seq_range_bounds_exec(e),
            _ => None,
        }
    } else {
        None
    }
}

pub open spec fn spec_seq_range_bounds_call(call: ir::IrExpr) -> Option<(int, int)> {
    match call {
        ir::IrExpr::Call { func, args } => {
            if func@ == "captureWords"@ && args@.len() == 1 {
                match args@[0] {
                    ir::IrExpr::Arrow(stmts) => spec_seq_range_bounds_stmts(stmts),
                    _ => None,
                }
            } else {
                None
            }
        }
        _ => None,
    }
}

pub open spec fn spec_seq_range_bounds(iter: ir::IrExpr) -> Option<(int, int)> {
    match iter {
        ir::IrExpr::Array(items) => {
            if items@.len() == 1 {
                match items@[0] {
                    ir::IrExpr::Call { .. } => spec_seq_range_bounds_call(items@[0]),
                    _ => None,
                }
            } else {
                None
            }
        }
        ir::IrExpr::Call { .. } => spec_seq_range_bounds_call(iter),
        _ => None,
    }
}

// ---- the iterated word list the transform claims to preserve -------------

pub open spec fn range_list(lo: int, hi: int) -> Seq<int>
    decreases hi - lo,
{
    if lo > hi {
        Seq::empty()
    } else if lo == hi {
        seq![lo]
    } else {
        seq![lo].add(range_list(lo + 1, hi))
    }
}

pub open spec fn spec_seq_args_opt(iter: ir::IrExpr) -> Option<Seq<int>> {
    match iter {
        ir::IrExpr::Array(items) => {
            if items@.len() == 1 {
                match items@[0] {
                    ir::IrExpr::Call { .. } => spec_seq_args_call(items@[0]),
                    _ => None,
                }
            } else {
                None
            }
        }
        ir::IrExpr::Call { .. } => spec_seq_args_call(iter),
        _ => None,
    }
}

pub open spec fn spec_seq_args_call(call: ir::IrExpr) -> Option<Seq<int>> {
    match call {
        ir::IrExpr::Call { func, args } => {
            if func@ == "captureWords"@ && args@.len() == 1 {
                match args@[0] {
                    ir::IrExpr::Arrow(stmts) => spec_seq_args_stmts(stmts),
                    _ => None,
                }
            } else {
                None
            }
        }
        _ => None,
    }
}

pub open spec fn spec_seq_args_stmts(stmts: Vec<ir::IrStmt>) -> Option<Seq<int>> {
    if stmts@.len() == 1 {
        match stmts@[0] {
            ir::IrStmt::Expr(e) => spec_seq_args_exec(e),
            _ => None,
        }
    } else {
        None
    }
}

pub open spec fn spec_seq_args_exec(e: ir::IrExpr) -> Option<Seq<int>> {
    match e {
        ir::IrExpr::Call { func, args } => {
            if func@ == "exec"@ && args@.len() == 2 {
                match (args@[0], args@[1]) {
                    (ir::IrExpr::Str(name, _), ir::IrExpr::Array(seq_args)) => {
                        if name@ == "seq"@ {
                            spec_seq_args_args(seq_args@)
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
        _ => None,
    }
}

pub open spec fn spec_seq_args_args(seq_args: Seq<ir::IrExpr>) -> Option<Seq<int>> {
    if seq_args.len() == 1 {
        match spec_seq_arg_int(seq_args[0]) {
            Some(last) => Some(seq![last]),
            None => None,
        }
    } else if seq_args.len() == 2 {
        match (
            spec_seq_arg_int(seq_args[0]),
            spec_seq_arg_int(seq_args[1]),
        ) {
            (Some(first), Some(last)) => Some(seq![first, last]),
            _ => None,
        }
    } else {
        None
    }
}

pub open spec fn spec_seq_words(iter: ir::IrExpr) -> Seq<int> {
    match spec_seq_args_opt(iter) {
        Some(vs) => {
            if vs.len() == 1 {
                range_list(1, vs[0])
            } else if vs.len() == 2 {
                range_list(vs[0], vs[1])
            } else {
                Seq::empty()
            }
        }
        None => Seq::empty(),
    }
}

pub open spec fn spec_word_list_call(call: ir::IrExpr) -> Seq<int> {
    match spec_seq_args_call(call) {
        Some(vs) => {
            if vs.len() == 1 {
                range_list(1, vs[0])
            } else if vs.len() == 2 {
                range_list(vs[0], vs[1])
            } else {
                Seq::empty()
            }
        }
        None => Seq::empty(),
    }
}

pub open spec fn spec_word_list_stmts(stmts: Vec<ir::IrStmt>) -> Seq<int> {
    match spec_seq_args_stmts(stmts) {
        Some(vs) => {
            if vs.len() == 1 {
                range_list(1, vs[0])
            } else if vs.len() == 2 {
                range_list(vs[0], vs[1])
            } else {
                Seq::empty()
            }
        }
        None => Seq::empty(),
    }
}

pub open spec fn spec_word_list_exec(e: ir::IrExpr) -> Seq<int> {
    match spec_seq_args_exec(e) {
        Some(vs) => {
            if vs.len() == 1 {
                range_list(1, vs[0])
            } else if vs.len() == 2 {
                range_list(vs[0], vs[1])
            } else {
                Seq::empty()
            }
        }
        None => Seq::empty(),
    }
}

pub open spec fn spec_word_list_args(seq_args: Seq<ir::IrExpr>) -> Seq<int> {
    match spec_seq_args_args(seq_args) {
        Some(vs) => {
            if vs.len() == 1 {
                range_list(1, vs[0])
            } else if vs.len() == 2 {
                range_list(vs[0], vs[1])
            } else {
                Seq::empty()
            }
        }
        None => Seq::empty(),
    }
}

// ---- soundness: an accepted Range denotes the capture word list ----------

proof fn sound_args(seq_args: Seq<ir::IrExpr>)
    ensures
        match spec_seq_range_bounds_args(seq_args) {
            Some((lo, hi)) => spec_word_list_args(seq_args) == range_list(lo, hi),
            None => true,
        },
{
    if seq_args.len() == 1 {
        match spec_seq_arg_int(seq_args[0]) {
            Some(last) => {
                match spec_bounds_out(1, last) {
                    Some((lo, hi)) => {
                        assert(lo == 1 && hi == last);
                        assert(spec_seq_args_args(seq_args) == Some(seq![last])) by {
                        };
                        assert(spec_word_list_args(seq_args) == range_list(1, last)) by {
                        };
                    }
                    None => {}
                }
            }
            None => {}
        }
    } else if seq_args.len() == 2 {
        match (
            spec_seq_arg_int(seq_args[0]),
            spec_seq_arg_int(seq_args[1]),
        ) {
            (Some(first), Some(last)) => {
                match spec_bounds_out(first, last) {
                    Some((lo, hi)) => {
                        assert(lo == first && hi == last);
                        assert(spec_seq_args_args(seq_args) == Some(seq![first, last])) by {
                        };
                        assert(spec_word_list_args(seq_args) == range_list(first, last)) by {
                        };
                    }
                    None => {}
                }
            }
            _ => {}
        }
    }
}

proof fn sound_exec(e: ir::IrExpr)
    ensures
        match spec_seq_range_bounds_exec(e) {
            Some((lo, hi)) => spec_word_list_exec(e) == range_list(lo, hi),
            None => true,
        },
{
    match e {
        ir::IrExpr::Call { func, args } => {
            if func@ == "exec"@ && args@.len() == 2 {
                match (args@[0], args@[1]) {
                    (ir::IrExpr::Str(name, _), ir::IrExpr::Array(seq_args)) => {
                        if name@ == "seq"@ {
                            sound_args(seq_args@);
                            assert(spec_word_list_exec(e) == spec_word_list_args(seq_args@)) by {
                            };
                        }
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

proof fn sound_stmts(stmts: Vec<ir::IrStmt>)
    ensures
        match spec_seq_range_bounds_stmts(stmts) {
            Some((lo, hi)) => spec_word_list_stmts(stmts) == range_list(lo, hi),
            None => true,
        },
{
    if stmts@.len() == 1 {
        match stmts@[0] {
            ir::IrStmt::Expr(e) => {
                sound_exec(e);
                assert(spec_word_list_stmts(stmts) == spec_word_list_exec(e)) by {
                };
            }
            _ => {}
        }
    }
}

proof fn sound_call(call: ir::IrExpr)
    ensures
        match spec_seq_range_bounds_call(call) {
            Some((lo, hi)) => spec_word_list_call(call) == range_list(lo, hi),
            None => true,
        },
{
    match call {
        ir::IrExpr::Call { func, args } => {
            if func@ == "captureWords"@ && args@.len() == 1 {
                match args@[0] {
                    ir::IrExpr::Arrow(stmts) => {
                        sound_stmts(stmts);
                        assert(spec_word_list_call(call) == spec_word_list_stmts(stmts)) by {
                        };
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

proof fn seq_range_bounds_sound(iter: ir::IrExpr)
    ensures
        match spec_seq_range_bounds(iter) {
            Some((lo, hi)) => spec_seq_words(iter) == range_list(lo, hi),
            None => true,
        },
{
    match iter {
        ir::IrExpr::Array(items) => {
            if items@.len() == 1 {
                match items@[0] {
                    ir::IrExpr::Call { .. } => {
                        sound_call(items@[0]);
                        assert(spec_seq_words(iter) == spec_word_list_call(items@[0])) by {
                        };
                    }
                    _ => {}
                }
            }
        }
        ir::IrExpr::Call { .. } => {
            sound_call(iter);
            assert(spec_seq_words(iter) == spec_word_list_call(iter)) by {
            };
        }
        _ => {}
    }
}

// ---- fidelity pins -------------------------------------------------------

proof fn pin_int_gate()
    ensures
        spec_seq_arg_int(ir::IrExpr::Int(10i64)) == Some(10),
        spec_seq_arg_int(ir::IrExpr::Int(9007199254740992i64)) == Some(9007199254740992),
        spec_seq_arg_int(ir::IrExpr::Int(9007199254740993i64)) == None,
        spec_seq_arg_int(ir::IrExpr::Int(-9007199254740993i64)) == None,
{
}

proof fn pin_span_gate()
    ensures
        spec_bounds_out(1, 1000000) == Some((1, 1000000)),
        spec_bounds_out(1, 1000002) == None,
        spec_bounds_out(5, 1) == Some((5, 1)),
{
}

proof fn pin_string_gate(s01: String, s10: String, sneg01: String, sfloat: String)
    requires
        s01@ == seq!['0', '1'],
        s10@ == seq!['1', '0'],
        sneg01@ == seq!['-', '0', '1'],
        sfloat@ == seq!['0', '.', '5'],
    ensures
        spec_seq_arg_int(ir::IrExpr::Str(s01, ir::StrStyle::DoubleQuoted)) == None,
        spec_seq_arg_int(ir::IrExpr::Str(sneg01, ir::StrStyle::DoubleQuoted)) == None,
        spec_seq_arg_int(ir::IrExpr::Str(sfloat, ir::StrStyle::DoubleQuoted)) == None,
        spec_seq_arg_int(ir::IrExpr::Str(s10, ir::StrStyle::DoubleQuoted)) == Some(10),
{
    assert(s01@.len() == 2 && s01@[0] == '0');
    assert(sfloat@.len() == 3 && sfloat@[0] == '0');
    assert(sneg01@.len() == 3 && sneg01@[0] == '-' && sneg01@[1] == '0');
    assert(spec_seq_arg_str(s01@) == None);
    assert(spec_seq_arg_str(sfloat@) == None);
    assert(spec_seq_arg_str(sneg01@) == None);
    assert(s10@.len() == 2 && s10@[0] == '1' && s10@[1] == '0');
    assert(spec_parse_i64(s10@) == Some(10)) by {
        reveal_with_fuel(parse_mag, 4);
    };
    assert(spec_seq_arg_str(s10@) == Some(10));
}

} // verus!

#[path = "../../src/transforms/seq_range_for.rs"]
mod real;

fn main() {}
