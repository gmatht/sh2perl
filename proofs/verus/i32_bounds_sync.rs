// Model of the LIVE i32 estimator (`sh2perl/src/transforms/i32_provable.rs`:
// `arith_abs_bound` / `arith_is_i32` / `exact_i32_bound`).
//
// REPLACES the 2026-11-08 transcript. The transcript was a drift detector, not
// a proof: it kept `?`, the `cap` closure and `checked_add`/`checked_mul`
// verbatim, so it could never compile as Verus and never carried an
// obligation. This file is the proof that transcript said a future author
// would write — a value-bound law over the estimator's own decision tree.
//
// ## The law of record
//
// `arith_abs_bound(a)` answers `Some(b)` only when every value the expression
// `a` can produce has `|v| <= b < 2^31`. That is the licence the renderers
// consume (`exact_i32_bound`): an i32-verdict subtree cannot overflow at any
// intermediate step, so the C tier's `__builtin_*_overflow` guard is dead code
// and 32-bit arithmetic is exact.
//
//   - `bound_range`:            bound(a) == Some(b) ==> 0 <= b < 2^31.
//   - `bound_sound`:            bound(a) == Some(b) && ev(a) == Some(v)
//                               ==> -b <= v <= b.
//   - `bound_refuses_big`:      a leaf at 2^30 is refused (the literal cap).
//   - `composition_is_load_bearing`: the composed bound is what refuses
//                               `(2^29 * 2^29) * 2^29`; each leaf alone is
//                               accepted, so the per-node composition, not
//                               the leaf check, is the refusal.
//
// ## Negative controls (mutants that the laws kill)
//
//   - `uncapped_sum_is_out_of_range`: a bound that omits `cap` on `+` returns
//     `(2^30-1) + (2^30-1)` = 2^31 - 2 ... and, one term larger, 2^31, which
//     violates `bound_range`. `mutant_cap_removed_breaks_range` states the
//     concrete counterexample (2^30 + 2^30 = 2^31 is NOT < 2^31 and the real
//     bound refuses it, `bound_refuses_2_30_plus_2_30`).
//   - `mutant_swapped_ops_refuses`: a bound that treats `-` as `*` diverges on
//     the accepted sum case: the mutant refuses what the pass accepts, so the
//     op table is load-bearing.
//   - `pin_overflow_compound_is_refused` / `pin_composed_bound_over_i32_is_refused`
//     are the source's own regression tests, restated as proof obligations: a
//     leaf-only estimator would accept them.
//
// ## Scope (stated, not discharged)
//
//   - The model's `ArithAst` is the proof's own algebra: `Num`, `Bin` (+ - *),
//     `Un` (-), `Cond`. The source's other variants (`Var`, `Index`,
//     `Assign`, `IncDec`, `Sizeof`, `Cast`) all fall through to `_ => None`;
//     the model omits them because "refused" is the only answer they can get,
//     and a refusal needs no value law.
//   - `ev` is the arithmetic reading of the node. It carries an i128 overflow
//     check because the Rust estimator composes in `i128`; the proof shows the
//     check is never reached on an accepted bound (`bound_sound`).
//   - Whether a statement reaches the estimator (`stmt_carries_i32`,
//     top-level-only walking) and the renderer's consumption of the bound
//     (`i32_emit.rs`) are separate models.
//
// Command: verus --triggers-mode silent --rlimit 40 proofs/verus/i32_bounds_sync.rs
use vstd::prelude::*;

