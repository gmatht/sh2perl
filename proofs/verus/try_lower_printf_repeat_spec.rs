// PROOF OF THE REAL `try_lower_printf_repeat` — sh2perl/src/transforms/text_ops.rs
//
// `try_lower_printf_repeat` decides whether `printf FORMAT ARGS...` lowers
// to `RepeatStr { text: unit, count: total }` (the `printf 'x%.0s' a b c`
// repeat idiom). The source:
//
//   - takes the first argument as the format, accepting `IrExpr::Str` or an
//     `IrExpr::Interpolate` whose parts are all-literal in the single-part
//     case; any other first argument refuses;
//   - the format must END in `%.0s`; the unit before that suffix is rejected
//     if it contains `%` (other conversions are not modelled);
//   - each remaining argument contributes to `total`:
//       - a literal string / all-literal interpolate contributes 1;
//       - a `brace(prefix, Json(groups), ...)` call contributes the range
//         length `e - s + 1` when it is the single-group, single-item,
//         step-absent range, and 0 when the range is empty (`e < s`);
//         any other `brace` shape refuses;
//       - any other argument refuses;
//   - `total` must be at least 1;
//   - the `RepeatStr` node must be offered (`offered("RepeatStr")`).
//
// The spec below models the format decision (`printf_fmt_ok` over `Seq<char>`)
// and the argument aggregation (`describe_args` over per-argument
// contributions). Each contribution is an INPUT: `Some(n)` is the number the
// source's per-argument match adds (1 for a literal word, `e - s + 1` for a
// well-formed brace range, 0 for an empty range), and `None` is any argument
// the source refuses. This keeps the JSON extraction and the i64 parsing of
// the range endpoints out of the model (see NOT MODELLED) while preserving
// the exact accept/refuse decision and the exact repeat count.
//
// Quirk pinned: the unit may be empty (`printf '%.0s' a` is accepted as
// `RepeatStr { text: "", count: 1 }`).
//
// NOT MODELLED: the IR extraction beyond literal-or-None, the per-argument
// classification (`IrExpr::Str` / all-literal `Interpolate` / `brace`), the
// JSON `groups`/`range` extraction and `str::parse::<i64>` of `s` and `e`,
// the `RepeatStr` node construction, and the manifest gate (`offered` is an
// input).

use vstd::prelude::*;

