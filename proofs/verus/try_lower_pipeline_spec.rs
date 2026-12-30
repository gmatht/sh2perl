// PROOF OF THE REAL `try_lower_pipeline`, `stage_cmd`, `stage_keeps_text`
// sh2perl/src/transforms/text_ops.rs
//
// `try_lower_pipeline` is the gate between a raw `pipeline` expression and the
// multi-stage chain folder. It extracts the body of EVERY stage and refuses
// the whole pipeline unless every stage is an `IrExpr::Arrow(body)`. Once all
// stages are Arrows it delegates to `try_lower_chain(&bodies, stmt_level)`.
// The length check (`< 2` refuses) and the actual reductions live in
// `try_lower_chain`, proved in `try_lower_chain_spec.rs`; this proof isolates
// the stage-shape gate and does not re-prove the chain decision.
//
// `stage_cmd` extracts the command of one stage ONLY when the body is exactly
// one `IrStmt::Expr(IrExpr::Call { func, args })` with `func` equal to
// `"exec"` or `"builtin"` and `args` exactly `[Str(name), Array(a)]`. Every
// other body (empty, two statements, another `func`, another argument shape)
// refuses.
//
// `stage_keeps_text` is the intermediate-stage allowlist: only the eight
// text-valued commands `tr`, `sed`, `sort`, `uniq`, `head`, `tail`, `cut`,
// `xargs` keep a text value for the next stage. `wc` yields a count and
// `grep -q` a status, so they are not on the list.
//
// The model abstracts each stage as `Stage::Arrow(body)` or
// `Stage::NotArrow`, each statement as `Stmt::ShellCall(name, args)` or
// `Stmt::Other`, and each command argument as `Arg::Str(s)` or `Arg::Other`.
// `chain_result` is the abstract outcome of `try_lower_chain(bodies,
// stmt_level)` (`Some(already_nl)` for an accepted lowering, `None` for a
// refusal).
//
// NOT MODELLED: the IR extraction beyond the shapes above, `try_lower_chain`
// itself (separate spec), the `offered` manifest gate, and runtime execution.

use vstd::prelude::*;

