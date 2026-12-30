// PROOF OF THE REAL `try_lower_grep_text_cmd`
// sh2perl/src/transforms/text_ops.rs
//
// `try_lower_grep_text_cmd` decides whether a two-stage pipeline
// `grep P F | tr/sed ARGS…` folds to a per-line `ForEachLine` block:
//
//   ForEachLine(F, if Contains(__l, P) then Output(val))
//
// where `val = lower_text_cmd(TextSource { text: __l, trailing_newline: false,
// is_literal: false }, n2, ca, true)`.
//
// Stage 1 must be exactly one `exec`/`builtin` call `grep P F` with two
// arguments, each a literal `Str` OR a single-`Lit` `Interpolate`, and the
// PATH (the second argument) must not start with `-`. Quirk pinned below:
// the PATTERN may start with `-`; only the path is checked.
//
// Stage 2 must be exactly one `exec`/`builtin` call with command name `tr`
// or `sed`; its flags/arguments are checked only by `lower_text_cmd` (passed
// as the `lower_accepts` verdict) and that call is made with `stmt_level =
// true`. `lower_text_cmd` is proved in `lower_text_cmd_spec.rs`.
//
// NOT MODELLED: the IR extraction beyond command shape and literal-or-Other
// (including the interpolation part shape), construction of the
// `ForEachLine`/`If`/`Output` nodes, `lower_text_cmd`'s own decision, and
// runtime execution.

use vstd::prelude::*;

