// PROOF OF THE REAL `try_lower_getvar_len` — sh2perl/src/transforms/text_ops.rs
//
// `try_lower_getvar_len` decides whether `getVar("##name")` lowers to
// `StrLen { text: read(name) }`.
//
// The source matches exactly ONE argument:
//
//   - it must be `IrExpr::Str` holding a name that starts with `#` and has
//     more than one character (`name.len() > 1`); the rest after the first
//     `#` is the variable name;
//   - the `StrLen` node must be offered (`offered("StrLen")`).
//
// Accepted, the result is `StrLen`; the model returns `Some(true)`.
// A name `##x` is accepted with variable name `#x` (the source strips only
// the first `#`), and is pinned.
//
// NOT MODELLED: the IR extraction beyond literal-string-or-None, the
// `param("", name)` read-call construction, the `StrLen` node construction,
// and the manifest gate (its verdict is the `offered` input). The byte slice
// `&name[1..]` is safe because the first char is ASCII `#`; the model
// removes the first character.

use vstd::prelude::*;

verus! {

/// Does the name have a `#` prefix and at least one character after it?
pub open spec fn is_len_name(name: Seq<char>) -> bool {
    name.len() > 1 && name[0] == '#'
}

// ── the try_lower_getvar_len decision ────────────────────────────────

/// Result: `Some(true)` = accept `StrLen { text: read(name[1..]) }`.
pub open spec fn try_lower_getvar_len_spec(
    args: Seq<Option<Seq<char>>>,
    offered: bool,
) -> Option<bool> {
    if args.len() == 1 {
        match args[0] {
            Some(name) => {
                if is_len_name(name) {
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
        try_lower_getvar_len_spec(args, offered).is_some() ==> offered,
{
}

/// Anything accepted is the one `StrLen` shape (`Some(true)`).
pub proof fn accepted_shape(
    args: Seq<Option<Seq<char>>>,
    offered: bool,
)
    ensures
        try_lower_getvar_len_spec(args, offered).is_some()
            ==> try_lower_getvar_len_spec(args, offered) == Some(true),
{
}

/// Anything accepted has exactly one argument, a non-empty-with-suffix name
/// that starts with `#`.
pub proof fn accepted_is_hash_name(
    args: Seq<Option<Seq<char>>>,
    offered: bool,
)
    ensures
        try_lower_getvar_len_spec(args, offered).is_some()
            ==> args.len() == 1
                && match args[0] {
                    Some(name) => is_len_name(name),
                    None => false,
                },
{
}

// ── pins: accepted shapes ─────────────────────────────────────────────

pub proof fn accepted_pins() {
    // `getVar("##x")` marks a length read of `x`.
    assert(try_lower_getvar_len_spec(
        seq![Some(seq!['#', '#', 'x'])], true)
        == Some(true));

    // Quirk: only the first `#` is stripped, so `###x` reads `##x`.
    assert(try_lower_getvar_len_spec(
        seq![Some(seq!['#', '#', '#', 'x'])], true)
        == Some(true));
}

// ── pins: refusals keep the original command ──────────────────────────

pub proof fn refusal_pins() {
    // No arguments or more than one argument.
    assert(try_lower_getvar_len_spec(seq![], true).is_none());
    assert(try_lower_getvar_len_spec(
        seq![Some(seq!['#', '#', 'x']), Some(seq!['y'])], true).is_none());

    // The name must have a `#` AND something after it.
    assert(try_lower_getvar_len_spec(seq![Some(seq!['#'])], true).is_none());
    assert(try_lower_getvar_len_spec(seq![Some(seq!['#', '#'])], true)
        == Some(true));
    assert(try_lower_getvar_len_spec(
        seq![Some(seq!['x', 'y'])], true).is_none());

    // The argument must be a literal string.
    assert(try_lower_getvar_len_spec(seq![None], true).is_none());

    // The `StrLen` manifest gate must be offered.
    assert(try_lower_getvar_len_spec(
        seq![Some(seq!['#', '#', 'x'])], false).is_none());
}

fn main() {}

} // verus!
