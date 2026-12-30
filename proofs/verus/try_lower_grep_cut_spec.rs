// PROOF OF THE REAL `try_lower_grep_cut`
// sh2perl/src/transforms/text_ops.rs
//
// `try_lower_grep_cut` lowers `grep P F | cut ARGS` to a streaming
// `ForEachLine(F, if Contains(l, P) then Output(FieldExtract(l, ...)))`.
//
// Stage 1 must be exactly one `exec`/`builtin` call `grep P F` with two
// arguments, each a plain `Str` or a single-part `Interpolate` whose part is
// `InterpPart::Lit`. The path `F` must not start with `-`. A pattern `P`
// starting with `-` IS accepted (pinned quirk: the source checks only
// `gs[1].starts_with('-')`).
//
// Stage 2 must be exactly one `exec`/`builtin` call `cut ARGS`, and
// `try_lower_cut(loop_var_read("__l"), ca)` must accept. Its verdict is an
// input here (`cut_accepts`); the `try_lower_cut` decision itself is proved
// in `try_lower_cut_spec.rs`.
//
// The model takes the extracted command shape for each stage as an input
// (`Option<Cmd>`): `None` means the stage is not a single `exec`/`builtin`
// call with `[Str(name), Array(args)]`; `Some` carries (shell call flag,
// name, argv). `Arg::Lit` covers a literal `Str` and a single-part `Lit`
// `Interpolate`; `Arg::Other` covers any other argument.
//
// NOT MODELLED: the IR extraction beyond command shape and literal-or-Other,
// which shell function name (`exec` vs `builtin`) was used, the construction
// of `StringContains`/`ForEachLine`/`If`/`Output` nodes, the `try_lower_cut`
// decision, and runtime execution.

use vstd::prelude::*;

