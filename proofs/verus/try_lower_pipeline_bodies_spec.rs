// PROOF OF THE REAL `try_lower_pipeline_bodies` AND `sed_is_line_structured`
// sh2perl/src/transforms/text_ops.rs
//
// `try_lower_pipeline_bodies` reduces a two-stage pipeline whose stages are
// STATEMENT LISTS:
//
//   1. stage 2 must be an `exec`/`builtin` call with the
//      `[Str(name), Array(args)]` shape; otherwise it refuses (None);
//   2. `head` is tried FIRST: when `try_lower_yes_head` accepts, the result
//      is the repeat replacement with the "already ends in newline" flag
//      `true`, and stage 1 never has to yield a text source (so
//      `yes X | head -n K` works even though `extract_text_from_stage` would
//      refuse `yes` on its own);
//   3. otherwise stage 1 must yield a text source;
//   4. line-structured commands are `sort`, `uniq`, and
//      `sed` when `sed_is_line_structured(args)`; for them the source's
//      `is_literal` is forced to `true`, for every other command it is
//      passed through unchanged;
//   5. `lower_text_cmd` decides the rest; acceptance returns `(value, false)`
//      with `stmt_level` passed straight through.
//
// `sed_is_line_structured` scans the arguments: a literal `-n`, `--quiet` or
// `--silent` makes it false; a literal whose text starts with `s/` and whose
// part after the LAST `/` contains `p` makes it false; non-string arguments
// are ignored; otherwise it is true. In particular a substitution with no
// flags (`s/a/b/`) is line-structured, and `s/p/x/` is line-structured too
// because `p` is not after the last slash.
//
// Inputs: `stage2` is the already-extracted stage-2 command shape; `stage1` is
// the output of `extract_text_from_stage` (None = refused, Some(is_literal));
// `yes_head` is the verdict of `try_lower_yes_head(stage1_body, cmd_args)`;
// `lower_accepts` is the verdict of `lower_text_cmd(...)`.
//
// NOT MODELLED: the IR extraction (`exec`/`builtin` scrutinee, `[Str,
// Array]`), `extract_text_from_stage` itself, `try_lower_yes_head` itself,
// `lower_text_cmd` itself, node construction, and `stmt_level`'s effect
// inside `lower_text_cmd` (it is only proved to be forwarded unchanged).

use vstd::prelude::*;

