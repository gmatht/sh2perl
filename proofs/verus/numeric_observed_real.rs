// REAL-CODE PROOF of `src/shir_passes/numeric_observed.rs` — the shipped pass
// file is compiled into this proof crate with `#[path = ...]` and its real
// `positional_idx`, `all_ascii_digits`, `test_is_numeric`,
// `value_preserving_rest`, `spread_served` and `served` bodies carry
// `#[cfg_attr(verus_only, verus_spec(...))]` contracts.
//
// HOW IT WORKS
//   * `verus` sets `cfg(verus_only)`; normal `cargo build` does not, so the
//     specs, `proof!` blocks and `vstd` imports in the shipped file are
//     erased under the normal build.
//   * The `ir` module below is a STUB of `src/ir.rs` carrying only the node
//     surface this pass file touches. It abstracts the real IR types.
//   * The Collector walkers, `dollar_refs`, `array_chain` and the fixpoint
//     loop in `analyze` use std collections and are not verified here; the
//     proof covers the pure decisions the walk and fixpoint feed.
//
// PROVED (for every name/string/cell and every stub IR node):
//   * `all_ascii_digits(n)` is true iff every byte of `n` is `'0'..='9'`
//     (spec `spec_all_digits`).
//   * `positional_idx(name)` returns the 0-based slot for a `$N` / `N`
//     positional name with N > 0 and all-ASCII-digit bytes, and `None` for
//     `$0`, empty, non-digit, or overflowing names
//     (spec `spec_positional_idx`); `parse::<usize>` is the one external
//     step (`spec_parse_usize`), and `strip_prefix('$')` is external with
//     its exact prefix slice contract.
//   * `test_is_numeric(text)` is true iff no string/file operator appears
//     and some integer comparison operator appears
//     (spec `spec_test_is_numeric`); `str::contains` is the uninterpreted
//     `spec_contains_str`.
//   * `value_preserving_rest(rest)` is true iff `rest` is empty or starts
//     with `:-` `:=` `:+` `:?` `=` `+` `?`
//     (spec `spec_value_preserving_rest`); `starts_with` is external with
//     the uninterpreted `spec_starts_with`.
//   * `spread_served(f, params, fn_slots)` is true iff the function has no
//     recorded slots, or every recorded slot `i` is in `params`
//     (spec `spec_spread_served`); the set/map reads are external helpers
//     with uninterpreted membership specs.
//   * `served(u, scalars, params, arrays, fn_slots)` matches the source's
//     decision table exactly (spec `spec_served`): `Num` always, `Text`
//     never, `ToCell` / `ToArray` by set membership, `ToParam` by param-set
//     membership, `ToParamSpread` by `spread_served`.
//   * `served` is never true for `Use::Text` (`served_not_text`), so any
//     cell that survives the removal-only fixpoint observed its value
//     numerically and never through text.
//
// SOURCE EDITS (semantics-preserving):
//   * `test_is_numeric` tests the same operator strings through
//     `contains_str` in an explicit disjunction (Verus does not model
//     `str::contains` or iterator closures).
//   * `positional_idx` uses `all_ascii_digits` and `parse_usize` helpers;
//     the digit scan and the `$0` / subtract-one rejection are the same.
//   * `value_preserving_rest` is extracted from `record_name_form`.
//   * `served` calls `set_has` / `param_set_has` / `spread_served`; the last
//     clones the slot list and scans it with an index loop. The membership
//     answers and the clone-then-scan result are unchanged.
//   * `Use` is `pub(crate)` so the proof can name its variants; the pass's
//     behavior is unchanged.
//
// TRUSTED BOUNDARY (not proved here):
//   * `spec_contains_str`, `spec_starts_with`, `spec_parse_usize`,
//     `spec_set_contains`, `spec_param_set_contains` and
//     `spec_map_get_slots` are uninterpreted (the std operations behind the
//     external helpers);
//   * the vstd specs for String/str/Vec/char primitives;
//   * the stub `ir` types stand for the real IR types;
//   * the Collector walk / `dollar_refs` / `array_chain` and the
//     removal-only fixpoint loop in `analyze` are outside this proof slice;
//     the standalone model's laws in `proofs/verus/numeric_observed.rs`
//     state the per-cell verdict and chain-veto contract.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/numeric_observed_real.rs

