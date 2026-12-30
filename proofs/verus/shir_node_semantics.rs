// shir_node_semantics.rs — a small denotational semantics for shIR and the
// `arith_identity` fold restated as an equation between node meanings.
//
// This file makes no reference to bash.  It defines:
//
//   1. THE OBSERVABLE STATE of an shIR program: a tuple
//        (vars, stdout, status, files)
//      — the variable store, the bytes written to stdout, the exit status,
//        and the file store.
//
//   2. THE MEANING of each modelled node as a function on that state:
//        ⟦Skip⟧      = the state unchanged
//        ⟦Seq(a,b)⟧  = ⟦b⟧ ∘ ⟦a⟧ (an abort in `a` ends the program)
//        ⟦Assign(v,e)⟧      = write eval(e) to `v`, or abort
//        ⟦Output(e)⟧        = append eval(e) to stdout, or abort
//        ⟦WriteFile(p,e)⟧   = write eval(e) to `p`, or abort
//        ⟦Exit(e)⟧          = set status to eval(e), or abort
//        ⟦If(c,t,f)⟧        = branch on eval(c), or abort
//      where `eval` is the meaning of expressions, including `Arith(A)`.
//      A failed evaluation (`None`, e.g. divide by zero) ABORTS the program
//      with the state as it stood before the statement.
//
//   3. OBSERVATIONAL EQUIVALENCE: two programs are equivalent when their
//      observable results are equal for every initial state.  Program
//      semantics `den(st, s)` returns `Done(state)` or `Abort(state)`; the
//      observation `obs(res)` projects either outcome to the state it leaves
//      behind.  The theorem `fold_is_semantics_preserving` says
//
//          for every modelled program p, every full flag, every state s:
//              ⟦rewrite(p, full)⟧(s) = ⟦p⟧(s)
//
//      which is the rewrite-soundness statement ⟦lhs⟧ = ⟦rhs⟧ over the node
//      semantics alone.
//
//   4. THE `arith_identity` FOLD.  `simplify` is the arm-for-arm rewrite
//      of `src/transforms/arith_identity.rs::simplify_in`, with `full` the
//      `int_domain()` gate.  It is proved sound against the node semantics:
//      `eval_fold_sound` proves the fold changes no expression's value or
//      error, and `den_fold_sound` lifts that to every modelled statement.
//
// What is out of model (stated):
// - loops, functions, pipelines, redirections, subshells, and the rest of
//   `IrStmt`; the rewrite walks all of them, and their soundness follows
//   compositionally from the expression lemma, but they are not modelled
//   here.
// - concrete runtime value shapes: state values are integers, stdout and
//   files are integer sequences, and string/coercion semantics are abstracted
//   into `eval`.  The shell-level facts that make the `+ 0` rules
//   integer-only (float `-0.0`) and that make `x * 0`, `x - x` unsound
//   (operand parse/coercion fate) are domain facts about the node meaning;
//   this file proves only that the node-to-node rewrite preserves the
//   modelled meaning.
// - the meaning of the leaf `Arith(a)` as a bash expansion (the node↔bash
//   boundary) is an assumption of the semantics, not a theorem here.
// - side-effecting statement order beyond the aborts modelled above.
//
// Verus 0.2026.10.18.7d82994:
//   verus --triggers-mode silent --rlimit 40 shir_node_semantics.rs
//   -> verification results:: 30 verified, 0 errors
use vstd::prelude::*;
use vstd::map::*;

