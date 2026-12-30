// PROOF OF THE REAL `try_lower_grep_wc`
// sh2perl/src/transforms/text_ops.rs
//
// `try_lower_grep_wc` decides whether `grep P F | wc -l` folds to a
// streaming filtered count (`streaming_line_count(F, Some(P))`).
//
// Requirements from the source:
//   - stage 2 must be exactly one `exec`/`builtin` call `wc -l` (one literal
//     argument `-l`, nothing else),
//   - stage 1 must be exactly one `exec`/`builtin` call `grep P F` with two
//     arguments, each a literal string OR a single-literal `Interpolate`,
//   - the path argument `F` must not start with `-`,
//   - the final `streaming_line_count` call refuses unless
//     `offered("ForEachLine")` (the same gate proved in
//     `try_lower_cat_pipe_spec.rs`).
//
// The model takes the extracted command shape for each stage as an input
// (`Option<Cmd>`): `None` means the stage is not a single `exec`/`builtin`
// call with `[Str(name), Array(args)]`; `Some` carries (shell call flag,
// name, argv). The shell call flag is true for either `exec` or `builtin`
// (the source treats both the same). `Arg::Str` and `Arg::InterpLit` are the
// two literal forms the source accepts; `Arg::Other` covers any non-literal
// argument.
//
// NOT MODELLED: the IR extraction beyond command shape and literal-or-Other,
// which shell function name (`exec` vs `builtin`) was used, construction of
// the `ForEachLine` block, the `offered` manifest gate itself, and runtime
// execution. The accepted result is returned as `(path, pattern)`.

use vstd::prelude::*;

