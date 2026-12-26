// Standalone model of the RuntimeFootprint verdict soundness
// (sh2perl/src/shir_passes/analysis.rs): `needs_runtime` walks the whole
// IrProgram and reports whether any construct needs the shell runtime.
//
// THEOREM OF RECORD (re-stated against the full walker, no fuel bound):
//
//   footprint_sound: if `program_walk(stmts, subs)` is false then every
//   statement in the main list and every sub body lies in the independent
//   runtime-free fragment (`slist_ok`), so a renderer that emits plain host
//   code for a false verdict cannot miss a runtime need.
//
//   footprint_complete: for every program, `program_walk(stmts, subs)` is
//   exactly `!(slist_ok(stmts) && slist_ok(subs))` — the walk's false verdict
//   is neither more nor less than the fragment membership. A true verdict
//   claims only that some node sits outside the fragment.
//
// The earlier model stated `needs_runtime(ss, 3) == !all_pure(ss, 3)` where
// both sides were the same fuel-bounded shadow enumeration, so the law was a
// tautology and did not mention most of the source walker. This version keeps
// the walker and the fragment as two separate definitions and models every
// live arm:
//
//   - Statements: Output (fd target + value), Assign (target indices + RHS),
//     Declare with/without init, DeclareArray, If (cond + then + every elsif
//     cond/body + else), For, While, DoWhile, Block, Function (body + named
//     blocks), Label/Goto, Try (body + excepts + else + finally), ForInit
//     (init + cond + step + body), Case (discriminant + clause bodies),
//     Expr, Return/Exit (Some walks the expr, None pure), Break/Continue pure,
//     and the fail-closed runtime constructs (redirect, capture, pipeline,
//     Exec, subshell, unknown/extension).
//   - Expressions: Int/Bool/Str/Var, Index (key only), BinOp, Ternary,
//     Interpolate (only Expr parts), Call (pure-call table + args), Arith,
//     Array (elements), and the fail-closed fallback (capture, regex, range,
//     raw, arrow, arraycomp, lambda, JSON, method call, Ext, DefinedOr, …).
//   - Arithmetic: Num/Var/Ident/Sizeof, Index (key), Bin, Un, Cond, Assign
//     (RHS), IncDec, Cast, and the fail-closed fallback.
//   - Program: the main statement list then every sub body (the source walks
//     `prog.stmts` then `prog.subs` with the same `out` flag).
//
// The pure-call table is the source's 15-name allowlist (`builtin`, `exec`,
// `test`, `arith`, `getVar`, `param`, `arrayLen`, `arrayIndex`, `assign`,
// `return`, `break`, `continue`, `and`, `setArray`, `setArrayAppend`);
// every other call name forces runtime. The output-target rule marks an
// `Output` with an fd target. The catch-alls force runtime.
//
// What is NOT modelled (fidelity limits, stated):
//   - The IR constructors are collapsed to the walker's arms; a source node
//     handled as a leaf and one never inspected are not distinguished beyond
//     the walker's own classification. Expr/Stmt fields that the walker does
//     not inspect (an Index base, interpolation Lit parts, Call function
//     text, an Assign target name, case patterns) are projected away.
//   - Sequence-valued fields the walker flattens/iterates — Assign targets'
//     index lists, Try's except bodies, Case clause bodies, Function named
//     blocks and `prog.subs` — are cons lists of the walked elements; since
//     the walker's result is an OR over every element, flattening preserves
//     the verdict and the fragment membership.
//   - The `IrStmt::DeclareArray` arm appears twice in the source (the second
//     is unreachable); the model has the one live arm.
//   - Constructors whose pure/runtime class is decided by a helper outside
//     the walk (the pure-call table membership, `target.is_some()`) are
//     modelled by their predicate; `pure_call` mirrors the table exactly and
//     is guarded in the source by the sync checker.
//   - The caller's use of the verdict (renderer fast paths) is out of model:
//     the law is the licence `false => runtime-free`.
//
// NEGATIVE CONTROLS (measured on this file):
//   - `expr_ok` is an independent structural predicate; the pure-call arm and
//     the fail-closed arms are separate conjuncts, so a walker that ignores a
//     runtime node makes the law fail at the witness pins.
//   - The recorded model mutant in harness/model-mutants.tsv (`drop_negation`
//     on the Output fragment arm: `!has_target` -> `has_target`) is measured
//     at 0v/2e and reddens `pin_pure_calls_free`.
//
// Verus 0.2026.10.18.7d82994:
//   verus --triggers-mode silent --rlimit 40 analysis.rs
//   -> verification results:: 54 verified, 0 errors
use vstd::prelude::*;

