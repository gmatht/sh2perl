// PROOF OF THE REAL `lower_text_cmd` — sh2perl/src/transforms/text_ops.rs
//
// `lower_text_cmd` dispatches a single text command (`cut`, `tr`, `head`,
// `tail`, `wc`, `sed`, `grep`, `xargs`, `sort`, `uniq`) against a `TextSource`
// and returns whatever the per-command helper returns. The decision that
// matters here is the GUARD MATRIX: which source properties each command
// requires before its helper is called.
//
// Modelled rules (exactly the source's arms, in source order):
//
//   single_line_literal = is_literal && is_str && !has_newline
//
//   - `cut` and `sed` require `single_line_literal` (their nodes are
//     single-line: FieldExtract / RegSub).
//   - `tr`, `head`, `tail` require `trailing_newline` (the reduced statement
//     prints with `Output { newline: true }`, so a source without a final
//     newline would gain one).
//   - `wc`, `xargs`, `sort`, `uniq` have no newline/literal guard. `xargs`
//     receives `is_literal` itself (the trim check is whitespace-sensitive),
//     NOT `single_line_literal`.
//   - `grep` requires `!stmt_level` (`grep -q` at statement position prints
//     nothing in bash).
//   - any other command returns `None`.
//
// Each helper's own verdict (does it accept its text/args?) is an explicit
// boolean input, one per command. The model returns `Some(command)` when the
// guard holds and that helper accepts (i.e. the stage lowers), else `None`.
//
// NOT MODELLED: the command arguments and the helpers' decisions themselves
// (proved in their own specs, e.g. try_lower_cut_spec.rs); the `IrExpr`
// node construction; the `TextSource` extraction that produced the booleans.

use vstd::prelude::*;

