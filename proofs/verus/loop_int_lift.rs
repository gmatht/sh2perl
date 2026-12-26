// loop_int_lift.rs — full-fidelity model of `transforms/loop_int_lift.rs`.
//
// The pass rewrites a `for` loop over a LITERAL list of decimal strings to
// integer elements when (1) the caller's INT verdict names the loop variable
// and (2) the body never reads that variable as text:
//
//   For { var, iter: Array(Str("1"), Str("2"), ...), body }
//     -> For { var, iter: Array(Int(1), Int(2), ...), body' }
//
// This file models the transform itself, branch by branch:
//   - `canonical_int` over byte strings (optional '-', ASCII digits, no
//     leading zero except "0", i64 range, "-0" refused);
//   - `mentions_var` ($i, ${i, or the bare spelling), `expr_reads_as_text`
//     and `stmts_read_as_text` over every live IrExpr/IrStmt shape, with the
//     fail-closed arms (Ext, unknown statements) refusing;
//   - the recursive `lift` walk over statement lists, including the
//     `changed` flag, nested bodies, the all-or-nothing element rewrite, and
//     the arms it leaves untouched (including expression closures);
//   - `transform_with_types` with the empty-verdict early refusal.
//
// The correctness laws are:
//   - `lift_items_some_iff_ok` / `lift_items_values`: the list rewrite fires
//     exactly when every element is a canonical `Str`, and emits each
//     element's integer value in order; one bad element refuses the whole
//     list;
//   - `lift_stmt_for_arm`: an eligible For rewrites its iter to those Ints,
//     while an ineligible / non-array / bad-list For keeps its iter and only
//     recurses into the body;
//   - `lift_stmts_no_change_unchanged`: a false `changed` result means the
//     statement list is unchanged; contrapositively any change sets it;
//   - `lift_sound` (and its `stmt_agrees` / `eval_agrees` induction): for
//     every canonical spelling and matching integer, a body that passes the
//     full source guard observes the same value under the shell's text
//     binding and the rewritten integer binding;
//   - `transform_empty_noop`: an empty INT verdict returns the program
//     unchanged and false.
//
// Every walker/lift arm has a named obligation so a dropped or widened arm
// shows up in the proof, and the twelve pins mirror the source tests and
// the generated live-value witness. The model deliberately mirrors the
// source's walked fields only: Ir fields the walker ignores, the caller's
// construction of the verdict set, and the backend renderers are stated
// limits. `OtherStmt` / `OtherExpr` stand for the source's catch-all `_`
// arms (Select/Asm/Shaderize and any future node): both refuse.
//
// MUTANT (measured 2026-12-27): dropping the `!` from the For arm's body
// guard (`... && stmts_read_as_text(body, var)`) gives 114 verified, 1
// error inside `lift_stmt_for_arm`: the text-read veto is load-bearing.
// Baseline: 115 verified, 0 errors.
//
// Verus 0.2026.10.18.7d82994:
//   verus --triggers-mode silent --rlimit 40 loop_int_lift.rs
//   -> verification results:: 115 verified, 0 errors
use vstd::prelude::*;

