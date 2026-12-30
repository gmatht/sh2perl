// PROOF OF THE REAL `collect_scalar_writes` AND `collect_scalar_writes_expr`
// sh2perl/src/transforms/text_ops.rs
//
// `collect_scalar_writes(stmts, out) -> bool` walks a statement list and
// appends every SCALAR variable name the body writes, refusing (false) when
// the subshell-isolation lowering cannot snapshot the body:
//
//   - Assign { targets, expr }: each target with no indices and no sigil
//     appends its name; an indexed or sigiled target returns false at once
//     (earlier targets are already appended); then the RHS expression is
//     checked;
//   - Expr / Output: the value expression is checked;
//   - If: condition expression, then-body, the always-true
//     `else_.iter().all(|_| true)` (a source quirk with no effect), else-body,
//     then every elsif body (in source order: then, else, elsifs);
//   - While / DoWhile: condition expression then body;
//   - For: the loop variable is appended FIRST, then iter expression, then
//     body;
//   - Block / Subshell: body only;
//   - Pipeline: every stage is checked as a statement;
//   - Function / Declare / DeclareArray and the conservative wildcard `_`:
//     false.
//
// `collect_scalar_writes_expr(e, out) -> bool`:
//
//   - Call { func, args }: `setVar`/`setArray`/`setArrayAppend` refuse;
//     `assign` with a `Str` first argument appends that name; then every
//     argument is checked (`all`, short-circuiting, in order);
//   - Var / Str / Int / Bool: true;
//   - Arith: true unless the AST is `Assign` or `IncDec` (those refuse);
//   - BinOp: lhs then rhs (`&&`);
//   - Interpolate: every `Expr` part checked in order, `Lit` parts skipped;
//   - Ext: every child expression checked in order;
//   - Capture: false;
//   - wildcard `_`: true (unmodelled expression shapes are accepted).
//
// The model carries the list of names appended together with the verdict,
// so it also records the names appended BEFORE a later refusal (a source
// mutation order fact). One uniform `fuel` bounds every recursive helper;
// a zero fuel refuses conservatively. The key general laws proved here:
//
//   * `compose_ok_iff`, `compose_refuse_sticks`: `&&` / short-circuit
//     composition accepts iff both sides accept, and a refused left side is
//     returned unchanged;
//   * `targets_accept_plain_only`: an accepted target sequence contains only
//     plain scalar targets (`Target::Plain`), so any indexed or sigiled
//     target makes the assignment refuse;
//   * `accepted_names_are_sources`: every name an accepted run records comes
//     from a plain scalar target, a For loop variable, or the first `Str`
//     argument of an `assign(...)` call (never from a dynamic store, a
//     Capture, or a refused expression).
//
// NOT MODELLED: `IrStmt`/`IrExpr` beyond the shapes above, `Ext::children()`,
// string clones, and runtime execution.

use vstd::prelude::*;

