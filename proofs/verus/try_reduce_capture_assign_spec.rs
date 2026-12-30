// PROOF OF THE REAL `try_reduce_capture_assign`
// sh2perl/src/transforms/text_ops.rs
//
// `try_reduce_capture_assign` rewrites an assignment whose RHS is a
// command capture (`x=$(...)`) of a small set of static shapes. It has four
// rewrite arms, tried in this order before the generic pipeline arm:
//
//   1. BARE FIND: `x=$(find ARGS)` with `parse_find_args` accepting. Emits
//      the `WalkDir` accumulator block (and `NewlineStrip` on the captured
//      value). The `walk_dir_count` trailing-Output check is not this arm.
//   2. HERE-DOC / HERE-STRING: `x=$(CMD <<< text)` or `<<EOF` where the
//      pipeline has one exec/builtin stage and fd 0 carries a here-doc or
//      here-string. `here_is_herestring` is recorded but NEVER checked, so
//      both modes are accepted (comment says only a here-string's text is
//      literal bytes; the code accepts a heredoc too). The command lowers
//      through `try_lower_command`; the result is `Assign` + status 0.
//   3. FIND | WC -L: generic two-stage `find ARGS | wc -l` when
//      `parse_find_args` accepts, emits `walk_dir_count` with the trailing
//      Output swapped for the assignment. If `walk_dir_count` does not end
//      in an `Output`, the source returns `None` immediately.
//   4. TEXT PIPELINE: two stages where stage 0 is a literal text source
//      (`extract_text_from_stage`), stage 1 is an exec/builtin call whose
//      name is in `STATUS0 = [cut, tr, head, tail, wc, xargs, sed]`, and
//      `lower_text_cmd(text, name, args, true)` accepts. Result is `Assign`
//      + `SetChildError(0)`.
//
// The model classifies the statement into one disjoint `Shape` and takes
// the verdict of each helper decision as an input. Every helper is modelled
// elsewhere or is a shape predicate; this proof is about the ARM ORDER,
// the guards, the exact STATUS0 allowlist, and the SHAKE of the four arms.
//
// NOT MODELLED: IR node construction details, `SH2C_DEBUG` printing,
// `targets[0]` indexing (an existing target is assumed), the contents of
// `parse_find_args`, `walk_dir_count`, `extract_text_from_stage`,
// `try_lower_command`, `lower_text_cmd`, and runtime execution.

use vstd::prelude::*;

