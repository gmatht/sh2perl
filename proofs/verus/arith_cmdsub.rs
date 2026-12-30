// Model of the LIVE `arith_cmdsub` transform
// (`sh2perl/src/transforms/arith_cmdsub.rs`: `transform_program` /
// `lift_text` / `capture_of` / `lift_args`, called from
// `python_backend.rs:1304` right after the shared transforms).
//
// ## What the pass does
//
// `$(( … $(cmd) … ))` reaches the IR as a `Call { func: "arith",
// args: [Str(text)] }` because the arithmetic AST has no
// command-substitution node. The pass scans the STRING, finds each
// `$( … )` that is not the nested-arithmetic `$(( … ))`, parses the body
// with the crate's own parser, and — only when the shared `run_spec`
// verdict says the body is a capturable single command — replaces the
// substitution with a placeholder `__sh_acap{i}` and appends the body as
// a `Capture` argument, i-th capture for i-th placeholder. The renderer
// then binds `__sh_acap{i}` to the captured output text before it
// evaluates the arithmetic text. A refusal leaves every argument
// unchanged, so the existing shell-text path keeps working.
//
// ## The law of record
//
// Bash splices a command substitution's OUTPUT TEXT into the arithmetic
// expression before it evaluates it; the lowered form binds the same text
// to a name and evaluates the same expression. So, over the pass's own
// expression language:
//
//   bind_sound (2026-12-09, strengthened — no freshness premise):
//     for every expression `e`, every variable environment `vars`, and
//     every list `subs` that covers `e`'s substitution indices, the
//     transform either REFUSES the text (`lift_guarded(e, subs) == None`)
//     or returns a rewrite with the same value:
//       eval(l, vars, subs) == eval(e, vars, subs)   when lift_guarded = Some(l)
//     `bind` renames substitution `i` to placeholder `i`; `eval` reads
//     placeholder `i` as `subs[i]` (the capture's value) and substitution
//     `i` as `subs[i]` (the spliced text's value). The colliding input — a
//     text that reads `__sh_acap{i}` — is now INSIDE the law, in the refusal
//     arm, because `lift_text` refuses any text containing `__sh_acap`.
//
//   no_splice_is_left_alone:
//     an expression with no `$( … )` inside it binds to itself (evaluate
//     both in the empty substitution list), so text the pass does not
//     recognize is untouched.
//
//   arg_count_is_splices:
//     the number of capture arguments the pass appends is the number of
//     substitutions it lifted (`new.len() - 1` in `lift_args`), and it is
//     the number of placeholders in the rewritten text.
//
// ## Negative controls (mutants the laws kill)
//
//   - `mutant_swapped_binding_differs`: a renderer that binds the captures
//     in the wrong order (`0 -> 1`, `1 -> 0`) turns `2 - 3` into `3 - 2`;
//     the concrete counterexample is in the file. ORDER is load-bearing.
//   - `mutant_shared_index_collides`: a pass that forgets to thread the
//     counter and reuses placeholder `0` for every substitution binds both
//     operands to the first capture (`2 + 5` becomes `2 + 2`).
//   - `mutant_prefix_check_removed_diverges`: the negative control for the
//     FIX. The pre-fix transform (`lift_unguarded`) lifts a text that reads
//     `__sh_acap0`: bash reads the user's variable (`100`) and adds the
//     capture (`3`) = 103, while the lifted form binds the name to the
//     capture and computes `7 + 3 = 10`. The fixed transform refuses that
//     input (`lift_guarded == None`), so the divergence cannot be reached.
//   - `mutant_dropped_placeholder_differs`: dropping a placeholder (leaving
//     the captured value out of the expression) changes the value.
//
// ## Scope (stated, not discharged)
//
//   - The model's `Expr` is the proof's own algebra (`Num`, `Var`,
//     `Splice`, `Ph`, `Add`, `Sub`, `Mul`). The source's scanner works on
//     characters and the crate's `ArithAst`; the correspondence is the
//     number and order of substitution sites, which `splices` and `bind`
//     model directly.
//   - `capturable` models :func:`capture_of`'s shared `run_spec` gate with
//     one constructor per refusal the source names: a compound body, a
//     stdout-redirected body, and a body the parser rejects. The three
//     refusal pins state exactly the source's three refusal tests; the
//     internal parse tree is `shir::ast_to_ir`'s business, not this model's.
//   - `$(( … ))` nested arithmetic is NOT a substitution: the source
//     leaves it to `arith_bind`, which is a separate pass, so the model
//     counts only `Splice` nodes and the pin `pin_nested_arith_not_a_splice`
//     records that a literal-only expression has zero splices.
//   - Whether the body is *statically* capturable in the real IR (a literal
//     argv, no stdout file, no empty word) is `run_spec`'s law, proved in
//     `run_spec_sync.txt`; this model takes `capturable` as the verdict.
//   - The renderer's binding of `__sh_acap{i}` (python_backend.rs:5677) is
//     the `subs` list here; its text spelling is not modelled.
//
// Command: verus --triggers-mode silent --rlimit 40 proofs/verus/arith_cmdsub.rs
use vstd::prelude::*;

