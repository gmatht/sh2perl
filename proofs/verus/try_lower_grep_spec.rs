// PROOF OF THE REAL `try_lower_grep` — sh2perl/src/transforms/text_ops.rs
//
// `try_lower_grep` decides whether a `grep ARGS` stage lowers to the
// `StringContains` node. It accepts only the quiet literal substring test:
//
//   - EVERY argument must be a literal string: `IrExpr::Str`, or an
//     `IrExpr::Interpolate` with exactly one `InterpPart::Lit`. Any other
//     argument refuses at once (a dynamic word cannot be checked here; it
//     used to be dropped by `filter_map`, so `grep -q $x pat` wrongly
//     lowered).
//   - the argument list must have exactly two elements and the first must
//     be `-q`; the second is the literal pattern.
//   - the `StringContains` node must be offered (`offered("StringContains")`).
//
// Accepted, the result is `StringContains { text, pattern }`; the model
// returns `Some(true)` for that one node shape.
//
// NOT MODELLED: the distinction between `IrExpr::Str` and a single-literal
// `IrExpr::Interpolate` (both arrive as `Some(s)`), the IR extraction beyond
// literal-or-None, the `StringContains` node construction, and the manifest
// gate itself (its verdict is the `offered` boolean input). The `text`
// operand is carried into the node unchanged and does not take part in the
// decision.

use vstd::prelude::*;

verus! {

/// Every argument is a literal string (the source's per-argument check).
pub open spec fn all_literal(args: Seq<Option<Seq<char>>>, i: int) -> bool
    decreases (args.len() - i) as nat,
{
    if i >= args.len() {
        true
    } else {
        args[i].is_some() && all_literal(args, i + 1)
    }
}

// ── the try_lower_grep decision ──────────────────────────────────────

/// Result: `Some(true)` = accept `StringContains { text, pattern }`.
pub open spec fn try_lower_grep_spec(
    args: Seq<Option<Seq<char>>>,
    offered: bool,
) -> Option<bool> {
    if !all_literal(args, 0) {
        None
    } else if args.len() == 2 && args[0] == Some(seq!['-', 'q']) {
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

/// Anything accepted has only literal arguments, exactly two of them, and
/// the first is `-q`.
pub proof fn accepted_is_q_pair(
    args: Seq<Option<Seq<char>>>,
    offered: bool,
)
    ensures
        try_lower_grep_spec(args, offered).is_some()
            ==> all_literal(args, 0)
                && args.len() == 2
                && args[0] == Some(seq!['-', 'q']),
{
}

/// Any non-literal argument refuses the command.
pub proof fn non_literal_refuses(
    args: Seq<Option<Seq<char>>>,
    offered: bool,
)
    requires
        !all_literal(args, 0),
    ensures
        try_lower_grep_spec(args, offered).is_none(),
{
}

// ── pins: accepted shapes ─────────────────────────────────────────────

pub proof fn accepted_pins() {
    reveal_with_fuel(all_literal, 12);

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
}

// ── pins: refusals keep the original command ──────────────────────────

pub proof fn refusal_pins() {
    reveal_with_fuel(all_literal, 12);

    // No arguments, a lone flag, or a lone pattern all refuse.
    assert(try_lower_grep_spec(seq![], true).is_none());
    assert(try_lower_grep_spec(seq![Some(seq!['-', 'q'])], true).is_none());
    assert(try_lower_grep_spec(seq![Some(seq!['w', 'o', 'r'])], true).is_none());

    // A third literal argument (a file operand, or another flag) refuses.
    assert(try_lower_grep_spec(
        seq![Some(seq!['-', 'q']), Some(seq!['w']), Some(seq!['f'])], true)
        .is_none());

    // The first literal must be `-q`, and only `-q`.
    assert(try_lower_grep_spec(
        seq![Some(seq!['-', 'i']), Some(seq!['w', 'o', 'r'])], true)
        .is_none());
    let qi: Seq<Option<Seq<char>>> = seq![
        Some(seq!['-', 'q', 'i']), Some(seq!['w', 'o', 'r'])];
    assert(qi.len() == 2);
    assert(qi[0] == Some(seq!['-', 'q', 'i']));
    assert(seq!['-', 'q', 'i'].len() == 3);
    assert(seq!['-', 'q'].len() == 2);
    assert(qi[0] != Some(seq!['-', 'q']));
    assert(try_lower_grep_spec(qi, true).is_none());

    // A non-literal pattern refuses, and a non-literal argument in the
    // middle refuses even though the literal words are `-q` and `wor`.
    assert(try_lower_grep_spec(
        seq![Some(seq!['-', 'q']), None], true)
        .is_none());
    assert(try_lower_grep_spec(
        seq![Some(seq!['-', 'q']), None, Some(seq!['w', 'o', 'r'])], true)
        .is_none());

    // A non-literal first argument refuses.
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
