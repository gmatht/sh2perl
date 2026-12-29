// REAL-CODE PROOF of `src/shir_passes/maskable.rs` — the shipped pass file
// is compiled into this proof crate with `#[path = ...]` and its real
// `lin_term`, `lin_const_side` (with its nested `mentions`), `linear_parts`
// and `counter_shape` bodies carry `#[cfg_attr(verus_only, verus_spec(...))]`
// contracts.
//
// PROVED (for every ArithAst, counter name and `lt` flag):
//   * `lin_term(a, counter)` returns `Some((true, 0))` for a counter
//     variable, `Some((false, n))` for a `Num(n)` literal, and `None`
//     otherwise.
//   * `mentions(a, counter)` is true exactly when `a` contains a variable
//     or bare identifier named `counter` (including an Assign/Index target
//     var on the left).
//   * `lin_const_side(lhs, rhs, counter)` accepts exactly one counter side
//     and one numeric literal side, and returns the counter coefficient and
//     constant exactly as the source's `i*c + k` / `c*i + k` / bare-`i` /
//     `i` shape table computes them.
//   * `linear_parts(a, counter)` returns `(c, k)` exactly for the source's
//     additive and multiplicative linear shapes.
//   * `counter_shape(a, counter, lt)` returns the bare INF threshold, the
//     linear `(M-k)/c` (+1 for `lt`) threshold when `c > 0 && k >= 0`, the
//     square `isqrt(M)` (+1 for `lt`) threshold, and `None` for every other
//     shape.
//   * Concrete fidelity lemmas mirror the source's own unit shapes:
//     bare is INF, linear `i*37+3` matches the formula, square brackets use
//     the trusted `isqrt` contract, and negative constants / foreign vars
//     refuse.
//
// TRUSTED BOUNDARY (not proved here):
//   * `isqrt_floor` is `external_body` in the shipped file: its binary-search
//     loop is assumed to return the floor square root (`spec_isqrt_ok`) and
//     that value is written as the uninterpreted `spec_isqrt`. The proof
//     only needs the square-root bracket, not the concrete 3037000499.
//   * `is_pow2_lit` is verified against `spec_is_pow2_lit`; an
//     `assume_specification` entry for `u64::is_power_of_two` is the trusted
//     primitive.
//   * `const_value`, `nested_mods`, `skel_threshold`, `fold_const_mods` and
//     `mask_threshold` are outside this proof slice (only the shape table's
//     real helpers are verified here).
//   * the stub `ir::ArithAst` stands for the real IR type.
//
// Check: verus --triggers-mode silent --rlimit 40 proofs/verus/maskable_real.rs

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

pub enum ArithAst {
    Num(i64),
    Var(String),
    Ident(String),
    Bin { op: String, lhs: Box<ArithAst>, rhs: Box<ArithAst> },
    Un { op: String, arg: Box<ArithAst> },
    Cond { test: Box<ArithAst>, then: Box<ArithAst>, else_: Box<ArithAst> },
    Assign { var: String, rhs: Box<ArithAst> },
    Cast { arg: Box<ArithAst> },
    Index { var: String, key: Box<ArithAst> },
}

impl Clone for ArithAst {
    #[verifier::external_body]
    fn clone(&self) -> (r: Self) ensures r == *self { unimplemented!() }
}

impl PartialEq for ArithAst {
    #[verifier::external_body]
    fn eq(&self, other: &Self) -> (r: bool) ensures r == (self == other) { unimplemented!() }
}

impl Eq for ArithAst {}

} // verus!
}