verus! {

// ── the format decision over `Seq<char>` ─────────────────────────────

/// Does the format end with the exact suffix `%.0s`?
pub open spec fn ends_with_repeat_suffix(s: Seq<char>) -> bool {
    s.len() >= 4
        && s[s.len() - 4] == '%'
        && s[s.len() - 3] == '.'
        && s[s.len() - 2] == '0'
        && s[s.len() - 1] == 's'
}

/// Does the prefix `s[0..hi]` contain a `%`?
pub open spec fn prefix_has_percent(s: Seq<char>, hi: int) -> bool
    decreases hi as nat,
{
    if hi <= 0 {
        false
    } else if s[hi - 1] == '%' {
        true
    } else {
        prefix_has_percent(s, hi - 1)
    }
}

/// The unit (format without the `%.0s` suffix) has no `%`.
pub open spec fn printf_fmt_ok(f: Seq<char>) -> bool {
    ends_with_repeat_suffix(f)
        && !prefix_has_percent(f, (f.len() - 4) as int)
}

// ── argument aggregation ─────────────────────────────────────────────

/// Sum the per-argument contributions; `None` if any argument refuses.
pub open spec fn describe_args(contribs: Seq<Option<nat>>, i: int) -> Option<nat>
    decreases (contribs.len() - i) as nat,
{
    if i >= contribs.len() {
        Some(0)
    } else {
        match contribs[i] {
            None => None,
            Some(n) => match describe_args(contribs, i + 1) {
                None => None,
                Some(rest) => Some(n + rest),
            },
        }
    }
}

// ── the try_lower_printf_repeat decision ─────────────────────────────

/// Result: `Some(total)` = accept `RepeatStr { text: unit, count: total }`.
pub open spec fn try_lower_printf_repeat_spec(
    fmt: Option<Seq<char>>,
    contribs: Seq<Option<nat>>,
    offered: bool,
) -> Option<nat> {
    match fmt {
        None => None,
        Some(f) => {
            if !printf_fmt_ok(f) {
                None
            } else {
                match describe_args(contribs, 0) {
                    None => None,
                    Some(total) => {
                        if total < 1 {
                            None
                        } else if !offered {
                            None
                        } else {
                            Some(total)
                        }
                    }
                }
            }
        }
    }
}

// ── general laws ─────────────────────────────────────────────────────

/// Anything accepted has the offered `RepeatStr` gate.
pub proof fn accepted_means_ok(
    fmt: Option<Seq<char>>,
    contribs: Seq<Option<nat>>,
    offered: bool,
)
    ensures
        try_lower_printf_repeat_spec(fmt, contribs, offered).is_some() ==> offered,
{
}

/// Anything accepted has a valid format (ends in `%.0s` with a `%`-free
/// unit) and a positive total equal to the sum of the contributions.
pub proof fn accepted_is_clean_sum(
    fmt: Option<Seq<char>>,
    contribs: Seq<Option<nat>>,
    offered: bool,
)
    ensures
        try_lower_printf_repeat_spec(fmt, contribs, offered).is_some()
            ==> match fmt {
                Some(f) => printf_fmt_ok(f),
                None => false,
            } && match describe_args(contribs, 0) {
                Some(total) => total >= 1
                    && try_lower_printf_repeat_spec(fmt, contribs, offered)
                        == Some(total),
                None => false,
            },
{
}

// ── pins: accepted shapes ─────────────────────────────────────────────

pub proof fn accepted_pins() {
    reveal_with_fuel(describe_args, 12);
    reveal_with_fuel(prefix_has_percent, 12);

    // `printf '%.0s' a`: unit empty is legal, one word repeats once.
    assert(try_lower_printf_repeat_spec(Some(seq!['%', '.', '0', 's']),
        seq![Some(1)], true) == Some(1));

    // A literal unit before the suffix.
    assert(try_lower_printf_repeat_spec(Some(seq!['a', '%', '.', '0', 's']),
        seq![Some(1)], true) == Some(1));

    // Several arguments add their contributions.
    assert(try_lower_printf_repeat_spec(Some(seq!['x', '%', '.', '0', 's']),
        seq![Some(1), Some(3), Some(2)], true) == Some(6));

    // A brace range contributes `e - s + 1`; an empty range contributes 0.
    assert(try_lower_printf_repeat_spec(Some(seq!['%', '.', '0', 's']),
        seq![Some(4)], true) == Some(4));
    assert(try_lower_printf_repeat_spec(Some(seq!['%', '.', '0', 's']),
        seq![Some(0), Some(1)], true) == Some(1));
}

// ── pins: refusals keep the original command ──────────────────────────

pub proof fn refusal_pins() {
    reveal_with_fuel(describe_args, 12);
    reveal_with_fuel(prefix_has_percent, 12);

    // A non-literal first argument (None) refuses.
    assert(try_lower_printf_repeat_spec(None, seq![Some(1)], true).is_none());

    // The format must end in the exact `%.0s` suffix.
    assert(try_lower_printf_repeat_spec(Some(seq![]), seq![Some(1)], true).is_none());
    assert(try_lower_printf_repeat_spec(Some(seq!['%', '.', '0']),
        seq![Some(1)], true).is_none());
    assert(try_lower_printf_repeat_spec(Some(seq!['a', 'b']),
        seq![Some(1)], true).is_none());

    // The unit must not contain another `%` conversion.
    assert(try_lower_printf_repeat_spec(
        Some(seq!['%', 'd', '%', '.', '0', 's']), seq![Some(1)], true).is_none());
    assert(try_lower_printf_repeat_spec(
        Some(seq!['%', '%', '.', '0', 's']), seq![Some(1)], true).is_none());

    // No arguments after the format, or only zero contributions, leaves
    // total < 1 and refuses.
    assert(try_lower_printf_repeat_spec(Some(seq!['%', '.', '0', 's']),
        seq![], true).is_none());
    assert(try_lower_printf_repeat_spec(Some(seq!['%', '.', '0', 's']),
        seq![Some(0)], true).is_none());

    // Any refused argument refuses the whole command.
    assert(try_lower_printf_repeat_spec(Some(seq!['%', '.', '0', 's']),
        seq![Some(1), None], true).is_none());

    // The manifest gate refuses when RepeatStr is not offered.
    assert(try_lower_printf_repeat_spec(Some(seq!['%', '.', '0', 's']),
        seq![Some(1)], false).is_none());
}

fn main() {}

} // verus!
