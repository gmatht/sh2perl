// PROOF OF THE REAL `capture_trim_one_newline` — sh2perl/src/transforms/text_ops.rs
//
// `capture_trim_one_newline` folds a `RepeatStr` node whose value is a
// known string of repetitions to the same string with ONE trailing newline
// removed (what `$(...)` does).
//
// The source:
//
//   - requires the expression to be `IrExpr::Ext` whose `tag()` is
//     `"RepeatStr"` (and the downcast to `RepeatStr` to succeed);
//   - the unit text must be a literal (`literal_text(&r.text)` is `Some`);
//   - that literal must END WITH `\n` (`strip_suffix('\n')` is `Some(body)`);
//     the empty unit does not end with a newline and refuses;
//   - the count must be `IrExpr::Int(k)` with `k >= 0` (negative or any
//     non-Int count refuses);
//   - the output is the unit repeated `k - 1` times followed by `body`,
//     with no iterations for `k = 0` (the empty string).
//
// Accepted, the result is `Some(Seq<char>)`; the model returns the exact
// folded string. The check order matches the source: tag, literal unit,
// trailing newline, Int count, non-negative count.
//
// NOT MODELLED: the IR extraction beyond literal-or-None (`unit` is
// `Option<Seq<char>>`, `None` for a non-literal text), the
// `IrExpr::Ext` / `as_any` / `downcast_ref` mechanics (their outcome is the
// `tag_ok` input, with `RepeatStr` implying the downcast succeeds), the
// `String` construction and the `StrStyle::DoubleQuoted` wrapper.

use vstd::prelude::*;