verus! {

// ── source primitives ───────────────────────────────────────────────

/// The source's `single_line_literal`.
pub open spec fn single_line_literal(is_literal: bool, is_str: bool, has_newline: bool) -> bool {
    is_literal && is_str && !has_newline
}

/// Is `cmd` one of the dispatch arms?
pub open spec fn known_cmd(cmd: Seq<char>) -> bool {
    cmd == seq!['c', 'u', 't']
        || cmd == seq!['t', 'r']
        || cmd == seq!['h', 'e', 'a', 'd']
        || cmd == seq!['t', 'a', 'i', 'l']
        || cmd == seq!['w', 'c']
        || cmd == seq!['s', 'e', 'd']
        || cmd == seq!['g', 'r', 'e', 'p']
        || cmd == seq!['x', 'a', 'r', 'g', 's']
        || cmd == seq!['s', 'o', 'r', 't']
        || cmd == seq!['u', 'n', 'i', 'q']
}

// ── the lower_text_cmd decision ─────────────────────────────────────

/// The guard/dispatch matrix. Returns the lowered command name, or `None`.
/// The booleans after `stmt_level` are the per-command helper verdicts.
pub open spec fn lower_text_cmd_spec(
    cmd: Seq<char>,
    is_literal: bool,
    is_str: bool,
    has_newline: bool,
    trailing_newline: bool,
    stmt_level: bool,
    cut_ok: bool,
    tr_ok: bool,
    head_ok: bool,
    tail_ok: bool,
    wc_ok: bool,
    sed_ok: bool,
    grep_ok: bool,
    xargs_ok: bool,
    sort_ok: bool,
    uniq_ok: bool,
) -> Option<Seq<char>> {
    if cmd == seq!['c', 'u', 't'] {
        if single_line_literal(is_literal, is_str, has_newline) && cut_ok {
            Some(cmd)
        } else {
            None
        }
    } else if cmd == seq!['t', 'r'] {
        if trailing_newline && tr_ok {
            Some(cmd)
        } else {
            None
        }
    } else if cmd == seq!['h', 'e', 'a', 'd'] {
        if trailing_newline && head_ok {
            Some(cmd)
        } else {
            None
        }
    } else if cmd == seq!['t', 'a', 'i', 'l'] {
        if trailing_newline && tail_ok {
            Some(cmd)
        } else {
            None
        }
    } else if cmd == seq!['w', 'c'] {
        if wc_ok {
            Some(cmd)
        } else {
            None
        }
    } else if cmd == seq!['s', 'e', 'd'] {
        if single_line_literal(is_literal, is_str, has_newline) && sed_ok {
            Some(cmd)
        } else {
            None
        }
    } else if cmd == seq!['g', 'r', 'e', 'p'] {
        if !stmt_level && grep_ok {
            Some(cmd)
        } else {
            None
        }
    } else if cmd == seq!['x', 'a', 'r', 'g', 's'] {
        // Note: receives `xargs_ok` computed by the helper from `is_literal`.
        if xargs_ok {
            Some(cmd)
        } else {
            None
        }
    } else if cmd == seq!['s', 'o', 'r', 't'] {
        if sort_ok {
            Some(cmd)
        } else {
            None
        }
    } else if cmd == seq!['u', 'n', 'i', 'q'] {
        if uniq_ok {
            Some(cmd)
        } else {
            None
        }
    } else {
        None
    }
}

// ── general laws ────────────────────────────────────────────────────

/// Accepted `cut` implies the single-line-literal guard held.
pub proof fn accepted_cut_implies_single_line(
    cmd: Seq<char>, is_literal: bool, is_str: bool, has_newline: bool,
    trailing_newline: bool, stmt_level: bool,
    cut_ok: bool, tr_ok: bool, head_ok: bool, tail_ok: bool, wc_ok: bool,
    sed_ok: bool, grep_ok: bool, xargs_ok: bool, sort_ok: bool, uniq_ok: bool,
)
    requires
        cmd == seq!['c', 'u', 't'],
        lower_text_cmd_spec(cmd, is_literal, is_str, has_newline,
            trailing_newline, stmt_level, cut_ok, tr_ok, head_ok, tail_ok,
            wc_ok, sed_ok, grep_ok, xargs_ok, sort_ok, uniq_ok).is_some(),
    ensures
        single_line_literal(is_literal, is_str, has_newline),
{
}

/// Accepted `sed` implies the single-line-literal guard held.
pub proof fn accepted_sed_implies_single_line(
    cmd: Seq<char>, is_literal: bool, is_str: bool, has_newline: bool,
    trailing_newline: bool, stmt_level: bool,
    cut_ok: bool, tr_ok: bool, head_ok: bool, tail_ok: bool, wc_ok: bool,
    sed_ok: bool, grep_ok: bool, xargs_ok: bool, sort_ok: bool, uniq_ok: bool,
)
    requires
        cmd == seq!['s', 'e', 'd'],
        lower_text_cmd_spec(cmd, is_literal, is_str, has_newline,
            trailing_newline, stmt_level, cut_ok, tr_ok, head_ok, tail_ok,
            wc_ok, sed_ok, grep_ok, xargs_ok, sort_ok, uniq_ok).is_some(),
    ensures
        single_line_literal(is_literal, is_str, has_newline),
{
}

/// Accepted `tr`, `head`, or `tail` implies `trailing_newline`.
pub proof fn accepted_newline_cmds_imply_newline(
    cmd: Seq<char>, is_literal: bool, is_str: bool, has_newline: bool,
    trailing_newline: bool, stmt_level: bool,
    cut_ok: bool, tr_ok: bool, head_ok: bool, tail_ok: bool, wc_ok: bool,
    sed_ok: bool, grep_ok: bool, xargs_ok: bool, sort_ok: bool, uniq_ok: bool,
)
    requires
        cmd == seq!['t', 'r'] || cmd == seq!['h', 'e', 'a', 'd']
            || cmd == seq!['t', 'a', 'i', 'l'],
        lower_text_cmd_spec(cmd, is_literal, is_str, has_newline,
            trailing_newline, stmt_level, cut_ok, tr_ok, head_ok, tail_ok,
            wc_ok, sed_ok, grep_ok, xargs_ok, sort_ok, uniq_ok).is_some(),
    ensures
        trailing_newline,
{
}

/// Accepted `grep` implies `!stmt_level`.
pub proof fn accepted_grep_implies_not_stmt_level(
    cmd: Seq<char>, is_literal: bool, is_str: bool, has_newline: bool,
    trailing_newline: bool, stmt_level: bool,
    cut_ok: bool, tr_ok: bool, head_ok: bool, tail_ok: bool, wc_ok: bool,
    sed_ok: bool, grep_ok: bool, xargs_ok: bool, sort_ok: bool, uniq_ok: bool,
)
    requires
        cmd == seq!['g', 'r', 'e', 'p'],
        lower_text_cmd_spec(cmd, is_literal, is_str, has_newline,
            trailing_newline, stmt_level, cut_ok, tr_ok, head_ok, tail_ok,
            wc_ok, sed_ok, grep_ok, xargs_ok, sort_ok, uniq_ok).is_some(),
    ensures
        !stmt_level,
{
}

/// `wc`, `xargs`, `sort`, `uniq` have no newline/literal guard: when the
/// helper accepts, the command is accepted regardless of the source flags.
pub proof fn accepted_unguarded_cmds(
    cmd: Seq<char>, is_literal: bool, is_str: bool, has_newline: bool,
    trailing_newline: bool, stmt_level: bool,
    cut_ok: bool, tr_ok: bool, head_ok: bool, tail_ok: bool, wc_ok: bool,
    sed_ok: bool, grep_ok: bool, xargs_ok: bool, sort_ok: bool, uniq_ok: bool,
)
    requires
        (cmd == seq!['w', 'c'] && wc_ok)
            || (cmd == seq!['x', 'a', 'r', 'g', 's'] && xargs_ok)
            || (cmd == seq!['s', 'o', 'r', 't'] && sort_ok)
            || (cmd == seq!['u', 'n', 'i', 'q'] && uniq_ok),
    ensures
        lower_text_cmd_spec(cmd, is_literal, is_str, has_newline,
            trailing_newline, stmt_level, cut_ok, tr_ok, head_ok, tail_ok,
            wc_ok, sed_ok, grep_ok, xargs_ok, sort_ok, uniq_ok) == Some(cmd),
{
}

/// Unknown commands are never accepted.
pub proof fn unknown_never_accepted(
    cmd: Seq<char>, is_literal: bool, is_str: bool, has_newline: bool,
    trailing_newline: bool, stmt_level: bool,
    cut_ok: bool, tr_ok: bool, head_ok: bool, tail_ok: bool, wc_ok: bool,
    sed_ok: bool, grep_ok: bool, xargs_ok: bool, sort_ok: bool, uniq_ok: bool,
)
    requires
        !known_cmd(cmd),
    ensures
        lower_text_cmd_spec(cmd, is_literal, is_str, has_newline,
            trailing_newline, stmt_level, cut_ok, tr_ok, head_ok, tail_ok,
            wc_ok, sed_ok, grep_ok, xargs_ok, sort_ok, uniq_ok).is_none(),
{
}

/// When a guard fails, the command refuses even when its helper accepts.
pub proof fn failed_guard_refuses(
    cmd: Seq<char>, is_literal: bool, is_str: bool, has_newline: bool,
    trailing_newline: bool, stmt_level: bool,
    cut_ok: bool, tr_ok: bool, head_ok: bool, tail_ok: bool, wc_ok: bool,
    sed_ok: bool, grep_ok: bool, xargs_ok: bool, sort_ok: bool, uniq_ok: bool,
)
    requires
        (cmd == seq!['c', 'u', 't'] && !single_line_literal(is_literal, is_str, has_newline))
            || (cmd == seq!['s', 'e', 'd'] && !single_line_literal(is_literal, is_str, has_newline))
            || ((cmd == seq!['t', 'r'] || cmd == seq!['h', 'e', 'a', 'd']
                    || cmd == seq!['t', 'a', 'i', 'l']) && !trailing_newline)
            || (cmd == seq!['g', 'r', 'e', 'p'] && stmt_level),
    ensures
        lower_text_cmd_spec(cmd, is_literal, is_str, has_newline,
            trailing_newline, stmt_level, cut_ok, tr_ok, head_ok, tail_ok,
            wc_ok, sed_ok, grep_ok, xargs_ok, sort_ok, uniq_ok).is_none(),
{
}

// ── pins: accepted ──────────────────────────────────────────────────

pub proof fn accepted_pins() {
    // cut on a single-line literal, helper accepts.
    assert(lower_text_cmd_spec(seq!['c', 'u', 't'],
        true, true, false, true, true,
        true, false, false, false, false, false, false, false, false, false)
        == Some(seq!['c', 'u', 't']));
    // sed on a single-line literal.
    assert(lower_text_cmd_spec(seq!['s', 'e', 'd'],
        true, true, false, false, true,
        false, false, false, false, false, true, false, false, false, false)
        == Some(seq!['s', 'e', 'd']));
    // tr / head / tail with trailing_newline (multi-line literal ok).
    assert(lower_text_cmd_spec(seq!['t', 'r'],
        true, true, true, true, true,
        false, true, false, false, false, false, false, false, false, false)
        == Some(seq!['t', 'r']));
    assert(lower_text_cmd_spec(seq!['h', 'e', 'a', 'd'],
        false, false, true, true, false,
        false, false, true, false, false, false, false, false, false, false)
        == Some(seq!['h', 'e', 'a', 'd']));
    assert(lower_text_cmd_spec(seq!['t', 'a', 'i', 'l'],
        false, false, false, true, false,
        false, false, false, true, false, false, false, false, false, false)
        == Some(seq!['t', 'a', 'i', 'l']));
    // wc/sort/uniq accept with no newline and no literal.
    assert(lower_text_cmd_spec(seq!['w', 'c'],
        false, false, true, false, true,
        false, false, false, false, true, false, false, false, false, false)
        == Some(seq!['w', 'c']));
    assert(lower_text_cmd_spec(seq!['s', 'o', 'r', 't'],
        false, false, true, false, true,
        false, false, false, false, false, false, false, false, true, false)
        == Some(seq!['s', 'o', 'r', 't']));
    assert(lower_text_cmd_spec(seq!['u', 'n', 'i', 'q'],
        false, false, true, false, true,
        false, false, false, false, false, false, false, false, false, true)
        == Some(seq!['u', 'n', 'i', 'q']));
    // grep accepts only when not statement level.
    assert(lower_text_cmd_spec(seq!['g', 'r', 'e', 'p'],
        false, false, true, false, false,
        false, false, false, false, false, false, true, false, false, false)
        == Some(seq!['g', 'r', 'e', 'p']));
    // xargs accepts with is_literal false (it receives is_literal itself).
    assert(lower_text_cmd_spec(seq!['x', 'a', 'r', 'g', 's'],
        false, false, false, false, false,
        false, false, false, false, false, false, false, true, false, false)
        == Some(seq!['x', 'a', 'r', 'g', 's']));
}

// ── pins: refusals keep the original command ─────────────────────────

pub proof fn refusal_pins() {
    // cut: embedded newline refuses, even for a literal.
    assert(lower_text_cmd_spec(seq!['c', 'u', 't'],
        true, true, true, true, false,
        true, true, true, true, true, true, true, true, true, true).is_none());
    // cut: non-literal (is_literal=false) refuses.
    assert(lower_text_cmd_spec(seq!['c', 'u', 't'],
        false, true, false, true, false,
        true, true, true, true, true, true, true, true, true, true).is_none());
    // cut: not a literal Str (is_str=false) refuses.
    assert(lower_text_cmd_spec(seq!['c', 'u', 't'],
        true, false, false, true, false,
        true, true, true, true, true, true, true, true, true, true).is_none());
    // sed: variable source refuses.
    assert(lower_text_cmd_spec(seq!['s', 'e', 'd'],
        false, false, false, true, false,
        true, true, true, true, true, true, true, true, true, true).is_none());
    // sed: multi-line literal refuses.
    assert(lower_text_cmd_spec(seq!['s', 'e', 'd'],
        true, true, true, true, false,
        true, true, true, true, true, true, true, true, true, true).is_none());
    // tr / head / tail: no trailing newline refuses.
    assert(lower_text_cmd_spec(seq!['t', 'r'],
        true, true, false, false, false,
        true, true, true, true, true, true, true, true, true, true).is_none());
    assert(lower_text_cmd_spec(seq!['h', 'e', 'a', 'd'],
        true, true, false, false, false,
        true, true, true, true, true, true, true, true, true, true).is_none());
    assert(lower_text_cmd_spec(seq!['t', 'a', 'i', 'l'],
        true, true, false, false, false,
        true, true, true, true, true, true, true, true, true, true).is_none());
    // grep at statement level refuses.
    assert(lower_text_cmd_spec(seq!['g', 'r', 'e', 'p'],
        true, true, false, true, true,
        true, true, true, true, true, true, true, true, true, true).is_none());
    // A helper refusal refuses even when the guard holds.
    assert(lower_text_cmd_spec(seq!['c', 'u', 't'],
        true, true, false, true, false,
        false, false, false, false, false, false, false, false, false, false).is_none());
    // Unknown command refuses with every helper accepting.
    assert(lower_text_cmd_spec(seq!['c', 'a', 't'],
        true, true, false, true, false,
        true, true, true, true, true, true, true, true, true, true).is_none());
    assert(lower_text_cmd_spec(seq!['p', 'a', 's', 't', 'e'],
        true, true, false, true, false,
        true, true, true, true, true, true, true, true, true, true).is_none());
}

fn main() {}

} // verus!
