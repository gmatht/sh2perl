// PROOF OF THE REAL `try_lower_param_op` — sh2perl/src/transforms/text_ops.rs
//
// `try_lower_param_op` decides whether a `param` expansion lowers to
// `CaseTransform` or `SubStrExtract`. The source works in three steps:
//
//   1. It needs at least two arguments (`args.len() >= 2`) and both
//      `args[0]` (the op) and `args[1]` (the variable name) must be literal
//      `IrExpr::Str` values. `param_var_read` accepts only `IrExpr::Str` — a
//      single-literal `Interpolate` is NOT a literal here and refuses.
//   2. The op is matched:
//        - `",,"` gives `CaseTransform { upper: false }`;
//        - `"^^"` gives `CaseTransform { upper: true }`;
//        - `"slice"` (with `args.len() >= 4`) is accepted only when:
//            * the base name (`raw_name.split('[').next()`) is NOT in the
//              array-variable census `arrays`,
//            * `args[2]` and `args[3]` are literal strings that parse as
//              `i64` (Rust `parse::<i64>`: optional sign, ASCII digits,
//              exact range),
//            * both parsed numbers are non-negative (`off >= 0 && len >= 0`),
//            * `off` is the offset and `len` the length;
//          extra arguments beyond the fourth are ignored;
//        - every other op refuses.
//   3. The resulting node is filtered through the offered manifest:
//      `CaseTransform` for `",,"`/`"^^"`, `SubStrExtract` for `"slice"`.
//
// QUIRK PINNED BY THIS FILE: the doc comment above the source mentions
// `${var^}` / `${var,}` → `CaseFirst`, but the source has no match arm for
// `"^"` or `","`; both refuse today. This proof pins that behaviour.
//
// The spec unfolds Rust's `parse::<i64>` over `Seq<char>` (`parse_i64_from`,
// the same spelling as `text_ops_decisions_spec.rs`), and the array census
// is an explicit `Seq<Seq<char>>` input with a membership predicate.
//
// NOT MODELLED: the IR extraction beyond literal-or-None, the construction
// of `IrExpr::Call` inside `param_var_read` and the `CaseTransform` /
// `SubStrExtract` nodes, and the runtime semantics of those nodes.

use vstd::prelude::*;