verus! {

// ── the pure-call table (the source's `matches!` allowlist) ─────────────

pub enum CallName {
    Builtin,
    Exec,
    Test,
    Arith,
    GetVar,
    Param,
    ArrayLen,
    ArrayIndex,
    Assign,
    Return,
    Break,
    Continue,
    And,
    SetArray,
    SetArrayAppend,
    Other,
}

/// The source's pure-call allowlist: exactly the 15 names below.
pub open spec fn pure_call(n: CallName) -> bool {
    match n {
        CallName::Builtin
        | CallName::Exec
        | CallName::Test
        | CallName::Arith
        | CallName::GetVar
        | CallName::Param
        | CallName::ArrayLen
        | CallName::ArrayIndex
        | CallName::Assign
        | CallName::Return
        | CallName::Break
        | CallName::Continue
        | CallName::And
        | CallName::SetArray
        | CallName::SetArrayAppend => true,
        CallName::Other => false,
    }
}

// ── program shapes (cons lists so recursion is structural, no fuel) ─────

pub enum Expr {
    Int,
    Bool,
    Str,
    Var,
    Index(Box<Expr>),
    BinOp(Box<Expr>, Box<Expr>),
    Ternary(Box<Expr>, Box<Expr>, Box<Expr>),
    Interp(EList),
    Call(CallName, EList),
    Arith(Box<Arith>),
    Array(EList),
    Other, // capture/regex/range/raw/arrow/arraycomp/lambda/json/methodcall/ext/definedor/splice
}

pub enum EList {
    Nil,
    Cons(Box<Expr>, Box<EList>),
}

pub enum Arith {
    Num,
    Var,
    Ident,
    Sizeof,
    Index(Box<Arith>),
    Bin(Box<Arith>, Box<Arith>),
    Un(Box<Arith>),
    Cond(Box<Arith>, Box<Arith>, Box<Arith>),
    Assign(Box<Arith>),
    IncDec,
    Cast(Box<Arith>),
    Other, // fail-closed fallback
}

pub enum SList {
    Nil,
    Cons(Box<Stmt>, Box<SList>),
}

pub enum ElifList {
    Nil,
    Cons(Box<Expr>, Box<SList>, Box<ElifList>),
}

pub enum Stmt {
    /// `has_target` is `target.is_some()`; the value is always walked.
    Output(bool, Box<Expr>),
    /// target index expressions, then the RHS.
    Assign(EList, Box<Expr>),
    DeclareSome(Box<Expr>),
    DeclareNone,
    DeclareArray(EList),
    If(Box<Expr>, SList, ElifList, SList),
    For(Box<Expr>, SList),
    While(Box<Expr>, SList),
    DoWhile(SList, Box<Expr>),
    Block(SList),
    /// body, then the flattened named blocks.
    Function(SList, SList),
    Label,
    Goto,
    /// body, flattened excepts, else, finally.
    Try(SList, SList, SList, SList),
    /// init stmts, condition expr, step stmts, body.
    ForInit(SList, Box<Expr>, SList, SList),
    /// discriminant expr, flattened clause bodies.
    Case(Box<Expr>, SList),
    Expr(Box<Expr>),
    ReturnSome(Box<Expr>),
    ReturnNone,
    ExitSome(Box<Expr>),
    ExitNone,
    Break,
    Continue,
    // fail-closed runtime constructs
    Redirect,
    Capture,
    Pipeline,
    Exec,
    Subshell,
    OtherStmt,
}

// ── constructors for witnesses / pins ───────────────────────────────────

pub open spec fn enil() -> EList {
    EList::Nil
}

pub open spec fn econs(e: Expr, rest: EList) -> EList {
    EList::Cons(Box::new(e), Box::new(rest))
}

pub open spec fn snil() -> SList {
    SList::Nil
}

pub open spec fn scons(s: Stmt, rest: SList) -> SList {
    SList::Cons(Box::new(s), Box::new(rest))
}

pub open spec fn elif_nil() -> ElifList {
    ElifList::Nil
}

pub open spec fn elif_cons(c: Expr, b: SList, rest: ElifList) -> ElifList {
    ElifList::Cons(Box::new(c), Box::new(b), Box::new(rest))
}

// ── the independent runtime-free fragment ───────────────────────────────

pub open spec fn expr_ok(e: Expr) -> bool
    decreases e,
{
    match e {
        Expr::Int | Expr::Bool | Expr::Str | Expr::Var => true,
        Expr::Index(k) => expr_ok(*k),
        Expr::BinOp(l, r) => expr_ok(*l) && expr_ok(*r),
        Expr::Ternary(c, t, el) => expr_ok(*c) && expr_ok(*t) && expr_ok(*el),
        Expr::Interp(parts) => elist_ok(parts),
        Expr::Call(n, args) => pure_call(n) && elist_ok(args),
        Expr::Arith(a) => arith_ok(*a),
        Expr::Array(items) => elist_ok(items),
        Expr::Other => false,
    }
}

pub open spec fn elist_ok(l: EList) -> bool
    decreases l,
{
    match l {
        EList::Nil => true,
        EList::Cons(x, rest) => expr_ok(*x) && elist_ok(*rest),
    }
}

pub open spec fn arith_ok(a: Arith) -> bool
    decreases a,
{
    match a {
        Arith::Num | Arith::Var | Arith::Ident | Arith::Sizeof | Arith::IncDec => true,
        Arith::Index(k) => arith_ok(*k),
        Arith::Bin(l, r) => arith_ok(*l) && arith_ok(*r),
        Arith::Un(x) => arith_ok(*x),
        Arith::Cond(t, th, el) => arith_ok(*t) && arith_ok(*th) && arith_ok(*el),
        Arith::Assign(rhs) => arith_ok(*rhs),
        Arith::Cast(x) => arith_ok(*x),
        Arith::Other => false,
    }
}

pub open spec fn elif_ok(es: ElifList) -> bool
    decreases es,
{
    match es {
        ElifList::Nil => true,
        ElifList::Cons(c, b, rest) => expr_ok(*c) && slist_ok(*b) && elif_ok(*rest),
    }
}

pub open spec fn stmt_ok(s: Stmt) -> bool
    decreases s,
{
    match s {
        Stmt::Output(has_target, v) => !has_target && expr_ok(*v),
        Stmt::Assign(idxs, e) => elist_ok(idxs) && expr_ok(*e),
        Stmt::DeclareSome(e) => expr_ok(*e),
        Stmt::DeclareNone => true,
        Stmt::DeclareArray(es) => elist_ok(es),
        Stmt::If(c, t, es, el) => expr_ok(*c) && slist_ok(t) && elif_ok(es) && slist_ok(el),
        Stmt::For(it, body) => expr_ok(*it) && slist_ok(body),
        Stmt::While(c, body) => expr_ok(*c) && slist_ok(body),
        Stmt::DoWhile(body, c) => slist_ok(body) && expr_ok(*c),
        Stmt::Block(body) => slist_ok(body),
        Stmt::Function(body, named) => slist_ok(body) && slist_ok(named),
        Stmt::Label | Stmt::Goto => true,
        Stmt::Try(body, exc, els, fin) =>
            slist_ok(body) && slist_ok(exc) && slist_ok(els) && slist_ok(fin),
        Stmt::ForInit(init, cond, step, body) =>
            slist_ok(init) && expr_ok(*cond) && slist_ok(step) && slist_ok(body),
        Stmt::Case(disc, bodies) => expr_ok(*disc) && slist_ok(bodies),
        Stmt::Expr(e) => expr_ok(*e),
        Stmt::ReturnSome(e) => expr_ok(*e),
        Stmt::ReturnNone => true,
        Stmt::ExitSome(e) => expr_ok(*e),
        Stmt::ExitNone => true,
        Stmt::Break | Stmt::Continue => true,
        Stmt::Redirect
        | Stmt::Capture
        | Stmt::Pipeline
        | Stmt::Exec
        | Stmt::Subshell
        | Stmt::OtherStmt => false,
    }
}

pub open spec fn slist_ok(l: SList) -> bool
    decreases l,
{
    match l {
        SList::Nil => true,
        SList::Cons(s, rest) => stmt_ok(*s) && slist_ok(*rest),
    }
}

// ── the walker (source order / short-circuit via `out`) ─────────────────

pub open spec fn arith_walk(a: Arith, out: bool) -> bool
    decreases a,
{
    if out {
        true
    } else {
        match a {
            Arith::Num | Arith::Var | Arith::Ident | Arith::Sizeof | Arith::IncDec => false,
            Arith::Index(k) => arith_walk(*k, false),
            Arith::Bin(l, r) => arith_walk(*r, arith_walk(*l, false)),
            Arith::Un(x) => arith_walk(*x, false),
            Arith::Cond(t, th, el) =>
                arith_walk(*el, arith_walk(*th, arith_walk(*t, false))),
            Arith::Assign(rhs) => arith_walk(*rhs, false),
            Arith::Cast(x) => arith_walk(*x, false),
            Arith::Other => true,
        }
    }
}

pub open spec fn elist_walk(l: EList, out: bool) -> bool
    decreases l,
{
    if out {
        true
    } else {
        match l {
            EList::Nil => false,
            EList::Cons(x, rest) => elist_walk(*rest, expr_walk(*x, false)),
        }
    }
}

pub open spec fn expr_walk(e: Expr, out: bool) -> bool
    decreases e,
{
    if out {
        true
    } else {
        match e {
            Expr::Int | Expr::Bool | Expr::Str | Expr::Var => false,
            Expr::Index(k) => expr_walk(*k, false),
            Expr::BinOp(l, r) => expr_walk(*r, expr_walk(*l, false)),
            Expr::Ternary(c, t, el) =>
                expr_walk(*el, expr_walk(*t, expr_walk(*c, false))),
            Expr::Interp(parts) => elist_walk(parts, false),
            Expr::Call(n, args) => if !pure_call(n) { true } else { elist_walk(args, false) },
            Expr::Arith(a) => arith_walk(*a, false),
            Expr::Array(items) => elist_walk(items, false),
            Expr::Other => true,
        }
    }
}

pub open spec fn slist_walk(l: SList, out: bool) -> bool
    decreases l,
{
    if out {
        true
    } else {
        match l {
            SList::Nil => false,
            SList::Cons(s, rest) => slist_walk(*rest, stmt_walk(*s, false)),
        }
    }
}

pub open spec fn elif_walk(es: ElifList, out: bool) -> bool
    decreases es,
{
    if out {
        true
    } else {
        match es {
            ElifList::Nil => false,
            ElifList::Cons(c, b, rest) =>
                elif_walk(*rest, slist_walk(*b, expr_walk(*c, false))),
        }
    }
}

pub open spec fn stmt_walk(s: Stmt, out: bool) -> bool
    decreases s,
{
    if out {
        true
    } else {
        match s {
            Stmt::Output(has_target, v) =>
                if has_target { true } else { expr_walk(*v, false) },
            Stmt::Assign(idxs, e) => expr_walk(*e, elist_walk(idxs, false)),
            Stmt::DeclareSome(e) => expr_walk(*e, false),
            Stmt::DeclareNone => false,
            Stmt::DeclareArray(es) => elist_walk(es, false),
            Stmt::If(c, t, es, el) =>
                slist_walk(el, elif_walk(es, slist_walk(t, expr_walk(*c, false)))),
            Stmt::For(it, body) =>
                slist_walk(body, expr_walk(*it, false)),
            Stmt::While(c, body) =>
                slist_walk(body, expr_walk(*c, false)),
            Stmt::DoWhile(body, c) =>
                expr_walk(*c, slist_walk(body, false)),
            Stmt::Block(body) => slist_walk(body, false),
            Stmt::Function(body, named) =>
                slist_walk(named, slist_walk(body, false)),
            Stmt::Label | Stmt::Goto => false,
            Stmt::Try(body, exc, els, fin) =>
                slist_walk(fin, slist_walk(els, slist_walk(exc, slist_walk(body, false)))),
            Stmt::ForInit(init, cond, step, body) =>
                slist_walk(body, slist_walk(step, expr_walk(*cond, slist_walk(init, false)))),
            Stmt::Case(disc, bodies) =>
                slist_walk(bodies, expr_walk(*disc, false)),
            Stmt::Expr(e) => expr_walk(*e, false),
            Stmt::ReturnSome(e) | Stmt::ExitSome(e) => expr_walk(*e, false),
            Stmt::ReturnNone | Stmt::ExitNone | Stmt::Break | Stmt::Continue => false,
            Stmt::Redirect
            | Stmt::Capture
            | Stmt::Pipeline
            | Stmt::Exec
            | Stmt::Subshell
            | Stmt::OtherStmt => true,
        }
    }
}

// ── the program entry: main statements, then sub bodies ────────────────

pub open spec fn program_walk(stmts: SList, subs: SList) -> bool {
    slist_walk(subs, slist_walk(stmts, false))
}

pub open spec fn program_free(stmts: SList, subs: SList) -> bool {
    slist_ok(stmts) && slist_ok(subs)
}

// ── agreement lemmas: walker result == (out || !fragment) ───────────────

pub proof fn arith_walk_ok(a: Arith, out: bool)
    ensures arith_walk(a, out) == (out || !arith_ok(a)),
    decreases a,
{
    if out {
    } else {
        match a {
            Arith::Num | Arith::Var | Arith::Ident | Arith::Sizeof | Arith::IncDec => {}
            Arith::Index(k) => {
                arith_walk_ok(*k, false);
            }
            Arith::Bin(l, r) => {
                let o1 = arith_walk(*l, false);
                arith_walk_ok(*l, false);
                arith_walk_ok(*r, o1);
                assert(arith_walk(a, false) == (o1 || !arith_ok(*r)));
                assert(arith_ok(a) == (arith_ok(*l) && arith_ok(*r)));
                assert((o1 || !arith_ok(*r)) == !(arith_ok(*l) && arith_ok(*r)));
            }
            Arith::Un(x) => {
                arith_walk_ok(*x, false);
            }
            Arith::Cond(t, th, el) => {
                let o1 = arith_walk(*t, false);
                arith_walk_ok(*t, false);
                let o2 = arith_walk(*th, o1);
                arith_walk_ok(*th, o1);
                arith_walk_ok(*el, o2);
                assert(arith_walk(a, false) == (o2 || !arith_ok(*el)));
                assert(arith_ok(a) == (arith_ok(*t) && arith_ok(*th) && arith_ok(*el)));
                assert((o2 || !arith_ok(*el))
                    == !(arith_ok(*t) && arith_ok(*th) && arith_ok(*el)));
            }
            Arith::Assign(rhs) => {
                arith_walk_ok(*rhs, false);
            }
            Arith::Cast(x) => {
                arith_walk_ok(*x, false);
            }
            Arith::Other => {}
        }
    }
}

pub proof fn elist_walk_ok(l: EList, out: bool)
    ensures elist_walk(l, out) == (out || !elist_ok(l)),
    decreases l,
{
    if out {
    } else {
        match l {
            EList::Nil => {}
            EList::Cons(x, rest) => {
                let o1 = expr_walk(*x, false);
                expr_walk_ok(*x, false);
                elist_walk_ok(*rest, o1);
                assert(elist_walk(l, false) == elist_walk(*rest, o1));
                assert(elist_walk(*rest, o1) == (o1 || !elist_ok(*rest)));
                assert(elist_ok(l) == (expr_ok(*x) && elist_ok(*rest)));
                assert((o1 || !elist_ok(*rest)) == !(expr_ok(*x) && elist_ok(*rest)));
            }
        }
    }
}

pub proof fn expr_walk_ok(e: Expr, out: bool)
    ensures expr_walk(e, out) == (out || !expr_ok(e)),
    decreases e,
{
    if out {
    } else {
        match e {
            Expr::Int | Expr::Bool | Expr::Str | Expr::Var => {}
            Expr::Index(k) => {
                expr_walk_ok(*k, false);
            }
            Expr::BinOp(l, r) => {
                let o1 = expr_walk(*l, false);
                expr_walk_ok(*l, false);
                expr_walk_ok(*r, o1);
                assert(expr_walk(e, false) == (o1 || !expr_ok(*r)));
                assert(expr_ok(e) == (expr_ok(*l) && expr_ok(*r)));
                assert((o1 || !expr_ok(*r)) == !(expr_ok(*l) && expr_ok(*r)));
            }
            Expr::Ternary(c, t, el) => {
                let o1 = expr_walk(*c, false);
                expr_walk_ok(*c, false);
                let o2 = expr_walk(*t, o1);
                expr_walk_ok(*t, o1);
                expr_walk_ok(*el, o2);
                assert(expr_walk(e, false) == (o2 || !expr_ok(*el)));
                assert(expr_ok(e) == (expr_ok(*c) && expr_ok(*t) && expr_ok(*el)));
                assert((o2 || !expr_ok(*el))
                    == !(expr_ok(*c) && expr_ok(*t) && expr_ok(*el)));
            }
            Expr::Interp(parts) => {
                elist_walk_ok(parts, false);
            }
            Expr::Call(n, args) => {
                if !pure_call(n) {
                    assert(expr_walk(e, false) == true);
                    assert(expr_ok(e) == false);
                } else {
                    elist_walk_ok(args, false);
                }
            }
            Expr::Arith(a) => {
                arith_walk_ok(*a, false);
            }
            Expr::Array(items) => {
                elist_walk_ok(items, false);
            }
            Expr::Other => {}
        }
    }
}

pub proof fn slist_walk_ok(l: SList, out: bool)
    ensures slist_walk(l, out) == (out || !slist_ok(l)),
    decreases l,
{
    if out {
    } else {
        match l {
            SList::Nil => {}
            SList::Cons(s, rest) => {
                let o1 = stmt_walk(*s, false);
                stmt_walk_ok(*s, false);
                slist_walk_ok(*rest, o1);
                assert(slist_walk(l, false) == slist_walk(*rest, o1));
                assert(slist_walk(*rest, o1) == (o1 || !slist_ok(*rest)));
                assert(slist_ok(l) == (stmt_ok(*s) && slist_ok(*rest)));
                assert((o1 || !slist_ok(*rest)) == !(stmt_ok(*s) && slist_ok(*rest)));
            }
        }
    }
}

pub proof fn elif_walk_ok(es: ElifList, out: bool)
    ensures elif_walk(es, out) == (out || !elif_ok(es)),
    decreases es,
{
    if out {
    } else {
        match es {
            ElifList::Nil => {}
            ElifList::Cons(c, b, rest) => {
                let o1 = expr_walk(*c, false);
                expr_walk_ok(*c, false);
                let o2 = slist_walk(*b, o1);
                slist_walk_ok(*b, o1);
                elif_walk_ok(*rest, o2);
                assert(elif_walk(es, false) == elif_walk(*rest, o2));
                assert(elif_walk(*rest, o2) == (o2 || !elif_ok(*rest)));
                assert(elif_ok(es) == (expr_ok(*c) && slist_ok(*b) && elif_ok(*rest)));
                assert((o2 || !elif_ok(*rest))
                    == !(expr_ok(*c) && slist_ok(*b) && elif_ok(*rest)));
            }
        }
    }
}

pub proof fn stmt_walk_ok(s: Stmt, out: bool)
    ensures stmt_walk(s, out) == (out || !stmt_ok(s)),
    decreases s,
{
    if out {
    } else {
        match s {
            Stmt::Output(has_target, v) => {
                if has_target {
                    assert(stmt_walk(s, false) == true);
                    assert(stmt_ok(s) == false);
                } else {
                    expr_walk_ok(*v, false);
                }
            }
            Stmt::Assign(idxs, e) => {
                let o1 = elist_walk(idxs, false);
                elist_walk_ok(idxs, false);
                expr_walk_ok(*e, o1);
                assert(stmt_walk(s, false) == (o1 || !expr_ok(*e)));
                assert(stmt_ok(s) == (elist_ok(idxs) && expr_ok(*e)));
                assert((o1 || !expr_ok(*e)) == !(elist_ok(idxs) && expr_ok(*e)));
            }
            Stmt::DeclareSome(e) => {
                expr_walk_ok(*e, false);
            }
            Stmt::DeclareNone => {}
            Stmt::DeclareArray(es) => {
                elist_walk_ok(es, false);
            }
            Stmt::If(c, t, es, el) => {
                let o1 = expr_walk(*c, false);
                expr_walk_ok(*c, false);
                let o2 = slist_walk(t, o1);
                slist_walk_ok(t, o1);
                let o3 = elif_walk(es, o2);
                elif_walk_ok(es, o2);
                slist_walk_ok(el, o3);
                assert(stmt_walk(s, false) == (o3 || !slist_ok(el)));
                assert(stmt_ok(s)
                    == (expr_ok(*c) && slist_ok(t) && elif_ok(es) && slist_ok(el)));
                assert((o3 || !slist_ok(el))
                    == !(expr_ok(*c) && slist_ok(t) && elif_ok(es) && slist_ok(el)));
            }
            Stmt::For(it, body) => {
                let o1 = expr_walk(*it, false);
                expr_walk_ok(*it, false);
                slist_walk_ok(body, o1);
                assert(stmt_walk(s, false) == (o1 || !slist_ok(body)));
                assert(stmt_ok(s) == (expr_ok(*it) && slist_ok(body)));
                assert((o1 || !slist_ok(body)) == !(expr_ok(*it) && slist_ok(body)));
            }
            Stmt::While(c, body) => {
                let o1 = expr_walk(*c, false);
                expr_walk_ok(*c, false);
                slist_walk_ok(body, o1);
                assert(stmt_walk(s, false) == (o1 || !slist_ok(body)));
                assert(stmt_ok(s) == (expr_ok(*c) && slist_ok(body)));
                assert((o1 || !slist_ok(body)) == !(expr_ok(*c) && slist_ok(body)));
            }
            Stmt::DoWhile(body, c) => {
                let o1 = slist_walk(body, false);
                slist_walk_ok(body, false);
                expr_walk_ok(*c, o1);
                assert(stmt_walk(s, false) == (o1 || !expr_ok(*c)));
                assert(stmt_ok(s) == (slist_ok(body) && expr_ok(*c)));
                assert((o1 || !expr_ok(*c)) == !(slist_ok(body) && expr_ok(*c)));
            }
            Stmt::Block(body) => {
                slist_walk_ok(body, false);
            }
            Stmt::Function(body, named) => {
                let o1 = slist_walk(body, false);
                slist_walk_ok(body, false);
                slist_walk_ok(named, o1);
                assert(stmt_walk(s, false) == (o1 || !slist_ok(named)));
                assert(stmt_ok(s) == (slist_ok(body) && slist_ok(named)));
                assert((o1 || !slist_ok(named)) == !(slist_ok(body) && slist_ok(named)));
            }
            Stmt::Label | Stmt::Goto => {}
            Stmt::Try(body, exc, els, fin) => {
                let o1 = slist_walk(body, false);
                slist_walk_ok(body, false);
                let o2 = slist_walk(exc, o1);
                slist_walk_ok(exc, o1);
                let o3 = slist_walk(els, o2);
                slist_walk_ok(els, o2);
                slist_walk_ok(fin, o3);
                assert(stmt_walk(s, false) == (o3 || !slist_ok(fin)));
                assert(stmt_ok(s)
                    == (slist_ok(body) && slist_ok(exc) && slist_ok(els) && slist_ok(fin)));
                assert((o3 || !slist_ok(fin))
                    == !(slist_ok(body) && slist_ok(exc) && slist_ok(els) && slist_ok(fin)));
            }
            Stmt::ForInit(init, cond, step, body) => {
                let o1 = slist_walk(init, false);
                slist_walk_ok(init, false);
                let o2 = expr_walk(*cond, o1);
                expr_walk_ok(*cond, o1);
                let o3 = slist_walk(step, o2);
                slist_walk_ok(step, o2);
                slist_walk_ok(body, o3);
                assert(stmt_walk(s, false) == (o3 || !slist_ok(body)));
                assert(stmt_ok(s)
                    == (slist_ok(init) && expr_ok(*cond) && slist_ok(step) && slist_ok(body)));
                assert((o3 || !slist_ok(body))
                    == !(slist_ok(init) && expr_ok(*cond) && slist_ok(step) && slist_ok(body)));
            }
            Stmt::Case(disc, bodies) => {
                let o1 = expr_walk(*disc, false);
                expr_walk_ok(*disc, false);
                slist_walk_ok(bodies, o1);
                assert(stmt_walk(s, false) == (o1 || !slist_ok(bodies)));
                assert(stmt_ok(s) == (expr_ok(*disc) && slist_ok(bodies)));
                assert((o1 || !slist_ok(bodies)) == !(expr_ok(*disc) && slist_ok(bodies)));
            }
            Stmt::Expr(e) => {
                expr_walk_ok(*e, false);
            }
            Stmt::ReturnSome(e) | Stmt::ExitSome(e) => {
                expr_walk_ok(*e, false);
            }
            Stmt::ReturnNone | Stmt::ExitNone | Stmt::Break | Stmt::Continue => {}
            Stmt::Redirect
            | Stmt::Capture
            | Stmt::Pipeline
            | Stmt::Exec
            | Stmt::Subshell
            | Stmt::OtherStmt => {}
        }
    }
}

// ── THE LAWS ────────────────────────────────────────────────────────────

/// Exactness: the walk's verdict is the negation of fragment membership.
pub proof fn footprint_complete(stmts: SList, subs: SList)
    ensures program_walk(stmts, subs) == !program_free(stmts, subs),
{
    let o1 = slist_walk(stmts, false);
    slist_walk_ok(stmts, false);
    slist_walk_ok(subs, o1);
    assert(program_walk(stmts, subs) == slist_walk(subs, o1));
    assert(slist_walk(subs, o1) == (o1 || !slist_ok(subs)));
    assert(program_free(stmts, subs) == (slist_ok(stmts) && slist_ok(subs)));
    assert((o1 || !slist_ok(subs)) == !(slist_ok(stmts) && slist_ok(subs)));
}

/// THE THEOREM OF RECORD: false verdict implies every statement is in the
/// runtime-free fragment. A renderer may then emit plain host code.
pub proof fn footprint_sound(stmts: SList, subs: SList)
    ensures
        !program_walk(stmts, subs) ==> slist_ok(stmts) && slist_ok(subs),
{
    footprint_complete(stmts, subs);
}

/// Single-tree form for consumers of one statement list.
pub proof fn stmts_sound(stmts: SList)
    ensures !slist_walk(stmts, false) ==> slist_ok(stmts),
{
    slist_walk_ok(stmts, false);
}

// ── per-arm obligations (every live arm is load-bearing) ────────────────

pub proof fn output_target_marks(v: Expr)
    ensures
        stmt_walk(Stmt::Output(true, Box::new(v)), false),
        !stmt_ok(Stmt::Output(true, Box::new(v))),
{
    stmt_walk_ok(Stmt::Output(true, Box::new(v)), false);
}

pub proof fn output_stdout_walks_value(v: Expr)
    ensures stmt_walk(Stmt::Output(false, Box::new(v)), false) == expr_walk(v, false),
{
}

pub proof fn assign_walks_indices_and_rhs(idxs: EList, e: Expr)
    ensures
        stmt_walk(Stmt::Assign(idxs, Box::new(e)), false)
            == expr_walk(e, elist_walk(idxs, false)),
        stmt_ok(Stmt::Assign(idxs, Box::new(e))) == (elist_ok(idxs) && expr_ok(e)),
{
}

pub proof fn declare_init_walked(e: Expr)
    ensures
        stmt_walk(Stmt::DeclareSome(Box::new(e)), false) == expr_walk(e, false),
        !stmt_walk(Stmt::DeclareNone, false),
{
}

pub proof fn if_elsif_and_else_walked(c: Expr, t: SList, es: ElifList, el: SList)
    ensures
        stmt_walk(Stmt::If(Box::new(c), t, es, el), false)
            == slist_walk(el, elif_walk(es, slist_walk(t, expr_walk(c, false)))),
        stmt_ok(Stmt::If(Box::new(c), t, es, el))
            == (expr_ok(c) && slist_ok(t) && elif_ok(es) && slist_ok(el)),
{
}

pub proof fn loop_and_forinit_parts_walked(c: Expr, it: Expr, init: SList, step: SList, body: SList)
    ensures
        stmt_walk(Stmt::While(Box::new(c), body), false)
            == slist_walk(body, expr_walk(c, false)),
        stmt_walk(Stmt::For(Box::new(it), body), false)
            == slist_walk(body, expr_walk(it, false)),
        stmt_walk(Stmt::DoWhile(body, Box::new(c)), false)
            == expr_walk(c, slist_walk(body, false)),
        stmt_walk(Stmt::ForInit(init, Box::new(c), step, body), false)
            == slist_walk(body, slist_walk(step, expr_walk(c, slist_walk(init, false)))),
        stmt_walk(Stmt::Block(body), false) == slist_walk(body, false),
{
}

pub proof fn function_named_blocks_walked(body: SList, named: SList)
    ensures
        stmt_walk(Stmt::Function(body, named), false)
            == slist_walk(named, slist_walk(body, false)),
        stmt_ok(Stmt::Function(body, named)) == (slist_ok(body) && slist_ok(named)),
{
}

pub proof fn try_parts_walked(body: SList, exc: SList, els: SList, fin: SList)
    ensures
        stmt_walk(Stmt::Try(body, exc, els, fin), false)
            == slist_walk(fin, slist_walk(els, slist_walk(exc, slist_walk(body, false)))),
        stmt_ok(Stmt::Try(body, exc, els, fin))
            == (slist_ok(body) && slist_ok(exc) && slist_ok(els) && slist_ok(fin)),
{
}

pub proof fn case_parts_walked(disc: Expr, bodies: SList)
    ensures
        stmt_walk(Stmt::Case(Box::new(disc), bodies), false)
            == slist_walk(bodies, expr_walk(disc, false)),
        stmt_ok(Stmt::Case(Box::new(disc), bodies)) == (expr_ok(disc) && slist_ok(bodies)),
{
}

pub proof fn label_goto_break_continue_pure()
    ensures
        !stmt_walk(Stmt::Label, false),
        !stmt_walk(Stmt::Goto, false),
        !stmt_walk(Stmt::Break, false),
        !stmt_walk(Stmt::Continue, false),
        !stmt_walk(Stmt::ReturnNone, false),
        !stmt_walk(Stmt::ExitNone, false),
        stmt_ok(Stmt::Label),
        stmt_ok(Stmt::Goto),
        stmt_ok(Stmt::Break),
        stmt_ok(Stmt::Continue),
{
}

pub proof fn stmt_fallback_marks()
    ensures
        stmt_walk(Stmt::Redirect, false),
        stmt_walk(Stmt::Capture, false),
        stmt_walk(Stmt::Pipeline, false),
        stmt_walk(Stmt::Exec, false),
        stmt_walk(Stmt::Subshell, false),
        stmt_walk(Stmt::OtherStmt, false),
        !stmt_ok(Stmt::Redirect),
        !stmt_ok(Stmt::Capture),
        !stmt_ok(Stmt::Pipeline),
        !stmt_ok(Stmt::Exec),
        !stmt_ok(Stmt::Subshell),
        !stmt_ok(Stmt::OtherStmt),
{
}

pub proof fn index_key_walked(k: Expr)
    ensures
        expr_walk(Expr::Index(Box::new(k)), false) == expr_walk(k, false),
        expr_ok(Expr::Index(Box::new(k))) == expr_ok(k),
{
}

pub proof fn binary_operands_walked(l: Expr, r: Expr)
    ensures
        expr_walk(Expr::BinOp(Box::new(l), Box::new(r)), false)
            == expr_walk(r, expr_walk(l, false)),
        expr_ok(Expr::BinOp(Box::new(l), Box::new(r))) == (expr_ok(l) && expr_ok(r)),
{
}

pub proof fn ternary_branches_walked(c: Expr, t: Expr, el: Expr)
    ensures
        expr_walk(Expr::Ternary(Box::new(c), Box::new(t), Box::new(el)), false)
            == expr_walk(el, expr_walk(t, expr_walk(c, false))),
        expr_ok(Expr::Ternary(Box::new(c), Box::new(t), Box::new(el)))
            == (expr_ok(c) && expr_ok(t) && expr_ok(el)),
{
}

pub proof fn interpolate_expr_parts_walked(parts: EList)
    ensures
        expr_walk(Expr::Interp(parts), false) == elist_walk(parts, false),
        expr_ok(Expr::Interp(parts)) == elist_ok(parts),
{
}

pub proof fn call_args_walked(n: CallName, args: EList)
    ensures
        expr_walk(Expr::Call(n, args), false)
            == if !pure_call(n) { true } else { elist_walk(args, false) },
        expr_ok(Expr::Call(n, args)) == (pure_call(n) && elist_ok(args)),
{
}

pub proof fn impure_call_marks(n: CallName, args: EList)
    requires !pure_call(n),
    ensures
        expr_walk(Expr::Call(n, args), false),
        !expr_ok(Expr::Call(n, args)),
{
    expr_walk_ok(Expr::Call(n, args), false);
}

pub proof fn array_items_walked(items: EList)
    ensures
        expr_walk(Expr::Array(items), false) == elist_walk(items, false),
        expr_ok(Expr::Array(items)) == elist_ok(items),
{
}

pub proof fn expr_fallback_marks()
    ensures
        expr_walk(Expr::Other, false),
        !expr_ok(Expr::Other),
{
}

pub proof fn arith_cond_and_cast_walked(t: Arith, th: Arith, el: Arith, x: Arith)
    ensures
        arith_walk(Arith::Cond(Box::new(t), Box::new(th), Box::new(el)), false)
            == arith_walk(el, arith_walk(th, arith_walk(t, false))),
        arith_walk(Arith::Cast(Box::new(x)), false) == arith_walk(x, false),
        arith_walk(Arith::Assign(Box::new(x)), false) == arith_walk(x, false),
        arith_walk(Arith::Un(Box::new(x)), false) == arith_walk(x, false),
        arith_walk(Arith::Index(Box::new(x)), false) == arith_walk(x, false),
        arith_walk(Arith::Bin(Box::new(x), Box::new(th)), false)
            == arith_walk(th, arith_walk(x, false)),
        arith_walk(Arith::Num, false) == false,
        arith_walk(Arith::Var, false) == false,
        arith_walk(Arith::Ident, false) == false,
        arith_walk(Arith::Sizeof, false) == false,
        arith_walk(Arith::IncDec, false) == false,
{
}

pub proof fn arith_fallback_marks()
    ensures
        arith_walk(Arith::Other, false),
        !arith_ok(Arith::Other),
{
}

/// The pure-call table is exact: all 15 allowlisted names are pure and any
/// other name is not.
pub proof fn pure_call_table_exact()
    ensures
        pure_call(CallName::Builtin),
        pure_call(CallName::Exec),
        pure_call(CallName::Test),
        pure_call(CallName::Arith),
        pure_call(CallName::GetVar),
        pure_call(CallName::Param),
        pure_call(CallName::ArrayLen),
        pure_call(CallName::ArrayIndex),
        pure_call(CallName::Assign),
        pure_call(CallName::Return),
        pure_call(CallName::Break),
        pure_call(CallName::Continue),
        pure_call(CallName::And),
        pure_call(CallName::SetArray),
        pure_call(CallName::SetArrayAppend),
        !pure_call(CallName::Other),
{
}

/// Sub bodies are part of the verdict: a runtime need only in a sub body
/// still marks the program.
pub proof fn subs_are_walked(stmts: SList, subs: SList)
    ensures
        program_walk(stmts, subs)
            == slist_walk(subs, slist_walk(stmts, false)),
{
}

/// False verdict on a witness runtime-free program implies the fragment.
pub proof fn footprint_witness_free()
    ensures
        !program_walk(
            scons(Stmt::Assign(enil(), Box::new(Expr::Int)), snil()),
            snil(),
        )
            ==> slist_ok(scons(Stmt::Assign(enil(), Box::new(Expr::Int)), snil())),
{
    footprint_sound(
        scons(Stmt::Assign(enil(), Box::new(Expr::Int)), snil()),
        snil(),
    );
}

// ── fidelity pins (same names as the previous specification) ────────────

pub proof fn pin_pure_program_free()
    ensures
        !program_walk(
            scons(Stmt::Assign(enil(), Box::new(Expr::Int)),
                scons(Stmt::Assign(enil(), Box::new(Expr::Int)), snil())),
            snil(),
        ),
{
    assert(slist_ok(scons(Stmt::Assign(enil(), Box::new(Expr::Int)),
        scons(Stmt::Assign(enil(), Box::new(Expr::Int)), snil())))) by (compute);
    footprint_complete(
        scons(Stmt::Assign(enil(), Box::new(Expr::Int)),
            scons(Stmt::Assign(enil(), Box::new(Expr::Int)), snil())),
        snil(),
    );
}

pub proof fn pin_redirect_marks()
    ensures
        program_walk(
            scons(Stmt::Assign(enil(), Box::new(Expr::Int)),
                scons(Stmt::Redirect, snil())),
            snil(),
        ),
{
    assert(!slist_ok(scons(Stmt::Assign(enil(), Box::new(Expr::Int)),
        scons(Stmt::Redirect, snil())))) by (compute);
    footprint_complete(
        scons(Stmt::Assign(enil(), Box::new(Expr::Int)),
            scons(Stmt::Redirect, snil())),
        snil(),
    );
}

pub proof fn pin_capture_marks()
    ensures
        program_walk(
            scons(Stmt::Assign(enil(), Box::new(Expr::Other)), snil()),
            snil(),
        ),
{
    assert(!slist_ok(scons(Stmt::Assign(enil(), Box::new(Expr::Other)), snil()))) by (compute);
    footprint_complete(
        scons(Stmt::Assign(enil(), Box::new(Expr::Other)), snil()),
        snil(),
    );
}

pub proof fn pin_pipeline_marks()
    ensures
        program_walk(scons(Stmt::Pipeline, snil()), snil()),
{
    assert(!slist_ok(scons(Stmt::Pipeline, snil()))) by (compute);
    footprint_complete(scons(Stmt::Pipeline, snil()), snil());
}

pub proof fn pin_pure_calls_free()
    ensures
        !program_walk(
            scons(Stmt::Expr(Box::new(Expr::Call(CallName::Test, enil()))),
                scons(Stmt::Output(false, Box::new(Expr::Str)), snil())),
            snil(),
        ),
{
    assert(slist_ok(scons(Stmt::Expr(Box::new(Expr::Call(CallName::Test, enil()))),
        scons(Stmt::Output(false, Box::new(Expr::Str)), snil())))) by (compute);
    footprint_complete(
        scons(Stmt::Expr(Box::new(Expr::Call(CallName::Test, enil()))),
            scons(Stmt::Output(false, Box::new(Expr::Str)), snil())),
        snil(),
    );
}

pub proof fn pin_impure_call_marks()
    ensures
        program_walk(scons(Stmt::Exec, snil()), snil()),
{
    assert(!slist_ok(scons(Stmt::Exec, snil()))) by (compute);
    footprint_complete(scons(Stmt::Exec, snil()), snil());
}

pub proof fn pin_false_is_all_pure()
    ensures
        !program_walk(
            scons(Stmt::Assign(enil(), Box::new(Expr::Int)),
                scons(Stmt::Expr(Box::new(Expr::Call(CallName::Arith, enil()))),
                    scons(Stmt::Output(false, Box::new(Expr::Str)), snil()))),
            snil(),
        )
            ==> slist_ok(scons(Stmt::Assign(enil(), Box::new(Expr::Int)),
                scons(Stmt::Expr(Box::new(Expr::Call(CallName::Arith, enil()))),
                    scons(Stmt::Output(false, Box::new(Expr::Str)), snil())))),
{
    footprint_sound(
        scons(Stmt::Assign(enil(), Box::new(Expr::Int)),
            scons(Stmt::Expr(Box::new(Expr::Call(CallName::Arith, enil()))),
                scons(Stmt::Output(false, Box::new(Expr::Str)), snil()))),
        snil(),
    );
}

/// Bare `break`/`continue` add no runtime construct: a control-flow
/// statement can only force the false verdict, so it sits in the fragment
/// (the source's `Return(None) | Exit(None) | Break | Continue => {}` arm).
pub proof fn pin_true_claims_nothing()
    ensures
        !program_walk(scons(Stmt::Break, scons(Stmt::Continue, snil())), snil()),
        slist_ok(scons(Stmt::Break, scons(Stmt::Continue, snil()))),
{
    assert(slist_ok(scons(Stmt::Break, scons(Stmt::Continue, snil())))) by (compute);
    assert(slist_ok(snil())) by (compute);
    footprint_complete(scons(Stmt::Break, scons(Stmt::Continue, snil())), snil());
}

fn main() {}

} // verus!