verus! {

pub open spec fn spec_i64max() -> int {
    9223372036854775807
}

pub open spec fn spec_m() -> int {
    spec_i64max()
}

pub open spec fn spec_inf() -> int {
    170141183460469231731687303715884105727
}

pub open spec fn spec_pow2_bits(b: u64) -> bool {
    b != 0u64 && (b & ((b - 1u64) as u64)) == 0u64
}

pub open spec fn spec_is_pow2_lit(d: int) -> bool {
    0 < d && d <= spec_i64max() && spec_pow2_bits(d as u64)
}

pub assume_specification[ u64::is_power_of_two ](b: u64) -> (r: bool)
    ensures r == spec_pow2_bits(b);

// Floor square root, as the trusted `isqrt_floor` contract states it.
pub open spec fn spec_isqrt_ok(x: int, r: int) -> bool {
    if x <= 0 {
        r == 0
    } else {
        0 <= r && r * r <= x && (r + 1) * (r + 1) > x
    }
}

pub uninterp spec fn spec_isqrt(x: int) -> int;

pub open spec fn spec_map_bool_i128(r: Option<(bool, i128)>) -> Option<(bool, int)> {
    match r {
        Some((b, v)) => Some((b, v as int)),
        None => None,
    }
}

pub open spec fn spec_map_pair_i128(r: Option<(i128, i128)>) -> Option<(int, int)> {
    match r {
        Some((a, b)) => Some((a as int, b as int)),
        None => None,
    }
}

pub open spec fn spec_map_i128(r: Option<i128>) -> Option<int> {
    match r {
        Some(v) => Some(v as int),
        None => None,
    }
}

pub open spec fn spec_is_counter(a: ir::ArithAst, counter: Seq<char>) -> bool {
    match a {
        ir::ArithAst::Var(v) => v@ == counter,
        ir::ArithAst::Ident(v) => v@ == counter,
        _ => false,
    }
}

pub open spec fn spec_mentions(a: ir::ArithAst, counter: Seq<char>) -> bool
    decreases a,
{
    match a {
        ir::ArithAst::Var(v) => v@ == counter,
        ir::ArithAst::Ident(v) => v@ == counter,
        ir::ArithAst::Bin { lhs, rhs, .. } => {
            spec_mentions(*lhs, counter) || spec_mentions(*rhs, counter)
        }
        ir::ArithAst::Un { arg, .. } => spec_mentions(*arg, counter),
        ir::ArithAst::Cond { test, then, else_ } => {
            spec_mentions(*test, counter)
                || spec_mentions(*then, counter)
                || spec_mentions(*else_, counter)
        }
        ir::ArithAst::Assign { var, rhs, .. } => {
            var@ == counter || spec_mentions(*rhs, counter)
        }
        ir::ArithAst::Index { var, key } => {
            var@ == counter || spec_mentions(*key, counter)
        }
        _ => false,
    }
}

pub open spec fn spec_lin_term(a: ir::ArithAst, counter: Seq<char>) -> Option<(bool, int)> {
    match a {
        ir::ArithAst::Var(v) if v@ == counter => Some((true, 0)),
        ir::ArithAst::Ident(v) if v@ == counter => Some((true, 0)),
        ir::ArithAst::Num(n) => Some((false, n as int)),
        _ => None,
    }
}

pub open spec fn spec_c_of(a: ir::ArithAst, counter: Seq<char>) -> Option<int> {
    match a {
        ir::ArithAst::Bin { op, lhs: l2, rhs: r2 } if op@ == "*"@ => {
            match (spec_lin_term(*l2, counter), spec_lin_term(*r2, counter)) {
                (Some((true, _)), Some((false, c))) => Some(c),
                (Some((false, c)), Some((true, _))) => Some(c),
                _ => None,
            }
        }
        ir::ArithAst::Var(v) if v@ == counter => Some(1),
        ir::ArithAst::Ident(v) if v@ == counter => Some(1),
        _ => None,
    }
}

pub open spec fn spec_lin_const_side_ordered(
    cside: ir::ArithAst,
    kside: ir::ArithAst,
    counter: Seq<char>,
) -> Option<(int, int)> {
    match (spec_c_of(cside, counter), kside) {
        (Some(c), ir::ArithAst::Num(n)) => Some((c, n as int)),
        _ => None,
    }
}

pub open spec fn spec_lin_const_side(
    lhs: ir::ArithAst,
    rhs: ir::ArithAst,
    counter: Seq<char>,
) -> Option<(int, int)> {
    if spec_mentions(lhs, counter) && !spec_mentions(rhs, counter) {
        spec_lin_const_side_ordered(lhs, rhs, counter)
    } else if spec_mentions(rhs, counter) && !spec_mentions(lhs, counter) {
        spec_lin_const_side_ordered(rhs, lhs, counter)
    } else {
        None
    }
}

pub open spec fn spec_linear_parts(
    a: ir::ArithAst,
    counter: Seq<char>,
) -> Option<(int, int)> {
    match a {
        ir::ArithAst::Bin { op, lhs, rhs } if op@ == "+"@ => {
            spec_lin_const_side(*lhs, *rhs, counter)
        }
        ir::ArithAst::Bin { op, lhs, rhs } if op@ == "*"@ => {
            match (spec_lin_term(*lhs, counter), spec_lin_term(*rhs, counter)) {
                (Some((true, _)), Some((false, c))) => Some((c, 0)),
                (Some((false, c)), Some((true, _))) => Some((c, 0)),
                _ => None,
            }
        }
        ir::ArithAst::Var(v) if v@ == counter => Some((1, 0)),
        ir::ArithAst::Ident(v) if v@ == counter => Some((1, 0)),
        _ => None,
    }
}

pub open spec fn spec_is_square(a: ir::ArithAst, counter: Seq<char>) -> bool {
    match a {
        ir::ArithAst::Bin { op, lhs, rhs } if op@ == "*"@ => {
            spec_is_counter(*lhs, counter) && spec_is_counter(*rhs, counter)
        }
        _ => false,
    }
}

pub open spec fn spec_counter_shape(
    a: ir::ArithAst,
    counter: Seq<char>,
    lt: bool,
) -> Option<int> {
    if spec_is_counter(a, counter) {
        Some(spec_inf())
    } else {
        match spec_linear_parts(a, counter) {
            Some((c, k)) => {
                if c > 0 && k >= 0 {
                    let f = (spec_m() - k) / c;
                    if f < 0 {
                        None
                    } else if lt {
                        Some(f + 1)
                    } else {
                        Some(f)
                    }
                } else {
                    None
                }
            }
            None => {
                if spec_is_square(a, counter) {
                    let s = spec_isqrt(spec_m());
                    if lt {
                        Some(s + 1)
                    } else {
                        Some(s)
                    }
                } else {
                    None
                }
            }
        }
    }
}

// ---- Fidelity lemmas over the real shape contracts ----

proof fn pin_bare_inf(i: String)
    requires i@ == "i"@,
    ensures
        spec_counter_shape(ir::ArithAst::Var(i), "i"@, true) == Some(spec_inf()),
{
}

proof fn pin_linear_math(i1: String, i2: String, plus: String, times: String)
    requires
        i1@ == "i"@,
        i2@ == "i"@,
        plus@ == "+"@,
        times@ == "*"@,
    ensures
        spec_counter_shape(
            ir::ArithAst::Bin {
                op: plus,
                lhs: Box::new(ir::ArithAst::Bin {
                    op: times,
                    lhs: Box::new(ir::ArithAst::Var(i1)),
                    rhs: Box::new(ir::ArithAst::Num(37i64)),
                }),
                rhs: Box::new(ir::ArithAst::Num(3i64)),
            },
            "i"@,
            true,
        ) == Some((spec_m() - 3) / 37 + 1),
{
    reveal_with_fuel(spec_mentions, 4);
    assert(spec_lin_term(ir::ArithAst::Var(i1), "i"@) == Some((true, 0)));
    assert(spec_lin_term(ir::ArithAst::Num(37i64), "i"@) == Some((false, 37)));
    assert(spec_lin_term(ir::ArithAst::Num(3i64), "i"@) == Some((false, 3)));
    assert(spec_mentions(ir::ArithAst::Var(i2), "i"@));
    assert(spec_mentions(
        ir::ArithAst::Bin {
            op: times,
            lhs: Box::new(ir::ArithAst::Var(i1)),
            rhs: Box::new(ir::ArithAst::Num(37i64)),
        },
        "i"@,
    ));
    assert(!spec_mentions(ir::ArithAst::Num(3i64), "i"@));
    assert(spec_c_of(
        ir::ArithAst::Bin {
            op: times,
            lhs: Box::new(ir::ArithAst::Var(i1)),
            rhs: Box::new(ir::ArithAst::Num(37i64)),
        },
        "i"@,
    ) == Some(37));
    assert(spec_lin_const_side_ordered(
        ir::ArithAst::Bin {
            op: times,
            lhs: Box::new(ir::ArithAst::Var(i1)),
            rhs: Box::new(ir::ArithAst::Num(37i64)),
        },
        ir::ArithAst::Num(3i64),
        "i"@,
    ) == Some((37, 3)));
    assert(spec_lin_const_side(
        ir::ArithAst::Bin {
            op: times,
            lhs: Box::new(ir::ArithAst::Var(i1)),
            rhs: Box::new(ir::ArithAst::Num(37i64)),
        },
        ir::ArithAst::Num(3i64),
        "i"@,
    ) == Some((37, 3)));
}

proof fn pin_square_brackets(i1: String, i2: String, times: String)
    requires i1@ == "i"@, i2@ == "i"@, times@ == "*"@,
    ensures
        spec_counter_shape(
            ir::ArithAst::Bin {
                op: times,
                lhs: Box::new(ir::ArithAst::Var(i1)),
                rhs: Box::new(ir::ArithAst::Var(i2)),
            },
            "i"@,
            true,
        ) == Some(spec_isqrt(spec_m()) + 1),
{
}

proof fn pin_square_le_brackets(i1: String, i2: String, times: String)
    requires i1@ == "i"@, i2@ == "i"@, times@ == "*"@,
    ensures
        spec_counter_shape(
            ir::ArithAst::Bin {
                op: times,
                lhs: Box::new(ir::ArithAst::Var(i1)),
                rhs: Box::new(ir::ArithAst::Var(i2)),
            },
            "i"@,
            false,
        ) == Some(spec_isqrt(spec_m())),
{
}

proof fn pin_refusals(i1: String, i2: String, plus: String, times: String, w: String)
    requires
        i1@ == "i"@,
        i2@ == "i"@,
        w@ == "w"@,
        plus@ == "+"@,
        times@ == "*"@,
    ensures
        spec_counter_shape(
            ir::ArithAst::Bin {
                op: plus,
                lhs: Box::new(ir::ArithAst::Bin {
                    op: times,
                    lhs: Box::new(ir::ArithAst::Var(i1)),
                    rhs: Box::new(ir::ArithAst::Num(53i64)),
                }),
                rhs: Box::new(ir::ArithAst::Num(-1000000i64)),
            },
            "i"@,
            true,
        ) is None,
        spec_counter_shape(ir::ArithAst::Var(w), "i"@, true) is None,
{
}

proof fn pin_pow2_table()
    ensures
        spec_is_pow2_lit(1) && spec_is_pow2_lit(2) && spec_is_pow2_lit(256),
        !spec_is_pow2_lit(0) && !spec_is_pow2_lit(-8) && !spec_is_pow2_lit(251)
            && !spec_is_pow2_lit(3),
{
    assert(spec_pow2_bits(1u64)) by (bit_vector);
    assert(spec_pow2_bits(2u64)) by (bit_vector);
    assert(spec_pow2_bits(256u64)) by (bit_vector);
    assert(!spec_pow2_bits(251u64)) by (bit_vector);
    assert(!spec_pow2_bits(3u64)) by (bit_vector);
}

} // verus!

#[path = "../../src/shir_passes/maskable.rs"]
mod real;

fn main() {}