verus! {

// ── arithmetic trees: the model of ArithAst and its evaluation ─────────

pub enum Op {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Other,
}

pub enum A {
    Num(int),
    Var(int),
    Bin(Op, Box<A>, Box<A>),
    Un(Op, Box<A>),
    Cond(Box<A>, Box<A>, Box<A>),
    Other,
}

pub open spec fn num(n: int) -> A { A::Num(n) }
pub open spec fn var(i: int) -> A { A::Var(i) }
pub open spec fn bin(op: Op, l: A, r: A) -> A { A::Bin(op, Box::new(l), Box::new(r)) }
pub open spec fn cond(t: A, x: A, y: A) -> A { A::Cond(Box::new(t), Box::new(x), Box::new(y)) }

pub open spec fn apply_op(op: Op, a: int, b: int) -> Option<int> {
    match op {
        Op::Add => Option::Some(a + b),
        Op::Sub => Option::Some(a - b),
        Op::Mul => Option::Some(a * b),
        Op::Div => if b == 0 { Option::None } else { Option::Some(a / b) },
        Op::Mod => if b == 0 { Option::None } else { Option::Some(a % b) },
        Op::Other => Option::None,
    }
}

// The meaning of an arithmetic node under a variable store; `None` means
// the evaluation raises (divide by zero, unbound variable, unknown op).
pub open spec fn ev(env: Map<int, int>, a: A) -> Option<int>
    decreases a,
{
    match a {
        A::Num(n) => Option::Some(n),
        A::Var(i) => if env.dom().contains(i) {
            Option::Some(env[i])
        } else {
            Option::None
        },
        A::Bin(op, l, r) => match ev(env, *l) {
            Option::None => Option::None,
            Option::Some(x) => match ev(env, *r) {
                Option::None => Option::None,
                Option::Some(y) => apply_op(op, x, y),
            },
        },
        A::Un(op, x) => match ev(env, *x) {
            Option::None => Option::None,
            Option::Some(v) => if op == Op::Sub { Option::Some(-v) } else { Option::None },
        },
        A::Cond(t, x, y) => match ev(env, *t) {
            Option::None => Option::None,
            Option::Some(v) => if v != 0 { ev(env, *x) } else { ev(env, *y) },
        },
        A::Other => Option::None,
    }
}

// The source's `arith_no_err`: no `/` or `%` anywhere.
pub open spec fn no_err(a: A) -> bool
    decreases a,
{
    match a {
        A::Num(_) | A::Var(_) => true,
        A::Bin(op, l, r) => op != Op::Div && op != Op::Mod && no_err(*l) && no_err(*r),
        A::Un(_, x) => no_err(*x),
        A::Cond(t, x, y) => no_err(*t) && no_err(*x) && no_err(*y),
        A::Other => false,
    }
}

pub open spec fn is_num(a: A, n: int) -> bool {
    match a {
        A::Num(m) => m == n,
        _ => false,
    }
}

pub open spec fn is_positive_literal(a: A) -> bool {
    match a {
        A::Num(n) => n > 0,
        _ => false,
    }
}

// ── the rewrite, mirroring `simplify_in` arm for arm ───────────────────

pub open spec fn simplify(a: A, full: bool) -> A
    decreases a,
{
    match a {
        A::Bin(op, l, r) => {
            let l2 = simplify(*l, full);
            let r2 = simplify(*r, full);
            match op {
                Op::Add if full && is_num(r2, 0) => l2,
                Op::Add if full && is_num(l2, 0) => r2,
                Op::Sub if is_num(r2, 0) => l2,
                Op::Mul if is_num(r2, 1) => l2,
                Op::Mul if is_num(l2, 1) => r2,
                Op::Div if is_num(r2, 1) => l2,
                Op::Div if is_num(l2, 0) && is_positive_literal(r2) && no_err(r2) => A::Num(0),
                _ => bin(op, l2, r2),
            }
        }
        A::Un(op, x) => A::Un(op, Box::new(simplify(*x, full))),
        A::Cond(t, x, y) => cond(simplify(*t, full), simplify(*x, full), simplify(*y, full)),
        _ => a,
    }
}

// ── shIR node semantics ─────────────────────────────────────────────────

// Observable state: (variable store, stdout bytes, exit status, file store).
// Values and bytes are ints in this model.
pub type State = (Map<int, int>, Seq<int>, int, Map<int, Seq<int>>);

pub enum Expr {
    Int(int),
    ReadVar(int),
    Arith(A),
    Add(Box<Expr>, Box<Expr>),
}

// Meaning of an expression under a variable store.  `None` is a failed
// evaluation (an abort).
pub open spec fn eval(env: Map<int, int>, e: Expr) -> Option<int>
    decreases e,
{
    match e {
        Expr::Int(n) => Option::Some(n),
        Expr::ReadVar(i) => if env.dom().contains(i) {
            Option::Some(env[i])
        } else {
            Option::None
        },
        Expr::Arith(a) => ev(env, a),
        Expr::Add(l, r) => match eval(env, *l) {
            Option::None => Option::None,
            Option::Some(x) => match eval(env, *r) {
                Option::None => Option::None,
                Option::Some(y) => Option::Some(x + y),
            },
        },
    }
}

pub enum Stmt {
    Skip,
    Seq(Box<Stmt>, Box<Stmt>),
    Assign(int, Expr),
    Output(Expr),
    WriteFile(int, Expr),
    Exit(Expr),
    If(Expr, Box<Stmt>, Box<Stmt>),
}

pub enum Res {
    Done(State),
    Abort(State),
}

// The meaning of a statement: `Done(state)` or `Abort(state)`, where an
// abort leaves the state as it stood before the failing statement.
pub open spec fn den(st: Stmt, s: State) -> Res
    decreases st,
{
    match st {
        Stmt::Skip => Res::Done(s),
        Stmt::Seq(a, b) => match den(*a, s) {
            Res::Done(t) => den(*b, t),
            Res::Abort(t) => Res::Abort(t),
        },
        Stmt::Assign(v, e) => match eval(s.0, e) {
            Option::Some(x) => Res::Done((s.0.insert(v, x), s.1, s.2, s.3)),
            Option::None => Res::Abort(s),
        },
        Stmt::Output(e) => match eval(s.0, e) {
            Option::Some(x) => Res::Done((s.0, s.1.push(x), s.2, s.3)),
            Option::None => Res::Abort(s),
        },
        Stmt::WriteFile(p, e) => match eval(s.0, e) {
            Option::Some(x) => Res::Done((s.0, s.1, s.2, s.3.insert(p, seq![x]))),
            Option::None => Res::Abort(s),
        },
        Stmt::Exit(e) => match eval(s.0, e) {
            Option::Some(x) => Res::Done((s.0, s.1, x, s.3)),
            Option::None => Res::Abort(s),
        },
        Stmt::If(c, t, f) => match eval(s.0, c) {
            Option::None => Res::Abort(s),
            Option::Some(x) => if x != 0 { den(*t, s) } else { den(*f, s) },
        },
    }
}

// What an observer sees: the state an outcome leaves behind.
pub open spec fn obs(r: Res) -> State {
    match r {
        Res::Done(s) => s,
        Res::Abort(s) => s,
    }
}

// ── the rewrite at the shIR node level ─────────────────────────────────

pub open spec fn rw_expr(e: Expr, full: bool) -> Expr
    decreases e,
{
    match e {
        Expr::Int(n) => e,
        Expr::ReadVar(i) => e,
        Expr::Arith(a) => Expr::Arith(simplify(a, full)),
        Expr::Add(l, r) => Expr::Add(Box::new(rw_expr(*l, full)), Box::new(rw_expr(*r, full))),
    }
}

pub open spec fn rw_stmt(st: Stmt, full: bool) -> Stmt
    decreases st,
{
    match st {
        Stmt::Skip => st,
        Stmt::Seq(a, b) => Stmt::Seq(
            Box::new(rw_stmt(*a, full)),
            Box::new(rw_stmt(*b, full)),
        ),
        Stmt::Assign(v, e) => Stmt::Assign(v, rw_expr(e, full)),
        Stmt::Output(e) => Stmt::Output(rw_expr(e, full)),
        Stmt::WriteFile(p, e) => Stmt::WriteFile(p, rw_expr(e, full)),
        Stmt::Exit(e) => Stmt::Exit(rw_expr(e, full)),
        Stmt::If(c, t, f) => Stmt::If(
            rw_expr(c, full),
            Box::new(rw_stmt(*t, full)),
            Box::new(rw_stmt(*f, full)),
        ),
    }
}

// ── per-arm arithmetic soundness ───────────────────────────────────────

proof fn add_zero_right(env: Map<int, int>, l: A)
    ensures ev(env, bin(Op::Add, l, num(0))) == ev(env, l)
{
    reveal_with_fuel(ev, 2);
}

proof fn add_zero_left(env: Map<int, int>, r: A)
    ensures ev(env, bin(Op::Add, num(0), r)) == ev(env, r)
{
    reveal_with_fuel(ev, 2);
}

proof fn sub_zero_right(env: Map<int, int>, l: A)
    ensures ev(env, bin(Op::Sub, l, num(0))) == ev(env, l)
{
    reveal_with_fuel(ev, 2);
}

proof fn mul_one_right(env: Map<int, int>, l: A)
    ensures ev(env, bin(Op::Mul, l, num(1))) == ev(env, l)
{
    reveal_with_fuel(ev, 2);
}

proof fn mul_one_left(env: Map<int, int>, r: A)
    ensures ev(env, bin(Op::Mul, num(1), r)) == ev(env, r)
{
    reveal_with_fuel(ev, 2);
}

proof fn div_one_right(env: Map<int, int>, l: A)
    ensures ev(env, bin(Op::Div, l, num(1))) == ev(env, l)
{
    reveal_with_fuel(ev, 2);
}

proof fn zero_over_positive(env: Map<int, int>, n: int)
    requires n > 0
    ensures ev(env, bin(Op::Div, num(0), num(n))) == Option::Some(0)
{
    reveal_with_fuel(ev, 2);
}

proof fn simplify_sound(a: A, full: bool, env: Map<int, int>)
    ensures ev(env, simplify(a, full)) == ev(env, a),
    decreases a,
{
    reveal_with_fuel(ev, 2);
    match a {
        A::Bin(op, l, r) => {
            simplify_sound(*l, full, env);
            simplify_sound(*r, full, env);
            let l2 = simplify(*l, full);
            let r2 = simplify(*r, full);
            match op {
                Op::Add => {
                    if full && is_num(r2, 0) {
                        add_zero_right(env, l2);
                    } else if full && is_num(l2, 0) {
                        add_zero_left(env, r2);
                    }
                }
                Op::Sub => {
                    if is_num(r2, 0) {
                        sub_zero_right(env, l2);
                    }
                }
                Op::Mul => {
                    if is_num(r2, 1) {
                        mul_one_right(env, l2);
                    } else if is_num(l2, 1) {
                        mul_one_left(env, r2);
                    }
                }
                Op::Div => {
                    if is_num(r2, 1) {
                        div_one_right(env, l2);
                    } else if is_num(l2, 0) && is_positive_literal(r2) && no_err(r2) {
                        match r2 {
                            A::Num(n) => zero_over_positive(env, n),
                            _ => {},
                        }
                    }
                }
                _ => {}
            }
        }
        A::Un(op, x) => {
            simplify_sound(*x, full, env);
        }
        A::Cond(t, x, y) => {
            simplify_sound(*t, full, env);
            simplify_sound(*x, full, env);
            simplify_sound(*y, full, env);
        }
        _ => {}
    }
}

// ── expression and statement soundness over the node semantics ─────────

proof fn eval_fold_sound(env: Map<int, int>, e: Expr, full: bool)
    ensures eval(env, rw_expr(e, full)) == eval(env, e),
    decreases e,
{
    match e {
        Expr::Int(_) | Expr::ReadVar(_) => {}
        Expr::Arith(a) => {
            simplify_sound(a, full, env);
        }
        Expr::Add(l, r) => {
            eval_fold_sound(env, *l, full);
            eval_fold_sound(env, *r, full);
            match eval(env, *l) {
                Option::None => {}
                Option::Some(x) => {
                    match eval(env, *r) {
                        Option::None => {}
                        Option::Some(y) => {}
                    }
                }
            }
        }
    }
}

proof fn den_fold_sound(st: Stmt, full: bool, s: State)
    ensures den(rw_stmt(st, full), s) == den(st, s),
    decreases st,
{
    match st {
        Stmt::Skip => {}
        Stmt::Seq(a, b) => {
            den_fold_sound(*a, full, s);
            match den(*a, s) {
                Res::Done(t) => {
                    den_fold_sound(*b, full, t);
                }
                Res::Abort(_) => {}
            }
        }
        Stmt::Assign(v, e) => {
            eval_fold_sound(s.0, e, full);
            match eval(s.0, e) {
                Option::Some(_) => {}
                Option::None => {}
            }
        }
        Stmt::Output(e) => {
            eval_fold_sound(s.0, e, full);
            match eval(s.0, e) {
                Option::Some(_) => {}
                Option::None => {}
            }
        }
        Stmt::WriteFile(p, e) => {
            eval_fold_sound(s.0, e, full);
            match eval(s.0, e) {
                Option::Some(_) => {}
                Option::None => {}
            }
        }
        Stmt::Exit(e) => {
            eval_fold_sound(s.0, e, full);
            match eval(s.0, e) {
                Option::Some(_) => {}
                Option::None => {}
            }
        }
        Stmt::If(c, t, f) => {
            eval_fold_sound(s.0, c, full);
            match eval(s.0, c) {
                Option::None => {}
                Option::Some(x) => {
                    if x != 0 {
                        den_fold_sound(*t, full, s);
                    } else {
                        den_fold_sound(*f, full, s);
                    }
                }
            }
        }
    }
}

// ── the theorem: ⟦rewrite(p)⟧ = ⟦p⟧, no bash in the statement ──────────

proof fn fold_is_semantics_preserving(st: Stmt, full: bool)
    ensures forall|s: State| den(rw_stmt(st, full), s) == den(st, s)
{
    assert forall|s: State| den(rw_stmt(st, full), s) == den(st, s) by {
        den_fold_sound(st, full, s);
    }
}

proof fn fold_preserves_observations(st: Stmt, full: bool, s: State)
    ensures obs(den(rw_stmt(st, full), s)) == obs(den(st, s))
{
    den_fold_sound(st, full, s);
}

// ── concrete ⟦lhs⟧ = ⟦rhs⟧ instances for each registered arm ────────────

// `x * 1 → x`
proof fn fold_x_mul_1_is_identity(s: State)
    ensures obs(den(Stmt::Output(Expr::Arith(bin(Op::Mul, var(0), num(1)))), s))
          == obs(den(Stmt::Output(Expr::Arith(var(0))), s))
{
    assert(rw_stmt(Stmt::Output(Expr::Arith(bin(Op::Mul, var(0), num(1)))), false)
        == Stmt::Output(Expr::Arith(var(0)))) by (compute_only);
    fold_preserves_observations(Stmt::Output(Expr::Arith(bin(Op::Mul, var(0), num(1)))), false, s);
}

// `1 * x → x`
proof fn fold_1_mul_x_is_identity(s: State)
    ensures obs(den(Stmt::Output(Expr::Arith(bin(Op::Mul, num(1), var(0)))), s))
          == obs(den(Stmt::Output(Expr::Arith(var(0))), s))
{
    assert(rw_stmt(Stmt::Output(Expr::Arith(bin(Op::Mul, num(1), var(0)))), false)
        == Stmt::Output(Expr::Arith(var(0)))) by (compute_only);
    fold_preserves_observations(Stmt::Output(Expr::Arith(bin(Op::Mul, num(1), var(0)))), false, s);
}

// `x / 1 → x`
proof fn fold_x_div_1_is_identity(s: State)
    ensures obs(den(Stmt::Output(Expr::Arith(bin(Op::Div, var(0), num(1)))), s))
          == obs(den(Stmt::Output(Expr::Arith(var(0))), s))
{
    assert(rw_stmt(Stmt::Output(Expr::Arith(bin(Op::Div, var(0), num(1)))), false)
        == Stmt::Output(Expr::Arith(var(0)))) by (compute_only);
    fold_preserves_observations(Stmt::Output(Expr::Arith(bin(Op::Div, var(0), num(1)))), false, s);
}

// `x - 0 → x`
proof fn fold_x_sub_0_is_identity(s: State)
    ensures obs(den(Stmt::Output(Expr::Arith(bin(Op::Sub, var(0), num(0)))), s))
          == obs(den(Stmt::Output(Expr::Arith(var(0))), s))
{
    assert(rw_stmt(Stmt::Output(Expr::Arith(bin(Op::Sub, var(0), num(0)))), false)
        == Stmt::Output(Expr::Arith(var(0)))) by (compute_only);
    fold_preserves_observations(Stmt::Output(Expr::Arith(bin(Op::Sub, var(0), num(0)))), false, s);
}

// `x + 0 → x` under the integer-domain flag
proof fn fold_x_add_0_is_identity_full(s: State)
    ensures obs(den(Stmt::Output(Expr::Arith(bin(Op::Add, var(0), num(0)))), s))
          == obs(den(Stmt::Output(Expr::Arith(var(0))), s))
{
    assert(rw_stmt(Stmt::Output(Expr::Arith(bin(Op::Add, var(0), num(0)))), true)
        == Stmt::Output(Expr::Arith(var(0)))) by (compute_only);
    fold_preserves_observations(Stmt::Output(Expr::Arith(bin(Op::Add, var(0), num(0)))), true, s);
    assert(obs(den(Stmt::Output(Expr::Arith(var(0))), s))
        == obs(den(Stmt::Output(Expr::Arith(bin(Op::Add, var(0), num(0)))), s)));
}

// `0 + x → x` under the integer-domain flag
proof fn fold_0_add_x_is_identity_full(s: State)
    ensures obs(den(Stmt::Output(Expr::Arith(bin(Op::Add, num(0), var(0)))), s))
          == obs(den(Stmt::Output(Expr::Arith(var(0))), s))
{
    assert(rw_stmt(Stmt::Output(Expr::Arith(bin(Op::Add, num(0), var(0)))), true)
        == Stmt::Output(Expr::Arith(var(0)))) by (compute_only);
    fold_preserves_observations(Stmt::Output(Expr::Arith(bin(Op::Add, num(0), var(0)))), true, s);
}

// `0 / positive-literal → 0`
proof fn fold_0_div_positive_is_zero(s: State)
    ensures obs(den(Stmt::Output(Expr::Arith(bin(Op::Div, num(0), num(5)))), s))
          == obs(den(Stmt::Output(Expr::Arith(num(0))), s))
{
    assert(rw_stmt(Stmt::Output(Expr::Arith(bin(Op::Div, num(0), num(5)))), false)
        == Stmt::Output(Expr::Arith(num(0)))) by (compute_only);
    fold_preserves_observations(Stmt::Output(Expr::Arith(bin(Op::Div, num(0), num(5)))), false, s);
}

// A statement sequence keeps the fold meaning-preserving at any depth.
proof fn fold_assign_then_output_is_identity(s: State)
    ensures obs(den(
        Stmt::Seq(
            Box::new(Stmt::Assign(1, Expr::Arith(bin(Op::Add, var(0), num(0))))),
            Box::new(Stmt::Output(Expr::Arith(bin(Op::Mul, var(1), num(1))))),
        ), s))
        == obs(den(
        Stmt::Seq(
            Box::new(Stmt::Assign(1, Expr::Arith(var(0)))),
            Box::new(Stmt::Output(Expr::Arith(var(1)))),
        ), s))
{
    fold_preserves_observations(
        Stmt::Seq(
            Box::new(Stmt::Assign(1, Expr::Arith(bin(Op::Add, var(0), num(0))))),
            Box::new(Stmt::Output(Expr::Arith(bin(Op::Mul, var(1), num(1))))),
        ), true, s);
    assert(rw_stmt(
        Stmt::Seq(
            Box::new(Stmt::Assign(1, Expr::Arith(bin(Op::Add, var(0), num(0))))),
            Box::new(Stmt::Output(Expr::Arith(bin(Op::Mul, var(1), num(1))))),
        ), true)
        == Stmt::Seq(
            Box::new(Stmt::Assign(1, Expr::Arith(var(0)))),
            Box::new(Stmt::Output(Expr::Arith(var(1)))),
        )) by (compute_only);
}

// ── refusal pins, stated over the node semantics ────────────────────────

// `+ 0` is gated: without the integer-domain flag the rewrite is the
// identity on the node, and the identity is meaning-preserving.
proof fn add_zero_is_gated(_s: State)
    ensures rw_stmt(Stmt::Output(Expr::Arith(bin(Op::Add, var(0), num(0)))), false)
         == Stmt::Output(Expr::Arith(bin(Op::Add, var(0), num(0))))
{
    assert(rw_stmt(Stmt::Output(Expr::Arith(bin(Op::Add, var(0), num(0)))), false)
        == Stmt::Output(Expr::Arith(bin(Op::Add, var(0), num(0))))) by (compute_only);
}

// `0 / 0` is refused: the node stays a division; its evaluation aborts,
// and the folded candidate `0` would not abort — the error is observable.
proof fn zero_divided_by_zero_is_observable()
{
    assert(den(Stmt::Output(Expr::Arith(bin(Op::Div, num(0), num(0)))),
        (Map::<int, int>::empty(), Seq::<int>::empty(), 0,
         Map::<int, Seq<int>>::empty()))
        == Res::Abort((Map::<int, int>::empty(), Seq::<int>::empty(), 0,
         Map::<int, Seq<int>>::empty()))) by (compute_only);
    assert(den(Stmt::Output(Expr::Arith(num(0))),
        (Map::<int, int>::empty(), Seq::<int>::empty(), 0,
         Map::<int, Seq<int>>::empty()))
        == Res::Done((Map::<int, int>::empty(), Seq::<int>::empty().push(0), 0,
         Map::<int, Seq<int>>::empty()))) by (compute_only);
    let c: State = (Map::<int, int>::empty(), Seq::<int>::empty(), 0,
        Map::<int, Seq<int>>::empty());
    let c2: State = (Map::<int, int>::empty(), Seq::<int>::empty().push(0), 0,
        Map::<int, Seq<int>>::empty());
    assert(obs(den(Stmt::Output(Expr::Arith(bin(Op::Div, num(0), num(0)))), c)) == c);
    assert(obs(den(Stmt::Output(Expr::Arith(num(0))), c)) == c2);
    assert(Seq::<int>::empty().len() == 0);
    assert(Seq::<int>::empty().push(0).len() == 1);
    assert(c != c2);
    assert(obs(den(Stmt::Output(Expr::Arith(bin(Op::Div, num(0), num(0)))), c))
        != obs(den(Stmt::Output(Expr::Arith(num(0))), c)));
}

fn main() {}
}
