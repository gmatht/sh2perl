// PROOF OF THE REAL `try_lower_cat_pipe` AND `streaming_line_count`
// sh2perl/src/transforms/text_ops.rs
//
// `try_lower_cat_pipe` decides whether a two-stage pipeline folds to a
// streaming `ForEachLine` form. Stage 1 must be exactly one `exec`/`builtin`
// call `cat F` where `F` is a single literal string that does not start with
// `-` (a single-literal `Interpolate` is NOT accepted here, unlike the grep
// idioms). Then:
//
//   - stage 2 `wc -l` (exactly one literal argument `-l`) calls
//     `streaming_line_count(path, None)`. That helper refuses unless
//     `offered("ForEachLine")`; when offered it returns the count block.
//   - otherwise stage 2 `cut ARGS` calls
//     `try_lower_cut(loop_var_read("__l"), ca)`; when `try_lower_cut` accepts
//     (its own `offered("FieldExtract")` gate included), the source returns
//     the per-line `ForEachLine` output directly. Quirk/asymmetry pinned
//     below: this branch does NOT check `offered("ForEachLine")` itself.
//
// The model takes the extracted command shape for each stage as an input
// (`Option<Cmd>`): `None` means the stage is not a single `exec`/`builtin`
// call with `[Str(name), Array(args)]`; `Some` carries (shell call flag,
// name, argv). `Arg::Other` covers any non-literal argument, including a
// single-literal `Interpolate`. `offered_foreach_line` is the verdict of
// `offered("ForEachLine")`; `cut_accepts` is the verdict of
// `try_lower_cut(loop_var_read("__l"), ca)` (proved in
// `try_lower_cut_spec.rs`).
//
// NOT MODELLED: the IR extraction beyond command shape and literal-or-Other,
// which shell function name (`exec` vs `builtin`) was used, the construction
// of `ForEachLine`/`Block` nodes, the `offered` manifest gate itself, the
// `try_lower_cut` decision, and runtime execution.

use vstd::prelude::*;