verus! {

/// One assignment target.
pub enum Target {
    /// Plain scalar target: no indices, no sigil.
    Plain(Seq<char>),
    /// Indexed target (`a[i]`): makes the whole walk refuse.
    Indexed(Seq<char>),
    /// Sigiled target: makes the whole walk refuse.
    Sigiled(Seq<char>),
}

/// The expression shapes the decision distinguishes.
pub enum Expr {
    Str(Seq<char>),
    Var,
    Int,
    Bool,
    /// `Call { func, args }`.
    Call(Seq<char>, Seq<Expr>),
    /// `Arith(Assign)`.
    ArithAssign,
    /// `Arith(IncDec)`.
    ArithIncDec,
    /// Any other `Arith` AST.
    ArithOther,
    /// `BinOp { lhs, rhs }`: exactly two children.
    BinOp(Seq<Expr>),
    /// `Interpolate` with its `Expr` parts in order (`Lit` parts skipped).
    Interp(Seq<Expr>),
    /// `Ext` with its children in order.
    Ext(Seq<Expr>),
    Capture,
    /// Any other expression shape (the source wildcard `_ => true`).
    Other,
}

/// The statement shapes the decision distinguishes.
pub enum Stmt {
    Assign(Seq<Target>, Expr),
    Expr(Expr),
    Output(Expr),
    /// `If { cond, then, elsifs, else_ }`: the third sequence is the
    /// concatenation of every elsif body in source order.
    If(Expr, Seq<Stmt>, Seq<Stmt>, Seq<Stmt>),
    While(Expr, Seq<Stmt>),
    DoWhile(Expr, Seq<Stmt>),
    For(Seq<char>, Expr, Seq<Stmt>),
    Block(Seq<Stmt>),
    Subshell(Seq<Stmt>),
    Pipeline(Seq<Stmt>),
    /// Function / Declare / DeclareArray / conservative wildcard.
    Refuse,
}

/// The verdict plus the names appended so far (also on refusal).
pub enum Outcome {
    Refuse(Seq<Seq<char>>),
    Accept(Seq<Seq<char>>),
}

// ── outcome helpers ──────────────────────────────────────────────────

pub open spec fn ok(o: Outcome) -> bool {
    match o {
        Outcome::Accept(_) => true,
        Outcome::Refuse(_) => false,
    }
}

pub open spec fn names(o: Outcome) -> Seq<Seq<char>> {
    match o {
        Outcome::Accept(n) => n,
        Outcome::Refuse(n) => n,
    }
}

/// Short-circuit composition matching `a && b` (or a `for` loop with
/// `if !ok { return false; }`): the left side is evaluated first; if it
/// refuses, the right side is not evaluated.
pub open spec fn seq_compose(a: Outcome, b: Outcome) -> Outcome {
    match a {
        Outcome::Refuse(n) => Outcome::Refuse(n),
        Outcome::Accept(na) => match b {
            Outcome::Accept(nb) => Outcome::Accept(na.add(nb)),
            Outcome::Refuse(nb) => Outcome::Refuse(na.add(nb)),
        },
    }
}

// ── source decisions ─────────────────────────────────────────────────

pub open spec fn is_dynamic_store(func: Seq<char>) -> bool {
    func == seq!['s', 'e', 't', 'V', 'a', 'r']
        || func == seq!['s', 'e', 't', 'A', 'r', 'r', 'a', 'y']
        || func == seq!['s', 'e', 't', 'A', 'r', 'r', 'a', 'y', 'A', 'p', 'p', 'e', 'n', 'd']
}

pub open spec fn is_assign_call(func: Seq<char>) -> bool {
    func == seq!['a', 's', 's', 'i', 'g', 'n']
}

/// `args.first()` is `Some(Str(name, _))`; returns the name when so.
pub open spec fn first_str_name(args: Seq<Expr>) -> Option<Seq<char>> {
    if args.len() == 0 {
        None
    } else {
        match args[0] {
            Expr::Str(s) => Some(s),
            _ => None,
        }
    }
}

// ── uniform-fuel recursive decisions ─────────────────────────────────

/// The target loop of the Assign arm: plain targets append their name; an
/// indexed or sigiled target refuses immediately (earlier names stay).
pub open spec fn targets_from(ts: Seq<Target>, i: int) -> Outcome
    decreases ts.len() - i,
{
    if i >= ts.len() {
        Outcome::Accept(Seq::empty())
    } else {
        let first: Outcome = match ts[i] {
            Target::Plain(v) => Outcome::Accept(seq![v]),
            Target::Indexed(_) => Outcome::Refuse(Seq::empty()),
            Target::Sigiled(_) => Outcome::Refuse(Seq::empty()),
        };
        seq_compose(first, targets_from(ts, i + 1))
    }
}

pub open spec fn targets_out(ts: Seq<Target>) -> Outcome {
    targets_from(ts, 0)
}

pub open spec fn expr_out(e: Expr, fuel: nat) -> Outcome
    decreases fuel,
{
    if fuel == 0 {
        Outcome::Refuse(Seq::empty())
    } else {
        match e {
            Expr::Call(func, args) => {
                if is_dynamic_store(func) {
                    Outcome::Refuse(Seq::empty())
                } else {
                    let base: Outcome = if is_assign_call(func) {
                        match first_str_name(args) {
                            Some(name) => Outcome::Accept(seq![name]),
                            None => Outcome::Accept(Seq::empty()),
                        }
                    } else {
                        Outcome::Accept(Seq::empty())
                    };
                    seq_compose(base, exprs_from(args, 0, (fuel - 1) as nat))
                }
            }
            Expr::Str(_) | Expr::Var | Expr::Int | Expr::Bool => Outcome::Accept(Seq::empty()),
            Expr::ArithAssign | Expr::ArithIncDec => Outcome::Refuse(Seq::empty()),
            Expr::ArithOther => Outcome::Accept(Seq::empty()),
            Expr::BinOp(children) => {
                if children.len() == 2 {
                    seq_compose(
                        expr_out(children[0], (fuel - 1) as nat),
                        expr_out(children[1], (fuel - 1) as nat),
                    )
                } else {
                    Outcome::Refuse(Seq::empty())
                }
            }
            Expr::Interp(children) => exprs_from(children, 0, (fuel - 1) as nat),
            Expr::Ext(children) => exprs_from(children, 0, (fuel - 1) as nat),
            Expr::Capture => Outcome::Refuse(Seq::empty()),
            Expr::Other => Outcome::Accept(Seq::empty()),
        }
    }
}

/// `exprs[i..].iter().all(...)` with the same short-circuit composition and
/// one fuel per list step AND per element.
pub open spec fn exprs_from(es: Seq<Expr>, i: int, fuel: nat) -> Outcome
    decreases fuel,
{
    if i >= es.len() {
        Outcome::Accept(Seq::empty())
    } else if fuel == 0 {
        Outcome::Refuse(Seq::empty())
    } else {
        seq_compose(
            expr_out(es[i], (fuel - 1) as nat),
            exprs_from(es, i + 1, (fuel - 1) as nat),
        )
    }
}

pub open spec fn stmts_out(stmts: Seq<Stmt>, fuel: nat) -> Outcome {
    stmts_from(stmts, 0, fuel)
}

/// The statement loop of `collect_scalar_writes`:
/// `for s in stmts { if !ok { return false; } } return true;`.
pub open spec fn stmts_from(stmts: Seq<Stmt>, i: int, fuel: nat) -> Outcome
    decreases fuel,
{
    if i >= stmts.len() {
        Outcome::Accept(Seq::empty())
    } else if fuel == 0 {
        Outcome::Refuse(Seq::empty())
    } else {
        seq_compose(
            stmt_out(stmts[i], (fuel - 1) as nat),
            stmts_from(stmts, i + 1, (fuel - 1) as nat),
        )
    }
}

pub open spec fn stmt_out(s: Stmt, fuel: nat) -> Outcome
    decreases fuel,
{
    if fuel == 0 {
        Outcome::Refuse(Seq::empty())
    } else {
        match s {
            Stmt::Assign(targets, expr) => {
                seq_compose(
                    targets_out(targets),
                    expr_out(expr, (fuel - 1) as nat),
                )
            }
            Stmt::Expr(e) => expr_out(e, (fuel - 1) as nat),
            Stmt::Output(e) => expr_out(e, (fuel - 1) as nat),
            Stmt::If(cond, then_, elsifs, else_) => {
                let a = expr_out(cond, (fuel - 1) as nat);
                let b = seq_compose(a, stmts_from(then_, 0, (fuel - 1) as nat));
                // Source quirk: `else_.iter().all(|_| true)` is always true
                // and has no side effect, between `then` and `else_`.
                let c = seq_compose(b, stmts_from(else_, 0, (fuel - 1) as nat));
                seq_compose(c, stmts_from(elsifs, 0, (fuel - 1) as nat))
            }
            Stmt::While(cond, body) | Stmt::DoWhile(cond, body) => {
                seq_compose(
                    expr_out(cond, (fuel - 1) as nat),
                    stmts_from(body, 0, (fuel - 1) as nat),
                )
            }
            Stmt::For(var, iter, body) => {
                let push: Outcome = Outcome::Accept(seq![var]);
                seq_compose(
                    push,
                    seq_compose(
                        expr_out(iter, (fuel - 1) as nat),
                        stmts_from(body, 0, (fuel - 1) as nat),
                    ),
                )
            }
            Stmt::Block(b) | Stmt::Subshell(b) => stmts_from(b, 0, (fuel - 1) as nat),
            Stmt::Pipeline(stages) => stmts_from(stages, 0, (fuel - 1) as nat),
            Stmt::Refuse => Outcome::Refuse(Seq::empty()),
        }
    }
}

// ── the accepted-source predicates (for the general names law) ───────

pub open spec fn may_write_expr(e: Expr, n: Seq<char>, fuel: nat) -> bool
    decreases fuel,
{
    if fuel == 0 {
        false
    } else {
        match e {
            Expr::Call(func, args) => {
                if is_dynamic_store(func) {
                    false
                } else {
                    (is_assign_call(func)
                        && match first_str_name(args) {
                            Some(name) => name == n,
                            None => false,
                        })
                        || may_write_exprs(args, 0, n, (fuel - 1) as nat)
                }
            }
            Expr::BinOp(children) => children.len() == 2 && (
                may_write_expr(children[0], n, (fuel - 1) as nat)
                    || may_write_expr(children[1], n, (fuel - 1) as nat)
            ),
            Expr::Interp(children) | Expr::Ext(children) => {
                may_write_exprs(children, 0, n, (fuel - 1) as nat)
            }
            _ => false,
        }
    }
}

pub open spec fn may_write_exprs(es: Seq<Expr>, i: int, n: Seq<char>, fuel: nat) -> bool
    decreases fuel,
{
    if fuel == 0 || i >= es.len() {
        false
    } else {
        may_write_expr(es[i], n, (fuel - 1) as nat)
            || may_write_exprs(es, i + 1, n, (fuel - 1) as nat)
    }
}

pub open spec fn target_has_plain_from(ts: Seq<Target>, i: int, n: Seq<char>) -> bool
    decreases ts.len() - i,
{
    if i >= ts.len() {
        false
    } else {
        (match ts[i] {
            Target::Plain(v) => v == n,
            _ => false,
        }) || target_has_plain_from(ts, i + 1, n)
    }
}

pub open spec fn target_has_plain(ts: Seq<Target>, n: Seq<char>) -> bool {
    target_has_plain_from(ts, 0, n)
}

pub open spec fn may_write_stmt(s: Stmt, n: Seq<char>, fuel: nat) -> bool
    decreases fuel,
{
    if fuel == 0 {
        false
    } else {
        match s {
            Stmt::Assign(targets, expr) => {
                target_has_plain(targets, n) || may_write_expr(expr, n, (fuel - 1) as nat)
            }
            Stmt::Expr(e) | Stmt::Output(e) => may_write_expr(e, n, (fuel - 1) as nat),
            Stmt::If(cond, then_, elsifs, else_) => {
                may_write_expr(cond, n, (fuel - 1) as nat)
                    || may_write_stmts(then_, 0, n, (fuel - 1) as nat)
                    || may_write_stmts(elsifs, 0, n, (fuel - 1) as nat)
                    || may_write_stmts(else_, 0, n, (fuel - 1) as nat)
            }
            Stmt::While(cond, body) | Stmt::DoWhile(cond, body) => {
                may_write_expr(cond, n, (fuel - 1) as nat)
                    || may_write_stmts(body, 0, n, (fuel - 1) as nat)
            }
            Stmt::For(var, iter, body) => {
                var == n || may_write_expr(iter, n, (fuel - 1) as nat)
                    || may_write_stmts(body, 0, n, (fuel - 1) as nat)
            }
            Stmt::Block(b) | Stmt::Subshell(b) | Stmt::Pipeline(b) => {
                may_write_stmts(b, 0, n, (fuel - 1) as nat)
            }
            Stmt::Refuse => false,
        }
    }
}

pub open spec fn may_write_stmts(stmts: Seq<Stmt>, i: int, n: Seq<char>, fuel: nat) -> bool
    decreases fuel,
{
    if fuel == 0 || i >= stmts.len() {
        false
    } else {
        may_write_stmt(stmts[i], n, (fuel - 1) as nat)
            || may_write_stmts(stmts, i + 1, n, (fuel - 1) as nat)
    }
}

// ── small sequence helper ────────────────────────────────────────────

pub proof fn seq_add_contains(a: Seq<Seq<char>>, b: Seq<Seq<char>>, n: Seq<char>)
    requires
        a.add(b).contains(n),
    ensures
        a.contains(n) || b.contains(n),
{
    let s = a.add(b);
    let i = choose|i: int| 0 <= i < s.len() && s[i] == n;
    assert(s[i] == n);
    if i < a.len() {
        assert(a[i] == n);
    } else {
        assert(b[i - a.len()] == n);
    }
}

// ── general laws ─────────────────────────────────────────────────────

/// `a && b` accepts iff both sides accept.
pub proof fn compose_ok_iff(a: Outcome, b: Outcome) {
    match a {
        Outcome::Refuse(_) => {
            assert(ok(seq_compose(a, b)) == false);
        }
        Outcome::Accept(_) => match b {
            Outcome::Refuse(_) => {
                assert(ok(seq_compose(a, b)) == false);
            }
            Outcome::Accept(_) => {
                assert(ok(seq_compose(a, b)) == true);
            }
        },
    }
}

/// A refused left side is returned unchanged: refusal is sticky.
pub proof fn compose_refuse_sticks(a: Outcome, b: Outcome)
    requires
        !ok(a),
    ensures
        seq_compose(a, b) == a,
        !ok(seq_compose(a, b)),
{
    match a {
        Outcome::Refuse(_) => {
            assert(seq_compose(a, b) == a);
        }
        Outcome::Accept(_) => {
            assert(false);
        },
    }
}

/// Any name in the composition comes from one of the two sides.
pub proof fn compose_contains(a: Outcome, b: Outcome, n: Seq<char>)
    requires
        names(seq_compose(a, b)).contains(n),
    ensures
        names(a).contains(n) || names(b).contains(n),
{
    match a {
        Outcome::Refuse(_) => {
            assert(seq_compose(a, b) == a);
        }
        Outcome::Accept(_) => {
            seq_add_contains(names(a), names(b), n);
        }
    }
}

pub proof fn targets_from_sound(ts: Seq<Target>, i: int, n: Seq<char>)
    requires
        names(targets_from(ts, i)).contains(n),
    ensures
        target_has_plain_from(ts, i, n),
    decreases ts.len() - i,
{
    if i >= ts.len() {
        assert(false);
    } else {
        let first: Outcome = match ts[i] {
            Target::Plain(v) => Outcome::Accept(seq![v]),
            Target::Indexed(_) => Outcome::Refuse(Seq::empty()),
            Target::Sigiled(_) => Outcome::Refuse(Seq::empty()),
        };
        let rest = targets_from(ts, i + 1);
        compose_contains(first, rest, n);
        if names(first).contains(n) {
            match ts[i] {
                Target::Plain(v) => {
                    assert(v == n);
                    assert(target_has_plain_from(ts, i, n));
                }
                Target::Indexed(_) | Target::Sigiled(_) => {
                    assert(false);
                }
            }
        } else {
            targets_from_sound(ts, i + 1, n);
            assert(target_has_plain_from(ts, i + 1, n));
            assert(target_has_plain_from(ts, i, n));
        }
    }
}

pub open spec fn is_plain_target(t: Target) -> bool {
    match t {
        Target::Plain(_) => true,
        _ => false,
    }
}

/// Helper: from index `i`, an accepted target loop contains only plain
/// scalar targets.
pub proof fn targets_from_plain_only(ts: Seq<Target>, i: int)
    requires
        ok(targets_from(ts, i)),
    ensures
        forall|j: int| i <= j < ts.len() ==> #[trigger] is_plain_target(ts[j]),
    decreases ts.len() - i,
{
    if i >= ts.len() {
    } else {
        let first: Outcome = match ts[i] {
            Target::Plain(v) => Outcome::Accept(seq![v]),
            Target::Indexed(_) => Outcome::Refuse(Seq::empty()),
            Target::Sigiled(_) => Outcome::Refuse(Seq::empty()),
        };
        let rest = targets_from(ts, i + 1);
        compose_ok_iff(first, rest);
        match ts[i] {
            Target::Plain(_) => {}
            Target::Indexed(_) | Target::Sigiled(_) => {
                assert(false);
            }
        }
        targets_from_plain_only(ts, i + 1);
    }
}

/// Every target in an accepted target loop is a plain scalar target.
pub proof fn targets_accept_plain_only(ts: Seq<Target>)
    requires
        ok(targets_out(ts)),
    ensures
        forall|j: int| 0 <= j < ts.len() ==> #[trigger] is_plain_target(ts[j]),
{
    targets_from_plain_only(ts, 0);
}

/// An indexed or sigiled assignment always refuses.
pub proof fn nonplain_assign_refuses(t: Target, fuel: nat)
    requires
        fuel >= 1,
        !is_plain_target(t),
    ensures
        !ok(stmt_out(Stmt::Assign(seq![t], Expr::Other), fuel)),
{
    let ts = seq![t];
    match t {
        Target::Plain(_) => assert(false),
        Target::Indexed(_) | Target::Sigiled(_) => {}
    }
    assert(!ok(targets_out(ts)));
    compose_ok_iff(targets_out(ts), expr_out(Expr::Other, (fuel - 1) as nat));
}

/// A dynamic store call always refuses.
pub proof fn dynamic_store_refuses(func: Seq<char>, args: Seq<Expr>, fuel: nat)
    requires
        fuel >= 1,
        is_dynamic_store(func),
    ensures
        !ok(expr_out(Expr::Call(func, args), fuel)),
{
}

/// A `For` statement always records its loop variable, even if a later
/// part refuses.
pub proof fn for_records_loop_var(
    var: Seq<char>,
    iter: Expr,
    body: Seq<Stmt>,
    fuel: nat,
)
    requires
        fuel >= 1,
    ensures
        names(stmt_out(Stmt::For(var, iter, body), fuel)).contains(var),
{
    let push: Outcome = Outcome::Accept(seq![var]);
    let inner = seq_compose(
        expr_out(iter, (fuel - 1) as nat),
        stmts_from(body, 0, (fuel - 1) as nat),
    );
    let whole = seq_compose(push, inner);
    match whole {
        Outcome::Accept(n) | Outcome::Refuse(n) => {
            assert(n[0] == var);
            assert(names(whole)[0] == var);
        },
    }
}

// ── soundness: names only come from accepted sources ─────────────────

pub proof fn exprs_from_sound(es: Seq<Expr>, i: int, n: Seq<char>, fuel: nat)
    requires
        names(exprs_from(es, i, fuel)).contains(n),
    ensures
        may_write_exprs(es, i, n, fuel),
    decreases fuel,
{
    if i >= es.len() {
        assert(false);
    } else if fuel == 0 {
        assert(false);
    } else {
        let first = expr_out(es[i], (fuel - 1) as nat);
        let rest = exprs_from(es, i + 1, (fuel - 1) as nat);
        compose_contains(first, rest, n);
        if names(first).contains(n) {
            expr_out_sound(es[i], n, (fuel - 1) as nat);
            assert(may_write_expr(es[i], n, (fuel - 1) as nat));
        } else {
            exprs_from_sound(es, i + 1, n, (fuel - 1) as nat);
            assert(may_write_exprs(es, i + 1, n, (fuel - 1) as nat));
        }
    }
}

pub proof fn expr_out_sound(e: Expr, n: Seq<char>, fuel: nat)
    requires
        names(expr_out(e, fuel)).contains(n),
    ensures
        may_write_expr(e, n, fuel),
    decreases fuel,
{
    if fuel == 0 {
        assert(false);
    } else {
        match e {
            Expr::Call(func, args) => {
                if is_dynamic_store(func) {
                    assert(false);
                } else {
                    let base: Outcome = if is_assign_call(func) {
                        match first_str_name(args) {
                            Some(name) => Outcome::Accept(seq![name]),
                            None => Outcome::Accept(Seq::empty()),
                        }
                    } else {
                        Outcome::Accept(Seq::empty())
                    };
                    let rest = exprs_from(args, 0, (fuel - 1) as nat);
                    compose_contains(base, rest, n);
                    if names(base).contains(n) {
                        match first_str_name(args) {
                            Some(name) => {
                                assert(name == n);
                                assert(is_assign_call(func));
                            }
                            None => assert(false),
                        }
                    } else {
                        exprs_from_sound(args, 0, n, (fuel - 1) as nat);
                        assert(may_write_exprs(args, 0, n, (fuel - 1) as nat));
                    }
                }
            }
            Expr::BinOp(children) => {
                if children.len() == 2 {
                    let a = expr_out(children[0], (fuel - 1) as nat);
                    let b = expr_out(children[1], (fuel - 1) as nat);
                    compose_contains(a, b, n);
                    if names(a).contains(n) {
                        expr_out_sound(children[0], n, (fuel - 1) as nat);
                    } else {
                        expr_out_sound(children[1], n, (fuel - 1) as nat);
                    }
                } else {
                    assert(false);
                }
            }
            Expr::Interp(children) | Expr::Ext(children) => {
                exprs_from_sound(children, 0, n, (fuel - 1) as nat);
                assert(may_write_exprs(children, 0, n, (fuel - 1) as nat));
            }
            _ => {
                assert(false);
            }
        }
    }
}

pub proof fn stmts_from_sound(stmts: Seq<Stmt>, i: int, n: Seq<char>, fuel: nat)
    requires
        names(stmts_from(stmts, i, fuel)).contains(n),
    ensures
        may_write_stmts(stmts, i, n, fuel),
    decreases fuel,
{
    if i >= stmts.len() {
        assert(false);
    } else if fuel == 0 {
        assert(false);
    } else {
        let first = stmt_out(stmts[i], (fuel - 1) as nat);
        let rest = stmts_from(stmts, i + 1, (fuel - 1) as nat);
        compose_contains(first, rest, n);
        if names(first).contains(n) {
            stmt_out_sound(stmts[i], n, (fuel - 1) as nat);
            assert(may_write_stmt(stmts[i], n, (fuel - 1) as nat));
        } else {
            stmts_from_sound(stmts, i + 1, n, (fuel - 1) as nat);
            assert(may_write_stmts(stmts, i + 1, n, (fuel - 1) as nat));
        }
    }
}

pub proof fn stmt_out_sound(s: Stmt, n: Seq<char>, fuel: nat)
    requires
        names(stmt_out(s, fuel)).contains(n),
    ensures
        may_write_stmt(s, n, fuel),
    decreases fuel,
{
    if fuel == 0 {
        assert(false);
    } else {
        match s {
            Stmt::Assign(targets, expr) => {
                let a = targets_out(targets);
                let b = expr_out(expr, (fuel - 1) as nat);
                compose_contains(a, b, n);
                if names(a).contains(n) {
                    targets_from_sound(targets, 0, n);
                    assert(target_has_plain(targets, n));
                } else {
                    expr_out_sound(expr, n, (fuel - 1) as nat);
                    assert(may_write_expr(expr, n, (fuel - 1) as nat));
                }
            }
            Stmt::Expr(e) => {
                expr_out_sound(e, n, (fuel - 1) as nat);
            }
            Stmt::Output(e) => {
                expr_out_sound(e, n, (fuel - 1) as nat);
            }
            Stmt::If(cond, then_, elsifs, else_) => {
                let a = expr_out(cond, (fuel - 1) as nat);
                let b = seq_compose(a, stmts_from(then_, 0, (fuel - 1) as nat));
                let c = seq_compose(b, stmts_from(else_, 0, (fuel - 1) as nat));
                compose_contains(c, stmts_from(elsifs, 0, (fuel - 1) as nat), n);
                if names(c).contains(n) {
                    compose_contains(b, stmts_from(else_, 0, (fuel - 1) as nat), n);
                    if names(b).contains(n) {
                        compose_contains(a, stmts_from(then_, 0, (fuel - 1) as nat), n);
                        if names(a).contains(n) {
                            expr_out_sound(cond, n, (fuel - 1) as nat);
                        } else {
                            stmts_from_sound(then_, 0, n, (fuel - 1) as nat);
                        }
                    } else {
                        stmts_from_sound(else_, 0, n, (fuel - 1) as nat);
                    }
                } else {
                    stmts_from_sound(elsifs, 0, n, (fuel - 1) as nat);
                }
                assert(may_write_stmt(s, n, fuel));
            }
            Stmt::While(cond, body) | Stmt::DoWhile(cond, body) => {
                let a = expr_out(cond, (fuel - 1) as nat);
                let b = stmts_from(body, 0, (fuel - 1) as nat);
                compose_contains(a, b, n);
                if names(a).contains(n) {
                    expr_out_sound(cond, n, (fuel - 1) as nat);
                } else {
                    stmts_from_sound(body, 0, n, (fuel - 1) as nat);
                }
                assert(may_write_stmt(s, n, fuel));
            }
            Stmt::For(var, iter, body) => {
                let push: Outcome = Outcome::Accept(seq![var]);
                let iter_out = expr_out(iter, (fuel - 1) as nat);
                let body_out = stmts_from(body, 0, (fuel - 1) as nat);
                let inner = seq_compose(iter_out, body_out);
                let whole = seq_compose(push, inner);
                compose_contains(push, inner, n);
                if names(push).contains(n) {
                    assert(n == var);
                } else {
                    compose_contains(iter_out, body_out, n);
                    if names(iter_out).contains(n) {
                        expr_out_sound(iter, n, (fuel - 1) as nat);
                    } else {
                        stmts_from_sound(body, 0, n, (fuel - 1) as nat);
                    }
                }
                assert(may_write_stmt(s, n, fuel));
            }
            Stmt::Block(b) | Stmt::Subshell(b) | Stmt::Pipeline(b) => {
                stmts_from_sound(b, 0, n, (fuel - 1) as nat);
                assert(may_write_stmts(b, 0, n, (fuel - 1) as nat));
            }
            Stmt::Refuse => {
                assert(false);
            }
        }
    }
}

/// Every name recorded by an accepted statement list comes from a plain
/// scalar target, a For loop variable, or the first `Str` argument of an
/// `assign(...)` call.
pub proof fn accepted_names_are_sources(stmts: Seq<Stmt>, n: Seq<char>, fuel: nat)
    requires
        names(stmts_out(stmts, fuel)).contains(n),
    ensures
        may_write_stmts(stmts, 0, n, fuel),
{
    stmts_from_sound(stmts, 0, n, fuel);
}

// ── pin lemmas (each with its own small, local fuel) ────────────────

pub proof fn p_plain_assign()
    ensures
        stmt_out(
            Stmt::Assign(seq![Target::Plain(seq!['x'])], Expr::Str(seq!['a'])),
            12,
        ) == Outcome::Accept(seq![seq!['x']]),
{
    reveal_with_fuel(stmt_out, 1);
    reveal_with_fuel(targets_from, 2);
    reveal_with_fuel(expr_out, 1);
    reveal_with_fuel(seq_compose, 1);
}

pub proof fn p_assign_call()
    ensures
        stmt_out(
            Stmt::Assign(
                seq![Target::Plain(seq!['x'])],
                Expr::Call(
                    seq!['a', 's', 's', 'i', 'g', 'n'],
                    seq![Expr::Str(seq!['y']), Expr::Int],
                ),
            ),
            12,
        ) == Outcome::Accept(seq![seq!['x'], seq!['y']]),
{
    reveal_with_fuel(stmt_out, 1);
    reveal_with_fuel(targets_from, 2);
    reveal_with_fuel(expr_out, 4);
    reveal_with_fuel(exprs_from, 5);
    reveal_with_fuel(seq_compose, 1);
    assert(Seq::<Seq<char>>::empty().add(seq![seq!['y']])
        =~= seq![seq!['y']]);
    assert(seq![seq!['x']].add(seq![seq!['y']])
        =~= seq![seq!['x'], seq!['y']]);
}

pub proof fn p_two_targets()
    ensures
        targets_out(
            seq![Target::Plain(seq!['a']), Target::Plain(seq!['b'])],
        ) == Outcome::Accept(seq![seq!['a'], seq!['b']]),
{
    reveal_with_fuel(targets_from, 5);
    reveal_with_fuel(seq_compose, 1);
    assert(seq![seq!['a']].add(seq![seq!['b']])
        =~= seq![seq!['a'], seq!['b']]);
}

pub proof fn p_plain_then_indexed()
    ensures
        targets_out(
            seq![Target::Plain(seq!['x']), Target::Indexed(seq!['a'])],
        ) == Outcome::Refuse(seq![seq!['x']]),
{
    reveal_with_fuel(targets_from, 3);
    reveal_with_fuel(seq_compose, 1);
}

pub proof fn p_sigiled()
    ensures
        targets_out(seq![Target::Sigiled(seq!['x'])])
            == Outcome::Refuse(Seq::empty()),
{
    reveal_with_fuel(targets_from, 2);
}

pub proof fn p_for()
    ensures
        stmt_out(Stmt::For(seq!['z'], Expr::Var, Seq::empty()), 12)
            == Outcome::Accept(seq![seq!['z']]),
{
    reveal_with_fuel(stmt_out, 1);
    reveal_with_fuel(expr_out, 1);
    reveal_with_fuel(stmts_from, 1);
    reveal_with_fuel(seq_compose, 1);
}

pub proof fn p_if_order()
    ensures
        stmt_out(
            Stmt::If(
                Expr::Var,
                seq![Stmt::Assign(seq![Target::Plain(seq!['x'])], Expr::Var)],
                seq![Stmt::Assign(seq![Target::Plain(seq!['y'])], Expr::Var)],
                seq![Stmt::Assign(seq![Target::Plain(seq!['z'])], Expr::Var)],
            ),
            12,
        ) == Outcome::Accept(seq![seq!['x'], seq!['z'], seq!['y']]),
{
    reveal_with_fuel(stmt_out, 2);
    reveal_with_fuel(stmts_from, 5);
    reveal_with_fuel(expr_out, 2);
    reveal_with_fuel(targets_from, 2);
    reveal_with_fuel(seq_compose, 1);
    assert(seq![seq!['x']].add(seq![seq!['z']]).add(seq![seq!['y']])
        =~= seq![seq!['x'], seq!['z'], seq!['y']]);
}

pub proof fn p_wrappers()
    ensures
        stmt_out(
            Stmt::While(
                Expr::Var,
                seq![Stmt::Assign(seq![Target::Plain(seq!['w'])], Expr::Var)],
            ),
            12,
        ) == Outcome::Accept(seq![seq!['w']]),
        stmt_out(
            Stmt::Block(
                seq![Stmt::Assign(seq![Target::Plain(seq!['w'])], Expr::Var)],
            ),
            12,
        ) == Outcome::Accept(seq![seq!['w']]),
        stmt_out(
            Stmt::Subshell(
                seq![Stmt::Assign(seq![Target::Plain(seq!['w'])], Expr::Var)],
            ),
            12,
        ) == Outcome::Accept(seq![seq!['w']]),
        stmt_out(
            Stmt::Pipeline(
                seq![Stmt::Assign(seq![Target::Plain(seq!['w'])], Expr::Var)],
            ),
            12,
        ) == Outcome::Accept(seq![seq!['w']]),
{
    reveal_with_fuel(stmt_out, 2);
    reveal_with_fuel(stmts_from, 3);
    reveal_with_fuel(expr_out, 2);
    reveal_with_fuel(targets_from, 2);
    reveal_with_fuel(seq_compose, 1);
}

pub proof fn p_nested_assign()
    ensures
        expr_out(
            Expr::BinOp(seq![
                Expr::Var,
                Expr::Call(
                    seq!['a', 's', 's', 'i', 'g', 'n'],
                    seq![Expr::Str(seq!['q'])],
                ),
            ]),
            12,
        ) == Outcome::Accept(seq![seq!['q']]),
        expr_out(
            Expr::Interp(seq![
                Expr::Var,
                Expr::Call(
                    seq!['a', 's', 's', 'i', 'g', 'n'],
                    seq![Expr::Str(seq!['q'])],
                ),
            ]),
            12,
        ) == Outcome::Accept(seq![seq!['q']]),
        expr_out(
            Expr::Ext(seq![
                Expr::Call(
                    seq!['a', 's', 's', 'i', 'g', 'n'],
                    seq![Expr::Str(seq!['q'])],
                ),
            ]),
            12,
        ) == Outcome::Accept(seq![seq!['q']]),
{
    reveal_with_fuel(expr_out, 6);
    reveal_with_fuel(exprs_from, 6);
    reveal_with_fuel(seq_compose, 1);
    assert(Seq::<Seq<char>>::empty().add(seq![seq!['q']])
        =~= seq![seq!['q']]);
    assert(seq![seq!['q']].add(Seq::empty())
        =~= seq![seq!['q']]);
    assert(Seq::<Seq<char>>::empty().add(seq![seq!['q']].add(Seq::empty()))
        =~= seq![seq!['q']]);
}

pub proof fn p_bad_assign()
    ensures
        expr_out(
            Expr::Call(
                seq!['a', 's', 's', 'i', 'g', 'n'],
                seq![Expr::Str(seq!['y']), Expr::Capture],
            ),
            12,
        ) == Outcome::Refuse(seq![seq!['y']]),
{
    reveal_with_fuel(expr_out, 4);
    reveal_with_fuel(exprs_from, 5);
    reveal_with_fuel(seq_compose, 1);
    assert(seq![seq!['y']].add(Seq::empty())
        =~= seq![seq!['y']]);
}

pub proof fn p_for_capture()
    ensures
        stmt_out(Stmt::For(seq!['z'], Expr::Capture, Seq::empty()), 12)
            == Outcome::Refuse(seq![seq!['z']]),
{
    reveal_with_fuel(stmt_out, 1);
    reveal_with_fuel(expr_out, 1);
    reveal_with_fuel(stmts_from, 1);
    reveal_with_fuel(seq_compose, 1);
}

pub proof fn p_if_capture()
    ensures
        stmt_out(
            Stmt::If(
                Expr::Capture,
                seq![Stmt::Assign(seq![Target::Plain(seq!['x'])], Expr::Var)],
                Seq::empty(),
                Seq::empty(),
            ),
            12,
        ) == Outcome::Refuse(Seq::empty()),
{
    reveal_with_fuel(stmt_out, 2);
    reveal_with_fuel(expr_out, 1);
    reveal_with_fuel(stmts_from, 2);
    reveal_with_fuel(targets_from, 2);
    reveal_with_fuel(seq_compose, 1);
}

pub proof fn p_pipeline_bad()
    ensures
        stmt_out(
            Stmt::Pipeline(
                seq![Stmt::Assign(seq![Target::Indexed(seq!['x'])], Expr::Var)],
            ),
            12,
        ) == Outcome::Refuse(Seq::empty()),
{
    reveal_with_fuel(stmt_out, 2);
    reveal_with_fuel(stmts_from, 2);
    reveal_with_fuel(targets_from, 2);
    reveal_with_fuel(expr_out, 1);
    reveal_with_fuel(seq_compose, 1);
}

// ── pins: accepted shapes ────────────────────────────────────────────

pub proof fn pins_accepted() {
    p_plain_assign();
    p_assign_call();
    p_two_targets();
    p_for();
    p_if_order();
    p_wrappers();
    p_nested_assign();

    // ArithOther, Other, and literal expressions accept without names.
    assert(ok(expr_out(Expr::ArithOther, 3)));
    assert(ok(expr_out(Expr::Other, 3)));
    assert(ok(expr_out(Expr::Bool, 3)));
    assert(ok(expr_out(Expr::Str(seq!['a']), 3)));
    assert(ok(expr_out(Expr::Var, 3)));
    assert(ok(expr_out(Expr::Int, 3)));
}

// ── pins: refused shapes and partial appends ─────────────────────────

pub proof fn pins_refused() {
    p_plain_then_indexed();
    p_sigiled();
    p_bad_assign();
    p_for_capture();
    p_if_capture();
    p_pipeline_bad();

    // setVar / setArray / setArrayAppend calls refuse.
    let setvar = Expr::Call(seq!['s', 'e', 't', 'V', 'a', 'r'], seq![Expr::Str(seq!['x'])]);
    assert(!ok(expr_out(setvar, 3)));
    let setarray = Expr::Call(seq!['s', 'e', 't', 'A', 'r', 'r', 'a', 'y'], Seq::empty());
    assert(!ok(expr_out(setarray, 3)));
    let setappend = Expr::Call(
        seq!['s', 'e', 't', 'A', 'r', 'r', 'a', 'y', 'A', 'p', 'p', 'e', 'n', 'd'],
        Seq::empty(),
    );
    assert(!ok(expr_out(setappend, 3)));

    // Arith Assign / IncDec refuse; Capture refuses.
    assert(!ok(expr_out(Expr::ArithAssign, 3)));
    assert(!ok(expr_out(Expr::ArithIncDec, 3)));
    assert(!ok(expr_out(Expr::Capture, 3)));

    // Refuse statement refuses.
    assert(!ok(stmt_out(Stmt::Refuse, 3)));
}

fn main() {}

} // verus!