verus! {

/// One command argument: a literal string, or anything else.
pub enum Arg {
    Str(Seq<char>),
    Other,
}

/// One pipeline stage body, as a sequence of abstract statements.
pub enum Stmt {
    /// Exactly `Expr(Call { func: "exec" | "builtin",
    /// args: [Str(name), Array(args)] })`.
    ShellCall(Seq<char>, Seq<Arg>),
    /// Any other statement shape.
    Other,
}

/// One pipeline stage expression.
pub enum Stage {
    Arrow(Seq<Stmt>),
    NotArrow,
}

// ── stage_cmd ────────────────────────────────────────────────────────

/// `stage_cmd`: a body matches only when it is one ShellCall statement.
pub open spec fn stage_cmd_spec(body: Seq<Stmt>) -> Option<(Seq<char>, Seq<Arg>)> {
    if body.len() == 1 {
        match body[0] {
            Stmt::ShellCall(name, args) => Some((name, args)),
            Stmt::Other => None,
        }
    } else {
        None
    }
}

// ── stage_keeps_text ─────────────────────────────────────────────────

/// `stage_keeps_text`: the exact eight-command text allowlist.
pub open spec fn stage_keeps_text_spec(cmd: Seq<char>) -> bool {
    cmd == seq!['t', 'r']
        || cmd == seq!['s', 'e', 'd']
        || cmd == seq!['s', 'o', 'r', 't']
        || cmd == seq!['u', 'n', 'i', 'q']
        || cmd == seq!['h', 'e', 'a', 'd']
        || cmd == seq!['t', 'a', 'i', 'l']
        || cmd == seq!['c', 'u', 't']
        || cmd == seq!['x', 'a', 'r', 'g', 's']
}

// ── try_lower_pipeline ───────────────────────────────────────────────

/// Is this stage an `Arrow`?
pub open spec fn is_arrow(s: Stage) -> bool {
    match s {
        Stage::Arrow(_) => true,
        Stage::NotArrow => false,
    }
}

/// Every stage in the pipeline is an `Arrow`.
pub open spec fn all_arrows(stages: Seq<Stage>) -> bool {
    forall|i: int| 0 <= i < stages.len() ==> is_arrow(stages[i])
}

/// `try_lower_pipeline`: refuse any non-Arrow stage; otherwise return the
/// chain decision unchanged. `stmt_level` is passed to `try_lower_chain`, so
/// `chain_result` already encodes it.
pub open spec fn try_lower_pipeline_spec(
    stages: Seq<Stage>,
    stmt_level: bool,
    chain_result: Option<bool>,
) -> Option<bool> {
    if all_arrows(stages) {
        chain_result
    } else {
        None
    }
}

// ── general laws: try_lower_pipeline ─────────────────────────────────

/// Acceptance implies every stage was an Arrow.
pub proof fn accepted_means_all_arrows(
    stages: Seq<Stage>,
    stmt_level: bool,
    chain_result: Option<bool>,
)
    ensures
        try_lower_pipeline_spec(stages, stmt_level, chain_result).is_some()
            ==> all_arrows(stages),
{
}

/// With all stages Arrows the result is exactly the chain decision.
pub proof fn all_arrows_returns_chain(
    stages: Seq<Stage>,
    stmt_level: bool,
    chain_result: Option<bool>,
)
    requires
        all_arrows(stages),
    ensures
        try_lower_pipeline_spec(stages, stmt_level, chain_result) == chain_result,
{
}

/// A pipeline with any non-Arrow stage refuses even when the chain would
/// accept.
pub proof fn not_all_arrows_refuses(
    stages: Seq<Stage>,
    stmt_level: bool,
    chain_result: Option<bool>,
)
    requires
        !all_arrows(stages),
    ensures
        try_lower_pipeline_spec(stages, stmt_level, chain_result).is_none(),
{
}

/// A named non-Arrow stage is enough to refuse the whole pipeline.
pub proof fn a_non_arrow_stage_refuses(
    stages: Seq<Stage>,
    i: int,
    stmt_level: bool,
    chain_result: Option<bool>,
)
    requires
        0 <= i < stages.len(),
        !is_arrow(stages[i]),
    ensures
        try_lower_pipeline_spec(stages, stmt_level, chain_result).is_none(),
{
    assert(!all_arrows(stages)) by {
        assert(!is_arrow(stages[i]));
    }
}

/// All-Arrow stages still refuse when the chain refuses.
pub proof fn chain_refusal_stays_refusal(
    stages: Seq<Stage>,
    stmt_level: bool,
)
    requires
        all_arrows(stages),
    ensures
        try_lower_pipeline_spec(stages, stmt_level, None).is_none(),
{
}

// ── general laws: stage_cmd ──────────────────────────────────────────

/// Acceptance implies a one-statement body carrying exactly the returned
/// shell call.
pub proof fn stage_cmd_accepted_is_shell_call(
    body: Seq<Stmt>,
    name: Seq<char>,
    args: Seq<Arg>,
)
    requires
        stage_cmd_spec(body) == Some((name, args)),
    ensures
        body.len() == 1 && body[0] == Stmt::ShellCall(name, args),
{
}

/// Any body that is not exactly one statement refuses.
pub proof fn stage_cmd_non_single_refuses(body: Seq<Stmt>)
    requires
        body.len() != 1,
    ensures
        stage_cmd_spec(body).is_none(),
{
}

/// A single non-shell statement refuses.
pub proof fn stage_cmd_other_refuses(body: Seq<Stmt>)
    requires
        body.len() == 1 && body[0] == Stmt::Other,
    ensures
        stage_cmd_spec(body).is_none(),
{
}

// ── general laws: stage_keeps_text ───────────────────────────────────

/// The allowlist implies a non-empty command name.
pub proof fn stage_keeps_text_nonempty(cmd: Seq<char>)
    ensures
        stage_keeps_text_spec(cmd) ==> cmd.len() > 0,
{
    if stage_keeps_text_spec(cmd) {
        assert(seq!['t', 'r'].len() == 2);
        assert(seq!['s', 'e', 'd'].len() == 3);
        assert(seq!['c', 'u', 't'].len() == 3);
        assert(seq!['s', 'o', 'r', 't'].len() == 4);
        assert(seq!['u', 'n', 'i', 'q'].len() == 4);
        assert(seq!['h', 'e', 'a', 'd'].len() == 4);
        assert(seq!['t', 'a', 'i', 'l'].len() == 4);
        assert(seq!['x', 'a', 'r', 'g', 's'].len() == 5);
        assert(cmd == seq!['t', 'r'] || cmd == seq!['s', 'e', 'd']
            || cmd == seq!['c', 'u', 't'] || cmd == seq!['s', 'o', 'r', 't']
            || cmd == seq!['u', 'n', 'i', 'q'] || cmd == seq!['h', 'e', 'a', 'd']
            || cmd == seq!['t', 'a', 'i', 'l'] || cmd == seq!['x', 'a', 'r', 'g', 's']);
    }
}

// ── pins: try_lower_pipeline accepted shapes ─────────────────────────

pub proof fn pipeline_accepted_pins() {
    let two_arrows: Seq<Stage> = seq![
        Stage::Arrow(seq![Stmt::ShellCall(seq!['e', 'c', 'h', 'o'], Seq::empty())]),
        Stage::Arrow(seq![Stmt::ShellCall(seq!['t', 'r'], Seq::empty())]),
    ];
    assert(all_arrows(two_arrows));
    assert(try_lower_pipeline_spec(two_arrows, true, Some(false)) == Some(false));
    assert(try_lower_pipeline_spec(two_arrows, false, Some(false)) == Some(false));
    assert(try_lower_pipeline_spec(two_arrows, true, Some(true)) == Some(true));

    let three_arrows: Seq<Stage> = seq![
        Stage::Arrow(seq![Stmt::ShellCall(seq!['e', 'c', 'h', 'o'], Seq::empty())]),
        Stage::Arrow(seq![Stmt::ShellCall(seq!['s', 'o', 'r', 't'], Seq::empty())]),
        Stage::Arrow(seq![Stmt::ShellCall(seq!['h', 'e', 'a', 'd'], Seq::empty())]),
    ];
    assert(all_arrows(three_arrows));
    assert(try_lower_pipeline_spec(three_arrows, true, Some(false)) == Some(false));

    // A single Arrow stage is passed to the chain; the arity refusal (`< 2`)
    // belongs to try_lower_chain, not to this gate.
    let one_arrow: Seq<Stage> = seq![
        Stage::Arrow(seq![Stmt::ShellCall(seq!['e', 'c', 'h', 'o'], Seq::empty())]),
    ];
    assert(all_arrows(one_arrow));
    assert(try_lower_pipeline_spec(one_arrow, true, Some(false)) == Some(false));
    assert(try_lower_pipeline_spec(one_arrow, true, None).is_none());
}

// ── pins: try_lower_pipeline refusals ────────────────────────────────

pub proof fn pipeline_refusal_pins() {
    let echo = Stage::Arrow(seq![Stmt::ShellCall(seq!['e', 'c', 'h', 'o'], Seq::empty())]);
    let tr = Stage::Arrow(seq![Stmt::ShellCall(seq!['t', 'r'], Seq::empty())]);
    let not_arrow = Stage::NotArrow;

    // A non-Arrow stage anywhere refuses even when the chain would accept.
    assert(try_lower_pipeline_spec(seq![not_arrow, tr], true, Some(false)).is_none());
    assert(try_lower_pipeline_spec(seq![echo, not_arrow], true, Some(false)).is_none());
    assert(try_lower_pipeline_spec(seq![echo, not_arrow, tr], true, Some(true)).is_none());

    // All-Arrow stages refuse when the chain refuses.
    assert(try_lower_pipeline_spec(seq![echo, tr], true, None).is_none());
    assert(try_lower_pipeline_spec(seq![echo, tr], false, None).is_none());

    // Empty pipeline: all_arrows is vacuous, so the result is the chain
    // decision; the real chain refuses an empty list.
    let empty: Seq<Stage> = Seq::empty();
    assert(all_arrows(empty));
    assert(try_lower_pipeline_spec(empty, true, None).is_none());
}

// ── pins: stage_cmd ──────────────────────────────────────────────────

pub proof fn stage_cmd_accepted_pins() {
    let tr_body: Seq<Stmt> = seq![Stmt::ShellCall(
        seq!['t', 'r'],
        seq![Arg::Str(seq!['a']), Arg::Str(seq!['b'])],
    )];
    assert(stage_cmd_spec(tr_body) == Some((
        seq!['t', 'r'],
        seq![Arg::Str(seq!['a']), Arg::Str(seq!['b'])],
    )));

    // An exec/builtin call with no arguments is still a shell call.
    let head_body: Seq<Stmt> = seq![Stmt::ShellCall(seq!['h', 'e', 'a', 'd'], Seq::empty())];
    assert(stage_cmd_spec(head_body) == Some((seq!['h', 'e', 'a', 'd'], Seq::empty())));

    // A `builtin` call is the same ShellCall abstraction as `exec`.
    let sort_body: Seq<Stmt> = seq![Stmt::ShellCall(
        seq!['s', 'o', 'r', 't'],
        seq![Arg::Other],
    )];
    assert(stage_cmd_spec(sort_body) == Some((
        seq!['s', 'o', 'r', 't'],
        seq![Arg::Other],
    )));
}

pub proof fn stage_cmd_refusal_pins() {
    let cmd = Stmt::ShellCall(seq!['t', 'r'], Seq::empty());
    let other = Stmt::Other;

    // Empty body, two statements, or a non-shell single statement refuse.
    assert(stage_cmd_spec(Seq::empty()).is_none());
    assert(stage_cmd_spec(seq![cmd, cmd]).is_none());
    assert(stage_cmd_spec(seq![other]).is_none());
    assert(stage_cmd_spec(seq![other, cmd]).is_none());
    assert(stage_cmd_spec(seq![cmd, other]).is_none());
}

// ── pins: stage_keeps_text ───────────────────────────────────────────

pub proof fn stage_keeps_text_accepted_pins() {
    assert(stage_keeps_text_spec(seq!['t', 'r']));
    assert(stage_keeps_text_spec(seq!['s', 'e', 'd']));
    assert(stage_keeps_text_spec(seq!['s', 'o', 'r', 't']));
    assert(stage_keeps_text_spec(seq!['u', 'n', 'i', 'q']));
    assert(stage_keeps_text_spec(seq!['h', 'e', 'a', 'd']));
    assert(stage_keeps_text_spec(seq!['t', 'a', 'i', 'l']));
    assert(stage_keeps_text_spec(seq!['c', 'u', 't']));
    assert(stage_keeps_text_spec(seq!['x', 'a', 'r', 'g', 's']));
}

pub proof fn stage_keeps_text_refusal_pins() {
    assert(Seq::<char>::empty().len() == 0);
    assert(seq!['t', 'r'].len() == 2);
    assert(seq!['s', 'e', 'd'].len() == 3);
    assert(seq!['c', 'u', 't'].len() == 3);
    assert(seq!['s', 'o', 'r', 't'].len() == 4);
    assert(seq!['u', 'n', 'i', 'q'].len() == 4);
    assert(seq!['h', 'e', 'a', 'd'].len() == 4);
    assert(seq!['t', 'a', 'i', 'l'].len() == 4);
    assert(seq!['x', 'a', 'r', 'g', 's'].len() == 5);
    assert(seq!['x', 'a', 'r', 'g'].len() == 4);
    assert(seq!['s', 'o', 'r', 't', 'x'].len() == 5);
    assert(!stage_keeps_text_spec(seq!['c', 'a', 't']));
    assert(!stage_keeps_text_spec(seq!['e', 'c', 'h', 'o']));
    assert(!stage_keeps_text_spec(seq!['w', 'c']));
    assert(!stage_keeps_text_spec(seq!['g', 'r', 'e', 'p']));
    assert(!stage_keeps_text_spec(seq!['t', 'e', 'e']));
    assert(!stage_keeps_text_spec(Seq::<char>::empty()));
    assert(!stage_keeps_text_spec(seq!['x', 'a', 'r', 'g']));
    assert(!stage_keeps_text_spec(seq!['s', 'o', 'r', 't', 'x']));
    assert(!stage_keeps_text_spec(seq!['T', 'R']));
}

fn main() {}

} // verus!
