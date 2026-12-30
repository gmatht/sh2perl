// PROOF OF THE REAL `try_lower_grep_count`
// sh2perl/src/transforms/text_ops.rs
//
// `try_lower_grep_count` decides whether a two-stage pipeline folds to a
// streaming count. Stage 2 must be exactly one `exec`/`builtin` call
// `cat` with NO arguments. Stage 1 must be exactly one `exec`/`builtin`
// call `grep` with exactly three arguments:
//
//   [0] the literal string `-c` (NOT a single-literal Interpolate),
//   [1] the pattern: a literal string, or an Interpolate with exactly one
//       part that is a literal string (a single-literal Interpolate IS
//       accepted here),
//   [2] the path: a literal string that does not start with `-` (a
//       single-literal Interpolate is NOT accepted here).
//
// The pattern is normalized to a DoubleQuoted string node. On success the
// source calls `streaming_line_count(path, Some(pat))`, which refuses unless
// `offered("ForEachLine")`; when offered it returns the count block. The
// model takes `offered_foreach_line` as the helper's verdict.
//
// NOT MODELLED: IR extraction beyond command shape and these argument
// kinds, construction of the count block or its fresh names, the
// `offered` manifest gate itself, and runtime execution.

use vstd::prelude::*;

verus! {

/// One Interpolate part: a literal string, or any other expression part.
pub enum Part {
    Lit(Seq<char>),
    Other,
}

/// One argument of a command: a literal string, an Interpolate, or anything
/// else.
pub enum Arg {
    Str(Seq<char>),
    Interp(Seq<Part>),
    Other,
}

/// An extracted single `exec`/`builtin` call: (shell call, name, argv).
pub type Cmd = (bool, Seq<char>, Seq<Arg>);

/// The streaming count shape: (path, pattern).
pub enum GrepCountOut {
    Streaming(Seq<char>, Seq<char>),
}

pub open spec fn starts_with_dash(s: Seq<char>) -> bool {
    s.len() >= 1 && s[0] == '-'
}

/// `matches!(&ga[0], IrExpr::Str(s, _) if s.as_str() == "-c")`.
pub open spec fn is_c_flag(a: Arg) -> bool {
    match a {
        Arg::Str(s) => s == seq!['-', 'c'],
        _ => false,
    }
}

/// Pattern extraction:
///   Str(s) => Some(s),
///   Interpolate(p) if p.len() == 1 => p[0] == Lit(s) ? Some(s) : None,
///   anything else => None.
pub open spec fn pattern_of(a: Arg) -> Option<Seq<char>> {
    match a {
        Arg::Str(s) => Some(s),
        Arg::Interp(ps) => {
            if ps.len() == 1 {
                match ps[0] {
                    Part::Lit(s) => Some(s),
                    Part::Other => None,
                }
            } else {
                None
            }
        }
        Arg::Other => None,
    }
}

/// Path extraction: only a literal string NOT starting with `-`.
pub open spec fn path_of(a: Arg) -> Option<Seq<char>> {
    match a {
        Arg::Str(s) => {
            if !starts_with_dash(s) {
                Some(s)
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Stage 2 is exactly `cat` with an empty argv.
pub open spec fn cat_stage(stage2: Option<Cmd>) -> bool {
    match stage2 {
        Some(c) => c.0 && c.1 == seq!['c', 'a', 't'] && c.2.len() == 0,
        None => false,
    }
}

/// Stage 1 is `grep -c PAT PATH` with the accepted argument shapes; returns
/// the normalized (path, pattern) pair.
pub open spec fn grep_count_inputs(stage1: Option<Cmd>) -> Option<(Seq<char>, Seq<char>)> {
    match stage1 {
        None => None,
        Some(c) => {
            if c.0 && c.1 == seq!['g', 'r', 'e', 'p'] && c.2.len() == 3
                && is_c_flag(c.2[0])
            {
                match (pattern_of(c.2[1]), path_of(c.2[2])) {
                    (Some(pat), Some(path)) => Some((path, pat)),
                    _ => None,
                }
            } else {
                None
            }
        }
    }
}

// ── the try_lower_grep_count decision ────────────────────────────────

pub open spec fn try_lower_grep_count_spec(
    stage1: Option<Cmd>,
    stage2: Option<Cmd>,
    offered_foreach_line: bool,
) -> Option<GrepCountOut> {
    if !cat_stage(stage2) {
        None
    } else {
        match grep_count_inputs(stage1) {
            None => None,
            Some(x) => {
                if offered_foreach_line {
                    Some(GrepCountOut::Streaming(x.0, x.1))
                } else {
                    None
                }
            }
        }
    }
}

// ── general laws ─────────────────────────────────────────────────────

/// Acceptance is exactly "bare `cat` stage 2, accepted grep inputs, and
/// `ForEachLine` offered".
pub proof fn accepted_iff(
    stage1: Option<Cmd>,
    stage2: Option<Cmd>,
    offered_foreach_line: bool,
)
    ensures
        try_lower_grep_count_spec(stage1, stage2, offered_foreach_line).is_some()
            <==> cat_stage(stage2)
                && grep_count_inputs(stage1).is_some()
                && offered_foreach_line,
{
}

/// An accepted result carries exactly the extracted (path, pattern) pair.
pub proof fn accepted_pair_is_extracted(
    stage1: Option<Cmd>,
    stage2: Option<Cmd>,
    offered_foreach_line: bool,
)
    ensures
        match try_lower_grep_count_spec(stage1, stage2, offered_foreach_line) {
            Some(GrepCountOut::Streaming(path, pat)) => {
                grep_count_inputs(stage1) == Some((path, pat))
            }
            None => true,
        },
{
}

// ── pins: accepted shapes ─────────────────────────────────────────────

pub proof fn accepted_pins() {
    let grep_file: Option<Cmd> = Some((true, seq!['g', 'r', 'e', 'p'],
        seq![Arg::Str(seq!['-', 'c']), Arg::Str(seq!['f', 'o', 'o']),
             Arg::Str(seq!['f', 'i', 'l', 'e'])]));
    let cat_bare: Option<Cmd> = Some((true, seq!['c', 'a', 't'], Seq::empty()));

    // Literal pattern and path, ForEachLine offered.
    assert(try_lower_grep_count_spec(grep_file, cat_bare, true)
        == Some(GrepCountOut::Streaming(
            seq!['f', 'i', 'l', 'e'], seq!['f', 'o', 'o'])));

    // Single-literal Interpolate pattern is accepted.
    let grep_interp: Option<Cmd> = Some((true, seq!['g', 'r', 'e', 'p'],
        seq![Arg::Str(seq!['-', 'c']),
             Arg::Interp(seq![Part::Lit(seq!['f', 'o', 'o'])]),
             Arg::Str(seq!['f', 'i', 'l', 'e'])]));
    assert(try_lower_grep_count_spec(grep_interp, cat_bare, true)
        == Some(GrepCountOut::Streaming(
            seq!['f', 'i', 'l', 'e'], seq!['f', 'o', 'o'])));

    // Path `./-f` does not start with `-`.
    let grep_dotslash: Option<Cmd> = Some((true, seq!['g', 'r', 'e', 'p'],
        seq![Arg::Str(seq!['-', 'c']), Arg::Str(seq!['f']),
             Arg::Str(seq!['.', '/', '-', 'f'])]));
    assert(try_lower_grep_count_spec(grep_dotslash, cat_bare, true).is_some());
}

// ── pins: refusals keep the original command ──────────────────────────

pub proof fn refusal_pins() {
    let grep_file: Option<Cmd> = Some((true, seq!['g', 'r', 'e', 'p'],
        seq![Arg::Str(seq!['-', 'c']), Arg::Str(seq!['f', 'o', 'o']),
             Arg::Str(seq!['f', 'i', 'l', 'e'])]));
    let cat_bare: Option<Cmd> = Some((true, seq!['c', 'a', 't'], Seq::empty()));

    // ForEachLine not offered refuses.
    assert(try_lower_grep_count_spec(grep_file, cat_bare, false).is_none());

    // Stage 2 must be bare `cat`; args, other names, absent, or non-shell
    // spelling refuse.
    assert(try_lower_grep_count_spec(
        grep_file,
        Some((true, seq!['c', 'a', 't'], seq![Arg::Str(seq!['f'])])),
        true).is_none());
    assert(try_lower_grep_count_spec(
        grep_file, Some((true, seq!['s', 'o', 'r', 't'], Seq::empty())),
        true).is_none());
    assert(try_lower_grep_count_spec(grep_file, None, true).is_none());
    assert(try_lower_grep_count_spec(
        grep_file, Some((false, seq!['c', 'a', 't'], Seq::empty())),
        true).is_none());

    // Stage 1 shape: not a call, non-shell, wrong name, wrong arity.
    assert(try_lower_grep_count_spec(None, cat_bare, true).is_none());
    assert(try_lower_grep_count_spec(
        Some((false, seq!['g', 'r', 'e', 'p'],
            seq![Arg::Str(seq!['-', 'c']), Arg::Str(seq!['f']),
                 Arg::Str(seq!['x'])])), cat_bare, true).is_none());
    assert(try_lower_grep_count_spec(
        Some((true, seq!['g', 'r', 'e', 'x'],
            seq![Arg::Str(seq!['-', 'c']), Arg::Str(seq!['f']),
                 Arg::Str(seq!['x'])])), cat_bare, true).is_none());
    assert(try_lower_grep_count_spec(
        Some((true, seq!['g', 'r', 'e', 'p'],
            seq![Arg::Str(seq!['-', 'c']), Arg::Str(seq!['f'])])),
        cat_bare, true).is_none());
    assert(try_lower_grep_count_spec(
        Some((true, seq!['g', 'r', 'e', 'p'],
            seq![Arg::Str(seq!['-', 'c']), Arg::Str(seq!['f']),
                 Arg::Str(seq!['x']), Arg::Str(seq!['y'])])),
        cat_bare, true).is_none());

    // Flag must be a literal `-c`; another flag or an Interpolate refuses.
    assert(try_lower_grep_count_spec(
        Some((true, seq!['g', 'r', 'e', 'p'],
            seq![Arg::Str(seq!['-', 'n']), Arg::Str(seq!['f']),
                 Arg::Str(seq!['x'])])), cat_bare, true).is_none());
    assert(try_lower_grep_count_spec(
        Some((true, seq!['g', 'r', 'e', 'p'],
            seq![Arg::Interp(seq![Part::Lit(seq!['-', 'c'])]),
                 Arg::Str(seq!['f']), Arg::Str(seq!['x'])])),
        cat_bare, true).is_none());

    // Pattern shapes: multi-part or non-literal Interpolate, and Other.
    assert(try_lower_grep_count_spec(
        Some((true, seq!['g', 'r', 'e', 'p'],
            seq![Arg::Str(seq!['-', 'c']),
                 Arg::Interp(seq![Part::Lit(seq!['f']), Part::Other]),
                 Arg::Str(seq!['x'])])), cat_bare, true).is_none());
    assert(try_lower_grep_count_spec(
        Some((true, seq!['g', 'r', 'e', 'p'],
            seq![Arg::Str(seq!['-', 'c']),
                 Arg::Interp(seq![Part::Other]), Arg::Str(seq!['x'])])),
        cat_bare, true).is_none());
    assert(try_lower_grep_count_spec(
        Some((true, seq!['g', 'r', 'e', 'p'],
            seq![Arg::Str(seq!['-', 'c']), Arg::Other, Arg::Str(seq!['x'])])),
        cat_bare, true).is_none());

    // Path shapes: dash-prefixed, Interpolate (even single literal), Other.
    assert(try_lower_grep_count_spec(
        Some((true, seq!['g', 'r', 'e', 'p'],
            seq![Arg::Str(seq!['-', 'c']), Arg::Str(seq!['f']),
                 Arg::Str(seq!['-', 'x'])])), cat_bare, true).is_none());
    assert(try_lower_grep_count_spec(
        Some((true, seq!['g', 'r', 'e', 'p'],
            seq![Arg::Str(seq!['-', 'c']), Arg::Str(seq!['f']),
                 Arg::Interp(seq![Part::Lit(seq!['x'])])])),
        cat_bare, true).is_none());
    assert(try_lower_grep_count_spec(
        Some((true, seq!['g', 'r', 'e', 'p'],
            seq![Arg::Str(seq!['-', 'c']), Arg::Str(seq!['f']), Arg::Other])),
        cat_bare, true).is_none());
}

fn main() {}

} // verus!
