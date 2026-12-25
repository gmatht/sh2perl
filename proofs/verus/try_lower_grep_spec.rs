// PROOF OF THE REAL `try_lower_grep` — sh2perl/src/transforms/text_ops.rs
//
// `try_lower_grep` decides whether a `grep ARGS` stage lowers to the
// `StringContains` node. It accepts only the quiet literal substring test:
//
//   - the source collects the literal-string arguments with a `filter_map`:
//     an `IrExpr::Str` is kept, and an `IrExpr::Interpolate` with exactly one
//     `InterpPart::Lit` is kept; every other argument is DROPPED from the
//     list, not refused.
//   - the collected list must have exactly two elements and the first must
//     be `-q`; the second is the literal pattern.
//   - the `StringContains` node must be offered (`offered("StringContains")`).
//
// Accepted, the result is `StringContains { text, pattern }`; the model
// returns `Some(true)` for that one node shape.
//
// A source quirk follows from `filter_map` and is pinned: a non-literal
// argument between two literal ones is dropped, so `grep -q $x pat` still
// presents the two literal strings `-q` and `pat` and is accepted. The
// model keeps that behaviour exactly; it is not a proof of intent.
//
// NOT MODELLED: the distinction between `IrExpr::Str` and a single-literal
// `IrExpr::Interpolate` (both arrive as `Some(s)`), the IR extraction beyond
// literal-or-None, the `StringContains` node construction, and the manifest
// gate itself (its verdict is the `offered` boolean input). The `text`
// operand is carried into the node unchanged and does not take part in the
// decision.

use vstd::prelude::*;

verus! {

/// The source's `filter_map(...).collect()`: the literal strings in argument
/// order, with non-literal arguments dropped.
pub open spec fn filtered(args: Seq<Option<Seq<char>>>, i: int) -> Seq<Seq<char>>
    decreases (args.len() - i) as nat,
{
    if i >= args.len() {
        Seq::empty()
    } else {
        match args[i] {
            Some(s) => seq![s].add(filtered(args, i + 1)),
            None => filtered(args, i + 1),
        }
    }
}

// ── the try_lower_grep decision ──────────────────────────────────────

/// Result: `Some(true)` = accept `StringContains { text, pattern }`.
pub open spec fn try_lower_grep_spec(
    args: Seq<Option<Seq<char>>>,
    offered: bool,
) -> Option<bool> {
    let strs: Seq<Seq<char>> = filtered(args, 0);
    if strs.len() == 2 && strs[0] == seq!['-', 'q'] {
        if offered {
            Some(true)
        } else {
            None
        }
    } else {
        None
    }
}

// ── general laws ─────────────────────────────────────────────────────

/// Anything accepted has the offered `StringContains` gate.
pub proof fn accepted_means_ok(
    args: Seq<Option<Seq<char>>>,
    offered: bool,
)
    ensures
        try_lower_grep_spec(args, offered).is_some() ==> offered,
{
}

/// Anything accepted is the one `StringContains` shape (`Some(true)`).
pub proof fn accepted_shape(
    args: Seq<Option<Seq<char>>>,
    offered: bool,
)
    ensures
        try_lower_grep_spec(args, offered).is_some()
            ==> try_lower_grep_spec(args, offered) == Some(true),
{
}

/// Anything accepted has exactly two literal arguments after the
/// `filter_map`, and the first is `-q`.
pub proof fn accepted_is_q_pair(
    args: Seq<Option<Seq<char>>>,
    offered: bool,
)
    ensures
        try_lower_grep_spec(args, offered).is_some()
            ==> filtered(args, 0).len() == 2
                && filtered(args, 0)[0] == seq!['-', 'q'],
{
}

// ── pins: accepted shapes ─────────────────────────────────────────────

pub proof fn accepted_pins() {
    reveal_with_fuel(filtered, 12);

    // The quiet literal substring test.
    assert(try_lower_grep_spec(
        seq![Some(seq!['-', 'q']), Some(seq!['w', 'o', 'r'])], true)
        == Some(true));

    // An empty pattern is legal: `StringContains` just asks whether the
    // text contains the empty string (always true).
    assert(try_lower_grep_spec(
        seq![Some(seq!['-', 'q']), Some(seq![])], true)
        == Some(true));

    // A pattern that itself starts with a dash is a literal string.
    assert(try_lower_grep_spec(
        seq![Some(seq!['-', 'q']), Some(seq!['-', 'x'])], true)
        == Some(true));

    // Quirk: `filter_map` drops non-literal arguments, so a non-literal
    // middle argument leaves the two literal strings `-q` and `pat`.
    assert(try_lower_grep_spec(
        seq![Some(seq!['-', 'q']), None, Some(seq!['w', 'o', 'r'])], true)
        == Some(true));
}

// ── pins: refusals keep the original command ──────────────────────────

pub proof fn refusal_pins() {
    reveal_with_fuel(filtered, 12);

    // No arguments, a lone flag, or a lone pattern all refuse.
    assert(try_lower_grep_spec(seq![], true).is_none());
    assert(try_lower_grep_spec(seq![Some(seq!['-', 'q'])], true).is_none());
    assert(try_lower_grep_spec(seq![Some(seq!['w', 'o', 'r'])], true).is_none());

    // A third literal argument (a file operand, or another flag) refuses:
    // `filter_map` keeps it, so the collected list is not exactly two.
    assert(try_lower_grep_spec(
        seq![Some(seq!['-', 'q']), Some(seq!['w']), Some(seq!['f'])], true)
        .is_none());

    // The first collected literal must be `-q`, and only `-q`.
    assert(try_lower_grep_spec(
        seq![Some(seq!['-', 'i']), Some(seq!['w', 'o', 'r'])], true)
        .is_none());
    let qi: Seq<Option<Seq<char>>> = seq![
        Some(seq!['-', 'q', 'i']), Some(seq!['w', 'o', 'r'])];
    assert(filtered(qi, 0) == seq![seq!['-', 'q', 'i'], seq!['w', 'o', 'r']]);
    assert(filtered(qi, 0).len() == 2);
    assert(filtered(qi, 0)[0].len() == 3);
    assert(try_lower_grep_spec(qi, true).is_none());

    // A non-literal pattern leaves one literal string, so it refuses.
    assert(try_lower_grep_spec(
        seq![Some(seq!['-', 'q']), None], true)
        .is_none());

    // A non-literal first argument leaves one literal string (or none).
    assert(try_lower_grep_spec(
        seq![None, Some(seq!['w', 'o', 'r'])], true)
        .is_none());
    assert(try_lower_grep_spec(seq![None, None], true).is_none());

    // The manifest gate refuses when StringContains is not offered.
    assert(try_lower_grep_spec(
        seq![Some(seq!['-', 'q']), Some(seq!['w', 'o', 'r'])], false)
        .is_none());
}

fn main() {}

} // verus!