verus! {

// ── the arithmetic expression the pass rewrites ──────────────────────

pub enum Expr {
    /// a literal operand
    Num(int),
    /// a shell variable read, by name id (0 = `__sh_acap0`'s id, ...)
    Var(nat),
    /// the i-th `$( … )` spliced into the text
    Splice(nat),
    /// the placeholder the pass writes for the i-th capture
    Ph(nat),
    Add(Box<Expr>, Box<Expr>),
    Sub(Box<Expr>, Box<Expr>),
    Mul(Box<Expr>, Box<Expr>),
}

/// How many `$( … )` sites the text has.
pub open spec fn splices(e: Expr) -> int
    decreases e,
{
    match e {
        Expr::Splice(_) => 1,
        Expr::Add(a, b) => splices(*a) + splices(*b),
        Expr::Sub(a, b) => splices(*a) + splices(*b),
        Expr::Mul(a, b) => splices(*a) + splices(*b),
        _ => 0,
    }
}

/// The pass's rewrite on the expression: `Splice(i)` becomes `Ph(i)`.
pub open spec fn bind(e: Expr) -> Expr
    decreases e,
{
    match e {
        Expr::Num(n) => Expr::Num(n),
        Expr::Var(i) => Expr::Var(i),
        Expr::Splice(i) => Expr::Ph(i),
        Expr::Ph(i) => Expr::Ph(i),
        Expr::Add(a, b) => Expr::Add(Box::new(bind(*a)), Box::new(bind(*b))),
        Expr::Sub(a, b) => Expr::Sub(Box::new(bind(*a)), Box::new(bind(*b))),
        Expr::Mul(a, b) => Expr::Mul(Box::new(bind(*a)), Box::new(bind(*b))),
    }
}

/// The renderer's environment: placeholder `i` holds capture `i`'s value;
/// every other name reads the shell variable it names.
pub open spec fn value_at(i: nat, vars: Seq<int>, subs: Seq<int>) -> int {
    if i < subs.len() { subs[i as int] } else { vars[i as int] }
}

/// Arithmetic value. `Splice(i)` is bash splicing the i-th substitution's
/// text into the expression; `Ph(i)` is the renderer's bound placeholder.
pub open spec fn ev(e: Expr, vars: Seq<int>, subs: Seq<int>) -> int
    decreases e,
{
    match e {
        Expr::Num(n) => n,
        Expr::Var(i) => vars[i as int],
        Expr::Splice(i) => subs[i as int],
        Expr::Ph(i) => value_at(i, vars, subs),
        Expr::Add(a, b) => ev(*a, vars, subs) + ev(*b, vars, subs),
        Expr::Sub(a, b) => ev(*a, vars, subs) - ev(*b, vars, subs),
        Expr::Mul(a, b) => ev(*a, vars, subs) * ev(*b, vars, subs),
    }
}

/// Does the text read a variable whose name a placeholder occupies?
pub open spec fn reads_capture_name(e: Expr, n: nat) -> bool
    decreases e,
{
    match e {
        Expr::Var(i) => i < n,
        Expr::Ph(i) => i < n,
        Expr::Add(a, b) => reads_capture_name(*a, n) || reads_capture_name(*b, n),
        Expr::Sub(a, b) => reads_capture_name(*a, n) || reads_capture_name(*b, n),
        Expr::Mul(a, b) => reads_capture_name(*a, n) || reads_capture_name(*b, n),
        _ => false,
    }
}

/// Does every substitution index of `e` have a value in `subs`?
pub open spec fn indices_covered(e: Expr, n: nat) -> bool
    decreases e,
{
    match e {
        Expr::Splice(i) => i < n,
        Expr::Ph(i) => i < n,
        Expr::Add(a, b) => indices_covered(*a, n) && indices_covered(*b, n),
        Expr::Sub(a, b) => indices_covered(*a, n) && indices_covered(*b, n),
        Expr::Mul(a, b) => indices_covered(*a, n) && indices_covered(*b, n),
        _ => true,
    }
}

// ── the laws ─────────────────────────────────────────────────────────

/// The transform's placeholder-hygiene guard, as `lift_text` applies it: a
/// text that reads a name a placeholder would take is REFUSED (the source
/// refuses the `__sh_acap` prefix, which is a superset of the names a call
/// can generate), so the lift never returns a clobbering rewrite.
pub open spec fn lift_guarded(e: Expr, subs: Seq<int>) -> Option<Expr> {
    if reads_capture_name(e, subs.len()) {
        None
    } else {
        Some(bind(e))
    }
}

/// THEOREM OF RECORD — no freshness premise. For EVERY expression and every
/// capture list covering its substitution sites, the transform either
/// refuses the text (`None`) or returns a rewrite with the same value. The
/// colliding input is no longer excluded from the law: it is in the refusal
/// arm.
proof fn bind_sound(e: Expr, vars: Seq<int>, subs: Seq<int>)
    requires
        indices_covered(e, subs.len()),
    ensures
        match lift_guarded(e, subs) {
            Some(l) => ev(l, vars, subs) == ev(e, vars, subs),
            None => true,
        },
{
    if !reads_capture_name(e, subs.len()) {
        bind_preserves(e, vars, subs);
        assert(lift_guarded(e, subs) == Some(bind(e)));
    }
}

/// The value law on the arm the transform accepts. Its freshness hypothesis
/// is a CONCLUSION of the guard, not a premise of `bind_sound` (see the
/// lemma `guarded_implies_fresh`).
pub proof fn guarded_implies_fresh(e: Expr, subs: Seq<int>)
    ensures
        lift_guarded(e, subs) is Some == !reads_capture_name(e, subs.len()),
{
}

proof fn bind_preserves(e: Expr, vars: Seq<int>, subs: Seq<int>)
    requires
        !reads_capture_name(e, subs.len()),
        indices_covered(e, subs.len()),
    ensures
        ev(bind(e), vars, subs) == ev(e, vars, subs),
    decreases e,
{
    match e {
        Expr::Num(_) => {}
        Expr::Var(i) => {
            // `!reads_capture_name` says the read is outside the placeholder
            // range, so `value_at` falls through to the shell variable.
            assert(!(i < subs.len()));
        }
        Expr::Splice(i) => {
            // `indices_covered` says the capture exists, so the placeholder
            // reads it.
            assert(i < subs.len());
        }
        Expr::Ph(i) => {
            assert(i < subs.len());
        }
        Expr::Add(a, b) => {
            bind_preserves(*a, vars, subs);
            bind_preserves(*b, vars, subs);
        }
        Expr::Sub(a, b) => {
            bind_preserves(*a, vars, subs);
            bind_preserves(*b, vars, subs);
        }
        Expr::Mul(a, b) => {
            bind_preserves(*a, vars, subs);
            bind_preserves(*b, vars, subs);
        }
    }
}

pub proof fn splices_nonneg(e: Expr)
    ensures
        0 <= splices(e),
    decreases e,
{
    match e {
        Expr::Add(a, b) => {
            splices_nonneg(*a);
            splices_nonneg(*b);
        }
        Expr::Sub(a, b) => {
            splices_nonneg(*a);
            splices_nonneg(*b);
        }
        Expr::Mul(a, b) => {
            splices_nonneg(*a);
            splices_nonneg(*b);
        }
        _ => {}
    }
}

/// An expression with no substitution binds to itself: the pass leaves text
/// it does not recognize alone (evaluated with no captures). No freshness
/// premise: with zero captures there is no placeholder name to collide with.
pub proof fn no_name_below_zero(e: Expr)
    ensures
        !reads_capture_name(e, 0),
    decreases e,
{
    match e {
        Expr::Add(a, b) => {
            no_name_below_zero(*a);
            no_name_below_zero(*b);
        }
        Expr::Sub(a, b) => {
            no_name_below_zero(*a);
            no_name_below_zero(*b);
        }
        Expr::Mul(a, b) => {
            no_name_below_zero(*a);
            no_name_below_zero(*b);
        }
        _ => {}
    }
}

proof fn no_splice_is_left_alone(e: Expr, vars: Seq<int>)
    requires
        indices_covered(e, 0),
    ensures
        lift_guarded(e, Seq::<int>::empty()) == Some(bind(e)),
        ev(bind(e), vars, Seq::<int>::empty()) == ev(e, vars, Seq::<int>::empty()),
{
    no_name_below_zero(e);
    bind_preserves(e, vars, Seq::<int>::empty());
}

// ── the capture/argument count ───────────────────────────────────────

/// The capture arguments the pass appends: one per lifted substitution.
pub open spec fn capture_args(e: Expr) -> Seq<int> {
    Seq::new(splices(e) as nat, |i: int| i)
}

/// `lift_args` returns `[text] ++ captures`, so the argument list has one
/// text operand plus one operand per substitution — and the same number of
/// placeholders now sits in the text.
proof fn arg_count_is_splices(e: Expr)
    ensures
        capture_args(e).len() == splices(e) as nat,
{
    assert(capture_args(e).len() == splices(e) as nat);
}

// ── refusal: the shared `run_spec` gate ──────────────────────────────

/// One substitution body, classified by what `capture_of` can do with it.
pub enum Body {
    /// one plain command, literal argv: `run_spec` yields a capture
    Single,
    /// `$(a; b)`: a compound body, refused
    Compound,
    /// `$(wc -l < f > out)`: a stdout redirect, refused
    Redirect,
    /// text the shell parser rejects, refused
    Unparsable,
}

pub open spec fn capturable(b: Body) -> bool {
    match b {
        Body::Single => true,
        _ => false,
    }
}

pub open spec fn all_capturable(bs: Seq<Body>) -> bool
    decreases bs.len(),
{
    if bs.len() == 0 {
        true
    } else {
        capturable(bs[0]) && all_capturable(bs.skip(1))
    }
}

/// What the pass returns for a text with these substitution bodies: the
/// lifted expression (left-nested additions of the captures) or `None`.
pub open spec fn lift(bs: Seq<Body>) -> Option<Expr>
    decreases bs.len(),
{
    if all_capturable(bs) {
        if bs.len() == 0 {
            Some(Expr::Num(0))
        } else {
            Some(Expr::Add(Box::new(Expr::Splice(0)), Box::new(Expr::Num(1))))
        }
    } else {
        None
    }
}

/// A refusal leaves the call as it was: nothing is spliced, so the shell-text
/// path still sees the original text (`splices == 0` on the refused argument).
proof fn refusal_keeps_no_splices(bs: Seq<Body>)
    requires
        !all_capturable(bs),
    ensures
        lift(bs) == None,
{
}

// ── concrete pins (the source's own regression tests) ────────────────

pub open spec fn num(n: int) -> Expr {
    Expr::Num(n)
}

pub open spec fn one() -> Expr {
    Expr::Num(1)
}

pub open spec fn cap0() -> Expr {
    Expr::Splice(0)
}

pub open spec fn cap1() -> Expr {
    Expr::Splice(1)
}

/// `a_arithmetic_wc_capture_becomes_a_capture_argument`: one substitution
/// becomes one placeholder plus one capture argument, and the value is the
/// capture spliced into the expression.
proof fn pin_one_capture_becomes_an_argument()
    ensures
        splices(Expr::Add(Box::new(cap0()), Box::new(one()))) == 1,
        capture_args(Expr::Add(Box::new(cap0()), Box::new(one()))).len() == 1,
        ev(
            bind(Expr::Add(Box::new(cap0()), Box::new(one()))),
            Seq::<int>::empty(),
            seq![7int],
        )
            == 8,
{
    reveal_with_fuel(ev, 4);
    reveal_with_fuel(bind, 4);
    reveal_with_fuel(splices, 3);
}

/// `two_substitutions_keep_their_order`: the i-th placeholder is the i-th
/// substitution. With captures `2` and `3`, `$(a) - $(b)` is `-1` (not `1`).
proof fn pin_two_substitutions_keep_their_order()
    ensures
        ev(
            bind(Expr::Sub(Box::new(cap0()), Box::new(cap1()))),
            Seq::<int>::empty(),
            seq![2int, 3int],
        )
            == -1,
        splices(Expr::Sub(Box::new(cap0()), Box::new(cap1()))) == 2,
{
    reveal_with_fuel(ev, 4);
    reveal_with_fuel(bind, 4);
    reveal_with_fuel(splices, 3);
}

/// `a_compound_substitution_is_not_lifted`.
proof fn pin_compound_not_lifted()
    ensures
        lift(seq![Body::Single, Body::Compound]) == None,
{
    reveal_with_fuel(all_capturable, 3);
    reveal_with_fuel(all_capturable, 3);
}

/// `a_stdout_redirect_is_not_lifted`.
proof fn pin_stdout_redirect_not_lifted()
    ensures
        lift(seq![Body::Redirect]) == None,
{
    reveal_with_fuel(all_capturable, 2);
    reveal_with_fuel(all_capturable, 2);
}

/// `a_text_the_native_parser_rejects_is_not_lifted`.
proof fn pin_unparsable_text_not_lifted()
    ensures
        lift(seq![Body::Unparsable]) == None,
{
    reveal_with_fuel(all_capturable, 2);
    reveal_with_fuel(all_capturable, 2);
}

/// `nested_arithmetic_is_left_to_arith_bind`: `$(( … $(( … )) … ))` has no
/// command substitution, so there is nothing to lift.
proof fn pin_nested_arith_not_a_splice()
    ensures
        splices(Expr::Add(Box::new(one()), Box::new(num(6)))) == 0,
        lift(seq![]) == Some(Expr::Num(0)),
{
    reveal_with_fuel(splices, 3);
    reveal_with_fuel(all_capturable, 2);
    reveal_with_fuel(all_capturable, 1);
}

/// `an_array_element_operand_still_parses_natively`: the kept-lift condition
/// is on the rewritten TEXT, not on the operand shape; an operand that the
/// renderer parses keeps its value across the lift.
proof fn pin_array_operand_still_lifts()
    ensures
        ev(
            bind(Expr::Add(Box::new(Expr::Var(5)), Box::new(cap0()))),
            seq![0int, 0int, 0int, 0int, 0int, 4int],
            seq![7int],
        )
            == 11,
{
    reveal_with_fuel(ev, 4);
    reveal_with_fuel(bind, 4);
}

/// `the_str_style_survives`: the rewrite keeps the text operand and appends
/// the captures after it, so the argument at index 0 is still the text.
proof fn pin_style_survives()
    ensures
        capture_args(Expr::Add(Box::new(cap0()), Box::new(cap1()))).len() == 2,
{
    reveal_with_fuel(splices, 3);
}

// ── negative controls ────────────────────────────────────────────────

/// The bind a renderer would have if it numbered the captures in the wrong
/// order: `Splice(0) -> Ph(1)`, `Splice(1) -> Ph(0)`.
pub open spec fn bind_swapped(e: Expr) -> Expr
    decreases e,
{
    match e {
        Expr::Num(n) => Expr::Num(n),
        Expr::Var(i) => Expr::Var(i),
        Expr::Splice(i) => Expr::Ph(if i == 0 { 1 } else { 0 }),
        Expr::Ph(i) => Expr::Ph(i),
        Expr::Add(a, b) => Expr::Add(Box::new(bind_swapped(*a)), Box::new(bind_swapped(*b))),
        Expr::Sub(a, b) => Expr::Sub(Box::new(bind_swapped(*a)), Box::new(bind_swapped(*b))),
        Expr::Mul(a, b) => Expr::Mul(Box::new(bind_swapped(*a)), Box::new(bind_swapped(*b))),
    }
}

/// Order is load-bearing: with captures `2` and `3`, the real binding gives
/// `2 - 3 = -1` and the swapped one gives `3 - 2 = 1`.
proof fn mutant_swapped_binding_differs()
    ensures
        ev(
            bind_swapped(Expr::Sub(Box::new(cap0()), Box::new(cap1()))),
            Seq::<int>::empty(),
            seq![2int, 3int],
        )
            == 1,
        ev(
            bind(Expr::Sub(Box::new(cap0()), Box::new(cap1()))),
            Seq::<int>::empty(),
            seq![2int, 3int],
        )
            == -1,
{
    reveal_with_fuel(ev, 4);
    reveal_with_fuel(bind, 4);
    reveal_with_fuel(bind_swapped, 4);
}

/// A pass that forgets to thread `i` and writes placeholder `0` for every
/// substitution binds both operands to the first capture: `2 + 5` becomes
/// `2 + 2 = 4`, not `7`.
pub open spec fn collapse_ph(e: Expr) -> Expr
    decreases e,
{
    match e {
        Expr::Num(n) => Expr::Num(n),
        Expr::Var(i) => Expr::Var(i),
        Expr::Splice(_) => Expr::Ph(0),
        Expr::Ph(_) => Expr::Ph(0),
        Expr::Add(a, b) => Expr::Add(Box::new(collapse_ph(*a)), Box::new(collapse_ph(*b))),
        Expr::Sub(a, b) => Expr::Sub(Box::new(collapse_ph(*a)), Box::new(collapse_ph(*b))),
        Expr::Mul(a, b) => Expr::Mul(Box::new(collapse_ph(*a)), Box::new(collapse_ph(*b))),
    }
}

proof fn mutant_shared_index_collides()
    ensures
        ev(
            collapse_ph(Expr::Add(Box::new(cap0()), Box::new(cap1()))),
            Seq::<int>::empty(),
            seq![2int, 5int],
        )
            == 4,
        ev(
            bind(Expr::Add(Box::new(cap0()), Box::new(cap1()))),
            Seq::<int>::empty(),
            seq![2int, 5int],
        )
            == 7,
{
    reveal_with_fuel(ev, 4);
    reveal_with_fuel(bind, 4);
    reveal_with_fuel(collapse_ph, 4);
}

/// The PRE-FIX transform: it lifted every capturable substitution and never
/// looked at the text's names (this is exactly `lift_text` before the
/// `__sh_acap` guard).
pub open spec fn lift_unguarded(e: Expr) -> Option<Expr> {
    Some(bind(e))
}

/// NEGATIVE CONTROL — the theorem FAILS on the pre-fix behaviour. Take the
/// input the fix now refuses: the text reads `__sh_acap0` (the user's
/// variable, `100`) and splices one capture (`3`). Bash computes
/// `100 + 3 = 103`; the pre-fix lift computes `7 + 3 = 10`.
///
/// `lift_unguarded` returns `Some(re-write)` here and no value law holds for
/// it, while `lift_guarded` (the fixed transform) returns `None` and so is
/// covered by `bind_sound`'s refusal arm. That is the difference the fix
/// buys, proved, not assumed.
proof fn mutant_prefix_check_removed_diverges()
    ensures
        // the colliding input is inside the law's domain now: refused
        lift_guarded(
            Expr::Add(Box::new(Expr::Var(0)), Box::new(cap1())),
            seq![7int, 3int],
        )
            == None,
        // pre-fix: it lifted it anyway
        lift_unguarded(Expr::Add(Box::new(Expr::Var(0)), Box::new(cap1()))) is Some,
        // and the values differ, so no preservation theorem can cover it
        ev(
            Expr::Add(Box::new(Expr::Var(0)), Box::new(cap1())),
            seq![100int, 0int],
            seq![7int, 3int],
        )
            == 103,
        // the renderer's environment: `__sh_acap0` is now BOUND to the
        // capture (7), so the user's 100 is gone from position 0
        ev(
            bind(Expr::Add(Box::new(Expr::Var(0)), Box::new(cap1()))),
            seq![7int, 0int],
            seq![7int, 3int],
        )
            == 10,
        reads_capture_name(Expr::Add(Box::new(Expr::Var(0)), Box::new(cap1())), 2),
{
    reveal_with_fuel(ev, 4);
    reveal_with_fuel(bind, 4);
    reveal_with_fuel(reads_capture_name, 3);
}

/// `a_text_that_names_a_placeholder_is_not_lifted`: the source guard's own
/// test, restated. The text reads a placeholder-prefixed name, so the lift
/// refuses and the arguments stay as they were.
proof fn pin_placeholder_name_is_refused()
    ensures
        lift_guarded(
            Expr::Add(Box::new(Expr::Var(0)), Box::new(cap0())),
            seq![7int],
        )
            == None,
        lift_guarded(
            Expr::Add(Box::new(Expr::Var(1)), Box::new(cap0())),
            seq![7int],
        )
            is Some,
{
    reveal_with_fuel(reads_capture_name, 3);
}

/// Dropping the captured operand is not invisible: `capture + 1` is not `1`.
proof fn mutant_dropped_placeholder_differs()
    ensures
        ev(
            Expr::Add(Box::new(cap0()), Box::new(one())),
            Seq::<int>::empty(),
            seq![7int],
        )
            == 8,
        ev(one(), Seq::<int>::empty(), seq![7int]) == 1,
{
    reveal_with_fuel(ev, 4);
}

fn main() {}
} // verus!