verus! {

// ── `parse::<i64>` over `Seq<char>` ─────────────────────────────────

pub open spec fn digit(c: char) -> bool {
    '0' <= c && c <= '9'
}

pub open spec fn digit_val(c: char) -> nat {
    ((c as nat) - ('0' as nat)) as nat
}

/// Rust `i64::parse` magnitude: one or more decimal digits that fit the
/// requested bound. `parse_i64` checks the sign and the bound.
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

/// `s.parse::<i64>().ok()` over the slice starting at `start`: optional
/// '+'/'-', at least one ASCII digit, and the value in i64 range.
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

pub open spec fn parse_i64(s: Seq<char>) -> Option<int> {
    parse_i64_from(s, 0)
}

// ── array base name and census membership ───────────────────────────

/// `s.split('[').next().unwrap_or(s)`: the prefix before the first `[`.
pub open spec fn base_name_from(s: Seq<char>, i: int) -> Seq<char>
    decreases (s.len() - i) as nat,
{
    if i >= s.len() || s[i] == '[' {
        s.subrange(0, i)
    } else {
        base_name_from(s, i + 1)
    }
}

pub open spec fn base_name(s: Seq<char>) -> Seq<char> {
    base_name_from(s, 0)
}

pub open spec fn in_seq(x: Seq<char>, xs: Seq<Seq<char>>, i: int) -> bool
    decreases (xs.len() - i) as nat,
{
    if i >= xs.len() {
        false
    } else if xs[i] == x {
        true
    } else {
        in_seq(x, xs, i + 1)
    }
}

// ── the try_lower_param_op decision ─────────────────────────────────

/// The lowered node shape the decision produces.
pub enum ParamOut {
    /// `CaseTransform`: `upper = false` for `",,"`, `true` for `"^^"`.
    Case(bool),
    /// `SubStrExtract`: `(offset, length)`.
    Slice(int, int),
}

/// The slice branch after `args[0] == "slice" && args.len() >= 4` and
/// `args[1]` is already known to be a literal `name`.
pub open spec fn slice_branch(
    args: Seq<Option<Seq<char>>>,
    name: Seq<char>,
    arrays: Seq<Seq<char>>,
    offered_substr: bool,
) -> Option<ParamOut> {
    if in_seq(base_name(name), arrays, 0) {
        None
    } else {
        match args[2] {
            Some(so) => match parse_i64(so) {
                Some(off) => match args[3] {
                    Some(sl) => match parse_i64(sl) {
                        Some(len) => {
                            if off < 0 || len < 0 {
                                None
                            } else if offered_substr {
                                Some(ParamOut::Slice(off, len))
                            } else {
                                None
                            }
                        }
                        None => None,
                    },
                    None => None,
                },
                None => None,
            },
            None => None,
        }
    }
}

/// The whole decision. `args` carries literal strings as `Some(s)` and any
/// other expression (including a single-literal `Interpolate`) as `None`.
pub open spec fn try_lower_param_op_spec(
    args: Seq<Option<Seq<char>>>,
    arrays: Seq<Seq<char>>,
    offered_case: bool,
    offered_substr: bool,
) -> Option<ParamOut> {
    if args.len() < 2 {
        None
    } else {
        match args[0] {
            None => None,
            Some(op) => match args[1] {
                None => None,
                Some(name) => {
                    if op == seq![',', ','] {
                        if offered_case { Some(ParamOut::Case(false)) } else { None }
                    } else if op == seq!['^', '^'] {
                        if offered_case { Some(ParamOut::Case(true)) } else { None }
                    } else if op == seq!['s', 'l', 'i', 'c', 'e'] && args.len() >= 4 {
                        slice_branch(args, name, arrays, offered_substr)
                    } else {
                        None
                    }
                }
            },
        }
    }
}

// ── general laws ─────────────────────────────────────────────────────

/// Anything accepted has at least two arguments and both the op and the
/// variable-name argument are literal strings.
pub proof fn accepted_means_literal_head(
    args: Seq<Option<Seq<char>>>,
    arrays: Seq<Seq<char>>,
    offered_case: bool,
    offered_substr: bool,
)
    ensures
        try_lower_param_op_spec(args, arrays, offered_case, offered_substr).is_some()
            ==> args.len() >= 2 && args[0].is_some() && args[1].is_some(),
{
}

/// Anything accepted is one of the three supported ops: `",,"`, `"^^"`, or
/// `"slice"` (with at least four arguments).
pub proof fn accepted_op_is_supported(
    args: Seq<Option<Seq<char>>>,
    arrays: Seq<Seq<char>>,
    offered_case: bool,
    offered_substr: bool,
)
    ensures
        try_lower_param_op_spec(args, arrays, offered_case, offered_substr).is_some()
            ==> (match args[0] {
                Some(op) => op == seq![',', ',']
                    || op == seq!['^', '^']
                    || (op == seq!['s', 'l', 'i', 'c', 'e'] && args.len() >= 4),
                None => false,
            }),
{
}

/// An accepted `",,"` / `"^^"` produces the right `CaseTransform` shape and
/// requires `CaseTransform` to be offered.
pub proof fn accepted_case_shape(
    args: Seq<Option<Seq<char>>>,
    arrays: Seq<Seq<char>>,
    offered_case: bool,
    offered_substr: bool,
)
    ensures
        (args.len() >= 2 && args[0] == Some(seq![',', ',']) && args[1].is_some()
            && try_lower_param_op_spec(args, arrays, offered_case, offered_substr).is_some())
            ==> offered_case
                && try_lower_param_op_spec(args, arrays, offered_case, offered_substr)
                    == Some(ParamOut::Case(false)),
        (args.len() >= 2 && args[0] == Some(seq!['^', '^']) && args[1].is_some()
            && try_lower_param_op_spec(args, arrays, offered_case, offered_substr).is_some())
            ==> offered_case
                && try_lower_param_op_spec(args, arrays, offered_case, offered_substr)
                    == Some(ParamOut::Case(true)),
{
}

/// An accepted `"slice"` result has four arguments, a non-array base name,
/// two non-negative parsed operands, and requires `SubStrExtract` to be
/// offered.
pub proof fn accepted_slice_means(
    args: Seq<Option<Seq<char>>>,
    arrays: Seq<Seq<char>>,
    offered_case: bool,
    offered_substr: bool,
    off: int,
    len: int,
)
    requires
        try_lower_param_op_spec(args, arrays, offered_case, offered_substr)
            == Some(ParamOut::Slice(off, len)),
    ensures
        args.len() >= 4,
        args[0] == Some(seq!['s', 'l', 'i', 'c', 'e']),
        offered_substr,
        off >= 0 && len >= 0,
        match args[1] {
            Some(name) => !in_seq(base_name(name), arrays, 0),
            None => false,
        },
        match args[2] {
            Some(so) => parse_i64(so) == Some(off),
            None => false,
        },
        match args[3] {
            Some(sl) => parse_i64(sl) == Some(len),
            None => false,
        },
{
}

/// A missing op literal refuses.
pub proof fn non_literal_op_refuses(
    args: Seq<Option<Seq<char>>>,
    arrays: Seq<Seq<char>>,
    offered_case: bool,
    offered_substr: bool,
)
    requires
        args.len() >= 2,
        args[0].is_none(),
    ensures
        try_lower_param_op_spec(args, arrays, offered_case, offered_substr).is_none(),
{
}

/// A missing variable-name literal refuses (including a single-literal
/// `Interpolate`, which `param_var_read` does not accept).
pub proof fn non_literal_var_refuses(
    args: Seq<Option<Seq<char>>>,
    arrays: Seq<Seq<char>>,
    offered_case: bool,
    offered_substr: bool,
)
    requires
        args.len() >= 2,
        args[1].is_none(),
    ensures
        try_lower_param_op_spec(args, arrays, offered_case, offered_substr).is_none(),
{
}

/// A slice whose base name is in the array census refuses.
pub proof fn array_base_slice_refuses(
    args: Seq<Option<Seq<char>>>,
    name: Seq<char>,
    arrays: Seq<Seq<char>>,
    offered_case: bool,
    offered_substr: bool,
)
    requires
        args.len() >= 4,
        args[0] == Some(seq!['s', 'l', 'i', 'c', 'e']),
        args[1] == Some(name),
        in_seq(base_name(name), arrays, 0),
    ensures
        try_lower_param_op_spec(args, arrays, offered_case, offered_substr).is_none(),
{
}

/// A slice with a negative or overflowing/ill-formed operand refuses.
pub proof fn bad_slice_operand_refuses(
    args: Seq<Option<Seq<char>>>,
    arrays: Seq<Seq<char>>,
    offered_case: bool,
    offered_substr: bool,
)
    requires
        args.len() >= 4,
        args[0] == Some(seq!['s', 'l', 'i', 'c', 'e']),
        args[1].is_some(),
        (match args[2] {
            Some(so) => match parse_i64(so) {
                Some(off) => off < 0,
                None => true,
            },
            None => true,
        }) || (match args[3] {
            Some(sl) => match parse_i64(sl) {
                Some(len) => len < 0,
                None => true,
            },
            None => true,
        }),
    ensures
        try_lower_param_op_spec(args, arrays, offered_case, offered_substr).is_none(),
{
}

/// Any op other than `",,"`, `"^^"`, and `"slice"` refuses (this includes
/// `"^"` and `","` from the stale doc comment).
pub proof fn unsupported_op_refuses(
    args: Seq<Option<Seq<char>>>,
    arrays: Seq<Seq<char>>,
    offered_case: bool,
    offered_substr: bool,
)
    requires
        args.len() >= 2,
        match args[0] {
            Some(op) => op != seq![',', ',']
                && op != seq!['^', '^']
                && op != seq!['s', 'l', 'i', 'c', 'e'],
            None => false,
        },
    ensures
        try_lower_param_op_spec(args, arrays, offered_case, offered_substr).is_none(),
{
}

// ── pins: accepted shapes ─────────────────────────────────────────────

pub proof fn accepted_case_pins() {
    // `,,` and `^^` need only CaseTransform offered.
    assert(try_lower_param_op_spec(
        seq![Some(seq![',', ',']), Some(seq!['v'])], seq![], true, false)
        == Some(ParamOut::Case(false)));
    assert(try_lower_param_op_spec(
        seq![Some(seq!['^', '^']), Some(seq!['v'])], seq![], true, false)
        == Some(ParamOut::Case(true)));
}

pub proof fn accepted_slice_pins() {
    reveal_with_fuel(parse_mag, 12);
    reveal_with_fuel(base_name_from, 8);
    reveal_with_fuel(in_seq, 8);

    // `slice` with non-negative operands and an empty array census.
    assert(try_lower_param_op_spec(
        seq![Some(seq!['s', 'l', 'i', 'c', 'e']), Some(seq!['v']),
            Some(seq!['0']), Some(seq!['3'])], seq![], false, true)
        == Some(ParamOut::Slice(0, 3)));

    // Extra arguments beyond the fourth are ignored.
    assert(try_lower_param_op_spec(
        seq![Some(seq!['s', 'l', 'i', 'c', 'e']), Some(seq!['v']),
            Some(seq!['2']), Some(seq!['5']), Some(seq!['-', 'x'])],
        seq![], false, true)
        == Some(ParamOut::Slice(2, 5)));
}

pub proof fn accepted_parse_pins() {
    reveal_with_fuel(parse_mag, 12);
    reveal_with_fuel(base_name_from, 8);
    reveal_with_fuel(in_seq, 8);

    // `+` is accepted by `parse::<i64>`; the base name of `p[2]` is `p`.
    assert(base_name(seq!['p', '[', '2', ']']) == seq!['p']);
    assert(in_seq(seq!['p'], seq![], 0) == false);
    assert(try_lower_param_op_spec(
        seq![Some(seq!['s', 'l', 'i', 'c', 'e']), Some(seq!['p', '[', '2', ']']),
            Some(seq!['+', '2']), Some(seq!['0'])], seq![], false, true)
        == Some(ParamOut::Slice(2, 0)));
}

pub proof fn accepted_array_census_pin() {
    reveal_with_fuel(parse_mag, 12);

    // A `p[2]` slice is accepted when the census holds only another name.
    assert(base_name(seq!['p', '[', '2', ']']) == seq!['p']) by (compute);
    assert(in_seq(seq!['p'], seq![seq!['q']], 0) == false) by (compute);
    assert(try_lower_param_op_spec(
        seq![Some(seq!['s', 'l', 'i', 'c', 'e']), Some(seq!['p', '[', '2', ']']),
            Some(seq!['0']), Some(seq!['1'])], seq![seq!['q']], false, true)
        == Some(ParamOut::Slice(0, 1)));
}

// ── pins: refusals keep the original command ──────────────────────────

pub proof fn refusal_head_pins() {
    // Fewer than two arguments.
    assert(try_lower_param_op_spec(seq![], seq![], true, true).is_none());
    assert(try_lower_param_op_spec(
        seq![Some(seq![',', ','])], seq![], true, true).is_none());

    // Non-literal op or variable name.
    assert(try_lower_param_op_spec(
        seq![None, Some(seq!['v'])], seq![], true, true).is_none());
    assert(try_lower_param_op_spec(
        seq![Some(seq![',', ',']), None], seq![], true, true).is_none());

    // Stale doc-comment operators `^` and `,` are not implemented.
    assert(seq!['^'].len() == 1);
    assert(seq!['^', '^'].len() == 2);
    assert(seq![','].len() == 1);
    assert(seq![',', ','].len() == 2);
    assert(try_lower_param_op_spec(
        seq![Some(seq!['^']), Some(seq!['v'])], seq![], true, true).is_none());
    assert(try_lower_param_op_spec(
        seq![Some(seq![',']), Some(seq!['v'])], seq![], true, true).is_none());

    // Unknown ops refuse.
    assert(try_lower_param_op_spec(
        seq![Some(seq!['f', 'o', 'o']), Some(seq!['v'])], seq![], true, true).is_none());

    // Unoffered CaseTransform refuses.
    assert(try_lower_param_op_spec(
        seq![Some(seq![',', ',']), Some(seq!['v'])], seq![], false, true).is_none());
}

pub proof fn refusal_slice_shape_pins() {
    // Slice needs literal operands and the fourth argument.
    assert(try_lower_param_op_spec(
        seq![Some(seq!['s', 'l', 'i', 'c', 'e']), Some(seq!['v']), None, Some(seq!['1'])],
        seq![], true, true).is_none());
    assert(try_lower_param_op_spec(
        seq![Some(seq!['s', 'l', 'i', 'c', 'e']), Some(seq!['v']), Some(seq!['0'])],
        seq![], true, true).is_none());
}

pub proof fn refusal_substr_offered_pin() {
    reveal_with_fuel(parse_mag, 12);
    reveal_with_fuel(base_name_from, 8);
    reveal_with_fuel(in_seq, 8);

    // Unoffered SubStrExtract refuses.
    assert(try_lower_param_op_spec(
        seq![Some(seq!['s', 'l', 'i', 'c', 'e']), Some(seq!['v']),
            Some(seq!['0']), Some(seq!['3'])], seq![], true, false)
        .is_none());
}

pub proof fn refusal_operand_pins() {
    reveal_with_fuel(parse_mag, 12);
    reveal_with_fuel(base_name_from, 8);
    reveal_with_fuel(in_seq, 8);

    // Negative operands refuse.
    assert(try_lower_param_op_spec(
        seq![Some(seq!['s', 'l', 'i', 'c', 'e']), Some(seq!['v']),
            Some(seq!['-', '1']), Some(seq!['2'])], seq![], true, true).is_none());
    assert(try_lower_param_op_spec(
        seq![Some(seq!['s', 'l', 'i', 'c', 'e']), Some(seq!['v']),
            Some(seq!['0']), Some(seq!['-', '2'])], seq![], true, true).is_none());

    // Empty and non-digit operands refuse.
    assert(try_lower_param_op_spec(
        seq![Some(seq!['s', 'l', 'i', 'c', 'e']), Some(seq!['v']),
            Some(seq![]), Some(seq!['2'])], seq![], true, true).is_none());
    assert(try_lower_param_op_spec(
        seq![Some(seq!['s', 'l', 'i', 'c', 'e']), Some(seq!['v']),
            Some(seq!['0']), Some(seq!['1', 'x'])], seq![], true, true).is_none());
}

pub proof fn refusal_overflow_pin() {
    reveal_with_fuel(parse_mag, 24);

    // 9223372036854775808 is one above i64::MAX.
    assert(parse_i64(seq!['9', '2', '2', '3', '3', '7', '2', '0', '3', '6', '8', '5',
        '4', '7', '7', '5', '8', '0', '8']) == None);
    assert(try_lower_param_op_spec(
        seq![Some(seq!['s', 'l', 'i', 'c', 'e']), Some(seq!['v']),
            Some(seq!['9', '2', '2', '3', '3', '7', '2', '0', '3', '6', '8', '5',
                '4', '7', '7', '5', '8', '0', '8']),
            Some(seq!['1'])], seq![], true, true).is_none());
}

pub proof fn refusal_array_pins() {
    reveal_with_fuel(base_name_from, 8);
    reveal_with_fuel(in_seq, 8);

    // An array base (`p`, `p[0]`, `p[*]`) refuses for slice (parses are valid).
    assert(base_name(seq!['p']) == seq!['p']);
    assert(base_name(seq!['p', '[', '0', ']']) == seq!['p']);
    assert(base_name(seq!['p', '[', '*', ']']) == seq!['p']);
    assert(in_seq(seq!['p'], seq![seq!['p']], 0) == true);
    assert(try_lower_param_op_spec(
        seq![Some(seq!['s', 'l', 'i', 'c', 'e']), Some(seq!['p']),
            Some(seq!['0']), Some(seq!['1'])], seq![seq!['p']], true, true).is_none());
    assert(try_lower_param_op_spec(
        seq![Some(seq!['s', 'l', 'i', 'c', 'e']), Some(seq!['p', '[', '0', ']']),
            Some(seq!['0']), Some(seq!['1'])], seq![seq!['p']], true, true).is_none());
    assert(try_lower_param_op_spec(
        seq![Some(seq!['s', 'l', 'i', 'c', 'e']), Some(seq!['p', '[', '*', ']']),
            Some(seq!['0']), Some(seq!['1'])], seq![seq!['p']], true, true).is_none());
}

fn main() {}

} // verus!