verus! {

/// One argument of a command: a plain literal, a single-literal
/// `Interpolate`, or anything else.
pub enum Arg {
    Str(Seq<char>),
    InterpLit(Seq<char>),
    Other,
}

/// An extracted single `exec`/`builtin` call: (shell call, name, argv).
/// The shell call flag is true for both `exec` and `builtin`; a non-call
/// stage is represented by `None`.
pub type Cmd = (bool, Seq<char>, Seq<Arg>);

pub open spec fn starts_with_dash(s: Seq<char>) -> bool {
    s.len() >= 1 && s[0] == '-'
}

/// The source's per-argument literal extraction:
///   IrExpr::Str(s, _) => s
///   IrExpr::Interpolate(p) if p.len() == 1, Lit(s) => s
///   _ => refuse
pub open spec fn literal_arg(a: Arg) -> Option<Seq<char>> {
    match a {
        Arg::Str(s) => Some(s),
        Arg::InterpLit(s) => Some(s),
        Arg::Other => None,
    }
}

/// Stage 2 is exactly `wc -l`: one literal argv `-l`.
pub open spec fn wc_l_stage(stage2: Option<Cmd>) -> bool {
    match stage2 {
        Some(c) => {
            c.0
                && c.1 == seq!['w', 'c']
                && c.2.len() == 1
                && c.2[0] == Arg::Str(seq!['-', 'l'])
        }
        None => false,
    }
}

/// Stage 1 is `grep P F` with two literal args and a non-dash path.
/// Returns `(path, pattern)`.
pub open spec fn grep_pat_path(stage1: Option<Cmd>) -> Option<(Seq<char>, Seq<char>)> {
    match stage1 {
        Some(c) => {
            if c.0 && c.1 == seq!['g', 'r', 'e', 'p'] && c.2.len() == 2 {
                match (literal_arg(c.2[0]), literal_arg(c.2[1])) {
                    (Some(pat), Some(path)) => {
                        if !starts_with_dash(path) {
                            Some((path, pat))
                        } else {
                            None
                        }
                    }
                    _ => None,
                }
            } else {
                None
            }
        }
        None => None,
    }
}

/// The try_lower_grep_wc decision: returns `(path, pattern)` when accepted.
pub open spec fn try_lower_grep_wc_spec(
    stage1: Option<Cmd>,
    stage2: Option<Cmd>,
    offered_foreach_line: bool,
) -> Option<(Seq<char>, Seq<char>)> {
    if !wc_l_stage(stage2) {
        None
    } else {
        match grep_pat_path(stage1) {
            None => None,
            Some(pp) => {
                if offered_foreach_line {
                    Some(pp)
                } else {
                    None
                }
            }
        }
    }
}

// ── general laws ─────────────────────────────────────────────────────

/// Refusal is exactly the negation of the acceptance condition.
pub proof fn accepted_iff(
    stage1: Option<Cmd>,
    stage2: Option<Cmd>,
    offered_foreach_line: bool,
)
    ensures
        try_lower_grep_wc_spec(stage1, stage2, offered_foreach_line).is_some()
            <==> wc_l_stage(stage2)
                && grep_pat_path(stage1).is_some()
                && offered_foreach_line,
{
}

/// Anything accepted returns exactly the grep stage's `(path, pattern)`.
pub proof fn accepted_returns_grep_path_pattern(
    stage1: Option<Cmd>,
    stage2: Option<Cmd>,
    offered_foreach_line: bool,
)
    ensures
        try_lower_grep_wc_spec(stage1, stage2, offered_foreach_line).is_some()
            ==> try_lower_grep_wc_spec(stage1, stage2, offered_foreach_line)
                == grep_pat_path(stage1),
{
}

// ── pins: accepted shapes ─────────────────────────────────────────────

pub proof fn accepted_pins() {
    let grep_file: Option<Cmd> = Some((true, seq!['g', 'r', 'e', 'p'],
        seq![Arg::Str(seq!['f', 'o', 'o']), Arg::Str(seq!['f', 'i', 'l', 'e'])]));
    let wc_l: Option<Cmd> = Some((true, seq!['w', 'c'],
        seq![Arg::Str(seq!['-', 'l'])]));
    let expected = Some((seq!['f', 'i', 'l', 'e'], seq!['f', 'o', 'o']));

    // `grep foo file | wc -l`, ForEachLine offered.
    assert(try_lower_grep_wc_spec(grep_file, wc_l, true) == expected);

    // The pattern literal may be a single-literal Interpolate.
    assert(try_lower_grep_wc_spec(
        Some((true, seq!['g', 'r', 'e', 'p'],
            seq![Arg::InterpLit(seq!['f', 'o', 'o']),
                 Arg::Str(seq!['f', 'i', 'l', 'e'])])),
        wc_l, true) == expected);

    // Both args may be single-literal Interpolate forms.
    assert(try_lower_grep_wc_spec(
        Some((true, seq!['g', 'r', 'e', 'p'],
            seq![Arg::InterpLit(seq!['f', 'o', 'o']),
                 Arg::InterpLit(seq!['f', 'i', 'l', 'e'])])),
        wc_l, true) == expected);

    // A path containing a dash later in the string is not a flag.
    assert(try_lower_grep_wc_spec(
        Some((true, seq!['g', 'r', 'e', 'p'],
            seq![Arg::Str(seq!['f']), Arg::Str(seq!['.', '/', '-', 'f'])])),
        wc_l, true)
        == Some((seq!['.', '/', '-', 'f'], seq!['f'])));
}

// ── pins: refusals keep the original command ──────────────────────────

pub proof fn refusal_pins() {
    let grep_file: Option<Cmd> = Some((true, seq!['g', 'r', 'e', 'p'],
        seq![Arg::Str(seq!['f', 'o', 'o']), Arg::Str(seq!['f', 'i', 'l', 'e'])]));
    let wc_l: Option<Cmd> = Some((true, seq!['w', 'c'],
        seq![Arg::Str(seq!['-', 'l'])]));

    // ForEachLine not offered refuses even with valid stages.
    assert(try_lower_grep_wc_spec(grep_file, wc_l, false).is_none());

    // Stage 2 shape: not a call, non-shell call, wrong command, extra
    // flag, wrong flag, non-literal flag, empty argv.
    assert(try_lower_grep_wc_spec(grep_file, None, true).is_none());
    assert(try_lower_grep_wc_spec(
        grep_file, Some((false, seq!['w', 'c'],
            seq![Arg::Str(seq!['-', 'l'])])), true).is_none());
    assert(try_lower_grep_wc_spec(
        grep_file, Some((true, seq!['s', 'o', 'r', 't'],
            seq![Arg::Str(seq!['-', 'l'])])), true).is_none());
    assert(try_lower_grep_wc_spec(
        grep_file, Some((true, seq!['w', 'c'],
            seq![Arg::Str(seq!['-', 'l']), Arg::Str(seq!['-', 'w'])])),
        true).is_none());
    assert(try_lower_grep_wc_spec(
        grep_file, Some((true, seq!['w', 'c'],
            seq![Arg::Str(seq!['-', 'w'])])), true).is_none());
    assert(try_lower_grep_wc_spec(
        grep_file, Some((true, seq!['w', 'c'],
            seq![Arg::InterpLit(seq!['-', 'l'])])), true).is_none());
    assert(try_lower_grep_wc_spec(
        grep_file, Some((true, seq!['w', 'c'], Seq::empty())), true).is_none());

    // Stage 1 shape: not a call, non-shell call, wrong command, wrong arity,
    // non-literal argument, dash path.
    assert(try_lower_grep_wc_spec(None, wc_l, true).is_none());
    assert(try_lower_grep_wc_spec(
        Some((false, seq!['g', 'r', 'e', 'p'],
            seq![Arg::Str(seq!['f']), Arg::Str(seq!['f'])])),
        wc_l, true).is_none());
    assert(try_lower_grep_wc_spec(
        Some((true, seq!['c', 'a', 't'],
            seq![Arg::Str(seq!['f']), Arg::Str(seq!['f'])])),
        wc_l, true).is_none());
    assert(try_lower_grep_wc_spec(
        Some((true, seq!['g', 'r', 'e', 'p'],
            seq![Arg::Str(seq!['f'])])),
        wc_l, true).is_none());
    assert(try_lower_grep_wc_spec(
        Some((true, seq!['g', 'r', 'e', 'p'],
            seq![Arg::Str(seq!['f']), Arg::Str(seq!['f']), Arg::Str(seq!['x'])])),
        wc_l, true).is_none());
    assert(try_lower_grep_wc_spec(
        Some((true, seq!['g', 'r', 'e', 'p'],
            seq![Arg::Other, Arg::Str(seq!['f'])])),
        wc_l, true).is_none());
    assert(try_lower_grep_wc_spec(
        Some((true, seq!['g', 'r', 'e', 'p'],
            seq![Arg::Str(seq!['f']), Arg::Other])),
        wc_l, true).is_none());
    assert(try_lower_grep_wc_spec(
        Some((true, seq!['g', 'r', 'e', 'p'],
            seq![Arg::Str(seq!['f']), Arg::Str(seq!['-', 'f'])])),
        wc_l, true).is_none());
}

fn main() {}

} // verus!