verus! {

/// One argument of a command: a literal string, or anything else.
pub enum Arg {
    Str(Seq<char>),
    Other,
}

/// An extracted single `exec`/`builtin` call: (shell call, name, argv).
pub type Cmd = (bool, Seq<char>, Seq<Arg>);

/// The accepted lowering shape.
pub enum CatPipeResult {
    Wc,
    Cut,
}

// ── source primitives over `Seq<char>` ───────────────────────────────

/// `s.starts_with('-')`.
pub open spec fn starts_with_dash(s: Seq<char>) -> bool {
    s.len() >= 1 && s[0] == '-'
}

/// Stage 1 path extraction: `cat F` with one non-dash literal `Str`.
pub open spec fn cat_path(stage1: Option<Cmd>) -> Option<Seq<char>> {
    match stage1 {
        Some(c) => {
            if c.0 && c.1 == seq!['c', 'a', 't'] && c.2.len() == 1 {
                match c.2[0] {
                    Arg::Str(s) => {
                        if !starts_with_dash(s) {
                            Some(s)
                        } else {
                            None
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

/// Stage 2 is exactly `wc -l`: one literal argv `-l`.
pub open spec fn wc_l_stage(stage2: Option<Cmd>) -> bool {
    match stage2 {
        Some(c) => {
            c.0 && c.1 == seq!['w', 'c']
                && c.2.len() == 1
                && c.2[0] == Arg::Str(seq!['-', 'l'])
        }
        None => false,
    }
}

/// Stage 2 is a `cut` call (its arguments are checked by `try_lower_cut`).
pub open spec fn cut_stage(stage2: Option<Cmd>) -> bool {
    match stage2 {
        Some(c) => c.0 && c.1 == seq!['c', 'u', 't'],
        None => false,
    }
}

// ── the try_lower_cat_pipe decision ──────────────────────────────────

pub open spec fn try_lower_cat_pipe_spec(
    stage1: Option<Cmd>,
    stage2: Option<Cmd>,
    offered_foreach_line: bool,
    cut_accepts: bool,
) -> Option<CatPipeResult> {
    match cat_path(stage1) {
        None => None,
        Some(_path) => {
            if wc_l_stage(stage2) {
                if offered_foreach_line {
                    Some(CatPipeResult::Wc)
                } else {
                    None
                }
            } else if cut_stage(stage2) {
                if cut_accepts {
                    Some(CatPipeResult::Cut)
                } else {
                    None
                }
            } else {
                None
            }
        }
    }
}

// ── general laws ─────────────────────────────────────────────────────

/// Anything accepted has the required `cat F` stage-1 path shape.
pub proof fn accepted_means_cat_path(
    stage1: Option<Cmd>,
    stage2: Option<Cmd>,
    offered_foreach_line: bool,
    cut_accepts: bool,
)
    ensures
        try_lower_cat_pipe_spec(stage1, stage2, offered_foreach_line, cut_accepts)
            .is_some()
            ==> cat_path(stage1).is_some(),
{
}

/// Anything accepted is one of the two streaming shapes.
pub proof fn accepted_shape(
    stage1: Option<Cmd>,
    stage2: Option<Cmd>,
    offered_foreach_line: bool,
    cut_accepts: bool,
)
    ensures
        try_lower_cat_pipe_spec(stage1, stage2, offered_foreach_line, cut_accepts)
                == Some(CatPipeResult::Wc)
            || try_lower_cat_pipe_spec(stage1, stage2, offered_foreach_line, cut_accepts)
                == Some(CatPipeResult::Cut)
            || try_lower_cat_pipe_spec(stage1, stage2, offered_foreach_line, cut_accepts)
                .is_none(),
{
}

/// The `wc -l` branch is accepted only when `ForEachLine` is offered.
pub proof fn accepted_wc_needs_offered(
    stage1: Option<Cmd>,
    stage2: Option<Cmd>,
    offered_foreach_line: bool,
    cut_accepts: bool,
)
    ensures
        try_lower_cat_pipe_spec(stage1, stage2, offered_foreach_line, cut_accepts)
                == Some(CatPipeResult::Wc)
            ==> offered_foreach_line && wc_l_stage(stage2),
{
}

/// The `cut` branch is accepted only when `try_lower_cut` accepts.
pub proof fn accepted_cut_needs_cut(
    stage1: Option<Cmd>,
    stage2: Option<Cmd>,
    offered_foreach_line: bool,
    cut_accepts: bool,
)
    ensures
        try_lower_cat_pipe_spec(stage1, stage2, offered_foreach_line, cut_accepts)
                == Some(CatPipeResult::Cut)
            ==> cut_accepts && cut_stage(stage2),
{
}

/// The `cut` branch does not require `offered("ForEachLine")`: accepted
/// whenever `cat F` and `cut` with `try_lower_cut` acceptance hold.
pub proof fn cut_needs_no_offered(
    stage1: Option<Cmd>,
    stage2: Option<Cmd>,
    cut_accepts: bool,
)
    requires
        cat_path(stage1).is_some(),
        cut_stage(stage2),
        cut_accepts,
    ensures
        try_lower_cat_pipe_spec(stage1, stage2, false, cut_accepts)
            == Some(CatPipeResult::Cut),
{
}

/// A stage 1 without the `cat F` path shape refuses.
pub proof fn no_cat_path_refuses(
    stage1: Option<Cmd>,
    stage2: Option<Cmd>,
    offered_foreach_line: bool,
    cut_accepts: bool,
)
    requires
        cat_path(stage1).is_none(),
    ensures
        try_lower_cat_pipe_spec(stage1, stage2, offered_foreach_line, cut_accepts)
            .is_none(),
{
}

// ── pins: accepted shapes ─────────────────────────────────────────────

pub proof fn accepted_pins() {
    let cat_file: Option<Cmd> = Some((true, seq!['c', 'a', 't'],
        seq![Arg::Str(seq!['f', 'i', 'l', 'e'])]));
    let cat_dotslash: Option<Cmd> = Some((true, seq!['c', 'a', 't'],
        seq![Arg::Str(seq!['.', '/', '-', 'f'])]));

    // `cat file | wc -l`, ForEachLine offered.
    let wc_l: Option<Cmd> = Some((true, seq!['w', 'c'],
        seq![Arg::Str(seq!['-', 'l'])]));
    assert(try_lower_cat_pipe_spec(cat_file, wc_l, true, false)
        == Some(CatPipeResult::Wc));

    // `cat ./ -f` (does not start with `-`) is a valid source path.
    assert(try_lower_cat_pipe_spec(cat_dotslash, wc_l, true, false)
        == Some(CatPipeResult::Wc));

    // `cat file | cut -f1`, try_lower_cut accepts. Asymmetry: succeeds even
    // with ForEachLine NOT offered (the cut branch never checks it).
    let cut_cmd: Option<Cmd> = Some((true, seq!['c', 'u', 't'],
        seq![Arg::Str(seq!['-', 'f', '1'])]));
    assert(try_lower_cat_pipe_spec(cat_file, cut_cmd, false, true)
        == Some(CatPipeResult::Cut));
    assert(try_lower_cat_pipe_spec(cat_file, cut_cmd, true, true)
        == Some(CatPipeResult::Cut));
}

// ── pins: refusals keep the original command ──────────────────────────

pub proof fn refusal_pins() {
    let cat_file: Option<Cmd> = Some((true, seq!['c', 'a', 't'],
        seq![Arg::Str(seq!['f', 'i', 'l', 'e'])]));
    let wc_l: Option<Cmd> = Some((true, seq!['w', 'c'],
        seq![Arg::Str(seq!['-', 'l'])]));
    let cut_cmd: Option<Cmd> = Some((true, seq!['c', 'u', 't'],
        seq![Arg::Str(seq!['-', 'f', '1'])]));

    // Stage 1 shape: not a recognized call, wrong shell function, wrong
    // command name, wrong arity, dash path, non-literal/interpolate path.
    assert(try_lower_cat_pipe_spec(None, wc_l, true, true).is_none());
    assert(try_lower_cat_pipe_spec(
        Some((false, seq!['c', 'a', 't'],
            seq![Arg::Str(seq!['f'])])), wc_l, true, true).is_none());
    assert(try_lower_cat_pipe_spec(
        Some((true, seq!['c', 'a', 'p'],
            seq![Arg::Str(seq!['f'])])), wc_l, true, true).is_none());
    assert(try_lower_cat_pipe_spec(
        Some((true, seq!['c', 'a', 't'], Seq::empty())), wc_l, true, true)
        .is_none());
    assert(try_lower_cat_pipe_spec(
        Some((true, seq!['c', 'a', 't'],
            seq![Arg::Str(seq!['f']), Arg::Str(seq!['g'])])), wc_l, true, true)
        .is_none());
    assert(try_lower_cat_pipe_spec(
        Some((true, seq!['c', 'a', 't'],
            seq![Arg::Str(seq!['-', 'f'])])), wc_l, true, true).is_none());
    assert(try_lower_cat_pipe_spec(
        Some((true, seq!['c', 'a', 't'], seq![Arg::Other])), wc_l, true, true)
        .is_none());

    // Stage 2 `wc -l` unoffered ForEachLine refuses.
    assert(try_lower_cat_pipe_spec(cat_file, wc_l, false, true).is_none());

    // Stage 2 wc with extra flags, wrong flag, extra argv, or wrong name.
    assert(try_lower_cat_pipe_spec(
        cat_file,
        Some((true, seq!['w', 'c'],
            seq![Arg::Str(seq!['-', 'l']), Arg::Str(seq!['-', 'w'])])),
        true, true).is_none());
    assert(try_lower_cat_pipe_spec(
        cat_file,
        Some((true, seq!['w', 'c'], seq![Arg::Str(seq!['-', 'w'])])),
        true, true).is_none());
    assert(try_lower_cat_pipe_spec(
        cat_file,
        Some((true, seq!['w', 'c'],
            seq![Arg::Str(seq!['-', 'l']), Arg::Other])),
        true, true).is_none());

    // Stage 2 `cut` refused by try_lower_cut.
    assert(try_lower_cat_pipe_spec(cat_file, cut_cmd, true, false).is_none());

    // Stage 2 absent, non-shell, or some other command.
    assert(try_lower_cat_pipe_spec(cat_file, None, true, true).is_none());
    assert(try_lower_cat_pipe_spec(
        cat_file, Some((false, seq!['w', 'c'],
            seq![Arg::Str(seq!['-', 'l'])])), true, true).is_none());
    assert(try_lower_cat_pipe_spec(
        cat_file, Some((true, seq!['s', 'o', 'r', 't'], Seq::empty())),
        true, true).is_none());
}

fn main() {}

} // verus!