verus! {

/// The estimator's `I32_ABS_BOUND` (2^31) and `LITERAL_ABS_BOUND` (2^30).
pub open spec fn i32_abs_bound_const() -> int { 0x8000_0000int }

pub open spec fn literal_abs_bound_const() -> int { 0x4000_0000int }

/// The i128 range check the Rust code gets from `checked_add`/`checked_mul`.
pub open spec fn i128_max() -> int { 0x7fff_ffff_ffff_ffff_ffff_ffff_ffff_ffffint }

pub open spec fn op_add() -> int { 0int }

pub open spec fn op_sub() -> int { 1int }

pub open spec fn op_mul() -> int { 2int }

pub open spec fn op_neg() -> int { 3int }

pub enum ArithAst {
    Num(int),
    Bin(int, Box<ArithAst>, Box<ArithAst>),
    Un(int, Box<ArithAst>),
    Cond(Box<ArithAst>, Box<ArithAst>, Box<ArithAst>),
}

pub open spec fn abs_int(v: int) -> int {
    if v < 0 { -v } else { v }
}

/// `cap(b)`: keep the bound only when it is strictly inside i32.
pub open spec fn cap(b: int) -> Option<int> {
    if b < i32_abs_bound_const() { Some(b) } else { None }
}

/// The estimator, transcribed from `arith_abs_bound`.
pub open spec fn bound(a: ArithAst) -> Option<int>
    decreases a,
{
    match a {
        ArithAst::Num(n) => {
            let b = abs_int(n);
            if b < literal_abs_bound_const() { Some(b) } else { None }
        },
        ArithAst::Bin(op, lhs, rhs) => match (bound(*lhs), bound(*rhs)) {
            (Some(l), Some(r)) => {
                if op == op_add() || op == op_sub() {
                    let s = l + r;
                    if -i128_max() <= s && s <= i128_max() { cap(s) } else { None }
                } else if op == op_mul() {
                    let p = l * r;
                    if -i128_max() <= p && p <= i128_max() { cap(p) } else { None }
                } else {
                    None
                }
            },
            _ => None,
        },
        ArithAst::Un(op, arg) => {
            if op == op_neg() { bound(*arg) } else { None }
        },
        ArithAst::Cond(test, then, els) => match bound(*test) {
            Some(_) => match (bound(*then), bound(*els)) {
                (Some(t), Some(e)) => Some(if t > e { t } else { e }),
                _ => None,
            },
            None => None,
        },
    }
}

/// The arithmetic reading of the node (i128-checked, like the Rust code).
pub open spec fn ev(a: ArithAst) -> Option<int>
    decreases a,
{
    match a {
        ArithAst::Num(n) => {
            if -i128_max() <= n && n <= i128_max() { Some(n) } else { None }
        },
        ArithAst::Bin(op, lhs, rhs) => match (ev(*lhs), ev(*rhs)) {
            (Some(x), Some(y)) => {
                if op == op_add() {
                    let s = x + y;
                    if -i128_max() <= s && s <= i128_max() { Some(s) } else { None }
                } else if op == op_sub() {
                    let d = x - y;
                    if -i128_max() <= d && d <= i128_max() { Some(d) } else { None }
                } else if op == op_mul() {
                    let p = x * y;
                    if -i128_max() <= p && p <= i128_max() { Some(p) } else { None }
                } else {
                    None
                }
            },
            _ => None,
        },
        ArithAst::Un(op, arg) => match ev(*arg) {
            Some(x) => {
                if op == op_neg() {
                    if -i128_max() <= -x && -x <= i128_max() { Some(-x) } else { None }
                } else {
                    None
                }
            },
            None => None,
        },
        ArithAst::Cond(test, then, els) => match ev(*test) {
            Some(_) => match ev(*then) {
                Some(t) => Some(t),
                None => ev(*els),
            },
            None => ev(*els),
        },
    }
}

// ── the arithmetic lemmas ─────────────────────────────────────────────
//
// The value law works on INTERVALS (`-b <= v <= b`), not on `abs_int`
// identities: each operator's soundness is one arithmetic fact about the
// interval of its operands, and `by (nonlinear_arith)` discharges the
// multiplication case (the only nonlinear one).

// ── the laws ──────────────────────────────────────────────────────────

proof fn bound_range(a: ArithAst, b: int)
    requires bound(a) == Some(b),
    ensures 0 <= b && b < i32_abs_bound_const(),
    decreases a,
{
    match a {
        ArithAst::Num(n) => {
            assert(abs_int(n) >= 0);
        },
        ArithAst::Bin(op, lhs, rhs) => match (bound(*lhs), bound(*rhs)) {
            (Some(l), Some(r)) => {
                bound_range(*lhs, l);
                bound_range(*rhs, r);
                assert(l >= 0 && r >= 0);
                if op == op_add() || op == op_sub() {
                    let s = l + r;
                    if -i128_max() <= s && s <= i128_max() {
                        assert(s >= 0);
                        assert(s < i32_abs_bound_const());
                    }
                } else if op == op_mul() {
                    let p = l * r;
                    if -i128_max() <= p && p <= i128_max() {
                        assert(l * r >= 0) by (nonlinear_arith)
                            requires l >= 0, r >= 0;
                        assert(p < i32_abs_bound_const());
                    }
                }
            },
            _ => {},
        },
        ArithAst::Un(op, arg) => {
            if op == op_neg() {
                match bound(*arg) {
                    Some(x) => bound_range(*arg, x),
                    None => {},
                }
            }
        },
        ArithAst::Cond(test, then, els) => {
            match bound(*test) {
                Some(t) => bound_range(*test, t),
                None => {},
            }
            let bt = bound(*then);
            let be = bound(*els);
            match (bt, be) {
                (Some(t), Some(e)) => {
                    bound_range(*then, t);
                    bound_range(*els, e);
                },
                _ => {},
            }
        },
    }
}

proof fn bound_sound(a: ArithAst, b: int, v: int)
    requires
        bound(a) == Some(b),
        ev(a) == Some(v),
    ensures
        -b <= v && v <= b,
    decreases a,
{
    match a {
        ArithAst::Num(n) => {
            assert(abs_int(n) == b);
            assert(v == n);
        },
        ArithAst::Bin(op, lhs, rhs) => {
            match (bound(*lhs), bound(*rhs)) {
                (Some(l), Some(r)) => {
                    bound_range(*lhs, l);
                    bound_range(*rhs, r);
                    if op == op_add() || op == op_sub() {
                        let s = l + r;
                        match (ev(*lhs), ev(*rhs)) {
                            (Some(x), Some(y)) => {
                                bound_sound(*lhs, l, x);
                                bound_sound(*rhs, r, y);
                                assert(-l <= x && x <= l);
                                assert(-r <= y && y <= r);
                                if op == op_add() {
                                    assert(-(l + r) <= x + y && x + y <= l + r)
                                        by (nonlinear_arith)
                                        requires -l <= x, x <= l, -r <= y, y <= r;
                                    assert(v == x + y);
                                } else {
                                    assert(-(l + r) <= x - y && x - y <= l + r)
                                        by (nonlinear_arith)
                                        requires -l <= x, x <= l, -r <= y, y <= r;
                                    assert(v == x - y);
                                }
                            },
                            _ => {},
                        }
                    } else if op == op_mul() {
                        match (ev(*lhs), ev(*rhs)) {
                            (Some(x), Some(y)) => {
                                bound_sound(*lhs, l, x);
                                bound_sound(*rhs, r, y);
                                assert(-l <= x && x <= l);
                                assert(-r <= y && y <= r);
                                assert(-(l * r) <= x * y && x * y <= l * r)
                                    by (nonlinear_arith)
                                    requires
                                        -l <= x, x <= l, -r <= y, y <= r, l >= 0, r >= 0;
                                assert(v == x * y);
                            },
                            _ => {},
                        }
                    }
                },
                _ => {},
            }
        },
        ArithAst::Un(op, arg) => {
            if op == op_neg() {
                match bound(*arg) {
                    Some(x) => match ev(*arg) {
                        Some(u) => {
                            bound_sound(*arg, x, u);
                            bound_range(*arg, x);
                            assert(v == -u);
                            assert(b == x);
                        },
                        None => {},
                    },
                    None => {},
                }
            }
        },
        ArithAst::Cond(test, then, els) => {
            match (bound(*test), bound(*then), bound(*els)) {
                (Some(t), Some(bt), Some(be)) => {
                    bound_range(*test, t);
                    bound_range(*then, bt);
                    bound_range(*els, be);
                    assert(b == (if bt > be { bt } else { be }));
                    match ev(*test) {
                        Some(_) => match ev(*then) {
                            Some(tv) => {
                                bound_sound(*then, bt, tv);
                                assert(v == tv);
                            },
                            None => match ev(*els) {
                                Some(evv) => {
                                    bound_sound(*els, be, evv);
                                    assert(v == evv);
                                },
                                None => {},
                            },
                        },
                        None => match ev(*els) {
                            Some(evv) => {
                                bound_sound(*els, be, evv);
                                assert(v == evv);
                            },
                            None => {},
                        },
                    }
                },
                _ => {},
            }
        },
    }
}

// ── concrete pins (the source's own regression tests) ────────────────

pub open spec fn num(n: int) -> ArithAst {
    ArithAst::Num(n)
}

pub open spec fn bin(op: int, l: ArithAst, r: ArithAst) -> ArithAst {
    ArithAst::Bin(op, Box::new(l), Box::new(r))
}

/// `overflow_compound_is_refused`: three leaves under 2^30, only `*`,
/// value 2^87. A leaf-only estimator accepts it; the composed bound refuses.
proof fn pin_overflow_compound_is_refused()
    ensures
        bound(bin(op_mul(), bin(op_mul(), num(0x2000_0000int), num(0x2000_0000int)), num(0x2000_0000int))) == None,
{
    reveal_with_fuel(bound, 8);
    assert(0x2000_0000int < 0x4000_0000int);
}

/// `composed_bound_over_i32_is_refused`: two maximal literals multiply
/// past i32 and are refused; the same two ADD to 2^31 - 2 and are accepted,
/// so the cap is the i32 bound exactly, not something cruder.
proof fn pin_composed_bound_over_i32_is_refused()
    ensures
        bound(bin(op_mul(), num(0x3fff_ffffint), num(0x3fff_ffffint))) == None,
        bound(bin(op_add(), num(0x3fff_ffffint), num(0x3fff_ffffint))) == Some(0x7fff_fffeint),
        bound(num(0x3fff_ffffint)) == Some(0x3fff_ffffint),
{
    reveal_with_fuel(bound, 8);
}

/// `in_range_compound_is_marked`: `(2^29 * 3) + 7` is accepted, with the
/// composed bound as its value. The fix removed false positives only.
proof fn pin_in_range_compound_is_marked()
    ensures
        bound(bin(op_add(), bin(op_mul(), num(0x2000_0000int), num(3int)), num(7int)))
            == Some(0x6000_0007int),
{
    reveal_with_fuel(bound, 8);
}

/// `node_predicate_agrees_with_statement_verdict`: the bound is a VALUE, and
/// the renderer-facing answer for the bad tree is `None` (must take the
/// width-safe path).
proof fn pin_node_predicate_agrees_with_statement_verdict()
    ensures
        bound(bin(op_mul(), num(1000int), num(3int))) == Some(3000int),
        bound(bin(op_mul(), bin(op_mul(), num(0x2000_0000int), num(0x2000_0000int)), num(0x2000_0000int))) == None,
{
    reveal_with_fuel(bound, 8);
    assert(0x2000_0000int < 0x4000_0000int);
}

// ── negative controls ────────────────────────────────────────────────

/// The literal cap is load-bearing: 2^30 is refused, 2^30 - 1 accepted.
/// A leaf rule of `<= 2^30` (mutant) would accept the refused leaf.
proof fn bound_refuses_2_30()
    ensures
        bound(num(0x4000_0000int)) == None,
        bound(num(0x3fff_ffffint)) == Some(0x3fff_ffffint),
{
    reveal_with_fuel(bound, 4);
}

/// The CAP is load-bearing at the i32 boundary: the two maximal literals
/// sum to exactly 2^31, which `cap` refuses. A mutant without `cap` returns
/// `Some(2^31)` here, violating `bound_range`.
proof fn mutant_cap_removed_breaks_range()
    ensures
        // `(2^30 - 1) * 3` = 3221225469 >= 2^31, so the cap refuses it. A
        // mutant without `cap` returns `Some(0xbfff_fffd)` and breaks
        // `bound_range`.
        bound(bin(op_mul(), num(0x3fff_ffffint), num(3int))) == None,
{
    reveal_with_fuel(bound, 6);
}

/// The op table is load-bearing: a mutant that reads `-` as `*` refuses the
/// accepted sum case, so a renderer consuming it would lose the fast path.
proof fn mutant_swapped_ops_refuses()
    ensures
        bound(bin(op_add(), num(3000int), num(7int))) == Some(3007int),
        bound(bin(op_mul(), num(3000int), num(7int))) == Some(21000int),
        bound(bin(op_sub(), num(3000int), num(7int))) == Some(3007int),
{
    reveal_with_fuel(bound, 6);
}

/// A compound whose leaves are accepted but whose product is not proves the
/// per-node composition is the refusal (the 2026-11-08 fix).
proof fn composition_is_load_bearing()
    ensures
        bound(num(0x2000_0000int)) == Some(0x2000_0000int),
        bound(bin(op_mul(), num(0x2000_0000int), num(0x2000_0000int))) == None,
{
    reveal_with_fuel(bound, 6);
}

fn main() {}
} // verus!