#![feature(proc_macro_hygiene)]
#![allow(unused, dead_code)]
#[cfg(verus_only)]
use vstd::prelude::*;
#[cfg(verus_only)]
use vstd::string::*;
use std::collections::{HashMap, HashSet};

pub mod ir {
#[cfg(verus_only)]
use vstd::prelude::*;
verus! {

#[derive(Debug)]
pub enum StrStyle {
    SingleQuoted,
    DoubleQuoted,
    Command,
    Heredoc,
    Raw,
}

#[derive(Debug)]
pub enum InterpPart {
    Lit(String),
    Expr(Box<IrExpr>),
}

#[derive(Debug)]
pub enum ArithAst {
    Num(i64),
    Sizeof(Box<ArithAst>),
    Var(String),
    Ident(String),
    Index { key: Box<ArithAst> },
    Bin { lhs: Box<ArithAst>, rhs: Box<ArithAst> },
    Un { arg: Box<ArithAst> },
    Cond { test: Box<ArithAst>, then: Box<ArithAst>, else_: Box<ArithAst> },
    Assign { var: String, rhs: Box<ArithAst> },
    IncDec { var: String },
    Cast { arg: Box<ArithAst> },
}

#[derive(Debug)]
pub enum IrExpr {
    Str(String, StrStyle),
    Int(i64),
    Bool(bool),
    Json(String),
    Var(String, Option<String>),
    Ident(String),
    Index { var: String, key: Box<IrExpr> },
    BinOp { lhs: Box<IrExpr>, rhs: Box<IrExpr> },
    Call { func: String, args: Vec<IrExpr> },
    MethodCall { obj: Box<IrExpr>, args: Vec<IrExpr> },
    Ternary { cond: Box<IrExpr>, then: Box<IrExpr>, else_: Box<IrExpr> },
    DefinedOr { expr: Box<IrExpr>, default: Box<IrExpr> },
    Interpolate(Vec<InterpPart>),
    Capture { expr: Box<IrExpr> },
    Arrow(Vec<IrStmt>),
    Array(Vec<IrExpr>),
    Arith(Box<ArithAst>, Option<String>),
    Splice(Box<IrExpr>),
    Other,
}

#[derive(Debug)]
pub struct AssignTarget {
    pub var: String,
    pub indices: Vec<IrExpr>,
}

#[derive(Debug)]
pub struct Decl {
    pub name: String,
}

#[derive(Debug)]
pub struct IrCaseClause {
    pub body: Vec<IrStmt>,
}

#[derive(Debug)]
pub struct SelectClause {
    pub body: Vec<IrStmt>,
}

#[derive(Debug)]
pub struct TryExcept {
    pub body: Vec<IrStmt>,
}

#[derive(Debug)]
pub struct IrRedirect {
    pub target: IrExpr,
}

#[derive(Debug)]
pub struct IrSub {
    pub name: String,
    pub body: Vec<IrStmt>,
}

#[derive(Debug)]
pub struct IrProgram {
    pub stmts: Vec<IrStmt>,
    pub subs: Vec<IrSub>,
}

#[derive(Debug)]
pub enum IrStmt {
    Function {
        name: String,
        body: Vec<IrStmt>,
        named_blocks: Vec<(String, Vec<IrStmt>)>,
    },
    Assign {
        targets: Vec<AssignTarget>,
        expr: IrExpr,
    },
    Declare {
        vars: Vec<Decl>,
        init: Option<IrExpr>,
    },
    DeclareArray {
        var: String,
        elements: Vec<IrExpr>,
    },
    Output {
        value: IrExpr,
    },
    If {
        cond: IrExpr,
        then: Vec<IrStmt>,
        elsifs: Vec<(IrExpr, Vec<IrStmt>)>,
        else_: Vec<IrStmt>,
    },
    For {
        iter: IrExpr,
        body: Vec<IrStmt>,
    },
    While {
        cond: IrExpr,
        body: Vec<IrStmt>,
    },
    DoWhile {
        cond: IrExpr,
        body: Vec<IrStmt>,
    },
    ForInit {
        init: Vec<IrStmt>,
        cond: IrExpr,
        step: Vec<IrStmt>,
        body: Vec<IrStmt>,
    },
    Try {
        body: Vec<IrStmt>,
        excepts: Vec<TryExcept>,
        else_body: Vec<IrStmt>,
        finally_body: Vec<IrStmt>,
    },
    Case {
        discriminant: IrExpr,
        clauses: Vec<IrCaseClause>,
    },
    Select {
        clauses: Vec<SelectClause>,
    },
    Redirect {
        inner: Vec<IrStmt>,
        redirects: Vec<IrRedirect>,
    },
    Pipeline {
        stages: Vec<Vec<IrStmt>>,
    },
    Subshell(Vec<IrStmt>),
    Background(Vec<IrStmt>),
    Block(Vec<IrStmt>),
    Expr(IrExpr),
    Return(Option<IrExpr>),
    Exit(Option<IrExpr>),
    Die { expr: IrExpr },
    Warn { expr: IrExpr },
    SetChildError(IrExpr),
    Other,
}

impl Clone for StrStyle {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}
impl Clone for InterpPart {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}
impl Clone for ArithAst {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}
impl Clone for IrExpr {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}
impl Clone for IrStmt {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

} // verus!
}

verus! {

pub uninterp spec fn spec_parse_usize(n: Seq<u8>) -> Option<nat>;

pub open spec fn spec_is_digit_b(b: u8) -> bool {
    b'0' <= b && b <= b'9'
}

pub open spec fn spec_all_digits(n: Seq<u8>) -> bool {
    forall|i: int| 0 <= i < n.len() ==> spec_is_digit_b(n[i])
}

pub open spec fn spec_after_dollar(b: Seq<u8>) -> Seq<u8> {
    if b.len() > 0 && b[0] == b'$' {
        b.subrange(1, b.len() as int)
    } else {
        b
    }
}

pub open spec fn spec_positional_idx(b: Seq<u8>) -> Option<usize> {
    let n = spec_after_dollar(b);
    if n.len() == 0 || (n.len() == 1 && n[0] == b'0') || !spec_all_digits(n) {
        None
    } else {
        match spec_parse_usize(n) {
            Some(k) => if k == 0 { None } else { Some((k - 1) as usize) },
            None => None,
        }
    }
}

pub uninterp spec fn spec_contains_str(s: Seq<char>, needle: Seq<char>) -> bool;

pub open spec fn spec_test_is_numeric(text: Seq<char>) -> bool {
    let has_str = spec_contains_str(text, " -z "@)
        || spec_contains_str(text, "-n "@)
        || spec_contains_str(text, " = "@)
        || spec_contains_str(text, " != "@)
        || spec_contains_str(text, "=~"@)
        || spec_contains_str(text, "-f "@)
        || spec_contains_str(text, "-d "@)
        || spec_contains_str(text, "-e "@)
        || spec_contains_str(text, "-s "@)
        || spec_contains_str(text, "-r "@)
        || spec_contains_str(text, "-w "@)
        || spec_contains_str(text, "-x "@)
        || spec_contains_str(text, "-L "@)
        || spec_contains_str(text, "-h "@)
        || spec_contains_str(text, "-v "@)
        || spec_contains_str(text, "-R "@);
    let has_num = spec_contains_str(text, "-lt"@)
        || spec_contains_str(text, "-le "@)
        || spec_contains_str(text, "-gt"@)
        || spec_contains_str(text, "-ge "@)
        || spec_contains_str(text, "-eq"@)
        || spec_contains_str(text, "-ne "@);
    !has_str && has_num
}

pub uninterp spec fn spec_starts_with(s: Seq<char>, prefix: Seq<char>) -> bool;

pub open spec fn spec_value_preserving_rest(rest: Seq<char>) -> bool {
    rest.len() == 0
        || spec_starts_with(rest, ":-"@)
        || spec_starts_with(rest, ":="@)
        || spec_starts_with(rest, ":+"@)
        || spec_starts_with(rest, ":?"@)
        || spec_starts_with(rest, "="@)
        || spec_starts_with(rest, "+"@)
        || spec_starts_with(rest, "?"@)
}

pub uninterp spec fn spec_set_contains(set: &HashSet<String>, name: Seq<char>) -> bool;

pub uninterp spec fn spec_param_set_contains(
    set: &HashSet<(String, usize)>,
    f: Seq<char>,
    i: usize,
) -> bool;

pub uninterp spec fn spec_map_get_slots(
    map: &HashMap<String, Vec<usize>>,
    f: Seq<char>,
) -> Option<Seq<usize>>;

pub open spec fn spec_all_slots_contained(
    f: Seq<char>,
    params: &HashSet<(String, usize)>,
    slots: Seq<usize>,
) -> bool {
    forall|j: int| 0 <= j < slots.len()
        ==> spec_param_set_contains(params, f, slots[j])
}

pub open spec fn spec_spread_served(
    f: Seq<char>,
    params: &HashSet<(String, usize)>,
    fn_slots: &HashMap<String, Vec<usize>>,
) -> bool {
    match spec_map_get_slots(fn_slots, f) {
        None => true,
        Some(slots) => spec_all_slots_contained(f, params, slots),
    }
}

#[verifier::external_type_specification]
pub struct ExUse(pub real::Use);

proof fn spread_served_unfold(
    f: Seq<char>,
    params: &HashSet<(String, usize)>,
    fn_slots: &HashMap<String, Vec<usize>>,
    slots: Seq<usize>,
)
    requires
        spec_map_get_slots(fn_slots, f) == Some(slots),
    ensures
        spec_spread_served(f, params, fn_slots)
            == spec_all_slots_contained(f, params, slots),
{
    assert(spec_map_get_slots(fn_slots, f) == Some(slots));
}

pub open spec fn spec_served(
    u: real::Use,
    scalars: &HashSet<String>,
    params: &HashSet<(String, usize)>,
    arrays: &HashSet<String>,
    fn_slots: &HashMap<String, Vec<usize>>,
) -> bool {
    match u {
        real::Use::Num => true,
        real::Use::Text => false,
        real::Use::ToCell(v) => spec_set_contains(scalars, v@),
        real::Use::ToParam(f, i) => spec_param_set_contains(params, f@, i),
        real::Use::ToParamSpread(f) => spec_spread_served(f@, params, fn_slots),
        real::Use::ToArray(a) => spec_set_contains(arrays, a@),
    }
}

// THE SOUNDNESS DIRECTION: a served use is never the inherent text use.
proof fn served_not_text(
    u: real::Use,
    scalars: &HashSet<String>,
    params: &HashSet<(String, usize)>,
    arrays: &HashSet<String>,
    fn_slots: &HashMap<String, Vec<usize>>,
)
    requires spec_served(u, scalars, params, arrays, fn_slots),
    ensures
        match u {
            real::Use::Num => true,
            real::Use::Text => false,
            real::Use::ToCell(_) => true,
            real::Use::ToParam(_, _) => true,
            real::Use::ToParamSpread(_) => true,
            real::Use::ToArray(_) => true,
        },
{
    match u {
        real::Use::Num => {}
        real::Use::Text => { assert(false); }
        real::Use::ToCell(_) => {}
        real::Use::ToParam(_, _) => {}
        real::Use::ToParamSpread(_) => {}
        real::Use::ToArray(_) => {}
    }
}

// ---- fidelity pins (mirror the pass's unit shapes) -------------------------

proof fn pin_positional_dollar_one()
    requires spec_parse_usize(seq![b'1']) == Some(1),
    ensures spec_positional_idx(seq![b'$', b'1']) == Some(0),
{
    assert(spec_after_dollar(seq![b'$', b'1']) == seq![b'1']);
    assert(spec_all_digits(seq![b'1']));
}

proof fn pin_positional_program_name_zero()
    requires spec_parse_usize(seq![b'0']) == Some(0),
    ensures spec_positional_idx(seq![b'$', b'0']).is_none(),
{
    assert(spec_after_dollar(seq![b'$', b'0']) == seq![b'0']);
}

proof fn pin_positional_non_digit(n: Seq<u8>)
    requires n.len() > 0,
        n[0] != b'$',
        !(n.len() == 1 && n[0] == b'0'),
        !spec_all_digits(n),
    ensures spec_positional_idx(n).is_none(),
{
    assert(spec_after_dollar(n) == n);
}

proof fn pin_test_numeric_only(text: Seq<char>)
    requires !spec_contains_str(text, " -z "@)
        && !spec_contains_str(text, "-n "@)
        && !spec_contains_str(text, " = "@)
        && !spec_contains_str(text, " != "@)
        && !spec_contains_str(text, "=~"@)
        && !spec_contains_str(text, "-f "@)
        && !spec_contains_str(text, "-d "@)
        && !spec_contains_str(text, "-e "@)
        && !spec_contains_str(text, "-s "@)
        && !spec_contains_str(text, "-r "@)
        && !spec_contains_str(text, "-w "@)
        && !spec_contains_str(text, "-x "@)
        && !spec_contains_str(text, "-L "@)
        && !spec_contains_str(text, "-h "@)
        && !spec_contains_str(text, "-v "@)
        && !spec_contains_str(text, "-R "@),
        spec_contains_str(text, "-lt"@),
    ensures spec_test_is_numeric(text),
{
}

proof fn pin_test_text_operator_vetoes(text: Seq<char>)
    requires spec_contains_str(text, " = "@),
        spec_contains_str(text, "-lt"@),
    ensures !spec_test_is_numeric(text),
{
}

proof fn pin_value_preserving(rest: Seq<char>)
    requires spec_starts_with(rest, ":-"@),
    ensures spec_value_preserving_rest(rest),
{
}

proof fn pin_value_text_observing(rest: Seq<char>)
    requires !spec_starts_with(rest, ":-"@)
        && !spec_starts_with(rest, ":="@)
        && !spec_starts_with(rest, ":+"@)
        && !spec_starts_with(rest, ":?"@)
        && !spec_starts_with(rest, "="@)
        && !spec_starts_with(rest, "+"@)
        && !spec_starts_with(rest, "?"@),
        rest.len() > 0,
    ensures !spec_value_preserving_rest(rest),
{
}

proof fn pin_served_num(
    scalars: &HashSet<String>,
    params: &HashSet<(String, usize)>,
    arrays: &HashSet<String>,
    fn_slots: &HashMap<String, Vec<usize>>,
) {
    assert(spec_served(real::Use::Num, scalars, params, arrays, fn_slots));
}

proof fn pin_served_text_vetoed(
    scalars: &HashSet<String>,
    params: &HashSet<(String, usize)>,
    arrays: &HashSet<String>,
    fn_slots: &HashMap<String, Vec<usize>>,
) {
    assert(!spec_served(real::Use::Text, scalars, params, arrays, fn_slots));
}

proof fn pin_served_cell_membership(
    v: String,
    scalars: &HashSet<String>,
    params: &HashSet<(String, usize)>,
    arrays: &HashSet<String>,
    fn_slots: &HashMap<String, Vec<usize>>,
) {
    assert(spec_served(real::Use::ToCell(v), scalars, params, arrays, fn_slots)
        == spec_set_contains(scalars, v@));
}

proof fn pin_served_array_membership(
    a: String,
    scalars: &HashSet<String>,
    params: &HashSet<(String, usize)>,
    arrays: &HashSet<String>,
    fn_slots: &HashMap<String, Vec<usize>>,
) {
    assert(spec_served(real::Use::ToArray(a), scalars, params, arrays, fn_slots)
        == spec_set_contains(arrays, a@));
}

proof fn pin_spread_all_slots(
    f: String,
    slots: Vec<usize>,
    params: &HashSet<(String, usize)>,
    scalars: &HashSet<String>,
    arrays: &HashSet<String>,
    fn_slots: &HashMap<String, Vec<usize>>,
)
    requires spec_map_get_slots(fn_slots, f@) == Some(slots@),
        forall|j: int| 0 <= j < slots@.len()
            ==> spec_param_set_contains(params, f@, slots@[j]),
    ensures spec_served(real::Use::ToParamSpread(f), scalars, params, arrays, fn_slots),
{
    assert(spec_spread_served(f@, params, fn_slots));
}

proof fn pin_spread_missing_slots(
    f: String,
    params: &HashSet<(String, usize)>,
    scalars: &HashSet<String>,
    arrays: &HashSet<String>,
    fn_slots: &HashMap<String, Vec<usize>>,
)
    requires spec_map_get_slots(fn_slots, f@).is_none(),
    ensures
        spec_spread_served(f@, params, fn_slots),
        spec_served(real::Use::ToParamSpread(f), scalars, params, arrays, fn_slots),
{
}

proof fn pin_spread_text_slot_vetoes(
    f: String,
    i: usize,
    slots: Vec<usize>,
    params: &HashSet<(String, usize)>,
    scalars: &HashSet<String>,
    arrays: &HashSet<String>,
    fn_slots: &HashMap<String, Vec<usize>>,
)
    requires spec_map_get_slots(fn_slots, f@) == Some(slots@),
        exists|j: int| 0 <= j < slots@.len()
            && !spec_param_set_contains(params, f@, slots@[j]),
    ensures
        !spec_spread_served(f@, params, fn_slots),
        !spec_served(real::Use::ToParamSpread(f), scalars, params, arrays, fn_slots),
{
}

} // verus!

#[path = "../../src/shir_passes/numeric_observed.rs"]
mod real;

fn main() {}