verus! {

/// One argument of a command: a literal string (plain or single-part literal
/// interpolation), or anything else.
pub enum Arg {
    Lit(Seq<char>),
    Other,
}

/// An extracted single `exec`/`builtin` call: (shell call, name, argv).
pub type Cmd = (bool, Seq<char>, Seq<Arg>);

/// The accepted lowering shape.
pub enum GrepCutResult {
    Matched,
}

// ── source primitives over `Seq<char>` ───────────────────────────────

/// `s.starts_with('-')`.
pub open spec fn starts_with_dash(s: Seq<char>) -> bool {
    s.len() >= 1 && s[0] == '-'
}

/// Stage 1: `grep P F`, two literal arguments, path not starting with `-`.
pub open spec fn grep_stage(stage: Option<Cmd>) -> Option<(Seq<char>, Seq<char>)> {
    match stage {
        Some(c) => {
            if c.0 && c.1 == seq!['g', 'r', 'e', 'p'] && c.2.len() == 2 {
                match c.2[0] {
                    Arg::Lit(p) => {
                        match c.2[1] {
                            Arg::Lit(f) => {
                                if starts_with_dash(f) {
                                    None
                                } else {
                                    Some((p, f))
                                }
                            }
                            Arg::Other => None,
                        }
                    }
                    Arg::Other => None,
                }
            } else {
                None
            }
        }
        None => None,
    }
}

/// Stage 2 is a `cut` call (its arguments are checked by `try_lower_cut`).
pub open spec fn cut_stage(stage: Option<Cmd>) -> bool {
    match stage {
        Some(c) => c.0 && c.1 == seq!['c', 'u', 't'],
        None => false,
    }
}

// ── the try_lower_grep_cut decision ──────────────────────────────────

pub open spec fn try_lower_grep_cut_spec(
    stage1: Option<Cmd>,
    stage2: Option<Cmd>,
    cut_accepts: bool,
) -> Option<GrepCutResult> {
    match grep_stage(stage1) {
        None => None,
        Some(_pair) => {
            if cut_stage(stage2) && cut_accepts {
                Some(GrepCutResult::Matched)
            } else {
                None
            }
        }
    }
}

// ── general law ──────────────────────────────────────────────────────

/// The decision is exact: it lowers iff stage 1 has the `grep P F` shape,
/// stage 2 is a `cut` call, and `try_lower_cut` accepts its arguments.
pub proof fn decision_is_exact(
    stage1: Option<Cmd>,
    stage2: Option<Cmd>,
    cut_accepts: bool,
)
    ensures
        try_lower_grep_cut_spec(stage1, stage2, cut_accepts)
            == if grep_stage(stage1).is_some()
                && cut_stage(stage2)
                && cut_accepts
            {
                Some(GrepCutResult::Matched)
            } else {
                None
            },
{
}

// ── pins: accepted shapes ─────────────────────────────────────────────

pub proof fn accepted_pins() {
    let grep_file: Option<Cmd> = Some((true, seq!['g', 'r', 'e', 'p'],
        seq![Arg::Lit(seq!['f', 'o', 'o']), Arg::Lit(seq!['f', 'i', 'l', 'e']) ]));
    let cut_cmd: Option<Cmd> = Some((true, seq!['c', 'u', 't'],
        seq![Arg::Lit(seq!['-', 'd', ':', '-', 'f', '1']) ]));

    // `grep foo file | cut -d: -f1`, cut accepts.
    assert(try_lower_grep_cut_spec(grep_file, cut_cmd, true)
        == Some(GrepCutResult::Matched));

    // A pattern starting with `-` is accepted; only the path is checked.
    let grep_dash_pat: Option<Cmd> = Some((true, seq!['g', 'r', 'e', 'p'],
        seq![Arg::Lit(seq!['-', 'q']), Arg::Lit(seq!['f'])]));
    assert(try_lower_grep_cut_spec(grep_dash_pat, cut_cmd, true)
        == Some(GrepCutResult::Matched));

    // A path with a dash later in the string is accepted.
    let grep_dash_mid: Option<Cmd> = Some((true, seq!['g', 'r', 'e', 'p'],
        seq![Arg::Lit(seq!['f']), Arg::Lit(seq!['.', '/', 'a', '-', 'b'])]));
    assert(try_lower_grep_cut_spec(grep_dash_mid, cut_cmd, true)
        == Some(GrepCutResult::Matched));
}

// ── pins: refusals keep the original command ──────────────────────────

pub proof fn refusal_pins() {
    let grep_file: Option<Cmd> = Some((true, seq!['g', 'r', 'e', 'p'],
        seq![Arg::Lit(seq!['f', 'o', 'o']), Arg::Lit(seq!['f', 'i', 'l', 'e']) ]));
    let cut_cmd: Option<Cmd> = Some((true, seq!['c', 'u', 't'],
        seq![Arg::Lit(seq!['-', 'f', '1']) ]));

    // Stage 1 shape: absent, non-shell, wrong name, wrong arity,
    // non-literal argument, dash path.
    assert(try_lower_grep_cut_spec(None, cut_cmd, true).is_none());
    assert(try_lower_grep_cut_spec(
        Some((false, seq!['g', 'r', 'e', 'p'],
            seq![Arg::Lit(seq!['p']), Arg::Lit(seq!['f'])])),
        cut_cmd, true).is_none());
    assert(try_lower_grep_cut_spec(
        Some((true, seq!['c', 'u', 't'],
            seq![Arg::Lit(seq!['p']), Arg::Lit(seq!['f'])])),
        cut_cmd, true).is_none());
    assert(try_lower_grep_cut_spec(
        Some((true, seq!['g', 'r', 'e', 'p'],
            seq![Arg::Lit(seq!['p'])])),
        cut_cmd, true).is_none());
    assert(try_lower_grep_cut_spec(
        Some((true, seq!['g', 'r', 'e', 'p'],
            seq![Arg::Lit(seq!['p']), Arg::Lit(seq!['f']), Arg::Lit(seq!['x'])])),
        cut_cmd, true).is_none());
    assert(try_lower_grep_cut_spec(
        Some((true, seq!['g', 'r', 'e', 'p'],
            seq![Arg::Other, Arg::Lit(seq!['f'])])),
        cut_cmd, true).is_none());
    assert(try_lower_grep_cut_spec(
        Some((true, seq!['g', 'r', 'e', 'p'],
            seq![Arg::Lit(seq!['p']), Arg::Other])),
        cut_cmd, true).is_none());
    assert(try_lower_grep_cut_spec(
        Some((true, seq!['g', 'r', 'e', 'p'],
            seq![Arg::Lit(seq!['p']), Arg::Lit(seq!['-', 'f'])])),
        cut_cmd, true).is_none());

    // Stage 2 shape: absent, non-shell, wrong name.
    assert(try_lower_grep_cut_spec(grep_file, None, true).is_none());
    assert(try_lower_grep_cut_spec(
        grep_file,
        Some((false, seq!['c', 'u', 't'], seq![Arg::Lit(seq!['-', 'f', '1'])])),
        true).is_none());
    assert(try_lower_grep_cut_spec(
        grep_file,
        Some((true, seq!['s', 'o', 'r', 't'], seq![Arg::Lit(seq!['-', 'f'])])),
        true).is_none());

    // Stage 2 cut but `try_lower_cut` refuses.
    assert(try_lower_grep_cut_spec(grep_file, cut_cmd, false).is_none());
}

fn main() {}

} // verus!