verus! {

/// One argument of a command: a literal string, or anything else.
pub enum Arg {
    Str(Seq<char>),
    Other,
}

/// An extracted single `exec`/`builtin` call: (name, argv).
pub type Cmd = (Seq<char>, Seq<Arg>);

/// The accepted outcome: the yes-head repeat (already newline-terminated), or
/// a lowered value carrying the `is_literal` flag handed to `lower_text_cmd`.
pub enum PipelineBodyResult {
    Repeat,
    Lower(bool),
}

// ── `sed_is_line_structured` model ───────────────────────────────────

/// `s.starts_with("s/")`.
pub open spec fn starts_s_slash(s: Seq<char>) -> bool {
    s.len() >= 2 && s[0] == 's' && s[1] == '/'
}

/// The flags suffix after the last `/` contains `'p'`: there is a last
/// slash `j` (no slash after it) and a `'p'` after `j`.
pub open spec fn flags_have_p(s: Seq<char>) -> bool {
    exists|j: int|
        0 <= j < s.len() && s[j] == '/'
            && (forall|k: int| j < k < s.len() ==> s[k] != '/')
            && exists|k: int| j < k < s.len() && s[k] == 'p'
}

/// A literal argument that makes `sed_is_line_structured` return false.
pub open spec fn sed_arg_refuses(a: Arg) -> bool {
    match a {
        Arg::Str(s) => {
            s == seq!['-', 'n']
                || s == seq!['-', '-', 'q', 'u', 'i', 'e', 't']
                || s == seq!['-', '-', 's', 'i', 'l', 'e', 'n', 't']
                || (starts_s_slash(s) && flags_have_p(s))
        }
        Arg::Other => false,
    }
}

/// Does any argument make sed refuse the per-line path?
pub open spec fn sed_refuses_any(args: Seq<Arg>) -> bool {
    exists|i: int| 0 <= i < args.len() && sed_arg_refuses(args[i])
}

/// `sed_is_line_structured(args)`.
pub open spec fn sed_line_structured(args: Seq<Arg>) -> bool {
    !sed_refuses_any(args)
}

// ── command predicates and the line-structured rule ──────────────────

/// `head`.
pub open spec fn head_stage(stage2: Option<Cmd>) -> bool {
    match stage2 {
        Some(c) => c.0 == seq!['h', 'e', 'a', 'd'],
        None => false,
    }
}

/// `matches!(cmd_name, "sort" | "uniq") || (cmd_name == "sed" &&
///  sed_is_line_structured(cmd_args))`.
pub open spec fn body_line_structured(cmd: Seq<char>, args: Seq<Arg>) -> bool {
    cmd == seq!['s', 'o', 'r', 't']
        || cmd == seq!['u', 'n', 'i', 'q']
        || (cmd == seq!['s', 'e', 'd'] && sed_line_structured(args))
}

// ── the try_lower_pipeline_bodies decision ───────────────────────────

pub open spec fn try_lower_pipeline_bodies_spec(
    stage2: Option<Cmd>,
    stage1: Option<bool>,
    yes_head: bool,
    lower_accepts: bool,
) -> Option<PipelineBodyResult> {
    match stage2 {
        None => None,
        Some(c) => {
            if c.0 == seq!['h', 'e', 'a', 'd'] && yes_head {
                Some(PipelineBodyResult::Repeat)
            } else {
                match stage1 {
                    None => None,
                    Some(src_lit) => {
                        let passed = if body_line_structured(c.0, c.1) {
                            true
                        } else {
                            src_lit
                        };
                        if lower_accepts {
                            Some(PipelineBodyResult::Lower(passed))
                        } else {
                            None
                        }
                    }
                }
            }
        }
    }
}

// ── general laws ─────────────────────────────────────────────────────

/// The repeat outcome is possible only for a `head` stage with an accepted
/// yes-head replacement.
pub proof fn repeat_means_head_and_yes(
    stage2: Option<Cmd>,
    stage1: Option<bool>,
    yes_head: bool,
    lower_accepts: bool,
)
    ensures
        try_lower_pipeline_bodies_spec(stage2, stage1, yes_head, lower_accepts)
                == Some(PipelineBodyResult::Repeat)
            ==> head_stage(stage2) && yes_head,
{
}

/// The repeat branch is tried BEFORE stage 1's text extraction: `head` with
/// an accepted yes-head succeeds even when stage 1 yields no text source and
/// even when lower_text_cmd would refuse.
pub proof fn yes_head_succeeds_without_text_source(
    stage2: Option<Cmd>,
    yes_head: bool,
    lower_accepts: bool,
)
    requires
        head_stage(stage2),
        yes_head,
    ensures
        try_lower_pipeline_bodies_spec(stage2, None, yes_head, lower_accepts)
            == Some(PipelineBodyResult::Repeat),
{
}

/// Any `Lower` outcome requires a valid stage 2, a text source from stage 1
/// and an accepted `lower_text_cmd`.
pub proof fn lower_means_stage2_text_and_lower(
    stage2: Option<Cmd>,
    stage1: Option<bool>,
    yes_head: bool,
    lower_accepts: bool,
    literal: bool,
)
    ensures
        try_lower_pipeline_bodies_spec(stage2, stage1, yes_head, lower_accepts)
                == Some(PipelineBodyResult::Lower(literal))
            ==> stage2.is_some() && stage1.is_some() && lower_accepts,
{
}

/// Line-structured commands force the source literal flag to `true` before
/// calling `lower_text_cmd`.
pub proof fn line_structured_forces_literal(
    stage2: Option<Cmd>,
    stage1: Option<bool>,
    yes_head: bool,
    lower_accepts: bool,
    literal: bool,
)
    requires
        match stage2 {
            Some(c) => !(c.0 == seq!['h', 'e', 'a', 'd'] && yes_head)
                && body_line_structured(c.0, c.1),
            None => false,
        },
        stage1.is_some(),
        lower_accepts,
    ensures
        try_lower_pipeline_bodies_spec(stage2, stage1, yes_head, lower_accepts)
            == Some(PipelineBodyResult::Lower(true)),
{
}

/// Any non-line-structured command passes stage 1's literal flag through.
pub proof fn other_command_passes_literal(
    stage2: Option<Cmd>,
    stage1: Option<bool>,
    yes_head: bool,
    lower_accepts: bool,
)
    requires
        match stage2 {
            Some(c) => !(c.0 == seq!['h', 'e', 'a', 'd'] && yes_head)
                && !body_line_structured(c.0, c.1),
            None => false,
        },
        match stage1 {
            Some(lit) => true,
            None => false,
        },
        lower_accepts,
    ensures
        try_lower_pipeline_bodies_spec(stage2, stage1, yes_head, lower_accepts)
            == Some(PipelineBodyResult::Lower(
                if let Some(lit) = stage1 { lit } else { false },
            )),
{
}

/// If there is no `head` yes-head hit and anywhere on the path refuses
/// (no stage 2, no stage-1 text, or `lower_text_cmd` refuses), the pipeline
/// keeps its original command.
pub proof fn refusal_keeps_command(
    stage2: Option<Cmd>,
    stage1: Option<bool>,
    yes_head: bool,
    lower_accepts: bool,
)
    requires
        !(head_stage(stage2) && yes_head),
        stage2.is_none() || stage1.is_none() || !lower_accepts,
    ensures
        try_lower_pipeline_bodies_spec(stage2, stage1, yes_head, lower_accepts)
            .is_none(),
{
}

// ── sed laws ─────────────────────────────────────────────────────────

/// A `-n`, `--quiet` or `--silent` literal anywhere refuses the per-line
/// path, whatever surrounds it.
pub proof fn sed_neg_flag_refuses(
    args: Seq<Arg>,
    i: int,
    flag: Seq<char>,
)
    requires
        0 <= i < args.len(),
        args[i] == Arg::Str(flag),
        flag == seq!['-', 'n'] || flag == seq!['-', '-', 'q', 'u', 'i', 'e', 't']
            || flag == seq!['-', '-', 's', 'i', 'l', 'e', 'n', 't'],
    ensures
        !sed_line_structured(args),
{
    assert(sed_arg_refuses(args[i]));
    assert(sed_refuses_any(args));
}

/// An `s/.../.../p...` literal with `p` in the suffix after the last slash
/// refuses the per-line path.
pub proof fn sed_p_flag_refuses(
    args: Seq<Arg>,
    i: int,
    s: Seq<char>,
)
    requires
        0 <= i < args.len(),
        args[i] == Arg::Str(s),
        starts_s_slash(s),
        flags_have_p(s),
    ensures
        !sed_line_structured(args),
{
    assert(sed_arg_refuses(args[i]));
    assert(sed_refuses_any(args));
}

/// Non-string arguments are ignored: a list of only non-strings is
/// line-structured.
pub proof fn sed_non_strings_ignored(args: Seq<Arg>)
    requires
        forall|j: int| 0 <= j < args.len() ==> args[j] is Other,
    ensures
        sed_line_structured(args),
{
    assert forall|j: int| 0 <= j < args.len() implies !sed_arg_refuses(args[j]) by {
    };
}

// ── pins: accepted shapes ─────────────────────────────────────────────

pub proof fn accepted_pins() {
    let yes_stage: Option<Cmd> = Some((seq!['h', 'e', 'a', 'd'],
        seq![Arg::Str(seq!['-', 'n']), Arg::Str(seq!['2'])]));
    // `yes X | head -n 2` accepts with the repeat, even with no text source.
    assert(try_lower_pipeline_bodies_spec(yes_stage, None, true, false)
        == Some(PipelineBodyResult::Repeat));

    let sort_stage: Option<Cmd> = Some((seq!['s', 'o', 'r', 't'],
        Seq::empty()));
    // `sort` forces the literal flag true, even when the source is runtime.
    assert(try_lower_pipeline_bodies_spec(sort_stage, Some(false), false, true)
        == Some(PipelineBodyResult::Lower(true)));
    assert(try_lower_pipeline_bodies_spec(sort_stage, Some(true), false, true)
        == Some(PipelineBodyResult::Lower(true)));

    let uniq_stage: Option<Cmd> = Some((seq!['u', 'n', 'i', 'q'],
        Seq::empty()));
    assert(try_lower_pipeline_bodies_spec(uniq_stage, Some(false), false, true)
        == Some(PipelineBodyResult::Lower(true)));

    let sed_plain: Option<Cmd> = Some((seq!['s', 'e', 'd'],
        seq![Arg::Str(seq!['s', '/', 'a', '/', 'b', '/'])]));
    // `s/a/b/` has no flags after the last slash: line-structured.
    assert(try_lower_pipeline_bodies_spec(sed_plain, Some(false), false, true)
        == Some(PipelineBodyResult::Lower(true)));

    // `s/a/b/g` flags have no `p`: line-structured.
    let sed_g: Option<Cmd> = Some((seq!['s', 'e', 'd'],
        seq![Arg::Str(seq!['s', '/', 'a', '/', 'b', '/', 'g'])]));
    assert(try_lower_pipeline_bodies_spec(sed_g, Some(false), false, true)
        == Some(PipelineBodyResult::Lower(true)));

    // Quirk pinned: `s/p/x/` has `p` before the last slash, not in the flags,
    // so it is line-structured.
    let sed_p_in_pattern: Option<Cmd> = Some((seq!['s', 'e', 'd'],
        seq![Arg::Str(seq!['s', '/', 'p', '/', 'x', '/'])]));
    assert(try_lower_pipeline_bodies_spec(
        sed_p_in_pattern, Some(false), false, true)
        == Some(PipelineBodyResult::Lower(true)));

    let tr_stage: Option<Cmd> = Some((seq!['t', 'r'],
        seq![Arg::Str(seq!['a']), Arg::Str(seq!['b'])]));
    // `tr` is not line-structured: false passes through as false.
    assert(try_lower_pipeline_bodies_spec(tr_stage, Some(false), false, true)
        == Some(PipelineBodyResult::Lower(false)));
    // and true as true.
    assert(try_lower_pipeline_bodies_spec(tr_stage, Some(true), false, true)
        == Some(PipelineBodyResult::Lower(true)));
}

// ── pins: refusals keep the original command ──────────────────────────

pub proof fn refusal_pins() {
    let sort_stage: Option<Cmd> = Some((seq!['s', 'o', 'r', 't'],
        Seq::empty()));
    let head_stage: Option<Cmd> = Some((seq!['h', 'e', 'a', 'd'],
        seq![Arg::Str(seq!['-', 'n']), Arg::Str(seq!['2'])]));

    // No stage 2, or no stage-1 text.
    assert(try_lower_pipeline_bodies_spec(None, Some(false), true, true)
        .is_none());
    assert(try_lower_pipeline_bodies_spec(sort_stage, None, true, true)
        .is_none());

    // `head` with a refused yes-head falls through to the normal path and
    // needs a stage-1 text source.
    assert(try_lower_pipeline_bodies_spec(head_stage, None, false, true)
        .is_none());

    // `lower_text_cmd` refusal.
    assert(try_lower_pipeline_bodies_spec(sort_stage, Some(false), false, false)
        .is_none());

    // sed refusal flags are passed through as not-line-structured: with a
    // non-literal source, the literal flag stays false.
    let sed_n: Option<Cmd> = Some((seq!['s', 'e', 'd'],
        seq![Arg::Str(seq!['-', 'n']), Arg::Str(seq!['s', '/', 'a', '/', 'b', '/'])]));
    assert(try_lower_pipeline_bodies_spec(sed_n, Some(false), false, true)
        == Some(PipelineBodyResult::Lower(false)));

    let sed_quiet: Option<Cmd> = Some((seq!['s', 'e', 'd'],
        seq![Arg::Str(seq!['-', '-', 'q', 'u', 'i', 'e', 't'])]));
    assert(sed_arg_refuses(Arg::Str(seq!['-', '-', 'q', 'u', 'i', 'e', 't'])));
    assert(seq![Arg::Str(seq!['-', '-', 'q', 'u', 'i', 'e', 't'])].len() == 1);
    assert(seq![Arg::Str(seq!['-', '-', 'q', 'u', 'i', 'e', 't'])][0]
        == Arg::Str(seq!['-', '-', 'q', 'u', 'i', 'e', 't']));
    assert(sed_refuses_any(seq![Arg::Str(seq!['-', '-', 'q', 'u', 'i', 'e', 't'])]));
    assert(try_lower_pipeline_bodies_spec(sed_quiet, Some(false), false, true)
        == Some(PipelineBodyResult::Lower(false)));

    let sed_silent: Option<Cmd> = Some((seq!['s', 'e', 'd'],
        seq![Arg::Str(seq!['-', '-', 's', 'i', 'l', 'e', 'n', 't'])]));
    assert(sed_arg_refuses(Arg::Str(seq!['-', '-', 's', 'i', 'l', 'e', 'n', 't'])));
    assert(seq![Arg::Str(seq!['-', '-', 's', 'i', 'l', 'e', 'n', 't'])].len() == 1);
    assert(seq![Arg::Str(seq!['-', '-', 's', 'i', 'l', 'e', 'n', 't'])][0]
        == Arg::Str(seq!['-', '-', 's', 'i', 'l', 'e', 'n', 't']));
    assert(sed_refuses_any(seq![Arg::Str(seq!['-', '-', 's', 'i', 'l', 'e', 'n', 't'])]));
    assert(try_lower_pipeline_bodies_spec(sed_silent, Some(false), false, true)
        == Some(PipelineBodyResult::Lower(false)));

    let sp = seq!['s', '/', 'a', '/', 'b', '/', 'p'];
    assert(sp.len() == 7);
    assert(sp[5] == '/');
    assert(sp[6] == 'p');
    assert(flags_have_p(sp));
    let sp_args = seq![Arg::Str(sp)];
    assert(sp_args.len() == 1);
    assert(sp_args[0] == Arg::Str(sp));
    assert(sed_arg_refuses(sp_args[0]));
    assert(sed_refuses_any(sp_args));
    let sed_p: Option<Cmd> = Some((seq!['s', 'e', 'd'], sp_args));
    assert(try_lower_pipeline_bodies_spec(sed_p, Some(false), false, true)
        == Some(PipelineBodyResult::Lower(false)));

    let sg = seq!['s', '/', 'a', '/', 'b', '/', 'g', 'p'];
    assert(sg.len() == 8);
    assert(sg[5] == '/');
    assert(sg[7] == 'p');
    assert(flags_have_p(sg));
    let sg_args = seq![Arg::Str(sg)];
    assert(sg_args.len() == 1);
    assert(sg_args[0] == Arg::Str(sg));
    assert(sed_arg_refuses(sg_args[0]));
    assert(sed_refuses_any(sg_args));
    let sed_p_mixed: Option<Cmd> = Some((seq!['s', 'e', 'd'], sg_args));
    assert(try_lower_pipeline_bodies_spec(sed_p_mixed, Some(false), false, true)
        == Some(PipelineBodyResult::Lower(false)));

    // Non-string sed arguments are ignored, so a `-n`-masking Other does
    // not by itself refuse.
    let sed_other: Option<Cmd> = Some((seq!['s', 'e', 'd'],
        seq![Arg::Other, Arg::Str(seq!['s', '/', 'a', '/', 'b', '/'])]));
    assert(try_lower_pipeline_bodies_spec(sed_other, Some(false), false, true)
        == Some(PipelineBodyResult::Lower(true)));
}

fn main() {}

} // verus!