verus! {

/// The statement shape as seen by the four arms (disjoint).
pub enum Shape {
    /// `x=$(find ARGS)` bare single-stage capture (arm 1).
    BareFind,
    /// `x=$(CMD <<< text)` / `<<EOF` single exec stage on fd 0 (arm 2).
    Herestring,
    /// Generic two-stage `find ... | wc -l` (arm 3).
    FindWc,
    /// Generic two-stage text source followed by a STATUS0 command (arm 4).
    TextPipeline,
    /// Anything else (refuses).
    Other,
}

/// The accepted lowering arm.
pub enum ReduceResult {
    BareFind,
    Herestring,
    FindWc,
    TextPipeline,
}

/// Helper verdicts and the stage-1 command name.
pub struct Inputs {
    pub shape: Shape,
    /// `parse_find_args(fa)` returned `Some`.
    pub parse_find: bool,
    /// `walk_dir_count(...)` returned a block whose last statement is an
    /// `Output` (the arm 3 swap).
    pub walk_dir_ok: bool,
    /// `try_lower_command(text, cmd, args)` returned `Some` (arm 2).
    pub command_lower: bool,
    /// `extract_text_from_stage(stage0)` returned `Some` (arm 4).
    pub extract_text: bool,
    /// Stage 1 was exactly one exec/builtin `[Str(name), Array(args)]`.
    pub stage1_shape: bool,
    /// Stage-1 command name (checked against `STATUS0`).
    pub stage1_name: Seq<char>,
    /// `lower_text_cmd(text, name, args, true)` returned `Some` (arm 4).
    pub text_lower: bool,
}

/// The exact seven-name allowlist in `const STATUS0`.
pub open spec fn status0_name(s: Seq<char>) -> bool {
    s == seq!['c', 'u', 't']
        || s == seq!['t', 'r']
        || s == seq!['h', 'e', 'a', 'd']
        || s == seq!['t', 'a', 'i', 'l']
        || s == seq!['w', 'c']
        || s == seq!['x', 'a', 'r', 'g', 's']
        || s == seq!['s', 'e', 'd']
}

/// The real `try_reduce_capture_assign` decision, arm order included.
pub open spec fn try_reduce_capture_assign_spec(i: Inputs) -> Option<ReduceResult> {
    match i.shape {
        Shape::BareFind => {
            if i.parse_find {
                Some(ReduceResult::BareFind)
            } else {
                None
            }
        }
        Shape::Herestring => {
            if i.command_lower {
                Some(ReduceResult::Herestring)
            } else {
                None
            }
        }
        Shape::FindWc => {
            if i.parse_find && i.walk_dir_ok {
                Some(ReduceResult::FindWc)
            } else {
                None
            }
        }
        Shape::TextPipeline => {
            if i.extract_text && i.stage1_shape && status0_name(i.stage1_name)
                && i.text_lower
            {
                Some(ReduceResult::TextPipeline)
            } else {
                None
            }
        }
        Shape::Other => None,
    }
}

// ── general laws ─────────────────────────────────────────────────────

/// Anything accepted has one of the four modelled shapes, never `Other`.
pub proof fn accepted_means_known_shape(i: Inputs)
    ensures
        try_reduce_capture_assign_spec(i).is_some()
            ==> i.shape != Shape::Other,
{
}

/// The bare-find arm needs only the parse (it builds its own block).
pub proof fn accepted_bare_find_means(i: Inputs)
    ensures
        try_reduce_capture_assign_spec(i) == Some(ReduceResult::BareFind)
            ==> i.shape == Shape::BareFind && i.parse_find,
{
}

/// The here-doc/here-string arm needs the command lowering.
pub proof fn accepted_herestring_means(i: Inputs)
    ensures
        try_reduce_capture_assign_spec(i) == Some(ReduceResult::Herestring)
            ==> i.shape == Shape::Herestring && i.command_lower,
{
}

/// The find|wc arm needs both the parse and the walk-dir block output.
pub proof fn accepted_find_wc_means(i: Inputs)
    ensures
        try_reduce_capture_assign_spec(i) == Some(ReduceResult::FindWc)
            ==> i.shape == Shape::FindWc && i.parse_find && i.walk_dir_ok,
{
}

/// The text pipeline arm needs extraction, stage shape, an allowlisted
/// command name, and `lower_text_cmd` acceptance.
pub proof fn accepted_text_pipeline_means(i: Inputs)
    ensures
        try_reduce_capture_assign_spec(i) == Some(ReduceResult::TextPipeline)
            ==> i.shape == Shape::TextPipeline
                && i.extract_text && i.stage1_shape
                && status0_name(i.stage1_name) && i.text_lower,
{
}

/// A failed guard in the matching arm refuses.
pub proof fn bare_find_guard_fail_refuses(i: Inputs)
    requires
        i.shape == Shape::BareFind,
        !i.parse_find,
    ensures
        try_reduce_capture_assign_spec(i).is_none(),
{
}

pub proof fn herestring_guard_fail_refuses(i: Inputs)
    requires
        i.shape == Shape::Herestring,
        !i.command_lower,
    ensures
        try_reduce_capture_assign_spec(i).is_none(),
{
}

pub proof fn find_wc_guard_fail_refuses(i: Inputs)
    requires
        i.shape == Shape::FindWc,
        !(i.parse_find && i.walk_dir_ok),
    ensures
        try_reduce_capture_assign_spec(i).is_none(),
{
}

pub proof fn text_pipeline_guard_fail_refuses(i: Inputs)
    requires
        i.shape == Shape::TextPipeline,
        !(i.extract_text && i.stage1_shape && status0_name(i.stage1_name)
            && i.text_lower),
    ensures
        try_reduce_capture_assign_spec(i).is_none(),
{
}

// ── pins: accepted ───────────────────────────────────────────────────

pub proof fn accepted_pins() {
    let base = Inputs {
        shape: Shape::BareFind,
        parse_find: true,
        walk_dir_ok: false,
        command_lower: false,
        extract_text: false,
        stage1_shape: false,
        stage1_name: Seq::empty(),
        text_lower: false,
    };

    // Arm 1: `x=$(find . -name '*.rs')` needs only the parse; the walk-dir
    // swap flag belongs to arm 3.
    assert(try_reduce_capture_assign_spec(base)
        == Some(ReduceResult::BareFind));

    // Arm 2: here-string shape, command lowers.
    let here = Inputs { shape: Shape::Herestring, command_lower: true, ..base };
    assert(try_reduce_capture_assign_spec(here)
        == Some(ReduceResult::Herestring));

    // Arm 3: `find . | wc -l`, parse and walk block both accept.
    let fwc = Inputs { shape: Shape::FindWc, parse_find: true, walk_dir_ok: true, ..base };
    assert(try_reduce_capture_assign_spec(fwc)
        == Some(ReduceResult::FindWc));

    // Arm 4: echo text piped to each STATUS0 name accepts.
    let tp = Inputs {
        shape: Shape::TextPipeline,
        extract_text: true,
        stage1_shape: true,
        stage1_name: seq!['c', 'u', 't'],
        text_lower: true,
        ..base
    };
    assert(try_reduce_capture_assign_spec(tp)
        == Some(ReduceResult::TextPipeline));

    let names: Seq<Seq<char>> = seq![
        seq!['c', 'u', 't'],
        seq!['t', 'r'],
        seq!['h', 'e', 'a', 'd'],
        seq!['t', 'a', 'i', 'l'],
        seq!['w', 'c'],
        seq!['x', 'a', 'r', 'g', 's'],
        seq!['s', 'e', 'd'],
    ];
    assert forall|k: int| 0 <= k < names.len() implies status0_name(names[k]) by {
        assert(names[k] == names[0] || names[k] == names[1]
            || names[k] == names[2] || names[k] == names[3]
            || names[k] == names[4] || names[k] == names[5]
            || names[k] == names[6]);
    };
}

// ── pins: refusals keep the original command ─────────────────────────

pub proof fn refusal_pins() {
    let base = Inputs {
        shape: Shape::Other,
        parse_find: false,
        walk_dir_ok: false,
        command_lower: false,
        extract_text: false,
        stage1_shape: false,
        stage1_name: Seq::empty(),
        text_lower: false,
    };

    // Other shape refuses even with every helper verdict true.
    let all_true = Inputs {
        parse_find: true,
        walk_dir_ok: true,
        command_lower: true,
        extract_text: true,
        stage1_shape: true,
        stage1_name: seq!['c', 'u', 't'],
        text_lower: true,
        ..base
    };
    assert(try_reduce_capture_assign_spec(all_true).is_none());

    // Arm 1 refuses when parse_find fails.
    let bf = Inputs { shape: Shape::BareFind, parse_find: true, ..base };
    assert(try_reduce_capture_assign_spec(
        Inputs { parse_find: false, ..bf }).is_none());

    // Arm 2 refuses when try_lower_command fails.
    let here = Inputs { shape: Shape::Herestring, command_lower: true, ..base };
    assert(try_reduce_capture_assign_spec(
        Inputs { command_lower: false, ..here }).is_none());

    // Arm 3 refuses when parse_find or walk_dir fails.
    let fwc = Inputs { shape: Shape::FindWc, parse_find: true, walk_dir_ok: true, ..base };
    assert(try_reduce_capture_assign_spec(
        Inputs { parse_find: false, ..fwc }).is_none());
    assert(try_reduce_capture_assign_spec(
        Inputs { walk_dir_ok: false, ..fwc }).is_none());

    // Arm 4 refuses if any of the four guards fails.
    let tp = Inputs {
        shape: Shape::TextPipeline,
        extract_text: true,
        stage1_shape: true,
        stage1_name: seq!['c', 'u', 't'],
        text_lower: true,
        ..base
    };
    assert(try_reduce_capture_assign_spec(
        Inputs { extract_text: false, ..tp }).is_none());
    assert(try_reduce_capture_assign_spec(
        Inputs { stage1_shape: false, ..tp }).is_none());
    assert(try_reduce_capture_assign_spec(
        Inputs { text_lower: false, ..tp }).is_none());

    // Commands NOT in STATUS0 refuse even when the text lowers.
    let bad = Inputs {
        stage1_name: seq!['s', 'o', 'r', 't'],
        ..tp
    };
    assert(!status0_name(seq!['s', 'o', 'r', 't'])) by (compute);
    assert(try_reduce_capture_assign_spec(bad).is_none());
    assert(!status0_name(seq!['u', 'n', 'i', 'q'])) by (compute);
    assert(!status0_name(seq!['g', 'r', 'e', 'p'])) by (compute);
    assert(!status0_name(seq!['c', 'a', 't'])) by (compute);
    assert(!status0_name(seq!['e', 'c', 'h', 'o'])) by (compute);
    assert(!status0_name(seq!['h', 'e', 'a', 'd', 's'])) by (compute);
    assert(!status0_name(Seq::empty())) by (compute);
}

fn main() {}

} // verus!
