// Standalone model of the echo-return pass (`sh2perl/src/transforms/echo_return.rs`).
//
// Proves the whole pass at statement-list level:
//
//   echo_return_sound: for an accepted body and any execution path of it
//   from the initial state (Need), the path emits exactly one value v; the
//   rewritten body (`rw_seq`: value echo -> value return, bare `return`
//   dropped) returns the same v with no output; and the wrapped call at
//   statement position prints v + newline with status 0 -- the same bytes
//   and the same status as the original call.
//
// The model has two halves, mirroring the source:
//   - the classifier (`ok` / `out`): the Need/Done/Dead state machine of
//     `parse_stmt` over statement lists with nested `if` arms and loop
//     bodies. `StatusRet` (`return N`) refuses; `BareRet` refuses a path
//     that has not echoed; an echo refuses a path that already echoed; a
//     loop body may only keep Need; every `if` arm is parsed.
//   - the semantics (`outcome`): the list of (trace, end-state) pairs of
//     one execution path from a state, over the same statement list. The
//     trace is the sequence of values the path emitted (Echo/Call print
//     their value, Val returns it, a loop is silent because the
//     classifier's loop rule guarantees its body emits nothing).
//
// Soundness chain:
//   outcome_sound       every path of an accepted body stays in `out`
//   then_tail_sound     one step's outcomes composed with the tail
//   walk_out_sound      one statement walk stays in `out_stmt`
//   arms_outcomes_sound `if` arm walks stay in `arms_out`
// Rewrite chain (the rewrite preserves each path up to `phi`, which maps
// Need to Need and everything else to Dead):
//   phi_pairs_add / phi_pairs_shift / phi_pairs_nth
//   walk_out_phi / outcome_phi  the rewrite commutes with the semantics
//   rw_outcome                  in_out(t, m, O) => in_out(t, phi(m), rw O')
//   echo_return_sound           the whole pass at statement position
//
// What is NOT modelled (fidelity, checked against the source):
//   - pass 1 (the SCC fixpoint over `shir_passes::scc`) and pass 3's
//     capture forms are inputs: the model starts from an eligible body.
//   - pass 4 (case-pattern capture hoisting) is out of scope.
//   - purity (`expr_pure`) and the eligible-callee lookup are an oracle
//     predicate: every modelled Echo/Call/Silent is taken as pure. The
//     path-level `eligible` model stays for the six source unit tests.
//   - loops: `While` is silent in the semantics (any body run under the
//     classifier rule emits no value and cannot leave Need), so the
//     rewrite's loop-body rewrite is observationally a no-op.
//   - status threading is out of scope except for the refusals: a body
//     with `return N` is refused, so no status-carrying body is rewritten.
//   - statement position is the whole-pass theorem; capture and
//     pipeline-last-stage shapes are the path-level laws above.
//
// Verus 0.2026.10.18.7d82994, rust toolchain 1.99.1:
//   verus --triggers-mode silent --rlimit 40 echo_return.rs
use vstd::prelude::*;