verus! {

pub type Bytes = Seq<u8>;
pub type Name = Bytes;
pub type ArithCode = nat;

// ── byte-string helpers ─────────────────────────────────────────────────

pub open spec fn all_digits(b: Bytes, i: int) -> bool
    decreases b.len() - i,
{
    if i >= b.len() {
        true
    } else {
        48 <= b[i] as int && b[i] as int <= 57 && all_digits(b, i + 1)
    }
}

pub open spec fn pow10(n: nat) -> int
    decreases n,
{
    if n == 0 {
        1
    } else {
        10 * pow10((n - 1) as nat)
    }
}

pub open spec fn mag(d: Bytes, i: int) -> int
    decreases d.len() - i,
{
    if i >= d.len() {
        0
    } else {
        (d[i] as int - 48) * pow10(((d.len() as int) - 1 - i) as nat) + mag(d, i + 1)
    }
}

pub open spec fn strip_neg(s: Bytes) -> (bool, Bytes) {
    if s.len() > 0 && s[0] as int == 45 {
        (true, s.subrange(1, s.len() as int))
    } else {
        (false, s)
    }
}

/// Mirror of the source's `canonical_int`: optional '-', non-empty ASCII
/// digits, no leading zero except "0", parses as i64, "-0" refused.
pub open spec fn canonical_int(s: Bytes) -> Option<int> {
    let (neg, d) = strip_neg(s);
    if d.len() == 0 || !all_digits(d, 0) {
        Option::None
    } else if d.len() > 1 && d[0] as int == 48 {
        Option::None
    } else {
        let m = mag(d, 0);
        if neg {
            if m > 9223372036854775808 || m == 0 {
                Option::None
            } else {
                Option::Some(-m)
            }
        } else {
            if m > 9223372036854775807 {
                Option::None
            } else {
                Option::Some(m)
            }
        }
    }
}

pub open spec fn is_canonical(s: Bytes) -> bool {
    canonical_int(s) is Some
}

pub open spec fn canonical_value(s: Bytes) -> int {
    match canonical_int(s) {
        Option::Some(v) => v,
        Option::None => 0,
    }
}

/// `s.contains(&format!("${var}")) || s.contains(&format!("${{{var}")) || s == var`
pub open spec fn pat_match(s: Bytes, pat: Bytes, i: int, j: int) -> bool
    decreases pat.len() - j,
{
    if j >= pat.len() {
        true
    } else {
        s[i + j] == pat[j] && pat_match(s, pat, i, j + 1)
    }
}

pub open spec fn contains_from(s: Bytes, pat: Bytes, i: int) -> bool
    decreases s.len() - i,
{
    if i + pat.len() > s.len() {
        false
    } else if pat_match(s, pat, i, 0) {
        true
    } else {
        contains_from(s, pat, i + 1)
    }
}

pub open spec fn contains(s: Bytes, pat: Bytes) -> bool {
    contains_from(s, pat, 0)
}

pub open spec fn mentions_var(s: Bytes, var: Bytes) -> bool {
    contains(s, seq![36u8].add(var)) || contains(s, seq![36u8, 123u8].add(var)) || s == var
}

// ── the transformed IR shapes (walked fields only) ──────────────────────

pub enum EList {
    Nil,
    Cons(Box<Expr>, Box<EList>),
}

pub enum Part {
    Lit(Bytes),
    Expr(Box<Expr>),
}

pub enum PList {
    Nil,
    Cons(Box<Part>, Box<PList>),
}

pub enum FList {
    Nil,
    Cons(Box<Bytes>, Box<Expr>, Box<FList>),
}

pub enum SList {
    Nil,
    Cons(Box<Stmt>, Box<SList>),
}

pub enum ElifList {
    Nil,
    Cons(Box<Expr>, Box<SList>, Box<ElifList>),
}

pub enum ClauseList {
    Nil,
    Cons(Box<SList>, Box<ClauseList>),
}

pub enum ExceptList {
    Nil,
    Cons(Box<SList>, Box<ExceptList>),
}

pub enum StageList {
    Nil,
    Cons(Box<SList>, Box<StageList>),
}

pub enum ElistList {
    Nil,
    Cons(Box<EList>, Box<ElistList>),
}

pub enum OptExpr {
    None,
    Some(Box<Expr>),
}

pub enum Expr {
    Int(int),
    Str(Bytes),
    Var(Bytes),
    Ident(Bytes),
    Index { var: Bytes, key: Box<Expr> },
    BinOp { lhs: Box<Expr>, rhs: Box<Expr> },
    DefinedOr { expr: Box<Expr>, default: Box<Expr> },
    Call { args: EList },
    Array(EList),
    MethodCall { obj: Box<Expr>, args: EList },
    Ternary { cond: Box<Expr>, then: Box<Expr>, else_: Box<Expr> },
    Interpolate(PList),
    Capture { expr: Box<Expr> },
    Splice(Box<Expr>),
    Object(FList),
    Arrow(SList),
    Lambda { body: SList },
    ArrayComp { var: Bytes, iter: Box<Expr>, elem: Box<Expr>, cond: OptExpr },
    Arith(ArithCode),
    BoolConst,
    JsonConst,
    RawExprConst,
    RegexConst,
    RangeConst,
    ExtExpr,
    OtherExpr,
}

pub enum Stmt {
    Output { value: Expr },
    WriteFile { path: Expr, content: Expr },
    Assign { targets: ElistList, rhs: Expr },
    Declare { init: OptExpr },
    DeclareArray { elements: EList },
    If { cond: Expr, then: SList, elsifs: ElifList, else_: SList },
    Try { body: SList, excepts: ExceptList, else_body: SList, finally_body: SList },
    For { var: Bytes, iter: Expr, body: SList },
    ForInit { init: SList, cond: Expr, step: SList, body: SList },
    Continue,
    Break,
    While { cond: Expr, body: SList },
    DoWhile { body: SList, cond: Expr },
    Die { expr: Expr },
    Warn { expr: Expr },
    Exec { cmd: Expr, args: EList, redirects: EList, env: FList },
    Pipeline { stages: StageList },
    ReturnNone,
    ReturnSome { expr: Expr },
    ExitNone,
    ExitSome { expr: Expr },
    SetChildError { expr: Expr },
    Require,
    RawText,
    Case { discriminant: Expr, clauses: ClauseList },
    Redirect { inner: SList },
    Function { body: SList },
    Subshell(SList),
    Background(SList),
    Block(SList),
    Expr(Expr),
    Label,
    Goto,
    ExtStmt,
    OtherStmt,
}

// ── list walkers for the text-read guard ────────────────────────────────

pub open spec fn elist_reads_as_text(el: EList, var: Name) -> bool
    decreases el,
{
    match el {
        EList::Nil => false,
        EList::Cons(h, t) => expr_reads_as_text(*h, var) || elist_reads_as_text(*t, var),
    }
}

pub open spec fn plist_reads_as_text(pl: PList, var: Name) -> bool
    decreases pl,
{
    match pl {
        PList::Nil => false,
        PList::Cons(h, t) => part_reads_as_text(*h, var) || plist_reads_as_text(*t, var),
    }
}

pub open spec fn part_reads_as_text(p: Part, var: Name) -> bool
    decreases p,
{
    match p {
        Part::Lit(t) => mentions_var(t, var),
        Part::Expr(x) => expr_reads_as_text(*x, var),
    }
}

pub open spec fn flist_reads_as_text(fl: FList, var: Name) -> bool
    decreases fl,
{
    match fl {
        FList::Nil => false,
        FList::Cons(k, v, t) => mentions_var(*k, var) || expr_reads_as_text(*v, var)
            || flist_reads_as_text(*t, var),
    }
}

pub open spec fn eliflist_reads_as_text(els: ElifList, var: Name) -> bool
    decreases els,
{
    match els {
        ElifList::Nil => false,
        ElifList::Cons(c, b, t) => expr_reads_as_text(*c, var) || stmts_read_as_text(*b, var)
            || eliflist_reads_as_text(*t, var),
    }
}

pub open spec fn clauselist_reads_as_text(cls: ClauseList, var: Name) -> bool
    decreases cls,
{
    match cls {
        ClauseList::Nil => false,
        ClauseList::Cons(b, t) => stmts_read_as_text(*b, var) || clauselist_reads_as_text(*t, var),
    }
}

pub open spec fn exceptlist_reads_as_text(es: ExceptList, var: Name) -> bool
    decreases es,
{
    match es {
        ExceptList::Nil => false,
        ExceptList::Cons(b, t) => stmts_read_as_text(*b, var) || exceptlist_reads_as_text(*t, var),
    }
}

pub open spec fn stagelist_reads_as_text(sts: StageList, var: Name) -> bool
    decreases sts,
{
    match sts {
        StageList::Nil => false,
        StageList::Cons(s, t) => stmts_read_as_text(*s, var) || stagelist_reads_as_text(*t, var),
    }
}

pub open spec fn elistlist_reads_as_text(els: ElistList, var: Name) -> bool
    decreases els,
{
    match els {
        ElistList::Nil => false,
        ElistList::Cons(el, t) => elist_reads_as_text(*el, var) || elistlist_reads_as_text(*t, var),
    }
}

pub open spec fn opt_reads_as_text(o: OptExpr, var: Name) -> bool
    decreases o,
{
    match o {
        OptExpr::None => false,
        OptExpr::Some(e) => expr_reads_as_text(*e, var),
    }
}

pub open spec fn expr_reads_as_text(e: Expr, var: Name) -> bool
    decreases e,
{
    match e {
        Expr::Arith(_) => false,
        Expr::Int(_) | Expr::BoolConst | Expr::JsonConst | Expr::RawExprConst
        | Expr::RegexConst | Expr::RangeConst => false,
        Expr::Str(s) => mentions_var(s, var),
        Expr::Var(n) | Expr::Ident(n) => n == var,
        Expr::Index { var: base, key } => base == var || expr_reads_as_text(*key, var),
        Expr::BinOp { lhs, rhs } => expr_reads_as_text(*lhs, var)
            || expr_reads_as_text(*rhs, var),
        Expr::DefinedOr { expr, default } => expr_reads_as_text(*expr, var)
            || expr_reads_as_text(*default, var),
        Expr::Call { args } => elist_reads_as_text(args, var),
        Expr::Array(args) => elist_reads_as_text(args, var),
        Expr::MethodCall { obj, args } => expr_reads_as_text(*obj, var)
            || elist_reads_as_text(args, var),
        Expr::Ternary { cond, then, else_ } => expr_reads_as_text(*cond, var)
            || expr_reads_as_text(*then, var) || expr_reads_as_text(*else_, var),
        Expr::Interpolate(parts) => plist_reads_as_text(parts, var),
        Expr::Capture { expr } => expr_reads_as_text(*expr, var),
        Expr::Splice(x) => expr_reads_as_text(*x, var),
        Expr::Object(fields) => flist_reads_as_text(fields, var),
        Expr::Arrow(body) => stmts_read_as_text(body, var),
        Expr::Lambda { body } => stmts_read_as_text(body, var),
        Expr::ArrayComp { var: bind, iter, elem, cond } => bind == var
            || expr_reads_as_text(*iter, var) || expr_reads_as_text(*elem, var)
            || opt_reads_as_text(cond, var),
        Expr::ExtExpr => true,
        Expr::OtherExpr => true,
    }
}

pub open spec fn stmts_read_as_text(s: SList, var: Name) -> bool
    decreases s,
{
    match s {
        SList::Nil => false,
        SList::Cons(st, rest) => stmt_reads_as_text(*st, var) || stmts_read_as_text(*rest, var),
    }
}

pub open spec fn stmt_reads_as_text(st: Stmt, var: Name) -> bool
    decreases st,
{
    match st {
        Stmt::Output { value } => expr_reads_as_text(value, var),
        Stmt::Assign { targets, rhs } => elistlist_reads_as_text(targets, var)
            || expr_reads_as_text(rhs, var),
        Stmt::Declare { init } => opt_reads_as_text(init, var),
        Stmt::DeclareArray { elements } => elist_reads_as_text(elements, var),
        Stmt::Expr(e) => expr_reads_as_text(e, var),
        Stmt::ReturnSome { expr } | Stmt::ExitSome { expr }
        | Stmt::SetChildError { expr } => expr_reads_as_text(expr, var),
        Stmt::ExtStmt => true,
        Stmt::Die { expr } | Stmt::Warn { expr } => expr_reads_as_text(expr, var),
        Stmt::If { cond, then, elsifs, else_ } => expr_reads_as_text(cond, var)
            || stmts_read_as_text(then, var) || eliflist_reads_as_text(elsifs, var)
            || stmts_read_as_text(else_, var),
        Stmt::For { var: v, iter, body } => v == var || expr_reads_as_text(iter, var)
            || stmts_read_as_text(body, var),
        Stmt::ForInit { init, cond, step, body } => expr_reads_as_text(cond, var)
            || stmts_read_as_text(init, var) || stmts_read_as_text(step, var)
            || stmts_read_as_text(body, var),
        Stmt::While { cond, body } => expr_reads_as_text(cond, var)
            || stmts_read_as_text(body, var),
        Stmt::DoWhile { body, cond } => stmts_read_as_text(body, var)
            || expr_reads_as_text(cond, var),
        Stmt::Case { discriminant, clauses } => expr_reads_as_text(discriminant, var)
            || clauselist_reads_as_text(clauses, var),
        Stmt::Try { body, excepts, else_body, finally_body } => stmts_read_as_text(body, var)
            || exceptlist_reads_as_text(excepts, var) || stmts_read_as_text(else_body, var)
            || stmts_read_as_text(finally_body, var),
        Stmt::Function { body } | Stmt::Block(body) | Stmt::Subshell(body)
        | Stmt::Background(body) => stmts_read_as_text(body, var),
        Stmt::Redirect { inner } => stmts_read_as_text(inner, var),
        Stmt::Pipeline { stages } => stagelist_reads_as_text(stages, var),
        Stmt::Exec { cmd, args, redirects, env } => expr_reads_as_text(cmd, var)
            || elist_reads_as_text(args, var) || elist_reads_as_text(redirects, var)
            || flist_reads_as_text(env, var),
        Stmt::WriteFile { path, content } => expr_reads_as_text(path, var)
            || expr_reads_as_text(content, var),
        Stmt::Continue | Stmt::Break | Stmt::ReturnNone | Stmt::ExitNone
        | Stmt::Require | Stmt::RawText | Stmt::Label | Stmt::Goto => false,
        Stmt::OtherStmt => true,
    }
}

/// Compatibility alias kept for the sync guard's premise spelling.
pub open spec fn stmt_text_reads(s: SList, var: Name) -> bool {
    stmts_read_as_text(s, var)
}

// ── the element-list rewrite ────────────────────────────────────────────

pub open spec fn lift_elem(e: Expr) -> Option<Expr> {
    match e {
        Expr::Str(s) => match canonical_int(s) {
            Option::Some(v) => Option::Some(Expr::Int(v)),
            Option::None => Option::None,
        },
        _ => Option::None,
    }
}

pub open spec fn lift_items(items: EList) -> Option<EList>
    decreases items,
{
    match items {
        EList::Nil => Option::Some(EList::Nil),
        EList::Cons(h, t) => match lift_elem(*h) {
            Option::Some(h2) => match lift_items(*t) {
                Option::Some(t2) => Option::Some(EList::Cons(Box::new(h2), Box::new(t2))),
                Option::None => Option::None,
            },
            Option::None => Option::None,
        },
    }
}

/// The independent all-canonical predicate the list gate implements.
pub open spec fn lift_items_ok(items: EList) -> bool
    decreases items,
{
    match items {
        EList::Nil => true,
        EList::Cons(h, t) => match *h {
            Expr::Str(s) => (canonical_int(s) is Some) && lift_items_ok(*t),
            _ => false,
        },
    }
}

pub open spec fn lift_items_vals(items: EList) -> EList
    decreases items,
{
    match items {
        EList::Nil => EList::Nil,
        EList::Cons(h, t) => match *h {
            Expr::Str(s) => EList::Cons(
                Box::new(Expr::Int(canonical_value(s))),
                Box::new(lift_items_vals(*t)),
            ),
            _ => EList::Nil,
        },
    }
}

pub open spec fn lift_iter_ok(items: EList, verdict: bool) -> bool {
    verdict && lift_items_ok(items)
}

// ── the recursive lift ──────────────────────────────────────────────────

pub open spec fn lift_elistlist(els: ElistList, typed: Set<Name>) -> ElistList
    decreases els,
{
    // Assign target indices never contain For statements, so the source's
    // lift never rewrites them; modelled identity for fidelity.
    els
}

pub open spec fn lift_stmts(s: SList, typed: Set<Name>) -> (SList, bool)
    decreases s,
{
    match s {
        SList::Nil => (SList::Nil, false),
        SList::Cons(st, rest) => {
            let (st2, c1) = lift_stmt(*st, typed);
            let (rest2, c2) = lift_stmts(*rest, typed);
            (SList::Cons(Box::new(st2), Box::new(rest2)), c1 || c2)
        },
    }
}

pub open spec fn lift_elsifs(els: ElifList, typed: Set<Name>) -> (ElifList, bool)
    decreases els,
{
    match els {
        ElifList::Nil => (ElifList::Nil, false),
        ElifList::Cons(c, b, t) => {
            let (b2, c1) = lift_stmts(*b, typed);
            let (t2, c2) = lift_elsifs(*t, typed);
            (ElifList::Cons(c, Box::new(b2), Box::new(t2)), c1 || c2)
        },
    }
}

pub open spec fn lift_clauses(cls: ClauseList, typed: Set<Name>) -> (ClauseList, bool)
    decreases cls,
{
    match cls {
        ClauseList::Nil => (ClauseList::Nil, false),
        ClauseList::Cons(b, t) => {
            let (b2, c1) = lift_stmts(*b, typed);
            let (t2, c2) = lift_clauses(*t, typed);
            (ClauseList::Cons(Box::new(b2), Box::new(t2)), c1 || c2)
        },
    }
}

pub open spec fn lift_excepts(es: ExceptList, typed: Set<Name>) -> (ExceptList, bool)
    decreases es,
{
    match es {
        ExceptList::Nil => (ExceptList::Nil, false),
        ExceptList::Cons(b, t) => {
            let (b2, c1) = lift_stmts(*b, typed);
            let (t2, c2) = lift_excepts(*t, typed);
            (ExceptList::Cons(Box::new(b2), Box::new(t2)), c1 || c2)
        },
    }
}

pub open spec fn lift_stages(sts: StageList, typed: Set<Name>) -> (StageList, bool)
    decreases sts,
{
    match sts {
        StageList::Nil => (StageList::Nil, false),
        StageList::Cons(s, t) => {
            let (s2, c1) = lift_stmts(*s, typed);
            let (t2, c2) = lift_stages(*t, typed);
            (StageList::Cons(Box::new(s2), Box::new(t2)), c1 || c2)
        },
    }
}

pub open spec fn lift_stmt(st: Stmt, typed: Set<Name>) -> (Stmt, bool)
    decreases st,
{
    match st {
        Stmt::For { var, iter, body } => {
            let (body2, cbody) = lift_stmts(body, typed);
            let (iter2, citer) = if typed.contains(var) && !stmts_read_as_text(body, var) {
                match iter {
                    Expr::Array(items) => match lift_items(items) {
                        Option::Some(new_items) => (Expr::Array(new_items), true),
                        Option::None => (iter, false),
                    },
                    _ => (iter, false),
                }
            } else {
                (iter, false)
            };
            (Stmt::For { var, iter: iter2, body: body2 }, citer || cbody)
        },
        Stmt::ForInit { init, cond, step, body } => {
            let (init2, c1) = lift_stmts(init, typed);
            let (step2, c2) = lift_stmts(step, typed);
            let (body2, c3) = lift_stmts(body, typed);
            (Stmt::ForInit { init: init2, cond, step: step2, body: body2 }, c1 || c2 || c3)
        },
        Stmt::While { cond, body } => {
            let (body2, c1) = lift_stmts(body, typed);
            (Stmt::While { cond, body: body2 }, c1)
        },
        Stmt::DoWhile { body, cond } => {
            let (body2, c1) = lift_stmts(body, typed);
            (Stmt::DoWhile { body: body2, cond }, c1)
        },
        Stmt::If { cond, then, elsifs, else_ } => {
            let (then2, c1) = lift_stmts(then, typed);
            let (elsifs2, c2) = lift_elsifs(elsifs, typed);
            let (else2, c3) = lift_stmts(else_, typed);
            (Stmt::If { cond, then: then2, elsifs: elsifs2, else_: else2 }, c1 || c2 || c3)
        },
        Stmt::Case { discriminant, clauses } => {
            let (clauses2, c1) = lift_clauses(clauses, typed);
            (Stmt::Case { discriminant, clauses: clauses2 }, c1)
        },
        Stmt::Try { body, excepts, else_body, finally_body } => {
            let (body2, c1) = lift_stmts(body, typed);
            let (excepts2, c2) = lift_excepts(excepts, typed);
            let (else2, c3) = lift_stmts(else_body, typed);
            let (finally2, c4) = lift_stmts(finally_body, typed);
            (Stmt::Try { body: body2, excepts: excepts2, else_body: else2, finally_body: finally2 }, c1 || c2 || c3 || c4)
        },
        Stmt::Function { body } => {
            let (body2, c1) = lift_stmts(body, typed);
            (Stmt::Function { body: body2 }, c1)
        },
        Stmt::Block(body) => {
            let (body2, c1) = lift_stmts(body, typed);
            (Stmt::Block(body2), c1)
        },
        Stmt::Subshell(body) => {
            let (body2, c1) = lift_stmts(body, typed);
            (Stmt::Subshell(body2), c1)
        },
        Stmt::Background(body) => {
            let (body2, c1) = lift_stmts(body, typed);
            (Stmt::Background(body2), c1)
        },
        Stmt::Redirect { inner } => {
            let (inner2, c1) = lift_stmts(inner, typed);
            (Stmt::Redirect { inner: inner2 }, c1)
        },
        Stmt::Pipeline { stages } => {
            let (stages2, c1) = lift_stages(stages, typed);
            (Stmt::Pipeline { stages: stages2 }, c1)
        },
        _ => (st, false),
    }
}

pub open spec fn transform_with_types(prog: SList, typed: Set<Name>) -> (SList, bool) {
    if typed.is_empty() {
        (prog, false)
    } else {
        lift_stmts(prog, typed)
    }
}

// ── laws of the list rewrite ────────────────────────────────────────────

pub proof fn lift_items_some_iff_ok(items: EList)
    ensures
        (lift_items(items) is Some) == lift_items_ok(items),
    decreases items,
{
    match items {
        EList::Nil => {}
        EList::Cons(h, t) => {
            match *h {
                Expr::Str(s) => {
                    lift_items_some_iff_ok(*t);
                },
                _ => {},
            }
        },
    }
}

pub proof fn lift_items_values(items: EList)
    ensures
        lift_items(items) is Some ==> lift_items(items) == Option::Some(lift_items_vals(items)),
    decreases items,
{
    match items {
        EList::Nil => {}
        EList::Cons(h, t) => {
            match *h {
                Expr::Str(s) => {
                    lift_items_values(*t);
                },
                _ => {},
            }
        },
    }
}

pub proof fn lift_items_refuses_bad(items: EList)
    requires !lift_items_ok(items),
    ensures lift_items(items) is None,
{
    lift_items_some_iff_ok(items);
}

// ── laws of the For arm and the changed flag ────────────────────────────

pub open spec fn for_eligible(var: Name, iter: Expr, body: SList, typed: Set<Name>) -> bool {
    typed.contains(var) && !stmts_read_as_text(body, var) && match iter {
        Expr::Array(items) => lift_items_ok(items),
        _ => false,
    }
}

pub open spec fn for_new_iter(var: Name, iter: Expr, body: SList, typed: Set<Name>) -> Expr {
    match iter {
        Expr::Array(items) => if for_eligible(var, iter, body, typed) {
            Expr::Array(lift_items_vals(items))
        } else {
            iter
        },
        _ => iter,
    }
}

pub proof fn lift_stmt_for_arm(
    var: Name,
    iter: Expr,
    body: SList,
    typed: Set<Name>,
)
    ensures
        lift_stmt(Stmt::For { var, iter, body }, typed).0 == (Stmt::For {
            var,
            iter: for_new_iter(var, iter, body, typed),
            body: lift_stmts(body, typed).0,
        }),
        lift_stmt(Stmt::For { var, iter, body }, typed).1 == (for_eligible(
            var,
            iter,
            body,
            typed,
        ) || lift_stmts(body, typed).1),
{
    if typed.contains(var) && !stmts_read_as_text(body, var) {
        match iter {
            Expr::Array(items) => {
                lift_items_some_iff_ok(items);
                if lift_items_ok(items) {
                    lift_items_values(items);
                    assert(lift_stmt(Stmt::For { var, iter, body }, typed).0 == (Stmt::For {
                        var,
                        iter: Expr::Array(lift_items_vals(items)),
                        body: lift_stmts(body, typed).0,
                    }));
                    assert(lift_stmt(Stmt::For { var, iter, body }, typed).1);
                } else {
                    assert(lift_items(items) is None);
                    assert(lift_stmt(Stmt::For { var, iter, body }, typed).0 == (Stmt::For {
                        var,
                        iter,
                        body: lift_stmts(body, typed).0,
                    }));
                }
            },
            _ => {
                assert(lift_stmt(Stmt::For { var, iter, body }, typed).0 == (Stmt::For {
                    var,
                    iter,
                    body: lift_stmts(body, typed).0,
                }));
            },
        }
    } else {
        assert(lift_stmt(Stmt::For { var, iter, body }, typed).0 == (Stmt::For {
            var,
            iter,
            body: lift_stmts(body, typed).0,
        }));
    }
}

pub proof fn for_eligible_iff(
    var: Name,
    iter: Expr,
    body: SList,
    typed: Set<Name>,
)
    ensures
        for_eligible(var, iter, body, typed) == (typed.contains(var)
            && !stmts_read_as_text(body, var) && match iter {
            Expr::Array(items) => lift_items_ok(items),
            _ => false,
        }),
{
}

pub proof fn lift_stmt_no_change_unchanged(st: Stmt, typed: Set<Name>)
    requires !lift_stmt(st, typed).1,
    ensures lift_stmt(st, typed).0 == st,
    decreases st,
{
    match st {
        Stmt::For { var, iter, body } => {
            let (body2, cbody) = lift_stmts(body, typed);
            lift_stmt_for_arm(var, iter, body, typed);
            if for_eligible(var, iter, body, typed) {
                assert(lift_stmt(st, typed).1);
                assert(false);
            } else {
                lift_stmts_no_change_unchanged(body, typed);
                assert(lift_stmt(st, typed).0 == (Stmt::For { var, iter, body: body2 }));
            }
        },
        Stmt::ForInit { init, cond, step, body } => {
            lift_stmts_no_change_unchanged(init, typed);
            lift_stmts_no_change_unchanged(step, typed);
            lift_stmts_no_change_unchanged(body, typed);
        },
        Stmt::While { cond, body } => {
            lift_stmts_no_change_unchanged(body, typed);
        },
        Stmt::DoWhile { body, cond } => {
            lift_stmts_no_change_unchanged(body, typed);
        },
        Stmt::If { cond, then, elsifs, else_ } => {
            lift_stmts_no_change_unchanged(then, typed);
            lift_elsifs_no_change_unchanged(elsifs, typed);
            lift_stmts_no_change_unchanged(else_, typed);
        },
        Stmt::Case { discriminant, clauses } => {
            lift_clauses_no_change_unchanged(clauses, typed);
        },
        Stmt::Try { body, excepts, else_body, finally_body } => {
            lift_stmts_no_change_unchanged(body, typed);
            lift_excepts_no_change_unchanged(excepts, typed);
            lift_stmts_no_change_unchanged(else_body, typed);
            lift_stmts_no_change_unchanged(finally_body, typed);
        },
        Stmt::Function { body } => {
            lift_stmts_no_change_unchanged(body, typed);
        },
        Stmt::Block(body) => {
            lift_stmts_no_change_unchanged(body, typed);
        },
        Stmt::Subshell(body) => {
            lift_stmts_no_change_unchanged(body, typed);
        },
        Stmt::Background(body) => {
            lift_stmts_no_change_unchanged(body, typed);
        },
        Stmt::Redirect { inner } => {
            lift_stmts_no_change_unchanged(inner, typed);
        },
        Stmt::Pipeline { stages } => {
            lift_stages_no_change_unchanged(stages, typed);
        },
        _ => {},
    }
}

pub proof fn lift_stmts_no_change_unchanged(s: SList, typed: Set<Name>)
    requires !lift_stmts(s, typed).1,
    ensures lift_stmts(s, typed).0 == s,
    decreases s,
{
    match s {
        SList::Nil => {}
        SList::Cons(st, rest) => {
            lift_stmt_no_change_unchanged(*st, typed);
            lift_stmts_no_change_unchanged(*rest, typed);
        },
    }
}

pub proof fn lift_elsifs_no_change_unchanged(els: ElifList, typed: Set<Name>)
    requires !lift_elsifs(els, typed).1,
    ensures lift_elsifs(els, typed).0 == els,
    decreases els,
{
    match els {
        ElifList::Nil => {}
        ElifList::Cons(c, b, t) => {
            lift_stmts_no_change_unchanged(*b, typed);
            lift_elsifs_no_change_unchanged(*t, typed);
        },
    }
}

pub proof fn lift_clauses_no_change_unchanged(cls: ClauseList, typed: Set<Name>)
    requires !lift_clauses(cls, typed).1,
    ensures lift_clauses(cls, typed).0 == cls,
    decreases cls,
{
    match cls {
        ClauseList::Nil => {}
        ClauseList::Cons(b, t) => {
            lift_stmts_no_change_unchanged(*b, typed);
            lift_clauses_no_change_unchanged(*t, typed);
        },
    }
}

pub proof fn lift_excepts_no_change_unchanged(es: ExceptList, typed: Set<Name>)
    requires !lift_excepts(es, typed).1,
    ensures lift_excepts(es, typed).0 == es,
    decreases es,
{
    match es {
        ExceptList::Nil => {}
        ExceptList::Cons(b, t) => {
            lift_stmts_no_change_unchanged(*b, typed);
            lift_excepts_no_change_unchanged(*t, typed);
        },
    }
}

pub proof fn lift_stages_no_change_unchanged(sts: StageList, typed: Set<Name>)
    requires !lift_stages(sts, typed).1,
    ensures lift_stages(sts, typed).0 == sts,
    decreases sts,
{
    match sts {
        StageList::Nil => {}
        StageList::Cons(s, t) => {
            lift_stmts_no_change_unchanged(*s, typed);
            lift_stages_no_change_unchanged(*t, typed);
        },
    }
}

pub proof fn lift_changes_set_changed(s: SList, typed: Set<Name>)
    requires lift_stmts(s, typed).0 != s,
    ensures lift_stmts(s, typed).1,
{
    if !lift_stmts(s, typed).1 {
        lift_stmts_no_change_unchanged(s, typed);
    }
}

pub proof fn transform_empty_noop(prog: SList)
    ensures transform_with_types(prog, Set::empty()) == (prog, false),
{
}

// ── per-arm guard obligations (the real walker coverage) ────────────────

pub proof fn guard_arith_is_numeric(a: ArithCode, var: Name)
    ensures !expr_reads_as_text(Expr::Arith(a), var),
{
}

pub proof fn guard_literal_arms(var: Name)
    ensures
        !expr_reads_as_text(Expr::Int(7), var),
        !expr_reads_as_text(Expr::BoolConst, var),
        !expr_reads_as_text(Expr::JsonConst, var),
        !expr_reads_as_text(Expr::RawExprConst, var),
        !expr_reads_as_text(Expr::RegexConst, var),
        !expr_reads_as_text(Expr::RangeConst, var),
{
}

pub proof fn guard_str_mentions(s: Bytes, var: Name)
    ensures expr_reads_as_text(Expr::Str(s), var) == mentions_var(s, var),
{
}

pub proof fn guard_var_ident_arms(n: Name, var: Name)
    ensures
        expr_reads_as_text(Expr::Var(n), var) == (n == var),
        expr_reads_as_text(Expr::Ident(n), var) == (n == var),
{
}

pub proof fn guard_index_walks_base_and_key(base: Name, key: Expr, var: Name)
    ensures
        expr_reads_as_text(Expr::Index { var: base, key: Box::new(key) }, var) == (base == var
            || expr_reads_as_text(key, var)),
{
}

pub proof fn guard_binop_walks_lhs_rhs(lhs: Expr, rhs: Expr, var: Name)
    ensures
        expr_reads_as_text(Expr::BinOp { lhs: Box::new(lhs), rhs: Box::new(rhs) }, var) == (
        expr_reads_as_text(lhs, var) || expr_reads_as_text(rhs, var)),
{
}

pub proof fn guard_definedor_walks_both(expr: Expr, default: Expr, var: Name)
    ensures
        expr_reads_as_text(Expr::DefinedOr { expr: Box::new(expr), default: Box::new(default) }, var)
            == (expr_reads_as_text(expr, var) || expr_reads_as_text(default, var)),
{
}

pub proof fn guard_call_array_walk_args(args: EList, var: Name)
    ensures
        expr_reads_as_text(Expr::Call { args }, var) == elist_reads_as_text(args, var),
        expr_reads_as_text(Expr::Array(args), var) == elist_reads_as_text(args, var),
{
}

pub proof fn guard_methodcall_walks_obj_args(obj: Expr, args: EList, var: Name)
    ensures
        expr_reads_as_text(Expr::MethodCall { obj: Box::new(obj), args }, var) == (
        expr_reads_as_text(obj, var) || elist_reads_as_text(args, var)),
{
}

pub proof fn guard_ternary_walks_all(cond: Expr, then: Expr, else_: Expr, var: Name)
    ensures
        expr_reads_as_text(
            Expr::Ternary { cond: Box::new(cond), then: Box::new(then), else_: Box::new(else_) },
            var,
        ) == (expr_reads_as_text(cond, var) || expr_reads_as_text(then, var)
            || expr_reads_as_text(else_, var)),
{
}

pub proof fn guard_interpolate_walks_parts(parts: PList, var: Name)
    ensures expr_reads_as_text(Expr::Interpolate(parts), var) == plist_reads_as_text(parts, var),
{
}

pub proof fn guard_capture_splice_walk_child(expr: Expr, var: Name)
    ensures
        expr_reads_as_text(Expr::Capture { expr: Box::new(expr) }, var) == expr_reads_as_text(
            expr,
            var,
        ),
        expr_reads_as_text(Expr::Splice(Box::new(expr)), var) == expr_reads_as_text(expr, var),
{
}

pub proof fn guard_object_walks_keys_values(fields: FList, var: Name)
    ensures expr_reads_as_text(Expr::Object(fields), var) == flist_reads_as_text(fields, var),
{
}

pub proof fn guard_arrow_lambda_walk_bodies(body: SList, var: Name)
    ensures
        expr_reads_as_text(Expr::Arrow(body), var) == stmts_read_as_text(body, var),
        expr_reads_as_text(Expr::Lambda { body }, var) == stmts_read_as_text(body, var),
{
}

pub proof fn guard_arraycomp_walks_bind_parts(
    bind: Name,
    iter: Expr,
    elem: Expr,
    cond: OptExpr,
    var: Name,
)
    ensures
        expr_reads_as_text(
            Expr::ArrayComp {
                var: bind,
                iter: Box::new(iter),
                elem: Box::new(elem),
                cond,
            },
            var,
        ) == (bind == var || expr_reads_as_text(iter, var) || expr_reads_as_text(elem, var)
            || opt_reads_as_text(cond, var)),
{
}

pub proof fn guard_ext_other_refuse(var: Name)
    ensures
        expr_reads_as_text(Expr::ExtExpr, var),
        expr_reads_as_text(Expr::OtherExpr, var),
        stmt_reads_as_text(Stmt::ExtStmt, var),
        stmt_reads_as_text(Stmt::OtherStmt, var),
{
}

pub proof fn guard_unit_statements_are_silent(var: Name)
    ensures
        !stmt_reads_as_text(Stmt::Continue, var),
        !stmt_reads_as_text(Stmt::Break, var),
        !stmt_reads_as_text(Stmt::ReturnNone, var),
        !stmt_reads_as_text(Stmt::ExitNone, var),
        !stmt_reads_as_text(Stmt::Require, var),
        !stmt_reads_as_text(Stmt::RawText, var),
        !stmt_reads_as_text(Stmt::Label, var),
        !stmt_reads_as_text(Stmt::Goto, var),
{
}

pub proof fn guard_output_assign_walk_arms(
    value: Expr,
    targets: ElistList,
    rhs: Expr,
    var: Name,
)
    ensures
        stmt_reads_as_text(Stmt::Output { value }, var) == expr_reads_as_text(value, var),
        stmt_reads_as_text(Stmt::Assign { targets, rhs }, var) == (
        elistlist_reads_as_text(targets, var) || expr_reads_as_text(rhs, var)),
{
}

pub proof fn guard_declare_array_walk_arms(
    init: OptExpr,
    elements: EList,
    var: Name,
)
    ensures
        stmt_reads_as_text(Stmt::Declare { init }, var) == opt_reads_as_text(init, var),
        stmt_reads_as_text(Stmt::DeclareArray { elements }, var) == elist_reads_as_text(
            elements,
            var,
        ),
{
}

pub proof fn guard_diagnostic_expr_arms(
    expr: Expr,
    var: Name,
)
    ensures
        stmt_reads_as_text(Stmt::Expr(expr), var) == expr_reads_as_text(expr, var),
        stmt_reads_as_text(Stmt::ReturnSome { expr }, var) == expr_reads_as_text(expr, var),
        stmt_reads_as_text(Stmt::ExitSome { expr }, var) == expr_reads_as_text(expr, var),
        stmt_reads_as_text(Stmt::SetChildError { expr }, var) == expr_reads_as_text(expr, var),
        stmt_reads_as_text(Stmt::Die { expr }, var) == expr_reads_as_text(expr, var),
        stmt_reads_as_text(Stmt::Warn { expr }, var) == expr_reads_as_text(expr, var),
{
}

pub proof fn guard_if_walks_all_arms(
    cond: Expr,
    then: SList,
    elsifs: ElifList,
    else_: SList,
    var: Name,
)
    ensures
        stmt_reads_as_text(Stmt::If { cond, then, elsifs, else_ }, var) == (
        expr_reads_as_text(cond, var) || stmts_read_as_text(then, var)
            || eliflist_reads_as_text(elsifs, var) || stmts_read_as_text(else_, var)),
{
}

pub proof fn guard_for_walks_bound_var_iter_body(
    v: Name,
    iter: Expr,
    body: SList,
    var: Name,
)
    ensures
        stmt_reads_as_text(Stmt::For { var: v, iter, body }, var) == (v == var
            || expr_reads_as_text(iter, var) || stmts_read_as_text(body, var)),
{
}

pub proof fn guard_loop_walks_parts(
    init: SList,
    cond: Expr,
    step: SList,
    body: SList,
    body2: SList,
    cond2: Expr,
    var: Name,
)
    ensures
        stmt_reads_as_text(Stmt::ForInit { init, cond, step, body }, var) == (
        expr_reads_as_text(cond, var) || stmts_read_as_text(init, var)
            || stmts_read_as_text(step, var) || stmts_read_as_text(body, var)),
        stmt_reads_as_text(Stmt::While { cond, body }, var) == (expr_reads_as_text(cond, var)
            || stmts_read_as_text(body, var)),
        stmt_reads_as_text(Stmt::DoWhile { body: body2, cond: cond2 }, var) == (
        stmts_read_as_text(body2, var) || expr_reads_as_text(cond2, var)),
{
}

pub proof fn guard_case_try_walk_arms(
    discriminant: Expr,
    clauses: ClauseList,
    body: SList,
    excepts: ExceptList,
    else_body: SList,
    finally_body: SList,
    var: Name,
)
    ensures
        stmt_reads_as_text(Stmt::Case { discriminant, clauses }, var) == (
        expr_reads_as_text(discriminant, var) || clauselist_reads_as_text(clauses, var)),
        stmt_reads_as_text(
            Stmt::Try { body, excepts, else_body, finally_body },
            var,
        ) == (stmts_read_as_text(body, var) || exceptlist_reads_as_text(excepts, var)
            || stmts_read_as_text(else_body, var) || stmts_read_as_text(finally_body, var)),
{
}

pub proof fn guard_body_walkers(
    body: SList,
    inner: SList,
    stages: StageList,
    var: Name,
)
    ensures
        stmt_reads_as_text(Stmt::Function { body }, var) == stmts_read_as_text(body, var),
        stmt_reads_as_text(Stmt::Block(body), var) == stmts_read_as_text(body, var),
        stmt_reads_as_text(Stmt::Subshell(body), var) == stmts_read_as_text(body, var),
        stmt_reads_as_text(Stmt::Background(body), var) == stmts_read_as_text(body, var),
        stmt_reads_as_text(Stmt::Redirect { inner }, var) == stmts_read_as_text(inner, var),
        stmt_reads_as_text(Stmt::Pipeline { stages }, var) == stagelist_reads_as_text(
            stages,
            var,
        ),
{
}

pub proof fn guard_exec_writefile_walk_arms(
    cmd: Expr,
    args: EList,
    redirects: EList,
    env: FList,
    path: Expr,
    content: Expr,
    var: Name,
)
    ensures
        stmt_reads_as_text(Stmt::Exec { cmd, args, redirects, env }, var) == (
        expr_reads_as_text(cmd, var) || elist_reads_as_text(args, var)
            || elist_reads_as_text(redirects, var) || flist_reads_as_text(env, var)),
        stmt_reads_as_text(Stmt::WriteFile { path, content }, var) == (
        expr_reads_as_text(path, var) || expr_reads_as_text(content, var)),
{
}

// ── lift traversal arm obligations ──────────────────────────────────────

pub proof fn lift_assign_targets_unchanged(els: ElistList, typed: Set<Name>)
    ensures lift_elistlist(els, typed) == els,
{
}

pub proof fn lift_non_for_leaf_unchanged(st: Stmt, typed: Set<Name>)
    requires match st {
        Stmt::Output { .. } | Stmt::WriteFile { .. } | Stmt::Assign { .. } | Stmt::Declare { .. }
        | Stmt::DeclareArray { .. } | Stmt::Continue | Stmt::Break | Stmt::Die { .. }
        | Stmt::Warn { .. } | Stmt::Exec { .. } | Stmt::ReturnNone | Stmt::ReturnSome { .. }
        | Stmt::ExitNone | Stmt::ExitSome { .. } | Stmt::SetChildError { .. } | Stmt::Require
        | Stmt::RawText | Stmt::Label | Stmt::Goto | Stmt::Expr(_) | Stmt::ExtStmt
        | Stmt::OtherStmt => true,
        _ => false,
    },
    ensures lift_stmt(st, typed) == (st, false),
{
}

pub proof fn lift_if_forinit_arms(
    cond: Expr,
    then: SList,
    elsifs: ElifList,
    else_: SList,
    init: SList,
    step: SList,
    body: SList,
    typed: Set<Name>,
)
    ensures
        lift_stmt(Stmt::If { cond, then, elsifs, else_ }, typed).0 == (Stmt::If {
            cond,
            then: lift_stmts(then, typed).0,
            elsifs: lift_elsifs(elsifs, typed).0,
            else_: lift_stmts(else_, typed).0,
        }),
        lift_stmt(Stmt::If { cond, then, elsifs, else_ }, typed).1 == (
        lift_stmts(then, typed).1 || lift_elsifs(elsifs, typed).1
            || lift_stmts(else_, typed).1),
        lift_stmt(Stmt::ForInit { init, cond, step, body }, typed).0 == (Stmt::ForInit {
            init: lift_stmts(init, typed).0,
            cond,
            step: lift_stmts(step, typed).0,
            body: lift_stmts(body, typed).0,
        }),
        lift_stmt(Stmt::ForInit { init, cond, step, body }, typed).1 == (
        lift_stmts(init, typed).1 || lift_stmts(step, typed).1 || lift_stmts(body, typed).1),
{
}

pub proof fn lift_loop_body_arms(
    body: SList,
    cond: Expr,
    typed: Set<Name>,
)
    ensures
        lift_stmt(Stmt::While { cond, body }, typed) == (
        Stmt::While { cond, body: lift_stmts(body, typed).0 },
        lift_stmts(body, typed).1,
        ),
        lift_stmt(Stmt::DoWhile { body, cond }, typed) == (
        Stmt::DoWhile { body: lift_stmts(body, typed).0, cond },
        lift_stmts(body, typed).1,
        ),
        lift_stmt(Stmt::Block(body), typed) == (Stmt::Block(lift_stmts(body, typed).0), lift_stmts(body, typed).1),
        lift_stmt(Stmt::Subshell(body), typed) == (Stmt::Subshell(lift_stmts(body, typed).0), lift_stmts(body, typed).1),
        lift_stmt(Stmt::Background(body), typed) == (Stmt::Background(lift_stmts(body, typed).0), lift_stmts(body, typed).1),
        lift_stmt(Stmt::Function { body }, typed) == (Stmt::Function { body: lift_stmts(body, typed).0 }, lift_stmts(body, typed).1),
        lift_stmt(Stmt::Redirect { inner: body }, typed) == (Stmt::Redirect { inner: lift_stmts(body, typed).0 }, lift_stmts(body, typed).1),
{
}

pub proof fn lift_case_try_pipeline_arms(
    discriminant: Expr,
    clauses: ClauseList,
    body: SList,
    excepts: ExceptList,
    else_body: SList,
    finally_body: SList,
    stages: StageList,
    typed: Set<Name>,
)
    ensures
        lift_stmt(Stmt::Case { discriminant, clauses }, typed) == (
        Stmt::Case { discriminant, clauses: lift_clauses(clauses, typed).0 },
        lift_clauses(clauses, typed).1,
        ),
        lift_stmt(
            Stmt::Try { body, excepts, else_body, finally_body },
            typed,
        ) == (
        Stmt::Try {
            body: lift_stmts(body, typed).0,
            excepts: lift_excepts(excepts, typed).0,
            else_body: lift_stmts(else_body, typed).0,
            finally_body: lift_stmts(finally_body, typed).0,
        },
        lift_stmts(body, typed).1 || lift_excepts(excepts, typed).1
            || lift_stmts(else_body, typed).1 || lift_stmts(finally_body, typed).1,
        ),
        lift_stmt(Stmt::Pipeline { stages }, typed) == (
        Stmt::Pipeline { stages: lift_stages(stages, typed).0 },
        lift_stages(stages, typed).1,
        ),
{
}

pub proof fn lift_does_not_enter_expr_closures(
    x: Expr,
    typed: Set<Name>,
)
    ensures
        lift_stmt(Stmt::Assign { targets: ElistList::Nil, rhs: x }, typed) == (
        Stmt::Assign { targets: ElistList::Nil, rhs: x },
        false,
        ),
        lift_stmt(Stmt::Output { value: x }, typed) == (Stmt::Output { value: x }, false),
{
}

// ── the real-AST semantic evaluation ────────────────────────────────────

pub enum Val {
    Text(Bytes),
    Int(int),
}

pub struct RV {
    pub num: Option<int>,
    pub txt: Bytes,
}

pub open spec fn rv(num: Option<int>, txt: Bytes) -> RV {
    RV { num, txt }
}

pub uninterp spec fn render(k: int) -> Bytes;

pub open spec fn other_value() -> RV {
    rv(Option::None, render(0))
}

pub open spec fn binding_num(b: Val) -> Option<int> {
    match b {
        Val::Text(s) => canonical_int(s),
        Val::Int(k) => Option::Some(k),
    }
}

pub open spec fn binding_txt(b: Val) -> Bytes {
    match b {
        Val::Text(s) => s,
        Val::Int(k) => render(k),
    }
}

pub open spec fn binding_rv(b: Val) -> RV {
    rv(binding_num(b), binding_txt(b))
}

pub open spec fn arith_env(var: Name, b: Val) -> Map<Name, int> {
    match b {
        Val::Text(s) => match canonical_int(s) {
            Option::Some(v) => Map::empty().insert(var, v),
            Option::None => Map::empty(),
        },
        Val::Int(k) => Map::empty().insert(var, k),
    }
}

pub uninterp spec fn arith_eval(a: ArithCode, env: Map<Name, int>) -> int;

pub open spec fn eval_expr(e: Expr, var: Name, b: Val) -> RV
    decreases e,
{
    match e {
        Expr::Int(v) => rv(Option::Some(v), render(v)),
        Expr::Str(s) => if mentions_var(s, var) {
            binding_rv(b)
        } else {
            rv(canonical_int(s), s)
        },
        Expr::Var(n) => if n == var {
            binding_rv(b)
        } else {
            other_value()
        },
        Expr::Ident(n) => if n == var {
            binding_rv(b)
        } else {
            other_value()
        },
        Expr::Index { var: base, key } => {
            let _ = eval_expr(*key, var, b);
            if base == var {
                binding_rv(b)
            } else {
                other_value()
            }
        },
        Expr::Arith(a) => {
            let n = arith_eval(a, arith_env(var, b));
            rv(Option::Some(n), render(n))
        },
        Expr::BinOp { lhs, rhs } => {
            let _ = eval_expr(*lhs, var, b);
            let _ = eval_expr(*rhs, var, b);
            other_value()
        },
        Expr::DefinedOr { expr, default } => {
            let _ = eval_expr(*expr, var, b);
            let _ = eval_expr(*default, var, b);
            other_value()
        },
        Expr::Call { args } => {
            let _ = eval_elist(args, var, b);
            other_value()
        },
        Expr::Array(args) => {
            let _ = eval_elist(args, var, b);
            other_value()
        },
        Expr::MethodCall { obj, args } => {
            let _ = eval_expr(*obj, var, b);
            let _ = eval_elist(args, var, b);
            other_value()
        },
        Expr::Ternary { cond, then, else_ } => {
            let _ = eval_expr(*cond, var, b);
            let _ = eval_expr(*then, var, b);
            let _ = eval_expr(*else_, var, b);
            other_value()
        },
        Expr::Interpolate(parts) => {
            if plist_reads_as_text(parts, var) {
                binding_rv(b)
            } else {
                let _ = eval_plist(parts, var, b);
                other_value()
            }
        },
        Expr::Capture { expr } => {
            let _ = eval_expr(*expr, var, b);
            other_value()
        },
        Expr::Splice(x) => {
            let _ = eval_expr(*x, var, b);
            other_value()
        },
        Expr::Object(fields) => {
            if flist_reads_as_text(fields, var) {
                binding_rv(b)
            } else {
                let _ = eval_flist(fields, var, b);
                other_value()
            }
        },
        Expr::Arrow(body) => eval_stmts(body, var, b),
        Expr::Lambda { body } => eval_stmts(body, var, b),
        Expr::ArrayComp { var: bind, iter, elem, cond } => {
            let _ = eval_expr(*iter, var, b);
            let _ = eval_expr(*elem, var, b);
            let _ = eval_opt(cond, var, b);
            if bind == var {
                binding_rv(b)
            } else {
                other_value()
            }
        },
        Expr::BoolConst | Expr::JsonConst | Expr::RawExprConst | Expr::RegexConst
        | Expr::RangeConst => other_value(),
        Expr::ExtExpr | Expr::OtherExpr => other_value(),
    }
}

pub open spec fn eval_elist(el: EList, var: Name, b: Val) -> RV
    decreases el,
{
    match el {
        EList::Nil => other_value(),
        EList::Cons(h, t) => {
            let _ = eval_expr(*h, var, b);
            eval_elist(*t, var, b)
        },
    }
}

pub open spec fn eval_part(p: Part, var: Name, b: Val) -> RV
    decreases p,
{
    match p {
        Part::Lit(t) => if mentions_var(t, var) {
            binding_rv(b)
        } else {
            rv(canonical_int(t), t)
        },
        Part::Expr(x) => eval_expr(*x, var, b),
    }
}

pub open spec fn eval_plist(pl: PList, var: Name, b: Val) -> RV
    decreases pl,
{
    match pl {
        PList::Nil => other_value(),
        PList::Cons(h, t) => {
            let _ = eval_part(*h, var, b);
            eval_plist(*t, var, b)
        },
    }
}

pub open spec fn eval_flist(fl: FList, var: Name, b: Val) -> RV
    decreases fl,
{
    match fl {
        FList::Nil => other_value(),
        FList::Cons(k, v, t) => {
            let _ = eval_expr(*v, var, b);
            eval_flist(*t, var, b)
        },
    }
}

pub open spec fn eval_opt(o: OptExpr, var: Name, b: Val) -> RV
    decreases o,
{
    match o {
        OptExpr::None => other_value(),
        OptExpr::Some(e) => eval_expr(*e, var, b),
    }
}

pub open spec fn eval_elistlist(els: ElistList, var: Name, b: Val) -> RV
    decreases els,
{
    match els {
        ElistList::Nil => other_value(),
        ElistList::Cons(el, t) => {
            let _ = eval_elist(*el, var, b);
            eval_elistlist(*t, var, b)
        },
    }
}

pub open spec fn eval_elsifs(els: ElifList, var: Name, b: Val) -> RV
    decreases els,
{
    match els {
        ElifList::Nil => other_value(),
        ElifList::Cons(c, body, t) => {
            let _ = eval_expr(*c, var, b);
            let _ = eval_stmts(*body, var, b);
            eval_elsifs(*t, var, b)
        },
    }
}

pub open spec fn eval_clauses(cls: ClauseList, var: Name, b: Val) -> RV
    decreases cls,
{
    match cls {
        ClauseList::Nil => other_value(),
        ClauseList::Cons(body, t) => {
            let _ = eval_stmts(*body, var, b);
            eval_clauses(*t, var, b)
        },
    }
}

pub open spec fn eval_excepts(es: ExceptList, var: Name, b: Val) -> RV
    decreases es,
{
    match es {
        ExceptList::Nil => other_value(),
        ExceptList::Cons(body, t) => {
            let _ = eval_stmts(*body, var, b);
            eval_excepts(*t, var, b)
        },
    }
}

pub open spec fn eval_stages(sts: StageList, var: Name, b: Val) -> RV
    decreases sts,
{
    match sts {
        StageList::Nil => other_value(),
        StageList::Cons(s, t) => {
            let _ = eval_stmts(*s, var, b);
            eval_stages(*t, var, b)
        },
    }
}

pub open spec fn eval_stmts(s: SList, var: Name, b: Val) -> RV
    decreases s,
{
    match s {
        SList::Nil => other_value(),
        SList::Cons(st, rest) => {
            let _ = eval_stmt(*st, var, b);
            eval_stmts(*rest, var, b)
        },
    }
}

pub open spec fn eval_stmt(st: Stmt, var: Name, b: Val) -> RV
    decreases st,
{
    match st {
        Stmt::Output { value } => eval_expr(value, var, b),
        Stmt::WriteFile { path, content } => {
            let _ = eval_expr(path, var, b);
            let _ = eval_expr(content, var, b);
            other_value()
        },
        Stmt::Assign { targets, rhs } => {
            let _ = eval_elistlist(targets, var, b);
            let r = eval_expr(rhs, var, b);
            r
        },
        Stmt::Declare { init } => eval_opt(init, var, b),
        Stmt::DeclareArray { elements } => {
            let _ = eval_elist(elements, var, b);
            other_value()
        },
        Stmt::If { cond, then, elsifs, else_ } => {
            let _ = eval_expr(cond, var, b);
            let _ = eval_stmts(then, var, b);
            let _ = eval_elsifs(elsifs, var, b);
            let _ = eval_stmts(else_, var, b);
            other_value()
        },
        Stmt::Try { body, excepts, else_body, finally_body } => {
            let _ = eval_stmts(body, var, b);
            let _ = eval_excepts(excepts, var, b);
            let _ = eval_stmts(else_body, var, b);
            let _ = eval_stmts(finally_body, var, b);
            other_value()
        },
        Stmt::For { var: v, iter, body } => {
            let _ = eval_expr(iter, var, b);
            let r = eval_stmts(body, var, b);
            if v == var {
                binding_rv(b)
            } else {
                r
            }
        },
        Stmt::ForInit { init, cond, step, body } => {
            let _ = eval_expr(cond, var, b);
            let _ = eval_stmts(init, var, b);
            let _ = eval_stmts(step, var, b);
            let r = eval_stmts(body, var, b);
            r
        },
        Stmt::While { cond, body } => {
            let _ = eval_expr(cond, var, b);
            let r = eval_stmts(body, var, b);
            r
        },
        Stmt::DoWhile { body, cond } => {
            let _ = eval_stmts(body, var, b);
            let _ = eval_expr(cond, var, b);
            other_value()
        },
        Stmt::Die { expr } | Stmt::Warn { expr } | Stmt::Expr(expr)
        | Stmt::ReturnSome { expr } | Stmt::ExitSome { expr }
        | Stmt::SetChildError { expr } => eval_expr(expr, var, b),
        Stmt::Exec { cmd, args, redirects, env } => {
            let _ = eval_expr(cmd, var, b);
            let _ = eval_elist(args, var, b);
            let _ = eval_elist(redirects, var, b);
            let _ = eval_flist(env, var, b);
            other_value()
        },
        Stmt::Pipeline { stages } => {
            let _ = eval_stages(stages, var, b);
            other_value()
        },
        Stmt::Case { discriminant, clauses } => {
            let _ = eval_expr(discriminant, var, b);
            let _ = eval_clauses(clauses, var, b);
            other_value()
        },
        Stmt::Redirect { inner } => eval_stmts(inner, var, b),
        Stmt::Function { body } => eval_stmts(body, var, b),
        Stmt::Subshell(body) => eval_stmts(body, var, b),
        Stmt::Background(body) => eval_stmts(body, var, b),
        Stmt::Block(body) => eval_stmts(body, var, b),
        Stmt::Continue | Stmt::Break | Stmt::ReturnNone | Stmt::ExitNone | Stmt::Require
        | Stmt::RawText | Stmt::Label | Stmt::Goto | Stmt::ExtStmt | Stmt::OtherStmt => {
            other_value()
        },
    }
}

// ── semantic agreement laws ─────────────────────────────────────────────

pub proof fn eval_elist_agrees(el: EList, var: Name, s: Bytes, k: int)
    requires
        canonical_int(s) == Option::Some(k),
        !elist_reads_as_text(el, var),
    ensures
        eval_elist(el, var, Val::Text(s)) == eval_elist(el, var, Val::Int(k)),
    decreases el,
{
    match el {
        EList::Nil => {}
        EList::Cons(h, t) => {
            eval_agrees(*h, var, s, k);
            eval_elist_agrees(*t, var, s, k);
        },
    }
}

pub proof fn part_agrees(p: Part, var: Name, s: Bytes, k: int)
    requires
        canonical_int(s) == Option::Some(k),
        !part_reads_as_text(p, var),
    ensures
        eval_part(p, var, Val::Text(s)) == eval_part(p, var, Val::Int(k)),
    decreases p,
{
    match p {
        Part::Lit(t) => {
            assert(!mentions_var(t, var));
        },
        Part::Expr(x) => {
            eval_agrees(*x, var, s, k);
        },
    }
}

pub proof fn eval_plist_agrees(pl: PList, var: Name, s: Bytes, k: int)
    requires
        canonical_int(s) == Option::Some(k),
        !plist_reads_as_text(pl, var),
    ensures
        eval_plist(pl, var, Val::Text(s)) == eval_plist(pl, var, Val::Int(k)),
    decreases pl,
{
    match pl {
        PList::Nil => {}
        PList::Cons(h, t) => {
            part_agrees(*h, var, s, k);
            eval_plist_agrees(*t, var, s, k);
        },
    }
}

pub proof fn eval_flist_agrees(fl: FList, var: Name, s: Bytes, k: int)
    requires
        canonical_int(s) == Option::Some(k),
        !flist_reads_as_text(fl, var),
    ensures
        eval_flist(fl, var, Val::Text(s)) == eval_flist(fl, var, Val::Int(k)),
    decreases fl,
{
    match fl {
        FList::Nil => {}
        FList::Cons(key, v, t) => {
            assert(!mentions_var(*key, var));
            eval_agrees(*v, var, s, k);
            eval_flist_agrees(*t, var, s, k);
        },
    }
}

pub proof fn eval_opt_agrees(o: OptExpr, var: Name, s: Bytes, k: int)
    requires
        canonical_int(s) == Option::Some(k),
        !opt_reads_as_text(o, var),
    ensures
        eval_opt(o, var, Val::Text(s)) == eval_opt(o, var, Val::Int(k)),
    decreases o,
{
    match o {
        OptExpr::None => {}
        OptExpr::Some(e) => eval_agrees(*e, var, s, k),
    }
}

pub proof fn eval_elistlist_agrees(els: ElistList, var: Name, s: Bytes, k: int)
    requires
        canonical_int(s) == Option::Some(k),
        !elistlist_reads_as_text(els, var),
    ensures
        eval_elistlist(els, var, Val::Text(s)) == eval_elistlist(els, var, Val::Int(k)),
    decreases els,
{
    match els {
        ElistList::Nil => {}
        ElistList::Cons(el, t) => {
            eval_elist_agrees(*el, var, s, k);
            eval_elistlist_agrees(*t, var, s, k);
        },
    }
}

pub proof fn eval_elsifs_agrees(els: ElifList, var: Name, s: Bytes, k: int)
    requires
        canonical_int(s) == Option::Some(k),
        !eliflist_reads_as_text(els, var),
    ensures
        eval_elsifs(els, var, Val::Text(s)) == eval_elsifs(els, var, Val::Int(k)),
    decreases els,
{
    match els {
        ElifList::Cons(c, body, t) => {
            eval_agrees(*c, var, s, k);
            stmt_agrees(*body, var, s, k);
            eval_elsifs_agrees(*t, var, s, k);
        },
        ElifList::Nil => {}
    }
}

pub proof fn eval_clauses_agrees(cls: ClauseList, var: Name, s: Bytes, k: int)
    requires
        canonical_int(s) == Option::Some(k),
        !clauselist_reads_as_text(cls, var),
    ensures
        eval_clauses(cls, var, Val::Text(s)) == eval_clauses(cls, var, Val::Int(k)),
    decreases cls,
{
    match cls {
        ClauseList::Cons(body, t) => {
            stmt_agrees(*body, var, s, k);
            eval_clauses_agrees(*t, var, s, k);
        },
        ClauseList::Nil => {}
    }
}

pub proof fn eval_excepts_agrees(es: ExceptList, var: Name, s: Bytes, k: int)
    requires
        canonical_int(s) == Option::Some(k),
        !exceptlist_reads_as_text(es, var),
    ensures
        eval_excepts(es, var, Val::Text(s)) == eval_excepts(es, var, Val::Int(k)),
    decreases es,
{
    match es {
        ExceptList::Cons(body, t) => {
            stmt_agrees(*body, var, s, k);
            eval_excepts_agrees(*t, var, s, k);
        },
        ExceptList::Nil => {}
    }
}

pub proof fn eval_stages_agrees(sts: StageList, var: Name, s: Bytes, k: int)
    requires
        canonical_int(s) == Option::Some(k),
        !stagelist_reads_as_text(sts, var),
    ensures
        eval_stages(sts, var, Val::Text(s)) == eval_stages(sts, var, Val::Int(k)),
    decreases sts,
{
    match sts {
        StageList::Cons(st, t) => {
            stmt_agrees(*st, var, s, k);
            eval_stages_agrees(*t, var, s, k);
        },
        StageList::Nil => {}
    }
}

pub proof fn eval_agrees(e: Expr, var: Name, s: Bytes, k: int)
    requires
        canonical_int(s) == Option::Some(k),
        !expr_reads_as_text(e, var),
    ensures
        eval_expr(e, var, Val::Text(s)) == eval_expr(e, var, Val::Int(k)),
    decreases e,
{
    match e {
        Expr::Int(_) => {}
        Expr::Str(t) => {
            assert(!mentions_var(t, var));
        },
        Expr::Var(n) => {
            assert(n != var);
        },
        Expr::Ident(n) => {
            assert(n != var);
        },
        Expr::Index { var: base, key } => {
            assert(base != var);
            eval_agrees(*key, var, s, k);
        },
        Expr::Arith(a) => {
            assert(arith_env(var, Val::Text(s)) == arith_env(var, Val::Int(k)));
        },
        Expr::BinOp { lhs, rhs } => {
            eval_agrees(*lhs, var, s, k);
            eval_agrees(*rhs, var, s, k);
        },
        Expr::DefinedOr { expr, default } => {
            eval_agrees(*expr, var, s, k);
            eval_agrees(*default, var, s, k);
        },
        Expr::Call { args } => {
            eval_elist_agrees(args, var, s, k);
        },
        Expr::Array(args) => {
            eval_elist_agrees(args, var, s, k);
        },
        Expr::MethodCall { obj, args } => {
            eval_agrees(*obj, var, s, k);
            eval_elist_agrees(args, var, s, k);
        },
        Expr::Ternary { cond, then, else_ } => {
            eval_agrees(*cond, var, s, k);
            eval_agrees(*then, var, s, k);
            eval_agrees(*else_, var, s, k);
        },
        Expr::Interpolate(parts) => {
            assert(!plist_reads_as_text(parts, var));
            eval_plist_agrees(parts, var, s, k);
        },
        Expr::Capture { expr } => {
            eval_agrees(*expr, var, s, k);
        },
        Expr::Splice(x) => {
            eval_agrees(*x, var, s, k);
        },
        Expr::Object(fields) => {
            assert(!flist_reads_as_text(fields, var));
            eval_flist_agrees(fields, var, s, k);
        },
        Expr::Arrow(body) => {
            stmt_agrees(body, var, s, k);
        },
        Expr::Lambda { body } => {
            stmt_agrees(body, var, s, k);
        },
        Expr::ArrayComp { var: bind, iter, elem, cond } => {
            assert(bind != var);
            eval_agrees(*iter, var, s, k);
            eval_agrees(*elem, var, s, k);
            eval_opt_agrees(cond, var, s, k);
        },
        Expr::BoolConst | Expr::JsonConst | Expr::RawExprConst | Expr::RegexConst
        | Expr::RangeConst => {}
        Expr::ExtExpr | Expr::OtherExpr => {
            assert(false);
        },
    }
}

pub proof fn stmt_one_agrees(st: Stmt, var: Name, s: Bytes, k: int)
    requires
        canonical_int(s) == Option::Some(k),
        !stmt_reads_as_text(st, var),
    ensures
        eval_stmt(st, var, Val::Text(s)) == eval_stmt(st, var, Val::Int(k)),
    decreases st,
{
    match st {
        Stmt::Output { value } => {
            eval_agrees(value, var, s, k);
        },
        Stmt::WriteFile { path, content } => {
            eval_agrees(path, var, s, k);
            eval_agrees(content, var, s, k);
        },
        Stmt::Assign { targets, rhs } => {
            eval_elistlist_agrees(targets, var, s, k);
            eval_agrees(rhs, var, s, k);
        },
        Stmt::Declare { init } => {
            eval_opt_agrees(init, var, s, k);
        },
        Stmt::DeclareArray { elements } => {
            eval_elist_agrees(elements, var, s, k);
        },
        Stmt::If { cond, then, elsifs, else_ } => {
            eval_agrees(cond, var, s, k);
            stmt_agrees(then, var, s, k);
            eval_elsifs_agrees(elsifs, var, s, k);
            stmt_agrees(else_, var, s, k);
        },
        Stmt::Try { body, excepts, else_body, finally_body } => {
            stmt_agrees(body, var, s, k);
            eval_excepts_agrees(excepts, var, s, k);
            stmt_agrees(else_body, var, s, k);
            stmt_agrees(finally_body, var, s, k);
        },
        Stmt::For { var: v, iter, body } => {
            assert(v != var);
            eval_agrees(iter, var, s, k);
            stmt_agrees(body, var, s, k);
        },
        Stmt::ForInit { init, cond, step, body } => {
            eval_agrees(cond, var, s, k);
            stmt_agrees(init, var, s, k);
            stmt_agrees(step, var, s, k);
            stmt_agrees(body, var, s, k);
        },
        Stmt::While { cond, body } => {
            eval_agrees(cond, var, s, k);
            stmt_agrees(body, var, s, k);
        },
        Stmt::DoWhile { body, cond } => {
            stmt_agrees(body, var, s, k);
            eval_agrees(cond, var, s, k);
        },
        Stmt::Die { expr } | Stmt::Warn { expr } | Stmt::Expr(expr)
        | Stmt::ReturnSome { expr } | Stmt::ExitSome { expr }
        | Stmt::SetChildError { expr } => {
            eval_agrees(expr, var, s, k);
        },
        Stmt::Exec { cmd, args, redirects, env } => {
            eval_agrees(cmd, var, s, k);
            eval_elist_agrees(args, var, s, k);
            eval_elist_agrees(redirects, var, s, k);
            eval_flist_agrees(env, var, s, k);
        },
        Stmt::Pipeline { stages } => {
            eval_stages_agrees(stages, var, s, k);
        },
        Stmt::Case { discriminant, clauses } => {
            eval_agrees(discriminant, var, s, k);
            eval_clauses_agrees(clauses, var, s, k);
        },
        Stmt::Redirect { inner } => {
            stmt_agrees(inner, var, s, k);
        },
        Stmt::Function { body } => {
            stmt_agrees(body, var, s, k);
        },
        Stmt::Subshell(body) => {
            stmt_agrees(body, var, s, k);
        },
        Stmt::Background(body) => {
            stmt_agrees(body, var, s, k);
        },
        Stmt::Block(body) => {
            stmt_agrees(body, var, s, k);
        },
        Stmt::Continue | Stmt::Break | Stmt::ReturnNone | Stmt::ExitNone | Stmt::Require
        | Stmt::RawText | Stmt::Label | Stmt::Goto => {}
        Stmt::ExtStmt | Stmt::OtherStmt => {
            assert(false);
        },
    }
}

pub proof fn stmt_agrees(body: SList, var: Name, s: Bytes, k: int)
    requires
        canonical_int(s) == Option::Some(k),
        !stmt_text_reads(body, var),
    ensures
        eval_stmts(body, var, Val::Text(s)) == eval_stmts(body, var, Val::Int(k)),
    decreases body,
{
    match body {
        SList::Nil => {}
        SList::Cons(st, rest) => {
            stmt_one_agrees(*st, var, s, k);
            stmt_agrees(*rest, var, s, k);
        },
    }
}

/// THE SEMANTIC THEOREM OF RECORD. For every canonical spelling `s` and its
/// value `k`, a body that passes the full source text-read guard observes
/// the same value whether the loop variable is bound to text or integer.
pub proof fn lift_sound(body: SList, var: Name, s: Bytes, k: int)
    requires
        canonical_int(s) == Option::Some(k),
        k == canonical_value(s),
        !stmt_text_reads(body, var),
    ensures
        eval_stmts(body, var, Val::Text(s)) == eval_stmts(body, var, Val::Int(k)),
        lift_elem(Expr::Str(s)) == Option::Some(Expr::Int(k)),
{
    stmt_agrees(body, var, s, k);
    assert(canonical_value(s) == k);
}

/// Combined transform + semantics theorem for an eligible loop site: the
/// real lift emits the integer list and every canonical element's body
/// observation agrees under the shell text binding and the emitted integer.
pub proof fn lift_for_semantics(
    var: Name,
    items: EList,
    body: SList,
    typed: Set<Name>,
    s: Bytes,
    k: int,
)
    requires
        for_eligible(var, Expr::Array(items), body, typed),
        canonical_int(s) == Option::Some(k),
        k == canonical_value(s),
    ensures
        lift_stmt(Stmt::For { var, iter: Expr::Array(items), body }, typed).0 == (Stmt::For {
            var,
            iter: Expr::Array(lift_items_vals(items)),
            body: lift_stmts(body, typed).0,
        }),
        lift_stmt(Stmt::For { var, iter: Expr::Array(items), body }, typed).1,
        eval_stmts(body, var, Val::Text(s)) == eval_stmts(body, var, Val::Int(k)),
{
    assert(!stmts_read_as_text(body, var));
    lift_stmt_for_arm(var, Expr::Array(items), body, typed);
    lift_items_some_iff_ok(items);
    lift_items_values(items);
    assert(for_new_iter(var, Expr::Array(items), body, typed) == Expr::Array(
        lift_items_vals(items),
    ));
    stmt_agrees(body, var, s, k);
}

pub proof fn lift_preserves_element(s: Bytes)
    requires is_canonical(s),
    ensures
        lift_elem(Expr::Str(s)) == Option::Some(Expr::Int(canonical_value(s))),
        canonical_int(s) == Option::Some(canonical_value(s)),
{
}

// ── fidelity pins (the twelve manifest rows) ────────────────────────────

/// "007" is refused: bash prints 007, the integer 7 prints 7.
pub proof fn pin_leading_zero_refused()
    ensures canonical_int(seq![48u8, 48u8, 55u8]) is None,
{
    assert(canonical_int(seq![48u8, 48u8, 55u8]) is None) by (compute);
}

/// "-0" is refused: it prints and compares differently from 0.
pub proof fn pin_minus_zero_refused()
    ensures canonical_int(seq![45u8, 48u8]) is None,
{
    assert(canonical_int(seq![45u8, 48u8]) is None) by (compute);
}

/// "" is refused (no digits at all).
pub proof fn pin_empty_refused()
    ensures canonical_int(Seq::<u8>::empty()) is None,
{
    assert(canonical_int(Seq::<u8>::empty()) is None) by (compute);
}

/// "0" is accepted.
pub proof fn pin_plain_zero_ok()
    ensures canonical_int(seq![48u8]) == Option::Some(0),
{
    assert(canonical_int(seq![48u8]) == Option::Some(0)) by (compute);
}

/// "12" and "-42" are accepted.
pub proof fn pin_canonical_forms()
    ensures
        canonical_int(seq![49u8, 50u8]) == Option::Some(12),
        canonical_int(seq![45u8, 52u8, 50u8]) == Option::Some(-42),
{
    assert(canonical_int(seq![49u8, 50u8]) == Option::Some(12)) by (compute);
    assert(canonical_int(seq![45u8, 52u8, 50u8]) == Option::Some(-42)) by (compute);
}

/// A non-digit character is refused ("1x").
pub proof fn pin_non_digit_refused()
    ensures canonical_int(seq![49u8, 120u8]) is None,
{
    assert(canonical_int(seq![49u8, 120u8]) is None) by (compute);
}

/// The lift fires on a canonical element and refuses a non-canonical one.
pub proof fn pin_lift_fires()
    ensures
        lift_elem(Expr::Str(seq![55u8])) == Option::Some(Expr::Int(7)),
        lift_elem(Expr::Str(seq![48u8, 55u8])) is None,
{
    assert(lift_elem(Expr::Str(seq![55u8])) == Option::Some(Expr::Int(7))) by (compute);
    assert(lift_elem(Expr::Str(seq![48u8, 55u8])) is None) by (compute);
}

/// The guard: a text mention of the loop variable is a read; arithmetic alone
/// is not; another variable is not.
pub proof fn pin_text_read_blocks()
    ensures
        stmts_read_as_text(
            SList::Cons(
                Box::new(Stmt::Expr(Expr::Str(seq![36u8, 105u8]))),
                Box::new(SList::Nil),
            ),
            seq![105u8],
        ),
        stmts_read_as_text(
            SList::Cons(
                Box::new(Stmt::Expr(Expr::Var(seq![105u8]))),
                Box::new(SList::Nil),
            ),
            seq![105u8],
        ),
        !stmts_read_as_text(
            SList::Cons(
                Box::new(Stmt::Expr(Expr::Arith(0))),
                Box::new(SList::Nil),
            ),
            seq![105u8],
        ),
        !stmts_read_as_text(
            SList::Cons(
                Box::new(Stmt::Expr(Expr::Var(seq![106u8]))),
                Box::new(SList::Nil),
            ),
            seq![105u8],
        ),
{
    assert(mentions_var(seq![36u8, 105u8], seq![105u8])) by (compute);
    assert(!mentions_var(seq![105u8], seq![106u8])) by (compute);
    assert(stmts_read_as_text(
        SList::Cons(
            Box::new(Stmt::Expr(Expr::Str(seq![36u8, 105u8]))),
            Box::new(SList::Nil),
        ),
        seq![105u8],
    )) by (compute);
    assert(stmts_read_as_text(
        SList::Cons(
            Box::new(Stmt::Expr(Expr::Var(seq![105u8]))),
            Box::new(SList::Nil),
        ),
        seq![105u8],
    )) by (compute);
    assert(!stmts_read_as_text(
        SList::Cons(
            Box::new(Stmt::Expr(Expr::Arith(0))),
            Box::new(SList::Nil),
        ),
        seq![105u8],
    )) by (compute);
    assert(!stmts_read_as_text(
        SList::Cons(
            Box::new(Stmt::Expr(Expr::Var(seq![106u8]))),
            Box::new(SList::Nil),
        ),
        seq![105u8],
    )) by (compute);
}

/// The whole-list rewrite: all-canonical elements lift to their integer
/// values; one bad element refuses the whole list.
pub proof fn lift_iter_sound(items: EList, verdict: bool)
    requires lift_iter_ok(items, verdict),
    ensures
        lift_items(items) == Option::Some(lift_items_vals(items)),
{
    lift_items_some_iff_ok(items);
    lift_items_values(items);
}

/// The verdict gate: without the caller's INT verdict nothing is lifted.
pub proof fn pin_no_verdict_no_lift(items: EList)
    ensures !lift_iter_ok(items, false),
{
}

/// The list gate: an all-canonical list lifts; one leading-zero element
/// refuses the whole list.
pub proof fn pin_all_canonical_lifts()
    ensures
        lift_items_ok(
            EList::Cons(
                Box::new(Expr::Str(seq![49u8])),
                Box::new(EList::Cons(Box::new(Expr::Str(seq![50u8])), Box::new(EList::Nil))),
            ),
        ),
        !lift_items_ok(
            EList::Cons(
                Box::new(Expr::Str(seq![49u8])),
                Box::new(EList::Cons(Box::new(Expr::Str(seq![48u8, 50u8])), Box::new(EList::Nil))),
            ),
        ),
{
    assert(lift_items_ok(
        EList::Cons(
            Box::new(Expr::Str(seq![49u8])),
            Box::new(EList::Cons(Box::new(Expr::Str(seq![50u8])), Box::new(EList::Nil))),
        ),
    )) by (compute);
    assert(!lift_items_ok(
        EList::Cons(
            Box::new(Expr::Str(seq![49u8])),
            Box::new(EList::Cons(Box::new(Expr::Str(seq![48u8, 50u8])), Box::new(EList::Nil))),
        ),
    )) by (compute);
}

/// A body that reads the variable only arithmetically passes the guard.
pub proof fn pin_arith_read_allowed()
    ensures
        !stmts_read_as_text(
            SList::Cons(
                Box::new(Stmt::Expr(Expr::Arith(0))),
                Box::new(SList::Nil),
            ),
            seq![105u8],
        ),
{
    assert(!stmts_read_as_text(
        SList::Cons(
            Box::new(Stmt::Expr(Expr::Arith(0))),
            Box::new(SList::Nil),
        ),
        seq![105u8],
    )) by (compute);
}

/// The generative witness: `for i in 1 2 3; do : $(( i + 1 )); done` under
/// the INT verdict lifts to `Int(1) Int(2) Int(3)`, keeps its body, and the
/// arithmetic read observes the same value under both bindings.
pub proof fn pin_lift_keeps_value_live()
    ensures
        is_canonical(seq![49u8]),
        lift_elem(Expr::Str(seq![49u8])) == Option::Some(Expr::Int(1)),
        eval_stmts(
            SList::Cons(
                Box::new(Stmt::Expr(Expr::Arith(1))),
                Box::new(SList::Nil),
            ),
            seq![105u8],
            Val::Text(seq![49u8]),
        ) == eval_stmts(
            SList::Cons(
                Box::new(Stmt::Expr(Expr::Arith(1))),
                Box::new(SList::Nil),
            ),
            seq![105u8],
            Val::Int(1),
        ),
        !stmts_read_as_text(
            SList::Cons(
                Box::new(Stmt::Expr(Expr::Arith(1))),
                Box::new(SList::Nil),
            ),
            seq![105u8],
        ),
{
    assert(canonical_int(seq![49u8]) == Option::Some(1)) by (compute);
    lift_preserves_element(seq![49u8]);
    assert(!stmts_read_as_text(
        SList::Cons(
            Box::new(Stmt::Expr(Expr::Arith(1))),
            Box::new(SList::Nil),
        ),
        seq![105u8],
    )) by (compute);
    stmt_agrees(
        SList::Cons(
            Box::new(Stmt::Expr(Expr::Arith(1))),
            Box::new(SList::Nil),
        ),
        seq![105u8],
        seq![49u8],
        1,
    );
}

fn main() {}

} // verus!