verus! {

/// Does the literal unit end with a newline?
pub open spec fn ends_with_newline(s: Seq<char>) -> bool {
    s.len() > 0 && s[s.len() as int - 1] == '\n'
}

/// `s.strip_suffix('\n')`.
pub open spec fn strip_newline(s: Seq<char>) -> Option<Seq<char>> {
    if ends_with_newline(s) {
        Some(s.subrange(0, s.len() as int - 1))
    } else {
        None
    }
}

/// `unit` repeated `n` times.
pub open spec fn repeat_seq(unit: Seq<char>, n: nat) -> Seq<char>
    decreases n,
{
    if n == 0 {
        Seq::empty()
    } else {
        repeat_seq(unit, (n - 1) as nat).add(unit)
    }
}

/// The source's loop output: empty for `k = 0`, otherwise `unit` repeated
/// `k - 1` times followed by `body` (the unit without its final newline).
pub open spec fn capture_output(unit: Seq<char>, body: Seq<char>, k: i64) -> Seq<char> {
    if k == 0 {
        Seq::empty()
    } else {
        repeat_seq(unit, (k - 1) as nat).add(body)
    }
}

// ── the capture_trim_one_newline decision ────────────────────────────

/// Result: `Some(out)` = accepted and folded to `out`.
pub open spec fn capture_trim_one_newline_spec(
    tag_ok: bool,
    unit: Option<Seq<char>>,
    count: Option<i64>,
) -> Option<Seq<char>> {
    if !tag_ok {
        None
    } else {
        match unit {
            None => None,
            Some(u) => match strip_newline(u) {
                None => None,
                Some(body) => match count {
                    None => None,
                    Some(k) => {
                        if k < 0 {
                            None
                        } else {
                            Some(capture_output(u, body, k))
                        }
                    },
                },
            },
        }
    }
}

// ── general laws ─────────────────────────────────────────────────────

/// Anything accepted is a `RepeatStr` node.
pub proof fn accepted_means_tag_ok(
    tag_ok: bool,
    unit: Option<Seq<char>>,
    count: Option<i64>,
)
    ensures
        capture_trim_one_newline_spec(tag_ok, unit, count).is_some() ==> tag_ok,
{
}

/// Anything accepted has a literal unit ending in a newline and an integer
/// count that is not negative.
pub proof fn accepted_has_newline_and_count(
    tag_ok: bool,
    unit: Option<Seq<char>>,
    count: Option<i64>,
)
    ensures
        capture_trim_one_newline_spec(tag_ok, unit, count).is_some()
            ==> tag_ok
                && (match unit {
                    Some(u) => ends_with_newline(u),
                    None => false,
                })
                && (match count {
                    Some(k) => k >= 0,
                    None => false,
                }),
{
}

/// For any accepted input, the result is exactly `capture_output` over the
/// stripped unit and the non-negative count.
pub proof fn output_law(
    tag_ok: bool,
    unit: Option<Seq<char>>,
    count: Option<i64>,
)
    ensures
        capture_trim_one_newline_spec(tag_ok, unit, count).is_some()
            ==> exists|u: Seq<char>, body: Seq<char>, k: i64|
                unit == Some(u)
                    && strip_newline(u) == Some(body)
                    && count == Some(k)
                    && k >= 0
                    && capture_trim_one_newline_spec(tag_ok, unit, count)
                        == Some(capture_output(u, body, k)),
{
}

/// A negative count refuses, even with a valid `RepeatStr` literal unit.
pub proof fn negative_count_refuses(
    unit: Seq<char>,
    k: i64,
)
    requires
        ends_with_newline(unit),
        k < 0,
    ensures
        capture_trim_one_newline_spec(true, Some(unit), Some(k)).is_none(),
{
}

// ── pins: accepted shapes ─────────────────────────────────────────────

pub proof fn accepted_pins() {
    reveal_with_fuel(repeat_seq, 12);
    // k = 1: just the body (the unit without its final newline).
    assert(capture_trim_one_newline_spec(
        true, Some(seq!['a', 'b', '\n']), Some(1))
        == Some(seq!['a', 'b']));

    // k = 3: two full units followed by the body.
    assert(capture_trim_one_newline_spec(
        true, Some(seq!['a', 'b', '\n']), Some(3))
        == Some(seq!['a', 'b', '\n', 'a', 'b', '\n', 'a', 'b']));

    // k = 0: the loop runs zero times, so the result is the empty string.
    assert(capture_trim_one_newline_spec(
        true, Some(seq!['a', 'b', '\n']), Some(0))
        == Some(Seq::empty()));

    // A unit that is only a newline leaves an empty body.
    assert(capture_trim_one_newline_spec(
        true, Some(seq!['\n']), Some(2))
        == Some(seq!['\n']));

    // A newline in the middle (and none at the end) is not stripped: the
    // unit must END with the newline.
    assert(capture_trim_one_newline_spec(
        true, Some(seq!['a', '\n', 'b', '\n']), Some(1))
        == Some(seq!['a', '\n', 'b']));
}

// ── pins: refusals keep the original command ──────────────────────────

pub proof fn refusal_pins() {
    // Not a RepeatStr ext node.
    assert(capture_trim_one_newline_spec(
        false, Some(seq!['a', '\n']), Some(2)).is_none());

    // The unit does not end with a newline (including the empty unit).
    assert(capture_trim_one_newline_spec(
        true, Some(seq!['a', 'b']), Some(2)).is_none());
    assert(capture_trim_one_newline_spec(
        true, Some(seq!['a', '\n', 'b']), Some(2)).is_none());
    assert(capture_trim_one_newline_spec(
        true, Some(seq![]), Some(2)).is_none());

    // Non-literal unit.
    assert(capture_trim_one_newline_spec(
        true, None, Some(2)).is_none());

    // Non-Int count.
    assert(capture_trim_one_newline_spec(
        true, Some(seq!['a', '\n']), None).is_none());

    // Negative count refuses.
    assert(capture_trim_one_newline_spec(
        true, Some(seq!['a', '\n']), Some(-1i64)).is_none());

    // The newline check runs before the count check: k = 0 with a unit
    // that does not end in a newline still refuses.
    assert(capture_trim_one_newline_spec(
        true, Some(seq!['a']), Some(0)).is_none());
}

fn main() {}

} // verus!