verus! {

// ---- path-level model (the six source unit tests) ----

pub type Bytes = Seq<int>;

// A value echo trace: the values printed on one path, in order.
pub open spec fn single_echo(trace: Seq<int>) -> bool {
    trace.len() == 1
}

// Eligibility: every path emits exactly one value echo.
pub open spec fn eligible(paths: Seq<Seq<int>>) -> bool {
    forall|i: int| 0 <= i < paths.len() ==> single_echo(paths[i])
}

// Body rewrite: each path's single echo becomes the returned value.
pub open spec fn body_value(path: Seq<int>) -> int {
    path[0]
}

// Call-site wrap: statement position prints value + newline, status 0.
pub open spec fn stmt_bytes(v: int) -> Bytes {
    seq![v, 10int]
}

pub open spec fn stmt_status() -> int {
    0
}

// Capture position: the trailing newline is stripped on both sides.
pub open spec fn capture_value(v: int) -> int {
    v
}

// The MUTANT shape: a bare fnValue at statement position prints NOTHING.
pub open spec fn bare_bytes() -> Bytes {
    Seq::empty()
}

proof fn stmt_sound(v: int)
    ensures stmt_bytes(v) == seq![v, 10int] && stmt_status() == 0,
{
}

proof fn capture_sound(v: int)
    ensures capture_value(v) == v,
{
}

proof fn last_stage_sound(v: int)
    ensures stmt_bytes(v) == seq![v, 10int],
{
}

proof fn body_total(paths: Seq<Seq<int>>, i: int, j: int)
    requires eligible(paths), 0 <= i < paths.len(), 0 <= j < paths.len(),
    ensures single_echo(paths[i]) && single_echo(paths[j]),
{
}

// simple_value_function_lifts: one echo -> one Return, call wrapped.
proof fn pin_single_echo_lifts()
    ensures
        stmt_bytes(72) == seq![72int, 10int] && stmt_status() == 0,
        accepted(seq![Stmt::Echo(72)]),
        in_out(seq![72int], Es::Done, outcome(seq![Stmt::Echo(72)], Es::Need)),
{
    reveal_with_fuel(rw_seq, 3);
    reveal_with_fuel(rw_stmt, 3);
    reveal_with_fuel(rw_arms, 3);
    reveal_with_fuel(outcome, 3);
    reveal_with_fuel(then_tail, 3);
    reveal_with_fuel(walk_out, 3);
    reveal_with_fuel(arms_outcomes, 3);
    reveal_with_fuel(shift, 3);
    reveal_with_fuel(out, 3);
    reveal_with_fuel(out_stmt, 3);
    reveal_with_fuel(ok, 3);
    reveal_with_fuel(ok_stmt, 3);
    reveal_with_fuel(ok_arms, 3);
    reveal_with_fuel(arms_out, 3);
    reveal_with_fuel(echo_image, 3);
    reveal_with_fuel(val_image, 3);
    reveal_with_fuel(size, 3);
    reveal_with_fuel(size_seq, 3);
    reveal_with_fuel(size_arms, 3);
    assert(!mem(Es::Done, seq![Es::Need]));
    assert(ok_stmt(Stmt::Echo(72), seq![Es::Need]));
    assert(out_stmt(Stmt::Echo(72), seq![Es::Need]) == echo_image(seq![Es::Need]));
    assert(echo_image(seq![Es::Need]) == seq![Es::Done]);
    assert(ok(seq![Stmt::Echo(72)].drop_first(), seq![Es::Done]));
    assert(out(seq![Stmt::Echo(72)], seq![Es::Need]) == seq![Es::Done]);
    assert(all_end(seq![Es::Done]));
    assert(walk_out(Stmt::Echo(72), Es::Need) == seq![(seq![72int], Es::Done)]);
    assert(outcome(seq![Stmt::Echo(72)], Es::Need)
        == then_tail(seq![(seq![72int], Es::Done)], Seq::empty()));
    assert(then_tail(seq![(seq![72int], Es::Done)], Seq::empty())
        == shift(seq![72int], outcome(Seq::empty(), Es::Done))
            + then_tail(Seq::empty(), Seq::empty()));
    assert(outcome(Seq::empty(), Es::Done) == seq![(Seq::empty(), Es::Done)]);
    assert(shift(seq![72int], seq![(Seq::empty(), Es::Done)])
        == seq![(seq![72int], Es::Done)]);
    assert(in_out(seq![72int], Es::Done, outcome(seq![Stmt::Echo(72)], Es::Need)));
    stmt_sound(72int);
}

// if_arms_lift: both arms return (two single-echo paths).
proof fn pin_both_arms_return()
    ensures accepted(seq![Stmt::If(seq![seq![Stmt::Echo(49)], seq![Stmt::Echo(48)]])]),
{
    reveal_with_fuel(rw_seq, 3);
    reveal_with_fuel(rw_stmt, 3);
    reveal_with_fuel(rw_arms, 3);
    reveal_with_fuel(outcome, 3);
    reveal_with_fuel(then_tail, 3);
    reveal_with_fuel(walk_out, 3);
    reveal_with_fuel(arms_outcomes, 3);
    reveal_with_fuel(shift, 3);
    reveal_with_fuel(out, 3);
    reveal_with_fuel(out_stmt, 3);
    reveal_with_fuel(ok, 3);
    reveal_with_fuel(ok_stmt, 3);
    reveal_with_fuel(ok_arms, 3);
    reveal_with_fuel(arms_out, 3);
    reveal_with_fuel(echo_image, 3);
    reveal_with_fuel(val_image, 3);
    reveal_with_fuel(size, 3);
    reveal_with_fuel(size_seq, 3);
    reveal_with_fuel(size_arms, 3);
    let arms = seq![seq![Stmt::Echo(49)], seq![Stmt::Echo(48)]];
    assert(arms.len() == 2);
    assert(arms[0] == seq![Stmt::Echo(49)]);
    assert(arms[1] == seq![Stmt::Echo(48)]);
    assert(arms.drop_first() == seq![seq![Stmt::Echo(48)]]);
    assert(arms.drop_first().len() == 1);
    assert(arms.drop_first()[0] == seq![Stmt::Echo(48)]);
    assert(arms.drop_first().drop_first().len() == 0);
    assert(!mem(Es::Done, seq![Es::Need]));
    assert(ok(arms[0], seq![Es::Need]));
    assert(ok(arms[1], seq![Es::Need]));
    assert(ok_arms(arms, seq![Es::Need]));
    assert(ok(seq![Stmt::If(arms)], seq![Es::Need]));
    assert(arms_out(arms, seq![Es::Need]) == seq![Es::Done, Es::Done]);
    assert(all_end(seq![Es::Done, Es::Done]));
}

// impure_body_refuses: two echoes on one path is not a single echo.
proof fn pin_impure_refused()
    ensures !eligible(seq![seq![49int, 50int], seq![48int]]),
{
    assert(seq![49int, 50int].len() == 2);
}

// no_echo_path_refuses: a path with no echo is not single.
proof fn pin_no_echo_refuses()
    ensures !eligible(seq![seq![49int], Seq::<int>::empty()]),
{
    assert(Seq::<int>::empty().len() == 0);
}

// multi_echo_refuses: two echoes on one path is not single.
proof fn pin_multi_echo_refuses()
    ensures !single_echo(seq![49int, 50int]),
{
    assert(seq![49int, 50int].len() == 2);
}

// pipeline_last_stage_echoes_the_value: both positions keep byte identity.
proof fn pin_last_stage_echoes(v: int)
    ensures stmt_bytes(v) == seq![v, 10int] && capture_value(v) == v,
{
    last_stage_sound(v);
    capture_sound(v);
}

proof fn pin_wrapped_prints_value(v: int)
    ensures stmt_bytes(body_value(seq![v])) == seq![v, 10int],
{
    assert(body_value(seq![v]) == v);
    stmt_sound(v);
}

proof fn pin_bare_is_not_echo(v: int)
    ensures bare_bytes() != stmt_bytes(v),
{
    assert(stmt_bytes(v) == seq![v, 10int]);
    assert(seq![v, 10int].len() == 2);
    assert(bare_bytes().len() == 0);
}

// ---- statement shapes and sizes ----

pub enum Es {
    Need,
    Done,
    Dead,
}

// Statements of the body language:
//   Echo(v)      a value echo (prints v + newline)
//   Call(v)      a bare call to an eligible function (prints its one value v)
//   Val(v)       the rewrite's shape: a value return (prints nothing)
//   StatusRet(n) `return N` -- refused
//   BareRet      `return` -- legal only after a value echo
//   Silent       a pure statement (no output)
//   If(arms)     a conditional: then / elsifs / else as one arm list
//   While(body)  a loop (While / For / ForInit share the rule)
pub enum Stmt {
    Echo(int),
    Call(int),
    Val(int),
    StatusRet(int),
    BareRet,
    Silent,
    If(Seq<Seq<Stmt>>),
    While(Seq<Stmt>),
}

pub open spec fn size(st: Stmt) -> nat
    decreases st,
{
    match st {
        Stmt::If(arms) => 1 + size_arms(arms),
        Stmt::While(body) => 1 + size_seq(body),
        _ => 1,
    }
}

pub open spec fn size_seq(ss: Seq<Stmt>) -> nat
    decreases ss,
{
    if ss.len() == 0 {
        0
    } else {
        1 + size(ss[0]) + size_seq(ss.drop_first())
    }
}

pub open spec fn size_arms(arms: Seq<Seq<Stmt>>) -> nat
    decreases arms,
{
    if arms.len() == 0 {
        0
    } else {
        1 + size_seq(arms[0]) + size_arms(arms.drop_first())
    }
}

// ---- the classifier (parse_stmt) ----

pub open spec fn mem(x: Es, S: Seq<Es>) -> bool {
    exists|i: int| 0 <= i < S.len() && S[i] == x
}

pub open spec fn echo_one(s: Es) -> Es {
    match s {
        Es::Need => Es::Done,
        _ => s,
    }
}

pub open spec fn echo_image(S: Seq<Es>) -> Seq<Es>
    decreases S,
{
    if S.len() == 0 {
        S
    } else {
        seq![echo_one(S[0])].add(echo_image(S.drop_first()))
    }
}

// A value return (Val) ends every live path (Need -> Dead, Dead stays).
pub open spec fn val_one(s: Es) -> Es {
    match s {
        Es::Need => Es::Dead,
        _ => s,
    }
}

pub open spec fn val_image(S: Seq<Es>) -> Seq<Es>
    decreases S,
{
    if S.len() == 0 {
        S
    } else {
        seq![val_one(S[0])].add(val_image(S.drop_first()))
    }
}

pub open spec fn ok(ss: Seq<Stmt>, S: Seq<Es>) -> bool
    decreases ss,
{
    if ss.len() == 0 {
        true
    } else {
        ok_stmt(ss[0], S) && ok(ss.drop_first(), out_stmt(ss[0], S))
    }
}

pub open spec fn out(ss: Seq<Stmt>, S: Seq<Es>) -> Seq<Es>
    decreases ss,
{
    if ss.len() == 0 {
        S
    } else {
        out(ss.drop_first(), out_stmt(ss[0], S))
    }
}

pub open spec fn ok_stmt(st: Stmt, S: Seq<Es>) -> bool
    decreases st,
{
    match st {
        Stmt::Silent => true,
        Stmt::Echo(_) => !mem(Es::Done, S),
        Stmt::Call(_) => !mem(Es::Done, S),
        Stmt::Val(_) => !mem(Es::Done, S),
        Stmt::StatusRet(_) => false,
        Stmt::BareRet => !mem(Es::Need, S),
        Stmt::If(arms) => arms.len() > 0 && ok_arms(arms, S),
        Stmt::While(body) => {
            ok(body, S) && !mem(Es::Done, out(body, S)) && !mem(Es::Dead, out(body, S))
        },
    }
}

pub open spec fn out_stmt(st: Stmt, S: Seq<Es>) -> Seq<Es>
    decreases st,
{
    match st {
        Stmt::Silent => S,
        Stmt::Echo(_) => echo_image(S),
        Stmt::Call(_) => echo_image(S),
        Stmt::Val(_) => val_image(S),
        Stmt::StatusRet(_) => S,
        Stmt::BareRet => seq![Es::Dead],
        Stmt::If(arms) => arms_out(arms, S),
        Stmt::While(_) => S,
    }
}

pub open spec fn ok_arms(arms: Seq<Seq<Stmt>>, S: Seq<Es>) -> bool
    decreases arms,
{
    if arms.len() == 0 {
        true
    } else {
        ok(arms[0], S) && ok_arms(arms.drop_first(), S)
    }
}

pub open spec fn arms_out(arms: Seq<Seq<Stmt>>, S: Seq<Es>) -> Seq<Es>
    decreases arms,
{
    if arms.len() == 0 {
        Seq::empty()
    } else {
        out(arms[0], S) + arms_out(arms.drop_first(), S)
    }
}

// Every live path at the block end has echoed (Done) or ended (Dead).
pub open spec fn all_end(S: Seq<Es>) -> bool {
    forall|i: int| 0 <= i < S.len() ==> S[i] == Es::Done || S[i] == Es::Dead
}

pub open spec fn accepted(ss: Seq<Stmt>) -> bool {
    ok(ss, seq![Es::Need]) && all_end(out(ss, seq![Es::Need]))
}

// ---- the rewrite (pass 2) ----

pub open spec fn phi(s: Es) -> Es {
    match s {
        Es::Need => Es::Need,
        _ => Es::Dead,
    }
}

pub open spec fn rw_seq(ss: Seq<Stmt>) -> Seq<Stmt>
    decreases size_seq(ss),
{
    if ss.len() == 0 {
        ss
    } else {
        seq![rw_stmt(ss[0])].add(rw_seq(ss.drop_first()))
    }
}

pub open spec fn rw_stmt(st: Stmt) -> Stmt
    decreases size(st),
{
    match st {
        Stmt::Echo(v) => Stmt::Val(v),
        Stmt::Call(v) => Stmt::Val(v),
        Stmt::BareRet => Stmt::Silent,
        Stmt::If(arms) => Stmt::If(rw_arms(arms)),
        Stmt::While(body) => Stmt::While(rw_seq(body)),
        _ => st,
    }
}

pub open spec fn rw_arms(arms: Seq<Seq<Stmt>>) -> Seq<Seq<Stmt>>
    decreases size_arms(arms),
{
    if arms.len() == 0 {
        arms
    } else {
        seq![rw_seq(arms[0])].add(rw_arms(arms.drop_first()))
    }
}

// ---- the semantics: possible outcomes of one execution path ----
//
// `outcome(ss, s)` is the list of (trace, end-state) pairs of one execution
// of `ss` from state `s`; a trace is the sequence of values the path emitted.
// Echo/Call print their value (Need -> Done); Val returns it (Need -> Dead);
// a loop is silent (the classifier's loop rule requires the body's outcome
// set to hold no Done/Dead, so every body run from Need emits nothing).

pub type Pairs = Seq<(Seq<int>, Es)>;

pub open spec fn in_out(t: Seq<int>, m: Es, O: Pairs) -> bool {
    exists|i: int| 0 <= i < O.len() && O[i] == (t, m)
}

pub open spec fn shift(t1: Seq<int>, O: Pairs) -> Pairs
    decreases O,
{
    if O.len() == 0 {
        O
    } else {
        seq![(t1 + O[0].0, O[0].1)].add(shift(t1, O.drop_first()))
    }
}

pub open spec fn walk_out(st: Stmt, s: Es) -> Pairs
    decreases size(st), 0int,
{
    match st {
        Stmt::Echo(v) => match s {
            Es::Need => seq![(seq![v], Es::Done)],
            Es::Dead => seq![(Seq::empty(), Es::Dead)],
            _ => Seq::empty(),
        },
        Stmt::Call(v) => match s {
            Es::Need => seq![(seq![v], Es::Done)],
            Es::Dead => seq![(Seq::empty(), Es::Dead)],
            _ => Seq::empty(),
        },
        Stmt::Val(v) => match s {
            Es::Need => seq![(seq![v], Es::Dead)],
            Es::Dead => seq![(Seq::empty(), Es::Dead)],
            _ => Seq::empty(),
        },
        Stmt::Silent => seq![(Seq::empty(), s)],
        Stmt::StatusRet(_) => seq![(Seq::empty(), Es::Dead)],
        Stmt::BareRet => seq![(Seq::empty(), Es::Dead)],
        Stmt::If(arms) => arms_outcomes(arms, s),
        Stmt::While(_) => seq![(Seq::empty(), s)],
    }
}

pub open spec fn arms_outcomes(arms: Seq<Seq<Stmt>>, s: Es) -> Pairs
    decreases size_arms(arms), 0int,
{
    if arms.len() == 0 {
        Seq::empty()
    } else {
        outcome(arms[0], s) + arms_outcomes(arms.drop_first(), s)
    }
}

pub open spec fn then_tail(W: Pairs, tail: Seq<Stmt>) -> Pairs
    decreases size_seq(tail), W.len(),
{
    if W.len() == 0 {
        Seq::empty()
    } else {
        shift(W[0].0, outcome(tail, W[0].1)) + then_tail(W.drop_first(), tail)
    }
}

pub open spec fn outcome(ss: Seq<Stmt>, s: Es) -> Pairs
    decreases size_seq(ss), 0int,
{
    if ss.len() == 0 {
        seq![(Seq::empty(), s)]
    } else {
        then_tail(walk_out(ss[0], s), ss.drop_first())
    }
}

// ---- basic sequence and membership facts ----

proof fn mem_single(x: Es, y: Es)
    ensures mem(x, seq![y]) <==> x == y,
{
    if x == y {
        assert(seq![y][0] == x);
    }
    if mem(x, seq![y]) {
        let i: int = choose|i: int| 0 <= i < seq![y].len() && seq![y][i] == x;
        assert(i == 0);
    }
}

proof fn mem_concat(x: Es, a: Seq<Es>, b: Seq<Es>)
    ensures mem(x, a + b) <==> (mem(x, a) || mem(x, b)),
{
    if mem(x, a) {
        let i: int = choose|i: int| 0 <= i < a.len() && a[i] == x;
        assert((a + b)[i] == x);
    }
    if mem(x, b) {
        let j: int = choose|j: int| 0 <= j < b.len() && b[j] == x;
        assert((a + b)[a.len() + j] == x);
    }
    if mem(x, a + b) {
        let k: int = choose|k: int| 0 <= k < (a + b).len() && (a + b)[k] == x;
        if k < a.len() {
            assert(a[k] == x);
        } else {
            assert(b[k - a.len()] == x);
        }
    }
}

proof fn mem_val_image(x: Es, S: Seq<Es>)
    ensures mem(x, val_image(S)) <==> (exists|s: Es| mem(s, S) && val_one(s) == x),
    decreases S,
{
    reveal_with_fuel(val_image, 2);
    if S.len() == 0 {
    } else {
        mem_val_image(x, S.drop_first());
        mem_concat(x, seq![val_one(S[0])], val_image(S.drop_first()));
        mem_single(x, val_one(S[0]));
        assert(val_image(S) == seq![val_one(S[0])].add(val_image(S.drop_first())));
        assert(mem(S[0], S));
        if mem(x, val_image(S)) {
            if x == val_one(S[0]) {
            } else {
                let s: Es = choose|s: Es| mem(s, S.drop_first()) && val_one(s) == x;
                assert(mem(s, S));
            }
        }
        if exists|s: Es| mem(s, S) && val_one(s) == x {
            let s: Es = choose|s: Es| mem(s, S) && val_one(s) == x;
            if s == S[0] {
                assert(x == val_one(S[0]));
            } else {
                let j: int = choose|j: int| 0 <= j < S.len() && S[j] == s;
                assert(j > 0);
                assert(S.drop_first()[j - 1] == s);
                assert(mem(s, S.drop_first()));
            }
        }
    }
}

proof fn mem_echo_image(x: Es, S: Seq<Es>)
    ensures mem(x, echo_image(S)) <==> (exists|s: Es| mem(s, S) && echo_one(s) == x),
    decreases S,
{
    reveal_with_fuel(echo_image, 2);
    if S.len() == 0 {
    } else {
        mem_echo_image(x, S.drop_first());
        mem_concat(x, seq![echo_one(S[0])], echo_image(S.drop_first()));
        mem_single(x, echo_one(S[0]));
        assert(echo_image(S) == seq![echo_one(S[0])].add(echo_image(S.drop_first())));
        assert(mem(S[0], S));
        if mem(x, echo_image(S)) {
            if x == echo_one(S[0]) {
            } else {
                let s: Es = choose|s: Es| mem(s, S.drop_first()) && echo_one(s) == x;
                assert(mem(s, S));
            }
        }
        if exists|s: Es| mem(s, S) && echo_one(s) == x {
            let s: Es = choose|s: Es| mem(s, S) && echo_one(s) == x;
            if s == S[0] {
                assert(x == echo_one(S[0]));
            } else {
                let j: int = choose|j: int| 0 <= j < S.len() && S[j] == s;
                assert(j > 0);
                assert(S.drop_first()[j - 1] == s);
                assert(mem(s, S.drop_first()));
            }
        }
    }
}

proof fn in_add(t: Seq<int>, m: Es, a: Pairs, b: Pairs)
    ensures in_out(t, m, a + b) <==> (in_out(t, m, a) || in_out(t, m, b)),
{
    if in_out(t, m, a) {
        let i: int = choose|i: int| 0 <= i < a.len() && a[i] == (t, m);
        assert((a + b)[i] == (t, m));
    }
    if in_out(t, m, b) {
        let j: int = choose|j: int| 0 <= j < b.len() && b[j] == (t, m);
        assert((a + b)[a.len() + j] == (t, m));
    }
    if in_out(t, m, a + b) {
        let k: int = choose|k: int| 0 <= k < (a + b).len() && (a + b)[k] == (t, m);
        if k < a.len() {
            assert(a[k] == (t, m));
        } else {
            assert(b[k - a.len()] == (t, m));
        }
    }
}

proof fn df_len<A>(W: Seq<A>)
    requires W.len() > 0,
    ensures W.drop_first().len() == W.len() - 1,
{
    assert(W.drop_first() =~= W.subrange(1, W.len() as int));
    assert(W.subrange(1, W.len() as int).len() == W.len() - 1);
}

proof fn in_out_tail(t: Seq<int>, m: Es, W: Pairs)
    requires W.len() > 0,
    ensures in_out(t, m, W.drop_first()) ==> in_out(t, m, W),
{
    if in_out(t, m, W.drop_first()) {
        let i: int = choose|i: int| 0 <= i < W.drop_first().len() && W.drop_first()[i] == (t, m);
        assert(W.drop_first().len() > 0);
        df_len(W);
        assert(W.drop_first()[i] == W[i + 1]);
        assert(0 <= i + 1 < W.len() && W[i + 1] == (t, m));
        assert(in_out(t, m, W));
    }
}

proof fn in_single(t: Seq<int>, m: Es)
    ensures in_out(t, m, seq![(t, m)]),
{
    assert(seq![(t, m)][0] == (t, m));
}

proof fn shift_len(t1: Seq<int>, O: Pairs)
    ensures shift(t1, O).len() == O.len(),
    decreases O,
{
    reveal_with_fuel(shift, 2);
    if O.len() == 0 {
    } else {
        shift_len(t1, O.drop_first());
    }
}

proof fn shift_nth(t1: Seq<int>, O: Pairs, j: int)
    requires 0 <= j < O.len(),
    ensures shift(t1, O)[j] == (t1 + O[j].0, O[j].1),
    decreases O,
{
    reveal_with_fuel(shift, 2);
    assert(O.len() > 0);
    assert(shift(t1, O) == seq![(t1 + O[0].0, O[0].1)].add(shift(t1, O.drop_first())));
    if j == 0 {
        assert(shift(t1, O)[0] == (t1 + O[0].0, O[0].1));
    } else {
        shift_len(t1, O.drop_first());
        shift_nth(t1, O.drop_first(), j - 1);
        assert(O.drop_first()[j - 1] == O[j]);
        assert(shift(t1, O)[j] == shift(t1, O.drop_first())[j - 1]);
    }
}

proof fn in_shift(t: Seq<int>, m: Es, t1: Seq<int>, O: Pairs)
    ensures in_out(t, m, shift(t1, O)) <==> (exists|j: int|
        0 <= j < O.len() && t == t1 + O[j].0 && m == O[j].1),
    decreases O,
{
    reveal_with_fuel(shift, 2);
    if O.len() == 0 {
    } else {
        shift_len(t1, O.drop_first());
        in_add(t, m, seq![(t1 + O[0].0, O[0].1)], shift(t1, O.drop_first()));
        in_shift(t, m, t1, O.drop_first());
        if in_out(t, m, seq![(t1 + O[0].0, O[0].1)]) {
            assert(t == t1 + O[0].0 && m == O[0].1);
        }
        if exists|j: int| 0 <= j < O.len() && t == t1 + O[j].0 && m == O[j].1 {
            let j: int = choose|j: int| 0 <= j < O.len() && t == t1 + O[j].0 && m == O[j].1;
            if j == 0 {
                assert(seq![(t1 + O[0].0, O[0].1)][0] == (t1 + O[0].0, O[0].1));
                assert(in_out(t, m, seq![(t1 + O[0].0, O[0].1)]));
            } else {
                assert(O.drop_first()[j - 1] == O[j]);
                assert(in_out(t, m, shift(t1, O.drop_first())));
            }
        }
        if in_out(t, m, shift(t1, O)) {
            assert(shift(t1, O) == seq![(t1 + O[0].0, O[0].1)].add(shift(t1, O.drop_first())));
            if in_out(t, m, shift(t1, O.drop_first())) {
                let j: int = choose|j: int|
                    0 <= j < O.drop_first().len() && t == t1 + O.drop_first()[j].0
                        && m == O.drop_first()[j].1;
                assert(0 <= j + 1 < O.len() && O[j + 1] == O.drop_first()[j]);
                assert(t == t1 + O[j + 1].0 && m == O[j + 1].1);
            } else {
                assert(t == t1 + O[0].0 && m == O[0].1);
            }
        }
    }
}

// ---- classifier soundness ----

proof fn outcome_sound(ss: Seq<Stmt>, S: Seq<Es>, s: Es, t: Seq<int>, m: Es)
    requires
        ok(ss, S),
        mem(s, S),
        in_out(t, m, outcome(ss, s)),
    ensures
        mem(m, out(ss, S)),
        s == Es::Need && m != Es::Need ==> t.len() == 1,
        s == Es::Need && m == Es::Need ==> t.len() == 0,
        s != Es::Need ==> (t.len() == 0 && m != Es::Need),
    decreases size_seq(ss), 0int,
{
    reveal_with_fuel(outcome, 2);
    reveal_with_fuel(then_tail, 2);
    reveal_with_fuel(walk_out, 2);
    reveal_with_fuel(out, 2);
    reveal_with_fuel(out_stmt, 2);
    reveal_with_fuel(ok, 2);
    reveal_with_fuel(ok_stmt, 2);
    reveal_with_fuel(size_seq, 2);
    if ss.len() == 0 {
        let i: int = choose|i: int| 0 <= i < outcome(ss, s).len() && outcome(ss, s)[i] == (t, m);
        assert(outcome(ss, s)[0] == (Seq::empty(), s));
        assert(i == 0);
        assert(t.len() == 0 && m == s);
    } else {
        assert(ok_stmt(ss[0], S));
        assert(ok(ss.drop_first(), out_stmt(ss[0], S)));
        assert(out(ss, S) == out(ss.drop_first(), out_stmt(ss[0], S)));
        assert(outcome(ss, s) == then_tail(walk_out(ss[0], s), ss.drop_first()));
        assert forall|t1: Seq<int>, m1: Es|
            in_out(t1, m1, walk_out(ss[0], s)) implies in_out(t1, m1, walk_out(ss[0], s)) by {
        }
        then_tail_sound(ss[0], walk_out(ss[0], s), ss.drop_first(), S, s, t, m);
    }
}

proof fn then_tail_sound(
    st: Stmt,
    W: Pairs,
    tail: Seq<Stmt>,
    S: Seq<Es>,
    s: Es,
    t: Seq<int>,
    m: Es,
)
    requires
        ok_stmt(st, S),
        mem(s, S),
        ok(tail, out_stmt(st, S)),
        forall|t1: Seq<int>, m1: Es| in_out(t1, m1, W) ==> in_out(t1, m1, walk_out(st, s)),
        in_out(t, m, then_tail(W, tail)),
    ensures
        mem(m, out(tail, out_stmt(st, S))),
        s == Es::Need && m != Es::Need ==> t.len() == 1,
        s == Es::Need && m == Es::Need ==> t.len() == 0,
        s != Es::Need ==> (t.len() == 0 && m != Es::Need),
    decreases size_seq(tail) + size(st), W.len(),
{
    reveal_with_fuel(then_tail, 2);
    reveal_with_fuel(outcome, 2);
    reveal_with_fuel(out, 2);
    reveal_with_fuel(ok, 2);
    reveal_with_fuel(walk_out, 2);
    if W.len() == 0 {
        assert(then_tail(W, tail) == Seq::empty());
    } else {
        assert(then_tail(W, tail)
            == shift(W[0].0, outcome(tail, W[0].1)) + then_tail(W.drop_first(), tail));
        in_add(t, m, shift(W[0].0, outcome(tail, W[0].1)), then_tail(W.drop_first(), tail));
        if in_out(t, m, shift(W[0].0, outcome(tail, W[0].1))) {
            let O = outcome(tail, W[0].1);
            in_shift(t, m, W[0].0, O);
            assert(exists|j: int|
                0 <= j < O.len() && t == W[0].0 + O[j].0 && m == O[j].1);
            let j: int = choose|j: int|
                0 <= j < O.len() && t == W[0].0 + O[j].0 && m == O[j].1;
            let t1 = W[0].0;
            let m1 = W[0].1;
            let t2 = O[j].0;
            assert(t == t1 + t2 && m == O[j].1);
            assert(O[j] == (t2, m));
            assert(0 <= 0 < W.len() && W[0] == (t1, m1));
            assert(in_out(t1, m1, W));
            assert(in_out(t1, m1, walk_out(st, s)));
            walk_out_sound(st, S, s, t1, m1);
            assert(mem(m1, out_stmt(st, S)));
            assert(in_out(t2, m, outcome(tail, m1)));
            outcome_sound(tail, out_stmt(st, S), m1, t2, m);
            assert(t == t1 + t2);
            assert(t.len() == t1.len() + t2.len());
            if s == Es::Need && m != Es::Need {
                if m1 == Es::Need {
                    assert(t1.len() == 0);
                    assert(t2.len() == 1);
                } else {
                    assert(t1.len() == 1);
                    assert(t2.len() == 0);
                }
            }
            if s == Es::Need && m == Es::Need {
                assert(m1 == Es::Need);
                assert(t1.len() == 0);
                assert(t2.len() == 0);
            }
            if s != Es::Need {
                assert(t1.len() == 0 && m1 != Es::Need);
                assert(t2.len() == 0 && m != Es::Need);
            }
        } else {
            assert(in_out(t, m, then_tail(W.drop_first(), tail)));
            df_len(W);
            assert(W.drop_first().len() < W.len() && W.len() > 0);
            assert forall|t1: Seq<int>, m1: Es|
                in_out(t1, m1, W.drop_first()) implies in_out(t1, m1, walk_out(st, s)) by {
                in_out_tail(t1, m1, W);
            }
            then_tail_sound(st, W.drop_first(), tail, S, s, t, m);
        }
    }
}

proof fn walk_out_sound(st: Stmt, S: Seq<Es>, s: Es, t: Seq<int>, m: Es)
    requires
        ok_stmt(st, S),
        mem(s, S),
        in_out(t, m, walk_out(st, s)),
    ensures
        mem(m, out_stmt(st, S)),
        s == Es::Need && m != Es::Need ==> t.len() == 1,
        s == Es::Need && m == Es::Need ==> t.len() == 0,
        s != Es::Need ==> (t.len() == 0 && m != Es::Need),
    decreases size(st), 0int,
{
    reveal_with_fuel(walk_out, 2);
    reveal_with_fuel(out_stmt, 2);
    reveal_with_fuel(ok_stmt, 2);
    reveal_with_fuel(ok, 2);
    reveal_with_fuel(ok_arms, 2);
    reveal_with_fuel(arms_outcomes, 2);
    reveal_with_fuel(outcome, 2);
    reveal_with_fuel(then_tail, 2);
    reveal_with_fuel(shift, 2);
    reveal_with_fuel(out, 2);
    reveal_with_fuel(arms_out, 2);
    reveal_with_fuel(echo_image, 2);
    reveal_with_fuel(val_image, 2);
    match st {
        Stmt::Silent => {
            assert(walk_out(st, s) == seq![(Seq::empty(), s)]);
            assert(t.len() == 0 && m == s);
            assert(out_stmt(st, S) == S);
            assert(mem(m, S));
        },
        Stmt::Echo(v) => {
            assert(!mem(Es::Done, S));
            assert(s == Es::Need || s == Es::Dead);
            assert(out_stmt(st, S) == echo_image(S));
            if s == Es::Need {
                assert(walk_out(st, s) == seq![(seq![v], Es::Done)]);
                assert(t == seq![v] && m == Es::Done);
                mem_echo_image(Es::Done, S);
                assert(mem(Es::Need, S));
                assert(echo_one(Es::Need) == Es::Done);
                assert(exists|u: Es| mem(u, S) && echo_one(u) == Es::Done);
                assert(mem(Es::Done, echo_image(S)));
            } else {
                assert(walk_out(st, s) == seq![(Seq::empty(), Es::Dead)]);
                assert(t.len() == 0 && m == Es::Dead);
                mem_echo_image(Es::Dead, S);
                assert(mem(Es::Dead, S));
                assert(echo_one(Es::Dead) == Es::Dead);
                assert(exists|u: Es| mem(u, S) && echo_one(u) == Es::Dead);
                assert(mem(Es::Dead, echo_image(S)));
            }
        },
        Stmt::Call(v) => {
            assert(!mem(Es::Done, S));
            assert(s == Es::Need || s == Es::Dead);
            assert(out_stmt(st, S) == echo_image(S));
            if s == Es::Need {
                assert(walk_out(st, s) == seq![(seq![v], Es::Done)]);
                assert(t == seq![v] && m == Es::Done);
                mem_echo_image(Es::Done, S);
                assert(mem(Es::Need, S));
                assert(echo_one(Es::Need) == Es::Done);
                assert(exists|u: Es| mem(u, S) && echo_one(u) == Es::Done);
                assert(mem(Es::Done, echo_image(S)));
            } else {
                assert(walk_out(st, s) == seq![(Seq::empty(), Es::Dead)]);
                assert(t.len() == 0 && m == Es::Dead);
                mem_echo_image(Es::Dead, S);
                assert(mem(Es::Dead, S));
                assert(echo_one(Es::Dead) == Es::Dead);
                assert(exists|u: Es| mem(u, S) && echo_one(u) == Es::Dead);
                assert(mem(Es::Dead, echo_image(S)));
            }
        },
        Stmt::Val(v) => {
            assert(!mem(Es::Done, S));
            assert(s == Es::Need || s == Es::Dead);
            assert(out_stmt(st, S) == val_image(S));
            if s == Es::Need {
                assert(walk_out(st, s) == seq![(seq![v], Es::Dead)]);
                assert(t == seq![v] && m == Es::Dead);
                mem_val_image(Es::Dead, S);
                assert(mem(Es::Need, S));
                assert(val_one(Es::Need) == Es::Dead);
                assert(exists|u: Es| mem(u, S) && val_one(u) == Es::Dead);
                assert(mem(Es::Dead, val_image(S)));
            } else {
                assert(walk_out(st, s) == seq![(Seq::empty(), Es::Dead)]);
                assert(t.len() == 0 && m == Es::Dead);
                mem_val_image(Es::Dead, S);
                assert(mem(Es::Dead, S));
                assert(val_one(Es::Dead) == Es::Dead);
                assert(exists|u: Es| mem(u, S) && val_one(u) == Es::Dead);
                assert(mem(Es::Dead, val_image(S)));
            }
        },
        Stmt::StatusRet(_) => {
            assert(false);
        },
        Stmt::BareRet => {
            assert(!mem(Es::Need, S));
            assert(walk_out(st, s) == seq![(Seq::empty(), Es::Dead)]);
            assert(t.len() == 0 && m == Es::Dead);
            mem_single(Es::Dead, Es::Dead);
            assert(mem(Es::Dead, seq![Es::Dead]));
            assert(out_stmt(st, S) == seq![Es::Dead]);
        },
        Stmt::If(arms) => {
            assert(arms.len() > 0);
            assert(ok_arms(arms, S));
            assert(walk_out(st, s) == arms_outcomes(arms, s));
            assert(out_stmt(st, S) == arms_out(arms, S));
            arms_outcomes_sound(arms, S, s, t, m);
        },
        Stmt::While(body) => {
            assert(walk_out(st, s) == seq![(Seq::empty(), s)]);
            assert(t.len() == 0 && m == s);
            assert(out_stmt(st, S) == S);
            assert(mem(m, S));
        },
    }
}

proof fn arms_outcomes_sound(
    arms: Seq<Seq<Stmt>>,
    S: Seq<Es>,
    s: Es,
    t: Seq<int>,
    m: Es,
)
    requires
        ok_arms(arms, S),
        arms.len() > 0,
        mem(s, S),
        in_out(t, m, arms_outcomes(arms, s)),
    ensures
        mem(m, arms_out(arms, S)),
        s == Es::Need && m != Es::Need ==> t.len() == 1,
        s == Es::Need && m == Es::Need ==> t.len() == 0,
        s != Es::Need ==> (t.len() == 0 && m != Es::Need),
    decreases size_arms(arms), 0int,
{
    reveal_with_fuel(arms_outcomes, 2);
    reveal_with_fuel(arms_out, 2);
    reveal_with_fuel(ok_arms, 2);
    reveal_with_fuel(out, 2);
    reveal_with_fuel(outcome, 2);
    reveal_with_fuel(then_tail, 2);
    reveal_with_fuel(walk_out, 2);
    assert(ok(arms[0], S));
    assert(ok_arms(arms.drop_first(), S));
    assert(arms_outcomes(arms, s)
        == outcome(arms[0], s) + arms_outcomes(arms.drop_first(), s));
    assert(arms_out(arms, S) == out(arms[0], S) + arms_out(arms.drop_first(), S));
    in_add(t, m, outcome(arms[0], s), arms_outcomes(arms.drop_first(), s));
    if in_out(t, m, outcome(arms[0], s)) {
        outcome_sound(arms[0], S, s, t, m);
        mem_concat(m, out(arms[0], S), arms_out(arms.drop_first(), S));
        assert(mem(m, out(arms[0], S)));
    } else {
        assert(in_out(t, m, arms_outcomes(arms.drop_first(), s)));
        if arms.drop_first().len() == 0 {
            assert(arms_outcomes(arms.drop_first(), s) == Seq::empty());
            assert(false);
        } else {
            arms_outcomes_sound(arms.drop_first(), S, s, t, m);
            mem_concat(m, out(arms[0], S), arms_out(arms.drop_first(), S));
            assert(mem(m, arms_out(arms.drop_first(), S)));
        }
    }
}

// ---- rewrite soundness: the rewrite preserves each path up to phi ----

pub open spec fn phi_pairs(W: Pairs) -> Pairs
    decreases W,
{
    if W.len() == 0 {
        W
    } else {
        seq![(W[0].0, phi(W[0].1))].add(phi_pairs(W.drop_first()))
    }
}

proof fn phi_pairs_len(W: Pairs)
    ensures phi_pairs(W).len() == W.len(),
    decreases W,
{
    reveal_with_fuel(phi_pairs, 2);
    if W.len() == 0 {
    } else {
        df_len(W);
        phi_pairs_len(W.drop_first());
        assert(phi_pairs(W) == seq![(W[0].0, phi(W[0].1))].add(phi_pairs(W.drop_first())));
    }
}

proof fn phi_pairs_nth(W: Pairs, i: int)
    requires 0 <= i < W.len(),
    ensures phi_pairs(W)[i] == (W[i].0, phi(W[i].1)),
    decreases W,
{
    reveal_with_fuel(phi_pairs, 2);
    assert(W.len() > 0);
    df_len(W);
    assert(phi_pairs(W) == seq![(W[0].0, phi(W[0].1))].add(phi_pairs(W.drop_first())));
    if i == 0 {
        assert(phi_pairs(W)[0] == (W[0].0, phi(W[0].1)));
    } else {
        let k = i - 1;
        assert(0 <= k < W.drop_first().len());
        assert(W.drop_first()[k] == W[i]);
        phi_pairs_nth(W.drop_first(), k);
        phi_pairs_len(W.drop_first());
        assert(0 <= k < phi_pairs(W.drop_first()).len());
        assert(seq![(W[0].0, phi(W[0].1))].add(phi_pairs(W.drop_first()))
            == seq![(W[0].0, phi(W[0].1))] + phi_pairs(W.drop_first()));
        assert((seq![(W[0].0, phi(W[0].1))] + phi_pairs(W.drop_first()))[k + 1]
            == phi_pairs(W.drop_first())[k]);
        assert(phi_pairs(W)[i] == phi_pairs(W.drop_first())[k]);
        assert(phi_pairs(W.drop_first())[k]
            == (W.drop_first()[k].0, phi(W.drop_first()[k].1)));
        assert(phi_pairs(W)[i] == (W[i].0, phi(W[i].1)));
    }
}

proof fn in_out_phi_pairs(t: Seq<int>, m: Es, O: Pairs)
    ensures in_out(t, m, O) ==> in_out(t, phi(m), phi_pairs(O)),
{
    if in_out(t, m, O) {
        let i: int = choose|i: int| 0 <= i < O.len() && O[i] == (t, m);
        phi_pairs_len(O);
        phi_pairs_nth(O, i);
        assert(phi_pairs(O)[i] == (t, phi(m)));
        assert(0 <= i < phi_pairs(O).len() && phi_pairs(O)[i] == (t, phi(m)));
        assert(in_out(t, phi(m), phi_pairs(O)));
    }
}

proof fn phi_pairs_add(A: Pairs, B: Pairs)
    ensures phi_pairs(A + B) == phi_pairs(A) + phi_pairs(B),
    decreases A,
{
    reveal_with_fuel(phi_pairs, 2);
    if A.len() == 0 {
        assert(A + B == B);
        assert(phi_pairs(A) == A);
    } else {
        assert((A + B).len() > 0);
        assert((A + B)[0] == A[0]);
        assert((A + B).drop_first() == A.drop_first() + B);
        phi_pairs_add(A.drop_first(), B);
        assert(phi_pairs(A + B)
            == seq![(A[0].0, phi(A[0].1))].add(phi_pairs(A.drop_first() + B)));
        assert(phi_pairs(A) == seq![(A[0].0, phi(A[0].1))].add(phi_pairs(A.drop_first())));
        assert(phi_pairs(A) + phi_pairs(B)
            == seq![(A[0].0, phi(A[0].1))].add(phi_pairs(A.drop_first())) + phi_pairs(B));
        assert(seq![(A[0].0, phi(A[0].1))].add(phi_pairs(A.drop_first())) + phi_pairs(B)
            == seq![(A[0].0, phi(A[0].1))].add(phi_pairs(A.drop_first()) + phi_pairs(B)));
    }
}

proof fn phi_pairs_shift(t1: Seq<int>, O: Pairs)
    ensures phi_pairs(shift(t1, O)) == shift(t1, phi_pairs(O)),
    decreases O,
{
    reveal_with_fuel(phi_pairs, 2);
    reveal_with_fuel(shift, 2);
    if O.len() == 0 {
        assert(shift(t1, O) == O);
        assert(phi_pairs(O) == O);
    } else {
        phi_pairs_shift(t1, O.drop_first());
        phi_pairs_len(O);
        assert(shift(t1, O) == seq![(t1 + O[0].0, O[0].1)].add(shift(t1, O.drop_first())));
        assert(shift(t1, O).len() > 0);
        assert(shift(t1, O)[0] == (t1 + O[0].0, O[0].1));
        assert(shift(t1, O).drop_first() == shift(t1, O.drop_first()));
        assert(phi_pairs(shift(t1, O))
            == seq![(t1 + O[0].0, phi(O[0].1))].add(phi_pairs(shift(t1, O.drop_first()))));
        assert(phi_pairs(O) == seq![(O[0].0, phi(O[0].1))].add(phi_pairs(O.drop_first())));
        assert(phi_pairs(O).len() > 0);
        assert(phi_pairs(O)[0] == (O[0].0, phi(O[0].1)));
        assert(phi_pairs(O).drop_first() == phi_pairs(O.drop_first()));
        assert(shift(t1, phi_pairs(O))
            == seq![(t1 + O[0].0, phi(O[0].1))].add(shift(t1, phi_pairs(O.drop_first()))));
    }
}

proof fn then_tail_phi(
    st: Stmt,
    S: Seq<Es>,
    s: Es,
    W: Pairs,
    tail: Seq<Stmt>,
)
    requires
        ok_stmt(st, S),
        mem(s, S),
        ok(tail, out_stmt(st, S)),
        forall|t1: Seq<int>, m1: Es| in_out(t1, m1, W) ==> in_out(t1, m1, walk_out(st, s)),
    ensures phi_pairs(then_tail(W, tail)) == then_tail(phi_pairs(W), rw_seq(tail)),
    decreases size_seq(tail) + size(st), W.len(),
{
    reveal_with_fuel(phi_pairs, 2);
    reveal_with_fuel(then_tail, 2);
    reveal_with_fuel(rw_seq, 2);
    if W.len() == 0 {
        assert(then_tail(W, tail) == Seq::empty());
        assert(phi_pairs(W) == W);
        assert(phi_pairs(Seq::empty()) == Seq::empty());
        assert(then_tail(phi_pairs(W), rw_seq(tail)) == Seq::empty());
    } else {
        assert(then_tail(W, tail)
            == shift(W[0].0, outcome(tail, W[0].1)) + then_tail(W.drop_first(), tail));
        assert(0 <= 0 < W.len() && W[0] == (W[0].0, W[0].1));
        assert(in_out(W[0].0, W[0].1, W));
        assert(in_out(W[0].0, W[0].1, walk_out(st, s)));
        walk_out_sound(st, S, s, W[0].0, W[0].1);
        assert(mem(W[0].1, out_stmt(st, S)));
        outcome_phi(tail, out_stmt(st, S), W[0].1);
        phi_pairs_add(shift(W[0].0, outcome(tail, W[0].1)), then_tail(W.drop_first(), tail));
        phi_pairs_shift(W[0].0, outcome(tail, W[0].1));
        df_len(W);
        assert(W.drop_first().len() < W.len());
        assert forall|t1: Seq<int>, m1: Es|
            in_out(t1, m1, W.drop_first()) implies in_out(t1, m1, walk_out(st, s)) by {
            in_out_tail(t1, m1, W);
        }
        then_tail_phi(st, S, s, W.drop_first(), tail);
        assert(phi_pairs(W) == seq![(W[0].0, phi(W[0].1))].add(phi_pairs(W.drop_first())));
        assert(phi_pairs(W).len() > 0);
        assert(phi_pairs(W)[0] == (W[0].0, phi(W[0].1)));
        assert(phi_pairs(W).drop_first() == phi_pairs(W.drop_first()));
        assert(then_tail(phi_pairs(W), rw_seq(tail))
            == shift(phi_pairs(W)[0].0, outcome(rw_seq(tail), phi_pairs(W)[0].1))
                + then_tail(phi_pairs(W).drop_first(), rw_seq(tail)));
    }
}

proof fn arms_outcomes_phi(arms: Seq<Seq<Stmt>>, S: Seq<Es>, s: Es)
    requires
        ok_arms(arms, S),
        mem(s, S),
    ensures phi_pairs(arms_outcomes(arms, s)) == arms_outcomes(rw_arms(arms), phi(s)),
    decreases size_arms(arms), 0int,
{
    reveal_with_fuel(arms_outcomes, 2);
    reveal_with_fuel(rw_arms, 2);
    if arms.len() == 0 {
        assert(arms_outcomes(arms, s) == Seq::empty());
        assert(rw_arms(arms) == arms);
        assert(arms_outcomes(rw_arms(arms), phi(s)) == Seq::empty());
    } else {
        assert(ok(arms[0], S));
        assert(ok_arms(arms.drop_first(), S));
        assert(arms_outcomes(arms, s)
            == outcome(arms[0], s) + arms_outcomes(arms.drop_first(), s));
        assert(rw_arms(arms)
            == seq![rw_seq(arms[0])].add(rw_arms(arms.drop_first())));
        assert(rw_arms(arms).len() > 0);
        assert(rw_arms(arms)[0] == rw_seq(arms[0]));
        assert(rw_arms(arms).drop_first() == rw_arms(arms.drop_first()));
        assert(arms_outcomes(rw_arms(arms), phi(s))
            == outcome(rw_seq(arms[0]), phi(s))
                + arms_outcomes(rw_arms(arms.drop_first()), phi(s)));
        phi_pairs_add(outcome(arms[0], s), arms_outcomes(arms.drop_first(), s));
        outcome_phi(arms[0], S, s);
        arms_outcomes_phi(arms.drop_first(), S, s);
    }
}

proof fn walk_out_phi(st: Stmt, S: Seq<Es>, s: Es)
    requires
        ok_stmt(st, S),
        mem(s, S),
    ensures walk_out(rw_stmt(st), phi(s)) == phi_pairs(walk_out(st, s)),
    decreases size(st), 0int,
{
    reveal_with_fuel(walk_out, 2);
    reveal_with_fuel(rw_stmt, 2);
    reveal_with_fuel(ok_stmt, 2);
    reveal_with_fuel(phi_pairs, 2);
    match st {
        Stmt::Silent => {
            assert(walk_out(st, s) == seq![(Seq::empty(), s)]);
            assert(rw_stmt(st) == st);
            assert(phi_pairs(seq![(Seq::empty(), s)]) == seq![(Seq::empty(), phi(s))]);
            assert(walk_out(rw_stmt(st), phi(s)) == seq![(Seq::empty(), phi(s))]);
        },
        Stmt::Echo(v) => {
            assert(!mem(Es::Done, S));
            assert(s == Es::Need || s == Es::Dead);
            assert(rw_stmt(st) == Stmt::Val(v));
            if s == Es::Need {
                assert(walk_out(st, s) == seq![(seq![v], Es::Done)]);
                assert(phi(s) == Es::Need && phi(Es::Done) == Es::Dead);
                assert(phi_pairs(seq![(seq![v], Es::Done)]) == seq![(seq![v], Es::Dead)]);
                assert(walk_out(Stmt::Val(v), Es::Need) == seq![(seq![v], Es::Dead)]);
            } else {
                assert(walk_out(st, s) == seq![(Seq::empty(), Es::Dead)]);
                assert(phi(s) == Es::Dead);
                assert(phi_pairs(seq![(Seq::empty(), Es::Dead)]) == seq![(Seq::empty(), Es::Dead)]);
                assert(walk_out(Stmt::Val(v), Es::Dead) == seq![(Seq::empty(), Es::Dead)]);
            }
        },
        Stmt::Call(v) => {
            assert(!mem(Es::Done, S));
            assert(s == Es::Need || s == Es::Dead);
            assert(rw_stmt(st) == Stmt::Val(v));
            if s == Es::Need {
                assert(walk_out(st, s) == seq![(seq![v], Es::Done)]);
                assert(phi(s) == Es::Need && phi(Es::Done) == Es::Dead);
                assert(phi_pairs(seq![(seq![v], Es::Done)]) == seq![(seq![v], Es::Dead)]);
                assert(walk_out(Stmt::Val(v), Es::Need) == seq![(seq![v], Es::Dead)]);
            } else {
                assert(walk_out(st, s) == seq![(Seq::empty(), Es::Dead)]);
                assert(phi(s) == Es::Dead);
                assert(phi_pairs(seq![(Seq::empty(), Es::Dead)]) == seq![(Seq::empty(), Es::Dead)]);
                assert(walk_out(Stmt::Val(v), Es::Dead) == seq![(Seq::empty(), Es::Dead)]);
            }
        },
        Stmt::Val(v) => {
            assert(!mem(Es::Done, S));
            assert(s == Es::Need || s == Es::Dead);
            assert(rw_stmt(st) == st);
            if s == Es::Need {
                assert(walk_out(st, s) == seq![(seq![v], Es::Dead)]);
                assert(phi(s) == Es::Need && phi(Es::Dead) == Es::Dead);
                assert(phi_pairs(seq![(seq![v], Es::Dead)]) == seq![(seq![v], Es::Dead)]);
                assert(walk_out(st, Es::Need) == seq![(seq![v], Es::Dead)]);
            } else {
                assert(walk_out(st, s) == seq![(Seq::empty(), Es::Dead)]);
                assert(phi(s) == Es::Dead);
                assert(phi_pairs(seq![(Seq::empty(), Es::Dead)]) == seq![(Seq::empty(), Es::Dead)]);
                assert(walk_out(st, Es::Dead) == seq![(Seq::empty(), Es::Dead)]);
            }
        },
        Stmt::StatusRet(_) => {
            assert(false);
        },
        Stmt::BareRet => {
            assert(!mem(Es::Need, S));
            assert(s != Es::Need);
            assert(walk_out(st, s) == seq![(Seq::empty(), Es::Dead)]);
            assert(rw_stmt(st) == Stmt::Silent);
            assert(phi(s) == Es::Dead);
            assert(phi_pairs(seq![(Seq::empty(), Es::Dead)]) == seq![(Seq::empty(), Es::Dead)]);
            assert(walk_out(Stmt::Silent, Es::Dead) == seq![(Seq::empty(), Es::Dead)]);
        },
        Stmt::If(arms) => {
            assert(arms.len() > 0);
            assert(ok_arms(arms, S));
            assert(walk_out(st, s) == arms_outcomes(arms, s));
            assert(rw_stmt(st) == Stmt::If(rw_arms(arms)));
            assert(walk_out(rw_stmt(st), phi(s)) == arms_outcomes(rw_arms(arms), phi(s)));
            arms_outcomes_phi(arms, S, s);
        },
        Stmt::While(_) => {
            assert(walk_out(st, s) == seq![(Seq::empty(), s)]);
            assert(phi_pairs(seq![(Seq::empty(), s)]) == seq![(Seq::empty(), phi(s))]);
            assert(walk_out(rw_stmt(st), phi(s)) == seq![(Seq::empty(), phi(s))]);
        },
    }
}

proof fn outcome_phi(ss: Seq<Stmt>, S: Seq<Es>, s: Es)
    requires
        ok(ss, S),
        mem(s, S),
    ensures phi_pairs(outcome(ss, s)) == outcome(rw_seq(ss), phi(s)),
    decreases size_seq(ss), 0int,
{
    reveal_with_fuel(outcome, 2);
    reveal_with_fuel(then_tail, 2);
    reveal_with_fuel(rw_seq, 2);
    reveal_with_fuel(phi_pairs, 2);
    if ss.len() == 0 {
        assert(outcome(ss, s) == seq![(Seq::empty(), s)]);
        assert(rw_seq(ss) == ss);
        assert(phi_pairs(seq![(Seq::empty(), s)]) == seq![(Seq::empty(), phi(s))]);
        assert(outcome(ss, phi(s)) == seq![(Seq::empty(), phi(s))]);
    } else {
        assert(ok_stmt(ss[0], S));
        assert(ok(ss.drop_first(), out_stmt(ss[0], S)));
        assert(outcome(ss, s) == then_tail(walk_out(ss[0], s), ss.drop_first()));
        assert(rw_seq(ss) == seq![rw_stmt(ss[0])].add(rw_seq(ss.drop_first())));
        assert(rw_seq(ss).len() > 0);
        assert(rw_seq(ss)[0] == rw_stmt(ss[0]));
        assert(rw_seq(ss).drop_first() == rw_seq(ss.drop_first()));
        assert(outcome(rw_seq(ss), phi(s))
            == then_tail(walk_out(rw_stmt(ss[0]), phi(s)), rw_seq(ss.drop_first())));
        walk_out_phi(ss[0], S, s);
        assert(phi_pairs(walk_out(ss[0], s)) == walk_out(rw_stmt(ss[0]), phi(s)));
        assert forall|t1: Seq<int>, m1: Es|
            in_out(t1, m1, walk_out(ss[0], s)) implies in_out(t1, m1, walk_out(ss[0], s)) by {
        }
        then_tail_phi(ss[0], S, s, walk_out(ss[0], s), ss.drop_first());
    }
}

proof fn rw_outcome(ss: Seq<Stmt>, S: Seq<Es>, s: Es, t: Seq<int>, m: Es)
    requires
        ok(ss, S),
        mem(s, S),
        in_out(t, m, outcome(ss, s)),
    ensures in_out(t, phi(m), outcome(rw_seq(ss), phi(s))),
{
    outcome_phi(ss, S, s);
    in_out_phi_pairs(t, m, outcome(ss, s));
}

// THE OBLIGATION (whole pass, statement position): an accepted body's path
// emits exactly one value v; the rewritten body returns the same v and
// prints nothing (outcome pair (t, Dead)); the wrapped call prints
// v + newline with status 0 -- the same bytes and the same status as the
// original call.
proof fn echo_return_sound(ss: Seq<Stmt>, t: Seq<int>, m: Es)
    requires
        accepted(ss),
        in_out(t, m, outcome(ss, Es::Need)),
    ensures
        t.len() == 1,
        in_out(t, Es::Dead, outcome(rw_seq(ss), Es::Need)),
        stmt_bytes(t[0]) == seq![t[0], 10int],
        stmt_status() == 0int,
{
    reveal_with_fuel(ok, 2);
    reveal_with_fuel(out, 2);
    assert(ok(ss, seq![Es::Need]));
    assert(all_end(out(ss, seq![Es::Need])));
    mem_single(Es::Need, Es::Need);
    assert(mem(Es::Need, seq![Es::Need]));
    outcome_sound(ss, seq![Es::Need], Es::Need, t, m);
    assert(mem(m, out(ss, seq![Es::Need])));
    let k: int = choose|k: int|
        0 <= k < out(ss, seq![Es::Need]).len() && out(ss, seq![Es::Need])[k] == m;
    assert(m == Es::Done || m == Es::Dead);
    assert(m != Es::Need);
    assert(t.len() == 1);
    assert(phi(Es::Need) == Es::Need);
    assert(phi(m) == Es::Dead);
    rw_outcome(ss, seq![Es::Need], Es::Need, t, m);
}

// ---- Fidelity pins (the source's unit tests) ----

// `f(){ echo hi; return 3; }`: a status return refuses the body.
proof fn pin_status_return_refused()
    ensures !ok(seq![Stmt::Echo(104), Stmt::StatusRet(3)], seq![Es::Need]),
{
    reveal_with_fuel(ok, 3);
    reveal_with_fuel(ok_stmt, 3);
    reveal_with_fuel(out_stmt, 3);
    reveal_with_fuel(echo_image, 3);
    reveal_with_fuel(ok_arms, 3);
    reveal_with_fuel(arms_out, 3);
    assert(!ok_stmt(Stmt::StatusRet(3), seq![Es::Done]));
    assert(out_stmt(Stmt::Echo(104), seq![Es::Need]) == seq![Es::Done]);
    assert(seq![Stmt::Echo(104), Stmt::StatusRet(3)][0] == Stmt::Echo(104));
    assert(seq![Stmt::Echo(104), Stmt::StatusRet(3)].drop_first()
        == seq![Stmt::StatusRet(3)]);
    assert(seq![Stmt::StatusRet(3)][0] == Stmt::StatusRet(3));
    assert(seq![Stmt::StatusRet(3)].drop_first().len() == 0);
    assert(!ok(seq![Stmt::StatusRet(3)], seq![Es::Done]));
    assert(!ok(seq![Stmt::Echo(104), Stmt::StatusRet(3)], seq![Es::Need]));
}

// `f(){ echo hi; return; }` stays eligible (the bare-return arm).
proof fn pin_bare_return_after_echo_ok()
    ensures accepted(seq![Stmt::Echo(104), Stmt::BareRet]),
{
    reveal_with_fuel(ok, 3);
    reveal_with_fuel(ok_stmt, 3);
    reveal_with_fuel(out, 3);
    reveal_with_fuel(out_stmt, 3);
    reveal_with_fuel(echo_image, 3);
    reveal_with_fuel(ok_arms, 3);
    reveal_with_fuel(arms_out, 3);
    assert(!mem(Es::Done, seq![Es::Need]));
    assert(ok_stmt(Stmt::Echo(104), seq![Es::Need]));
    assert(out_stmt(Stmt::Echo(104), seq![Es::Need]) == seq![Es::Done]);
    assert(!mem(Es::Need, seq![Es::Done]));
    assert(ok_stmt(Stmt::BareRet, seq![Es::Done]));
    assert(out_stmt(Stmt::BareRet, seq![Es::Done]) == seq![Es::Dead]);
    assert(seq![Stmt::Echo(104), Stmt::BareRet][0] == Stmt::Echo(104));
    assert(seq![Stmt::Echo(104), Stmt::BareRet].drop_first() == seq![Stmt::BareRet]);
    assert(seq![Stmt::Echo(104), Stmt::BareRet].drop_first()[0] == Stmt::BareRet);
    assert(seq![Stmt::BareRet].drop_first().len() == 0);
    assert(ok(seq![Stmt::Echo(104), Stmt::BareRet], seq![Es::Need]));
    assert(out(seq![Stmt::Echo(104), Stmt::BareRet], seq![Es::Need]) == seq![Es::Dead]);
    assert(all_end(seq![Es::Dead]));
}

// `f(){ return; }` refuses: a no-output path loses the channel.
proof fn pin_bare_return_before_echo_refuses()
    ensures !ok(seq![Stmt::BareRet], seq![Es::Need]),
{
    reveal_with_fuel(ok, 3);
    reveal_with_fuel(ok_stmt, 3);
    mem_single(Es::Need, Es::Need);
    assert(mem(Es::Need, seq![Es::Need]));
    assert(!ok_stmt(Stmt::BareRet, seq![Es::Need]));
}

// A status return inside an `if` arm refuses the whole body.
proof fn pin_status_return_in_an_arm_refused()
    ensures !accepted(seq![Stmt::If(
        seq![
            seq![Stmt::Echo(104), Stmt::StatusRet(3)],
            seq![Stmt::Echo(104)],
        ],
    )]),
{
    reveal_with_fuel(ok, 3);
    reveal_with_fuel(ok_stmt, 3);
    reveal_with_fuel(out_stmt, 3);
    reveal_with_fuel(ok_arms, 3);
    reveal_with_fuel(arms_out, 3);
    reveal_with_fuel(echo_image, 3);
    reveal_with_fuel(ok_arms, 3);
    let arms = seq![seq![Stmt::Echo(104), Stmt::StatusRet(3)], seq![Stmt::Echo(104)]];
    assert(arms.len() == 2);
    assert(arms[0] == seq![Stmt::Echo(104), Stmt::StatusRet(3)]);
    assert(arms[1] == seq![Stmt::Echo(104)]);
    assert(arms.drop_first() == seq![seq![Stmt::Echo(104)]]);
    assert(arms.drop_first().len() == 1);
    assert(arms.drop_first()[0] == seq![Stmt::Echo(104)]);
    assert(arms.drop_first().drop_first().len() == 0);
    mem_single(Es::Done, Es::Done);
    assert(mem(Es::Done, seq![Es::Done]));
    assert(!ok_stmt(Stmt::StatusRet(3), seq![Es::Done]));
    assert(out_stmt(Stmt::Echo(104), seq![Es::Need]) == seq![Es::Done]);
    assert(seq![Stmt::Echo(104), Stmt::StatusRet(3)][0] == Stmt::Echo(104));
    assert(seq![Stmt::Echo(104), Stmt::StatusRet(3)].drop_first()
        == seq![Stmt::StatusRet(3)]);
    assert(!ok(seq![Stmt::Echo(104), Stmt::StatusRet(3)], seq![Es::Need]));
    assert(!ok_arms(arms, seq![Es::Need]));
    assert(!ok(seq![Stmt::If(arms)], seq![Es::Need]));
}

// Whole pass, statement position (the key law with a negative control): the
// body `echo 72` prints 72 + newline with status 0; the rewritten body
// returns 72 and prints nothing; the wrapped call prints the same bytes.
proof fn pin_whole_pass_statement_position()
    ensures
        accepted(seq![Stmt::Echo(72)]),
        in_out(seq![72int], Es::Dead, outcome(rw_seq(seq![Stmt::Echo(72)]), Es::Need)),
        stmt_bytes(72) == seq![72int, 10int],
        bare_bytes() != stmt_bytes(72),
{
    reveal_with_fuel(rw_seq, 3);
    reveal_with_fuel(rw_stmt, 3);
    reveal_with_fuel(rw_arms, 3);
    reveal_with_fuel(outcome, 3);
    reveal_with_fuel(then_tail, 3);
    reveal_with_fuel(walk_out, 3);
    reveal_with_fuel(arms_outcomes, 3);
    reveal_with_fuel(shift, 3);
    reveal_with_fuel(out, 3);
    reveal_with_fuel(out_stmt, 3);
    reveal_with_fuel(ok, 3);
    reveal_with_fuel(ok_stmt, 3);
    reveal_with_fuel(ok_arms, 3);
    reveal_with_fuel(arms_out, 3);
    reveal_with_fuel(echo_image, 3);
    reveal_with_fuel(val_image, 3);
    reveal_with_fuel(size, 3);
    reveal_with_fuel(size_seq, 3);
    reveal_with_fuel(size_arms, 3);
    assert(!mem(Es::Done, seq![Es::Need]));
    assert(ok_stmt(Stmt::Echo(72), seq![Es::Need]));
    assert(out_stmt(Stmt::Echo(72), seq![Es::Need]) == seq![Es::Done]);
    assert(ok(seq![Stmt::Echo(72)], seq![Es::Need]));
    assert(out(seq![Stmt::Echo(72)], seq![Es::Need]) == seq![Es::Done]);
    assert(all_end(seq![Es::Done]));
    assert(walk_out(Stmt::Echo(72), Es::Need) == seq![(seq![72int], Es::Done)]);
    assert(in_out(seq![72int], Es::Done, outcome(seq![Stmt::Echo(72)], Es::Need)));
    echo_return_sound(seq![Stmt::Echo(72)], seq![72int], Es::Done);
    pin_bare_is_not_echo(72int);
}

// Whole pass, nested `if`: both arms' values survive the rewrite.
proof fn pin_nested_if_whole_pass()
    ensures
        accepted(seq![Stmt::If(seq![seq![Stmt::Echo(49)], seq![Stmt::Echo(48)]])]),
        in_out(
            seq![49int],
            Es::Dead,
            outcome(
                rw_seq(seq![Stmt::If(seq![seq![Stmt::Echo(49)], seq![Stmt::Echo(48)]])]),
                Es::Need,
            ),
        ),
        in_out(
            seq![48int],
            Es::Dead,
            outcome(
                rw_seq(seq![Stmt::If(seq![seq![Stmt::Echo(49)], seq![Stmt::Echo(48)]])]),
                Es::Need,
            ),
        ),
{
    reveal_with_fuel(rw_seq, 3);
    reveal_with_fuel(rw_stmt, 3);
    reveal_with_fuel(rw_arms, 3);
    reveal_with_fuel(outcome, 3);
    reveal_with_fuel(then_tail, 3);
    reveal_with_fuel(walk_out, 3);
    reveal_with_fuel(arms_outcomes, 3);
    reveal_with_fuel(shift, 3);
    reveal_with_fuel(out, 3);
    reveal_with_fuel(out_stmt, 3);
    reveal_with_fuel(ok, 3);
    reveal_with_fuel(ok_stmt, 3);
    reveal_with_fuel(ok_arms, 3);
    reveal_with_fuel(arms_out, 3);
    reveal_with_fuel(echo_image, 3);
    reveal_with_fuel(val_image, 3);
    reveal_with_fuel(size, 3);
    reveal_with_fuel(size_seq, 3);
    reveal_with_fuel(size_arms, 3);
    let ss = seq![Stmt::If(seq![seq![Stmt::Echo(49)], seq![Stmt::Echo(48)]])];
    pin_both_arms_return();
    let arms = seq![seq![Stmt::Echo(49)], seq![Stmt::Echo(48)]];
    assert(arms.len() == 2);
    assert(arms[0] == seq![Stmt::Echo(49)]);
    assert(arms[1] == seq![Stmt::Echo(48)]);
    assert(arms.drop_first() == seq![seq![Stmt::Echo(48)]]);
    assert(arms.drop_first().len() == 1);
    assert(arms.drop_first()[0] == seq![Stmt::Echo(48)]);
    assert(arms.drop_first().drop_first().len() == 0);
    assert(walk_out(Stmt::Echo(49), Es::Need) == seq![(seq![49int], Es::Done)]);
    assert(walk_out(Stmt::Echo(48), Es::Need) == seq![(seq![48int], Es::Done)]);
    assert(outcome(seq![Stmt::Echo(49)], Es::Need) == seq![(seq![49int], Es::Done)]);
    assert(outcome(seq![Stmt::Echo(48)], Es::Need) == seq![(seq![48int], Es::Done)]);
    assert(in_out(seq![49int], Es::Done, outcome(seq![Stmt::Echo(49)], Es::Need)));
    assert(in_out(seq![48int], Es::Done, outcome(seq![Stmt::Echo(48)], Es::Need)));
    assert(arms_outcomes(arms, Es::Need)
        == outcome(arms[0], Es::Need) + arms_outcomes(arms.drop_first(), Es::Need));
    assert(arms_outcomes(arms.drop_first(), Es::Need)
        == outcome(arms[1], Es::Need) + arms_outcomes(arms.drop_first().drop_first(), Es::Need));
    assert(arms_outcomes(arms.drop_first().drop_first(), Es::Need) == Seq::empty());
    assert(walk_out(ss[0], Es::Need) == arms_outcomes(arms, Es::Need));
    assert(walk_out(ss[0], Es::Need)
        == seq![(seq![49int], Es::Done), (seq![48int], Es::Done)]);
    assert(ss[0] == Stmt::If(arms));
    assert(ss.drop_first().len() == 0);
    assert(outcome(ss, Es::Need) == then_tail(walk_out(ss[0], Es::Need), ss.drop_first()));
    assert(then_tail(seq![(seq![49int], Es::Done), (seq![48int], Es::Done)], Seq::empty())
        == seq![(seq![49int], Es::Done), (seq![48int], Es::Done)]);
    assert(outcome(ss, Es::Need)
        == seq![(seq![49int], Es::Done), (seq![48int], Es::Done)]);
    assert(in_out(seq![49int], Es::Done, outcome(ss, Es::Need)));
    assert(in_out(seq![48int], Es::Done, outcome(ss, Es::Need)));
    echo_return_sound(ss, seq![49int], Es::Done);
    echo_return_sound(ss, seq![48int], Es::Done);
}

fn main() {}

}