verus! {

/// One argument of a command: a literal string, a single-`Lit` interpolate
/// (treated as a literal by the source), or anything else.
pub enum Arg {
    Str(Seq<char>),
    InterpLit(Seq<char>),
    Other,
}

/// An extracted single `exec`/`builtin` call: (shell call, name, argv).
pub type Cmd = (bool, Seq<char>, Seq<Arg>);

/// The accepted lowering shape (the result is the same ForEachLine block for
/// both `tr` and `sed`).
pub enum GrepTextResult {
    Matched,
}

// ── source primitives over `Seq<char>` ───────────────────────────────

/// `s.starts_with('-')`.
pub open spec fn starts_with_dash(s: Seq<char>) -> bool {
    s.len() >= 1 && s[0] == '-'
}

/// The source's argument scan: `IrExpr::Str(s, _)` and
/// `IrExpr::Interpolate([Lit(s)])` both produce the literal text; every
/// other argument refuses the whole stage.
pub open spec fn arg_literal(a: Arg) -> Option<Seq<char>> {
    match a {
        Arg::Str(s) => Some(s),
        Arg::InterpLit(s) => Some(s),
        Arg::Other => None,
    }
}

/// Stage 1 path/pattern extraction: `grep P F` with two literal args and a
/// non-dash path. Returns `(pattern, path)`.
pub open spec fn grep_stage(stage1: Option<Cmd>) -> Option<(Seq<char>, Seq<char>)> {
    match stage1 {
        Some(c) => {
            if c.0 && c.1 == seq!['g', 'r', 'e', 'p'] && c.2.len() == 2 {
                match arg_literal(c.2[0]) {
                    Some(pat) => match arg_literal(c.2[1]) {
                        Some(path) => {
                            if !starts_with_dash(path) {
                                Some((pat, path))
                            } else {
                                None
                            }
                        }
                        None => None,
                    },
                    None => None,
                }
            } else {
                None
            }
        }
        None => None,
    }
}

/// Stage 2 is a `tr`/`sed` call.
pub open spec fn text_stage(stage2: Option<Cmd>) -> bool {
    match stage2 {
        Some(c) => c.0 && (c.1 == seq!['t', 'r'] || c.1 == seq!['s', 'e', 'd']),
        None => false,
    }
}

// ── the try_lower_grep_text_cmd decision ─────────────────────────────

pub open spec fn try_lower_grep_text_cmd_spec(
    stage1: Option<Cmd>,
    stage2: Option<Cmd>,
    lower_accepts: bool,
) -> Option<GrepTextResult> {
    if grep_stage(stage1).is_some() && text_stage(stage2) && lower_accepts {
        Some(GrepTextResult::Matched)
    } else {
        None
    }
}

// ── general law ──────────────────────────────────────────────────────

/// The decision is exact: it lowers iff stage 1 has the `grep P F` shape,
/// stage 2 is a `tr`/`sed` call, and `lower_text_cmd` accepts its arguments.
pub proof fn decision_is_exact(
    stage1: Option<Cmd>,
    stage2: Option<Cmd>,
    lower_accepts: bool,
)
    ensures
        try_lower_grep_text_cmd_spec(stage1, stage2, lower_accepts)
            == if grep_stage(stage1).is_some()
                && text_stage(stage2)
                && lower_accepts
            {
                Some(GrepTextResult::Matched)
            } else {
                None
            },
{
}

// ── pins: accepted shapes ─────────────────────────────────────────────

pub proof fn accepted_pins() {
    let grep_file: Option<Cmd> = Some((true, seq!['g', 'r', 'e', 'p'],
        seq![Arg::Str(seq!['p', 'a', 't']), Arg::Str(seq!['f', 'i', 'l', 'e'])]));
    let grep_interp: Option<Cmd> = Some((true, seq!['g', 'r', 'e', 'p'],
        seq![Arg::InterpLit(seq!['p']), Arg::InterpLit(seq!['f'])]));
    let tr_cmd: Option<Cmd> = Some((true, seq!['t', 'r'],
        seq![Arg::Str(seq!['a']), Arg::Str(seq!['b'])]));
    let sed_cmd: Option<Cmd> = Some((true, seq!['s', 'e', 'd'],
        seq![Arg::Str(seq!['s'])]));

    // `c.0` is the "is an exec/builtin call" shape check: both shell function
    // spellings are represented by `true`.
    assert(try_lower_grep_text_cmd_spec(grep_file, tr_cmd, true)
        == Some(GrepTextResult::Matched));
    assert(try_lower_grep_text_cmd_spec(grep_file, sed_cmd, true)
        == Some(GrepTextResult::Matched));

    // Single-`Lit` interpolate arguments count as literals.
    assert(try_lower_grep_text_cmd_spec(grep_interp, tr_cmd, true)
        == Some(GrepTextResult::Matched));

    // Quirk: only the PATH is checked for a leading dash. A dash pattern is
    // accepted.
    let grep_dash_pat: Option<Cmd> = Some((true, seq!['g', 'r', 'e', 'p'],
        seq![Arg::Str(seq!['-', 'p']), Arg::Str(seq!['f'])]));
    assert(try_lower_grep_text_cmd_spec(grep_dash_pat, tr_cmd, true)
        == Some(GrepTextResult::Matched));

    // Stage 2 arguments are not inspected here: only the command name and
    // the `lower_text_cmd` verdict matter.
    let tr_empty: Option<Cmd> = Some((true, seq!['t', 'r'], Seq::empty()));
    assert(try_lower_grep_text_cmd_spec(grep_file, tr_empty, true)
        == Some(GrepTextResult::Matched));
}

// ── pins: refusals keep the original command ──────────────────────────

pub proof fn refusal_pins() {
    let grep_file: Option<Cmd> = Some((true, seq!['g', 'r', 'e', 'p'],
        seq![Arg::Str(seq!['p']), Arg::Str(seq!['f'])]));
    let tr_cmd: Option<Cmd> = Some((true, seq!['t', 'r'],
        seq![Arg::Str(seq!['a']), Arg::Str(seq!['b'])]));

    // Stage 1 shape: absent, wrong shell function, wrong name, wrong arity,
    // non-literal arg, dynamic interpolate, dash path.
    // Length facts let the solver decide the concrete name inequality.
    assert(seq!['g', 'r', 'e'].len() == 3);
    assert(seq!['g', 'r', 'e', 'p'].len() == 4);
    assert(try_lower_grep_text_cmd_spec(None, tr_cmd, true).is_none());
    assert(try_lower_grep_text_cmd_spec(
        Some((false, seq!['g', 'r', 'e', 'p'],
            seq![Arg::Str(seq!['p']), Arg::Str(seq!['f'])])), tr_cmd, true)
        .is_none());
    assert(try_lower_grep_text_cmd_spec(
        Some((true, seq!['g', 'r', 'e'],
            seq![Arg::Str(seq!['p']), Arg::Str(seq!['f'])])), tr_cmd, true)
        .is_none());
    assert(try_lower_grep_text_cmd_spec(
        Some((true, seq!['g', 'r', 'e', 'p'],
            seq![Arg::Str(seq!['p'])])), tr_cmd, true).is_none());
    assert(try_lower_grep_text_cmd_spec(
        Some((true, seq!['g', 'r', 'e', 'p'],
            seq![Arg::Str(seq!['p']), Arg::Str(seq!['f']), Arg::Str(seq!['g'])])),
        tr_cmd, true).is_none());
    assert(try_lower_grep_text_cmd_spec(
        Some((true, seq!['g', 'r', 'e', 'p'],
            seq![Arg::Other, Arg::Str(seq!['f'])])), tr_cmd, true).is_none());
    assert(try_lower_grep_text_cmd_spec(
        Some((true, seq!['g', 'r', 'e', 'p'],
            seq![Arg::Str(seq!['p']), Arg::Other])), tr_cmd, true).is_none());
    assert(try_lower_grep_text_cmd_spec(
        Some((true, seq!['g', 'r', 'e', 'p'],
            seq![Arg::Str(seq!['p']), Arg::Str(seq!['-', 'f'])])), tr_cmd, true)
        .is_none());

    // Stage 2 shape: absent, wrong shell function, wrong command name.
    assert(try_lower_grep_text_cmd_spec(grep_file, None, true).is_none());
    assert(try_lower_grep_text_cmd_spec(
        Some((true, seq!['g', 'r', 'e', 'p'],
            seq![Arg::Str(seq!['p']), Arg::Str(seq!['f'])])),
        Some((false, seq!['t', 'r'], Seq::empty())), true).is_none());
    assert(try_lower_grep_text_cmd_spec(
        grep_file, Some((true, seq!['c', 'u', 't'], Seq::empty())), true)
        .is_none());
    assert(try_lower_grep_text_cmd_spec(
        grep_file, Some((true, seq!['s', 'o', 'r', 't'], Seq::empty())), true)
        .is_none());

    // `lower_text_cmd` refuses: no lowering even with matching stages.
    assert(try_lower_grep_text_cmd_spec(grep_file, tr_cmd, false).is_none());
}

fn main() {}

} // verus!
