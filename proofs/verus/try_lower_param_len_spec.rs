// PROOF OF THE REAL `try_lower_param_len` — sh2perl/src/transforms/text_ops.rs
//
// `try_lower_param_len` decides whether `param("length", var)` / `param("len",
// var)` lowers to `StrLen { text: read(var) }`.
//
// The source:
//
//   - requires at least two arguments (`args.len() >= 2`); arguments past
//     the second are IGNORED (a quirk, pinned);
//   - `args[0]` must be `IrExpr::Str` holding exactly `length` or `len`
//     (case-sensitive);
//   - `args[1]` must be `IrExpr::Str` (that is all `param_var_read` accepts);
//   - the `StrLen` node must be offered (`offered("StrLen")`).
//
// Accepted, the result is `StrLen`; the model returns `Some(true)`.
//
// NOT MODELLED: the IR extraction beyond literal-string-or-None (both
// `IrExpr::Str` and a non-string argument arrive as `Option<Seq<char>>`),
// the `param("", name)` read-call construction, the `StrLen` node
// construction, and the manifest gate (its verdict is the `offered` input).

use vstd::prelude::*;

verus! {

/// Does the word equal `length` or `len`?
pub open spec fn is_len_op(op: Seq<char>) -> bool {
    op == seq!['l', 'e', 'n', 'g', 't', 'h'] || op == seq!['l', 'e', 'n']
}

// ── the try_lower_param_len decision ─────────────────────────────────

/// Result: `Some(true)` = accept `StrLen { text: read(var) }`.
pub open spec fn try_lower_param_len_spec(
    args: Seq<Option<Seq<char>>>,
    offered: bool,
) -> Option<bool> {
    if args.len() >= 2 {
        match args[0] {
            Some(op) => {
                if is_len_op(op) && args[1].is_some() {
                    if offered {
                        Some(true)
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
            None => None,
        }
    } else {
        None
    }
}

// ── general laws ─────────────────────────────────────────────────────

/// Anything accepted has the offered `StrLen` gate.
pub proof fn accepted_means_ok(
    args: Seq<Option<Seq<char>>>,
    offered: bool,
)
    ensures
        try_lower_param_len_spec(args, offered).is_some() ==> offered,
{
}

/// Anything accepted is the one `StrLen` shape (`Some(true)`).
pub proof fn accepted_shape(
    args: Seq<Option<Seq<char>>>,
    offered: bool,
)
    ensures
        try_lower_param_len_spec(args, offered).is_some()
            ==> try_lower_param_len_spec(args, offered) == Some(true),
{
}

/// Anything accepted has an op word `length`/`len` and a literal variable
/// argument.
pub proof fn accepted_is_length_call(
    args: Seq<Option<Seq<char>>>,
    offered: bool,
)
    ensures
        try_lower_param_len_spec(args, offered).is_some()
            ==> args.len() >= 2
                && match args[0] {
                    Some(op) => is_len_op(op) && args[1].is_some(),
                    None => false,
                },
{
}

// ── pins: accepted shapes ─────────────────────────────────────────────

pub proof fn accepted_pins() {
    // `param("length", x)` and the `len` alias.
    assert(try_lower_param_len_spec(
        seq![Some(seq!['l', 'e', 'n', 'g', 't', 'h']), Some(seq!['x'])], true)
        == Some(true));
    assert(try_lower_param_len_spec(
        seq![Some(seq!['l', 'e', 'n']), Some(seq!['v', 'a', 'r'])], true)
        == Some(true));

    // The variable name may be empty; any literal string is passed to the
    // read call.
    assert(try_lower_param_len_spec(
        seq![Some(seq!['l', 'e', 'n']), Some(seq![])], true)
        == Some(true));

    // Quirk: arguments past the second are ignored by the source.
    assert(try_lower_param_len_spec(
        seq![Some(seq!['l', 'e', 'n']), Some(seq!['x']), None, Some(seq!['y'])],
        true)
        == Some(true));
}

// ── pins: refusals keep the original command ──────────────────────────

pub proof fn refusal_pins() {
    // Too few arguments, or no arguments.
    assert(try_lower_param_len_spec(seq![], true).is_none());
    assert(try_lower_param_len_spec(seq![Some(seq!['l', 'e', 'n'])], true).is_none());

    // The op word must be exactly `length` or `len` (case-sensitive).
    assert(try_lower_param_len_spec(
        seq![Some(seq!['L', 'E', 'N']), Some(seq!['x'])], true).is_none());
    assert(try_lower_param_len_spec(
        seq![Some(seq!['s', 'i', 'z', 'e']), Some(seq!['x'])], true).is_none());
    assert(try_lower_param_len_spec(
        seq![None, Some(seq!['x'])], true).is_none());

    // The variable argument must be a literal string.
    assert(try_lower_param_len_spec(
        seq![Some(seq!['l', 'e', 'n']), None], true).is_none());

    // The `StrLen` manifest gate must be offered.
    assert(try_lower_param_len_spec(
        seq![Some(seq!['l', 'e', 'n']), Some(seq!['x'])], false).is_none());
}

fn main() {}

} // verus!
